//! Request and response bodies.

use ironic::prelude::*;
use serde::{Deserialize, Serialize};

use super::users::User;

/// Email and password, for registration and login.
#[derive(Debug, Deserialize, Serialize, OpenApiSchema)]
pub struct Credentials {
    /// Account email.
    pub email: String,
    /// Plain-text password (sent over TLS, hashed before storage).
    pub password: String,
}

/// A user as returned by the API (no password hash).
#[derive(Debug, Deserialize, Serialize, OpenApiSchema)]
pub struct UserResponse {
    /// User id.
    pub id: u64,
    /// Email.
    pub email: String,
    /// Role names.
    pub roles: Vec<String>,
}

impl From<User> for UserResponse {
    fn from(user: User) -> Self {
        Self {
            id: user.id,
            email: user.email,
            roles: user.roles,
        }
    }
}
