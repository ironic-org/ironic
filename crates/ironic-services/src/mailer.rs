//! Sending email through a swappable transport.
//!
//! Application code depends on `Arc<dyn Mailer>`. Production wires an
//! [`SmtpMailer`] (feature `mailer-smtp`); tests wire an [`InMemoryMailer`] and
//! assert on what was sent.
//!
//! ```rust
//! # async fn demo() -> Result<(), ironic::services::mailer::MailError> {
//! use ironic::services::mailer::{Email, InMemoryMailer, Mailer};
//!
//! let mailer = InMemoryMailer::default();
//! let email = Email::builder()
//!     .from("Shop <no-reply@shop.example>")
//!     .to("ada@example.com")
//!     .subject("Your order shipped")
//!     .text("Order #42 is on its way.")
//!     .build()?;
//! mailer.send(&email).await?;
//! assert_eq!(mailer.sent().await.len(), 1);
//! # Ok(()) }
//! ```

use std::{future::Future, pin::Pin, sync::Arc};

use tokio::sync::RwLock;

/// A boxed asynchronous mail operation.
pub type MailFuture<'a> = Pin<Box<dyn Future<Output = Result<(), MailError>> + Send + 'a>>;

/// A mail construction or delivery failure.
#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum MailError {
    /// The message is incomplete or has an invalid address.
    #[error("IRONIC_MAIL_INVALID: {0}")]
    Invalid(String),
    /// The transport could not deliver the message.
    #[error("IRONIC_MAIL_TRANSPORT: {0}")]
    Transport(String),
}

/// One email address, optionally with a display name.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mailbox {
    /// The display name, if any.
    pub name: Option<String>,
    /// The bare address, such as `ada@example.com`.
    pub address: String,
}

impl Mailbox {
    /// Parses `ada@example.com` or `Ada Lovelace <ada@example.com>`.
    ///
    /// The check is deliberately simple: one `@`, a non-empty local part, a
    /// domain containing a dot, and no whitespace or angle brackets in the
    /// address. Real deliverability is the transport's job.
    ///
    /// # Errors
    ///
    /// Returns [`MailError::Invalid`] when the address does not pass that check.
    pub fn parse(input: &str) -> Result<Self, MailError> {
        let input = input.trim();
        let (name, address) = match (input.rfind('<'), input.strip_suffix('>')) {
            (Some(open), Some(without_close)) => {
                let name = input[..open].trim().trim_matches('"').trim();
                let address = without_close[open + 1..].trim();
                ((!name.is_empty()).then(|| name.to_owned()), address)
            }
            _ => (None, input),
        };
        let valid = address.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty()
                && domain.contains('.')
                && !domain.starts_with('.')
                && !domain.ends_with('.')
                && !domain.contains('@')
        }) && !address
            .chars()
            .any(|c| c.is_whitespace() || c == '<' || c == '>' || c.is_control());
        if !valid {
            return Err(MailError::Invalid(format!(
                "`{input}` is not a valid email address"
            )));
        }
        if name
            .as_deref()
            .is_some_and(|n| n.chars().any(char::is_control))
        {
            return Err(MailError::Invalid(
                "display name contains control characters".into(),
            ));
        }
        Ok(Self {
            name,
            address: address.to_owned(),
        })
    }
}

impl std::fmt::Display for Mailbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.name {
            Some(name) => write!(f, "\"{}\" <{}>", name.replace('"', "'"), self.address),
            None => f.write_str(&self.address),
        }
    }
}

/// A validated email message. Build it with [`Email::builder`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Email {
    /// Sender.
    pub from: Mailbox,
    /// Primary recipients (at least one of `to`, `cc`, or `bcc` is present).
    pub to: Vec<Mailbox>,
    /// Copy recipients.
    pub cc: Vec<Mailbox>,
    /// Blind-copy recipients.
    pub bcc: Vec<Mailbox>,
    /// Reply-to address.
    pub reply_to: Option<Mailbox>,
    /// Subject line (no line breaks).
    pub subject: String,
    /// Plain-text body.
    pub text: Option<String>,
    /// HTML body.
    pub html: Option<String>,
}

impl Email {
    /// Starts a message.
    #[must_use]
    pub fn builder() -> EmailBuilder {
        EmailBuilder::default()
    }

