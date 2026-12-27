//! Dedicated in-process driver around `SubverseNode::eval_kcats` so every stream,
//! parcel, capability, follow, and weave operation runs the exact human-facing
//! `kcats` primitives without nested Tokio runtime conflicts or stack collisions.

use base64::Engine as _;
use serde_json::{Map, Value};
use std::path::Path;
use std::sync::Arc;
use subverse_core::SubverseNode;
use tokio::sync::oneshot;

#[derive(Debug, thiserror::Error)]
pub enum KcatsDriverError {
    #[error("kcats evaluation failed: {0}")]
    Eval(String),
    #[error("kcats driver worker shut down")]
    WorkerClosed,
    #[error("JSON decode error on kcats output '{raw}': {err}")]
    JsonDecode { raw: String, err: String },
    #[error("I/O error: {0}")]
    Io(String),
}

struct EvalReq {
    expr: String,
    expect_json: bool,
    reply: oneshot::Sender<Result<Value, KcatsDriverError>>,
}

#[derive(Clone)]
pub struct KcatsDriver {
    node: Arc<SubverseNode>,
    tx: flume::Sender<EvalReq>,
}

impl KcatsDriver {
    /// Spawns a dedicated non-Tokio OS thread driving `SubverseNode::eval_kcats("workspace", ...)`
    /// sequentially with clean stack isolation (`🔳 restore ...`).
    pub fn spawn(node: Arc<SubverseNode>) -> Self {
        let (tx, rx) = flume::unbounded::<EvalReq>();
        let worker_node = node.clone();
        std::thread::Builder::new()
            .name("subverse-assistant-kcats".to_string())
            .spawn(move || {
                for req in rx {
                    let res = eval_on_node(&worker_node, &req.expr, req.expect_json);
                    let _ = req.reply.send(res);
                }
            })
            .expect("spawn subverse-assistant-kcats worker thread");
        Self { node, tx }
    }

    pub fn node(&self) -> &Arc<SubverseNode> {
        &self.node
    }

