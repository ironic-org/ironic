//! Role-based and policy-based authorization.
//!
//! This module builds on [`Principal`] and [`Authorizable`]:
//!
//! - [`Access`] composes role and permission requirements with `any`/`all`.
//! - [`Authorize`] is a guard that evaluates an [`Access`] expression.
//! - [`AccessControl`] defines roles, their permissions, and role inheritance,
//!   and turns a subject plus role names into an [`Identity`].
//! - [`Policy`] and [`RequirePolicy`] check rules that depend on the request,
//!   such as "a user may only read their own profile".
//!
//! Permissions support wildcards: `posts:*` grants every permission that starts
//! with `posts:`, and `*` grants everything.

use std::{
    collections::{BTreeMap, BTreeSet},
    future::Future,
    marker::PhantomData,
    pin::Pin,
    sync::Arc,
};

use crate::{Guard, GuardDecision, GuardFuture, HttpError, RequestContext};

use super::{AuthContext, Authorizable, Principal};

/// Returns whether a granted permission satisfies a required permission.
///
/// `*` matches everything. A granted value ending in `:*` matches any required
/// permission that starts with the text before the `*`. Anything else must match
/// exactly.
///
/// ```rust
/// use ironic::auth::permission_matches;
///
/// assert!(permission_matches("posts:*", "posts:delete"));
/// assert!(permission_matches("*", "billing:refund"));
/// assert!(!permission_matches("posts:read", "posts:write"));
/// ```
#[must_use]
pub fn permission_matches(granted: &str, required: &str) -> bool {
    if granted == "*" || granted == required {
        return true;
    }
    granted
        .strip_suffix('*')
        .is_some_and(|prefix| prefix.ends_with(':') && required.starts_with(prefix))
}

/// A composable role and permission requirement.
///
/// ```rust
/// use ironic::auth::Access;
///
/// // An admin, or anyone who can both read and export reports.
/// let access = Access::role("admin")
///     .or(Access::all_permissions(["reports:read", "reports:export"]));
/// # let _ = access;
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Access {
    /// The principal must have this role.
    Role(String),
    /// The principal must have this permission.
    Permission(String),
    /// At least one requirement must hold. An empty list never holds.
    Any(Vec<Access>),
    /// Every requirement must hold. An empty list always holds.
    All(Vec<Access>),
}

impl Access {
    /// Requires one role.
    #[must_use]
    pub fn role(role: impl Into<String>) -> Self {
        Self::Role(role.into())
    }

    /// Requires one permission.
    #[must_use]
    pub fn permission(permission: impl Into<String>) -> Self {
        Self::Permission(permission.into())
    }

    /// Requires at least one of `roles`.
    #[must_use]
    pub fn any_role<I, S>(roles: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Any(roles.into_iter().map(Self::role).collect())
    }

    /// Requires every one of `roles`.
    #[must_use]
    pub fn all_roles<I, S>(roles: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::All(roles.into_iter().map(Self::role).collect())
    }

    /// Requires at least one of `permissions`.
    #[must_use]
    pub fn any_permission<I, S>(permissions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::Any(permissions.into_iter().map(Self::permission).collect())
    }

    /// Requires every one of `permissions`.
    #[must_use]
    pub fn all_permissions<I, S>(permissions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::All(permissions.into_iter().map(Self::permission).collect())
    }

    /// Requires both `self` and `other`.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        match self {
            Self::All(mut items) => {
                items.push(other);
                Self::All(items)
            }
            first => Self::All(vec![first, other]),
        }
    }

    /// Requires `self` or `other`.
    #[must_use]
    pub fn or(self, other: Self) -> Self {
        match self {
            Self::Any(mut items) => {
                items.push(other);
                Self::Any(items)
            }
            first => Self::Any(vec![first, other]),
        }
    }

    /// Evaluates this requirement against a principal.
    #[must_use]
    pub fn is_satisfied_by<P: Authorizable + ?Sized>(&self, principal: &P) -> bool {
        match self {
            Self::Role(role) => principal.has_role(role),
            Self::Permission(permission) => principal.has_permission(permission),
            Self::Any(items) => items.iter().any(|item| item.is_satisfied_by(principal)),
            Self::All(items) => items.iter().all(|item| item.is_satisfied_by(principal)),
        }
    }
}

