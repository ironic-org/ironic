//! Integration tests against real services: Redis and an SMTP server (Mailpit).
//!
//! These are `#[ignore]`d so `cargo test` passes without services. Run them with:
//!
//! ```sh
//! ./scripts/test-services.sh test
//! ```
//!
//! or start the services yourself (`./scripts/test-services.sh up`), export the
//! variables it prints, and run
//! `cargo test --test service-integrations --features idempotency,redis,mailer-smtp -- --ignored`.

#![cfg(any(
    all(feature = "idempotency", feature = "redis"),
    feature = "mailer-smtp"
))]
#![allow(clippy::unwrap_used, clippy::unused_async, missing_docs)]

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| {
        panic!("{name} is not set; start services with ./scripts/test-services.sh up")
    })
}

fn unique(prefix: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{prefix}-{}-{nanos}", std::process::id())
}

// ── Redis: atomic locks and multi-instance idempotency ─────────────────────
#[cfg(all(feature = "idempotency", feature = "redis"))]
mod redis {
    use std::{
        sync::{
            Arc, OnceLock,
            atomic::{AtomicU64, Ordering},
        },
        time::Duration,
    };

    use ironic::integrations::redis::RedisConnection;
    use ironic::prelude::*;
    use ironic::services::cache::{Cache, RedisCache};
    use ironic::{IDEMPOTENT_REPLAYED_HEADER, TestApplication};

    use super::{env, unique};

    async fn cache() -> RedisCache {
        let connection = RedisConnection::connect(&env("IRONIC_TEST_REDIS_URL"))
            .await
            .expect("Redis is reachable");
        RedisCache::new(connection.manager()).with_prefix(unique("ironic-it"))
    }

    #[tokio::test]
    #[ignore = "requires Redis: ./scripts/test-services.sh test"]
    async fn set_if_absent_admits_exactly_one_of_many_concurrent_callers() {
        let cache = cache().await;
        let mut tasks = Vec::new();
        for i in 0..50_u8 {
            let cache = cache.clone();
            tasks.push(tokio::spawn(async move {
                cache
                    .set_if_absent("lock", vec![i], Some(Duration::from_secs(30)))
                    .await
                    .unwrap()
            }));
        }
        let mut winners = 0;
        for task in tasks {
            winners += usize::from(task.await.unwrap());
        }
        assert_eq!(winners, 1);
        assert!(cache.get("lock").await.unwrap().is_some());
    }

    #[tokio::test]
    #[ignore = "requires Redis: ./scripts/test-services.sh test"]
    async fn set_if_absent_respects_sub_second_ttls() {
        let cache = cache().await;
        assert!(
            cache
                .set_if_absent("ttl", b"a".to_vec(), Some(Duration::from_millis(150)))
                .await
                .unwrap()
        );
        assert!(
            !cache
                .set_if_absent("ttl", b"b".to_vec(), Some(Duration::from_millis(150)))
                .await
                .unwrap()
        );
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(cache.get("ttl").await.unwrap().is_none());
        assert!(
            cache
                .set_if_absent("ttl", b"c".to_vec(), None)
                .await
                .unwrap()
        );
        assert_eq!(cache.get("ttl").await.unwrap().unwrap(), b"c");
    }

    #[tokio::test]
    #[ignore = "requires Redis: ./scripts/test-services.sh test"]
    async fn set_accepts_sub_second_ttls_and_expires_them() {
        let cache = cache().await;
        cache
            .set("short", b"v".to_vec(), Some(Duration::from_millis(150)))
            .await
            .unwrap();
        assert_eq!(cache.get("short").await.unwrap().unwrap(), b"v");
        tokio::time::sleep(Duration::from_millis(400)).await;
        assert!(cache.get("short").await.unwrap().is_none());
    }

    // The interceptor is built when the controller is defined, so the shared
    // Redis cache is handed over through a static set by the test.
    static SHARED: OnceLock<Arc<dyn Cache>> = OnceLock::new();

    fn interceptor() -> IdempotencyInterceptor {
        IdempotencyInterceptor::new(Arc::clone(SHARED.get().expect("cache initialized")))
    }

    #[derive(Default)]
    struct Charges(AtomicU64);

    impl Charges {
        fn provider_definition() -> ironic::ProviderDefinition {
            ironic::ProviderDefinition::value(Self::default())
        }
    }

    #[controller("/charges")]
    #[interceptor(interceptor())]
    #[derive(Injectable)]
    struct ChargesController {
        charges: Arc<Charges>,
    }

    #[routes]
    impl ChargesController {
        #[post]
        async fn charge(&self) -> Result<String, HttpError> {
            tokio::time::sleep(Duration::from_millis(150)).await;
            let n = self.charges.0.fetch_add(1, Ordering::SeqCst) + 1;
            Ok(format!("charge #{n}"))
        }
    }

    #[derive(Module)]
    #[module(providers = [Charges], controllers = [ChargesController])]
    struct ChargesModule;

    async fn charges(app: &TestApplication) -> u64 {
        app.resolve::<Charges>()
            .await
            .unwrap()
            .0
            .load(Ordering::SeqCst)
    }

