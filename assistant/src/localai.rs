//! OpenAI-compatible LocalAI client supporting native JSON `tools`/`tool_calls`,
//! per-step `reasoning_effort`, Qwen `<think>...</think>` & `reasoning` extraction,
//! and automatic fallback parsing for `<tool_call>` XML or `Action: fn(...)` text output.

use regex::Regex;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::OnceLock;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct LocalAiConfig {
    /// Base URL, e.g. `http://192.168.11.22:8080/v1` (also accepts full `/v1/chat/completions`).
    pub base_url: String,
    pub api_key: String,
    pub large_model: String,
    pub small_model: String,
    pub default_effort: String,
    pub max_tokens: u32,
    pub timeout: Duration,
}

impl Default for LocalAiConfig {
    fn default() -> Self {
        Self {
            base_url: std::env::var("LOCALAI_URL")
                .unwrap_or_else(|_| "http://192.168.11.22:8080/v1".to_string()),
            api_key: std::env::var("LOCALAI_API_KEY")
                .unwrap_or_else(|_| "not-needed".to_string()),
            large_model: std::env::var("LOCALAI_MODEL")
                .unwrap_or_else(|_| "qwen3.8-27b".to_string()),
            small_model: std::env::var("LOCALAI_SMALL_MODEL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .or_else(|| std::env::var("LOCALAI_MODEL").ok())
                .unwrap_or_else(|| "qwen3.8-27b".to_string()),
            default_effort: "low".to_string(),
            max_tokens: 4096,
            timeout: Duration::from_secs(180),
        }
    }
}

impl LocalAiConfig {
    /// Normalizes user-supplied `base_url` (whether `http://host:8080`, `http://host:8080/v1`,
    /// or `http://host:8080/v1/chat/completions`) to the `/v1` API root.
    pub fn api_root(&self) -> String {
        let trimmed = self.base_url.trim().trim_end_matches('/');
        if let Some(root) = trimmed.strip_suffix("/chat/completions") {
            root.to_string()
        } else if trimmed.ends_with("/v1") {
            trimmed.to_string()
        } else {
            format!("{trimmed}/v1")
        }
    }

    pub fn chat_completions_url(&self) -> String {
        format!("{}/chat/completions", self.api_root())
    }

