use reqwest::{Client, Response, StatusCode};
use serde_json::{json, Value};

use crate::error::{PlatformError, Result};
use crate::jira::adf_to_plain_text;
use crate::jira_mcp::{
    JiraMcpAttachment, JiraMcpCapabilities, JiraMcpComment, JiraMcpIssue, JiraMcpIssueDetail,
    JiraMcpIssueEditInput, JiraMcpIssueSummary, JiraMcpProject, JiraMcpRemoteLink,
    JiraMcpSearchResult, JiraMcpSiteResource, JiraMcpTransition, JiraMcpUser,
};
use crate::jira_service::valid_atlassian_cloud_origin;
use crate::oauth;

const PRODUCTION_MCP_RESOURCE: &str = "https://mcp.atlassian.com/v2/mcp";
const PRODUCTION_MCP_HOST: &str = "mcp.atlassian.com";
#[cfg(test)]
const MCP_PATH: &str = "/v2/mcp";
const PROTOCOL_VERSION: &str = "2025-06-18";
const HEADER_PROTOCOL_VERSION: &str = "MCP-Protocol-Version";
const HEADER_SESSION_ID: &str = "Mcp-Session-Id";
const ACCEPT_HEADER: &str = "application/json, text/event-stream";
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;
const MAX_TOOL_LIST_PAGES: usize = 5;

const TOOL_USER_INFO: &str = "atlassianUserInfo";
const TOOL_CURRENT_USER: &str = "getJiraCurrentUser";
const TOOL_RESOURCES: &str = "getAccessibleAtlassianResources";
const TOOL_ISSUE: &str = "getJiraIssue";
const TOOL_SEARCH: &str = "searchJiraIssuesUsingJql";
const TOOL_LIST_PROJECTS: &str = "listJiraProjects";
const TOOL_LIST_TRANSITIONS: &str = "listJiraTransitions";
const TOOL_LIST_COMMENTS: &str = "listJiraIssueComments";
const TOOL_LIST_ASSIGNABLE: &str = "listJiraAssignableUsers";
const TOOL_LIST_REMOTE_LINKS: &str = "listJiraRemoteIssueLinks";
const TOOL_COMMENT: &str = "addOrEditJiraIssueComment";
const TOOL_TRANSITION: &str = "transitionJiraIssue";
const TOOL_EDIT_ISSUE: &str = "editJiraIssue";

const SCOPE_READ_JIRA: &str = "read:jira:agent-interface";
const SCOPE_WRITE_JIRA: &str = "write:jira:agent-interface";
const SCOPE_SEARCH_JIRA: &str = "search:jira:agent-interface";

pub(crate) struct JiraMcpDiscovery {
    pub(crate) user: JiraMcpUser,
    pub(crate) sites: Vec<JiraMcpSiteResource>,
    pub(crate) capabilities: JiraMcpCapabilities,
}

pub(crate) async fn discover_connection(
    resource: &str,
    token: &str,
    site: Option<&str>,
    granted_scopes: &str,
) -> Result<JiraMcpDiscovery> {
    let target_origin = match site {
        Some(raw) => Some(valid_atlassian_cloud_origin(raw)?),
        None => None,
    };
    let mut session = Session::connect(resource, token).await?;
    let tool_names = session.list_tools().await.unwrap_or_default();
    let capabilities = derive_capabilities(&tool_names, granted_scopes);

    let user = match session.call_tool(TOOL_USER_INFO, json!({})).await {
        Ok(payload) => extract_user(&payload),
        Err(_) => None,
    };
    let user = match user {
        Some(user) => user,
        None => {
            let fallback = session.call_tool(TOOL_CURRENT_USER, json!({})).await?;
            extract_user(&fallback).ok_or_else(|| PlatformError::Api {
                host: session.host.clone(),
                status: 200,
                detail: "Atlassian MCP returned an unreadable user profile".to_owned(),
            })?
        }
    };

    let resources_payload = session.call_tool(TOOL_RESOURCES, json!({})).await?;
    let mut sites = extract_sites(&resources_payload);
    if let Some(ref target) = target_origin {
        sites.retain(|entry| {
            valid_atlassian_cloud_origin(&entry.url).ok().as_deref() == Some(target)
        });
        if sites.is_empty() {
            return Err(PlatformError::NotFound {
                detail: format!("no Atlassian cloud resource matches {target}"),
            });
        }
    } else if sites.is_empty() {
        return Err(PlatformError::NotFound {
            detail: "no accessible Atlassian cloud sites were returned".to_owned(),
        });
    }

    Ok(JiraMcpDiscovery {
        user,
        sites,
        capabilities,
    })
}

pub(crate) async fn issue(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
) -> Result<JiraMcpIssue> {
    let detail = issue_detail(resource, token, cloud_id, key, "").await?;
    Ok(JiraMcpIssue {
        key: detail.key,
        summary: detail.summary,
        status: detail.status,
    })
}

pub(crate) async fn issue_detail(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
    site_url: &str,
) -> Result<JiraMcpIssueDetail> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session
        .call_tool(
            TOOL_ISSUE,
            json!({
                "cloudId": cloud_id,
                "issueIdOrKey": key,
            }),
        )
        .await?;
    extract_issue_detail(&payload, key, site_url).ok_or_else(|| PlatformError::Api {
        host: session.host.clone(),
        status: 200,
        detail: "Atlassian MCP returned an incomplete issue payload".to_owned(),
    })
}

