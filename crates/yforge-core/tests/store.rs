mod common;

use common::Fixture;
use rusqlite::Connection;
use yforge_core::{
    add_recent, list_ssh_keys, load_recents, load_repo_settings, load_session, load_settings,
    recent_status, remove_recent, save_repo_settings, save_session, save_settings, ssh_plan,
    start_storage, AppSettings, Density, ErrorKind, PullMode, RepoSettings, TabGroup,
    TabGroupColor, TabSession, TerminalApp, Theme,
};

fn database(dir: &std::path::Path) -> Connection {
    Connection::open(dir.join("yforge.db")).unwrap()
}

#[test]
fn settings_default_then_persist_across_reloads() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_settings(dir.path()).unwrap(), AppSettings::default());

    let changed = AppSettings {
        theme: Theme::Light,
        density: Density::Compact,
        default_branch: " trunk ".to_owned(),
        pull_mode: PullMode::Rebase,
        auto_fetch_minutes: 30,
        editor_command: "code".to_owned(),
        language_servers: Default::default(),
        terminal_command: "open -a iTerm".to_owned(),
        terminal_app: TerminalApp::External,
        terminal_shell: "/opt/homebrew/bin/fish --login".to_owned(),
        telemetry_opt_in: true,
        gravatar_avatars: false,
        ssh_key_path: None,
    };
    save_settings(dir.path(), &changed).unwrap();

    let reloaded = load_settings(dir.path()).unwrap();
    assert_eq!(
        reloaded,
        AppSettings {
            default_branch: "trunk".to_owned(),
            ..changed
        }
    );
}

#[test]
fn named_theme_persists_without_changing_existing_dark_light_or_system_choices() {
    let dir = tempfile::tempdir().unwrap();
    let selected = AppSettings {
        theme: serde_json::from_str("\"gruvbox\"").unwrap(),
        ..AppSettings::default()
    };
    save_settings(dir.path(), &selected).unwrap();

    assert_eq!(load_settings(dir.path()).unwrap().theme, selected.theme);
    for value in ["dark", "light", "system"] {
        assert!(serde_json::from_str::<Theme>(&format!("\"{value}\"")).is_ok());
    }
}

#[test]
fn configured_installed_language_servers_persist_per_file_extension() {
    let dir = tempfile::tempdir().unwrap();
    let mut settings = AppSettings::default();
    settings
        .language_servers
        .insert("rs".to_owned(), "rust-analyzer".to_owned());
    settings
        .language_servers
        .insert("go".to_owned(), "gopls".to_owned());
    save_settings(dir.path(), &settings).unwrap();

    assert_eq!(
        load_settings(dir.path()).unwrap().language_servers,
        settings.language_servers
    );
}

#[test]
fn invalid_language_server_extensions_and_blank_commands_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    for (extension, command) in [
        ("../rs", "rust-analyzer"),
        ("rs", "   "),
        ("", "rust-analyzer"),
    ] {
        let mut settings = AppSettings::default();
        settings
            .language_servers
            .insert(extension.to_owned(), command.to_owned());
        assert_eq!(
            save_settings(dir.path(), &settings).unwrap_err().kind(),
            ErrorKind::InvalidRequest
        );
    }
}

#[test]
fn invalid_settings_are_refused_and_leave_the_stored_settings_alone() {
    let dir = tempfile::tempdir().unwrap();
    save_settings(dir.path(), &AppSettings::default()).unwrap();

    let branch = save_settings(
        dir.path(),
        &AppSettings {
            default_branch: "bad name".to_owned(),
            ..AppSettings::default()
        },
    )
    .unwrap_err();
    let interval = save_settings(
        dir.path(),
        &AppSettings {
            auto_fetch_minutes: 7,
            ..AppSettings::default()
        },
    )
    .unwrap_err();

    assert_eq!(branch.kind(), ErrorKind::InvalidRequest);
    assert_eq!(interval.kind(), ErrorKind::InvalidRequest);
    assert_eq!(load_settings(dir.path()).unwrap(), AppSettings::default());
}

