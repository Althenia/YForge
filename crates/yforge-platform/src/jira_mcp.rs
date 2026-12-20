use std::net::TcpListener;
use std::path::Path;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use yforge_core::{AtlassianOAuthStage, CancelToken};

use crate::error::{PlatformError, Result};
use crate::http::encode;
use crate::jira_mcp_rpc;
use crate::jira_service::{host_cred_error, valid_atlassian_cloud_origin};
use crate::oauth::{
    base64url_encode, check_cancel, client, now_ms, pkce_pair, post_form, random_text, redacted,
    sha256, wait_for_code,
};
use crate::service::PlatformService;

const PROD_MCP_ORIGIN: &str = "https://mcp.atlassian.com";
const PROD_AUTH_ORIGIN: &str = "https://auth.atlassian.com";
const MCP_RESOURCE_PATH: &str = "/v2/mcp";
const PROTECTED_RESOURCE_METADATA_PATH: &str = "/.well-known/oauth-protected-resource/v2/mcp";
const AUTH_SERVER_METADATA_PREFIX: &str = "/.well-known/oauth-authorization-server/";
const DCR_SUFFIX: &str = "/dcr/register";
const AUTHORIZE_PATH: &str = "/authorize";
const TOKEN_PATH: &str = "/oauth/token";
const REQUIRED_SCOPE: &str = "read:jira:agent-interface";
const OFFLINE_SCOPE: &str = "offline_access";
const REQUESTED_SCOPES: &str = "read:jira:agent-interface offline_access";
const TOKEN_AUTH_METHOD: &str = "client_secret_post";
const CALLBACK_PATH: &str = "/oauth/callback";
const CLIENT_NAME: &str = "YForge";
const EXPIRY_BUFFER_MS: i64 = 60_000;
const SECRET_EXPIRY_BUFFER_SECS: i64 = 60;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpIssue {
    pub key: String,
    pub summary: String,
    pub status: String,
}

#[derive(Clone)]
struct McpOrigins {
    mcp_origin: String,
    auth_origin: String,
    resource_url: String,
}

impl McpOrigins {
    fn for_service(service: &PlatformService) -> Result<Self> {
        #[cfg(test)]
        if let Some(origin) = service.jira_mcp_test_origin.as_deref() {
            let base = valid_test_loopback_origin(origin)?;
            return Ok(Self {
                resource_url: format!("{base}{MCP_RESOURCE_PATH}"),
                mcp_origin: base.clone(),
                auth_origin: base,
            });
        }
        let _ = service;
        Ok(Self {
            mcp_origin: PROD_MCP_ORIGIN.to_owned(),
            auth_origin: PROD_AUTH_ORIGIN.to_owned(),
            resource_url: format!("{PROD_MCP_ORIGIN}{MCP_RESOURCE_PATH}"),
        })
    }

    fn protected_resource_metadata_url(&self) -> String {
        format!("{}{PROTECTED_RESOURCE_METADATA_PATH}", self.mcp_origin)
    }

    fn auth_server_metadata_url(&self, issuer_segment: &str) -> String {
        format!(
            "{}{AUTH_SERVER_METADATA_PREFIX}{issuer_segment}",
            self.auth_origin
        )
    }

    fn expected_authorize_url(&self) -> String {
        format!("{}{AUTHORIZE_PATH}", self.auth_origin)
    }

    fn expected_token_url(&self) -> String {
        format!("{}{TOKEN_PATH}", self.auth_origin)
    }
}

