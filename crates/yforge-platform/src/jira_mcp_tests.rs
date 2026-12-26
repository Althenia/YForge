use std::collections::HashMap;
use std::io::Write;
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use reqwest::Url;
use serde_json::{json, Value};
use yforge_ai::MemoryStore;
use yforge_core::{
    AtlassianOAuthStage, CancelToken, CoreError, HostCredentials, MemoryHostCredentials,
};

use crate::atlassian_oauth::AtlassianOAuthConfig;
use crate::error::PlatformError;
use crate::fake::{HttpFake, Recorded, Reply};
use crate::jira_mcp::{
    JiraMcpAccountSummary, JiraMcpAttachment, JiraMcpCapabilities, JiraMcpComment,
    JiraMcpConnectResult, JiraMcpIssue, JiraMcpIssueDetail, JiraMcpIssueEditInput, JiraMcpProject,
    JiraMcpRemoteLink, JiraMcpSearchResult, JiraMcpTransition, JiraMcpUser,
};
use crate::oauth::{base64url_encode, sha256};
use crate::service::PlatformService;

const PROTECTED_RESOURCE_PATH: &str = "/.well-known/oauth-protected-resource/v2/mcp";
const AUTH_SERVER_METADATA_PATH: &str = "/.well-known/oauth-authorization-server/fixture";
const ISSUER_PATH: &str = "/fixture";
const DCR_PATH: &str = "/fixture/dcr/register";
const AUTHORIZE_PATH: &str = "/authorize";
const TOKEN_PATH: &str = "/oauth/token";
const MCP_PATH: &str = "/v2/mcp";
const CALLBACK_PATH: &str = "/oauth/callback";
const PROTOCOL_VERSION: &str = "2025-06-18";

const MCP_SCOPE_READ_ME: &str = "read:me";
const MCP_SCOPE_READ_ACCOUNT: &str = "read:account";
const MCP_SCOPE_EMAIL: &str = "email";
const MCP_SCOPE_OFFLINE: &str = "offline_access";
const MCP_SCOPE_READ_JIRA: &str = "read:jira:agent-interface";
const MCP_SCOPE_WRITE_JIRA: &str = "write:jira:agent-interface";
const MCP_SCOPE_SEARCH_JIRA: &str = "search:jira:agent-interface";

const ALL_MCP_SCOPES: &[&str] = &[
    MCP_SCOPE_READ_ME,
    MCP_SCOPE_READ_ACCOUNT,
    MCP_SCOPE_OFFLINE,
    MCP_SCOPE_EMAIL,
    MCP_SCOPE_READ_JIRA,
    MCP_SCOPE_WRITE_JIRA,
    MCP_SCOPE_SEARCH_JIRA,
];

const SITE_ACME: &str = "https://acme.atlassian.net";
const SITE_BETA: &str = "https://beta.atlassian.net";
const CLOUD_ACME: &str = "cloud-acme-1";
const CLOUD_BETA: &str = "cloud-beta-2";

const ACCOUNT_ALICE: &str = "acct-alice-001";
const ACCOUNT_BOB: &str = "acct-bob-002";

const ISSUED_CLIENT_ID: &str = "yforge-dcr-client-1";
const ISSUED_CLIENT_SECRET: &str = "yforge-dcr-secret-do-not-leak";
const ACCESS_TOKEN_INITIAL: &str = "mcp-access-token-initial-secret";
const REFRESH_TOKEN_INITIAL: &str = "mcp-refresh-token-initial-secret";
const ACCESS_TOKEN_ROTATED: &str = "mcp-access-token-rotated-secret";
const REFRESH_TOKEN_ROTATED: &str = "mcp-refresh-token-rotated-secret";
const ACCESS_TOKEN_BOB: &str = "mcp-access-token-bob-secret";
const REFRESH_TOKEN_BOB: &str = "mcp-refresh-token-bob-secret";
const RAW_ERROR_SENTINEL: &str = "raw-provider-internal-error-do-not-leak";

const FORBIDDEN_REST_SCOPES: &[&str] = &[
    "read:jira-user",
    "read:jira-work",
    "write:jira-work",
    "read:board-scope:jira-software",
    "read:sprint:jira-software",
    "write:sprint:jira-software",
];

const FULL_TOOL_NAMES: &[&str] = &[
    "atlassianUserInfo",
    "getAccessibleAtlassianResources",
    "getJiraIssue",
    "searchJiraIssuesUsingJql",
    "listJiraProjects",
    "listJiraTransitions",
    "listJiraIssueComments",
    "listJiraAssignableUsers",
    "listJiraRemoteIssueLinks",
    "addOrEditJiraIssueComment",
    "transitionJiraIssue",
    "editJiraIssue",
];

fn request_path(raw: &str) -> String {
    Url::parse(&format!("http://fixture.local{raw}"))
        .map(|url| url.path().to_owned())
        .unwrap_or_else(|_| raw.to_owned())
}

fn parse_query(url: &str) -> HashMap<String, String> {
    Url::parse(url)
        .expect("valid URL")
        .query_pairs()
        .into_owned()
        .collect()
}

fn parse_form(body: &str) -> HashMap<String, String> {
    parse_query(&format!("http://fixture.local/?{body}"))
}

fn s256_challenge(verifier: &str) -> String {
    base64url_encode(&sha256(verifier.as_bytes()))
}