    pub fn models_url(&self) -> String {
        format!("{}/models", self.api_root())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolFunctionSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolSpec {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: ToolFunctionSpec,
}

impl ToolSpec {
    pub fn function(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        Self {
            kind: "function".to_string(),
            function: ToolFunctionSpec {
                name: name.into(),
                description: description.into(),
                parameters,
            },
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ParsedToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WireToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: WireToolFunction,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WireToolFunction {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<WireToolCall>>,
}

impl ChatMessage {
    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(Value::String(text.into())),
            name: None,
            tool_call_id: None,
            tool_calls: None,
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(Value::String(text.into())),
            name: None,
            tool_call_id: None,
            tool_calls: None,
        }
    }

    pub fn user_multimodal(text: impl Into<String>, image_data_urls: &[String]) -> Self {
        if image_data_urls.is_empty() {
            return Self::user(text);
        }
        let mut parts = vec![json!({ "type": "text", "text": text.into() })];
        for url in image_data_urls {
            parts.push(json!({
                "type": "image_url",
                "image_url": { "url": url }
            }));
        }
        Self {
            role: "user".to_string(),
            content: Some(Value::Array(parts)),
            name: None,
            tool_call_id: None,
            tool_calls: None,
        }
    }

    pub fn assistant(content: impl Into<String>, tool_calls: &[ParsedToolCall]) -> Self {
        let content_s = content.into();
        let wire_calls = if tool_calls.is_empty() {
            None
        } else {
            Some(
                tool_calls
                    .iter()
                    .map(|tc| WireToolCall {
                        id: tc.id.clone(),
                        kind: "function".to_string(),
                        function: WireToolFunction {
                            name: tc.name.clone(),
                            arguments: serde_json::to_string(&tc.arguments)
                                .unwrap_or_else(|_| "{}".to_string()),
                        },
                    })
                    .collect(),
            )
        };
        Self {
            role: "assistant".to_string(),
            content: if content_s.is_empty() && wire_calls.is_some() {
                None
            } else {
                Some(Value::String(content_s))
            },
            name: None,
            tool_call_id: None,
            tool_calls: wire_calls,
        }
    }

    pub fn tool_result(
        call_id: impl Into<String>,
        tool_name: impl Into<String>,
        output: impl Into<String>,
    ) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(Value::String(output.into())),
            name: Some(tool_name.into()),
            tool_call_id: Some(call_id.into()),
            tool_calls: None,
        }
    }

    pub fn text_content(&self) -> String {
        match &self.content {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .iter()
                .filter_map(|p| p.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n"),
            Some(other) => other.to_string(),
            None => String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub tools: Vec<ToolSpec>,
    pub temperature: f32,
    pub max_tokens: Option<u32>,
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct CompletionOutcome {
    pub content: String,
    pub reasoning: String,
    pub tool_calls: Vec<ParsedToolCall>,
    pub finish_reason: Option<String>,
    pub model_used: String,
}

#[derive(Debug, thiserror::Error)]
pub enum LocalAiError {
    #[error("HTTP error calling LocalAI ({url}): {message}")]
    Http { url: String, message: String },
    #[error("LocalAI returned HTTP {status} from {url}: {body}")]
    Status {
        url: String,
        status: u16,
        body: String,
    },
    #[error("Invalid LocalAI JSON response: {0}")]
    InvalidResponse(String),
}

#[derive(Clone)]
pub struct LocalAiClient {
    config: LocalAiConfig,
    http: Client,
}

impl LocalAiClient {
    pub fn new(config: LocalAiConfig) -> Result<Self, LocalAiError> {
        let http = Client::builder()
            .timeout(config.timeout)
            .build()
            .map_err(|e| LocalAiError::Http {
                url: config.base_url.clone(),
                message: e.to_string(),
            })?;
        Ok(Self { config, http })
    }

    pub fn config(&self) -> &LocalAiConfig {
        &self.config
    }

    /// Resolves a schema `State.model` tier (`"small"` / `"large"` / explicit model ID) into `(model, default_effort)`.
    pub fn resolve_tier(&self, state_model: Option<&str>, scope_model: Option<&str>, scope_effort: Option<&str>) -> (String, Option<String>) {
        let user_effort = scope_effort
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| self.config.default_effort.clone());
        match state_model.map(str::trim).filter(|s| !s.is_empty()) {
            Some("small") => (self.config.small_model.clone(), Some("none".to_string())),
            Some("large") | None => {
                let m = scope_model
                    .filter(|s| !s.trim().is_empty() && *s != "auto")
                    .map(ToOwned::to_owned)
                    .unwrap_or_else(|| self.config.large_model.clone());
                (m, Some(user_effort))
            }
            Some(explicit) => (explicit.to_string(), Some(user_effort)),
        }
    }

    pub async fn list_models(&self) -> Result<Vec<String>, LocalAiError> {
        let url = self.config.models_url();
        let resp = self
            .http
            .get(&url)
            .bearer_auth(&self.config.api_key)
            .send()
            .await
            .map_err(|e| LocalAiError::Http {
                url: url.clone(),
                message: e.to_string(),
            })?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(LocalAiError::Status {
                url,
                status: status.as_u16(),
                body: text,
            });
        }
        let val: Value = serde_json::from_str(&text)
            .map_err(|e| LocalAiError::InvalidResponse(e.to_string()))?;
        let mut ids = Vec::new();
        if let Some(arr) = val.get("data").and_then(Value::as_array) {
            for item in arr {
                if let Some(id) = item.get("id").and_then(Value::as_str) {
                    ids.push(id.to_string());
                }
            }
        }
        Ok(ids)
    }

    pub async fn complete(&self, req: CompletionRequest) -> Result<CompletionOutcome, LocalAiError> {
        let url = self.config.chat_completions_url();
        let model = req
            .model
            .unwrap_or_else(|| self.config.large_model.clone());
        let max_tokens = req.max_tokens.unwrap_or(self.config.max_tokens);

        let mut payload = json!({
            "model": model,
            "messages": req.messages,
            "temperature": req.temperature,
            "max_tokens": max_tokens,
        });
        if let Some(ref effort) = req.reasoning_effort {
            if !effort.trim().is_empty() {
                payload["reasoning_effort"] = Value::String(effort.clone());
            }
        }
        if !req.tools.is_empty() {
            payload["tools"] = serde_json::to_value(&req.tools)
                .map_err(|e| LocalAiError::InvalidResponse(e.to_string()))?;
        }

        let resp = self
            .http
            .post(&url)
            .bearer_auth(&self.config.api_key)
            .json(&payload)
            .send()
            .await
            .map_err(|e| LocalAiError::Http {
                url: url.clone(),
                message: e.to_string(),
            })?;
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(LocalAiError::Status {
                url,
                status: status.as_u16(),
                body,
            });
        }
        let data: Value = serde_json::from_str(&body)
            .map_err(|e| LocalAiError::InvalidResponse(format!("{e}: {body}")))?;
        parse_completion_json(&data, &model)
    }
}

pub fn parse_completion_json(
    data: &Value,
    fallback_model: &str,
) -> Result<CompletionOutcome, LocalAiError> {
    let choice = data
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|c| c.first())
        .ok_or_else(|| LocalAiError::InvalidResponse(format!("missing choices in {data}")))?;
    let finish_reason = choice
        .get("finish_reason")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let msg = choice
        .get("message")
        .ok_or_else(|| LocalAiError::InvalidResponse("missing choice.message".to_string()))?;

    let raw_content = msg
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let explicit_reasoning = msg
        .get("reasoning")
        .or_else(|| msg.get("reasoning_content"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    let (stripped_content, inline_thoughts) = split_think_blocks(&raw_content);
    let mut reasoning_parts = Vec::new();
    if !explicit_reasoning.is_empty() {
        reasoning_parts.push(explicit_reasoning);
    }
    if !inline_thoughts.is_empty() {
        reasoning_parts.push(inline_thoughts);
    }

    // 1. Native OpenAI `tool_calls`
    let mut tool_calls = Vec::new();
    if let Some(arr) = msg.get("tool_calls").and_then(Value::as_array) {
        for (idx, tc) in arr.iter().enumerate() {
            let id = tc
                .get("id")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("call_{idx}"));
            let Some(func) = tc.get("function") else {
                continue;
            };
            let Some(name) = func.get("name").and_then(Value::as_str) else {
                continue;
            };
            let args_val = match func.get("arguments") {
                Some(Value::String(s)) => {
                    serde_json::from_str::<Value>(s).unwrap_or_else(|_| json!({ "_raw": s }))
                }
                Some(other) => other.clone(),
                None => json!({}),
            };
            tool_calls.push(ParsedToolCall {
                id,
                name: name.to_string(),
                arguments: args_val,
            });
        }
    }

    // 2. Fallback: Qwen `<tool_call>{...}</tool_call>` XML blocks or `Action: fn(...)` lines
    let mut clean_content = stripped_content;
    if tool_calls.is_empty() {
        let (after_xml, xml_calls) = extract_xml_tool_calls(&clean_content);
        if !xml_calls.is_empty() {
            clean_content = after_xml;
            tool_calls = xml_calls;
        } else {
            let (after_act, act_calls) = extract_action_line_calls(&clean_content);
            if !act_calls.is_empty() {
                clean_content = after_act;
                tool_calls = act_calls;
            }
        }
    }

    let model_used = data
        .get("model")
        .and_then(Value::as_str)
        .unwrap_or(fallback_model)
        .to_string();

    Ok(CompletionOutcome {
        content: clean_content.trim().to_string(),
        reasoning: reasoning_parts.join("\n\n"),
        tool_calls,
        finish_reason,
        model_used,
    })
}

pub fn split_think_blocks(raw: &str) -> (String, String) {
    static THINK_RE: OnceLock<Regex> = OnceLock::new();
    let re = THINK_RE.get_or_init(|| Regex::new(r"(?s)<think>(.*?)</think>").unwrap());
    let mut thoughts = Vec::new();
    for cap in re.captures_iter(raw) {
        if let Some(m) = cap.get(1) {
            let t = m.as_str().trim();
            if !t.is_empty() {
                thoughts.push(t.to_string());
            }
        }
    }
    let cleaned = re.replace_all(raw, "").to_string();
    // Also guard against unclosed trailing `<think>...` if max_tokens cut off mid-thought
    if let Some(idx) = cleaned.find("<think>") {
        let tail = cleaned[idx + "<think>".len()..].trim();
        if !tail.is_empty() {
            thoughts.push(tail.to_string());
        }
        return (cleaned[..idx].trim().to_string(), thoughts.join("\n\n"));
    }
    (cleaned.trim().to_string(), thoughts.join("\n\n"))
}

fn extract_xml_tool_calls(text: &str) -> (String, Vec<ParsedToolCall>) {
    static XML_TC_RE: OnceLock<Regex> = OnceLock::new();
    let re = XML_TC_RE.get_or_init(|| Regex::new(r"(?s)<tool_call>\s*(\{.*?\})\s*</tool_call>").unwrap());
    let mut calls = Vec::new();
    for (idx, cap) in re.captures_iter(text).enumerate() {
        let Some(m) = cap.get(1) else {
            continue;
        };
        if let Ok(obj) = serde_json::from_str::<Value>(m.as_str()) {
            if let Some(name) = obj.get("name").and_then(Value::as_str) {
                let args = obj
                    .get("arguments")
                    .or_else(|| obj.get("parameters"))
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                calls.push(ParsedToolCall {
                    id: format!("xml_call_{idx}"),
                    name: name.to_string(),
                    arguments: args,
                });
            }
        }
    }
    if calls.is_empty() {
        return (text.to_string(), calls);
    }
    let remaining = re.replace_all(text, "").trim().to_string();
    (remaining, calls)
}

/// Parses `mybot`-style `Action: tool_name("val", key="val2")` lines with literal-only arguments.
fn extract_action_line_calls(text: &str) -> (String, Vec<ParsedToolCall>) {
    static ACT_RE: OnceLock<Regex> = OnceLock::new();
    let re = ACT_RE
        .get_or_init(|| Regex::new(r"^Action:\s*([A-Za-z_][A-Za-z0-9_]*)\s*\((.*)\)\s*$").unwrap());

    let mut calls = Vec::new();
    let mut kept_lines = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(cap) = re.captures(trimmed) {
            let name = cap[1].to_string();
            let raw_args = cap[2].trim();
            if let Some(args_val) = parse_literal_call_args(&name, raw_args) {
                calls.push(ParsedToolCall {
                    id: format!("act_call_{}", calls.len()),
                    name,
                    arguments: args_val,
                });
                continue;
            }
        }
        kept_lines.push(line);
    }
    if calls.is_empty() {
        return (text.to_string(), calls);
    }
    (kept_lines.join("\n").trim().to_string(), calls)
}

fn parse_literal_call_args(tool_name: &str, raw_args: &str) -> Option<Value> {
    if raw_args.is_empty() {
        return Some(json!({}));
    }
    // If the inside is already a JSON object `{"query": "..."}`, parse directly
    if raw_args.starts_with('{') && raw_args.ends_with('}') {
        if let Ok(v) = serde_json::from_str::<Value>(raw_args) {
            return Some(v);
        }
    }
    let tokens = split_top_level_commas(raw_args)?;
    let mut map = serde_json::Map::new();
    let mut pos_idx = 0usize;
    for tok in tokens {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        if let Some((k, v_raw)) = split_kwarg(t) {
            map.insert(k.to_string(), parse_scalar_literal(v_raw.trim())?);
        } else {
            let val = parse_scalar_literal(t)?;
            let key = default_positional_param(tool_name, pos_idx);
            map.insert(key, val);
            pos_idx += 1;
        }
    }
    Some(Value::Object(map))
}

fn default_positional_param(tool_name: &str, idx: usize) -> String {
    match (tool_name, idx) {
        ("web_search" | "search", 0) => "query".to_string(),
        ("scrape_webpage" | "scrape_url", 0) => "url".to_string(),
        ("ask_graph", 0) => "question".to_string(),
        ("spawn_subtask", 0) => "goal".to_string(),
        ("signal_topic_change" | "topic", 0) => "topic".to_string(),
        (_, i) => format!("arg{i}"),
    }
}

fn split_top_level_commas(s: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut escape = false;
    for ch in s.chars() {
        if escape {
            cur.push(ch);
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            cur.push(ch);
            if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                cur.push(ch);
            }
            ',' => {
                out.push(std::mem::take(&mut cur));
            }
            _ => cur.push(ch),
        }
    }
    if quote.is_some() {
        return None;
    }
    out.push(cur);
    Some(out)
}

fn split_kwarg(s: &str) -> Option<(&str, &str)> {
    let mut quote: Option<char> = None;
    let mut escape = false;
    for (i, ch) in s.char_indices() {
        if escape {
            escape = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                escape = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '=' => {
                let key = s[..i].trim();
                if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                    return Some((key, &s[i + 1..]));
                }
                return None;
            }
            _ => {}
        }
    }
    None
}

