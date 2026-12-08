mod common;

use std::path::{Path, PathBuf};

use common::Fixture;
use yforge_core::{
    create_tag, delete_remote_tag, delete_tag, delete_tag_everywhere, force_push_tag, move_tag,
    push_tag, CancelToken, ErrorKind, Progress, TagDeletion,
};

fn none() -> impl FnMut(Progress) {
    |_| {}
}

fn with_remote() -> (Fixture, PathBuf, String) {
    let repo = Fixture::init();
    repo.identity();
    let first = repo.commit("a.txt", "one\n", "First");
    repo.commit("a.txt", "two\n", "Second");
    let remote = repo.add_bare_remote("origin.git");
    repo.git(&["push", "-q", "-u", "origin", "main"]);
    (repo, remote, first)
}

fn remote_has(repo: &Fixture, remote: &Path, tag: &str) -> bool {
    !repo.run_in(remote, &["tag", "--list", tag]).is_empty()
}

#[test]
fn a_lightweight_tag_points_at_the_given_commit() {
    let (repo, _, first) = with_remote();

    create_tag(&repo.path, "v0.1", Some(&first), None).unwrap();

    assert_eq!(repo.git(&["rev-parse", "v0.1^{commit}"]), first);
    assert_eq!(repo.git(&["cat-file", "-t", "v0.1"]), "commit");
}

#[test]
fn a_tag_can_start_at_a_full_ref_name() {
    let (repo, _, first) = with_remote();
    repo.git(&["tag", "old", &first]);

    create_tag(&repo.path, "copy", Some("refs/tags/old"), None).unwrap();
    create_tag(&repo.path, "tip", Some("refs/heads/main"), None).unwrap();

    assert_eq!(repo.git(&["rev-parse", "copy^{commit}"]), first);
    assert_eq!(
        repo.git(&["rev-parse", "tip^{commit}"]),
        repo.git(&["rev-parse", "HEAD"])
    );
}

#[test]
fn an_annotated_tag_defaults_to_head_and_stores_its_message() {
    let (repo, _, _) = with_remote();

    create_tag(&repo.path, "v1.0", None, Some("  Release one  ")).unwrap();

    assert_eq!(repo.git(&["cat-file", "-t", "v1.0"]), "tag");
    assert_eq!(
        repo.git(&["rev-parse", "v1.0^{commit}"]),
        repo.git(&["rev-parse", "HEAD"])
    );
    assert_eq!(
        repo.git(&["tag", "--list", "--format=%(contents:subject)", "v1.0"]),
        "Release one"
    );
}

