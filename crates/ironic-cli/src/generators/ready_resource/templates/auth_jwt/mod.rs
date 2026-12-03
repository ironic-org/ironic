//! Authentication: registration, password login, JWT access tokens, and roles.
//!
//! Routes (all under `/auth`):
//!
//! - `POST /auth/register` — create an account (`{"email", "password"}`)
//! - `POST /auth/login` — exchange credentials for a bearer token
//! - `GET /auth/me` — the current user (requires `Authorization: Bearer <token>`)
//! - `GET /auth/admin` — example of a role-protected route (`admin` only)
//!
//! Protect routes in other modules with `#[guard(Inject::<JwtGuard>::new())]`,
//! then add `#[guard(Authorize::<Identity>::new(Access::role("admin")))]` for
//! role checks. Set `JWT_SECRET` in production.

use ironic::prelude::*;

pub mod auth_controller;
pub mod auth_service;
pub mod dto;
pub mod jwt_guard;
pub mod roles;
pub mod token_service;
pub mod users;

#[cfg(test)]
mod tests;

pub use auth_controller::AuthController;
pub use auth_service::AuthService;
pub use jwt_guard::JwtGuard;
pub use roles::Roles;
pub use token_service::TokenService;
pub use users::UserRepository;

#[derive(Module)]
#[module(
    providers = [UserRepository, Roles, TokenService, AuthService, JwtGuard],
    controllers = [AuthController],
    exports = [AuthService, Roles, TokenService, JwtGuard],
)]
pub struct AuthModule;
