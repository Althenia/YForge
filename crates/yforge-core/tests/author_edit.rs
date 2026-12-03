mod common;

use std::process::Command;

use common::Fixture;
use yforge_core::{author_edit_apply, author_edit_preview};

fn chain() -> (Fixture, Vec<String>) {
    let repo = Fixture::init();
    let shas = ["A", "B", "C", "D"]
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            repo.git(&["config", "user.name", name]);
            repo.git(&["config", "user.email", &format!("{name}@example.test")]);
            repo.write("file", name);
            repo.git(&["add", "file"]);
            repo.git(&[
                "commit",
                "-q",
                "-m",
                &format!("Commit {name}\n\nMessage body {name}"),
                "--date",
                &format!("2000-01-0{} 01:25:00 +0545", index + 1),
            ]);
            repo.git(&["rev-parse", "HEAD"])
        })
        .collect();
    (repo, shas)
}

fn refs(repo: &Fixture) -> String {
    repo.git(&["for-each-ref", "--format=%(refname) %(objectname)"])
}

#[test]
fn selected_author_edits_preserve_raw_metadata_and_linear_parents() {
    for chosen in [&[3][..], &[1][..], &[0, 2][..]] {
        let (repo, shas) = chain();
        let selected: Vec<_> = chosen.iter().map(|&index| shas[index].clone()).collect();
        repo.git(&["branch", "unrelated", &shas[0]]);
        if chosen.contains(&0) {
            repo.git(&["branch", "-D", "unrelated"]);
        }
        let before = refs(&repo);
        let plan = author_edit_preview(&repo.path, &selected).unwrap();
        assert_eq!(refs(&repo), before, "preview is read-only");
        assert_eq!(plan.tip, shas[3]);
        assert_eq!(plan.branch, "refs/heads/main");
        assert_eq!(plan.descendants.len(), 4 - chosen[0] - chosen.len());

        let result =
            author_edit_apply(&repo.path, &plan, "New Author", "new@example.test").unwrap();
        assert_eq!(repo.git(&["rev-parse", &result.recovery_ref]), shas[3]);
        assert_eq!(repo.git(&["rev-parse", "HEAD"]), result.tip);
        let ids = repo.git(&["rev-list", "--reverse", "HEAD"]);
        let ids: Vec<_> = ids.lines().collect();
        assert_eq!(ids.len(), shas.len());
        for (index, (old, new)) in shas.iter().zip(ids.iter()).enumerate() {
            if index < chosen[0] {
                assert_eq!(old, new);
            } else {
                assert_ne!(old, new);
            }
            let original = repo.git(&["cat-file", "commit", old]);
            let mut expected = original.clone();
            if index > 0 {
                expected = expected.replacen(
                    &format!("parent {}", shas[index - 1]),
                    &format!("parent {}", ids[index - 1]),
                    1,
                );
            }
            if chosen.contains(&index) {
                let original_author = original
                    .lines()
                    .find(|line| line.starts_with("author "))
                    .unwrap();
                let (_, timestamp) = original_author.rsplit_once("> ").unwrap();
                expected = expected.replacen(
                    original_author,
                    &format!("author New Author <new@example.test> {timestamp}"),
                    1,
                );
            }
            assert_eq!(repo.git(&["cat-file", "commit", new]), expected);
        }
        assert!(repo.git(&["status", "--porcelain"]).is_empty());
        if !chosen.contains(&0) {
            assert_eq!(repo.git(&["rev-parse", "unrelated"]), shas[0]);
        }
    }
}

