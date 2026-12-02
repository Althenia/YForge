mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use common::Fixture;
use yforge_core::{
    delete_remote_branch, fetch, incoming_commits, publish, pull, pull_autostash, push, push_force,
    push_plan, push_to, remote_branch_sha, repo_snapshot, CancelToken, ErrorKind, Head, Operation,
    Progress, PullMode, PullOutcome, PullStash, StashKeptReason,
};

struct Pair {
    repo: Fixture,
    remote: PathBuf,
    other: PathBuf,
}

fn pair() -> Pair {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");
    let remote = repo.add_bare_remote("origin.git");
    repo.git(&["push", "-q", "-u", "origin", "main"]);
    let other = repo.clone_of(&remote, "other");
    Pair {
        repo,
        remote,
        other,
    }
}

fn no_progress() -> impl FnMut(Progress) {
    |_| {}
}

fn remote_head(pair: &Pair, branch: &str) -> String {
    pair.repo.run_in(
        &pair.remote,
        &["rev-parse", &format!("refs/heads/{branch}")],
    )
}

fn fetch_now(pair: &Pair) {
    fetch(
        &pair.repo.path,
        false,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();
}

#[test]
fn fetch_updates_remote_tracking_refs_reports_progress_and_records_freshness() {
    let pair = pair();
    let pushed = pair
        .repo
        .commit_in(&pair.other, "b.txt", "b\n", "Remote work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    assert_eq!(repo_snapshot(&pair.repo.path).unwrap().last_fetch, None);
    let mut events = Vec::new();

    fetch(
        &pair.repo.path,
        false,
        &CancelToken::new(),
        &mut |progress| events.push(progress),
    )
    .unwrap();

    assert_eq!(pair.repo.git(&["rev-parse", "origin/main"]), pushed);
    assert!(events.iter().any(|event| event.phase == "Fetching origin"));
    assert!(
        events
            .iter()
            .any(|event| event.percent.is_some_and(|percent| percent <= 100)),
        "{events:?}"
    );
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert!(snapshot.last_fetch.is_some());
    assert_eq!(snapshot.upstream.unwrap().ahead_behind.unwrap().behind, 1);
}

#[test]
fn fetch_prunes_deleted_remote_branches_only_when_asked() {
    let pair = pair();
    pair.repo
        .run_in(&pair.other, &["push", "-q", "origin", "main:gone"]);
    fetch_now(&pair);
    assert!(pair.repo.git(&["branch", "-r"]).contains("origin/gone"));
    pair.repo
        .run_in(&pair.other, &["push", "-q", "origin", "--delete", "gone"]);

    fetch_now(&pair);
    assert!(pair.repo.git(&["branch", "-r"]).contains("origin/gone"));
    fetch(
        &pair.repo.path,
        true,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();
    assert!(!pair.repo.git(&["branch", "-r"]).contains("origin/gone"));
}

#[test]
fn fetch_without_remotes_is_an_invalid_request() {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");

    let error = fetch(&repo.path, false, &CancelToken::new(), &mut no_progress()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn a_fetch_that_fails_on_a_later_remote_keeps_the_time_and_record_of_the_last_fetch() {
    let pair = pair();
    let missing = pair.repo.sibling("missing.git");
    pair.repo
        .git(&["remote", "add", "zeta", missing.to_str().unwrap()]);
    let fetch_head = pair.repo.path.join(".git/FETCH_HEAD");
    let earlier = "1111111111111111111111111111111111111111\t\tbranch 'main' of example\n";
    std::fs::write(&fetch_head, earlier).unwrap();
    std::fs::File::options()
        .write(true)
        .open(&fetch_head)
        .unwrap()
        .set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000))
        .unwrap();

    let error = fetch(
        &pair.repo.path,
        false,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::GitFailed, "{error:?}");
    assert_eq!(std::fs::read_to_string(&fetch_head).unwrap(), earlier);
    assert_eq!(
        repo_snapshot(&pair.repo.path).unwrap().last_fetch,
        Some(1_700_000_000)
    );
}

#[test]
fn pull_fast_forwards_and_reports_up_to_date() {
    let pair = pair();
    let pushed = pair
        .repo
        .commit_in(&pair.other, "b.txt", "b\n", "Remote work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);

    for expected in [PullOutcome::Updated, PullOutcome::UpToDate] {
        let outcome = pull(
            &pair.repo.path,
            PullMode::FastForwardOnly,
            &CancelToken::new(),
            &mut no_progress(),
        )
        .unwrap();
        assert_eq!(outcome, expected);
    }
    assert_eq!(pair.repo.git(&["rev-parse", "HEAD"]), pushed);
}

fn diverge(pair: &Pair, local_file: &str, remote_file: &str) {
    pair.repo
        .commit_in(&pair.other, remote_file, "remote\n", "Remote work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    pair.repo.commit(local_file, "local\n", "Local work");
}

#[test]
fn fast_forward_only_pull_refuses_a_diverged_branch() {
    let pair = pair();
    diverge(&pair, "local.txt", "remote.txt");
    let before = pair.repo.git(&["rev-parse", "HEAD"]);

    let error = pull(
        &pair.repo.path,
        PullMode::FastForwardOnly,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::NotFastForward);
    assert_eq!(pair.repo.git(&["rev-parse", "HEAD"]), before);
    assert!(repo_snapshot(&pair.repo.path).unwrap().operation.is_none());
}

#[test]
fn merge_pull_creates_a_merge_commit_for_a_diverged_branch() {
    let pair = pair();
    diverge(&pair, "local.txt", "remote.txt");

    let outcome = pull(
        &pair.repo.path,
        PullMode::FastForwardOrMerge,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(outcome, PullOutcome::Updated);
    assert_eq!(
        pair.repo
            .git(&["rev-list", "--parents", "-n", "1", "HEAD"])
            .split(' ')
            .count(),
        3
    );
    assert_eq!(
        (pair.repo.read("local.txt"), pair.repo.read("remote.txt")),
        ("local\n".into(), "remote\n".into())
    );
}

#[test]
fn rebase_pull_replays_local_commits_on_top_of_the_upstream() {
    let pair = pair();
    diverge(&pair, "local.txt", "remote.txt");

    let outcome = pull(
        &pair.repo.path,
        PullMode::Rebase,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(outcome, PullOutcome::Updated);
    assert_eq!(
        pair.repo
            .git(&["rev-list", "--parents", "-n", "1", "HEAD"])
            .split(' ')
            .count(),
        2
    );
    assert_eq!(
        pair.repo.git(&["log", "-2", "--format=%s"]),
        "Local work\nRemote work"
    );
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert!(snapshot.operation.is_none());
    assert_eq!(snapshot.upstream.unwrap().ahead_behind.unwrap().ahead, 1);
}

#[test]
fn a_conflicting_merge_pull_lands_in_the_merge_state() {
    let pair = pair();
    diverge(&pair, "a.txt", "a.txt");

    let outcome = pull(
        &pair.repo.path,
        PullMode::FastForwardOrMerge,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(outcome, PullOutcome::Conflicts);
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert_eq!(snapshot.operation, Some(Operation::Merge));
    assert_eq!(snapshot.counts.conflicted, 1);
    assert_eq!(
        snapshot.operation_detail.unwrap().incoming.as_deref(),
        Some("origin/main")
    );
}

#[test]
fn a_conflicting_rebase_pull_lands_in_the_rebase_state() {
    let pair = pair();
    diverge(&pair, "a.txt", "a.txt");

    let outcome = pull(
        &pair.repo.path,
        PullMode::Rebase,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(outcome, PullOutcome::Conflicts);
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert_eq!(snapshot.operation, Some(Operation::Rebase));
    assert_eq!(snapshot.counts.conflicted, 1);
    assert!(matches!(snapshot.head, Head::Detached { .. }));
}

#[test]
fn pull_needs_a_branch_with_an_upstream() {
    let pair = pair();
    pair.repo.git(&["switch", "-q", "-c", "local-only"]);

    let error = pull(
        &pair.repo.path,
        PullMode::FastForwardOrMerge,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);

    pair.repo.git(&["checkout", "-q", "--detach"]);
    let error = pull(
        &pair.repo.path,
        PullMode::FastForwardOrMerge,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn push_creates_the_remote_branch_and_sets_the_upstream_on_first_push() {
    let pair = pair();
    pair.repo.git(&["switch", "-q", "-c", "feature/new"]);
    let sha = pair.repo.commit("f.txt", "f\n", "Feature");
    let mut events = Vec::new();

    push(&pair.repo.path, &CancelToken::new(), &mut |progress| {
        events.push(progress)
    })
    .unwrap();

    assert_eq!(remote_head(&pair, "feature/new"), sha);
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert_eq!(snapshot.upstream.unwrap().name, "origin/feature/new");
    assert!(
        events.iter().any(|event| event.percent.is_some()),
        "{events:?}"
    );
}

#[test]
fn push_sends_new_commits_to_the_tracked_branch() {
    let pair = pair();
    let sha = pair.repo.commit("b.txt", "b\n", "Local work");

    push(&pair.repo.path, &CancelToken::new(), &mut no_progress()).unwrap();

    assert_eq!(remote_head(&pair, "main"), sha);
    assert_eq!(
        repo_snapshot(&pair.repo.path)
            .unwrap()
            .upstream
            .unwrap()
            .ahead_behind
            .unwrap()
            .ahead,
        0
    );
}

#[test]
fn push_rejected_as_non_fast_forward_is_a_typed_error() {
    let pair = pair();
    diverge(&pair, "local.txt", "remote.txt");
    let remote_before = remote_head(&pair, "main");

    let error = push(&pair.repo.path, &CancelToken::new(), &mut no_progress()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::PushRejected);
    assert_eq!(remote_head(&pair, "main"), remote_before);
}

fn rewrite(pair: &Pair) -> String {
    pair.repo.commit("b.txt", "first\n", "Original work");
    pair.repo.git(&["push", "-q"]);
    pair.repo.write("b.txt", "rewritten\n");
    pair.repo.git(&["add", "b.txt"]);
    pair.repo
        .git(&["commit", "-q", "--amend", "-m", "Rewritten work"]);
    pair.repo.git(&["rev-parse", "HEAD"])
}

#[test]
fn a_force_push_plan_lists_the_remote_commits_that_would_be_replaced() {
    let pair = pair();
    let remote_tip = pair.repo.commit("b.txt", "first\n", "Original work");
    pair.repo.git(&["push", "-q"]);
    pair.repo
        .git(&["commit", "-q", "--amend", "-m", "Rewritten work"]);

    let plan = push_plan(&pair.repo.path).unwrap();

    assert_eq!(plan.upstream, "origin/main");
    assert_eq!(plan.lease.remote, "origin");
    assert_eq!(plan.lease.branch, "main");
    assert_eq!(plan.lease.remote_ref, "refs/heads/main");
    assert_eq!(plan.lease.expected_sha, remote_tip);
    assert_eq!(plan.replaced.count, 1);
    assert_eq!(plan.replaced.commits[0].sha, remote_tip);
    assert_eq!(plan.replaced.commits[0].summary, "Original work");
}

#[test]
fn a_force_push_plan_lists_at_most_twenty_replaced_commits_and_counts_them_all() {
    let pair = pair();
    for number in 0..25 {
        pair.repo
            .commit("b.txt", &format!("{number}\n"), &format!("Remote {number}"));
    }
    pair.repo.git(&["push", "-q"]);
    pair.repo.git(&["reset", "-q", "--hard", "HEAD~25"]);
    pair.repo.commit("c.txt", "mine\n", "Local work");

    let plan = push_plan(&pair.repo.path).unwrap();

    assert_eq!(plan.replaced.commits.len(), 20);
    assert_eq!(plan.replaced.count, 25);
}

#[test]
fn a_force_push_plan_needs_remote_commits_to_replace() {
    let pair = pair();
    pair.repo.commit("b.txt", "b\n", "Local work");

    let error = push_plan(&pair.repo.path).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
}

#[test]
fn force_with_lease_replaces_the_remote_branch_after_a_rewrite() {
    let pair = pair();
    let rewritten = rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    assert_eq!(
        push(&pair.repo.path, &CancelToken::new(), &mut no_progress())
            .unwrap_err()
            .kind(),
        ErrorKind::PushRejected
    );

    push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(remote_head(&pair, "main"), rewritten);
}

#[test]
fn force_with_lease_can_move_a_behind_only_upstream_without_pushing_tags() {
    let pair = pair();
    let local = pair.repo.git(&["rev-parse", "HEAD"]);
    let remote = pair
        .repo
        .commit_in(&pair.other, "behind.txt", "b", "Remote-only change");
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    pair.repo.git(&["fetch", "-q"]);
    pair.repo.git(&["tag", "-am", "Local tag", "local-only"]);

    let plan = push_plan(&pair.repo.path).unwrap();
    assert_eq!(plan.lease.local_sha, local);
    assert_eq!(plan.lease.expected_sha, remote);
    assert_eq!(plan.replaced.count, 1);
    assert_eq!(
        push(&pair.repo.path, &CancelToken::new(), &mut no_progress())
            .unwrap_err()
            .kind(),
        ErrorKind::PushRejected
    );
    assert_eq!(remote_head(&pair, "main"), remote);
    pair.repo.git(&["config", "push.followTags", "true"]);
    push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();
    assert_eq!(remote_head(&pair, "main"), local);
    assert!(pair
        .repo
        .run_in(&pair.remote, &["tag", "--list"])
        .is_empty());
}

#[test]
fn force_with_lease_rejects_a_local_tip_that_changed_after_review() {
    let pair = pair();
    let rewritten = rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    assert_eq!(plan.lease.local_sha, rewritten);
    pair.repo
        .commit("later.txt", "later", "Different local tip");

    let error = push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();
    assert!(error.to_string().contains("local branch tip changed"));
    assert_eq!(remote_head(&pair, "main"), plan.lease.expected_sha);
}

#[test]
fn force_with_lease_respects_the_server_rejecting_non_fast_forwards() {
    let pair = pair();
    rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    pair.repo.run_in(
        &pair.remote,
        &["config", "receive.denyNonFastForwards", "true"],
    );

    pair.repo.run_in(
        &pair.remote,
        &[
            "update-ref",
            "refs/heads/unrelated",
            &plan.lease.expected_sha,
        ],
    );
    pair.repo.run_in(
        &pair.remote,
        &[
            "update-ref",
            "refs/tags/unrelated",
            &plan.lease.expected_sha,
        ],
    );
    let refs = || {
        pair.repo.run_in(
            &pair.remote,
            &["for-each-ref", "--format=%(refname) %(objectname)"],
        )
    };
    let before = refs();

    let error = push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();
    assert_eq!(error.kind(), ErrorKind::PushRejected);
    assert_eq!(refs(), before);
}

#[test]
fn force_with_lease_is_rejected_when_the_remote_moved_after_the_plan() {
    let pair = pair();
    rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    pair.repo
        .run_in(&pair.other, &["pull", "-q", "--no-rebase"]);
    let moved = pair
        .repo
        .commit_in(&pair.other, "c.txt", "c\n", "Someone else's work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);

    // A background fetch may update tracking, but cannot replace the reviewed OID.
    pair.repo.git(&["fetch", "-q"]);
    assert_eq!(pair.repo.git(&["rev-parse", "@{upstream}"]), moved);

    let error = push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::PushRejected);
    assert_eq!(remote_head(&pair, "main"), moved);
}

#[test]
fn force_with_lease_reports_no_update_if_the_remote_already_has_the_reviewed_tip() {
    let pair = pair();
    let rewritten = rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    pair.repo
        .git(&["push", "-q", "origin", "+HEAD:refs/heads/main"]);

    let error = push_force(
        &pair.repo.path,
        &plan.lease,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert!(error.to_string().contains("Nothing was replaced"));
    assert_eq!(remote_head(&pair, "main"), rewritten);
}

#[test]
fn force_with_lease_validates_the_lease_before_running_git() {
    let pair = pair();
    rewrite(&pair);
    let plan = push_plan(&pair.repo.path).unwrap();
    let cases = [
        yforge_core::ForceLease {
            remote: "elsewhere".into(),
            ..plan.lease.clone()
        },
        yforge_core::ForceLease {
            branch: "ghost".into(),
            ..plan.lease.clone()
        },
        yforge_core::ForceLease {
            remote_ref: "refs/tags/v1".into(),
            ..plan.lease.clone()
        },
        yforge_core::ForceLease {
            expected_sha: "--force".into(),
            ..plan.lease.clone()
        },
    ];
    for lease in cases {
        let error = push_force(
            &pair.repo.path,
            &lease,
            &CancelToken::new(),
            &mut no_progress(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{lease:?}");
    }
}

#[test]
fn a_cancelled_token_stops_the_operation_before_it_changes_anything() {
    let pair = pair();
    let pushed = pair
        .repo
        .commit_in(&pair.other, "b.txt", "b\n", "Remote work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    let cancel = CancelToken::new();
    cancel.cancel();

    let error = fetch(&pair.repo.path, false, &cancel, &mut no_progress()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert_ne!(pair.repo.git(&["rev-parse", "origin/main"]), pushed);
}

#[cfg(unix)]
#[test]
fn cancelling_a_running_fetch_kills_it_and_returns_promptly() {
    use std::os::unix::fs::PermissionsExt;

    let pair = pair();
    let script = pair.repo.sibling("slow-upload-pack.sh");
    std::fs::write(&script, "#!/bin/sh\nsleep 5\nexec git-upload-pack \"$@\"\n").unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    pair.repo.git(&[
        "config",
        "remote.origin.uploadpack",
        script.to_str().unwrap(),
    ]);
    let cancel = CancelToken::new();
    let stopper = cancel.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(400));
        stopper.cancel();
    });
    let started = Instant::now();

    let error = fetch(&pair.repo.path, false, &cancel, &mut no_progress()).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::Cancelled);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "{:?}",
        started.elapsed()
    );
}

fn unauthorized_server() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut buffer = [0_u8; 4096];
            let _ = stream.read(&mut buffer);
            let _ = stream.write_all(
                b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    port
}

fn point_origin_at(repo: &Fixture, url: &str) {
    repo.git(&["remote", "set-url", "origin", url]);
}

#[test]
fn a_credential_challenge_maps_to_an_authentication_error_naming_the_remote() {
    let pair = pair();
    let url = format!("http://127.0.0.1:{}/private.git", unauthorized_server());
    point_origin_at(&pair.repo, &url);
    let tokens = || CancelToken::new();

    let fetched = fetch(&pair.repo.path, false, &tokens(), &mut no_progress()).unwrap_err();
    let pulled = pull(
        &pair.repo.path,
        PullMode::FastForwardOrMerge,
        &tokens(),
        &mut no_progress(),
    )
    .unwrap_err();
    pair.repo.commit("b.txt", "b\n", "Local work");
    let pushed = push(&pair.repo.path, &tokens(), &mut no_progress()).unwrap_err();

    for error in [fetched, pulled, pushed] {
        assert_eq!(error.kind(), ErrorKind::AuthFailed, "{error:?}");
        assert_eq!(error.to_string(), "Authentication failed for origin");
    }
}

#[test]
fn an_unreachable_remote_is_a_plain_git_failure_not_an_authentication_error() {
    let pair = pair();
    point_origin_at(&pair.repo, "http://127.0.0.1:1/none.git");

    let error = fetch(
        &pair.repo.path,
        false,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::GitFailed);
}

#[test]
fn an_invalid_remote_path_is_a_plain_git_failure() {
    let pair = pair();
    point_origin_at(
        &pair.repo,
        Path::new("/nonexistent/yforge/remote.git")
            .to_str()
            .unwrap(),
    );

    let error = fetch(
        &pair.repo.path,
        false,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();

    assert_eq!(error.kind(), ErrorKind::GitFailed);
}

fn remote_has(pair: &Pair, branch: &str) -> bool {
    !pair
        .repo
        .run_in(
            &pair.remote,
            &["for-each-ref", &format!("refs/heads/{branch}")],
        )
        .is_empty()
}

#[test]
fn deleting_a_remote_branch_removes_it_from_the_remote_and_its_tracking_ref() {
    let pair = pair();
    pair.repo.git(&["push", "-q", "origin", "main:topic"]);
    assert!(remote_has(&pair, "topic"));
    let recorded = remote_branch_sha(&pair.repo.path, "origin", "topic").unwrap();
    assert_eq!(recorded, Some(pair.repo.git(&["rev-parse", "HEAD"])));

    delete_remote_branch(
        &pair.repo.path,
        "origin",
        "topic",
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert!(!remote_has(&pair, "topic"));
    assert!(remote_has(&pair, "main"));
    assert_eq!(
        remote_branch_sha(&pair.repo.path, "origin", "topic").unwrap(),
        None
    );
}

#[test]
fn deleting_a_remote_branch_needs_a_known_remote_and_a_valid_name() {
    let pair = pair();
    for (remote, name) in [("nowhere", "topic"), ("origin", ""), ("origin", "a..b")] {
        let error = delete_remote_branch(
            &pair.repo.path,
            remote,
            name,
            &CancelToken::new(),
            &mut no_progress(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{remote}/{name}");
    }
}

#[test]
fn push_to_publishes_the_current_branch_under_another_name_and_can_track_it() {
    let pair = pair();
    pair.repo.commit("b.txt", "b\n", "Second");

    push_to(
        &pair.repo.path,
        "origin",
        "review/main",
        false,
        &[],
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(
        remote_head(&pair, "review/main"),
        pair.repo.git(&["rev-parse", "HEAD"])
    );
    assert_eq!(
        pair.repo.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/main"
    );

    push_to(
        &pair.repo.path,
        "origin",
        "review/again",
        true,
        &[],
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(
        pair.repo.git(&["rev-parse", "--abbrev-ref", "@{upstream}"]),
        "origin/review/again"
    );
}

#[test]
fn push_to_reports_a_rejected_update_and_refuses_bad_targets() {
    let pair = pair();
    pair.repo
        .commit_in(&pair.other, "o.txt", "o\n", "Other work");
    pair.repo
        .run_in(&pair.other, &["push", "-q", "origin", "main:shared"]);
    pair.repo.commit("b.txt", "b\n", "Mine");

    let rejected = push_to(
        &pair.repo.path,
        "origin",
        "shared",
        false,
        &[],
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap_err();
    assert_eq!(rejected.kind(), ErrorKind::PushRejected);

    for (remote, name) in [("nowhere", "x"), ("origin", ""), ("origin", "bad name")] {
        let error = push_to(
            &pair.repo.path,
            remote,
            name,
            false,
            &[],
            &CancelToken::new(),
            &mut no_progress(),
        )
        .unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{remote}/{name}");
    }
}

fn autostash_pull(
    pair: &Pair,
    mode: PullMode,
) -> Result<yforge_core::PullReport, yforge_core::CoreError> {
    pull_autostash(
        &pair.repo.path,
        mode,
        &CancelToken::new(),
        &mut no_progress(),
    )
}

fn upstream_commit(pair: &Pair, name: &str, contents: &str, message: &str) {
    pair.repo.commit_in(&pair.other, name, contents, message);
    pair.repo.run_in(&pair.other, &["push", "-q"]);
}

#[test]
fn pulling_a_clean_tree_with_auto_stash_stashes_nothing() {
    let pair = pair();
    upstream_commit(&pair, "b.txt", "b\n", "Upstream");

    let report = autostash_pull(&pair, PullMode::FastForwardOrMerge).unwrap();

    assert_eq!(report.outcome, PullOutcome::Updated);
    assert_eq!(report.stash, PullStash::None);
    assert!(repo_snapshot(&pair.repo.path).unwrap().stashes.is_empty());
}

#[test]
fn a_dirty_tree_is_stashed_around_the_pull_and_always_restored() {
    for mode in [
        PullMode::FastForwardOnly,
        PullMode::FastForwardOrMerge,
        PullMode::Rebase,
    ] {
        let pair = pair();
        upstream_commit(&pair, "b.txt", "b\n", "Upstream");
        pair.repo.write("a.txt", "local edit\n");
        pair.repo.write("scratch.txt", "untracked\n");

        let report = autostash_pull(&pair, mode).unwrap();

        assert_eq!(report.outcome, PullOutcome::Updated, "{mode:?}");
        assert_eq!(report.stash, PullStash::Restored, "{mode:?}");
        assert_eq!(pair.repo.read("b.txt"), "b\n");
        assert_eq!(pair.repo.read("a.txt"), "local edit\n");
        assert_eq!(pair.repo.read("scratch.txt"), "untracked\n");
        assert!(repo_snapshot(&pair.repo.path).unwrap().stashes.is_empty());
    }
}

#[test]
fn a_restore_that_conflicts_keeps_the_changes_in_the_named_stash() {
    let pair = pair();
    upstream_commit(&pair, "a.txt", "upstream\n", "Upstream edit");
    pair.repo.write("a.txt", "local\n");

    let report = autostash_pull(&pair, PullMode::FastForwardOrMerge).unwrap();

    assert_eq!(report.outcome, PullOutcome::Updated);
    let stashes = repo_snapshot(&pair.repo.path).unwrap().stashes;
    assert_eq!(stashes.len(), 1);
    assert_eq!(
        report.stash,
        PullStash::Kept {
            reference: "stash@{0}".to_owned(),
            sha: stashes[0].sha.clone(),
            reason: StashKeptReason::RestoreConflicts,
        }
    );
    assert_eq!(repo_snapshot(&pair.repo.path).unwrap().counts.conflicted, 1);
}

#[test]
fn a_pull_that_stops_on_conflicts_keeps_the_stash_for_later() {
    let pair = pair();
    pair.repo.commit("b.txt", "b\n", "Tracked b");
    pair.repo.git(&["push", "-q"]);
    pair.repo.run_in(&pair.other, &["pull", "-q"]);
    upstream_commit(&pair, "a.txt", "upstream\n", "Upstream edit");
    pair.repo.commit("a.txt", "mine\n", "Local edit");
    pair.repo.write("b.txt", "dirty b\n");

    let report = autostash_pull(&pair, PullMode::FastForwardOrMerge).unwrap();

    assert_eq!(report.outcome, PullOutcome::Conflicts);
    let snapshot = repo_snapshot(&pair.repo.path).unwrap();
    assert_eq!(snapshot.operation, Some(Operation::Merge));
    assert_eq!(snapshot.stashes.len(), 1);
    assert_eq!(
        report.stash,
        PullStash::Kept {
            reference: "stash@{0}".to_owned(),
            sha: snapshot.stashes[0].sha.clone(),
            reason: StashKeptReason::PullConflicts,
        }
    );
    assert_eq!(pair.repo.read("b.txt"), "b\n");
}

#[test]
fn a_refused_pull_puts_the_stashed_changes_back() {
    let pair = pair();
    upstream_commit(&pair, "b.txt", "b\n", "Upstream");
    pair.repo.commit("c.txt", "c\n", "Local");
    pair.repo.write("a.txt", "local edit\n");

    let error = autostash_pull(&pair, PullMode::FastForwardOnly).unwrap_err();

    assert_eq!(error.kind(), ErrorKind::NotFastForward);
    assert_eq!(pair.repo.read("a.txt"), "local edit\n");
    assert!(repo_snapshot(&pair.repo.path).unwrap().stashes.is_empty());
}

#[test]
fn incoming_commits_lists_every_upstream_commit_the_branch_lacks_until_it_is_pulled() {
    let pair = pair();
    assert!(incoming_commits(&pair.repo.path).unwrap().is_empty());
    let mut expected: Vec<String> = (0..25)
        .map(|index| {
            pair.repo.commit_in(
                &pair.other,
                &format!("remote-{index}.txt"),
                "remote\n",
                &format!("Remote {index}"),
            )
        })
        .collect();
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    fetch_now(&pair);

    let mut incoming = incoming_commits(&pair.repo.path).unwrap();
    incoming.sort();
    expected.sort();
    assert_eq!(incoming, expected);

    pull(
        &pair.repo.path,
        PullMode::FastForwardOnly,
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();
    assert!(incoming_commits(&pair.repo.path).unwrap().is_empty());
}

#[test]
fn incoming_commits_is_empty_without_a_tracked_upstream() {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");
    assert!(incoming_commits(&repo.path).unwrap().is_empty());

    let pair = pair();
    pair.repo
        .commit_in(&pair.other, "b.txt", "b\n", "Remote work");
    pair.repo.run_in(&pair.other, &["push", "-q"]);
    fetch_now(&pair);
    pair.repo.git(&["checkout", "-q", "--detach"]);
    assert!(incoming_commits(&pair.repo.path).unwrap().is_empty());
}

#[test]
fn publish_pushes_a_named_branch_that_is_not_checked_out_and_tracks_it() {
    let pair = pair();
    pair.repo.git(&["branch", "side"]);
    pair.repo.git(&["checkout", "-q", "side"]);
    let tip = pair.repo.commit("side.txt", "side\n", "Side work");
    pair.repo.git(&["checkout", "-q", "main"]);

    publish(
        &pair.repo.path,
        "origin",
        Some("side"),
        &CancelToken::new(),
        &mut no_progress(),
    )
    .unwrap();

    assert_eq!(remote_head(&pair, "side"), tip);
    assert_eq!(
        pair.repo
            .git(&["rev-parse", "--abbrev-ref", "side@{upstream}"])
            .trim(),
        "origin/side"
    );
    assert_eq!(pair.repo.git(&["branch", "--show-current"]).trim(), "main");
}
