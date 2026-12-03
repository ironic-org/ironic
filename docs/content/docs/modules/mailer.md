---
title: Email
description: Send email through SMTP in production and capture it in memory during tests.
---

# Email

Application code depends on the `Mailer` trait. Production uses `SmtpMailer`;
tests use `InMemoryMailer` and check what would have been sent; local
development can use `LogMailer`, which only logs a summary.

Enable in `Cargo.toml`:

```toml
ironic = { features = ["mailer"] }          # Mailer trait, InMemoryMailer, LogMailer
ironic = { features = ["mailer-smtp"] }     # + SmtpMailer (lettre, rustls)
```

## Building a message

```rust
use ironic::services::mailer::Email;

let email = Email::builder()
    .from("Shop <no-reply@shop.example>")
    .to("ada@example.com")
    .cc("orders@shop.example")
    .reply_to("support@shop.example")
    .subject("Your order shipped")
    .text("Order #42 is on its way.")
    .html("<p>Order <b>#42</b> is on its way.</p>")
    .build()?;
```

`build()` returns `IRONIC_MAIL_INVALID` when:

- there is no sender, or no recipient in `to`, `cc`, or `bcc`
- an address is malformed (`ada`, `ada@example`, `a b@example.com`, …)
- the subject contains a line break (this blocks header injection)
- there is neither a text nor an HTML body

With both text and HTML, the message is sent as `multipart/alternative`.

## Sending with SMTP

```rust
use ironic::services::mailer::{SmtpConfig, SmtpMailer, SmtpSecurity};
use ironic::SecretString;

let mailer = SmtpMailer::new(
    SmtpConfig::new("smtp.postmarkapp.com")
        .port(587)
        .security(SmtpSecurity::StartTls)    // default; `Tls` for port 465
        .credentials("api-user", SecretString::new(std::env::var("SMTP_PASSWORD")?)),
)?;
mailer.send(&email).await?;
```

`SmtpMailer` pools connections and connects on the first send. Delivery failures
return `IRONIC_MAIL_TRANSPORT`. `SmtpSecurity::None` sends in plain text; use it
only for local relays such as MailHog or Mailpit.

## Registering it

Register the mailer as a provider and depend on it. To swap implementations
without touching callers, register an `Arc<dyn Mailer>`:

```rust
let mailer: Arc<dyn Mailer> = if cfg!(debug_assertions) {
    Arc::new(LogMailer)
} else {
    Arc::new(SmtpMailer::new(smtp_config)?)
};
ModuleDefinition::builder::<MailModule>()
    .provider(ProviderDefinition::value(mailer))
    .export::<Arc<dyn Mailer>>()
```

Sending mail inside a request makes the client wait for SMTP. Send it from a
[background job](/docs/modules/background-jobs) instead.

## Testing

```rust
let mailer = InMemoryMailer::default();
// … run the code under test with `mailer` …
let sent = mailer.sent().await;
assert_eq!(sent.len(), 1);
assert_eq!(sent[0].to[0].address, "ada@example.com");
assert_eq!(mailer.last().await.unwrap().subject, "Your order shipped");
```
