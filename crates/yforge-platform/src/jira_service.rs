use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yforge_core::{
    atlassian_account_get, atlassian_account_remove, atlassian_account_upsert,
    atlassian_accounts_list, jira_board_update_columns, jira_boards_list, jira_boards_replace,
    jira_comment_delete_by_outbox, jira_comments_list, jira_comments_replace, jira_connection_add,
    jira_connection_remove, jira_connection_set_enabled, jira_connection_set_sync_status,
    jira_connection_update, jira_connection_upsert_oauth, jira_connections_list, jira_issue_get,
    jira_issues_list_for_board, jira_issues_upsert, jira_outbox_delete,
    jira_outbox_enqueue_add_comment, jira_outbox_enqueue_assign,
    jira_outbox_enqueue_delete_comment, jira_outbox_enqueue_edit_comment,
    jira_outbox_enqueue_transition, jira_outbox_list, jira_outbox_mark, jira_sprints_list,
    jira_sprints_replace, jira_sync_state_get, jira_sync_state_set, repo_jira_binding_get,
    repo_jira_binding_remove, repo_jira_binding_set, AtlassianAccount, AtlassianOAuthOptions,
    AtlassianOAuthStage, CancelToken, JiraAssignableUser, JiraAuthMethod, JiraBoard,
    JiraBoardSnapshot, JiraConnection, JiraIssueFull, JiraIssueList, JiraIssueLookup, JiraKind,
    JiraOutboxItem, JiraOutboxOp, JiraOutboxStatus, JiraStatusCategory, JiraTransition,
    RepoJiraBinding,
};

use crate::atlassian_oauth::{
    refresh_atlassian_bundle, run_atlassian_oauth, AccessibleResource, AtlassianTokenBundle,
    CustomAtlassianOAuth,
};
use crate::error::{PlatformError, Result};
use crate::http::scheme_for;
use crate::jira::JiraClient;
use crate::oauth::{check_cancel, now_ms};
use crate::service::{secret_error, valid_host, valid_token, PlatformService};

#[derive(Clone, PartialEq, Eq)]
pub struct NewJiraConnection {
    pub kind: JiraKind,
    pub site: String,
    pub email: Option<String>,
    pub token: String,
}

impl std::fmt::Debug for NewJiraConnection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewJiraConnection")
            .field("kind", &self.kind)
            .field("site", &self.site)
            .field("email", &self.email)
            .field("token", &"<redacted>")
            .finish()
    }
}

/// The problem the form must show with a field, or `None` when the value is acceptable.
pub fn jira_field_problem(field: &str, value: &str) -> Option<String> {
    let outcome = match field {
        "site" => valid_site(value).map(|_| ()),
        "email" => valid_email(value).map(|_| ()),
        "token" => valid_token(value).map(|_| ()),
        _ => return Some(format!("unknown field `{field}`")),
    };
    outcome.err().map(|error| error.detail())
}

fn account(id: &str) -> String {
    format!("jira.{id}")
}

fn unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

fn format_utc_jql(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}")
}

fn format_utc_iso(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let minute = (rem % 3600) / 60;
    let second = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.000+0000")
}

fn valid_site(text: &str) -> Result<String> {
    let problem = || {
        PlatformError::invalid(
            "enter the site address, such as https://your-site.atlassian.net or https://jira.example.com",
        )
    };
    let text = text.trim();
    if text.is_empty() || text.contains(|c: char| c.is_whitespace() || matches!(c, '?' | '#' | '@'))
    {
        return Err(problem());
    }
    let (scheme, rest) = match text.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("https".to_owned(), text),
    };
    if !matches!(scheme.as_str(), "http" | "https") {
        return Err(problem());
    }
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let authority = valid_host(authority).map_err(|_| problem())?;
    if scheme == "http" && scheme_for(&authority) != "http" {
        return Err(PlatformError::invalid(
            "Jira sites must use https:// so the token is never sent unencrypted",
        ));
    }
    let path = path.trim_end_matches('/');
    let path = if path.is_empty() {
        String::new()
    } else {
        format!("/{path}")
    };
    Ok(format!("{scheme}://{authority}{path}"))
}

fn valid_email(text: &str) -> Result<String> {
    let email = text.trim();
    let well_formed = email.split_once('@').is_some_and(|(name, domain)| {
        !name.is_empty() && !domain.is_empty() && !domain.contains('@')
    }) && !email.contains(char::is_whitespace);
    if !well_formed {
        return Err(PlatformError::invalid(
            "enter the email address of the Atlassian account that owns the API token",
        ));
    }
    Ok(email.to_owned())
}

fn project_of(key: &str) -> &str {
    key.split_once('-').map_or(key, |(project, _)| project)
}

pub(crate) fn host_cred_error(error: yforge_core::CoreError) -> PlatformError {
    PlatformError::Secrets {
        detail: error.to_string(),
    }
}

fn board_scope_key(board_id: Option<i64>, sprint_id: Option<i64>) -> String {
    match (board_id, sprint_id) {
        (Some(bid), Some(sid)) => format!("board:{bid}:sprint:{sid}"),
        (Some(bid), None) => format!("board:{bid}"),
        (None, _) => "boards".to_owned(),
    }
}

fn is_permanent_outbox_error(error: &PlatformError) -> bool {
    match error {
        PlatformError::Api { status, .. } => matches!(*status, 400 | 404 | 405 | 409 | 422),
        PlatformError::NotFound { .. } => true,
        PlatformError::Invalid { .. } => true,
        _ => false,
    }
}

