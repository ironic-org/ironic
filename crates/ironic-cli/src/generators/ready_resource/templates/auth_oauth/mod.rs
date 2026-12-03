//! OAuth 2.0 sign-in with GitHub and Google (authorization code + PKCE).
//!
//! Routes (all under `/auth/oauth`):
//!
//! - `GET /auth/oauth/{provider}` — redirect to the provider
//! - `GET /auth/oauth/{provider}/callback` — finish sign-in, set the session cookie
//! - `GET /auth/oauth/session` — the signed-in profile
//! - `DELETE /auth/oauth/session` — sign out
//!
//! Configure with `GITHUB_CLIENT_ID`, `GITHUB_CLIENT_SECRET`,
//! `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, and `OAUTH_REDIRECT_BASE`.
//! Providers without credentials are disabled.

use ironic::prelude::*;

pub mod oauth_controller;
pub mod oauth_service;
pub mod oauth_sessions;

#[cfg(test)]
mod tests;

pub use oauth_controller::OAuthController;
pub use oauth_service::OAuthService;
pub use oauth_sessions::ProfileSessions;

#[derive(Module)]
#[module(
    providers = [OAuthService, ProfileSessions],
    controllers = [OAuthController],
    exports = [OAuthService, ProfileSessions],
)]
pub struct AuthModule;
