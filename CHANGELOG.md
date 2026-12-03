# Changelog

## [Unreleased]

### Fixed
- Release script no longer bumps third-party dependencies that share the old version, writes [X.Y.Z] changelog headers, and syncs every docs version reference on macOS

## [1.4.0] - 2026-12-03
### Added
- Authorization: composable Access rules, Authorize guard, AccessControl roles with inheritance and wildcard permissions, Identity principal, and request-aware RequirePolicy guards
- CurrentPrincipal and OptionalPrincipal handler parameters for reading the authenticated principal
- API-key authentication (api-keys feature) with SHA-256 hashed storage, scopes, expiry, and revocation
- IdempotencyInterceptor (idempotency feature) that replays responses for retried POST/PATCH requests, scoped per caller
- Cache::set_if_absent with atomic implementations for InMemoryCache and RedisCache
- In-process background JobQueue (jobs feature) with concurrency, retries with backoff, delays, timeouts, dead letters, and lifecycle start/drain
- Mailer trait with Email builder, InMemoryMailer, LogMailer (mailer feature), and SmtpMailer (mailer-smtp feature)
- Storage trait with LocalStorage and InMemoryStorage (storage feature) and path-traversal-safe keys
- TestApplicationBuilder::middleware for registering global middleware in tests
- Inject<T> wrapper to use DI providers as guards and interceptors, validated at startup like controller dependencies
- RequestContext::resolve for resolving providers from the request scope in guards, interceptors, middleware, and extractors
- Integration tests against real Redis and SMTP (Mailpit) with scripts/test-services.sh
- Ready-resource generators enable the ironic features they need in Cargo.toml
- CLI regression test that generates every component and ready resource into fresh projects and runs cargo test and clippy on them
### Fixed
- #[raw_body] and #[cookie] route parameter attributes were rejected by the routes macro
- #[decorator(...)] now accepts generic extractor types
- Controllers failed to compile when the openapi feature was disabled
- Build with --no-default-features failed under deny warnings
- RedisCache::set rejected TTLs under one second
- ironic generate module no longer declares controller, service, and repository files it does not create
- Ready-resource generators now register mod modules in main.rs, so generated projects compile
- ironic generate resource no longer emits gRPC or GraphQL scaffolds (for removed features) when Cargo.toml mentions grpc or graphql
- Service, repository, and provider generators no longer emit unused placeholder methods
### Changed
- Ready-resource generators (auth, auth-basic, auth-jwt, auth-oauth, email, file-upload) rebuilt on ironic's jwt, sessions, oauth, mailer-smtp, and storage features; each generated module compiles clean and ships passing tests
- ironic generate resource now scaffolds a working in-memory CRUD API (list, get, create, update, delete) with tests, so generated projects build without unused-code warnings
- rust-toolchain.toml no longer installs the rust-analyzer component, so editors use their bundled, matching rust-analyzer server
## [1.3.0]

### Features

- Core HTTP framework: modules, dependency injection, controllers, routes, middleware, guards, interceptors, and exception filters
- Configuration, structured logging, OpenAPI generation, and in-process testing utilities
- Optional data integrations: SQLx, SeaORM, Diesel, MongoDB, and Redis
- Optional application features: authentication, caching, scheduling, local events, WebSocket, SSE, HTTP client, and MCP
- Optional production tooling: validation, security middleware, compression, metrics, telemetry, resilience, static files, multipart uploads, and serverless deployment
