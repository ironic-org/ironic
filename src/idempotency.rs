//! Idempotency keys for unsafe HTTP methods.
//!
//! A client sends `Idempotency-Key: <unique value>` with a `POST` or `PATCH`.
//! The first request runs the handler and its response is stored. A retry with
//! the same key and the same request replays the stored response instead of
//! running the handler again, so a network retry cannot charge a card twice.

use std::{sync::Arc, time::Duration};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::http_impl::{
    HeaderName, HeaderValue, HttpError, HttpMethod, HttpStatus, Interceptor, InterceptorNext,
    PipelineFuture, RequestContext, Response,
};
use crate::services::cache::Cache;

/// The response header set on replayed responses.
pub const IDEMPOTENT_REPLAYED_HEADER: &str = "idempotent-replayed";

type ScopeFn = dyn Fn(&RequestContext) -> String + Send + Sync;

/// Settings for [`IdempotencyInterceptor`].
#[derive(Clone)]
pub struct IdempotencyConfig {
    header: String,
    ttl: Duration,
    lock_ttl: Duration,
    methods: Vec<HttpMethod>,
    required: bool,
    scope: Arc<ScopeFn>,
}

impl std::fmt::Debug for IdempotencyConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IdempotencyConfig")
            .field("header", &self.header)
            .field("ttl", &self.ttl)
            .field("lock_ttl", &self.lock_ttl)
            .field("methods", &self.methods)
            .field("required", &self.required)
            .finish_non_exhaustive()
    }
}

impl Default for IdempotencyConfig {
    /// `Idempotency-Key` header, 24 hour replay window, 60 second in-flight
    /// lock, `POST` and `PATCH` only, key optional, scoped by caller credentials.
    fn default() -> Self {
        Self {
            header: "idempotency-key".to_owned(),
            ttl: Duration::from_hours(24),
            lock_ttl: Duration::from_mins(1),
            methods: vec![HttpMethod::POST, HttpMethod::PATCH],
            required: false,
            scope: Arc::new(credential_scope),
        }
    }
}

impl IdempotencyConfig {
    /// Reads the key from `header` instead of `Idempotency-Key`.
    #[must_use]
    pub fn header(mut self, header: impl Into<String>) -> Self {
        self.header = header.into().to_ascii_lowercase();
        self
    }

    /// Sets how long completed responses are replayed.
    #[must_use]
    pub const fn ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    /// Sets how long an in-flight request holds its key. If the process dies
    /// mid-request, the key frees up after this long.
    #[must_use]
    pub const fn lock_ttl(mut self, lock_ttl: Duration) -> Self {
        self.lock_ttl = lock_ttl;
        self
    }

    /// Sets which methods are covered.
    #[must_use]
    pub fn methods(mut self, methods: impl IntoIterator<Item = HttpMethod>) -> Self {
        self.methods = methods.into_iter().collect();
        self
    }

    /// Rejects covered requests that have no key with
    /// `400 IRONIC_IDEMPOTENCY_KEY_REQUIRED`.
    #[must_use]
    pub const fn required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Sets how keys are separated between callers, so two clients that pick
    /// the same key never see each other's responses.
    ///
    /// The default hashes the `Authorization`, `X-Api-Key`, and `Cookie`
    /// headers. Supply your own when callers are identified another way, for
    /// example by a tenant id.
    #[must_use]
    pub fn scope_by<F>(mut self, scope: F) -> Self
    where
        F: Fn(&RequestContext) -> String + Send + Sync + 'static,
    {
        self.scope = Arc::new(scope);
        self
    }
}

fn credential_scope(context: &RequestContext) -> String {
    let headers = context.request().headers();
    let mut hasher = Sha256::new();
    for name in ["authorization", "x-api-key", "cookie"] {
        hasher.update(name.as_bytes());
        hasher.update([0]);
        if let Some(value) = headers.get(name) {
            hasher.update(value.as_bytes());
        }
        hasher.update([0]);
    }
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
enum Record {
    InProgress {
        fingerprint: String,
    },
    Completed {
        fingerprint: String,
        status: u16,
        headers: Vec<(String, Vec<u8>)>,
        body: Vec<u8>,
    },
}

impl Record {
    fn fingerprint(&self) -> &str {
        match self {
            Self::InProgress { fingerprint } | Self::Completed { fingerprint, .. } => fingerprint,
        }
    }
}

/// Interceptor that makes covered requests safe to retry.
///
/// | Situation | Result |
/// |---|---|
/// | First request with a key | handler runs; a response below 500 is stored |
/// | Retry, same key and same request | stored response, plus `Idempotent-Replayed: true` |
/// | Retry while the first is still running | `409 IRONIC_IDEMPOTENCY_IN_PROGRESS` |
/// | Same key, different method, path, or body | `422 IRONIC_IDEMPOTENCY_KEY_MISMATCH` |
/// | Handler error or 5xx | nothing stored; the key can be retried |
///
/// Use a shared backend such as `RedisCache` when running more than one
/// instance. The in-memory cache only protects a single process.
pub struct IdempotencyInterceptor {
    cache: Arc<dyn Cache>,
    config: IdempotencyConfig,
}

impl IdempotencyInterceptor {
    /// Uses `cache` with [`IdempotencyConfig::default`].
    #[must_use]
    pub fn new(cache: Arc<dyn Cache>) -> Self {
        Self::with_config(cache, IdempotencyConfig::default())
    }

    /// Uses `cache` with custom settings.
    #[must_use]
    pub fn with_config(cache: Arc<dyn Cache>, config: IdempotencyConfig) -> Self {
        Self { cache, config }
    }

    fn key_from(&self, context: &RequestContext) -> Result<Option<String>, HttpError> {
        let Some(value) = context.request().headers().get(self.config.header.as_str()) else {
            return if self.config.required {
                Err(HttpError::bad_request(
                    "IRONIC_IDEMPOTENCY_KEY_REQUIRED",
                    format!("The `{}` header is required", self.config.header),
                ))
            } else {
                Ok(None)
            };
        };
        let key = value.to_str().unwrap_or_default();
        if key.is_empty() || key.len() > 255 || !key.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(HttpError::bad_request(
                "IRONIC_IDEMPOTENCY_KEY_INVALID",
                "Idempotency key must be 1-255 visible ASCII characters",
            ));
        }
        Ok(Some(key.to_owned()))
    }

    async fn load(&self, key: &str) -> Result<Option<Record>, HttpError> {
        let Some(bytes) = self.cache.get(key).await.map_err(backend_error)? else {
            return Ok(None);
        };
        serde_json::from_slice(&bytes).map(Some).map_err(|error| {
            HttpError::internal(
                "IRONIC_IDEMPOTENCY_BACKEND",
                format!("stored idempotency record is unreadable: {error}"),
            )
        })
    }
}

