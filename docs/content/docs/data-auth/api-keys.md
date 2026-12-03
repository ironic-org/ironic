---
title: API Keys
description: Authenticate services and scripts with hashed API keys, scopes, expiry, and revocation.
---

# API Keys

API keys suit machine clients: other services, CI jobs, customer scripts. Ironic
stores only the SHA-256 hash of each key, so a leaked key table does not leak
working keys.

Enable in `Cargo.toml`:

```toml
ironic = { features = ["api-keys"] }   # also enables `auth`
```

## 1. Issue a key

```rust
use ironic::auth::api_keys::{generate_api_key, ApiKeyRecord};

let key = generate_api_key("live")?;      // token: "live_<64 hex chars>"
store.insert(
    &key.hash,                            // store this
    ApiKeyRecord::new("key_01H…", "billing-service")
        .scopes(["invoices:read", "invoices:write"])
        .expires_at(SystemTime::now() + Duration::from_secs(90 * 24 * 3600)),
).await;

show_once_to_user(key.token.expose_secret());  // cannot be recovered later
```

The prefix (`live`, `test`, …) helps people and secret scanners recognize keys.
It may contain ASCII letters, digits, and `-`.

## 2. Store keys

`InMemoryApiKeyStore` works for tests and single-process tools. For production,
implement `ApiKeyStore` over your database. Look up by hash, and return `None`
for revoked keys:

```rust
use ironic::auth::api_keys::{ApiKeyFuture, ApiKeyRecord, ApiKeyStore};

struct PgApiKeys { pool: PgPool }

impl ApiKeyStore for PgApiKeys {
    fn find<'a>(&'a self, hash: &'a str) -> ApiKeyFuture<'a, Option<ApiKeyRecord>> {
        Box::pin(async move {
            // SELECT id, subject, scopes, expires_at FROM api_keys
            //  WHERE hash = $1 AND revoked_at IS NULL
            todo!()
        })
    }
}
```

## 3. Authenticate requests

```rust
use std::sync::Arc;
use ironic::auth::AuthenticationMiddleware;
use ironic::auth::api_keys::ApiKeyAuthenticator;

Application::builder()
    .module(AppModule::definition())
    .middleware(AuthenticationMiddleware::new(
        ApiKeyAuthenticator::new(Arc::new(PgApiKeys { pool })), // reads `x-api-key`
        // .header("x-service-key") to use another header
    ))
```

| Request | Result |
|---|---|
| No key header | anonymous; guards decide (`401 IRONIC_AUTH_REQUIRED` if required) |
| Unknown, revoked, or expired key | `401 IRONIC_AUTH_UNAUTHORIZED` |
| Valid key | `ApiKeyPrincipal` attached to the request |

## 4. Authorize by scope

Scopes act as permissions (with the same `*` wildcards as
[Authorization](/docs/data-auth/authorization)). API keys have no roles.

```rust
use ironic::auth::{Access, Authorize, CurrentPrincipal, Principal};
use ironic::auth::api_keys::ApiKeyPrincipal;

#[get("/invoices")]
#[guard(Authorize::<ApiKeyPrincipal>::new(Access::permission("invoices:read")))]
async fn list(&self, #[decorator(CurrentPrincipal<ApiKeyPrincipal>)] key: ApiKeyPrincipal)
    -> Result<Json<Vec<Invoice>>, HttpError>
{
    tracing::info!(key_id = key.key_id(), subject = key.subject(), "listing invoices");
    // …
}
```

Log `key_id()`, never the token.

## Supporting both users and API keys

`AuthenticationMiddleware` stores one principal type. If a route must accept
either a user token or an API key, write an authenticator that tries both and
returns a shared principal type (for example an enum, or `Identity` built from
the key's scopes as permissions).
