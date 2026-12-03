//! Rewrite a linear suffix without replaying changes or regenerating metadata.

use std::collections::HashSet;
use std::ops::Range;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::error::CoreError;
use crate::model::{AuthorEditCommit, AuthorEditPlan, AuthorEditResult};
use crate::{git, operation, repo};

struct Commit {
    sha: String,
    raw: Vec<u8>,
    author: Range<usize>,
    parent: Option<Range<usize>>,
    selected: bool,
}

fn invalid(text: impl Into<String>) -> CoreError {
    CoreError::invalid_request(text)
}

fn branch_tip(root: &Path) -> Result<(String, String), CoreError> {
    operation::require_no_operation(root)?;
    let branch = git::run_allowing(root, &["symbolic-ref", "-q", "HEAD"], &[1])?;
    let branch = branch.trim();
    let name = branch
        .strip_prefix("refs/heads/")
        .ok_or_else(|| invalid("Check out a local branch before editing authors."))?;
    if repo::read_worktrees(root)?
        .iter()
        .any(|entry| !entry.current && entry.branch.as_deref() == Some(name))
    {
        return Err(invalid("This branch is checked out in another worktree."));
    }
    if !git::run(
        root,
        &[
            "--no-optional-locks",
            "status",
            "--porcelain=v1",
            "--untracked-files=normal",
            "--ignore-submodules=none",
        ],
    )?
    .is_empty()
    {
        return Err(invalid("Clean the worktree before editing authors. Commit or stash staged, unstaged, and untracked changes."));
    }
    let tip = git::run(root, &["rev-parse", "--verify", "HEAD^{commit}"])
        .map_err(|_| invalid("The checked-out branch needs a commit before editing authors."))?;
    Ok((branch.to_owned(), tip.trim().to_owned()))
}

fn object(root: &Path, sha: String, selected: bool) -> Result<Commit, CoreError> {
    let raw = git::run_bytes(root, &["--no-replace-objects", "cat-file", "commit", &sha])?;
    let mut parent = None;
    let mut author = None;
    let mut start = 0;
    for line in raw.split_inclusive(|byte| *byte == b'\n') {
        if line == b"\n" {
            break;
        }
        let end = start + line.len() - 1;
        if line.starts_with(b"parent ") && parent.replace(start + 7..end).is_some() {
            return Err(invalid(format!(
                "{} is a merge. Editing authors across merges is unavailable.",
                &sha[..7]
            )));
        }
        if line.starts_with(b"gpgsig ")
            || line.starts_with(b"gpgsig-")
            || line.starts_with(b"mergetag ")
        {
            return Err(invalid(format!(
                "{} contains a signature. Editing this history would invalidate it.",
                &sha[..7]
            )));
        }
        if line.starts_with(b"author ") {
            let delimiter = line.iter().rposition(|byte| *byte == b'>');
            let end = delimiter
                .filter(|end| line.get(end + 1) == Some(&b' '))
                .ok_or_else(|| invalid("A commit has an unreadable author header."))?;
            if author.replace(start + 7..start + end + 1).is_some() {
                return Err(invalid("A commit has multiple author headers."));
            }
        }
        start += line.len();
    }
    let author = author.ok_or_else(|| invalid("A commit has no author header."))?;
    if parent
        .as_ref()
        .is_some_and(|range| range.end > author.start)
    {
        return Err(invalid("A commit has an unsupported header order."));
    }
    Ok(Commit {
        sha,
        raw,
        author,
        parent,
        selected,
    })
}

fn require_private(root: &Path, oldest: &str, branch: &str) -> Result<(), CoreError> {
    let containing = git::run(
        root,
        &[
            "--no-replace-objects",
            "for-each-ref",
            "--format=%(refname)",
            "--contains",
            oldest,
            "refs/remotes",
            "refs/heads",
            "refs/tags",
        ],
    )?;
    if let Some(shared) = containing.lines().find(|reference| *reference != branch) {
        return Err(invalid(format!("History reachable from {shared} would be rewritten. Edit authors only on history unique to this branch.")));
    }
    Ok(())
}