fn authentication_required() -> HttpError {
    HttpError::unauthorized("IRONIC_AUTH_REQUIRED", "Authentication is required")
}

fn access_denied() -> HttpError {
    HttpError::forbidden(
        "IRONIC_AUTH_ACCESS_DENIED",
        "The authenticated principal lacks the required access",
    )
}

/// Guard that evaluates an [`Access`] expression for principal type `P`.
///
/// Anonymous requests get `401 IRONIC_AUTH_REQUIRED`; authenticated requests
/// that do not meet the requirement get `403 IRONIC_AUTH_ACCESS_DENIED`.
///
/// ```rust,ignore
/// #[get("/reports")]
/// #[guard(Authorize::<User>::new(Access::any_role(["admin", "analyst"])))]
/// async fn reports(&self) -> Result<Json<Vec<Report>>, HttpError> { /* ... */ }
/// ```
#[derive(Clone, Debug)]
pub struct Authorize<P> {
    access: Access,
    marker: PhantomData<fn() -> P>,
}

impl<P> Authorize<P> {
    /// Creates a guard for `access`.
    #[must_use]
    pub const fn new(access: Access) -> Self {
        Self {
            access,
            marker: PhantomData,
        }
    }

    /// Shorthand for `Authorize::new(Access::any_role(roles))`.
    #[must_use]
    pub fn any_role<I, S>(roles: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(Access::any_role(roles))
    }

    /// Shorthand for `Authorize::new(Access::all_permissions(permissions))`.
    #[must_use]
    pub fn all_permissions<I, S>(permissions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self::new(Access::all_permissions(permissions))
    }

    /// Returns the requirement this guard enforces.
    #[must_use]
    pub const fn access(&self) -> &Access {
        &self.access
    }
}

impl<P: Authorizable> Guard for Authorize<P> {
    fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
        let decision = context
            .extension::<AuthContext<P>>()
            .and_then(AuthContext::principal)
            .map(|principal| self.access.is_satisfied_by(principal));
        Box::pin(async move {
            match decision {
                Some(true) => Ok(GuardDecision::Allow),
                Some(false) => Err(access_denied()),
                None => Err(authentication_required()),
            }
        })
    }
}

/// An error in an [`AccessControl`] definition.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum AccessControlError {
    /// A role inherits from a role that was never defined.
    #[error("IRONIC_ACL_UNKNOWN_PARENT: role `{role}` inherits unknown role `{parent}`")]
    UnknownParent {
        /// The role that declares the inheritance.
        role: String,
        /// The missing parent role.
        parent: String,
    },
    /// Role inheritance forms a cycle.
    #[error("IRONIC_ACL_CYCLE: role inheritance cycle through `{0}`")]
    Cycle(String),
}

#[derive(Clone, Debug, Default)]
struct RoleDefinition {
    permissions: BTreeSet<String>,
    inherits: Vec<String>,
}

/// Builder for [`AccessControl`].
#[derive(Clone, Debug, Default)]
pub struct AccessControlBuilder {
    roles: BTreeMap<String, RoleDefinition>,
}

impl AccessControlBuilder {
    /// Defines `role` with its own `permissions`. Calling it again for the same
    /// role adds to its permissions.
    #[must_use]
    pub fn role<I, S>(mut self, role: impl Into<String>, permissions: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.roles
            .entry(role.into())
            .or_default()
            .permissions
            .extend(permissions.into_iter().map(Into::into));
        self
    }