pub(crate) async fn search_issues(
    resource: &str,
    token: &str,
    cloud_id: &str,
    jql: &str,
    max_results: Option<u32>,
    next_page_token: Option<&str>,
    site_url: &str,
) -> Result<JiraMcpSearchResult> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let jql = require_non_empty(jql, "JQL query is required")?;
    let mut args = json!({
        "cloudId": cloud_id,
        "jql": jql,
    });
    if let Some(limit) = max_results {
        args["maxResults"] = json!(limit);
    }
    if let Some(page_token) = next_page_token.map(str::trim).filter(|s| !s.is_empty()) {
        args["nextPageToken"] = json!(page_token);
    }
    let mut session = Session::connect(resource, token).await?;
    let payload = session.call_tool(TOOL_SEARCH, args).await?;
    Ok(extract_search_result(&payload, site_url))
}

pub(crate) async fn list_projects(
    resource: &str,
    token: &str,
    cloud_id: &str,
) -> Result<Vec<JiraMcpProject>> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session
        .call_tool(TOOL_LIST_PROJECTS, json!({ "cloudId": cloud_id }))
        .await?;
    Ok(extract_projects(&payload))
}

pub(crate) async fn list_transitions(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
) -> Result<Vec<JiraMcpTransition>> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session
        .call_tool(
            TOOL_LIST_TRANSITIONS,
            json!({ "cloudId": cloud_id, "issueIdOrKey": key }),
        )
        .await?;
    Ok(extract_transitions(&payload))
}

pub(crate) async fn list_comments(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
) -> Result<Vec<JiraMcpComment>> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session
        .call_tool(
            TOOL_LIST_COMMENTS,
            json!({ "cloudId": cloud_id, "issueIdOrKey": key }),
        )
        .await?;
    Ok(extract_comments(&payload))
}

pub(crate) async fn list_assignable_users(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: Option<&str>,
) -> Result<Vec<JiraMcpUser>> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let mut args = json!({ "cloudId": cloud_id });
    if let Some(issue_key) = key.map(str::trim).filter(|s| !s.is_empty()) {
        args["issueIdOrKey"] = json!(issue_key);
    }
    let mut session = Session::connect(resource, token).await?;
    let payload = session.call_tool(TOOL_LIST_ASSIGNABLE, args).await?;
    Ok(extract_users(&payload))
}

pub(crate) async fn list_remote_links(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
) -> Result<Vec<JiraMcpRemoteLink>> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session
        .call_tool(
            TOOL_LIST_REMOTE_LINKS,
            json!({ "cloudId": cloud_id, "issueIdOrKey": key }),
        )
        .await?;
    Ok(extract_remote_links(&payload))
}

pub(crate) async fn add_or_edit_comment(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
    body: &str,
    comment_id: Option<&str>,
) -> Result<JiraMcpComment> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let body = require_non_empty(body, "comment body is required")?;
    let mut args = json!({
        "cloudId": cloud_id,
        "issueIdOrKey": key,
        "body": body,
    });
    if let Some(cid) = comment_id.map(str::trim).filter(|s| !s.is_empty()) {
        args["commentId"] = json!(cid);
    }
    let mut session = Session::connect(resource, token).await?;
    let payload = session.call_tool(TOOL_COMMENT, args).await?;
    extract_comment(&payload).ok_or_else(|| PlatformError::Api {
        host: session.host.clone(),
        status: 200,
        detail: "Atlassian MCP returned an incomplete comment payload".to_owned(),
    })
}

pub(crate) async fn transition_issue(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
    transition_id: &str,
) -> Result<()> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let transition_id = require_non_empty(transition_id, "transition ID is required")?;
    let mut session = Session::connect(resource, token).await?;
    let _ = session
        .call_tool(
            TOOL_TRANSITION,
            json!({
                "cloudId": cloud_id,
                "issueIdOrKey": key,
                "transitionId": transition_id,
            }),
        )
        .await?;
    Ok(())
}

pub(crate) async fn edit_issue(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
    input: &JiraMcpIssueEditInput,
) -> Result<()> {
    let cloud_id = require_non_empty(cloud_id, "Atlassian cloud ID is required")?;
    let key = require_non_empty(key, "Jira issue key is required")?;
    let mut fields = serde_json::Map::new();
    if let Some(summary) = input
        .summary
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.insert("summary".to_owned(), json!(summary));
    }
    if let Some(description) = input.description_text.as_deref() {
        fields.insert("description".to_owned(), json!(description));
    }
    if let Some(priority) = input
        .priority_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        fields.insert("priority".to_owned(), json!({ "name": priority }));
    }
    if let Some(labels) = &input.labels {
        fields.insert("labels".to_owned(), json!(labels));
    }
    if let Some(assignee) = input.assignee_account_id.as_deref().map(str::trim) {
        if assignee.is_empty() {
            fields.insert("assignee".to_owned(), Value::Null);
        } else {
            fields.insert("assignee".to_owned(), json!({ "accountId": assignee }));
        }
    }
    if fields.is_empty() {
        return Err(PlatformError::invalid(
            "at least one issue field is required",
        ));
    }
    let mut session = Session::connect(resource, token).await?;
    let _ = session
        .call_tool(
            TOOL_EDIT_ISSUE,
            json!({
                "cloudId": cloud_id,
                "issueIdOrKey": key,
                "fields": Value::Object(fields),
            }),
        )
        .await?;
    Ok(())
}