#[derive(Deserialize)]
struct ProtectedResourceMeta {
    resource: String,
    authorization_servers: Vec<String>,
    #[serde(default)]
    scopes_supported: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct AuthServerMeta {
    issuer: String,
    registration_endpoint: String,
    authorization_endpoint: String,
    token_endpoint: String,
    #[serde(default)]
    code_challenge_methods_supported: Vec<String>,
    #[serde(default)]
    token_endpoint_auth_methods_supported: Vec<String>,
}

#[derive(Deserialize)]
struct RegistrationReply {
    client_id: String,
    client_secret: String,
    #[serde(default)]
    token_endpoint_auth_method: Option<String>,
    #[serde(default)]
    client_secret_expires_at: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
    #[serde(default)]
    scope: Option<String>,
}

#[derive(Clone)]
struct DiscoveredEndpoints {
    resource: String,
    issuer: String,
    registration_endpoint: String,
    authorization_endpoint: String,
    token_endpoint: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct McpClientRegistration {
    issuer: String,
    resource: String,
    client_id: String,
    client_secret: String,
    #[serde(default)]
    client_secret_expires_at: Option<i64>,
    token_endpoint: String,
    authorization_endpoint: String,
    registration_endpoint: String,
    token_endpoint_auth_method: String,
    scopes: String,
    redirect_uri: String,
}

impl McpClientRegistration {
    fn secret_expired(&self, now_secs: i64) -> bool {
        match self.client_secret_expires_at {
            None | Some(0) => false,
            Some(expires_at) => expires_at <= now_secs.saturating_add(SECRET_EXPIRY_BUFFER_SECS),
        }
    }

    fn matches(&self, discovered: &DiscoveredEndpoints) -> bool {
        self.issuer == discovered.issuer
            && self.resource == discovered.resource
            && self.token_endpoint == discovered.token_endpoint
            && self.authorization_endpoint == discovered.authorization_endpoint
            && self.registration_endpoint == discovered.registration_endpoint
            && self.token_endpoint_auth_method == TOKEN_AUTH_METHOD
            && !self.client_id.trim().is_empty()
            && !self.client_secret.trim().is_empty()
            && has_scope(&self.scopes, REQUIRED_SCOPE)
            && !self.secret_expired(now_ms() / 1000)
    }