    /// Makes `role` inherit every role and permission of `parents`.
    #[must_use]
    pub fn inherits<I, S>(mut self, role: impl Into<String>, parents: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.roles
            .entry(role.into())
            .or_default()
            .inherits
            .extend(parents.into_iter().map(Into::into));
        self
    }

    /// Validates the role graph and flattens inheritance.
    ///
    /// # Errors
    ///
    /// Returns [`AccessControlError`] when a parent role is undefined or the
    /// inheritance graph has a cycle.
    pub fn build(self) -> Result<AccessControl, AccessControlError> {
        for (role, definition) in &self.roles {
            if let Some(parent) = definition
                .inherits
                .iter()
                .find(|parent| !self.roles.contains_key(*parent))
            {
                return Err(AccessControlError::UnknownParent {
                    role: role.clone(),
                    parent: parent.clone(),
                });
            }
        }

        let mut resolved = BTreeMap::new();
        for role in self.roles.keys() {
            let mut implied = BTreeSet::new();
            let mut permissions = BTreeSet::new();
            let mut path = Vec::new();
            self.collect(role, &mut path, &mut implied, &mut permissions)?;
            resolved.insert(
                role.clone(),
                ResolvedRole {
                    implied,
                    permissions,
                },
            );
        }
        Ok(AccessControl {
            roles: Arc::new(resolved),
        })
    }

    fn collect(
        &self,
        role: &str,
        path: &mut Vec<String>,
        implied: &mut BTreeSet<String>,
        permissions: &mut BTreeSet<String>,
    ) -> Result<(), AccessControlError> {
        if path.iter().any(|seen| seen == role) {
            return Err(AccessControlError::Cycle(role.to_owned()));
        }
        if !implied.insert(role.to_owned()) {
            return Ok(());
        }
        let definition = &self.roles[role];
        permissions.extend(definition.permissions.iter().cloned());
        path.push(role.to_owned());
        for parent in &definition.inherits {
            self.collect(parent, path, implied, permissions)?;
        }
        path.pop();
        Ok(())
    }
}

#[derive(Clone, Debug)]
struct ResolvedRole {
    implied: BTreeSet<String>,
    permissions: BTreeSet<String>,
}

/// A validated role model: roles, their permissions, and role inheritance.
///
/// Build it once at startup and share it (it is cheap to clone).
///
/// ```rust
/// use ironic::auth::{AccessControl, Authorizable};
///
/// let acl = AccessControl::builder()
///     .role("viewer", ["posts:read"])
///     .role("editor", ["posts:write"])
///     .inherits("editor", ["viewer"])
///     .role("admin", ["*"])
///     .build()
///     .unwrap();
///
/// let editor = acl.identity("user-7", ["editor"]);
/// assert!(editor.has_role("viewer"));
/// assert!(editor.has_permission("posts:read"));
/// assert!(!editor.has_permission("users:delete"));
/// ```
#[derive(Clone, Debug, Default)]
pub struct AccessControl {
    roles: Arc<BTreeMap<String, ResolvedRole>>,
}

impl AccessControl {
    /// Starts an access-control definition.
    #[must_use]
    pub fn builder() -> AccessControlBuilder {
        AccessControlBuilder::default()
    }

    /// Returns `roles` plus every role they inherit. Unknown role names are kept
    /// as-is so that they still match exact role checks.
    #[must_use]
    pub fn expand_roles<I, S>(&self, roles: I) -> BTreeSet<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut expanded = BTreeSet::new();
        for role in roles {
            let role = role.as_ref();
            match self.roles.get(role) {
                Some(resolved) => expanded.extend(resolved.implied.iter().cloned()),
                None => {
                    expanded.insert(role.to_owned());
                }
            }
        }
        expanded
    }

    /// Returns every permission granted by `roles`, including inherited ones.
    #[must_use]
    pub fn permissions_for<I, S>(&self, roles: I) -> BTreeSet<String>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        roles
            .into_iter()
            .filter_map(|role| self.roles.get(role.as_ref()))
            .flat_map(|resolved| resolved.permissions.iter().cloned())
            .collect()
    }

    /// Builds an [`Identity`] for `subject` holding `roles`, with inherited roles
    /// and all permissions resolved.
    #[must_use]
    pub fn identity<I, S>(&self, subject: impl Into<String>, roles: I) -> Identity
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let roles: Vec<String> = roles.into_iter().map(|r| r.as_ref().to_owned()).collect();
        Identity {
            subject: subject.into(),
            permissions: self.permissions_for(&roles),
            roles: self.expand_roles(&roles),
        }
    }
}

