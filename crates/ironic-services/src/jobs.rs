//! In-process background jobs with retries, delays, and a dead-letter list.
//!
//! Define a job as a serializable type, register a handler for it, and enqueue
//! jobs from anywhere that holds the [`JobQueue`]. Workers run handlers
//! concurrently. A failed job is retried with backoff; after its last attempt
//! it moves to the dead-letter list, where you can inspect or retry it.
//!
//! Jobs live in memory: pending jobs are lost if the process exits. Use it for
//! work that is safe to lose or that you can rebuild, such as sending a
//! notification after a request returns. For work that must survive a crash,
//! write it to your database in the same transaction and enqueue from there.
//!
//! ```rust
//! # async fn demo() {
//! use std::time::Duration;
//! use ironic::services::jobs::{Job, JobQueue, JobQueueConfig};
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize)]
//! struct SendWelcome { user_id: u64 }
//!
//! impl Job for SendWelcome {
//!     const NAME: &'static str = "send-welcome";
//! }
//!
//! let queue = JobQueue::new(JobQueueConfig::default());
//! queue.register(|job: SendWelcome, _ctx| async move {
//!     println!("welcome user {}", job.user_id);
//!     Ok(())
//! });
//! queue.start();
//! queue.enqueue(&SendWelcome { user_id: 7 }).unwrap();
//! assert!(queue.wait_idle(Duration::from_secs(5)).await);
//! queue.shutdown(Duration::from_secs(5)).await;
//! # }
//! ```

use std::{
    cmp::Ordering as CmpOrdering,
    collections::{BinaryHeap, HashMap},
    future::Future,
    pin::Pin,
    sync::{
        Arc, Mutex, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokio::{
    sync::{Notify, watch},
    task::JoinHandle,
    time::Instant,
};

/// A job type: a serializable payload with a unique name.
pub trait Job: Serialize + DeserializeOwned + Send + 'static {
    /// The name the queue uses to find this job's handler. Must be unique.
    const NAME: &'static str;
}

/// A failure reported by a job handler.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobError {
    message: String,
    permanent: bool,
}

impl JobError {
    /// A failure that will be retried if attempts remain.
    #[must_use]
    pub fn retry(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            permanent: false,
        }
    }

    /// A failure that will not be retried: the job goes straight to the
    /// dead-letter list. Use it when retrying cannot help, such as bad input.
    #[must_use]
    pub fn permanent(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            permanent: true,
        }
    }

    /// Returns the message.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Returns whether retries are skipped.
    #[must_use]
    pub const fn is_permanent(&self) -> bool {
        self.permanent
    }
}

impl std::fmt::Display for JobError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// Any standard error converts into a retryable [`JobError`], so handlers can use `?`.
impl<E: std::error::Error> From<E> for JobError {
    fn from(error: E) -> Self {
        Self::retry(error.to_string())
    }
}

/// A queue operation failure.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum JobQueueError {
    /// No handler is registered for this job name.
    #[error("IRONIC_JOB_UNKNOWN: no handler registered for job `{0}`")]
    UnknownJob(String),
    /// The job payload could not be serialized.
    #[error("IRONIC_JOB_SERIALIZATION: {0}")]
    Serialization(String),
    /// The queue is shutting down and accepts no new jobs.
    #[error("IRONIC_JOB_SHUTTING_DOWN: the job queue is shutting down")]
    ShuttingDown,
}

/// How long to wait before retrying a failed job.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Backoff {
    /// Wait the same time before every retry.
    Fixed(Duration),
    /// Wait `base`, then `2 * base`, `4 * base`, and so on, never more than `max`.
    Exponential {
        /// Delay before the first retry.
        base: Duration,
        /// Longest delay.
        max: Duration,
    },
}

impl Default for Backoff {
    /// Exponential from 1 second up to 5 minutes.
    fn default() -> Self {
        Self::Exponential {
            base: Duration::from_secs(1),
            max: Duration::from_mins(5),
        }
    }
}

impl Backoff {
    /// Returns the delay after `failures` failed attempts (1 for the first failure).
    #[must_use]
    pub fn delay(&self, failures: u32) -> Duration {
        match *self {
            Self::Fixed(delay) => delay,
            Self::Exponential { base, max } => {
                let factor = 1_u32
                    .checked_shl(failures.saturating_sub(1))
                    .unwrap_or(u32::MAX);
                base.checked_mul(factor).unwrap_or(max).min(max)
            }
        }
    }
}