fn load(root: &Path, shas: &[String]) -> Result<(AuthorEditPlan, Vec<Commit>), CoreError> {
    let (branch, tip) = branch_tip(root)?;
    if git::run(root, &["rev-parse", "--is-shallow-repository"])?.trim() == "true" {
        return Err(invalid(
            "Fetch full history before editing authors in a shallow repository.",
        ));
    }
    let grafts = git::run(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "info/grafts",
        ],
    )?;
    let replacements = git::run(
        root,
        &["for-each-ref", "--format=%(refname)", "refs/replace"],
    )?;
    if Path::new(grafts.trim_end()).is_file() || !replacements.is_empty() {
        return Err(invalid("Commit replacements or grafts hide the real history. Remove them before editing authors."));
    }
    if shas.is_empty()
        || shas
            .iter()
            .any(|sha| sha.len() != tip.len() || sha.bytes().any(|byte| !byte.is_ascii_hexdigit()))
    {
        return Err(invalid("Select one or more complete commit IDs."));
    }
    let selected: HashSet<_> = shas.iter().map(String::as_str).collect();
    if selected.len() != shas.len() {
        return Err(invalid("A selected commit appears more than once."));
    }
    let history = git::run(
        root,
        &["--no-replace-objects", "rev-list", "--first-parent", &tip],
    )?;
    let mut remaining = selected.len();
    let mut suffix = Vec::new();
    for sha in history.lines() {
        let chosen = selected.contains(sha);
        suffix.push((sha, chosen));
        if chosen {
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
    }
    if remaining != 0 {
        return Err(invalid(
            "Select commits on the checked-out branch’s first-parent history.",
        ));
    }

    let mut objects = Vec::with_capacity(suffix.len());
    let mut preview = Vec::with_capacity(shas.len());
    let mut descendants = Vec::with_capacity(suffix.len() - shas.len());
    for (sha, selected) in suffix.into_iter().rev() {
        let commit = object(root, sha.to_owned(), selected)?;
        if let Some(previous) = objects.last().map(|commit: &Commit| &commit.sha) {
            if commit
                .parent
                .as_ref()
                .map(|range| &commit.raw[range.clone()])
                != Some(previous.as_bytes())
            {
                return Err(invalid("The selected range is not a linear commit chain."));
            }
        }
        let summary = git::run(
            root,
            &["--no-replace-objects", "show", "-s", "--format=%s", sha],
        )?;
        let summary = summary.trim_end().to_owned();
        if selected {
            preview.push(AuthorEditCommit {
                sha: sha.to_owned(),
                summary,
                author: String::from_utf8_lossy(&commit.raw[commit.author.clone()]).into_owned(),
            });
        } else {
            descendants.push(crate::model::CommitBrief {
                sha: sha.to_owned(),
                summary,
            });
        }
        objects.push(commit);
    }
    require_private(root, &objects[0].sha, &branch)?;
    Ok((
        AuthorEditPlan {
            branch,
            tip,
            commits: preview,
            descendants,
        },
        objects,
    ))
}

pub fn author_edit_preview(path: &Path, shas: &[String]) -> Result<AuthorEditPlan, CoreError> {
    load(&repo::open(path)?, shas).map(|(plan, _)| plan)
}

fn identity(name: &str, email: &str) -> Result<String, CoreError> {
    let (name, email) = (name.trim(), email.trim());
    let unsafe_character =
        |character: char| character.is_control() || matches!(character, '<' | '>');
    if name.is_empty() || name.chars().any(unsafe_character) {
        return Err(invalid(
            "Enter a name without angle brackets or control characters.",
        ));
    }
    let valid_email = email.split_once('@').is_some_and(|(local, domain)| {
        !local.is_empty() && !domain.is_empty() && !domain.contains('@')
    });
    if !valid_email
        || email
            .chars()
            .any(|c| unsafe_character(c) || c.is_whitespace())
    {
        return Err(invalid(
            "Enter an email address in the form name@example.com.",
        ));
    }
    Ok(format!("{name} <{email}>"))
}

pub fn author_edit_apply(
    path: &Path,
    reviewed: &AuthorEditPlan,
    name: &str,
    email: &str,
) -> Result<AuthorEditResult, CoreError> {
    let author = identity(name, email)?;
    repo::with_repo_mutation_lock(path, || {
        let root = repo::open(path)?;
        let shas: Vec<_> = reviewed
            .commits
            .iter()
            .map(|commit| commit.sha.clone())
            .collect();
        if branch_tip(&root)? != (reviewed.branch.clone(), reviewed.tip.clone()) {
            return Err(invalid(
                "The checked-out branch or its tip changed. Open a new author preview.",
            ));
        }
        let (current, commits) = load(&root, &shas)?;
        if current != *reviewed {
            return Err(invalid("The author preview changed. Open a new preview."));
        }
        let oldest = commits[0].sha.clone();
        let mut previous: Option<String> = None;
        for mut commit in commits {
            if commit.selected {
                commit.raw.splice(commit.author, author.bytes());
            }
            if let (Some(parent), Some(rewritten)) = (commit.parent, previous.as_ref()) {
                commit.raw.splice(parent, rewritten.bytes());
            }
            previous = Some(
                git::run_with_bytes(
                    &root,
                    &["hash-object", "-t", "commit", "-w", "--stdin"],
                    &commit.raw,
                )?
                .trim()
                .to_owned(),
            );
        }
        let tip = previous.ok_or_else(|| invalid("No commits were selected."))?;
        if tip == reviewed.tip {
            return Err(invalid(
                "The selected commits already use this author identity.",
            ));
        }
        if branch_tip(&root)? != (reviewed.branch.clone(), reviewed.tip.clone()) {
            return Err(invalid(
                "The checked-out branch or its tip changed. Open a new author preview.",
            ));
        }
        require_private(&root, &oldest, &reviewed.branch)?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let recovery_ref = format!("refs/yforge/recovery/author-{now}-{}", std::process::id());
        git::run_with_input(
            &root,
            &[
                "update-ref",
                "--no-deref",
                "-m",
                "YForge: edit commit author",
                "--stdin",
            ],
            &format!(
                "create {recovery_ref} {}\nupdate {} {tip} {}\n",
                reviewed.tip, reviewed.branch, reviewed.tip
            ),
        )?;
        Ok(AuthorEditResult { tip, recovery_ref })
    })
}