    fn matches_conn(&self, conn: &McpConnectionRecord) -> bool {
        self.issuer == conn.issuer
            && self.resource == conn.resource
            && self.client_id == conn.client_id
            && self.token_endpoint == conn.token_endpoint
            && self.token_endpoint_auth_method == TOKEN_AUTH_METHOD
            && !self.client_id.trim().is_empty()
            && !self.client_secret.trim().is_empty()
            && !self.secret_expired(now_ms() / 1000)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct McpConnectionRecord {
    site: String,
    cloud_id: String,
    issuer: String,
    resource: String,
    client_id: String,
    token_endpoint: String,
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_at: Option<i64>,
    scopes: String,
}

impl McpConnectionRecord {
    fn expired(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at.saturating_sub(EXPIRY_BUFFER_MS) <= now)
    }
}

#[cfg(test)]
fn valid_test_loopback_origin(text: &str) -> Result<String> {
    let trimmed = text.trim().trim_end_matches('/');
    let rest = trimmed
        .strip_prefix("http://127.0.0.1:")
        .ok_or_else(|| PlatformError::invalid("test MCP origin must be http://127.0.0.1:<port>"))?;
    let port: u16 = rest
        .parse()
        .map_err(|_| PlatformError::invalid("test MCP origin port is invalid"))?;
    if port == 0 {
        return Err(PlatformError::invalid(
            "test MCP origin port must be non-zero",
        ));
    }
    Ok(format!("http://127.0.0.1:{port}"))
}

fn normalize_site_origin(text: &str) -> Result<String> {
    let trimmed = text.trim();
    let url = Url::parse(trimmed)
        .map_err(|_| PlatformError::invalid("enter an https://*.atlassian.net site URL"))?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return valid_atlassian_cloud_origin(trimmed);
    }
    let host = url
        .host_str()
        .ok_or_else(|| PlatformError::invalid("enter an https://*.atlassian.net site URL"))?;
    valid_atlassian_cloud_origin(&format!("https://{host}"))
}

fn profile_key(dir: &Path) -> Result<String> {
    let list = yforge_core::profiles_list(dir)?;
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut input = Vec::new();
    input.extend_from_slice(canonical.as_os_str().as_encoded_bytes());
    input.push(0);
    input.extend_from_slice(list.active.as_bytes());
    Ok(base64url_encode(&sha256(&input)))
}

fn reg_key(profile: &str) -> String {
    format!("jira.mcp.reg.{profile}")
}

fn conn_key(profile: &str) -> String {
    format!("jira.mcp.conn.{profile}")
}

fn lock_key(profile: &str) -> String {
    format!("jira.mcp.{profile}")
}

fn has_scope(scope_str: &str, wanted: &str) -> bool {
    scope_str.split_whitespace().any(|item| item == wanted)
}

fn validate_issuer(issuer: &str, auth_origin: &str) -> Result<(String, String)> {
    let trimmed = issuer.trim().trim_end_matches('/');
    let Some(segment) = trimmed
        .strip_prefix(auth_origin)
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return Err(PlatformError::invalid(
            "authorization server issuer must use the expected Atlassian origin",
        ));
    };
    let segment_ok = !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if !segment_ok {
        return Err(PlatformError::invalid(
            "authorization server issuer must have a single safe path segment",
        ));
    }
    Ok((format!("{auth_origin}/{segment}"), segment.to_owned()))
}

fn validate_exact_endpoint(url: &str, expected: &str, label: &str) -> Result<String> {
    if url.trim() != expected {
        return Err(PlatformError::invalid(format!(
            "{label} did not match the expected Atlassian endpoint"
        )));
    }
    Ok(expected.to_owned())
}

fn validate_issue_key(text: &str) -> Result<String> {
    let key = text.trim();
    let valid = !key.is_empty()
        && key.len() <= 64
        && key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'));
    if !valid {
        return Err(PlatformError::invalid(
            "enter a valid Jira issue key such as PROJ-123",
        ));
    }
    Ok(key.to_owned())
}

fn build_query(base: &str, params: &[(&str, &str)]) -> String {
    let query = params
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{base}?{query}")
}

fn parse_loopback_port(redirect_uri: &str) -> Option<u16> {
    let port: u16 = redirect_uri
        .strip_prefix("http://127.0.0.1:")?
        .strip_suffix(CALLBACK_PATH)?
        .parse()
        .ok()?;
    (port != 0).then_some(port)
}

fn bind_callback(preferred_port: Option<u16>, host: &str) -> Result<(TcpListener, String)> {
    let listener = preferred_port
        .and_then(|port| TcpListener::bind(("127.0.0.1", port)).ok())
        .map_or_else(
            || {
                TcpListener::bind(("127.0.0.1", 0)).map_err(|error| PlatformError::Network {
                    host: host.to_owned(),
                    detail: format!("could not listen for Jira sign-in callback: {error}"),
                })
            },
            Ok,
        )?;
    listener
        .set_nonblocking(true)
        .map_err(|error| PlatformError::Network {
            host: host.to_owned(),
            detail: format!("the sign-in listener failed: {error}"),
        })?;
    let bound_port = listener
        .local_addr()
        .map_err(|error| PlatformError::Network {
            host: host.to_owned(),
            detail: format!("the sign-in listener failed: {error}"),
        })?
        .port();
    Ok((
        listener,
        format!("http://127.0.0.1:{bound_port}{CALLBACK_PATH}"),
    ))
}

fn network_error(host: &str, error: &reqwest::Error) -> PlatformError {
    let detail = if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "could not connect"
    } else {
        "the request failed"
    };
    PlatformError::Network {
        host: host.to_owned(),
        detail: detail.to_owned(),
    }
}

async fn get_metadata<T: for<'de> Deserialize<'de>>(
    http: &reqwest::Client,
    url: &str,
    host: &str,
    label: &str,
    cancel: &CancelToken,
) -> Result<T> {
    check_cancel(cancel)?;
    let response = http
        .get(url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|error| network_error(host, &error))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(PlatformError::Api {
            host: host.to_owned(),
            status,
            detail: format!("{label} returned HTTP {status}"),
        });
    }
    let text = response.text().await.map_err(|_| PlatformError::Network {
        host: host.to_owned(),
        detail: "failed reading response".to_owned(),
    })?;
    check_cancel(cancel)?;
    serde_json::from_str(&text).map_err(|_| PlatformError::Api {
        host: host.to_owned(),
        status,
        detail: format!("{label} returned invalid JSON"),
    })
}

