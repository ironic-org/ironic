//! End-to-end tests for the auth module.

use ironic::TestApplication;

use super::{
    AuthModule, Roles, TokenService, UserRepository,
    dto::{Credentials, UserResponse},
    token_service::TokenResponse,
};

async fn app() -> TestApplication {
    TestApplication::new::<AuthModule>()
        .await
        .expect("test application must initialise")
}

async fn register_and_login(app: &TestApplication, email: &str) -> String {
    let credentials = credentials(email, "correct horse battery");
    app.post("/auth/register")
        .json(&credentials)
        .send()
        .await
        .assert_status(200);
    let response = app.post("/auth/login").json(&credentials).send().await;
    response.assert_status(200);
    response.json::<TokenResponse>().unwrap().access_token
}

fn credentials(email: &str, password: &str) -> Credentials {
    Credentials {
        email: email.to_owned(),
        password: password.to_owned(),
    }
}

#[ironic::test]
async fn register_login_and_read_profile() {
    let app = app().await;
    let token = register_and_login(&app, "Ada@Example.com").await;

    let me = app
        .get("/auth/me")
        .header("authorization", &format!("Bearer {token}"))
        .send()
        .await;
    me.assert_status(200);
    let user: UserResponse = me.json().unwrap();
    assert_eq!(user.email, "ada@example.com");
    assert_eq!(user.roles, ["user"]);
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_duplicate_email_and_weak_password() {
    let app = app().await;
    register_and_login(&app, "ada@example.com").await;
    let send = |body: Credentials| app.post("/auth/register").json(&body).send();
    send(credentials("ADA@example.com", "another password"))
        .await
        .assert_error("AUTH_EMAIL_TAKEN");
    send(credentials("bob@example.com", "short"))
        .await
        .assert_error("AUTH_INVALID_INPUT");
    send(credentials("not-an-email", "long enough password"))
        .await
        .assert_error("AUTH_INVALID_INPUT");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn wrong_password_and_unknown_email_look_the_same() {
    let app = app().await;
    register_and_login(&app, "ada@example.com").await;
    for body in [
        credentials("ada@example.com", "wrong password!"),
        credentials("nobody@example.com", "correct horse battery"),
    ] {
        let response = app.post("/auth/login").json(&body).send().await;
        response.assert_status(401);
        response.assert_error("AUTH_INVALID_CREDENTIALS");
    }
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn protected_routes_require_a_valid_token() {
    let app = app().await;
    app.get("/auth/me")
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.get("/auth/me")
        .header("authorization", "Bearer not-a-jwt")
        .send()
        .await
        .assert_error("AUTH_INVALID_TOKEN");

    // A token signed with another secret is rejected.
    let users = app.resolve::<UserRepository>().await.unwrap();
    let user = users
        .insert("eve@example.com", String::new(), vec!["admin".into()])
        .unwrap();
    let forged = TokenService::new(b"some-other-secret", std::time::Duration::from_secs(60))
        .issue(&user)
        .unwrap()
        .access_token;
    app.get("/auth/me")
        .header("authorization", &format!("Bearer {forged}"))
        .send()
        .await
        .assert_error("AUTH_INVALID_TOKEN");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn admin_route_checks_roles() {
    let app = app().await;
    let token = register_and_login(&app, "ada@example.com").await;
    let response = app
        .get("/auth/admin")
        .header("authorization", &format!("Bearer {token}"))
        .send()
        .await;
    response.assert_status(403);
    response.assert_error("IRONIC_AUTH_ACCESS_DENIED");

    let users = app.resolve::<UserRepository>().await.unwrap();
    let admin = users
        .insert("root@example.com", String::new(), vec!["admin".into()])
        .unwrap();
    let token = app
        .resolve::<TokenService>()
        .await
        .unwrap()
        .issue(&admin)
        .unwrap()
        .access_token;
    app.get("/auth/admin")
        .header("authorization", &format!("Bearer {token}"))
        .send()
        .await
        .assert_status(200);
    app.shutdown().await.unwrap();
}

#[test]
fn admins_inherit_user_permissions() {
    let roles = Roles::access_control();
    let admin = roles.identity("1", ["admin"]);
    assert!(admin.roles().contains("user"));
    assert!(admin.permissions().contains("profile:read"));
}
