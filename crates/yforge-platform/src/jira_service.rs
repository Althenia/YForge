use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;
use yforge_core::{
    atlassian_account_get, atlassian_account_remove, atlassian_account_upsert,
    atlassian_accounts_list, jira_attachments_list, jira_attachments_replace,
    jira_board_update_columns, jira_boards_list, jira_boards_replace,
    jira_comment_delete_by_outbox, jira_comments_list, jira_comments_replace, jira_connection_add,
    jira_connection_remove, jira_connection_set_enabled, jira_connection_set_sync_status,
    jira_connection_update, jira_connection_upsert_oauth, jira_connections_list, jira_draft_delete,
    jira_draft_get, jira_draft_save, jira_issue_get, jira_issues_list_for_board,
    jira_issues_search_cached, jira_issues_upsert, jira_outbox_delete,
    jira_outbox_enqueue_add_comment_idempotent, jira_outbox_enqueue_assign_idempotent,
    jira_outbox_enqueue_delete_comment, jira_outbox_enqueue_edit_comment_idempotent,
    jira_outbox_enqueue_edit_issue, jira_outbox_enqueue_transition_idempotent, jira_outbox_list,
    jira_outbox_mark, jira_outbox_receipt_get, jira_outbox_receipt_record,
    jira_remote_links_replace, jira_sprints_list, jira_sprints_replace, jira_sync_state_get,
    jira_sync_state_set, repo_jira_binding_get, repo_jira_binding_remove, repo_jira_binding_set,
    AtlassianAccount, AtlassianAccountSummary, AtlassianAuthKind, AtlassianOAuthOptions,
    AtlassianOAuthStage, CancelToken, JiraAssignableUser, JiraAttachment, JiraAttachmentDownload,
    JiraAuthMethod, JiraBoard, JiraBoardSnapshot, JiraCapabilities, JiraCloudConnectResult,
    JiraComment, JiraConnection, JiraIssue, JiraIssueDetail, JiraIssueDraft, JiraIssueFull,
    JiraIssueList, JiraIssueLookup, JiraIssueUpdateInput, JiraKind, JiraOutboxItem, JiraOutboxOp,
    JiraOutboxStatus, JiraProject, JiraRemoteLink, JiraStatusCategory, JiraTransition,
    RepoJiraBinding,
};

use crate::atlassian_oauth::{
    refresh_atlassian_bundle, run_atlassian_oauth, AccessibleResource, AtlassianTokenBundle,
    CustomAtlassianOAuth,
};
use crate::error::{PlatformError, Result};
use crate::http::scheme_for;
use crate::jira::{build_search_jql, AttachmentFetch, JiraClient, MAX_ATTACHMENT_BYTES};
use crate::jira_mcp::{
    JiraMcpAttachment, JiraMcpCapabilities, JiraMcpComment, JiraMcpIssueDetail,
    JiraMcpIssueEditInput, JiraMcpIssueSummary, JiraMcpRemoteLink, JiraMcpTransition, JiraMcpUser,
};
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

fn is_mcp_connection(connection: &JiraConnection) -> bool {
    connection.auth_method == JiraAuthMethod::McpOauth
}

fn is_oauth_auth_method(auth_method: JiraAuthMethod) -> bool {
    matches!(
        auth_method,
        JiraAuthMethod::McpOauth
            | JiraAuthMethod::OauthCloud
            | JiraAuthMethod::Oauth
            | JiraAuthMethod::OauthDc
    )
}

fn mcp_status_category(cat: &str) -> JiraStatusCategory {
    match cat.trim().to_ascii_lowercase().as_str() {
        "done" => JiraStatusCategory::Done,
        "in_progress" | "indeterminate" => JiraStatusCategory::InProgress,
        _ => JiraStatusCategory::ToDo,
    }
}

fn mcp_capabilities_to_core(caps: &JiraMcpCapabilities) -> JiraCapabilities {
    JiraCapabilities {
        can_search: caps.can_search,
        can_comment: caps.can_comment,
        can_transition: caps.can_transition,
        can_edit_issue: caps.can_edit_issue,
        can_assign: caps.can_assign,
        can_download_attachments: caps.can_download_attachments,
    }
}

fn mcp_issue_summary_to_core(connection_id: &str, item: JiraMcpIssueSummary) -> JiraIssue {
    JiraIssue {
        key: item.key,
        summary: item.summary,
        status: item.status,
        status_category: mcp_status_category(&item.status_category),
        issue_type: item.issue_type,
        project: item.project,
        assignee: item.assignee,
        updated_at: item.updated_at,
        web_url: item.web_url,
        connection_id: connection_id.to_owned(),
    }
}

fn mcp_attachment_to_core(att: JiraMcpAttachment) -> JiraAttachment {
    JiraAttachment {
        id: att.id,
        filename: att.filename,
        mime_type: (!att.mime_type.trim().is_empty()).then_some(att.mime_type),
        size_bytes: att.size_bytes,
        author_name: att.author_name,
        created_at: (!att.created_at.trim().is_empty()).then_some(att.created_at),
        content_url: att.content_url.unwrap_or_default(),
        thumbnail_url: att.thumbnail_url,
        downloadable: att.downloadable,
    }
}

fn mcp_remote_link_to_core(link: JiraMcpRemoteLink) -> JiraRemoteLink {
    JiraRemoteLink {
        id: link.id,
        title: link.title,
        url: link.url,
        relationship: link.relationship,
        icon_url: link.icon_url,
        summary: link.summary,
    }
}

fn mcp_transition_to_core(tr: JiraMcpTransition) -> JiraTransition {
    JiraTransition {
        id: tr.id,
        name: tr.name,
        to_status_id: tr.to_status.clone(),
        to_status_name: tr.to_status,
        to_status_category: mcp_status_category(&tr.to_category),
        has_required_fields: false,
    }
}

fn mcp_user_to_assignable(user: JiraMcpUser) -> JiraAssignableUser {
    JiraAssignableUser {
        account_id: user.account_id,
        display_name: user.display_name,
        email: user.email,
    }
}

fn mcp_comment_to_core(
    connection_id: &str,
    issue_key: &str,
    self_account_id: Option<&str>,
    comment: JiraMcpComment,
) -> JiraComment {
    let is_mine = match (self_account_id, comment.author_account_id.as_deref()) {
        (Some(me), Some(author)) => me == author,
        _ => false,
    };
    JiraComment {
        connection_id: connection_id.to_owned(),
        comment_id: comment.id,
        issue_key: issue_key.to_owned(),
        author_id: comment.author_account_id,
        author_name: comment.author_name,
        body_adf: comment
            .body_adf
            .and_then(|v| serde_json::to_string(&v).ok()),
        body_text: comment.body_text,
        created_at: comment.created_at,
        updated_at: comment.updated_at,
        is_mine,
        pending_outbox_id: None,
    }
}

fn mcp_detail_to_core(
    connection_id: &str,
    d: JiraMcpIssueDetail,
    capabilities: JiraCapabilities,
    self_account_id: Option<&str>,
) -> (JiraIssueDetail, Vec<JiraComment>, Vec<JiraAttachment>) {
    let key = d.key.clone();
    let attachments: Vec<JiraAttachment> = d
        .attachments
        .into_iter()
        .map(mcp_attachment_to_core)
        .collect();
    let comments: Vec<JiraComment> = d
        .comments
        .into_iter()
        .map(|c| mcp_comment_to_core(connection_id, &key, self_account_id, c))
        .collect();
    let updated_raw = d.updated_at.clone().unwrap_or_default();
    let detail = JiraIssueDetail {
        connection_id: connection_id.to_owned(),
        key: d.key.clone(),
        issue_id: d.key,
        summary: d.summary,
        description_adf: d
            .description_adf
            .and_then(|v| serde_json::to_string(&v).ok()),
        description_text: d.description_text,
        status_id: d.status.clone(),
        status: d.status,
        status_category: mcp_status_category(&d.status_category),
        issue_type: d.issue_type,
        priority: d.priority,
        project: d.project_key,
        assignee_id: d.assignee_account_id,
        assignee: d.assignee_name,
        reporter_name: d.reporter_name,
        reporter_avatar: d.reporter_avatar,
        created_at: d.created_at,
        updated_at_remote: d.updated_at,
        sprint_id: None,
        board_id: None,
        labels: d.labels,
        parent_key: d.parent_key,
        parent_summary: d.parent_summary,
        updated_at: updated_raw,
        web_url: d.web_url,
        synced_at: unix_secs(),
        attachments: attachments.clone(),
        remote_links: Vec::new(),
        capabilities,
    };
    (detail, comments, attachments)
}