fn backoff_secs(attempts: u32) -> i64 {
    let shift = attempts.min(6);
    i64::from(5u32.saturating_mul(1u32 << shift)).min(300)
}

pub(crate) fn valid_atlassian_cloud_origin(text: &str) -> Result<String> {
    let problem = || {
        PlatformError::invalid(
            "enter an https://*.atlassian.net site origin without a path, query, fragment, or port",
        )
    };
    let trimmed = text.trim();
    if trimmed.is_empty()
        || trimmed.contains(|c: char| c.is_whitespace() || matches!(c, '?' | '#' | '@' | '\\'))
    {
        return Err(problem());
    }
    let Some((scheme, rest)) = trimmed.split_once("://") else {
        return Err(problem());
    };
    if !scheme.eq_ignore_ascii_case("https") {
        return Err(problem());
    }
    let authority = match rest.strip_suffix('/') {
        Some(stripped) => stripped,
        None => rest,
    };
    if authority.is_empty() || authority.contains('/') || authority.contains(':') {
        return Err(problem());
    }
    let host = authority.to_ascii_lowercase();
    let Some(subdomain) = host.strip_suffix(".atlassian.net") else {
        return Err(problem());
    };
    let label_ok = !subdomain.is_empty()
        && !subdomain.contains('.')
        && !subdomain.starts_with('-')
        && !subdomain.ends_with('-')
        && subdomain
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-');
    if !label_ok {
        return Err(problem());
    }
    Ok(format!("https://{host}"))
}

fn filter_resources_for_site<'a>(
    resources: &'a [AccessibleResource],
    requested: Option<&str>,
) -> Result<Vec<&'a AccessibleResource>> {
    let Some(target) = requested else {
        return Ok(resources.iter().collect());
    };
    let matched: Vec<&AccessibleResource> = resources
        .iter()
        .filter(|resource| {
            valid_atlassian_cloud_origin(&resource.url).ok().as_deref() == Some(target)
        })
        .collect();
    if !matched.is_empty() {
        return Ok(matched);
    }
    Err(PlatformError::invalid(format!(
        "the signed-in Atlassian account does not have access to {target}; retry signing in and choose {target}"
    )))
}

impl PlatformService {
    // --- Atlassian OAuth 2.0 (3LO) ---

    pub fn atlassian_oauth_options(&self) -> AtlassianOAuthOptions {
        self.atlassian_oauth.options()
    }

    pub fn atlassian_accounts_list(&self, dir: &Path) -> Result<Vec<AtlassianAccount>> {
        Ok(atlassian_accounts_list(dir)?)
    }