async fn discover_endpoints(
    origins: &McpOrigins,
    cancel: &CancelToken,
) -> Result<DiscoveredEndpoints> {
    let mcp_host = yforge_core::jira_site_host(&origins.mcp_origin);
    let auth_host = yforge_core::jira_site_host(&origins.auth_origin);
    let mcp_http = client(false, &mcp_host)?;
    let pr_meta: ProtectedResourceMeta = get_metadata(
        &mcp_http,
        &origins.protected_resource_metadata_url(),
        &mcp_host,
        "protected resource metadata",
        cancel,
    )
    .await?;

    if pr_meta.resource != origins.resource_url {
        return Err(PlatformError::invalid(
            "protected resource metadata did not match the expected Atlassian MCP resource",
        ));
    }
    if let Some(scopes) = pr_meta.scopes_supported {
        if !scopes.iter().any(|s| s == REQUIRED_SCOPE) || !scopes.iter().any(|s| s == OFFLINE_SCOPE)
        {
            return Err(PlatformError::invalid(
                "protected resource metadata does not advertise the required Jira MCP scopes",
            ));
        }
    }
    let (issuer, issuer_segment) = pr_meta
        .authorization_servers
        .iter()
        .find_map(|entry| validate_issuer(entry, &origins.auth_origin).ok())
        .ok_or_else(|| {
            PlatformError::invalid(
                "protected resource metadata did not include a valid Atlassian authorization server",
            )
        })?;

    let auth_http = client(false, &auth_host)?;
    let as_meta: AuthServerMeta = get_metadata(
        &auth_http,
        &origins.auth_server_metadata_url(&issuer_segment),
        &auth_host,
        "authorization server metadata",
        cancel,
    )
    .await?;

    if as_meta.issuer.trim().trim_end_matches('/') != issuer {
        return Err(PlatformError::invalid(
            "authorization server metadata issuer did not match the protected resource metadata",
        ));
    }
    if !as_meta
        .code_challenge_methods_supported
        .iter()
        .any(|m| m == "S256")
    {
        return Err(PlatformError::invalid(
            "authorization server does not advertise PKCE S256 support",
        ));
    }
    if !as_meta
        .token_endpoint_auth_methods_supported
        .iter()
        .any(|m| m == TOKEN_AUTH_METHOD)
    {
        return Err(PlatformError::invalid(
            "authorization server does not advertise client_secret_post support",
        ));
    }

    let registration_endpoint = validate_exact_endpoint(
        &as_meta.registration_endpoint,
        &format!("{issuer}{DCR_SUFFIX}"),
        "registration_endpoint",
    )?;
    let authorization_endpoint = validate_exact_endpoint(
        &as_meta.authorization_endpoint,
        &origins.expected_authorize_url(),
        "authorization_endpoint",
    )?;
    let token_endpoint = validate_exact_endpoint(
        &as_meta.token_endpoint,
        &origins.expected_token_url(),
        "token_endpoint",
    )?;

    Ok(DiscoveredEndpoints {
        resource: origins.resource_url.clone(),
        issuer,
        registration_endpoint,
        authorization_endpoint,
        token_endpoint,
    })
}