    /// Returns every recipient: `to`, then `cc`, then `bcc`.
    pub fn recipients(&self) -> impl Iterator<Item = &Mailbox> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

/// Builder for [`Email`]. Address errors are reported by [`EmailBuilder::build`].
#[derive(Clone, Debug, Default)]
pub struct EmailBuilder {
    from: Option<String>,
    to: Vec<String>,
    cc: Vec<String>,
    bcc: Vec<String>,
    reply_to: Option<String>,
    subject: String,
    text: Option<String>,
    html: Option<String>,
}

impl EmailBuilder {
    /// Sets the sender.
    #[must_use]
    pub fn from(mut self, from: impl Into<String>) -> Self {
        self.from = Some(from.into());
        self
    }

    /// Adds a primary recipient.
    #[must_use]
    pub fn to(mut self, to: impl Into<String>) -> Self {
        self.to.push(to.into());
        self
    }

    /// Adds a copy recipient.
    #[must_use]
    pub fn cc(mut self, cc: impl Into<String>) -> Self {
        self.cc.push(cc.into());
        self
    }

    /// Adds a blind-copy recipient.
    #[must_use]
    pub fn bcc(mut self, bcc: impl Into<String>) -> Self {
        self.bcc.push(bcc.into());
        self
    }

    /// Sets the reply-to address.
    #[must_use]
    pub fn reply_to(mut self, reply_to: impl Into<String>) -> Self {
        self.reply_to = Some(reply_to.into());
        self
    }

    /// Sets the subject.
    #[must_use]
    pub fn subject(mut self, subject: impl Into<String>) -> Self {
        self.subject = subject.into();
        self
    }

    /// Sets the plain-text body.
    #[must_use]
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = Some(text.into());
        self
    }

    /// Sets the HTML body.
    #[must_use]
    pub fn html(mut self, html: impl Into<String>) -> Self {
        self.html = Some(html.into());
        self
    }

    /// Validates and builds the message.
    ///
    /// # Errors
    ///
    /// Returns [`MailError::Invalid`] when the sender is missing, there are no
    /// recipients, any address is invalid, the subject contains a line break
    /// (header injection), or there is neither a text nor an HTML body.
    pub fn build(self) -> Result<Email, MailError> {
        let parse_all = |items: Vec<String>| {
            items
                .iter()
                .map(|item| Mailbox::parse(item))
                .collect::<Result<Vec<_>, _>>()
        };
        let from = Mailbox::parse(
            self.from
                .as_deref()
                .ok_or_else(|| MailError::Invalid("sender (`from`) is required".into()))?,
        )?;
        let email = Email {
            from,
            to: parse_all(self.to)?,
            cc: parse_all(self.cc)?,
            bcc: parse_all(self.bcc)?,
            reply_to: self.reply_to.as_deref().map(Mailbox::parse).transpose()?,
            subject: self.subject,
            text: self.text,
            html: self.html,
        };
        if email.recipients().next().is_none() {
            return Err(MailError::Invalid(
                "at least one recipient is required".into(),
            ));
        }
        if email.subject.contains(['\r', '\n']) {
            return Err(MailError::Invalid(
                "subject must not contain line breaks".into(),
            ));
        }
        if email.text.is_none() && email.html.is_none() {
            return Err(MailError::Invalid("a text or HTML body is required".into()));
        }
        Ok(email)
    }
}

/// Delivers email.
pub trait Mailer: Send + Sync + 'static {
    /// Sends one message.
    fn send<'a>(&'a self, email: &'a Email) -> MailFuture<'a>;
}

impl<T: Mailer + ?Sized> Mailer for Arc<T> {
    fn send<'a>(&'a self, email: &'a Email) -> MailFuture<'a> {
        (**self).send(email)
    }
}

/// A mailer that keeps messages in memory instead of sending them.
///
/// Use it in tests, and in local development when you do not want real mail.
#[derive(Clone, Debug, Default)]
pub struct InMemoryMailer {
    sent: Arc<RwLock<Vec<Email>>>,
}

impl InMemoryMailer {
    /// Returns a copy of every message sent so far, oldest first.
    pub async fn sent(&self) -> Vec<Email> {
        self.sent.read().await.clone()
    }

    /// Returns the most recent message, if any.
    pub async fn last(&self) -> Option<Email> {
        self.sent.read().await.last().cloned()
    }

    /// Forgets every message.
    pub async fn clear(&self) {
        self.sent.write().await.clear();
    }
}