fn require_non_empty<'a>(value: &'a str, message: &str) -> Result<&'a str> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(PlatformError::invalid(message));
    }
    Ok(trimmed)
}

fn has_scope(scopes: &str, wanted: &str) -> bool {
    scopes.split_whitespace().any(|entry| entry == wanted)
}

fn derive_capabilities(tool_names: &[String], granted_scopes: &str) -> JiraMcpCapabilities {
    let has_tool = |wanted: &str| tool_names.iter().any(|name| name == wanted);
    let can_read = has_scope(granted_scopes, SCOPE_READ_JIRA);
    let can_write = has_scope(granted_scopes, SCOPE_WRITE_JIRA);
    let can_search_scope = has_scope(granted_scopes, SCOPE_SEARCH_JIRA) || can_read;
    JiraMcpCapabilities {
        can_search: can_search_scope && has_tool(TOOL_SEARCH),
        can_comment: can_write && has_tool(TOOL_COMMENT),
        can_transition: can_write && has_tool(TOOL_TRANSITION),
        can_edit_issue: can_write && has_tool(TOOL_EDIT_ISSUE),
        can_assign: can_write && has_tool(TOOL_EDIT_ISSUE),
        can_download_attachments: false,
        available_tools: tool_names.to_vec(),
    }
}

struct Session {
    client: Client,
    resource: String,
    host: String,
    token: String,
    session_id: Option<String>,
    next_id: u64,
}

impl Session {
    async fn connect(resource: &str, token: &str) -> Result<Self> {
        let host = validate_resource(resource)?;
        if token.is_empty() || token.contains(['\r', '\n']) {
            return Err(PlatformError::invalid("Atlassian MCP token is invalid"));
        }
        let client = oauth::client(false, &host)?;
        let mut session = Self {
            client,
            resource: resource.to_owned(),
            host,
            token: token.to_owned(),
            session_id: None,
            next_id: 0,
        };
        let init_id = session.alloc_id();
        let init_body = json!({
            "jsonrpc": "2.0",
            "id": init_id,
            "method": "initialize",
            "params": {
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {
                    "name": "yforge",
                    "version": env!("CARGO_PKG_VERSION"),
                }
            }
        });
        let (init_result, session_id) = session.post_rpc(&init_body, init_id).await?;
        let negotiated = init_result
            .get("protocolVersion")
            .and_then(Value::as_str)
            .unwrap_or("");
        if negotiated != PROTOCOL_VERSION {
            return Err(PlatformError::Api {
                host: session.host.clone(),
                status: 200,
                detail: "Atlassian MCP returned an unsupported protocol version".to_owned(),
            });
        }
        session.session_id = session_id;
        let initialized_body = json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized",
        });
        session.post_notification(&initialized_body).await?;
        Ok(session)
    }

    async fn list_tools(&mut self) -> Result<Vec<String>> {
        let mut names = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_TOOL_LIST_PAGES {
            let id = self.alloc_id();
            let params = match cursor.as_deref() {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let body = json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": "tools/list",
                "params": params,
            });
            let (result, _) = self.post_rpc(&body, id).await?;
            if let Some(tools) = result.get("tools").and_then(Value::as_array) {
                for tool in tools {
                    if let Some(name) = tool
                        .get("name")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        if !names.iter().any(|existing: &String| existing == name) {
                            names.push(name.to_owned());
                        }
                    }
                }
            }
            cursor = result
                .get("nextCursor")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if cursor.is_none() {
                break;
            }
        }
        Ok(names)
    }

    async fn call_tool(&mut self, name: &str, arguments: Value) -> Result<Value> {
        let id = self.alloc_id();
        let body = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": "tools/call",
            "params": {
                "name": name,
                "arguments": arguments,
            }
        });
        let (result, _) = self.post_rpc(&body, id).await?;
        if result
            .get("isError")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(classify_tool_error(&self.host, &result));
        }
        extract_tool_payload(&result).ok_or_else(|| PlatformError::Api {
            host: self.host.clone(),
            status: 200,
            detail: "Atlassian MCP returned an unreadable tool payload".to_owned(),
        })
    }

    fn alloc_id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn request(&self, body: &Value) -> reqwest::RequestBuilder {
        let mut req = self
            .client
            .post(&self.resource)
            .bearer_auth(&self.token)
            .header("Accept", ACCEPT_HEADER)
            .header("Content-Type", "application/json")
            .header(HEADER_PROTOCOL_VERSION, PROTOCOL_VERSION);
        if let Some(session_id) = &self.session_id {
            req = req.header(HEADER_SESSION_ID, session_id);
        }
        req.body(body.to_string())
    }

    async fn post_rpc(&self, body: &Value, expected_id: u64) -> Result<(Value, Option<String>)> {
        let response = self
            .request(body)
            .send()
            .await
            .map_err(|error| transport_error(&self.host, &error))?;
        let status = response.status();
        let session_id = response
            .headers()
            .get(HEADER_SESSION_ID)
            .and_then(|value| value.to_str().ok())
            .map(str::trim)
            .filter(|value| !value.is_empty() && !value.contains(['\r', '\n']))
            .map(str::to_owned);
        let media_type = response
            .headers()
            .get("content-type")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .map(|value| value.trim().to_ascii_lowercase())
            .unwrap_or_default();
        check_status(&self.host, status)?;
        let message = match media_type.as_str() {
            "text/event-stream" => read_sse_reply(&self.host, response, expected_id).await?,
            "" | "application/json" => read_json_reply(&self.host, response, expected_id).await?,
            _ => {
                return Err(PlatformError::Api {
                    host: self.host.clone(),
                    status: 200,
                    detail: "Atlassian MCP returned an unexpected content type".to_owned(),
                });
            }
        };
        if let Some(err) = message.get("error") {
            let detail = match err.get("code").and_then(Value::as_i64) {
                Some(code) => format!("Atlassian MCP returned JSON-RPC error {code}"),
                None => "Atlassian MCP returned a JSON-RPC error".to_owned(),
            };
            return Err(PlatformError::Api {
                host: self.host.clone(),
                status: 200,
                detail,
            });
        }
        let result = message
            .get("result")
            .cloned()
            .ok_or_else(|| PlatformError::Api {
                host: self.host.clone(),
                status: 200,
                detail: "Atlassian MCP response was missing result".to_owned(),
            })?;
        Ok((result, session_id))
    }

    async fn post_notification(&self, body: &Value) -> Result<()> {
        let response = self
            .request(body)
            .send()
            .await
            .map_err(|error| transport_error(&self.host, &error))?;
        check_status(&self.host, response.status())
    }
}

