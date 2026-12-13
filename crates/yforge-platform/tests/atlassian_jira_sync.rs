mod common;

use std::collections::HashMap;
use std::io::Write;
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use common::{HttpFake, Recorded, Reply};
use yforge_ai::MemoryStore;
use yforge_core::{
    AtlassianAuthKind, AtlassianOAuthStage, CancelToken, HostCredentials, JiraAuthMethod,
    JiraOutboxStatus, JiraStatusCategory, MemoryHostCredentials,
};
use yforge_platform::{
    AtlassianHostedConfig, AtlassianOAuthConfig, AtlassianTokenBundle, CustomAtlassianOAuth,
    PlatformService,
};

fn decode_pct(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(b) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(b);
                i += 3;
                continue;
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap()
}

fn parse_query(url: &str) -> HashMap<String, String> {
    let query = url.split_once('?').map_or("", |(_, q)| q);
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(k, v)| (decode_pct(k), decode_pct(v)))
        .collect()
}

fn send_callback(redirect_uri: &str, state: &str, code: &str) {
    let stripped = redirect_uri.strip_prefix("http://").unwrap();
    let (addr, path) = stripped.split_once('/').unwrap();
    let mut stream = TcpStream::connect(addr).unwrap();
    let req = format!(
        "GET /{path}?code={code}&state={state} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(req.as_bytes()).unwrap();
}

#[tokio::test]
async fn hosted_atlassian_oauth_sign_in_exchanges_without_client_secret_and_discovers_sites() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();

    let fake = HttpFake::start(|req: &Recorded| {
        let path = decode_pct(&req.path);
        if req.method == "POST" && path == "/oauth/atlassian/exchange" {
            let form = parse_query(&format!("?{}", req.body));
            assert_eq!(
                form.get("grant_type").map(String::as_str),
                Some("authorization_code")
            );
            assert_eq!(
                form.get("client_id").map(String::as_str),
                Some("yforge-hosted-cid")
            );
            assert_eq!(form.get("code").map(String::as_str), Some("auth-code-99"));
            assert!(form.get("code_verifier").is_some_and(|v| v.len() >= 32));
            // Option 1 invariant: hosted exchange NEVER receives a client_secret from desktop.
            assert!(!form.contains_key("client_secret"));
            Reply::ok(
                r#"{"access_token":"atl-access-1","refresh_token":"atl-refresh-1","expires_in":3600,"scope":"offline_access read:me read:jira-work"}"#,
            )
        } else if req.method == "GET" && path == "/me" {
            assert_eq!(req.header("authorization"), Some("Bearer atl-access-1"));
            Reply::ok(
                r#"{"account_id":"acc-42","name":"Taylor Dev","email":"taylor@example.test","picture":"https://avatar.example.test/t.png"}"#,
            )
        } else if req.method == "GET" && path == "/oauth/token/accessible-resources" {
            assert_eq!(req.header("authorization"), Some("Bearer atl-access-1"));
            Reply::ok(
                r#"[
                    {"id":"cloud-1","name":"Acme","url":"https://acme.atlassian.net","scopes":["read:jira-work"]},
                    {"id":"cloud-2","name":"Beta","url":"https://beta.atlassian.net","scopes":["read:jira-work"]}
                ]"#,
            )
        } else if req.method == "GET"
            && path.starts_with("/ex/jira/cloud-1/rest/api/3/project/search")
        {
            Reply::ok(r#"{"values":[{"key":"ACME","name":"Acme Core"}],"isLast":true}"#)
        } else if req.method == "GET"
            && path.starts_with("/ex/jira/cloud-2/rest/api/3/project/search")
        {
            Reply::ok(r#"{"values":[{"key":"BETA","name":"Beta App"}],"isLast":true}"#)
        } else {
            Reply::status(404, "{}")
        }
    });

    let base = format!("http://{}", fake.host);
    let config = AtlassianOAuthConfig {
        hosted: Some(AtlassianHostedConfig {
            client_id: "yforge-hosted-cid".to_owned(),
            exchange_url: format!("{base}/oauth/atlassian/exchange"),
            authorize_url: Some(format!("{base}/authorize")),
            api_base: Some(base.clone()),
            callback_port: 0,
        }),
        ..AtlassianOAuthConfig::default()
    };

    let host_creds = Arc::new(MemoryHostCredentials::default());
    let service = PlatformService::new(Arc::new(MemoryStore::default()))
        .with_atlassian(config, host_creds.clone());

    assert!(service.atlassian_oauth_options().hosted_available);

    let stages = Arc::new(Mutex::new(Vec::<String>::new()));
    let stages_ref = stages.clone();
    let cancel = CancelToken::default();

    let (account, connections) = service
        .atlassian_sign_in(dir.path(), None, &cancel, &move |stage| match &stage {
            AtlassianOAuthStage::Browser { url } => {
                stages_ref.lock().unwrap().push("browser".to_owned());
                let params = parse_query(url);
                assert_eq!(
                    params.get("audience").map(String::as_str),
                    Some("api.atlassian.com")
                );
                assert_eq!(
                    params.get("code_challenge_method").map(String::as_str),
                    Some("S256")
                );
                assert_eq!(params.get("prompt").map(String::as_str), Some("consent"));
                assert!(params.get("scope").unwrap().contains("offline_access"));
                let redirect_uri = params.get("redirect_uri").unwrap().clone();
                let state = params.get("state").unwrap().clone();
                std::thread::spawn(move || send_callback(&redirect_uri, &state, "auth-code-99"));
            }
            AtlassianOAuthStage::Exchanging => {
                stages_ref.lock().unwrap().push("exchanging".to_owned())
            }
            AtlassianOAuthStage::DiscoveringSites => {
                stages_ref.lock().unwrap().push("discovering".to_owned())
            }
            AtlassianOAuthStage::Completed => {
                stages_ref.lock().unwrap().push("completed".to_owned())
            }
        })
        .await
        .unwrap();

    assert_eq!(account.account_id, "acc-42");
    assert_eq!(account.auth_kind, AtlassianAuthKind::Hosted);
    assert_eq!(connections.len(), 2);
    assert_eq!(connections[0].auth_method, JiraAuthMethod::OauthCloud);
    assert_eq!(connections[0].cloud_id.as_deref(), Some("cloud-1"));
    assert_eq!(connections[0].projects[0].key, "ACME");
    assert_eq!(connections[1].cloud_id.as_deref(), Some("cloud-2"));

    // Verify refresh token lives in secure HostCredentials store, NOT in SQLite bytes.
    let stored = host_creds.get(&account.id).unwrap().unwrap();
    assert!(stored.contains("atl-refresh-1"));
    let db_bytes = std::fs::read(dir.path().join("yforge.db")).unwrap();
    assert!(
        !db_bytes
            .windows("atl-refresh-1".len())
            .any(|w| w == b"atl-refresh-1"),
        "refresh token must never be persisted in plaintext SQLite"
    );
    assert_eq!(
        *stages.lock().unwrap(),
        vec!["browser", "exchanging", "discovering", "completed"]
    );
}

#[tokio::test]
async fn custom_byo_oauth_path_works_when_hosted_binding_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();

    let fake = HttpFake::start(|req: &Recorded| {
        let path = decode_pct(&req.path);
        if req.method == "POST" && path == "/oauth/token" {
            let form = parse_query(&format!("?{}", req.body));
            assert_eq!(form.get("client_id").map(String::as_str), Some("byo-cid"));
            assert_eq!(
                form.get("client_secret").map(String::as_str),
                Some("byo-sec")
            );
            Reply::ok(r#"{"access_token":"byo-acc","refresh_token":"byo-ref","expires_in":3600}"#)
        } else if path == "/me" {
            Reply::ok(r#"{"account_id":"byo-u1","name":"BYO User","email":"byo@example.test"}"#)
        } else if path == "/oauth/token/accessible-resources" {
            Reply::ok(
                r#"[{"id":"cloud-byo","name":"BYO Site","url":"https://byo.atlassian.net","scopes":[]}]"#,
            )
        } else if path.starts_with("/ex/jira/cloud-byo/rest/api/3/project/search") {
            Reply::ok(r#"{"values":[{"key":"BYO","name":"BYO Project"}],"isLast":true}"#)
        } else {
            Reply::status(404, "{}")
        }
    });

    let base = format!("http://{}", fake.host);
    let config = AtlassianOAuthConfig {
        hosted: None,
        authorize_url_override: Some(format!("{base}/authorize")),
        token_url_override: Some(format!("{base}/oauth/token")),
        api_base_override: Some(base),
    };
    let creds = Arc::new(MemoryHostCredentials::default());
    let service =
        PlatformService::new(Arc::new(MemoryStore::default())).with_atlassian(config, creds);

    let opts = service.atlassian_oauth_options();
    assert!(!opts.hosted_available);
    assert!(opts.hosted_unavailable_reason.is_some());

    let cancel = CancelToken::default();
    let (account, conns) = service
        .atlassian_sign_in(
            dir.path(),
            Some(CustomAtlassianOAuth {
                client_id: "byo-cid".to_owned(),
                client_secret: "byo-sec".to_owned(),
                callback_port: 0,
            }),
            &cancel,
            &|stage| {
                if let AtlassianOAuthStage::Browser { url } = stage {
                    let params = parse_query(&url);
                    let redirect = params.get("redirect_uri").unwrap().clone();
                    let state = params.get("state").unwrap().clone();
                    std::thread::spawn(move || send_callback(&redirect, &state, "byo-code"));
                }
            },
        )
        .await
        .unwrap();

    assert_eq!(account.auth_kind, AtlassianAuthKind::Custom);
    assert_eq!(conns.len(), 1);
    assert_eq!(conns[0].projects[0].key, "BYO");
}

#[tokio::test]
async fn concurrent_expired_oauth_requests_share_single_flight_rotating_refresh() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();

    let refresh_calls = Arc::new(AtomicUsize::new(0));
    let refresh_counter = refresh_calls.clone();

    let fake = HttpFake::start(move |req: &Recorded| {
        let path = decode_pct(&req.path);
        if req.method == "POST" && path == "/oauth/atlassian/exchange" {
            let count = refresh_counter.fetch_add(1, Ordering::SeqCst);
            assert_eq!(count, 0, "single-flight refresh must only fire once");
            let form = parse_query(&format!("?{}", req.body));
            assert_eq!(
                form.get("grant_type").map(String::as_str),
                Some("refresh_token")
            );
            assert_eq!(
                form.get("refresh_token").map(String::as_str),
                Some("rot-ref-1")
            );
            assert!(!form.contains_key("client_secret"));
            std::thread::sleep(std::time::Duration::from_millis(60));
            Reply::ok(
                r#"{"access_token":"fresh-access-2","refresh_token":"rot-ref-2","expires_in":3600}"#,
            )
        } else if path.starts_with("/ex/jira/cloud-sf/rest/api/3/myself") {
            assert_eq!(req.header("authorization"), Some("Bearer fresh-access-2"));
            Reply::ok(r#"{"displayName":"Rotated User","accountId":"sf-1"}"#)
        } else if path.starts_with("/ex/jira/cloud-sf/rest/api/3/project/search") {
            assert_eq!(req.header("authorization"), Some("Bearer fresh-access-2"));
            Reply::ok(r#"{"values":[{"key":"SF","name":"SingleFlight"}],"isLast":true}"#)
        } else {
            Reply::status(404, "{}")
        }
    });

    let base = format!("http://{}", fake.host);
    let account = yforge_core::atlassian_account_upsert(
        dir.path(),
        "sf-1",
        "Rotated User",
        Some("sf@example.test"),
        None,
        AtlassianAuthKind::Hosted,
        "cid-sf",
        Some(&format!("{base}/oauth/atlassian/exchange")),
        0,
        "offline_access",
    )
    .unwrap();
    let conn = yforge_core::jira_connection_upsert_oauth(
        dir.path(),
        yforge_core::JiraKind::Cloud,
        JiraAuthMethod::OauthCloud,
        &account.id,
        Some("cloud-sf"),
        "https://sf.atlassian.net",
        Some("sf@example.test"),
        "Rotated User",
        &[],
        true,
    )
    .unwrap();

    let creds = Arc::new(MemoryHostCredentials::default());
    let expired_bundle = AtlassianTokenBundle {
        access_token: "stale-access-1".to_owned(),
        refresh_token: Some("rot-ref-1".to_owned()),
        expires_at: Some(1_000), // already expired
        auth_kind: AtlassianAuthKind::Hosted,
        client_id: "cid-sf".to_owned(),
        client_secret: None,
        exchange_url: Some(format!("{base}/oauth/atlassian/exchange")),
        token_url: format!("{base}/oauth/token"),
        api_base: base,
        scopes: "offline_access".to_owned(),
    };
    creds
        .set(
            &account.id,
            &serde_json::to_string(&expired_bundle).unwrap(),
        )
        .unwrap();

    let service = Arc::new(
        PlatformService::new(Arc::new(MemoryStore::default()))
            .with_atlassian(AtlassianOAuthConfig::default(), creds.clone()),
    );

    let mut handles = Vec::new();
    for _ in 0..4 {
        let svc = service.clone();
        let d = dir.path().to_path_buf();
        let cid = conn.id.clone();
        handles.push(tokio::spawn(async move { svc.jira_test(&d, &cid).await }));
    }
    for h in handles {
        assert_eq!(h.await.unwrap().unwrap(), "Rotated User");
    }

    assert_eq!(refresh_calls.load(Ordering::SeqCst), 1);
    let updated_raw = creds.get(&account.id).unwrap().unwrap();
    let updated: AtlassianTokenBundle = serde_json::from_str(&updated_raw).unwrap();
    assert_eq!(updated.access_token, "fresh-access-2");
    assert_eq!(updated.refresh_token.as_deref(), Some("rot-ref-2"));
}

#[tokio::test]
async fn board_delta_sync_outbox_recovery_and_429_retry_work_end_to_end() {
    let dir = tempfile::tempdir().unwrap();
    yforge_core::start_storage(dir.path()).unwrap();

    let offline = Arc::new(AtomicBool::new(false));
    let rate_limit_once = Arc::new(AtomicBool::new(true));
    let remote_status = Arc::new(Mutex::new((
        "1".to_owned(),
        "To Do".to_owned(),
        "new".to_owned(),
    )));
    let remote_comments = Arc::new(Mutex::new(Vec::<(String, String)>::new()));

    let offline_r = offline.clone();
    let rl_r = rate_limit_once.clone();
    let status_r = remote_status.clone();
    let comments_r = remote_comments.clone();

    let fake = HttpFake::start(move |req: &Recorded| {
        if offline_r.load(Ordering::SeqCst) {
            return Reply::status(503, r#"{"message":"temporarily offline"}"#);
        }
        let path = decode_pct(&req.path);
        if path == "/ex/jira/cloud-b/rest/agile/1.0/board?startAt=0&maxResults=50" {
            if rl_r.swap(false, Ordering::SeqCst) {
                return Reply::status(429, r#"{"message":"rate limited"}"#)
                    .header("Retry-After", "0");
            }
            Reply::ok(
                r#"{"values":[{"id":10,"name":"Core Sprint Board","type":"scrum","location":{"projectKey":"ENG"}}],"isLast":true}"#,
            )
        } else if path == "/ex/jira/cloud-b/rest/agile/1.0/board/10/configuration" {
            Reply::ok(
                r#"{"columnConfig":{"columns":[{"name":"To Do","statuses":[{"id":"1"}]},{"name":"In Progress","statuses":[{"id":"3"}]},{"name":"Done","statuses":[{"id":"5"}]}]}}"#,
            )
        } else if path.starts_with("/ex/jira/cloud-b/rest/agile/1.0/board/10/sprint/77/issue") {
            let (sid, sname, scat) = status_r.lock().unwrap().clone();
            Reply::ok(&format!(
                r#"{{"issues":[{{"id":"1001","key":"ENG-42","fields":{{"summary":"Wire Jira Board","description":{{"type":"doc","version":1,"content":[{{"type":"paragraph","content":[{{"type":"text","text":"Sync board and comments."}}]}}]}},"status":{{"id":"{sid}","name":"{sname}","statusCategory":{{"key":"{scat}"}}}},"issuetype":{{"name":"Story"}},"priority":{{"name":"High"}},"project":{{"key":"ENG"}},"assignee":{{"accountId":"u-1","displayName":"Taylor Dev"}},"labels":["jira"],"updated":"2026-12-12T10:00:00.000+0000"}}}}],"total":1}}"#
            ))
        } else if path.starts_with("/ex/jira/cloud-b/rest/agile/1.0/board/10/sprint?") {
            Reply::ok(
                r#"{"values":[{"id":77,"name":"Sprint 12","state":"active","startDate":"2026-12-01T00:00:00Z","endDate":"2026-12-14T00:00:00Z"}],"isLast":true}"#,
            )
        } else if req.method == "GET"
            && path.starts_with("/ex/jira/cloud-b/rest/api/3/issue/ENG-42/transitions")
        {
            Reply::ok(
                r#"{"transitions":[{"id":"31","name":"Start Progress","to":{"id":"3","name":"In Progress","statusCategory":{"key":"indeterminate"}},"fields":{}}]}"#,
            )
        } else if req.method == "POST"
            && path == "/ex/jira/cloud-b/rest/api/3/issue/ENG-42/transitions"
        {
            let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
            if body.pointer("/transition/id").and_then(|v| v.as_str()) == Some("bad-tr") {
                return Reply::status(400, r#"{"errorMessages":["Invalid transition"]}"#);
            }
            assert_eq!(
                body.pointer("/transition/id").and_then(|v| v.as_str()),
                Some("31")
            );
            *status_r.lock().unwrap() = (
                "3".to_owned(),
                "In Progress".to_owned(),
                "indeterminate".to_owned(),
            );
            Reply::status(204, "")
        } else if req.method == "POST" && path == "/ex/jira/cloud-b/rest/api/3/issue/ENG-42/comment"
        {
            let body: serde_json::Value = serde_json::from_str(&req.body).unwrap();
            assert_eq!(
                body.pointer("/body/type").and_then(|v| v.as_str()),
                Some("doc")
            );
            let text = yforge_platform::adf_to_plain_text(body.get("body").unwrap());
            let mut list = comments_r.lock().unwrap();
            let id = format!("srv-{}", list.len() + 1);
            list.push((id.clone(), text.clone()));
            Reply::status(
                201,
                &format!(
                    r#"{{"id":"{id}","author":{{"accountId":"u-1","displayName":"Taylor Dev"}},"body":{},"created":"2026-12-13T01:00:00.000+0000","updated":"2026-12-13T01:00:00.000+0000"}}"#,
                    body.get("body").unwrap()
                ),
            )
        } else if req.method == "GET"
            && path.starts_with("/ex/jira/cloud-b/rest/api/3/issue/ENG-42?")
        {
            let (sid, sname, scat) = status_r.lock().unwrap().clone();
            let list = comments_r.lock().unwrap();
            let comments_json: Vec<String> = list
                .iter()
                .map(|(cid, text)| {
                    format!(
                        r#"{{"id":"{cid}","author":{{"accountId":"u-1","displayName":"Taylor Dev"}},"body":{},"created":"2026-12-13T01:00:00.000+0000","updated":"2026-12-13T01:00:00.000+0000"}}"#,
                        yforge_platform::text_to_adf(text)
                    )
                })
                .collect();
            Reply::ok(&format!(
                r#"{{"id":"1001","key":"ENG-42","fields":{{"summary":"Wire Jira Board","description":{{"type":"doc","version":1,"content":[{{"type":"paragraph","content":[{{"type":"text","text":"Sync board and comments."}}]}}]}},"status":{{"id":"{sid}","name":"{sname}","statusCategory":{{"key":"{scat}"}}}},"issuetype":{{"name":"Story"}},"priority":{{"name":"High"}},"project":{{"key":"ENG"}},"assignee":{{"accountId":"u-1","displayName":"Taylor Dev"}},"labels":["jira"],"updated":"2026-12-13T01:05:00.000+0000","comment":{{"comments":[{}]}}}}}}"#,
                comments_json.join(",")
            ))
        } else {
            Reply::status(404, "{}")
        }
    });

    let base = format!("http://{}", fake.host);
    let account = yforge_core::atlassian_account_upsert(
        dir.path(),
        "u-1",
        "Taylor Dev",
        Some("t@example.test"),
        None,
        AtlassianAuthKind::Hosted,
        "cid-b",
        Some(&format!("{base}/exchange")),
        0,
        "offline_access",
    )
    .unwrap();
    let conn = yforge_core::jira_connection_upsert_oauth(
        dir.path(),
        yforge_core::JiraKind::Cloud,
        JiraAuthMethod::OauthCloud,
        &account.id,
        Some("cloud-b"),
        "https://eng.atlassian.net",
        Some("t@example.test"),
        "Taylor Dev",
        &[yforge_core::JiraProject {
            key: "ENG".to_owned(),
            name: "Engineering".to_owned(),
        }],
        true,
    )
    .unwrap();

    let creds = Arc::new(MemoryHostCredentials::default());
    let valid_bundle = AtlassianTokenBundle {
        access_token: "ok-token".to_owned(),
        refresh_token: Some("ok-refresh".to_owned()),
        expires_at: Some(i64::MAX / 2),
        auth_kind: AtlassianAuthKind::Hosted,
        client_id: "cid-b".to_owned(),
        client_secret: None,
        exchange_url: Some(format!("{base}/exchange")),
        token_url: format!("{base}/oauth/token"),
        api_base: base,
        scopes: "offline_access".to_owned(),
    };
    creds
        .set(&account.id, &serde_json::to_string(&valid_bundle).unwrap())
        .unwrap();

    let service = PlatformService::new(Arc::new(MemoryStore::default()))
        .with_atlassian(AtlassianOAuthConfig::default(), creds);

    // 1. Initial sync (hits 429 once on /board and retries automatically)
    let snap = service
        .jira_board_sync(dir.path(), &conn.id, None, None, false)
        .await
        .unwrap();
    assert_eq!(snap.boards.len(), 1);
    assert_eq!(snap.selected_board.as_ref().unwrap().columns.len(), 3);
    assert_eq!(snap.selected_sprint_id, Some(77));
    assert_eq!(snap.issues.len(), 1);
    assert_eq!(snap.issues[0].description_text, "Sync board and comments.");
    assert!(snap.sync_state.as_ref().unwrap().cursor.is_some());

    // 2. Second sync must send a delta JQL `updated >=` query parameter
    let _snap2 = service
        .jira_board_sync(dir.path(), &conn.id, Some(10), Some(77), false)
        .await
        .unwrap();
    let delta_seen = fake.requests().iter().any(|r| {
        let p = decode_pct(&r.path);
        p.contains("/board/10/sprint/77/issue") && p.contains("updated >=")
    });
    assert!(delta_seen, "second sync should use delta JQL cursor");

    // 3. Go offline -> enqueue transition & comment optimistically in outbox
    offline.store(true, Ordering::SeqCst);
    let full_offline = service
        .jira_issue_transition(
            dir.path(),
            &conn.id,
            "ENG-42",
            "31",
            "3",
            "In Progress",
            JiraStatusCategory::InProgress,
        )
        .await
        .unwrap();
    assert_eq!(full_offline.issue.status, "In Progress");
    assert_eq!(full_offline.pending_outbox.len(), 1);
    assert_eq!(
        full_offline.pending_outbox[0].status,
        JiraOutboxStatus::Failed
    );

    let full_comment_offline = service
        .jira_comment_add(dir.path(), &conn.id, "ENG-42", "Offline comment queued")
        .await
        .unwrap();
    assert_eq!(full_comment_offline.comments.len(), 1);
    assert!(full_comment_offline.comments[0].pending_outbox_id.is_some());
    assert_eq!(full_comment_offline.pending_outbox.len(), 2);

    // 4. Come back online -> retry both queued items and verify server reconciliation
    offline.store(false, Ordering::SeqCst);
    for item in &full_comment_offline.pending_outbox {
        let _ = service
            .jira_outbox_retry(dir.path(), &conn.id, &item.id)
            .await
            .unwrap();
    }
    let remaining = service
        .jira_outbox_list(dir.path(), &conn.id, None)
        .unwrap();
    assert!(
        remaining.is_empty(),
        "outbox should drain cleanly when back online"
    );

    let synced_issue = service
        .jira_issue_get(dir.path(), &conn.id, "ENG-42", true)
        .await
        .unwrap();
    assert_eq!(synced_issue.issue.status, "In Progress");
    assert_eq!(synced_issue.comments.len(), 1);
    assert_eq!(synced_issue.comments[0].comment_id, "srv-1");
    assert!(synced_issue.comments[0].is_mine);
    assert!(synced_issue.comments[0].pending_outbox_id.is_none());

    // 5. Permanent 400 error moves outbox item to DeadLetter, and discard cleans it up
    let bad = service
        .jira_issue_transition(
            dir.path(),
            &conn.id,
            "ENG-42",
            "bad-tr",
            "9",
            "Broken",
            JiraStatusCategory::Done,
        )
        .await
        .unwrap();
    assert_eq!(bad.pending_outbox.len(), 1);
    assert_eq!(bad.pending_outbox[0].status, JiraOutboxStatus::DeadLetter);
    service
        .jira_outbox_discard(dir.path(), &bad.pending_outbox[0].id)
        .unwrap();
    assert!(service
        .jira_outbox_list(dir.path(), &conn.id, None)
        .unwrap()
        .is_empty());
}
