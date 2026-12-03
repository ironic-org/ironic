//! End-to-end tests for the auth module.

use ironic::TestApplication;

use super::{
    AuthModule,
    dto::{Credentials, UserResponse},
};

async fn app() -> TestApplication {
    TestApplication::new::<AuthModule>()
        .await
        .expect("test application must initialise")
}

fn credentials(email: &str, password: &str) -> Credentials {
    Credentials {
        email: email.to_owned(),
        password: password.to_owned(),
    }
}

/// Registers and logs in; returns the `name=value` part of the session cookie.
async fn register_and_login(app: &TestApplication, email: &str) -> String {
    let credentials = credentials(email, "correct horse battery");
    app.post("/auth/register")
        .json(&credentials)
        .send()
        .await
        .assert_status(200);
    let response = app.post("/auth/login").json(&credentials).send().await;
    response.assert_status(200);
    let set_cookie = response.headers()["set-cookie"].to_str().unwrap();
    assert!(set_cookie.contains("HttpOnly"));
    assert!(set_cookie.contains("SameSite=Lax"));
    set_cookie.split(';').next().unwrap().to_owned()
}

#[ironic::test]
async fn login_sets_a_session_cookie_that_authenticates() {
    let app = app().await;
    let cookie = register_and_login(&app, "Ada@Example.com").await;

    let me = app.get("/auth/me").header("cookie", &cookie).send().await;
    me.assert_status(200);
    assert_eq!(me.json::<UserResponse>().unwrap().email, "ada@example.com");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn logout_ends_the_session() {
    let app = app().await;
    let cookie = register_and_login(&app, "ada@example.com").await;

    let logout = app
        .post("/auth/logout")
        .header("cookie", &cookie)
        .send()
        .await;
    logout.assert_status(204);
    assert!(
        logout.headers()["set-cookie"]
            .to_str()
            .unwrap()
            .contains("Max-Age=0")
    );
    app.get("/auth/me")
        .header("cookie", &cookie)
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn me_requires_a_valid_session() {
    let app = app().await;
    app.get("/auth/me")
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.get("/auth/me")
        .header("cookie", "sid=forged-session-id")
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_bad_credentials_and_duplicates() {
    let app = app().await;
    register_and_login(&app, "ada@example.com").await;
    app.post("/auth/register")
        .json(&credentials("ADA@example.com", "another password"))
        .send()
        .await
        .assert_error("AUTH_EMAIL_TAKEN");
    app.post("/auth/register")
        .json(&credentials("bob@example.com", "short"))
        .send()
        .await
        .assert_error("AUTH_INVALID_INPUT");
    for body in [
        credentials("ada@example.com", "wrong password!"),
        credentials("nobody@example.com", "correct horse battery"),
    ] {
        let response = app.post("/auth/login").json(&body).send().await;
        response.assert_status(401);
        response.assert_error("AUTH_INVALID_CREDENTIALS");
        assert!(response.headers().get("set-cookie").is_none());
    }
    app.shutdown().await.unwrap();
}