/// Per-job settings. Unset values come from [`JobQueueConfig`].
#[derive(Clone, Copy, Debug, Default)]
pub struct JobOptions {
    delay: Option<Duration>,
    max_attempts: Option<u32>,
    backoff: Option<Backoff>,
    timeout: Option<Duration>,
}

impl JobOptions {
    /// Runs the job no sooner than `delay` from now.
    #[must_use]
    pub const fn delay(mut self, delay: Duration) -> Self {
        self.delay = Some(delay);
        self
    }

    /// Total attempts including the first (minimum 1).
    #[must_use]
    pub const fn max_attempts(mut self, attempts: u32) -> Self {
        self.max_attempts = Some(if attempts == 0 { 1 } else { attempts });
        self
    }

    /// Sets the retry backoff.
    #[must_use]
    pub const fn backoff(mut self, backoff: Backoff) -> Self {
        self.backoff = Some(backoff);
        self
    }

    /// Fails an attempt that runs longer than `timeout`.
    #[must_use]
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = Some(timeout);
        self
    }
}

/// Queue-wide settings.
#[derive(Clone, Copy, Debug)]
pub struct JobQueueConfig {
    /// Number of jobs that may run at the same time.
    pub concurrency: usize,
    /// Default total attempts per job.
    pub max_attempts: u32,
    /// Default retry backoff.
    pub backoff: Backoff,
    /// Default per-attempt timeout, if any.
    pub timeout: Option<Duration>,
    /// How long application shutdown waits for running jobs.
    pub shutdown_grace: Duration,
}

impl Default for JobQueueConfig {
    /// 4 workers, 3 attempts, default backoff, no timeout, 30 second shutdown grace.
    fn default() -> Self {
        Self {
            concurrency: 4,
            max_attempts: 3,
            backoff: Backoff::default(),
            timeout: None,
            shutdown_grace: Duration::from_secs(30),
        }
    }
}

/// Information about the attempt a handler is running.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct JobContext {
    /// The job id returned by `enqueue`.
    pub id: u64,
    /// The job name.
    pub name: &'static str,
    /// This attempt's number, starting at 1.
    pub attempt: u32,
    /// Total attempts allowed.
    pub max_attempts: u32,
}

/// A job that used up its attempts or failed permanently.
#[derive(Clone, Debug, PartialEq)]
pub struct DeadJob {
    /// The job id.
    pub id: u64,
    /// The job name.
    pub name: String,
    /// The serialized payload.
    pub payload: Value,
    /// Attempts made.
    pub attempts: u32,
    /// The last error message.
    pub error: String,
}

/// Counters for monitoring.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct JobStats {
    /// Jobs waiting to run, including delayed jobs and scheduled retries.
    pub pending: usize,
    /// Jobs running now.
    pub running: usize,
    /// Jobs that finished successfully.
    pub completed: u64,
    /// Failed attempts that were scheduled for retry.
    pub retried: u64,
    /// Jobs in the dead-letter list.
    pub dead: usize,
}

type HandlerFuture = Pin<Box<dyn Future<Output = Result<(), JobError>> + Send>>;
type Handler = Arc<dyn Fn(Value, JobContext) -> HandlerFuture + Send + Sync>;

#[derive(Clone, Debug)]
struct JobRecord {
    id: u64,
    name: &'static str,
    payload: Value,
    attempts: u32,
    max_attempts: u32,
    backoff: Backoff,
    timeout: Option<Duration>,
}

struct Scheduled {
    run_at: Instant,
    seq: u64,
    job: JobRecord,
}

impl PartialEq for Scheduled {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == CmpOrdering::Equal
    }
}
impl Eq for Scheduled {}
impl PartialOrd for Scheduled {
    fn partial_cmp(&self, other: &Self) -> Option<CmpOrdering> {
        Some(self.cmp(other))
    }
}
impl Ord for Scheduled {
    // Reversed so that `BinaryHeap` (a max-heap) pops the earliest job first.
    fn cmp(&self, other: &Self) -> CmpOrdering {
        other
            .run_at
            .cmp(&self.run_at)
            .then_with(|| other.seq.cmp(&self.seq))
    }
}