#[test]
fn tag_creation_rejects_bad_input_without_creating_anything() {
    let (repo, _, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();

    for (name, at, message) in [
        ("v1", None, None),
        ("", None, None),
        ("bad name", None, None),
        ("v2", None, Some("  ")),
        ("v3", Some("deadbeef"), None),
        ("v4", Some("not-a-sha"), None),
    ] {
        let error = create_tag(&repo.path, name, at, message).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{name:?}");
    }
    assert_eq!(repo.git(&["tag", "--list"]), "v1");
}

#[test]
fn pushing_a_tag_publishes_only_that_tag() {
    let (repo, remote, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();
    create_tag(&repo.path, "v2", None, None).unwrap();

    push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();

    assert!(remote_has(&repo, &remote, "v1"));
    assert!(!remote_has(&repo, &remote, "v2"));
}

#[test]
fn pushing_needs_a_known_remote_and_an_existing_tag() {
    let (repo, _, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();

    for (remote, tag) in [("elsewhere", "v1"), ("origin", "missing")] {
        let error =
            push_tag(&repo.path, remote, tag, &CancelToken::new(), &mut none()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    }
}

#[test]
fn deleting_a_local_tag_leaves_the_remote_copy() {
    let (repo, remote, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();
    push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();

    delete_tag(&repo.path, "v1").unwrap();

    assert_eq!(repo.git(&["tag", "--list"]), "");
    assert!(remote_has(&repo, &remote, "v1"));
    assert_eq!(
        delete_tag(&repo.path, "v1").unwrap_err().kind(),
        ErrorKind::InvalidRequest
    );
}

#[test]
fn deleting_a_remote_tag_leaves_the_local_copy() {
    let (repo, remote, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();
    push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();

    delete_remote_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();

    assert!(!remote_has(&repo, &remote, "v1"));
    assert_eq!(repo.git(&["tag", "--list"]), "v1");
}

fn pushed_tag(repo: &Fixture, name: &str) {
    create_tag(&repo.path, name, None, None).unwrap();
    push_tag(&repo.path, "origin", name, &CancelToken::new(), &mut none()).unwrap();
}

fn everywhere(
    repo: &Fixture,
    remote: &str,
    name: &str,
) -> Result<TagDeletion, yforge_core::CoreError> {
    delete_tag_everywhere(&repo.path, name, remote, &CancelToken::new(), &mut none())
}

fn refuse_remote_deletions(remote: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let hook = remote.join("hooks").join("pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho 'tags are protected here' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn deleting_everywhere_removes_the_local_tag_and_the_copy_on_origin() {
    let (repo, remote, _) = with_remote();
    pushed_tag(&repo, "v1");

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::Deleted {
            remote: "origin".into()
        }
    );
    assert_eq!(repo.git(&["tag", "--list"]), "");
    assert!(!remote_has(&repo, &remote, "v1"));
}

#[test]
fn deleting_everywhere_removes_only_the_tag_ref_never_a_branch_of_the_same_name() {
    let (repo, remote, _) = with_remote();
    repo.git(&["branch", "v1"]);
    repo.git(&["push", "-q", "origin", "refs/heads/v1:refs/heads/v1"]);
    pushed_tag(&repo, "v1");

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::Deleted {
            remote: "origin".into()
        }
    );
    assert!(!remote_has(&repo, &remote, "v1"));
    assert_eq!(repo.run_in(&remote, &["branch", "--list", "v1"]), "v1");
    assert_eq!(repo.git(&["branch", "--list", "v1"]), "v1");
}

#[test]
fn deleting_everywhere_reports_a_missing_origin_after_deleting_the_local_tag() {
    let repo = Fixture::init();
    repo.identity();
    repo.commit("a.txt", "one\n", "First");
    repo.add_bare_remote("backup.git");
    repo.git(&["remote", "rename", "origin", "backup"]);
    create_tag(&repo.path, "v1", None, None).unwrap();

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::NoRemote {
            remote: "origin".into()
        }
    );
    assert_eq!(repo.git(&["tag", "--list"]), "");
}

#[test]
fn deleting_everywhere_reports_a_tag_that_origin_never_had() {
    let (repo, remote, _) = with_remote();
    create_tag(&repo.path, "v1", None, None).unwrap();

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::AbsentOnRemote {
            remote: "origin".into()
        }
    );
    assert_eq!(repo.git(&["tag", "--list"]), "");
    assert!(!remote_has(&repo, &remote, "v1"));
}

#[test]
fn deleting_everywhere_reports_partial_success_when_origin_rejects_the_deletion() {
    let (repo, remote, _) = with_remote();
    pushed_tag(&repo, "v1");
    refuse_remote_deletions(&remote);

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    let TagDeletion::RemoteFailed {
        remote: name,
        reason,
    } = outcome
    else {
        panic!("expected a partial outcome, got {outcome:?}");
    };
    assert_eq!(name, "origin");
    assert!(reason.contains("rejected"), "{reason}");
    assert_eq!(repo.git(&["tag", "--list"]), "");
    assert!(remote_has(&repo, &remote, "v1"));
}

#[test]
fn deleting_everywhere_refuses_an_unknown_tag_before_touching_origin() {
    let (repo, remote, _) = with_remote();
    repo.run_in(&remote, &["tag", "ghost", "main"]);

    let error = everywhere(&repo, "origin", "ghost").unwrap_err();

    assert_eq!(error.kind(), ErrorKind::InvalidRequest);
    assert!(remote_has(&repo, &remote, "ghost"));
}

fn with_separate_push_destination() -> (Fixture, PathBuf, PathBuf) {
    let (repo, fetch_side, _) = with_remote();
    let push_side = repo.sibling("push.git");
    repo.run_in(
        repo.path.parent().unwrap(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            push_side.to_str().unwrap(),
        ],
    );
    repo.git(&[
        "config",
        "remote.origin.pushurl",
        push_side.to_str().unwrap(),
    ]);
    (repo, fetch_side, push_side)
}

#[test]
fn deleting_everywhere_looks_for_the_tag_where_the_deletion_is_pushed() {
    let (repo, fetch_side, push_side) = with_separate_push_destination();
    pushed_tag(&repo, "v1");
    assert!(remote_has(&repo, &push_side, "v1"));
    assert!(!remote_has(&repo, &fetch_side, "v1"));

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::Deleted {
            remote: "origin".into()
        }
    );
    assert!(!remote_has(&repo, &push_side, "v1"));
    assert_eq!(repo.git(&["tag", "--list"]), "");
}

#[test]
fn deleting_everywhere_reports_absence_at_the_push_destination_not_the_fetch_url() {
    let (repo, fetch_side, push_side) = with_separate_push_destination();
    create_tag(&repo.path, "v1", None, None).unwrap();
    repo.git(&[
        "push",
        "-q",
        fetch_side.to_str().unwrap(),
        "refs/tags/v1:refs/tags/v1",
    ]);

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::AbsentOnRemote {
            remote: "origin".into()
        }
    );
    assert!(!remote_has(&repo, &push_side, "v1"));
    assert!(remote_has(&repo, &fetch_side, "v1"));
    assert_eq!(repo.git(&["tag", "--list"]), "");
}

fn with_two_push_destinations() -> (Fixture, PathBuf, PathBuf) {
    let (repo, _, _) = with_remote();
    let bare = |name: &str| {
        let path = repo.sibling(name);
        repo.run_in(
            repo.path.parent().unwrap(),
            &["init", "-q", "--bare", "-b", "main", path.to_str().unwrap()],
        );
        path
    };
    let (first, second) = (bare("push-one.git"), bare("push-two.git"));
    repo.git(&[
        "config",
        "--add",
        "remote.origin.pushurl",
        first.to_str().unwrap(),
    ]);
    repo.git(&[
        "config",
        "--add",
        "remote.origin.pushurl",
        second.to_str().unwrap(),
    ]);
    (repo, first, second)
}

#[test]
fn deleting_everywhere_finds_a_tag_that_exists_only_at_a_later_push_destination() {
    let (repo, first, second) = with_two_push_destinations();
    create_tag(&repo.path, "v1", None, None).unwrap();
    repo.git(&[
        "push",
        "-q",
        second.to_str().unwrap(),
        "refs/tags/v1:refs/tags/v1",
    ]);
    repo.git(&["branch", "v1"]);
    repo.git(&[
        "push",
        "-q",
        second.to_str().unwrap(),
        "refs/heads/v1:refs/heads/v1",
    ]);
    assert!(!remote_has(&repo, &first, "v1"));
    assert!(remote_has(&repo, &second, "v1"));

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::Deleted {
            remote: "origin".into()
        }
    );
    assert!(!remote_has(&repo, &second, "v1"));
    assert_eq!(repo.run_in(&second, &["branch", "--list", "v1"]), "v1");
    assert_eq!(repo.git(&["tag", "--list"]), "");
}