fn parse_scalar_literal(s: &str) -> Option<Value> {
    if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
        if s.starts_with('"') {
            if let Ok(v) = serde_json::from_str::<Value>(s) {
                return Some(v);
            }
        }
        let inner = &s[1..s.len() - 1];
        return Some(Value::String(
            inner.replace("\\'", "'").replace("\\\"", "\""),
        ));
    }
    match s {
        "true" | "True" => Some(Value::Bool(true)),
        "false" | "False" => Some(Value::Bool(false)),
        "null" | "None" => Some(Value::Null),
        _ => serde_json::from_str::<Value>(s).ok().filter(|v| v.is_number()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_localai_urls() {
        let mut cfg = LocalAiConfig {
            base_url: "http://192.168.11.22:8080/v1/chat/completions".to_string(),
            ..Default::default()
        };
        assert_eq!(cfg.api_root(), "http://192.168.11.22:8080/v1");
        assert_eq!(
            cfg.chat_completions_url(),
            "http://192.168.11.22:8080/v1/chat/completions"
        );
        cfg.base_url = "http://localhost:8080".to_string();
        assert_eq!(cfg.models_url(), "http://localhost:8080/v1/models");
    }

    #[test]
    fn parses_think_blocks_and_native_tool_calls() {
        let raw = json!({
            "model": "qwen3.8-27b",
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "reasoning": "Checking graph first.",
                    "content": "<think>Need FTS lookup</think>Let me check.",
                    "tool_calls": [{
                        "id": "call_42",
                        "type": "function",
                        "function": {
                            "name": "ask_graph",
                            "arguments": "{\"question\":\"Who are Serena's parents?\"}"
                        }
                    }]
                }
            }]
        });
        let out = parse_completion_json(&raw, "qwen3.8-27b").unwrap();
        assert_eq!(out.content, "Let me check.");
        assert!(out.reasoning.contains("Checking graph first."));
        assert!(out.reasoning.contains("Need FTS lookup"));
        assert_eq!(out.tool_calls.len(), 1);
        assert_eq!(out.tool_calls[0].name, "ask_graph");
        assert_eq!(
            out.tool_calls[0].arguments["question"],
            "Who are Serena's parents?"
        );
    }

    #[test]
    fn parses_xml_and_action_line_fallbacks() {
        let xml_resp = json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "content": "<think>Search first</think>\n<tool_call>{\"name\": \"web_search\", \"arguments\": {\"query\": \"subverse p2p\"}}</tool_call>"
                }
            }]
        });
        let out1 = parse_completion_json(&xml_resp, "qwen").unwrap();
        assert!(out1.content.is_empty());
        assert_eq!(out1.tool_calls.len(), 1);
        assert_eq!(out1.tool_calls[0].name, "web_search");
        assert_eq!(out1.tool_calls[0].arguments["query"], "subverse p2p");

        let act_resp = json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "content": "Searching in parallel:\nAction: web_search('rust libp2p', max_results=5)\nAction: scrape_webpage(\"https://example.com/a\")"
                }
            }]
        });
        let out2 = parse_completion_json(&act_resp, "qwen").unwrap();
        assert_eq!(out2.content, "Searching in parallel:");
        assert_eq!(out2.tool_calls.len(), 2);
        assert_eq!(out2.tool_calls[0].arguments["query"], "rust libp2p");
        assert_eq!(out2.tool_calls[0].arguments["max_results"], 5);
        assert_eq!(out2.tool_calls[1].arguments["url"], "https://example.com/a");
    }
}