async fn register_client(
    discovered: &DiscoveredEndpoints,
    redirect_uri: &str,
    cancel: &CancelToken,
) -> Result<McpClientRegistration> {
    check_cancel(cancel)?;
    let host = yforge_core::jira_site_host(&discovered.registration_endpoint);
    let http = client(false, &host)?;
    let body = serde_json::to_string(&serde_json::json!({
        "client_name": CLIENT_NAME,
        "application_type": "native",
        "redirect_uris": [redirect_uri],
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": TOKEN_AUTH_METHOD,
        "scope": REQUESTED_SCOPES,
    }))
    .map_err(|_| PlatformError::invalid("failed encoding client registration request"))?;
    let response = http
        .post(&discovered.registration_endpoint)
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| network_error(&host, &error))?;
    let status = response.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(PlatformError::Api {
            host,
            status,
            detail: format!("dynamic client registration returned HTTP {status}"),
        });
    }
    let text = response.text().await.map_err(|_| PlatformError::Network {
        host: host.clone(),
        detail: "failed reading registration response".to_owned(),
    })?;
    check_cancel(cancel)?;
    let reply: RegistrationReply = serde_json::from_str(&text).map_err(|_| PlatformError::Api {
        host: host.clone(),
        status,
        detail: "dynamic client registration returned invalid JSON".to_owned(),
    })?;
    let client_id = reply.client_id.trim().to_owned();
    if client_id.is_empty() {
        return Err(PlatformError::invalid(
            "client registration response did not include a client_id",
        ));
    }
    let client_secret = reply.client_secret.trim().to_owned();
    if client_secret.is_empty() {
        return Err(PlatformError::invalid(
            "client registration response did not include a client_secret",
        ));
    }
    if reply
        .token_endpoint_auth_method
        .as_deref()
        .is_some_and(|method| method != TOKEN_AUTH_METHOD)
    {
        return Err(redacted(
            PlatformError::invalid(
                "client registration returned an unsupported token_endpoint_auth_method",
            ),
            &[client_secret.as_str()],
        ));
    }
    let registration = McpClientRegistration {
        issuer: discovered.issuer.clone(),
        resource: discovered.resource.clone(),
        client_id,
        client_secret,
        client_secret_expires_at: reply.client_secret_expires_at,
        token_endpoint: discovered.token_endpoint.clone(),
        authorization_endpoint: discovered.authorization_endpoint.clone(),
        registration_endpoint: discovered.registration_endpoint.clone(),
        token_endpoint_auth_method: TOKEN_AUTH_METHOD.to_owned(),
        scopes: reply.scope.unwrap_or_else(|| REQUESTED_SCOPES.to_owned()),
        redirect_uri: redirect_uri.to_owned(),
    };
    if registration.secret_expired(now_ms() / 1000) {
        return Err(redacted(
            PlatformError::invalid("issued client registration secret is already expired"),
            &[registration.client_secret.as_str()],
        ));
    }
    if !has_scope(&registration.scopes, REQUIRED_SCOPE) {
        return Err(redacted(
            PlatformError::invalid(
                "issued client registration does not include required Jira MCP scopes",
            ),
            &[registration.client_secret.as_str()],
        ));
    }
    Ok(registration)
}

fn parse_token_reply(
    host: &str,
    status: u16,
    text: &str,
    fallback_refresh: Option<&str>,
    fallback_scopes: &str,
) -> Result<(String, Option<String>, Option<i64>, String)> {
    if !(200..300).contains(&status) {
        return Err(if matches!(status, 400 | 401 | 403) {
            PlatformError::AuthFailed {
                host: host.to_owned(),
                detail: format!("token endpoint returned HTTP {status}"),
            }
        } else {
            PlatformError::Api {
                host: host.to_owned(),
                status,
                detail: format!("token endpoint returned HTTP {status}"),
            }
        });
    }
    let reply: TokenReply = serde_json::from_str(text).map_err(|_| PlatformError::Api {
        host: host.to_owned(),
        status,
        detail: "token endpoint returned invalid JSON".to_owned(),
    })?;
    if reply.access_token.is_empty() {
        return Err(PlatformError::AuthFailed {
            host: host.to_owned(),
            detail: "the token response did not contain an access token".to_owned(),
        });
    }
    let refresh_token = reply
        .refresh_token
        .filter(|value| !value.is_empty())
        .or_else(|| fallback_refresh.map(str::to_owned));
    let expires_at = reply
        .expires_in
        .map(|seconds| now_ms().saturating_add(seconds.saturating_mul(1000)));
    let scopes = reply.scope.unwrap_or_else(|| fallback_scopes.to_owned());
    if !has_scope(&scopes, REQUIRED_SCOPE) {
        return Err(redacted(
            PlatformError::AuthFailed {
                host: host.to_owned(),
                detail: "token response did not grant required Jira MCP scope".to_owned(),
            },
            &[reply.access_token.as_str()],
        ));
    }
    Ok((reply.access_token, refresh_token, expires_at, scopes))
}