fn classify_tool_error(host: &str, result: &Value) -> PlatformError {
    let text = result
        .get("content")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
        .to_ascii_lowercase();
    let auth_failure = text.contains("401")
        || text.contains("403")
        || text.contains("unauthorized")
        || text.contains("forbidden")
        || text.contains("permission")
        || text.contains("access denied");
    if auth_failure {
        PlatformError::AuthFailed {
            host: host.to_owned(),
            detail: "Atlassian MCP denied access to this Jira resource".to_owned(),
        }
    } else {
        PlatformError::Api {
            host: host.to_owned(),
            status: 200,
            detail: "Atlassian MCP tool call failed".to_owned(),
        }
    }
}

#[cfg(not(test))]
fn validate_resource(resource: &str) -> Result<String> {
    if resource != PRODUCTION_MCP_RESOURCE {
        return Err(PlatformError::invalid(
            "Atlassian MCP resource URL must be https://mcp.atlassian.com/v2/mcp",
        ));
    }
    Ok(PRODUCTION_MCP_HOST.to_owned())
}

#[cfg(test)]
fn validate_resource(resource: &str) -> Result<String> {
    if resource == PRODUCTION_MCP_RESOURCE {
        return Ok(PRODUCTION_MCP_HOST.to_owned());
    }
    let parsed = reqwest::Url::parse(resource)
        .map_err(|_| PlatformError::invalid("invalid Atlassian MCP resource URL"))?;
    let host = parsed.host_str().unwrap_or("");
    let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]" | "::1");
    let Some(port) = parsed.port() else {
        return Err(PlatformError::invalid("invalid Atlassian MCP resource URL"));
    };
    if parsed.scheme() != "http"
        || !is_loopback
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != MCP_PATH
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(PlatformError::invalid("invalid Atlassian MCP resource URL"));
    }
    Ok(format!("{host}:{port}"))
}

fn check_status(host: &str, status: StatusCode) -> Result<()> {
    if status.is_success() {
        return Ok(());
    }
    if status.is_redirection() {
        return Err(PlatformError::Api {
            host: host.to_owned(),
            status: status.as_u16(),
            detail: "redirect not allowed".to_owned(),
        });
    }
    match status {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(PlatformError::AuthFailed {
            host: host.to_owned(),
            detail: "Atlassian MCP rejected the access token".to_owned(),
        }),
        StatusCode::NOT_FOUND => Err(PlatformError::NotFound {
            detail: "Atlassian MCP endpoint was not found".to_owned(),
        }),
        _ => Err(PlatformError::Api {
            host: host.to_owned(),
            status: status.as_u16(),
            detail: "Atlassian MCP request failed".to_owned(),
        }),
    }
}

fn transport_error(host: &str, error: &reqwest::Error) -> PlatformError {
    let detail = if error.is_timeout() {
        "the request timed out"
    } else if error.is_connect() {
        "could not connect"
    } else if error.is_redirect() {
        "redirect not allowed"
    } else {
        "the request failed"
    };
    PlatformError::Network {
        host: host.to_owned(),
        detail: detail.to_owned(),
    }
}

async fn read_json_reply(host: &str, mut response: Response, expected_id: u64) -> Result<Value> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_error(host, &error))?
    {
        if bytes.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(response_too_large(host));
        }
        bytes.extend_from_slice(&chunk);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| unreadable_response(host))?;
    let value: Value = serde_json::from_str(text.trim()).map_err(|_| unreadable_response(host))?;
    match check_rpc_reply(&value, expected_id) {
        ReplyMatch::Matched => Ok(value),
        ReplyMatch::Invalid | ReplyMatch::Other => Err(unreadable_response(host)),
    }
}

async fn read_sse_reply(host: &str, mut response: Response, expected_id: u64) -> Result<Value> {
    let mut decoder = SseDecoder::new(expected_id);
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| transport_error(host, &error))?
    {
        if let Some(reply) = decoder.push(host, &chunk)? {
            return Ok(reply);
        }
    }
    decoder
        .finish(host)?
        .ok_or_else(|| unreadable_response(host))
}

enum ReplyMatch {
    Matched,
    Other,
    Invalid,
}

