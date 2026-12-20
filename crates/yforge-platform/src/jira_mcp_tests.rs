use std::collections::HashMap;
use std::io::Write;
use std::net::TcpStream;
use std::sync::{Arc, Mutex};

use reqwest::Url;
use serde_json::{json, Value};
use yforge_ai::MemoryStore;
use yforge_core::{AtlassianOAuthStage, CancelToken, CoreError, MemoryHostCredentials};

use crate::atlassian_oauth::AtlassianOAuthConfig;
use crate::error::PlatformError;
use crate::fake::{HttpFake, Recorded, Reply};
use crate::jira_mcp::JiraMcpIssue;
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
const MCP_SCOPE_READ: &str = "read:jira:agent-interface";
const MCP_SCOPE_OFFLINE: &str = "offline_access";
const SITE_ACME: &str = "https://acme.atlassian.net";
const SITE_BETA: &str = "https://beta.atlassian.net";
const CLOUD_ACME: &str = "cloud-acme-1";
const CLOUD_BETA: &str = "cloud-beta-2";

const ISSUED_CLIENT_ID: &str = "yforge-dcr-client-1";
const ISSUED_CLIENT_SECRET: &str = "yforge-dcr-secret-do-not-leak";
const ACCESS_TOKEN_INITIAL: &str = "mcp-access-token-initial-secret";
const REFRESH_TOKEN_INITIAL: &str = "mcp-refresh-token-initial-secret";
const ACCESS_TOKEN_ROTATED: &str = "mcp-access-token-rotated-secret";
const REFRESH_TOKEN_ROTATED: &str = "mcp-refresh-token-rotated-secret";
const RAW_ERROR_SENTINEL: &str = "raw-provider-internal-error-do-not-leak";

const FORBIDDEN_REST_SCOPES: &[&str] = &[
    "read:me",
    "read:jira-user",
    "read:jira-work",
    "write:jira-work",
    "read:board-scope:jira-software",
    "read:sprint:jira-software",
    "write:sprint:jira-software",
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
}

#[derive(Default)]
struct FixtureState {
    origin: String,
    fault: FaultMode,
    use_sse: bool,
    initial_expires_in: u64,
    expected_access_token: String,
    last_code_challenge: Option<String>,
    last_redirect_uri: Option<String>,
    dcr_calls: usize,
    token_exchange_calls: usize,
    refresh_calls: usize,
    mcp_init_calls: usize,
    mcp_resources_calls: usize,
    mcp_issue_calls: usize,
    mcp_initialized_seen: bool,
    seen_issue_tokens: Vec<String>,
}

struct Fixture {
    http: HttpFake,
    origin: String,
    state: Arc<Mutex<FixtureState>>,
}

impl Fixture {
    fn start() -> Self {
        let state = Arc::new(Mutex::new(FixtureState {
            initial_expires_in: 3600,
            expected_access_token: ACCESS_TOKEN_INITIAL.to_owned(),
            ..FixtureState::default()
        }));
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
    ] {
        assert!(
            !db_bytes
                .windows(secret.len())
                .any(|w| w == secret.as_bytes()),
            "secret `{secret}` must never be stored in plaintext SQLite"
        );
    }
}

