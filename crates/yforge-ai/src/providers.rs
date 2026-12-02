use serde_json::{json, Value};
use yforge_core::{AuthMode, CancelToken, ModelInfo, ProviderKind};

use crate::error::{AiError, Result};
use crate::http::{send, with_query, Body, Request};
use crate::limits::Limits;
use crate::prompt::Prompt;

const ANTHROPIC_VERSION: &str = "2023-06-01";
const ANTHROPIC_OAUTH_BETA: &str = "claude-code-20250219,oauth-2025-04-20";
const CLAUDE_CODE_IDENTITY: &str = "You are Claude Code, Anthropic's official CLI for Claude.";
const CODEX_CLIENT_VERSION: &str = "0.157.1";
const ANTHROPIC_MODEL_LIMIT: &str = "1000";
const ANTHROPIC_MAX_TOKENS: u32 = 8192;

#[derive(Clone)]
pub enum Access {
    Anonymous,
    Key(String),
    Subscription {
        token: String,
        account_id: Option<String>,
    },
}

pub struct Connection {
    pub label: String,
    pub kind: ProviderKind,
    pub mode: AuthMode,
    pub base_url: String,
    pub access: Access,
}

impl Connection {
    fn url(&self, path: &str) -> String {
        format!("{}/{path}", self.base_url.trim_end_matches('/'))
    }

    fn invalid(&self, reason: &str) -> AiError {
        AiError::InvalidResponse {
            provider: self.label.clone(),
            reason: reason.to_owned(),
        }
    }

    fn headers(&self) -> Vec<(&'static str, String)> {
        let mut headers = Vec::new();
        match (&self.access, self.kind) {
            (Access::Anonymous, _) => {}
            (Access::Key(key), ProviderKind::Claude) => {
                headers.push(("x-api-key", key.clone()));
                headers.push(("anthropic-version", ANTHROPIC_VERSION.to_owned()));
            }
            (Access::Key(key), _) => headers.push(("authorization", format!("Bearer {key}"))),
            (Access::Subscription { token, .. }, ProviderKind::Claude) => {
                headers.push(("authorization", format!("Bearer {token}")));
                headers.push(("anthropic-version", ANTHROPIC_VERSION.to_owned()));
                headers.push(("anthropic-beta", ANTHROPIC_OAUTH_BETA.to_owned()));
                headers.push(("x-app", "cli".to_owned()));
            }
            (Access::Subscription { token, account_id }, _) => {
                headers.push(("authorization", format!("Bearer {token}")));
                if let Some(account) = account_id {
                    headers.push(("chatgpt-account-id", account.clone()));
                }
            }
        }
        headers
    }
}

pub async fn complete(
    connection: &Connection,
    model: &str,
    prompt: &Prompt,
    effort: Option<&str>,
    limits: &Limits,
    cancel: &CancelToken,
) -> Result<String> {
    let (path, mut body) = match connection.kind {
        ProviderKind::Chatgpt => ("responses", responses_body(model, prompt)),
        ProviderKind::Claude => (
            "messages",
            messages_body(model, prompt, connection.mode == AuthMode::Subscription),
        ),
        ProviderKind::Openrouter | ProviderKind::OpenaiCompatible => {
            ("chat/completions", chat_body(model, prompt))
        }
    };
    if let Some(effort) = effort {
        match connection.kind {
            ProviderKind::Chatgpt | ProviderKind::Openrouter => {
                body["reasoning"] = json!({ "effort": effort });
            }
            ProviderKind::Claude => {
                body["thinking"] = json!({ "type": "adaptive" });
                body["output_config"] = json!({ "effort": effort });
            }
            ProviderKind::OpenaiCompatible => body["reasoning_effort"] = json!(effort),
        }
    }
    let request = Request::post(
        &connection.label,
        connection.url(path),
        Body::Json(body.to_string()),
    )
    .headers(connection.headers());
    let text = send(request, limits.completion, Some(cancel))
        .await?
        .success()?;
    let reply = match connection.kind {
        ProviderKind::Chatgpt => read_responses(connection, &text)?,
        ProviderKind::Claude => read_messages(connection, &text)?,
        ProviderKind::Openrouter | ProviderKind::OpenaiCompatible => read_chat(connection, &text)?,
    };
    if reply.trim().is_empty() {
        return Err(connection.invalid("the reply has empty message content"));
    }
    Ok(reply)
}

fn chat_body(model: &str, prompt: &Prompt) -> Value {
    json!({
        "model": model,
        "stream": false,
        "messages": [
            {"role": "system", "content": prompt.system},
            {"role": "user", "content": prompt.user},
        ],
    })
}