fn check_rpc_reply(value: &Value, expected_id: u64) -> ReplyMatch {
    if !value.is_object() {
        return ReplyMatch::Invalid;
    }
    let has_version = value.get("jsonrpc").and_then(Value::as_str) == Some("2.0");
    let id_value = value.get("id");
    match id_value {
        Some(id) if id.as_u64() == Some(expected_id) => {
            if has_version {
                ReplyMatch::Matched
            } else {
                ReplyMatch::Invalid
            }
        }
        Some(_) => ReplyMatch::Other,
        None => {
            if has_version {
                ReplyMatch::Other
            } else {
                ReplyMatch::Invalid
            }
        }
    }
}

struct SseDecoder {
    expected_id: u64,
    total_bytes: usize,
    raw: Vec<u8>,
}

impl SseDecoder {
    fn new(expected_id: u64) -> Self {
        Self {
            expected_id,
            total_bytes: 0,
            raw: Vec::new(),
        }
    }

    fn push(&mut self, host: &str, chunk: &[u8]) -> Result<Option<Value>> {
        self.total_bytes = self.total_bytes.saturating_add(chunk.len());
        if self.total_bytes > MAX_RESPONSE_BYTES {
            return Err(response_too_large(host));
        }
        self.raw.extend_from_slice(chunk);
        while let Some((block_end, sep_len)) = find_event_boundary(&self.raw) {
            let block_bytes = self.raw[..block_end].to_vec();
            self.raw.drain(..block_end + sep_len);
            if let Some(reply) = self.decode_block(host, &block_bytes)? {
                return Ok(Some(reply));
            }
        }
        Ok(None)
    }

    fn finish(mut self, host: &str) -> Result<Option<Value>> {
        if self.raw.is_empty() {
            return Ok(None);
        }
        let block_bytes = std::mem::take(&mut self.raw);
        self.decode_block(host, &block_bytes)
    }

    fn decode_block(&self, host: &str, block_bytes: &[u8]) -> Result<Option<Value>> {
        let block = std::str::from_utf8(block_bytes).map_err(|_| unreadable_response(host))?;
        let normalized = block.replace("\r\n", "\n").replace('\r', "\n");
        let mut data_lines = Vec::new();
        for line in normalized.lines() {
            if line.starts_with(':') {
                continue;
            }
            if let Some(rest) = line.strip_prefix("data:") {
                data_lines.push(rest.strip_prefix(' ').unwrap_or(rest));
            }
        }
        if data_lines.is_empty() {
            return Ok(None);
        }
        let data = data_lines.join("\n");
        let trimmed = data.trim();
        if trimmed.is_empty() || trimmed == "[DONE]" {
            return Ok(None);
        }
        let value: Value = serde_json::from_str(trimmed).map_err(|_| unreadable_response(host))?;
        match check_rpc_reply(&value, self.expected_id) {
            ReplyMatch::Matched => Ok(Some(value)),
            ReplyMatch::Other => Ok(None),
            ReplyMatch::Invalid => Err(unreadable_response(host)),
        }
    }
}

fn find_event_boundary(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i < buf.len() {
        if buf[i] == b'\n' && i + 1 < buf.len() && buf[i + 1] == b'\n' {
            return Some((i, 2));
        }
        if buf[i] == b'\r' && i + 1 < buf.len() && buf[i + 1] == b'\r' {
            return Some((i, 2));
        }
        if buf[i] == b'\r'
            && i + 3 < buf.len()
            && buf[i + 1] == b'\n'
            && buf[i + 2] == b'\r'
            && buf[i + 3] == b'\n'
        {
            return Some((i, 4));
        }
        i += 1;
    }
    None
}

fn response_too_large(host: &str) -> PlatformError {
    PlatformError::Api {
        host: host.to_owned(),
        status: 200,
        detail: "Atlassian MCP response exceeded size limit".to_owned(),
    }
}

fn unreadable_response(host: &str) -> PlatformError {
    PlatformError::Api {
        host: host.to_owned(),
        status: 200,
        detail: "Atlassian MCP returned an unreadable response".to_owned(),
    }
}

fn extract_tool_payload(result: &Value) -> Option<Value> {
    if let Some(structured) = result.get("structuredContent") {
        if !structured.is_null() {
            return Some(structured.clone());
        }
    }
    let content = result.get("content")?.as_array()?;
    for item in content {
        if item.get("type").and_then(Value::as_str) != Some("text") {
            continue;
        }
        let Some(text) = item.get("text").and_then(Value::as_str) else {
            continue;
        };
        if let Ok(value) = serde_json::from_str::<Value>(text) {
            return Some(value);
        }
    }
    None
}

fn non_empty_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

fn body_to_plain_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) if other.is_object() || other.is_array() => adf_to_plain_text(other),
        _ => String::new(),
    }
}

fn extract_avatar(value: &Value) -> Option<String> {
    non_empty_str(value.get("avatar_url"))
        .or_else(|| non_empty_str(value.get("avatarUrl")))
        .or_else(|| non_empty_str(value.pointer("/avatarUrls/48x48")))
        .or_else(|| non_empty_str(value.pointer("/avatarUrls/32x32")))
        .or_else(|| non_empty_str(value.pointer("/avatarUrls/24x24")))
}

