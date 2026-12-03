//! OAuth 2.0 sign-in (authorization code + PKCE) with GitHub, Google, or
//! any provider you add.

use std::{collections::BTreeMap, time::Duration};

use ironic::auth::oauth::{
    ConfiguredBasicClient, authorization_request, basic_client,
    driver::{PkceCodeVerifier, reqwest},
    exchange_code,
};
use ironic::auth::sessions::{
    InMemorySessionStore, Session, SessionId, SessionStore, cookie_value, expired_session_cookie,
    session_cookie,
};
use ironic::prelude::*;
use ironic::{ExtractFuture, ExtractedValue, ParameterExtractor, Request};
use serde::{Deserialize, Serialize};

/// Cookie that carries the in-progress sign-in (state and PKCE verifier).
pub const FLOW_COOKIE: &str = "oauth_flow";
const FLOW_TTL: Duration = Duration::from_secs(600);

/// The signed-in user as reported by the provider.
#[derive(Clone, Debug, Deserialize, Serialize, OpenApiSchema)]
pub struct OAuthProfile {
    /// Provider name, such as `github`.
    pub provider: String,
    /// The user's id at the provider.
    pub id: String,
    /// Email, when the provider shares it.
    pub email: Option<String>,
    /// Display name, when available.
    pub name: Option<String>,
}

/// One configured OAuth provider.
pub struct OAuthProvider {
    client: ConfiguredBasicClient,
    scopes: Vec<String>,
    userinfo_url: String,
}

impl OAuthProvider {
    /// Creates a provider from its endpoints.
    ///
    /// # Errors
    ///
    /// Returns an error if a URL is malformed.
    pub fn new(
        client_id: impl Into<String>,
        client_secret: Option<String>,
        endpoints: [&str; 3],
        redirect_url: impl Into<String>,
        scopes: &[&str],
    ) -> Result<Self, String> {
        let [authorization_url, token_url, userinfo_url] = endpoints;
        let client = basic_client(
            client_id,
            client_secret,
            authorization_url,
            token_url,
            redirect_url,
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            client,
            scopes: scopes.iter().map(|scope| (*scope).to_owned()).collect(),
            userinfo_url: userinfo_url.to_owned(),
        })
    }
}

/// Runs OAuth sign-in flows.
pub struct OAuthService {
    providers: BTreeMap<String, OAuthProvider>,
    store: InMemorySessionStore,
    http: reqwest::Client,
    secure: bool,
}

impl OAuthService {
    /// Registers the service, configured from the environment.
    #[must_use]
    pub fn provider_definition() -> ironic::ProviderDefinition {
        ironic::ProviderDefinition::value(Self::from_env())
    }

    /// Enables GitHub when `GITHUB_CLIENT_ID`/`GITHUB_CLIENT_SECRET` are set
    /// and Google when `GOOGLE_CLIENT_ID`/`GOOGLE_CLIENT_SECRET` are set.
    /// Callback URLs are `{OAUTH_REDIRECT_BASE}/auth/oauth/{provider}/callback`
    /// (default base `http://localhost:3000`).
    ///
    /// # Panics
    ///
    /// Panics if `OAUTH_REDIRECT_BASE` is not a valid URL.
    #[must_use]
    pub fn from_env() -> Self {
        let base = std::env::var("OAUTH_REDIRECT_BASE")
            .unwrap_or_else(|_| "http://localhost:3000".to_owned());
        let env = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
        let mut service = Self::new();
        if let (Some(id), Some(secret)) = (env("GITHUB_CLIENT_ID"), env("GITHUB_CLIENT_SECRET")) {
            let provider = OAuthProvider::new(
                id,
                Some(secret),
                [
                    "https://github.com/login/oauth/authorize",
                    "https://github.com/login/oauth/access_token",
                    "https://api.github.com/user",
                ],
                format!("{base}/auth/oauth/github/callback"),
                &["read:user", "user:email"],
            )
            .expect("OAUTH_REDIRECT_BASE must be a valid URL");
            service = service.with_provider("github", provider);
        }
        if let (Some(id), Some(secret)) = (env("GOOGLE_CLIENT_ID"), env("GOOGLE_CLIENT_SECRET")) {
            let provider = OAuthProvider::new(
                id,
                Some(secret),
                [
                    "https://accounts.google.com/o/oauth2/v2/auth",
                    "https://oauth2.googleapis.com/token",
                    "https://openidconnect.googleapis.com/v1/userinfo",
                ],
                format!("{base}/auth/oauth/google/callback"),
                &["openid", "email", "profile"],
            )
            .expect("OAUTH_REDIRECT_BASE must be a valid URL");
            service = service.with_provider("google", provider);
        }
        service
    }

