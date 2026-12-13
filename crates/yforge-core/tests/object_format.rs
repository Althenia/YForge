mod common;

use std::fs;
use std::path::Path;
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};

use yforge_core::{
    clone_repository, commit, commit_details, commit_file_diff, create_branch, create_tag,
    create_worktree, diff_file, fetch, file_blame, file_history, graph_page, init_repository,
    list_worktrees, merge, move_tag, pull, push, read_object_format, reflog_list, reflog_refs,
    remove_worktree, repo_snapshot, stage_files, stash_details, stash_pop, stash_push,
    write_object_format, CancelToken, ChangeArea, CloneOptions, ConfigSource, ErrorKind,
    ErrorPayload, GraphVisibility, Head, MergeMode, ObjectFormat, PullMode, PullOutcome,
};

struct GlobalEnvGuard {
    _lock: MutexGuard<'static, ()>,
    prev_global: Option<std::ffi::OsString>,
    prev_nosystem: Option<std::ffi::OsString>,
}

impl GlobalEnvGuard {
    fn set(global_path: &Path) -> Self {
        static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
        let lock = LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();
        let prev_global = std::env::var_os("GIT_CONFIG_GLOBAL");
        let prev_nosystem = std::env::var_os("GIT_CONFIG_NOSYSTEM");
        std::env::set_var("GIT_CONFIG_GLOBAL", global_path);
        std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
        Self {
            _lock: lock,
            prev_global,
            prev_nosystem,
        }
    }
}

impl Drop for GlobalEnvGuard {
    fn drop(&mut self) {
        match &self.prev_global {
            Some(value) => std::env::set_var("GIT_CONFIG_GLOBAL", value),
            None => std::env::remove_var("GIT_CONFIG_GLOBAL"),
        }
        match &self.prev_nosystem {
            Some(value) => std::env::set_var("GIT_CONFIG_NOSYSTEM", value),
            None => std::env::remove_var("GIT_CONFIG_NOSYSTEM"),
        }
    }
}

fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn configure_identity(repo: &Path) {
    git_in(repo, &["config", "user.name", "Yui Lin"]);
    git_in(repo, &["config", "user.email", "yui@example.test"]);
    git_in(repo, &["config", "commit.gpgsign", "false"]);
}

fn seeded_bare_remote(
    root: &Path,
    name: &str,
    format: ObjectFormat,
) -> (std::path::PathBuf, String) {
    let bare = root.join(name);
    let seed = root.join(format!("{name}-seed"));
    let flag = match format {
        ObjectFormat::Sha1 => "--object-format=sha1",
        ObjectFormat::Sha256 => "--object-format=sha256",
    };
    git_in(
        root,
        &[
            "init",
            "-q",
            "--bare",
            flag,
            "-b",
            "main",
            bare.to_str().unwrap(),
        ],
    );
    git_in(
        root,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            seed.to_str().unwrap(),
        ],
    );
    configure_identity(&seed);
    fs::write(seed.join("readme.md"), "hello\n").unwrap();
    git_in(&seed, &["add", "readme.md"]);
    git_in(&seed, &["commit", "-q", "-m", "Remote initial"]);
    git_in(&seed, &["push", "-q", "-u", "origin", "main"]);
    let head = git_in(&seed, &["rev-parse", "HEAD"]);
    (bare, head)
}

