//! Authenticates requests by their session cookie.

use std::sync::Arc;

use ironic::auth::{AuthContext, Identity};
use ironic::prelude::*;

use super::{
    session_service::{SessionService, session_id},
    users::UserRepository,
};

/// Requires a valid session and makes the caller's [`Identity`] available
/// to later guards and to `CurrentPrincipal<Identity>`.
///
/// Use it with `#[guard(Inject::<SessionGuard>::new())]`.
#[derive(Injectable)]
pub struct SessionGuard {
    sessions: Arc<SessionService>,
    users: Arc<UserRepository>,
}

impl Guard for SessionGuard {
    fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
        Box::pin(async move {
            let user = match session_id(context.request()) {
                Some(id) => self.sessions.user_id(&id).await?,
                None => None,
            }
            .and_then(|id| self.users.find_by_id(id))
            .ok_or_else(|| {
                HttpError::unauthorized("IRONIC_AUTH_REQUIRED", "Authentication is required")
            })?;
            let identity = Identity::new(user.id.to_string(), user.roles, Vec::<String>::new());
            context.insert_extension(AuthContext::new(Some(identity)));
            Ok(GuardDecision::Allow)
        })
    }
}