fn send_callback_raw(redirect_uri: &str, query: &str) {
    let url = Url::parse(redirect_uri).expect("valid loopback redirect_uri");
    let host = url.host_str().expect("redirect host");
    let port = url.port().expect("redirect port");
    let path = url.path();
    let addr = format!("{host}:{port}");
    let mut stream = TcpStream::connect(&addr).expect("connect loopback callback");
    let req = format!("GET {path}?{query} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    stream.write_all(req.as_bytes()).expect("write callback");
    stream.flush().ok();
}

#[derive(Clone, Default)]
enum FaultMode {
    #[default]
    None,
    ProtectedResourceRedirect,
    AuthMetadataMissingS256,
    AuthMetadataMissingClientSecretPost,
    AuthMetadataRedirect,
    DcrMissingSecret,
    DcrExpiredSecret,
    DcrWrongAuthMethod,
    DcrRedirect,
    TokenForbiddenWithRawBody,
    McpMismatchOnlyBeta,
    McpHttp401,
    McpHttp403,
    McpRedirect,
    McpToolPermissionError,
    McpToolGenericError,
}

#[derive(Clone)]
struct UserPersona {
    account_id: String,
    display_name: String,
    email: String,
    avatar_url: String,
    access_token: String,
    refresh_token: String,
    sites: Vec<(String, String, String)>,
}

impl UserPersona {
    fn alice_multi_site() -> Self {
        Self {
            account_id: ACCOUNT_ALICE.to_owned(),
            display_name: "Alice Example".to_owned(),
            email: "alice@example.test".to_owned(),
            avatar_url: "https://avatar.example.test/alice.png".to_owned(),
            access_token: ACCESS_TOKEN_INITIAL.to_owned(),
            refresh_token: REFRESH_TOKEN_INITIAL.to_owned(),
            sites: vec![
                (
                    CLOUD_ACME.to_owned(),
                    SITE_ACME.to_owned(),
                    "Acme".to_owned(),
                ),
                (
                    CLOUD_BETA.to_owned(),
                    SITE_BETA.to_owned(),
                    "Beta".to_owned(),
                ),
            ],
        }
    }

    fn bob_beta_only() -> Self {
        Self {
            account_id: ACCOUNT_BOB.to_owned(),
            display_name: "Bob Example".to_owned(),
            email: "bob@example.test".to_owned(),
            avatar_url: "https://avatar.example.test/bob.png".to_owned(),
            access_token: ACCESS_TOKEN_BOB.to_owned(),
            refresh_token: REFRESH_TOKEN_BOB.to_owned(),
            sites: vec![(
                CLOUD_BETA.to_owned(),
                SITE_BETA.to_owned(),
                "Beta".to_owned(),
            )],
        }
    }
}

struct FixtureState {
    origin: String,
    fault: FaultMode,
    use_sse: bool,
    initial_expires_in: u64,
    advertised_scopes: Vec<String>,
    advertised_tools: Vec<String>,
    fallback_current_user: bool,
    active_persona: UserPersona,
    expected_tokens: Vec<String>,
    last_code_challenge: Option<String>,
    last_redirect_uri: Option<String>,
    last_requested_scope: Option<String>,
    dcr_calls: usize,
    token_exchange_calls: usize,
    refresh_calls: usize,
    mcp_init_calls: usize,
    mcp_resources_calls: usize,
    mcp_issue_calls: usize,
    mcp_tools_list_calls: usize,
    mcp_user_info_calls: usize,
    mcp_current_user_calls: usize,
    mcp_initialized_seen: bool,
    seen_issue_tokens: Vec<String>,
    seen_tool_calls: Vec<(String, Value)>,
}

impl Default for FixtureState {
    fn default() -> Self {
        Self {
            origin: String::new(),
            fault: FaultMode::None,
            use_sse: false,
            initial_expires_in: 3600,
            advertised_scopes: ALL_MCP_SCOPES.iter().map(|s| (*s).to_owned()).collect(),
            advertised_tools: FULL_TOOL_NAMES.iter().map(|s| (*s).to_owned()).collect(),
            fallback_current_user: false,
            active_persona: UserPersona::alice_multi_site(),
            expected_tokens: vec![ACCESS_TOKEN_INITIAL.to_owned()],
            last_code_challenge: None,
            last_redirect_uri: None,
            last_requested_scope: None,
            dcr_calls: 0,
            token_exchange_calls: 0,
            refresh_calls: 0,
            mcp_init_calls: 0,
            mcp_resources_calls: 0,
            mcp_issue_calls: 0,
            mcp_tools_list_calls: 0,
            mcp_user_info_calls: 0,
            mcp_current_user_calls: 0,
            mcp_initialized_seen: false,
            seen_issue_tokens: Vec::new(),
            seen_tool_calls: Vec::new(),
        }
    }
}

struct Fixture {
    http: HttpFake,
    origin: String,
    state: Arc<Mutex<FixtureState>>,
}

impl Fixture {
    fn start() -> Self {
        let state = Arc::new(Mutex::new(FixtureState::default()));
        let state_ref = state.clone();
        let http = HttpFake::start(move |req: &Recorded| handle_request(&state_ref, req));
        let origin = format!("http://{}", http.host);
        state.lock().unwrap().origin = origin.clone();
        Self {
            http,
            origin,
            state,
        }
    }

    fn set_fault(&self, fault: FaultMode) {
        self.state.lock().unwrap().fault = fault;
    }

    fn set_initial_expires_in(&self, seconds: u64) {
        self.state.lock().unwrap().initial_expires_in = seconds;
    }

    fn set_sse(&self, use_sse: bool) {
        self.state.lock().unwrap().use_sse = use_sse;
    }

    fn set_persona(&self, persona: UserPersona) {
        let mut st = self.state.lock().unwrap();
        if !st.expected_tokens.contains(&persona.access_token) {
            st.expected_tokens.push(persona.access_token.clone());
        }
        st.active_persona = persona;
    }

    fn set_advertised_scopes(&self, scopes: &[&str]) {
        self.state.lock().unwrap().advertised_scopes =
            scopes.iter().map(|s| (*s).to_owned()).collect();
    }

    fn set_advertised_tools(&self, tools: &[&str]) {
        self.state.lock().unwrap().advertised_tools =
            tools.iter().map(|s| (*s).to_owned()).collect();
    }

    fn set_fallback_current_user(&self, enabled: bool) {
        self.state.lock().unwrap().fallback_current_user = enabled;
    }

    fn counts(&self) -> (usize, usize, usize, usize, usize, usize) {
        let st = self.state.lock().unwrap();
        (
            st.dcr_calls,
            st.token_exchange_calls,
            st.refresh_calls,
            st.mcp_init_calls,
            st.mcp_resources_calls,
            st.mcp_issue_calls,
        )
    }

    fn assert_no_legacy_or_rest_calls(&self) {
        for req in self.http.requests() {
            let path = request_path(&req.path);
            assert!(
                !path.starts_with("/v1/register"),
                "legacy /v1/register must never be called with v2 MCP: {path}"
            );
            assert!(
                !path.contains("/rest/api/"),
                "REST API must never be called in MCP flow: {path}"
            );
            assert!(
                !path.starts_with("/ex/jira/"),
                "Jira REST gateway must never be called in MCP flow: {path}"
            );
            assert_ne!(path, "/me", "REST /me must never be called in MCP flow");
            assert_ne!(
                path, "/oauth/token/accessible-resources",
                "REST accessible-resources must never be called in MCP flow"
            );
        }
    }

    fn service(&self, host_creds: Arc<MemoryHostCredentials>) -> PlatformService {
        PlatformService::new(Arc::new(MemoryStore::default()))
            .with_atlassian(AtlassianOAuthConfig::default(), host_creds)
            .with_jira_mcp_test_origin(&self.origin)
    }
}

fn assert_no_rest_scopes(scope: &str) {
    for forbidden in FORBIDDEN_REST_SCOPES {
        assert!(
            !scope.split_whitespace().any(|token| token == *forbidden),
            "MCP flow must not request REST 3LO scope {forbidden}; got: {scope}"
        );
    }
}

fn assert_no_secrets_leaked(err: &PlatformError) {
    let text = format!("{err} | {}", err.detail());
    for secret in [
        ISSUED_CLIENT_SECRET,
        ACCESS_TOKEN_INITIAL,
        REFRESH_TOKEN_INITIAL,
        ACCESS_TOKEN_ROTATED,
        REFRESH_TOKEN_ROTATED,
        ACCESS_TOKEN_BOB,
        REFRESH_TOKEN_BOB,
        RAW_ERROR_SENTINEL,
    ] {
        assert!(
            !text.contains(secret),
            "error must not leak sensitive text `{secret}`; got: {text}"
        );
    }
}

fn assert_no_secrets_in_db(dir: &std::path::Path) {
    let db_bytes = std::fs::read(dir.join("yforge.db")).unwrap();
    for secret in [
        ISSUED_CLIENT_SECRET,
        ACCESS_TOKEN_INITIAL,
        REFRESH_TOKEN_INITIAL,
        ACCESS_TOKEN_ROTATED,
        REFRESH_TOKEN_ROTATED,
        ACCESS_TOKEN_BOB,
        REFRESH_TOKEN_BOB,
    ] {
        assert!(
            !db_bytes
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "secret `{secret}` must never be stored in plaintext SQLite"
        );
    }
}

fn legacy_profile_key(dir: &std::path::Path) -> String {
    let list = yforge_core::profiles_list(dir).unwrap();
    let canonical = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut input = Vec::new();
    input.extend_from_slice(canonical.as_os_str().as_encoded_bytes());
    input.push(0);
    input.extend_from_slice(list.active.as_bytes());
    base64url_encode(&sha256(&input))
}

fn handle_request(state: &Arc<Mutex<FixtureState>>, req: &Recorded) -> Reply {
    let path = request_path(&req.path);
    let (
        origin,
        fault,
        use_sse,
        initial_expires_in,
        advertised_scopes,
        advertised_tools,
        fallback_current_user,
        persona,
    ) = {
        let st = state.lock().unwrap();
        (
            st.origin.clone(),
            st.fault.clone(),
            st.use_sse,
            st.initial_expires_in,
            st.advertised_scopes.clone(),
            st.advertised_tools.clone(),
            st.fallback_current_user,
            st.active_persona.clone(),
        )
    };
    let resource = format!("{origin}{MCP_PATH}");
    let issuer = format!("{origin}{ISSUER_PATH}");

    if req.method == "GET" && path == PROTECTED_RESOURCE_PATH {
        if matches!(fault, FaultMode::ProtectedResourceRedirect) {
            return Reply::status(302, "{}")
                .header("Location", &format!("{origin}/redirected-trap"));
        }
        return Reply::ok(
            &json!({
                "resource": resource,
                "authorization_servers": [issuer],
                "bearer_methods_supported": ["header"],
                "scopes_supported": advertised_scopes,
            })
            .to_string(),
        );
    }

    if req.method == "GET" && path == AUTH_SERVER_METADATA_PATH {
        if matches!(fault, FaultMode::AuthMetadataRedirect) {
            return Reply::status(302, "{}")
                .header("Location", &format!("{origin}/redirected-trap"));
        }
        let code_challenge_methods = if matches!(fault, FaultMode::AuthMetadataMissingS256) {
            json!(["plain"])
        } else {
            json!(["S256"])
        };
        let auth_methods = if matches!(fault, FaultMode::AuthMetadataMissingClientSecretPost) {
            json!(["none"])
        } else {
            json!(["client_secret_post"])
        };
        return Reply::ok(
            &json!({
                "issuer": issuer,
                "registration_endpoint": format!("{origin}{DCR_PATH}"),
                "authorization_endpoint": format!("{origin}{AUTHORIZE_PATH}"),
                "token_endpoint": format!("{origin}{TOKEN_PATH}"),
                "response_types_supported": ["code"],
                "grant_types_supported": ["authorization_code", "refresh_token"],
                "code_challenge_methods_supported": code_challenge_methods,
                "token_endpoint_auth_methods_supported": auth_methods,
                "scopes_supported": advertised_scopes,
            })
            .to_string(),
        );
    }

    if req.method == "POST" && path == DCR_PATH {
        state.lock().unwrap().dcr_calls += 1;
        if matches!(fault, FaultMode::DcrRedirect) {
            return Reply::status(302, "{}")
                .header("Location", &format!("{origin}/redirected-trap"));
        }
        let body: Value = serde_json::from_str(&req.body).expect("DCR body must be JSON");
        let redirect_uris = body
            .get("redirect_uris")
            .and_then(Value::as_array)
            .expect("DCR must send redirect_uris");
        assert!(
            redirect_uris.iter().any(|u| {
                u.as_str().is_some_and(|s| {
                    s.starts_with("http://127.0.0.1:") && s.ends_with(CALLBACK_PATH)
                })
            }),
            "DCR redirect_uris must use loopback {CALLBACK_PATH}; got: {redirect_uris:?}"
        );
        assert_eq!(
            body.get("token_endpoint_auth_method")
                .and_then(Value::as_str),
            Some("client_secret_post"),
            "DCR must request client_secret_post"
        );
        if let Some(scope) = body.get("scope").and_then(Value::as_str) {
            assert_no_rest_scopes(scope);
        }
        let auth_method = if matches!(fault, FaultMode::DcrWrongAuthMethod) {
            "client_secret_basic"
        } else {
            "client_secret_post"
        };
        let expires_at = if matches!(fault, FaultMode::DcrExpiredSecret) {
            1_i64
        } else {
            0_i64
        };
        let secret = if matches!(fault, FaultMode::DcrMissingSecret) {
            ""
        } else {
            ISSUED_CLIENT_SECRET
        };
        return Reply::status(
            201,
            &json!({
                "client_id": ISSUED_CLIENT_ID,
                "client_secret": secret,
                "client_secret_expires_at": expires_at,
                "token_endpoint_auth_method": auth_method,
                "redirect_uris": redirect_uris,
                "scope": advertised_scopes.join(" "),
            })
            .to_string(),
        );
    }

    if req.method == "POST" && path == TOKEN_PATH {
        assert!(
            req.header("authorization").is_none(),
            "token endpoint must use client_secret_post, not Authorization header"
        );
        if matches!(fault, FaultMode::TokenForbiddenWithRawBody) {
            return Reply::status(
                403,
                &json!({
                    "error": "invalid_client",
                    "error_description": RAW_ERROR_SENTINEL,
                })
                .to_string(),
            );
        }
        let form = parse_form(&req.body);
        assert_eq!(
            form.get("client_id").map(String::as_str),
            Some(ISSUED_CLIENT_ID)
        );
        assert_eq!(
            form.get("client_secret").map(String::as_str),
            Some(ISSUED_CLIENT_SECRET)
        );
        assert_eq!(
            form.get("resource").map(String::as_str),
            Some(resource.as_str()),
            "token form must include exact resource"
        );
        match form.get("grant_type").map(String::as_str) {
            Some("authorization_code") => {
                let mut st = state.lock().unwrap();
                st.token_exchange_calls += 1;
                let verifier = form
                    .get("code_verifier")
                    .expect("authorization_code exchange must send code_verifier");
                assert!(verifier.len() >= 43, "PKCE verifier too short");
                let expected_challenge = st
                    .last_code_challenge
                    .as_deref()
                    .expect("code_challenge must be present and captured from /authorize");
                assert_eq!(
                    s256_challenge(verifier),
                    expected_challenge,
                    "PKCE verifier must match S256 challenge sent to /authorize"
                );
                let expected_redirect = st
                    .last_redirect_uri
                    .as_deref()
                    .expect("redirect_uri must be captured from /authorize");
                assert_eq!(
                    form.get("redirect_uri").map(String::as_str),
                    Some(expected_redirect),
                    "token redirect_uri must match authorize redirect_uri"
                );
                let granted = st
                    .last_requested_scope
                    .clone()
                    .unwrap_or_else(|| advertised_scopes.join(" "));
                if !st.expected_tokens.contains(&persona.access_token) {
                    st.expected_tokens.push(persona.access_token.clone());
                }
                return Reply::ok(
                    &json!({
                        "access_token": persona.access_token,
                        "refresh_token": persona.refresh_token,
                        "token_type": "Bearer",
                        "expires_in": initial_expires_in,
                        "scope": granted,
                    })
                    .to_string(),
                );
            }
            Some("refresh_token") => {
                let mut st = state.lock().unwrap();
                st.refresh_calls += 1;
                assert_eq!(
                    form.get("refresh_token").map(String::as_str),
                    Some(persona.refresh_token.as_str())
                );
                if !st
                    .expected_tokens
                    .iter()
                    .any(|token| token == ACCESS_TOKEN_ROTATED)
                {
                    st.expected_tokens.push(ACCESS_TOKEN_ROTATED.to_owned());
                }
                return Reply::ok(
                    &json!({
                        "access_token": ACCESS_TOKEN_ROTATED,
                        "refresh_token": REFRESH_TOKEN_ROTATED,
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "scope": advertised_scopes.join(" "),
                    })
                    .to_string(),
                );
            }
            other => panic!("unexpected grant_type: {other:?}"),
        }
    }

    if req.method == "POST" && path == MCP_PATH {
        if matches!(fault, FaultMode::McpHttp401) {
            return Reply::status(
                401,
                &json!({ "error": "unauthorized", "message": RAW_ERROR_SENTINEL }).to_string(),
            );
        }
        if matches!(fault, FaultMode::McpHttp403) {
            return Reply::status(
                403,
                &json!({ "error": "forbidden", "message": RAW_ERROR_SENTINEL }).to_string(),
            );
        }
        if matches!(fault, FaultMode::McpRedirect) {
            return Reply::status(302, "{}")
                .header("Location", &format!("{origin}/redirected-trap"));
        }
        let auth = req.header("authorization").unwrap_or("");
        let bearer = auth.strip_prefix("Bearer ").unwrap_or("");
        let token_ok = state
            .lock()
            .unwrap()
            .expected_tokens
            .iter()
            .any(|expected| expected == bearer);
        assert!(token_ok, "MCP call carried unexpected bearer token");
        assert_eq!(
            req.header("mcp-protocol-version"),
            Some(PROTOCOL_VERSION),
            "MCP request must carry MCP-Protocol-Version header"
        );
        let body: Value = serde_json::from_str(&req.body).expect("MCP body must be JSON-RPC");
        assert_eq!(body.get("jsonrpc").and_then(Value::as_str), Some("2.0"));
        let method = body.get("method").and_then(Value::as_str).unwrap_or("");
        let id = body.get("id").cloned();
        let respond = |payload: Value| -> Reply {
            if use_sse {
                Reply::ok(&format!("event: message\ndata: {payload}\n\n"))
                    .header("Content-Type", "text/event-stream")
            } else {
                Reply::ok(&payload.to_string())
            }
        };
        return match method {
            "initialize" => {
                assert!(
                    req.header("mcp-session-id").is_none(),
                    "initialize must not send a prior session id"
                );
                let mut st = state.lock().unwrap();
                st.mcp_init_calls += 1;
                st.mcp_initialized_seen = false;
                assert_eq!(
                    body.pointer("/params/protocolVersion")
                        .and_then(Value::as_str),
                    Some(PROTOCOL_VERSION)
                );
                respond(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "protocolVersion": PROTOCOL_VERSION,
                        "capabilities": { "tools": {} },
                        "serverInfo": { "name": "fixture-jira-mcp", "version": "2.0.0" }
                    }
                }))
                .header("Mcp-Session-Id", "mcp-session-fixture-1")
            }
            "notifications/initialized" => {
                assert_eq!(
                    req.header("mcp-session-id"),
                    Some("mcp-session-fixture-1"),
                    "notifications/initialized must carry negotiated Mcp-Session-Id"
                );
                state.lock().unwrap().mcp_initialized_seen = true;
                Reply::status(202, "")
            }
            "tools/list" => {
                assert_eq!(
                    req.header("mcp-session-id"),
                    Some("mcp-session-fixture-1"),
                    "tools/list must carry negotiated Mcp-Session-Id"
                );
                state.lock().unwrap().mcp_tools_list_calls += 1;
                let tools: Vec<Value> = advertised_tools
                    .iter()
                    .map(|name| json!({ "name": name, "description": name }))
                    .collect();
                respond(json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "tools": tools }
                }))
            }
            "tools/call" => {
                assert_eq!(
                    req.header("mcp-session-id"),
                    Some("mcp-session-fixture-1"),
                    "tools/call must carry negotiated Mcp-Session-Id"
                );
                assert!(
                    state.lock().unwrap().mcp_initialized_seen,
                    "tools/call must happen after notifications/initialized"
                );
                let name = body
                    .pointer("/params/name")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let args = body
                    .pointer("/params/arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                state
                    .lock()
                    .unwrap()
                    .seen_tool_calls
                    .push((name.to_owned(), args.clone()));
                if matches!(fault, FaultMode::McpToolPermissionError) {
                    return respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": format!("403 Forbidden: permission denied {RAW_ERROR_SENTINEL}") }]
                        }
                    }));
                }
                if matches!(fault, FaultMode::McpToolGenericError) {
                    return respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "isError": true,
                            "content": [{ "type": "text", "text": format!("internal failure {RAW_ERROR_SENTINEL}") }]
                        }
                    }));
                }
                match name {
                    "atlassianUserInfo" => {
                        state.lock().unwrap().mcp_user_info_calls += 1;
                        if fallback_current_user {
                            return respond(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "error": { "code": -32601, "message": "tool not found" }
                            }));
                        }
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "structuredContent": {
                                    "account_id": persona.account_id,
                                    "display_name": persona.display_name,
                                    "email": persona.email,
                                    "avatar_url": persona.avatar_url,
                                }
                            }
                        }))
                    }
                    "getJiraCurrentUser" => {
                        state.lock().unwrap().mcp_current_user_calls += 1;
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{
                                    "type": "text",
                                    "text": json!({
                                        "accountId": persona.account_id,
                                        "displayName": persona.display_name,
                                        "emailAddress": persona.email,
                                        "avatarUrls": { "48x48": persona.avatar_url },
                                    }).to_string()
                                }]
                            }
                        }))
                    }
                    "getAccessibleAtlassianResources" => {
                        state.lock().unwrap().mcp_resources_calls += 1;
                        let resources = if matches!(fault, FaultMode::McpMismatchOnlyBeta) {
                            json!([{ "id": CLOUD_BETA, "url": SITE_BETA, "name": "Beta" }])
                        } else {
                            json!(persona
                                .sites
                                .iter()
                                .map(|(id, url, name)| {
                                    json!({
                                        "id": id,
                                        "url": url,
                                        "name": name,
                                        "scopes": [MCP_SCOPE_READ_JIRA, MCP_SCOPE_WRITE_JIRA]
                                    })
                                })
                                .collect::<Vec<_>>())
                        };
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": resources.to_string() }]
                            }
                        }))
                    }
                    "getJiraIssue" => {
                        let cloud_id = args.get("cloudId").and_then(Value::as_str).unwrap_or("");
                        let key = args
                            .get("issueIdOrKey")
                            .and_then(Value::as_str)
                            .unwrap_or("");
                        assert!(cloud_id == CLOUD_ACME || cloud_id == CLOUD_BETA);
                        let mut st = state.lock().unwrap();
                        st.mcp_issue_calls += 1;
                        st.seen_issue_tokens.push(bearer.to_owned());
                        let issue = json!({
                            "key": key,
                            "fields": {
                                "summary": "Verify MCP OAuth v2 fixture",
                                "description": {
                                    "type": "doc",
                                    "version": 1,
                                    "content": [{
                                        "type": "paragraph",
                                        "content": [{ "type": "text", "text": "Detailed issue body" }]
                                    }]
                                },
                                "status": { "name": "In Progress", "statusCategory": { "key": "indeterminate" } },
                                "issuetype": { "name": "Story" },
                                "project": { "key": "YFG" },
                                "priority": { "name": "High" },
                                "assignee": {
                                    "accountId": ACCOUNT_ALICE,
                                    "displayName": "Alice Example",
                                    "avatarUrls": { "48x48": "https://avatar.example.test/alice.png" }
                                },
                                "reporter": {
                                    "displayName": "Bob Example",
                                    "avatarUrls": { "48x48": "https://avatar.example.test/bob.png" }
                                },
                                "created": "2026-12-20T10:00:00Z",
                                "updated": "2026-12-26T08:00:00Z",
                                "labels": ["mcp", "workflow"],
                                "parent": {
                                    "key": "YFG-1",
                                    "fields": { "summary": "Epic Parent" }
                                },
                                "attachment": [{
                                    "id": "att-1",
                                    "filename": "spec.pdf",
                                    "mimeType": "application/pdf",
                                    "size": 2048,
                                    "author": { "displayName": "Alice Example" },
                                    "created": "2026-12-21T12:00:00Z",
                                    "content": "https://acme.atlassian.net/rest/api/3/attachment/content/att-1",
                                    "thumbnail": "https://acme.atlassian.net/rest/api/3/attachment/thumbnail/att-1"
                                }],
                                "comment": {
                                    "comments": [{
                                        "id": "c-100",
                                        "author": {
                                            "accountId": ACCOUNT_BOB,
                                            "displayName": "Bob Example",
                                            "avatarUrls": { "48x48": "https://avatar.example.test/bob.png" }
                                        },
                                        "body": {
                                            "type": "doc",
                                            "version": 1,
                                            "content": [{
                                                "type": "paragraph",
                                                "content": [{ "type": "text", "text": "Looks ready" }]
                                            }]
                                        },
                                        "created": "2026-12-22T09:00:00Z",
                                        "updated": "2026-12-22T09:30:00Z"
                                    }]
                                }
                            }
                        });
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "content": [{ "type": "text", "text": issue.to_string() }]
                            }
                        }))
                    }
                    "searchJiraIssuesUsingJql" => {
                        let jql = args.get("jql").and_then(Value::as_str).unwrap_or("");
                        assert!(!jql.is_empty(), "JQL must not be empty");
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "structuredContent": {
                                    "issues": [{
                                        "key": "YFG-42",
                                        "fields": {
                                            "summary": "Matched search issue",
                                            "status": { "name": "To Do", "statusCategory": { "key": "new" } },
                                            "issuetype": { "name": "Task" },
                                            "project": { "key": "YFG" },
                                            "assignee": { "displayName": "Alice Example" },
                                            "updated": "2026-12-25T10:00:00Z"
                                        }
                                    }],
                                    "nextPageToken": "page-2-token",
                                    "total": 2,
                                    "isLast": false
                                }
                            }
                        }))
                    }
                    "listJiraProjects" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": {
                                "projects": [
                                    { "id": "10001", "key": "YFG", "name": "YForge", "avatarUrls": { "48x48": "https://acme.atlassian.net/yfg.png" } }
                                ]
                            }
                        }
                    })),
                    "listJiraTransitions" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": {
                                "transitions": [
                                    { "id": "31", "name": "Done", "to": { "name": "Done", "statusCategory": { "key": "done" } } }
                                ]
                            }
                        }
                    })),
                    "listJiraIssueComments" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": {
                                "comments": [{
                                    "id": "c-100",
                                    "author": { "accountId": ACCOUNT_BOB, "displayName": "Bob Example" },
                                    "body": "First comment",
                                    "created": "2026-12-22T09:00:00Z",
                                    "updated": "2026-12-22T09:00:00Z"
                                }]
                            }
                        }
                    })),
                    "listJiraAssignableUsers" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": {
                                "users": [
                                    { "accountId": ACCOUNT_ALICE, "displayName": "Alice Example", "emailAddress": "alice@example.test" }
                                ]
                            }
                        }
                    })),
                    "listJiraRemoteIssueLinks" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": {
                                "remoteIssueLinks": [{
                                    "id": 9001,
                                    "relationship": "relates to",
                                    "object": {
                                        "url": "https://github.com/example/repo/pull/12",
                                        "title": "PR #12",
                                        "summary": "Implements MCP v2",
                                        "icon": { "url16x16": "https://github.com/favicon.ico" }
                                    }
                                }]
                            }
                        }
                    })),
                    "addOrEditJiraIssueComment" => {
                        let comment_id = args
                            .get("commentId")
                            .and_then(Value::as_str)
                            .unwrap_or("c-new-1");
                        let text = args.get("body").and_then(Value::as_str).unwrap_or("");
                        respond(json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "result": {
                                "structuredContent": {
                                    "id": comment_id,
                                    "author": { "accountId": ACCOUNT_ALICE, "displayName": "Alice Example" },
                                    "body": text,
                                    "created": "2026-12-26T08:50:00Z",
                                    "updated": "2026-12-26T08:50:00Z"
                                }
                            }
                        }))
                    }
                    "transitionJiraIssue" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": { "ok": true }
                        }
                    })),
                    "editJiraIssue" => respond(json!({
                        "jsonrpc": "2.0",
                        "id": id,
                        "result": {
                            "structuredContent": { "ok": true }
                        }
                    })),
                    other => panic!("unexpected MCP tool call: {other}"),
                }
            }
            other => panic!("unexpected MCP method: {other}"),
        };
    }

    if path == "/redirected-trap" {
        panic!("client must never follow redirects");
    }

    Reply::status(404, "{}")
}