fn safe_file_component(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.replace("..", "_");
    let trimmed = cleaned.trim_matches('.');
    if trimmed.is_empty() {
        "attachment".to_owned()
    } else {
        trimmed.chars().take(120).collect()
    }
}

pub(crate) fn valid_browser_only_url(url: &str) -> Result<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_whitespace) {
        return Err(PlatformError::invalid(
            "attachment browser URL must be a valid https:// address",
        ));
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        PlatformError::invalid("attachment browser URL must be a valid https:// address")
    })?;
    if parsed.scheme() != "https" || parsed.host_str().is_none() {
        return Err(PlatformError::invalid(
            "attachment browser URL must use https://",
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(PlatformError::invalid(
            "attachment browser URL must not contain embedded credentials",
        ));
    }
    Ok(parsed.to_string())
}

fn mcp_account_and_cloud<'a>(
    dir: &Path,
    connection: &'a JiraConnection,
) -> Result<(String, &'a str)> {
    let raw_account_id =
        connection
            .account_id
            .as_deref()
            .ok_or_else(|| PlatformError::AuthFailed {
                host: connection.host.clone(),
                detail: "Jira Cloud MCP connection is missing its Atlassian account".to_owned(),
            })?;
    let account_id = atlassian_account_get(dir, raw_account_id)
        .ok()
        .flatten()
        .map(|acc| acc.account_id)
        .unwrap_or_else(|| {
            raw_account_id
                .strip_prefix("atlassian-")
                .unwrap_or(raw_account_id)
                .to_owned()
        });
    let cloud_id = connection
        .cloud_id
        .as_deref()
        .ok_or_else(|| PlatformError::AuthFailed {
            host: connection.host.clone(),
            detail: "Jira Cloud MCP connection is missing its cloud_id".to_owned(),
        })?;
    Ok((account_id, cloud_id))
}

impl PlatformService {
    // --- Atlassian OAuth 2.0 (3LO) ---

    pub fn atlassian_oauth_options(&self) -> AtlassianOAuthOptions {
        self.atlassian_oauth.options()
    }

    pub fn atlassian_accounts_list(&self, dir: &Path) -> Result<Vec<AtlassianAccount>> {
        Ok(atlassian_accounts_list(dir)?)
    }

    pub async fn jira_cloud_connect(
        &self,
        dir: &Path,
        site_url: Option<&str>,
        cancel: &CancelToken,
        on_stage: &(dyn Fn(AtlassianOAuthStage) + Send + Sync),
    ) -> Result<JiraCloudConnectResult> {
        let mcp_result = self
            .jira_mcp_connect_cloud(dir, site_url, cancel, on_stage)
            .await?;
        check_cancel(cancel)?;

        let mut scopes_list: Vec<String> = Vec::new();
        for site in &mcp_result.sites {
            for scope in &site.scopes {
                if !scopes_list.iter().any(|existing| existing == scope) {
                    scopes_list.push(scope.clone());
                }
            }
        }
        let scopes_joined = scopes_list.join(" ");
        let account = atlassian_account_upsert(
            dir,
            &mcp_result.user.account_id,
            &mcp_result.user.display_name,
            mcp_result.user.email.as_deref(),
            mcp_result.user.avatar_url.as_deref(),
            AtlassianAuthKind::McpOauth,
            "atlassian-remote-mcp-v2",
            None,
            0,
            &scopes_joined,
        )?;

        let mut connections = Vec::with_capacity(mcp_result.sites.len());
        for site in &mcp_result.sites {
            let normalized_site =
                valid_site(&site.url).unwrap_or_else(|_| site.url.trim_end_matches('/').to_owned());
            let projects = self
                .jira_mcp_list_projects(dir, &mcp_result.user.account_id, &site.cloud_id)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|p| JiraProject {
                    key: p.key,
                    name: p.name,
                })
                .collect::<Vec<_>>();
            let connection = jira_connection_upsert_oauth(
                dir,
                JiraKind::Cloud,
                JiraAuthMethod::McpOauth,
                &account.id,
                Some(&site.cloud_id),
                &normalized_site,
                mcp_result.user.email.as_deref(),
                &mcp_result.user.display_name,
                &projects,
                true,
            )?;
            connections.push(connection);
        }

