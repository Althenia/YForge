use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::{redirect::Policy, Client, Method, StatusCode, Url};
use serde::Deserialize;
use serde_json::{json, Value};
use yforge_core::{
    JiraAssignableUser, JiraAttachment, JiraAuthMethod, JiraBoard, JiraBoardColumn,
    JiraCapabilities, JiraComment, JiraIssue, JiraIssueDetail, JiraIssueList, JiraIssueUpdateInput,
    JiraKind, JiraProject, JiraRemoteLink, JiraSprint, JiraStatusCategory, JiraTransition,
};

use crate::error::{PlatformError, Result};
use crate::http::{encode, Http};
use crate::paging::{collect, Chunk, Listing};

const ACCEPT: &str = "application/json";
const ISSUE_FIELDS: &str = "summary,status,issuetype,project,assignee,updated";
const DETAIL_FIELDS: &str = "summary,description,status,issuetype,priority,project,assignee,reporter,created,sprint,labels,parent,updated,comment,attachment";
const ISSUE_PAGE: usize = 100;
const KEYS_PER_LOOKUP: usize = 50;
const PROJECT_PAGE: usize = 100;
const MAX_PROJECT_PAGES: usize = 50;
const MAX_BOARD_PAGES: usize = 20;
pub(crate) const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const ATTACHMENT_TIMEOUT: Duration = Duration::from_secs(30);
const MY_ISSUES_JQL: &str =
    "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";

pub(crate) enum AttachmentFetch {
    Downloaded {
        bytes: Vec<u8>,
        mime_type: Option<String>,
    },
    BrowserOnly {
        url: String,
    },
}

pub(crate) fn rest_capabilities() -> JiraCapabilities {
    JiraCapabilities {
        can_search: true,
        can_comment: true,
        can_transition: true,
        can_edit_issue: true,
        can_assign: true,
        can_download_attachments: true,
    }
}

pub(crate) fn escape_jql_string(text: &str) -> String {
    text.replace('\\', "\\\\").replace('"', "\\\"")
}

pub(crate) fn build_search_jql(
    query: Option<&str>,
    project_key: Option<&str>,
    jql: Option<&str>,
) -> String {
    if let Some(raw) = jql.map(str::trim).filter(|s| !s.is_empty()) {
        return raw.to_owned();
    }
    let mut clauses = Vec::new();
    if let Some(project) = project_key.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = escape_jql_string(project);
        clauses.push(format!("project = \"{escaped}\""));
    }
    if let Some(text) = query.map(str::trim).filter(|s| !s.is_empty()) {
        let escaped = escape_jql_string(text);
        clauses.push(format!("(summary ~ \"{escaped}\" OR text ~ \"{escaped}\")"));
    }
    if clauses.is_empty() {
        MY_ISSUES_JQL.to_owned()
    } else {
        format!("{} ORDER BY updated DESC", clauses.join(" AND "))
    }
}

fn origin_tuple(url: &Url) -> Option<(String, String, u16)> {
    let scheme = url.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" {
        return None;
    }
    let host = url.host_str()?.to_ascii_lowercase();
    let port = url.port_or_known_default()?;
    Some((scheme, host, port))
}

pub(crate) fn is_same_origin(candidate: &str, base: &str) -> bool {
    let (Ok(cand), Ok(root)) = (Url::parse(candidate), Url::parse(base)) else {
        return false;
    };
    match (origin_tuple(&cand), origin_tuple(&root)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn unix_now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

enum Cursor {
    Start,
    Token(String),
    Offset(u32),
}

pub(crate) struct JiraClient {
    http: Http,
    agile: Http,
    kind: JiraKind,
    site: String,
    api_origin: String,
    token: String,
    basic_user: Option<String>,
    connection_id: String,
    self_account_id: Option<String>,
}

#[derive(Deserialize)]
struct Myself {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    name: Option<String>,
}

#[derive(Deserialize)]
struct Project {
    key: String,
    name: String,
}

#[derive(Deserialize)]
struct ProjectPage {
    values: Vec<Project>,
    #[serde(rename = "isLast", default)]
    is_last: bool,
}

#[derive(Deserialize)]
struct Category {
    key: String,
}

#[derive(Deserialize)]
struct Status {
    #[serde(default)]
    id: String,
    name: String,
    #[serde(rename = "statusCategory")]
    category: Option<Category>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct ProjectKey {
    key: String,
}

#[derive(Deserialize)]
struct Assignee {
    #[serde(rename = "accountId")]
    account_id: Option<String>,
    name: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct SprintRef {
    id: i64,
}

#[derive(Deserialize)]
struct RawParentFields {
    summary: Option<String>,
}

#[derive(Deserialize)]
struct ParentRef {
    key: String,
    fields: Option<RawParentFields>,
}

#[derive(Deserialize)]
struct RawReporter {
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "avatarUrls")]
    avatar_urls: Option<std::collections::HashMap<String, String>>,
}

#[derive(Deserialize)]
struct RawAttachment {
    #[serde(default)]
    id: String,
    #[serde(default)]
    filename: String,
    #[serde(rename = "mimeType")]
    mime_type: Option<String>,
    #[serde(default)]
    size: u64,
    author: Option<CommentAuthor>,
    #[serde(default)]
    created: String,
    #[serde(default)]
    content: String,
    thumbnail: Option<String>,
}

#[derive(Deserialize)]
struct RawRemoteLinkIcon {
    url16x16: Option<String>,
}

#[derive(Deserialize)]
struct RawRemoteLinkObject {
    #[serde(default)]
    url: String,
    #[serde(default)]
    title: String,
    summary: Option<String>,
    icon: Option<RawRemoteLinkIcon>,
}

#[derive(Deserialize)]
struct RawRemoteLink {
    id: Option<Value>,
    relationship: Option<String>,
    object: Option<RawRemoteLinkObject>,
}

#[derive(Deserialize)]
struct CommentAuthor {
    #[serde(rename = "accountId")]
    account_id: Option<String>,
    name: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
}

#[derive(Deserialize)]
struct RawComment {
    id: String,
    author: Option<CommentAuthor>,
    body: Option<Value>,
    #[serde(default)]
    created: String,
    #[serde(default)]
    updated: String,
}

#[derive(Deserialize)]
struct CommentContainer {
    #[serde(default)]
    comments: Vec<RawComment>,
}

#[derive(Deserialize)]
struct Fields {
    #[serde(default)]
    summary: String,
    description: Option<Value>,
    status: Status,
    issuetype: Option<Named>,
    priority: Option<Named>,
    project: Option<ProjectKey>,
    assignee: Option<Assignee>,
    reporter: Option<RawReporter>,
    created: Option<String>,
    sprint: Option<SprintRef>,
    #[serde(default)]
    labels: Vec<String>,
    parent: Option<ParentRef>,
    updated: Option<String>,
    comment: Option<CommentContainer>,
    #[serde(default)]
    attachment: Vec<RawAttachment>,
}

#[derive(Deserialize)]
struct Issue {
    #[serde(default)]
    id: String,
    key: String,
    fields: Fields,
}

#[derive(Deserialize)]
struct Search {
    issues: Vec<Issue>,
    #[serde(rename = "nextPageToken")]
    next_page_token: Option<String>,
    total: Option<u32>,
}

#[derive(Deserialize)]
struct BoardLocation {
    #[serde(rename = "projectKey")]
    project_key: Option<String>,
}

#[derive(Deserialize)]
struct RawBoard {
    id: i64,
    name: String,
    #[serde(rename = "type", default)]
    board_type: String,
    location: Option<BoardLocation>,
}

#[derive(Deserialize)]
struct BoardPage {
    #[serde(default)]
    values: Vec<RawBoard>,
    #[serde(rename = "isLast", default)]
    is_last: bool,
}

#[derive(Deserialize)]
struct RawColumnStatus {
    id: String,
}

#[derive(Deserialize)]
struct RawBoardColumn {
    name: String,
    #[serde(default)]
    statuses: Vec<RawColumnStatus>,
}

#[derive(Deserialize)]
struct RawColumnConfig {
    #[serde(default)]
    columns: Vec<RawBoardColumn>,
}

#[derive(Deserialize)]
struct RawBoardConfig {
    #[serde(rename = "columnConfig")]
    column_config: Option<RawColumnConfig>,
}

#[derive(Deserialize)]
struct RawSprint {
    id: i64,
    name: String,
    state: String,
    #[serde(rename = "startDate")]
    start_date: Option<String>,
    #[serde(rename = "endDate")]
    end_date: Option<String>,
}

#[derive(Deserialize)]
struct SprintPage {
    #[serde(default)]
    values: Vec<RawSprint>,
    #[serde(rename = "isLast", default)]
    is_last: bool,
}

#[derive(Deserialize)]
struct RawTransitionField {
    #[serde(default)]
    required: bool,
}

#[derive(Deserialize)]
struct RawTransition {
    id: String,
    name: String,
    to: Status,
    #[serde(default)]
    fields: std::collections::HashMap<String, RawTransitionField>,
}

#[derive(Deserialize)]
struct TransitionsResponse {
    #[serde(default)]
    transitions: Vec<RawTransition>,
}

#[derive(Deserialize)]
struct RawUser {
    #[serde(rename = "accountId")]
    account_id: Option<String>,
    name: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "emailAddress")]
    email_address: Option<String>,
}

