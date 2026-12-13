use std::fs;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;
use yforge_core::{
    fetch, pull, pull_with_autostash, push, push_plan, CancelToken, ErrorKind, ForcePushCapability,
    ForcePushProtection, PullMode, PullOutcome, PullStash, StashKeptReason,
};

struct SyntheticPair {
    _dir: TempDir,
    remote: PathBuf,
    local: PathBuf,
    peer: PathBuf,
    clock: i64,
}

impl SyntheticPair {
    fn new(object_format: &str, branch: &str) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path().canonicalize().expect("canonical");
        let remote = root.join("remote.git");
        let local = root.join("local");
        let peer = root.join("peer");
        fs::create_dir_all(&remote).expect("remote dir");
        fs::create_dir_all(&local).expect("local dir");
        fs::create_dir_all(&peer).expect("peer dir");
        let mut pair = Self {
            _dir: dir,
            remote,
            local,
            peer,
            clock: 1_700_100_000,
        };
        let format_flag = format!("--object-format={object_format}");
        let remote_str = pair.remote.to_string_lossy().into_owned();
        let peer_str = pair.peer.to_string_lossy().into_owned();
        pair.git_in(
            &pair.remote.clone(),
            &["init", "-q", "--bare", &format_flag, "-b", branch],
        );
        pair.git_in(
            &pair.local.clone(),
            &["init", "-q", &format_flag, "-b", branch],
        );
        pair.git_in(
            &pair.local.clone(),
            &["remote", "add", "origin", &remote_str],
        );
        pair.commit_in(&pair.local.clone(), "base.txt", "base\n", "Initial commit");
        pair.git_in(&pair.local.clone(), &["push", "-q", "-u", "origin", branch]);
        pair.git_in(
            &pair.remote.clone(),
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        );
        pair.git_in(&pair.local.clone(), &["remote", "set-head", "origin", "-a"]);
        pair.git_in(&root, &["clone", "-q", &remote_str, &peer_str]);
        pair
    }

    fn git_in(&mut self, dir: &Path, args: &[&str]) -> String {
        self.clock += 10;
        let date = format!("{} +0000", self.clock);
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Synthetic Tester")
            .env("GIT_AUTHOR_EMAIL", "synthetic@example.test")
            .env("GIT_COMMITTER_NAME", "Synthetic Tester")
            .env("GIT_COMMITTER_EMAIL", "synthetic@example.test")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .env("GIT_CONFIG_COUNT", "2")
            .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
            .env("GIT_CONFIG_VALUE_0", "false")
            .env("GIT_CONFIG_KEY_1", "protocol.file.allow")
            .env("GIT_CONFIG_VALUE_1", "always")
            .output()
            .expect("git runs");
        assert!(
            output.status.success(),
            "git {:?} in {} failed:\n{}",
            args,
            dir.display(),
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    }

    fn commit_in(&mut self, dir: &Path, file: &str, content: &str, message: &str) -> String {
        fs::write(dir.join(file), content).expect("write file");
        self.git_in(dir, &["add", file]);
        self.git_in(dir, &["commit", "-q", "-m", message]);
        self.git_in(dir, &["rev-parse", "HEAD"])
    }
}

#[test]
fn clean_fast_forward_push_succeeds_for_sha1_and_sha256() {
    for (format, expected_len) in [("sha1", 40usize), ("sha256", 64usize)] {
        let mut pair = SyntheticPair::new(format, "main");
        let next = pair.commit_in(
            &pair.local.clone(),
            "ff.txt",
            "hello\n",
            "Fast-forward change",
        );
        assert_eq!(next.len(), expected_len);

        push(&pair.local, &CancelToken::new(), &mut |_| {}).expect("fast-forward push");

        let remote_tip = pair.git_in(&pair.remote.clone(), &["rev-parse", "refs/heads/main"]);
        assert_eq!(remote_tip, next);
    }
}

