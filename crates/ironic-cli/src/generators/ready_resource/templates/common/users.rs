//! User records. The in-memory store keeps the module self-contained;
//! replace it with your database repository.

use std::sync::{PoisonError, RwLock};

/// A stored user account.
#[derive(Clone, Debug)]
pub struct User {
    /// Unique id.
    pub id: u64,
    /// Login email, stored lowercase.
    pub email: String,
    /// Argon2 password hash (never the password itself).
    pub password_hash: String,
    /// Role names.
    pub roles: Vec<String>,
}

/// The email address is already registered.
#[derive(Debug)]
pub struct EmailTaken;

/// Stores user accounts.
#[derive(Default)]
pub struct UserRepository {
    users: RwLock<Vec<User>>,
}

impl UserRepository {
    /// Registers the repository as a provider.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::default())
    }

    /// Inserts a user, or fails if the email is already taken.
    ///
    /// # Errors
    ///
    /// Returns [`EmailTaken`] when another account uses `email`.
    pub fn insert(
        &self,
        email: &str,
        password_hash: String,
        roles: Vec<String>,
    ) -> Result<User, EmailTaken> {
        let mut users = self.users.write().unwrap_or_else(PoisonError::into_inner);
        if users.iter().any(|user| user.email == email) {
            return Err(EmailTaken);
        }
        let user = User {
            id: users.len() as u64 + 1,
            email: email.to_owned(),
            password_hash,
            roles,
        };
        users.push(user.clone());
        Ok(user)
    }

    /// Finds a user by email.
    #[must_use]
    pub fn find_by_email(&self, email: &str) -> Option<User> {
        let users = self.users.read().unwrap_or_else(PoisonError::into_inner);
        users.iter().find(|user| user.email == email).cloned()
    }

    /// Finds a user by id.
    #[must_use]
    pub fn find_by_id(&self, id: u64) -> Option<User> {
        let users = self.users.read().unwrap_or_else(PoisonError::into_inner);
        users.iter().find(|user| user.id == id).cloned()
    }
}
