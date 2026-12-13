use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use yforge_core::{
    JiraAssignableUser, JiraAuthMethod, JiraBoard, JiraBoardColumn, JiraComment, JiraIssue,
    JiraIssueDetail, JiraKind, JiraProject, JiraSprint, JiraStatusCategory, JiraTransition,
};

use crate::error::{PlatformError, Result};
use crate::http::{encode, Http};
use crate::paging::{collect, Chunk, Listing};

const ACCEPT: &str = "application/json";
const ISSUE_FIELDS: &str = "summary,status,issuetype,project,assignee,updated";
const DETAIL_FIELDS: &str =
    "summary,description,status,issuetype,priority,project,assignee,sprint,labels,parent,updated,comment";
const ISSUE_PAGE: usize = 100;
const KEYS_PER_LOOKUP: usize = 50;
const PROJECT_PAGE: usize = 100;
const MAX_PROJECT_PAGES: usize = 50;
const MAX_BOARD_PAGES: usize = 20;
const MY_ISSUES_JQL: &str =
    "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC";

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
struct ParentRef {
    key: String,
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
    sprint: Option<SprintRef>,
    #[serde(default)]
    labels: Vec<String>,
    parent: Option<ParentRef>,
    updated: Option<String>,
    comment: Option<CommentContainer>,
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
        let (rest_base, agile_base, basic_user) = match (kind, auth_method) {
            (JiraKind::Cloud, JiraAuthMethod::OauthCloud) => {
                let cid = cloud_id.filter(|v| !v.is_empty()).ok_or_else(|| {
                    PlatformError::invalid("Jira Cloud OAuth connection is missing its cloud_id")
                })?;
                let root = api_base
                    .unwrap_or(crate::atlassian_oauth::ATLASSIAN_API_BASE)
                    .trim_end_matches('/');
                (
                    format!("{root}/ex/jira/{cid}/rest/api/3"),
                    format!("{root}/ex/jira/{cid}/rest/agile/1.0"),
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
                    Some(email),
                )
            }
            (JiraKind::DataCenter, _) => (
                format!("{site}/rest/api/2"),
                format!("{site}/rest/agile/1.0"),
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
            sprint_id: fields.sprint.map(|s| s.id).or(sprint_id_override),
            board_id,
            labels: fields.labels,
            parent_key: fields.parent.map(|p| p.key),
            updated_at: fields.updated.unwrap_or_default(),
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
        Ok(self.issue_detail_from(issue, None, None))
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
}
