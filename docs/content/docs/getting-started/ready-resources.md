---
title: Ready Resources
description: Scaffold complete, tested modules in one command — authentication (passwords, JWT, roles, OAuth), email, and file uploads.
---

# Ready Resources

`ironic generate resource` gives you an empty CRUD skeleton. Ready resources
give you a working feature: an authentication module, email delivery, or
file uploads, with tests that pass right after you generate them.

They are built on Ironic's own features, so they need no extra crates. The
generator:

1. writes the module to `src/modules/<name>/`
2. registers it (`pub mod`, `mod modules;`, and `AppModule`'s `imports`)
3. enables the Ironic features it needs in `Cargo.toml` (and adds `serde`)

```bash
ironic generate ready-resource auth-jwt   # or: ironic g rr auth-jwt
cargo test
```

| Command | What you get | Ironic features |
|---------|--------------|-----------------|
| `ironic g rr auth` | Passwords, JWT, roles (RBAC), OAuth sign-in | `jwt`, `oauth`, `sessions` |
| `ironic g rr auth-jwt` | Passwords, JWT, roles | `jwt` |
| `ironic g rr auth-basic` | Passwords, cookie sessions | `sessions` |
| `ironic g rr auth-oauth` | GitHub and Google sign-in | `oauth`, `sessions` |
| `ironic g rr email` | SMTP delivery (logs in development), templates | `mailer-smtp` |
| `ironic g rr file-upload` | Upload, download, list, delete files | `storage` |

The auth variants all write to `src/modules/auth/`; pick one per project.
Generated code is yours: edit it freely. Running the generator again never
overwrites a file you changed.

---

## Auth with JWT (`auth-jwt`)

```
src/modules/auth/
├── mod.rs              AuthModule
├── auth_controller.rs  /auth routes
├── auth_service.rs     register, login (Argon2 password hashes)
├── token_service.rs    sign and verify JWTs
├── jwt_guard.rs        JwtGuard: bearer token → Identity
├── roles.rs            role model (AccessControl)
├── users.rs            UserRepository (in memory — replace with your database)
├── dto.rs              Credentials, UserResponse
└── tests.rs
```

| Method | Path | Auth | Description |
|--------|------|------|-------------|
| `POST` | `/auth/register` | — | Create an account: `{"email", "password"}` |
| `POST` | `/auth/login` | — | Returns `{"access_token", "token_type", "expires_in"}` |
| `GET` | `/auth/me` | Bearer | The current user |
| `GET` | `/auth/admin` | Bearer + `admin` role | Example role-protected route |

**Configure** with `JWT_SECRET` (at least 32 bytes; required in release
builds) and `JWT_TTL_SECS` (default 900).

**Protect your own routes** with the exported `JwtGuard`, then check roles
or permissions with [`Authorize`](/docs/data-auth/authorization):

```rust
use ironic::auth::{Access, Authorize, CurrentPrincipal, Identity, Principal};
use crate::modules::auth::JwtGuard;

#[get("/reports")]
#[guard(Inject::<JwtGuard>::new())]
#[guard(Authorize::<Identity>::new(Access::role("admin")))]
async fn reports(
    &self,
    #[decorator(CurrentPrincipal<Identity>)] user: Identity,
) -> Result<String, HttpError> {
    Ok(format!("reports for {}", user.subject()))
}
```

Import `AuthModule` in the module that uses `JwtGuard`. Roles live in
`roles.rs`: new accounts get `user`, and `admin` inherits everything `user`
can do.

Error codes: `AUTH_INVALID_INPUT` (400), `AUTH_EMAIL_TAKEN` (409),
`AUTH_INVALID_CREDENTIALS` (401, the same for an unknown email and a wrong
password), `AUTH_INVALID_TOKEN` (401), `IRONIC_AUTH_REQUIRED` (401),
`IRONIC_AUTH_ACCESS_DENIED` (403).

## Full auth (`auth`)

Everything in `auth-jwt`, plus OAuth sign-in:

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/auth/oauth/{provider}` | Redirects to GitHub or Google |
| `GET` | `/auth/oauth/{provider}/callback` | Finishes sign-in and returns an access token |

The callback finds the user with the provider's verified email, or creates
one. Accounts created this way have no password, so they cannot use
password login. Configure providers as described under `auth-oauth`.

## Sessions (`auth-basic`)

Passwords and server-side sessions instead of tokens:

| Method | Path | Description |
|--------|------|-------------|
| `POST` | `/auth/register` | Create an account |
| `POST` | `/auth/login` | Sets the `sid` cookie (`HttpOnly`, `SameSite=Lax`, `Secure` in release) |
| `POST` | `/auth/logout` | Ends the session and clears the cookie |
| `GET` | `/auth/me` | The current user (requires the cookie) |

Protect routes with `#[guard(Inject::<SessionGuard>::new())]`. Sessions are
stored in memory; when you run more than one instance, switch
`session_service.rs` to `RedisSessionStore`. `SESSION_TTL_SECS` sets the
lifetime (default one day).

## OAuth sign-in (`auth-oauth`)

| Method | Path | Description |
|--------|------|-------------|
| `GET` | `/auth/oauth/{provider}` | Redirects to the provider |
| `GET` | `/auth/oauth/{provider}/callback` | Finishes sign-in and sets the `sid` cookie |
| `GET` | `/auth/oauth/session` | The signed-in profile |
| `DELETE` | `/auth/oauth/session` | Signs out |

Set `GITHUB_CLIENT_ID` and `GITHUB_CLIENT_SECRET`, and/or `GOOGLE_CLIENT_ID`
and `GOOGLE_CLIENT_SECRET`. Providers without credentials are disabled
(`404 AUTH_OAUTH_UNKNOWN_PROVIDER`). Register the callback URL
`{OAUTH_REDIRECT_BASE}/auth/oauth/{provider}/callback` with the provider
(`OAUTH_REDIRECT_BASE` defaults to `http://localhost:3000`).

The flow uses PKCE and a one-time `state` stored server side, so a forged
or replayed callback fails with `400 AUTH_OAUTH_INVALID_STATE`. To add a
provider, call `OAuthService::with_provider` with its endpoints.

---

## Email (`email`)

```
src/modules/email/
├── mod.rs
├── email_service.rs     EmailService: SMTP or logging mailer
├── templates.rs         welcome(name) → subject, text, HTML
├── email_controller.rs  template preview
└── tests.rs
```

Inject `EmailService` and send from your own services:

```rust
self.email.send_welcome("ada@example.com", "Ada").await?;
```

| Variable | Meaning |
|----------|---------|
| `MAIL_FROM` | Sender, such as `Shop <no-reply@shop.example>` |
| `SMTP_HOST` | SMTP server. Unset: mail is only logged |
| `SMTP_PORT` | Port (default depends on security) |
| `SMTP_USERNAME`, `SMTP_PASSWORD` | Login |
| `SMTP_SECURITY` | `starttls` (default), `tls`, or `none` |

`GET /email/preview/welcome?name=Ada` renders a template in the browser.
There is deliberately no "send any email" route: a public endpoint like that
makes your server a spam relay. Template variables are HTML-escaped.

Tests swap in `InMemoryMailer` and check what was sent. See
[Email](/docs/modules/mailer) for the mailer API.

## File uploads (`file-upload`)

| Method | Path | Description |
|--------|------|-------------|
| `PUT` | `/files/{name}` | Upload the raw request body |
| `GET` | `/files/{name}` | Download (`Content-Disposition: attachment`) |
| `DELETE` | `/files/{name}` | Delete |
| `GET` | `/files` | List names |

Files are stored under `UPLOAD_DIR` (default `./var/uploads`), up to
`UPLOAD_MAX_BYTES` each (default 10 MiB; larger uploads get
`413 FILE_TOO_LARGE`). Unsafe names such as `..` are rejected with
`400 FILE_INVALID_NAME`.

These routes are public: add a guard (such as `JwtGuard`) before you deploy.
For S3 or another object store, implement the
[`Storage`](/docs/modules/storage) trait and pass it to `FileService::new`.
