//! Tests for the email module.

use ironic::TestApplication;
use ironic::services::mailer::InMemoryMailer;

use super::{EmailModule, EmailService, templates};

async fn app(mailer: &InMemoryMailer) -> TestApplication {
    TestApplication::builder::<EmailModule>()
        .override_value(EmailService::new(
            mailer.clone(),
            "Shop <no-reply@shop.test>",
        ))
        .build()
        .await
        .expect("test application must initialise")
}

#[ironic::test]
async fn sends_the_welcome_email() {
    let mailer = InMemoryMailer::default();
    let app = app(&mailer).await;
    let email = app.resolve::<EmailService>().await.unwrap();

    email.send_welcome("ada@example.com", "Ada").await.unwrap();

    let sent = mailer.last().await.unwrap();
    assert_eq!(sent.from.address, "no-reply@shop.test");
    assert_eq!(sent.to[0].address, "ada@example.com");
    assert_eq!(sent.subject, "Welcome aboard");
    assert!(sent.text.unwrap().contains("Hi Ada"));
    assert!(sent.html.unwrap().contains("Hi Ada"));
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_invalid_recipients() {
    let mailer = InMemoryMailer::default();
    let app = app(&mailer).await;
    let email = app.resolve::<EmailService>().await.unwrap();

    let error = email
        .send_welcome("not-an-address", "Ada")
        .await
        .unwrap_err();
    assert_eq!(error.code(), "EMAIL_INVALID");
    assert!(mailer.sent().await.is_empty());
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn preview_escapes_user_input() {
    let mailer = InMemoryMailer::default();
    let app = app(&mailer).await;
    let response = app
        .get("/email/preview/welcome?name=%3Cscript%3E")
        .send()
        .await;
    response.assert_status(200);
    response.assert_header("content-type", "text/html; charset=utf-8");
    let html = String::from_utf8(response.body().to_vec()).unwrap();
    assert!(html.contains("&lt;script&gt;"));
    assert!(!html.contains("<script>"));
    app.shutdown().await.unwrap();
}

#[test]
fn escape_html_covers_special_characters() {
    assert_eq!(
        templates::escape_html(r#"<a href="x">'&'</a>"#),
        "&lt;a href=&quot;x&quot;&gt;&#39;&amp;&#39;&lt;/a&gt;"
    );
}
