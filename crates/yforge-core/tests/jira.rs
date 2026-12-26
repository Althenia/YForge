mod common;

use std::collections::BTreeSet;

use common::Fixture;
use rusqlite::Connection;
use yforge_core::{
    add_recent, jira_branch_name, jira_connection_add, jira_connection_remove,
    jira_connection_update, jira_connections_list, jira_issue_keys, jira_issue_keys_in,
    launchpad_wips, start_storage, ErrorKind, JiraKind, JiraProject,
};

fn data() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    start_storage(dir.path()).unwrap();
    dir
}

fn project(key: &str, name: &str) -> JiraProject {
    JiraProject {
        key: key.to_owned(),
        name: name.to_owned(),
    }
}

fn known(keys: &[&str]) -> BTreeSet<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

#[test]
fn connections_round_trip_with_their_projects_in_creation_order_and_no_token_column() {
    let dir = data();
    let cloud = jira_connection_add(
        dir.path(),
        JiraKind::Cloud,
        "https://your-site.atlassian.net",
        Some("you@example.com"),
        "Sam Lee",
        &[project("ABC", "Accounts"), project("WEB", "Website")],
    )
    .unwrap();
    let server = jira_connection_add(
        dir.path(),
        JiraKind::DataCenter,
        "https://jira.corp-b.internal/jira",
        None,
        "you",
        &[project("OPS", "Operations")],
    )
    .unwrap();

    assert_ne!(cloud.id, server.id);
    assert_eq!(server.host, "jira.corp-b.internal");
    assert_eq!(server.email, None);
    assert!(cloud.created_at > 0);
    assert_eq!(
        jira_connections_list(dir.path()).unwrap(),
        [cloud.clone(), server]
    );
    let columns: Vec<String> = Connection::open(dir.path().join("yforge.db"))
        .unwrap()
        .prepare("SELECT name FROM pragma_table_info('jira_connections')")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(
        columns,
        [
            "seq",
            "id",
            "kind",
            "auth_method",
            "account_id",
            "cloud_id",
            "site",
            "email",
            "display_name",
            "projects",
            "enabled",
            "last_synced_at",
            "sync_error",
            "capabilities_json",
            "created_at"
        ]
    );
    assert!(!columns.iter().any(|col| col.contains("token")));
}

#[test]
fn a_cloud_connection_without_an_email_and_a_server_one_with_an_email_are_refused() {
    let dir = data();
    let cloud = jira_connection_add(
        dir.path(),
        JiraKind::Cloud,
        "https://your-site.atlassian.net",
        None,
        "Sam Lee",
        &[],
    );
    let server = jira_connection_add(
        dir.path(),
        JiraKind::DataCenter,
        "https://jira.corp-b.internal",
        Some("you@example.com"),
        "v",
        &[],
    );

    assert_eq!(cloud.unwrap_err().kind(), ErrorKind::StorageFailed);
    assert_eq!(server.unwrap_err().kind(), ErrorKind::StorageFailed);
    assert!(jira_connections_list(dir.path()).unwrap().is_empty());
}

#[test]
fn update_replaces_the_display_name_and_projects_and_remove_deletes_the_row() {
    let dir = data();
    let added = jira_connection_add(
        dir.path(),
        JiraKind::DataCenter,
        "https://jira.corp-b.internal",
        None,
        "old",
        &[project("OPS", "Operations")],
    )
    .unwrap();

    jira_connection_update(dir.path(), &added.id, "new", &[project("PAY", "Payments")]).unwrap();

    let listed = jira_connections_list(dir.path()).unwrap();
    assert_eq!(listed[0].display_name, "new");
    assert_eq!(listed[0].projects, [project("PAY", "Payments")]);
    jira_connection_remove(dir.path(), &added.id).unwrap();
    assert!(jira_connections_list(dir.path()).unwrap().is_empty());
    for outcome in [
        jira_connection_remove(dir.path(), &added.id),
        jira_connection_update(dir.path(), &added.id, "x", &[]),
    ] {
        assert_eq!(outcome.unwrap_err().kind(), ErrorKind::InvalidRequest);
    }
}

