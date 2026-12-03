//! Sends email through the configured mailer.

use std::sync::Arc;

use ironic::prelude::*;
use ironic::services::mailer::{
    Email, LogMailer, MailError, Mailer, SmtpConfig, SmtpMailer, SmtpSecurity,
};

use super::templates;

/// Sends application email.
pub struct EmailService {
    mailer: Arc<dyn Mailer>,
    from: String,
}

impl EmailService {
    /// Registers the service, configured from the environment.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::from_env())
    }

    /// Uses SMTP when `SMTP_HOST` is set, otherwise logs messages.
    ///
    /// # Panics
    ///
    /// Panics if the SMTP settings are invalid.
    #[must_use]
    pub fn from_env() -> Self {
        let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let from = env("MAIL_FROM").unwrap_or_else(|| "App <no-reply@localhost>".to_owned());
        let Some(host) = env("SMTP_HOST") else {
            return Self::new(LogMailer, from);
        };
        let security = match env("SMTP_SECURITY").as_deref() {
            Some("tls") => SmtpSecurity::Tls,
            Some("none") => SmtpSecurity::None,
            _ => SmtpSecurity::StartTls,
        };
        let mut config = SmtpConfig::new(host).security(security);
        if let Some(port) = env("SMTP_PORT").and_then(|port| port.parse().ok()) {
            config = config.port(port);
        }
        if let (Some(user), Some(password)) = (env("SMTP_USERNAME"), env("SMTP_PASSWORD")) {
            config = config.credentials(user, ironic::SecretString::new(password));
        }
        let mailer = SmtpMailer::new(config).expect("SMTP settings must be valid");
        Self::new(mailer, from)
    }

    /// Creates a service that sends through `mailer` as `from`.
    #[must_use]
    pub fn new(mailer: impl Mailer, from: impl Into<String>) -> Self {
        Self {
            mailer: Arc::new(mailer),
            from: from.into(),
        }
    }

    /// Sends a message.
    ///
    /// # Errors
    ///
    /// `400 EMAIL_INVALID` for a malformed message,
    /// `502 EMAIL_DELIVERY_FAILED` if the server rejects it.
    pub async fn send(&self, email: &Email) -> Result<(), HttpError> {
        self.mailer.send(email).await.map_err(to_http_error)
    }

    /// Sends the welcome message to a new user.
    ///
    /// # Errors
    ///
    /// See [`EmailService::send`].
    pub async fn send_welcome(&self, to: &str, name: &str) -> Result<(), HttpError> {
        let rendered = templates::welcome(name);
        let email = Email::builder()
            .from(self.from.clone())
            .to(to)
            .subject(rendered.subject)
            .text(rendered.text)
            .html(rendered.html)
            .build()
            .map_err(to_http_error)?;
        self.send(&email).await
    }
}

fn to_http_error(error: MailError) -> HttpError {
    match error {
        MailError::Invalid(message) => HttpError::bad_request("EMAIL_INVALID", message),
        other => HttpError::new(
            ironic::HttpStatus::BAD_GATEWAY,
            "EMAIL_DELIVERY_FAILED",
            other.to_string(),
        ),
    }
}
