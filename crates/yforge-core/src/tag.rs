use std::path::Path;

use crate::branch::{self, ref_exists};
use crate::error::CoreError;
use crate::git::{self, CancelToken};
use crate::model::TagDeletion;
use crate::refs;
use crate::repo;
use crate::signing;
use crate::sync::{run_network, run_routed, Progress};

fn validated_name(root: &Path, name: &str) -> Result<(), CoreError> {
    if name.is_empty() {
        return Err(CoreError::invalid_request("enter a tag name"));
    }
    let completed = git::run_unchecked(
        root,
        &["check-ref-format", &format!("refs/tags/{name}")],
        None,
    )?;
    if completed.succeeded() {
        Ok(())
    } else {
        Err(CoreError::invalid_request(format!(
            "{name:?} is not a valid tag name"
        )))
    }
}

fn require_tag(root: &Path, name: &str) -> Result<String, CoreError> {
    let full = format!("refs/tags/{name}");
    if ref_exists(root, &full)? {
        Ok(full)
    } else {
        Err(CoreError::invalid_request(format!(
            "there is no tag {name}"
        )))
    }
}

pub fn create_tag(
    path: &Path,
    name: &str,
    at: Option<&str>,
    message: Option<&str>,
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    validated_name(&root, name)?;
    if ref_exists(&root, &format!("refs/tags/{name}"))? {
        return Err(CoreError::invalid_request(format!(
            "a tag named {name} already exists"
        )));
    }
    if let Some(sha) = at {
        branch::require_start_point(&root, sha)?;
    }
    let mut args = vec!["tag"];
    match message.map(str::trim) {
        Some("") => {
            return Err(CoreError::invalid_request(
                "enter a message for the annotated tag",
            ))
        }
        Some(text) => args.extend(["--annotate", "--message", text]),
        None if signing::signs_tags(&root)? => args.extend(["--annotate", "--message", name]),
        None => {}
    }
    args.push(name);
    args.extend(at);
    git::run(&root, &args).map(drop)
}

pub fn delete_tag(path: &Path, name: &str) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    require_tag(&root, name)?;
    git::run(&root, &["tag", "--delete", name]).map(drop)
}

pub fn push_tag(
    path: &Path,
    remote: &str,
    name: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    refs::require_remote(&root, remote)?;
    let full = require_tag(&root, name)?;
    let refspec = format!("{full}:{full}");
    run_network(
        &root,
        &["push", "--progress", remote, &refspec],
        remote,
        cancel,
        on_progress,
    )
}

pub fn delete_remote_tag(
    path: &Path,
    remote: &str,
    name: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<(), CoreError> {
    let root = repo::open(path)?;
    refs::require_remote(&root, remote)?;
    validated_name(&root, name)?;
    let full = format!("refs/tags/{name}");
    run_network(
        &root,
        &["push", "--progress", remote, "--delete", &full],
        remote,
        cancel,
        on_progress,
    )
}

fn remote_failure_reason(error: &CoreError) -> String {
    let detail = match error {
        CoreError::PushRejected { detail } | CoreError::AuthFailed { detail, .. } => {
            detail.as_str()
        }
        CoreError::GitFailed { stderr, .. } => stderr.as_str(),
        _ => "",
    };
    detail
        .lines()
        .map(str::trim)
        .find(|line| line.contains("[remote rejected]") || line.contains("[rejected]"))
        .map_or_else(
            || error.to_string(),
            |line| line.trim_start_matches("! ").to_owned(),
        )
}

fn tag_at_push_destinations(
    root: &Path,
    remote: &str,
    name: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<bool, CoreError> {
    let full = format!("refs/tags/{name}");
    let destinations = git::run(root, &["remote", "get-url", "--push", "--all", remote])?;
    for destination in destinations
        .lines()
        .map(str::trim)
        .filter(|url| !url.is_empty())
    {
        let listing = ["ls-remote", "--exit-code", "--tags", destination, &full];
        let routed = cancel.toward(Some(destination));
        match run_routed(root, &listing, remote, &routed, on_progress) {
            Ok(()) => return Ok(true),
            Err(CoreError::GitFailed {
                status: Some(2), ..
            }) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(false)
}

pub fn delete_tag_everywhere(
    path: &Path,
    name: &str,
    remote: &str,
    cancel: &CancelToken,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<TagDeletion, CoreError> {
    let root = repo::open(path)?;
    require_tag(&root, name)?;
    let has_remote = refs::read_remotes(&root)?
        .iter()
        .any(|known| known == remote);
    git::run(&root, &["tag", "--delete", name])?;
    let remote = remote.to_owned();
    if !has_remote {
        return Ok(TagDeletion::NoRemote { remote });
    }
    let outcome = match tag_at_push_destinations(&root, &remote, name, cancel, on_progress) {
        Ok(false) => return Ok(TagDeletion::AbsentOnRemote { remote }),
        Ok(true) => delete_remote_tag(path, &remote, name, cancel, on_progress),
        Err(error) => Err(error),
    };
    Ok(match outcome {
        Ok(()) => TagDeletion::Deleted { remote },
        Err(error) => TagDeletion::RemoteFailed {
            reason: remote_failure_reason(&error),
            remote,
        },
    })
}