#[test]
fn global_and_per_project_object_format_controls_init_and_empty_repo_switching() {
    let global = tempfile::NamedTempFile::new().unwrap();
    let _env_guard = GlobalEnvGuard::set(global.path());
    let workspace = tempfile::tempdir().unwrap();

    let initial = read_object_format(None).unwrap();
    assert_eq!(initial.format, ObjectFormat::Sha1);
    assert_eq!(initial.source, ConfigSource::Unset);
    assert!(initial.can_change);

    write_object_format(None, ObjectFormat::Sha256).unwrap();
    let after_global = read_object_format(None).unwrap();
    assert_eq!(after_global.format, ObjectFormat::Sha256);
    assert_eq!(after_global.source, ConfigSource::Global);

    let inherited_path = workspace.path().join("inherited-sha256");
    init_repository(&inherited_path, "main", None).unwrap();
    let inherited = read_object_format(Some(&inherited_path)).unwrap();
    assert_eq!(inherited.format, ObjectFormat::Sha256);
    assert_eq!(inherited.source, ConfigSource::Repository);
    assert!(inherited.can_change);

    let override_sha1_path = workspace.path().join("override-sha1");
    init_repository(&override_sha1_path, "main", Some(ObjectFormat::Sha1)).unwrap();
    assert_eq!(
        read_object_format(Some(&override_sha1_path))
            .unwrap()
            .format,
        ObjectFormat::Sha1
    );

    write_object_format(Some(&override_sha1_path), ObjectFormat::Sha256).unwrap();
    assert_eq!(
        read_object_format(Some(&override_sha1_path))
            .unwrap()
            .format,
        ObjectFormat::Sha256
    );
    git_in(&override_sha1_path, &["fsck", "--full"]);

    write_object_format(Some(&override_sha1_path), ObjectFormat::Sha1).unwrap();
    assert_eq!(
        read_object_format(Some(&override_sha1_path))
            .unwrap()
            .format,
        ObjectFormat::Sha1
    );
    git_in(&override_sha1_path, &["fsck", "--full"]);

    configure_identity(&inherited_path);
    fs::write(inherited_path.join("a.txt"), "one\n").unwrap();
    stage_files(&inherited_path, &["a.txt".to_owned()]).unwrap();
    let staged_state = read_object_format(Some(&inherited_path)).unwrap();
    assert!(!staged_state.can_change);

    let commit_sha = commit(&inherited_path, "Initial SHA-256 commit", "", false, &[]).unwrap();
    assert_eq!(commit_sha.len(), 64);

    let committed_state = read_object_format(Some(&inherited_path)).unwrap();
    assert_eq!(committed_state.format, ObjectFormat::Sha256);
    assert!(!committed_state.can_change);

    write_object_format(Some(&inherited_path), ObjectFormat::Sha256).unwrap();
    let denied = write_object_format(Some(&inherited_path), ObjectFormat::Sha1).unwrap_err();
    assert_eq!(denied.kind(), ErrorKind::InvalidRequest);
    assert_eq!(
        read_object_format(Some(&inherited_path)).unwrap().format,
        ObjectFormat::Sha256
    );
}