fn category_of(key: Option<&str>) -> JiraStatusCategory {
    match key {
        Some("done") => JiraStatusCategory::Done,
        Some("indeterminate") => JiraStatusCategory::InProgress,
        _ => JiraStatusCategory::ToDo,
    }
}

/// Converts plain text (with basic paragraph & fenced code block support) into valid ADF v1 JSON.
pub fn text_to_adf(text: &str) -> Value {
    let mut content: Vec<Value> = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        if let Some(rest) = line.trim_start().strip_prefix("```") {
            let lang = rest.trim();
            let mut code_lines = Vec::new();
            for next in lines.by_ref() {
                if next.trim_start().starts_with("```") {
                    break;
                }
                code_lines.push(next);
            }
            let mut attrs = serde_json::Map::new();
            if !lang.is_empty() {
                attrs.insert("language".to_owned(), Value::String(lang.to_owned()));
            }
            content.push(json!({
                "type": "codeBlock",
                "attrs": attrs,
                "content": [{ "type": "text", "text": code_lines.join("\n") }]
            }));
        } else if line.trim().is_empty() {
            continue;
        } else {
            let mut paragraph = vec![line.to_owned()];
            while let Some(next) = lines.peek() {
                if next.trim().is_empty() || next.trim_start().starts_with("```") {
                    break;
                }
                paragraph.push(lines.next().unwrap_or_default().to_owned());
            }
            content.push(json!({
                "type": "paragraph",
                "content": [{ "type": "text", "text": paragraph.join("\n") }]
            }));
        }
    }
    if content.is_empty() {
        content.push(json!({
            "type": "paragraph",
            "content": [{ "type": "text", "text": "" }]
        }));
    }
    json!({
        "type": "doc",
        "version": 1,
        "content": content
    })
}

/// Extracts readable plain text from an ADF JSON document or plain Jira v2 string.
pub fn adf_to_plain_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        return text.to_owned();
    }
    fn walk(node: &Value, out: &mut String) {
        let kind = node.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "text" => {
                if let Some(t) = node.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            "hardBreak" => out.push('\n'),
            "mention" => {
                if let Some(t) = node.pointer("/attrs/text").and_then(Value::as_str) {
                    out.push_str(t);
                }
            }
            "inlineCard" => {
                if let Some(url) = node.pointer("/attrs/url").and_then(Value::as_str) {
                    out.push_str(url);
                }
            }
            "status" => {
                if let Some(t) = node.pointer("/attrs/text").and_then(Value::as_str) {
                    out.push('[');
                    out.push_str(t);
                    out.push(']');
                }
            }
            _ => {
                if let Some(children) = node.get("content").and_then(Value::as_array) {
                    for child in children {
                        walk(child, out);
                    }
                }
                if matches!(
                    kind,
                    "paragraph" | "heading" | "listItem" | "codeBlock" | "blockquote" | "tableRow"
                ) && !out.ends_with('\n')
                {
                    out.push('\n');
                }
            }
        }
    }
    let mut out = String::new();
    walk(value, &mut out);
    out.trim().to_owned()
}