fn validate_and_capture_authorize(
    origin: &str,
    state_arc: &Arc<Mutex<FixtureState>>,
    url: &str,
    code: Option<&str>,
    error_query: Option<&str>,
) {
    assert!(
        url.starts_with(&format!("{origin}{AUTHORIZE_PATH}?")),
        "unexpected authorize endpoint: {url}"
    );
    assert!(
        !url.contains(ISSUED_CLIENT_SECRET),
        "client_secret must never appear in browser authorize URL"
    );
    let params = parse_query(url);
    assert_eq!(
        params.get("response_type").map(String::as_str),
        Some("code")
    );
    assert_eq!(
        params.get("client_id").map(String::as_str),
        Some(ISSUED_CLIENT_ID)
    );
    assert_eq!(
        params.get("prompt").map(String::as_str),
        Some("consent"),
        "connect must request fresh consent"
    );
    assert_eq!(
        params.get("code_challenge_method").map(String::as_str),
        Some("S256")
    );
    assert_eq!(
        params.get("resource").map(String::as_str),
        Some(format!("{origin}{MCP_PATH}").as_str()),
        "authorize query must include exact resource"
    );
    let scope = params.get("scope").map(String::as_str).unwrap_or("");
    assert!(scope.split_whitespace().any(|s| s == MCP_SCOPE_READ_JIRA));
    assert!(scope.split_whitespace().any(|s| s == MCP_SCOPE_OFFLINE));
    assert_no_rest_scopes(scope);

    let redirect_uri = params.get("redirect_uri").unwrap().clone();
    assert!(
        redirect_uri.starts_with("http://127.0.0.1:") && redirect_uri.ends_with(CALLBACK_PATH),
        "callback must use fixed loopback path {CALLBACK_PATH}; got: {redirect_uri}"
    );
    let state = params.get("state").unwrap().clone();
    let challenge = params.get("code_challenge").unwrap().clone();
    assert!(!challenge.is_empty());

    {
        let mut st = state_arc.lock().unwrap();
        st.last_code_challenge = Some(challenge);
        st.last_redirect_uri = Some(redirect_uri.clone());
        st.last_requested_scope = Some(scope.to_owned());
    }

    if let Some(code) = code {
        let query = format!("code={code}&state={state}");
        std::thread::spawn(move || send_callback_raw(&redirect_uri, &query));
    } else if let Some(err) = error_query {
        let query = format!("error={err}&state={state}");
        std::thread::spawn(move || send_callback_raw(&redirect_uri, &query));
    }
}