#[derive(Default)]
struct State {
    queue: BinaryHeap<Scheduled>,
    running: usize,
    completed: u64,
    retried: u64,
    dead: Vec<DeadJob>,
}

struct Inner {
    config: JobQueueConfig,
    handlers: RwLock<HashMap<&'static str, Handler>>,
    state: Mutex<State>,
    work: Notify,
    idle: Notify,
    next_id: AtomicU64,
    next_seq: AtomicU64,
    started: AtomicBool,
    stopping: watch::Sender<bool>,
    workers: Mutex<Vec<JoinHandle<()>>>,
}

/// A cloneable handle to an in-process job queue.
///
/// Register it as a provider and add a lifecycle definition so the
/// application starts the workers on bootstrap and drains them on shutdown:
///
/// ```rust,ignore
/// ModuleDefinition::builder::<JobsModule>()
///     .provider(ProviderDefinition::value(queue))
///     .lifecycle(
///         LifecycleDefinition::builder::<JobQueue>()
///             .application_bootstrap()
///             .application_shutdown()
///             .build(),
///     )
/// ```
#[derive(Clone)]
pub struct JobQueue {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for JobQueue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JobQueue")
            .field("config", &self.inner.config)
            .field("stats", &self.stats())
            .finish_non_exhaustive()
    }
}

