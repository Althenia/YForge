use std::fmt;
use std::net::TcpListener;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use yforge_core::{
    secure_storage_label, AtlassianAuthKind, AtlassianOAuthOptions, AtlassianOAuthStage,
    CancelToken,
};

use crate::error::{PlatformError, Result};
use crate::http::encode;
use crate::oauth::{
    check_cancel, client, now_ms, pkce_pair, post_form, random_text, redacted, wait_for_code,
};

pub const ATLASSIAN_AUTHORIZE_URL: &str = "https://auth.atlassian.com/authorize";
pub const ATLASSIAN_TOKEN_URL: &str = "https://auth.atlassian.com/oauth/token";
pub const ATLASSIAN_API_BASE: &str = "https://api.atlassian.com";

pub const ATLASSIAN_SCOPES: &str = "offline_access read:me read:jira-user read:jira-work write:jira-work read:board-scope:jira-software read:sprint:jira-software write:sprint:jira-software";

const EXPIRY_BUFFER_MS: i64 = 60_000;

const HOSTED_MISSING_REASON: &str = "One-click Atlassian sign-in requires the YFORGE_ATLASSIAN_OAUTH hosted exchange binding, which is not configured in this build. Use a user-configured OAuth app below or connect with a Jira token.";

/// Hosted OAuth binding for Option 1 (server-side confidential exchange).
/// Never holds a `client_secret`: the exchange endpoint owns the confidential secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlassianHostedConfig {
    pub client_id: String,
    pub exchange_url: String,
    #[serde(default)]
    pub authorize_url: Option<String>,
    #[serde(default)]
    pub api_base: Option<String>,
    #[serde(default)]
    pub callback_port: u16,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AtlassianOAuthConfig {
    pub hosted: Option<AtlassianHostedConfig>,
    pub authorize_url_override: Option<String>,
    pub token_url_override: Option<String>,
    pub api_base_override: Option<String>,
}

impl AtlassianOAuthConfig {
    pub fn from_env_or_build() -> Self {
        let raw = std::env::var("YFORGE_ATLASSIAN_OAUTH")
            .ok()
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                option_env!("YFORGE_ATLASSIAN_OAUTH")
                    .map(str::to_owned)
                    .filter(|value| !value.trim().is_empty())
            });
        let hosted =
            raw.and_then(
                |json| match serde_json::from_str::<AtlassianHostedConfig>(&json) {
                    Ok(cfg)
                        if !cfg.client_id.trim().is_empty()
                            && !cfg.exchange_url.trim().is_empty() =>
                    {
                        Some(cfg)
                    }
                    Ok(_) | Err(_) => None,
                },
            );
        Self {
            hosted,
            ..Self::default()
        }
    }

    pub fn options(&self) -> AtlassianOAuthOptions {
        match &self.hosted {
            Some(hosted) => AtlassianOAuthOptions {
                hosted_available: true,
                hosted_unavailable_reason: None,
                storage_label: secure_storage_label().to_owned(),
                default_callback_port: hosted.callback_port,
            },
            None => AtlassianOAuthOptions {
                hosted_available: false,
                hosted_unavailable_reason: Some(HOSTED_MISSING_REASON.to_owned()),
                storage_label: secure_storage_label().to_owned(),
                default_callback_port: 0,
            },
        }
    }

    pub fn authorize_url(&self, hosted: Option<&AtlassianHostedConfig>) -> String {
        self.authorize_url_override
            .clone()
            .or_else(|| hosted.and_then(|cfg| cfg.authorize_url.clone()))
            .unwrap_or_else(|| ATLASSIAN_AUTHORIZE_URL.to_owned())
    }

    pub fn token_url(&self) -> String {
        self.token_url_override
            .clone()
            .unwrap_or_else(|| ATLASSIAN_TOKEN_URL.to_owned())
    }

    pub fn api_base(&self, hosted: Option<&AtlassianHostedConfig>) -> String {
        self.api_base_override
            .clone()
            .or_else(|| hosted.and_then(|cfg| cfg.api_base.clone()))
            .unwrap_or_else(|| ATLASSIAN_API_BASE.to_owned())
            .trim_end_matches('/')
            .to_owned()
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct CustomAtlassianOAuth {
    pub client_id: String,
    pub client_secret: String,
    pub callback_port: u16,
}

impl fmt::Debug for CustomAtlassianOAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CustomAtlassianOAuth")
            .field("client_id", &self.client_id)
            .field("client_secret", &"<redacted>")
            .field("callback_port", &self.callback_port)
            .finish()
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AtlassianTokenBundle {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: Option<i64>,
    pub auth_kind: AtlassianAuthKind,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub exchange_url: Option<String>,
    pub token_url: String,
    pub api_base: String,
    pub scopes: String,
}

impl fmt::Debug for AtlassianTokenBundle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AtlassianTokenBundle")
            .field("access_token", &"<redacted>")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "<redacted>"),
            )
            .field("expires_at", &self.expires_at)
            .field("auth_kind", &self.auth_kind)
            .field("client_id", &self.client_id)
            .field(
                "client_secret",
                &self.client_secret.as_ref().map(|_| "<redacted>"),
            )
            .field("exchange_url", &self.exchange_url)
            .finish()
    }
}

