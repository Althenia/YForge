use std::net::TcpListener;
use std::path::Path;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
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
const CANONICAL_MCP_SCOPES: &[&str] = &[
    "read:me",
    "read:account",
    "offline_access",
    "email",
    "read:jira:agent-interface",
    "write:jira:agent-interface",
    "search:jira:agent-interface",
];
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpUser {
    pub account_id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpSiteResource {
    pub cloud_id: String,
    pub url: String,
    pub name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpCapabilities {
    #[serde(default)]
    pub can_search: bool,
    #[serde(default)]
    pub can_comment: bool,
    #[serde(default)]
    pub can_transition: bool,
    #[serde(default)]
    pub can_edit_issue: bool,
    #[serde(default)]
    pub can_assign: bool,
    #[serde(default)]
    pub can_download_attachments: bool,
    #[serde(default)]
    pub available_tools: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpConnectResult {
    pub user: JiraMcpUser,
    pub sites: Vec<JiraMcpSiteResource>,
    pub capabilities: JiraMcpCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpAccountSummary {
    pub account_id: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub avatar_url: Option<String>,
    pub sites: Vec<JiraMcpSiteResource>,
    pub capabilities: JiraMcpCapabilities,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    #[serde(default)]
    pub author_name: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub content_url: Option<String>,
    #[serde(default)]
    pub thumbnail_url: Option<String>,
    pub downloadable: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JiraMcpComment {
    pub id: String,
    pub author_name: String,
    #[serde(default)]
    pub author_account_id: Option<String>,
    #[serde(default)]
    pub author_avatar: Option<String>,
    #[serde(default)]
    pub body_adf: Option<Value>,
    pub body_text: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpIssueSummary {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    pub project: String,
    #[serde(default)]
    pub assignee: Option<String>,
    pub updated_at: String,
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JiraMcpIssueDetail {
    pub key: String,
    pub summary: String,
    #[serde(default)]
    pub description_adf: Option<Value>,
    pub description_text: String,
    pub status: String,
    pub status_category: String,
    pub issue_type: String,
    pub project_key: String,
    #[serde(default)]
    pub priority: Option<String>,
    #[serde(default)]
    pub assignee_name: Option<String>,
    #[serde(default)]
    pub assignee_account_id: Option<String>,
    #[serde(default)]
    pub assignee_avatar: Option<String>,
    #[serde(default)]
    pub reporter_name: Option<String>,
    #[serde(default)]
    pub reporter_avatar: Option<String>,
    #[serde(default)]
    pub created_at: Option<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub parent_key: Option<String>,
    #[serde(default)]
    pub parent_summary: Option<String>,
    #[serde(default)]
    pub attachments: Vec<JiraMcpAttachment>,
    #[serde(default)]
    pub comments: Vec<JiraMcpComment>,
    pub web_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpSearchResult {
    pub issues: Vec<JiraMcpIssueSummary>,
    #[serde(default)]
    pub next_page_token: Option<String>,
    #[serde(default)]
    pub total: Option<u32>,
    pub is_last: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpProject {
    #[serde(default)]
    pub id: Option<String>,
    pub key: String,
    pub name: String,
    #[serde(default)]
    pub avatar_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpTransition {
    pub id: String,
    pub name: String,
    pub to_status: String,
    pub to_category: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpRemoteLink {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub relationship: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraMcpIssueEditInput {
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub description_text: Option<String>,
    #[serde(default)]
    pub priority_name: Option<String>,
    #[serde(default)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    pub assignee_account_id: Option<String>,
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
    requested_scopes: String,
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

    fn matches_conn(&self, conn: &McpAccountRecord) -> bool {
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
struct LegacyMcpConnectionRecord {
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

#[derive(Clone, Serialize, Deserialize)]
struct McpAccountRecord {
    user: JiraMcpUser,
    sites: Vec<JiraMcpSiteResource>,
    #[serde(default)]
    capabilities: JiraMcpCapabilities,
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

impl McpAccountRecord {
    fn expired(&self, now: i64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| expires_at.saturating_sub(EXPIRY_BUFFER_MS) <= now)
    }

    fn primary_site(&self) -> Option<&JiraMcpSiteResource> {
        self.sites.first()
    }

    fn summary(&self) -> JiraMcpAccountSummary {
        JiraMcpAccountSummary {
            account_id: self.user.account_id.clone(),
            display_name: self.user.display_name.clone(),
            email: self.user.email.clone(),
            avatar_url: self.user.avatar_url.clone(),
            sites: self.sites.clone(),
            capabilities: self.capabilities.clone(),
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct McpAccountIndex {
    #[serde(default)]
    account_ids: Vec<String>,
    #[serde(default)]
    active_account_id: Option<String>,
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

fn encode_account_key(account_id: &str) -> String {
    base64url_encode(&sha256(account_id.as_bytes()))
}

fn reg_key(profile: &str) -> String {
    format!("jira.mcp.reg.{profile}")
}

fn legacy_conn_key(profile: &str) -> String {
    format!("jira.mcp.conn.{profile}")
}

fn account_conn_key(profile: &str, account_id: &str) -> String {
    format!("jira.mcp.conn.{profile}.{}", encode_account_key(account_id))
}

fn index_key(profile: &str) -> String {
    format!("jira.mcp.index.{profile}")
}

fn lock_key(profile: &str) -> String {
    format!("jira.mcp.{profile}")
}

fn has_scope(scope_str: &str, wanted: &str) -> bool {
    scope_str.split_whitespace().any(|item| item == wanted)
}

fn select_requested_scopes(scopes_supported: Option<&[String]>) -> Result<String> {
    let Some(supported) = scopes_supported else {
        return Ok(CANONICAL_MCP_SCOPES.join(" "));
    };
    let has = |name: &str| supported.iter().any(|s| s == name);
    if !has(REQUIRED_SCOPE) || !has(OFFLINE_SCOPE) {
        return Err(PlatformError::invalid(
            "protected resource metadata does not advertise the required Jira MCP scopes",
        ));
    }
    let chosen: Vec<&str> = CANONICAL_MCP_SCOPES
        .iter()
        .copied()
        .filter(|scope| has(scope))
        .collect();
    Ok(chosen.join(" "))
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
    let requested_scopes = select_requested_scopes(pr_meta.scopes_supported.as_deref())?;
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
        requested_scopes,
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
        "scope": discovered.requested_scopes,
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
        scopes: reply
            .scope
            .unwrap_or_else(|| discovered.requested_scopes.clone()),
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

fn load_index(service: &PlatformService, profile: &str) -> Result<McpAccountIndex> {
    let Some(raw) = service
        .atlassian_secrets
        .get(&index_key(profile))
        .map_err(host_cred_error)?
    else {
        return Ok(McpAccountIndex::default());
    };
    Ok(serde_json::from_str(&raw).unwrap_or_default())
}

fn save_index(service: &PlatformService, profile: &str, index: &McpAccountIndex) -> Result<()> {
    let json = serde_json::to_string(index).map_err(|_| PlatformError::Secrets {
        detail: "failed encoding Jira MCP account index".to_owned(),
    })?;
    service
        .atlassian_secrets
        .set(&index_key(profile), &json)
        .map_err(host_cred_error)
}

fn load_account_record(
    service: &PlatformService,
    profile: &str,
    account_id: &str,
) -> Result<Option<McpAccountRecord>> {
    let Some(raw) = service
        .atlassian_secrets
        .get(&account_conn_key(profile, account_id))
        .map_err(host_cred_error)?
    else {
        return Ok(None);
    };
    serde_json::from_str(&raw)
        .map(Some)
        .map_err(|_| PlatformError::Secrets {
            detail: "stored Jira MCP account connection is unreadable; reconnect Jira".to_owned(),
        })
}

fn save_account_record(
    service: &PlatformService,
    profile: &str,
    record: &McpAccountRecord,
) -> Result<()> {
    let json = serde_json::to_string(record).map_err(|_| PlatformError::Secrets {
        detail: "failed encoding Jira MCP account connection".to_owned(),
    })?;
    service
        .atlassian_secrets
        .set(&account_conn_key(profile, &record.user.account_id), &json)
        .map_err(host_cred_error)
}

fn migrate_legacy_if_present(service: &PlatformService, profile: &str) -> Result<McpAccountIndex> {
    let mut index = load_index(service, profile)?;
    let Some(raw) = service
        .atlassian_secrets
        .get(&legacy_conn_key(profile))
        .map_err(host_cred_error)?
    else {
        return Ok(index);
    };
    let Ok(legacy) = serde_json::from_str::<LegacyMcpConnectionRecord>(&raw) else {
        return Ok(index);
    };
    let digest = base64url_encode(&sha256(legacy.cloud_id.as_bytes()));
    let suffix = &digest[..digest.len().min(12)];
    let account_id = format!("legacy-{suffix}");
    let existing = load_account_record(service, profile, &account_id)?;
    if existing.is_none() {
        let host = yforge_core::jira_site_host(&legacy.site);
        let record = McpAccountRecord {
            user: JiraMcpUser {
                account_id: account_id.clone(),
                display_name: host.clone(),
                email: None,
                avatar_url: None,
            },
            sites: vec![JiraMcpSiteResource {
                cloud_id: legacy.cloud_id,
                url: legacy.site,
                name: host,
                avatar_url: None,
                scopes: legacy
                    .scopes
                    .split_whitespace()
                    .map(str::to_owned)
                    .collect(),
            }],
            capabilities: JiraMcpCapabilities::default(),
            issuer: legacy.issuer,
            resource: legacy.resource,
            client_id: legacy.client_id,
            token_endpoint: legacy.token_endpoint,
            access_token: legacy.access_token,
            refresh_token: legacy.refresh_token,
            expires_at: legacy.expires_at,
            scopes: legacy.scopes,
        };
        save_account_record(service, profile, &record)?;
    }
    if !index.account_ids.iter().any(|id| id == &account_id) {
        index.account_ids.push(account_id.clone());
    }
    if index.active_account_id.is_none() {
        index.active_account_id = Some(account_id);
    }
    save_index(service, profile, &index)?;
    let _ = service.atlassian_secrets.delete(&legacy_conn_key(profile));
    Ok(index)
}

fn commit_registration_and_account(
    service: &PlatformService,
    profile: &str,
    previous_reg: Option<&McpClientRegistration>,
    next_reg: &McpClientRegistration,
    persist_reg_now: bool,
    record: &McpAccountRecord,
) -> Result<()> {
    let mut index = migrate_legacy_if_present(service, profile)?;
    if persist_reg_now {
        save_registration(service, profile, next_reg)?;
    }
    if let Err(error) = save_account_record(service, profile, record) {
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
    if !index
        .account_ids
        .iter()
        .any(|id| id == &record.user.account_id)
    {
        index.account_ids.push(record.user.account_id.clone());
    }
    if index.active_account_id.is_none() {
        index.active_account_id = Some(record.user.account_id.clone());
    }
    save_index(service, profile, &index)
}

async fn refresh_account(
    service: &PlatformService,
    profile: &str,
    origins: &McpOrigins,
    current: &McpAccountRecord,
    cancel: &CancelToken,
) -> Result<McpAccountRecord> {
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
    let mut updated = current.clone();
    updated.token_endpoint = expected_token_url;
    updated.access_token = access_token;
    updated.refresh_token = next_refresh;
    updated.expires_at = expires_at;
    updated.scopes = scopes;
    save_account_record(service, profile, &updated)?;
    Ok(updated)
}

async fn ensure_valid_account(
    service: &PlatformService,
    profile: &str,
    origins: &McpOrigins,
    account_id: Option<&str>,
) -> Result<McpAccountRecord> {
    let index = migrate_legacy_if_present(service, profile)?;
    let target_id = account_id
        .map(str::to_owned)
        .or(index.active_account_id)
        .or_else(|| index.account_ids.first().cloned())
        .ok_or_else(|| {
            PlatformError::invalid("no Jira MCP connection is active; connect a Jira site first")
        })?;
    let mut conn = load_account_record(service, profile, &target_id)?.ok_or_else(|| {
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
            detail: "stored Jira MCP connection uses an untrusted token endpoint; reconnect Jira"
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
        conn = refresh_account(service, profile, origins, &conn, &cancel).await?;
    }
    Ok(conn)
}

fn site_url_for_cloud(conn: &McpAccountRecord, cloud_id: &str) -> String {
    conn.sites
        .iter()
        .find(|site| site.cloud_id == cloud_id)
        .map(|site| site.url.clone())
        .unwrap_or_default()
}

fn redact_with_conn<T>(result: Result<T>, conn: &McpAccountRecord) -> Result<T> {
    result.map_err(|error| {
        let mut secrets = vec![conn.access_token.as_str()];
        if let Some(ref rt) = conn.refresh_token {
            secrets.push(rt.as_str());
        }
        redacted(error, &secrets)
    })
}

impl PlatformService {
    #[cfg(test)]
    pub fn with_jira_mcp_test_origin(mut self, origin: &str) -> Self {
        self.jira_mcp_test_origin = Some(origin.to_owned());
        self
    }

    pub async fn jira_mcp_connect_cloud(
        &self,
        dir: &Path,
        site_url: Option<&str>,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<JiraMcpConnectResult> {
        let target_site = match site_url.map(str::trim).filter(|s| !s.is_empty()) {
            Some(raw) => Some(normalize_site_origin(raw)?),
            None => None,
        };
        check_cancel(cancel)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;

        let index = migrate_legacy_if_present(self, &profile)?;
        let discovered = discover_endpoints(&origins, cancel).await?;
        check_cancel(cancel)?;

        let auth_host = yforge_core::jira_site_host(&origins.auth_origin);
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
        let defer_reg_save = if newly_registered && index.account_ids.is_empty() {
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
                ("scope", &discovered.requested_scopes),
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
        let (access_token, refresh_token, expires_at, scopes) = parse_token_reply(
            &auth_host,
            status,
            &text,
            None,
            &discovered.requested_scopes,
        )
        .map_err(|error| redacted(error, &secret_list))?;

        on_stage(AtlassianOAuthStage::DiscoveringSites);
        check_cancel(cancel)?;
        let discovery = jira_mcp_rpc::discover_connection(
            &registration.resource,
            &access_token,
            target_site.as_deref(),
            &scopes,
        )
        .await
        .map_err(|error| {
            let mut secrets = vec![access_token.as_str(), registration.client_secret.as_str()];
            if let Some(ref rt) = refresh_token {
                secrets.push(rt.as_str());
            }
            redacted(error, &secrets)
        })?;
        check_cancel(cancel)?;

        let record = McpAccountRecord {
            user: discovery.user.clone(),
            sites: discovery.sites.clone(),
            capabilities: discovery.capabilities.clone(),
            issuer: registration.issuer.clone(),
            resource: registration.resource.clone(),
            client_id: registration.client_id.clone(),
            token_endpoint: registration.token_endpoint.clone(),
            access_token,
            refresh_token,
            expires_at,
            scopes,
        };
        commit_registration_and_account(
            self,
            &profile,
            previous_reg.as_ref(),
            &registration,
            defer_reg_save,
            &record,
        )?;
        on_stage(AtlassianOAuthStage::Completed);
        Ok(JiraMcpConnectResult {
            user: discovery.user,
            sites: discovery.sites,
            capabilities: discovery.capabilities,
        })
    }

    pub async fn jira_mcp_connect(
        &self,
        dir: &Path,
        site_url: &str,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<String> {
        let result = self
            .jira_mcp_connect_cloud(dir, Some(site_url), cancel, on_stage)
            .await?;
        result
            .sites
            .first()
            .map(|site| site.url.clone())
            .ok_or_else(|| PlatformError::NotFound {
                detail: "no matching Atlassian cloud site was returned".to_owned(),
            })
    }

    pub fn jira_mcp_accounts(&self, dir: &Path) -> Result<Vec<JiraMcpAccountSummary>> {
        let profile = profile_key(dir)?;
        let index = migrate_legacy_if_present(self, &profile)?;
        let mut summaries = Vec::new();
        for account_id in &index.account_ids {
            if let Some(record) = load_account_record(self, &profile, account_id)? {
                summaries.push(record.summary());
            }
        }
        Ok(summaries)
    }

    pub fn jira_mcp_site(&self, dir: &Path) -> Result<Option<String>> {
        let profile = profile_key(dir)?;
        let index = migrate_legacy_if_present(self, &profile)?;
        let target_id = index
            .active_account_id
            .or_else(|| index.account_ids.first().cloned());
        let Some(account_id) = target_id else {
            return Ok(None);
        };
        let Some(conn) = load_account_record(self, &profile, &account_id)? else {
            return Ok(None);
        };
        let Some(primary) = conn.primary_site() else {
            return Ok(None);
        };
        Ok(Some(valid_atlassian_cloud_origin(&primary.url)?))
    }

    pub async fn jira_mcp_issue(&self, dir: &Path, key: &str) -> Result<JiraMcpIssue> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, None).await?;
        let cloud_id = conn
            .primary_site()
            .map(|site| site.cloud_id.clone())
            .ok_or_else(|| {
                PlatformError::invalid("stored Jira MCP connection has no accessible site")
            })?;
        redact_with_conn(
            jira_mcp_rpc::issue(&conn.resource, &conn.access_token, &cloud_id, &issue_key).await,
            &conn,
        )
    }

    pub async fn jira_mcp_issue_detail(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
    ) -> Result<JiraMcpIssueDetail> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        let site_url = site_url_for_cloud(&conn, cloud_id);
        redact_with_conn(
            jira_mcp_rpc::issue_detail(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
                &site_url,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_search_issues(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        jql: &str,
        max_results: Option<u32>,
        next_page_token: Option<&str>,
    ) -> Result<JiraMcpSearchResult> {
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        let site_url = site_url_for_cloud(&conn, cloud_id);
        redact_with_conn(
            jira_mcp_rpc::search_issues(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                jql,
                max_results,
                next_page_token,
                &site_url,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_list_projects(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
    ) -> Result<Vec<JiraMcpProject>> {
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::list_projects(&conn.resource, &conn.access_token, cloud_id).await,
            &conn,
        )
    }

    pub async fn jira_mcp_list_transitions(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
    ) -> Result<Vec<JiraMcpTransition>> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::list_transitions(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_list_comments(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
    ) -> Result<Vec<JiraMcpComment>> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::list_comments(&conn.resource, &conn.access_token, cloud_id, &issue_key)
                .await,
            &conn,
        )
    }

    pub async fn jira_mcp_list_assignable_users(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: Option<&str>,
    ) -> Result<Vec<JiraMcpUser>> {
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::list_assignable_users(&conn.resource, &conn.access_token, cloud_id, key)
                .await,
            &conn,
        )
    }

    pub async fn jira_mcp_list_remote_links(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
    ) -> Result<Vec<JiraMcpRemoteLink>> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::list_remote_links(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_add_or_edit_comment(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
        body: &str,
        comment_id: Option<&str>,
    ) -> Result<JiraMcpComment> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::add_or_edit_comment(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
                body,
                comment_id,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_transition_issue(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
        transition_id: &str,
    ) -> Result<()> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::transition_issue(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
                transition_id,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_edit_issue(
        &self,
        dir: &Path,
        account_id: &str,
        cloud_id: &str,
        key: &str,
        input: &JiraMcpIssueEditInput,
    ) -> Result<()> {
        let issue_key = validate_issue_key(key)?;
        let origins = McpOrigins::for_service(self)?;
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let conn = ensure_valid_account(self, &profile, &origins, Some(account_id)).await?;
        redact_with_conn(
            jira_mcp_rpc::edit_issue(
                &conn.resource,
                &conn.access_token,
                cloud_id,
                &issue_key,
                input,
            )
            .await,
            &conn,
        )
    }

    pub async fn jira_mcp_disconnect_account(&self, dir: &Path, account_id: &str) -> Result<()> {
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let mut index = migrate_legacy_if_present(self, &profile)?;
        self.atlassian_secrets
            .delete(&account_conn_key(&profile, account_id))
            .map_err(host_cred_error)?;
        index.account_ids.retain(|id| id != account_id);
        if index.active_account_id.as_deref() == Some(account_id) {
            index.active_account_id = index.account_ids.first().cloned();
        }
        save_index(self, &profile, &index)
    }

    pub async fn jira_mcp_disconnect(&self, dir: &Path) -> Result<()> {
        let profile = profile_key(dir)?;
        let lock = self.refresh_lock_for(&lock_key(&profile));
        let _guard = lock.lock().await;
        let mut index = migrate_legacy_if_present(self, &profile)?;
        let target = index
            .active_account_id
            .clone()
            .or_else(|| index.account_ids.first().cloned());
        if let Some(account_id) = target {
            self.atlassian_secrets
                .delete(&account_conn_key(&profile, &account_id))
                .map_err(host_cred_error)?;
            index.account_ids.retain(|id| id != &account_id);
            index.active_account_id = index.account_ids.first().cloned();
            save_index(self, &profile, &index)?;
        }
        let _ = self.atlassian_secrets.delete(&legacy_conn_key(&profile));
        Ok(())
    }
}