/// A ready-made principal with a subject, roles, and permissions.
///
/// Use it when you do not need your own principal type. Build one with
/// [`AccessControl::identity`] so that inherited roles and permissions are
/// included, or with [`Identity::new`] for explicit values.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    subject: String,
    roles: BTreeSet<String>,
    permissions: BTreeSet<String>,
}

impl Identity {
    /// Creates an identity with explicit roles and permissions (no inheritance).
    #[must_use]
    pub fn new<R, P, S, T>(subject: impl Into<String>, roles: R, permissions: P) -> Self
    where
        R: IntoIterator<Item = S>,
        S: Into<String>,
        P: IntoIterator<Item = T>,
        T: Into<String>,
    {
        Self {
            subject: subject.into(),
            roles: roles.into_iter().map(Into::into).collect(),
            permissions: permissions.into_iter().map(Into::into).collect(),
        }
    }

    /// Returns the resolved roles.
    #[must_use]
    pub const fn roles(&self) -> &BTreeSet<String> {
        &self.roles
    }

    /// Returns the resolved permissions.
    #[must_use]
    pub const fn permissions(&self) -> &BTreeSet<String> {
        &self.permissions
    }
}

impl Principal for Identity {
    fn subject(&self) -> &str {
        &self.subject
    }
}

impl Authorizable for Identity {
    fn has_role(&self, role: &str) -> bool {
        self.roles.contains(role)
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.permissions
            .iter()
            .any(|granted| permission_matches(granted, permission))
    }
}

/// The asynchronous result of a [`Policy`] check.
pub type PolicyFuture<'a> = Pin<Box<dyn Future<Output = Result<bool, HttpError>> + Send + 'a>>;

/// A request-aware authorization rule for principal type `P`.
///
/// Return `Ok(true)` to allow, `Ok(false)` to deny with `403`, or an error to
/// fail the request with that error.
pub trait Policy<P>: Send + Sync + 'static {
    /// Checks whether `principal` may proceed with this request.
    fn check<'a>(&'a self, principal: &'a P, context: &'a RequestContext) -> PolicyFuture<'a>;
}

struct FnPolicy<F>(F);

impl<P, F> Policy<P> for FnPolicy<F>
where
    P: Send + Sync + 'static,
    F: Fn(&P, &RequestContext) -> bool + Send + Sync + 'static,
{
    fn check<'a>(&'a self, principal: &'a P, context: &'a RequestContext) -> PolicyFuture<'a> {
        let allowed = (self.0)(principal, context);
        Box::pin(async move { Ok(allowed) })
    }
}

/// Guard that runs a [`Policy`] for the authenticated principal of type `P`.
///
/// ```rust,ignore
/// // Users may read their own profile; admins may read any profile.
/// #[get("/:id")]
/// #[guard(RequirePolicy::<Identity>::from_fn(|user, ctx| {
///     user.has_role("admin")
///         || ctx.request().path_parameter("id") == Some(user.subject())
/// }))]
/// async fn profile(&self, #[param] id: String) -> Result<Json<Profile>, HttpError> { /* ... */ }
/// ```
pub struct RequirePolicy<P> {
    policy: Arc<dyn Policy<P>>,
}

impl<P> Clone for RequirePolicy<P> {
    fn clone(&self) -> Self {
        Self {
            policy: Arc::clone(&self.policy),
        }
    }
}

