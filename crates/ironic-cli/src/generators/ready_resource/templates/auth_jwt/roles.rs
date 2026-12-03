//! The role model: which permissions each role grants.

use ironic::auth::{AccessControl, Identity};

/// Role every new account gets.
pub const DEFAULT_ROLE: &str = "user";

/// Application roles and permissions. Edit [`Roles::access_control`] to
/// add your own.
pub struct Roles {
    acl: AccessControl,
}

impl Roles {
    /// Registers the role model as a provider.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self {
            acl: Self::access_control(),
        })
    }

    /// Builds the role graph. Admins inherit everything users can do.
    ///
    /// # Panics
    ///
    /// Panics if the role graph is invalid (unknown parent or a cycle).
    #[must_use]
    pub fn access_control() -> AccessControl {
        AccessControl::builder()
            .role(DEFAULT_ROLE, ["profile:read"])
            .role("admin", ["users:*"])
            .inherits("admin", [DEFAULT_ROLE])
            .build()
            .expect("role graph must be valid")
    }

    /// Expands roles into an [`Identity`] with every granted permission.
    #[must_use]
    pub fn identity(&self, subject: impl Into<String>, roles: &[String]) -> Identity {
        self.acl.identity(subject, roles)
    }
}