impl Default for JobQueue {
    fn default() -> Self {
        Self::new(JobQueueConfig::default())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl JobQueue {
    /// Creates a stopped queue. Call [`JobQueue::start`] to run workers.
    #[must_use]
    pub fn new(config: JobQueueConfig) -> Self {
        let (stopping, _) = watch::channel(false);
        Self {
            inner: Arc::new(Inner {
                config: JobQueueConfig {
                    concurrency: config.concurrency.max(1),
                    max_attempts: config.max_attempts.max(1),
                    ..config
                },
                handlers: RwLock::new(HashMap::new()),
                state: Mutex::new(State::default()),
                work: Notify::new(),
                idle: Notify::new(),
                next_id: AtomicU64::new(1),
                next_seq: AtomicU64::new(0),
                started: AtomicBool::new(false),
                stopping,
                workers: Mutex::new(Vec::new()),
            }),
        }
    }

    /// Registers the handler for job type `J`, replacing any earlier one.
    ///
    /// A payload that no longer deserializes into `J` fails permanently.
    pub fn register<J, F, Fut>(&self, handler: F)
    where
        J: Job,
        F: Fn(J, JobContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<(), JobError>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let erased: Handler = Arc::new(move |payload, context| {
            let handler = Arc::clone(&handler);
            Box::pin(async move {
                let job: J = serde_json::from_value(payload).map_err(|error| {
                    JobError::permanent(format!("payload does not match `{}`: {error}", J::NAME))
                })?;
                handler(job, context).await
            })
        });
        self.inner
            .handlers
            .write()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(J::NAME, erased);
    }

    /// Enqueues a job with default options and returns its id.
    ///
    /// # Errors
    ///
    /// Returns [`JobQueueError`] when `J` has no handler, the payload does not
    /// serialize, or the queue is shutting down.
    pub fn enqueue<J: Job>(&self, job: &J) -> Result<u64, JobQueueError> {
        self.enqueue_with(job, JobOptions::default())
    }

    /// Enqueues a job with custom options and returns its id.
    ///
    /// # Errors
    ///
    /// Same as [`JobQueue::enqueue`].
    pub fn enqueue_with<J: Job>(&self, job: &J, options: JobOptions) -> Result<u64, JobQueueError> {
        if *self.inner.stopping.borrow() {
            return Err(JobQueueError::ShuttingDown);
        }
        if !self
            .inner
            .handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(J::NAME)
        {
            return Err(JobQueueError::UnknownJob(J::NAME.to_owned()));
        }
        let payload = serde_json::to_value(job)
            .map_err(|error| JobQueueError::Serialization(error.to_string()))?;
        let config = &self.inner.config;
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let record = JobRecord {
            id,
            name: J::NAME,
            payload,
            attempts: 0,
            max_attempts: options.max_attempts.unwrap_or(config.max_attempts),
            backoff: options.backoff.unwrap_or(config.backoff),
            timeout: options.timeout.or(config.timeout),
        };
        self.schedule(record, options.delay.unwrap_or_default());
        Ok(id)
    }

    fn schedule(&self, job: JobRecord, delay: Duration) {
        let seq = self.inner.next_seq.fetch_add(1, Ordering::Relaxed);
        lock(&self.inner.state).queue.push(Scheduled {
            run_at: Instant::now() + delay,
            seq,
            job,
        });
        self.inner.work.notify_one();
    }

    /// Starts the workers. Calling it again does nothing.
    pub fn start(&self) {
        if self.inner.started.swap(true, Ordering::SeqCst) {
            return;
        }
        let mut workers = lock(&self.inner.workers);
        for _ in 0..self.inner.config.concurrency {
            let queue = self.clone();
            workers.push(tokio::spawn(async move { queue.worker().await }));
        }
    }

    async fn worker(self) {
        let mut stopping = self.inner.stopping.subscribe();
        loop {
            if *stopping.borrow() {
                return;
            }
            // Register interest before checking, so a notify between the check
            // and the wait is not lost.
            let notified = self.inner.work.notified();
            let next = {
                let mut state = lock(&self.inner.state);
                match state.queue.peek() {
                    Some(top) if top.run_at <= Instant::now() => {
                        state.running += 1;
                        state.queue.pop().map(|scheduled| Ok(scheduled.job))
                    }
                    Some(top) => Some(Err(Some(top.run_at))),
                    None => Some(Err(None)),
                }
            };
            match next {
                Some(Ok(job)) => self.run(job).await,
                Some(Err(wake_at)) => {
                    let sleep = async {
                        match wake_at {
                            Some(at) => tokio::time::sleep_until(at).await,
                            None => std::future::pending().await,
                        }
                    };
                    tokio::select! {
                        () = notified => {}
                        () = sleep => {}
                        _ = stopping.changed() => {}
                    }
                }
                None => {}
            }
        }
    }

    async fn run(&self, mut job: JobRecord) {
        let handler = self
            .inner
            .handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .get(job.name)
            .cloned();
        let attempt = job.attempts + 1;
        let result = match handler {
            None => Err(JobError::permanent(format!(
                "no handler registered for job `{}`",
                job.name
            ))),
            Some(handler) => {
                let context = JobContext {
                    id: job.id,
                    name: job.name,
                    attempt,
                    max_attempts: job.max_attempts,
                };
                let future = handler(job.payload.clone(), context);
                let timeout = job.timeout;
                // A separate task contains panics in handler code.
                let task =
                    tokio::spawn(async move {
                        match timeout {
                            Some(limit) => tokio::time::timeout(limit, future)
                                .await
                                .unwrap_or_else(|_| {
                                    Err(JobError::retry(format!("timed out after {limit:?}")))
                                }),
                            None => future.await,
                        }
                    });
                match task.await {
                    Ok(result) => result,
                    Err(error) if error.is_panic() => Err(JobError::retry("job handler panicked")),
                    Err(_) => Err(JobError::retry("job handler was cancelled")),
                }
            }
        };

        job.attempts = attempt;
        let mut retry_after = None;
        {
            let mut state = lock(&self.inner.state);
            state.running -= 1;
            match result {
                Ok(()) => state.completed += 1,
                Err(error) if error.is_permanent() || attempt >= job.max_attempts => {
                    tracing::warn!(
                        target: "ironic::jobs",
                        job = job.name,
                        id = job.id,
                        attempts = attempt,
                        error = %error,
                        "job moved to dead-letter list"
                    );
                    state.dead.push(DeadJob {
                        id: job.id,
                        name: job.name.to_owned(),
                        payload: job.payload.clone(),
                        attempts: attempt,
                        error: error.message,
                    });
                }
                Err(error) => {
                    tracing::debug!(
                        target: "ironic::jobs",
                        job = job.name,
                        id = job.id,
                        attempt,
                        error = %error,
                        "job failed; retry scheduled"
                    );
                    state.retried += 1;
                    retry_after = Some(job.backoff.delay(attempt));
                }
            }
        }
        if let Some(delay) = retry_after {
            self.schedule(job, delay);
        }
        let state = lock(&self.inner.state);
        if state.queue.is_empty() && state.running == 0 {
            self.inner.idle.notify_waiters();
        }
    }

    /// Returns current counters.
    #[must_use]
    pub fn stats(&self) -> JobStats {
        let state = lock(&self.inner.state);
        JobStats {
            pending: state.queue.len(),
            running: state.running,
            completed: state.completed,
            retried: state.retried,
            dead: state.dead.len(),
        }
    }

    /// Returns a copy of the dead-letter list, oldest first.
    #[must_use]
    pub fn dead_letters(&self) -> Vec<DeadJob> {
        lock(&self.inner.state).dead.clone()
    }

    /// Moves a dead job back to the queue with a fresh set of attempts.
    /// Returns `false` if no dead job has that id or its handler is gone.
    pub fn retry_dead(&self, id: u64) -> bool {
        let dead = {
            let mut state = lock(&self.inner.state);
            let Some(index) = state.dead.iter().position(|job| job.id == id) else {
                return false;
            };
            state.dead.remove(index)
        };
        let handlers = self
            .inner
            .handlers
            .read()
            .unwrap_or_else(PoisonError::into_inner);
        let Some((&name, _)) = handlers.get_key_value(dead.name.as_str()) else {
            drop(handlers);
            lock(&self.inner.state).dead.push(dead);
            return false;
        };
        drop(handlers);
        let config = &self.inner.config;
        self.schedule(
            JobRecord {
                id: dead.id,
                name,
                payload: dead.payload,
                attempts: 0,
                max_attempts: config.max_attempts,
                backoff: config.backoff,
                timeout: config.timeout,
            },
            Duration::ZERO,
        );
        true
    }

    /// Waits until no job is pending or running, up to `timeout`.
    /// Returns whether the queue became idle. Delayed jobs count as pending.
    pub async fn wait_idle(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let notified = self.inner.idle.notified();
            {
                let state = lock(&self.inner.state);
                if state.queue.is_empty() && state.running == 0 {
                    return true;
                }
            }
            // Re-check periodically: a job may finish between the check and
            // the wait on a different worker.
            let tick = Instant::now() + Duration::from_millis(50);
            tokio::select! {
                () = notified => {}
                () = tokio::time::sleep_until(tick.min(deadline)) => {}
            }
            if Instant::now() >= deadline {
                let state = lock(&self.inner.state);
                return state.queue.is_empty() && state.running == 0;
            }
        }
    }

    /// Stops accepting jobs, lets running jobs finish for up to `grace`, then
    /// stops the workers. Returns the number of jobs that were still pending
    /// (they are dropped with the queue).
    pub async fn shutdown(&self, grace: Duration) -> usize {
        self.inner.stopping.send_replace(true);
        let workers: Vec<JoinHandle<()>> = std::mem::take(&mut *lock(&self.inner.workers));
        let aborts: Vec<_> = workers.iter().map(JoinHandle::abort_handle).collect();
        let all = futures_util::future::join_all(workers);
        if tokio::time::timeout(grace, all).await.is_err() {
            tracing::warn!(
                target: "ironic::jobs",
                ?grace,
                "job workers did not finish within the shutdown grace period; aborting"
            );
            for handle in aborts {
                handle.abort();
            }
        }
        let pending = lock(&self.inner.state).queue.len();
        if pending > 0 {
            tracing::warn!(target: "ironic::jobs", pending, "job queue stopped with pending jobs");
        }
        pending
    }
}

impl crate::OnApplicationBootstrap for JobQueue {
    fn on_application_bootstrap(&self) -> crate::LifecycleFuture<'_> {
        Box::pin(async move {
            self.start();
            Ok(())
        })
    }
}