fn responses_body(model: &str, prompt: &Prompt) -> Value {
    json!({
        "model": model,
        "instructions": prompt.system,
        "input": [{
            "role": "user",
            "content": [{"type": "input_text", "text": prompt.user}],
        }],
        "stream": true,
        "store": false,
    })
}

fn messages_body(model: &str, prompt: &Prompt, identify_as_claude_code: bool) -> Value {
    let mut system = Vec::new();
    if identify_as_claude_code {
        system.push(json!({"type": "text", "text": CLAUDE_CODE_IDENTITY}));
    }
    system.push(json!({"type": "text", "text": prompt.system}));
    json!({
        "model": model,
        "max_tokens": ANTHROPIC_MAX_TOKENS,
        "system": system,
        "messages": [{"role": "user", "content": prompt.user}],
    })
}

fn read_chat(connection: &Connection, text: &str) -> Result<String> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| connection.invalid("the reply is not JSON"))?;
    value
        .pointer("/choices/0/message/content")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| connection.invalid("the reply has no message content"))
}

fn read_messages(connection: &Connection, text: &str) -> Result<String> {
    let value: Value =
        serde_json::from_str(text).map_err(|_| connection.invalid("the reply is not JSON"))?;
    let blocks = value
        .get("content")
        .and_then(Value::as_array)
        .ok_or_else(|| connection.invalid("the reply has no content blocks"))?;
    Ok(blocks
        .iter()
        .filter(|block| block.get("type").and_then(Value::as_str) == Some("text"))
        .filter_map(|block| block.get("text").and_then(Value::as_str))
        .collect())
}

fn read_responses(connection: &Connection, stream: &str) -> Result<String> {
    let mut deltas = String::new();
    let mut completed = None;
    for line in stream.lines() {
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let Ok(event) = serde_json::from_str::<Value>(data.trim()) else {
            continue;
        };
        match event.get("type").and_then(Value::as_str) {
            Some("response.output_text.delta") => {
                if let Some(delta) = event.get("delta").and_then(Value::as_str) {
                    deltas.push_str(delta);
                }
            }
            Some("response.completed") => completed = event.get("response").cloned(),
            Some("response.failed" | "response.incomplete" | "error") => {
                let message = event
                    .pointer("/response/error/message")
                    .or_else(|| event.pointer("/response/incomplete_details/reason"))
                    .or_else(|| event.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or("the model stopped without a reply");
                return Err(AiError::Failed {
                    provider: connection.label.clone(),
                    output: crate::text::sanitize(message, &[]),
                });
            }
            _ => {}
        }
    }
    if !deltas.is_empty() {
        return Ok(deltas);
    }
    let response =
        completed.ok_or_else(|| connection.invalid("the reply stream never completed"))?;
    Ok(response
        .get("output")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .flat_map(|item| {
            item.get("content")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
        })
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("output_text"))
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect())
}

/// Probe authentication without sending any repository content.
pub async fn check_connection(
    connection: &Connection,
    limits: &Limits,
    cancel: Option<&CancelToken>,
) -> Result<()> {
    if connection.kind != ProviderKind::Openrouter {
        return read_models(connection, limits, cancel).await.map(drop);
    }
    // OpenRouter's model catalog is public. /key authenticates the candidate key.
    let request =
        Request::get(&connection.label, connection.url("key")).headers(connection.headers());
    let text = send(request, limits.status, cancel).await?.success()?;
    let reply: Value = serde_json::from_str(&text)
        .map_err(|_| connection.invalid("the key check did not return JSON"))?;
    if reply.get("data").is_some_and(Value::is_object) {
        Ok(())
    } else {
        Err(connection.invalid("the key check had no account data"))
    }
}

pub async fn models(connection: &Connection, limits: &Limits) -> Result<Vec<ModelInfo>> {
    read_models(connection, limits, None).await
}

async fn read_models(
    connection: &Connection,
    limits: &Limits,
    cancel: Option<&CancelToken>,
) -> Result<Vec<ModelInfo>> {
    let subscription_chatgpt =
        connection.kind == ProviderKind::Chatgpt && connection.mode == AuthMode::Subscription;
    let url = match (connection.kind, subscription_chatgpt) {
        (ProviderKind::Chatgpt, true) => with_query(
            &connection.url("models"),
            &[("client_version", CODEX_CLIENT_VERSION)],
        )?,
        (ProviderKind::Claude, _) => with_query(
            &connection.url("models"),
            &[("limit", ANTHROPIC_MODEL_LIMIT)],
        )?,
        _ => connection.url("models"),
    };
    let request = Request::get(&connection.label, url).headers(connection.headers());
    let text = send(request, limits.status, cancel).await?.success()?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| connection.invalid("the model list is not JSON"))?;
    let (key, id_field) = if subscription_chatgpt {
        ("models", "slug")
    } else {
        ("data", "id")
    };
    let entries = value
        .get(key)
        .and_then(Value::as_array)
        .ok_or_else(|| connection.invalid(&format!("the model list has no `{key}` array")))?;
    let mut models: Vec<ModelInfo> = entries
        .iter()
        .filter_map(|entry| model_info(connection.kind, id_field, entry))
        .collect();
    models.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(models)
}