#[test]
fn recents_are_newest_first_deduplicated_and_removable() {
    let dir = tempfile::tempdir().unwrap();

    add_recent(dir.path(), "/a").unwrap();
    add_recent(dir.path(), "/b").unwrap();
    let again = add_recent(dir.path(), "/a").unwrap();
    let paths = |recents: &[yforge_core::RecentRepo]| {
        recents
            .iter()
            .map(|recent| recent.path.clone())
            .collect::<Vec<_>>()
    };

    assert_eq!(paths(&again), ["/a", "/b"]);
    assert!(again[0].opened_at > 0);
    let removed = remove_recent(dir.path(), "/a").unwrap();
    assert_eq!(paths(&removed), ["/b"]);
    assert_eq!(paths(&load_recents(dir.path()).unwrap()), ["/b"]);
}

#[test]
fn the_tab_session_and_repository_overrides_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(load_session(dir.path()).unwrap(), TabSession::default());

    let session = TabSession {
        tabs: vec!["/a".into(), "/b".into()],
        active: 1,
        groups: Vec::new(),
    };
    save_session(dir.path(), &session).unwrap();
    save_repo_settings(
        dir.path(),
        "/a",
        &RepoSettings {
            pull_mode: Some(PullMode::Rebase),
            ssh_key_path: None,
            submodule_update_on_fetch: None,
        },
    )
    .unwrap();

    assert_eq!(load_session(dir.path()).unwrap(), session);
    assert_eq!(
        load_repo_settings(dir.path(), "/a").unwrap().pull_mode,
        Some(PullMode::Rebase)
    );
    assert_eq!(
        load_repo_settings(dir.path(), "/b").unwrap(),
        RepoSettings::default()
    );
    save_repo_settings(dir.path(), "/a", &RepoSettings::default()).unwrap();
    assert_eq!(
        load_repo_settings(dir.path(), "/a").unwrap(),
        RepoSettings::default()
    );
}

#[test]
fn recent_status_summarises_a_repository_and_flags_a_missing_path() {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");
    repo.write("a.txt", "two\n");
    repo.write("new.txt", "n\n");

    let status = recent_status(&repo.path);
    let missing = recent_status(&repo.sibling("gone"));

    assert!(status.exists);
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(
        status
            .counts
            .map(|counts| (counts.modified, counts.untracked)),
        Some((1, 1))
    );
    assert_eq!(status.worktrees, 1);
    assert!(!missing.exists);
    assert_eq!(missing.branch, None);
    assert_eq!(status.unreadable, None);
    assert_eq!(missing.unreadable, None);
}

#[test]
fn recent_status_of_a_repository_whose_status_cannot_be_read_carries_the_reason() {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");
    repo.write(".git/index", "garbage");

    let status = recent_status(&repo.path);

    assert!(status.exists);
    assert!(
        status
            .unreadable
            .as_deref()
            .is_some_and(|reason| reason.contains("index file smaller than expected")),
        "{status:?}"
    );
    assert_eq!((status.branch, status.counts), (None, None));
}

fn write_legacy_files(dir: &std::path::Path) {
    std::fs::write(
        dir.join("settings.json"),
        r#"{"theme":"dark","density":"compact","default_branch":"trunk","pull_mode":"rebase","auto_fetch_minutes":10,"editor_command":"code","terminal_command":"tmux"}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("repositories.json"),
        r#"{"/a":{"pull_mode":"rebase"}}"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("recents.json"),
        r#"[{"path":"/b","opened_at":200},{"path":"/a","opened_at":100}]"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("session.json"),
        r#"{"tabs":["/a","/b"],"active":1}"#,
    )
    .unwrap();
}

const LEGACY_FILES: [&str; 4] = [
    "settings.json",
    "repositories.json",
    "recents.json",
    "session.json",
];