impl AtlassianTokenBundle {
    pub fn expired(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at.saturating_sub(EXPIRY_BUFFER_MS) <= now)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct AtlassianProfile {
    pub account_id: String,
    pub name: String,
    pub email: Option<String>,
    pub picture: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AccessibleResource {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(rename = "avatarUrl")]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

pub struct AtlassianAuthResult {
    pub bundle: AtlassianTokenBundle,
    pub profile: AtlassianProfile,
    pub resources: Vec<AccessibleResource>,
    pub callback_port: u16,
}

fn build_query(base: &str, params: &[(&str, &str)]) -> String {
    let query = params
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}?{query}")
}

fn extract_token_error(host: &str, status: u16, text: &str) -> PlatformError {
    let value: Option<Value> = serde_json::from_str(text).ok();
    let detail = value
        .as_ref()
        .and_then(|json| {
            json.get("error_description")
                .or_else(|| json.get("message"))
                .or_else(|| json.get("error"))
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .unwrap_or_else(|| {
            if text.trim().is_empty() {
                format!("HTTP {status}")
            } else {
                text.chars().take(240).collect()
            }
        });
    if status == 400 || status == 401 || status == 403 {
        PlatformError::AuthFailed {
            host: host.to_owned(),
            detail,
        }
    } else {
        PlatformError::Api {
            host: host.to_owned(),
            status,
            detail,
        }
    }
}

fn parse_token_reply(
    host: &str,
    status: u16,
    text: &str,
    fallback_refresh: Option<&str>,
    fallback_scopes: &str,
) -> Result<(String, Option<String>, Option<i64>, String)> {
    if !(200..300).contains(&status) {
        return Err(extract_token_error(host, status, text));
    }
    let json: Value = serde_json::from_str(text).map_err(|error| PlatformError::Api {
        host: host.to_owned(),
        status,
        detail: format!("unexpected token response: {error}"),
    })?;
    let access_token = json
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PlatformError::AuthFailed {
            host: host.to_owned(),
            detail: "the token response did not contain an access token".to_owned(),
        })?
        .to_owned();
    let refresh_token = json
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| fallback_refresh.map(str::to_owned));
    let expires_at = json
        .get("expires_in")
        .and_then(Value::as_i64)
        .map(|seconds| now_ms().saturating_add(seconds.saturating_mul(1000)));
    let scope = json
        .get("scope")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| fallback_scopes.to_owned());
    Ok((access_token, refresh_token, expires_at, scope))
}