fn model_info(kind: ProviderKind, id_field: &str, entry: &Value) -> Option<ModelInfo> {
    let id = entry.get(id_field)?.as_str()?.to_owned();
    let name_field = match kind {
        ProviderKind::Claude | ProviderKind::Chatgpt => "display_name",
        _ => "name",
    };
    let display_name = entry
        .get(name_field)
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(&id)
        .to_owned();
    let window_field = match kind {
        ProviderKind::Chatgpt | ProviderKind::OpenaiCompatible => "context_window",
        ProviderKind::Claude => "max_input_tokens",
        ProviderKind::Openrouter => "context_length",
    };
    let limit = entry.get("limit");
    let context_window = [
        entry.get("max_input_tokens"),
        limit.and_then(|limit| limit.get("input")),
        entry.get(window_field),
        limit.and_then(|limit| limit.get("context")),
        entry.get("max_context_window"),
    ]
    .into_iter()
    .flatten()
    .find_map(|tokens| {
        tokens
            .as_u64()
            .and_then(|tokens| u32::try_from(tokens).ok())
            .filter(|tokens| *tokens > 0)
    });
    let api_window = match (kind, id_field, id.as_str()) {
        (
            ProviderKind::Chatgpt,
            "id",
            "gpt-5.5" | "gpt-5.5-2026-04-23" | "gpt-5.4" | "gpt-5.4-2026-03-05",
        ) => Some(1_050_000),
        (
            ProviderKind::Chatgpt,
            "id",
            "gpt-5.4-mini"
            | "gpt-5.4-mini-2026-03-17"
            | "gpt-5.4-nano"
            | "gpt-5.2"
            | "gpt-5.2-2025-12-11",
        ) => Some(400_000),
        _ => None,
    };
    Some(ModelInfo {
        id,
        display_name,
        context_window: context_window.or(api_window),
        reasoning_efforts: reasoning_efforts(kind, entry, id_field).or_else(|| {
            api_window
                .filter(|_| {
                    entry.get("supported_reasoning_efforts").is_none()
                        && entry.pointer("/reasoning/supported_efforts").is_none()
                })
                .map(|_| {
                    ["none", "low", "medium", "high", "xhigh"]
                        .map(str::to_owned)
                        .to_vec()
                })
        }),
    })
}

fn reasoning_efforts(kind: ProviderKind, entry: &Value, id_field: &str) -> Option<Vec<String>> {
    let allowed: &[&str] = match kind {
        ProviderKind::Claude => &["low", "medium", "high", "xhigh", "max"],
        _ => &["none", "minimal", "low", "medium", "high", "xhigh"],
    };
    let mut values: Vec<&str> = [
        entry.get("supported_reasoning_efforts"),
        entry.pointer("/reasoning/supported_efforts"),
    ]
    .into_iter()
    .flatten()
    .filter_map(Value::as_array)
    .flatten()
    .filter_map(|item| item.as_str().or_else(|| item.get("effort")?.as_str()))
    .filter(|value| allowed.contains(value))
    .collect();

    if kind == ProviderKind::Claude {
        // Anthropic uses native effort only with models that support adaptive thinking.
        let adaptive = entry
            .pointer("/capabilities/thinking/types/adaptive/supported")
            .and_then(Value::as_bool);
        if adaptive == Some(false) {
            return None;
        }
        let effort = entry.pointer("/capabilities/effort");
        if effort
            .and_then(|entry| entry.get("supported"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            return None;
        }
        for value in allowed {
            if effort
                .and_then(|entry| entry.get(value))
                .and_then(|level| level.get("supported"))
                .and_then(Value::as_bool)
                == Some(true)
            {
                values.push(value);
            }
        }
        if values.is_empty()
            && effort.is_none()
            && entry.get("supported_reasoning_efforts").is_none()
        {
            let id = entry
                .get(id_field)
                .and_then(Value::as_str)
                .unwrap_or_default();
            // These explicitly documented models accept adaptive thinking with output effort.
            match id {
                "claude-opus-4-6" => values.extend(["low", "medium", "high", "max"]),
                "claude-sonnet-4-6" => values.extend(["low", "medium", "high"]),
                _ => {}
            }
        }
    }
    let ordered: Vec<String> = allowed
        .iter()
        .filter(|level| values.contains(level))
        .map(|level| (*level).to_owned())
        .collect();
    (!ordered.is_empty()).then_some(ordered)
}
