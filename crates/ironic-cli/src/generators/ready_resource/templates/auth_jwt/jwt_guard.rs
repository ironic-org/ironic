//! Authenticates bearer tokens.

use std::sync::Arc;

use ironic::auth::{AuthContext, bearer_token};
use ironic::prelude::*;

use super::{roles::Roles, token_service::TokenService};

/// Requires a valid bearer token and makes the caller's [`Identity`](ironic::auth::Identity)
/// available to later guards (`Authorize`) and to `CurrentPrincipal<Identity>`.
///
/// Use it with `#[guard(Inject::<JwtGuard>::new())]`.
#[derive(Injectable)]
pub struct JwtGuard {
    tokens: Arc<TokenService>,
    roles: Arc<Roles>,
}

impl Guard for JwtGuard {
    fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
        Box::pin(async move {
            let required =
                || HttpError::unauthorized("IRONIC_AUTH_REQUIRED", "Authentication is required");
            let token = bearer_token(context.request())
                .map_err(|_| required())?
                .ok_or_else(required)?;
            let claims = self.tokens.verify(token)?;
            let identity = self.roles.identity(claims.sub, &claims.roles);
            context.insert_extension(AuthContext::new(Some(identity)));
            Ok(GuardDecision::Allow)
        })
    }
}