impl crate::OnApplicationShutdown for JobQueue {
    fn on_application_shutdown(
        &self,
        _signal: crate::ShutdownSignal,
    ) -> crate::LifecycleFuture<'_> {
        Box::pin(async move {
            self.shutdown(self.inner.config.shutdown_grace).await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::sync::atomic::AtomicU32;

    #[derive(Serialize, Deserialize)]
    struct Ping(u32);
    impl Job for Ping {
        const NAME: &'static str = "ping";
    }

    fn quick() -> JobQueueConfig {
        JobQueueConfig {
            backoff: Backoff::Fixed(Duration::from_millis(5)),
            ..JobQueueConfig::default()
        }
    }

    #[test]
    fn exponential_backoff_doubles_and_caps() {
        let backoff = Backoff::Exponential {
            base: Duration::from_secs(1),
            max: Duration::from_secs(10),
        };
        assert_eq!(backoff.delay(1), Duration::from_secs(1));
        assert_eq!(backoff.delay(2), Duration::from_secs(2));
        assert_eq!(backoff.delay(4), Duration::from_secs(8));
        assert_eq!(backoff.delay(5), Duration::from_secs(10));
        assert_eq!(backoff.delay(200), Duration::from_secs(10));
    }

    #[tokio::test]
    async fn unknown_jobs_are_rejected_at_enqueue() {
        let queue = JobQueue::new(quick());
        assert_eq!(
            queue.enqueue(&Ping(1)),
            Err(JobQueueError::UnknownJob("ping".into()))
        );
    }

    #[tokio::test]
    async fn failing_jobs_retry_then_dead_letter_and_can_be_retried() {
        let queue = JobQueue::new(quick());
        let calls = Arc::new(AtomicU32::new(0));
        let seen = Arc::clone(&calls);
        queue.register(move |_job: Ping, ctx| {
            let seen = Arc::clone(&seen);
            async move {
                seen.fetch_add(1, Ordering::SeqCst);
                if ctx.attempt < 5 {
                    Err(JobError::retry("boom"))
                } else {
                    Ok(())
                }
            }
        });
        queue.start();
        let id = queue.enqueue(&Ping(1)).unwrap();
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        let stats = queue.stats();
        assert_eq!((stats.retried, stats.dead, stats.completed), (2, 1, 0));
        assert_eq!(queue.dead_letters()[0].error, "boom");

        assert!(queue.retry_dead(id));
        assert!(!queue.retry_dead(id));
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        // Fresh attempts 1..=3 again, all failing (attempt < 5).
        assert_eq!(calls.load(Ordering::SeqCst), 6);
        queue.shutdown(Duration::from_secs(1)).await;
    }

    #[tokio::test]
    async fn permanent_errors_and_panics_are_handled() {
        let queue = JobQueue::new(quick());
        queue.register(|job: Ping, _ctx| async move {
            match job.0 {
                0 => Err(JobError::permanent("bad input")),
                1 => panic!("handler bug"),
                _ => Ok(()),
            }
        });
        queue.start();
        queue.enqueue(&Ping(0)).unwrap();
        queue.enqueue(&Ping(1)).unwrap();
        queue.enqueue(&Ping(2)).unwrap();
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        let dead = queue.dead_letters();
        assert_eq!(dead.len(), 2);
        let permanent = dead.iter().find(|job| job.error == "bad input").unwrap();
        assert_eq!(permanent.attempts, 1);
        let panicked = dead
            .iter()
            .find(|job| job.error == "job handler panicked")
            .unwrap();
        assert_eq!(panicked.attempts, 3);
        assert_eq!(queue.stats().completed, 1);
        queue.shutdown(Duration::from_secs(1)).await;
    }

    #[tokio::test]
    async fn delayed_jobs_wait_and_timeouts_fail_attempts() {
        let queue = JobQueue::new(quick());
        queue.register(|job: Ping, _ctx| async move {
            if job.0 == 9 {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
            Ok(())
        });
        queue.start();
        let started = Instant::now();
        queue
            .enqueue_with(
                &Ping(1),
                JobOptions::default().delay(Duration::from_millis(80)),
            )
            .unwrap();
        queue
            .enqueue_with(
                &Ping(9),
                JobOptions::default()
                    .timeout(Duration::from_millis(10))
                    .max_attempts(1),
            )
            .unwrap();
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert_eq!(queue.stats().completed, 1);
        assert!(queue.dead_letters()[0].error.starts_with("timed out"));
        queue.shutdown(Duration::from_secs(1)).await;
    }

    #[tokio::test]
    async fn shutdown_waits_for_running_jobs_and_rejects_new_ones() {
        let queue = JobQueue::new(quick());
        let finished = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&finished);
        queue.register(move |_job: Ping, _ctx| {
            let flag = Arc::clone(&flag);
            async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        });
        queue.start();
        queue.enqueue(&Ping(1)).unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
        assert_eq!(queue.shutdown(Duration::from_secs(5)).await, 0);
        assert!(finished.load(Ordering::SeqCst));
        assert_eq!(queue.enqueue(&Ping(2)), Err(JobQueueError::ShuttingDown));
    }
}