async fn connect_cloud_ok(
    service: &PlatformService,
    dir: &std::path::Path,
    fixture: &Fixture,
    site_url: Option<&str>,
) -> JiraMcpConnectResult {
    let cancel = CancelToken::default();
    let stages = Arc::new(Mutex::new(Vec::<String>::new()));
    let stages_ref = stages.clone();
    let state_ref = fixture.state.clone();
    let origin = fixture.origin.clone();
    let connected = service
        .jira_mcp_connect_cloud(dir, site_url, &cancel, &move |stage| match &stage {
            AtlassianOAuthStage::Browser { url } => {
                stages_ref.lock().unwrap().push("browser".to_owned());
                validate_and_capture_authorize(&origin, &state_ref, url, Some("mcp-code-1"), None);
            }
            AtlassianOAuthStage::Exchanging => {
                stages_ref.lock().unwrap().push("exchanging".to_owned());
            }
            AtlassianOAuthStage::DiscoveringSites => {
                stages_ref.lock().unwrap().push("discovering".to_owned());
            }
            AtlassianOAuthStage::Completed => {
                stages_ref.lock().unwrap().push("completed".to_owned());
            }
        })
        .await
        .unwrap();
    assert_eq!(
        *stages.lock().unwrap(),
        vec!["browser", "exchanging", "discovering", "completed"]
    );
    connected
}