#[test]
fn branch_names_are_the_key_then_lower_case_ascii_words_within_fifty_characters() {
    for (key, summary, expected) in [
        (
            "ABC-155",
            "Show the account switcher",
            "ABC-155-show-the-account-switcher",
        ),
        (
            "ABC-1",
            "  Fix: login   (retry)!! ",
            "ABC-1-fix-login-retry",
        ),
        ("ABC-1", "Café über Straße", "ABC-1-caf-ber-stra-e"),
        ("ABC-1", "日本語", "ABC-1"),
        ("ABC-1", "", "ABC-1"),
        (
            "ABC-155",
            "Show the account switcher on the login screen",
            "ABC-155-show-the-account-switcher-on-the-login",
        ),
        (
            "ABC-1",
            &"x".repeat(80),
            &format!("ABC-1-{}", "x".repeat(44)),
        ),
        (
            "ABC-1",
            "abcdefghijklmnopqrstuvwxyz abcdefghijklmnopqrstuvwxyz",
            "ABC-1-abcdefghijklmnopqrstuvwxyz",
        ),
    ] {
        let name = jira_branch_name(key, summary);
        assert_eq!(name, expected, "{summary:?}");
        assert!(name.len() <= 50, "{name}");
    }
}

#[test]
fn issue_keys_match_case_insensitively_with_underscore_separators_and_uppercase_normalization() {
    let projects = known(&["ABC", "OPS", "A1", "PROJ"]);
    for (text, expected) in [
        ("fix/ABC-142-retry-login", vec!["ABC-142"]),
        ("ABC-142: Retry login (see OPS-9)", vec!["ABC-142", "OPS-9"]),
        ("ABC-142 and again ABC-142", vec!["ABC-142"]),
        ("abc-142 Abc-142", vec!["ABC-142"]),
        ("feature_ops-3_done", vec!["OPS-3"]),
        ("_abc-1_", vec!["ABC-1"]),
        ("ABC-1_extra", vec!["ABC-1"]),
        ("PROJ-10", vec!["PROJ-10"]),
        ("feat/proj-10_fix", vec!["PROJ-10"]),
        ("UTF-8 handling", vec![]),
        ("XABC-142", vec![]),
        ("ABC-142abc", vec![]),
        ("ABC-", vec![]),
        ("ABC-x", vec![]),
        ("A-1", vec![]),
        ("123-45", vec![]),
        ("A1-7 then feature_OPS-3_done", vec!["A1-7", "OPS-3"]),
        ("(ABC-1)[OPS-2],ABC-3.", vec!["ABC-1", "OPS-2", "ABC-3"]),
        ("", vec![]),
    ] {
        assert_eq!(jira_issue_keys(text, &projects), expected, "{text:?}");
    }
    let lowercase_projects = known(&["proj"]);
    assert_eq!(
        jira_issue_keys("fix_proj-1_done PROJ-10", &lowercase_projects),
        vec!["PROJ-1", "PROJ-10"]
    );
}

#[test]
fn issue_keys_in_texts_use_the_projects_of_every_connection() {
    let dir = data();
    assert_eq!(
        jira_issue_keys_in(dir.path(), &["ABC-1".to_owned()]).unwrap(),
        [Vec::<String>::new()]
    );
    jira_connection_add(
        dir.path(),
        JiraKind::Cloud,
        "https://your-site.atlassian.net",
        Some("you@example.com"),
        "Sam Lee",
        &[project("ABC", "Accounts")],
    )
    .unwrap();
    jira_connection_add(
        dir.path(),
        JiraKind::DataCenter,
        "https://jira.corp-b.internal",
        None,
        "v",
        &[project("OPS", "Operations")],
    )
    .unwrap();

    let found = jira_issue_keys_in(
        dir.path(),
        &[
            "abc-1_ops-2 PAY-3".to_owned(),
            "nothing".to_owned(),
            "feat_ops-2_fix".to_owned(),
        ],
    )
    .unwrap();

    assert_eq!(found, [vec!["ABC-1", "OPS-2"], vec![], vec!["OPS-2"]]);
}

