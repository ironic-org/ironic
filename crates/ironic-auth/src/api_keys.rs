//! API-key authentication.
//!
//! Keys are random tokens shown to the client once. The server keeps only their
//! SHA-256 hash, so a leaked key store does not leak usable keys.
//!
//! ```rust
//! # async fn demo() {
//! use std::sync::Arc;
//! use ironic::auth::api_keys::{ApiKeyAuthenticator, ApiKeyRecord, InMemoryApiKeyStore, generate_api_key};
//!
//! let store = Arc::new(InMemoryApiKeyStore::default());
//! let key = generate_api_key("live").unwrap();
//! store.insert(&key.hash, ApiKeyRecord::new("key-1", "service-a").scopes(["reports:read"])).await;
//! // Show `key.token` to the client once; register the authenticator as middleware:
//! let auth = ApiKeyAuthenticator::new(store);
//! # let _ = auth;
//! # }
//! ```

use std::{
    collections::{BTreeSet, HashMap},
    future::Future,
    pin::Pin,
    sync::Arc,
    time::SystemTime,
};

use sha2::{Digest, Sha256};
use tokio::sync::RwLock;

use crate::{Request, SecretString};

use super::{AuthError, AuthenticationFuture, Authenticator, Authorizable, Principal};

/// The default header that carries an API key.
pub const DEFAULT_API_KEY_HEADER: &str = "x-api-key";

/// A newly generated API key.
#[derive(Debug)]
pub struct GeneratedApiKey {
    /// The full key to give to the client. It cannot be recovered later.
    pub token: SecretString,
    /// The hash to store. Pass it to [`ApiKeyStore`] implementations.
    pub hash: String,
}

/// Generates a random API key of the form `<prefix>_<64 hex chars>`.
///
/// # Errors
///
/// Returns [`AuthError::Configuration`] when the prefix is not made of ASCII
/// letters, digits, or `-`, or when the operating system random source fails.
pub fn generate_api_key(prefix: &str) -> Result<GeneratedApiKey, AuthError> {
    if prefix.is_empty()
        || !prefix
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(AuthError::Configuration(
            "API key prefix must be non-empty ASCII letters, digits, or `-`".into(),
        ));
    }
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| AuthError::Configuration(format!("random source failed: {error}")))?;
    let token = format!("{prefix}_{}", hex(&bytes));
    let hash = hash_api_key(&token);
    Ok(GeneratedApiKey {
        token: SecretString::new(token),
        hash,
    })
}

/// Returns the lowercase hex SHA-256 hash under which a key is stored.
#[must_use]
pub fn hash_api_key(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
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

/// What the server knows about one API key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiKeyRecord {
    /// A stable, non-secret key identifier (safe to log).
    pub id: String,
    /// The subject the key acts as, such as a service or user id.
    pub subject: String,
    /// Permissions granted to the key. Wildcards follow
    /// [`permission_matches`](super::permission_matches).
    pub scopes: BTreeSet<String>,
    /// When the key stops working, if ever.
    pub expires_at: Option<SystemTime>,
}

impl ApiKeyRecord {
    /// Creates a record with no scopes and no expiry.
    #[must_use]
    pub fn new(id: impl Into<String>, subject: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            subject: subject.into(),
            scopes: BTreeSet::new(),
            expires_at: None,
        }
    }

    /// Adds scopes.
    #[must_use]
    pub fn scopes<I, S>(mut self, scopes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.scopes.extend(scopes.into_iter().map(Into::into));
        self
    }

    /// Sets an expiry time.
    #[must_use]
    pub const fn expires_at(mut self, at: SystemTime) -> Self {
        self.expires_at = Some(at);
        self
    }
}

/// The principal produced by [`ApiKeyAuthenticator`].
///
/// API keys have no roles: [`Authorizable::has_role`] is always `false`, and
/// [`Authorizable::has_permission`] checks the key's scopes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApiKeyPrincipal {
    record: ApiKeyRecord,
}

impl ApiKeyPrincipal {
    /// Returns the key identifier.
    #[must_use]
    pub fn key_id(&self) -> &str {
        &self.record.id
    }

    /// Returns the key's scopes.
    #[must_use]
    pub const fn scopes(&self) -> &BTreeSet<String> {
        &self.record.scopes
    }
}

impl Principal for ApiKeyPrincipal {
    fn subject(&self) -> &str {
        &self.record.subject
    }
}

impl Authorizable for ApiKeyPrincipal {
    fn has_role(&self, _role: &str) -> bool {
        false
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.record
            .scopes
            .iter()
            .any(|scope| super::permission_matches(scope, permission))
    }
}

/// A boxed asynchronous key-store lookup.
pub type ApiKeyFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T, AuthError>> + Send + 'a>>;