        let selected_connection_id = connections.first().map(|conn| conn.id.clone());
        Ok(JiraCloudConnectResult {
            account,
            connections,
            selected_connection_id,
        })
    }

    pub fn jira_accounts_list(&self, dir: &Path) -> Result<Vec<AtlassianAccountSummary>> {
        let accounts = atlassian_accounts_list(dir)?;
        let all_connections = jira_connections_list(dir)?;
        let mcp_accounts = self.jira_mcp_accounts(dir).unwrap_or_default();
        let summaries = accounts
            .into_iter()
            .map(|account| {
                let connections: Vec<JiraConnection> = all_connections
                    .iter()
                    .filter(|conn| conn.account_id.as_deref() == Some(account.id.as_str()))
                    .cloned()
                    .collect();
                let (status, warning) = if account.auth_kind == AtlassianAuthKind::McpOauth {
                    let present = mcp_accounts
                        .iter()
                        .any(|m| m.account_id == account.account_id);
                    if present {
                        ("connected".to_owned(), None)
                    } else {
                        (
                            "needs_reauth".to_owned(),
                            Some("MCP session credentials are missing; sign in again".to_owned()),
                        )
                    }
                } else {
                    match self.atlassian_secrets.get(&account.id) {
                        Ok(Some(_)) => ("connected".to_owned(), None),
                        Ok(None) => (
                            "needs_reauth".to_owned(),
                            Some("OAuth credentials are missing; sign in again".to_owned()),
                        ),
                        Err(err) => ("error".to_owned(), Some(err.to_string())),
                    }
                };
                AtlassianAccountSummary {
                    account,
                    connections,
                    status,
                    warning,
                }
            })
            .collect();
        Ok(summaries)
    }

    pub async fn jira_account_disconnect(&self, dir: &Path, account_id: &str) -> Result<()> {
        let accounts = atlassian_accounts_list(dir)?;
        let target = accounts
            .into_iter()
            .find(|acc| acc.id == account_id || acc.account_id == account_id)
            .ok_or_else(|| {
                PlatformError::invalid(format!("there is no Atlassian account `{account_id}`"))
            })?;
        if target.auth_kind == AtlassianAuthKind::McpOauth {
            let _ = self
                .jira_mcp_disconnect_account(dir, &target.account_id)
                .await;
        } else {
            let _ = self.atlassian_secrets.delete(&target.id);
        }
        let all_connections = jira_connections_list(dir)?;
        for conn in all_connections {
            if conn.account_id.as_deref() == Some(target.id.as_str()) {
                let _ = jira_connection_remove(dir, &conn.id);
            }
        }
        atlassian_account_remove(dir, &target.id)?;
        Ok(())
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
        if !is_oauth_auth_method(connection.auth_method) {
            self.secrets.delete(&account(id)).map_err(secret_error)?;
        }
        Ok(())
    }

    /// Checks the saved credentials (refreshing OAuth if needed) and updates name and projects.
    pub async fn jira_test(&self, dir: &Path, id: &str) -> Result<String> {
        let connection = self.jira_connection(dir, id)?;
        let (name, projects) = if is_mcp_connection(&connection) {
            let (acct, cloud_id) = mcp_account_and_cloud(dir, &connection)?;
            let projects = self
                .jira_mcp_list_projects(dir, &acct, cloud_id)
                .await?
                .into_iter()
                .map(|p| JiraProject {
                    key: p.key,
                    name: p.name,
                })
                .collect::<Vec<_>>();
            (connection.display_name.clone(), projects)
        } else {
            self.with_jira_client(
                dir,
                &connection,
                |client| async move { client.identify().await },
            )
            .await?
        };
        jira_connection_update(dir, id, &name, &projects)?;
        let _ = jira_connection_set_sync_status(dir, id, Some(unix_secs()), None);
        Ok(name)
    }

    pub async fn jira_my_issues(&self, dir: &Path, id: &str) -> Result<JiraIssueList> {
        let connection = self.jira_connection(dir, id)?;
        if is_mcp_connection(&connection) {
            let (acct, cloud_id) = mcp_account_and_cloud(dir, &connection)?;
            let res = self
                .jira_mcp_search_issues(
                    dir,
                    &acct,
                    cloud_id,
                    "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC",
                    Some(100),
                    None,
                )
                .await?;
            let issues = res
                .issues
                .into_iter()
                .map(|item| mcp_issue_summary_to_core(&connection.id, item))
                .collect();
            return Ok(JiraIssueList {
                issues,
                total: res.total,
                capped: !res.is_last || res.next_page_token.is_some(),
            });
        }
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

    pub async fn jira_issues_search(
        &self,
        dir: &Path,
        connection_id: &str,
        query: Option<&str>,
        project_key: Option<&str>,
        jql: Option<&str>,
        limit: Option<usize>,
    ) -> Result<JiraIssueList> {
        let connection = self.jira_connection(dir, connection_id)?;
        let clamped = limit.unwrap_or(50).clamp(1, 200);
        let effective_jql = build_search_jql(query, project_key, jql);
        let live = if is_mcp_connection(&connection) {
            let (acct, cloud_id) = mcp_account_and_cloud(dir, &connection)?;
            self.jira_mcp_search_issues(
                dir,
                &acct,
                cloud_id,
                &effective_jql,
                Some(u32::try_from(clamped).unwrap_or(200)),
                None,
            )
            .await
            .map(|res| JiraIssueList {
                issues: res
                    .issues
                    .into_iter()
                    .map(|item| mcp_issue_summary_to_core(&connection.id, item))
                    .collect(),
                total: res.total,
                capped: !res.is_last || res.next_page_token.is_some(),
            })
        } else {
            let jql_owned = effective_jql.clone();
            self.with_jira_client(dir, &connection, |client| {
                let jql_owned = jql_owned.clone();
                async move { client.search_issues(&jql_owned, clamped).await }
            })
            .await
        };
        match live {
            Ok(list) => Ok(list),
            Err(err) => {
                let cached = jira_issues_search_cached(
                    dir,
                    connection_id,
                    query.unwrap_or(""),
                    project_key,
                    clamped,
                )?;
                if !cached.is_empty() {
                    let total = u32::try_from(cached.len()).ok();
                    Ok(JiraIssueList {
                        issues: cached.iter().map(JiraIssue::from).collect(),
                        total,
                        capped: false,
                    })
                } else {
                    Err(err)
                }
            }
        }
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
            let outcome = if is_mcp_connection(&connection) {
                match mcp_account_and_cloud(dir, &connection) {
                    Ok((acct, cloud_id)) => {
                        let jql = format!("key in ({})", wanted.join(","));
                        self.jira_mcp_search_issues(
                            dir,
                            &acct,
                            cloud_id,
                            &jql,
                            Some(u32::try_from(wanted.len()).unwrap_or(50)),
                            None,
                        )
                        .await
                        .map(|res| {
                            res.issues
                                .into_iter()
                                .map(|item| mcp_issue_summary_to_core(&connection.id, item))
                                .collect::<Vec<_>>()
                        })
                    }
                    Err(error) => Err(error),
                }
            } else {
                self.with_jira_client(dir, &connection, |client| {
                    let wanted = wanted.clone();
                    async move {
                        let refs: Vec<&str> = wanted.iter().map(String::as_str).collect();
                        client.issues(&refs).await
                    }
                })
                .await
            };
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
            type LiveIssueBundle = (
                JiraIssueDetail,
                Vec<JiraComment>,
                Vec<JiraAttachment>,
                Vec<JiraRemoteLink>,
                Vec<JiraTransition>,
            );
            let live: Result<LiveIssueBundle> = if is_mcp_connection(&connection) {
                match mcp_account_and_cloud(dir, &connection) {
                    Ok((acct, cloud_id)) => {
                        match self
                            .jira_mcp_issue_detail(dir, &acct, cloud_id, issue_key)
                            .await
                        {
                            Ok(mcp_detail) => {
                                let caps = self
                                    .jira_mcp_accounts(dir)
                                    .ok()
                                    .and_then(|list| {
                                        list.into_iter().find(|m| m.account_id == acct)
                                    })
                                    .map(|m| mcp_capabilities_to_core(&m.capabilities))
                                    .unwrap_or(connection.capabilities);
                                let (detail, comments, attachments) = mcp_detail_to_core(
                                    connection_id,
                                    mcp_detail,
                                    caps,
                                    Some(&acct),
                                );
                                let tr = self
                                    .jira_mcp_list_transitions(dir, &acct, cloud_id, issue_key)
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(mcp_transition_to_core)
                                    .collect();
                                let links = self
                                    .jira_mcp_list_remote_links(dir, &acct, cloud_id, issue_key)
                                    .await
                                    .unwrap_or_default()
                                    .into_iter()
                                    .map(mcp_remote_link_to_core)
                                    .collect();
                                Ok((detail, comments, attachments, links, tr))
                            }
                            Err(error) => Err(error),
                        }
                    }
                    Err(error) => Err(error),
                }
            } else {
                let key_owned = issue_key.to_owned();
                self.with_jira_client(dir, &connection, |client| {
                    let key_owned = key_owned.clone();
                    async move {
                        let (detail, comments) = client.issue_detail(&key_owned).await?;
                        let tr = client
                            .issue_transitions(&key_owned)
                            .await
                            .unwrap_or_default();
                        let links = client.remote_links(&key_owned).await.unwrap_or_default();
                        let attachments = detail.attachments.clone();
                        Ok((detail, comments, attachments, links, tr))
                    }
                })
                .await
            };
            match live {
                Ok((mut detail, comments, attachments, links, tr)) => {
                    if let Some(prev) = &cached {
                        if detail.board_id.is_none() {
                            detail.board_id = prev.board_id;
                        }
                        if detail.sprint_id.is_none() {
                            detail.sprint_id = prev.sprint_id;
                        }
                    }
                    detail.remote_links = links.clone();
                    jira_issues_upsert(dir, &[detail])?;
                    jira_attachments_replace(dir, connection_id, issue_key, &attachments)?;
                    jira_remote_links_replace(dir, connection_id, issue_key, &links)?;
                    jira_comments_replace(dir, connection_id, issue_key, &comments)?;
                    transitions = tr;
                }
                Err(error) => {
                    if cached.is_none() {
                        return Err(error);
                    }
                }
            }
        } else if let Ok(tr) = self
            .jira_issue_transitions(dir, connection_id, issue_key)
            .await
        {
            transitions = tr;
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
        if is_mcp_connection(&connection) {
            let (acct, cloud_id) = mcp_account_and_cloud(dir, &connection)?;
            return Ok(self
                .jira_mcp_list_transitions(dir, &acct, cloud_id, issue_key)
                .await?
                .into_iter()
                .map(mcp_transition_to_core)
                .collect());
        }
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
        self.jira_issue_transition_idempotent(
            dir,
            connection_id,
            issue_key,
            transition_id,
            to_status_id,
            to_status_name,
            to_status_category,
            None,
        )
        .await
    }

    async fn replay_if_completed(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        client_op_id: Option<&str>,
    ) -> Result<Option<JiraIssueFull>> {
        let Some(op_id) = client_op_id.map(str::trim).filter(|id| !id.is_empty()) else {
            return Ok(None);
        };
        let Some(raw) = jira_outbox_receipt_get(dir, connection_id, op_id)? else {
            return Ok(None);
        };
        if let Ok(full) = serde_json::from_str::<JiraIssueFull>(&raw) {
            return Ok(Some(full));
        }
        self.jira_issue_get(dir, connection_id, issue_key, false)
            .await
            .map(Some)
    }

    async fn finish_idempotent_mutation(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        op_kind: &str,
        client_op_id: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_outbox_flush(dir, connection_id).await;
        let pending = jira_outbox_list(dir, connection_id, Some(issue_key))?;
        let refresh = pending.is_empty();
        let full = self
            .jira_issue_get(dir, connection_id, issue_key, refresh)
            .await?;
        if refresh {
            if let Some(op_id) = client_op_id.map(str::trim).filter(|id| !id.is_empty()) {
                let result_json = serde_json::to_string(&full).unwrap_or_default();
                jira_outbox_receipt_record(
                    dir,
                    connection_id,
                    op_id,
                    op_kind,
                    issue_key,
                    &result_json,
                )?;
            }
        }
        Ok(full)
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn jira_issue_transition_idempotent(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        transition_id: &str,
        to_status_id: &str,
        to_status_name: &str,
        to_status_category: JiraStatusCategory,
        client_op_id: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        if let Some(done) = self
            .replay_if_completed(dir, connection_id, issue_key, client_op_id)
            .await?
        {
            return Ok(done);
        }
        jira_outbox_enqueue_transition_idempotent(
            dir,
            connection_id,
            issue_key,
            transition_id,
            to_status_id,
            to_status_name,
            to_status_category,
            client_op_id,
        )?;
        self.finish_idempotent_mutation(dir, connection_id, issue_key, "transition", client_op_id)
            .await
    }

    pub async fn jira_comment_add(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        body_text: &str,
    ) -> Result<JiraIssueFull> {
        self.jira_comment_add_idempotent(dir, connection_id, issue_key, body_text, None)
            .await
    }

    pub async fn jira_comment_add_idempotent(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        body_text: &str,
        client_op_id: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(PlatformError::invalid("comment text cannot be empty"));
        }
        let connection = self.jira_connection(dir, connection_id)?;
        if let Some(done) = self
            .replay_if_completed(dir, connection_id, issue_key, client_op_id)
            .await?
        {
            return Ok(done);
        }
        let created_iso = format_utc_iso(unix_secs());
        jira_outbox_enqueue_add_comment_idempotent(
            dir,
            connection_id,
            issue_key,
            &connection.display_name,
            trimmed,
            &created_iso,
            client_op_id,
        )?;
        self.finish_idempotent_mutation(dir, connection_id, issue_key, "add_comment", client_op_id)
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
        self.jira_comment_edit_idempotent(
            dir,
            connection_id,
            issue_key,
            comment_id,
            body_text,
            None,
        )
        .await
    }

    pub async fn jira_comment_edit_idempotent(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        comment_id: &str,
        body_text: &str,
        client_op_id: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let trimmed = body_text.trim();
        if trimmed.is_empty() {
            return Err(PlatformError::invalid("comment text cannot be empty"));
        }
        let _ = self.jira_connection(dir, connection_id)?;
        if let Some(done) = self
            .replay_if_completed(dir, connection_id, issue_key, client_op_id)
            .await?
        {
            return Ok(done);
        }
        jira_outbox_enqueue_edit_comment_idempotent(
            dir,
            connection_id,
            issue_key,
            comment_id,
            trimmed,
            client_op_id,
        )?;
        self.finish_idempotent_mutation(dir, connection_id, issue_key, "edit_comment", client_op_id)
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
        self.jira_issue_assign_idempotent(
            dir,
            connection_id,
            issue_key,
            account_id,
            display_name,
            None,
        )
        .await
    }

    pub async fn jira_issue_assign_idempotent(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        account_id: Option<&str>,
        display_name: Option<&str>,
        client_op_id: Option<&str>,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        if let Some(done) = self
            .replay_if_completed(dir, connection_id, issue_key, client_op_id)
            .await?
        {
            return Ok(done);
        }
        jira_outbox_enqueue_assign_idempotent(
            dir,
            connection_id,
            issue_key,
            account_id,
            display_name,
            client_op_id,
        )?;
        self.finish_idempotent_mutation(dir, connection_id, issue_key, "assign", client_op_id)
            .await
    }

    pub async fn jira_issue_update(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        update: &JiraIssueUpdateInput,
    ) -> Result<JiraIssueFull> {
        let _ = self.jira_connection(dir, connection_id)?;
        if update.summary.is_none()
            && update.description_text.is_none()
            && update.priority_name.is_none()
            && update.labels.is_none()
        {
            return Err(PlatformError::invalid("no issue fields provided to update"));
        }
        if let Some(done) = self
            .replay_if_completed(
                dir,
                connection_id,
                issue_key,
                update.client_op_id.as_deref(),
            )
            .await?
        {
            return Ok(done);
        }
        jira_outbox_enqueue_edit_issue(dir, connection_id, issue_key, update)?;
        self.finish_idempotent_mutation(
            dir,
            connection_id,
            issue_key,
            "edit_issue",
            update.client_op_id.as_deref(),
        )
        .await
    }

    pub async fn jira_attachment_download(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        attachment_id: &str,
    ) -> Result<JiraAttachmentDownload> {
        let connection = self.jira_connection(dir, connection_id)?;
        let mut attachments = jira_attachments_list(dir, connection_id, issue_key)?;
        let mut found = attachments.iter().find(|a| a.id == attachment_id).cloned();
        if found.is_none() {
            let _ = self
                .jira_issue_get(dir, connection_id, issue_key, true)
                .await?;
            attachments = jira_attachments_list(dir, connection_id, issue_key)?;
            found = attachments.into_iter().find(|a| a.id == attachment_id);
        }
        let attachment = found.ok_or_else(|| PlatformError::NotFound {
            detail: format!("attachment `{attachment_id}` not found on {issue_key}"),
        })?;
        if is_mcp_connection(&connection) || !attachment.downloadable {
            let open_url = valid_browser_only_url(&attachment.content_url)?;
            return Ok(JiraAttachmentDownload {
                filename: attachment.filename,
                mime_type: attachment.mime_type,
                local_path: None,
                open_url: Some(open_url),
                mode: "browser_only".to_owned(),
            });
        }
        let content_url = attachment.content_url.clone();
        let fetched = self
            .with_jira_client(dir, &connection, |client| {
                let content_url = content_url.clone();
                async move {
                    client
                        .download_attachment(&content_url, MAX_ATTACHMENT_BYTES)
                        .await
                }
            })
            .await?;
        match fetched {
            AttachmentFetch::BrowserOnly { url } => {
                let open_url = valid_browser_only_url(&url)?;
                Ok(JiraAttachmentDownload {
                    filename: attachment.filename,
                    mime_type: attachment.mime_type,
                    local_path: None,
                    open_url: Some(open_url),
                    mode: "browser_only".to_owned(),
                })
            }
            AttachmentFetch::Downloaded { bytes, mime_type } => {
                let target_dir = dir
                    .join("jira-attachments")
                    .join(safe_file_component(connection_id))
                    .join(safe_file_component(issue_key));
                std::fs::create_dir_all(&target_dir).map_err(|error| PlatformError::Secrets {
                    detail: format!("could not create attachment directory: {error}"),
                })?;
                let target_name = format!(
                    "{}-{}",
                    safe_file_component(&attachment.id),
                    safe_file_component(&attachment.filename)
                );
                let target_path = target_dir.join(target_name);
                std::fs::write(&target_path, bytes).map_err(|error| PlatformError::Secrets {
                    detail: format!("could not write attachment file: {error}"),
                })?;
                Ok(JiraAttachmentDownload {
                    filename: attachment.filename,
                    mime_type: mime_type.or(attachment.mime_type),
                    local_path: Some(target_path.to_string_lossy().into_owned()),
                    open_url: None,
                    mode: "downloaded".to_owned(),
                })
            }
        }
    }

    pub fn jira_draft_get(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        kind: &str,
    ) -> Result<Option<JiraIssueDraft>> {
        Ok(jira_draft_get(dir, connection_id, issue_key, kind)?)
    }

    pub fn jira_draft_save(&self, dir: &Path, draft: &JiraIssueDraft) -> Result<JiraIssueDraft> {
        Ok(jira_draft_save(dir, draft)?)
    }

    pub fn jira_draft_delete(
        &self,
        dir: &Path,
        connection_id: &str,
        issue_key: &str,
        kind: &str,
    ) -> Result<()> {
        jira_draft_delete(dir, connection_id, issue_key, kind)?;
        Ok(())
    }

    pub async fn jira_assignable_users(
        &self,
        dir: &Path,
        connection_id: &str,
        project_key: &str,
    ) -> Result<Vec<JiraAssignableUser>> {
        let connection = self.jira_connection(dir, connection_id)?;
        if is_mcp_connection(&connection) {
            let (acct, cloud_id) = mcp_account_and_cloud(dir, &connection)?;
            return Ok(self
                .jira_mcp_list_assignable_users(dir, &acct, cloud_id, None)
                .await?
                .into_iter()
                .map(mcp_user_to_assignable)
                .collect());
        }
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
                    if let Some(op_id) = item.client_op_id.as_deref() {
                        jira_outbox_receipt_record(
                            dir,
                            connection_id,
                            op_id,
                            item.op.as_str(),
                            &item.issue_key,
                            "",
                        )?;
                    }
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
                if is_mcp_connection(connection) {
                    let (acct, cloud_id) = mcp_account_and_cloud(dir, connection)?;
                    if attempts > 0 {
                        if let Ok(remote) = self
                            .jira_mcp_issue_detail(dir, &acct, cloud_id, &issue_key)
                            .await
                        {
                            if (!to_status_id.is_empty()
                                && remote.status.eq_ignore_ascii_case(&to_status_id))
                                || (!to_status_name.is_empty()
                                    && remote.status.eq_ignore_ascii_case(&to_status_name))
                            {
                                return Ok(());
                            }
                        }
                    }
                    return self
                        .jira_mcp_transition_issue(dir, &acct, cloud_id, &issue_key, &transition_id)
                        .await;
                }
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
                let created = if is_mcp_connection(connection) {
                    let (acct, cloud_id) = mcp_account_and_cloud(dir, connection)?;
                    if attempts > 0 {
                        if let Ok(existing) = self
                            .jira_mcp_list_comments(dir, &acct, cloud_id, &issue_key)
                            .await
                        {
                            if let Some(found) = existing
                                .into_iter()
                                .rev()
                                .map(|c| {
                                    mcp_comment_to_core(&connection.id, &issue_key, Some(&acct), c)
                                })
                                .find(|c| c.is_mine && c.body_text.trim() == body_text.trim())
                            {
                                let _ =
                                    jira_comment_delete_by_outbox(dir, &connection.id, &item.id);
                                let mut current =
                                    jira_comments_list(dir, &connection.id, &item.issue_key)?;
                                current.retain(|c| c.comment_id != found.comment_id);
                                current.push(found);
                                jira_comments_replace(
                                    dir,
                                    &connection.id,
                                    &item.issue_key,
                                    &current,
                                )?;
                                return Ok(());
                            }
                        }
                    }
                    let added = self
                        .jira_mcp_add_or_edit_comment(
                            dir, &acct, cloud_id, &issue_key, &body_text, None,
                        )
                        .await?;
                    mcp_comment_to_core(&connection.id, &issue_key, Some(&acct), added)
                } else {
                    self.with_jira_client(dir, connection, |client| {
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
                    .await?
                };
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
                let updated = if is_mcp_connection(connection) {
                    let (acct, cloud_id) = mcp_account_and_cloud(dir, connection)?;
                    let edited = self
                        .jira_mcp_add_or_edit_comment(
                            dir,
                            &acct,
                            cloud_id,
                            &issue_key,
                            &body_text,
                            Some(&comment_id),
                        )
                        .await?;
                    mcp_comment_to_core(&connection.id, &issue_key, Some(&acct), edited)
                } else {
                    self.with_jira_client(dir, connection, |client| {
                        let comment_id = comment_id.clone();
                        let body_text = body_text.clone();
                        let issue_key = issue_key.clone();
                        async move {
                            client
                                .edit_comment(&issue_key, &comment_id, &body_text)
                                .await
                        }
                    })
                    .await?
                };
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
                if is_mcp_connection(connection) {
                    return Err(PlatformError::invalid(
                        "deleting Jira comments is not supported over MCP v2",
                    ));
                }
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
                if is_mcp_connection(connection) {
                    let (acct, cloud_id) = mcp_account_and_cloud(dir, connection)?;
                    let input = JiraMcpIssueEditInput {
                        assignee_account_id: account_id,
                        ..Default::default()
                    };
                    return self
                        .jira_mcp_edit_issue(dir, &acct, cloud_id, &issue_key, &input)
                        .await;
                }
                self.with_jira_client(dir, connection, |client| {
                    let account_id = account_id.clone();
                    let issue_key = issue_key.clone();
                    async move { client.assign_issue(&issue_key, account_id.as_deref()).await }
                })
                .await
            }
            JiraOutboxOp::EditIssue => {
                let update: JiraIssueUpdateInput = serde_json::from_value(payload.clone())
                    .map_err(|error| {
                        PlatformError::invalid(format!("invalid edit_issue payload: {error}"))
                    })?;
                let issue_key = item.issue_key.clone();
                if is_mcp_connection(connection) {
                    let (acct, cloud_id) = mcp_account_and_cloud(dir, connection)?;
                    let input = JiraMcpIssueEditInput {
                        summary: update.summary,
                        description_text: update.description_text,
                        priority_name: update.priority_name,
                        labels: update.labels,
                        assignee_account_id: None,
                    };
                    return self
                        .jira_mcp_edit_issue(dir, &acct, cloud_id, &issue_key, &input)
                        .await;
                }
                self.with_jira_client(dir, connection, |client| {
                    let issue_key = issue_key.clone();
                    let update = update.clone();
                    async move { client.update_issue(&issue_key, &update).await }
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
        if matches!(
            connection.auth_method,
            JiraAuthMethod::OauthCloud | JiraAuthMethod::Oauth
        ) {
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
    use std::sync::Arc;

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use yforge_ai::MemoryStore;
    use yforge_core::{
        atlassian_account_upsert, jira_attachments_replace, jira_connection_add,
        jira_connection_upsert_oauth, jira_issues_upsert, jira_outbox_list, start_storage,
        AtlassianAuthKind, HostCredentials, JiraAuthMethod, JiraCapabilities, JiraIssueDetail,
        JiraIssueDraft, JiraIssueUpdateInput, JiraKind, JiraOutboxOp, JiraOutboxStatus,
        JiraProject, JiraStatusCategory, MemoryHostCredentials,
    };

    use super::{
        format_utc_iso, format_utc_jql, mcp_capabilities_to_core, mcp_detail_to_core,
        mcp_status_category, safe_file_component, valid_browser_only_url, valid_site,
        PlatformService,
    };
    use crate::atlassian_oauth::AtlassianOAuthConfig;
    use crate::jira_mcp::{
        JiraMcpAttachment, JiraMcpCapabilities, JiraMcpComment, JiraMcpIssueDetail,
    };

    async fn serve_sequence(replies: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://127.0.0.1:{}", addr.port());
        tokio::spawn(async move {
            for (status, headers, body) in replies {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0u8; 8192];
                let _ = stream.read(&mut buf).await;
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                    body.len()
                );
                let _ = stream.write_all(head.as_bytes()).await;
                let _ = stream.write_all(&body).await;
                let _ = stream.shutdown().await;
            }
        });
        url
    }

    fn test_service(creds: Arc<MemoryHostCredentials>) -> PlatformService {
        PlatformService::new(Arc::new(MemoryStore::default()))
            .with_atlassian(AtlassianOAuthConfig::default(), creds)
    }

    fn sample_detail(connection_id: &str, key: &str, summary: &str) -> JiraIssueDetail {
        JiraIssueDetail {
            connection_id: connection_id.to_owned(),
            key: key.to_owned(),
            issue_id: "100".to_owned(),
            summary: summary.to_owned(),
            description_adf: None,
            description_text: "Details body".to_owned(),
            status_id: "1".to_owned(),
            status: "To Do".to_owned(),
            status_category: JiraStatusCategory::ToDo,
            issue_type: "Task".to_owned(),
            priority: Some("Medium".to_owned()),
            project: "ENG".to_owned(),
            assignee_id: None,
            assignee: None,
            reporter_name: Some("Alice".to_owned()),
            reporter_avatar: None,
            created_at: Some("2026-01-01T00:00:00.000+0000".to_owned()),
            updated_at_remote: Some("2026-01-02T00:00:00.000+0000".to_owned()),
            sprint_id: None,
            board_id: None,
            labels: vec!["backend".to_owned()],
            parent_key: Some("ENG-1".to_owned()),
            parent_summary: Some("Epic".to_owned()),
            updated_at: "2026-01-02T00:00:00.000+0000".to_owned(),
            web_url: format!("https://acme.atlassian.net/browse/{key}"),
            synced_at: 100,
            attachments: Vec::new(),
            remote_links: Vec::new(),
            capabilities: JiraCapabilities::for_auth_method(JiraAuthMethod::Pat),
        }
    }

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

    #[test]
    fn browser_only_url_and_filename_sanitization_reject_unsafe_inputs() {
        assert_eq!(
            valid_browser_only_url("https://acme.atlassian.net/secure/attachment/1/spec.pdf")
                .unwrap(),
            "https://acme.atlassian.net/secure/attachment/1/spec.pdf"
        );
        assert!(valid_browser_only_url("http://acme.atlassian.net/file").is_err());
        assert!(valid_browser_only_url("javascript:alert(1)").is_err());
        assert!(valid_browser_only_url("https://user:pass@acme.atlassian.net/file").is_err());
        assert!(valid_browser_only_url("https://acme.atlassian.net/a b").is_err());

        let cleaned = safe_file_component("../../etc/passwd");
        assert!(!cleaned.contains('/'));
        assert!(!cleaned.contains(".."));
    }

    #[test]
    fn mcp_detail_mapping_preserves_metadata_comments_attachments_and_is_mine() {
        assert_eq!(
            mcp_status_category("indeterminate"),
            JiraStatusCategory::InProgress
        );
        assert_eq!(mcp_status_category("DONE"), JiraStatusCategory::Done);
        assert_eq!(mcp_status_category("new"), JiraStatusCategory::ToDo);

        let caps = mcp_capabilities_to_core(&JiraMcpCapabilities {
            can_search: true,
            can_comment: true,
            can_transition: true,
            can_edit_issue: true,
            can_assign: true,
            can_download_attachments: false,
            available_tools: vec!["getJiraIssue".to_owned()],
        });
        assert!(caps.can_edit_issue);
        assert!(!caps.can_download_attachments);

        let (detail, comments, attachments) = mcp_detail_to_core(
            "conn-mcp",
            JiraMcpIssueDetail {
                key: "ENG-9".to_owned(),
                summary: "Ship parity".to_owned(),
                description_adf: Some(json!({"type": "doc", "version": 1, "content": []})),
                description_text: "Body".to_owned(),
                status: "In Progress".to_owned(),
                status_category: "in_progress".to_owned(),
                issue_type: "Story".to_owned(),
                project_key: "ENG".to_owned(),
                priority: Some("High".to_owned()),
                assignee_name: Some("Alice".to_owned()),
                assignee_account_id: Some("acct-alice".to_owned()),
                assignee_avatar: None,
                reporter_name: Some("Bob".to_owned()),
                reporter_avatar: Some("https://avatar.example/bob.png".to_owned()),
                created_at: Some("2026-01-01".to_owned()),
                updated_at: Some("2026-01-02".to_owned()),
                labels: vec!["jira".to_owned()],
                parent_key: Some("ENG-1".to_owned()),
                parent_summary: Some("Parent epic".to_owned()),
                attachments: vec![JiraMcpAttachment {
                    id: "att-1".to_owned(),
                    filename: "design.png".to_owned(),
                    mime_type: "image/png".to_owned(),
                    size_bytes: 2048,
                    author_name: Some("Bob".to_owned()),
                    created_at: "2026-01-01".to_owned(),
                    content_url: Some("https://acme.atlassian.net/att/1".to_owned()),
                    thumbnail_url: None,
                    downloadable: false,
                }],
                comments: vec![JiraMcpComment {
                    id: "c-1".to_owned(),
                    author_name: "Alice".to_owned(),
                    author_account_id: Some("acct-alice".to_owned()),
                    author_avatar: None,
                    body_adf: None,
                    body_text: "Mine".to_owned(),
                    created_at: "2026-01-01".to_owned(),
                    updated_at: "2026-01-01".to_owned(),
                }],
                web_url: "https://acme.atlassian.net/browse/ENG-9".to_owned(),
            },
            caps,
            Some("acct-alice"),
        );
        assert_eq!(detail.reporter_name.as_deref(), Some("Bob"));
        assert_eq!(detail.parent_summary.as_deref(), Some("Parent epic"));
        assert_eq!(detail.labels, vec!["jira"]);
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].mime_type.as_deref(), Some("image/png"));
        assert_eq!(comments.len(), 1);
        assert!(comments[0].is_mine);
    }

    #[tokio::test]
    async fn jira_account_disconnect_isolates_accounts_and_connections() {
        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();
        let creds = Arc::new(MemoryHostCredentials::default());
        let service = test_service(creds.clone());

        let acc_a = atlassian_account_upsert(
            dir.path(),
            "acct-a",
            "Alice",
            Some("alice@example.com"),
            None,
            AtlassianAuthKind::RestOauth,
            "cid-a",
            None,
            0,
            "read:jira-work",
        )
        .unwrap();
        let acc_b = atlassian_account_upsert(
            dir.path(),
            "acct-b",
            "Bob",
            Some("bob@example.com"),
            None,
            AtlassianAuthKind::RestOauth,
            "cid-b",
            None,
            0,
            "read:jira-work",
        )
        .unwrap();
        creds.set(&acc_a.id, "{\"token\":\"a\"}").unwrap();
        creds.set(&acc_b.id, "{\"token\":\"b\"}").unwrap();

        let _conn_a = jira_connection_upsert_oauth(
            dir.path(),
            JiraKind::Cloud,
            JiraAuthMethod::Oauth,
            &acc_a.id,
            Some("cloud-a"),
            "https://alice.atlassian.net",
            Some("alice@example.com"),
            "Alice",
            &[JiraProject {
                key: "AL".to_owned(),
                name: "Alice".to_owned(),
            }],
            true,
        )
        .unwrap();
        let conn_b = jira_connection_upsert_oauth(
            dir.path(),
            JiraKind::Cloud,
            JiraAuthMethod::Oauth,
            &acc_b.id,
            Some("cloud-b"),
            "https://bob.atlassian.net",
            Some("bob@example.com"),
            "Bob",
            &[JiraProject {
                key: "BO".to_owned(),
                name: "Bob".to_owned(),
            }],
            true,
        )
        .unwrap();

        let listed = service.jira_accounts_list(dir.path()).unwrap();
        assert_eq!(listed.len(), 2);
        assert!(listed.iter().all(|s| s.status == "connected"));

        service
            .jira_account_disconnect(dir.path(), &acc_a.id)
            .await
            .unwrap();
        let after = service.jira_accounts_list(dir.path()).unwrap();
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].account.id, acc_b.id);
        assert_eq!(after[0].connections.len(), 1);
        assert_eq!(after[0].connections[0].id, conn_b.id);
        assert!(creds.get(&acc_a.id).unwrap().is_none());
        assert!(creds.get(&acc_b.id).unwrap().is_some());
    }

    #[tokio::test]
    async fn jira_issues_search_falls_back_to_cached_issues_when_offline() {
        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();
        let creds = Arc::new(MemoryHostCredentials::default());
        let service = test_service(creds);
        let conn = jira_connection_add(
            dir.path(),
            JiraKind::DataCenter,
            "http://127.0.0.1:1",
            None,
            "DC",
            &[],
        )
        .unwrap();
        service
            .secrets
            .set(&super::account(&conn.id), "dc-pat")
            .unwrap();
        jira_issues_upsert(
            dir.path(),
            &[sample_detail(&conn.id, "ENG-42", "Offline search hit")],
        )
        .unwrap();

        let result = service
            .jira_issues_search(
                dir.path(),
                &conn.id,
                Some("Offline"),
                Some("ENG"),
                None,
                Some(10),
            )
            .await
            .unwrap();
        assert_eq!(result.issues.len(), 1);
        assert_eq!(result.issues[0].key, "ENG-42");
    }

    #[tokio::test]
    async fn jira_issue_update_dedupes_client_op_id_and_preserves_draft_on_403() {
        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();
        let origin = serve_sequence(vec![(
            "403 Forbidden",
            "Content-Type: application/json\r\n",
            br#"{"errorMessages":["forbidden for secret-pat"]}"#.to_vec(),
        )])
        .await;
        let creds = Arc::new(MemoryHostCredentials::default());
        let service = test_service(creds);
        let conn = jira_connection_add(dir.path(), JiraKind::DataCenter, &origin, None, "DC", &[])
            .unwrap();
        service
            .secrets
            .set(&super::account(&conn.id), "secret-pat")
            .unwrap();
        jira_issues_upsert(dir.path(), &[sample_detail(&conn.id, "ENG-5", "Old")]).unwrap();

        let draft = JiraIssueDraft {
            connection_id: conn.id.clone(),
            issue_key: "ENG-5".to_owned(),
            kind: "comment".to_owned(),
            body_text: "Keep me on failure".to_owned(),
            payload_json: None,
            updated_at: 100,
        };
        service.jira_draft_save(dir.path(), &draft).unwrap();

        let update = JiraIssueUpdateInput {
            summary: Some("New".to_owned()),
            description_text: None,
            priority_name: None,
            labels: None,
            client_op_id: Some("edit-op-1".to_owned()),
        };
        let _ = service
            .jira_issue_update(dir.path(), &conn.id, "ENG-5", &update)
            .await
            .unwrap();
        let _ = service
            .jira_issue_update(dir.path(), &conn.id, "ENG-5", &update)
            .await
            .unwrap();

        let outbox = jira_outbox_list(dir.path(), &conn.id, Some("ENG-5")).unwrap();
        assert_eq!(outbox.len(), 1);
        assert_eq!(outbox[0].op, JiraOutboxOp::EditIssue);
        assert_eq!(outbox[0].client_op_id.as_deref(), Some("edit-op-1"));
        assert!(matches!(
            outbox[0].status,
            JiraOutboxStatus::Failed | JiraOutboxStatus::DeadLetter
        ));
        let saved = service
            .jira_draft_get(dir.path(), &conn.id, "ENG-5", "comment")
            .unwrap()
            .unwrap();
        assert_eq!(saved.body_text, "Keep me on failure");
        service
            .jira_draft_delete(dir.path(), &conn.id, "ENG-5", "comment")
            .unwrap();
        assert!(service
            .jira_draft_get(dir.path(), &conn.id, "ENG-5", "comment")
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn jira_attachment_download_returns_browser_only_for_mcp_and_writes_file_for_rest() {
        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();
        let origin = serve_sequence(vec![(
            "200 OK",
            "Content-Type: text/plain\r\n",
            b"attachment-bytes".to_vec(),
        )])
        .await;
        let creds = Arc::new(MemoryHostCredentials::default());
        let service = test_service(creds);

        let acc = atlassian_account_upsert(
            dir.path(),
            "acct-mcp",
            "Alice",
            None,
            None,
            AtlassianAuthKind::McpOauth,
            "mcp",
            None,
            0,
            "",
        )
        .unwrap();
        let mcp_conn = jira_connection_upsert_oauth(
            dir.path(),
            JiraKind::Cloud,
            JiraAuthMethod::McpOauth,
            &acc.id,
            Some("cloud-1"),
            "https://acme.atlassian.net",
            None,
            "Alice",
            &[],
            true,
        )
        .unwrap();
        jira_attachments_replace(
            dir.path(),
            &mcp_conn.id,
            "ENG-1",
            &[yforge_core::JiraAttachment {
                id: "1".to_owned(),
                filename: "spec.pdf".to_owned(),
                mime_type: Some("application/pdf".to_owned()),
                size_bytes: 12,
                author_name: None,
                created_at: None,
                content_url: "https://acme.atlassian.net/secure/attachment/1/spec.pdf".to_owned(),
                thumbnail_url: None,
                downloadable: false,
            }],
        )
        .unwrap();
        let browser = service
            .jira_attachment_download(dir.path(), &mcp_conn.id, "ENG-1", "1")
            .await
            .unwrap();
        assert_eq!(browser.mode, "browser_only");
        assert!(browser.local_path.is_none());
        assert_eq!(
            browser.open_url.as_deref(),
            Some("https://acme.atlassian.net/secure/attachment/1/spec.pdf")
        );

        let dc_conn =
            jira_connection_add(dir.path(), JiraKind::DataCenter, &origin, None, "DC", &[])
                .unwrap();
        service
            .secrets
            .set(&super::account(&dc_conn.id), "dc-pat")
            .unwrap();
        jira_attachments_replace(
            dir.path(),
            &dc_conn.id,
            "ENG-1",
            &[yforge_core::JiraAttachment {
                id: "2".to_owned(),
                filename: "../notes.txt".to_owned(),
                mime_type: Some("text/plain".to_owned()),
                size_bytes: 16,
                author_name: None,
                created_at: None,
                content_url: format!("{origin}/secure/attachment/2/notes.txt"),
                thumbnail_url: None,
                downloadable: true,
            }],
        )
        .unwrap();
        let downloaded = service
            .jira_attachment_download(dir.path(), &dc_conn.id, "ENG-1", "2")
            .await
            .unwrap();
        assert_eq!(downloaded.mode, "downloaded");
        let local = downloaded.local_path.unwrap();
        assert!(std::path::Path::new(&local).starts_with(dir.path().join("jira-attachments")));
        assert_eq!(std::fs::read(&local).unwrap(), b"attachment-bytes");
    }

    #[tokio::test]
    async fn jira_client_op_id_dedupes_all_five_ops_on_500_and_network_failure_and_preserves_draft_across_restart(
    ) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = format!("http://127.0.0.1:{port}");
        let write_hits = Arc::new(AtomicUsize::new(0));
        let hits = write_hits.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = hits.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or_default();
                    if first_line.starts_with("POST ") || first_line.starts_with("PUT ") {
                        hits.fetch_add(1, Ordering::SeqCst);
                    }
                    let body = br#"{"errorMessages":["boom for secret-pat"]}"#;
                    let head = format!(
                        "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let creds = Arc::new(MemoryHostCredentials::default());
        let service = test_service(creds.clone());
        let conn = jira_connection_add(dir.path(), JiraKind::DataCenter, &origin, None, "DC", &[])
            .unwrap();
        service
            .secrets
            .set(&super::account(&conn.id), "secret-pat")
            .unwrap();
        jira_issues_upsert(dir.path(), &[sample_detail(&conn.id, "ENG-7", "Initial")]).unwrap();

        let draft = JiraIssueDraft {
            connection_id: conn.id.clone(),
            issue_key: "ENG-7".to_owned(),
            kind: "comment".to_owned(),
            body_text: "Keep across 500 and restart".to_owned(),
            payload_json: None,
            updated_at: 200,
        };
        service.jira_draft_save(dir.path(), &draft).unwrap();

        for _ in 0..2 {
            let _ = service
                .jira_comment_add_idempotent(
                    dir.path(),
                    &conn.id,
                    "ENG-7",
                    "Hello",
                    Some("add-op-500"),
                )
                .await
                .unwrap();
            let _ = service
                .jira_comment_edit_idempotent(
                    dir.path(),
                    &conn.id,
                    "ENG-7",
                    "c-1",
                    "Edited",
                    Some("edit-c-op-500"),
                )
                .await
                .unwrap();
            let _ = service
                .jira_issue_transition_idempotent(
                    dir.path(),
                    &conn.id,
                    "ENG-7",
                    "21",
                    "3",
                    "In Progress",
                    JiraStatusCategory::InProgress,
                    Some("tr-op-500"),
                )
                .await
                .unwrap();
            let _ = service
                .jira_issue_assign_idempotent(
                    dir.path(),
                    &conn.id,
                    "ENG-7",
                    Some("u-1"),
                    Some("Alice"),
                    Some("as-op-500"),
                )
                .await
                .unwrap();
            let update = JiraIssueUpdateInput {
                summary: Some("Updated".to_owned()),
                description_text: None,
                priority_name: None,
                labels: None,
                client_op_id: Some("up-op-500".to_owned()),
            };
            let _ = service
                .jira_issue_update(dir.path(), &conn.id, "ENG-7", &update)
                .await
                .unwrap();
        }
        server_task.abort();

        let outbox = jira_outbox_list(dir.path(), &conn.id, Some("ENG-7")).unwrap();
        assert_eq!(outbox.len(), 5);
        assert_eq!(write_hits.load(Ordering::SeqCst), 5);
        for item in &outbox {
            assert_eq!(item.status, JiraOutboxStatus::Failed);
            assert!(item
                .last_error
                .as_deref()
                .is_none_or(|err| !err.contains("secret-pat")));
        }

        let restarted = test_service(creds.clone());
        let saved = restarted
            .jira_draft_get(dir.path(), &conn.id, "ENG-7", "comment")
            .unwrap()
            .unwrap();
        assert_eq!(saved.body_text, "Keep across 500 and restart");
        restarted
            .jira_draft_delete(dir.path(), &conn.id, "ENG-7", "comment")
            .unwrap();
        assert!(restarted
            .jira_draft_get(dir.path(), &conn.id, "ENG-7", "comment")
            .unwrap()
            .is_none());

        let dead_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let dead_port = dead_listener.local_addr().unwrap().port();
        drop(dead_listener);
        let dead_origin = format!("http://127.0.0.1:{dead_port}");
        let net_conn = jira_connection_add(
            dir.path(),
            JiraKind::DataCenter,
            &dead_origin,
            None,
            "DC-Net",
            &[],
        )
        .unwrap();
        restarted
            .secrets
            .set(&super::account(&net_conn.id), "net-pat")
            .unwrap();
        jira_issues_upsert(
            dir.path(),
            &[sample_detail(&net_conn.id, "ENG-8", "Offline")],
        )
        .unwrap();
        restarted
            .jira_draft_save(
                dir.path(),
                &JiraIssueDraft {
                    connection_id: net_conn.id.clone(),
                    issue_key: "ENG-8".to_owned(),
                    kind: "comment".to_owned(),
                    body_text: "Keep across network failure".to_owned(),
                    payload_json: None,
                    updated_at: 201,
                },
            )
            .unwrap();
        for _ in 0..2 {
            let _ = restarted
                .jira_comment_add_idempotent(
                    dir.path(),
                    &net_conn.id,
                    "ENG-8",
                    "Offline note",
                    Some("net-op-1"),
                )
                .await
                .unwrap();
        }
        let net_outbox = jira_outbox_list(dir.path(), &net_conn.id, Some("ENG-8")).unwrap();
        assert_eq!(net_outbox.len(), 1);
        assert_eq!(net_outbox[0].status, JiraOutboxStatus::Failed);
        let after_restart = test_service(creds);
        let net_draft = after_restart
            .jira_draft_get(dir.path(), &net_conn.id, "ENG-8", "comment")
            .unwrap()
            .unwrap();
        assert_eq!(net_draft.body_text, "Keep across network failure");
    }

    #[tokio::test]
    async fn jira_confirmed_post_receipt_dedupes_client_op_id_across_restart_and_new_op_posts() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = tempfile::tempdir().unwrap();
        start_storage(dir.path()).unwrap();

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let origin = format!("http://127.0.0.1:{port}");
        let write_hits = Arc::new(AtomicUsize::new(0));
        let hits = write_hits.clone();
        let server_task = tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let hits = hits.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 8192];
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or_default();
                    let (status, body) = if first_line.starts_with("POST ") {
                        hits.fetch_add(1, Ordering::SeqCst);
                        (
                            "201 Created",
                            r#"{"id":"srv-c1","body":"Confirmed note","author":{"displayName":"Alice"},"created":"2026-10-01T10:00:00.000+0000"}"#,
                        )
                    } else if first_line.contains("/transitions") {
                        ("200 OK", r#"{"transitions":[]}"#)
                    } else if first_line.contains("/remotelink") {
                        ("200 OK", r#"[]"#)
                    } else {
                        (
                            "200 OK",
                            r#"{"key":"ENG-9","fields":{"summary":"Confirmed","status":{"id":"1","name":"To Do","statusCategory":{"key":"new"}},"issuetype":{"name":"Task"},"project":{"key":"ENG"},"comment":{"comments":[{"id":"srv-c1","body":"Confirmed note","author":{"displayName":"Alice"},"created":"2026-10-01T10:00:00.000+0000"}]}}}"#,
                        )
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(body.as_bytes()).await;
                    let _ = stream.shutdown().await;
                });
            }
        });

        let creds = Arc::new(MemoryHostCredentials::default());
        let secrets = Arc::new(MemoryStore::default());
        let service = PlatformService::new(secrets.clone())
            .with_atlassian(AtlassianOAuthConfig::default(), creds.clone());
        let conn = jira_connection_add(dir.path(), JiraKind::DataCenter, &origin, None, "DC", &[])
            .unwrap();
        service
            .secrets
            .set(&super::account(&conn.id), "ok-pat")
            .unwrap();
        jira_issues_upsert(dir.path(), &[sample_detail(&conn.id, "ENG-9", "Confirmed")]).unwrap();
        service
            .jira_draft_save(
                dir.path(),
                &JiraIssueDraft {
                    connection_id: conn.id.clone(),
                    issue_key: "ENG-9".to_owned(),
                    kind: "comment".to_owned(),
                    body_text: "Confirmed note".to_owned(),
                    payload_json: None,
                    updated_at: 300,
                },
            )
            .unwrap();

        let first = service
            .jira_comment_add_idempotent(
                dir.path(),
                &conn.id,
                "ENG-9",
                "Confirmed note",
                Some("ok-op-1"),
            )
            .await
            .unwrap();
        assert_eq!(first.comments[0].body_text, "Confirmed note");
        assert!(first.pending_outbox.is_empty());
        assert_eq!(write_hits.load(Ordering::SeqCst), 1);

        let retry_same = service
            .jira_comment_add_idempotent(
                dir.path(),
                &conn.id,
                "ENG-9",
                "Confirmed note",
                Some("ok-op-1"),
            )
            .await
            .unwrap();
        assert_eq!(retry_same.comments[0].body_text, "Confirmed note");
        assert_eq!(write_hits.load(Ordering::SeqCst), 1);

        let restarted =
            PlatformService::new(secrets).with_atlassian(AtlassianOAuthConfig::default(), creds);
        let retry_after_restart = restarted
            .jira_comment_add_idempotent(
                dir.path(),
                &conn.id,
                "ENG-9",
                "Confirmed note",
                Some("ok-op-1"),
            )
            .await
            .unwrap();
        assert_eq!(retry_after_restart.comments[0].body_text, "Confirmed note");
        assert_eq!(write_hits.load(Ordering::SeqCst), 1);

        restarted
            .jira_draft_delete(dir.path(), &conn.id, "ENG-9", "comment")
            .unwrap();
        assert!(restarted
            .jira_draft_get(dir.path(), &conn.id, "ENG-9", "comment")
            .unwrap()
            .is_none());

        let second = restarted
            .jira_comment_add_idempotent(
                dir.path(),
                &conn.id,
                "ENG-9",
                "Second note",
                Some("ok-op-2"),
            )
            .await
            .unwrap();
        assert!(second.pending_outbox.is_empty());
        assert_eq!(write_hits.load(Ordering::SeqCst), 2);
        server_task.abort();
    }
}