    /// Evaluates a `kcats` expression leaving one value on ToS and decodes it via `encodejson`.
    pub async fn eval_json(&self, expr: impl Into<String>) -> Result<Value, KcatsDriverError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(EvalReq {
                expr: expr.into(),
                expect_json: true,
                reply: reply_tx,
            })
            .map_err(|_| KcatsDriverError::WorkerClosed)?;
        reply_rx.await.map_err(|_| KcatsDriverError::WorkerClosed)?
    }

    /// Evaluates a `kcats` expression for side effects and clears the workspace stack.
    pub async fn eval_unit(&self, expr: impl Into<String>) -> Result<(), KcatsDriverError> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(EvalReq {
                expr: expr.into(),
                expect_json: false,
                reply: reply_tx,
            })
            .map_err(|_| KcatsDriverError::WorkerClosed)?;
        reply_rx
            .await
            .map_err(|_| KcatsDriverError::WorkerClosed)??;
        Ok(())
    }

    pub async fn current_persona(&self) -> Result<Value, KcatsDriverError> {
        self.eval_json("node [personas current] 🔍 🔳 ask 📤 •🗑️")
            .await
    }

    pub async fn publish_public_module(&self, module_kcats_src: &str) -> Result<(), KcatsDriverError> {
        let trimmed = module_kcats_src.trim();
        self.eval_unit(format!(r#"[[role "public"]] stream {trimmed} 📮 🗑️"#))
            .await
    }

    pub async fn follow_peer(
        &self,
        root_address: &str,
        display_name: Option<&str>,
        open_dm: bool,
    ) -> Result<Value, KcatsDriverError> {
        let mut spec = Map::new();
        spec.insert("address".to_string(), Value::String(root_address.to_string()));
        if let Some(name) = display_name {
            spec.insert("display_name".to_string(), Value::String(name.to_string()));
        }
        spec.insert("dm".to_string(), Value::Bool(open_dm));
        let spec_edn = json_to_kcats(&Value::Object(spec));
        self.eval_json(format!("node [follow] 🔍 {spec_edn} ask 📤 •🗑️"))
            .await
    }

    pub async fn follow_stream_cap(&self, cap: &Value) -> Result<Value, KcatsDriverError> {
        let cap_edn = json_to_kcats(cap);
        self.eval_json(format!("{cap_edn} follow")).await
    }

    /// Opens or resumes an idempotent keyed stream using Subverse's `stream` word (`node [streams open]`),
    /// returning its `stream_id`. Pass `share = false` (`[share 🔳]`) for local-only streams like
    /// internal `WorkflowRun` checkpoints.
    pub async fn ensure_keyed_stream(
        &self,
        key: &str,
        title: &str,
        encrypted: bool,
        share: bool,
        skip_unchanged: bool,
    ) -> Result<String, KcatsDriverError> {
        let expr = format!(
            "[[key {}] [title {}] [encrypted {}] [share {}] [skip-unchanged {}]] association stream stream-info [id] 🔍",
            kcats_str(key),
            kcats_str(title),
            kcats_bool(encrypted),
            kcats_bool(share),
            kcats_bool(skip_unchanged),
        );
        let val = self.eval_json(expr).await?;
        val.as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| KcatsDriverError::Eval(format!("expected stream_id string, got {val}")))
    }

    /// Creates or opens a shared, followed stream using the human `parcel` word, returning `stream_id`.
    pub async fn create_parcel_stream(&self, title: &str) -> Result<String, KcatsDriverError> {
        let expr = format!("{} parcel stream-info [id] 🔍", kcats_str(title));
        let val = self.eval_json(expr).await?;
        val.as_str()
            .map(ToOwned::to_owned)
            .ok_or_else(|| KcatsDriverError::Eval(format!("expected parcel stream_id, got {val}")))
    }

    /// Appends one or more association records (nodes or edges) to an owned writable stream via `stream` + `📮`.
    pub async fn append_stream_items(
        &self,
        stream_id: &str,
        items: &[Value],
    ) -> Result<(), KcatsDriverError> {
        if items.is_empty() {
            return Ok(());
        }
        let mut expr = format!("{} stream", kcats_str(stream_id));
        for item in items {
            expr.push(' ');
            expr.push_str(&json_to_kcats(item));
            expr.push_str(" 📮");
        }
        expr.push_str(" 🗑️");
        self.eval_unit(expr).await
    }

    /// Extracts a shareable `[type Stream]` read capability via `stream-cap`.
    pub async fn stream_cap(&self, stream_id: &str) -> Result<Value, KcatsDriverError> {
        self.eval_json(format!("{} stream-cap", kcats_str(stream_id)))
            .await
    }

    /// Builds an off-the-shelf live viewer `[type Weave]` spec for `stream_id` via `stream-view-spec`.
    pub async fn stream_view_weave_spec(&self, stream_id: &str) -> Result<Value, KcatsDriverError> {
        self.eval_json(format!("{} stream stream-view-spec", kcats_str(stream_id)))
            .await
    }

    pub async fn list_weaves(&self) -> Result<Vec<Value>, KcatsDriverError> {
        let val = self
            .eval_json("node [weaves list] 🔍 🔳 ask liberator collect 🔀 🗑️")
            .await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn weave_items(&self, weave_id: &str) -> Result<Vec<Value>, KcatsDriverError> {
        let expr = format!(
            "node [weaves items] 🔍 {} ask liberator collect 🔀 🗑️",
            kcats_str(weave_id)
        );
        let val = self.eval_json(expr).await?;
        Ok(val.as_array().cloned().unwrap_or_default())
    }

    pub async fn send_weave_assoc(
        &self,
        weave_id: &str,
        assoc_val: &Value,
    ) -> Result<(), KcatsDriverError> {
        let payload_edn = json_to_kcats(assoc_val);
        let expr = format!(
            "node [weaves input] 🔍 {} ask 📤 •🗑️ {payload_edn} 📮 🗑️",
            kcats_str(weave_id)
        );
        self.eval_unit(expr).await
    }

    pub async fn send_weave_snippet(
        &self,
        weave_id: &str,
        target_id: &str,
        code: &str,
        op: Option<&str>,
    ) -> Result<(), KcatsDriverError> {
        let mut snip = Map::new();
        snip.insert("type".to_string(), Value::String("Snippet".to_string()));
        snip.insert("target".to_string(), Value::String(target_id.to_string()));
        snip.insert("code".to_string(), Value::String(code.to_string()));
        if let Some(op_s) = op {
            snip.insert("op".to_string(), Value::String(op_s.to_string()));
        }
        self.send_weave_assoc(weave_id, &Value::Object(snip)).await
    }

    /// Exports a CAS `Blob` descriptor via `blob-file` and reads its verified bytes.
    pub async fn export_blob_bytes(&self, blob_desc: &Value) -> Result<Vec<u8>, KcatsDriverError> {
        let blob_edn = json_to_kcats(blob_desc);
        let val = self
            .eval_json(format!("node [peer] 🔍 {blob_edn} blob-file"))
            .await?;
        let path_s = val
            .as_str()
            .ok_or_else(|| KcatsDriverError::Eval(format!("blob-file returned non-path: {val}")))?;
        tokio::fs::read(Path::new(path_s))
            .await
            .map_err(|e| KcatsDriverError::Io(format!("reading exported blob {path_s}: {e}")))
    }
}

fn eval_on_node(
    node: &SubverseNode,
    expr: &str,
    expect_json: bool,
) -> Result<Value, KcatsDriverError> {
    let full_expr = if expect_json {
        format!("🔳 restore {expr} encodejson")
    } else {
        format!("🔳 restore {expr} 🔳 restore")
    };
    let outcome = node.eval_kcats("workspace".to_string(), full_expr);
    if !outcome.ok {
        let _ = node.eval_kcats("workspace".to_string(), "🔳 restore".to_string());
        return Err(KcatsDriverError::Eval(
            outcome
                .error_message
                .unwrap_or_else(|| "unknown kcats evaluation error".to_string()),
        ));
    }
    if !expect_json {
        return Ok(Value::Null);
    }
    let items = node.stack_items_edn();
    let _ = node.eval_kcats("workspace".to_string(), "🔳 restore".to_string());
    let Some(tos_raw) = items.first() else {
        return Ok(Value::Null);
    };
    let trimmed = tos_raw.trim();
    if trimmed.is_empty() || trimmed == "🔳" || trimmed == "[]" {
        return Ok(Value::Null);
    }
    // `encodejson` pushes a kcats string literal containing JSON; unwrap string first.
    let json_text: String = match serde_json::from_str::<String>(trimmed) {
        Ok(s) => s,
        Err(_) => trimmed.to_string(),
    };
    let parsed: Value =
        serde_json::from_str(&json_text).map_err(|e| KcatsDriverError::JsonDecode {
            raw: json_text.clone(),
            err: e.to_string(),
        })?;
    if let Some(obj) = parsed.as_object() {
        if obj.get("type").and_then(Value::as_str) == Some("Error") {
            let op = obj.get("op").and_then(Value::as_str).unwrap_or("subverse");
            let msg = obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("subverse action returned Error");
            return Err(KcatsDriverError::Eval(format!("{op}: {msg}")));
        }
    }
    Ok(parsed)
}

pub fn kcats_bool(b: bool) -> &'static str {
    if b {
        "✅"
    } else {
        "🔳"
    }
}