/// Looks up API keys by hash. Implement it over your database.
pub trait ApiKeyStore: Send + Sync + 'static {
    /// Returns the record for `hash`, or `None` when the key is unknown or revoked.
    fn find<'a>(&'a self, hash: &'a str) -> ApiKeyFuture<'a, Option<ApiKeyRecord>>;
}

impl<T: ApiKeyStore + ?Sized> ApiKeyStore for Arc<T> {
    fn find<'a>(&'a self, hash: &'a str) -> ApiKeyFuture<'a, Option<ApiKeyRecord>> {
        (**self).find(hash)
    }
}

/// A process-local key store for tests and small deployments.
#[derive(Clone, Debug, Default)]
pub struct InMemoryApiKeyStore {
    keys: Arc<RwLock<HashMap<String, ApiKeyRecord>>>,
}

impl InMemoryApiKeyStore {
    /// Stores `record` under `hash`, replacing any previous record.
    pub async fn insert(&self, hash: &str, record: ApiKeyRecord) {
        self.keys.write().await.insert(hash.to_owned(), record);
    }

    /// Revokes every key with record id `id`. Returns how many were removed.
    pub async fn revoke(&self, id: &str) -> usize {
        let mut keys = self.keys.write().await;
        let before = keys.len();
        keys.retain(|_, record| record.id != id);
        before - keys.len()
    }
}

impl ApiKeyStore for InMemoryApiKeyStore {
    fn find<'a>(&'a self, hash: &'a str) -> ApiKeyFuture<'a, Option<ApiKeyRecord>> {
        Box::pin(async move { Ok(self.keys.read().await.get(hash).cloned()) })
    }
}

/// Authenticates requests by an API key header.
///
/// - No header: the request stays anonymous (`Ok(None)`), so guards decide.
/// - Unknown, revoked, expired, or malformed key: `401 IRONIC_AUTH_UNAUTHORIZED`.
///
/// Use it with [`AuthenticationMiddleware`](super::AuthenticationMiddleware)
/// and principal type [`ApiKeyPrincipal`].
pub struct ApiKeyAuthenticator<S> {
    store: S,
    header: String,
}

impl<S: ApiKeyStore> ApiKeyAuthenticator<S> {
    /// Reads keys from the [`DEFAULT_API_KEY_HEADER`] header.
    #[must_use]
    pub fn new(store: S) -> Self {
        Self {
            store,
            header: DEFAULT_API_KEY_HEADER.to_owned(),
        }
    }

    /// Reads keys from `header` instead.
    #[must_use]
    pub fn header(mut self, header: impl Into<String>) -> Self {
        self.header = header.into().to_ascii_lowercase();
        self
    }
}

impl<S: ApiKeyStore> Authenticator<ApiKeyPrincipal> for ApiKeyAuthenticator<S> {
    fn authenticate<'a>(
        &'a self,
        request: &'a Request,
    ) -> AuthenticationFuture<'a, ApiKeyPrincipal> {
        Box::pin(async move {
            let Some(value) = request.headers().get(self.header.as_str()) else {
                return Ok(None);
            };
            let token = value
                .to_str()
                .ok()
                .map(str::trim)
                .filter(|token| !token.is_empty())
                .ok_or_else(|| AuthError::Unauthorized("API key header is malformed".into()))?;
            let record = self
                .store
                .find(&hash_api_key(token))
                .await?
                .ok_or_else(|| AuthError::Unauthorized("API key is not valid".into()))?;
            if record
                .expires_at
                .is_some_and(|expiry| expiry <= SystemTime::now())
            {
                return Err(AuthError::Unauthorized("API key has expired".into()));
            }
            Ok(Some(ApiKeyPrincipal { record }))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generated_keys_are_unique_and_hash_consistently() {
        let first = generate_api_key("test").unwrap();
        let second = generate_api_key("test").unwrap();
        assert_ne!(first.token.expose_secret(), second.token.expose_secret());
        assert!(first.token.expose_secret().starts_with("test_"));
        assert_eq!(first.token.expose_secret().len(), "test_".len() + 64);
        assert_eq!(hash_api_key(first.token.expose_secret()), first.hash);
    }

    #[test]
    fn invalid_prefixes_are_rejected() {
        assert!(generate_api_key("").is_err());
        assert!(generate_api_key("has space").is_err());
        assert!(generate_api_key("under_score").is_err());
    }

    #[tokio::test]
    async fn revoking_removes_matching_keys() {
        let store = InMemoryApiKeyStore::default();
        store.insert("h1", ApiKeyRecord::new("k1", "s")).await;
        store.insert("h2", ApiKeyRecord::new("k2", "s")).await;
        assert_eq!(store.revoke("k1").await, 1);
        assert!(store.find("h1").await.unwrap().is_none());
        assert!(store.find("h2").await.unwrap().is_some());
    }
}
