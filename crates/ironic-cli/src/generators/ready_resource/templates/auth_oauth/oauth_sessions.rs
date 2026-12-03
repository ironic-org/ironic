//! Signed-in sessions holding the provider profile.

use std::time::Duration;

use ironic::auth::sessions::{
    InMemorySessionStore, Session, SessionId, SessionStore, expired_session_cookie, session_cookie,
};
use ironic::prelude::*;
use ironic::{ExtractFuture, ExtractedValue, ParameterExtractor};

use super::oauth_service::{OAuthProfile, read_cookie};

/// Cookie of the signed-in session.
pub const SESSION_COOKIE: &str = "sid";
const SESSION_TTL: Duration = Duration::from_secs(86_400);

/// Stores who is signed in. Sessions live in memory; use
/// `RedisSessionStore` when you run more than one instance.
pub struct ProfileSessions {
    store: InMemorySessionStore,
    secure: bool,
}

impl ProfileSessions {
    /// Registers the session store.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self {
            store: InMemorySessionStore::default(),
            secure: !cfg!(debug_assertions),
        })
    }

    /// Stores a signed-in profile and returns the session `Set-Cookie` value.
    ///
    /// # Errors
    ///
    /// Returns `500` if the session cannot be stored.
    pub async fn sign_in(&self, profile: &OAuthProfile) -> Result<String, HttpError> {
        let mut session = Session::new(SESSION_TTL).map_err(internal)?;
        session.insert("profile", profile).map_err(internal)?;
        let cookie = session_cookie(SESSION_COOKIE, &session.id, SESSION_TTL, self.secure);
        self.store.save(session).await.map_err(internal)?;
        Ok(cookie)
    }

    /// Returns the profile of a signed-in session.
    ///
    /// # Errors
    ///
    /// Returns `500` if the store fails.
    pub async fn profile(&self, id: &SessionId) -> Result<Option<OAuthProfile>, HttpError> {
        match self.store.load(id).await.map_err(internal)? {
            Some(session) => session.get("profile").map_err(internal),
            None => Ok(None),
        }
    }

    /// Ends a session and returns a `Set-Cookie` value that clears it.
    ///
    /// # Errors
    ///
    /// Returns `500` if the store fails.
    pub async fn sign_out(&self, id: Option<&SessionId>) -> Result<String, HttpError> {
        if let Some(id) = id {
            self.store.delete(id).await.map_err(internal)?;
        }
        Ok(expired_session_cookie(SESSION_COOKIE, self.secure))
    }
}

/// Handler parameter with the session cookie, if present:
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
        let id = read_cookie(context.request(), SESSION_COOKIE);
        Box::pin(async move { Ok(Box::new(id) as ExtractedValue) })
    }

    fn description(&self) -> &'static str {
        "session cookie"
    }
}

fn internal(error: impl std::fmt::Display) -> HttpError {
    HttpError::internal("AUTH_SESSION_ERROR", error.to_string())
}