fn extract_user(payload: &Value) -> Option<JiraMcpUser> {
    let obj = payload
        .get("user")
        .or_else(|| payload.get("data"))
        .filter(|v| v.is_object())
        .unwrap_or(payload);
    let account_id = non_empty_str(obj.get("account_id"))
        .or_else(|| non_empty_str(obj.get("accountId")))
        .or_else(|| non_empty_str(obj.get("sub")))
        .or_else(|| non_empty_str(obj.get("id")))?;
    let display_name = non_empty_str(obj.get("display_name"))
        .or_else(|| non_empty_str(obj.get("displayName")))
        .or_else(|| non_empty_str(obj.get("name")))
        .unwrap_or_else(|| account_id.clone());
    let email = non_empty_str(obj.get("email")).or_else(|| non_empty_str(obj.get("emailAddress")));
    let avatar_url = extract_avatar(obj).or_else(|| non_empty_str(obj.get("picture")));
    Some(JiraMcpUser {
        account_id,
        display_name,
        email,
        avatar_url,
    })
}

fn extract_users(payload: &Value) -> Vec<JiraMcpUser> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("users").and_then(Value::as_array))
        .or_else(|| payload.get("values").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));
    entries
        .map(|list| list.iter().filter_map(extract_user).collect())
        .unwrap_or_default()
}

fn extract_sites(payload: &Value) -> Vec<JiraMcpSiteResource> {
    let Some(entries) = payload
        .as_array()
        .or_else(|| payload.get("resources").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array))
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| {
            let raw_url = non_empty_str(entry.get("url"))?;
            let url = valid_atlassian_cloud_origin(&raw_url).ok()?;
            let cloud_id =
                non_empty_str(entry.get("id")).or_else(|| non_empty_str(entry.get("cloudId")))?;
            let name = non_empty_str(entry.get("name"))
                .unwrap_or_else(|| yforge_core::jira_site_host(&url));
            let avatar_url = extract_avatar(entry);
            let scopes = entry
                .get("scopes")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default();
            Some(JiraMcpSiteResource {
                cloud_id,
                url,
                name,
                avatar_url,
                scopes,
            })
        })
        .collect()
}

fn issue_web_url(site_url: &str, key: &str) -> String {
    let base = site_url.trim().trim_end_matches('/');
    if base.is_empty() {
        String::new()
    } else {
        format!("{base}/browse/{key}")
    }
}

fn extract_issue_summary(obj: &Value, site_url: &str) -> Option<JiraMcpIssueSummary> {
    let key = non_empty_str(obj.get("key"))?;
    let fields = obj.get("fields").filter(|v| v.is_object()).unwrap_or(obj);
    let summary = fields
        .get("summary")
        .and_then(Value::as_str)
        .map(str::to_owned)?;
    let status = non_empty_str(fields.pointer("/status/name"))
        .or_else(|| non_empty_str(fields.get("status")))
        .unwrap_or_default();
    let status_category = non_empty_str(fields.pointer("/status/statusCategory/key"))
        .unwrap_or_else(|| "indeterminate".to_owned());
    let issue_type = non_empty_str(fields.pointer("/issuetype/name"))
        .or_else(|| non_empty_str(fields.pointer("/issueType/name")))
        .unwrap_or_default();
    let project = non_empty_str(fields.pointer("/project/key"))
        .or_else(|| key.split('-').next().map(str::to_owned))
        .unwrap_or_default();
    let assignee = non_empty_str(fields.pointer("/assignee/displayName"))
        .or_else(|| non_empty_str(fields.pointer("/assignee/name")));
    let updated_at = non_empty_str(fields.get("updated")).unwrap_or_default();
    Some(JiraMcpIssueSummary {
        web_url: issue_web_url(site_url, &key),
        key,
        summary,
        status,
        status_category,
        issue_type,
        project,
        assignee,
        updated_at,
    })
}

fn extract_attachments(fields: &Value) -> Vec<JiraMcpAttachment> {
    let Some(entries) = fields
        .get("attachment")
        .or_else(|| fields.get("attachments"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|item| {
            let id = non_empty_str(item.get("id")).or_else(|| {
                item.get("id")
                    .and_then(Value::as_i64)
                    .map(|n| n.to_string())
            })?;
            let filename = non_empty_str(item.get("filename"))?;
            let mime_type = non_empty_str(item.get("mimeType"))
                .or_else(|| non_empty_str(item.get("mime_type")))
                .unwrap_or_else(|| "application/octet-stream".to_owned());
            let size_bytes = item
                .get("size")
                .or_else(|| item.get("size_bytes"))
                .and_then(Value::as_u64)
                .unwrap_or(0);
            let author_name = non_empty_str(item.pointer("/author/displayName"))
                .or_else(|| non_empty_str(item.get("author_name")));
            let created_at = non_empty_str(item.get("created"))
                .or_else(|| non_empty_str(item.get("created_at")))
                .unwrap_or_default();
            let content_url = non_empty_str(item.get("content"))
                .or_else(|| non_empty_str(item.get("content_url")));
            let thumbnail_url = non_empty_str(item.get("thumbnail"))
                .or_else(|| non_empty_str(item.get("thumbnail_url")));
            Some(JiraMcpAttachment {
                id,
                filename,
                mime_type,
                size_bytes,
                author_name,
                created_at,
                content_url,
                thumbnail_url,
                downloadable: false,
            })
        })
        .collect()
}

fn extract_comment(item: &Value) -> Option<JiraMcpComment> {
    let id = non_empty_str(item.get("id")).or_else(|| {
        item.get("id")
            .and_then(Value::as_i64)
            .map(|n| n.to_string())
    })?;
    let author_name = non_empty_str(item.pointer("/author/displayName"))
        .or_else(|| non_empty_str(item.pointer("/author/display_name")))
        .or_else(|| non_empty_str(item.get("author_name")))
        .unwrap_or_default();
    let author_account_id = non_empty_str(item.pointer("/author/accountId"))
        .or_else(|| non_empty_str(item.pointer("/author/account_id")));
    let author_avatar = item.get("author").and_then(extract_avatar);
    let body_value = item.get("body");
    let body_adf = body_value
        .filter(|v| v.is_object() || v.is_array())
        .cloned();
    let body_text = body_to_plain_text(body_value);
    let created_at = non_empty_str(item.get("created"))
        .or_else(|| non_empty_str(item.get("created_at")))
        .unwrap_or_default();
    let updated_at = non_empty_str(item.get("updated"))
        .or_else(|| non_empty_str(item.get("updated_at")))
        .unwrap_or_else(|| created_at.clone());
    Some(JiraMcpComment {
        id,
        author_name,
        author_account_id,
        author_avatar,
        body_adf,
        body_text,
        created_at,
        updated_at,
    })
}

fn extract_comments(payload: &Value) -> Vec<JiraMcpComment> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("comments").and_then(Value::as_array))
        .or_else(|| {
            payload
                .pointer("/comment/comments")
                .and_then(Value::as_array)
        })
        .or_else(|| payload.get("values").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));
    entries
        .map(|list| list.iter().filter_map(extract_comment).collect())
        .unwrap_or_default()
}