impl Mailer for InMemoryMailer {
    fn send<'a>(&'a self, email: &'a Email) -> MailFuture<'a> {
        Box::pin(async move {
            self.sent.write().await.push(email.clone());
            Ok(())
        })
    }
}

/// A mailer that writes a one-line summary of each message to `tracing`
/// (recipients and subject, never the body) and drops it.
#[derive(Clone, Copy, Debug, Default)]
pub struct LogMailer;

impl Mailer for LogMailer {
    fn send<'a>(&'a self, email: &'a Email) -> MailFuture<'a> {
        Box::pin(async move {
            let recipients: Vec<String> = email.recipients().map(|m| m.address.clone()).collect();
            tracing::info!(
                target: "ironic::mailer",
                from = %email.from.address,
                to = ?recipients,
                subject = %email.subject,
                "email not sent (LogMailer)"
            );
            Ok(())
        })
    }
}

#[cfg(feature = "mailer-smtp")]
pub use smtp::{SmtpConfig, SmtpMailer, SmtpSecurity};

#[cfg(feature = "mailer-smtp")]
mod smtp {
    use lettre::{
        AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor,
        message::{Mailbox as LettreMailbox, MultiPart, SinglePart, header::ContentType},
        transport::smtp::authentication::Credentials,
    };

    use super::{Email, MailError, MailFuture, Mailbox, Mailer};

    /// How the SMTP connection is secured.
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub enum SmtpSecurity {
        /// Connect in plain text, then upgrade with STARTTLS (port 587). Fails if
        /// the server does not offer STARTTLS.
        #[default]
        StartTls,
        /// TLS from the first byte (port 465).
        Tls,
        /// No encryption. Only for local relays and test servers.
        None,
    }

    /// SMTP server settings.
    #[derive(Clone, Debug)]
    pub struct SmtpConfig {
        /// Server host name.
        pub host: String,
        /// Server port. `None` uses the default for [`SmtpSecurity`].
        pub port: Option<u16>,
        /// Connection security.
        pub security: SmtpSecurity,
        /// Username and password, if the server requires login.
        pub credentials: Option<(String, crate::SecretString)>,
    }

    impl SmtpConfig {
        /// Creates settings for `host` using STARTTLS and no login.
        #[must_use]
        pub fn new(host: impl Into<String>) -> Self {
            Self {
                host: host.into(),
                port: None,
                security: SmtpSecurity::StartTls,
                credentials: None,
            }
        }

        /// Sets the port.
        #[must_use]
        pub const fn port(mut self, port: u16) -> Self {
            self.port = Some(port);
            self
        }

        /// Sets connection security.
        #[must_use]
        pub const fn security(mut self, security: SmtpSecurity) -> Self {
            self.security = security;
            self
        }

        /// Sets login credentials.
        #[must_use]
        pub fn credentials(
            mut self,
            username: impl Into<String>,
            password: crate::SecretString,
        ) -> Self {
            self.credentials = Some((username.into(), password));
            self
        }
    }

    /// Sends mail through an SMTP server, with a connection pool.
    #[derive(Clone)]
    pub struct SmtpMailer {
        transport: AsyncSmtpTransport<Tokio1Executor>,
    }

