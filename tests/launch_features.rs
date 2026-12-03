//! End-to-end coverage for authorization, API keys, idempotency, background
//! jobs, mail, and storage. Every test drives real requests through the full
//! pipeline (global middleware, guards, interceptors, extractors, handlers) of
//! an in-process application built from macro-declared modules.

#![allow(clippy::unwrap_used, clippy::unused_async, missing_docs)]

// ── Authorization (RBAC + policies) ────────────────────────────────────────
#[cfg(feature = "auth")]
mod authorization {
    use ironic::auth::{
        Access, AccessControl, AuthError, AuthenticationFuture, AuthenticationMiddleware,
        Authenticator, Authorizable, Authorize, CurrentPrincipal, Identity, OptionalPrincipal,
        Principal, RequirePolicy,
    };
    use ironic::prelude::*;
    use ironic::{Request, TestApplication};

    /// Test authenticator: `x-user: <subject>:<role>,<role>` becomes an
    /// [`Identity`] with inherited roles and permissions resolved.
    struct HeaderAuthenticator {
        acl: AccessControl,
    }

    impl Authenticator<Identity> for HeaderAuthenticator {
        fn authenticate<'a>(&'a self, request: &'a Request) -> AuthenticationFuture<'a, Identity> {
            Box::pin(async move {
                let Some(value) = request.headers().get("x-user") else {
                    return Ok(None);
                };
                let value = value
                    .to_str()
                    .map_err(|_| AuthError::Unauthorized("bad header".into()))?;
                let (subject, roles) = value.split_once(':').unwrap_or((value, ""));
                let roles = roles.split(',').filter(|role| !role.is_empty());
                Ok(Some(self.acl.identity(subject, roles)))
            })
        }
    }

    fn acl() -> AccessControl {
        AccessControl::builder()
            .role("viewer", ["reports:read"])
            .role("analyst", ["reports:export"])
            .inherits("analyst", ["viewer"])
            .role("admin", ["reports:*", "users:*"])
            .inherits("admin", ["analyst"])
            .build()
            .unwrap()
    }

    #[controller("/reports")]
    #[derive(Injectable)]
    struct ReportsController;

    #[routes]
    impl ReportsController {
        #[get]
        #[guard(Authorize::<Identity>::new(Access::any_role(["analyst", "admin"])))]
        async fn list(&self) -> Result<&'static str, HttpError> {
            Ok("reports")
        }

        #[delete("/:id")]
        #[guard(Authorize::<Identity>::all_permissions(["reports:delete"]))]
        async fn remove(&self, #[param] id: u64) -> Result<String, HttpError> {
            Ok(format!("deleted {id}"))
        }

        #[get("/me")]
        async fn me(
            &self,
            #[decorator(CurrentPrincipal<Identity>)] user: Identity,
        ) -> Result<String, HttpError> {
            let roles: Vec<&str> = user.roles().iter().map(String::as_str).collect();
            Ok(format!("{}:{}", user.subject(), roles.join(",")))
        }

        #[get("/greeting")]
        async fn greeting(
            &self,
            #[decorator(OptionalPrincipal<Identity>)] user: Option<Identity>,
        ) -> Result<String, HttpError> {
            Ok(match user {
                Some(user) => format!("hello {}", user.subject()),
                None => "hello guest".to_owned(),
            })
        }