#[test]
fn legacy_json_files_are_imported_once_and_deleted_after_the_commit() {
    let dir = tempfile::tempdir().unwrap();
    write_legacy_files(dir.path());

    let settings = load_settings(dir.path()).unwrap();

    assert_eq!(settings.theme, Theme::Dark);
    assert_eq!(settings.default_branch, "trunk");
    assert_eq!(settings.editor_command, "code");
    assert!(settings.language_servers.is_empty());
    assert!(!settings.telemetry_opt_in);
    assert!(settings.gravatar_avatars);
    let recents = load_recents(dir.path()).unwrap();
    assert_eq!(
        recents
            .iter()
            .map(|recent| (recent.path.as_str(), recent.opened_at))
            .collect::<Vec<_>>(),
        [("/b", 200), ("/a", 100)]
    );
    assert_eq!(
        load_session(dir.path()).unwrap(),
        TabSession {
            tabs: vec!["/a".into(), "/b".into()],
            active: 1,
            groups: Vec::new(),
        }
    );
    assert_eq!(
        load_repo_settings(dir.path(), "/a").unwrap().pull_mode,
        Some(PullMode::Rebase)
    );
    for name in LEGACY_FILES {
        assert!(!dir.path().join(name).exists(), "{name} should be deleted");
    }
    let stored: i64 = database(dir.path())
        .query_row("SELECT COUNT(*) FROM settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, 13);
}

#[test]
fn a_corrupt_legacy_file_is_reported_by_name_and_nothing_is_imported_or_deleted() {
    let dir = tempfile::tempdir().unwrap();
    write_legacy_files(dir.path());
    std::fs::write(dir.path().join("recents.json"), "{not json").unwrap();

    let error = load_settings(dir.path()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::StorageFailed);
    assert!(error.to_string().contains("recents.json"), "{error}");
    for name in LEGACY_FILES {
        assert!(dir.path().join(name).exists(), "{name} must stay in place");
    }
    assert_eq!(
        std::fs::read_to_string(dir.path().join("recents.json")).unwrap(),
        "{not json"
    );
    let imported: i64 = database(dir.path())
        .query_row("SELECT COUNT(*) FROM settings", [], |row| row.get(0))
        .unwrap();
    assert_eq!(imported, 0);
}

#[test]
fn legacy_files_stay_when_the_database_cannot_be_opened() {
    let dir = tempfile::tempdir().unwrap();
    write_legacy_files(dir.path());
    std::fs::create_dir(dir.path().join("yforge.db")).unwrap();

    let error = load_settings(dir.path()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::StorageFailed);
    for name in LEGACY_FILES {
        assert!(dir.path().join(name).exists(), "{name} must stay in place");
    }
}

#[test]
fn reopening_keeps_the_schema_version_data_and_wal_journal() {
    let dir = tempfile::tempdir().unwrap();
    save_settings(
        dir.path(),
        &AppSettings {
            theme: Theme::Dark,
            ..AppSettings::default()
        },
    )
    .unwrap();

    start_storage(dir.path()).unwrap();
    start_storage(dir.path()).unwrap();

    assert_eq!(load_settings(dir.path()).unwrap().theme, Theme::Dark);
    let connection = database(dir.path());
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    let journal: String = connection
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 23);
    assert_eq!(journal, "wal");
}

#[test]
fn an_invalid_stored_setting_is_an_error_naming_its_key_and_unknown_keys_are_ignored() {
    let dir = tempfile::tempdir().unwrap();
    save_settings(dir.path(), &AppSettings::default()).unwrap();
    let connection = database(dir.path());
    connection
        .execute(
            "INSERT INTO settings (key, value) VALUES ('future.option', '1')",
            [],
        )
        .unwrap();
    assert_eq!(load_settings(dir.path()).unwrap(), AppSettings::default());

    connection
        .execute(
            "UPDATE settings SET value = '\"neon\"' WHERE key = 'appearance.theme'",
            [],
        )
        .unwrap();
    let error = load_settings(dir.path()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::StorageFailed);
    assert!(error.to_string().contains("appearance.theme"), "{error}");
}