    impl std::fmt::Debug for SmtpMailer {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("SmtpMailer").finish_non_exhaustive()
        }
    }

    impl SmtpMailer {
        /// Creates a mailer. No connection is made until the first send.
        ///
        /// # Errors
        ///
        /// Returns [`MailError::Transport`] when TLS settings for the host
        /// cannot be built.
        pub fn new(config: SmtpConfig) -> Result<Self, MailError> {
            let transport_error =
                |error: lettre::transport::smtp::Error| MailError::Transport(error.to_string());
            let mut builder = match config.security {
                SmtpSecurity::StartTls => {
                    AsyncSmtpTransport::<Tokio1Executor>::starttls_relay(&config.host)
                        .map_err(transport_error)?
                }
                SmtpSecurity::Tls => AsyncSmtpTransport::<Tokio1Executor>::relay(&config.host)
                    .map_err(transport_error)?,
                SmtpSecurity::None => {
                    AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(&config.host)
                }
            };
            if let Some(port) = config.port {
                builder = builder.port(port);
            }
            if let Some((username, password)) = config.credentials {
                builder = builder.credentials(Credentials::new(username, password.into_secret()));
            }
            Ok(Self {
                transport: builder.build(),
            })
        }
    }

    fn convert(mailbox: &Mailbox) -> Result<LettreMailbox, MailError> {
        mailbox
            .to_string()
            .parse()
            .map_err(|error: lettre::address::AddressError| MailError::Invalid(error.to_string()))
    }

    fn to_message(email: &Email) -> Result<Message, MailError> {
        let mut builder = Message::builder()
            .from(convert(&email.from)?)
            .subject(email.subject.clone());
        for mailbox in &email.to {
            builder = builder.to(convert(mailbox)?);
        }
        for mailbox in &email.cc {
            builder = builder.cc(convert(mailbox)?);
        }
        for mailbox in &email.bcc {
            builder = builder.bcc(convert(mailbox)?);
        }
        if let Some(reply_to) = &email.reply_to {
            builder = builder.reply_to(convert(reply_to)?);
        }
        let built = match (&email.text, &email.html) {
            (Some(text), Some(html)) => builder.multipart(MultiPart::alternative_plain_html(
                text.clone(),
                html.clone(),
            )),
            (None, Some(html)) => builder.singlepart(
                SinglePart::builder()
                    .header(ContentType::TEXT_HTML)
                    .body(html.clone()),
            ),
            (text, None) => builder.singlepart(
                SinglePart::builder()
                    .header(ContentType::TEXT_PLAIN)
                    .body(text.clone().unwrap_or_default()),
            ),
        };
        built.map_err(|error| MailError::Invalid(error.to_string()))
    }

    impl Mailer for SmtpMailer {
        fn send<'a>(&'a self, email: &'a Email) -> MailFuture<'a> {
            Box::pin(async move {
                let message = to_message(email)?;
                self.transport
                    .send(message)
                    .await
                    .map(|_| ())
                    .map_err(|error| MailError::Transport(error.to_string()))
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn messages_convert_with_all_parts() {
            let email = Email::builder()
                .from("Shop <shop@example.com>")
                .to("a@example.com")
                .cc("b@example.com")
                .bcc("c@example.com")
                .reply_to("support@example.com")
                .subject("Hi")
                .text("plain")
                .html("<p>html</p>")
                .build()
                .unwrap();
            let formatted = String::from_utf8(to_message(&email).unwrap().formatted()).unwrap();
            assert!(formatted.contains("Subject: Hi"));
            assert!(formatted.contains("multipart/alternative"));
            assert!(!formatted.contains("Bcc:"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mailboxes_parse_with_and_without_names() {
        let plain = Mailbox::parse("ada@example.com").unwrap();
        assert_eq!(plain.name, None);
        assert_eq!(plain.address, "ada@example.com");
        let named = Mailbox::parse("\"Ada Lovelace\" <ada@example.com>").unwrap();
        assert_eq!(named.name.as_deref(), Some("Ada Lovelace"));
        assert_eq!(named.address, "ada@example.com");
        assert_eq!(named.to_string(), "\"Ada Lovelace\" <ada@example.com>");
    }

    #[test]
    fn invalid_mailboxes_are_rejected() {
        for bad in [
            "",
            "ada",
            "@example.com",
            "ada@",
            "ada@example",
            "a da@example.com",
            "ada@.com",
            "a@b@c.com",
        ] {
            assert!(Mailbox::parse(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn builder_rejects_header_injection_and_missing_parts() {
        let base = || {
            Email::builder()
                .from("a@example.com")
                .to("b@example.com")
                .text("x")
        };
        assert!(base().subject("ok").build().is_ok());
        assert!(
            base()
                .subject("bad\r\nBcc: evil@example.com")
                .build()
                .is_err()
        );
        assert!(
            Email::builder()
                .to("b@example.com")
                .text("x")
                .build()
                .is_err()
        );
        assert!(
            Email::builder()
                .from("a@example.com")
                .text("x")
                .build()
                .is_err()
        );
        assert!(
            Email::builder()
                .from("a@example.com")
                .to("b@example.com")
                .build()
                .is_err()
        );
    }

    #[tokio::test]
    async fn in_memory_mailer_records_messages() {
        let mailer = InMemoryMailer::default();
        let email = Email::builder()
            .from("a@example.com")
            .to("b@example.com")
            .subject("s")
            .text("t")
            .build()
            .unwrap();
        mailer.send(&email).await.unwrap();
        assert_eq!(mailer.last().await.unwrap().subject, "s");
        mailer.clear().await;
        assert!(mailer.sent().await.is_empty());
    }
}