#[test]
fn branches_for_issue_match_underscore_separators_normalize_case_and_reject_partial_numbers() {
    use yforge_core::jira_branches_for_issue;

    let repo = Fixture::init();
    repo.commit("a.txt", "a", "first");
    let remote = repo.add_bare_remote("origin");
    repo.git(&["push", "-q", "-u", "origin", "main"]);
    repo.git(&["branch", "feat/proj-10_other"]);
    repo.git(&["push", "-q", "origin", "feat/proj-10_other"]);
    repo.git(&["branch", "feat/proj-1_remote"]);
    repo.git(&["push", "-q", "origin", "feat/proj-1_remote"]);
    repo.git(&["branch", "-D", "feat/proj-1_remote"]);
    repo.git(&["checkout", "-q", "-b", "bugfix_proj-1_retry"]);
    repo.git(&["push", "-q", "-u", "origin", "bugfix_proj-1_retry"]);
    repo.git(&[
        "symbolic-ref",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/main",
    ]);
    let _ = remote;

    let found = jira_branches_for_issue(&repo.path, "proj-1").unwrap();
    type BranchRow<'a> = (&'a str, bool, bool, Option<&'a str>, Option<&'a str>);
    let names: Vec<BranchRow<'_>> = found
        .iter()
        .map(|branch| {
            (
                branch.name.as_str(),
                branch.is_remote,
                branch.is_head,
                branch.remote_name.as_deref(),
                branch.upstream.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        names,
        vec![
            (
                "bugfix_proj-1_retry",
                false,
                true,
                None,
                Some("origin/bugfix_proj-1_retry"),
            ),
            (
                "origin/bugfix_proj-1_retry",
                true,
                false,
                Some("origin"),
                None,
            ),
            (
                "origin/feat/proj-1_remote",
                true,
                false,
                Some("origin"),
                None,
            ),
        ]
    );
    assert!(found
        .iter()
        .all(|branch| !branch.name.contains("proj-10") && !branch.tip_oid.is_empty()));
}

#[test]
fn a_recent_repository_whose_status_cannot_be_read_is_listed_with_the_reason() {
    let dir = data();
    let unreadable = Fixture::init();
    unreadable.commit("a.txt", "a", "first");
    unreadable.write(".git/index", "garbage");
    add_recent(dir.path(), &unreadable.path.display().to_string()).unwrap();

    let wips = launchpad_wips(dir.path()).unwrap();

    assert_eq!(wips.len(), 1);
    assert_eq!((wips[0].changes, wips[0].unpushed), (0, 0));
    assert!(
        wips[0]
            .unreadable
            .as_deref()
            .is_some_and(|reason| reason.contains("index file smaller than expected")),
        "{wips:?}"
    );
}

#[test]
fn wips_list_recent_repositories_with_uncommitted_or_unpushed_work_only() {
    let dir = data();
    let clean = Fixture::init();
    clean.commit("a.txt", "a", "first");
    let dirty = Fixture::init();
    dirty.commit("a.txt", "a", "first");
    dirty.write("a.txt", "changed");
    dirty.write("new.txt", "new");
    let origin = Fixture::init();
    origin.commit("a.txt", "a", "first");
    let remote = origin.add_bare_remote("origin");
    origin.git(&["push", "-q", "origin", "main"]);
    let ahead_path = origin.clone_of(&remote, "ahead");
    origin.commit_in(&ahead_path, "b.txt", "b", "unpushed");
    let behind_path = origin.clone_of(&remote, "synced");
    for path in [
        clean.path.display().to_string(),
        dirty.path.display().to_string(),
        ahead_path.display().to_string(),
        behind_path.display().to_string(),
        "/no/such/repository".to_owned(),
    ] {
        add_recent(dir.path(), &path).unwrap();
    }

    let wips = launchpad_wips(dir.path()).unwrap();

    let summary: Vec<(String, u32, u32)> = wips
        .iter()
        .map(|wip| (wip.name.clone(), wip.changes, wip.unpushed))
        .collect();
    let mut sorted = summary.clone();
    sorted.sort();
    assert_eq!(
        sorted,
        [
            ("ahead".to_owned(), 0, 1),
            (
                dirty
                    .path
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .into_owned(),
                2,
                0
            ),
        ]
    );
    assert!(wips.iter().all(|wip| wip.branch.is_some()));
}

#[test]
fn oauth_accounts_sites_bindings_cache_and_outbox_round_trip_and_cascade_on_account_remove() {
    use yforge_core::{
        atlassian_account_remove, atlassian_account_upsert, atlassian_accounts_list,
        jira_boards_list, jira_boards_replace, jira_branch_name_with_template, jira_comments_list,
        jira_connection_upsert_oauth, jira_issue_get, jira_issues_upsert, jira_outbox_delete,
        jira_outbox_enqueue_add_comment, jira_outbox_enqueue_transition, jira_outbox_list,
        jira_sprints_list, jira_sprints_replace, repo_jira_binding_get, repo_jira_binding_set,
        AtlassianAuthKind, JiraAuthMethod, JiraBoard, JiraBoardColumn, JiraIssueDetail,
        JiraOutboxOp, JiraOutboxStatus, JiraSprint, JiraStatusCategory,
    };

    let dir = data();
    let account = atlassian_account_upsert(
        dir.path(),
        "acct-42",
        "Alex Rivera",
        Some("alex@synthetic.example"),
        None,
        AtlassianAuthKind::Hosted,
        "client-abc",
        Some("https://exchange.synthetic.example/token"),
        0,
        "offline_access read:jira-work write:jira-work",
    )
    .unwrap();
    assert_eq!(
        atlassian_accounts_list(dir.path()).unwrap(),
        std::slice::from_ref(&account)
    );

    let conn = jira_connection_upsert_oauth(
        dir.path(),
        JiraKind::Cloud,
        JiraAuthMethod::OauthCloud,
        &account.id,
        Some("cloud-uuid-1"),
        "https://acme.atlassian.net",
        None,
        "Alex Rivera",
        &[project("ENG", "Engineering")],
        true,
    )
    .unwrap();
    assert_eq!(conn.auth_method, JiraAuthMethod::OauthCloud);
    assert_eq!(conn.cloud_id.as_deref(), Some("cloud-uuid-1"));
    assert_eq!(conn.email, None);

    let board = JiraBoard {
        connection_id: conn.id.clone(),
        board_id: 101,
        name: "ENG Sprint Board".to_owned(),
        board_type: "scrum".to_owned(),
        project_key: Some("ENG".to_owned()),
        columns: vec![
            JiraBoardColumn {
                name: "To Do".to_owned(),
                status_ids: vec!["10000".to_owned()],
            },
            JiraBoardColumn {
                name: "In Progress".to_owned(),
                status_ids: vec!["10001".to_owned()],
            },
        ],
        synced_at: 10,
    };
    jira_boards_replace(dir.path(), &conn.id, std::slice::from_ref(&board)).unwrap();
    assert_eq!(jira_boards_list(dir.path(), &conn.id).unwrap(), [board]);

    let sprint = JiraSprint {
        connection_id: conn.id.clone(),
        sprint_id: 7,
        board_id: 101,
        name: "Sprint 7".to_owned(),
        state: "active".to_owned(),
        start_date: None,
        end_date: None,
        synced_at: 10,
    };
    jira_sprints_replace(dir.path(), &conn.id, 101, std::slice::from_ref(&sprint)).unwrap();
    assert_eq!(
        jira_sprints_list(dir.path(), &conn.id, 101).unwrap(),
        [sprint]
    );

    let detail = JiraIssueDetail {
        connection_id: conn.id.clone(),
        key: "ENG-12".to_owned(),
        issue_id: "10012".to_owned(),
        summary: "Wire OAuth PKCE callback".to_owned(),
        description_adf: Some(r#"{"type":"doc","version":1,"content":[]}"#.to_owned()),
        description_text: "Details".to_owned(),
        status_id: "10000".to_owned(),
        status: "To Do".to_owned(),
        status_category: JiraStatusCategory::ToDo,
        issue_type: "Story".to_owned(),
        priority: Some("High".to_owned()),
        project: "ENG".to_owned(),
        assignee_id: Some("acct-42".to_owned()),
        assignee: Some("Alex Rivera".to_owned()),
        reporter_name: None,
        reporter_avatar: None,
        created_at: None,
        updated_at_remote: None,
        sprint_id: Some(7),
        board_id: Some(101),
        labels: vec!["oauth".to_owned()],
        parent_key: None,
        parent_summary: None,
        updated_at: "2026-12-13T00:00:00.000+0000".to_owned(),
        web_url: "https://acme.atlassian.net/browse/ENG-12".to_owned(),
        synced_at: 10,
        attachments: Vec::new(),
        remote_links: Vec::new(),
        capabilities: yforge_core::JiraCapabilities::default(),
    };
    jira_issues_upsert(dir.path(), &[detail]).unwrap();

    let binding = repo_jira_binding_set(
        dir.path(),
        "/tmp/repo-a",
        &conn.id,
        &["ENG".to_owned()],
        Some(101),
        "{type}/{key}-{slug}",
        Some("In Progress"),
    )
    .unwrap();
    assert_eq!(
        repo_jira_binding_get(dir.path(), "/tmp/repo-a").unwrap(),
        Some(binding)
    );
    assert_eq!(
        jira_branch_name_with_template(
            "{type}/{key}-{slug}",
            "ENG-12",
            "Bug",
            "Fix token rotation race"
        ),
        "fix/ENG-12-fix-token-rotation-race"
    );

    // Transactional optimistic transition + outbox
    let tr = jira_outbox_enqueue_transition(
        dir.path(),
        &conn.id,
        "ENG-12",
        "21",
        "10001",
        "In Progress",
        JiraStatusCategory::InProgress,
    )
    .unwrap();
    assert_eq!(tr.op, JiraOutboxOp::Transition);
    assert_eq!(tr.status, JiraOutboxStatus::Pending);
    let updated = jira_issue_get(dir.path(), &conn.id, "ENG-12")
        .unwrap()
        .unwrap();
    assert_eq!(updated.status, "In Progress");
    assert_eq!(updated.status_category, JiraStatusCategory::InProgress);

    // Transactional optimistic comment + outbox
    let (cm_outbox, cm) = jira_outbox_enqueue_add_comment(
        dir.path(),
        &conn.id,
        "ENG-12",
        "Alex Rivera",
        "Started work on branch.",
        "2026-12-13T00:05:00Z",
    )
    .unwrap();
    assert_eq!(cm.pending_outbox_id.as_deref(), Some(cm_outbox.id.as_str()));
    assert_eq!(
        jira_comments_list(dir.path(), &conn.id, "ENG-12")
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        jira_outbox_list(dir.path(), &conn.id, Some("ENG-12"))
            .unwrap()
            .len(),
        2
    );

    // Deleting outbox cleans up local pending comment
    jira_outbox_delete(dir.path(), &cm_outbox.id).unwrap();
    assert!(jira_comments_list(dir.path(), &conn.id, "ENG-12")
        .unwrap()
        .is_empty());

    // Removing Atlassian account cascades to connections, bindings, boards, issues, outbox
    atlassian_account_remove(dir.path(), &account.id).unwrap();
    assert!(jira_connections_list(dir.path()).unwrap().is_empty());
    assert!(repo_jira_binding_get(dir.path(), "/tmp/repo-a")
        .unwrap()
        .is_none());
    assert!(jira_boards_list(dir.path(), &conn.id).unwrap().is_empty());
}

#[test]
fn mcp_oauth_drafts_attachments_remote_links_search_and_idempotent_outbox_round_trip() {
    use yforge_core::{
        atlassian_account_upsert, atlassian_accounts_list, jira_attachments_list,
        jira_attachments_replace, jira_connection_upsert_oauth, jira_draft_delete, jira_draft_get,
        jira_draft_save, jira_issue_get, jira_issues_search_cached, jira_issues_upsert,
        jira_outbox_enqueue_add_comment_idempotent, jira_outbox_enqueue_assign_idempotent,
        jira_outbox_enqueue_edit_comment_idempotent, jira_outbox_enqueue_edit_issue,
        jira_outbox_enqueue_transition_idempotent, jira_outbox_find_by_client_op, jira_outbox_list,
        jira_remote_links_list, jira_remote_links_replace, AtlassianAuthKind, JiraAttachment,
        JiraAuthMethod, JiraCapabilities, JiraIssueDetail, JiraIssueDraft, JiraIssueUpdateInput,
        JiraOutboxOp, JiraRemoteLink, JiraStatusCategory,
    };

    let dir = data();
    let account = atlassian_account_upsert(
        dir.path(),
        "mcp-1",
        "Sam Lee",
        Some("sam@synthetic.example"),
        None,
        AtlassianAuthKind::McpOauth,
        "dcr-client-1",
        None,
        0,
        "read:me read:jira:agent-interface write:jira:agent-interface",
    )
    .unwrap();
    assert_eq!(account.auth_kind, AtlassianAuthKind::McpOauth);
    assert_eq!(
        atlassian_accounts_list(dir.path()).unwrap()[0].auth_kind,
        AtlassianAuthKind::McpOauth
    );

    let conn = jira_connection_upsert_oauth(
        dir.path(),
        JiraKind::Cloud,
        JiraAuthMethod::McpOauth,
        &account.id,
        Some("cloud-mcp-1"),
        "https://mcp-site.atlassian.net",
        Some("sam@synthetic.example"),
        "MCP Site",
        &[project("PROJ", "Project")],
        true,
    )
    .unwrap();
    assert_eq!(conn.auth_method, JiraAuthMethod::McpOauth);
    assert!(!conn.capabilities.can_download_attachments);
    assert!(conn.capabilities.can_edit_issue);

    let rest_conn = jira_connection_upsert_oauth(
        dir.path(),
        JiraKind::Cloud,
        JiraAuthMethod::Oauth,
        &account.id,
        Some("cloud-rest-1"),
        "https://rest-site.atlassian.net",
        None,
        "REST Site",
        &[project("PROJ", "Project")],
        true,
    )
    .unwrap();
    assert_eq!(rest_conn.auth_method, JiraAuthMethod::Oauth);
    assert!(rest_conn.capabilities.can_download_attachments);

    let issue = JiraIssueDetail {
        connection_id: conn.id.clone(),
        key: "PROJ-42".to_owned(),
        issue_id: "10042".to_owned(),
        summary: "Preserve offline drafts".to_owned(),
        description_adf: None,
        description_text: "Handle network errors gracefully".to_owned(),
        status_id: "10000".to_owned(),
        status: "To Do".to_owned(),
        status_category: JiraStatusCategory::ToDo,
        issue_type: "Task".to_owned(),
        priority: Some("Medium".to_owned()),
        project: "PROJ".to_owned(),
        assignee_id: None,
        assignee: None,
        reporter_name: Some("Taylor Chen".to_owned()),
        reporter_avatar: Some("https://example.com/avatar.png".to_owned()),
        created_at: Some("2026-12-01T09:00:00Z".to_owned()),
        updated_at_remote: Some("2026-12-02T10:00:00Z".to_owned()),
        sprint_id: None,
        board_id: None,
        labels: vec!["offline".to_owned()],
        parent_key: Some("PROJ-1".to_owned()),
        parent_summary: Some("Reliability".to_owned()),
        updated_at: "2026-12-02T10:00:00Z".to_owned(),
        web_url: "https://mcp-site.atlassian.net/browse/PROJ-42".to_owned(),
        synced_at: 20,
        attachments: Vec::new(),
        remote_links: Vec::new(),
        capabilities: JiraCapabilities::default(),
    };
    jira_issues_upsert(dir.path(), &[issue]).unwrap();

    let attachment = JiraAttachment {
        id: "att-1".to_owned(),
        filename: "trace.json".to_owned(),
        mime_type: Some("application/json".to_owned()),
        size_bytes: 512,
        author_name: Some("Taylor Chen".to_owned()),
        created_at: Some("2026-12-02T09:00:00Z".to_owned()),
        content_url: "https://mcp-site.atlassian.net/secure/attachment/1/trace.json".to_owned(),
        thumbnail_url: None,
        downloadable: false,
    };
    jira_attachments_replace(
        dir.path(),
        &conn.id,
        "PROJ-42",
        std::slice::from_ref(&attachment),
    )
    .unwrap();
    assert_eq!(
        jira_attachments_list(dir.path(), &conn.id, "PROJ-42").unwrap(),
        std::slice::from_ref(&attachment)
    );

    let link = JiraRemoteLink {
        id: "rl-1".to_owned(),
        title: "Design Doc".to_owned(),
        url: "https://docs.example.com/jira".to_owned(),
        relationship: Some("relates to".to_owned()),
        icon_url: None,
        summary: Some("Spec".to_owned()),
    };
    jira_remote_links_replace(dir.path(), &conn.id, "PROJ-42", std::slice::from_ref(&link))
        .unwrap();
    assert_eq!(
        jira_remote_links_list(dir.path(), &conn.id, "PROJ-42").unwrap(),
        std::slice::from_ref(&link)
    );

    let hydrated = jira_issue_get(dir.path(), &conn.id, "PROJ-42")
        .unwrap()
        .unwrap();
    assert_eq!(hydrated.reporter_name.as_deref(), Some("Taylor Chen"));
    assert_eq!(hydrated.parent_summary.as_deref(), Some("Reliability"));
    assert_eq!(hydrated.attachments, [attachment]);
    assert_eq!(hydrated.remote_links, [link]);
    assert!(!hydrated.capabilities.can_download_attachments);

    let hits =
        jira_issues_search_cached(dir.path(), &conn.id, "gracefully", Some("proj"), 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].key, "PROJ-42");

    let draft = JiraIssueDraft {
        connection_id: conn.id.clone(),
        issue_key: "PROJ-42".to_owned(),
        kind: "comment".to_owned(),
        body_text: "Unsent comment".to_owned(),
        payload_json: None,
        updated_at: 1_700_000_000,
    };
    assert!(jira_draft_get(dir.path(), &conn.id, "PROJ-42", "comment")
        .unwrap()
        .is_none());
    jira_draft_save(dir.path(), &draft).unwrap();
    assert_eq!(
        jira_draft_get(dir.path(), &conn.id, "PROJ-42", "comment").unwrap(),
        Some(draft)
    );
    jira_draft_delete(dir.path(), &conn.id, "PROJ-42", "comment").unwrap();
    assert!(jira_draft_get(dir.path(), &conn.id, "PROJ-42", "comment")
        .unwrap()
        .is_none());

    let t1 = jira_outbox_enqueue_transition_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "21",
        "10001",
        "In Progress",
        JiraStatusCategory::InProgress,
        Some("op-tr-1"),
    )
    .unwrap();
    let t2 = jira_outbox_enqueue_transition_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "21",
        "10001",
        "In Progress",
        JiraStatusCategory::InProgress,
        Some("op-tr-1"),
    )
    .unwrap();
    assert_eq!(t1.id, t2.id);
    assert_eq!(
        jira_outbox_find_by_client_op(dir.path(), &conn.id, "op-tr-1")
            .unwrap()
            .unwrap()
            .id,
        t1.id
    );

    let (c1, _) = jira_outbox_enqueue_add_comment_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "Sam Lee",
        "First note",
        "2026-12-02T11:00:00Z",
        Some("op-cm-1"),
    )
    .unwrap();
    let (c2, _) = jira_outbox_enqueue_add_comment_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "Sam Lee",
        "First note",
        "2026-12-02T11:00:00Z",
        Some("op-cm-1"),
    )
    .unwrap();
    assert_eq!(c1.id, c2.id);

    let ec1 = jira_outbox_enqueue_edit_comment_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "local:x",
        "Updated",
        Some("op-ec-1"),
    )
    .unwrap();
    let ec2 = jira_outbox_enqueue_edit_comment_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        "local:x",
        "Updated",
        Some("op-ec-1"),
    )
    .unwrap();
    assert_eq!(ec1.id, ec2.id);

    let a1 = jira_outbox_enqueue_assign_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        Some("mcp-1"),
        Some("Sam Lee"),
        Some("op-as-1"),
    )
    .unwrap();
    let a2 = jira_outbox_enqueue_assign_idempotent(
        dir.path(),
        &conn.id,
        "PROJ-42",
        Some("mcp-1"),
        Some("Sam Lee"),
        Some("op-as-1"),
    )
    .unwrap();
    assert_eq!(a1.id, a2.id);

    let update = JiraIssueUpdateInput {
        summary: Some("Renamed offline issue".to_owned()),
        description_text: None,
        priority_name: Some("High".to_owned()),
        labels: Some(vec!["offline".to_owned(), "priority".to_owned()]),
        client_op_id: Some("op-edit-1".to_owned()),
    };
    let e1 = jira_outbox_enqueue_edit_issue(dir.path(), &conn.id, "PROJ-42", &update).unwrap();
    let e2 = jira_outbox_enqueue_edit_issue(dir.path(), &conn.id, "PROJ-42", &update).unwrap();
    assert_eq!(e1.id, e2.id);
    assert_eq!(e1.op, JiraOutboxOp::EditIssue);
    assert_eq!(
        jira_outbox_list(dir.path(), &conn.id, Some("PROJ-42"))
            .unwrap()
            .len(),
        5
    );
    let updated = jira_issue_get(dir.path(), &conn.id, "PROJ-42")
        .unwrap()
        .unwrap();
    assert_eq!(updated.summary, "Renamed offline issue");
    assert_eq!(updated.priority.as_deref(), Some("High"));
    assert_eq!(updated.labels, ["offline", "priority"]);
}