async fn connect_ok(
    service: &PlatformService,
    dir: &std::path::Path,
    fixture: &Fixture,
    site_url: &str,
) -> String {
    let res = connect_cloud_ok(service, dir, fixture, Some(site_url)).await;
    res.sites[0].url.clone()
}

#[tokio::test]
async fn jira_mcp_one_click_connect_none_site_discovers_identity_multi_site_and_capabilities() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let connected: JiraMcpConnectResult =
        connect_cloud_ok(&service, dir.path(), &fixture, None).await;
    assert_eq!(connected.user.account_id, ACCOUNT_ALICE);
    assert_eq!(connected.user.display_name, "Alice Example");
    assert_eq!(connected.user.email.as_deref(), Some("alice@example.test"));
    assert_eq!(connected.sites.len(), 2);
    assert_eq!(connected.sites[0].cloud_id, CLOUD_ACME);
    assert_eq!(connected.sites[0].url, SITE_ACME);
    assert_eq!(connected.sites[1].cloud_id, CLOUD_BETA);
    assert_eq!(connected.sites[1].url, SITE_BETA);

    let caps: JiraMcpCapabilities = connected.capabilities;
    assert!(caps.can_search);
    assert!(caps.can_comment);
    assert!(caps.can_transition);
    assert!(caps.can_edit_issue);
    assert!(caps.can_assign);
    assert!(!caps.can_download_attachments);

    let requested = fixture
        .state
        .lock()
        .unwrap()
        .last_requested_scope
        .clone()
        .unwrap();
    for expected in ALL_MCP_SCOPES {
        assert!(
            requested.split_whitespace().any(|s| s == *expected),
            "one-click connect must request {expected}; got: {requested}"
        );
    }

    let accounts: Vec<JiraMcpAccountSummary> = service.jira_mcp_accounts(dir.path()).unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].account_id, ACCOUNT_ALICE);
    assert_eq!(accounts[0].sites.len(), 2);

    assert!(fixture.state.lock().unwrap().mcp_tools_list_calls >= 1);
    assert!(fixture.state.lock().unwrap().mcp_user_info_calls >= 1);
    assert_no_secrets_in_db(dir.path());
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_fallback_identity_uses_get_jira_current_user_when_atlassian_user_info_unavailable(
) {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    fixture.set_fallback_current_user(true);
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let connected = connect_cloud_ok(&service, dir.path(), &fixture, None).await;
    assert_eq!(connected.user.account_id, ACCOUNT_ALICE);
    assert_eq!(connected.user.display_name, "Alice Example");
    assert_eq!(connected.user.email.as_deref(), Some("alice@example.test"));
    assert!(fixture.state.lock().unwrap().mcp_current_user_calls >= 1);
}