fn load_registration(
    service: &PlatformService,
    profile: &str,
) -> Result<Option<McpClientRegistration>> {
    let Some(raw) = service
        .atlassian_secrets
        .get(&reg_key(profile))
        .map_err(host_cred_error)?
    else {
        return Ok(None);
    };
    Ok(serde_json::from_str(&raw).ok())
}

fn save_registration(
    service: &PlatformService,
    profile: &str,
    registration: &McpClientRegistration,
) -> Result<()> {
    let json = serde_json::to_string(registration).map_err(|_| PlatformError::Secrets {
        detail: "failed encoding Jira MCP client registration".to_owned(),
    })?;
    service
        .atlassian_secrets
        .set(&reg_key(profile), &json)
        .map_err(host_cred_error)
}

fn load_connection(
    service: &PlatformService,
    profile: &str,
) -> Result<Option<McpConnectionRecord>> {
    let Some(raw) = service
        .atlassian_secrets
        .get(&conn_key(profile))
        .map_err(host_cred_error)?
    else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|_| PlatformError::Secrets {
            detail: "stored Jira MCP connection is unreadable; reconnect Jira".to_owned(),
        })
}

fn save_connection(
    service: &PlatformService,
    profile: &str,
    connection: &McpConnectionRecord,
) -> Result<()> {
    let json = serde_json::to_string(connection).map_err(|_| PlatformError::Secrets {
        detail: "failed encoding Jira MCP connection".to_owned(),
    })?;
    service
        .atlassian_secrets
        .set(&conn_key(profile), &json)
        .map_err(host_cred_error)
}

fn commit_registration_and_connection(
    service: &PlatformService,
    profile: &str,
    previous_reg: Option<&McpClientRegistration>,
    next_reg: &McpClientRegistration,
    persist_reg_now: bool,
    conn: &McpConnectionRecord,
) -> Result<()> {
    if persist_reg_now {
        save_registration(service, profile, next_reg)?;
    }
    if let Err(error) = save_connection(service, profile, conn) {
        if persist_reg_now {
            match previous_reg {
                Some(prev) => {
                    let _ = save_registration(service, profile, prev);
                }
                None => {
                    let _ = service.atlassian_secrets.delete(&reg_key(profile));
                }
            }
        }
        return Err(error);
    }
    Ok(())
}

async fn refresh_connection(
    service: &PlatformService,
    profile: &str,
    origins: &McpOrigins,
    current: &McpConnectionRecord,
    cancel: &CancelToken,
) -> Result<McpConnectionRecord> {
    check_cancel(cancel)?;
    let expected_token_url = origins.expected_token_url();
    if current.token_endpoint != expected_token_url {
        return Err(PlatformError::AuthFailed {
            host: yforge_core::jira_site_host(&origins.auth_origin),
            detail: "stored Jira MCP connection uses an untrusted token endpoint; reconnect Jira"
                .to_owned(),
        });
    }
    let reg = load_registration(service, profile)?.ok_or_else(|| PlatformError::AuthFailed {
        host: yforge_core::jira_site_host(&expected_token_url),
        detail: "no matching Jira MCP client registration is stored; reconnect Jira".to_owned(),
    })?;
    if !reg.matches_conn(current) {
        return Err(PlatformError::AuthFailed {
            host: yforge_core::jira_site_host(&expected_token_url),
            detail: "stored Jira MCP registration is expired or mismatched; reconnect Jira"
                .to_owned(),
        });
    }
    let refresh_token = current
        .refresh_token
        .as_deref()
        .filter(|value| !value.is_empty())
        .ok_or_else(|| PlatformError::AuthFailed {
            host: yforge_core::jira_site_host(&expected_token_url),
            detail: "no Jira MCP refresh token is stored; reconnect Jira".to_owned(),
        })?;
    let host = yforge_core::jira_site_host(&expected_token_url);
    let http = client(false, &host)?;
    let pairs = vec![
        ("grant_type".to_owned(), "refresh_token".to_owned()),
        ("client_id".to_owned(), reg.client_id.clone()),
        ("client_secret".to_owned(), reg.client_secret.clone()),
        ("refresh_token".to_owned(), refresh_token.to_owned()),
        ("resource".to_owned(), current.resource.clone()),
    ];
    let secrets = [
        refresh_token,
        current.access_token.as_str(),
        reg.client_secret.as_str(),
    ];
    let (status, text) = post_form(&http, &expected_token_url, &host, pairs, None, cancel)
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
    let updated = McpConnectionRecord {
        site: current.site.clone(),
        cloud_id: current.cloud_id.clone(),
        issuer: current.issuer.clone(),
        resource: current.resource.clone(),
        client_id: current.client_id.clone(),
        token_endpoint: expected_token_url,
        access_token,
        refresh_token: next_refresh,
        expires_at,
        scopes,
    };
    save_connection(service, profile, &updated)?;
    Ok(updated)
}