pub fn kcats_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn kcats_bytes(bytes: &[u8]) -> String {
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("#b64 {}", kcats_str(&b64))
}

fn is_valid_kcats_word_key(k: &str) -> bool {
    if k.is_empty() {
        return false;
    }
    let first = k.chars().next().unwrap();
    if first.is_ascii_digit() || first == '-' || first == '#' {
        return false;
    }
    // Avoid reserved boolean/nothing literals or bracket/quote syntax
    if matches!(k, "✅" | "🔳" | "true" | "false" | "null") {
        return false;
    }
    k.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '?' | '!' | '.' | ':' | '/')
    })
}

fn contains_runtime_expr(val: &Value) -> bool {
    match val {
        Value::Object(_) => true,
        Value::Array(arr) => arr.iter().any(contains_runtime_expr),
        _ => false,
    }
}

/// Encodes a `serde_json::Value` into an executable `kcats` expression producing a `Word`-keyed
/// `Association` (attaching nested objects/arrays-of-objects via `assign` / `📮` so `association`
/// words never sit unevaluated inside literal `[...]` quotations).
pub fn json_to_kcats(val: &Value) -> String {
    match val {
        Value::Null => "🔳".to_string(),
        Value::Bool(b) => kcats_bool(*b).to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => kcats_str(s),
        Value::Array(arr) => {
            if arr.is_empty() {
                return "🔳".to_string();
            }
            if arr.iter().any(contains_runtime_expr) {
                let mut expr = "🔳".to_string();
                for el in arr {
                    expr.push(' ');
                    expr.push_str(&json_to_kcats(el));
                    expr.push_str(" 📮");
                }
                expr
            } else {
                let inner: Vec<String> = arr.iter().map(json_to_kcats).collect();
                format!("[{}]", inner.join(" "))
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                return "[] association".to_string();
            }
            // Support explicit raw bytes wrapper `{"$b64": "..."}`
            if map.len() == 1 {
                if let Some(b64_s) = map.get("$b64").and_then(Value::as_str) {
                    return format!("#b64 {}", kcats_str(b64_s));
                }
            }
            let mut literal_pairs = Vec::with_capacity(map.len());
            let mut dynamic_assigns = Vec::new();
            for (k, v) in map {
                if v.is_null() {
                    continue;
                }
                if is_valid_kcats_word_key(k) && !contains_runtime_expr(v) {
                    literal_pairs.push(format!("[{k} {}]", json_to_kcats(v)));
                } else if is_valid_kcats_word_key(k) {
                    dynamic_assigns.push(format!("[{k}] {} assign", json_to_kcats(v)));
                } else {
                    dynamic_assigns.push(format!(
                        "[{}] {} assign",
                        kcats_str(k),
                        json_to_kcats(v)
                    ));
                }
            }
            let mut base = if literal_pairs.is_empty() {
                "[] association".to_string()
            } else {
                format!("[{}] association", literal_pairs.join(" "))
            };
            for assign_expr in dynamic_assigns {
                base.push(' ');
                base.push_str(&assign_expr);
            }
            base
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn encodes_json_to_word_keyed_kcats_associations() {
        let v = json!({
            "type": "Document",
            "id": "doc_1",
            "notify": true,
            "no_branch?": true,
            "half_life": 3600,
            "tags": ["research", "subverse"],
            "responds_to": {
                "type": "ItemRef",
                "target_id": "msg_1"
            },
            "citations": [
                {"type": "ItemRef", "target_id": "doc_0"}
            ]
        });
        let edn = json_to_kcats(&v);
        assert!(edn.contains("[type \"Document\"]"), "got: {edn}");
        assert!(edn.contains("[notify ✅]"), "got: {edn}");
        assert!(edn.contains("[no_branch? ✅]"), "got: {edn}");
        assert!(edn.contains("[half_life 3600]"), "got: {edn}");
        assert!(edn.contains("[tags [\"research\" \"subverse\"]]"), "got: {edn}");
        assert!(edn.contains("[responds_to]"), "nested assoc must use assign: {edn}");
        assert!(edn.contains("[citations] 🔳"), "array of objects must use 📮: {edn}");
    }
}
