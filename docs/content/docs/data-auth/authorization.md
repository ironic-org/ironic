---
title: Authorization (RBAC & Policies)
description: Decide what an authenticated user may do — roles, permissions, role inheritance, wildcards, and request-aware policies.
---

# Authorization

[Authentication](/docs/data-auth/authentication) answers *who is calling*.
Authorization answers *what they may do*. Ironic's authorization works with any
principal type that implements `Authorizable`, so it fits JWT, sessions, API
keys, or your own scheme.

## What you'll learn

- Define roles, permissions, and role inheritance with `AccessControl`
- Protect routes with `Authorize` and composable `Access` rules
- Write request-aware rules with `RequirePolicy`
- Read the current user in a handler with `CurrentPrincipal`

Enable in `Cargo.toml`:

```toml
ironic = { features = ["auth"] }
```

---

## 1. Define your roles once

`AccessControl` holds your role model. Build it at startup; it validates the
graph (unknown parents and cycles are errors) and resolves inheritance up front.

```rust
use ironic::auth::AccessControl;

let acl = AccessControl::builder()
    .role("viewer", ["posts:read"])
    .role("editor", ["posts:write"])
    .inherits("editor", ["viewer"])          // editors can do everything viewers can
    .role("admin", ["posts:*", "users:*"])   // wildcards
    .inherits("admin", ["editor"])
    .build()?;
```

**Wildcards:** `posts:*` grants every permission starting with `posts:`
(`posts:read`, `posts:comments:delete`, …). `*` grants everything.

## 2. Turn a login into an `Identity`

`Identity` is a ready-made principal. `acl.identity(subject, roles)` expands
inherited roles and collects every permission, so guards only need to look it up.

```rust
use ironic::auth::{AuthError, AuthenticationFuture, Authenticator, Identity};
use ironic::Request;

struct JwtAuthenticator { acl: AccessControl, /* jwt: JwtService, … */ }

impl Authenticator<Identity> for JwtAuthenticator {
    fn authenticate<'a>(&'a self, request: &'a Request) -> AuthenticationFuture<'a, Identity> {
        Box::pin(async move {
            let Some(token) = ironic::auth::bearer_token(request)? else {
                return Ok(None); // anonymous; guards decide
            };
            let claims = decode_claims(token)
                .map_err(|_| AuthError::Unauthorized("invalid token".into()))?;
            Ok(Some(self.acl.identity(claims.sub, &claims.roles)))
        })
    }
}
```

Register it as global middleware:

```rust
Application::builder()
    .module(AppModule::definition())
    .middleware(AuthenticationMiddleware::new(JwtAuthenticator { acl }))
```

You can keep your own principal type instead: implement `Principal` and
`Authorizable` and use it everywhere `Identity` appears below.

## 3. Protect routes with `Authorize`

`Authorize::<P>` evaluates an `Access` rule:

```rust
use ironic::auth::{Access, Authorize, Identity};

#[routes]
impl PostsController {
    #[get]
    #[guard(Authorize::<Identity>::new(Access::permission("posts:read")))]
    async fn list(&self) -> Result<Json<Vec<Post>>, HttpError> { /* … */ }

    #[delete("/:id")]
    #[guard(Authorize::<Identity>::new(
        Access::role("admin").or(Access::all_permissions(["posts:write", "posts:delete"]))
    ))]
    async fn remove(&self, #[param] id: u64) -> Result<(), HttpError> { /* … */ }
}
```

Put `#[guard(...)]` on the controller to protect every route in it.

| Builder | Holds when the principal… |
|---|---|
| `Access::role("a")` | has role `a` |
| `Access::permission("p")` | has a permission matching `p` |
| `Access::any_role([..])` / `Access::any_permission([..])` | has at least one |
| `Access::all_roles([..])` / `Access::all_permissions([..])` | has all of them |
| `a.and(b)` / `a.or(b)` | both / either |

Responses:

| Request | Status | `code` |
|---|---|---|
| No principal (anonymous) | `401` | `IRONIC_AUTH_REQUIRED` |
| Principal lacks access | `403` | `IRONIC_AUTH_ACCESS_DENIED` |

The older `RequireAccess::<P>::role("admin")` / `::permission(..)` guards still
work; `Authorize` is the composable version.

## 4. Request-aware rules with policies

Some rules depend on the request: "users may only read their own profile".
Use `RequirePolicy`:

```rust
use ironic::auth::{Authorizable, Identity, Principal, RequirePolicy};

#[get("/users/:id/profile")]
#[guard(RequirePolicy::<Identity>::from_fn(|user, ctx| {
    user.has_role("admin") || ctx.request().path_parameter("id") == Some(user.subject())
}))]
async fn profile(&self, #[param] id: String) -> Result<Json<Profile>, HttpError> { /* … */ }
```

For async checks, implement the `Policy<P>` trait and pass it to
`RequirePolicy::new(...)`. Return `Ok(false)` to deny with `403`, or an
`HttpError` to fail with that error.

### Policies that need the database

For rules that need a repository ("is this user the post's author?"), write
the policy as a guard provider and use `Inject`, so the repository is injected:

```rust
#[derive(Injectable)]
struct PostAuthorOnly { posts: Arc<PostsRepository> }

impl Guard for PostAuthorOnly {
    fn can_activate<'a>(&'a self, ctx: &'a mut RequestContext) -> GuardFuture<'a> {
        Box::pin(async move {
            let user = ctx.extension::<AuthContext<Identity>>().cloned()
                .and_then(|auth| auth.principal().cloned())
                .ok_or_else(|| HttpError::unauthorized("IRONIC_AUTH_REQUIRED", "Authentication is required"))?;
            let id = ctx.request().path_parameter("id").unwrap_or_default();
            let author = self.posts.author_of(id).await?;
            Ok(if author.as_deref() == Some(user.subject()) || user.has_role("admin") {
                GuardDecision::Allow
            } else {
                GuardDecision::Deny
            })
        })
    }
}

#[delete("/posts/:id")]
#[guard(Inject::<PostAuthorOnly>::new())]
async fn delete(&self, #[param] id: u64) -> Result<(), HttpError> { /* … */ }
```

Register `PostAuthorOnly` in the module's `providers`. See
[Injectable guards](/docs/http-api/guards).

## 5. Read the current user in a handler

```rust
use ironic::auth::{CurrentPrincipal, Identity, OptionalPrincipal, Principal};

#[get("/me")]
async fn me(&self, #[decorator(CurrentPrincipal<Identity>)] user: Identity) -> Result<String, HttpError> {
    Ok(user.subject().to_owned())
}

#[get("/feed")]
async fn feed(&self, #[decorator(OptionalPrincipal<Identity>)] user: Option<Identity>) -> Result<String, HttpError> {
    Ok(match user { Some(u) => format!("feed for {}", u.subject()), None => "public feed".into() })
}
```

`CurrentPrincipal` returns `401 IRONIC_AUTH_REQUIRED` for anonymous requests.
The principal type must be `Clone`.

## Testing

Register the same middleware on the test application and send headers:

```rust
let app = TestApplication::builder::<AppModule>()
    .middleware(AuthenticationMiddleware::new(TestAuthenticator { acl }))
    .build()
    .await?;

app.get("/posts").send().await.assert_error("IRONIC_AUTH_REQUIRED");
app.get("/posts").header("x-user", "ann:viewer").send().await.assert_status(200);
```

See `tests/launch_features.rs` in the repository for a complete example.