#[test]
fn diverged_normal_push_prevents_overwrite_and_plans_full_hashes_and_protection_for_sha1_and_sha256(
) {
    for (format, expected_len) in [("sha1", 40usize), ("sha256", 64usize)] {
        let mut pair = SyntheticPair::new(format, "main");
        let remote_tip = pair.commit_in(
            &pair.peer.clone(),
            "remote.txt",
            "remote\n",
            "Remote-only commit with long synthetic subject for review",
        );
        pair.git_in(&pair.peer.clone(), &["push", "-q"]);
        let local_tip = pair.commit_in(
            &pair.local.clone(),
            "local.txt",
            "local\n",
            "Local diverged commit",
        );

        let error = push(&pair.local, &CancelToken::new(), &mut |_| {}).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::PushRejected);
        assert_eq!(
            pair.git_in(&pair.remote.clone(), &["rev-parse", "refs/heads/main"]),
            remote_tip,
            "normal push must never overwrite remote"
        );

        fetch(&pair.local, false, &CancelToken::new(), &mut |_| {}).expect("recheck fetch");

        let plan = push_plan(&pair.local).expect("plan after recheck");
        assert_eq!(plan.lease.remote, "origin");
        assert_eq!(plan.lease.branch, "main");
        assert_eq!(plan.lease.remote_ref, "refs/heads/main");
        assert_eq!(plan.lease.local_sha, local_tip);
        assert_eq!(plan.lease.expected_sha, remote_tip);
        assert_eq!(plan.lease.local_sha.len(), expected_len);
        assert_eq!(plan.lease.expected_sha.len(), expected_len);
        assert_eq!(plan.replaced.count, 1);
        assert_eq!(plan.replaced.commits[0].sha, remote_tip);
        assert_eq!(plan.capability, Some(ForcePushCapability::Verified));
        assert_eq!(plan.protection, Some(ForcePushProtection::DefaultBranch));
    }
}

#[test]
fn push_plan_verifies_local_capability_and_withholds_unknown_or_disallowed_targets() {
    let mut pair = SyntheticPair::new("sha256", "main");
    pair.git_in(
        &pair.local.clone(),
        &["checkout", "-q", "-b", "feature/topic-a"],
    );
    pair.commit_in(&pair.local.clone(), "f.txt", "v1\n", "Feature base");
    pair.git_in(
        &pair.local.clone(),
        &["push", "-q", "-u", "origin", "feature/topic-a"],
    );
    pair.git_in(&pair.peer.clone(), &["fetch", "-q", "origin"]);
    pair.git_in(
        &pair.peer.clone(),
        &[
            "checkout",
            "-q",
            "-b",
            "feature/topic-a",
            "origin/feature/topic-a",
        ],
    );
    pair.commit_in(&pair.peer.clone(), "peer.txt", "p\n", "Peer feature commit");
    pair.git_in(&pair.peer.clone(), &["push", "-q"]);
    pair.commit_in(
        &pair.local.clone(),
        "mine.txt",
        "m\n",
        "Local feature commit",
    );
    fetch(&pair.local, false, &CancelToken::new(), &mut |_| {}).expect("fetch");

    let verified_plan = push_plan(&pair.local).expect("verified feature plan");
    assert_eq!(
        verified_plan.capability,
        Some(ForcePushCapability::Verified)
    );
    assert_eq!(
        verified_plan.protection,
        Some(ForcePushProtection::Unprotected)
    );

    // Active server-side receive hook makes policy uninspectable locally -> Unknown.
    let hook_path = pair.remote.join("hooks").join("pre-receive");
    fs::write(&hook_path, "#!/bin/sh\nexit 0\n").expect("write hook");
    #[cfg(unix)]
    fs::set_permissions(&hook_path, fs::Permissions::from_mode(0o755)).expect("chmod hook");
    let hook_plan = push_plan(&pair.local).expect("hooked plan");
    assert_eq!(hook_plan.capability, Some(ForcePushCapability::Unknown));
    assert_eq!(hook_plan.protection, Some(ForcePushProtection::Unknown));
    fs::remove_file(&hook_path).expect("remove hook");

    // Stale remote tip (remote moved after fetch) -> Unknown.
    pair.commit_in(&pair.peer.clone(), "peer2.txt", "p2\n", "Peer moved ahead");
    pair.git_in(&pair.peer.clone(), &["push", "-q"]);
    let stale_plan = push_plan(&pair.local).expect("stale plan");
    assert_eq!(stale_plan.capability, Some(ForcePushCapability::Unknown));
    assert_eq!(stale_plan.protection, Some(ForcePushProtection::Unknown));

    // Refresh via fetch restores exact tip match -> Verified again.
    fetch(&pair.local, false, &CancelToken::new(), &mut |_| {}).expect("refetch");
    let refreshed_plan = push_plan(&pair.local).expect("refreshed plan");
    assert_eq!(
        refreshed_plan.capability,
        Some(ForcePushCapability::Verified)
    );
    assert_eq!(
        refreshed_plan.protection,
        Some(ForcePushProtection::Unprotected)
    );

    // receive.denyNonFastForwards = true -> Disallowed.
    pair.git_in(
        &pair.remote.clone(),
        &["config", "receive.denyNonFastForwards", "true"],
    );
    let disallowed_plan = push_plan(&pair.local).expect("disallowed plan");
    assert_eq!(
        disallowed_plan.capability,
        Some(ForcePushCapability::Disallowed)
    );
    assert_eq!(
        disallowed_plan.protection,
        Some(ForcePushProtection::Disallowed)
    );
    pair.git_in(
        &pair.remote.clone(),
        &["config", "--unset", "receive.denyNonFastForwards"],
    );

    // Network/SCP push URLs cannot be verified locally: capability stays Unknown on both feature and default branches.
    pair.git_in(
        &pair.local.clone(),
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "https://example.test/org/repo.git",
        ],
    );
    let https_feature_plan = push_plan(&pair.local).expect("https feature plan");
    assert_eq!(
        https_feature_plan.capability,
        Some(ForcePushCapability::Unknown)
    );
    assert_eq!(
        https_feature_plan.protection,
        Some(ForcePushProtection::Unknown)
    );

    // Switch to diverged main with SCP pushurl: default-branch label does NOT establish capability.
    pair.git_in(&pair.peer.clone(), &["checkout", "-q", "main"]);
    pair.commit_in(
        &pair.peer.clone(),
        "peer-main.txt",
        "pm\n",
        "Peer main commit",
    );
    pair.git_in(&pair.peer.clone(), &["push", "-q"]);
    pair.git_in(&pair.local.clone(), &["checkout", "-q", "main"]);
    pair.commit_in(
        &pair.local.clone(),
        "local-main.txt",
        "lm\n",
        "Local main commit",
    );
    fetch(&pair.local, false, &CancelToken::new(), &mut |_| {}).expect("fetch main");
    pair.git_in(
        &pair.local.clone(),
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "git@example.test:org/repo.git",
        ],
    );
    let scp_main_plan = push_plan(&pair.local).expect("scp main plan");
    assert_eq!(scp_main_plan.capability, Some(ForcePushCapability::Unknown));
    assert_eq!(
        scp_main_plan.protection,
        Some(ForcePushProtection::DefaultBranch)
    );
}

