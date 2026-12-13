use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::CoreError;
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
    OauthCloud,
    OauthDc,
    #[default]
    ApiToken,
    Pat,
}

impl JiraAuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::OauthCloud => "oauth_cloud",
            Self::OauthDc => "oauth_dc",
            Self::ApiToken => "api_token",
            Self::Pat => "pat",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::OauthCloud, Self::OauthDc, Self::ApiToken, Self::Pat]
            .into_iter()
            .find(|method| method.as_str() == text)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "snake_case")]
pub enum AtlassianAuthKind {
    Hosted,
    Custom,
}

impl AtlassianAuthKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hosted => "hosted",
            Self::Custom => "custom",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [Self::Hosted, Self::Custom]
            .into_iter()
            .find(|kind| kind.as_str() == text)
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
    pub sprint_id: Option<i64>,
    pub board_id: Option<i64>,
    pub labels: Vec<String>,
    pub parent_key: Option<String>,
    pub updated_at: String,
    pub web_url: String,
    pub synced_at: i64,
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
}

impl JiraOutboxOp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Transition => "transition",
            Self::AddComment => "add_comment",
            Self::EditComment => "edit_comment",
            Self::DeleteComment => "delete_comment",
            Self::Assign => "assign",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        [
            Self::Transition,
            Self::AddComment,
            Self::EditComment,
            Self::DeleteComment,
            Self::Assign,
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
    text[at].is_ascii_uppercase() && (at == 0 || !text[at - 1].is_ascii_alphanumeric())
}

fn key_end(text: &[u8], start: usize) -> Option<usize> {
    let project = text[start..]
        .iter()
        .take_while(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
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

/// The issue keys (`[A-Z][A-Z0-9]+-\d+`, case-sensitive) in `text` whose project is in
/// `projects`, in order of first appearance and without repeats.
pub fn jira_issue_keys(text: &str, projects: &BTreeSet<String>) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut keys: Vec<String> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let found = is_key_start(bytes, at)
            .then(|| key_end(bytes, at))
            .flatten();
        let Some(end) = found else {
            at += 1;
            continue;
        };
        let key = &text[at..end];
        let project = key.rsplit_once('-').map_or(key, |(project, _)| project);
        if projects.contains(project) && !keys.iter().any(|known| known == key) {
            keys.push(key.to_owned());
        }
        at = end;
    }
    keys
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
