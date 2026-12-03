//! OAuth sign-in that links provider accounts to users and issues JWTs.

use std::sync::Arc;

use ironic::auth::sessions::SessionId;
use ironic::prelude::*;
use ironic::{HeaderValue, HttpStatus, Response};

use super::{
    oauth_service::{FlowCookie, OAuthCallback, OAuthProfile, OAuthService},
    roles::DEFAULT_ROLE,
    token_service::{TokenResponse, TokenService},
    users::{User, UserRepository},
};

/// `/auth/oauth` routes.
#[controller("/auth/oauth")]
#[derive(Injectable)]
pub struct OAuthController {
    oauth: Arc<OAuthService>,
    users: Arc<UserRepository>,
    tokens: Arc<TokenService>,
}

#[routes]
impl OAuthController {
    /// Redirects to the provider's sign-in page.
    #[get("/:provider")]
    async fn start(&self, #[param] provider: String) -> Result<Response, HttpError> {
        let (url, cookie) = self.oauth.start(&provider).await?;
        let mut response = Response::empty(HttpStatus::FOUND);
        response
            .headers_mut()
            .insert("location", header_value(&url)?);
        response
            .headers_mut()
            .append("set-cookie", header_value(&cookie)?);
        Ok(response)
    }

    /// The provider redirects here; responds with an access token.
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
        let user = self.link_account(&profile)?;
        let token: TokenResponse = self.tokens.issue(&user)?;
        let mut response = Response::json(HttpStatus::OK, &token)?;
        response
            .headers_mut()
            .append("set-cookie", header_value(&self.oauth.clear_flow_cookie())?);
        Ok(response)
    }
}

impl OAuthController {
    /// Finds the user with the provider's (verified) email, or creates one.
    /// Accounts created here have no password, so they cannot use
    /// password login.
    fn link_account(&self, profile: &OAuthProfile) -> Result<User, HttpError> {
        let email = profile
            .email
            .as_deref()
            .map(|email| email.trim().to_lowercase())
            .ok_or_else(|| {
                HttpError::bad_request(
                    "AUTH_OAUTH_EMAIL_REQUIRED",
                    "The provider did not share a verified email",
                )
            })?;
        if let Some(user) = self.users.find_by_email(&email) {
            return Ok(user);
        }
        self.users
            .insert(&email, String::new(), vec![DEFAULT_ROLE.to_owned()])
            .or_else(|_| {
                self.users.find_by_email(&email).ok_or_else(|| {
                    HttpError::internal("AUTH_OAUTH_LINK_FAILED", "Could not link account")
                })
            })
    }
}

fn header_value(value: &str) -> Result<HeaderValue, HttpError> {
    HeaderValue::from_str(value)
        .map_err(|_| HttpError::internal("AUTH_SESSION_ERROR", "Invalid header value"))
}
