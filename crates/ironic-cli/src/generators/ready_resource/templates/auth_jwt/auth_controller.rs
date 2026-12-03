//! HTTP routes for authentication.

use std::sync::Arc;

use ironic::auth::{Access, Authorize, CurrentPrincipal, Identity, Principal};
use ironic::prelude::*;

use super::{
    auth_service::AuthService,
    dto::{Credentials, UserResponse},
    jwt_guard::JwtGuard,
    token_service::TokenResponse,
};

/// `/auth` routes.
#[controller("/auth")]
#[derive(Injectable)]
pub struct AuthController {
    auth: Arc<AuthService>,
}

#[routes]
impl AuthController {
    /// Creates an account.
    #[post("/register")]
    async fn register(&self, #[body] input: Credentials) -> Result<Json<UserResponse>, HttpError> {
        self.auth.register(&input).map(Json)
    }

    /// Exchanges credentials for an access token.
    #[post("/login")]
    async fn login(&self, #[body] input: Credentials) -> Result<Json<TokenResponse>, HttpError> {
        self.auth.login(&input).map(Json)
    }

    /// Returns the current user.
    #[get("/me")]
    #[guard(Inject::<JwtGuard>::new())]
    async fn me(
        &self,
        #[decorator(CurrentPrincipal<Identity>)] user: Identity,
    ) -> Result<Json<UserResponse>, HttpError> {
        self.auth.profile(user.subject()).map(Json)
    }

    /// Example of a role-protected route.
    #[get("/admin")]
    #[guard(Inject::<JwtGuard>::new())]
    #[guard(Authorize::<Identity>::new(Access::role("admin")))]
    async fn admin(&self) -> Result<String, HttpError> {
        Ok("admin only".to_owned())
    }
}