#[test]
fn empty_repo_fetch_auto_aligns_object_format_in_both_directions() {
    let workspace = tempfile::tempdir().unwrap();
    let (remote256, head256) =
        seeded_bare_remote(workspace.path(), "remote256.git", ObjectFormat::Sha256);
    let (remote1, head1) = seeded_bare_remote(workspace.path(), "remote1.git", ObjectFormat::Sha1);

    let local_sha1 = workspace.path().join("local-sha1");
    init_repository(&local_sha1, "main", Some(ObjectFormat::Sha1)).unwrap();
    git_in(
        &local_sha1,
        &["remote", "add", "origin", remote256.to_str().unwrap()],
    );

    fetch(&local_sha1, false, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(
        read_object_format(Some(&local_sha1)).unwrap().format,
        ObjectFormat::Sha256
    );
    assert_eq!(git_in(&local_sha1, &["rev-parse", "origin/main"]), head256);
    assert_eq!(head256.len(), 64);
    git_in(&local_sha1, &["fsck", "--full"]);

    let local_sha256 = workspace.path().join("local-sha256");
    init_repository(&local_sha256, "main", Some(ObjectFormat::Sha256)).unwrap();
    git_in(
        &local_sha256,
        &["remote", "add", "origin", remote1.to_str().unwrap()],
    );

    fetch(&local_sha256, false, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(
        read_object_format(Some(&local_sha256)).unwrap().format,
        ObjectFormat::Sha1
    );
    assert_eq!(git_in(&local_sha256, &["rev-parse", "origin/main"]), head1);
    assert_eq!(head1.len(), 40);
    git_in(&local_sha256, &["fsck", "--full"]);
}

#[test]
fn non_empty_repo_mismatch_reports_algorithm_mismatch_on_fetch_and_push() {
    let workspace = tempfile::tempdir().unwrap();
    let (remote256, _) =
        seeded_bare_remote(workspace.path(), "remote256.git", ObjectFormat::Sha256);

    let local = workspace.path().join("non-empty-sha1");
    init_repository(&local, "main", Some(ObjectFormat::Sha1)).unwrap();
    configure_identity(&local);
    fs::write(local.join("local.txt"), "local\n").unwrap();
    stage_files(&local, &["local.txt".to_owned()]).unwrap();
    commit(&local, "Local SHA-1 commit", "", false, &[]).unwrap();
    git_in(
        &local,
        &["remote", "add", "origin", remote256.to_str().unwrap()],
    );

    let fetch_err = fetch(&local, false, &CancelToken::new(), &mut |_| {}).unwrap_err();
    assert_eq!(fetch_err.kind(), ErrorKind::AlgorithmMismatch);
    let fetch_payload = ErrorPayload::from(fetch_err);
    assert!(fetch_payload.message.contains("SHA-256"));
    assert!(fetch_payload.message.contains("SHA-1"));
    assert!(fetch_payload
        .output
        .as_deref()
        .is_some_and(|out| out.contains("mismatched algorithms")));
    assert_eq!(
        read_object_format(Some(&local)).unwrap().format,
        ObjectFormat::Sha1
    );

    let push_err = push(&local, &CancelToken::new(), &mut |_| {}).unwrap_err();
    assert_eq!(push_err.kind(), ErrorKind::AlgorithmMismatch);
    let push_payload = ErrorPayload::from(push_err);
    assert!(push_payload.message.contains("SHA-1"));
    assert!(push_payload
        .output
        .as_deref()
        .is_some_and(|out| out.contains("hash algorithm")));
}

#[test]
fn core_workflows_succeed_end_to_end_on_a_sha256_repository() {
    let workspace = tempfile::tempdir().unwrap();
    let (remote256, head256) =
        seeded_bare_remote(workspace.path(), "remote256.git", ObjectFormat::Sha256);

    let cloned = workspace.path().join("cloned-sha256");
    clone_repository(
        remote256.to_str().unwrap(),
        &cloned,
        &CloneOptions::default(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    configure_identity(&cloned);
    assert_eq!(
        read_object_format(Some(&cloned)).unwrap().format,
        ObjectFormat::Sha256
    );

    let snapshot = repo_snapshot(&cloned).unwrap();
    assert!(matches!(
        snapshot.head,
        Head::Branch { ref name, ref sha } if name == "main" && sha == &head256
    ));

    let graph = graph_page(&cloned, 0, 50, &GraphVisibility::All).unwrap();
    assert_eq!(graph.rows.len(), 1);
    assert_eq!(graph.rows[0].sha.as_deref(), Some(head256.as_str()));

    let details = commit_details(&cloned, &head256).unwrap();
    assert_eq!(details.sha, head256);

    fs::write(cloned.join("two.txt"), "second\n").unwrap();
    stage_files(&cloned, &["two.txt".to_owned()]).unwrap();
    let second_sha = commit(&cloned, "Second SHA-256 commit", "", false, &[]).unwrap();
    assert_eq!(second_sha.len(), 64);

    create_branch(&cloned, "topic", Some(&second_sha), false).unwrap();
    push(&cloned, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(
        git_in(&remote256, &["rev-parse", "refs/heads/main"]),
        second_sha
    );

    let outcome = pull(
        &cloned,
        PullMode::FastForwardOnly,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(outcome, PullOutcome::UpToDate);

    fs::write(cloned.join("readme.md"), "hello\nworld\n").unwrap();
    let working_diff = diff_file(&cloned, "readme.md", ChangeArea::Unstaged, false).unwrap();
    assert!(!working_diff.hunks.is_empty());
    stash_push(&cloned, "sha256 wip", false).unwrap();
    let stash_sha = git_in(&cloned, &["rev-parse", "refs/stash"]);
    assert_eq!(stash_sha.len(), 64);
    let details = stash_details(&cloned, 0, &stash_sha).unwrap();
    assert_eq!(details.sha, stash_sha);
    assert_eq!(details.files.len(), 1);
    stash_pop(&cloned, 0, &stash_sha).unwrap();
    git_in(&cloned, &["checkout", "--", "readme.md"]);

    let commit_diff = commit_file_diff(&cloned, &second_sha, "two.txt", false).unwrap();
    assert!(!commit_diff.hunks.is_empty());
    let history = file_history(&cloned, "two.txt", None).unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!(history[0].sha, second_sha);
    let blame = file_blame(&cloned, "two.txt", None).unwrap();
    assert_eq!(blame.len(), 1);
    assert_eq!(blame[0].sha, second_sha);

    create_tag(&cloned, "v1.0", Some(&head256), Some("First SHA-256 tag")).unwrap();
    let tag_oid = git_in(&cloned, &["rev-parse", "refs/tags/v1.0"]);
    assert_eq!(tag_oid.len(), 64);
    move_tag(&cloned, "v1.0", &tag_oid, &head256, &second_sha).unwrap();
    assert_eq!(
        git_in(&cloned, &["rev-parse", "refs/tags/v1.0^{commit}"]),
        second_sha
    );

    let wt_path = workspace.path().join("wt-topic");
    create_worktree(&cloned, "wt-branch", true, Some(&second_sha), &wt_path).unwrap();
    let worktrees = list_worktrees(&cloned).unwrap();
    assert_eq!(worktrees.len(), 2);
    remove_worktree(&cloned, &wt_path.to_string_lossy(), false, true).unwrap();

    git_in(&cloned, &["checkout", "-q", "topic"]);
    fs::write(cloned.join("topic.txt"), "topic\n").unwrap();
    stage_files(&cloned, &["topic.txt".to_owned()]).unwrap();
    let topic_sha = commit(&cloned, "Topic SHA-256 commit", "", false, &[]).unwrap();
    assert_eq!(topic_sha.len(), 64);
    git_in(&cloned, &["checkout", "-q", "main"]);
    merge(&cloned, "topic", MergeMode::MergeCommit).unwrap();

    let refs = reflog_refs(&cloned).unwrap();
    assert!(refs.contains(&"HEAD".to_owned()));
    let log_entries = reflog_list(&cloned, "HEAD", None, 20).unwrap();
    assert!(!log_entries.is_empty());
    assert!(log_entries.iter().all(|entry| entry.sha.len() == 64));
    assert!(log_entries.iter().any(|entry| entry.previous_sha.is_none()));
}

#[test]
fn protocol_v0_fetch_auto_aligns_empty_repo_and_errors_cleanly_when_non_empty() {
    let workspace = tempfile::tempdir().unwrap();
    let (remote256, head256) =
        seeded_bare_remote(workspace.path(), "remote256.git", ObjectFormat::Sha256);

    let empty_local = workspace.path().join("empty-v0");
    init_repository(&empty_local, "main", Some(ObjectFormat::Sha1)).unwrap();
    git_in(
        &empty_local,
        &["config", "--local", "protocol.version", "0"],
    );
    git_in(
        &empty_local,
        &["remote", "add", "origin", remote256.to_str().unwrap()],
    );

    fetch(&empty_local, false, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(
        read_object_format(Some(&empty_local)).unwrap().format,
        ObjectFormat::Sha256
    );
    assert_eq!(git_in(&empty_local, &["rev-parse", "origin/main"]), head256);
    git_in(&empty_local, &["fsck", "--full"]);

    let non_empty = workspace.path().join("non-empty-v0");
    init_repository(&non_empty, "main", Some(ObjectFormat::Sha1)).unwrap();
    configure_identity(&non_empty);
    git_in(&non_empty, &["config", "--local", "protocol.version", "0"]);
    fs::write(non_empty.join("a.txt"), "one\n").unwrap();
    stage_files(&non_empty, &["a.txt".to_owned()]).unwrap();
    commit(&non_empty, "Local SHA-1 commit", "", false, &[]).unwrap();
    git_in(
        &non_empty,
        &["remote", "add", "origin", remote256.to_str().unwrap()],
    );

    let err = fetch(&non_empty, false, &CancelToken::new(), &mut |_| {}).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::AlgorithmMismatch);
    let payload = ErrorPayload::from(err);
    assert!(payload.message.contains("SHA-1"));
    assert!(!payload.message.contains("fatal:"));
}

#[test]
fn reverse_push_and_pull_mismatches_report_algorithm_mismatch_cleanly() {
    let workspace = tempfile::tempdir().unwrap();
    let (remote256, _) =
        seeded_bare_remote(workspace.path(), "remote256.git", ObjectFormat::Sha256);
    let (remote1, _) = seeded_bare_remote(workspace.path(), "remote1.git", ObjectFormat::Sha1);

    let local256 = workspace.path().join("local256");
    init_repository(&local256, "main", Some(ObjectFormat::Sha256)).unwrap();
    configure_identity(&local256);
    fs::write(local256.join("f.txt"), "two56\n").unwrap();
    stage_files(&local256, &["f.txt".to_owned()]).unwrap();
    commit(&local256, "Local SHA-256 commit", "", false, &[]).unwrap();
    git_in(
        &local256,
        &["remote", "add", "origin", remote1.to_str().unwrap()],
    );

    let push_err = push(&local256, &CancelToken::new(), &mut |_| {}).unwrap_err();
    assert_eq!(push_err.kind(), ErrorKind::AlgorithmMismatch);
    let push_payload = ErrorPayload::from(push_err);
    assert!(push_payload.message.contains("SHA-256"));
    assert!(!push_payload.message.contains("fatal:"));

    let local1 = workspace.path().join("local1-pull");
    clone_repository(
        remote1.to_str().unwrap(),
        &local1,
        &CloneOptions::default(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    git_in(
        &local1,
        &["remote", "set-url", "origin", remote256.to_str().unwrap()],
    );

    let pull_err = pull(
        &local1,
        PullMode::FastForwardOnly,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(pull_err.kind(), ErrorKind::AlgorithmMismatch);
    let pull_payload = ErrorPayload::from(pull_err);
    assert!(pull_payload.message.contains("SHA-256"));
    assert!(pull_payload.message.contains("SHA-1"));
    assert!(!pull_payload.message.contains("fatal:"));
}

#[test]
fn reftable_repositories_disallow_switching_object_format_without_corruption() {
    let workspace = tempfile::tempdir().unwrap();
    let rt = workspace.path().join("reftable-repo");
    git_in(
        workspace.path(),
        &[
            "init",
            "-q",
            "--ref-format=reftable",
            "--object-format=sha1",
            "-b",
            "main",
            rt.to_str().unwrap(),
        ],
    );
    let info = read_object_format(Some(&rt)).unwrap();
    assert_eq!(info.format, ObjectFormat::Sha1);
    assert!(!info.can_change);

    let err = write_object_format(Some(&rt), ObjectFormat::Sha256).unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(
        read_object_format(Some(&rt)).unwrap().format,
        ObjectFormat::Sha1
    );
    git_in(&rt, &["status"]);
}
