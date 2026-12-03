//! Authentication with passwords and server-side sessions (cookie based).
//!
//! Routes (all under `/auth`):
//!
//! - `POST /auth/register` — create an account (`{"email", "password"}`)
//! - `POST /auth/login` — check credentials and set the session cookie
//! - `POST /auth/logout` — end the session and clear the cookie
//! - `GET /auth/me` — the current user (requires the session cookie)
//!
//! Protect routes in other modules with `#[guard(Inject::<SessionGuard>::new())]`
//! and read the user with `#[decorator(CurrentPrincipal<Identity>)]`.
//! Sessions live in memory; swap in `RedisSessionStore` when you run more
//! than one instance (see `session_service.rs`).

use ironic::prelude::*;

pub mod auth_controller;
pub mod auth_service;
pub mod dto;
pub mod session_guard;
pub mod session_service;
pub mod users;

#[cfg(test)]
mod tests;

pub use auth_controller::AuthController;
pub use auth_service::AuthService;
pub use session_guard::SessionGuard;
pub use session_service::SessionService;
pub use users::UserRepository;

#[derive(Module)]
#[module(
    providers = [UserRepository, SessionService, AuthService, SessionGuard],
    controllers = [AuthController],
    exports = [AuthService, SessionService, SessionGuard],
)]
pub struct AuthModule;