#[test]
fn parse_adf_blocks_handles_media_table_rule_and_malformed_fallback() {
    use yforge_core::{parse_adf_blocks, AdfBlock, AdfInline};

    let adf = r#"{
        "type": "doc",
        "version": 1,
        "content": [
            {
                "type": "mediaSingle",
                "content": [
                    {
                        "type": "media",
                        "attrs": {
                            "id": "m-1",
                            "url": "https://example.com/diagram.png",
                            "alt": "Flow",
                            "filename": "diagram.png"
                        }
                    }
                ]
            },
            {
                "type": "table",
                "content": [
                    {
                        "type": "tableRow",
                        "content": [
                            { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Step" }] }] },
                            { "type": "tableHeader", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Result" }] }] }
                        ]
                    },
                    {
                        "type": "tableRow",
                        "content": [
                            { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Sign in" }] }] },
                            { "type": "tableCell", "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Connected" }] }] }
                        ]
                    }
                ]
            },
            { "type": "rule" }
        ]
    }"#;

    let blocks = parse_adf_blocks(Some(adf), None);
    assert_eq!(
        blocks,
        vec![
            AdfBlock::Media {
                id: Some("m-1".to_owned()),
                url: Some("https://example.com/diagram.png".to_owned()),
                alt: Some("Flow".to_owned()),
                filename: Some("diagram.png".to_owned()),
            },
            AdfBlock::Table {
                headers: vec!["Step".to_owned(), "Result".to_owned()],
                rows: vec![vec!["Sign in".to_owned(), "Connected".to_owned()]],
            },
            AdfBlock::Rule,
        ]
    );

    let fallback = parse_adf_blocks(Some("{not-json"), Some("Line 1\nLine 2"));
    assert_eq!(
        fallback,
        vec![AdfBlock::Paragraph {
            inlines: vec![
                AdfInline::Text {
                    text: "Line 1".to_owned(),
                    strong: false,
                    em: false,
                    code: false,
                    strike: false,
                    href: None,
                },
                AdfInline::HardBreak,
                AdfInline::Text {
                    text: "Line 2".to_owned(),
                    strong: false,
                    em: false,
                    code: false,
                    strike: false,
                    href: None,
                },
            ],
        }]
    );
}
