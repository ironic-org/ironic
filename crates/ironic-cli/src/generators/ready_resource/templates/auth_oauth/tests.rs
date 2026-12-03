//! End-to-end tests for OAuth sign-in against a local mock provider.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use ironic::TestApplication;

use super::{
    AuthModule,
    oauth_service::{OAuthProfile, OAuthProvider, OAuthService, parse_profile},
};

/// Serves a provider's token and user-info endpoints on a random port.
fn mock_provider() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request_line = String::new();
            reader.read_line(&mut request_line).unwrap();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line.trim().is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body = String::from_utf8(body).unwrap();
            let json = if request_line.starts_with("POST /token") {
                if body.contains("code=good-code") && body.contains("code_verifier=") {
                    r#"{"access_token":"provider-token","token_type":"bearer"}"#
                } else {
                    r#"{"error":"invalid_grant"}"#
                }
            } else {
                r#"{"id":42,"login":"ada","email":"ada@example.com"}"#
            };
            let status = if json.contains("invalid_grant") {
                "400 Bad Request"
            } else {
                "200 OK"
            };
            write!(
                stream,
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
                json.len()
            )
            .unwrap();
        }
    });
    base
}

async fn app() -> TestApplication {
    let base = mock_provider();
    let provider = OAuthProvider::new(
        "client-id",
        Some("client-secret".to_owned()),
        [
            &format!("{base}/authorize"),
            &format!("{base}/token"),
            &format!("{base}/user"),
        ],
        "http://localhost:3000/auth/oauth/mock/callback",
        &["profile"],
    )
    .unwrap();
    TestApplication::builder::<AuthModule>()
        .override_value(OAuthService::new().with_provider("mock", provider))
        .build()
        .await
        .expect("test application must initialise")
}

fn cookie(response: &ironic::TestResponse, name: &str) -> String {
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .map(|value| value.to_str().unwrap())
        .find(|value| value.starts_with(&format!("{name}=")))
        .unwrap_or_else(|| panic!("no {name} cookie"))
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

/// Starts a flow; returns `(state, flow cookie)`.
async fn start(app: &TestApplication) -> (String, String) {
    let response = app.get("/auth/oauth/mock").send().await;
    response.assert_status(302);
    let location = response.headers()["location"].to_str().unwrap().to_owned();
    assert!(location.contains("client_id=client-id"));
    assert!(location.contains("code_challenge_method=S256"));
    let state = location
        .split(['?', '&'])
        .find_map(|pair| pair.strip_prefix("state="))
        .unwrap()
        .to_owned();
    (state, cookie(&response, "oauth_flow"))
}

#[ironic::test]
async fn full_sign_in_flow() {
    let app = app().await;
    let (state, flow) = start(&app).await;

    let callback = app
        .get(format!(
            "/auth/oauth/mock/callback?code=good-code&state={state}"
        ))
        .header("cookie", &flow)
        .send()
        .await;
    callback.assert_status(200);
    let profile: OAuthProfile = callback.json().unwrap();
    assert_eq!(profile.id, "42");
    assert_eq!(profile.email.as_deref(), Some("ada@example.com"));
    let session = cookie(&callback, "sid");

    let me = app
        .get("/auth/oauth/session")
        .header("cookie", &session)
        .send()
        .await;
    me.assert_status(200);
    assert_eq!(
        me.json::<OAuthProfile>().unwrap().name.as_deref(),
        Some("ada")
    );

    // The flow is single use.
    app.get(format!(
        "/auth/oauth/mock/callback?code=good-code&state={state}"
    ))
    .header("cookie", &flow)
    .send()
    .await
    .assert_error("AUTH_OAUTH_INVALID_STATE");

    app.delete("/auth/oauth/session")
        .header("cookie", &session)
        .send()
        .await
        .assert_status(204);
    app.get("/auth/oauth/session")
        .header("cookie", &session)
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn rejects_forged_state_missing_flow_and_bad_codes() {
    let app = app().await;
    let (state, flow) = start(&app).await;
    app.get("/auth/oauth/mock/callback?code=good-code&state=forged")
        .header("cookie", &flow)
        .send()
        .await
        .assert_error("AUTH_OAUTH_INVALID_STATE");
    app.get(format!(
        "/auth/oauth/mock/callback?code=good-code&state={state}"
    ))
    .send()
    .await
    .assert_error("AUTH_OAUTH_INVALID_STATE");

    let (state, flow) = start(&app).await;
    let response = app
        .get(format!(
            "/auth/oauth/mock/callback?code=bad-code&state={state}"
        ))
        .header("cookie", &flow)
        .send()
        .await;
    response.assert_status(502);
    response.assert_error("AUTH_OAUTH_PROVIDER_ERROR");
    app.shutdown().await.unwrap();
}

#[ironic::test]
async fn unknown_providers_and_anonymous_sessions() {
    let app = app().await;
    app.get("/auth/oauth/nope")
        .send()
        .await
        .assert_error("AUTH_OAUTH_UNKNOWN_PROVIDER");
    app.get("/auth/oauth/session")
        .send()
        .await
        .assert_error("IRONIC_AUTH_REQUIRED");
    app.shutdown().await.unwrap();
}

#[test]
fn parses_github_and_openid_profiles() {
    let github = parse_profile("github", br#"{"id":7,"login":"octo","email":null}"#).unwrap();
    assert_eq!(
        (github.id.as_str(), github.name.as_deref()),
        ("7", Some("octo"))
    );
    assert_eq!(github.email, None);
    let google = parse_profile("google", br#"{"sub":"abc","email":"a@b.co","name":"A"}"#).unwrap();
    assert_eq!(google.id, "abc");
    let unverified = parse_profile(
        "google",
        br#"{"sub":"abc","email":"a@b.co","email_verified":false}"#,
    )
    .unwrap();
    assert_eq!(unverified.email, None);
    assert!(parse_profile("x", b"not json").is_none());
}