#[test]
fn a_database_from_a_newer_version_is_refused_not_recreated() {
    let dir = tempfile::tempdir().unwrap();
    save_settings(dir.path(), &AppSettings::default()).unwrap();
    database(dir.path())
        .pragma_update(None, "user_version", 99)
        .unwrap();

    let error = load_settings(dir.path()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::StorageFailed);
    assert!(error.to_string().contains("yforge.db"), "{error}");
}

#[test]
fn start_storage_stops_on_a_corrupt_state_file_and_leaves_it_untouched() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("yforge.db"), vec![7_u8; 4096]).unwrap();

    let error = start_storage(dir.path()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::StorageFailed);
    assert!(error.to_string().contains("yforge.db"), "{error}");
    assert_eq!(
        std::fs::read(dir.path().join("yforge.db")).unwrap(),
        vec![7_u8; 4096]
    );
}

fn tab_group(name: &str, color: TabGroupColor, collapsed: bool, tabs: &[&str]) -> TabGroup {
    TabGroup {
        name: name.to_owned(),
        color,
        collapsed,
        tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
    }
}

fn session_with(tabs: &[&str], active: u32, groups: Vec<TabGroup>) -> TabSession {
    TabSession {
        tabs: tabs.iter().map(|tab| (*tab).to_owned()).collect(),
        active,
        groups,
    }
}

#[test]
fn tab_groups_with_their_name_color_collapsed_state_and_members_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let session = session_with(
        &["/a", "/b", "/c", "/d", "/e"],
        3,
        vec![
            tab_group("Backend", TabGroupColor::Mint, false, &["/b", "/c"]),
            tab_group("Docs", TabGroupColor::Pink, true, &["/e"]),
        ],
    );

    save_session(dir.path(), &session).unwrap();

    assert_eq!(load_session(dir.path()).unwrap(), session);
}

#[test]
fn saving_a_new_session_replaces_the_groups_and_a_group_left_without_tabs_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    save_session(
        dir.path(),
        &session_with(
            &["/a", "/b"],
            0,
            vec![tab_group("Old", TabGroupColor::Red, false, &["/a", "/b"])],
        ),
    )
    .unwrap();

    save_session(
        dir.path(),
        &session_with(
            &["/a", "/b"],
            0,
            vec![
                tab_group("Empty", TabGroupColor::Blue, false, &[]),
                tab_group("New", TabGroupColor::Green, true, &["/b"]),
            ],
        ),
    )
    .unwrap();

    assert_eq!(
        load_session(dir.path()).unwrap().groups,
        vec![tab_group("New", TabGroupColor::Green, true, &["/b"])]
    );
    let stored: i64 = database(dir.path())
        .query_row("SELECT COUNT(*) FROM session_groups", [], |row| row.get(0))
        .unwrap();
    assert_eq!(stored, 1);
}

#[test]
fn a_group_name_is_trimmed_and_groups_are_kept_in_tab_order() {
    let dir = tempfile::tempdir().unwrap();
    let session = session_with(
        &["/a", "/b", "/c"],
        0,
        vec![
            tab_group("Later", TabGroupColor::Red, false, &["/c"]),
            tab_group("  First  ", TabGroupColor::Blue, false, &["/b", "/a"]),
        ],
    );

    save_session(dir.path(), &session).unwrap();

    assert_eq!(
        load_session(dir.path()).unwrap().groups,
        vec![
            tab_group("First", TabGroupColor::Blue, false, &["/a", "/b"]),
            tab_group("Later", TabGroupColor::Red, false, &["/c"]),
        ]
    );
}

