use std::fs;
use std::io;
#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::activity::redact;
use crate::branch;
use crate::commit::validate_sha;
use crate::config::{self, ObjectFormat};
use crate::error::CoreError;
use crate::git::{self, CancelToken, Completed};
use crate::hooks::{self, HookOperation};
use crate::integrate;
use crate::model::{
    ForceLease, ForcePushCapability, ForcePushPlan, ForcePushProtection, Operation, PullMode,
    PullOutcome, PullReport, PullStash, StashKeptReason, StashRestore,
};
use crate::recovery::git_path;
use crate::refs;
use crate::repo;
use crate::stash;

const AUTH_MARKERS: [&str; 11] = [
    "host key verification failed",
    "authentication failed",
    "could not read username",
    "could not read password",
    "terminal prompts disabled",
    "permission denied (publickey",
    "permission denied, please try again",
    "invalid username or password",
    "access denied",
    "returned error: 401",
    "returned error: 403",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Progress {
    pub phase: String,
    pub percent: Option<u32>,
}

struct Tracking {
    remote: String,
    merge_ref: String,
    ref_name: String,
    short: String,
}

fn tracking(root: &Path, branch: &str) -> Result<Option<Tracking>, CoreError> {
    let output = git::run(
        root,
        &[
            "for-each-ref",
            "--format=%(upstream)%00%(upstream:short)%00%(upstream:remotename)%00%(upstream:remoteref)",
            &format!("refs/heads/{branch}"),
        ],
    )?;
    let line = output.trim_end_matches('\n');
    let fields: Vec<&str> = line.split('\0').collect();
    let [ref_name, short, remote, merge_ref] = fields[..] else {
        return Err(CoreError::invalid_output(
            "git for-each-ref",
            format!("expected 4 fields in {line:?}"),
        ));
    };
    if ref_name.is_empty() {
        return Ok(None);
    }
    Ok(Some(Tracking {
        remote: remote.to_owned(),
        merge_ref: merge_ref.to_owned(),
        ref_name: ref_name.to_owned(),
        short: short.to_owned(),
    }))
}

fn checked_out_branch(root: &Path, verb: &str) -> Result<String, CoreError> {
    branch::current_branch(root)?
        .ok_or_else(|| CoreError::invalid_request(format!("check out a branch before you {verb}")))
}

fn require_tracking(root: &Path, branch: &str) -> Result<Tracking, CoreError> {
    tracking(root, branch)?
        .ok_or_else(|| CoreError::invalid_request(format!("{branch} has no upstream branch")))
}

fn parse_mismatched_algorithms(stderr: &str) -> Option<(ObjectFormat, ObjectFormat)> {
    let lower = stderr.to_ascii_lowercase();
    let rest = lower.split_once("mismatched algorithms:")?.1;
    let line = rest.lines().next()?.split('\r').next()?.trim();
    let (client_part, server_part) = line.split_once(';')?;
    let client = ObjectFormat::parse(client_part.trim().strip_prefix("client")?.trim())?;
    let server = ObjectFormat::parse(server_part.trim().strip_prefix("server")?.trim())?;
    Some((client, server))
}

fn is_unsupported_remote_algorithm(stderr: &str) -> bool {
    let lower = stderr.to_ascii_lowercase();
    lower.contains("does not support this repository's hash algorithm")
        || lower.contains("does not support this repository's object format")
}

fn classify(remote: &str, mut completed: Completed, command: String) -> CoreError {
    completed.stderr = redact(&completed.stderr);
    let lowered = completed.stderr.to_lowercase();
    if AUTH_MARKERS.iter().any(|marker| lowered.contains(marker)) {
        return CoreError::AuthFailed {
            remote: remote.to_owned(),
            detail: completed.stderr,
        };
    }
    if let Some((local, server)) = parse_mismatched_algorithms(&completed.stderr) {
        return CoreError::AlgorithmMismatch {
            remote: remote.to_owned(),
            local: Some(local.label().to_owned()),
            server: Some(server.label().to_owned()),
            detail: completed.stderr,
        };
    }
    if is_unsupported_remote_algorithm(&completed.stderr) {
        return CoreError::AlgorithmMismatch {
            remote: remote.to_owned(),
            local: None,
            server: None,
            detail: completed.stderr,
        };
    }
    let rejected = |text: &str| text.contains("[rejected]") || text.contains("[remote rejected]");
    if rejected(&completed.stderr) || rejected(&completed.stdout) {
        return CoreError::PushRejected {
            detail: if rejected(&completed.stdout) {
                redact(&format!("{}\n{}", completed.stdout, completed.stderr))
            } else {
                completed.stderr
            },
        };
    }
    CoreError::GitFailed {
        command,
        status: completed.status,
        stderr: completed.stderr,
    }
}

fn subcommand<'a>(args: &[&'a str]) -> Option<&'a str> {
    let mut rest = args;
    while let ["-c", _, tail @ ..] = rest {
        rest = tail;
    }
    rest.first().copied()
}