#[tokio::test]
async fn jira_mcp_multi_account_isolation_and_per_account_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    fixture.set_persona(UserPersona::alice_multi_site());
    connect_cloud_ok(&service, dir.path(), &fixture, None).await;

    fixture.set_persona(UserPersona::bob_beta_only());
    connect_cloud_ok(&service, dir.path(), &fixture, None).await;

    let accounts = service.jira_mcp_accounts(dir.path()).unwrap();
    assert_eq!(accounts.len(), 2);
    assert!(accounts.iter().any(|a| a.account_id == ACCOUNT_ALICE));
    assert!(accounts.iter().any(|a| a.account_id == ACCOUNT_BOB));
    assert_eq!(
        fixture.counts().0,
        1,
        "DCR registration must be reused across accounts"
    );

    service
        .jira_mcp_disconnect_account(dir.path(), ACCOUNT_BOB)
        .await
        .unwrap();

    let after = service.jira_mcp_accounts(dir.path()).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].account_id, ACCOUNT_ALICE);
    assert_eq!(
        service
            .jira_mcp_issue(dir.path(), "YFG-42")
            .await
            .unwrap()
            .key,
        "YFG-42"
    );
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_legacy_single_profile_migration_without_clobbering() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let creds = Arc::new(MemoryHostCredentials::default());
    let profile = legacy_profile_key(dir.path());
    let legacy_conn = json!({
        "site": SITE_ACME,
        "cloud_id": CLOUD_ACME,
        "issuer": format!("{}{ISSUER_PATH}", fixture.origin),
        "resource": format!("{}{MCP_PATH}", fixture.origin),
        "client_id": ISSUED_CLIENT_ID,
        "token_endpoint": format!("{}{TOKEN_PATH}", fixture.origin),
        "access_token": ACCESS_TOKEN_INITIAL,
        "refresh_token": REFRESH_TOKEN_INITIAL,
        "expires_at": null,
        "scopes": format!("{MCP_SCOPE_READ_JIRA} {MCP_SCOPE_OFFLINE}")
    });
    creds
        .set(
            &format!("jira.mcp.conn.{profile}"),
            &legacy_conn.to_string(),
        )
        .unwrap();

    let service = fixture.service(creds.clone());
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );
    let accounts = service.jira_mcp_accounts(dir.path()).unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].sites[0].url, SITE_ACME);

    fixture.set_persona(UserPersona::bob_beta_only());
    connect_cloud_ok(&service, dir.path(), &fixture, None).await;

    let both = service.jira_mcp_accounts(dir.path()).unwrap();
    assert_eq!(
        both.len(),
        2,
        "connecting a new account must not clobber migrated legacy account"
    );
    assert!(both
        .iter()
        .any(|a| a.sites.iter().any(|s| s.url == SITE_ACME)));
    assert!(both.iter().any(|a| a.account_id == ACCOUNT_BOB));
}

#[tokio::test]
async fn jira_mcp_tools_list_capabilities_restrict_missing_write_or_search_tools() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    fixture.set_advertised_scopes(&[MCP_SCOPE_READ_JIRA, MCP_SCOPE_OFFLINE]);
    fixture.set_advertised_tools(&[
        "atlassianUserInfo",
        "getAccessibleAtlassianResources",
        "getJiraIssue",
    ]);
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let connected = connect_cloud_ok(&service, dir.path(), &fixture, None).await;
    assert!(!connected.capabilities.can_search);
    assert!(!connected.capabilities.can_comment);
    assert!(!connected.capabilities.can_transition);
    assert!(!connected.capabilities.can_edit_issue);
    assert!(!connected.capabilities.can_assign);
    assert!(!connected.capabilities.can_download_attachments);
}