#[test]
fn a_group_name_of_one_to_forty_characters_is_required() {
    let dir = tempfile::tempdir().unwrap();
    let named = |name: &str| {
        session_with(
            &["/a"],
            0,
            vec![tab_group(name, TabGroupColor::Cyan, false, &["/a"])],
        )
    };

    for refused in ["", "   ", &"x".repeat(41)] {
        let error = save_session(dir.path(), &named(refused)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{refused:?}");
    }
    save_session(dir.path(), &named(&"é".repeat(40))).unwrap();

    assert_eq!(
        load_session(dir.path()).unwrap().groups[0].name,
        "é".repeat(40)
    );
}

#[test]
fn a_group_must_hold_open_tabs_once_and_next_to_each_other() {
    let dir = tempfile::tempdir().unwrap();
    let tabs = ["/a", "/b", "/c"];
    let refused = [
        vec![tab_group("G", TabGroupColor::Cyan, false, &["/gone"])],
        vec![
            tab_group("G", TabGroupColor::Cyan, false, &["/a", "/b"]),
            tab_group("H", TabGroupColor::Red, false, &["/b"]),
        ],
        vec![tab_group("G", TabGroupColor::Cyan, false, &["/a", "/a"])],
        vec![tab_group("G", TabGroupColor::Cyan, false, &["/a", "/c"])],
    ];

    for groups in refused {
        let error = save_session(dir.path(), &session_with(&tabs, 0, groups)).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    }

    assert_eq!(load_session(dir.path()).unwrap(), TabSession::default());
}

#[test]
fn a_session_saved_without_groups_still_deserializes_as_ungrouped() {
    let session: TabSession = serde_json::from_str(r#"{"tabs":["/a"],"active":0}"#).unwrap();

    assert_eq!(session.groups, Vec::<TabGroup>::new());
}

#[test]
fn a_version_seven_database_keeps_its_tabs_and_gains_groups() {
    let dir = tempfile::tempdir().unwrap();
    let connection = database(dir.path());
    for migration in [
        include_str!("../src/store/schema.sql"),
        include_str!("../src/store/switch_stashes.sql"),
        include_str!("../src/store/ai_providers.sql"),
        include_str!("../src/store/repo_ui_prefs.sql"),
        include_str!("../src/store/platform_connections.sql"),
        include_str!("../src/store/ai_v2.sql"),
        include_str!("../src/store/ai_feature_switch.sql"),
    ] {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute_batch(
            "PRAGMA user_version = 7;
             INSERT INTO session (id, active) VALUES (1, 1);
             INSERT INTO session_tabs (position, path) VALUES (0, '/a'), (1, '/b');",
        )
        .unwrap();
    drop(connection);

    let loaded = load_session(dir.path()).unwrap();

    assert_eq!(loaded, session_with(&["/a", "/b"], 1, Vec::new()));
    let version: i64 = database(dir.path())
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 23);
    save_session(
        dir.path(),
        &session_with(
            &["/a", "/b"],
            1,
            vec![tab_group("G", TabGroupColor::Orange, false, &["/b"])],
        ),
    )
    .unwrap();
    assert_eq!(load_session(dir.path()).unwrap().groups[0].tabs, ["/b"]);
}

#[test]
fn a_version_eight_database_keeps_its_data_and_gains_jira_connections() {
    let dir = tempfile::tempdir().unwrap();
    let connection = database(dir.path());
    for migration in [
        include_str!("../src/store/schema.sql"),
        include_str!("../src/store/switch_stashes.sql"),
        include_str!("../src/store/ai_providers.sql"),
        include_str!("../src/store/repo_ui_prefs.sql"),
        include_str!("../src/store/platform_connections.sql"),
        include_str!("../src/store/ai_v2.sql"),
        include_str!("../src/store/ai_feature_switch.sql"),
        include_str!("../src/store/tab_groups.sql"),
    ] {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute_batch(
            "PRAGMA user_version = 8;
             INSERT INTO session (id, active) VALUES (1, 0);
             INSERT INTO session_tabs (position, path) VALUES (0, '/a');
             INSERT INTO platform_connections (id, kind, host, name, insecure_tls, created_at)
             VALUES ('github-1', 'github', 'github.com', 'Home', 0, 5);",
        )
        .unwrap();
    drop(connection);

    start_storage(dir.path()).unwrap();

    assert_eq!(load_session(dir.path()).unwrap().tabs, ["/a"]);
    assert_eq!(
        yforge_core::platform_connections_list(dir.path()).unwrap()[0].id,
        "github-1"
    );
    assert!(yforge_core::jira_connections_list(dir.path())
        .unwrap()
        .is_empty());
    let version: i64 = database(dir.path())
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 23);
}

#[test]
fn a_version_nine_database_keeps_its_data_and_gains_git_hosts() {
    let dir = tempfile::tempdir().unwrap();
    let connection = database(dir.path());
    for migration in [
        include_str!("../src/store/schema.sql"),
        include_str!("../src/store/switch_stashes.sql"),
        include_str!("../src/store/ai_providers.sql"),
        include_str!("../src/store/repo_ui_prefs.sql"),
        include_str!("../src/store/platform_connections.sql"),
        include_str!("../src/store/ai_v2.sql"),
        include_str!("../src/store/ai_feature_switch.sql"),
        include_str!("../src/store/tab_groups.sql"),
        include_str!("../src/store/jira_connections.sql"),
    ] {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute_batch(
            "PRAGMA user_version = 9;
             INSERT INTO session (id, active) VALUES (1, 0);
             INSERT INTO session_tabs (position, path) VALUES (0, '/a');
             INSERT INTO jira_connections (id, kind, site, email, display_name, projects, created_at)
             VALUES ('jira-1', 'cloud', 'https://your-site.atlassian.net', 'you@example.com', 'Yui', '[]', 5);",
        )
        .unwrap();
    drop(connection);

    start_storage(dir.path()).unwrap();

    assert_eq!(load_session(dir.path()).unwrap().tabs, ["/a"]);
    assert_eq!(
        yforge_core::jira_connections_list(dir.path()).unwrap()[0].id,
        "jira-1"
    );
    assert!(yforge_core::git_hosts_list(dir.path()).unwrap().is_empty());
    let host = yforge_core::git_host_add(
        dir.path(),
        &yforge_core::GitHostDraft {
            host: "github.com".to_owned(),
            ssh_key_path: None,
            https_user: Some("you".to_owned()),
        },
    )
    .unwrap();
    assert_eq!(yforge_core::git_hosts_list(dir.path()).unwrap(), [host]);
    let version: i64 = database(dir.path())
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 23);
}

#[test]
fn start_storage_migrates_an_existing_unversioned_file_without_leaving_the_safety_copy() {
    let dir = tempfile::tempdir().unwrap();
    database(dir.path())
        .execute_batch("CREATE TABLE keepsake (value TEXT); INSERT INTO keepsake VALUES ('kept');")
        .unwrap();

    start_storage(dir.path()).unwrap();

    let connection = database(dir.path());
    let kept: String = connection
        .query_row("SELECT value FROM keepsake", [], |row| row.get(0))
        .unwrap();
    let version: i64 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!((kept.as_str(), version), ("kept", 23));
    assert!(!dir.path().join("yforge.db.pre-migration").exists());
}

#[test]
fn a_version_twenty_one_database_migrates_to_twenty_two_preserving_jira_rows() {
    let dir = tempfile::tempdir().unwrap();
    let connection = database(dir.path());
    for migration in [
        include_str!("../src/store/schema.sql"),
        include_str!("../src/store/switch_stashes.sql"),
        include_str!("../src/store/ai_providers.sql"),
        include_str!("../src/store/repo_ui_prefs.sql"),
        include_str!("../src/store/platform_connections.sql"),
        include_str!("../src/store/ai_v2.sql"),
        include_str!("../src/store/ai_feature_switch.sql"),
        include_str!("../src/store/tab_groups.sql"),
        include_str!("../src/store/jira_connections.sql"),
        include_str!("../src/store/git_hosts.sql"),
        include_str!("../src/store/repo_aliases.sql"),
        include_str!("../src/store/scanned_folders.sql"),
        include_str!("../src/store/ai_features_more.sql"),
        include_str!("../src/store/hook_approvals.sql"),
        include_str!("../src/store/profiles.sql"),
        include_str!("../src/store/ai_pull_request.sql"),
        include_str!("../src/store/secrets.sql"),
        include_str!("../src/store/platform_oauth.sql"),
        include_str!("../src/store/ai_routing.sql"),
        include_str!("../src/store/ai_model_settings.sql"),
        include_str!("../src/store/jira_sync_v2.sql"),
    ] {
        connection.execute_batch(migration).unwrap();
    }
    connection
        .execute_batch(
            "PRAGMA user_version = 21;
             INSERT INTO atlassian_accounts (id, account_id, display_name, email, avatar_url, auth_kind, client_id, exchange_url, callback_port, scopes, created_at, updated_at)
             VALUES ('atlassian-acct-1', 'acct-1', 'Alex Rivera', 'alex@example.com', NULL, 'hosted', 'client-1', NULL, 0, 'offline_access', 100, 100);
             INSERT INTO jira_connections (id, kind, auth_method, account_id, cloud_id, site, email, display_name, projects, enabled, last_synced_at, sync_error, created_at)
             VALUES ('jira-cloud-1', 'cloud', 'oauth_cloud', 'atlassian-acct-1', 'cloud-1', 'https://acme.atlassian.net', NULL, 'Acme', '[]', 1, NULL, NULL, 100);
             INSERT INTO jira_issues (connection_id, issue_key, issue_id, summary, description_adf, description_text, status_id, status_name, status_category, issue_type, priority, project_key, assignee_id, assignee_name, sprint_id, board_id, labels_json, parent_key, updated_at, web_url, synced_at)
             VALUES ('jira-cloud-1', 'ENG-1', '10001', 'Keep me', NULL, 'Preserved text', '10000', 'To Do', 'todo', 'Story', 'High', 'ENG', NULL, NULL, NULL, NULL, '[\"core\"]', NULL, '2026-12-20T00:00:00Z', 'https://acme.atlassian.net/browse/ENG-1', 100);
             INSERT INTO jira_outbox (id, connection_id, issue_key, op, payload_json, status, attempts, next_retry_at, last_error, created_at, updated_at)
             VALUES ('outbox-1', 'jira-cloud-1', 'ENG-1', 'transition', '{}', 'pending', 0, 0, NULL, 100, 100);",
        )
        .unwrap();
    drop(connection);

    start_storage(dir.path()).unwrap();

    let accounts = yforge_core::atlassian_accounts_list(dir.path()).unwrap();
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "atlassian-acct-1");
    assert_eq!(
        accounts[0].auth_kind,
        yforge_core::AtlassianAuthKind::Hosted
    );

    let connections = yforge_core::jira_connections_list(dir.path()).unwrap();
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].id, "jira-cloud-1");
    assert!(connections[0].capabilities.can_download_attachments);
    assert!(connections[0].capabilities.can_edit_issue);

    let issue = yforge_core::jira_issue_get(dir.path(), "jira-cloud-1", "ENG-1")
        .unwrap()
        .unwrap();
    assert_eq!(issue.summary, "Keep me");
    assert_eq!(issue.labels, ["core"]);
    assert_eq!(issue.reporter_name, None);
    assert!(issue.attachments.is_empty());
    assert!(issue.remote_links.is_empty());

    let outbox = yforge_core::jira_outbox_list(dir.path(), "jira-cloud-1", None).unwrap();
    assert_eq!(outbox.len(), 1);
    assert_eq!(outbox[0].id, "outbox-1");
    assert_eq!(outbox[0].client_op_id, None);

    let version: i64 = database(dir.path())
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, 23);
}