    pub async fn atlassian_sign_in(
        &self,
        dir: &Path,
        custom: Option<CustomAtlassianOAuth>,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<(AtlassianAccount, Vec<JiraConnection>)> {
        self.atlassian_sign_in_for_site(dir, None, custom, cancel, on_stage)
            .await
    }

    pub async fn atlassian_sign_in_for_site(
        &self,
        dir: &Path,
        site_url: Option<&str>,
        custom: Option<CustomAtlassianOAuth>,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<(AtlassianAccount, Vec<JiraConnection>)> {
        let requested_site = site_url.map(valid_atlassian_cloud_origin).transpose()?;
        let auth =
            run_atlassian_oauth(&self.atlassian_oauth, custom.as_ref(), cancel, on_stage).await?;
        check_cancel(cancel)?;
        let selected = filter_resources_for_site(&auth.resources, requested_site.as_deref())?;
        check_cancel(cancel)?;

        let mut prepared = Vec::with_capacity(selected.len());
        for resource in selected {
            check_cancel(cancel)?;
            let site = match requested_site.as_deref() {
                Some(target) => target.to_owned(),
                None => valid_site(&resource.url)
                    .unwrap_or_else(|_| resource.url.trim_end_matches('/').to_owned()),
            };
            let projects = match JiraClient::new(
                JiraKind::Cloud,
                JiraAuthMethod::OauthCloud,
                &site,
                Some(&resource.id),
                Some(&auth.bundle.api_base),
                auth.profile.email.as_deref(),
                &auth.bundle.access_token,
                "",
                Some(auth.profile.account_id.clone()),
            ) {
                Ok(client) => client.projects().await.unwrap_or_default(),
                Err(_) => Vec::new(),
            };
            check_cancel(cancel)?;
            prepared.push((resource, site, projects));
        }

        check_cancel(cancel)?;
        let account = atlassian_account_upsert(
            dir,
            &auth.profile.account_id,
            &auth.profile.name,
            auth.profile.email.as_deref(),
            auth.profile.picture.as_deref(),
            auth.bundle.auth_kind,
            &auth.bundle.client_id,
            auth.bundle.exchange_url.as_deref(),
            auth.callback_port,
            &auth.bundle.scopes,
        )?;
        let bundle_json =
            serde_json::to_string(&auth.bundle).map_err(|error| PlatformError::Secrets {
                detail: format!("failed encoding Atlassian token bundle: {error}"),
            })?;
        self.atlassian_secrets
            .set(&account.id, &bundle_json)
            .map_err(host_cred_error)?;

        let mut connections = Vec::with_capacity(prepared.len());
        for (resource, site, projects) in prepared {
            let connection = jira_connection_upsert_oauth(
                dir,
                JiraKind::Cloud,
                JiraAuthMethod::OauthCloud,
                &account.id,
                Some(&resource.id),
                &site,
                auth.profile.email.as_deref(),
                &auth.profile.name,
                &projects,
                true,
            )?;
            connections.push(connection);
        }
        on_stage(AtlassianOAuthStage::Completed);
        Ok((account, connections))
    }

    pub fn atlassian_account_remove(&self, dir: &Path, account_id: &str) -> Result<()> {
        let _ = self.atlassian_secrets.delete(account_id);
        atlassian_account_remove(dir, account_id)?;
        Ok(())
    }

    pub fn jira_connection_set_enabled(&self, dir: &Path, id: &str, enabled: bool) -> Result<()> {
        jira_connection_set_enabled(dir, id, enabled)?;
        Ok(())
    }

    // --- Legacy & OAuth Connection CRUD ---

    pub fn jira_list(&self, dir: &Path) -> Result<Vec<JiraConnection>> {
        Ok(jira_connections_list(dir)?)
    }

    pub async fn jira_add(&self, dir: &Path, input: NewJiraConnection) -> Result<JiraConnection> {
        let site = valid_site(&input.site)?;
        let token = valid_token(&input.token)?;
        let email = match input.kind {
            JiraKind::Cloud => Some(valid_email(input.email.as_deref().unwrap_or_default())?),
            JiraKind::DataCenter => None,
        };
        let auth_method = match input.kind {
            JiraKind::Cloud => JiraAuthMethod::ApiToken,
            JiraKind::DataCenter => JiraAuthMethod::Pat,
        };
        let (name, projects) = JiraClient::new(
            input.kind,
            auth_method,
            &site,
            None,
            None,
            email.as_deref(),
            &token,
            "",
            None,
        )?
        .identify()
        .await?;
        let connection =
            jira_connection_add(dir, input.kind, &site, email.as_deref(), &name, &projects)?;
        if let Err(error) = self.secrets.set(&account(&connection.id), &token) {
            let _ = jira_connection_remove(dir, &connection.id);
            return Err(secret_error(error));
        }
        Ok(connection)
    }

    pub fn jira_remove(&self, dir: &Path, id: &str) -> Result<()> {
        let connection = self.jira_connection(dir, id)?;
        jira_connection_remove(dir, id)?;
        if connection.auth_method != JiraAuthMethod::OauthCloud {
            self.secrets.delete(&account(id)).map_err(secret_error)?;
        }
        Ok(())
    }

    /// Checks the saved credentials (refreshing OAuth if needed) and updates name and projects.
    pub async fn jira_test(&self, dir: &Path, id: &str) -> Result<String> {
        let connection = self.jira_connection(dir, id)?;
        let (name, projects) = self
            .with_jira_client(
                dir,
                &connection,
                |client| async move { client.identify().await },
            )
            .await?;
        jira_connection_update(dir, id, &name, &projects)?;
        let _ = jira_connection_set_sync_status(dir, id, Some(unix_secs()), None);
        Ok(name)
    }

    pub async fn jira_my_issues(&self, dir: &Path, id: &str) -> Result<JiraIssueList> {
        let connection = self.jira_connection(dir, id)?;
        let listing = self
            .with_jira_client(dir, &connection, |client| async move {
                client.my_issues().await
            })
            .await?;
        Ok(JiraIssueList {
            issues: listing.items,
            total: listing.total,
            capped: listing.capped,
        })
    }

    /// Looks each key up on the sites whose projects include it. A key no site knows, one the
    /// user cannot see, and one whose site failed all come back without an issue; only the
    /// last carries the failure.
    pub async fn jira_issues(&self, dir: &Path, keys: &[String]) -> Result<Vec<JiraIssueLookup>> {
        let mut lookups: Vec<JiraIssueLookup> = keys
            .iter()
            .map(|key| JiraIssueLookup {
                key: key.clone(),
                issue: None,
                failure: None,
            })
            .collect();
        for connection in jira_connections_list(dir)? {
            if !connection.enabled {
                continue;
            }
            let wanted: Vec<String> = keys
                .iter()
                .filter(|key| {
                    connection
                        .projects
                        .iter()
                        .any(|project| project.key == project_of(key))
                })
                .cloned()
                .collect();
            if wanted.is_empty() {
                continue;
            }
            let outcome = self
                .with_jira_client(dir, &connection, |client| {
                    let wanted = wanted.clone();
                    async move {
                        let refs: Vec<&str> = wanted.iter().map(String::as_str).collect();
                        client.issues(&refs).await
                    }
                })
                .await;
            for lookup in lookups
                .iter_mut()
                .filter(|l| wanted.iter().any(|w| w == &l.key))
            {
                if lookup.issue.is_some() {
                    continue;
                }
                match &outcome {
                    Ok(found) => {
                        lookup.issue = found.iter().find(|issue| issue.key == lookup.key).cloned();
                        lookup.failure = None;
                    }
                    Err(error) => {
                        // Fall back to locally cached issue if offline
                        if let Ok(Some(cached)) = jira_issue_get(dir, &connection.id, &lookup.key) {
                            lookup.issue = Some(yforge_core::JiraIssue::from(&cached));
                            lookup.failure = None;
                        } else {
                            lookup.failure = Some(error.to_string());
                        }
                    }
                }
            }
        }
        Ok(lookups)
    }

    // --- Repo Bindings ---

    pub fn jira_repo_binding_get(
        &self,
        dir: &Path,
        repo_path: &str,
    ) -> Result<Option<RepoJiraBinding>> {
        Ok(repo_jira_binding_get(dir, repo_path)?)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn jira_repo_binding_set(
        &self,
        dir: &Path,
        repo_path: &str,
        connection_id: &str,
        project_keys: &[String],
        default_board_id: Option<i64>,
        branch_template: &str,
        auto_transition_on_branch: Option<&str>,
    ) -> Result<RepoJiraBinding> {
        let _ = self.jira_connection(dir, connection_id)?;
        Ok(repo_jira_binding_set(
            dir,
            repo_path,
            connection_id,
            project_keys,
            default_board_id,
            branch_template,
            auto_transition_on_branch,
        )?)
    }

    pub fn jira_repo_binding_remove(&self, dir: &Path, repo_path: &str) -> Result<()> {
        repo_jira_binding_remove(dir, repo_path)?;
        Ok(())
    }

    // --- Agile Boards, Sprints & Delta Sync ---

    pub async fn jira_boards_list(
        &self,
        dir: &Path,
        connection_id: &str,
        project_key: Option<&str>,
        refresh: bool,
    ) -> Result<Vec<JiraBoard>> {
        let connection = self.jira_connection(dir, connection_id)?;
        let cached = jira_boards_list(dir, connection_id)?;
        if !refresh && !cached.is_empty() {
            return Ok(filter_boards_by_project(cached, project_key));
        }
        let fetched = self
            .with_jira_client(dir, &connection, |client| async move {
                client.boards(None).await
            })
            .await?;
        jira_boards_replace(dir, connection_id, &fetched)?;
        Ok(filter_boards_by_project(fetched, project_key))
    }

    /// Reads the cached board snapshot immediately from SQLite (zero network I/O).
    pub fn jira_board_snapshot(
        &self,
        dir: &Path,
        connection_id: &str,
        board_id: Option<i64>,
        sprint_id: Option<i64>,
    ) -> Result<JiraBoardSnapshot> {
        let connection = self.jira_connection(dir, connection_id)?;
        let boards = jira_boards_list(dir, connection_id)?;
        let selected_board = board_id
            .and_then(|id| boards.iter().find(|b| b.board_id == id).cloned())
            .or_else(|| boards.first().cloned());
        let selected_board_id = selected_board.as_ref().map(|b| b.board_id);
        let sprints = match selected_board_id {
            Some(bid) => jira_sprints_list(dir, connection_id, bid)?,
            None => Vec::new(),
        };
        let selected_sprint_id = sprint_id.or_else(|| {
            sprints
                .iter()
                .find(|s| s.state.eq_ignore_ascii_case("active"))
                .or_else(|| sprints.first())
                .map(|s| s.sprint_id)
        });
        let issues =
            jira_issues_list_for_board(dir, connection_id, selected_board_id, selected_sprint_id)?;
        let scope = board_scope_key(selected_board_id, selected_sprint_id);
        let sync_state = jira_sync_state_get(dir, connection_id, &scope)?;
        let pending_outbox = jira_outbox_list(dir, connection_id, None)?;
        Ok(JiraBoardSnapshot {
            connection,
            boards,
            selected_board,
            sprints,
            selected_sprint_id,
            issues,
            sync_state,
            pending_outbox,
        })
    }

    /// Flushes the outbox first, then syncs boards, columns, sprints, and issues (using a
    /// delta `updated >=` JQL cursor when available) under a per-scope single-flight lock.
    pub async fn jira_board_sync(
        &self,
        dir: &Path,
        connection_id: &str,
        board_id: Option<i64>,
        sprint_id: Option<i64>,
        force_full: bool,
    ) -> Result<JiraBoardSnapshot> {
        let lock = self.sync_lock_for(&format!(
            "{connection_id}:{}",
            board_scope_key(board_id, sprint_id)
        ));
        let _guard = lock.lock().await;

        // 1. Flush any ready outbox mutations before pulling so local writes take precedence.
        let _ = self.jira_outbox_flush(dir, connection_id).await;

        let connection = self.jira_connection(dir, connection_id)?;

        // 2. Refresh boards list (preserving existing column definitions if unchanged).
        let existing_boards = jira_boards_list(dir, connection_id)?;
        let boards_outcome = self
            .with_jira_client(dir, &connection, |client| async move {
                client.boards(None).await
            })
            .await;

        let boards = match boards_outcome {
            Ok(mut fetched) => {
                for board in &mut fetched {
                    if let Some(prev) = existing_boards
                        .iter()
                        .find(|b| b.board_id == board.board_id)
                    {
                        board.columns = prev.columns.clone();
                    }
                }
                jira_boards_replace(dir, connection_id, &fetched)?;
                fetched
            }
            Err(error) => {
                let msg = error.to_string();
                let _ = jira_connection_set_sync_status(dir, connection_id, None, Some(&msg));
                let scope = board_scope_key(board_id, sprint_id);
                let _ = jira_sync_state_set(dir, connection_id, &scope, None, None, Some(&msg));
                if !existing_boards.is_empty() {
                    return self.jira_board_snapshot(dir, connection_id, board_id, sprint_id);
                }
                return Err(error);
            }
        };

        let selected_board = board_id
            .and_then(|id| boards.iter().find(|b| b.board_id == id).cloned())
            .or_else(|| boards.first().cloned());

        let Some(selected) = selected_board else {
            let _ = jira_connection_set_sync_status(dir, connection_id, Some(unix_secs()), None);
            return self.jira_board_snapshot(dir, connection_id, None, None);
        };
        let bid = selected.board_id;

        // 3. Fetch column configuration and sprints for the selected board.
        let columns_and_sprints = self
            .with_jira_client(dir, &connection, |client| async move {
                let columns = client.board_columns(bid).await?;
                let sprints = client.board_sprints(bid).await?;
                Ok((columns, sprints))
            })
            .await;

        let sprints = match columns_and_sprints {
            Ok((columns, sprints)) => {
                jira_board_update_columns(dir, connection_id, bid, &columns)?;
                jira_sprints_replace(dir, connection_id, bid, &sprints)?;
                sprints
            }
            Err(error) => {
                let msg = error.to_string();
                let scope = board_scope_key(Some(bid), sprint_id);
                let _ = jira_sync_state_set(dir, connection_id, &scope, None, None, Some(&msg));
                let _ = jira_connection_set_sync_status(dir, connection_id, None, Some(&msg));
                return self.jira_board_snapshot(dir, connection_id, Some(bid), sprint_id);
            }
        };

        let chosen_sprint = sprint_id.or_else(|| {
            sprints
                .iter()
                .find(|s| s.state.eq_ignore_ascii_case("active"))
                .or_else(|| sprints.first())
                .map(|s| s.sprint_id)
        });
        let scope = board_scope_key(Some(bid), chosen_sprint);

        // 4. Delta JQL sync if we already have cached issues and a cursor for this scope.
        let prev_state = jira_sync_state_get(dir, connection_id, &scope)?;
        let has_cached_issues =
            !jira_issues_list_for_board(dir, connection_id, Some(bid), chosen_sprint)?.is_empty();
        let delta_cursor = if force_full || !has_cached_issues {
            None
        } else {
            prev_state.and_then(|s| s.cursor)
        };

        let sync_start = unix_secs();
        let issues_outcome = self
            .with_jira_client(dir, &connection, |client| {
                let cursor_owned = delta_cursor.clone();
                async move {
                    client
                        .board_issues(bid, chosen_sprint, cursor_owned.as_deref())
                        .await
                }
            })
            .await;

        match issues_outcome {
            Ok(fetched_issues) => {
                jira_issues_upsert(dir, &fetched_issues)?;
                // Subtract 60s for clock skew safety on the next delta sync.
                let next_cursor = format_utc_jql(sync_start.saturating_sub(60));
                jira_sync_state_set(dir, connection_id, &scope, Some(&next_cursor), None, None)?;
                let _ = jira_connection_set_sync_status(dir, connection_id, Some(sync_start), None);
            }
            Err(error) => {
                let msg = error.to_string();
                let _ = jira_sync_state_set(dir, connection_id, &scope, None, None, Some(&msg));
                let _ = jira_connection_set_sync_status(dir, connection_id, None, Some(&msg));
            }
        }

        self.jira_board_snapshot(dir, connection_id, Some(bid), chosen_sprint)
    }

    // --- Issue Detail, Transitions, Comments & Assignment ---

    pub async fn jira_issue_get(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        refresh: bool,
    ) -> Result<JiraIssueFull> {
        let connection = self.jira_connection(dir, connection_id)?;
        let cached = jira_issue_get(dir, connection_id, issue_key)?;
        let mut transitions: Vec<JiraTransition> = Vec::new();

        if refresh || cached.is_none() {
            let key_owned = issue_key.to_owned();
            let live = self
                .with_jira_client(dir, &connection, |client| {
                    let key_owned = key_owned.clone();
                    async move {
                        let (detail, comments) = client.issue_detail(&key_owned).await?;
                        let tr = client
                            .issue_transitions(&key_owned)
                            .await
                            .unwrap_or_default();
                        Ok((detail, comments, tr))
                    }
                })
                .await;
            match live {
                Ok((mut detail, comments, tr)) => {
                    if let Some(prev) = &cached {
                        if detail.board_id.is_none() {
                            detail.board_id = prev.board_id;
                        }
                        if detail.sprint_id.is_none() {
                            detail.sprint_id = prev.sprint_id;
                        }
                    }
                    jira_issues_upsert(dir, &[detail])?;
                    jira_comments_replace(dir, connection_id, issue_key, &comments)?;
                    transitions = tr;
                }
                Err(error) => {
                    if cached.is_none() {
                        return Err(error);
                    }
                }
            }
        } else {
            let key_owned = issue_key.to_owned();
            if let Ok(tr) = self
                .with_jira_client(dir, &connection, |client| {
                    let key_owned = key_owned.clone();
                    async move { client.issue_transitions(&key_owned).await }
                })
                .await
            {
                transitions = tr;
            }
        }

        let issue = jira_issue_get(dir, connection_id, issue_key)?.ok_or_else(|| {
            PlatformError::NotFound {
                detail: format!("Jira issue `{issue_key}` not found"),
            }
        })?;
        let comments = jira_comments_list(dir, connection_id, issue_key)?;
        let pending_outbox = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        Ok(JiraIssueFull {
            issue,
            comments,
            transitions,
            pending_outbox,
        })
    }

    pub async fn jira_issue_transitions(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
    ) -> Result<Vec<JiraTransition>> {
        let connection = self.jira_connection(dir, connection_id)?;
        let key_owned = issue_key.to_owned();
        self.with_jira_client(dir, &connection, |client| {
            let key_owned = key_owned.clone();
            async move { client.issue_transitions(&key_owned).await }
        })
        .await
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn jira_issue_transition(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        transition_id: &str,
        to_status_id: &str,
        to_status_name: &str,
        to_status_category: JiraStatusCategory,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        jira_outbox_enqueue_transition(
            dir,
            connection_id,
            issue_key,
            transition_id,
            to_status_id,
            to_status_name,
            to_status_category,
        )?;
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        self.jira_issue_get(dir, connection_id, issue_key, refresh)
            .await
    }

    pub async fn jira_comment_add(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        body_text: &str,
    ) -> Result<JiraIssueFull> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(PlatformError::invalid("comment text cannot be empty"));
        }
        let connection = self.jira_connection(dir, connection_id)?;
        let created_iso = format_utc_iso(unix_secs());
        jira_outbox_enqueue_add_comment(
            dir,
            connection_id,
            issue_key,
            &connection.display_name,
            trimmed,
            &created_iso,
        )?;
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        self.jira_issue_get(dir, connection_id, issue_key, refresh)
            .await
    }

    pub async fn jira_comment_edit(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        comment_id: &str,
        body_text: &str,
    ) -> Result<JiraIssueFull> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(PlatformError::invalid("comment text cannot be empty"));
        }
        let _ = self.jira_connection(dir, connection_id)?;
        jira_outbox_enqueue_edit_comment(dir, connection_id, issue_key, comment_id, trimmed)?;
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        self.jira_issue_get(dir, connection_id, issue_key, refresh)
            .await
    }

