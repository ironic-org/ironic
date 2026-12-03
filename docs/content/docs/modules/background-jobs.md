---
title: Background Jobs
description: Run work after the response — concurrent workers, retries with backoff, delays, timeouts, and a dead-letter list.
---

# Background Jobs

Some work should not keep the client waiting: sending a welcome email,
resizing an image, calling a slow partner API. `JobQueue` runs that work on
background workers, retries failures, and keeps jobs that keep failing so you
can look at them.

Enable in `Cargo.toml`:

```toml
ironic = { features = ["jobs"] }
```

> **In-process queue.** Jobs are held in memory. Pending jobs are lost if the
> process exits or crashes. Use it for work that is safe to lose or easy to
> rebuild. For work that must survive a crash, save it to your database in the
> same transaction as the change that caused it, and enqueue from there.

## 1. Define a job

A job is a serializable type with a unique name:

```rust
use ironic::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
struct SendWelcome {
    email: String,
}

impl Job for SendWelcome {
    const NAME: &'static str = "send-welcome";
}
```

## 2. Register the queue in a module

Create the queue, register a handler per job type, and add a lifecycle
definition so the application starts workers on bootstrap and drains them on
shutdown:

```rust
use ironic::{LifecycleDefinition, ModuleDefinition, ProviderDefinition};

struct JobsModule;

impl Module for JobsModule {
    fn definition() -> ModuleDefinition {
        let mailer: Arc<dyn Mailer> = Arc::new(LogMailer);
        let queue = JobQueue::new(JobQueueConfig::default());

        queue.register(move |job: SendWelcome, ctx: JobContext| {
            let mailer = Arc::clone(&mailer);
            async move {
                let email = Email::builder()
                    .from("App <no-reply@app.example>")
                    .to(job.email)
                    .subject("Welcome!")
                    .text("Thanks for signing up.")
                    .build()
                    .map_err(|e| JobError::permanent(e.to_string()))?; // bad input: don't retry
                mailer.send(&email).await?;                            // transport error: retry
                tracing::info!(attempt = ctx.attempt, "welcome sent");
                Ok(())
            }
        });

        ModuleDefinition::builder::<Self>()
            .provider(ProviderDefinition::value(queue))
            .export::<JobQueue>()
            .lifecycle(
                LifecycleDefinition::builder::<JobQueue>()
                    .application_bootstrap()   // start workers
                    .application_shutdown()    // finish running jobs, then stop
                    .build(),
            )
            .build()
    }
}
```

## 3. Enqueue from a handler

```rust
#[controller("/accounts")]
#[derive(Injectable)]
struct AccountsController {
    jobs: Arc<JobQueue>,
}

#[routes]
impl AccountsController {
    #[post]
    async fn signup(&self, #[body] input: Signup) -> Result<Json<Account>, HttpError> {
        let account = create_account(&input).await?;
        self.jobs
            .enqueue(&SendWelcome { email: input.email })
            .map_err(|e| HttpError::internal("ENQUEUE_FAILED", e.to_string()))?;
        Ok(Json(account))
    }
}
```

`enqueue` fails with `IRONIC_JOB_UNKNOWN` if no handler is registered for the
job type, and with `IRONIC_JOB_SHUTTING_DOWN` once shutdown has begun.

## Retries, delays, and timeouts

```rust
use ironic::services::jobs::Backoff;

queue.enqueue_with(
    &GenerateReport { id },
    JobOptions::default()
        .delay(Duration::from_secs(30))              // run no sooner than 30s from now
        .max_attempts(5)                             // total attempts, including the first
        .backoff(Backoff::Exponential {
            base: Duration::from_secs(2),
            max: Duration::from_mins(10),
        })                                           // 2s, 4s, 8s, … capped at 10 min
        .timeout(Duration::from_secs(60)),           // fail an attempt that runs longer
)?;
```

Queue-wide defaults live in `JobQueueConfig`:

| Field | Default |
|---|---|
| `concurrency` | 4 workers |
| `max_attempts` | 3 |
| `backoff` | exponential, 1 s up to 5 min |
| `timeout` | none |
| `shutdown_grace` | 30 s |

How a handler result is treated:

| Handler returns | Result |
|---|---|
| `Ok(())` | done |
| `Err(JobError::retry(..))`, or any error via `?` | retried after backoff while attempts remain |
| `Err(JobError::permanent(..))` | dead-lettered immediately, no retries |
| panics | counts as a failed attempt; the worker keeps running |
| runs past `timeout` | counts as a failed attempt |

## Dead letters and monitoring

```rust
let stats = queue.stats();          // pending, running, completed, retried, dead
for job in queue.dead_letters() {   // id, name, payload (JSON), attempts, error
    tracing::warn!(id = job.id, name = %job.name, error = %job.error, "dead job");
}
queue.retry_dead(job_id);           // run it again with a fresh set of attempts
```

Expose these from an admin route to inspect and replay failed jobs.

## Shutdown

On application shutdown the queue stops accepting jobs, waits up to
`shutdown_grace` for running jobs to finish, then stops. Pending jobs that never
started are dropped, and a warning logs how many.

## Testing

`wait_idle` waits until nothing is pending or running:

```rust
let app = TestApplication::new::<AppModule>().await?;
app.post("/accounts").json(&signup).send().await.assert_status(200);

let queue = app.resolve::<JobQueue>().await?;
assert!(queue.wait_idle(Duration::from_secs(5)).await);
assert_eq!(queue.stats().completed, 1);
```
