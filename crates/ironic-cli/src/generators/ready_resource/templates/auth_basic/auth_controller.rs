//! HTTP routes for authentication.

use std::sync::Arc;

use ironic::auth::sessions::SessionId;
use ironic::auth::{CurrentPrincipal, Identity, Principal};
use ironic::prelude::*;
use ironic::{HeaderValue, HttpStatus, Response};

use super::{
    auth_service::AuthService,
    dto::{Credentials, UserResponse},
    session_guard::SessionGuard,
    session_service::{SessionCookie, SessionService},
};

/// `/auth` routes.
#[controller("/auth")]
#[derive(Injectable)]
pub struct AuthController {
    auth: Arc<AuthService>,
    sessions: Arc<SessionService>,
}

#[routes]
impl AuthController {
    /// Creates an account.
    #[post("/register")]
    async fn register(&self, #[body] input: Credentials) -> Result<Json<UserResponse>, HttpError> {
        self.auth.register(&input).map(Json)
    }

    /// Checks credentials and starts a session.
    #[post("/login")]
    async fn login(&self, #[body] input: Credentials) -> Result<Response, HttpError> {
        let user = self.auth.authenticate(&input)?;
        let cookie = self.sessions.start(user.id).await?;
        with_cookie(
            Response::json(HttpStatus::OK, &UserResponse::from(user))?,
            &cookie,
        )
    }

    /// Ends the session.
    #[post("/logout")]
    async fn logout(
        &self,
        #[decorator(SessionCookie)] session: Option<SessionId>,
    ) -> Result<Response, HttpError> {
        let cookie = self.sessions.end(session.as_ref()).await?;
        with_cookie(Response::empty(HttpStatus::NO_CONTENT), &cookie)
    }

    /// Returns the current user.
    #[get("/me")]
    #[guard(Inject::<SessionGuard>::new())]
    async fn me(
        &self,
        #[decorator(CurrentPrincipal<Identity>)] user: Identity,
    ) -> Result<Json<UserResponse>, HttpError> {
        self.auth.profile(user.subject()).map(Json)
    }
}

fn with_cookie(mut response: Response, cookie: &str) -> Result<Response, HttpError> {
    let value = HeaderValue::from_str(cookie)
        .map_err(|_| HttpError::internal("AUTH_SESSION_ERROR", "Invalid cookie"))?;
    response.headers_mut().append("set-cookie", value);
    Ok(response)
}
