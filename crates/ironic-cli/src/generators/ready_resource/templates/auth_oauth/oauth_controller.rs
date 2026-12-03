//! HTTP routes for OAuth sign-in.

use std::sync::Arc;

use ironic::prelude::*;
use ironic::{HeaderValue, HttpStatus, Response};

use ironic::auth::sessions::SessionId;

use super::{
    oauth_service::{FlowCookie, OAuthCallback, OAuthProfile, OAuthService},
    oauth_sessions::{ProfileSessions, SessionCookie},
};

/// `/auth/oauth` routes.
#[controller("/auth/oauth")]
#[derive(Injectable)]
pub struct OAuthController {
    oauth: Arc<OAuthService>,
    sessions: Arc<ProfileSessions>,
}

#[routes]
impl OAuthController {
    /// The signed-in profile.
    #[get("/session")]
    async fn session(
        &self,
        #[decorator(SessionCookie)] session: Option<SessionId>,
    ) -> Result<Json<OAuthProfile>, HttpError> {
        let profile = match &session {
            Some(id) => self.sessions.profile(id).await?,
            None => None,
        };
        profile.map(Json).ok_or_else(|| {
            HttpError::unauthorized("IRONIC_AUTH_REQUIRED", "Authentication is required")
        })
    }

    /// Signs out.
    #[delete("/session")]
    async fn sign_out(
        &self,
        #[decorator(SessionCookie)] session: Option<SessionId>,
    ) -> Result<Response, HttpError> {
        let cookie = self.sessions.sign_out(session.as_ref()).await?;
        with_cookies(Response::empty(HttpStatus::NO_CONTENT), &[cookie])
    }

    /// Redirects to the provider's sign-in page.
    #[get("/:provider")]
    async fn start(&self, #[param] provider: String) -> Result<Response, HttpError> {
        let (url, cookie) = self.oauth.start(&provider).await?;
        let mut response = with_cookies(Response::empty(HttpStatus::FOUND), &[cookie])?;
        response
            .headers_mut()
            .insert("location", header_value(&url)?);
        Ok(response)
    }

    /// The provider redirects here after sign-in.
    #[get("/:provider/callback")]
    async fn callback(
        &self,
        #[param] provider: String,
        #[query] callback: OAuthCallback,
        #[decorator(FlowCookie)] flow: Option<SessionId>,
    ) -> Result<Response, HttpError> {
        let profile = self
            .oauth
            .finish(&provider, &callback, flow.as_ref())
            .await?;
        let session = self.sessions.sign_in(&profile).await?;
        with_cookies(
            Response::json(HttpStatus::OK, &profile)?,
            &[session, self.oauth.clear_flow_cookie()],
        )
    }
}

fn header_value(value: &str) -> Result<HeaderValue, HttpError> {
    HeaderValue::from_str(value)
        .map_err(|_| HttpError::internal("AUTH_SESSION_ERROR", "Invalid header value"))
}

fn with_cookies(mut response: Response, cookies: &[String]) -> Result<Response, HttpError> {
    for cookie in cookies {
        response
            .headers_mut()
            .append("set-cookie", header_value(cookie)?);
    }
    Ok(response)
}
