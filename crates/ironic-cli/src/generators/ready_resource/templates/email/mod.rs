//! Email: SMTP in production, a logging mailer in development, and
//! templates for transactional mail.
//!
//! Inject [`EmailService`] where you need to send mail, for example
//! `email.send_welcome("ada@example.com", "Ada").await?`.
//!
//! Configure with `MAIL_FROM` and, to deliver for real, `SMTP_HOST`,
//! `SMTP_PORT`, `SMTP_USERNAME`, `SMTP_PASSWORD`, and `SMTP_SECURITY`
//! (`starttls` (default), `tls`, or `none`). Without `SMTP_HOST`, mail is only
//! logged.
//!
//! `GET /email/preview/welcome?name=Ada` renders a template in the browser.

use ironic::prelude::*;

pub mod email_controller;
// Called from your own services; until then the compiler sees it as unused.
#[allow(dead_code)]
pub mod email_service;
#[allow(dead_code)]
pub mod templates;

#[cfg(test)]
mod tests;

pub use email_controller::EmailController;
pub use email_service::EmailService;

#[derive(Module)]
#[module(
    providers = [EmailService],
    controllers = [EmailController],
    exports = [EmailService],
)]
pub struct EmailModule;
