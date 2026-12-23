use crate::models::Settings;
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize)]
pub struct ModelInfo {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owned_by: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ParsedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Default)]
pub struct StreamResult {
    pub content: String,
    pub tool_calls: Vec<ParsedToolCall>,
    pub model: Option<String>,
}

#[derive(Debug)]
pub enum ProviderError {
    Cancelled,
    Failed(String),
}

#[derive(Default)]
struct PartialCall {
    id: String,
    name: String,
    arguments: String,
}

fn endpoint(settings: &Settings, path: &str) -> String {
    format!(
        "{}/{}",
        settings.provider_base_url.trim().trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

fn apply_auth(
    request: reqwest::RequestBuilder,
    settings: &Settings,
) -> reqwest::RequestBuilder {
    let key = settings.provider_api_key.trim();
    if key.is_empty() {
        request
    } else {
        request.bearer_auth(key)
    }
}

pub async fn list_models(
    client: &reqwest::Client,
    settings: &Settings,
) -> Result<Vec<ModelInfo>, String> {
    let url = endpoint(settings, "models");
    let request = apply_auth(client.get(url), settings).timeout(Duration::from_secs(30));
    let response = request
        .send()
        .await
        .map_err(|error| format!("Could not reach the model provider: {error}"))?;
    let status = response.status();
    let text = response.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(format_provider_error(status.as_u16(), &text));
    }
    let value: Value = serde_json::from_str(&text)
        .map_err(|_| "The model provider returned an invalid model list.".to_string())?;
    let items = value
        .get("data")
        .and_then(|data| data.as_array())
        .cloned()
        .unwrap_or_default();
    let mut models = Vec::new();
    for item in items {
        let Some(id) = item.get("id").and_then(|id| id.as_str()) else {
            continue;
        };
        let owner = item
            .get("provider_name")
            .and_then(|value| value.as_str())
            .or_else(|| item.get("owned_by").and_then(|value| value.as_str()))
            .map(|value| value.to_string());
        models.push(ModelInfo {
            id: id.to_string(),
            owned_by: owner,
        });
    }
    models.sort_by(|a, b| a.id.to_lowercase().cmp(&b.id.to_lowercase()));
    Ok(models)
}

pub async fn stream_chat(
    client: &reqwest::Client,
    settings: &Settings,
    model: &str,
    messages: &[crate::models::LlmMessage],
    tools: &Value,
    cancel: &CancellationToken,
    on_delta: &(dyn Fn(&str) + Send + Sync),
) -> Result<StreamResult, ProviderError> {
    let url = endpoint(settings, "chat/completions");
    let body = json!({
        "model": model,
        "messages": messages,
        "tools": tools,
        "tool_choice": "auto",
        "stream": true,
    });
    let request = apply_auth(
        client
            .post(url)
            .header("Content-Type", "application/json")
            .json(&body),
        settings,
    );

    let response = tokio::select! {
        _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
        result = request.send() => result.map_err(|error| ProviderError::Failed(format!("Could not reach the model provider: {error}")))?,
    };

    let status = response.status();
    if !status.is_success() {
        let text = response.text().await.unwrap_or_default();
        return Err(ProviderError::Failed(format_provider_error(
            status.as_u16(),
            &text,
        )));
    }

    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_lowercase();
    let looks_like_sse = content_type.contains("text/event-stream")
        || content_type.contains("application/x-ndjson");

    if !looks_like_sse {
        let text = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            result = response.text() => result.map_err(|error| ProviderError::Failed(format!("The provider response was interrupted: {error}")))?,
        };
        return parse_full_completion(&text, on_delta);
    }

    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut result = StreamResult::default();
    let mut calls: BTreeMap<usize, PartialCall> = BTreeMap::new();
    let mut finished = false;

    loop {
        let chunk = tokio::select! {
            _ = cancel.cancelled() => return Err(ProviderError::Cancelled),
            next = tokio::time::timeout(Duration::from_secs(120), stream.next()) => match next {
                Err(_) => return Err(ProviderError::Failed("The provider stopped sending data.".into())),
                Ok(None) => break,
                Ok(Some(Err(error))) => return Err(ProviderError::Failed(format!("The provider stream was interrupted: {error}"))),
                Ok(Some(Ok(bytes))) => bytes,
            },
        };
        buffer.extend_from_slice(&chunk);
        while let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
            let line_bytes: Vec<u8> = buffer.drain(..=position).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let line = line.trim();
            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                finished = true;
                break;
            }
            let Ok(value) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(model_name) = value.get("model").and_then(|m| m.as_str()) {
                result.model = Some(model_name.to_string());
            }
            apply_stream_value(&value, &mut result, &mut calls, on_delta)?;
        }
        if finished {
            break;
        }
    }

    // Process any final line that did not end with a newline.
    let tail = String::from_utf8_lossy(&buffer);
    if let Some(data) = tail.trim().strip_prefix("data:") {
        let data = data.trim();
        if !data.is_empty() && data != "[DONE]" {
            if let Ok(value) = serde_json::from_str::<Value>(data) {
                apply_stream_value(&value, &mut result, &mut calls, on_delta)?;
            }
        }
    }

    for (_, call) in calls {
        if call.name.is_empty() {
            continue;
        }
        result.tool_calls.push(ParsedToolCall {
            id: if call.id.is_empty() {
                format!("call_{}", Uuid::new_v4().simple())
            } else {
                call.id
            },
            name: call.name,
            arguments: if call.arguments.trim().is_empty() {
                "{}".into()
            } else {
                call.arguments
            },
        });
    }

    Ok(result)
}

