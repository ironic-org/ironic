//! Signs and verifies JWT access tokens.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ironic::auth::jwt::{JwtService, driver::Algorithm};
use ironic::prelude::*;
use serde::{Deserialize, Serialize};

use super::users::User;

/// Secret used when `JWT_SECRET` is unset in debug builds. Never in release.
const DEV_SECRET: &str = "dev-only-insecure-jwt-secret-change-me";

/// Claims carried by an access token.
#[derive(Debug, Deserialize, Serialize)]
pub struct Claims {
    /// User id.
    pub sub: String,
    /// Role names at the time the token was issued.
    pub roles: Vec<String>,
    /// Issued-at, seconds since the Unix epoch.
    pub iat: u64,
    /// Expiry, seconds since the Unix epoch.
    pub exp: u64,
}

/// An issued access token.
#[derive(Debug, Deserialize, Serialize, OpenApiSchema)]
pub struct TokenResponse {
    /// The signed JWT; send it as `Authorization: Bearer <token>`.
    pub access_token: String,
    /// Always `Bearer`.
    pub token_type: String,
    /// Lifetime in seconds.
    pub expires_in: u64,
}

/// Issues and verifies access tokens.
pub struct TokenService {
    jwt: JwtService,
    ttl: Duration,
}

impl TokenService {
    /// Registers the service, configured from the environment.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::from_env())
    }

    /// Reads `JWT_SECRET` and `JWT_TTL_SECS` (default 900).
    ///
    /// # Panics
    ///
    /// Panics in release builds when `JWT_SECRET` is unset or shorter than
    /// 32 bytes.
    #[must_use]
    pub fn from_env() -> Self {
        let secret = match std::env::var("JWT_SECRET") {
            Ok(secret) => secret,
            Err(_) if cfg!(debug_assertions) => DEV_SECRET.to_owned(),
            Err(_) => panic!("JWT_SECRET must be set"),
        };
        assert!(
            cfg!(debug_assertions) || secret.len() >= 32,
            "JWT_SECRET must be at least 32 bytes"
        );
        let ttl = std::env::var("JWT_TTL_SECS")
            .ok()
            .and_then(|value| value.parse().ok())
            .unwrap_or(900);
        Self::new(secret.as_bytes(), Duration::from_secs(ttl))
    }

    /// Creates a service with an HS256 secret and token lifetime.
    #[must_use]
    pub fn new(secret: &[u8], ttl: Duration) -> Self {
        Self {
            jwt: JwtService::hmac(secret, Algorithm::HS256),
            ttl,
        }
    }

    /// Issues an access token for `user`.
    ///
    /// # Errors
    ///
    /// Returns `500` if signing fails.
    pub fn issue(&self, user: &User) -> Result<TokenResponse, HttpError> {
        let iat = now();
        let claims = Claims {
            sub: user.id.to_string(),
            roles: user.roles.clone(),
            iat,
            exp: iat + self.ttl.as_secs(),
        };
        let access_token = self.jwt.encode(&claims).map_err(|_| {
            HttpError::internal("AUTH_TOKEN_SIGNING_FAILED", "Could not issue token")
        })?;
        Ok(TokenResponse {
            access_token,
            token_type: "Bearer".to_owned(),
            expires_in: self.ttl.as_secs(),
        })
    }

    /// Verifies a token's signature and expiry.
    ///
    /// # Errors
    ///
    /// Returns `401 AUTH_INVALID_TOKEN` for a bad or expired token.
    pub fn verify(&self, token: &str) -> Result<Claims, HttpError> {
        self.jwt
            .decode::<Claims>(token)
            .map(|data| data.claims)
            .map_err(|_| {
                HttpError::unauthorized("AUTH_INVALID_TOKEN", "Token is invalid or expired")
            })
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs())
}