    /// Creates a service with no providers.
    ///
    /// # Panics
    ///
    /// Panics if the HTTP client cannot be built (no TLS backend).
    #[must_use]
    pub fn new() -> Self {
        let http = reqwest::Client::builder()
            // Never follow redirects from the token endpoint (SSRF guard).
            .redirect(reqwest::redirect::Policy::none())
            .user_agent("ironic-oauth")
            .build()
            .expect("HTTP client must build");
        Self {
            providers: BTreeMap::new(),
            store: InMemorySessionStore::default(),
            http,
            secure: !cfg!(debug_assertions),
        }
    }

    /// Adds a provider under `name` (used in the URL).
    #[must_use]
    pub fn with_provider(mut self, name: impl Into<String>, provider: OAuthProvider) -> Self {
        self.providers.insert(name.into(), provider);
        self
    }

    fn provider(&self, name: &str) -> Result<&OAuthProvider, HttpError> {
        self.providers.get(name).ok_or_else(|| {
            HttpError::not_found("AUTH_OAUTH_UNKNOWN_PROVIDER", "Unknown sign-in provider")
        })
    }

    /// Starts sign-in: returns the provider URL to redirect to and the
    /// `Set-Cookie` value that remembers this flow.
    ///
    /// # Errors
    ///
    /// `404 AUTH_OAUTH_UNKNOWN_PROVIDER`, or `500` if the flow cannot be stored.
    pub async fn start(&self, provider_name: &str) -> Result<(String, String), HttpError> {
        let provider = self.provider(provider_name)?;
        let request = authorization_request(&provider.client, provider.scopes.clone());
        let mut flow = Session::new(FLOW_TTL).map_err(internal)?;
        flow.insert("provider", provider_name).map_err(internal)?;
        flow.insert("state", request.csrf_state.secret())
            .map_err(internal)?;
        flow.insert("verifier", request.pkce_verifier.secret())
            .map_err(internal)?;
        let cookie = session_cookie(FLOW_COOKIE, &flow.id, FLOW_TTL, self.secure);
        self.store.save(flow).await.map_err(internal)?;
        Ok((request.url.to_string(), cookie))
    }

    /// Completes sign-in: checks the state, exchanges the code, and loads the
    /// user's profile. The flow can be used only once.
    ///
    /// # Errors
    ///
    /// `400 AUTH_OAUTH_INVALID_STATE` for a missing, expired, or forged flow,
    /// `502 AUTH_OAUTH_PROVIDER_ERROR` if the provider rejects the code.
    pub async fn finish(
        &self,
        provider_name: &str,
        callback: &OAuthCallback,
        flow_id: Option<&SessionId>,
    ) -> Result<OAuthProfile, HttpError> {
        let provider = self.provider(provider_name)?;
        let invalid_state = || {
            HttpError::bad_request(
                "AUTH_OAUTH_INVALID_STATE",
                "Sign-in expired, please try again",
            )
        };
        let flow_id = flow_id.ok_or_else(invalid_state)?;
        let flow = self
            .store
            .load(flow_id)
            .await
            .map_err(internal)?
            .ok_or_else(invalid_state)?;
        self.store.delete(flow_id).await.map_err(internal)?;

        let expected_provider: Option<String> = flow.get("provider").map_err(internal)?;
        let expected_state: Option<String> = flow.get("state").map_err(internal)?;
        let verifier: Option<String> = flow.get("verifier").map_err(internal)?;
        let (Some(expected_state), Some(verifier)) = (expected_state, verifier) else {
            return Err(invalid_state());
        };
        if expected_provider.as_deref() != Some(provider_name)
            || callback.state.as_deref() != Some(expected_state.as_str())
        {
            return Err(invalid_state());
        }
        if let Some(error) = &callback.error {
            return Err(HttpError::bad_request(
                "AUTH_OAUTH_DENIED",
                format!("Sign-in was not completed: {error}"),
            ));
        }
        let code = callback.code.as_deref().ok_or_else(invalid_state)?;

        let tokens = exchange_code(
            &provider.client,
            code,
            PkceCodeVerifier::new(verifier),
            &self.http,
        )
        .await
        .map_err(provider_error)?;
        let body = self
            .http
            .get(&provider.userinfo_url)
            .bearer_auth(&tokens.access_token)
            .header("accept", "application/json")
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(provider_error)?
            .bytes()
            .await
            .map_err(provider_error)?;
        parse_profile(provider_name, &body).ok_or_else(|| provider_error("unreadable profile"))
    }