fn extract_body(value: Option<&Value>) -> (Option<String>, String) {
    match value {
        None | Some(Value::Null) => (None, String::new()),
        Some(Value::String(text)) => (None, text.clone()),
        Some(adf) => {
            let raw = serde_json::to_string(adf).ok();
            let plain = adf_to_plain_text(adf);
            (raw, plain)
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct RawPermissionEntry {
    #[serde(rename = "havePermission", default)]
    have_permission: bool,
}

#[derive(Deserialize)]
struct RawPermissionsResponse {
    #[serde(default)]
    permissions: std::collections::HashMap<String, RawPermissionEntry>,
}

pub(crate) fn capabilities_from_permissions(
    permissions: &std::collections::HashMap<String, RawPermissionEntry>,
) -> JiraCapabilities {
    let mut caps = rest_capabilities();
    if let Some(entry) = permissions.get("EDIT_ISSUE") {
        caps.can_edit_issue = entry.have_permission;
    }
    if let Some(entry) = permissions.get("ADD_COMMENTS") {
        caps.can_comment = entry.have_permission;
    }
    if let Some(entry) = permissions.get("ASSIGN_ISSUES") {
        caps.can_assign = entry.have_permission;
    }
    if let Some(entry) = permissions.get("TRANSITION_ISSUES") {
        caps.can_transition = entry.have_permission;
    }
    caps
}

impl JiraClient {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        kind: JiraKind,
        auth_method: JiraAuthMethod,
        site: &str,
        cloud_id: Option<&str>,
        api_base: Option<&str>,
        email: Option<&str>,
        token: &str,
        connection_id: &str,
        self_account_id: Option<String>,
    ) -> Result<Self> {
        let host = yforge_core::jira_site_host(site);
        let (rest_base, agile_base, api_origin, basic_user) = match (kind, auth_method) {
            (JiraKind::Cloud, JiraAuthMethod::OauthCloud | JiraAuthMethod::Oauth) => {
                let cid = cloud_id.filter(|v| !v.is_empty()).ok_or_else(|| {
                    PlatformError::invalid("Jira Cloud OAuth connection is missing its cloud_id")
                })?;
                let root = api_base
                    .unwrap_or(crate::atlassian_oauth::ATLASSIAN_API_BASE)
                    .trim_end_matches('/');
                (
                    format!("{root}/ex/jira/{cid}/rest/api/3"),
                    format!("{root}/ex/jira/{cid}/rest/agile/1.0"),
                    root.to_owned(),
                    None,
                )
            }
            (JiraKind::Cloud, _) => {
                let Some(email) = email else {
                    return Err(PlatformError::invalid(
                        "Jira Cloud needs the email of the account that owns the API token",
                    ));
                };
                (
                    format!("{site}/rest/api/3"),
                    format!("{site}/rest/agile/1.0"),
                    site.to_owned(),
                    Some(email),
                )
            }
            (JiraKind::DataCenter, _) => (
                format!("{site}/rest/api/2"),
                format!("{site}/rest/agile/1.0"),
                site.to_owned(),
                None,
            ),
        };
        let http = match basic_user {
            Some(user) => Http::basic(&host, user, token, rest_base, ACCEPT)?,
            None => Http::bearer(&host, token, rest_base, ACCEPT)?,
        };
        let agile = match basic_user {
            Some(user) => Http::basic(&host, user, token, agile_base, ACCEPT)?,
            None => Http::bearer(&host, token, agile_base, ACCEPT)?,
        };
        Ok(Self {
            http,
            agile,
            kind,
            site: site.to_owned(),
            api_origin,
            token: token.to_owned(),
            basic_user: basic_user.map(str::to_owned),
            connection_id: connection_id.to_owned(),
            self_account_id,
        })
    }

    fn missing(&self, what: &str) -> String {
        format!("No Jira {what} found at {}", self.http.host())
    }

    /// The display name of the signed-in user and the projects the user can see.
    pub(crate) async fn identify(&self) -> Result<(String, Vec<JiraProject>)> {
        let value = self
            .http
            .call(Method::GET, "/myself", None, &self.missing("API"))
            .await?;
        let me: Myself = self.http.decode(value)?;
        let name = me
            .display_name
            .filter(|name| !name.trim().is_empty())
            .or(me.name)
            .ok_or_else(|| PlatformError::AuthFailed {
                host: self.http.host().to_owned(),
                detail: "the server did not identify an authenticated user".to_owned(),
            })?;
        Ok((name, self.projects().await?))
    }

    pub(crate) async fn projects(&self) -> Result<Vec<JiraProject>> {
        let missing = self.missing("projects");
        let projects = match self.kind {
            JiraKind::DataCenter => {
                let value = self
                    .http
                    .call(Method::GET, "/project", None, &missing)
                    .await?;
                self.http.decode::<Vec<Project>>(value)?
            }
            JiraKind::Cloud => {
                let mut all = Vec::new();
                for _ in 0..MAX_PROJECT_PAGES {
                    let path = format!(
                        "/project/search?startAt={}&maxResults={PROJECT_PAGE}",
                        all.len()
                    );
                    let value = self.http.call(Method::GET, &path, None, &missing).await?;
                    let page: ProjectPage = self.http.decode(value)?;
                    let done = page.is_last || page.values.is_empty();
                    all.extend(page.values);
                    if done {
                        break;
                    }
                }
                all
            }
        };
        Ok(projects
            .into_iter()
            .map(|project| JiraProject {
                key: project.key,
                name: project.name,
            })
            .collect())
    }

    async fn search_page(&self, jql: &str, limit: usize, cursor: &str) -> Result<Search> {
        let endpoint = match self.kind {
            JiraKind::Cloud => "/search/jql",
            JiraKind::DataCenter => "/search",
        };
        let path = format!(
            "{endpoint}?jql={}&fields={}&maxResults={limit}{cursor}",
            encode(jql),
            encode(ISSUE_FIELDS)
        );
        let value = self
            .http
            .call(Method::GET, &path, None, &self.missing("search"))
            .await?;
        self.http.decode(value)
    }

    async fn search(&self, jql: &str, limit: usize) -> Result<Vec<JiraIssue>> {
        let found = self.search_page(jql, limit, "").await?;
        Ok(found
            .issues
            .into_iter()
            .map(|issue| self.issue(issue))
            .collect())
    }

    async fn search_all(&self, jql: &str) -> Result<Listing<JiraIssue>> {
        collect(Cursor::Start, |cursor| async move {
            let query = match &cursor {
                Cursor::Start => String::new(),
                Cursor::Token(token) => format!("&nextPageToken={}", encode(token)),
                Cursor::Offset(start) => format!("&startAt={start}"),
            };
            let found = self.search_page(jql, ISSUE_PAGE, &query).await?;
            let taken = match cursor {
                Cursor::Offset(start) => start as usize,
                _ => 0,
            } + found.issues.len();
            let next = match (self.kind, found.next_page_token) {
                (JiraKind::Cloud, token) => token.map(Cursor::Token),
                (JiraKind::DataCenter, _) => found
                    .total
                    .filter(|total| (taken as u32) < *total)
                    .map(|_| Cursor::Offset(taken as u32)),
            };
            Ok(Chunk {
                total: found.total,
                items: found
                    .issues
                    .into_iter()
                    .map(|issue| self.issue(issue))
                    .collect(),
                next,
            })
        })
        .await
    }

    fn issue(&self, issue: Issue) -> JiraIssue {
        let fields = issue.fields;
        let project = fields
            .project
            .map(|project| project.key)
            .unwrap_or_else(|| issue.key.split('-').next().unwrap_or_default().to_owned());
        JiraIssue {
            web_url: format!("{}/browse/{}", self.site, issue.key),
            key: issue.key,
            summary: fields.summary,
            status_category: category_of(fields.status.category.as_ref().map(|c| c.key.as_str())),
            status: fields.status.name,
            issue_type: fields.issuetype.map(|kind| kind.name).unwrap_or_default(),
            project,
            assignee: fields.assignee.and_then(|assignee| assignee.display_name),
            updated_at: fields.updated.unwrap_or_default(),
            connection_id: self.connection_id.clone(),
        }
    }

    fn issue_detail_from(
        &self,
        issue: Issue,
        board_id: Option<i64>,
        sprint_id_override: Option<i64>,
    ) -> (JiraIssueDetail, Vec<JiraComment>) {
        let fields = issue.fields;
        let project = fields
            .project
            .map(|project| project.key)
            .unwrap_or_else(|| issue.key.split('-').next().unwrap_or_default().to_owned());
        let (description_adf, description_text) = extract_body(fields.description.as_ref());
        let comments = fields
            .comment
            .map(|c| {
                c.comments
                    .into_iter()
                    .map(|raw| self.comment_from(&issue.key, raw))
                    .collect()
            })
            .unwrap_or_default();
        let reporter_name = fields
            .reporter
            .as_ref()
            .and_then(|r| r.display_name.clone());
        let reporter_avatar = fields.reporter.and_then(|r| {
            r.avatar_urls.and_then(|urls| {
                urls.get("48x48")
                    .or_else(|| urls.get("32x32"))
                    .or_else(|| urls.get("24x24"))
                    .or_else(|| urls.values().next())
                    .cloned()
            })
        });
        let (parent_key, parent_summary) = match fields.parent {
            Some(p) => (Some(p.key), p.fields.and_then(|f| f.summary)),
            None => (None, None),
        };
        let updated_raw = fields.updated.unwrap_or_default();
        let attachments = fields
            .attachment
            .into_iter()
            .map(|att| {
                let downloadable = !att.content.is_empty()
                    && (is_same_origin(&att.content, &self.site)
                        || is_same_origin(&att.content, &self.api_origin));
                JiraAttachment {
                    id: att.id,
                    filename: att.filename,
                    mime_type: att.mime_type,
                    size_bytes: att.size,
                    author_name: att.author.and_then(|a| a.display_name),
                    created_at: (!att.created.is_empty()).then_some(att.created),
                    content_url: att.content,
                    thumbnail_url: att.thumbnail,
                    downloadable,
                }
            })
            .collect();
        let detail = JiraIssueDetail {
            connection_id: self.connection_id.clone(),
            web_url: format!("{}/browse/{}", self.site, issue.key),
            key: issue.key,
            issue_id: issue.id,
            summary: fields.summary,
            description_adf,
            description_text,
            status_id: fields.status.id,
            status: fields.status.name,
            status_category: category_of(fields.status.category.as_ref().map(|c| c.key.as_str())),
            issue_type: fields.issuetype.map(|k| k.name).unwrap_or_default(),
            priority: fields.priority.map(|p| p.name),
            project,
            assignee_id: fields
                .assignee
                .as_ref()
                .and_then(|a| a.account_id.clone().or_else(|| a.name.clone())),
            assignee: fields.assignee.and_then(|a| a.display_name),
            reporter_name,
            reporter_avatar,
            created_at: fields.created,
            updated_at_remote: (!updated_raw.is_empty()).then_some(updated_raw.clone()),
            sprint_id: fields.sprint.map(|s| s.id).or(sprint_id_override),
            board_id,
            labels: fields.labels,
            parent_key,
            parent_summary,
            attachments,
            remote_links: Vec::new(),
            capabilities: rest_capabilities(),
            updated_at: updated_raw,
            synced_at: unix_now(),
        };
        (detail, comments)
    }

    fn comment_from(&self, issue_key: &str, raw: RawComment) -> JiraComment {
        let author_id = raw
            .author
            .as_ref()
            .and_then(|a| a.account_id.clone().or_else(|| a.name.clone()));
        let author_name = raw
            .author
            .and_then(|a| a.display_name)
            .unwrap_or_else(|| "Unknown".to_owned());
        let (body_adf, body_text) = extract_body(raw.body.as_ref());
        let is_mine = match (&self.self_account_id, &author_id) {
            (Some(me), Some(author)) => me == author,
            _ => false,
        };
        JiraComment {
            connection_id: self.connection_id.clone(),
            comment_id: raw.id,
            issue_key: issue_key.to_owned(),
            author_id,
            author_name,
            body_adf,
            body_text,
            created_at: raw.created,
            updated_at: raw.updated,
            is_mine,
            pending_outbox_id: None,
        }
    }

    pub(crate) async fn my_issues(&self) -> Result<Listing<JiraIssue>> {
        self.search_all(MY_ISSUES_JQL).await
    }

    pub(crate) async fn issues(&self, keys: &[&str]) -> Result<Vec<JiraIssue>> {
        let mut found = Vec::with_capacity(keys.len());
        for batch in keys.chunks(KEYS_PER_LOOKUP) {
            let jql = format!("key in ({})", batch.join(","));
            found.extend(self.search(&jql, batch.len()).await?);
        }
        Ok(found)
    }

    pub(crate) async fn boards(&self, project_key: Option<&str>) -> Result<Vec<JiraBoard>> {
        let mut all = Vec::new();
        let now = unix_now();
        for _ in 0..MAX_BOARD_PAGES {
            let mut path = format!("/board?startAt={}&maxResults=50", all.len());
            if let Some(project) = project_key {
                path.push_str(&format!("&projectKeyOrId={}", encode(project)));
            }
            let value = self
                .agile
                .call(Method::GET, &path, None, &self.missing("Agile boards"))
                .await?;
            let page: BoardPage = self.agile.decode(value)?;
            let done = page.is_last || page.values.is_empty();
            for raw in page.values {
                all.push(JiraBoard {
                    connection_id: self.connection_id.clone(),
                    board_id: raw.id,
                    name: raw.name,
                    board_type: raw.board_type,
                    project_key: raw.location.and_then(|loc| loc.project_key),
                    columns: Vec::new(),
                    synced_at: now,
                });
            }
            if done {
                break;
            }
        }
        Ok(all)
    }

    pub(crate) async fn board_columns(&self, board_id: i64) -> Result<Vec<JiraBoardColumn>> {
        let path = format!("/board/{board_id}/configuration");
        let value = self
            .agile
            .call(
                Method::GET,
                &path,
                None,
                &self.missing("board configuration"),
            )
            .await?;
        let config: RawBoardConfig = self.agile.decode(value)?;
        Ok(config
            .column_config
            .map(|cc| {
                cc.columns
                    .into_iter()
                    .map(|col| JiraBoardColumn {
                        name: col.name,
                        status_ids: col.statuses.into_iter().map(|s| s.id).collect(),
                    })
                    .collect()
            })
            .unwrap_or_default())
    }

    pub(crate) async fn board_sprints(&self, board_id: i64) -> Result<Vec<JiraSprint>> {
        let mut all = Vec::new();
        let now = unix_now();
        let path = format!("/board/{board_id}/sprint?state=active,future&maxResults=50");
        match self
            .agile
            .call(Method::GET, &path, None, &self.missing("board sprints"))
            .await
        {
            Ok(value) => {
                let page: SprintPage = self.agile.decode(value)?;
                for raw in page.values {
                    all.push(JiraSprint {
                        connection_id: self.connection_id.clone(),
                        sprint_id: raw.id,
                        board_id,
                        name: raw.name,
                        state: raw.state,
                        start_date: raw.start_date,
                        end_date: raw.end_date,
                        synced_at: now,
                    });
                }
                let _ = page.is_last;
                Ok(all)
            }
            // Kanban boards return 400 "The board does not support sprints"
            Err(PlatformError::Api { status: 400, .. }) => Ok(Vec::new()),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn board_issues(
        &self,
        board_id: i64,
        sprint_id: Option<i64>,
        updated_since: Option<&str>,
    ) -> Result<Vec<JiraIssueDetail>> {
        let mut all = Vec::new();
        let base = match sprint_id {
            Some(sid) => format!("/board/{board_id}/sprint/{sid}/issue"),
            None => format!("/board/{board_id}/issue"),
        };
        let mut start_at: u32 = 0;
        for _ in 0..10 {
            let mut path = format!(
                "{base}?startAt={start_at}&maxResults={ISSUE_PAGE}&fields={}",
                encode(DETAIL_FIELDS)
            );
            if let Some(since) = updated_since.filter(|s| !s.trim().is_empty()) {
                let jql = format!("updated >= \"{since}\"");
                path.push_str(&format!("&jql={}", encode(&jql)));
            }
            let value = self
                .agile
                .call(Method::GET, &path, None, &self.missing("board issues"))
                .await?;
            let page: Search = self.agile.decode(value)?;
            let count = page.issues.len();
            for issue in page.issues {
                let (detail, _) = self.issue_detail_from(issue, Some(board_id), sprint_id);
                all.push(detail);
            }
            start_at += u32::try_from(count).unwrap_or(0);
            let done = count == 0
                || page.total.is_some_and(|total| start_at >= total)
                || count < ISSUE_PAGE;
            if done {
                break;
            }
        }
        Ok(all)
    }

    pub(crate) async fn issue_permissions(&self, issue_id: &str) -> Result<JiraCapabilities> {
        let path = format!(
            "/mypermissions?issueId={}&permissions=EDIT_ISSUE,ADD_COMMENTS,ASSIGN_ISSUES,TRANSITION_ISSUES",
            encode(issue_id)
        );
        let value = match self
            .http
            .call(Method::GET, &path, None, &self.missing("permissions"))
            .await
        {
            Ok(v) => v,
            Err(
                PlatformError::NotFound { .. }
                | PlatformError::AuthFailed { .. }
                | PlatformError::Api { status: 400, .. },
            ) => return Ok(rest_capabilities()),
            Err(error) => return Err(error),
        };
        let response: RawPermissionsResponse = self.http.decode(value)?;
        Ok(capabilities_from_permissions(&response.permissions))
    }

    pub(crate) async fn issue_detail(
        &self,
        key: &str,
    ) -> Result<(JiraIssueDetail, Vec<JiraComment>)> {
        let path = format!("/issue/{}?fields={}", encode(key), encode(DETAIL_FIELDS));
        let value = self
            .http
            .call(Method::GET, &path, None, &self.missing("issue"))
            .await?;
        let issue: Issue = self.http.decode(value)?;
        let (mut detail, comments) = self.issue_detail_from(issue, None, None);
        if !detail.issue_id.is_empty() {
            if let Ok(caps) = self.issue_permissions(&detail.issue_id).await {
                detail.capabilities = caps;
            }
        }
        Ok((detail, comments))
    }

    pub(crate) async fn issue_transitions(&self, key: &str) -> Result<Vec<JiraTransition>> {
        let path = format!(
            "/issue/{}/transitions?expand=transitions.fields",
            encode(key)
        );
        let value = self
            .http
            .call(Method::GET, &path, None, &self.missing("transitions"))
            .await?;
        let response: TransitionsResponse = self.http.decode(value)?;
        Ok(response
            .transitions
            .into_iter()
            .map(|tr| JiraTransition {
                id: tr.id,
                name: tr.name,
                to_status_id: tr.to.id,
                to_status_name: tr.to.name,
                to_status_category: category_of(tr.to.category.as_ref().map(|c| c.key.as_str())),
                has_required_fields: tr.fields.values().any(|f| f.required),
            })
            .collect())
    }

    pub(crate) async fn transition_issue(&self, key: &str, transition_id: &str) -> Result<()> {
        let path = format!("/issue/{}/transitions", encode(key));
        let body = json!({ "transition": { "id": transition_id } });
        self.http
            .call(Method::POST, &path, Some(body), &self.missing("issue"))
            .await?;
        Ok(())
    }

    pub(crate) async fn issue_comments(&self, key: &str) -> Result<Vec<JiraComment>> {
        let path = format!("/issue/{}/comment", encode(key));
        let value = self
            .http
            .call(Method::GET, &path, None, &self.missing("comments"))
            .await?;
        let container: CommentContainer = self.http.decode(value)?;
        Ok(container
            .comments
            .into_iter()
            .map(|raw| self.comment_from(key, raw))
            .collect())
    }

    pub(crate) async fn add_comment(&self, key: &str, body_text: &str) -> Result<JiraComment> {
        let path = format!("/issue/{}/comment", encode(key));
        let body = match self.kind {
            JiraKind::Cloud => json!({ "body": text_to_adf(body_text) }),
            JiraKind::DataCenter => json!({ "body": body_text }),
        };
        let value = self
            .http
            .call(Method::POST, &path, Some(body), &self.missing("issue"))
            .await?;
        let raw: RawComment = self.http.decode(value)?;
        Ok(self.comment_from(key, raw))
    }

    pub(crate) async fn edit_comment(
        &self,
        key: &str,
        comment_id: &str,
        body_text: &str,
    ) -> Result<JiraComment> {
        let path = format!("/issue/{}/comment/{}", encode(key), encode(comment_id));
        let body = match self.kind {
            JiraKind::Cloud => json!({ "body": text_to_adf(body_text) }),
            JiraKind::DataCenter => json!({ "body": body_text }),
        };
        let value = self
            .http
            .call(Method::PUT, &path, Some(body), &self.missing("comment"))
            .await?;
        let raw: RawComment = self.http.decode(value)?;
        Ok(self.comment_from(key, raw))
    }

    pub(crate) async fn delete_comment(&self, key: &str, comment_id: &str) -> Result<()> {
        let path = format!("/issue/{}/comment/{}", encode(key), encode(comment_id));
        self.http
            .call(Method::DELETE, &path, None, &self.missing("comment"))
            .await?;
        Ok(())
    }

    pub(crate) async fn assign_issue(&self, key: &str, account_id: Option<&str>) -> Result<()> {
        let path = format!("/issue/{}/assignee", encode(key));
        let body = match self.kind {
            JiraKind::Cloud => json!({ "accountId": account_id }),
            JiraKind::DataCenter => json!({ "name": account_id }),
        };
        self.http
            .call(Method::PUT, &path, Some(body), &self.missing("issue"))
            .await?;
        Ok(())
    }

    pub(crate) async fn assignable_users(
        &self,
        project_key: &str,
    ) -> Result<Vec<JiraAssignableUser>> {
        let path = format!(
            "/user/assignable/search?project={}&maxResults=50",
            encode(project_key)
        );
        let value = self
            .http
            .call(Method::GET, &path, None, &self.missing("assignable users"))
            .await?;
        let users: Vec<RawUser> = self.http.decode(value)?;
        Ok(users
            .into_iter()
            .filter_map(|u| {
                let id = u.account_id.or(u.name)?;
                Some(JiraAssignableUser {
                    account_id: id,
                    display_name: u.display_name.unwrap_or_default(),
                    email: u.email_address,
                })
            })
            .collect())
    }

    pub(crate) async fn search_issues(&self, jql: &str, limit: usize) -> Result<JiraIssueList> {
        let clamped = limit.clamp(1, ISSUE_PAGE);
        let page = self.search_page(jql, clamped, "").await?;
        let total = page.total;
        let has_more =
            page.next_page_token.is_some() || total.is_some_and(|t| (page.issues.len() as u32) < t);
        let issues = page
            .issues
            .into_iter()
            .map(|issue| self.issue(issue))
            .collect();
        Ok(JiraIssueList {
            issues,
            total,
            capped: has_more,
        })
    }

    pub(crate) async fn remote_links(&self, key: &str) -> Result<Vec<JiraRemoteLink>> {
        let path = format!("/issue/{}/remotelink", encode(key));
        let value = match self
            .http
            .call(Method::GET, &path, None, &self.missing("remote links"))
            .await
        {
            Ok(v) => v,
            Err(PlatformError::NotFound { .. }) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let raw_links: Vec<RawRemoteLink> = self.http.decode(value)?;
        Ok(raw_links
            .into_iter()
            .filter_map(|raw| {
                let obj = raw.object?;
                if obj.url.trim().is_empty() {
                    return None;
                }
                let id = match raw.id {
                    Some(Value::String(s)) => s,
                    Some(Value::Number(n)) => n.to_string(),
                    _ => obj.url.clone(),
                };
                Some(JiraRemoteLink {
                    id,
                    title: if obj.title.trim().is_empty() {
                        obj.url.clone()
                    } else {
                        obj.title
                    },
                    url: obj.url,
                    relationship: raw.relationship,
                    icon_url: obj.icon.and_then(|i| i.url16x16),
                    summary: obj.summary,
                })
            })
            .collect())
    }

    pub(crate) async fn update_issue(
        &self,
        key: &str,
        update: &JiraIssueUpdateInput,
    ) -> Result<()> {
        let mut fields = serde_json::Map::new();
        if let Some(summary) = &update.summary {
            let trimmed = summary.trim();
            if trimmed.is_empty() {
                return Err(PlatformError::invalid("issue summary cannot be empty"));
            }
            fields.insert("summary".to_owned(), json!(trimmed));
        }
        if let Some(description_text) = &update.description_text {
            let body = match self.kind {
                JiraKind::Cloud => text_to_adf(description_text),
                JiraKind::DataCenter => Value::String(description_text.clone()),
            };
            fields.insert("description".to_owned(), body);
        }
        if let Some(priority_name) = &update.priority_name {
            let trimmed = priority_name.trim();
            if !trimmed.is_empty() {
                fields.insert("priority".to_owned(), json!({ "name": trimmed }));
            }
        }
        if let Some(labels) = &update.labels {
            fields.insert("labels".to_owned(), json!(labels));
        }
        if fields.is_empty() {
            return Err(PlatformError::invalid("no issue fields provided to update"));
        }
        let path = format!("/issue/{}", encode(key));
        let body = json!({ "fields": Value::Object(fields) });
        self.http
            .call(Method::PUT, &path, Some(body), &self.missing("issue"))
            .await?;
        Ok(())
    }

    pub(crate) async fn download_attachment(
        &self,
        content_url: &str,
        max_bytes: usize,
    ) -> Result<AttachmentFetch> {
        let trimmed = content_url.trim();
        let parsed =
            Url::parse(trimmed).map_err(|_| PlatformError::invalid("attachment URL is invalid"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(PlatformError::invalid(
                "attachment URL must use http or https",
            ));
        }
        let same_origin =
            is_same_origin(trimmed, &self.site) || is_same_origin(trimmed, &self.api_origin);
        if !same_origin {
            return Ok(AttachmentFetch::BrowserOnly {
                url: trimmed.to_owned(),
            });
        }

        let client = Client::builder()
            .timeout(ATTACHMENT_TIMEOUT)
            .redirect(Policy::none())
            .build()
            .map_err(|error| PlatformError::Network {
                host: self.http.host().to_owned(),
                detail: error.to_string(),
            })?;
        let mut request = client.get(trimmed);
        request = match &self.basic_user {
            Some(user) => request.basic_auth(user, Some(&self.token)),
            None => request.bearer_auth(&self.token),
        };
        let mut response = request
            .send()
            .await
            .map_err(|error| PlatformError::Network {
                host: self.http.host().to_owned(),
                detail: if error.is_timeout() {
                    "attachment download timed out".to_owned()
                } else if error.is_connect() {
                    "could not connect to download attachment".to_owned()
                } else {
                    "attachment download failed".to_owned()
                },
            })?;
        let status = response.status();
        if status.is_redirection() {
            return Ok(AttachmentFetch::BrowserOnly {
                url: trimmed.to_owned(),
            });
        }
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
            return Err(PlatformError::AuthFailed {
                host: self.http.host().to_owned(),
                detail: "permission denied downloading attachment".to_owned(),
            });
        }
        if status == StatusCode::NOT_FOUND {
            return Err(PlatformError::NotFound {
                detail: self.missing("attachment"),
            });
        }
        if !status.is_success() {
            return Err(PlatformError::Api {
                host: self.http.host().to_owned(),
                status: status.as_u16(),
                detail: format!("attachment download returned HTTP {}", status.as_u16()),
            });
        }
        if let Some(len) = response.content_length() {
            if len > max_bytes as u64 {
                return Err(PlatformError::invalid(format!(
                    "attachment exceeds the {max_bytes}-byte download limit"
                )));
            }
        }
        let mime_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty());
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| PlatformError::Network {
                host: self.http.host().to_owned(),
                detail: if error.is_timeout() {
                    "attachment download timed out".to_owned()
                } else {
                    "attachment stream interrupted".to_owned()
                },
            })?
        {
            if bytes.len().saturating_add(chunk.len()) > max_bytes {
                return Err(PlatformError::invalid(format!(
                    "attachment exceeds the {max_bytes}-byte download limit"
                )));
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(AttachmentFetch::Downloaded { bytes, mime_type })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use yforge_core::{JiraAuthMethod, JiraIssueUpdateInput, JiraKind};

    use super::{build_search_jql, is_same_origin, AttachmentFetch, Issue, JiraClient};

    async fn serve_once(
        status: &str,
        headers: &str,
        body: Vec<u8>,
    ) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://127.0.0.1:{}", addr.port());
        let status = status.to_owned();
        let headers = headers.to_owned();
        let handle = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let read = stream.read(&mut buf).await.unwrap_or(0);
            let req = String::from_utf8_lossy(&buf[..read]).into_owned();
            let reply_head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
                body.len()
            );
            let _ = stream.write_all(reply_head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
            req
        });
        (url, handle)
    }

    #[test]
    fn build_search_jql_escapes_text_and_respects_explicit_jql() {
        assert_eq!(
            build_search_jql(Some("foo"), Some("PROJ"), Some("status = Open")),
            "status = Open"
        );
        assert_eq!(
            build_search_jql(Some("bad \"quote\""), Some("APP"), None),
            "project = \"APP\" AND (summary ~ \"bad \\\"quote\\\"\" OR text ~ \"bad \\\"quote\\\"\") ORDER BY updated DESC"
        );
        assert_eq!(
            build_search_jql(None, None, None),
            "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC"
        );
    }

    #[test]
    fn same_origin_checks_scheme_host_and_port() {
        assert!(is_same_origin(
            "https://acme.atlassian.net/rest/api/3/attachment/content/1",
            "https://acme.atlassian.net"
        ));
        assert!(!is_same_origin(
            "https://evil.example.com/file",
            "https://acme.atlassian.net"
        ));
        assert!(!is_same_origin(
            "http://acme.atlassian.net/file",
            "https://acme.atlassian.net"
        ));
        assert!(!is_same_origin(
            "https://acme.atlassian.net:8443/file",
            "https://acme.atlassian.net"
        ));
    }

    #[test]
    fn issue_detail_from_populates_reporter_parent_timestamps_attachments_and_capabilities() {
        let client = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            "https://jira.example.com",
            None,
            None,
            None,
            "secret-pat",
            "conn-1",
            None,
        )
        .unwrap();
        let issue: Issue = serde_json::from_value(json!({
            "id": "100",
            "key": "APP-7",
            "fields": {
                "summary": "Ship feature",
                "status": { "id": "3", "name": "In Progress", "statusCategory": { "key": "indeterminate" } },
                "issuetype": { "name": "Story" },
                "priority": { "name": "High" },
                "project": { "key": "APP" },
                "reporter": { "displayName": "Alice", "avatarUrls": { "48x48": "https://jira.example.com/avatar.png" } },
                "created": "2026-01-01T10:00:00.000+0000",
                "updated": "2026-01-02T11:00:00.000+0000",
                "labels": ["backend", "urgent"],
                "parent": { "key": "APP-1", "fields": { "summary": "Epic root" } },
                "attachment": [
                    {
                        "id": "11",
                        "filename": "spec.pdf",
                        "mimeType": "application/pdf",
                        "size": 1024,
                        "author": { "displayName": "Bob" },
                        "created": "2026-01-01T12:00:00.000+0000",
                        "content": "https://jira.example.com/secure/attachment/11/spec.pdf"
                    },
                    {
                        "id": "12",
                        "filename": "ext.png",
                        "content": "https://cdn.other.example/ext.png"
                    }
                ]
            }
        }))
        .unwrap();
        let (detail, _) = client.issue_detail_from(issue, None, None);
        assert_eq!(detail.reporter_name.as_deref(), Some("Alice"));
        assert_eq!(
            detail.reporter_avatar.as_deref(),
            Some("https://jira.example.com/avatar.png")
        );
        assert_eq!(
            detail.created_at.as_deref(),
            Some("2026-01-01T10:00:00.000+0000")
        );
        assert_eq!(
            detail.updated_at_remote.as_deref(),
            Some("2026-01-02T11:00:00.000+0000")
        );
        assert_eq!(detail.parent_key.as_deref(), Some("APP-1"));
        assert_eq!(detail.parent_summary.as_deref(), Some("Epic root"));
        assert_eq!(detail.labels, vec!["backend", "urgent"]);
        assert_eq!(detail.attachments.len(), 2);
        assert!(detail.attachments[0].downloadable);
        assert!(!detail.attachments[1].downloadable);
        assert!(detail.capabilities.can_edit_issue);
        assert!(detail.capabilities.can_download_attachments);
    }

    #[tokio::test]
    async fn download_attachment_allows_same_origin_and_refuses_cross_origin_or_redirect_leaks() {
        let (origin, handle) = serve_once(
            "200 OK",
            "Content-Type: text/plain; charset=utf-8\r\n",
            b"hello attachment".to_vec(),
        )
        .await;
        let client = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &origin,
            None,
            None,
            None,
            "super-secret-token",
            "conn-1",
            None,
        )
        .unwrap();
        let ok = client
            .download_attachment(&format!("{origin}/att/1"), 1024)
            .await
            .unwrap();
        let req = handle.await.unwrap();
        assert!(req.contains("Bearer super-secret-token"));
        match ok {
            AttachmentFetch::Downloaded { bytes, mime_type } => {
                assert_eq!(bytes, b"hello attachment");
                assert_eq!(mime_type.as_deref(), Some("text/plain"));
            }
            AttachmentFetch::BrowserOnly { .. } => panic!("expected downloaded payload"),
        }

        let cross_hit = Arc::new(AtomicBool::new(false));
        let cross_listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let cross_addr = cross_listener.local_addr().unwrap();
        let cross_url = format!("http://127.0.0.1:{}/secret", cross_addr.port());
        let hit_flag = Arc::clone(&cross_hit);
        tokio::spawn(async move {
            if let Ok((mut s, _)) = cross_listener.accept().await {
                hit_flag.store(true, Ordering::SeqCst);
                let _ = s.shutdown().await;
            }
        });
        let cross = client.download_attachment(&cross_url, 1024).await.unwrap();
        assert!(matches!(cross, AttachmentFetch::BrowserOnly { .. }));
        assert!(!cross_hit.load(Ordering::SeqCst));

        let (redir_origin, redir_handle) = serve_once(
            "302 Found",
            &format!("Location: {cross_url}\r\n"),
            Vec::new(),
        )
        .await;
        let redir_client = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &redir_origin,
            None,
            None,
            None,
            "super-secret-token",
            "conn-1",
            None,
        )
        .unwrap();
        let redir = redir_client
            .download_attachment(&format!("{redir_origin}/att/2"), 1024)
            .await
            .unwrap();
        let _ = redir_handle.await.unwrap();
        assert!(matches!(redir, AttachmentFetch::BrowserOnly { .. }));
        assert!(!cross_hit.load(Ordering::SeqCst));
    }

    #[tokio::test]
    async fn download_attachment_rejects_oversized_payload() {
        let (origin, handle) = serve_once(
            "200 OK",
            "Content-Type: application/octet-stream\r\n",
            vec![0u8; 64],
        )
        .await;
        let client = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &origin,
            None,
            None,
            None,
            "secret-pat",
            "conn-1",
            None,
        )
        .unwrap();
        let err = client
            .download_attachment(&format!("{origin}/att/big"), 16)
            .await
            .err()
            .expect("expected size cap error");
        let _ = handle.await.unwrap();
        assert!(err.to_string().contains("limit"));
    }

    #[tokio::test]
    async fn remote_links_and_update_issue_match_cloud_and_dc_contracts() {
        let (links_origin, links_handle) = serve_once(
            "200 OK",
            "Content-Type: application/json\r\n",
            serde_json::to_vec(&json!([{
                "id": 42,
                "relationship": "mentioned in",
                "object": {
                    "url": "https://docs.example.com/rfc",
                    "title": "RFC 12",
                    "summary": "Design doc",
                    "icon": { "url16x16": "https://docs.example.com/icon.png" }
                }
            }]))
            .unwrap(),
        )
        .await;
        let dc = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &links_origin,
            None,
            None,
            None,
            "dc-pat",
            "conn-dc",
            None,
        )
        .unwrap();
        let links = dc.remote_links("APP-1").await.unwrap();
        let _ = links_handle.await.unwrap();
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].id, "42");
        assert_eq!(links[0].title, "RFC 12");

        let (upd_origin, upd_handle) = serve_once("204 No Content", "", Vec::new()).await;
        let cloud = JiraClient::new(
            JiraKind::Cloud,
            JiraAuthMethod::ApiToken,
            &upd_origin,
            None,
            None,
            Some("dev@example.com"),
            "cloud-tok",
            "conn-cloud",
            None,
        )
        .unwrap();
        cloud
            .update_issue(
                "APP-1",
                &JiraIssueUpdateInput {
                    summary: Some("Updated".to_owned()),
                    description_text: Some("Body".to_owned()),
                    priority_name: Some("Medium".to_owned()),
                    labels: Some(vec!["one".to_owned()]),
                    client_op_id: None,
                },
            )
            .await
            .unwrap();
        let req = upd_handle.await.unwrap();
        assert!(req.starts_with("PUT /rest/api/3/issue/APP-1 "));
        assert!(req.contains("\"type\":\"doc\""));
        assert!(req.contains("\"summary\":\"Updated\""));
        assert!(req.contains("\"name\":\"Medium\""));
    }

    #[tokio::test]
    async fn issue_permissions_and_dc_assign_match_rest_contracts() {
        let (perm_origin, perm_handle) = serve_once(
            "200 OK",
            "Content-Type: application/json\r\n",
            serde_json::to_vec(&json!({
                "permissions": {
                    "EDIT_ISSUE": { "havePermission": false },
                    "ADD_COMMENTS": { "havePermission": true },
                    "ASSIGN_ISSUES": { "havePermission": false },
                    "TRANSITION_ISSUES": { "havePermission": true }
                }
            }))
            .unwrap(),
        )
        .await;
        let dc = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &perm_origin,
            None,
            None,
            None,
            "dc-pat",
            "conn-dc",
            None,
        )
        .unwrap();
        let caps = dc.issue_permissions("10001").await.unwrap();
        let perm_req = perm_handle.await.unwrap();
        assert!(perm_req.starts_with("GET /rest/api/2/mypermissions?issueId=10001"));
        assert!(!caps.can_edit_issue);
        assert!(caps.can_comment);
        assert!(!caps.can_assign);
        assert!(caps.can_transition);

        let (assign_origin, assign_handle) = serve_once("204 No Content", "", Vec::new()).await;
        let dc_assign = JiraClient::new(
            JiraKind::DataCenter,
            JiraAuthMethod::Pat,
            &assign_origin,
            None,
            None,
            None,
            "dc-pat",
            "conn-dc",
            None,
        )
        .unwrap();
        dc_assign.assign_issue("APP-1", Some("jdoe")).await.unwrap();
        let assign_req = assign_handle.await.unwrap();
        assert!(assign_req.starts_with("PUT /rest/api/2/issue/APP-1/assignee "));
        assert!(assign_req.contains("\"name\":\"jdoe\""));
        assert!(!assign_req.contains("accountId"));
    }
}
