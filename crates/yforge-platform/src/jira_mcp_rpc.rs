use reqwest::{Client, Response, StatusCode};
use serde_json::{json, Value};

use crate::error::{PlatformError, Result};
use crate::jira_mcp::JiraMcpIssue;
use crate::jira_service::valid_atlassian_cloud_origin;
use crate::oauth;

const PRODUCTION_MCP_RESOURCE: &str = "https://mcp.atlassian.com/v2/mcp";
const PRODUCTION_MCP_HOST: &str = "mcp.atlassian.com";
#[cfg(test)]
const MCP_PATH: &str = "/v2/mcp";
const PROTOCOL_VERSION: &str = "2025-06-18";
const HEADER_PROTOCOL_VERSION: &str = "MCP-Protocol-Version";
const HEADER_SESSION_ID: &str = "Mcp-Session-Id";
const TOOL_RESOURCES: &str = "getAccessibleAtlassianResources";
const TOOL_ISSUE: &str = "getJiraIssue";
const ACCEPT_HEADER: &str = "application/json, text/event-stream";
const MAX_RESPONSE_BYTES: usize = 2 * 1024 * 1024;

pub(crate) async fn cloud_id(resource: &str, token: &str, site: &str) -> Result<String> {
    let target_origin = valid_atlassian_cloud_origin(site)?;
    let mut session = Session::connect(resource, token).await?;
    let payload = session.call_tool(TOOL_RESOURCES, json!({})).await?;
    extract_cloud_id(&payload, &target_origin).ok_or_else(|| PlatformError::NotFound {
        detail: format!("no Atlassian cloud resource matches {target_origin}"),
    })
}

pub(crate) async fn issue(
    resource: &str,
    token: &str,
    cloud_id: &str,
    key: &str,
) -> Result<JiraMcpIssue> {
    let cloud_id = cloud_id.trim();
    if cloud_id.is_empty() {
        return Err(PlatformError::invalid("Atlassian cloud ID is required"));
    }
    let key = key.trim();
    if key.is_empty() {
        return Err(PlatformError::invalid("Jira issue key is required"));
    }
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
    extract_issue(&payload, key).ok_or_else(|| PlatformError::Api {
        host: session.host.clone(),
        status: 200,
        detail: "Atlassian MCP returned an incomplete issue payload".to_owned(),
    })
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
            return Err(PlatformError::Api {
                host: self.host.clone(),
                status: 200,
                detail: "Atlassian MCP tool call failed".to_owned(),
            });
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

fn extract_cloud_id(payload: &Value, target_origin: &str) -> Option<String> {
    let entries = payload
        .as_array()
        .or_else(|| payload.get("resources").and_then(Value::as_array))
        .or_else(|| payload.get("data").and_then(Value::as_array))?;
    for entry in entries {
        let Some(url) = entry.get("url").and_then(Value::as_str) else {
            continue;
        };
        if valid_atlassian_cloud_origin(url).ok().as_deref() != Some(target_origin) {
            continue;
        }
        let Some(id) = entry
            .get("id")
            .or_else(|| entry.get("cloudId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
        else {
            continue;
        };
        return Some(id.to_owned());
    }
    None
}

fn extract_issue(payload: &Value, fallback_key: &str) -> Option<JiraMcpIssue> {
    let obj = payload
        .get("issue")
        .or_else(|| payload.get("data"))
        .filter(|value| value.is_object())
        .unwrap_or(payload);
    let key = obj
        .get("key")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .unwrap_or(fallback_key)
        .to_owned();
    let summary = obj
        .pointer("/fields/summary")
        .or_else(|| obj.get("summary"))
        .and_then(Value::as_str)?
        .to_owned();
    let status = obj
        .pointer("/fields/status/name")
        .or_else(|| obj.pointer("/status/name"))
        .or_else(|| obj.get("status"))
        .and_then(Value::as_str)?
        .to_owned();
    Some(JiraMcpIssue {
        key,
        summary,
        status,
    })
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
    fn extract_cloud_id_supports_id_and_cloud_id_with_exact_origin() {
        let resources = json!([
            { "id": "cloud-evil", "url": "https://acme.atlassian.net.evil.example" },
            { "cloudId": "cloud-acme", "url": "https://ACME.atlassian.net/" }
        ]);
        assert_eq!(
            extract_cloud_id(&resources, "https://acme.atlassian.net"),
            Some("cloud-acme".to_owned())
        );
    }

    #[test]
    fn extract_tool_payload_prefers_structured_content_then_text_json() {
        let structured = json!({
            "structuredContent": { "key": "YFG-1", "summary": "Structured", "status": "Open" },
            "content": [{ "type": "text", "text": "ignored" }]
        });
        let issue = extract_issue(&extract_tool_payload(&structured).unwrap(), "YFG-0").unwrap();
        assert_eq!(issue.key, "YFG-1");
        assert_eq!(issue.summary, "Structured");
        assert_eq!(issue.status, "Open");
    }
}