fn handle_request(state: &Arc<Mutex<FixtureState>>, req: &Recorded) -> Reply {
    let path = request_path(&req.path);
    let (origin, fault, use_sse, initial_expires_in) = {
        let st = state.lock().unwrap();
        (
            st.origin.clone(),
            st.fault.clone(),
            st.use_sse,
            st.initial_expires_in,
        )
    };
    let resource = format!("{origin}{MCP_PATH}");
    let issuer = format!("{origin}{ISSUER_PATH}");

    if req.method == "GET" && path == PROTECTED_RESOURCE_PATH {
        assert!(
            req.header("authorization").is_none(),
            "Authorization header must only be sent to the MCP endpoint"
        );
        if matches!(fault, FaultMode::ProtectedResourceRedirect) {
            return Reply::status(302, "{}")
                .header("Location", &format!("{origin}/redirected-trap"));
        }
        return Reply::ok(
            &json!({
                "resource": resource,
                "authorization_servers": [issuer],
                "bearer_methods_supported": ["header"],
                "scopes_supported": [MCP_SCOPE_READ, MCP_SCOPE_OFFLINE],
            })
            .to_string(),
        );
    }

    if req.method == "GET" && path == AUTH_SERVER_METADATA_PATH {
        assert!(
            req.header("authorization").is_none(),
            "Authorization header must only be sent to the MCP endpoint"
        );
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
                "scopes_supported": [MCP_SCOPE_READ, MCP_SCOPE_OFFLINE],
            })
            .to_string(),
        );
    }

    if req.method == "POST" && path == DCR_PATH {
        assert!(
            req.header("authorization").is_none(),
            "Authorization header must only be sent to the MCP endpoint"
        );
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
                u.as_str()
                    .and_then(|s| Url::parse(s).ok())
                    .is_some_and(|parsed| {
                        parsed.scheme() == "http"
                            && parsed.host_str() == Some("127.0.0.1")
                            && parsed.path() == CALLBACK_PATH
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
        let mut payload = json!({
            "client_id": ISSUED_CLIENT_ID,
            "client_secret_expires_at": expires_at,
            "token_endpoint_auth_method": auth_method,
            "redirect_uris": redirect_uris,
        });
        if !matches!(fault, FaultMode::DcrMissingSecret) {
            payload["client_secret"] = json!(ISSUED_CLIENT_SECRET);
        }
        return Reply::status(201, &payload.to_string());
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
                st.expected_access_token = ACCESS_TOKEN_INITIAL.to_owned();
                return Reply::ok(
                    &json!({
                        "access_token": ACCESS_TOKEN_INITIAL,
                        "refresh_token": REFRESH_TOKEN_INITIAL,
                        "token_type": "Bearer",
                        "expires_in": initial_expires_in,
                        "scope": format!("{MCP_SCOPE_READ} {MCP_SCOPE_OFFLINE}"),
                    })
                    .to_string(),
                );
            }
            Some("refresh_token") => {
                let mut st = state.lock().unwrap();
                st.refresh_calls += 1;
                assert_eq!(
                    form.get("refresh_token").map(String::as_str),
                    Some(REFRESH_TOKEN_INITIAL)
                );
                st.expected_access_token = ACCESS_TOKEN_ROTATED.to_owned();
                return Reply::ok(
                    &json!({
                        "access_token": ACCESS_TOKEN_ROTATED,
                        "refresh_token": REFRESH_TOKEN_ROTATED,
                        "token_type": "Bearer",
                        "expires_in": 3600,
                        "scope": format!("{MCP_SCOPE_READ} {MCP_SCOPE_OFFLINE}"),
                    })
                    .to_string(),
                );
            }
            other => panic!("unexpected grant_type: {other:?}"),
        }
    }

    if req.method == "POST" && path == MCP_PATH {
        let auth = req.header("authorization").unwrap_or("");
        let expected_token = state.lock().unwrap().expected_access_token.clone();
        assert_eq!(
            auth,
            format!("Bearer {expected_token}"),
            "MCP call must carry current bearer token"
        );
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
                match name {
                    "getAccessibleAtlassianResources" => {
                        state.lock().unwrap().mcp_resources_calls += 1;
                        let resources = if matches!(fault, FaultMode::McpMismatchOnlyBeta) {
                            json!([{ "id": CLOUD_BETA, "url": SITE_BETA, "name": "Beta" }])
                        } else {
                            json!([{ "id": CLOUD_ACME, "url": SITE_ACME, "name": "Acme" }])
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
                        assert_eq!(cloud_id, CLOUD_ACME);
                        let mut st = state.lock().unwrap();
                        st.mcp_issue_calls += 1;
                        st.seen_issue_tokens.push(expected_token);
                        let issue = json!({
                            "key": key,
                            "fields": {
                                "summary": "Verify MCP OAuth v2 fixture",
                                "status": { "name": "In Progress" }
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
    assert!(scope.split_whitespace().any(|s| s == MCP_SCOPE_READ));
    assert!(scope.split_whitespace().any(|s| s == MCP_SCOPE_OFFLINE));
    assert_no_rest_scopes(scope);

    let redirect_uri = params.get("redirect_uri").unwrap().clone();
    let parsed_redirect = Url::parse(&redirect_uri).expect("valid redirect_uri");
    assert_eq!(parsed_redirect.scheme(), "http");
    assert_eq!(parsed_redirect.host_str(), Some("127.0.0.1"));
    assert_eq!(parsed_redirect.path(), CALLBACK_PATH);

    let state = params.get("state").unwrap().clone();
    let challenge = params.get("code_challenge").unwrap().clone();
    assert!(!challenge.is_empty());

    {
        let mut st = state_arc.lock().unwrap();
        st.last_code_challenge = Some(challenge);
        st.last_redirect_uri = Some(redirect_uri.clone());
    }

    if let Some(code) = code {
        let query = format!("code={code}&state={state}");
        std::thread::spawn(move || send_callback_raw(&redirect_uri, &query));
    } else if let Some(err) = error_query {
        let query = format!("error={err}&state={state}");
        std::thread::spawn(move || send_callback_raw(&redirect_uri, &query));
    }
}

async fn connect_ok(
    service: &PlatformService,
    dir: &std::path::Path,
    fixture: &Fixture,
    site_url: &str,
) -> String {
    let cancel = CancelToken::default();
    let stages = Arc::new(Mutex::new(Vec::<String>::new()));
    let stages_ref = stages.clone();
    let state_ref = fixture.state.clone();
    let origin = fixture.origin.clone();
    let connected = service
        .jira_mcp_connect(dir, site_url, &cancel, &move |stage| match &stage {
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

#[tokio::test]
async fn jira_mcp_clean_connect_registers_uses_pkce_consent_resource_and_fetches_issue() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();
    let fixture = Fixture::start();
    let service = fixture.service(Arc::new(MemoryHostCredentials::default()));

    let site = connect_ok(
        &service,
        dir.path(),
        &fixture,
        "https://acme.atlassian.net/jira/your-work",
    )
    .await;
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
    assert!(fixture.state.lock().unwrap().mcp_initialized_seen);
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