#[tokio::test]
async fn jira_mcp_search_and_full_issue_detail_and_list_operations() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let connected = connect_cloud_ok(&service, dir.path(), &fixture, None).await;
    let account_id = &connected.user.account_id;

    let search: JiraMcpSearchResult = service
        .jira_mcp_search_issues(
            dir.path(),
            account_id,
            CLOUD_ACME,
            "project = YFG",
            Some(25),
            None,
        )
        .await
        .unwrap();
    assert_eq!(search.issues.len(), 1);
    assert_eq!(search.issues[0].key, "YFG-42");
    assert_eq!(search.next_page_token.as_deref(), Some("page-2-token"));
    assert_eq!(search.total, Some(2));
    assert!(!search.is_last);

    let detail: JiraMcpIssueDetail = service
        .jira_mcp_issue_detail(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .unwrap();
    assert_eq!(detail.key, "YFG-42");
    assert_eq!(detail.summary, "Verify MCP OAuth v2 fixture");
    assert!(detail.description_adf.is_some());
    assert!(detail.description_text.contains("Detailed issue body"));
    assert_eq!(detail.reporter_name.as_deref(), Some("Bob Example"));
    assert_eq!(detail.assignee_name.as_deref(), Some("Alice Example"));
    assert_eq!(detail.labels, vec!["mcp", "workflow"]);
    assert_eq!(detail.parent_key.as_deref(), Some("YFG-1"));
    assert_eq!(detail.parent_summary.as_deref(), Some("Epic Parent"));
    assert_eq!(detail.attachments.len(), 1);
    let att: &JiraMcpAttachment = &detail.attachments[0];
    assert_eq!(att.filename, "spec.pdf");
    assert_eq!(att.mime_type, "application/pdf");
    assert_eq!(att.size_bytes, 2048);
    assert!(!att.downloadable);
    assert_eq!(detail.comments.len(), 1);
    assert!(detail.comments[0].body_text.contains("Looks ready"));

    let projects: Vec<JiraMcpProject> = service
        .jira_mcp_list_projects(dir.path(), account_id, CLOUD_ACME)
        .await
        .unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].key, "YFG");

    let transitions: Vec<JiraMcpTransition> = service
        .jira_mcp_list_transitions(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .unwrap();
    assert_eq!(transitions.len(), 1);
    assert_eq!(transitions[0].id, "31");
    assert_eq!(transitions[0].to_status, "Done");

    let comments: Vec<JiraMcpComment> = service
        .jira_mcp_list_comments(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .unwrap();
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].id, "c-100");

    let users: Vec<JiraMcpUser> = service
        .jira_mcp_list_assignable_users(dir.path(), account_id, CLOUD_ACME, Some("YFG-42"))
        .await
        .unwrap();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].account_id, ACCOUNT_ALICE);

    let links: Vec<JiraMcpRemoteLink> = service
        .jira_mcp_list_remote_links(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .unwrap();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].title, "PR #12");
    assert_eq!(links[0].url, "https://github.com/example/repo/pull/12");

    let added = service
        .jira_mcp_add_or_edit_comment(
            dir.path(),
            account_id,
            CLOUD_ACME,
            "YFG-42",
            "New note",
            None,
        )
        .await
        .unwrap();
    assert_eq!(added.id, "c-new-1");
    assert_eq!(added.body_text, "New note");

    let edited = service
        .jira_mcp_add_or_edit_comment(
            dir.path(),
            account_id,
            CLOUD_ACME,
            "YFG-42",
            "Edited note",
            Some("c-100"),
        )
        .await
        .unwrap();
    assert_eq!(edited.id, "c-100");
    assert_eq!(edited.body_text, "Edited note");

    service
        .jira_mcp_transition_issue(dir.path(), account_id, CLOUD_ACME, "YFG-42", "31")
        .await
        .unwrap();

    service
        .jira_mcp_edit_issue(
            dir.path(),
            account_id,
            CLOUD_ACME,
            "YFG-42",
            &JiraMcpIssueEditInput {
                summary: Some("Updated summary".to_owned()),
                description_text: Some("Updated description".to_owned()),
                priority_name: Some("Highest".to_owned()),
                labels: Some(vec!["updated".to_owned()]),
                assignee_account_id: Some(ACCOUNT_ALICE.to_owned()),
            },
        )
        .await
        .unwrap();

    let seen_names: Vec<String> = fixture
        .state
        .lock()
        .unwrap()
        .seen_tool_calls
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    for expected in [
        "searchJiraIssuesUsingJql",
        "getJiraIssue",
        "listJiraProjects",
        "listJiraTransitions",
        "listJiraIssueComments",
        "listJiraAssignableUsers",
        "listJiraRemoteIssueLinks",
        "addOrEditJiraIssueComment",
        "transitionJiraIssue",
        "editJiraIssue",
    ] {
        assert!(
            seen_names.iter().any(|n| n == expected),
            "missing tool call {expected}"
        );
    }
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_auth_bounded_401_403_redirect_and_redacted_tool_errors() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let connected = connect_cloud_ok(&service, dir.path(), &fixture, None).await;
    let account_id = &connected.user.account_id;

    for fault in [
        FaultMode::McpHttp401,
        FaultMode::McpHttp403,
        FaultMode::McpToolPermissionError,
    ] {
        fixture.set_fault(fault);
        let err = service
            .jira_mcp_issue_detail(dir.path(), account_id, CLOUD_ACME, "YFG-42")
            .await
            .expect_err("auth/permission fault must fail");
        assert!(
            matches!(err, PlatformError::AuthFailed { .. }),
            "expected AuthFailed, got: {err:?}"
        );
        assert_no_secrets_leaked(&err);
    }

    fixture.set_fault(FaultMode::McpToolGenericError);
    let generic = service
        .jira_mcp_issue_detail(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .expect_err("generic tool error must fail");
    assert!(matches!(generic, PlatformError::Api { .. }));
    assert_no_secrets_leaked(&generic);

    fixture.set_fault(FaultMode::McpRedirect);
    let redirect = service
        .jira_mcp_issue_detail(dir.path(), account_id, CLOUD_ACME, "YFG-42")
        .await
        .expect_err("redirect must fail");
    assert!(matches!(redirect, PlatformError::Api { .. }));
    assert_no_secrets_leaked(&redirect);

    assert_eq!(service.jira_mcp_accounts(dir.path()).unwrap().len(), 1);
}

#[tokio::test]
async fn jira_mcp_clean_connect_registers_uses_pkce_consent_resource_and_fetches_issue() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let site = connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    assert_eq!(site, SITE_ACME);
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );

    let issue: JiraMcpIssue = service.jira_mcp_issue(dir.path(), "YFG-42").await.unwrap();
    assert_eq!(issue.key, "YFG-42");
    assert_eq!(issue.summary, "Verify MCP OAuth v2 fixture");
    assert_eq!(issue.status, "In Progress");

    let (dcr, exchange, refresh, init, resources, issues) = fixture.counts();
    assert_eq!(dcr, 1);
    assert_eq!(exchange, 1);
    assert_eq!(refresh, 0);
    assert!(init >= 1);
    assert!(resources >= 1);
    assert_eq!(issues, 1);
    assert!(
        fixture.state.lock().unwrap().mcp_initialized_seen,
        "MCP notifications/initialized must be sent"
    );
    fixture.assert_no_legacy_or_rest_calls();
    assert_no_secrets_in_db(dir.path());
}

