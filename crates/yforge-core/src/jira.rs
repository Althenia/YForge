use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::CoreError;
use crate::git;
use crate::refs::{read_remotes, split_remote};
use crate::store::jira_connections_list;

pub const BRANCH_NAME_LIMIT: usize = 50;

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JiraKind {
    Cloud,
    DataCenter,
}

impl JiraKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cloud => "cloud",
            Self::DataCenter => "data_center",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Cloud, Self::DataCenter]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JiraAuthMethod {
    McpOauth,
    OauthCloud,
    Oauth,
    OauthDc,
    #[default]
    ApiToken,
    Pat,
}

impl JiraAuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::McpOauth => "mcp_oauth",
            Self::OauthCloud => "oauth_cloud",
            Self::Oauth => "oauth",
            Self::OauthDc => "oauth_dc",
            Self::ApiToken => "api_token",
            Self::Pat => "pat",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::McpOauth,
            Self::OauthCloud,
            Self::Oauth,
            Self::OauthDc,
            Self::ApiToken,
            Self::Pat,
        ]
        .into_iter()
        .find(|method| method.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AtlassianAuthKind {
    Hosted,
    Custom,
    McpOauth,
    RestOauth,
}

impl AtlassianAuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hosted => "hosted",
            Self::Custom => "custom",
            Self::McpOauth => "mcp_oauth",
            Self::RestOauth => "rest_oauth",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Hosted, Self::Custom, Self::McpOauth, Self::RestOauth]
            .into_iter()
            .find(|kind| kind.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraCapabilities {
    #[serde(default)]
    pub can_search: bool,
    #[serde(default)]
    pub can_comment: bool,
    #[serde(default)]
    pub can_transition: bool,
    #[serde(default)]
    pub can_edit_issue: bool,
    #[serde(default)]
    pub can_assign: bool,
    #[serde(default)]
    pub can_download_attachments: bool,
}

impl JiraCapabilities {
    pub fn for_auth_method(auth_method: JiraAuthMethod) -> Self {
        Self {
            can_search: true,
            can_comment: true,
            can_transition: true,
            can_edit_issue: true,
            can_assign: true,
            can_download_attachments: auth_method != JiraAuthMethod::McpOauth,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianAccount {
    pub id: String,
    pub account_id: String,
    pub display_name: String,
    pub email: Option<String>,
    pub avatar_url: Option<String>,
    pub auth_kind: AtlassianAuthKind,
    pub client_id: String,
    pub exchange_url: Option<String>,
    pub callback_port: u16,
    pub scopes: String,
    pub storage_label: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianOAuthOptions {
    pub hosted_available: bool,
    pub hosted_unavailable_reason: Option<String>,
    pub storage_label: String,
    pub default_callback_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "stage", rename_all = "snake_case")]
pub enum AtlassianOAuthStage {
    Browser { url: String },
    Exchanging,
    DiscoveringSites,
    Completed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianOAuthEvent {
    pub operation: String,
    pub stage: AtlassianOAuthStage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianDiscoveredSite {
    pub cloud_id: String,
    pub name: String,
    pub url: String,
    pub avatar_url: Option<String>,
    pub scopes: Vec<String>,
    pub already_connected: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianSignInResult {
    pub account: AtlassianAccount,
    pub sites: Vec<AtlassianDiscoveredSite>,
    pub connections: Vec<JiraConnection>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraProject {
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraConnection {
    pub id: String,
    pub kind: JiraKind,
    #[serde(default)]
    pub auth_method: JiraAuthMethod,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub account_id: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub cloud_id: Option<String>,
    pub site: String,
    pub host: String,
    pub email: Option<String>,
    pub display_name: String,
    pub projects: Vec<JiraProject>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub last_synced_at: Option<i64>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub sync_error: Option<String>,
    #[serde(default)]
    pub capabilities: JiraCapabilities,
    pub created_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
pub enum JiraStatusCategory {
    #[serde(rename = "todo")]
    ToDo,
    #[serde(rename = "in_progress")]
    InProgress,
    #[serde(rename = "done")]
    Done,
}

impl JiraStatusCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ToDo => "todo",
            Self::InProgress => "in_progress",
            Self::Done => "done",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "todo" => Some(Self::ToDo),
            "in_progress" => Some(Self::InProgress),
            "done" => Some(Self::Done),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssue {
    pub key: String,
    pub summary: String,
    pub status: String,
    pub status_category: JiraStatusCategory,
    pub issue_type: String,
    pub project: String,
    pub assignee: Option<String>,
    pub updated_at: String,
    pub web_url: String,
    pub connection_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueList {
    pub issues: Vec<JiraIssue>,
    pub total: Option<u32>,
    pub capped: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueLookup {
    pub key: String,
    pub issue: Option<JiraIssue>,
    pub failure: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct RepoJiraBinding {
    pub repo_path: String,
    pub connection_id: String,
    pub project_keys: Vec<String>,
    pub default_board_id: Option<i64>,
    pub branch_template: String,
    pub auto_transition_on_branch: Option<String>,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraBoardColumn {
    pub name: String,
    pub status_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraBoard {
    pub connection_id: String,
    pub board_id: i64,
    pub name: String,
    pub board_type: String,
    pub project_key: Option<String>,
    pub columns: Vec<JiraBoardColumn>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraSprint {
    pub connection_id: String,
    pub sprint_id: i64,
    pub board_id: i64,
    pub name: String,
    pub state: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub synced_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraAttachment {
    pub id: String,
    pub filename: String,
    pub mime_type: Option<String>,
    #[ts(type = "number")]
    pub size_bytes: u64,
    pub author_name: Option<String>,
    pub created_at: Option<String>,
    pub content_url: String,
    pub thumbnail_url: Option<String>,
    pub downloadable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraRemoteLink {
    pub id: String,
    pub title: String,
    pub url: String,
    pub relationship: Option<String>,
    pub icon_url: Option<String>,
    pub summary: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueDraft {
    pub connection_id: String,
    pub issue_key: String,
    pub kind: String,
    pub body_text: String,
    pub payload_json: Option<String>,
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueUpdateInput {
    #[serde(default)]
    #[ts(optional = nullable)]
    pub summary: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub description_text: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub priority_name: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub labels: Option<Vec<String>>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub client_op_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraAttachmentDownload {
    pub filename: String,
    pub mime_type: Option<String>,
    pub local_path: Option<String>,
    pub open_url: Option<String>,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct AtlassianAccountSummary {
    pub account: AtlassianAccount,
    pub connections: Vec<JiraConnection>,
    pub status: String,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraCloudConnectResult {
    pub account: AtlassianAccount,
    pub connections: Vec<JiraConnection>,
    pub selected_connection_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueDetail {
    pub connection_id: String,
    pub key: String,
    pub issue_id: String,
    pub summary: String,
    pub description_adf: Option<String>,
    pub description_text: String,
    pub status_id: String,
    pub status: String,
    pub status_category: JiraStatusCategory,
    pub issue_type: String,
    pub priority: Option<String>,
    pub project: String,
    pub assignee_id: Option<String>,
    pub assignee: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub reporter_name: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub reporter_avatar: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub created_at: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub updated_at_remote: Option<String>,
    pub sprint_id: Option<i64>,
    pub board_id: Option<i64>,
    #[serde(default)]
    pub labels: Vec<String>,
    #[serde(default)]
    pub parent_key: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub parent_summary: Option<String>,
    pub updated_at: String,
    pub web_url: String,
    pub synced_at: i64,
    #[serde(default)]
    pub attachments: Vec<JiraAttachment>,
    #[serde(default)]
    pub remote_links: Vec<JiraRemoteLink>,
    #[serde(default)]
    pub capabilities: JiraCapabilities,
}

impl From<&JiraIssueDetail> for JiraIssue {
    fn from(detail: &JiraIssueDetail) -> Self {
        Self {
            key: detail.key.clone(),
            summary: detail.summary.clone(),
            status: detail.status.clone(),
            status_category: detail.status_category,
            issue_type: detail.issue_type.clone(),
            project: detail.project.clone(),
            assignee: detail.assignee.clone(),
            updated_at: detail.updated_at.clone(),
            web_url: detail.web_url.clone(),
            connection_id: detail.connection_id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraTransition {
    pub id: String,
    pub name: String,
    pub to_status_id: String,
    pub to_status_name: String,
    pub to_status_category: JiraStatusCategory,
    pub has_required_fields: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraComment {
    pub connection_id: String,
    pub comment_id: String,
    pub issue_key: String,
    pub author_id: Option<String>,
    pub author_name: String,
    pub body_adf: Option<String>,
    pub body_text: String,
    pub created_at: String,
    pub updated_at: String,
    pub is_mine: bool,
    pub pending_outbox_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JiraOutboxOp {
    Transition,
    AddComment,
    EditComment,
    DeleteComment,
    Assign,
    EditIssue,
}

impl JiraOutboxOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transition => "transition",
            Self::AddComment => "add_comment",
            Self::EditComment => "edit_comment",
            Self::DeleteComment => "delete_comment",
            Self::Assign => "assign",
            Self::EditIssue => "edit_issue",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Transition,
            Self::AddComment,
            Self::EditComment,
            Self::DeleteComment,
            Self::Assign,
            Self::EditIssue,
        ]
        .into_iter()
        .find(|op| op.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum JiraOutboxStatus {
    Pending,
    InFlight,
    Failed,
    DeadLetter,
}

impl JiraOutboxStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InFlight => "in_flight",
            Self::Failed => "failed",
            Self::DeadLetter => "dead_letter",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Pending,
            Self::InFlight,
            Self::Failed,
            Self::DeadLetter,
        ]
        .into_iter()
        .find(|status| status.as_str() == text)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraOutboxItem {
    pub id: String,
    pub connection_id: String,
    pub issue_key: String,
    pub op: JiraOutboxOp,
    pub payload_json: String,
    pub status: JiraOutboxStatus,
    pub attempts: u32,
    pub next_retry_at: i64,
    pub last_error: Option<String>,
    #[serde(default)]
    #[ts(optional = nullable)]
    pub client_op_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraSyncState {
    pub connection_id: String,
    pub scope_key: String,
    pub cursor: Option<String>,
    pub etag: Option<String>,
    pub last_synced_at: i64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraBoardSnapshot {
    pub connection: JiraConnection,
    pub boards: Vec<JiraBoard>,
    pub selected_board: Option<JiraBoard>,
    pub sprints: Vec<JiraSprint>,
    pub selected_sprint_id: Option<i64>,
    pub issues: Vec<JiraIssueDetail>,
    pub sync_state: Option<JiraSyncState>,
    pub pending_outbox: Vec<JiraOutboxItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraIssueFull {
    pub issue: JiraIssueDetail,
    pub comments: Vec<JiraComment>,
    pub transitions: Vec<JiraTransition>,
    pub pending_outbox: Vec<JiraOutboxItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraAssignableUser {
    pub account_id: String,
    pub display_name: String,
    pub email: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
pub struct JiraRelatedBranch {
    pub name: String,
    pub full_ref: String,
    pub is_remote: bool,
    pub remote_name: Option<String>,
    pub is_head: bool,
    pub tip_oid: String,
    pub upstream: Option<String>,
}

/// The authority of a site address: `https://jira.example.com/jira` is `jira.example.com`.
pub fn jira_site_host(site: &str) -> String {
    let rest = site.split_once("://").map_or(site, |(_, rest)| rest);
    rest.split('/').next().unwrap_or(rest).to_owned()
}

fn slug_words(summary: &str, max_len: usize) -> String {
    let mut slug = String::new();
    let mut words = 0;
    for word in summary
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let sep = if slug.is_empty() { 0 } else { 1 };
        let room = max_len.saturating_sub(slug.len() + sep);
        if room == 0 {
            break;
        }
        if sep == 1 {
            slug.push('-');
        }
        if word.len() <= room {
            slug.push_str(&word.to_ascii_lowercase());
            words += 1;
        } else {
            if words == 0 {
                slug.push_str(&word[..room].to_ascii_lowercase());
            } else if sep == 1 {
                slug.pop();
            }
            break;
        }
    }
    slug
}

/// `<KEY>-<summary slug>`: the summary as lower-case ASCII words joined by hyphens, whole
/// words only, at most [`BRANCH_NAME_LIMIT`] characters.
pub fn jira_branch_name(key: &str, summary: &str) -> String {
    let mut name = key.trim().to_owned();
    let mut words = 0;
    for word in summary
        .split(|character: char| !character.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty())
    {
        let room = BRANCH_NAME_LIMIT.saturating_sub(name.len() + 1);
        if room == 0 {
            break;
        }
        name.push('-');
        if word.len() <= room {
            name.push_str(&word.to_ascii_lowercase());
            words += 1;
        } else {
            if words == 0 {
                name.push_str(&word[..room].to_ascii_lowercase());
            } else {
                name.pop();
            }
            break;
        }
    }
    name
}

pub fn jira_branch_name_with_template(
    template: &str,
    key: &str,
    issue_type: &str,
    summary: &str,
) -> String {
    let clean = template.trim();
    if clean.is_empty() || clean == "{key}-{slug}" {
        return jira_branch_name(key, summary);
    }
    let type_slug = match issue_type.trim().to_ascii_lowercase().as_str() {
        "bug" | "defect" => "fix".to_owned(),
        "story" | "feature" | "epic" => "feat".to_owned(),
        "task" | "sub-task" | "subtask" => "task".to_owned(),
        other => {
            let s = slug_words(other, 12);
            if s.is_empty() {
                "issue".to_owned()
            } else {
                s
            }
        }
    };
    let prefix_resolved = clean
        .replace("{type}", &type_slug)
        .replace("{key}", key.trim());
    let budget = BRANCH_NAME_LIMIT
        .saturating_sub(prefix_resolved.replace("{slug}", "").len())
        .max(8);
    let slug = slug_words(summary, budget);
    let rendered = prefix_resolved.replace("{slug}", &slug);
    rendered.trim_matches(['-', '/']).to_owned()
}

fn is_key_start(text: &[u8], at: usize) -> bool {
    text[at].is_ascii_alphabetic() && (at == 0 || !text[at - 1].is_ascii_alphanumeric())
}

fn key_end(text: &[u8], start: usize) -> Option<usize> {
    let project = text[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric())
        .count();
    let dash = start + project;
    if project < 2 || text.get(dash) != Some(&b'-') {
        return None;
    }
    let digits = text[dash + 1..]
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    let end = dash + 1 + digits;
    let glued = text.get(end).is_some_and(u8::is_ascii_alphanumeric);
    (digits > 0 && !glued).then_some(end)
}

fn extract_issue_keys(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut keys = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let found = is_key_start(bytes, at)
            .then(|| key_end(bytes, at))
            .flatten();
        let Some(end) = found else {
            at += 1;
            continue;
        };
        keys.push(text[at..end].to_ascii_uppercase());
        at = end;
    }
    keys
}

/// The issue keys (`[A-Za-z][A-Za-z0-9]+-\d+`, normalized uppercase) in `text` whose project is
/// in `projects`, in order of first appearance and without repeats.
pub fn jira_issue_keys(text: &str, projects: &BTreeSet<String>) -> Vec<String> {
    let known_projects: BTreeSet<String> = projects
        .iter()
        .map(|project| project.to_ascii_uppercase())
        .collect();
    let mut keys: Vec<String> = Vec::new();
    for key in extract_issue_keys(text) {
        let project = key
            .rsplit_once('-')
            .map_or(key.as_str(), |(project, _)| project);
        if known_projects.contains(project) && !keys.iter().any(|known| known == &key) {
            keys.push(key);
        }
    }
    keys
}

/// Local and remote branches whose name references `issue_key` as a bounded token
/// (`(^|\W|_)([A-Za-z][A-Za-z0-9]+-\d+)(?=\W|_|$)`, normalized uppercase).
pub fn jira_branches_for_issue(
    repo_root: &Path,
    issue_key: &str,
) -> Result<Vec<JiraRelatedBranch>, CoreError> {
    let target = issue_key.trim().to_ascii_uppercase();
    if target.is_empty() {
        return Ok(Vec::new());
    }
    let remotes = read_remotes(repo_root)?;
    let output = git::run(
        repo_root,
        &[
            "for-each-ref",
            "--format=%(objectname)%00%(refname)%00%(symref)%00%(upstream:short)%00%(HEAD)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let mut branches = Vec::new();
    for line in output.lines().filter(|line| !line.is_empty()) {
        let fields: Vec<&str> = line.split('\0').collect();
        let [tip_oid, full_ref, symref, upstream, head_mark] = fields[..] else {
            return Err(CoreError::invalid_output(
                "git for-each-ref",
                format!("expected 5 fields in {line:?}"),
            ));
        };
        if !symref.is_empty() {
            continue;
        }
        if let Some(name) = full_ref.strip_prefix("refs/heads/") {
            if extract_issue_keys(name).iter().any(|key| key == &target) {
                branches.push(JiraRelatedBranch {
                    name: name.to_owned(),
                    full_ref: full_ref.to_owned(),
                    is_remote: false,
                    remote_name: None,
                    is_head: head_mark == "*",
                    tip_oid: tip_oid.to_owned(),
                    upstream: (!upstream.is_empty()).then(|| upstream.to_owned()),
                });
            }
        } else if let Some(name) = full_ref.strip_prefix("refs/remotes/") {
            let (remote_name, match_text) = match split_remote(name, &remotes) {
                Some(branch_part) => {
                    let prefix_len = name.len().saturating_sub(branch_part.len() + 1);
                    (Some(name[..prefix_len].to_owned()), branch_part)
                }
                None => match name.split_once('/') {
                    Some((remote, branch_part)) => (Some(remote.to_owned()), branch_part),
                    None => (None, name),
                },
            };
            if extract_issue_keys(match_text)
                .iter()
                .any(|key| key == &target)
            {
                branches.push(JiraRelatedBranch {
                    name: name.to_owned(),
                    full_ref: full_ref.to_owned(),
                    is_remote: true,
                    remote_name,
                    is_head: false,
                    tip_oid: tip_oid.to_owned(),
                    upstream: None,
                });
            }
        }
    }
    branches.sort_by(|a, b| {
        (!a.is_head, a.is_remote, a.name.as_str()).cmp(&(!b.is_head, b.is_remote, b.name.as_str()))
    });
    Ok(branches)
}

/// The issue keys in each text, for the projects of every enabled Jira connection.
pub fn jira_issue_keys_in(dir: &Path, texts: &[String]) -> Result<Vec<Vec<String>>, CoreError> {
    let projects: BTreeSet<String> = jira_connections_list(dir)?
        .into_iter()
        .filter(|connection| connection.enabled)
        .flat_map(|connection| connection.projects)
        .map(|project| project.key)
        .collect();
    Ok(texts
        .iter()
        .map(|text| jira_issue_keys(text, &projects))
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AdfInline {
    Text {
        text: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        strong: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        em: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        code: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        strike: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        href: Option<String>,
    },
    HardBreak,
    Mention {
        text: String,
    },
    InlineCard {
        url: String,
        label: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum AdfBlock {
    Heading {
        level: u8,
        inlines: Vec<AdfInline>,
    },
    Paragraph {
        inlines: Vec<AdfInline>,
    },
    BulletList {
        items: Vec<Vec<AdfBlock>>,
    },
    OrderedList {
        items: Vec<Vec<AdfBlock>>,
    },
    CodeBlock {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        language: Option<String>,
        text: String,
    },
    Blockquote {
        blocks: Vec<AdfBlock>,
    },
    Media {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        alt: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        #[ts(optional)]
        filename: Option<String>,
    },
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    Rule,
}

fn safe_http_url(value: Option<&str>) -> Option<String> {
    let trimmed = value?.trim();
    let lower = trimmed.to_ascii_lowercase();
    (lower.starts_with("http://") || lower.starts_with("https://")).then(|| trimmed.to_owned())
}

fn node_list(value: Option<&serde_json::Value>) -> &[serde_json::Value] {
    value
        .and_then(serde_json::Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn node_attr_str<'a>(node: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    node.get("attrs")
        .and_then(|attrs| attrs.get(key))
        .and_then(serde_json::Value::as_str)
}

fn collect_plain_text(nodes: &[serde_json::Value]) -> String {
    let mut parts = Vec::new();
    for node in nodes {
        if let Some(text) = node.get("text").and_then(serde_json::Value::as_str) {
            parts.push(text.to_owned());
        } else if node.get("type").and_then(serde_json::Value::as_str) == Some("hardBreak") {
            parts.push("\n".to_owned());
        } else {
            let children = node_list(node.get("content"));
            if !children.is_empty() {
                parts.push(collect_plain_text(children));
            }
        }
    }
    parts.join("")
}

fn parse_adf_inlines(nodes: &[serde_json::Value]) -> Vec<AdfInline> {
    let mut out = Vec::new();
    for node in nodes {
        let kind = node
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        match kind {
            "text" => {
                let Some(text) = node.get("text").and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let mut strong = false;
                let mut em = false;
                let mut code = false;
                let mut strike = false;
                let mut href = None;
                for mark in node_list(node.get("marks")) {
                    match mark.get("type").and_then(serde_json::Value::as_str) {
                        Some("strong") => strong = true,
                        Some("em") => em = true,
                        Some("code") => code = true,
                        Some("strike") => strike = true,
                        Some("link") => {
                            href = safe_http_url(node_attr_str(mark, "href"));
                        }
                        _ => {}
                    }
                }
                out.push(AdfInline::Text {
                    text: text.to_owned(),
                    strong,
                    em,
                    code,
                    strike,
                    href,
                });
            }
            "hardBreak" => out.push(AdfInline::HardBreak),
            "mention" => {
                let raw = node_attr_str(node, "text")
                    .or_else(|| node_attr_str(node, "id"))
                    .unwrap_or("");
                if !raw.is_empty() {
                    let text = if raw.starts_with('@') {
                        raw.to_owned()
                    } else {
                        format!("@{raw}")
                    };
                    out.push(AdfInline::Mention { text });
                }
            }
            "inlineCard" => {
                if let Some(url) = safe_http_url(node_attr_str(node, "url")) {
                    out.push(AdfInline::InlineCard {
                        label: url.clone(),
                        url,
                    });
                } else if let Some(raw) = node_attr_str(node, "url")
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    out.push(AdfInline::Text {
                        text: raw.to_owned(),
                        strong: false,
                        em: false,
                        code: false,
                        strike: false,
                        href: None,
                    });
                }
            }
            "emoji" => {
                let label = node_attr_str(node, "text")
                    .or_else(|| node_attr_str(node, "shortName"))
                    .unwrap_or("");
                if !label.is_empty() {
                    out.push(AdfInline::Text {
                        text: label.to_owned(),
                        strong: false,
                        em: false,
                        code: false,
                        strike: false,
                        href: None,
                    });
                }
            }
            "status" => {
                let label = node_attr_str(node, "text").unwrap_or("");
                if !label.is_empty() {
                    out.push(AdfInline::Text {
                        text: label.to_owned(),
                        strong: false,
                        em: false,
                        code: true,
                        strike: false,
                        href: None,
                    });
                }
            }
            _ => {
                let children = node_list(node.get("content"));
                if !children.is_empty() {
                    out.extend(parse_adf_inlines(children));
                }
            }
        }
    }
    out
}

fn parse_media_block(node: &serde_json::Value) -> AdfBlock {
    AdfBlock::Media {
        id: node_attr_str(node, "id").map(str::to_owned),
        url: safe_http_url(node_attr_str(node, "url")),
        alt: node_attr_str(node, "alt").map(str::to_owned),
        filename: node_attr_str(node, "filename")
            .or_else(|| node_attr_str(node, "alt"))
            .map(str::to_owned),
    }
}

fn parse_table_block(rows_nodes: &[serde_json::Value]) -> Option<AdfBlock> {
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    for row in rows_nodes {
        let cells = node_list(row.get("content"));
        let is_header = !cells.is_empty()
            && cells.iter().all(|cell| {
                cell.get("type").and_then(serde_json::Value::as_str) == Some("tableHeader")
            });
        let values: Vec<String> = cells
            .iter()
            .map(|cell| {
                collect_plain_text(node_list(cell.get("content")))
                    .trim()
                    .to_owned()
            })
            .collect();
        if values.iter().all(String::is_empty) {
            continue;
        }
        if is_header && headers.is_empty() {
            headers = values;
        } else {
            rows.push(values);
        }
    }
    (!headers.is_empty() || !rows.is_empty()).then_some(AdfBlock::Table { headers, rows })
}

fn parse_adf_nodes(nodes: &[serde_json::Value]) -> Vec<AdfBlock> {
    let mut blocks = Vec::new();
    for node in nodes {
        let kind = node
            .get("type")
            .and_then(serde_json::Value::as_str)
            .unwrap_or("");
        let children = node_list(node.get("content"));
        match kind {
            "paragraph" => {
                let inlines = parse_adf_inlines(children);
                if !inlines.is_empty() {
                    blocks.push(AdfBlock::Paragraph { inlines });
                }
            }
            "heading" => {
                let raw_level = node
                    .get("attrs")
                    .and_then(|attrs| attrs.get("level"))
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(2);
                let level = raw_level.clamp(1, 6) as u8;
                let inlines = parse_adf_inlines(children);
                if !inlines.is_empty() {
                    blocks.push(AdfBlock::Heading { level, inlines });
                }
            }
            "bulletList" | "orderedList" => {
                let items: Vec<Vec<AdfBlock>> = children
                    .iter()
                    .filter(|child| {
                        child.get("type").and_then(serde_json::Value::as_str) == Some("listItem")
                    })
                    .map(|item| parse_adf_nodes(node_list(item.get("content"))))
                    .filter(|item_blocks| !item_blocks.is_empty())
                    .collect();
                if !items.is_empty() {
                    if kind == "bulletList" {
                        blocks.push(AdfBlock::BulletList { items });
                    } else {
                        blocks.push(AdfBlock::OrderedList { items });
                    }
                }
            }
            "codeBlock" => {
                let language = node_attr_str(node, "language")
                    .map(str::trim)
                    .filter(|lang| !lang.is_empty())
                    .map(str::to_owned);
                blocks.push(AdfBlock::CodeBlock {
                    language,
                    text: collect_plain_text(children),
                });
            }
            "blockquote" | "panel" => {
                let inner = parse_adf_nodes(children);
                if !inner.is_empty() {
                    blocks.push(AdfBlock::Blockquote { blocks: inner });
                }
            }
            "media" => blocks.push(parse_media_block(node)),
            "mediaSingle" | "mediaGroup" => {
                for media in children {
                    if media.get("type").and_then(serde_json::Value::as_str) == Some("media") {
                        blocks.push(parse_media_block(media));
                    }
                }
            }
            "table" => {
                if let Some(table) = parse_table_block(children) {
                    blocks.push(table);
                }
            }
            "rule" => blocks.push(AdfBlock::Rule),
            _ => {
                if !children.is_empty() {
                    blocks.extend(parse_adf_nodes(children));
                }
            }
        }
    }
    blocks
}

fn fallback_paragraphs(fallback_text: Option<&str>) -> Vec<AdfBlock> {
    let Some(text) = fallback_text.map(str::trim).filter(|text| !text.is_empty()) else {
        return Vec::new();
    };
    let mut blocks = Vec::new();
    let mut chunk_lines: Vec<&str> = Vec::new();
    for line in text.lines() {
        if line.trim().is_empty() {
            if !chunk_lines.is_empty() {
                let mut inlines = Vec::new();
                for (index, part) in chunk_lines.drain(..).enumerate() {
                    if index > 0 {
                        inlines.push(AdfInline::HardBreak);
                    }
                    inlines.push(AdfInline::Text {
                        text: part.to_owned(),
                        strong: false,
                        em: false,
                        code: false,
                        strike: false,
                        href: None,
                    });
                }
                blocks.push(AdfBlock::Paragraph { inlines });
            }
        } else {
            chunk_lines.push(line);
        }
    }
    if !chunk_lines.is_empty() {
        let mut inlines = Vec::new();
        for (index, part) in chunk_lines.into_iter().enumerate() {
            if index > 0 {
                inlines.push(AdfInline::HardBreak);
            }
            inlines.push(AdfInline::Text {
                text: part.to_owned(),
                strong: false,
                em: false,
                code: false,
                strike: false,
                href: None,
            });
        }
        blocks.push(AdfBlock::Paragraph { inlines });
    }
    blocks
}

pub fn parse_adf_blocks(adf_json: Option<&str>, fallback_text: Option<&str>) -> Vec<AdfBlock> {
    if let Some(raw) = adf_json.map(str::trim).filter(|raw| !raw.is_empty()) {
        if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(raw) {
            let content = node_list(parsed.get("content"));
            if !content.is_empty() {
                let blocks = parse_adf_nodes(content);
                if !blocks.is_empty() {
                    return blocks;
                }
            }
        }
    }
    fallback_paragraphs(fallback_text)
}