#[test]
fn deleting_everywhere_reports_absence_only_when_no_push_destination_has_the_tag() {
    let (repo, first, second) = with_two_push_destinations();
    create_tag(&repo.path, "v1", None, None).unwrap();

    let outcome = everywhere(&repo, "origin", "v1").unwrap();

    assert_eq!(
        outcome,
        TagDeletion::AbsentOnRemote {
            remote: "origin".into()
        }
    );
    assert!(!remote_has(&repo, &first, "v1") && !remote_has(&repo, &second, "v1"));
    assert_eq!(repo.git(&["tag", "--list"]), "");
}

#[test]
fn moves_a_lightweight_tag_locally_and_leaves_its_remote_copy_alone() {
    let (repo, remote, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&repo.path, "v1", Some(&first), None).unwrap();
    repo.git(&["push", "origin", "refs/tags/v1"]);

    move_tag(&repo.path, "v1", &first, &first, &second).unwrap();

    assert_eq!(repo.git(&["cat-file", "-t", "refs/tags/v1"]), "commit");
    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1"]), second);
    assert_eq!(repo.run_in(&remote, &["rev-parse", "refs/tags/v1"]), first);
}

#[test]
fn force_pushing_a_moved_tag_retags_the_remote_where_a_plain_push_is_refused() {
    let (repo, remote, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&repo.path, "v1", Some(&first), None).unwrap();
    push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();
    move_tag(&repo.path, "v1", &first, &first, &second).unwrap();

    let refused = push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none());
    assert!(refused.is_err());
    assert_eq!(repo.run_in(&remote, &["rev-parse", "refs/tags/v1"]), first);

    force_push_tag(&repo.path, "origin", "v1", &CancelToken::new(), &mut none()).unwrap();

    assert_eq!(repo.run_in(&remote, &["rev-parse", "refs/tags/v1"]), second);
}