        #[get("/owners/:owner")]
        #[guard(RequirePolicy::<Identity>::from_fn(|user, ctx| {
            user.has_role("admin")
                || ctx.request().path_parameter("owner") == Some(user.subject())
        }))]
        async fn owned(&self, #[param] owner: String) -> Result<String, HttpError> {
            Ok(format!("reports of {owner}"))
        }
    }

    #[derive(Module)]
    #[module(controllers = [ReportsController])]
    struct AuthorizationModule;

    async fn app() -> TestApplication {
        TestApplication::builder::<AuthorizationModule>()
            .middleware(AuthenticationMiddleware::new(HeaderAuthenticator {
                acl: acl(),
            }))
            .build()
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn anonymous_requests_get_401_and_wrong_roles_get_403() {
        let app = app().await;

        let anonymous = app.get("/reports").send().await;
        anonymous.assert_status(401);
        anonymous.assert_error("IRONIC_AUTH_REQUIRED");

        let viewer = app
            .get("/reports")
            .header("x-user", "ann:viewer")
            .send()
            .await;
        viewer.assert_status(403);
        viewer.assert_error("IRONIC_AUTH_ACCESS_DENIED");

        let analyst = app
            .get("/reports")
            .header("x-user", "bo:analyst")
            .send()
            .await;
        analyst.assert_status(200);
        assert_eq!(analyst.body(), b"reports");
    }

    #[tokio::test]
    async fn inherited_roles_and_wildcard_permissions_are_enforced() {
        let app = app().await;

        // analyst inherits viewer, but has no delete permission.
        app.delete("/reports/7")
            .header("x-user", "bo:analyst")
            .send()
            .await
            .assert_status(403);

        // admin's `reports:*` grants `reports:delete`.
        let admin = app
            .delete("/reports/7")
            .header("x-user", "root:admin")
            .send()
            .await;
        admin.assert_status(200);
        assert_eq!(admin.body(), b"deleted 7");

        // admin inherits analyst and viewer.
        let me = app
            .get("/reports/me")
            .header("x-user", "root:admin")
            .send()
            .await;
        me.assert_status(200);
        assert_eq!(me.body(), b"root:admin,analyst,viewer");
    }

    #[tokio::test]
    async fn principals_are_injected_into_handlers() {
        let app = app().await;
        app.get("/reports/me")
            .send()
            .await
            .assert_error("IRONIC_AUTH_REQUIRED");

        let guest = app.get("/reports/greeting").send().await;
        assert_eq!(guest.body(), b"hello guest");
        let known = app
            .get("/reports/greeting")
            .header("x-user", "ann:viewer")
            .send()
            .await;
        assert_eq!(known.body(), b"hello ann");
    }

    #[tokio::test]
    async fn policies_see_the_request_and_the_principal() {
        let app = app().await;
        app.get("/reports/owners/ann")
            .header("x-user", "ann:viewer")
            .send()
            .await
            .assert_status(200);
        app.get("/reports/owners/bo")
            .header("x-user", "ann:viewer")
            .send()
            .await
            .assert_error("IRONIC_AUTH_ACCESS_DENIED");
        app.get("/reports/owners/bo")
            .header("x-user", "root:admin")
            .send()
            .await
            .assert_status(200);
        app.get("/reports/owners/bo")
            .send()
            .await
            .assert_status(401);
    }
}

// ── API keys ───────────────────────────────────────────────────────────────
#[cfg(feature = "api-keys")]
mod api_keys {
    use std::{
        sync::Arc,
        time::{Duration, SystemTime},
    };

    use ironic::TestApplication;
    use ironic::auth::api_keys::{
        ApiKeyAuthenticator, ApiKeyPrincipal, ApiKeyRecord, InMemoryApiKeyStore, generate_api_key,
    };
    use ironic::auth::{Access, AuthenticationMiddleware, Authorize, CurrentPrincipal, Principal};
    use ironic::prelude::*;

    #[controller("/api/reports")]
    #[derive(Injectable)]
    struct ApiReportsController;

    #[routes]
    impl ApiReportsController {
        #[get]
        #[guard(Authorize::<ApiKeyPrincipal>::new(Access::permission("reports:read")))]
        async fn list(
            &self,
            #[decorator(CurrentPrincipal<ApiKeyPrincipal>)] key: ApiKeyPrincipal,
        ) -> Result<String, HttpError> {
            Ok(format!("{} via {}", key.subject(), key.key_id()))
        }

