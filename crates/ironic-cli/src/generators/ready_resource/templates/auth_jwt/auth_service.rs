//! Registration and login.

use std::sync::Arc;

use ironic::auth::{hash_password, verify_password};
use ironic::prelude::*;

use super::{
    dto::{Credentials, UserResponse},
    roles::DEFAULT_ROLE,
    token_service::TokenResponse,
    token_service::TokenService,
    users::UserRepository,
};

/// Minimum password length.
pub const MIN_PASSWORD_LEN: usize = 8;

/// Creates accounts and checks credentials.
#[derive(Injectable)]
pub struct AuthService {
    users: Arc<UserRepository>,
    tokens: Arc<TokenService>,
}

impl AuthService {
    /// Creates an account with the default role.
    ///
    /// # Errors
    ///
    /// `400 AUTH_INVALID_INPUT` for a malformed email or short password,
    /// `409 AUTH_EMAIL_TAKEN` if the email is registered.
    pub fn register(&self, input: &Credentials) -> Result<UserResponse, HttpError> {
        let email = normalize_email(&input.email)?;
        if input.password.chars().count() < MIN_PASSWORD_LEN {
            return Err(HttpError::bad_request(
                "AUTH_INVALID_INPUT",
                format!("Password must be at least {MIN_PASSWORD_LEN} characters"),
            ));
        }
        let hash = hash_password(input.password.as_bytes())
            .map_err(|_| HttpError::internal("AUTH_HASH_FAILED", "Could not store password"))?;
        self.users
            .insert(&email, hash, vec![DEFAULT_ROLE.to_owned()])
            .map(UserResponse::from)
            .map_err(|_| {
                HttpError::new(
                    ironic::HttpStatus::CONFLICT,
                    "AUTH_EMAIL_TAKEN",
                    "Email is already registered",
                )
            })
    }

    /// Checks credentials and issues an access token.
    ///
    /// # Errors
    ///
    /// `401 AUTH_INVALID_CREDENTIALS` for an unknown email or wrong
    /// password (the same error for both, so emails cannot be probed).
    pub fn login(&self, input: &Credentials) -> Result<TokenResponse, HttpError> {
        let invalid = || {
            HttpError::unauthorized("AUTH_INVALID_CREDENTIALS", "Email or password is incorrect")
        };
        let email = normalize_email(&input.email).map_err(|_| invalid())?;
        let user = self.users.find_by_email(&email).ok_or_else(invalid)?;
        if !verify_password(input.password.as_bytes(), &user.password_hash).unwrap_or(false) {
            return Err(invalid());
        }
        self.tokens.issue(&user)
    }

    /// Loads a user by the id in a token's `sub` claim.
    ///
    /// # Errors
    ///
    /// `401 AUTH_INVALID_TOKEN` if the user no longer exists.
    pub fn profile(&self, subject: &str) -> Result<UserResponse, HttpError> {
        subject
            .parse()
            .ok()
            .and_then(|id| self.users.find_by_id(id))
            .map(UserResponse::from)
            .ok_or_else(|| HttpError::unauthorized("AUTH_INVALID_TOKEN", "User no longer exists"))
    }
}

fn normalize_email(email: &str) -> Result<String, HttpError> {
    let email = email.trim().to_lowercase();
    let valid = email.len() <= 254
        && email
            .split_once('@')
            .is_some_and(|(local, domain)| !local.is_empty() && domain.contains('.'));
    if valid {
        Ok(email)
    } else {
        Err(HttpError::bad_request(
            "AUTH_INVALID_INPUT",
            "Email is not valid",
        ))
    }
}