#[test]
fn push_plan_disallows_checked_out_branch_on_non_bare_local_remote() {
    let mut pair = SyntheticPair::new("sha1", "main");
    // Point local push destination at the non-bare peer checkout where main is checked out.
    pair.commit_in(&pair.peer.clone(), "peer.txt", "peer\n", "Peer commit");
    pair.git_in(&pair.peer.clone(), &["push", "-q"]);
    pair.commit_in(&pair.local.clone(), "local.txt", "local\n", "Local commit");
    fetch(&pair.local, false, &CancelToken::new(), &mut |_| {}).expect("fetch");
    let peer_str = pair.peer.to_string_lossy().into_owned();
    pair.git_in(
        &pair.local.clone(),
        &["remote", "set-url", "--push", "origin", &peer_str],
    );

    let plan = push_plan(&pair.local).expect("non-bare remote plan");
    assert_eq!(plan.capability, Some(ForcePushCapability::Disallowed));
    assert_eq!(plan.protection, Some(ForcePushProtection::Disallowed));
}

#[test]
fn pull_honors_policy_guards_dirty_worktree_and_surfaces_conflicts_without_pushing() {
    let mut pair = SyntheticPair::new("sha256", "main");
    let remote_tip = pair.commit_in(
        &pair.peer.clone(),
        "base.txt",
        "remote line\n",
        "Remote edit",
    );
    pair.git_in(&pair.peer.clone(), &["push", "-q"]);
    pair.commit_in(
        &pair.local.clone(),
        "base.txt",
        "local line\n",
        "Local edit",
    );

    let ff_error = pull(
        &pair.local,
        PullMode::FastForwardOnly,
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert_eq!(ff_error.kind(), ErrorKind::NotFastForward);

    fs::write(pair.local.join("dirty.txt"), "uncommitted\n").expect("dirty file");
    let report = pull_with_autostash(
        &pair.local,
        PullMode::FastForwardOrMerge,
        &CancelToken::new(),
        &mut |_| {},
    )
    .expect("pull with autostash returns conflicts cleanly");
    assert_eq!(report.outcome, PullOutcome::Conflicts);
    assert!(matches!(
        report.stash,
        PullStash::Kept {
            reason: StashKeptReason::PullConflicts,
            ..
        }
    ));
    assert_eq!(
        pair.git_in(&pair.remote.clone(), &["rev-parse", "refs/heads/main"]),
        remote_tip,
        "pull must never push to remote"
    );

    let plan_err = push_plan(&pair.local).unwrap_err();
    assert_eq!(plan_err.kind(), ErrorKind::OperationInProgress);
}