#[test]
fn force_pushing_needs_a_known_remote_and_an_existing_tag() {
    let (repo, remote, first) = with_remote();
    create_tag(&repo.path, "v1", Some(&first), None).unwrap();

    for (name, tag) in [("nowhere", "v1"), ("origin", "missing")] {
        let error =
            force_push_tag(&repo.path, name, tag, &CancelToken::new(), &mut none()).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidRequest, "{name} {tag}");
    }
    assert!(!remote_has(&repo, &remote, "v1"));
}

#[test]
fn an_unsigned_annotation_and_tagger_survive_the_move() {
    let (repo, _, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&repo.path, "v1", Some(&first), Some("Release\n\nDetails")).unwrap();
    let old_oid = repo.git(&["rev-parse", "refs/tags/v1"]);
    let old_body = repo.git(&["cat-file", "tag", &old_oid]);

    move_tag(&repo.path, "v1", &old_oid, &first, &first).unwrap();
    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1"]), old_oid);
    move_tag(&repo.path, "v1", &old_oid, &first, &second).unwrap();

    let new_body = repo.git(&["cat-file", "tag", "refs/tags/v1"]);
    assert_eq!(
        new_body,
        old_body.replacen(&format!("object {first}"), &format!("object {second}"), 1)
    );
    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1^{commit}"]), second);
}

#[test]
fn a_replaced_annotation_at_the_same_commit_is_still_stale() {
    let (repo, _, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&repo.path, "v1", Some(&first), Some("Original")).unwrap();
    let old_oid = repo.git(&["rev-parse", "refs/tags/v1"]);
    repo.git(&["tag", "-fa", "v1", "-m", "Replaced", &first]);
    let replacement = repo.git(&["rev-parse", "refs/tags/v1"]);

    let error = move_tag(&repo.path, "v1", &old_oid, &first, &second).unwrap_err();

    assert!(error.to_string().contains("changed"));
    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1"]), replacement);
}

#[test]
fn a_signed_annotation_is_refused_without_rewriting_it() {
    let (repo, _, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    let key = repo.path.join(".git/test-signing-key");
    assert!(std::process::Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&key)
        .status()
        .unwrap()
        .success());
    repo.git(&[
        "-c",
        "gpg.format=ssh",
        "-c",
        &format!("user.signingkey={}", key.display()),
        "tag",
        "-s",
        "v1",
        "-m",
        "Signed release",
        &first,
    ]);
    let signed = repo.git(&["rev-parse", "refs/tags/v1"]);
    assert!(repo
        .git(&["cat-file", "tag", &signed])
        .contains("BEGIN SSH SIGNATURE"));

    let error = move_tag(&repo.path, "v1", &signed, &first, &second).unwrap_err();

    assert!(error.to_string().contains("invalidate its signature"));
    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1"]), signed);
}

#[test]
fn invalid_targets_and_git_ref_lock_failures_keep_the_tag_in_place() {
    let (repo, _, first) = with_remote();
    let second = repo.git(&["rev-parse", "HEAD"]);
    create_tag(&repo.path, "v1", Some(&first), None).unwrap();
    let tree = repo.git(&["rev-parse", "HEAD^{tree}"]);

    let error = move_tag(&repo.path, "v1", &first, &first, &tree).unwrap_err();
    assert!(error.to_string().contains("onto a commit"));
    let lock = repo.path.join(".git/refs/tags/v1.lock");
    std::fs::write(lock, "").unwrap();
    assert!(move_tag(&repo.path, "v1", &first, &first, &second).is_err());

    assert_eq!(repo.git(&["rev-parse", "refs/tags/v1"]), first);
}