async fn get_json_bearer<T: for<'de> Deserialize<'de>>(
    http: &reqwest::Client,
    url: &str,
    host: &str,
    token: &str,
    cancel: &CancelToken,
) -> Result<T> {
    check_cancel(cancel)?;
    let response = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| PlatformError::Network {
            host: host.to_owned(),
            detail: if error.is_timeout() {
                "the request timed out".to_owned()
            } else if error.is_connect() {
                "could not connect".to_owned()
            } else {
                "the request failed".to_owned()
            },
        })?;
    let status = response.status().as_u16();
    let text = response.text().await.map_err(|_| PlatformError::Network {
        host: host.to_owned(),
        detail: "failed reading response".to_owned(),
    })?;
    if !(200..300).contains(&status) {
        return Err(redacted(extract_token_error(host, status, &text), &[token]));
    }
    serde_json::from_str(&text).map_err(|error| {
        redacted(
            PlatformError::Api {
                host: host.to_owned(),
                status,
                detail: format!("unexpected JSON response: {error}"),
            },
            &[token],
        )
    })
}

pub async fn run_atlassian_oauth(
    config: &AtlassianOAuthConfig,
    custom: Option<&CustomAtlassianOAuth>,
    cancel: &CancelToken,
    on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
) -> Result<AtlassianAuthResult> {
    check_cancel(cancel)?;
    let (auth_kind, client_id, client_secret, exchange_url, callback_port, hosted_ref) =
        match custom {
            Some(byo) => {
                let cid = byo.client_id.trim();
                let csec = byo.client_secret.trim();
                if cid.is_empty() {
                    return Err(PlatformError::invalid(
                        "the Atlassian OAuth client ID is required",
                    ));
                }
                if csec.is_empty() {
                    return Err(PlatformError::invalid(
                        "the Atlassian OAuth client secret is required for a user-configured app",
                    ));
                }
                (
                    AtlassianAuthKind::Custom,
                    cid.to_owned(),
                    Some(csec.to_owned()),
                    None,
                    byo.callback_port,
                    None,
                )
            }
            None => {
                let hosted = config
                    .hosted
                    .as_ref()
                    .ok_or_else(|| PlatformError::invalid(HOSTED_MISSING_REASON))?;
                (
                    AtlassianAuthKind::Hosted,
                    hosted.client_id.trim().to_owned(),
                    None,
                    Some(hosted.exchange_url.trim().to_owned()),
                    hosted.callback_port,
                    Some(hosted),
                )
            }
        };

    let authorize_base = config.authorize_url(hosted_ref);
    let token_url = config.token_url();
    let api_base = config.api_base(hosted_ref);
    let host = yforge_core::jira_site_host(&api_base);

    let listener = TcpListener::bind(("127.0.0.1", callback_port)).map_err(|error| {
        PlatformError::Network {
            host: host.clone(),
            detail: format!("could not listen for the sign-in on port {callback_port}: {error}"),
        }
    })?;
    listener
        .set_nonblocking(true)
        .map_err(|error| PlatformError::Network {
            host: host.clone(),
            detail: format!("the sign-in listener failed: {error}"),
        })?;
    let bound_port = listener
        .local_addr()
        .map_err(|error| PlatformError::Network {
            host: host.clone(),
            detail: format!("the sign-in listener failed: {error}"),
        })?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{bound_port}/oauth/callback");
    let state = random_text()?;
    let (verifier, challenge) = pkce_pair()?;

    let authorize_url = build_query(
        &authorize_base,
        &[
            ("audience", "api.atlassian.com"),
            ("client_id", &client_id),
            ("scope", ATLASSIAN_SCOPES),
            ("redirect_uri", &redirect_uri),
            ("state", &state),
            ("response_type", "code"),
            ("prompt", "consent"),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ],
    );

    on_stage(AtlassianOAuthStage::Browser { url: authorize_url });
    let code = wait_for_code(&listener, &state, &host, cancel).await?;
    drop(listener);

    on_stage(AtlassianOAuthStage::Exchanging);
    let endpoint = exchange_url.as_deref().unwrap_or(&token_url);
    let exchange_host = yforge_core::jira_site_host(endpoint);
    let http = client(false, &exchange_host)?;
    let mut pairs = vec![
        ("grant_type".to_owned(), "authorization_code".to_owned()),
        ("client_id".to_owned(), client_id.clone()),
        ("code".to_owned(), code.clone()),
        ("redirect_uri".to_owned(), redirect_uri),
        ("code_verifier".to_owned(), verifier.clone()),
    ];
    if let Some(secret) = &client_secret {
        pairs.push(("client_secret".to_owned(), secret.clone()));
    }
    let secret_list: Vec<&str> = [
        Some(code.as_str()),
        Some(verifier.as_str()),
        client_secret.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let (status, text) = post_form(&http, endpoint, &exchange_host, pairs, None, cancel)
        .await
        .map_err(|error| redacted(error, &secret_list))?;
    let (access_token, refresh_token, expires_at, scopes) =
        parse_token_reply(&exchange_host, status, &text, None, ATLASSIAN_SCOPES)
            .map_err(|error| redacted(error, &secret_list))?;

    on_stage(AtlassianOAuthStage::DiscoveringSites);
    let api_http = client(false, &host)?;
    let profile: AtlassianProfile = get_json_bearer(
        &api_http,
        &format!("{api_base}/me"),
        &host,
        &access_token,
        cancel,
    )
    .await?;
    let resources: Vec<AccessibleResource> = get_json_bearer(
        &api_http,
        &format!("{api_base}/oauth/token/accessible-resources"),
        &host,
        &access_token,
        cancel,
    )
    .await?;

    on_stage(AtlassianOAuthStage::Completed);
    let bundle = AtlassianTokenBundle {
        access_token,
        refresh_token,
        expires_at,
        auth_kind,
        client_id,
        client_secret,
        exchange_url,
        token_url,
        api_base,
        scopes,
    };

    Ok(AtlassianAuthResult {
        bundle,
        profile,
        resources,
        callback_port: bound_port,
    })
}

pub async fn refresh_atlassian_bundle(
    current: &AtlassianTokenBundle,
    cancel: &CancelToken,
) -> Result<AtlassianTokenBundle> {
    check_cancel(cancel)?;
    let refresh_token = current
        .refresh_token
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PlatformError::AuthFailed {
            host: yforge_core::jira_site_host(&current.api_base),
            detail: "no Atlassian refresh token is stored; sign in with Atlassian again".to_owned(),
        })?;
    let endpoint = current
        .exchange_url
        .as_deref()
        .unwrap_or(&current.token_url);
    let host = yforge_core::jira_site_host(endpoint);
    let http = client(false, &host)?;
    let mut pairs = vec![
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("client_id".to_owned(), current.client_id.clone()),
        ("refresh_token".to_owned(), refresh_token.to_owned()),
    ];
    if let Some(secret) = &current.client_secret {
        pairs.push(("client_secret".to_owned(), secret.clone()));
    }
    let secrets: Vec<&str> = [
        Some(refresh_token),
        Some(current.access_token.as_str()),
        current.client_secret.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    let (status, text) = post_form(&http, endpoint, &host, pairs, None, cancel)
        .await
        .map_err(|error| redacted(error, &secrets))?;
    let (access_token, next_refresh, expires_at, scopes) = parse_token_reply(
        &host,
        status,
        &text,
        current.refresh_token.as_deref(),
        &current.scopes,
    )
    .map_err(|error| redacted(error, &secrets))?;

    Ok(AtlassianTokenBundle {
        access_token,
        refresh_token: next_refresh,
        expires_at,
        auth_kind: current.auth_kind,
        client_id: current.client_id.clone(),
        client_secret: current.client_secret.clone(),
        exchange_url: current.exchange_url.clone(),
        token_url: current.token_url.clone(),
        api_base: current.api_base.clone(),
        scopes,
    })
}