#[test]
fn refuses_invalid_identity_and_dirty_or_drifted_state_without_ref_updates() {
    let (repo, shas) = chain();
    let plan = author_edit_preview(&repo.path, &shas[1..2]).unwrap();
    let before = refs(&repo);
    for (name, email) in [("", "a@b"), ("a<", "a@b"), ("a", "invalid"), ("a", "a@b@c")] {
        assert!(author_edit_apply(&repo.path, &plan, name, email).is_err());
        assert_eq!(refs(&repo), before);
    }
    repo.write("untracked", "keep");
    assert!(author_edit_apply(&repo.path, &plan, "New", "a@b")
        .unwrap_err()
        .to_string()
        .contains("Clean the worktree"));
    assert_eq!(refs(&repo), before);
    assert_eq!(
        std::fs::read_to_string(repo.path.join("untracked")).unwrap(),
        "keep"
    );
    std::fs::remove_file(repo.path.join("untracked")).unwrap();
    repo.git(&["commit", "--allow-empty", "-qm", "Concurrent tip"]);
    let changed = refs(&repo);
    assert!(author_edit_apply(&repo.path, &plan, "New", "a@b")
        .unwrap_err()
        .to_string()
        .contains("tip changed"));
    assert_eq!(refs(&repo), changed);
}

#[test]
fn refuses_sharing_signature_merges_and_active_operations_without_ref_updates() {
    let (repo, shas) = chain();
    let protected = &shas[3..];
    let remote = repo.add_bare_remote("origin.git");
    repo.git(&["push", "-q", "-u", "origin", "main"]);
    let before = refs(&repo);
    let remote_before = repo.run_in(&remote, &["show-ref"]);
    assert!(author_edit_preview(&repo.path, protected)
        .unwrap_err()
        .to_string()
        .contains("refs/remotes/origin/main"));
    assert_eq!(refs(&repo), before);
    assert_eq!(repo.run_in(&remote, &["show-ref"]), remote_before);

    repo.git(&["checkout", "-qb", "side", &shas[2]]);
    repo.git(&["commit", "-qm", "Side", "--allow-empty"]);
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["merge", "--no-ff", "--no-commit", "side"]);
    let before = refs(&repo);
    assert!(author_edit_preview(&repo.path, protected)
        .unwrap_err()
        .to_string()
        .contains("in progress"));
    assert_eq!(refs(&repo), before);
    repo.git(&["commit", "-qm", "Merge"]);
    let before = refs(&repo);
    let merge = repo.git(&["rev-parse", "HEAD"]);
    assert!(author_edit_preview(&repo.path, &[merge])
        .unwrap_err()
        .to_string()
        .contains("is a merge"));
    assert_eq!(refs(&repo), before);

    let key = tempfile::tempdir().unwrap();
    let path = key.path().join("signing_key");
    assert!(Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", "", "-f"])
        .arg(&path)
        .status()
        .unwrap()
        .success());
    repo.git(&[
        "-c",
        "gpg.format=ssh",
        "-c",
        &format!("user.signingkey={}", path.display()),
        "commit",
        "-q",
        "-S",
        "-m",
        "Signed",
        "--allow-empty",
    ]);
    let signed = repo.git(&["rev-parse", "HEAD"]);
    let before = refs(&repo);
    assert!(author_edit_preview(&repo.path, &[signed])
        .unwrap_err()
        .to_string()
        .contains("signature"));
    assert_eq!(refs(&repo), before);
}

#[test]
fn concurrent_rewrites_from_the_same_preview_only_move_the_branch_once() {
    let (repo, shas) = chain();
    let plan = author_edit_preview(&repo.path, &shas[1..2]).unwrap();
    let outcomes = std::thread::scope(|scope| {
        let first =
            scope.spawn(|| author_edit_apply(&repo.path, &plan, "First editor", "first@local"));
        let second =
            scope.spawn(|| author_edit_apply(&repo.path, &plan, "Second editor", "second@local"));
        [first.join().unwrap(), second.join().unwrap()]
    });
    let successes: Vec<_> = outcomes
        .iter()
        .filter_map(|result| result.as_ref().ok())
        .collect();
    assert_eq!(successes.len(), 1);
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), successes[0].tip);
    assert_eq!(
        repo.git(&[
            "for-each-ref",
            "--format=%(objectname)",
            "refs/yforge/recovery"
        ]),
        plan.tip
    );
}