        #[post]
        #[guard(Authorize::<ApiKeyPrincipal>::new(Access::permission("reports:write")))]
        async fn create(&self) -> Result<&'static str, HttpError> {
            Ok("created")
        }
    }

    #[derive(Module)]
    #[module(controllers = [ApiReportsController])]
    struct ApiKeyModule;

    struct Keys {
        reader: String,
        expired: String,
        store: Arc<InMemoryApiKeyStore>,
    }

    async fn setup() -> (TestApplication, Keys) {
        let store = Arc::new(InMemoryApiKeyStore::default());
        let reader = generate_api_key("test").unwrap();
        store
            .insert(
                &reader.hash,
                ApiKeyRecord::new("key-reader", "billing-service").scopes(["reports:read"]),
            )
            .await;
        let expired = generate_api_key("test").unwrap();
        store
            .insert(
                &expired.hash,
                ApiKeyRecord::new("key-old", "billing-service")
                    .scopes(["reports:*"])
                    .expires_at(SystemTime::now() - Duration::from_secs(1)),
            )
            .await;
        let app = TestApplication::builder::<ApiKeyModule>()
            .middleware(AuthenticationMiddleware::new(ApiKeyAuthenticator::new(
                Arc::clone(&store),
            )))
            .build()
            .await
            .unwrap();
        let keys = Keys {
            reader: reader.token.expose_secret().clone(),
            expired: expired.token.expose_secret().clone(),
            store,
        };
        (app, keys)
    }

    #[tokio::test]
    async fn valid_keys_authenticate_and_scopes_authorize() {
        let (app, keys) = setup().await;
        let ok = app
            .get("/api/reports")
            .header("x-api-key", &keys.reader)
            .send()
            .await;
        ok.assert_status(200);
        assert_eq!(ok.body(), b"billing-service via key-reader");

        let write = app
            .post("/api/reports")
            .header("x-api-key", &keys.reader)
            .send()
            .await;
        write.assert_status(403);
        write.assert_error("IRONIC_AUTH_ACCESS_DENIED");
    }

    #[tokio::test]
    async fn missing_unknown_expired_and_revoked_keys_are_rejected() {
        let (app, keys) = setup().await;

        let missing = app.get("/api/reports").send().await;
        missing.assert_status(401);
        missing.assert_error("IRONIC_AUTH_REQUIRED");

        let unknown = app
            .get("/api/reports")
            .header("x-api-key", "test_nope")
            .send()
            .await;
        unknown.assert_status(401);
        unknown.assert_error("IRONIC_AUTH_UNAUTHORIZED");

        app.get("/api/reports")
            .header("x-api-key", &keys.expired)
            .send()
            .await
            .assert_error("IRONIC_AUTH_UNAUTHORIZED");

        assert_eq!(keys.store.revoke("key-reader").await, 1);
        app.get("/api/reports")
            .header("x-api-key", &keys.reader)
            .send()
            .await
            .assert_status(401);
    }
}

