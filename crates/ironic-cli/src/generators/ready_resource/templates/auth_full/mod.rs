//! Authentication: registration, password login, OAuth sign-in (GitHub,
//! Google), JWT access tokens, and roles.
//!
//! Routes (all under `/auth`):
//!
//! - `POST /auth/register` — create an account (`{"email", "password"}`)
//! - `POST /auth/login` — exchange credentials for a bearer token
//! - `GET /auth/me` — the current user (requires `Authorization: Bearer <token>`)
//! - `GET /auth/admin` — example of a role-protected route (`admin` only)
//! - `GET /auth/oauth/{provider}` — sign in with GitHub or Google
//! - `GET /auth/oauth/{provider}/callback` — finish sign-in, returns a bearer token
//!
//! Protect routes in other modules with `#[guard(Inject::<JwtGuard>::new())]`,
//! then add `#[guard(Authorize::<Identity>::new(Access::role("admin")))]` for
//! role checks. Set `JWT_SECRET` in production, and `GITHUB_CLIENT_ID`,
//! `GITHUB_CLIENT_SECRET`, `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, and
//! `OAUTH_REDIRECT_BASE` to enable OAuth providers.

use ironic::prelude::*;

pub mod auth_controller;
pub mod auth_service;
pub mod dto;
pub mod jwt_guard;
pub mod oauth_controller;
pub mod oauth_service;
pub mod roles;
pub mod token_service;
pub mod users;

#[cfg(test)]
mod oauth_tests;
#[cfg(test)]
mod tests;

pub use auth_controller::AuthController;
pub use auth_service::AuthService;
pub use jwt_guard::JwtGuard;
pub use oauth_controller::OAuthController;
pub use oauth_service::OAuthService;
pub use roles::Roles;
pub use token_service::TokenService;
pub use users::UserRepository;

#[derive(Module)]
#[module(
    providers = [UserRepository, Roles, TokenService, AuthService, JwtGuard, OAuthService],
    controllers = [AuthController, OAuthController],
    exports = [AuthService, Roles, TokenService, JwtGuard],
)]
pub struct AuthModule;