    /// `Set-Cookie` value that removes the flow cookie.
    #[must_use]
    pub fn clear_flow_cookie(&self) -> String {
        expired_session_cookie(FLOW_COOKIE, self.secure)
    }
}

impl Default for OAuthService {
    fn default() -> Self {
        Self::new()
    }
}

/// Query parameters the provider sends to the callback.
#[derive(Debug, Default, Deserialize, Serialize, OpenApiSchema)]
pub struct OAuthCallback {
    /// Authorization code.
    pub code: Option<String>,
    /// The `state` sent at the start of the flow.
    pub state: Option<String>,
    /// Set when the user declined or the provider failed.
    pub error: Option<String>,
}

/// Reads a provider's user-info response (GitHub and OpenID Connect shapes).
#[must_use]
pub fn parse_profile(provider: &str, body: &[u8]) -> Option<OAuthProfile> {
    let value: ironic::Value = ironic::json::from_slice(body).ok()?;
    let id = match value.get("sub").or_else(|| value.get("id"))? {
        ironic::Value::String(id) => id.clone(),
        ironic::Value::Number(id) => id.to_string(),
        _ => return None,
    };
    let text = |key: &str| {
        value
            .get(key)
            .and_then(ironic::Value::as_str)
            .map(str::to_owned)
    };
    // OpenID Connect marks unverified addresses; never trust those.
    let verified = value.get("email_verified").and_then(ironic::Value::as_bool) != Some(false);
    Some(OAuthProfile {
        provider: provider.to_owned(),
        id,
        email: text("email").filter(|_| verified),
        name: text("name").or_else(|| text("login")),
    })
}

/// Handler parameter with the sign-in flow cookie, if present:
/// `#[decorator(FlowCookie)] flow: Option<SessionId>`.
#[derive(Default)]
pub struct FlowCookie;

impl FlowCookie {
    /// Creates the extractor.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl ParameterExtractor for FlowCookie {
    fn extract<'a>(&'a self, context: &'a mut RequestContext) -> ExtractFuture<'a> {
        let id = read_cookie(context.request(), FLOW_COOKIE);
        Box::pin(async move { Ok(Box::new(id) as ExtractedValue) })
    }

    fn description(&self) -> &'static str {
        "oauth flow cookie"
    }
}

/// Reads a session-id cookie from the request.
#[must_use]
pub fn read_cookie(request: &Request, name: &str) -> Option<SessionId> {
    request
        .headers()
        .get_all("cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find_map(|header| cookie_value(header, name))
        .and_then(SessionId::parse)
}

fn internal(error: impl std::fmt::Display) -> HttpError {
    HttpError::internal("AUTH_SESSION_ERROR", error.to_string())
}

fn provider_error(error: impl std::fmt::Display) -> HttpError {
    HttpError::new(
        ironic::HttpStatus::BAD_GATEWAY,
        "AUTH_OAUTH_PROVIDER_ERROR",
        format!("Sign-in provider error: {error}"),
    )
}