fn extract_issue_detail(
    payload: &Value,
    fallback_key: &str,
    site_url: &str,
) -> Option<JiraMcpIssueDetail> {
    let obj = payload
        .get("issue")
        .or_else(|| payload.get("data"))
        .filter(|value| value.is_object())
        .unwrap_or(payload);
    let fields = obj.get("fields").filter(|v| v.is_object()).unwrap_or(obj);
    let key = non_empty_str(obj.get("key")).unwrap_or_else(|| fallback_key.to_owned());
    let summary = fields.get("summary").and_then(Value::as_str)?.to_owned();
    let status = non_empty_str(fields.pointer("/status/name"))
        .or_else(|| non_empty_str(fields.get("status")))?;
    let status_category = non_empty_str(fields.pointer("/status/statusCategory/key"))
        .unwrap_or_else(|| "indeterminate".to_owned());
    let issue_type = non_empty_str(fields.pointer("/issuetype/name"))
        .or_else(|| non_empty_str(fields.pointer("/issueType/name")))
        .unwrap_or_default();
    let project_key = non_empty_str(fields.pointer("/project/key"))
        .or_else(|| key.split('-').next().map(str::to_owned))
        .unwrap_or_default();
    let priority = non_empty_str(fields.pointer("/priority/name"))
        .or_else(|| non_empty_str(fields.get("priority")));
    let description_value = fields.get("description");
    let description_adf = description_value
        .filter(|v| v.is_object() || v.is_array())
        .cloned();
    let description_text = body_to_plain_text(description_value);
    let assignee_name = non_empty_str(fields.pointer("/assignee/displayName"))
        .or_else(|| non_empty_str(fields.pointer("/assignee/name")));
    let assignee_account_id = non_empty_str(fields.pointer("/assignee/accountId"))
        .or_else(|| non_empty_str(fields.pointer("/assignee/account_id")));
    let assignee_avatar = fields.get("assignee").and_then(extract_avatar);
    let reporter_name = non_empty_str(fields.pointer("/reporter/displayName"))
        .or_else(|| non_empty_str(fields.pointer("/reporter/name")));
    let reporter_avatar = fields.get("reporter").and_then(extract_avatar);
    let created_at = non_empty_str(fields.get("created"));
    let updated_at = non_empty_str(fields.get("updated"));
    let labels = fields
        .get("labels")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let parent_key = non_empty_str(fields.pointer("/parent/key"));
    let parent_summary = non_empty_str(fields.pointer("/parent/fields/summary"))
        .or_else(|| non_empty_str(fields.pointer("/parent/summary")));
    let attachments = extract_attachments(fields);
    let comments = extract_comments(fields);
    Some(JiraMcpIssueDetail {
        web_url: issue_web_url(site_url, &key),
        key,
        summary,
        description_adf,
        description_text,
        status,
        status_category,
        issue_type,
        project_key,
        priority,
        assignee_name,
        assignee_account_id,
        assignee_avatar,
        reporter_name,
        reporter_avatar,
        created_at,
        updated_at,
        labels,
        parent_key,
        parent_summary,
        attachments,
        comments,
    })
}

fn extract_search_result(payload: &Value, site_url: &str) -> JiraMcpSearchResult {
    let issues = payload
        .get("issues")
        .or_else(|| payload.get("data"))
        .or_else(|| payload.as_array().map(|_| payload))
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|item| extract_issue_summary(item, site_url))
                .collect()
        })
        .unwrap_or_default();
    let next_page_token = non_empty_str(payload.get("nextPageToken"))
        .or_else(|| non_empty_str(payload.get("next_page_token")));
    let total = payload
        .get("total")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok());
    let is_last = payload
        .get("isLast")
        .or_else(|| payload.get("is_last"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| next_page_token.is_none());
    JiraMcpSearchResult {
        issues,
        next_page_token,
        total,
        is_last,
    }
}

