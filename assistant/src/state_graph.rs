//! Database-backed, crash-resumable `StateGraph` engine built on `agents_and_workflows.json`.
//!
//! - Loads declarative `Workflow`, `State`, `[:transitions_to]`, and `AgentPersona` definitions
//!   from `subverse.db` (`GraphStore`).
//! - Persists runtime `WorkflowRun`, `WorkflowStep`, `ToolCall`, and `AssistantScopeConfig`
//!   nodes (plus `part_of`, `instance_of`, `in_state`, and `spawned_subtask` edges) onto a
//!   private local stream (`"assistant:runs:v1"`, `[share 🔳]`).
//! - Supports bounded hierarchical sub-tasks (`depth < max_depth`) and deterministic crash
//!   recovery (`resume_incomplete_runs`) without re-executing completed tool calls.

use crate::kcats_driver::KcatsDriver;
use crate::localai::{ChatMessage, CompletionRequest, LocalAiClient, ParsedToolCall};
use crate::scope_isolation::{weave_scope_key, ScopeIsolationManager};
use crate::tools::graph_rag::{
    discover_schema_guide, generate_exec_and_synthesize_cypher, ground_query_scoped,
    try_short_circuit, GroundingReport,
};
use crate::tools::{
    build_system_prompt, summarize_line, ResearchBudget, ResearchMode, SubtaskExecutor,
    ToolExecContext, ToolOutput, ToolRegistry,
};
use graph_store::GraphStore;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::task::JoinSet;

pub const DEFAULT_MAX_DEPTH: u32 = 2;
pub const DEFAULT_MAX_ITERATIONS: u32 = 12;
/// Approximate character threshold above which `state_asst_fold` compacts verbose tool scrapes.
/// Sized for 64K-token LocalAI slots (with deterministic overflow compaction fallback for smaller 8K models).
const CONTEXT_FOLD_CHAR_THRESHOLD: usize = 80_000;

fn is_context_overflow_error(err: &str) -> bool {
    let lower = err.to_ascii_lowercase();
    lower.contains("exceeds the available context size")
        || lower.contains("maximum context length")
        || lower.contains("context_length_exceeded")
        || (lower.contains("context") && lower.contains("tokens") && lower.contains("exceed"))
}

/// Deterministically trims the largest `tool` outputs (and oversized history entries) in place
/// so an 8k-context LocalAI model can recover from context-window overflow without failing the turn.
fn compact_messages_for_context_overflow(messages: &mut [ChatMessage], cap_per_tool: usize) -> bool {
    let mut changed = false;
    for msg in messages.iter_mut() {
        if msg.role != "tool" {
            continue;
        }
        let text = msg.text_content();
        if text.chars().count() > cap_per_tool {
            let kept: String = text.chars().take(cap_per_tool).collect();
            msg.content = Some(Value::String(format!(
                "{kept}\n\n…[truncated to fit LocalAI context window]"
            )));
            changed = true;
        }
    }
    changed
}

/// Last-resort non-empty answer when the LLM returns empty content even after recovery retries.
fn fallback_answer_from_context(run: &WorkflowRunRecord, reasoning: &str) -> String {
    let clean_reasoning = reasoning.trim();
    if !clean_reasoning.is_empty() {
        return clean_reasoning.to_string();
    }
    let tool_snippets: Vec<String> = run
        .messages
        .iter()
        .filter(|m| m.role == "tool")
        .filter_map(|m| {
            let txt = m.text_content();
            let trimmed = txt.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(format!("- {}", summarize_line(trimmed, 240)))
            }
        })
        .take(5)
        .collect();
    if !tool_snippets.is_empty() {
        format!(
            "I hit the model's output limit while drafting the final summary. Key findings gathered:\n\n{}",
            tool_snippets.join("\n")
        )
    } else {
        "I couldn't generate a response for that turn (the model returned an empty completion). Please retry or simplify the request.".to_string()
    }
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone)]
pub struct WorkflowDef {
    pub id: String,
    pub name: String,
    pub initial_state: String,
    pub states: HashMap<String, StateDef>,
    pub transitions: HashMap<String, Vec<TransitionEdge>>,
}

#[derive(Debug, Clone)]
pub struct StateDef {
    pub id: String,
    pub name: String,
    pub action_type: String,
    pub model_tier: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TransitionEdge {
    pub condition: String,
    pub priority: i64,
    pub to_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScopeSettings {
    pub weave_id: String,
    pub scope_id: String,
    pub model: Option<String>,
    pub effort: String,
    pub research_mode: ResearchMode,
    pub agent_persona_id: String,
}

impl ScopeSettings {
    pub fn default_for(weave_id: &str, scope_id: &str, default_effort: &str) -> Self {
        Self {
            weave_id: weave_id.to_string(),
            scope_id: scope_id.to_string(),
            model: None,
            effort: default_effort.to_string(),
            research_mode: ResearchMode::Standard,
            agent_persona_id: "persona_executive_assistant".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRunRecord {
    pub id: String,
    pub workflow_id: String,
    pub parent_run_id: Option<String>,
    pub root_run_id: String,
    pub spawned_by_call_id: Option<String>,
    pub depth: u32,
    pub max_depth: u32,
    pub goal: Option<String>,
    pub current_state: String,
    pub status: String,
    pub weave_id: String,
    pub scope_id: Option<String>,
    pub trigger_item_id: Option<String>,
    pub requester_root: Option<String>,
    pub agent_persona_id: String,
    pub iteration: u32,
    pub max_iterations: u32,
    pub search_count: u32,
    pub scrape_count: u32,
    pub messages: Vec<ChatMessage>,
    /// Intermediate scratch storage across multi-state sub-workflows (e.g. `wf_graph_query` grounding/schema).
    #[serde(default)]
    pub scratch: Value,
    pub pending_calls: Vec<ParsedToolCall>,
    pub result_summary: Option<String>,
    pub thought_replace_key: Option<String>,
    pub reply_item_id: Option<String>,
    pub last_error: Option<String>,
    pub started_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub run_id: String,
    pub step_id: String,
    pub call_id: String,
    pub tool_name: String,
    pub args: Value,
    pub status: String,
    pub child_run_id: Option<String>,
    pub result: Option<ToolOutput>,
    pub error: Option<String>,
    pub replace_key: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

/// Live UI observer allowing `weave_router` to emit replaceable `💭` and `▶`/`✓`/`✗` cards
/// and final `Document` / `Message` replies into Subverse weaves.
pub trait TurnObserver: Send + Sync {
    fn on_thought<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        thought: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    fn on_tool_start<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    fn on_tool_finish<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    fn on_topic_change<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        topic: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>>;

    fn on_final_reply<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        reply_markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

    fn on_turn_error<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _error: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

pub struct NoopObserver;

impl TurnObserver for NoopObserver {
    fn on_thought<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _thought: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
    fn on_tool_start<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
    fn on_tool_finish<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
    fn on_topic_change<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _topic: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async { None })
    }
    fn on_final_reply<'a>(
        &'a self,
        _run: &'a WorkflowRunRecord,
        _reply_markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async {})
    }
}

/// Persists checkpoint associations (`WorkflowRun`, `WorkflowStep`, `ToolCall`, and edges)
/// onto the assistant's private local stream (`"assistant:runs:v1"`).
pub trait CheckpointBackend: Send + Sync {
    fn stream_id(&self) -> &str;
    fn write_records<'a>(
        &'a self,
        records: Vec<Value>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
}

/// Production backend writing checkpoints via Subverse's `stream` + `📮` `kcats` primitives.
pub struct KcatsCheckpointBackend {
    driver: KcatsDriver,
    runs_stream_id: String,
}

impl KcatsCheckpointBackend {
    pub fn new(driver: KcatsDriver, runs_stream_id: String) -> Self {
        Self {
            driver,
            runs_stream_id,
        }
    }
}

impl CheckpointBackend for KcatsCheckpointBackend {
    fn stream_id(&self) -> &str {
        &self.runs_stream_id
    }

    fn write_records<'a>(
        &'a self,
        records: Vec<Value>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            self.driver
                .append_stream_items(&self.runs_stream_id, &records)
                .await
                .map_err(|e| e.to_string())
        })
    }
}

/// Direct `GraphStore` backend used for fast unit tests (without booting a `libp2p` node).
pub struct DirectStoreCheckpointBackend {
    store: Arc<Mutex<GraphStore>>,
    runs_stream_id: String,
}

impl DirectStoreCheckpointBackend {
    pub fn new(store: Arc<Mutex<GraphStore>>, runs_stream_id: impl Into<String>) -> Self {
        Self {
            store,
            runs_stream_id: runs_stream_id.into(),
        }
    }
}

impl CheckpointBackend for DirectStoreCheckpointBackend {
    fn stream_id(&self) -> &str {
        &self.runs_stream_id
    }

    fn write_records<'a>(
        &'a self,
        records: Vec<Value>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let mut guard = self
                .store
                .lock()
                .map_err(|_| "GraphStore mutex poisoned".to_string())?;
            let ts = (now_ms() / 1000).max(1);
            for rec in records {
                let Some(obj) = rec.as_object() else {
                    continue;
                };
                if let (Some(src), Some(rel), Some(dst)) = (
                    obj.get("source").and_then(Value::as_str),
                    obj.get("relation").and_then(Value::as_str),
                    obj.get("target").and_then(Value::as_str),
                ) {
                    let edge_id = obj.get("edge_id").and_then(Value::as_str);
                    guard
                        .append_edge_upsert(
                            &self.runs_stream_id,
                            edge_id,
                            src,
                            rel,
                            dst,
                            &json!({}),
                            ts,
                        )
                        .map_err(|e| e.to_string())?;
                } else if let (Some(id), Some(ntype)) = (
                    obj.get("id").and_then(Value::as_str),
                    obj.get("type").and_then(Value::as_str),
                ) {
                    let name = obj.get("name").and_then(Value::as_str).unwrap_or("");
                    let mut props = obj.clone();
                    props.remove("id");
                    props.remove("type");
                    props.remove("name");
                    guard
                        .append_node_upsert(
                            &self.runs_stream_id,
                            id,
                            ntype,
                            name,
                            &Value::Object(props),
                            ts,
                        )
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        })
    }
}