pub(crate) fn run_network(
    root: &Path,
    args: &[&str],
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    run_network_output(root, args, remote, cancel, on_progress).map(drop)
}

fn run_network_output(
    root: &Path,
    args: &[&str],
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Completed, CoreError> {
    let mut lookup = vec!["remote", "get-url"];
    if subcommand(args) == Some("push") {
        lookup.push("--push");
    }
    lookup.push(remote);
    let url = git::run_unchecked(root, &lookup, None)
        .ok()
        .filter(Completed::succeeded)
        .map(|completed| completed.stdout.trim().to_owned());
    run_routed_output(
        root,
        args,
        remote,
        &cancel.toward(url.as_deref()),
        on_progress,
    )
}

pub(crate) fn run_routed(
    root: &Path,
    args: &[&str],
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    run_routed_output(root, args, remote, cancel, on_progress).map(drop)
}

fn run_routed_output(
    root: &Path,
    args: &[&str],
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<Completed, CoreError> {
    let mut last: Option<(String, u32)> = None;
    let completed = git::run_streaming(root, args, cancel, |line| {
        if let Some(update) = git::parse_progress(line) {
            if last.as_ref() != Some(&update) {
                on_progress(Progress {
                    phase: update.0.clone(),
                    percent: Some(update.1),
                });
                last = Some(update);
            }
        }
    })?;
    if completed.succeeded() {
        Ok(completed)
    } else {
        let mut error = classify(
            remote,
            completed,
            redact(&format!("git {}", args.join(" "))),
        );
        if let CoreError::AlgorithmMismatch { local, .. } = &mut error {
            if local.is_none() {
                if let Ok(format) = config::repo_object_format(root) {
                    *local = Some(format.label().to_owned());
                }
            }
        }
        Err(error)
    }
}

fn fetch_remote(
    root: &Path,
    remote: &str,
    prune: bool,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let mut args = vec!["fetch", "--progress"];
    if prune {
        args.push("--prune");
    }
    args.push(remote);
    let Err(error) = run_network(root, &args, remote, cancel, on_progress) else {
        return Ok(());
    };
    let CoreError::AlgorithmMismatch {
        local: Some(ref local_label),
        ref server,
        ..
    } = error
    else {
        return Err(error);
    };
    let Some(local) = ObjectFormat::parse(local_label) else {
        return Err(error);
    };
    let Some(target) = (match server.as_deref() {
        Some(server_label) => ObjectFormat::parse(server_label),
        None => Some(match local {
            ObjectFormat::Sha1 => ObjectFormat::Sha256,
            ObjectFormat::Sha256 => ObjectFormat::Sha1,
        }),
    }) else {
        return Err(error);
    };
    if local == target || !config::is_empty_object_store(root)? {
        return Err(error);
    }
    let saved = config::set_empty_repo_object_format(root, target)?;
    match run_network(root, &args, remote, cancel, on_progress) {
        Ok(()) => Ok(()),
        Err(retry_error) => {
            if config::is_empty_object_store(root).unwrap_or(false) {
                let _ = config::restore_object_format(root, &saved);
            }
            Err(retry_error)
        }
    }
}

pub fn fetch(
    path: &Path,
    prune: bool,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    repo::with_repo_mutation_lock(path, || fetch_inner(path, prune, cancel, on_progress))
}

fn fetch_inner(
    path: &Path,
    prune: bool,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    let remotes = refs::read_remotes(&root)?;
    if remotes.is_empty() {
        return Err(CoreError::invalid_request("this repository has no remotes"));
    }
    keeping_fetch_head(&root, || {
        for remote in &remotes {
            on_progress(Progress {
                phase: format!("Fetching {remote}"),
                percent: None,
            });
            fetch_remote(&root, remote, prune, cancel, on_progress)?;
        }
        Ok(())
    })
}

fn keeping_fetch_head(
    root: &Path,
    fetch: impl FnOnce() -> Result<(), CoreError>,
) -> Result<(), CoreError> {
    let path = git_path(root, "FETCH_HEAD")?;
    let Ok(saved) = saved_fetch_head(&path) else {
        return fetch();
    };
    let result = fetch();
    let Err(error) = result else {
        return Ok(());
    };
    let current = saved_fetch_head(&path).ok();
    let differs = match (&saved, &current) {
        (Some((content, _)), Some(Some((current_content, _)))) => content != current_content,
        (None, Some(None)) => false,
        (None, Some(Some(_))) => true,
        (Some(_), Some(None)) => true,
        _ => true,
    };
    if differs {
        let _ = restore_fetch_head(&path, saved);
    }
    Err(error)
}

fn saved_fetch_head(path: &Path) -> io::Result<Option<(Vec<u8>, SystemTime)>> {
    match fs::read(path) {
        Ok(content) => Ok(Some((content, fs::metadata(path)?.modified()?))),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn restore_fetch_head(path: &Path, saved: Option<(Vec<u8>, SystemTime)>) -> io::Result<()> {
    match saved {
        Some((content, modified)) => {
            fs::write(path, content)?;
            fs::File::options()
                .write(true)
                .open(path)?
                .set_modified(modified)
        }
        None => match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        },
    }
}

fn head_sha(root: &Path) -> Result<String, CoreError> {
    Ok(git::run(root, &["rev-parse", "HEAD"])?.trim().to_owned())
}

fn fetch_upstream(
    root: &Path,
    upstream: &Tracking,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    if upstream.remote != "." {
        keeping_fetch_head(root, || {
            fetch_remote(root, &upstream.remote, false, cancel, on_progress)
        })?;
    }
    if cancel.is_cancelled() {
        return Err(CoreError::Cancelled);
    }
    Ok(())
}

fn integrate_upstream(
    root: &Path,
    mode: PullMode,
    upstream: &Tracking,
) -> Result<PullOutcome, CoreError> {
    let before = head_sha(root)?;
    let args: Vec<&str> = match mode {
        PullMode::FastForwardOnly => vec!["merge", "--ff-only", &upstream.short],
        PullMode::FastForwardOrMerge => vec!["merge", "--no-edit", &upstream.short],
        PullMode::Rebase => vec!["rebase", &upstream.short],
    };
    let completed = git::run_unchecked(root, &args, None)?;
    if completed.succeeded() {
        return Ok(if head_sha(root)? == before {
            PullOutcome::UpToDate
        } else {
            PullOutcome::Updated
        });
    }
    if mode != PullMode::Rebase {
        if let Some(failure) = crate::integrate::abort_unfinished_merge(root, &args, &completed)? {
            return Err(failure);
        }
    }
    if repo::read_operation(root)?
        .0
        .is_some_and(|operation| operation != Operation::Bisect)
    {
        return Ok(PullOutcome::Conflicts);
    }
    if mode == PullMode::FastForwardOnly
        && completed.stderr.contains("Not possible to fast-forward")
    {
        return Err(CoreError::NotFastForward {
            detail: completed.stderr.trim().to_owned(),
        });
    }
    Err(branch::classify_local_changes(CoreError::GitFailed {
        command: format!("git {}", args.join(" ")),
        status: completed.status,
        stderr: format!("{}{}", completed.stdout, completed.stderr)
            .trim()
            .to_owned(),
    }))
}

pub fn incoming_commits(path: &Path) -> Result<Vec<String>, CoreError> {
    let root = repo::open(path)?;
    let Some(branch) = branch::current_branch(&root)? else {
        return Ok(Vec::new());
    };
    let Some(upstream) = tracking(&root, &branch)? else {
        return Ok(Vec::new());
    };
    let local = format!("refs/heads/{branch}");
    if !branch::ref_exists(&root, &local)? || !branch::ref_exists(&root, &upstream.ref_name)? {
        return Ok(Vec::new());
    }
    let listing = git::run(
        &root,
        &["rev-list", &format!("{local}..{}", upstream.ref_name)],
    )?;
    Ok(listing.lines().map(str::to_owned).collect())
}

pub fn pull(
    path: &Path,
    mode: PullMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<PullOutcome, CoreError> {
    repo::with_repo_mutation_lock(path, || pull_inner(path, mode, cancel, on_progress))
}

fn pull_inner(
    path: &Path,
    mode: PullMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<PullOutcome, CoreError> {
    let root = repo::open(path)?;
    let branch = checked_out_branch(&root, "pull")?;
    let upstream = require_tracking(&root, &branch)?;
    fetch_upstream(&root, &upstream, cancel, on_progress)?;
    integrate_upstream(&root, mode, &upstream)
}

const TOP_STASH: &str = "stash@{0}";

pub fn pull_autostash(
    path: &Path,
    mode: PullMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<PullReport, CoreError> {
    repo::with_repo_mutation_lock(path, || {
        pull_autostash_inner(path, mode, cancel, on_progress)
    })
}

pub fn pull_with_autostash(
    path: &Path,
    mode: PullMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<PullReport, CoreError> {
    pull_autostash(path, mode, cancel, on_progress)
}

fn pull_autostash_inner(
    path: &Path,
    mode: PullMode,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<PullReport, CoreError> {
    let root = repo::open(path)?;
    let branch = checked_out_branch(&root, "pull")?;
    let upstream = require_tracking(&root, &branch)?;
    fetch_upstream(&root, &upstream, cancel, on_progress)?;
    let dirty = repo::read_status(&root)?.counts.total() > 0;
    let message = format!("YForge: auto-stash before pulling {}", upstream.short);
    if !dirty || !stash::push_auto(&root, &message, true)? {
        return Ok(PullReport {
            outcome: integrate_upstream(&root, mode, &upstream)?,
            stash: PullStash::None,
        });
    }
    let sha = stash::top_stash(&root)?.unwrap_or_default();
    let kept = |reason| PullStash::Kept {
        reference: TOP_STASH.to_owned(),
        sha: sha.clone(),
        reason,
    };
    match integrate_upstream(&root, mode, &upstream) {
        Err(failure) => Err(match stash::restore(&root, &["stash", "pop", "--quiet"]) {
            Ok(StashRestore::Applied) => failure,
            _ => CoreError::invalid_request(format!(
                "{failure}; your stashed changes could not be restored and remain in {TOP_STASH}"
            )),
        }),
        Ok(PullOutcome::Conflicts) => Ok(PullReport {
            outcome: PullOutcome::Conflicts,
            stash: kept(StashKeptReason::PullConflicts),
        }),
        Ok(outcome) => Ok(PullReport {
            outcome,
            stash: match stash::restore(&root, &["stash", "pop", "--quiet"]) {
                Ok(StashRestore::Applied) => PullStash::Restored,
                Ok(StashRestore::Conflicts) => kept(StashKeptReason::RestoreConflicts),
                Err(_) => kept(StashKeptReason::RestoreFailed),
            },
        }),
    }
}

pub fn push(
    path: &Path,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    repo::with_repo_mutation_lock(path, || push_inner(path, cancel, on_progress))
}

fn push_inner(
    path: &Path,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    let branch = checked_out_branch(&root, "push")?;
    let local = format!("refs/heads/{branch}");
    if let Some(upstream) = tracking(&root, &branch)? {
        if upstream.remote == "." {
            return Err(CoreError::invalid_request(format!(
                "{branch} tracks a local branch; there is no remote to push to"
            )));
        }
        let refspec = format!("{local}:{}", upstream.merge_ref);
        return run_network(
            &root,
            &["push", "--progress", &upstream.remote, &refspec],
            &upstream.remote,
            cancel,
            on_progress,
        );
    }
    let remotes = refs::read_remotes(&root)?;
    let remote = if remotes.iter().any(|remote| remote == "origin") {
        "origin"
    } else {
        remotes
            .first()
            .map(String::as_str)
            .ok_or_else(|| CoreError::invalid_request("this repository has no remotes"))?
    };
    publish_branch(&root, &branch, remote, cancel, on_progress)
}

fn publish_branch(
    root: &Path,
    branch: &str,
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let local = format!("refs/heads/{branch}");
    let refspec = format!("{local}:{local}");
    run_network(
        root,
        &["push", "--progress", "--set-upstream", remote, &refspec],
        remote,
        cancel,
        on_progress,
    )
}

pub fn publish(
    path: &Path,
    remote: &str,
    branch: Option<&str>,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    repo::with_repo_mutation_lock(path, || {
        publish_inner(path, remote, branch, cancel, on_progress)
    })
}

fn publish_inner(
    path: &Path,
    remote: &str,
    branch: Option<&str>,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    let branch = match branch {
        Some(name) => name.to_owned(),
        None => checked_out_branch(&root, "publish")?,
    };
    if !refs::read_remotes(&root)?.iter().any(|name| name == remote) {
        return Err(CoreError::invalid_request(format!(
            "{remote} is not a remote of this repository"
        )));
    }
    if !branch::ref_exists(&root, &format!("refs/heads/{branch}"))? {
        return Err(CoreError::invalid_request(
            "make a first commit before you publish",
        ));
    }
    publish_branch(&root, &branch, remote, cancel, on_progress)
}

pub fn remote_branch_sha(
    path: &Path,
    remote: &str,
    name: &str,
) -> Result<Option<String>, CoreError> {
    let root = repo::open(path)?;
    let full = format!("refs/remotes/{remote}/{name}");
    let completed = git::run_unchecked(&root, &["rev-parse", "--verify", "--quiet", &full], None)?;
    Ok(completed
        .succeeded()
        .then(|| completed.stdout.trim().to_owned()))
}

pub fn delete_remote_branch(
    path: &Path,
    remote: &str,
    name: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    refs::require_remote(&root, remote)?;
    branch::validated_name(&root, name)?;
    let full = format!("refs/heads/{name}");
    run_network(
        &root,
        &["push", "--progress", remote, "--delete", &full],
        remote,
        cancel,
        on_progress,
    )
}

pub fn push_to(
    path: &Path,
    remote: &str,
    name: &str,
    set_upstream: bool,
    skip_hooks: &[String],
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    let current = checked_out_branch(&root, "push")?;
    refs::require_remote(&root, remote)?;
    branch::validated_name(&root, name)?;
    let overrides = hooks::skip_overrides(&root, HookOperation::Push, skip_hooks)?;
    let refspec = format!("refs/heads/{current}:refs/heads/{name}");
    let mut args: Vec<&str> = overrides.iter().map(String::as_str).collect();
    args.extend(["push", "--progress"]);
    if set_upstream {
        args.push("--set-upstream");
    }
    args.extend([remote, &refspec]);
    run_network(&root, &args, remote, cancel, on_progress)
}

pub fn push_plan(path: &Path) -> Result<ForcePushPlan, CoreError> {
    let root = repo::open(path)?;
    crate::operation::require_settled(&root)?;
    let branch = checked_out_branch(&root, "force push")?;
    let upstream = require_tracking(&root, &branch)?;
    if upstream.remote == "." || !upstream.merge_ref.starts_with("refs/heads/") {
        return Err(CoreError::invalid_request(format!(
            "{branch} does not track a remote branch"
        )));
    }
    let push_url = require_single_push_destination(&root, &upstream.remote)?;
    let local_sha = rev_parse(&root, &format!("refs/heads/{branch}"))?;
    let expected_sha = rev_parse(&root, &upstream.ref_name)?;
    let range = format!("{local_sha}..{expected_sha}");
    let replaced = integrate::range(&root, &[&range])?;
    if replaced.count == 0 {
        return Err(CoreError::invalid_request(format!(
            "{} has no commits that a force push would replace",
            upstream.short
        )));
    }
    let (capability, protection) =
        inspect_force_push_target(&root, &upstream, &push_url, &expected_sha);
    Ok(ForcePushPlan {
        lease: ForceLease {
            remote: upstream.remote,
            branch,
            remote_ref: upstream.merge_ref,
            expected_sha,
            local_sha,
        },
        upstream: upstream.short,
        replaced,
        capability: Some(capability),
        protection: Some(protection),
    })
}

fn require_single_push_destination(root: &Path, remote: &str) -> Result<String, CoreError> {
    let destinations = git::run(root, &["remote", "get-url", "--push", "--all", remote])?;
    let mut lines = destinations.lines();
    let Some(first) = lines.next() else {
        return Err(CoreError::invalid_request(format!(
            "{remote} must have exactly one push destination to use Force Push with Lease"
        )));
    };
    if lines.next().is_some() {
        return Err(CoreError::invalid_request(format!(
            "{remote} must have exactly one push destination to use Force Push with Lease"
        )));
    }
    Ok(first.trim().to_owned())
}

struct LocalRemoteRepo {
    dir: PathBuf,
    git_dir: PathBuf,
    is_bare: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ConfigBool {
    True,
    False,
    Unset,
    Error,
}

enum ConfigString {
    Value(String),
    Unset,
    Error,
}

fn git_config_bool(dir: &Path, key: &str) -> ConfigBool {
    let Ok(completed) = git::run_unchecked(dir, &["config", "--bool", "--get", key], None) else {
        return ConfigBool::Error;
    };
    match completed.status {
        Some(0) => match completed.stdout.trim() {
            "true" => ConfigBool::True,
            "false" => ConfigBool::False,
            _ => ConfigBool::Error,
        },
        Some(1) => ConfigBool::Unset,
        _ => ConfigBool::Error,
    }
}

fn git_config_string(dir: &Path, key: &str) -> ConfigString {
    let Ok(completed) = git::run_unchecked(dir, &["config", "--get", key], None) else {
        return ConfigString::Error;
    };
    match completed.status {
        Some(0) => ConfigString::Value(completed.stdout.trim().to_owned()),
        Some(1) => ConfigString::Unset,
        _ => ConfigString::Error,
    }
}

fn is_scp_style_remote(url: &str) -> bool {
    let Some(colon) = url.find(':') else {
        return false;
    };
    if colon == 1
        && url.as_bytes()[0].is_ascii_alphabetic()
        && matches!(url.as_bytes().get(2), Some(b'/' | b'\\'))
    {
        return false;
    }
    match url.find('/') {
        Some(slash) => colon < slash,
        None => true,
    }
}

fn resolve_local_remote_repo(root: &Path, push_url: &str) -> Option<LocalRemoteRepo> {
    let trimmed = push_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let local_path: PathBuf = if let Some(rest) = trimmed.strip_prefix("file://") {
        if rest.starts_with('/') {
            PathBuf::from(rest)
        } else {
            let after_host = rest.strip_prefix("localhost/")?;
            PathBuf::from(format!("/{after_host}"))
        }
    } else if trimmed.contains("://") || is_scp_style_remote(trimmed) {
        return None;
    } else {
        PathBuf::from(trimmed)
    };
    let candidate = root.join(local_path);
    if !candidate.is_dir() {
        return None;
    }
    let git_dir_out = git::run_unchecked(&candidate, &["rev-parse", "--absolute-git-dir"], None)
        .ok()
        .filter(Completed::succeeded)?;
    let git_dir = PathBuf::from(git_dir_out.stdout.trim());
    let is_bare = git::run_unchecked(&candidate, &["rev-parse", "--is-bare-repository"], None)
        .ok()
        .filter(Completed::succeeded)?
        .stdout
        .trim()
        == "true";
    let canon_candidate = fs::canonicalize(&candidate).ok()?;
    if is_bare {
        let canon_git_dir = fs::canonicalize(&git_dir).ok()?;
        if canon_git_dir != canon_candidate {
            return None;
        }
    } else {
        let top = git::run_unchecked(&candidate, &["rev-parse", "--show-toplevel"], None)
            .ok()
            .filter(Completed::succeeded)?;
        let canon_top = fs::canonicalize(top.stdout.trim()).ok()?;
        if canon_top != canon_candidate {
            return None;
        }
    }
    Some(LocalRemoteRepo {
        dir: canon_candidate,
        git_dir,
        is_bare,
    })
}

fn repo_object_format(dir: &Path) -> Option<String> {
    let completed = git::run_unchecked(dir, &["rev-parse", "--show-object-format"], None)
        .ok()
        .filter(Completed::succeeded)?;
    let format = completed.stdout.trim();
    (!format.is_empty()).then(|| format.to_owned())
}

fn is_executable_hook(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn local_remote_has_receive_hooks(remote: &LocalRemoteRepo) -> Result<bool, ()> {
    let configured_hooks =
        git::run_unchecked(&remote.dir, &["config", "--get-regexp", "^hook\\."], None)
            .map_err(|_| ())?;
    match configured_hooks.status {
        Some(0) => return Ok(true),
        Some(1) => {}
        _ => return Err(()),
    }

    let hooks_dir_cfg = git::run_unchecked(
        &remote.dir,
        &["config", "--path", "--get", "core.hooksPath"],
        None,
    )
    .map_err(|_| ())?;
    let hooks_dir = match hooks_dir_cfg.status {
        Some(0) => {
            let configured = PathBuf::from(hooks_dir_cfg.stdout.trim());
            if configured.is_absolute() {
                configured
            } else {
                remote.dir.join(configured)
            }
        }
        Some(1) => remote.git_dir.join("hooks"),
        _ => return Err(()),
    };

    const RECEIVE_HOOKS: [&str; 4] = [
        "pre-receive",
        "update",
        "proc-receive",
        "reference-transaction",
    ];
    Ok(RECEIVE_HOOKS
        .iter()
        .any(|name| is_executable_hook(&hooks_dir.join(name))))
}

fn is_shared_default_branch_name(remote_ref: &str) -> bool {
    let short = remote_ref.strip_prefix("refs/heads/").unwrap_or(remote_ref);
    matches!(
        short,
        "main" | "master" | "trunk" | "develop" | "production"
    ) || short.starts_with("release/")
}

fn inspect_force_push_target(
    root: &Path,
    upstream: &Tracking,
    push_url: &str,
    expected_sha: &str,
) -> (ForcePushCapability, ForcePushProtection) {
    let head_ref = format!("refs/remotes/{}/HEAD", upstream.remote);
    let matches_remote_head =
        git::run_unchecked(root, &["symbolic-ref", "--quiet", &head_ref], None)
            .ok()
            .filter(Completed::succeeded)
            .is_some_and(|completed| completed.stdout.trim() == upstream.ref_name);
    let is_default_branch =
        matches_remote_head || is_shared_default_branch_name(&upstream.merge_ref);
    let unknown_protection = if is_default_branch {
        ForcePushProtection::DefaultBranch
    } else {
        ForcePushProtection::Unknown
    };

    let mirror_key = format!("remote.{}.mirror", upstream.remote);
    if git_config_bool(root, &mirror_key) == ConfigBool::True {
        return (
            ForcePushCapability::Disallowed,
            ForcePushProtection::Disallowed,
        );
    }

    let Some(local_remote) = resolve_local_remote_repo(root, push_url) else {
        return (ForcePushCapability::Unknown, unknown_protection);
    };

    let (Some(local_fmt), Some(remote_fmt)) = (
        repo_object_format(root),
        repo_object_format(&local_remote.dir),
    ) else {
        return (ForcePushCapability::Unknown, unknown_protection);
    };
    if local_fmt != remote_fmt {
        return (
            ForcePushCapability::Disallowed,
            ForcePushProtection::Disallowed,
        );
    }

    match git_config_bool(&local_remote.dir, "receive.denyNonFastForwards") {
        ConfigBool::True => {
            return (
                ForcePushCapability::Disallowed,
                ForcePushProtection::Disallowed,
            );
        }
        ConfigBool::False | ConfigBool::Unset => {}
        ConfigBool::Error => return (ForcePushCapability::Unknown, unknown_protection),
    }

    if !local_remote.is_bare {
        let checked_out_same = git::run_unchecked(
            &local_remote.dir,
            &["symbolic-ref", "--quiet", "HEAD"],
            None,
        )
        .ok()
        .filter(Completed::succeeded)
        .is_some_and(|completed| completed.stdout.trim() == upstream.merge_ref);
        if checked_out_same {
            match git_config_string(&local_remote.dir, "receive.denyCurrentBranch") {
                ConfigString::Unset => {
                    return (
                        ForcePushCapability::Disallowed,
                        ForcePushProtection::Disallowed,
                    );
                }
                ConfigString::Value(val) => match val.to_ascii_lowercase().as_str() {
                    "ignore" | "false" | "warn" => {}
                    "refuse" | "true" => {
                        return (
                            ForcePushCapability::Disallowed,
                            ForcePushProtection::Disallowed,
                        );
                    }
                    _ => return (ForcePushCapability::Unknown, unknown_protection),
                },
                ConfigString::Error => return (ForcePushCapability::Unknown, unknown_protection),
            }
        }
    }

    match local_remote_has_receive_hooks(&local_remote) {
        Ok(false) => {}
        Ok(true) | Err(()) => return (ForcePushCapability::Unknown, unknown_protection),
    }

    let remote_tip = git::run_unchecked(
        &local_remote.dir,
        &["rev-parse", "--verify", "--quiet", &upstream.merge_ref],
        None,
    )
    .ok()
    .filter(Completed::succeeded)
    .map(|completed| completed.stdout.trim().to_owned());
    if remote_tip.as_deref() != Some(expected_sha) {
        return (ForcePushCapability::Unknown, unknown_protection);
    }

    let protection = if is_default_branch {
        ForcePushProtection::DefaultBranch
    } else {
        ForcePushProtection::Unprotected
    };
    (ForcePushCapability::Verified, protection)
}

fn rev_parse(root: &Path, reference: &str) -> Result<String, CoreError> {
    Ok(git::run(root, &["rev-parse", "--verify", reference])?
        .trim()
        .to_owned())
}

pub fn push_force(
    path: &Path,
    lease: &ForceLease,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    crate::operation::require_settled(&root)?;
    validate_sha(&lease.expected_sha)?;
    validate_sha(&lease.local_sha)?;
    let branch = checked_out_branch(&root, "force push")?;
    let upstream = require_tracking(&root, &branch)?;
    if branch != lease.branch
        || upstream.remote != lease.remote
        || upstream.merge_ref != lease.remote_ref
        || !lease.remote_ref.starts_with("refs/heads/")
    {
        return Err(CoreError::invalid_request(
            "The checked-out branch or its upstream changed. Open Force Push with Lease to review the new target.",
        ));
    }
    require_single_push_destination(&root, &lease.remote)?;
    if rev_parse(&root, &format!("refs/heads/{branch}"))? != lease.local_sha {
        return Err(CoreError::invalid_request(
            "The local branch tip changed. Open Force Push with Lease to review the new tip.",
        ));
    }
    let with_lease = format!(
        "--force-with-lease={}:{}",
        lease.remote_ref, lease.expected_sha
    );
    let refspec = format!("{}:{}", lease.local_sha, lease.remote_ref);
    let completed = run_network_output(
        &root,
        &[
            "push",
            "--progress",
            "--porcelain",
            "--no-follow-tags",
            "--recurse-submodules=no",
            &with_lease,
            &lease.remote,
            &refspec,
        ],
        &lease.remote,
        cancel,
        on_progress,
    )?;
    if completed.stdout.lines().any(|line| line.starts_with("=\t")) {
        return Err(CoreError::invalid_request(
            "The remote already has the reviewed local tip. Nothing was replaced.",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn failed(stderr: &str) -> Completed {
        Completed {
            status: Some(128),
            stdout: String::new(),
            stderr: stderr.to_owned(),
        }
    }

    #[test]
    fn classifies_credential_failures_as_authentication_errors_for_the_remote() {
        for stderr in [
            "fatal: could not read Username for 'https://example.test': terminal prompts disabled",
            "remote: Invalid username or password.\nfatal: Authentication failed for 'https://example.test/r.git/'",
            "git@example.test: Permission denied (publickey).\nfatal: Could not read from remote repository.",
            "fatal: unable to access 'https://example.test/r.git/': The requested URL returned error: 403",
        ] {
            let error = classify("origin", failed(stderr), "git fetch".into());
            assert!(
                matches!(&error, CoreError::AuthFailed { remote, .. } if remote == "origin"),
                "{stderr}: {error:?}"
            );
        }
    }

    #[test]
    fn classifies_rejected_pushes_and_leaves_other_failures_untyped() {
        let rejected = classify(
            "origin",
            failed(" ! [rejected]        main -> main (non-fast-forward)"),
            "git push".into(),
        );
        assert!(matches!(rejected, CoreError::PushRejected { .. }));
        let other = classify(
            "origin",
            failed("fatal: unable to access 'http://127.0.0.1:1/r.git/': Failed to connect"),
            "git fetch".into(),
        );
        assert!(matches!(other, CoreError::GitFailed { .. }));
    }

    #[test]
    fn classifies_v0_and_v2_algorithm_mismatch_stderr() {
        let v2 = classify(
            "origin",
            failed("fatal: mismatched algorithms: client sha1; server sha256\r"),
            "git fetch".into(),
        );
        assert!(matches!(
            v2,
            CoreError::AlgorithmMismatch {
                local: Some(ref local),
                server: Some(ref server),
                ..
            } if local == "SHA-1" && server == "SHA-256"
        ));

        let v0 = classify(
            "origin",
            failed("fatal: Server does not support this repository's object format\nfatal: the remote end hung up unexpectedly"),
            "git fetch".into(),
        );
        assert!(matches!(
            v0,
            CoreError::AlgorithmMismatch {
                local: None,
                server: None,
                ..
            }
        ));
    }
}