    pub async fn jira_comment_delete(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        comment_id: &str,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        jira_outbox_enqueue_delete_comment(dir, connection_id, issue_key, comment_id)?;
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        self.jira_issue_get(dir, connection_id, issue_key, refresh)
            .await
    }

    pub async fn jira_issue_assign(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        account_id: Option<&str>,
        display_name: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        jira_outbox_enqueue_assign(dir, connection_id, issue_key, account_id, display_name)?;
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        self.jira_issue_get(dir, connection_id, issue_key, refresh)
            .await
    }

    pub async fn jira_assignable_users(
        &self,
        dir: &Path,
        connection_id: &str,
        project_key: &str,
    ) -> Result<Vec<JiraAssignableUser>> {
        let connection = self.jira_connection(dir, connection_id)?;
        let project = project_key.to_owned();
        self.with_jira_client(dir, &connection, |client| {
            let project = project.clone();
            async move { client.assignable_users(&project).await }
        })
        .await
    }

    // --- Transactional Outbox Engine ---

    pub fn jira_outbox_list(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: Option<&str>,
    ) -> Result<Vec<JiraOutboxItem>> {
        Ok(jira_outbox_list(dir, connection_id, issue_key)?)
    }

    pub async fn jira_outbox_flush(
        &self,
        dir: &Path,
        connection_id: &str,
    ) -> Result<Vec<JiraOutboxItem>> {
        let lock = self.sync_lock_for(&format!("outbox:{connection_id}"));
        let _guard = lock.lock().await;
        self.flush_outbox_locked(dir, connection_id, false).await
    }