fn extract_projects(payload: &Value) -> Vec<JiraMcpProject> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("projects").and_then(Value::as_array))
        .or_else(|| payload.get("values").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));
    entries
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let key = non_empty_str(item.get("key"))?;
                    let name = non_empty_str(item.get("name")).unwrap_or_else(|| key.clone());
                    let id = non_empty_str(item.get("id")).or_else(|| {
                        item.get("id")
                            .and_then(Value::as_i64)
                            .map(|n| n.to_string())
                    });
                    let avatar_url = extract_avatar(item);
                    Some(JiraMcpProject {
                        id,
                        key,
                        name,
                        avatar_url,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn extract_transitions(payload: &Value) -> Vec<JiraMcpTransition> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("transitions").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));
    entries
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let id = non_empty_str(item.get("id")).or_else(|| {
                        item.get("id")
                            .and_then(Value::as_i64)
                            .map(|n| n.to_string())
                    })?;
                    let name = non_empty_str(item.get("name"))?;
                    let to_status =
                        non_empty_str(item.pointer("/to/name")).unwrap_or_else(|| name.clone());
                    let to_category = non_empty_str(item.pointer("/to/statusCategory/key"))
                        .unwrap_or_else(|| "indeterminate".to_owned());
                    Some(JiraMcpTransition {
                        id,
                        name,
                        to_status,
                        to_category,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn extract_remote_links(payload: &Value) -> Vec<JiraMcpRemoteLink> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("remoteIssueLinks").and_then(Value::as_array))
        .or_else(|| payload.get("links").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array));
    entries
        .map(|list| {
            list.iter()
                .filter_map(|item| {
                    let id = non_empty_str(item.get("id")).or_else(|| {
                        item.get("id")
                            .and_then(Value::as_i64)
                            .map(|n| n.to_string())
                    })?;
                    let obj = item.get("object").filter(|v| v.is_object()).unwrap_or(item);
                    let url = non_empty_str(obj.get("url"))?;
                    let title = non_empty_str(obj.get("title")).unwrap_or_else(|| url.clone());
                    let relationship = non_empty_str(item.get("relationship"));
                    let icon_url = non_empty_str(obj.pointer("/icon/url16x16"))
                        .or_else(|| non_empty_str(obj.get("icon_url")));
                    let summary = non_empty_str(obj.get("summary"));
                    Some(JiraMcpRemoteLink {
                        id,
                        title,
                        url,
                        relationship,
                        icon_url,
                        summary,
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_resource_allows_exact_prod_and_test_loopback_path_only() {
        assert_eq!(
            validate_resource(PRODUCTION_MCP_RESOURCE).unwrap(),
            PRODUCTION_MCP_HOST
        );
        assert_eq!(
            validate_resource("http://127.0.0.1:43210/v2/mcp").unwrap(),
            "127.0.0.1:43210"
        );
        assert!(validate_resource("https://mcp.atlassian.com/v1/mcp").is_err());
        assert!(validate_resource("http://127.0.0.1:43210/other").is_err());
        assert!(validate_resource("http://127.0.0.1:43210/v2/mcp?x=1").is_err());
    }

    #[test]
    fn sse_decoder_returns_on_matching_reply_and_rejects_bad_jsonrpc() {
        let mut decoder = SseDecoder::new(2);
        assert!(decoder
            .push("mcp.test", b": keepalive\r\n\r\n")
            .unwrap()
            .is_none());
        assert!(decoder
            .push(
                "mcp.test",
                b"data: {\"jsonrpc\":\"2.0\",\"method\":\"ping\"}\r\n\r\n"
            )
            .unwrap()
            .is_none());
        let reply = decoder
            .push(
                "mcp.test",
                b"event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"id\":2,\r\ndata: \"result\":{\"ok\":true}}\r\n\r\n",
            )
            .unwrap()
            .expect("matching reply must emit before stream close");
        assert_eq!(reply.pointer("/result/ok"), Some(&json!(true)));

        let mut bad_version = SseDecoder::new(2);
        assert!(bad_version
            .push("mcp.test", b"data: {\"id\":2,\"result\":{\"ok\":true}}\n\n")
            .is_err());
    }

    #[test]
    fn extract_sites_supports_id_and_cloud_id_with_exact_origin() {
        let resources = json!([
            { "id": "cloud-evil", "url": "https://acme.atlassian.net.evil.example" },
            { "cloudId": "cloud-acme", "url": "https://ACME.atlassian.net/" }
        ]);
        let matched = extract_sites(&resources)
            .into_iter()
            .find(|site| {
                valid_atlassian_cloud_origin(&site.url).ok().as_deref()
                    == Some("https://acme.atlassian.net")
            })
            .map(|site| site.cloud_id);
        assert_eq!(matched, Some("cloud-acme".to_owned()));
    }

    #[test]
    fn extract_tool_payload_prefers_structured_content_then_text_json() {
        let structured = json!({
            "structuredContent": { "key": "YFG-1", "summary": "Structured", "status": "Open" },
            "content": [{ "type": "text", "text": "ignored" }]
        });
        let detail =
            extract_issue_detail(&extract_tool_payload(&structured).unwrap(), "YFG-0", "").unwrap();
        assert_eq!(detail.key, "YFG-1");
        assert_eq!(detail.summary, "Structured");
        assert_eq!(detail.status, "Open");
    }
}