// ── Idempotency keys ───────────────────────────────────────────────────────
#[cfg(feature = "idempotency")]
mod idempotency {
    use std::{
        sync::{
            Arc, LazyLock,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    use ironic::prelude::*;
    use ironic::services::cache::{Cache, InMemoryCache};
    use ironic::{HttpStatus, IDEMPOTENT_REPLAYED_HEADER, TestApplication};
    use serde::{Deserialize, Serialize};

    // Each test uses its own idempotency keys, so a shared cache is safe.
    static CACHE: LazyLock<Arc<dyn Cache>> = LazyLock::new(|| Arc::new(InMemoryCache::default()));

    fn interceptor() -> IdempotencyInterceptor {
        IdempotencyInterceptor::new(Arc::clone(&CACHE))
    }

    #[derive(Default)]
    struct Counter(AtomicU64);

    impl Counter {
        // `#[module(providers = [Counter])]` calls this.
        fn provider_definition() -> ironic::ProviderDefinition {
            ironic::ProviderDefinition::value(Self::default())
        }
    }

    #[derive(Debug, Deserialize, Serialize, garde::Validate)]
    struct Payment {
        #[garde(skip)]
        amount: u64,
    }

    #[derive(Debug, Deserialize, Serialize, PartialEq)]
    struct Receipt {
        id: u64,
        amount: u64,
    }

    #[controller("/payments")]
    #[interceptor(interceptor())]
    #[derive(Injectable)]
    struct PaymentsController {
        counter: Arc<Counter>,
    }

    #[routes]
    impl PaymentsController {
        #[post]
        async fn charge(&self, #[body] payment: Payment) -> Result<Response, HttpError> {
            let id = self.counter.0.fetch_add(1, Ordering::SeqCst) + 1;
            Response::json(
                HttpStatus::CREATED,
                &Receipt {
                    id,
                    amount: payment.amount,
                },
            )
        }

        #[post("/slow")]
        async fn slow(&self) -> Result<String, HttpError> {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let id = self.counter.0.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(format!("slow {id}"))
        }

        #[post("/flaky")]
        async fn flaky(&self) -> Result<String, HttpError> {
            let id = self.counter.0.fetch_add(1, Ordering::SeqCst) + 1;
            if id == 1 {
                Err(HttpError::internal("UPSTREAM_DOWN", "try again"))
            } else {
                Ok(format!("ok {id}"))
            }
        }

        #[get]
        async fn list(&self) -> Result<String, HttpError> {
            let id = self.counter.0.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(format!("list {id}"))
        }
    }

    #[derive(Module)]
    #[module(providers = [Counter], controllers = [PaymentsController])]
    struct PaymentsModule;

    async fn app() -> TestApplication {
        TestApplication::new::<PaymentsModule>().await.unwrap()
    }

    async fn calls(app: &TestApplication) -> u64 {
        app.resolve::<Counter>()
            .await
            .unwrap()
            .0
            .load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn retries_replay_the_first_response_without_rerunning_the_handler() {
        let app = app().await;
        let first = app
            .post("/payments")
            .header("idempotency-key", "replay-1")
            .json(&Payment { amount: 500 })
            .send()
            .await;
        first.assert_status(201);
        assert!(first.headers().get(IDEMPOTENT_REPLAYED_HEADER).is_none());

        let retry = app
            .post("/payments")
            .header("idempotency-key", "replay-1")
            .json(&Payment { amount: 500 })
            .send()
            .await;
        retry.assert_status(201);
        retry.assert_header(IDEMPOTENT_REPLAYED_HEADER, "true");
        retry.assert_header("content-type", "application/json");
        assert_eq!(
            retry.json::<Receipt>().unwrap(),
            first.json::<Receipt>().unwrap()
        );
        assert_eq!(calls(&app).await, 1);
    }

    #[tokio::test]
    async fn reusing_a_key_for_a_different_request_is_rejected() {
        let app = app().await;
        app.post("/payments")
            .header("idempotency-key", "mismatch-1")
            .json(&Payment { amount: 1 })
            .send()
            .await
            .assert_status(201);
        let other = app
            .post("/payments")
            .header("idempotency-key", "mismatch-1")
            .json(&Payment { amount: 2 })
            .send()
            .await;
        other.assert_status(422);
        other.assert_error("IRONIC_IDEMPOTENCY_KEY_MISMATCH");
        assert_eq!(calls(&app).await, 1);
    }

    #[tokio::test]
    async fn concurrent_duplicates_get_409_while_the_first_runs() {
        let app = app().await;
        let first = app
            .post("/payments/slow")
            .header("idempotency-key", "slow-1")
            .send();
        let second = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            app.post("/payments/slow")
                .header("idempotency-key", "slow-1")
                .send()
                .await
        };
        let (first, second) = tokio::join!(first, second);
        first.assert_status(200);
        second.assert_status(409);
        second.assert_error("IRONIC_IDEMPOTENCY_IN_PROGRESS");
        assert_eq!(calls(&app).await, 1);
    }

    #[tokio::test]
    async fn failed_requests_release_the_key_for_a_retry() {
        let app = app().await;
        let failed = app
            .post("/payments/flaky")
            .header("idempotency-key", "flaky-1")
            .send()
            .await;
        failed.assert_status(500);
        let retried = app
            .post("/payments/flaky")
            .header("idempotency-key", "flaky-1")
            .send()
            .await;
        retried.assert_status(200);
        assert_eq!(retried.body(), b"ok 2");
    }

    #[tokio::test]
    async fn keys_are_scoped_per_caller_and_optional_and_validated() {
        let app = app().await;
        for token in ["Bearer alice", "Bearer bob"] {
            app.post("/payments")
                .header("authorization", token)
                .header("idempotency-key", "shared-key")
                .json(&Payment { amount: 9 })
                .send()
                .await
                .assert_status(201);
        }
        assert_eq!(
            calls(&app).await,
            2,
            "different callers must not share keys"
        );

        // No key: the request is simply not deduplicated.
        for _ in 0..2 {
            app.post("/payments")
                .json(&Payment { amount: 9 })
                .send()
                .await
                .assert_status(201);
        }
        assert_eq!(calls(&app).await, 4);

        // GET is not covered by default.
        app.get("/payments")
            .header("idempotency-key", "get-1")
            .send()
            .await;
        let again = app
            .get("/payments")
            .header("idempotency-key", "get-1")
            .send()
            .await;
        assert!(again.headers().get(IDEMPOTENT_REPLAYED_HEADER).is_none());

        let too_long = "k".repeat(256);
        app.post("/payments")
            .header("idempotency-key", &too_long)
            .json(&Payment { amount: 9 })
            .send()
            .await
            .assert_error("IRONIC_IDEMPOTENCY_KEY_INVALID");
    }
}

// ── Background jobs + mailer + storage, wired as one application ───────────
#[cfg(all(feature = "jobs", feature = "mailer", feature = "storage"))]
mod jobs_mail_storage {
    use std::{sync::Arc, time::Duration};

    use ironic::prelude::*;
    use ironic::services::jobs::{JobQueueError, JobStats};
    use ironic::services::mailer::{Email, InMemoryMailer, Mailer};
    use ironic::services::storage::{LocalStorage, Storage};
    use ironic::{LifecycleDefinition, ModuleDefinition, ProviderDefinition, TestApplication};
    use serde::{Deserialize, Serialize};

    #[derive(Serialize, Deserialize)]
    struct SendWelcome {
        email: String,
    }

    impl Job for SendWelcome {
        const NAME: &'static str = "send-welcome";
    }

    #[derive(Deserialize, Serialize, garde::Validate)]
    struct Signup {
        #[garde(skip)]
        email: String,
    }

    #[controller("/accounts")]
    #[derive(Injectable)]
    struct AccountsController {
        jobs: Arc<JobQueue>,
        storage: Arc<LocalStorage>,
    }

    #[routes]
    impl AccountsController {
        #[post]
        async fn signup(&self, #[body] signup: Signup) -> Result<String, HttpError> {
            let id = self
                .jobs
                .enqueue(&SendWelcome {
                    email: signup.email,
                })
                .map_err(|error| HttpError::internal("ENQUEUE_FAILED", error.to_string()))?;
            Ok(format!("queued {id}"))
        }

        #[put("/avatars/:name")]
        async fn upload(
            &self,
            #[param] name: String,
            #[raw_body] bytes: Vec<u8>,
        ) -> Result<&'static str, HttpError> {
            self.storage
                .put(&format!("avatars/{name}"), bytes)
                .await
                .map_err(|error| HttpError::bad_request("STORAGE", error.to_string()))?;
            Ok("stored")
        }

        #[get("/avatars/:name")]
        async fn download(&self, #[param] name: String) -> Result<Response, HttpError> {
            match self
                .storage
                .get(&format!("avatars/{name}"))
                .await
                .map_err(|error| HttpError::bad_request("STORAGE", error.to_string()))?
            {
                Some(bytes) => Ok(Response::bytes(ironic::HttpStatus::OK, bytes)),
                None => Err(HttpError::not_found("AVATAR_NOT_FOUND", "no such avatar")),
            }
        }
    }

    struct AccountsModule;

    impl Module for AccountsModule {
        fn definition() -> ModuleDefinition {
            let mailer = InMemoryMailer::default();
            let queue = JobQueue::new(JobQueueConfig {
                shutdown_grace: Duration::from_secs(5),
                ..JobQueueConfig::default()
            });
            let job_mailer = mailer.clone();
            queue.register(move |job: SendWelcome, _ctx| {
                let mailer = job_mailer.clone();
                async move {
                    let email = Email::builder()
                        .from("App <no-reply@app.example>")
                        .to(job.email)
                        .subject("Welcome!")
                        .text("Thanks for signing up.")
                        .build()
                        .map_err(|error| JobError::permanent(error.to_string()))?;
                    mailer.send(&email).await?;
                    Ok(())
                }
            });
            let root = std::env::temp_dir().join(format!(
                "ironic-e2e-storage-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            ModuleDefinition::builder::<Self>()
                .provider(ProviderDefinition::value(mailer))
                .provider(ProviderDefinition::value(queue))
                .provider(ProviderDefinition::value(LocalStorage::new(root)))
                .controller(AccountsController::controller_definition())
                .lifecycle(
                    LifecycleDefinition::builder::<JobQueue>()
                        .application_bootstrap()
                        .application_shutdown()
                        .build(),
                )
                .build()
        }
    }

    #[tokio::test]
    async fn requests_enqueue_jobs_that_send_mail_and_shutdown_drains_the_queue() {
        let app = TestApplication::new::<AccountsModule>().await.unwrap();
        let queue = app.resolve::<JobQueue>().await.unwrap();
        let mailer = app.resolve::<InMemoryMailer>().await.unwrap();

        for email in ["ada@example.com", "grace@example.com"] {
            app.post("/accounts")
                .json(&Signup {
                    email: email.to_owned(),
                })
                .send()
                .await
                .assert_status(200);
        }
        // Workers were started by the application bootstrap hook.
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        let sent = mailer.sent().await;
        let mut recipients: Vec<&str> = sent.iter().map(|m| m.to[0].address.as_str()).collect();
        recipients.sort_unstable();
        assert_eq!(recipients, ["ada@example.com", "grace@example.com"]);
        assert_eq!(sent[0].subject, "Welcome!");
        assert_eq!(
            queue.stats(),
            JobStats {
                completed: 2,
                ..JobStats::default()
            }
        );

        // Invalid addresses fail permanently and land in the dead-letter list.
        app.post("/accounts")
            .json(&Signup {
                email: "not-an-email".to_owned(),
            })
            .send()
            .await
            .assert_status(200);
        assert!(queue.wait_idle(Duration::from_secs(5)).await);
        let dead = queue.dead_letters();
        assert_eq!(dead.len(), 1);
        assert_eq!(dead[0].attempts, 1);
        assert!(dead[0].error.contains("IRONIC_MAIL_INVALID"));

        // Application shutdown runs the queue's shutdown hook.
        app.shutdown().await.unwrap();
        assert_eq!(
            queue.enqueue(&SendWelcome {
                email: "late@example.com".into()
            }),
            Err(JobQueueError::ShuttingDown)
        );
    }

    #[tokio::test]
    async fn uploads_round_trip_through_local_storage_and_reject_traversal() {
        let app = TestApplication::new::<AccountsModule>().await.unwrap();
        app.put("/accounts/avatars/ada.png")
            .body(b"\x89PNG-bytes".to_vec())
            .send()
            .await
            .assert_status(200);
        let download = app.get("/accounts/avatars/ada.png").send().await;
        download.assert_status(200);
        assert_eq!(download.body(), b"\x89PNG-bytes");

        app.get("/accounts/avatars/missing.png")
            .send()
            .await
            .assert_error("AVATAR_NOT_FOUND");

        // `..` arrives percent-encoded in a single path segment.
        let traversal = app
            .put("/accounts/avatars/..")
            .body(b"x".to_vec())
            .send()
            .await;
        traversal.assert_status(400);

        let storage = app.resolve::<LocalStorage>().await.unwrap();
        assert_eq!(storage.list("").await.unwrap(), ["avatars/ada.png"]);
        let root = storage.root().to_path_buf();
        app.shutdown().await.unwrap();
        let _ = std::fs::remove_dir_all(root);
    }
}

// ── Built-in parameter attributes documented in http-api/cookie-raw-body ───
mod extractor_attributes {
    use ironic::TestApplication;
    use ironic::prelude::*;

    #[controller("/echo")]
    #[derive(Injectable)]
    struct EchoController;

    #[routes]
    impl EchoController {
        #[post("/raw")]
        async fn raw(&self, #[raw_body] body: Vec<u8>) -> Result<String, HttpError> {
            Ok(format!("{} bytes", body.len()))
        }

        #[get("/session")]
        async fn session(
            &self,
            #[cookie("session_id")] session: String,
        ) -> Result<String, HttpError> {
            Ok(format!("session {session}"))
        }
    }

    #[derive(Module)]
    #[module(controllers = [EchoController])]
    struct EchoModule;

    #[tokio::test]
    async fn raw_body_and_cookie_attributes_extract_values() {
        let app = TestApplication::new::<EchoModule>().await.unwrap();
        let raw = app
            .post("/echo/raw")
            .body(vec![0_u8, 1, 2, 255])
            .send()
            .await;
        assert_eq!(raw.body(), b"4 bytes");

        let session = app
            .get("/echo/session")
            .header("cookie", "theme=dark; session_id=abc123")
            .send()
            .await;
        assert_eq!(session.body(), b"session abc123");

        app.get("/echo/session").send().await.assert_status(400);
    }
}

// ── Guards and interceptors resolved from the DI container ─────────────────
mod injected_pipeline {
    use std::{
        collections::HashMap,
        sync::{
            Arc, Mutex,
            atomic::{AtomicU64, Ordering},
        },
    };

    use ironic::TestApplication;
    use ironic::prelude::*;

    /// A repository the guard needs: post id → author.
    struct PostsRepository {
        authors: HashMap<&'static str, &'static str>,
    }

    impl PostsRepository {
        fn provider_definition() -> ironic::ProviderDefinition {
            ironic::ProviderDefinition::value(Self {
                authors: HashMap::from([("1", "ann"), ("2", "bo")]),
            })
        }

        fn author_of(&self, id: &str) -> Option<&'static str> {
            self.authors.get(id).copied()
        }
    }

    /// Lets only the post's author through. Its dependency is injected.
    #[derive(Injectable)]
    struct PostOwnerGuard {
        posts: Arc<PostsRepository>,
    }

    impl Guard for PostOwnerGuard {
        fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
            Box::pin(async move {
                let user = context
                    .request()
                    .headers()
                    .get("x-user")
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                let id = context.request().path_parameter("id").unwrap_or_default();
                match self.posts.author_of(id) {
                    None => Err(HttpError::not_found("POST_NOT_FOUND", "no such post")),
                    Some(author) if author == user => Ok(GuardDecision::Allow),
                    Some(_) => Ok(GuardDecision::Deny),
                }
            })
        }
    }

    /// Records every handled request; the log is injected.
    #[derive(Default)]
    struct AuditLog(Mutex<Vec<String>>);

    impl AuditLog {
        fn provider_definition() -> ironic::ProviderDefinition {
            ironic::ProviderDefinition::value(Self::default())
        }
    }

    #[derive(Injectable)]
    struct AuditInterceptor {
        log: Arc<AuditLog>,
    }

    impl Interceptor for AuditInterceptor {
        fn intercept<'a>(
            &'a self,
            context: &'a mut RequestContext,
            next: InterceptorNext<'a>,
        ) -> PipelineFuture<'a> {
            Box::pin(async move {
                let path = context.request().uri().path().to_owned();
                let response = next.run(context).await;
                let status = response.as_ref().map_or(0, |r| r.status().as_u16());
                self.log.0.lock().unwrap().push(format!("{path} {status}"));
                response
            })
        }
    }

    /// Built once per request; shared by the guard and the controller.
    static NEXT_REQUEST: AtomicU64 = AtomicU64::new(1);

    struct RequestTag(u64);

    impl RequestTag {
        fn provider_definition() -> ironic::ProviderDefinition {
            ironic::ProviderDefinition::factory(ironic::Scope::Request, Vec::new(), |_| async {
                Ok(RequestTag(NEXT_REQUEST.fetch_add(1, Ordering::SeqCst)))
            })
        }
    }

    /// A plain (non-injected) guard that resolves from the request scope.
    struct TagHeaderGuard;

    impl Guard for TagHeaderGuard {
        fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
            Box::pin(async move {
                let tag = context.resolve::<RequestTag>().await?;
                let value = ironic::HeaderValue::from_str(&tag.0.to_string()).unwrap();
                context
                    .request_mut()
                    .headers_mut()
                    .insert("x-guard-tag", value);
                Ok(GuardDecision::Allow)
            })
        }
    }

    #[controller("/posts")]
    #[interceptor(Inject::<AuditInterceptor>::new())]
    #[derive(Injectable)]
    #[injectable(scope = "request")]
    struct PostsController {
        tag: Arc<RequestTag>,
    }

    #[routes]
    impl PostsController {
        #[delete("/:id")]
        #[guard(Inject::<PostOwnerGuard>::new())]
        async fn delete(&self, #[param] id: String) -> Result<String, HttpError> {
            Ok(format!("deleted {id}"))
        }

        #[get("/tag")]
        #[guard(TagHeaderGuard)]
        async fn tag(&self, #[header("x-guard-tag")] guard_tag: u64) -> Result<String, HttpError> {
            Ok(format!("{guard_tag}/{}", self.tag.0))
        }
    }

    #[derive(Module)]
    #[module(
        providers = [PostsRepository, PostOwnerGuard, AuditLog, AuditInterceptor, RequestTag],
        controllers = [PostsController]
    )]
    struct PostsModule;

    #[tokio::test]
    async fn injected_guards_use_their_dependencies() {
        let app = TestApplication::new::<PostsModule>().await.unwrap();
        let ok = app.delete("/posts/1").header("x-user", "ann").send().await;
        ok.assert_status(200);
        assert_eq!(ok.body(), b"deleted 1");

        let denied = app.delete("/posts/1").header("x-user", "bo").send().await;
        denied.assert_status(403);
        denied.assert_error("RF_HTTP_GUARD_DENIED");

        app.delete("/posts/9")
            .header("x-user", "ann")
            .send()
            .await
            .assert_error("POST_NOT_FOUND");
    }

    #[tokio::test]
    async fn injected_interceptors_use_their_dependencies() {
        let app = TestApplication::new::<PostsModule>().await.unwrap();
        app.delete("/posts/2").header("x-user", "bo").send().await;
        app.delete("/posts/2").header("x-user", "ann").send().await;
        let log = app.resolve::<AuditLog>().await.unwrap();
        // The guard runs before interceptors, so a denied request never reaches them.
        assert_eq!(*log.0.lock().unwrap(), ["/posts/2 200"]);
    }

    #[tokio::test]
    async fn guards_share_request_scoped_providers_with_the_controller() {
        let app = TestApplication::new::<PostsModule>().await.unwrap();
        let mut seen = Vec::new();
        for _ in 0..2 {
            let response = app.get("/posts/tag").send().await;
            response.assert_status(200);
            let body = String::from_utf8(response.body().to_vec()).unwrap();
            let (guard, controller) = body.split_once('/').unwrap();
            assert_eq!(
                guard, controller,
                "guard and controller must share one instance per request"
            );
            seen.push(guard.to_owned());
        }
        assert_ne!(
            seen[0], seen[1],
            "each request gets a fresh request-scoped instance"
        );
    }

    #[controller("/orphans")]
    #[derive(Injectable)]
    struct OrphanController;

    #[routes]
    impl OrphanController {
        #[get]
        #[guard(Inject::<PostOwnerGuard>::new())]
        async fn get(&self) -> Result<(), HttpError> {
            Ok(())
        }
    }

    #[derive(Module)]
    #[module(controllers = [OrphanController])]
    struct MissingGuardModule;

    #[tokio::test]
    async fn a_missing_guard_provider_fails_at_startup() {
        let Err(error) = TestApplication::new::<MissingGuardModule>().await else {
            panic!("startup should fail when an injected guard is not registered");
        };
        let message = error.to_string();
        assert!(message.contains("RF_MODULE_MISSING_PROVIDER"), "{message}");
        assert!(message.contains("PostOwnerGuard"), "{message}");
    }

    struct NeedsUnregistered;

    impl Guard for NeedsUnregistered {
        fn can_activate<'a>(&'a self, context: &'a mut RequestContext) -> GuardFuture<'a> {
            Box::pin(async move {
                context.resolve::<PostsRepository>().await?;
                Ok(GuardDecision::Allow)
            })
        }
    }

    #[controller("/unregistered")]
    #[derive(Injectable)]
    struct UnregisteredController;

    #[routes]
    impl UnregisteredController {
        #[get]
        #[guard(NeedsUnregistered)]
        async fn get(&self) -> Result<(), HttpError> {
            Ok(())
        }
    }

    #[derive(Module)]
    #[module(controllers = [UnregisteredController])]
    struct UnregisteredModule;

    #[tokio::test]
    async fn resolving_an_unregistered_provider_is_a_safe_500() {
        let app = TestApplication::new::<UnregisteredModule>().await.unwrap();
        let response = app.get("/unregistered").send().await;
        response.assert_status(500);
        response.assert_error("IRONIC_DI_RESOLUTION_FAILED");
        let body = String::from_utf8(response.body().to_vec()).unwrap();
        assert!(
            !body.contains("PostsRepository"),
            "type names must not leak: {body}"
        );
    }
}