    pub async fn jira_outbox_retry(
        &self,
        dir: &Path,
        connection_id: &str,
        outbox_id: &str,
    ) -> Result<Vec<JiraOutboxItem>> {
        let lock = self.sync_lock_for(&format!("outbox:{connection_id}"));
        let _guard = lock.lock().await;
        jira_outbox_mark(dir, outbox_id, JiraOutboxStatus::Pending, 0, 0, None)?;
        self.flush_outbox_locked(dir, connection_id, true).await
    }

    pub fn jira_outbox_discard(&self, dir: &Path, outbox_id: &str) -> Result<()> {
        jira_outbox_delete(dir, outbox_id)?;
        Ok(())
    }

    async fn flush_outbox_locked(
        &self,
        dir: &Path,
        connection_id: &str,
        force: bool,
    ) -> Result<Vec<JiraOutboxItem>> {
        let connection = self.jira_connection(dir, connection_id)?;
        let items = jira_outbox_list(dir, connection_id, None)?;
        let now = unix_secs();

        for item in items {
            if item.status == JiraOutboxStatus::DeadLetter {
                continue;
            }
            if !force && item.next_retry_at > now {
                continue;
            }
            let payload: Value = serde_json::from_str(&item.payload_json).unwrap_or(Value::Null);
            jira_outbox_mark(
                dir,
                &item.id,
                JiraOutboxStatus::InFlight,
                item.attempts,
                item.next_retry_at,
                item.last_error.as_deref(),
            )?;

            let result = self
                .execute_outbox_item(dir, &connection, &item, &payload)
                .await;

            match result {
                Ok(()) => {
                    jira_outbox_delete(dir, &item.id)?;
                }
                Err(error) => {
                    let attempts = item.attempts.saturating_add(1);
                    let err_text = error.to_string();
                    if is_permanent_outbox_error(&error) {
                        jira_outbox_mark(
                            dir,
                            &item.id,
                            JiraOutboxStatus::DeadLetter,
                            attempts,
                            0,
                            Some(&err_text),
                        )?;
                    } else {
                        let next_retry = unix_secs().saturating_add(backoff_secs(attempts));
                        jira_outbox_mark(
                            dir,
                            &item.id,
                            JiraOutboxStatus::Failed,
                            attempts,
                            next_retry,
                            Some(&err_text),
                        )?;
                    }
                }
            }
        }

        Ok(jira_outbox_list(dir, connection_id, None)?)
    }