impl PlatformService {
    #[cfg(test)]
    pub fn with_jira_mcp_test_origin(mut self, origin: &str) -> Self {
        self.jira_mcp_test_origin = Some(origin.to_owned());
        self
    }

    pub async fn jira_mcp_connect(
        &self,
        dir: &Path,
        site_url: &str,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<String> {
        let site = normalize_site_origin(site_url)?;
        check_cancel(cancel)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;

        let discovered = discover_endpoints(&origins, cancel).await?;
        check_cancel(cancel)?;

        let auth_host = yforge_core::jira_site_host(&origins.auth_origin);
        let existing_conn = load_connection(self, &profile)?;
        let previous_reg = load_registration(self, &profile)?;
        let reusable_reg = previous_reg.as_ref().filter(|reg| reg.matches(&discovered));
        let preferred_port = reusable_reg.and_then(|reg| parse_loopback_port(&reg.redirect_uri));

        let (listener, redirect_uri) = bind_callback(preferred_port, &auth_host)?;
        let (registration, newly_registered) = match reusable_reg {
            Some(reg) if reg.redirect_uri == redirect_uri => (reg.clone(), false),
            _ => (
                register_client(&discovered, &redirect_uri, cancel).await?,
                true,
            ),
        };
        let defer_reg_save = if newly_registered && existing_conn.is_none() {
            save_registration(self, &profile, &registration)?;
            false
        } else {
            newly_registered
        };
        check_cancel(cancel)?;

        let state = random_text()?;
        let (verifier, challenge) = pkce_pair()?;
        let authorize_url = build_query(
            &registration.authorization_endpoint,
            &[
                ("client_id", &registration.client_id),
                ("scope", REQUESTED_SCOPES),
                ("redirect_uri", &redirect_uri),
                ("state", &state),
                ("response_type", "code"),
                ("prompt", "consent"),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("resource", &registration.resource),
            ],
        );

        on_stage(AtlassianOAuthStage::Browser { url: authorize_url });
        let code = wait_for_code(&listener, &state, &auth_host, cancel)
            .await
            .map_err(|error| match error {
                PlatformError::AuthFailed { host, .. } => PlatformError::AuthFailed {
                    host,
                    detail: "Atlassian sign-in was cancelled or denied; try again".to_owned(),
                },
                other => redacted(
                    other,
                    &[
                        state.as_str(),
                        verifier.as_str(),
                        registration.client_secret.as_str(),
                    ],
                ),
            })?;
        drop(listener);

        on_stage(AtlassianOAuthStage::Exchanging);
        let http = client(false, &auth_host)?;
        let pairs = vec![
            ("grant_type".to_owned(), "authorization_code".to_owned()),
            ("client_id".to_owned(), registration.client_id.clone()),
            (
                "client_secret".to_owned(),
                registration.client_secret.clone(),
            ),
            ("code".to_owned(), code.clone()),
            ("redirect_uri".to_owned(), redirect_uri),
            ("code_verifier".to_owned(), verifier.clone()),
            ("resource".to_owned(), registration.resource.clone()),
        ];
        let secret_list = [
            code.as_str(),
            verifier.as_str(),
            registration.client_secret.as_str(),
        ];
        let (status, text) = post_form(
            &http,
            &registration.token_endpoint,
            &auth_host,
            pairs,
            None,
            cancel,
        )
        .await
        .map_err(|error| redacted(error, &secret_list))?;
        let (access_token, refresh_token, expires_at, scopes) =
            parse_token_reply(&auth_host, status, &text, None, REQUESTED_SCOPES)
                .map_err(|error| redacted(error, &secret_list))?;

        on_stage(AtlassianOAuthStage::DiscoveringSites);
        check_cancel(cancel)?;
        let cloud_id = jira_mcp_rpc::cloud_id(&registration.resource, &access_token, &site)
            .await
            .map_err(|error| {
                let mut secrets = vec![access_token.as_str(), registration.client_secret.as_str()];
                if let Some(ref rt) = refresh_token {
                    secrets.push(rt.as_str());
                }
                redacted(error, &secrets)
            })?;
        check_cancel(cancel)?;

        let conn = McpConnectionRecord {
            site: site.clone(),
            cloud_id,
            issuer: registration.issuer.clone(),
            resource: registration.resource.clone(),
            client_id: registration.client_id.clone(),
            token_endpoint: registration.token_endpoint.clone(),
            access_token,
            refresh_token,
            expires_at,
            scopes,
        };
        commit_registration_and_connection(
            self,
            &profile,
            previous_reg.as_ref(),
            &registration,
            defer_reg_save,
            &conn,
        )?;
        on_stage(AtlassianOAuthStage::Completed);
        Ok(site)
    }

    pub fn jira_mcp_site(&self, dir: &Path) -> Result<Option<String>> {
        let profile = profile_key(dir)?;
        let Some(conn) = load_connection(self, &profile)? else {
            return Ok(None);
        };
        let site = valid_atlassian_cloud_origin(&conn.site)?;
        Ok(Some(site))
    }

    pub async fn jira_mcp_issue(&self, dir: &Path, key: &str) -> Result<JiraMcpIssue> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;

        let mut conn = load_connection(self, &profile)?.ok_or_else(|| {
            PlatformError::invalid("no Jira MCP connection is active; connect a Jira site first")
        })?;
        if conn.resource != origins.resource_url {
            return Err(PlatformError::AuthFailed {
                host: yforge_core::jira_site_host(&origins.mcp_origin),
                detail: "stored Jira MCP connection targets a different resource; reconnect Jira"
                    .to_owned(),
            });
        }
        if validate_issuer(&conn.issuer, &origins.auth_origin).is_err() {
            return Err(PlatformError::AuthFailed {
                host: yforge_core::jira_site_host(&origins.auth_origin),
                detail: "stored Jira MCP connection uses an untrusted issuer; reconnect Jira"
                    .to_owned(),
            });
        }
        if conn.token_endpoint != origins.expected_token_url() {
            return Err(PlatformError::AuthFailed {
                host: yforge_core::jira_site_host(&origins.auth_origin),
                detail:
                    "stored Jira MCP connection uses an untrusted token endpoint; reconnect Jira"
                        .to_owned(),
            });
        }
        if !has_scope(&conn.scopes, REQUIRED_SCOPE) {
            return Err(PlatformError::AuthFailed {
                host: yforge_core::jira_site_host(&origins.mcp_origin),
                detail: "stored Jira MCP connection lacks required Jira scope; reconnect Jira"
                    .to_owned(),
            });
        }
        if conn.expired(now_ms()) {
            let cancel = CancelToken::new();
            conn = refresh_connection(self, &profile, &origins, &conn, &cancel).await?;
        }
        jira_mcp_rpc::issue(
            &conn.resource,
            &conn.access_token,
            &conn.cloud_id,
            &issue_key,
        )
        .await
        .map_err(|error| {
            let mut secrets = vec![conn.access_token.as_str()];
            if let Some(ref rt) = conn.refresh_token {
                secrets.push(rt.as_str());
            }
            redacted(error, &secrets)
        })
    }

    pub async fn jira_mcp_disconnect(&self, dir: &Path) -> Result<()> {
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        self.atlassian_secrets
            .delete(&conn_key(&profile))
            .map_err(host_cred_error)
    }
}