#[tokio::test]
async fn jira_mcp_reuse_across_service_restart_and_sse_issue_response() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let host_creds = Arc::new(MemoryHostCredentials::default());

    let service1 = fixture.service(host_creds.clone());
    assert_eq!(
        connect_ok(&service1, dir.path(), &fixture, SITE_ACME).await,
        SITE_ACME
    );
    let before = fixture.counts();
    drop(service1);

    fixture.set_sse(true);
    let service2 = fixture.service(host_creds);
    assert_eq!(
        service2.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );

    let issue = service2.jira_mcp_issue(dir.path(), "YFG-77").await.unwrap();
    assert_eq!(issue.key, "YFG-77");
    assert_eq!(issue.summary, "Verify MCP OAuth v2 fixture");
    assert_eq!(issue.status, "In Progress");

    let after = fixture.counts();
    assert_eq!(after.0, before.0, "restart must reuse DCR registration");
    assert_eq!(after.1, before.1, "restart must not re-run token exchange");
    assert_eq!(after.2, before.2, "unexpired token must not refresh");
    assert_eq!(after.5, before.5 + 1);
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_disconnect_clears_site_and_reconnect_reuses_registration() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    service.jira_mcp_disconnect(dir.path()).await.unwrap();
    assert_eq!(service.jira_mcp_site(dir.path()).unwrap(), None);

    let before_issue = fixture.counts();
    assert!(service.jira_mcp_issue(dir.path(), "YFG-42").await.is_err());
    assert_eq!(fixture.counts().5, before_issue.5);

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    let (dcr, exchange, _, _, _, _) = fixture.counts();
    assert_eq!(dcr, 1, "issued DCR registration must be kept on disconnect");
    assert_eq!(
        exchange, 2,
        "reconnect must complete a fresh consent exchange"
    );
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_refreshes_expired_token_with_issued_secret_and_resource() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    fixture.set_initial_expires_in(1);
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    let first = service.jira_mcp_issue(dir.path(), "YFG-42").await.unwrap();
    assert_eq!(first.key, "YFG-42");

    let second = service.jira_mcp_issue(dir.path(), "YFG-43").await.unwrap();
    assert_eq!(second.key, "YFG-43");

    let (_, exchange, refresh, _, _, issues) = fixture.counts();
    assert_eq!(exchange, 1);
    assert_eq!(
        refresh, 1,
        "rotated token should be reused without extra refresh"
    );
    assert_eq!(issues, 2);
    assert_eq!(
        fixture.state.lock().unwrap().seen_issue_tokens,
        vec![
            ACCESS_TOKEN_ROTATED.to_owned(),
            ACCESS_TOKEN_ROTATED.to_owned()
        ]
    );
    assert_no_secrets_in_db(dir.path());
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_cancel_persists_first_dcr_reuses_it_and_preserves_existing_site() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let first_cancel = CancelToken::default();
    let first_cancel_in_stage = first_cancel.clone();
    let first_err = service
        .jira_mcp_connect(dir.path(), SITE_ACME, &first_cancel, &move |stage| {
            if matches!(stage, AtlassianOAuthStage::Browser { .. }) {
                first_cancel_in_stage.cancel();
            }
        })
        .await
        .unwrap_err();
    assert!(
        matches!(first_err, PlatformError::Core(CoreError::Cancelled)),
        "expected Cancelled error; got: {first_err:?}"
    );
    assert_no_secrets_leaked(&first_err);
    assert_eq!(
        fixture.counts().0,
        1,
        "first cancelled consent must persist DCR"
    );
    assert_eq!(
        fixture.counts().1,
        0,
        "cancelled connect must not exchange token"
    );
    assert_eq!(service.jira_mcp_site(dir.path()).unwrap(), None);

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    assert_eq!(
        fixture.counts().0,
        1,
        "later connect must reuse persisted DCR"
    );
    assert_eq!(fixture.counts().1, 1);
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );

    let second_cancel = CancelToken::default();
    let second_cancel_in_stage = second_cancel.clone();
    let second_err = service
        .jira_mcp_connect(dir.path(), SITE_BETA, &second_cancel, &move |stage| {
            if matches!(stage, AtlassianOAuthStage::Browser { .. }) {
                second_cancel_in_stage.cancel();
            }
        })
        .await
        .unwrap_err();
    assert!(
        matches!(second_err, PlatformError::Core(CoreError::Cancelled)),
        "expected Cancelled error; got: {second_err:?}"
    );
    assert_no_secrets_leaked(&second_err);
    assert_eq!(fixture.counts().0, 1);
    assert_eq!(fixture.counts().1, 1);
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_site_mismatch_fails_without_clobbering_existing_connection() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;
    fixture.set_fault(FaultMode::McpMismatchOnlyBeta);

    let cancel = CancelToken::default();
    let err = service
        .jira_mcp_connect(dir.path(), SITE_ACME, &cancel, &|stage| {
            if let AtlassianOAuthStage::Browser { url } = &stage {
                validate_and_capture_authorize(
                    &fixture.origin,
                    &fixture.state,
                    url,
                    Some("mismatch-code"),
                    None,
                );
            }
        })
        .await
        .unwrap_err();
    assert_no_secrets_leaked(&err);
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );
}

#[tokio::test]
async fn jira_mcp_malformed_denied_missing_secret_and_redirect_errors_do_not_leak_or_clobber() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    connect_ok(&service, dir.path(), &fixture, SITE_ACME).await;

    for fault in [
        FaultMode::ProtectedResourceRedirect,
        FaultMode::AuthMetadataMissingS256,
        FaultMode::AuthMetadataMissingClientSecretPost,
        FaultMode::AuthMetadataRedirect,
        FaultMode::DcrMissingSecret,
        FaultMode::DcrExpiredSecret,
        FaultMode::DcrWrongAuthMethod,
        FaultMode::DcrRedirect,
        FaultMode::TokenForbiddenWithRawBody,
    ] {
        let fresh_service = fixture.service(Arc::new(MemoryHostCredentials::default()));
        fixture.set_fault(fault);
        let cancel = CancelToken::default();
        let err = fresh_service
            .jira_mcp_connect(dir.path(), SITE_BETA, &cancel, &|stage| {
                if let AtlassianOAuthStage::Browser { url } = &stage {
                    validate_and_capture_authorize(
                        &fixture.origin,
                        &fixture.state,
                        url,
                        Some("fault-code"),
                        None,
                    );
                }
            })
            .await
            .expect_err("fault mode must fail connect");
        assert_no_secrets_leaked(&err);
        assert_eq!(
            service.jira_mcp_site(dir.path()).unwrap().as_deref(),
            Some(SITE_ACME),
            "failed connect must not clobber existing connected site"
        );
    }

    fixture.set_fault(FaultMode::None);
    let cancel = CancelToken::default();
    let denied = service
        .jira_mcp_connect(dir.path(), SITE_BETA, &cancel, &|stage| {
            if let AtlassianOAuthStage::Browser { url } = &stage {
                validate_and_capture_authorize(
                    &fixture.origin,
                    &fixture.state,
                    url,
                    None,
                    Some("access_denied"),
                );
            }
        })
        .await
        .expect_err("denied consent must fail connect");
    assert_no_secrets_leaked(&denied);
    assert_eq!(
        service.jira_mcp_site(dir.path()).unwrap().as_deref(),
        Some(SITE_ACME)
    );
    fixture.assert_no_legacy_or_rest_calls();
}

#[tokio::test]
async fn jira_mcp_rejects_invalid_site_urls_before_network_calls() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    for bad_site in [
        "http://acme.atlassian.net",
        "https://example.com",
        "https://user:pass@acme.atlassian.net",
        "not a url",
    ] {
        let cancel = CancelToken::default();
        let err = service
            .jira_mcp_connect(dir.path(), bad_site, &cancel, &|_| {})
            .await
            .unwrap_err();
        assert_no_secrets_leaked(&err);
    }
    assert!(
        fixture.http.requests().is_empty(),
        "invalid site URL must be rejected before any discovery request"
    );
}
