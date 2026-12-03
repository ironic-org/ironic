---
title: Idempotency Keys
description: Make POST and PATCH safe to retry — replay the first response instead of charging twice.
---

# Idempotency Keys

Networks drop responses. A client that retries a `POST /payments` after a
timeout should not create a second payment. With `IdempotencyInterceptor`, the
client sends a unique `Idempotency-Key` header; a retry with the same key gets
the original response back and the handler does not run again.

Enable in `Cargo.toml`:

```toml
ironic = { features = ["idempotency"] }   # also enables `cache`
```

## Usage

```rust
use std::sync::Arc;
use ironic::prelude::*;
use ironic::services::cache::{Cache, InMemoryCache};

fn idempotency() -> IdempotencyInterceptor {
    // Use one shared backend for the whole app (see "Production" below).
    static CACHE: std::sync::LazyLock<Arc<dyn Cache>> =
        std::sync::LazyLock::new(|| Arc::new(InMemoryCache::default()));
    IdempotencyInterceptor::new(Arc::clone(&CACHE))
}

#[controller("/payments")]
#[interceptor(idempotency())]
#[derive(Injectable)]
struct PaymentsController { /* … */ }
```

Client side:

```http
POST /payments
Idempotency-Key: 6f1c2a9e-0d4b-4c7e-9a51-2b1f0e7c3d88
Content-Type: application/json

{"amount": 500}
```

## Behavior

| Situation | Result |
|---|---|
| First request with a key | Handler runs. A response below 500 is stored. |
| Retry: same key, same method, path, query, and body | Stored response, plus `Idempotent-Replayed: true` |
| Retry while the first request is still running | `409 IRONIC_IDEMPOTENCY_IN_PROGRESS` |
| Same key, different request | `422 IRONIC_IDEMPOTENCY_KEY_MISMATCH` |
| Handler returned an error or a 5xx | Nothing stored; the client may retry with the same key |
| No key header | Request runs normally (unless `required(true)`) |
| Key empty, over 255 chars, or not visible ASCII | `400 IRONIC_IDEMPOTENCY_KEY_INVALID` |
| `GET`, `PUT`, `DELETE` (by default) | Not affected |

Replays include the original status code, headers, and body.

## Keys are scoped per caller

Two clients that happen to choose the same key must never see each other's
responses. By default the key is scoped by a hash of the `Authorization`,
`X-Api-Key`, and `Cookie` headers. If callers are identified differently (for
example a tenant header set by a gateway), supply your own scope:

```rust
IdempotencyInterceptor::with_config(
    cache,
    IdempotencyConfig::default()
        .scope_by(|ctx| {
            ctx.request().headers().get("x-tenant-id")
                .and_then(|v| v.to_str().ok()).unwrap_or("").to_owned()
        }),
)
```

## Configuration

```rust
IdempotencyConfig::default()
    .header("x-request-key")                 // default: idempotency-key
    .ttl(Duration::from_hours(24))           // how long responses replay (default 24h)
    .lock_ttl(Duration::from_mins(1))        // in-flight lock if the process dies (default 60s)
    .methods([HttpMethod::POST])             // default: POST, PATCH
    .required(true)                          // 400 IRONIC_IDEMPOTENCY_KEY_REQUIRED when missing
```

Set `lock_ttl` longer than your slowest covered handler. If a request runs
longer, the lock expires and a concurrent retry can run the handler too.

## Production

The in-memory cache only protects one process. With more than one instance,
use a shared backend so every instance sees the same keys:

```rust
// features = ["idempotency", "redis"]
let cache: Arc<dyn Cache> = Arc::new(RedisCache::new(connection_manager).with_prefix("myapp"));
```

Locks use `Cache::set_if_absent`, which both built-in backends implement
atomically (Redis uses `SET NX PX`). If you write your own `Cache` backend,
override `set_if_absent` with an atomic operation; the default implementation
is a separate get and set.