    #[tokio::test]
    #[ignore = "requires Redis: ./scripts/test-services.sh test"]
    async fn idempotency_holds_across_two_application_instances() {
        let shared: Arc<dyn Cache> = Arc::new(cache().await);
        let _ = SHARED.set(shared);

        // Two independent applications (separate containers and counters)
        // that share only Redis, like two pods behind a load balancer.
        let pod_a = TestApplication::new::<ChargesModule>().await.unwrap();
        let pod_b = TestApplication::new::<ChargesModule>().await.unwrap();

        // A retry that lands on the other pod while the first is running.
        let first = pod_a
            .post("/charges")
            .header("idempotency-key", "order-1")
            .send();
        let concurrent = async {
            tokio::time::sleep(Duration::from_millis(40)).await;
            pod_b
                .post("/charges")
                .header("idempotency-key", "order-1")
                .send()
                .await
        };
        let (first, concurrent) = tokio::join!(first, concurrent);
        first.assert_status(200);
        assert_eq!(first.body(), b"charge #1");
        concurrent.assert_status(409);
        concurrent.assert_error("IRONIC_IDEMPOTENCY_IN_PROGRESS");

        // A later retry on the other pod replays the stored response.
        let replay = pod_b
            .post("/charges")
            .header("idempotency-key", "order-1")
            .send()
            .await;
        replay.assert_status(200);
        replay.assert_header(IDEMPOTENT_REPLAYED_HEADER, "true");
        assert_eq!(replay.body(), b"charge #1");

        assert_eq!(charges(&pod_a).await, 1);
        assert_eq!(charges(&pod_b).await, 0, "pod B must never run the handler");
    }
}

// ── SMTP: real delivery through Mailpit ────────────────────────────────────
#[cfg(feature = "mailer-smtp")]
mod smtp {
    use ironic::services::mailer::{Email, Mailer, SmtpConfig, SmtpMailer, SmtpSecurity};
    use serde_json::Value;

    use super::{env, unique};

    fn mailpit(path: &str) -> Value {
        ureq::get(&format!("{}{path}", env("IRONIC_TEST_MAILPIT_URL")))
            .call()
            .unwrap()
            .body_mut()
            .read_json()
            .unwrap()
    }

    fn mailpit_raw(path: &str) -> String {
        ureq::get(&format!("{}{path}", env("IRONIC_TEST_MAILPIT_URL")))
            .call()
            .unwrap()
            .body_mut()
            .read_to_string()
            .unwrap()
    }

    fn find_by_subject(subject: &str) -> Value {
        for _ in 0..50 {
            let found = mailpit("/api/v1/messages")["messages"]
                .as_array()
                .unwrap()
                .iter()
                .find(|message| message["Subject"] == subject)
                .cloned();
            if let Some(message) = found {
                return message;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        panic!("Mailpit never received `{subject}`");
    }

    fn addresses(list: &Value) -> Vec<String> {
        list.as_array()
            .into_iter()
            .flatten()
            .map(|entry| entry["Address"].as_str().unwrap().to_owned())
            .collect()
    }

    fn mailer() -> SmtpMailer {
        let port: u16 = env("IRONIC_TEST_SMTP_PORT").parse().unwrap();
        SmtpMailer::new(
            SmtpConfig::new("127.0.0.1")
                .port(port)
                .security(SmtpSecurity::None),
        )
        .unwrap()
    }

    #[tokio::test]
    #[ignore = "requires Mailpit: ./scripts/test-services.sh test"]
    async fn smtp_delivers_multipart_mail_with_all_recipients() {
        let subject = unique("Order shipped ✓");
        let email = Email::builder()
            .from("Ironic Shop <shop@ironic.test>")
            .to("Ada Lovelace <ada@ironic.test>")
            .cc("orders@ironic.test")
            .bcc("audit@ironic.test")
            .reply_to("support@ironic.test")
            .subject(subject.clone())
            .text("Your order is on its way.")
            .html("<p>Your order is <b>on its way</b>.</p>")
            .build()
            .unwrap();
        mailer().send(&email).await.unwrap();

        let summary = find_by_subject(&subject);
        assert_eq!(summary["From"]["Address"], "shop@ironic.test");
        assert_eq!(summary["From"]["Name"], "Ironic Shop");
        assert_eq!(addresses(&summary["To"]), ["ada@ironic.test"]);
        assert_eq!(addresses(&summary["Cc"]), ["orders@ironic.test"]);
        assert_eq!(addresses(&summary["Bcc"]), ["audit@ironic.test"]);

        let id = summary["ID"].as_str().unwrap();
        let message = mailpit(&format!("/api/v1/message/{id}"));
        assert_eq!(
            message["Text"].as_str().unwrap().trim(),
            "Your order is on its way."
        );
        assert!(
            message["HTML"]
                .as_str()
                .unwrap()
                .contains("<b>on its way</b>")
        );
        assert_eq!(addresses(&message["ReplyTo"]), ["support@ironic.test"]);

        let raw = mailpit_raw(&format!("/api/v1/message/{id}/raw"));
        assert!(raw.contains("multipart/alternative"));
        assert!(
            !raw.to_ascii_lowercase().contains("\nbcc:"),
            "Bcc must not appear in the delivered headers"
        );
    }

    #[tokio::test]
    #[ignore = "requires Mailpit: ./scripts/test-services.sh test"]
    async fn smtp_reports_transport_errors_for_unreachable_servers() {
        // Port 9 (discard) is closed on localhost.
        let mailer = SmtpMailer::new(
            SmtpConfig::new("127.0.0.1")
                .port(9)
                .security(SmtpSecurity::None),
        )
        .unwrap();
        let email = Email::builder()
            .from("a@ironic.test")
            .to("b@ironic.test")
            .subject("unreachable")
            .text("x")
            .build()
            .unwrap();
        let error = mailer.send(&email).await.unwrap_err();
        assert!(
            error.to_string().starts_with("IRONIC_MAIL_TRANSPORT"),
            "{error}"
        );
    }
}