fn backend_error(error: impl std::fmt::Display) -> HttpError {
    HttpError::internal(
        "IRONIC_IDEMPOTENCY_BACKEND",
        format!("idempotency store failed: {error}"),
    )
}

fn fingerprint(context: &RequestContext) -> String {
    let request = context.request();
    let mut hasher = Sha256::new();
    hasher.update(request.method().as_str().as_bytes());
    hasher.update([0]);
    hasher.update(request.uri().path().as_bytes());
    hasher.update([0]);
    hasher.update(request.uri().query().unwrap_or_default().as_bytes());
    hasher.update([0]);
    hasher.update(request.body());
    hex(&hasher.finalize())
}

fn replay(status: u16, headers: Vec<(String, Vec<u8>)>, body: Vec<u8>) -> Response {
    let status = HttpStatus::from_u16(status).unwrap_or(HttpStatus::OK);
    let mut response = Response::bytes(status, body);
    for (name, value) in headers {
        if let (Ok(name), Ok(value)) = (
            HeaderName::from_bytes(name.as_bytes()),
            HeaderValue::from_bytes(&value),
        ) {
            response.headers_mut().append(name, value);
        }
    }
    response.headers_mut().insert(
        HeaderName::from_static(IDEMPOTENT_REPLAYED_HEADER),
        HeaderValue::from_static("true"),
    );
    response
}

impl Interceptor for IdempotencyInterceptor {
    fn intercept<'a>(
        &'a self,
        context: &'a mut RequestContext,
        next: InterceptorNext<'a>,
    ) -> PipelineFuture<'a> {
        Box::pin(async move {
            if !self.config.methods.contains(context.request().method()) {
                return next.run(context).await;
            }
            let Some(client_key) = self.key_from(context)? else {
                return next.run(context).await;
            };

            let scope = (self.config.scope)(context);
            let storage_key = format!("idempotency:{scope}:{client_key}");
            let fingerprint = fingerprint(context);

            let lock = serde_json::to_vec(&Record::InProgress {
                fingerprint: fingerprint.clone(),
            })
            .map_err(backend_error)?;
            let acquired = self
                .cache
                .set_if_absent(&storage_key, lock, Some(self.config.lock_ttl))
                .await
                .map_err(backend_error)?;

            if !acquired {
                let existing = self.load(&storage_key).await?;
                return match existing {
                    Some(record) if record.fingerprint() != fingerprint => {
                        Err(HttpError::unprocessable_entity(
                            "IRONIC_IDEMPOTENCY_KEY_MISMATCH",
                            "This idempotency key was already used with a different request",
                        ))
                    }
                    Some(Record::Completed {
                        status,
                        headers,
                        body,
                        ..
                    }) => Ok(replay(status, headers, body)),
                    // In progress, or the lock expired between the two reads.
                    _ => Err(HttpError::new(
                        HttpStatus::CONFLICT,
                        "IRONIC_IDEMPOTENCY_IN_PROGRESS",
                        "A request with this idempotency key is still being processed",
                    )),
                };
            }

            let result = next.run(context).await;
            match &result {
                Ok(response) if !response.status().is_server_error() => {
                    let record = Record::Completed {
                        fingerprint,
                        status: response.status().as_u16(),
                        headers: response
                            .headers()
                            .iter()
                            .map(|(name, value)| {
                                (name.as_str().to_owned(), value.as_bytes().to_vec())
                            })
                            .collect(),
                        body: response.body().as_bytes().to_vec(),
                    };
                    let bytes = serde_json::to_vec(&record).map_err(backend_error)?;
                    self.cache
                        .set(&storage_key, bytes, Some(self.config.ttl))
                        .await
                        .map_err(backend_error)?;
                }
                _ => {
                    // Free the key so the client can retry a failed request.
                    self.cache
                        .remove(&storage_key)
                        .await
                        .map_err(backend_error)?;
                }
            }
            result
        })
    }
}