fn key_file(dir: &std::path::Path, name: &str) -> String {
    let path = dir.join(name);
    std::fs::write(&path, "private").unwrap();
    path.display().to_string()
}

fn effective_key(dir: &std::path::Path, repository: &str) -> Option<std::path::PathBuf> {
    let plan = ssh_plan(dir, Some(repository)).unwrap();
    plan.repository_key.or(plan.app_key)
}

#[test]
fn the_repository_ssh_key_wins_over_the_app_key_and_either_can_be_cleared() {
    let dir = tempfile::tempdir().unwrap();
    let app_key = key_file(dir.path(), "id_app");
    let repo_key = key_file(dir.path(), "id_repo");
    assert_eq!(effective_key(dir.path(), "/repo"), None);

    save_settings(
        dir.path(),
        &AppSettings {
            ssh_key_path: Some(app_key.clone()),
            ..AppSettings::default()
        },
    )
    .unwrap();
    assert_eq!(
        load_settings(dir.path()).unwrap().ssh_key_path,
        Some(app_key.clone())
    );
    assert_eq!(
        effective_key(dir.path(), "/repo"),
        Some(app_key.clone().into())
    );

    save_repo_settings(
        dir.path(),
        "/repo",
        &RepoSettings {
            ssh_key_path: Some(repo_key.clone()),
            ..RepoSettings::default()
        },
    )
    .unwrap();
    assert_eq!(
        load_repo_settings(dir.path(), "/repo")
            .unwrap()
            .ssh_key_path,
        Some(repo_key.clone())
    );
    assert_eq!(
        effective_key(dir.path(), "/repo"),
        Some(repo_key.clone().into())
    );
    assert_eq!(
        effective_key(dir.path(), "/other"),
        Some(app_key.clone().into())
    );

    save_repo_settings(dir.path(), "/repo", &RepoSettings::default()).unwrap();
    save_settings(dir.path(), &AppSettings::default()).unwrap();
    assert_eq!(effective_key(dir.path(), "/repo"), None);
}