fn apply_stream_value(
    value: &Value,
    result: &mut StreamResult,
    calls: &mut BTreeMap<usize, PartialCall>,
    on_delta: &(dyn Fn(&str) + Send + Sync),
) -> Result<(), ProviderError> {
    if value.get("choices").and_then(|c| c.as_array()).map(|a| a.is_empty()).unwrap_or(true) {
        if let Some(error) = value.get("error") {
            if !error.is_null() {
                return Err(ProviderError::Failed(extract_error_message(error)));
            }
        }
    }
    let Some(choice) = value
        .get("choices")
        .and_then(|choices| choices.as_array())
        .and_then(|choices| choices.first())
    else {
        return Ok(());
    };
    let Some(delta) = choice.get("delta") else {
        return Ok(());
    };
    if let Some(text) = delta.get("content").and_then(|content| content.as_str()) {
        if !text.is_empty() {
            result.content.push_str(text);
            on_delta(text);
        }
    }
    if let Some(tool_calls) = delta.get("tool_calls").and_then(|value| value.as_array()) {
        for (position, tool_call) in tool_calls.iter().enumerate() {
            let index = tool_call
                .get("index")
                .and_then(|value| value.as_u64())
                .map(|value| value as usize)
                .unwrap_or(position);
            let entry = calls.entry(index).or_default();
            if let Some(id) = tool_call.get("id").and_then(|value| value.as_str()) {
                if !id.is_empty() {
                    entry.id = id.to_string();
                }
            }
            if let Some(function) = tool_call.get("function") {
                if let Some(name) = function.get("name").and_then(|value| value.as_str()) {
                    if !name.is_empty() {
                        entry.name = name.to_string();
                    }
                }
                if let Some(arguments) = function.get("arguments").and_then(|value| value.as_str()) {
                    entry.arguments.push_str(arguments);
                }
            }
        }
    }
    Ok(())
}

fn parse_full_completion(
    text: &str,
    on_delta: &(dyn Fn(&str) + Send + Sync),
) -> Result<StreamResult, ProviderError> {
    let value: Value = serde_json::from_str(text).map_err(|_| {
        ProviderError::Failed(format!(
            "The provider returned an unexpected response: {}",
            truncate(text, 300)
        ))
    })?;
    if let Some(error) = value.get("error") {
        if !error.is_null() {
            return Err(ProviderError::Failed(extract_error_message(error)));
        }
    }
    let Some(message) = value
        .get("choices")
        .and_then(|choices| choices.as_array())
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
    else {
        return Err(ProviderError::Failed(
            "The provider response had no message.".into(),
        ));
    };
    let mut result = StreamResult {
        model: value
            .get("model")
            .and_then(|model| model.as_str())
            .map(|model| model.to_string()),
        ..Default::default()
    };
    if let Some(content) = message.get("content").and_then(|content| content.as_str()) {
        if !content.is_empty() {
            result.content = content.to_string();
            on_delta(content);
        }
    }
    if let Some(tool_calls) = message.get("tool_calls").and_then(|value| value.as_array()) {
        for tool_call in tool_calls {
            let Some(function) = tool_call.get("function") else {
                continue;
            };
            let Some(name) = function.get("name").and_then(|value| value.as_str()) else {
                continue;
            };
            let arguments = function
                .get("arguments")
                .and_then(|value| value.as_str())
                .unwrap_or("{}");
            result.tool_calls.push(ParsedToolCall {
                id: tool_call
                    .get("id")
                    .and_then(|value| value.as_str())
                    .map(|value| value.to_string())
                    .unwrap_or_else(|| format!("call_{}", Uuid::new_v4().simple())),
                name: name.to_string(),
                arguments: arguments.to_string(),
            });
        }
    }
    Ok(result)
}

fn extract_error_message(error: &Value) -> String {
    if let Some(message) = error.get("message").and_then(|value| value.as_str()) {
        return message.to_string();
    }
    if let Some(message) = error.as_str() {
        return message.to_string();
    }
    truncate(&error.to_string(), 500)
}

pub fn format_provider_error(status: u16, body: &str) -> String {
    if let Ok(value) = serde_json::from_str::<Value>(body) {
        if let Some(error) = value.get("error") {
            return format!("Provider error ({status}): {}", extract_error_message(error));
        }
        if let Some(message) = value.get("message").and_then(|value| value.as_str()) {
            return format!("Provider error ({status}): {message}");
        }
    }
    let body = body.trim();
    if body.is_empty() {
        format!("Provider error ({status}).")
    } else {
        format!("Provider error ({status}): {}", truncate(body, 400))
    }
}

fn truncate(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let mut result: String = text.chars().take(max_chars).collect();
    result.push('…');
    result
}
