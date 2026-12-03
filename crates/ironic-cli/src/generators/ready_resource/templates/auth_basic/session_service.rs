//! Server-side sessions stored behind an opaque cookie.

use std::time::Duration;

use ironic::auth::sessions::{
    InMemorySessionStore, Session, SessionId, SessionStore, cookie_value, expired_session_cookie,
    session_cookie,
};
use ironic::prelude::*;
use ironic::{ExtractFuture, ExtractedValue, ParameterExtractor, Request};

/// Name of the session cookie.
pub const COOKIE_NAME: &str = "sid";
const USER_KEY: &str = "user_id";

/// Creates, reads, and ends sessions.
pub struct SessionService {
    store: InMemorySessionStore,
    ttl: Duration,
    secure: bool,
}

impl SessionService {
    /// Registers the service. Sessions last `SESSION_TTL_SECS` (default one
    /// day); cookies are `Secure` in release builds.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        let ttl = std::env::var("SESSION_TTL_SECS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(86_400);
        ironic::ProviderDefinition::value(Self {
            // For several instances, use `RedisSessionStore` instead.
            store: InMemorySessionStore::default(),
            ttl: Duration::from_secs(ttl),
            secure: !cfg!(debug_assertions),
        })
    }

    /// Starts a new session for `user_id` and returns its `Set-Cookie` value.
    ///
    /// # Errors
    ///
    /// Returns `500` if the session cannot be created or stored.
    pub async fn start(&self, user_id: u64) -> Result<String, HttpError> {
        let mut session = Session::new(self.ttl).map_err(store_error)?;
        session.insert(USER_KEY, user_id).map_err(store_error)?;
        let cookie = session_cookie(COOKIE_NAME, &session.id, self.ttl, self.secure);
        self.store.save(session).await.map_err(store_error)?;
        Ok(cookie)
    }

    /// Returns the user id stored in a live session.
    ///
    /// # Errors
    ///
    /// Returns `500` if the store fails.
    pub async fn user_id(&self, id: &SessionId) -> Result<Option<u64>, HttpError> {
        let Some(session) = self.store.load(id).await.map_err(store_error)? else {
            return Ok(None);
        };
        session.get(USER_KEY).map_err(store_error)
    }

    /// Ends a session (if any) and returns a `Set-Cookie` value that clears
    /// the cookie.
    ///
    /// # Errors
    ///
    /// Returns `500` if the store fails.
    pub async fn end(&self, id: Option<&SessionId>) -> Result<String, HttpError> {
        if let Some(id) = id {
            self.store.delete(id).await.map_err(store_error)?;
        }
        Ok(expired_session_cookie(COOKIE_NAME, self.secure))
    }
}

/// Reads the session id from the request's cookies.
#[must_use]
pub fn session_id(request: &Request) -> Option<SessionId> {
    request
        .headers()
        .get_all("cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|header| cookie_value(header, COOKIE_NAME))
        .and_then(SessionId::parse)
}

fn store_error(error: impl std::fmt::Display) -> HttpError {
    HttpError::internal("AUTH_SESSION_ERROR", error.to_string())
}

/// Handler parameter with the request's session id, if it sent one:
/// `#[decorator(SessionCookie)] session: Option<SessionId>`.
#[derive(Default)]
pub struct SessionCookie;

impl SessionCookie {
    /// Creates the extractor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ParameterExtractor for SessionCookie {
    fn extract<'a>(&'a self, context: &'a mut RequestContext) -> ExtractFuture<'a> {
        let id = session_id(context.request());
        Box::pin(async move { Ok(Box::new(id) as ExtractedValue) })
    }

    fn description(&self) -> &'static str {
        "session cookie"
    }
}