pub struct StateGraphEngine {
    pub bot_name: String,
    pub store: Arc<Mutex<GraphStore>>,
    pub isolation: Arc<ScopeIsolationManager>,
    pub checkpoints: Arc<dyn CheckpointBackend>,
    pub localai: LocalAiClient,
    pub tools: ToolRegistry,
    pub kcats: Option<KcatsDriver>,
    pub observer: Arc<dyn TurnObserver>,
    pub max_depth: u32,
    pub max_iterations: u32,
    /// Shared active budgets keyed by `root_run_id` so sub-tasks share the parent turn's budget.
    budgets: Mutex<HashMap<String, ResearchBudget>>,
}

impl StateGraphEngine {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        bot_name: impl Into<String>,
        store: Arc<Mutex<GraphStore>>,
        isolation: Arc<ScopeIsolationManager>,
        checkpoints: Arc<dyn CheckpointBackend>,
        localai: LocalAiClient,
        tools: ToolRegistry,
        kcats: Option<KcatsDriver>,
        observer: Arc<dyn TurnObserver>,
    ) -> Arc<Self> {
        isolation.register_internal_stream(checkpoints.stream_id());
        Arc::new(Self {
            bot_name: bot_name.into(),
            store,
            isolation,
            checkpoints,
            localai,
            tools,
            kcats,
            observer,
            max_depth: DEFAULT_MAX_DEPTH,
            max_iterations: DEFAULT_MAX_ITERATIONS,
            budgets: Mutex::new(HashMap::new()),
        })
    }

    pub fn has_run(&self, run_id: &str) -> bool {
        let Ok(guard) = self.store.lock() else {
            return false;
        };
        guard
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM current_nodes WHERE id = ?1 AND type = 'WorkflowRun')",
                [run_id],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
    }

    /// Loads a declarative `Workflow` and its `State`s + `[:transitions_to]` edges from `subverse.db`.
    pub fn load_workflow_def(&self, workflow_id: &str) -> Result<WorkflowDef, String> {
        let guard = self
            .store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;

        let (wf_name, wf_props_raw): (String, String) = guard
            .connection()
            .query_row(
                "SELECT name, properties FROM current_nodes WHERE id = ?1 AND type = 'Workflow' LIMIT 1",
                [workflow_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(|e| format!("Workflow '{workflow_id}' not found in subverse.db: {e}"))?;
        let wf_props: Value = serde_json::from_str(&wf_props_raw).unwrap_or_else(|_| json!({}));
        let initial_state = wf_props
            .get("initial_state")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Workflow '{workflow_id}' missing initial_state"))?
            .to_string();

        let mut states = HashMap::new();
        {
            let mut stmt = guard
                .connection()
                .prepare(
                    "SELECT id, name, properties
                     FROM current_nodes
                     WHERE type = 'State' AND json_extract(properties, '$.workflow_id') = ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([workflow_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for (sid, sname, props_s) in rows.flatten() {
                let p: Value = serde_json::from_str(&props_s).unwrap_or_else(|_| json!({}));
                let action_type = p
                    .get("action_type")
                    .and_then(Value::as_str)
                    .unwrap_or("noop")
                    .to_string();
                let model_tier = p
                    .get("model")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned);
                states.insert(
                    sid.clone(),
                    StateDef {
                        id: sid,
                        name: sname,
                        action_type,
                        model_tier,
                    },
                );
            }
        }

        let mut transitions: HashMap<String, Vec<TransitionEdge>> = HashMap::new();
        {
            let mut stmt = guard
                .connection()
                .prepare(
                    "SELECT e.source_id, e.target_id, e.properties
                     FROM current_edges e
                     JOIN current_nodes s1 ON s1.id = e.source_id AND s1.type = 'State'
                     WHERE e.relation = 'transitions_to'
                       AND json_extract(s1.properties, '$.workflow_id') = ?1",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([workflow_id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for (src, dst, props_s) in rows.flatten() {
                let p: Value = serde_json::from_str(&props_s).unwrap_or_else(|_| json!({}));
                let cond = p
                    .get("condition")
                    .and_then(Value::as_str)
                    .unwrap_or("always")
                    .to_string();
                let prio = p.get("priority").and_then(Value::as_i64).unwrap_or(10);
                transitions.entry(src).or_default().push(TransitionEdge {
                    condition: cond,
                    priority: prio,
                    to_state: dst,
                });
            }
        }
        for list in transitions.values_mut() {
            list.sort_by_key(|t| t.priority);
        }

        Ok(WorkflowDef {
            id: workflow_id.to_string(),
            name: wf_name,
            initial_state,
            states,
            transitions,
        })
    }

    pub fn load_persona_prompt(&self, persona_id: &str) -> Option<String> {
        let guard = self.store.lock().ok()?;
        guard
            .connection()
            .query_row(
                "SELECT json_extract(properties, '$.system_prompt')
                 FROM current_nodes
                 WHERE id = ?1 AND type = 'AgentPersona'
                 LIMIT 1",
                [persona_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten()
    }

    pub fn load_scope_settings(&self, weave_id: &str, scope_id: &str) -> ScopeSettings {
        let default_eff = &self.localai.config().default_effort;
        let cfg_id = format!("scope_cfg:{weave_id}:{scope_id}");
        let Ok(guard) = self.store.lock() else {
            return ScopeSettings::default_for(weave_id, scope_id, default_eff);
        };
        let raw: Option<String> = guard
            .connection()
            .query_row(
                "SELECT json_extract(properties, '$.settings_json')
                 FROM current_nodes
                 WHERE id = ?1 AND type = 'AssistantScopeConfig'
                 LIMIT 1",
                [cfg_id.as_str()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten();
        raw.and_then(|s| serde_json::from_str::<ScopeSettings>(&s).ok())
            .unwrap_or_else(|| ScopeSettings::default_for(weave_id, scope_id, default_eff))
    }

    pub async fn save_scope_settings(&self, settings: &ScopeSettings) -> Result<(), String> {
        let cfg_id = format!("scope_cfg:{}:{}", settings.weave_id, settings.scope_id);
        let serialized = serde_json::to_string(settings).map_err(|e| e.to_string())?;
        self.checkpoints
            .write_records(vec![json!({
                "type": "AssistantScopeConfig",
                "id": cfg_id,
                "name": settings.scope_id,
                "weave_id": settings.weave_id,
                "scope_id": settings.scope_id,
                "settings_json": serialized,
                "updated_at_ms": now_ms(),
            })])
            .await
    }

    /// Starts and runs a new top-level turn `WorkflowRun` (`wf_assistant_turn`) to completion (or `waiting_input`).
    #[allow(clippy::too_many_arguments)]
    pub async fn start_turn(
        self: &Arc<Self>,
        weave_id: &str,
        scope_id: Option<&str>,
        trigger_item_id: &str,
        requester_root: Option<&str>,
        initial_messages: Vec<ChatMessage>,
    ) -> Result<WorkflowRunRecord, String> {
        let run_id = format!("run:{weave_id}:{trigger_item_id}");
        if let Some(existing) = self.load_run_record(&run_id)? {
            return Ok(existing);
        }
        let wf = self.load_workflow_def("wf_assistant_turn")?;
        let eff_scope = scope_id.unwrap_or(weave_id);
        let settings = self.load_scope_settings(weave_id, eff_scope);
        let ts = now_ms();

        let mut run = WorkflowRunRecord {
            id: run_id.clone(),
            workflow_id: wf.id.clone(),
            parent_run_id: None,
            root_run_id: run_id.clone(),
            spawned_by_call_id: None,
            depth: 0,
            max_depth: self.max_depth,
            goal: None,
            current_state: wf.initial_state.clone(),
            status: "running".to_string(),
            weave_id: weave_id.to_string(),
            scope_id: scope_id.map(ToOwned::to_owned),
            trigger_item_id: Some(trigger_item_id.to_string()),
            requester_root: requester_root.map(ToOwned::to_owned),
            agent_persona_id: settings.agent_persona_id.clone(),
            iteration: 0,
            max_iterations: self.max_iterations,
            search_count: 0,
            scrape_count: 0,
            messages: initial_messages,
            scratch: json!({}),
            pending_calls: Vec::new(),
            result_summary: None,
            thought_replace_key: Some(format!("thought_{trigger_item_id}")),
            reply_item_id: Some(format!("reply_{trigger_item_id}")),
            last_error: None,
            started_at_ms: ts,
            updated_at_ms: ts,
        };

        self.ensure_budget(&run, settings.research_mode);
        self.checkpoint_run(&run, true).await?;
        self.drive_run(&mut run).await?;
        self.budgets.lock().unwrap().remove(&run.root_run_id);
        Ok(run)
    }

    /// Resumes any `WorkflowRun`s left in `'running'` or `'waiting_subtasks'` at crash/shutdown time,
    /// processing deepest child sub-tasks first so parent `ToolCall`s pick up child summaries cleanly.
    pub async fn resume_incomplete_runs(self: &Arc<Self>) -> Result<usize, String> {
        let incomplete_ids: Vec<String> = {
            let guard = self
                .store
                .lock()
                .map_err(|_| "GraphStore mutex poisoned".to_string())?;
            let mut stmt = guard
                .connection()
                .prepare(
                    "SELECT id
                     FROM current_nodes
                     WHERE type = 'WorkflowRun'
                       AND json_extract(properties, '$.status') IN ('running', 'waiting_subtasks')
                     ORDER BY CAST(COALESCE(json_extract(properties, '$.depth'), 0) AS INTEGER) DESC,
                              CAST(COALESCE(json_extract(properties, '$.started_at_ms'), 0) AS INTEGER) ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            rows.flatten().collect()
        };

        let mut resumed = 0usize;
        for rid in incomplete_ids {
            let Some(mut run) = self.load_run_record(&rid)? else {
                continue;
            };
            if !matches!(run.status.as_str(), "running" | "waiting_subtasks") {
                continue;
            }
            let eff_scope = run.scope_id.as_deref().unwrap_or(&run.weave_id);
            let settings = self.load_scope_settings(&run.weave_id, eff_scope);
            self.ensure_budget(&run, settings.research_mode);
            self.drive_run(&mut run).await?;
            resumed += 1;
        }
        Ok(resumed)
    }

    /// Wakes a `WorkflowRun` paused in `waiting_input` when the user sends a follow-up message in that scope.
    pub async fn resume_waiting_input_in_scope(
        self: &Arc<Self>,
        weave_id: &str,
        scope_id: Option<&str>,
        user_reply: &str,
    ) -> Result<Option<WorkflowRunRecord>, String> {
        let target_scope = scope_id.unwrap_or("");
        let waiting_id: Option<String> = {
            let guard = self
                .store
                .lock()
                .map_err(|_| "GraphStore mutex poisoned".to_string())?;
            guard
                .connection()
                .query_row(
                    "SELECT id
                     FROM current_nodes
                     WHERE type = 'WorkflowRun'
                       AND json_extract(properties, '$.weave_id') = ?1
                       AND COALESCE(json_extract(properties, '$.scope_id'), '') = ?2
                       AND json_extract(properties, '$.status') = 'waiting_input'
                     ORDER BY CAST(COALESCE(json_extract(properties, '$.updated_at_ms'), 0) AS INTEGER) DESC
                     LIMIT 1",
                    params![weave_id, target_scope],
                    |r| r.get::<_, String>(0),
                )
                .ok()
        };
        let Some(rid) = waiting_id else {
            return Ok(None);
        };
        let Some(mut run) = self.load_run_record(&rid)? else {
            return Ok(None);
        };
        let wf = self.load_workflow_def(&run.workflow_id)?;
        run.messages.push(ChatMessage::user(user_reply.to_string()));
        run.status = "running".to_string();
        if let Some(next) = Self::pick_transition(&wf, &run.current_state, "resumed") {
            run.current_state = next;
        }
        let eff_scope = run.scope_id.as_deref().unwrap_or(&run.weave_id);
        let settings = self.load_scope_settings(&run.weave_id, eff_scope);
        self.ensure_budget(&run, settings.research_mode);
        self.checkpoint_run(&run, false).await?;
        self.drive_run(&mut run).await?;
        Ok(Some(run))
    }

    fn ensure_budget(&self, run: &WorkflowRunRecord, mode: ResearchMode) -> ResearchBudget {
        let mut map = self.budgets.lock().unwrap();
        map.entry(run.root_run_id.clone())
            .or_insert_with(|| ResearchBudget::new(mode, run.search_count, run.scrape_count))
            .clone()
    }

    fn pick_transition(wf: &WorkflowDef, from_state: &str, outcome_cond: &str) -> Option<String> {
        let edges = wf.transitions.get(from_state)?;
        edges
            .iter()
            .find(|e| e.condition == outcome_cond || e.condition == "always")
            .map(|e| e.to_state.clone())
    }

    fn drive_run<'a>(
        self: &'a Arc<Self>,
        run: &'a mut WorkflowRunRecord,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>> {
        Box::pin(async move {
            let wf = self.load_workflow_def(&run.workflow_id)?;

            loop {
                let Some(state_def) = wf.states.get(&run.current_state).cloned() else {
                    run.status = "failed".to_string();
                    run.last_error =
                        Some(format!("Unknown workflow state '{}'", run.current_state));
                    self.checkpoint_run(run, false).await?;
                    return Err(run.last_error.clone().unwrap());
                };

                let step_index = run.iteration;
                let step_id = format!("{}:step:{}:{}", run.id, step_index, state_def.id);
                let step_t0 = now_ms();

                let step_res = self.execute_state(&wf, &state_def, run, &step_id).await;
                let (searches, scrapes) = {
                    let eff_scope = run.scope_id.as_deref().unwrap_or(&run.weave_id);
                    let settings = self.load_scope_settings(&run.weave_id, eff_scope);
                    self.ensure_budget(run, settings.research_mode).snapshot()
                };
                run.search_count = searches;
                run.scrape_count = scrapes;
                run.updated_at_ms = now_ms();

                match step_res {
                    Ok(StepDirective::Transition(cond, reasoning, summary)) => {
                        self.checkpoint_step(
                            &step_id,
                            &run.id,
                            &state_def.id,
                            step_index,
                            "completed",
                            reasoning.as_deref(),
                            summary.as_deref(),
                            step_t0,
                        )
                        .await?;

                        if let Some(next_state) =
                            Self::pick_transition(&wf, &run.current_state, &cond)
                        {
                            run.current_state = next_state;
                            run.status = "running".to_string();
                            self.checkpoint_run(run, false).await?;
                        } else {
                            // No outgoing transition => terminal state
                            run.status = "completed".to_string();
                            self.checkpoint_run(run, false).await?;
                            return Ok(());
                        }
                    }
                    Ok(StepDirective::PauseWaitingInput) => {
                        run.status = "waiting_input".to_string();
                        self.checkpoint_step(
                            &step_id,
                            &run.id,
                            &state_def.id,
                            step_index,
                            "completed",
                            None,
                            Some("waiting_input"),
                            step_t0,
                        )
                        .await?;
                        self.checkpoint_run(run, false).await?;
                        return Ok(());
                    }
                    Ok(StepDirective::Complete(final_text)) => {
                        run.status = "completed".to_string();
                        run.result_summary = Some(final_text);
                        self.checkpoint_step(
                            &step_id,
                            &run.id,
                            &state_def.id,
                            step_index,
                            "completed",
                            None,
                            run.result_summary.as_deref(),
                            step_t0,
                        )
                        .await?;
                        self.checkpoint_run(run, false).await?;
                        return Ok(());
                    }
                    Err(err) => {
                        run.status = "failed".to_string();
                        run.last_error = Some(err.clone());
                        let _ = self
                            .checkpoint_step(
                                &step_id,
                                &run.id,
                                &state_def.id,
                                step_index,
                                "failed",
                                None,
                                Some(&err),
                                step_t0,
                            )
                            .await;
                        let _ = self.checkpoint_run(run, false).await;
                        if run.depth == 0 {
                            self.observer.on_turn_error(run, &err).await;
                        }
                        return Err(err);
                    }
                }
            }
        })
    }

    async fn execute_state(
        self: &Arc<Self>,
        _wf: &WorkflowDef,
        state: &StateDef,
        run: &mut WorkflowRunRecord,
        step_id: &str,
    ) -> Result<StepDirective, String> {
        let eff_scope = run.scope_id.as_deref().unwrap_or(&run.weave_id).to_string();
        let settings = self.load_scope_settings(&run.weave_id, &eff_scope);
        let scope_key = weave_scope_key(&run.weave_id);

        match state.action_type.as_str() {
            "ingest_context" => {
                let _ = self.isolation.refresh_weave_grants(&run.weave_id);
                // Fast pre-grounding against shared streams in `scope:<weave_id>` (<5ms SQLite FTS + SA)
                if let Some(last_user) = run
                    .messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "user")
                    .map(ChatMessage::text_content)
                {
                    if let Ok(grounding) =
                        ground_query_scoped(&self.store, &scope_key, &last_user)
                    {
                        if !grounding.data_anchors.is_empty() {
                            run.scratch["initial_grounding"] =
                                Value::String(grounding.formatted_context);
                        }
                    }
                }
                Ok(StepDirective::Transition(
                    "always".to_string(),
                    None,
                    Some("ingested".to_string()),
                ))
            }

            "llm_reason" => {
                let mode_round_cap: u32 = match settings.research_mode {
                    ResearchMode::Standard => 3,
                    ResearchMode::Deep => 5,
                };
                let effective_cap = run.max_iterations.min(mode_round_cap);
                if run.iteration >= effective_cap {
                    // Tool-round cap reached: hand off to large model for final synthesis with tools disabled
                    let final_ans = self
                        .synthesize_final_answer(
                            run,
                            &settings,
                            Some("Research budget reached. Synthesize the best complete, well-cited answer from the findings gathered so far, noting clearly if anything remained unverified."),
                        )
                        .await?;
                    run.messages.push(ChatMessage::assistant(final_ans.clone(), &[]));
                    run.result_summary = Some(final_ans);
                    return Ok(StepDirective::Transition(
                        "ready".to_string(),
                        None,
                        Some("max_iterations_synthesized".to_string()),
                    ));
                }

                let visible_streams = self
                    .isolation
                    .list_visible_streams(&run.weave_id)
                    .unwrap_or_default();
                let persona_prompt = self.load_persona_prompt(&run.agent_persona_id);
                let mut sys_prompt = build_system_prompt(
                    &self.bot_name,
                    persona_prompt.as_deref(),
                    settings.research_mode,
                    &visible_streams,
                    run.depth > 0,
                );
                if let Some(g_ctx) = run
                    .scratch
                    .get("initial_grounding")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    sys_prompt.push_str("\n\n## Pre-Activated Graph Entities in Scope\n");
                    let mut chars = g_ctx.chars();
                    let kept: String = chars.by_ref().take(4_000).collect();
                    sys_prompt.push_str(&kept);
                    if chars.next().is_some() {
                        sys_prompt.push_str("\n…[additional graph entities available via ask_graph]");
                    }
                }

                // Use the fast `small` tier (`--small-model` or `--model` with `reasoning_effort: none`)
                // for tool-calling iterations so multi-step search/scrape loops stay fast and compact.
                let (model, effort) = self.localai.resolve_tier(
                    Some("small"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let (large_model, _) = self.localai.resolve_tier(
                    Some("large"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let has_distinct_small = model != large_model;
                let tool_specs = self.tools.specs_for_depth(run.depth, run.max_depth);

                let build_req_msgs = |sys: &str, msgs: &[ChatMessage]| {
                    let mut out = Vec::with_capacity(msgs.len() + 1);
                    out.push(ChatMessage::system(sys.to_string()));
                    out.extend(msgs.iter().cloned());
                    out
                };

                let first_try = self
                    .localai
                    .complete(CompletionRequest {
                        model: Some(model.clone()),
                        messages: build_req_msgs(&sys_prompt, &run.messages),
                        tools: tool_specs.clone(),
                        temperature: 0.1,
                        max_tokens: None,
                        reasoning_effort: effort.clone(),
                    })
                    .await;

                let completion = match first_try {
                    Ok(c) => c,
                    Err(e) => {
                        let err_s = e.to_string();
                        if is_context_overflow_error(&err_s)
                            && compact_messages_for_context_overflow(&mut run.messages, 1_400)
                        {
                            match self
                                .localai
                                .complete(CompletionRequest {
                                    model: Some(model.clone()),
                                    messages: build_req_msgs(&sys_prompt, &run.messages),
                                    tools: tool_specs.clone(),
                                    temperature: 0.1,
                                    max_tokens: None,
                                    reasoning_effort: effort.clone(),
                                })
                                .await
                            {
                                Ok(c) => c,
                                Err(e2) => {
                                    let err_s2 = e2.to_string();
                                    if is_context_overflow_error(&err_s2)
                                        && compact_messages_for_context_overflow(&mut run.messages, 800)
                                    {
                                        self.localai
                                            .complete(CompletionRequest {
                                                model: Some(model.clone()),
                                                messages: build_req_msgs(&sys_prompt, &run.messages),
                                                tools: tool_specs,
                                                temperature: 0.1,
                                                max_tokens: None,
                                                reasoning_effort: effort,
                                            })
                                            .await
                                            .map_err(|e3| e3.to_string())?
                                    } else {
                                        return Err(err_s2);
                                    }
                                }
                            }
                        } else {
                            return Err(err_s);
                        }
                    }
                };

                run.iteration += 1;

                if !completion.reasoning.is_empty() && run.depth == 0 {
                    self.observer.on_thought(run, &completion.reasoning).await;
                }

                if !completion.tool_calls.is_empty() {
                    if !completion.content.is_empty() && run.depth == 0 {
                        self.observer.on_thought(run, &completion.content).await;
                    }
                    run.messages.push(ChatMessage::assistant(
                        completion.content.clone(),
                        &completion.tool_calls,
                    ));
                    run.pending_calls = completion.tool_calls.clone();
                    Ok(StepDirective::Transition(
                        "needs_tools".to_string(),
                        Some(completion.reasoning),
                        Some(format!("{} tool call(s)", completion.tool_calls.len())),
                    ))
                } else {
                    let used_tools = run.messages.iter().any(|m| m.role == "tool");
                    // When a dedicated small model was used for tool gathering (or returned empty),
                    // hand off the gathered context to the large model for a single clean synthesis pass.
                    if has_distinct_small && (used_tools || completion.content.trim().is_empty()) {
                        let final_ans = self
                            .synthesize_final_answer(run, &settings, None)
                            .await?;
                        run.messages.push(ChatMessage::assistant(final_ans.clone(), &[]));
                        run.result_summary = Some(final_ans.clone());
                        return Ok(StepDirective::Transition(
                            "ready".to_string(),
                            Some(completion.reasoning),
                            Some(summarize_line(&final_ans, 120)),
                        ));
                    }

                    let mut answer = completion.content;
                    let mut was_truncated = completion.finish_reason.as_deref() == Some("length");

                    if was_truncated || answer.trim().is_empty() {
                        // Free prompt headroom on 8k-context LocalAI models before continuing/recovering
                        compact_messages_for_context_overflow(&mut run.messages, 1_000);
                        let max_attempts = if answer.trim().is_empty() { 1 } else { 2 };
                        for _ in 0..max_attempts {
                            let mut cont_msgs = build_req_msgs(&sys_prompt, &run.messages);
                            if answer.trim().is_empty() {
                                cont_msgs.push(ChatMessage::user(
                                    "Write the complete, concise final answer directly based on the conversation and gathered tool findings.".to_string(),
                                ));
                            } else {
                                cont_msgs.push(ChatMessage::assistant(answer.clone(), &[]));
                                cont_msgs.push(ChatMessage::user(
                                    "Your previous response was cut off at the token limit. Continue seamlessly from the exact point where you stopped without repeating earlier text.".to_string(),
                                ));
                            }
                            match self
                                .localai
                                .complete(CompletionRequest {
                                    model: Some(large_model.clone()),
                                    messages: cont_msgs,
                                    tools: Vec::new(),
                                    temperature: 0.1,
                                    max_tokens: None,
                                    reasoning_effort: Some("none".to_string()),
                                })
                                .await
                            {
                                Ok(cont) => {
                                    let chunk = cont.content.trim();
                                    if !chunk.is_empty() {
                                        if answer.trim().is_empty() {
                                            answer = chunk.to_string();
                                        } else {
                                            let needs_space = !answer.ends_with(char::is_whitespace)
                                                && !chunk.starts_with(|c: char| {
                                                    c.is_whitespace()
                                                        || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')
                                                });
                                            if needs_space {
                                                answer.push(' ');
                                            }
                                            answer.push_str(chunk);
                                        }
                                    }
                                    was_truncated = cont.finish_reason.as_deref() == Some("length");
                                    if !was_truncated && !answer.trim().is_empty() {
                                        break;
                                    }
                                }
                                Err(_) => break,
                            }
                        }
                    }

                    if answer.trim().is_empty() {
                        answer = fallback_answer_from_context(run, &completion.reasoning);
                    } else if was_truncated {
                        answer.push_str("\n\n*(Note: response reached the model's context/token limit.)*");
                    }

                    run.messages.push(ChatMessage::assistant(answer.clone(), &[]));
                    run.result_summary = Some(answer.clone());
                    Ok(StepDirective::Transition(
                        "ready".to_string(),
                        Some(completion.reasoning),
                        Some(summarize_line(&answer, 120)),
                    ))
                }
            }

            "tool_execute" => {
                let calls = run.pending_calls.clone();
                if calls.is_empty() {
                    return Ok(StepDirective::Transition(
                        "always".to_string(),
                        None,
                        Some("no_pending_calls".to_string()),
                    ));
                }

                // Load any already-checkpointed ToolCall records for this run & step (crash-recovery reuse!)
                let existing_records = self.load_tool_calls_for_run(&run.id)?;
                let mut by_call_id: HashMap<String, ToolCallRecord> = existing_records
                    .into_iter()
                    .map(|r| (r.call_id.clone(), r))
                    .collect();

                let mut to_execute: Vec<ToolCallRecord> = Vec::new();
                for (idx, call) in calls.iter().enumerate() {
                    if let Some(done) = by_call_id.get(&call.id) {
                        if matches!(done.status.as_str(), "ok" | "error") {
                            continue;
                        }
                    }
                    let tc_rec = by_call_id.get(&call.id).cloned().unwrap_or_else(|| {
                        let tc_id = format!("{}:tc:{}:{}", run.id, run.iteration, idx);
                        let rep_key = format!("tool_{}_{}_{}", run.id.replace(':', "_"), run.iteration, idx);
                        ToolCallRecord {
                            id: tc_id,
                            run_id: run.id.clone(),
                            step_id: step_id.to_string(),
                            call_id: call.id.clone(),
                            tool_name: call.name.clone(),
                            args: call.arguments.clone(),
                            status: "running".to_string(),
                            child_run_id: None,
                            result: None,
                            error: None,
                            replace_key: rep_key,
                            started_at_ms: now_ms(),
                            finished_at_ms: None,
                        }
                    });
                    self.checkpoint_tool_call(&tc_rec).await?;
                    if run.depth == 0 {
                        self.observer.on_tool_start(run, &tc_rec).await;
                    }
                    to_execute.push(tc_rec);
                }

                let budget = self.ensure_budget(run, settings.research_mode);
                let exec_ctx = ToolExecContext {
                    run_id: run.id.clone(),
                    root_run_id: run.root_run_id.clone(),
                    depth: run.depth,
                    max_depth: run.max_depth,
                    weave_id: run.weave_id.clone(),
                    scope_id: run.scope_id.clone(),
                    scope_key: scope_key.clone(),
                    scope_model: settings.model.clone(),
                    scope_effort: Some(settings.effort.clone()),
                    budget,
                    store: self.store.clone(),
                    isolation: self.isolation.clone(),
                    localai: self.localai.clone(),
                    kcats: self.kcats.clone(),
                    subtask_executor: Some(Arc::new(EngineSubtaskHandle(Arc::downgrade(self)))),
                };

                // Execute all pending tools in parallel via Tokio JoinSet!
                let mut join_set = JoinSet::new();
                for mut tc in to_execute {
                    let tool_opt = self.tools.get(&tc.tool_name);
                    let ctx_cloned = exec_ctx.clone();
                    join_set.spawn(async move {
                        let outcome = match tool_opt {
                            Some(tool) => {
                                tool.call(&ctx_cloned, &tc.call_id, tc.args.clone()).await
                            }
                            None => Err(format!("Unknown tool '{}'", tc.tool_name)),
                        };
                        match outcome {
                            Ok(out) => {
                                tc.status = "ok".to_string();
                                tc.child_run_id = out.child_run_id.clone();
                                tc.result = Some(out);
                            }
                            Err(err) => {
                                tc.status = "error".to_string();
                                tc.error = Some(err);
                            }
                        }
                        tc.finished_at_ms = Some(now_ms());
                        tc
                    });
                }

                while let Some(joined) = join_set.join_next().await {
                    let finished_tc =
                        joined.map_err(|e| format!("parallel tool task panicked: {e}"))?;
                    self.checkpoint_tool_call(&finished_tc).await?;
                    if run.depth == 0 {
                        self.observer.on_tool_finish(run, &finished_tc).await;
                        if let Some(ref res) = finished_tc.result {
                            if let Some(ref new_topic) = res.topic_change {
                                if let Some(new_scope_id) =
                                    self.observer.on_topic_change(run, new_topic).await
                                {
                                    run.scope_id = Some(new_scope_id);
                                }
                            }
                        }
                    }
                    by_call_id.insert(finished_tc.call_id.clone(), finished_tc);
                }

                // Append tool outputs in deterministic call order matching `assistant.tool_calls`
                for call in &calls {
                    if let Some(rec) = by_call_id.get(&call.id) {
                        let body = if let Some(ref out) = rec.result {
                            out.content.clone()
                        } else {
                            format!(
                                "Tool Error: {}",
                                rec.error.as_deref().unwrap_or("unknown tool failure")
                            )
                        };
                        // Avoid duplicating if resumed after partial append
                        let already_appended = run.messages.iter().any(|m| {
                            m.role == "tool" && m.tool_call_id.as_deref() == Some(&call.id)
                        });
                        if !already_appended {
                            run.messages
                                .push(ChatMessage::tool_result(&call.id, &call.name, body));
                        }
                    }
                }
                run.pending_calls.clear();

                let total_chars: usize = run.messages.iter().map(|m| m.text_content().len()).sum();
                let cond = if total_chars > CONTEXT_FOLD_CHAR_THRESHOLD {
                    "needs_fold"
                } else {
                    "always"
                };
                Ok(StepDirective::Transition(
                    cond.to_string(),
                    None,
                    Some(format!("completed {} tool(s)", calls.len())),
                ))
            }

            "context_fold" => {
                // Compacts verbose tool outputs (>1,600 chars) in parallel via fast `small` model while keeping citations verbatim
                let (small_model, _) = self.localai.resolve_tier(
                    Some("small"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let total_chars: usize = run.messages.iter().map(|m| m.text_content().len()).sum();
                let fold_end = if total_chars > CONTEXT_FOLD_CHAR_THRESHOLD {
                    run.messages.len()
                } else {
                    run.messages.len().saturating_sub(4)
                };
                let mut join_set = JoinSet::new();
                for idx in 0..fold_end {
                    if run.messages[idx].role != "tool" {
                        continue;
                    }
                    let text = run.messages[idx].text_content();
                    if text.len() <= 1_600 {
                        continue;
                    }
                    let clipped: String = text.chars().take(10_000).collect();
                    let client = self.localai.clone();
                    let sm = small_model.clone();
                    join_set.spawn(async move {
                        let res = client
                            .complete(CompletionRequest {
                                model: Some(sm),
                                messages: vec![
                                    ChatMessage::system(
                                        "Extract all concrete facts, dates, numbers, entity names, and exact source URLs from this tool output into compact bullet points. Preserve every URL verbatim.",
                                    ),
                                    ChatMessage::user(clipped),
                                ],
                                tools: Vec::new(),
                                temperature: 0.0,
                                max_tokens: Some(600),
                                reasoning_effort: Some("none".to_string()),
                            })
                            .await;
                        (idx, text, res)
                    });
                }
                while let Some(joined) = join_set.join_next().await {
                    if let Ok((idx, orig_text, res)) = joined {
                        if let Ok(folded) = res {
                            if !folded.content.trim().is_empty() {
                                run.messages[idx].content = Some(Value::String(format!(
                                    "[Folded Notes]\n{}",
                                    folded.content.trim()
                                )));
                                continue;
                            }
                        }
                        let kept: String = orig_text.chars().take(1_400).collect();
                        run.messages[idx].content = Some(Value::String(format!(
                            "{kept}\n\n…[condensed to fit context window]"
                        )));
                    }
                }
                Ok(StepDirective::Transition(
                    "always".to_string(),
                    None,
                    Some("folded".to_string()),
                ))
            }

            "join_subtasks" => Ok(StepDirective::Transition(
                "always".to_string(),
                None,
                Some("subtasks_joined".to_string()),
            )),

            "wait_user_input" => Ok(StepDirective::PauseWaitingInput),

            "deliver_reply" => {
                let final_md = run
                    .result_summary
                    .clone()
                    .unwrap_or_else(|| "Done.".to_string());
                self.observer.on_final_reply(run, &final_md).await;
                Ok(StepDirective::Complete(final_md))
            }

            "deliver_subtask" => {
                let summary = run
                    .result_summary
                    .clone()
                    .unwrap_or_else(|| "Sub-task completed.".to_string());
                Ok(StepDirective::Complete(summary))
            }

            // --- `wf_graph_query` dedicated states ---
            "graph_ground" => {
                let question = run
                    .goal
                    .clone()
                    .unwrap_or_else(|| run.messages.last().map(ChatMessage::text_content).unwrap_or_default());
                let grounding = ground_query_scoped(&self.store, &scope_key, &question)?;
                let (small_model, _) = self.localai.resolve_tier(
                    Some("small"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                if let Some(short) =
                    try_short_circuit(&self.localai, &small_model, &question, &grounding).await?
                {
                    run.result_summary = Some(short);
                    return Ok(StepDirective::Transition(
                        "short_circuit".to_string(),
                        None,
                        Some("short_circuit_hit".to_string()),
                    ));
                }
                run.scratch["grounding"] =
                    serde_json::to_value(&grounding).map_err(|e| e.to_string())?;
                Ok(StepDirective::Transition(
                    "need_cypher".to_string(),
                    None,
                    Some(format!("{} anchors", grounding.data_anchors.len())),
                ))
            }

            "schema_discover" => {
                let question = run.goal.clone().unwrap_or_default();
                let grounding: GroundingReport = run
                    .scratch
                    .get("grounding")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or_default();
                let (small_model, _) = self.localai.resolve_tier(
                    Some("small"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let guide = discover_schema_guide(
                    &self.store,
                    &self.localai,
                    &small_model,
                    &question,
                    &grounding,
                    3,
                )
                .await?;
                run.scratch["schema_guide"] = Value::String(guide);
                Ok(StepDirective::Transition(
                    "always".to_string(),
                    None,
                    Some("schema_discovered".to_string()),
                ))
            }

            "cypher_generate_and_exec" => {
                let question = run.goal.clone().unwrap_or_default();
                let grounding: GroundingReport = run
                    .scratch
                    .get("grounding")
                    .cloned()
                    .and_then(|v| serde_json::from_value(v).ok())
                    .unwrap_or_default();
                let guide = run
                    .scratch
                    .get("schema_guide")
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let (large_model, effort) = self.localai.resolve_tier(
                    Some("large"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let (small_model, _) = self.localai.resolve_tier(
                    Some("small"),
                    settings.model.as_deref(),
                    Some(&settings.effort),
                );
                let ans = generate_exec_and_synthesize_cypher(
                    &self.store,
                    &self.localai,
                    &large_model,
                    &small_model,
                    effort.as_deref(),
                    &scope_key,
                    &question,
                    &grounding,
                    guide,
                )
                .await?;
                run.result_summary = Some(ans);
                Ok(StepDirective::Transition(
                    "always".to_string(),
                    None,
                    Some("cypher_synthesized".to_string()),
                ))
            }

            other => Err(format!("Unsupported workflow State.action_type '{other}'")),
        }
    }

    async fn synthesize_final_answer(
        &self,
        run: &mut WorkflowRunRecord,
        settings: &ScopeSettings,
        closing_instruction: Option<&str>,
    ) -> Result<String, String> {
        let visible_streams = self
            .isolation
            .list_visible_streams(&run.weave_id)
            .unwrap_or_default();
        let persona_prompt = self.load_persona_prompt(&run.agent_persona_id);
        let sys_prompt = build_system_prompt(
            &self.bot_name,
            persona_prompt.as_deref(),
            settings.research_mode,
            &visible_streams,
            run.depth > 0,
        );

        let total_chars: usize = run.messages.iter().map(|m| m.text_content().len()).sum();
        if total_chars > CONTEXT_FOLD_CHAR_THRESHOLD {
            compact_messages_for_context_overflow(&mut run.messages, 1_400);
        }

        let build_synth_msgs = |sys: &str, history: &[ChatMessage], closing: Option<&str>| {
            let mut msgs = Vec::with_capacity(history.len() + 2);
            msgs.push(ChatMessage::system(sys.to_string()));
            msgs.extend(history.iter().cloned());
            if let Some(instr) = closing {
                msgs.push(ChatMessage::user(instr.to_string()));
            }
            msgs
        };

        let (model, effort) = self.localai.resolve_tier(
            Some("large"),
            settings.model.as_deref(),
            Some(&settings.effort),
        );

        let mut msgs = build_synth_msgs(&sys_prompt, &run.messages, closing_instruction);
        let out = match self
            .localai
            .complete(CompletionRequest {
                model: Some(model.clone()),
                messages: msgs.clone(),
                tools: Vec::new(),
                temperature: 0.1,
                max_tokens: None,
                reasoning_effort: effort.clone(),
            })
            .await
        {
            Ok(c) => c,
            Err(e) => {
                let err_s = e.to_string();
                if is_context_overflow_error(&err_s)
                    && compact_messages_for_context_overflow(&mut msgs, 1_000)
                {
                    match self
                        .localai
                        .complete(CompletionRequest {
                            model: Some(model.clone()),
                            messages: msgs.clone(),
                            tools: Vec::new(),
                            temperature: 0.1,
                            max_tokens: None,
                            reasoning_effort: effort.clone(),
                        })
                        .await
                    {
                        Ok(c) => c,
                        Err(e2) => {
                            let err_s2 = e2.to_string();
                            if is_context_overflow_error(&err_s2)
                                && compact_messages_for_context_overflow(&mut msgs, 600)
                            {
                                self.localai
                                    .complete(CompletionRequest {
                                        model: Some(model.clone()),
                                        messages: msgs.clone(),
                                        tools: Vec::new(),
                                        temperature: 0.1,
                                        max_tokens: None,
                                        reasoning_effort: Some("none".to_string()),
                                    })
                                    .await
                                    .map_err(|e3| e3.to_string())?
                            } else {
                                return Err(err_s2);
                            }
                        }
                    }
                } else {
                    return Err(err_s);
                }
            }
        };

        let mut answer = out.content;
        let mut was_truncated = out.finish_reason.as_deref() == Some("length");

        if was_truncated || answer.trim().is_empty() {
            compact_messages_for_context_overflow(&mut msgs, 800);
            let max_attempts = if answer.trim().is_empty() { 1 } else { 2 };
            for _ in 0..max_attempts {
                let mut cont_msgs = msgs.clone();
                if answer.trim().is_empty() {
                    cont_msgs.push(ChatMessage::user(
                        "Write the complete, concise final answer directly based on the gathered findings.".to_string(),
                    ));
                } else {
                    cont_msgs.push(ChatMessage::assistant(answer.clone(), &[]));
                    cont_msgs.push(ChatMessage::user(
                        "Your previous response was cut off at the token limit. Continue seamlessly from the exact point where you stopped without repeating earlier text.".to_string(),
                    ));
                }
                match self
                    .localai
                    .complete(CompletionRequest {
                        model: Some(model.clone()),
                        messages: cont_msgs,
                        tools: Vec::new(),
                        temperature: 0.1,
                        max_tokens: None,
                        reasoning_effort: Some("none".to_string()),
                    })
                    .await
                {
                    Ok(cont) => {
                        let chunk = cont.content.trim();
                        if !chunk.is_empty() {
                            if answer.trim().is_empty() {
                                answer = chunk.to_string();
                            } else {
                                let needs_space = !answer.ends_with(char::is_whitespace)
                                    && !chunk.starts_with(|c: char| {
                                        c.is_whitespace()
                                            || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']')
                                    });
                                if needs_space {
                                    answer.push(' ');
                                }
                                answer.push_str(chunk);
                            }
                        }
                        was_truncated = cont.finish_reason.as_deref() == Some("length");
                        if !was_truncated && !answer.trim().is_empty() {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
        }

        if answer.trim().is_empty() {
            Ok(fallback_answer_from_context(run, &out.reasoning))
        } else {
            if was_truncated {
                answer.push_str("\n\n*(Note: response reached the model's context/token limit.)*");
            }
            Ok(answer)
        }
    }

    // -----------------------------------------------------------------------
    // Checkpoint read/write helpers
    // -----------------------------------------------------------------------

    async fn checkpoint_run(&self, run: &WorkflowRunRecord, include_static_edges: bool) -> Result<(), String> {
        let messages_s = serde_json::to_string(&run.messages).map_err(|e| e.to_string())?;
        let pending_s = serde_json::to_string(&run.pending_calls).map_err(|e| e.to_string())?;
        let scratch_s = serde_json::to_string(&run.scratch).map_err(|e| e.to_string())?;

        let mut records = vec![
            json!({
                "type": "WorkflowRun",
                "id": run.id,
                "name": run.goal.as_deref().unwrap_or(&run.workflow_id),
                "workflow_id": run.workflow_id,
                "parent_run_id": run.parent_run_id,
                "root_run_id": run.root_run_id,
                "spawned_by_call_id": run.spawned_by_call_id,
                "depth": run.depth,
                "max_depth": run.max_depth,
                "goal": run.goal,
                "current_state": run.current_state,
                "status": run.status,
                "weave_id": run.weave_id,
                "scope_id": run.scope_id,
                "trigger_item_id": run.trigger_item_id,
                "requester_root": run.requester_root,
                "agent_persona_id": run.agent_persona_id,
                "iteration": run.iteration,
                "max_iterations": run.max_iterations,
                "search_count": run.search_count,
                "scrape_count": run.scrape_count,
                "messages_json": messages_s,
                "pending_calls_json": pending_s,
                "scratch_json": scratch_s,
                "result_summary": run.result_summary,
                "thought_replace_key": run.thought_replace_key,
                "reply_item_id": run.reply_item_id,
                "last_error": run.last_error,
                "started_at_ms": run.started_at_ms,
                "updated_at_ms": run.updated_at_ms,
            }),
            // Single mutable `in_state` edge keyed by `edge_id` so it updates in place on state transitions
            json!({
                "edge_id": format!("{}:in_state", run.id),
                "source": run.id,
                "relation": "in_state",
                "target": run.current_state,
            }),
        ];

        if include_static_edges {
            records.push(json!({
                "edge_id": format!("{}:instance_of", run.id),
                "source": run.id,
                "relation": "instance_of",
                "target": run.workflow_id,
            }));
            if let Some(ref parent_id) = run.parent_run_id {
                records.push(json!({
                    "edge_id": format!("{}:part_of:{parent_id}", run.id),
                    "source": run.id,
                    "relation": "part_of",
                    "target": parent_id,
                }));
            }
        }

        self.checkpoints.write_records(records).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn checkpoint_step(
        &self,
        step_id: &str,
        run_id: &str,
        state_id: &str,
        step_index: u32,
        status: &str,
        reasoning: Option<&str>,
        output_summary: Option<&str>,
        started_at_ms: i64,
    ) -> Result<(), String> {
        let finished = now_ms();
        let dur = (finished - started_at_ms).max(0);
        self.checkpoints
            .write_records(vec![
                json!({
                    "type": "WorkflowStep",
                    "id": step_id,
                    "name": format!("{state_id}#{step_index}"),
                    "run_id": run_id,
                    "state_id": state_id,
                    "step_index": step_index,
                    "status": status,
                    "reasoning_text": reasoning,
                    "output_summary": output_summary,
                    "duration_ms": dur,
                    "started_at_ms": started_at_ms,
                    "finished_at_ms": finished,
                }),
                json!({
                    "edge_id": format!("{step_id}:part_of:{run_id}"),
                    "source": step_id,
                    "relation": "part_of",
                    "target": run_id,
                }),
            ])
            .await
    }

    async fn checkpoint_tool_call(&self, tc: &ToolCallRecord) -> Result<(), String> {
        let args_s = serde_json::to_string(&tc.args).map_err(|e| e.to_string())?;
        let res_s = serde_json::to_string(&json!({
            "result": tc.result,
            "error": tc.error,
        }))
        .map_err(|e| e.to_string())?;

        let mut records = vec![
            json!({
                "type": "ToolCall",
                "id": tc.id,
                "name": tc.tool_name,
                "run_id": tc.run_id,
                "step_id": tc.step_id,
                "call_id": tc.call_id,
                "tool_name": tc.tool_name,
                "args_json": args_s,
                "status": tc.status,
                "child_run_id": tc.child_run_id,
                "result_json": res_s,
                "replace_key": tc.replace_key,
                "started_at_ms": tc.started_at_ms,
                "finished_at_ms": tc.finished_at_ms,
            }),
            json!({
                "edge_id": format!("{}:part_of:{}", tc.id, tc.run_id),
                "source": tc.id,
                "relation": "part_of",
                "target": tc.run_id,
            }),
        ];
        if let Some(ref child_id) = tc.child_run_id {
            records.push(json!({
                "edge_id": format!("{}:spawned_subtask:{child_id}", tc.id),
                "source": tc.id,
                "relation": "spawned_subtask",
                "target": child_id,
            }));
        }
        self.checkpoints.write_records(records).await
    }

    pub fn load_run_record(&self, run_id: &str) -> Result<Option<WorkflowRunRecord>, String> {
        let guard = self
            .store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;
        let raw_props: Option<String> = guard
            .connection()
            .query_row(
                "SELECT properties FROM current_nodes WHERE id = ?1 AND type = 'WorkflowRun' LIMIT 1",
                [run_id],
                |r| r.get::<_, String>(0),
            )
            .ok();
        let Some(props_s) = raw_props else {
            return Ok(None);
        };
        let p: Value = serde_json::from_str(&props_s).map_err(|e| e.to_string())?;
        let messages: Vec<ChatMessage> = p
            .get("messages_json")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let pending_calls: Vec<ParsedToolCall> = p
            .get("pending_calls_json")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        let scratch: Value = p
            .get("scratch_json")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_else(|| json!({}));

        Ok(Some(WorkflowRunRecord {
            id: run_id.to_string(),
            workflow_id: p["workflow_id"].as_str().unwrap_or("wf_assistant_turn").to_string(),
            parent_run_id: p.get("parent_run_id").and_then(Value::as_str).map(ToOwned::to_owned),
            root_run_id: p["root_run_id"].as_str().unwrap_or(run_id).to_string(),
            spawned_by_call_id: p.get("spawned_by_call_id").and_then(Value::as_str).map(ToOwned::to_owned),
            depth: p.get("depth").and_then(Value::as_u64).unwrap_or(0) as u32,
            max_depth: p
                .get("max_depth")
                .and_then(Value::as_u64)
                .unwrap_or(self.max_depth as u64) as u32,
            goal: p.get("goal").and_then(Value::as_str).map(ToOwned::to_owned),
            current_state: p["current_state"].as_str().unwrap_or("").to_string(),
            status: p["status"].as_str().unwrap_or("running").to_string(),
            weave_id: p["weave_id"].as_str().unwrap_or("").to_string(),
            scope_id: p.get("scope_id").and_then(Value::as_str).map(ToOwned::to_owned),
            trigger_item_id: p.get("trigger_item_id").and_then(Value::as_str).map(ToOwned::to_owned),
            requester_root: p.get("requester_root").and_then(Value::as_str).map(ToOwned::to_owned),
            agent_persona_id: p
                .get("agent_persona_id")
                .and_then(Value::as_str)
                .unwrap_or("persona_executive_assistant")
                .to_string(),
            iteration: p.get("iteration").and_then(Value::as_u64).unwrap_or(0) as u32,
            max_iterations: p
                .get("max_iterations")
                .and_then(Value::as_u64)
                .unwrap_or(self.max_iterations as u64) as u32,
            search_count: p.get("search_count").and_then(Value::as_u64).unwrap_or(0) as u32,
            scrape_count: p.get("scrape_count").and_then(Value::as_u64).unwrap_or(0) as u32,
            messages,
            scratch,
            pending_calls,
            result_summary: p.get("result_summary").and_then(Value::as_str).map(ToOwned::to_owned),
            thought_replace_key: p
                .get("thought_replace_key")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            reply_item_id: p
                .get("reply_item_id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            last_error: p.get("last_error").and_then(Value::as_str).map(ToOwned::to_owned),
            started_at_ms: p.get("started_at_ms").and_then(Value::as_i64).unwrap_or(0),
            updated_at_ms: p.get("updated_at_ms").and_then(Value::as_i64).unwrap_or(0),
        }))
    }

    pub fn load_tool_calls_for_run(&self, run_id: &str) -> Result<Vec<ToolCallRecord>, String> {
        let guard = self
            .store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;
        let mut stmt = guard
            .connection()
            .prepare(
                "SELECT id, properties
                 FROM current_nodes
                 WHERE type = 'ToolCall' AND json_extract(properties, '$.run_id') = ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([run_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .map_err(|e| e.to_string())?;

        let mut out = Vec::new();
        for (id, props_s) in rows.flatten() {
            let Ok(p) = serde_json::from_str::<Value>(&props_s) else {
                continue;
            };
            let args: Value = p
                .get("args_json")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| json!({}));
            let res_wrap: Value = p
                .get("result_json")
                .and_then(Value::as_str)
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_else(|| json!({}));
            let result: Option<ToolOutput> = res_wrap
                .get("result")
                .cloned()
                .and_then(|v| serde_json::from_value(v).ok());
            let error = res_wrap
                .get("error")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);

            out.push(ToolCallRecord {
                id,
                run_id: run_id.to_string(),
                step_id: p["step_id"].as_str().unwrap_or("").to_string(),
                call_id: p["call_id"].as_str().unwrap_or("").to_string(),
                tool_name: p["tool_name"].as_str().unwrap_or("").to_string(),
                args,
                status: p["status"].as_str().unwrap_or("pending").to_string(),
                child_run_id: p
                    .get("child_run_id")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                result,
                error,
                replace_key: p["replace_key"].as_str().unwrap_or("").to_string(),
                started_at_ms: p.get("started_at_ms").and_then(Value::as_i64).unwrap_or(0),
                finished_at_ms: p.get("finished_at_ms").and_then(Value::as_i64),
            });
        }
        Ok(out)
    }
}

enum StepDirective {
    Transition(String, Option<String>, Option<String>),
    PauseWaitingInput,
    Complete(String),
}

/// Thin `Weak<StateGraphEngine>` wrapper implementing `SubtaskExecutor` cleanly without `Arc` cycles.
pub struct EngineSubtaskHandle(pub std::sync::Weak<StateGraphEngine>);

impl SubtaskExecutor for EngineSubtaskHandle {
    fn run_subtask<'a>(
        &'a self,
        parent_ctx: &'a ToolExecContext,
        call_id: &'a str,
        workflow_id: &'a str,
        goal: String,
    ) -> Pin<Box<dyn Future<Output = Result<(String, String), String>> + Send + 'a>> {
        Box::pin(async move {
            let engine = self
                .0
                .upgrade()
                .ok_or_else(|| "StateGraphEngine dropped".to_string())?;
            if parent_ctx.depth >= parent_ctx.max_depth {
                return Err(format!(
                    "Sub-task depth ceiling reached ({}/{})",
                    parent_ctx.depth, parent_ctx.max_depth
                ));
            }
            let child_run_id = format!("{}:sub:{}", parent_ctx.run_id, call_id);

            // Crash-resume reuse: if this child WorkflowRun already completed before a crash, return its summary!
            if let Some(existing) = engine.load_run_record(&child_run_id)? {
                if existing.status == "completed" {
                    if let Some(summary) = existing.result_summary {
                        return Ok((child_run_id, summary));
                    }
                }
            }

            let wf = engine.load_workflow_def(workflow_id)?;
            let eff_scope = parent_ctx
                .scope_id
                .as_deref()
                .unwrap_or(&parent_ctx.weave_id);
            let settings = engine.load_scope_settings(&parent_ctx.weave_id, eff_scope);
            let ts = now_ms();

            let mut child = WorkflowRunRecord {
                id: child_run_id.clone(),
                workflow_id: wf.id,
                parent_run_id: Some(parent_ctx.run_id.clone()),
                root_run_id: parent_ctx.root_run_id.clone(),
                spawned_by_call_id: Some(call_id.to_string()),
                depth: parent_ctx.depth + 1,
                max_depth: parent_ctx.max_depth,
                goal: Some(goal.clone()),
                current_state: wf.initial_state,
                status: "running".to_string(),
                weave_id: parent_ctx.weave_id.clone(),
                scope_id: parent_ctx.scope_id.clone(),
                trigger_item_id: None,
                requester_root: None,
                agent_persona_id: settings.agent_persona_id,
                iteration: 0,
                max_iterations: (engine.max_iterations / 2).max(4),
                search_count: 0,
                scrape_count: 0,
                messages: vec![ChatMessage::user(goal)],
                scratch: json!({}),
                pending_calls: Vec::new(),
                result_summary: None,
                thought_replace_key: None,
                reply_item_id: None,
                last_error: None,
                started_at_ms: ts,
                updated_at_ms: ts,
            };

            engine.checkpoint_run(&child, true).await?;
            engine.drive_run(&mut child).await?;
            Ok((
                child_run_id,
                child
                    .result_summary
                    .unwrap_or_else(|| "Sub-task completed.".to_string()),
            ))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::localai::LocalAiConfig;
    use crate::tools::{json_schema_for, AgentTool, SpawnSubtaskTool};
    use graph_store::{generate_signing_key, load_schemas_from_paths, CompileConfig, GcOptions};
    use schemars::JsonSchema;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct CountingEchoTool {
        name: &'static str,
        counter: Arc<AtomicUsize>,
    }

    #[derive(Debug, Deserialize, JsonSchema)]
    struct EchoArgs {
        label: String,
    }

    impl AgentTool for CountingEchoTool {
        fn name(&self) -> &str {
            self.name
        }
        fn description(&self) -> &str {
            "Test tool counting invocations"
        }
        fn parameters_schema(&self) -> Value {
            json_schema_for::<EchoArgs>()
        }
        fn call<'a>(
            &'a self,
            _ctx: &'a ToolExecContext,
            _call_id: &'a str,
            args: Value,
        ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
            Box::pin(async move {
                self.counter.fetch_add(1, Ordering::SeqCst);
                let parsed: EchoArgs = serde_json::from_value(args).unwrap();
                Ok(ToolOutput::text(format!("computed:{}", parsed.label)))
            })
        }
    }

    async fn spawn_mock_localai<F>(handler: F) -> String
    where
        F: Fn(Value) -> Value + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let h = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
                    let mut header_end = None;
                    let mut content_len = 0usize;
                    loop {
                        let Ok(n) = stream.read(&mut tmp).await else {
                            return;
                        };
                        if n == 0 {
                            break;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if header_end.is_none() {
                            if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                header_end = Some(pos + 4);
                                let hdr_s = String::from_utf8_lossy(&buf[..pos]);
                                for line in hdr_s.lines() {
                                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                                        content_len = v.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                        if let Some(he) = header_end {
                            if buf.len() >= he + content_len {
                                break;
                            }
                        }
                    }
                    let body_bytes = match header_end {
                        Some(he) => &buf[he..buf.len().min(he + content_len)],
                        None => &[],
                    };
                    let req_json: Value =
                        serde_json::from_slice(body_bytes).unwrap_or_else(|_| json!({}));
                    let resp_val = h(req_json);
                    let resp_s = serde_json::to_string(&resp_val).unwrap();
                    let http = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        resp_s.len(),
                        resp_s
                    );
                    let _ = stream.write_all(http.as_bytes()).await;
                });
            }
        });
        format!("http://{addr}/v1")
    }

    fn init_test_store() -> Arc<Mutex<GraphStore>> {
        let mut store = GraphStore::open_in_memory().unwrap();
        load_schemas_from_paths(
            &mut store,
            &[PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas").as_path()],
        )
        .unwrap();
        let sk = generate_signing_key();
        store
            .create_stream("runs_test", &sk.verifying_key().to_bytes(), "stream", true)
            .unwrap();
        Arc::new(Mutex::new(store))
    }

    #[tokio::test]
    async fn crash_recovery_resumes_pending_tool_without_rerunning_completed_tool() {
        let store = init_test_store();
        let isolation = Arc::new(ScopeIsolationManager::new(store.clone()));
        let checkpoints = Arc::new(DirectStoreCheckpointBackend::new(store.clone(), "runs_test"));

        let url = spawn_mock_localai(|req| {
            let msgs = req["messages"].as_array().cloned().unwrap_or_default();
            // Verify BOTH tool outputs (cached call_1 + resumed call_2) arrive at LLM
            let joined = serde_json::to_string(&msgs).unwrap();
            assert!(joined.contains("cached:alpha"), "missing cached tool 1: {joined}");
            assert!(joined.contains("computed:beta"), "missing resumed tool 2: {joined}");
            json!({
                "model": "mock-qwen",
                "choices": [{
                    "finish_reason": "stop",
                    "message": {
                        "role": "assistant",
                        "content": "Synthesized from alpha and beta."
                    }
                }]
            })
        })
        .await;

        let localai = LocalAiClient::new(LocalAiConfig {
            base_url: url,
            large_model: "mock-qwen".to_string(),
            small_model: "mock-qwen".to_string(),
            ..LocalAiConfig::default()
        })
        .unwrap();

        let count_a = Arc::new(AtomicUsize::new(0));
        let count_b = Arc::new(AtomicUsize::new(0));
        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(CountingEchoTool {
            name: "tool_a",
            counter: count_a.clone(),
        }));
        tools.register(Arc::new(CountingEchoTool {
            name: "tool_b",
            counter: count_b.clone(),
        }));

        let engine = StateGraphEngine::new(
            "Emitt",
            store.clone(),
            isolation,
            checkpoints.clone(),
            localai,
            tools,
            None,
            Arc::new(NoopObserver),
        );

        // Seed an interrupted WorkflowRun mid-`state_asst_act` where call_1 succeeded before crash and call_2 is still pending
        let pending_calls = vec![
            ParsedToolCall {
                id: "call_1".to_string(),
                name: "tool_a".to_string(),
                arguments: json!({"label": "alpha"}),
            },
            ParsedToolCall {
                id: "call_2".to_string(),
                name: "tool_b".to_string(),
                arguments: json!({"label": "beta"}),
            },
        ];
        let crashed_run = WorkflowRunRecord {
            id: "run:dm_alice:msg_99".to_string(),
            workflow_id: "wf_assistant_turn".to_string(),
            parent_run_id: None,
            root_run_id: "run:dm_alice:msg_99".to_string(),
            spawned_by_call_id: None,
            depth: 0,
            max_depth: 2,
            goal: None,
            current_state: "state_asst_act".to_string(),
            status: "running".to_string(),
            weave_id: "dm_alice".to_string(),
            scope_id: None,
            trigger_item_id: Some("msg_99".to_string()),
            requester_root: Some("alice_root".to_string()),
            agent_persona_id: "persona_executive_assistant".to_string(),
            iteration: 1,
            max_iterations: 8,
            search_count: 0,
            scrape_count: 0,
            messages: vec![
                ChatMessage::user("Compare alpha and beta"),
                ChatMessage::assistant("", &pending_calls),
            ],
            scratch: json!({}),
            pending_calls,
            result_summary: None,
            thought_replace_key: None,
            reply_item_id: None,
            last_error: None,
            started_at_ms: now_ms(),
            updated_at_ms: now_ms(),
        };
        engine.checkpoint_run(&crashed_run, true).await.unwrap();
        engine
            .checkpoint_tool_call(&ToolCallRecord {
                id: "run:dm_alice:msg_99:tc:1:0".to_string(),
                run_id: crashed_run.id.clone(),
                step_id: "step_act".to_string(),
                call_id: "call_1".to_string(),
                tool_name: "tool_a".to_string(),
                args: json!({"label": "alpha"}),
                status: "ok".to_string(),
                child_run_id: None,
                result: Some(ToolOutput::text("cached:alpha")),
                error: None,
                replace_key: "rep_1".to_string(),
                started_at_ms: now_ms(),
                finished_at_ms: Some(now_ms()),
            })
            .await
            .unwrap();

        let resumed_cnt = engine.resume_incomplete_runs().await.unwrap();
        assert_eq!(resumed_cnt, 1);
        assert_eq!(count_a.load(Ordering::SeqCst), 0, "tool_a should NOT re-run");
        assert_eq!(count_b.load(Ordering::SeqCst), 1, "tool_b SHOULD run once");

        let finished = engine
            .load_run_record("run:dm_alice:msg_99")
            .unwrap()
            .unwrap();
        assert_eq!(finished.status, "completed");
        assert_eq!(
            finished.result_summary.as_deref(),
            Some("Synthesized from alpha and beta.")
        );
    }

    #[tokio::test]
    async fn hierarchical_subtask_enforces_max_depth_and_cascades_gc() {
        let store = init_test_store();
        let isolation = Arc::new(ScopeIsolationManager::new(store.clone()));
        let checkpoints = Arc::new(DirectStoreCheckpointBackend::new(store.clone(), "runs_test"));

        let llm_step = Arc::new(AtomicUsize::new(0));
        let step_ref = llm_step.clone();
        let url = spawn_mock_localai(move |req| {
            let n = step_ref.fetch_add(1, Ordering::SeqCst);
            let tools_arr = req
                .get("tools")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let tool_names: Vec<String> = tools_arr
                .iter()
                .filter_map(|t| t["function"]["name"].as_str().map(ToOwned::to_owned))
                .collect();

            match n {
                0 => {
                    // Depth 0 root turn: spawn_subtask MUST be exposed (max_depth = 2)
                    assert!(tool_names.contains(&"spawn_subtask".to_string()));
                    json!({
                        "choices": [{
                            "finish_reason": "tool_calls",
                            "message": {
                                "role": "assistant",
                                "tool_calls": [{
                                    "id": "sub_1",
                                    "type": "function",
                                    "function": {
                                        "name": "spawn_subtask",
                                        "arguments": "{\"goal\":\"Investigate child topic\"}"
                                    }
                                }]
                            }
                        }]
                    })
                }
                1 => {
                    // Depth 1 child sub-task: spawn_subtask MUST be hidden because depth(1) + 1 >= max_depth(2)!
                    assert!(
                        !tool_names.contains(&"spawn_subtask".to_string()),
                        "child at depth 1 must not see spawn_subtask when max_depth=2: {tool_names:?}"
                    );
                    json!({
                        "choices": [{
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": "Child sub-task distilled finding."
                            }
                        }]
                    })
                }
                _ => json!({
                    "choices": [{
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": "Parent turn final answer incorporating child finding."
                        }
                    }]
                }),
            }
        })
        .await;

        let localai = LocalAiClient::new(LocalAiConfig {
            base_url: url,
            large_model: "mock-qwen".to_string(),
            small_model: "mock-qwen".to_string(),
            ..LocalAiConfig::default()
        })
        .unwrap();

        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(SpawnSubtaskTool));

        let engine = StateGraphEngine::new(
            "Emitt",
            store.clone(),
            isolation,
            checkpoints,
            localai,
            tools,
            None,
            Arc::new(NoopObserver),
        );

        let root_run = engine
            .start_turn(
                "dm_alice",
                None,
                "msg_sub_1",
                Some("alice_root"),
                vec![ChatMessage::user("Run a sub-task test")],
            )
            .await
            .unwrap();
        assert_eq!(root_run.status, "completed");

        // Verify Cypher graph topology: (ToolCall)-[:spawned_subtask]->(ChildRun)-[:part_of]->(ParentRun)
        {
            let guard = store.lock().unwrap();
            let res = guard
                .execute_cypher_with_config(
                    "MATCH (tc:ToolCall)-[:spawned_subtask]->(child:WorkflowRun)-[:part_of]->(parent:WorkflowRun {id: 'run:dm_alice:msg_sub_1'})
                     RETURN child.id AS cid, child.depth AS depth, tc.tool_name AS tool",
                    &HashMap::new(),
                    CompileConfig::default(),
                )
                .unwrap();
            assert_eq!(res.rows.len(), 1, "expected sub-task graph edges in subverse.db");
            assert_eq!(res.rows[0]["depth"], json!(1));
            assert_eq!(res.rows[0]["tool"], json!("spawn_subtask"));
        }

        // Verify `owned_by_target` half-life GC cascades across root run, child run, steps, and tool calls
        {
            let mut guard = store.lock().unwrap();
            let far_future = (now_ms() / 1000) + (604_800 * 10);
            let gc_report = guard
                .cleanup_expired_data(&GcOptions {
                    now_secs: Some(far_future),
                    threshold_half_lives: 7.0,
                    dry_run: false,
                    ..GcOptions::default()
                })
                .unwrap();
            assert!(
                gc_report.total_nodes_expired >= 4,
                "expected cascade GC across WorkflowRun + child + steps + ToolCall, got {}",
                gc_report.total_nodes_expired
            );
        }
    }

    #[test]
    fn detects_and_compacts_localai_8192_context_overflow() {
        let err = r#"LocalAI returned HTTP 400 from http://127.0.0.1:8080/v1/chat/completions: {"error":{"code":400,"message":"code=400, message=rpc error: code = Internal desc = request (10025 tokens) exceeds the available context size (8192 tokens), try increasing it","type":""}}"#;
        assert!(super::is_context_overflow_error(err));

        let mut msgs = vec![
            ChatMessage::user("What is in the news today?"),
            ChatMessage::tool_result("c1", "scrape_webpage", "A".repeat(6_000)),
            ChatMessage::tool_result("c2", "scrape_webpage", "B".repeat(6_000)),
        ];
        assert!(super::compact_messages_for_context_overflow(&mut msgs, 1_800));
        assert_eq!(msgs[0].text_content(), "What is in the news today?");
        assert!(msgs[1].text_content().len() < 1_900);
        assert!(msgs[2].text_content().len() < 1_900);
    }

    #[tokio::test]
    async fn continues_seamlessly_when_finish_reason_is_length() {
        let store = init_test_store();
        let isolation = Arc::new(ScopeIsolationManager::new(store.clone()));
        let checkpoints = Arc::new(DirectStoreCheckpointBackend::new(store.clone(), "runs_test"));
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_c = calls.clone();

        let mock_url = spawn_mock_localai(move |req| {
            let n = calls_c.fetch_add(1, Ordering::SeqCst);
            if n == 0 {
                json!({
                    "model": "mock-qwen",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "length",
                        "message": {
                            "role": "assistant",
                            "reasoning_content": "Long reasoning that consumed most of the 8k window.",
                            "content": "## Report\n\nOn December 22, Jensen Huang appeared on"
                        }
                    }]
                })
            } else {
                // Continuation call must disable reasoning so tokens go to finishing the answer
                assert_eq!(
                    req.get("reasoning_effort").and_then(Value::as_str),
                    Some("none")
                );
                json!({
                    "model": "mock-qwen",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": "CNBC and clarified that Nvidia will continue selling chips outright to trusted partners."
                        }
                    }]
                })
            }
        })
        .await;

        let localai = LocalAiClient::new(LocalAiConfig {
            base_url: mock_url,
            large_model: "mock-qwen".to_string(),
            small_model: "mock-qwen".to_string(),
            ..LocalAiConfig::default()
        })
        .unwrap();
        let engine = StateGraphEngine::new(
            "Emitt",
            store,
            isolation,
            checkpoints,
            localai,
            ToolRegistry::new(),
            None,
            Arc::new(NoopObserver),
        );

        let run = engine
            .start_turn(
                "dm_alice",
                None,
                "msg_len_1",
                Some("alice"),
                vec![ChatMessage::user("Summarize the Nvidia announcement")],
            )
            .await
            .unwrap();

        assert_eq!(run.status, "completed");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let summary = run.result_summary.unwrap_or_default();
        assert!(
            summary.contains("On December 22, Jensen Huang appeared on CNBC and clarified"),
            "expected stitched continuation, got: {summary:?}"
        );
    }

    #[tokio::test]
    async fn small_model_runs_tools_and_large_model_synthesizes_final_answer() {
        let store = init_test_store();
        let isolation = Arc::new(ScopeIsolationManager::new(store.clone()));
        let checkpoints = Arc::new(DirectStoreCheckpointBackend::new(store.clone(), "runs_test"));
        let models_seen = Arc::new(Mutex::new(Vec::<(String, bool)>::new()));
        let models_c = models_seen.clone();
        let counter = Arc::new(AtomicUsize::new(0));

        let mock_url = spawn_mock_localai(move |req| {
            let m = req
                .get("model")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let has_tools = req
                .get("tools")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            let mut g = models_c.lock().unwrap();
            let idx = g.len();
            g.push((m, has_tools));
            drop(g);

            match idx {
                0 => json!({
                    "model": "mock-small",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "tool_calls",
                        "message": {
                            "role": "assistant",
                            "content": "",
                            "tool_calls": [{
                                "id": "call_s1",
                                "type": "function",
                                "function": {
                                    "name": "tool_a",
                                    "arguments": "{\"label\":\"status\"}"
                                }
                            }]
                        }
                    }]
                }),
                1 => json!({
                    "model": "mock-small",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": "Draft from small model"
                        }
                    }]
                }),
                _ => json!({
                    "model": "mock-large",
                    "choices": [{
                        "index": 0,
                        "finish_reason": "stop",
                        "message": {
                            "role": "assistant",
                            "content": "Final polished synthesis from large model."
                        }
                    }]
                }),
            }
        })
        .await;

        let localai = LocalAiClient::new(LocalAiConfig {
            base_url: mock_url,
            large_model: "mock-large".to_string(),
            small_model: "mock-small".to_string(),
            ..LocalAiConfig::default()
        })
        .unwrap();

        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(CountingEchoTool {
            name: "tool_a",
            counter: counter.clone(),
        }));

        let engine = StateGraphEngine::new(
            "Emitt",
            store,
            isolation,
            checkpoints,
            localai,
            tools,
            None,
            Arc::new(NoopObserver),
        );

        let run = engine
            .start_turn(
                "dm_alice",
                None,
                "msg_tier_1",
                Some("alice"),
                vec![ChatMessage::user("Check status")],
            )
            .await
            .unwrap();

        assert_eq!(run.status, "completed");
        assert_eq!(counter.load(Ordering::SeqCst), 1);
        assert_eq!(
            run.result_summary.as_deref(),
            Some("Final polished synthesis from large model.")
        );
        let seen = models_seen.lock().unwrap().clone();
        assert_eq!(
            seen,
            vec![
                ("mock-small".to_string(), true),
                ("mock-small".to_string(), true),
                ("mock-large".to_string(), false),
            ],
            "expected small model to handle tool loop and large model to synthesize without tools"
        );
    }
}