#[test]
fn an_ssh_key_setting_must_be_an_existing_absolute_file_and_blank_means_the_agent() {
    let dir = tempfile::tempdir().unwrap();
    for bad in [
        "relative/key",
        "/no/such/key",
        &dir.path().display().to_string(),
    ] {
        let app = save_settings(
            dir.path(),
            &AppSettings {
                ssh_key_path: Some(bad.to_owned()),
                ..AppSettings::default()
            },
        );
        let repo = save_repo_settings(
            dir.path(),
            "/repo",
            &RepoSettings {
                ssh_key_path: Some(bad.to_owned()),
                ..RepoSettings::default()
            },
        );
        assert_eq!(app.unwrap_err().kind(), ErrorKind::InvalidRequest, "{bad}");
        assert_eq!(repo.unwrap_err().kind(), ErrorKind::InvalidRequest, "{bad}");
    }

    save_settings(
        dir.path(),
        &AppSettings {
            ssh_key_path: Some("  ".to_owned()),
            ..AppSettings::default()
        },
    )
    .unwrap();
    assert_eq!(load_settings(dir.path()).unwrap().ssh_key_path, None);
}

#[test]
fn lists_only_private_keys_that_have_a_public_sibling() {
    let ssh = tempfile::tempdir().unwrap();
    for (name, content) in [
        ("id_ed25519", "private"),
        ("id_ed25519.pub", "ssh-ed25519 AAAA me@host"),
        ("id_rsa", "private"),
        ("orphan.pub", "ssh-rsa BBBB x"),
        ("known_hosts", "host key"),
        ("work", "private"),
        ("work.pub", "ssh-rsa CCCC work"),
    ] {
        std::fs::write(ssh.path().join(name), content).unwrap();
    }
    std::fs::create_dir(ssh.path().join("dir")).unwrap();
    std::fs::create_dir(ssh.path().join("dir.pub")).unwrap();

    let keys = list_ssh_keys(ssh.path()).unwrap();

    let listed: Vec<(&str, &str)> = keys
        .iter()
        .map(|key| (key.name.as_str(), key.algorithm.as_str()))
        .collect();
    assert_eq!(listed, [("id_ed25519", "ssh-ed25519"), ("work", "ssh-rsa")]);
    assert_eq!(
        keys[0].path,
        ssh.path().join("id_ed25519").display().to_string()
    );
    assert!(list_ssh_keys(&ssh.path().join("missing"))
        .unwrap()
        .is_empty());
}