    async fn execute_outbox_item(
        &self,
        dir: &Path,
        connection: &JiraConnection,
        item: &JiraOutboxItem,
        payload: &Value,
    ) -> Result<()> {
        match item.op {
            JiraOutboxOp::Transition => {
                let transition_id = payload
                    .get("transition_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PlatformError::invalid("missing transition_id"))?
                    .to_owned();
                let to_status_id = payload
                    .get("to_status_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let to_status_name = payload
                    .get("to_status_name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned();
                let issue_key = item.issue_key.clone();
                let attempts = item.attempts;
                self.with_jira_client(dir, connection, |client| {
                    let transition_id = transition_id.clone();
                    let to_status_id = to_status_id.clone();
                    let to_status_name = to_status_name.clone();
                    let issue_key = issue_key.clone();
                    async move {
                        // On retry, verify whether the transition already succeeded remotely.
                        if attempts > 0 {
                            if let Ok((remote, _)) = client.issue_detail(&issue_key).await {
                                if (!to_status_id.is_empty() && remote.status_id == to_status_id)
                                    || (!to_status_name.is_empty()
                                        && remote.status.eq_ignore_ascii_case(&to_status_name))
                                {
                                    return Ok(());
                                }
                            }
                        }
                        client.transition_issue(&issue_key, &transition_id).await
                    }
                })
                .await
            }
            JiraOutboxOp::AddComment => {
                let body_text = payload
                    .get("body_text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PlatformError::invalid("missing comment body_text"))?
                    .to_owned();
                let issue_key = item.issue_key.clone();
                let attempts = item.attempts;
                let created = self
                    .with_jira_client(dir, connection, |client| {
                        let body_text = body_text.clone();
                        let issue_key = issue_key.clone();
                        async move {
                            // On retry, deduplicate if our identical comment already landed.
                            if attempts > 0 {
                                if let Ok(existing) = client.issue_comments(&issue_key).await {
                                    if let Some(found) = existing.into_iter().rev().find(|c| {
                                        c.is_mine && c.body_text.trim() == body_text.trim()
                                    }) {
                                        return Ok(found);
                                    }
                                }
                            }
                            client.add_comment(&issue_key, &body_text).await
                        }
                    })
                    .await?;
                let _ = jira_comment_delete_by_outbox(dir, &connection.id, &item.id);
                let mut current = jira_comments_list(dir, &connection.id, &item.issue_key)?;
                current.retain(|c| c.comment_id != created.comment_id);
                current.push(created);
                jira_comments_replace(dir, &connection.id, &item.issue_key, &current)?;
                Ok(())
            }
            JiraOutboxOp::EditComment => {
                let comment_id = payload
                    .get("comment_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PlatformError::invalid("missing comment_id"))?
                    .to_owned();
                let body_text = payload
                    .get("body_text")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PlatformError::invalid("missing comment body_text"))?
                    .to_owned();
                let issue_key = item.issue_key.clone();
                let updated = self
                    .with_jira_client(dir, connection, |client| {
                        let comment_id = comment_id.clone();
                        let body_text = body_text.clone();
                        let issue_key = issue_key.clone();
                        async move {
                            client
                                .edit_comment(&issue_key, &comment_id, &body_text)
                                .await
                        }
                    })
                    .await?;
                let mut current = jira_comments_list(dir, &connection.id, &item.issue_key)?;
                if let Some(slot) = current
                    .iter_mut()
                    .find(|c| c.comment_id == updated.comment_id)
                {
                    *slot = updated;
                } else {
                    current.push(updated);
                }
                jira_comments_replace(dir, &connection.id, &item.issue_key, &current)?;
                Ok(())
            }
            JiraOutboxOp::DeleteComment => {
                let comment_id = payload
                    .get("comment_id")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PlatformError::invalid("missing comment_id"))?
                    .to_owned();
                let issue_key = item.issue_key.clone();
                let outcome = self
                    .with_jira_client(dir, connection, |client| {
                        let comment_id = comment_id.clone();
                        let issue_key = issue_key.clone();
                        async move { client.delete_comment(&issue_key, &comment_id).await }
                    })
                    .await;
                match outcome {
                    Ok(()) | Err(PlatformError::NotFound { .. }) => Ok(()),
                    Err(error) => Err(error),
                }
            }
            JiraOutboxOp::Assign => {
                let account_id = payload
                    .get("account_id")
                    .and_then(Value::as_str)
                    .map(str::to_owned);
                let issue_key = item.issue_key.clone();
                self.with_jira_client(dir, connection, |client| {
                    let account_id = account_id.clone();
                    let issue_key = issue_key.clone();
                    async move { client.assign_issue(&issue_key, account_id.as_deref()).await }
                })
                .await
            }
        }
    }

    // --- Single-flight OAuth token refresh & client construction ---

    fn jira_connection(&self, dir: &Path, id: &str) -> Result<JiraConnection> {
        self.jira_list(dir)?
            .into_iter()
            .find(|connection| connection.id == id)
            .ok_or_else(|| PlatformError::invalid(format!("there is no Jira connection `{id}`")))
    }

    fn load_atlassian_bundle(&self, account_id: &str, host: &str) -> Result<AtlassianTokenBundle> {
        let raw = self
            .atlassian_secrets
            .get(account_id)
            .map_err(host_cred_error)?
            .ok_or_else(|| PlatformError::AuthFailed {
                host: host.to_owned(),
                detail: "no Atlassian OAuth credentials are stored; sign in with Atlassian again"
                    .to_owned(),
            })?;
        serde_json::from_str(&raw).map_err(|error| PlatformError::Secrets {
            detail: format!("stored Atlassian credentials could not be read: {error}"),
        })
    }

    async fn ensure_fresh_bundle(
        &self,
        account_id: &str,
        host: &str,
        force_if_matches: Option<&str>,
    ) -> Result<AtlassianTokenBundle> {
        let current = self.load_atlassian_bundle(account_id, host)?;
        let needs_refresh = match force_if_matches {
            Some(rejected) => current.access_token == rejected,
            None => current.expired(now_ms()),
        };
        if !needs_refresh {
            return Ok(current);
        }

        let lock = self.refresh_lock_for(account_id);
        let _guard = lock.lock().await;

        // Re-read after acquiring the per-account single-flight lock: another caller may have rotated it.
        let latest = self.load_atlassian_bundle(account_id, host)?;
        let still_needs_refresh = match force_if_matches {
            Some(rejected) => latest.access_token == rejected,
            None => latest.expired(now_ms()),
        };
        if !still_needs_refresh {
            return Ok(latest);
        }

        let cancel = CancelToken::default();
        let rotated = refresh_atlassian_bundle(&latest, &cancel).await?;
        let encoded = serde_json::to_string(&rotated).map_err(|error| PlatformError::Secrets {
            detail: format!("failed encoding rotated Atlassian token bundle: {error}"),
        })?;
        // Persist rotated refresh token BEFORE releasing the lock!
        self.atlassian_secrets
            .set(account_id, &encoded)
            .map_err(host_cred_error)?;
        Ok(rotated)
    }

    async fn build_jira_client(
        &self,
        dir: &Path,
        connection: &JiraConnection,
        force_refresh_token: Option<&str>,
    ) -> Result<(JiraClient, Option<String>)> {
        if connection.auth_method == JiraAuthMethod::OauthCloud {
            let account_id =
                connection
                    .account_id
                    .as_deref()
                    .ok_or_else(|| PlatformError::AuthFailed {
                        host: connection.host.clone(),
                        detail: "Jira Cloud OAuth connection is missing its Atlassian account"
                            .to_owned(),
                    })?;
            let bundle = self
                .ensure_fresh_bundle(account_id, &connection.host, force_refresh_token)
                .await?;
            let self_account_id = atlassian_account_get(dir, account_id)
                .ok()
                .flatten()
                .map(|acc| acc.account_id);
            let client = JiraClient::new(
                connection.kind,
                connection.auth_method,
                &connection.site,
                connection.cloud_id.as_deref(),
                Some(&bundle.api_base),
                connection.email.as_deref(),
                &bundle.access_token,
                &connection.id,
                self_account_id,
            )?;
            return Ok((client, Some(bundle.access_token)));
        }

        let token = self
            .secrets
            .get(&account(&connection.id))
            .map_err(secret_error)?
            .ok_or_else(|| PlatformError::AuthFailed {
                host: connection.host.clone(),
                detail: "no access token is stored for this connection".to_owned(),
            })?;
        let client = JiraClient::new(
            connection.kind,
            connection.auth_method,
            &connection.site,
            None,
            None,
            connection.email.as_deref(),
            &token,
            &connection.id,
            None,
        )?;
        Ok((client, None))
    }

    async fn with_jira_client<T, F, Fut>(
        &self,
        dir: &Path,
        connection: &JiraConnection,
        mut op: F,
    ) -> Result<T>
    where
        F: FnMut(JiraClient) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        let (client, oauth_token) = self.build_jira_client(dir, connection, None).await?;
        match op(client).await {
            Ok(value) => Ok(value),
            Err(PlatformError::AuthFailed { .. }) if oauth_token.is_some() => {
                let (refreshed_client, _) = self
                    .build_jira_client(dir, connection, oauth_token.as_deref())
                    .await?;
                op(refreshed_client).await
            }
            Err(error) => Err(error),
        }
    }
}

fn filter_boards_by_project(boards: Vec<JiraBoard>, project_key: Option<&str>) -> Vec<JiraBoard> {
    match project_key {
        Some(key) if !key.trim().is_empty() => boards
            .into_iter()
            .filter(|b| {
                b.project_key
                    .as_deref()
                    .is_some_and(|pk| pk.eq_ignore_ascii_case(key))
            })
            .collect(),
        _ => boards,
    }
}

#[cfg(test)]
mod tests {
    use super::{format_utc_iso, format_utc_jql, valid_site};

    #[test]
    fn a_site_is_normalised_to_scheme_lower_case_host_and_path_without_a_trailing_slash() {
        for (input, expected) in [
            (
                "https://Your-Site.Atlassian.NET/",
                "https://your-site.atlassian.net",
            ),
            ("your-site.atlassian.net", "https://your-site.atlassian.net"),
            (
                "  HTTPS://jira.example.com:8443/Jira//  ",
                "https://jira.example.com:8443/Jira",
            ),
            ("http://127.0.0.1:9000", "http://127.0.0.1:9000"),
        ] {
            assert_eq!(valid_site(input).unwrap(), expected, "{input}");
        }
    }

    #[test]
    fn utc_formatters_produce_expected_jira_timestamps() {
        // 2026-01-01 00:00:00 UTC = 1767225600
        assert_eq!(format_utc_jql(1_767_225_600), "2026-01-01 00:00");
        assert_eq!(
            format_utc_iso(1_767_225_600 + 3665),
            "2026-01-01T01:01:05.000+0000"
        );
    }
}