impl<P: Send + Sync + 'static> RequirePolicy<P> {
    /// Wraps a policy implementation.
    #[must_use]
    pub fn new(policy: impl Policy<P>) -> Self {
        Self {
            policy: Arc::new(policy),
        }
    }

    /// Wraps a synchronous closure as a policy.
    #[must_use]
    pub fn from_fn<F>(check: F) -> Self
    where
        F: Fn(&P, &RequestContext) -> bool + Send + Sync + 'static,
    {
        Self::new(FnPolicy(check))
    }
}

impl<P: Send + Sync + 'static> Guard for RequirePolicy<P> {
    fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
        Box::pin(async move {
            let Some(auth) = context.extension::<AuthContext<P>>().cloned() else {
                return Err(authentication_required());
            };
            let Some(principal) = auth.principal() else {
                return Err(authentication_required());
            };
            if self.policy.check(principal, context).await? {
                Ok(GuardDecision::Allow)
            } else {
                Err(access_denied())
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcard_permissions_match_by_prefix() {
        assert!(permission_matches("posts:*", "posts:read"));
        assert!(permission_matches("posts:*", "posts:comments:delete"));
        assert!(!permission_matches("posts:*", "postsx:read"));
        assert!(!permission_matches("post*", "posts:read"));
        assert!(permission_matches("*", "anything"));
    }

    #[test]
    fn access_expressions_compose() {
        let user = Identity::new("u", ["editor"], ["posts:read", "posts:write"]);
        assert!(Access::role("editor").is_satisfied_by(&user));
        assert!(Access::any_role(["admin", "editor"]).is_satisfied_by(&user));
        assert!(!Access::all_roles(["admin", "editor"]).is_satisfied_by(&user));
        assert!(Access::all_permissions(["posts:read", "posts:write"]).is_satisfied_by(&user));
        assert!(
            Access::role("admin")
                .or(Access::permission("posts:read"))
                .is_satisfied_by(&user)
        );
        assert!(
            !Access::role("editor")
                .and(Access::permission("users:delete"))
                .is_satisfied_by(&user)
        );
        assert!(!Access::Any(Vec::new()).is_satisfied_by(&user));
        assert!(Access::All(Vec::new()).is_satisfied_by(&user));
    }

    #[test]
    fn access_control_flattens_multi_level_inheritance() {
        let acl = AccessControl::builder()
            .role("viewer", ["posts:read"])
            .role("editor", ["posts:write"])
            .role("admin", ["users:*"])
            .inherits("editor", ["viewer"])
            .inherits("admin", ["editor"])
            .build()
            .unwrap();
        let admin = acl.identity("a", ["admin"]);
        assert!(admin.has_role("viewer"));
        assert!(admin.has_permission("posts:read"));
        assert!(admin.has_permission("users:delete"));
        let viewer = acl.identity("v", ["viewer"]);
        assert!(!viewer.has_role("editor"));
        assert!(!viewer.has_permission("posts:write"));
    }

    #[test]
    fn access_control_rejects_unknown_parents_and_cycles() {
        let unknown = AccessControl::builder()
            .role("editor", ["posts:write"])
            .inherits("editor", ["ghost"])
            .build();
        assert!(matches!(
            unknown,
            Err(AccessControlError::UnknownParent { .. })
        ));

        let cycle = AccessControl::builder()
            .role("a", ["x"])
            .role("b", ["y"])
            .inherits("a", ["b"])
            .inherits("b", ["a"])
            .build();
        assert!(matches!(cycle, Err(AccessControlError::Cycle(_))));
    }

    #[test]
    fn unknown_roles_are_kept_for_exact_matching() {
        let acl = AccessControl::builder()
            .role("viewer", ["r"])
            .build()
            .unwrap();
        let user = acl.identity("u", ["external"]);
        assert!(user.has_role("external"));
        assert!(user.permissions().is_empty());
    }
}
