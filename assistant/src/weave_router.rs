//! Event-driven Subverse weave router:
//! - Listens to `NodeEvent::WeaveUpdated` & `NodeEvent::QrIntroChanged`
//! - Enforces 1:1 DM vs. group-weave `@mention` / `responds_to` gatekeeping
//! - Handles `AssistantControl` packets (`assistant_module.kcats`) & `/slash` commands
//! - Auto-registers shared `[type Stream]` capabilities into `scope:<weave_id>`
//! - Hydrates `Document`, UTF-8 `File`, and `Image` attachments
//! - Nests `💭` thought and `▶`/`✓`/`✗` tool cards inside a single collapsible
//!   `Thinking` trace scope (`part_of`, `half_life: 3600`) and emits durable final
//!   `[type Document]` / `[type Message]` replies separately in the main timeline.

use crate::kcats_driver::KcatsDriver;
use crate::localai::{ChatMessage, LocalAiClient};
use crate::scope_isolation::ScopeIsolationManager;
use crate::state_graph::{
    ScopeSettings, StateGraphEngine, ToolCallRecord, TurnObserver, WorkflowRunRecord,
};
use crate::tools::{summarize_line, ResearchMode};
use base64::Engine as _;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use subverse_core::{IntroPolicy, NodeEvent, QrIntroStage, SubverseNode};

struct TraceProgress {
    trace_id: String,
    emitted: bool,
    thought_count: usize,
    tool_keys: HashSet<String>,
    scope_id: Option<String>,
}

pub struct WeaveTurnObserver {
    driver: KcatsDriver,
    step_half_life_secs: i64,
    traces: Mutex<HashMap<String, TraceProgress>>,
}

impl WeaveTurnObserver {
    pub fn new(driver: KcatsDriver, step_half_life_secs: i64) -> Self {
        Self {
            driver,
            step_half_life_secs: step_half_life_secs.max(60),
            traces: Mutex::new(HashMap::new()),
        }
    }

    fn trace_id_for(run: &WorkflowRunRecord) -> String {
        run.thought_replace_key
            .clone()
            .unwrap_or_else(|| format!("thought_{}", run.id.replace(':', "_")))
    }

    fn build_trace_card(
        &self,
        run: &WorkflowRunRecord,
        trace_id: &str,
        title: String,
        active_status: Option<&str>,
    ) -> Value {
        let mut card = Map::new();
        card.insert("type".to_string(), Value::String("Thinking".to_string()));
        card.insert("id".to_string(), Value::String(trace_id.to_string()));
        card.insert("title".to_string(), Value::String(title));
        if let Some(status) = active_status {
            card.insert(
                "active_status".to_string(),
                Value::String(status.to_string()),
            );
        }
        card.insert("scope?".to_string(), Value::Bool(true));
        card.insert("no_branch?".to_string(), Value::Bool(true));
        card.insert("notify".to_string(), Value::Bool(false));
        card.insert(
            "half_life".to_string(),
            Value::Number(self.step_half_life_secs.into()),
        );
        card.insert("replace".to_string(), Value::Bool(true));
        card.insert(
            "replace_key".to_string(),
            Value::String(trace_id.to_string()),
        );
        if let Some(ref sid) = run.scope_id {
            card.insert("part_of".to_string(), Value::String(sid.clone()));
        } else if let Some(ref trig) = run.trigger_item_id {
            card.insert(
                "responds_to".to_string(),
                json!({
                    "type": "ItemRef",
                    "target_id": trig,
                    "author_id": run.requester_root.as_deref().unwrap_or(""),
                    "title": "Thinking",
                    "excerpt": "Thinking",
                }),
            );
        }
        Value::Object(card)
    }

    async fn ensure_trace_parent(&self, run: &WorkflowRunRecord) -> String {
        let (trace_id, should_emit) = {
            let mut map = self.traces.lock().unwrap();
            let entry = map.entry(run.id.clone()).or_insert_with(|| TraceProgress {
                trace_id: Self::trace_id_for(run),
                emitted: false,
                thought_count: 0,
                tool_keys: HashSet::new(),
                scope_id: run.scope_id.clone(),
            });
            let scope_changed = entry.scope_id != run.scope_id;
            let emit = !entry.emitted || scope_changed;
            entry.emitted = true;
            entry.scope_id = run.scope_id.clone();
            (entry.trace_id.clone(), emit)
        };
        if should_emit {
            let card = self.build_trace_card(
                run,
                &trace_id,
                "💭 Thinking…".to_string(),
                Some("running"),
            );
            if let Err(e) = self.driver.send_weave_assoc(&run.weave_id, &card).await {
                eprintln!("WeaveTurnObserver::ensure_trace_parent send_weave_assoc error: {e}");
            }
        }
        trace_id
    }

    async fn finalize_trace_parent(&self, run: &WorkflowRunRecord, failed: bool) {
        let progress = { self.traces.lock().unwrap().remove(&run.id) };
        let Some(p) = progress else {
            return;
        };
        if !p.emitted {
            return;
        }
        let title = if failed {
            format_trace_summary(p.thought_count, p.tool_keys.len(), true)
        } else {
            format_trace_summary(p.thought_count, p.tool_keys.len(), false)
        };
        let status = if failed { Some("error") } else { None };
        let card = self.build_trace_card(run, &p.trace_id, title, status);
        if let Err(e) = self.driver.send_weave_assoc(&run.weave_id, &card).await {
            eprintln!("WeaveTurnObserver::finalize_trace_parent send_weave_assoc error: {e}");
        }
    }
}

fn format_trace_summary(thoughts: usize, tools: usize, failed: bool) -> String {
    let mut parts = Vec::new();
    if thoughts == 1 {
        parts.push("1 thought".to_string());
    } else if thoughts > 1 {
        parts.push(format!("{thoughts} thoughts"));
    }
    if tools == 1 {
        parts.push("1 tool call".to_string());
    } else if tools > 1 {
        parts.push(format!("{tools} tool calls"));
    }
    let detail = if parts.is_empty() {
        "Activity".to_string()
    } else {
        parts.join(" · ")
    };
    if failed {
        format!("💭 {detail} (stopped on error)")
    } else {
        format!("💭 {detail}")
    }
}

impl TurnObserver for WeaveTurnObserver {
    fn on_thought<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        thought: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let clean = thought.trim();
            if clean.is_empty() {
                return;
            }
            let trace_id = self.ensure_trace_parent(run).await;
            let seq = {
                let mut map = self.traces.lock().unwrap();
                let entry = map.entry(run.id.clone()).or_insert_with(|| TraceProgress {
                    trace_id: trace_id.clone(),
                    emitted: true,
                    thought_count: 0,
                    tool_keys: HashSet::new(),
                    scope_id: run.scope_id.clone(),
                });
                entry.thought_count += 1;
                entry.thought_count
            };
            let step_id = format!("{trace_id}_t{seq}");
            let excerpt = if clean.chars().count() > 2_000 {
                let head: String = clean.chars().take(2_000).collect();
                format!("💭 {head}…")
            } else {
                format!("💭 {clean}")
            };
            let mut card = Map::new();
            card.insert("type".to_string(), Value::String("ReplyText".to_string()));
            card.insert("id".to_string(), Value::String(step_id.clone()));
            card.insert("text".to_string(), Value::String(excerpt));
            card.insert("part_of".to_string(), Value::String(trace_id));
            card.insert(
                "half_life".to_string(),
                Value::Number(self.step_half_life_secs.into()),
            );
            card.insert("no_branch?".to_string(), Value::Bool(true));
            card.insert("notify".to_string(), Value::Bool(false));
            card.insert("replace".to_string(), Value::Bool(true));
            card.insert("replace_key".to_string(), Value::String(step_id));
            if let Err(e) = self
                .driver
                .send_weave_assoc(&run.weave_id, &Value::Object(card))
                .await
            {
                eprintln!("WeaveTurnObserver::on_thought send_weave_assoc error: {e}");
            }
        })
    }

    fn on_tool_start<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let trace_id = self.ensure_trace_parent(run).await;
            {
                let mut map = self.traces.lock().unwrap();
                let entry = map.entry(run.id.clone()).or_insert_with(|| TraceProgress {
                    trace_id: trace_id.clone(),
                    emitted: true,
                    thought_count: 0,
                    tool_keys: HashSet::new(),
                    scope_id: run.scope_id.clone(),
                });
                entry.tool_keys.insert(tc.replace_key.clone());
            }
            let text = format_tool_status(tc);
            let mut card = Map::new();
            card.insert("type".to_string(), Value::String("ReplyText".to_string()));
            card.insert("id".to_string(), Value::String(tc.replace_key.clone()));
            card.insert("text".to_string(), Value::String(text));
            card.insert("part_of".to_string(), Value::String(trace_id));
            card.insert(
                "half_life".to_string(),
                Value::Number(self.step_half_life_secs.into()),
            );
            card.insert("no_branch?".to_string(), Value::Bool(true));
            card.insert("notify".to_string(), Value::Bool(false));
            card.insert("replace".to_string(), Value::Bool(true));
            card.insert(
                "replace_key".to_string(),
                Value::String(tc.replace_key.clone()),
            );
            if let Err(e) = self
                .driver
                .send_weave_assoc(&run.weave_id, &Value::Object(card))
                .await
            {
                eprintln!("WeaveTurnObserver::on_tool_start send_weave_assoc error: {e}");
            }
        })
    }

    fn on_tool_finish<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        tc: &'a ToolCallRecord,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            let trace_id = self.ensure_trace_parent(run).await;
            {
                let mut map = self.traces.lock().unwrap();
                let entry = map.entry(run.id.clone()).or_insert_with(|| TraceProgress {
                    trace_id: trace_id.clone(),
                    emitted: true,
                    thought_count: 0,
                    tool_keys: HashSet::new(),
                    scope_id: run.scope_id.clone(),
                });
                entry.tool_keys.insert(tc.replace_key.clone());
            }
            let text = format_tool_status(tc);
            let mut card = Map::new();
            card.insert("type".to_string(), Value::String("ReplyText".to_string()));
            card.insert("id".to_string(), Value::String(tc.replace_key.clone()));
            card.insert("text".to_string(), Value::String(text));
            card.insert("part_of".to_string(), Value::String(trace_id));
            card.insert(
                "half_life".to_string(),
                Value::Number(self.step_half_life_secs.into()),
            );
            card.insert("no_branch?".to_string(), Value::Bool(true));
            card.insert("notify".to_string(), Value::Bool(false));
            card.insert("replace".to_string(), Value::Bool(true));
            card.insert(
                "replace_key".to_string(),
                Value::String(tc.replace_key.clone()),
            );
            if let Err(e) = self
                .driver
                .send_weave_assoc(&run.weave_id, &Value::Object(card))
                .await
            {
                eprintln!("WeaveTurnObserver::on_tool_finish send_weave_assoc error: {e}");
            }
        })
    }

    fn on_topic_change<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        topic: &'a str,
    ) -> Pin<Box<dyn Future<Output = Option<String>> + Send + 'a>> {
        Box::pin(async move {
            let slug: String = topic
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() {
                        c.to_ascii_lowercase()
                    } else {
                        '_'
                    }
                })
                .collect();
            let topic_id = format!(
                "topic_{}_{}",
                slug.trim_matches('_').chars().take(24).collect::<String>(),
                run.started_at_ms % 100_000
            );
            let card = json!({
                "type": "Topic",
                "id": topic_id,
                "name": topic,
                "title": topic,
                "scope?": true,
                "branch_on_input?": true,
                "notify": false,
                "replace": true,
                "replace_key": topic_id,
            });
            if self
                .driver
                .send_weave_assoc(&run.weave_id, &card)
                .await
                .is_ok()
            {
                Some(topic_id)
            } else {
                None
            }
        })
    }

    fn on_final_reply<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        reply_markdown: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.finalize_trace_parent(run, false).await;
            let reply_id = run
                .reply_item_id
                .clone()
                .unwrap_or_else(|| format!("reply_{}", run.id.replace(':', "_")));
            let summary = summarize_line(reply_markdown, 120);
            let use_doc = reply_markdown.len() > 360
                || reply_markdown.contains("\n#")
                || reply_markdown.contains("\n| ")
                || reply_markdown.contains("```");

            let mut card = Map::new();
            if use_doc {
                let title = extract_markdown_title(reply_markdown)
                    .unwrap_or_else(|| summarize_line(reply_markdown, 64));
                card.insert("type".to_string(), Value::String("Document".to_string()));
                card.insert("id".to_string(), Value::String(reply_id.clone()));
                card.insert("doc_id".to_string(), Value::String(reply_id.clone()));
                card.insert("title".to_string(), Value::String(title));
                card.insert(
                    "body".to_string(),
                    Value::String(reply_markdown.to_string()),
                );
                card.insert("summary".to_string(), Value::String(summary.clone()));
            } else {
                card.insert("type".to_string(), Value::String("ReplyText".to_string()));
                card.insert("id".to_string(), Value::String(reply_id.clone()));
                card.insert(
                    "text".to_string(),
                    Value::String(reply_markdown.to_string()),
                );
            }

            if let Some(ref sid) = run.scope_id {
                card.insert("part_of".to_string(), Value::String(sid.clone()));
            } else if let Some(ref trig) = run.trigger_item_id {
                card.insert(
                    "responds_to".to_string(),
                    json!({
                        "type": "ItemRef",
                        "target_id": trig,
                        "author_id": run.requester_root.as_deref().unwrap_or(""),
                        "title": summary,
                        "excerpt": summary,
                    }),
                );
            }
            card.insert("notify".to_string(), Value::Bool(true));
            card.insert("replace".to_string(), Value::Bool(true));
            card.insert("replace_key".to_string(), Value::String(reply_id));

            if let Err(e) = self
                .driver
                .send_weave_assoc(&run.weave_id, &Value::Object(card))
                .await
            {
                eprintln!("WeaveTurnObserver::on_final_reply send_weave_assoc error: {e}");
            }
        })
    }

    fn on_turn_error<'a>(
        &'a self,
        run: &'a WorkflowRunRecord,
        _error: &'a str,
    ) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
        Box::pin(async move {
            self.finalize_trace_parent(run, true).await;
        })
    }
}

fn format_tool_status(tc: &ToolCallRecord) -> String {
    let icon = match tc.status.as_str() {
        "running" | "pending" | "waiting_subtask" => "▶",
        "ok" => "✓",
        "error" => "✗",
        _ => "•",
    };
    let arg_preview = summarize_line(&tc.args.to_string(), 96);
    let mut s = format!("{icon} `{}` {arg_preview}", tc.tool_name);
    if let Some(ref err) = tc.error {
        s.push_str(&format!("\nERR: {}", summarize_line(err, 160)));
    } else if let Some(ref out) = tc.result {
        if let Some(ref p) = out.preview {
            s.push_str(&format!("\n{p}"));
        }
    }
    s
}

fn extract_markdown_title(md: &str) -> Option<String> {
    for line in md.lines().take(5) {
        let t = line.trim();
        if let Some(h) = t.strip_prefix("# ") {
            let clean = h.trim();
            if !clean.is_empty() {
                return Some(clean.to_string());
            }
        }
    }
    None
}

#[derive(Clone)]
struct StagedAttachment {
    filename: String,
    mime_type: String,
    bytes: Vec<u8>,
}

pub struct WeaveRouter {
    node: Arc<SubverseNode>,
    driver: KcatsDriver,
    engine: Arc<StateGraphEngine>,
    isolation: Arc<ScopeIsolationManager>,
    localai: LocalAiClient,
    own_root_address: String,
    bot_name: String,
    auto_accept_invites: bool,
    step_half_life_secs: i64,
    qr_invite_file: Option<std::path::PathBuf>,
    seen_control_ids: Mutex<HashSet<String>>,
    staged_attachments: Mutex<HashMap<(String, String), Vec<StagedAttachment>>>,
    scope_locks: Mutex<HashMap<(String, String), Arc<tokio::sync::Mutex<()>>>>,
}

impl WeaveRouter {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        node: Arc<SubverseNode>,
        driver: KcatsDriver,
        engine: Arc<StateGraphEngine>,
        isolation: Arc<ScopeIsolationManager>,
        localai: LocalAiClient,
        own_root_address: String,
        bot_name: String,
        auto_accept_invites: bool,
        step_half_life_secs: i64,
        qr_invite_file: Option<std::path::PathBuf>,
    ) -> Arc<Self> {
        Arc::new(Self {
            node,
            driver,
            engine,
            isolation,
            localai,
            own_root_address,
            bot_name,
            auto_accept_invites,
            step_half_life_secs,
            qr_invite_file,
            seen_control_ids: Mutex::new(HashSet::new()),
            staged_attachments: Mutex::new(HashMap::new()),
            scope_locks: Mutex::new(HashMap::new()),
        })
    }

    pub async fn run_event_loop(self: Arc<Self>, event_rx: flume::Receiver<NodeEvent>) {
        // Initial sweep on startup
        self.reconcile_all_weaves(true).await;

        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(20));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                ev_res = event_rx.recv_async() => {
                    let Ok(first_ev) = ev_res else {
                        break;
                    };
                    // Coalesce any burst of pending events before querying `eval_kcats`
                    let mut dirty_weaves: HashSet<String> = HashSet::new();
                    let mut check_intros = false;
                    let mut reconcile_all = false;
                    for ev in std::iter::once(first_ev).chain(event_rx.try_iter()) {
                        match ev {
                            NodeEvent::QrIntroChanged => {
                                check_intros = true;
                                reconcile_all = true;
                            }
                            NodeEvent::WeaveUpdated { weave_id } => {
                                if !weave_id.is_empty()
                                    && weave_id != "workspace"
                                    && !weave_id.starts_with("weave_")
                                {
                                    dirty_weaves.insert(weave_id);
                                }
                            }
                            NodeEvent::Notify { .. } => {
                                check_intros = true;
                            }
                            // Never react to `StackChanged`, `PeersChanged`, `NetworkChanged`, etc.
                            _ => {}
                        }
                    }

                    if check_intros && self.auto_accept_invites {
                        self.accept_pending_intros();
                    }
                    if reconcile_all {
                        self.reconcile_all_weaves(false).await;
                    } else {
                        for weave_id in dirty_weaves {
                            let r = self.clone();
                            tokio::spawn(async move {
                                r.process_weave(&weave_id, false).await;
                            });
                        }
                    }
                }
                _ = ticker.tick() => {
                    if self.auto_accept_invites {
                        self.accept_pending_intros();
                    }
                    self.reconcile_all_weaves(false).await;
                }
            }
        }
    }

    fn accept_pending_intros(&self) {
        if let QrIntroStage::Confirming {
            session_id,
            peer_display_name,
            ..
        } = self.node.qr_intro_status()
        {
            let _ = self
                .node
                .confirm_qr_introduction(session_id, peer_display_name, IntroPolicy::Off);
            if let QrIntroStage::WaitingForScan { qr_payload, .. } =
                self.node.start_qr_introduction()
            {
                if let Some(ref p) = self.qr_invite_file {
                    let _ = std::fs::write(p, format!("{qr_payload}\n"));
                }
                eprintln!("QR Invite (rotated after pairing): {qr_payload}");
            }
        }
        for pending in self.node.pending_introductions() {
            let _ = self.node.accept_introduction(
                pending.invite_id,
                pending.subject_display_name,
                IntroPolicy::Off,
            );
        }
    }

    async fn reconcile_all_weaves(self: &Arc<Self>, initial_boot: bool) {
        let Ok(weaves) = self.driver.list_weaves().await else {
            return;
        };
        for w in weaves {
            let Some(wid) = w.get("weave_id").and_then(Value::as_str) else {
                continue;
            };
            if wid == "workspace" || wid.starts_with("weave_") {
                continue;
            }
            self.process_weave(wid, initial_boot).await;
        }
    }

    async fn process_weave(self: &Arc<Self>, weave_id: &str, initial_boot: bool) {
        let Ok(items) = self.driver.weave_items(weave_id).await else {
            return;
        };

        // 1. Register weave streams & newly shared `[type Stream]` capabilities into `scope:<weave_id>`
        if let Ok(shared_notices) =
            self.isolation
                .sync_weave_items(weave_id, &items, &self.own_root_address)
        {
            for notice in shared_notices {
                // Ensure P2P follow is active on the shared stream capability
                let _ = self.driver.follow_stream_cap(&notice.raw_cap).await;
                let _ = self
                    .isolation
                    .grant_stream_to_weave(weave_id, &notice.stream_id);
                if !initial_boot {
                    let label = notice
                        .title
                        .as_deref()
                        .unwrap_or(notice.stream_id.as_str());
                    let card_id = format!("shared_ack_{}", notice.stream_id);
                    let _ = self
                        .driver
                        .send_weave_assoc(
                            weave_id,
                            &json!({
                                "type": "ReplyText",
                                "id": card_id,
                                "text": format!("📡 Subscribed to shared stream **{label}** (`{}`) in this conversation's isolated Graph DB scope.", notice.stream_id),
                                "no_branch?": true,
                                "notify": false,
                                "replace": true,
                                "replace_key": card_id,
                            }),
                        )
                        .await;
                }
            }
        }

        if initial_boot {
            // Mark historical control packets seen on boot so we don't replay old status commands;
            // interrupted `WorkflowRun`s were already resumed by `engine.resume_incomplete_runs()`.
            let mut seen = self.seen_control_ids.lock().unwrap();
            for it in &items {
                if let Some(cid) = canonical_item_id(it) {
                    seen.insert(cid);
                }
            }
            return;
        }

        // Determine whether this is a 1:1 DM weave or a multi-party group weave
        let distinct_authors: HashSet<&str> = items
            .iter()
            .filter_map(|it| it.get("author_id").and_then(Value::as_str))
            .filter(|a| !a.is_empty())
            .collect();
        let is_group_weave =
            weave_id.starts_with("room:") || weave_id.starts_with("group:") || distinct_authors.len() > 2;

        // Collect IDs authored by the assistant so we know when a user directly `responds_to` the bot
        let bot_item_ids: HashSet<String> = items
            .iter()
            .filter(|it| it.get("author_id").and_then(Value::as_str) == Some(&self.own_root_address))
            .filter_map(canonical_item_id)
            .collect();

        for item in &items {
            let Some(canon_id) = canonical_item_id(item) else {
                continue;
            };
            let author_id = item
                .get("author_id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if author_id.is_empty() || author_id == self.own_root_address {
                continue;
            }

            let raw_content = item.get("content").unwrap_or(item);
            let unwrapped_holder = crate::scope_isolation::unwrap_assoc_value(raw_content);
            let content = unwrapped_holder.as_ref().unwrap_or(raw_content);
            let item_type = content
                .get("type")
                .or_else(|| item.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(
                item_type,
                "Stream"
                    | "StreamMeta"
                    | "SubverseStream"
                    | "Snippet"
                    | "StagingNotice"
                    | "AssistantStatus"
            ) {
                continue;
            }

            let part_of = item
                .get("part_of")
                .or_else(|| content.get("part_of"))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(ToOwned::to_owned);
            let scope_str = part_of.clone().unwrap_or_else(|| weave_id.to_string());

            // 2. Counterparty `AssistantControl` packets
            if item_type == "AssistantControl" {
                let is_new = self
                    .seen_control_ids
                    .lock()
                    .unwrap()
                    .insert(canon_id.clone());
                if is_new {
                    let action = content.get("action").and_then(Value::as_str).unwrap_or("");
                    let val = content.get("value").and_then(Value::as_str).unwrap_or("");
                    self.handle_control_action(weave_id, part_of.as_deref(), action, val)
                        .await;
                }
                continue;
            }

            // 3. Extract text + attachments (supports standalone media, Documents, Notes, mixed Lists, and ad-hoc Assocs)
            let (raw_text, inline_atts) = self.extract_message_parts(&canon_id, content, "", 0).await;

            if !inline_atts.is_empty() && raw_text.trim().is_empty() {
                let is_new = self
                    .seen_control_ids
                    .lock()
                    .unwrap()
                    .insert(canon_id.clone());
                if is_new {
                    let count = {
                        let mut map = self.staged_attachments.lock().unwrap();
                        let list = map
                            .entry((weave_id.to_string(), scope_str.clone()))
                            .or_default();
                        list.extend(inline_atts);
                        list.len()
                    };
                    let notice_id = format!("staged_{scope_str}");
                    let mut notice = json!({
                        "type": "StagingNotice",
                        "id": notice_id,
                        "staged_count": count,
                        "summary": format!("📎 {count} attachment(s) staged — send your prompt to include them"),
                        "half_life": self.step_half_life_secs,
                        "no_branch?": true,
                        "notify": false,
                        "replace": true,
                        "replace_key": notice_id,
                    });
                    if let Some(ref p) = part_of {
                        notice["part_of"] = Value::String(p.clone());
                    }
                    let _ = self.driver.send_weave_assoc(weave_id, &notice).await;
                }
                continue;
            }

            if raw_text.trim().is_empty() {
                continue;
            }

            // Group weave gatekeeper: only reply if @mentioned by name/address or replying to the assistant
            let responds_to_id = extract_responds_to_id(item, content);
            if is_group_weave {
                let mentioned = is_bot_mentioned(&raw_text, &self.bot_name, &self.own_root_address);
                let replied_to_bot = responds_to_id
                    .as_deref()
                    .is_some_and(|rid| bot_item_ids.contains(rid));
                if !mentioned && !replied_to_bot {
                    continue;
                }
            }
            let clean_prompt = strip_bot_mention(&raw_text, &self.bot_name, &self.own_root_address);

            // Slash command shortcuts (`/status`, `/models`, `/streams`, `/deep`, `/standard`, `/effort ...`, `/persona ...`)
            if let Some((act, val)) = parse_slash_command(&clean_prompt) {
                let is_new = self
                    .seen_control_ids
                    .lock()
                    .unwrap()
                    .insert(canon_id.clone());
                if is_new {
                    self.handle_control_action(weave_id, part_of.as_deref(), &act, &val)
                        .await;
                }
                continue;
            }

            // Check DB idempotency (`WorkflowRun` ledger in `subverse.db`)
            let run_id = format!("run:{weave_id}:{canon_id}");
            if self.engine.has_run(&run_id) {
                continue;
            }

            // Serialize turns per `(weave_id, scope_str)` so thread history stays chronological
            let lock = {
                let mut g = self.scope_locks.lock().unwrap();
                g.entry((weave_id.to_string(), scope_str.clone()))
                    .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                    .clone()
            };

            let router = self.clone();
            let wid_owned = weave_id.to_string();
            let items_snapshot = items.clone();
            tokio::spawn(async move {
                let _guard = lock.lock().await;
                if router.engine.has_run(&run_id) {
                    return;
                }

                // If a run in this scope is paused in `waiting_input`, resume it first!
                if let Ok(Some(_)) = router
                    .engine
                    .resume_waiting_input_in_scope(
                        &wid_owned,
                        part_of.as_deref(),
                        &clean_prompt,
                    )
                    .await
                {
                    return;
                }

                let mut staged = {
                    router
                        .staged_attachments
                        .lock()
                        .unwrap()
                        .remove(&(wid_owned.clone(), scope_str.clone()))
                        .unwrap_or_default()
                };
                if !staged.is_empty() {
                    let notice_id = format!("staged_{scope_str}");
                    let _ = router
                        .driver
                        .send_weave_snippet(&wid_owned, &notice_id, "", Some("tombstone"))
                        .await;
                }
                staged.extend(inline_atts);

                let thread_messages = router.build_thread_messages(
                    &items_snapshot,
                    &canon_id,
                    part_of.as_deref(),
                    responds_to_id.as_deref(),
                    &clean_prompt,
                    &staged,
                );

                if let Err(err) = router
                    .engine
                    .start_turn(
                        &wid_owned,
                        part_of.as_deref(),
                        &canon_id,
                        Some(&author_id),
                        thread_messages,
                    )
                    .await
                {
                    let err_id = format!("err_{canon_id}");
                    let mut card = json!({
                        "type": "ReplyText",
                        "id": err_id,
                        "text": format!("⚠️ Assistant turn error: {err}"),
                        "no_branch?": true,
                        "notify": true,
                        "replace": true,
                        "replace_key": err_id,
                    });
                    if let Some(ref p) = part_of {
                        card["part_of"] = Value::String(p.clone());
                    }
                    let _ = router.driver.send_weave_assoc(&wid_owned, &card).await;
                }
            });
        }
    }

    fn build_thread_messages(
        &self,
        items: &[Value],
        current_id: &str,
        part_of: Option<&str>,
        responds_to_id: Option<&str>,
        clean_prompt: &str,
        staged: &[StagedAttachment],
    ) -> Vec<ChatMessage> {
        let mut history = Vec::new();
        for it in items {
            let Some(cid) = canonical_item_id(it) else {
                continue;
            };
            if cid == current_id {
                break;
            }
            let raw_content = it.get("content").unwrap_or(it);
            let unwrapped_holder = crate::scope_isolation::unwrap_assoc_value(raw_content);
            let content = unwrapped_holder.as_ref().unwrap_or(raw_content);
            let it_type = content
                .get("type")
                .or_else(|| it.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            if matches!(
                it_type,
                "AssistantControl" | "StagingNotice" | "AssistantStatus" | "Snippet" | "Thinking"
            ) {
                continue;
            }
            // Skip ephemeral thinking/tool cards (`💭`, `▶`, `✓`, `✗`) so context stays clean
            let Some(txt) = extract_user_text(it, content) else {
                continue;
            };
            let trimmed = txt.trim();
            if trimmed.starts_with("💭 ")
                || trimmed.starts_with("▶ `")
                || trimmed.starts_with("✓ `")
                || trimmed.starts_with("✗ `")
                || trimmed.starts_with("📡 Subscribed to shared stream")
            {
                continue;
            }

            let it_part_of = it
                .get("part_of")
                .or_else(|| content.get("part_of"))
                .and_then(Value::as_str);
            let in_same_thread = match part_of {
                Some(scope) => it_part_of == Some(scope) || cid == scope,
                None => it_part_of.is_none() || responds_to_id == Some(cid.as_str()),
            };
            if !in_same_thread {
                continue;
            }

            let is_bot =
                it.get("author_id").and_then(Value::as_str) == Some(&self.own_root_address);
            if is_bot {
                history.push(ChatMessage::assistant(trimmed.to_string(), &[]));
            } else {
                history.push(ChatMessage::user(trimmed.to_string()));
            }
        }

        // Keep most recent 24 conversational turns
        if history.len() > 24 {
            let drop_n = history.len() - 24;
            history.drain(0..drop_n);
        }

        let mut prompt_with_files = clean_prompt.to_string();
        let mut image_urls = Vec::new();
        for att in staged {
            if att.mime_type.starts_with("image/") {
                let b64 = base64::engine::general_purpose::STANDARD.encode(&att.bytes);
                image_urls.push(format!("data:{};base64,{b64}", att.mime_type));
            } else if let Ok(utf8) = std::str::from_utf8(&att.bytes) {
                let capped: String = utf8.chars().take(16_000).collect();
                prompt_with_files.push_str(&format!(
                    "\n\n### Attached File: `{}` ({})\n```\n{}\n```",
                    att.filename, att.mime_type, capped
                ));
            }
        }
        history.push(ChatMessage::user_multimodal(prompt_with_files, &image_urls));
        history
    }

    async fn extract_attachment(
        &self,
        canon_id: &str,
        content: &Value,
        field_label: &str,
    ) -> Option<StagedAttachment> {
        let ctype = content
            .get("type")
            .and_then(Value::as_str)?
            .trim()
            .to_ascii_lowercase();
        let is_anon_label = matches!(
            field_label.trim().to_ascii_lowercase().as_str(),
            "" | "image"
                | "images"
                | "photo"
                | "photos"
                | "screenshot"
                | "screenshots"
                | "media"
                | "attachment"
                | "attachments"
                | "file"
                | "files"
                | "audio"
                | "voice"
                | "video"
                | "hero_image"
        );
        if matches!(ctype.as_str(), "person" | "contact" | "calendarevent" | "location" | "postaladdress" | "geopoint") {
            let (mut fname, mime, bytes) = if matches!(ctype.as_str(), "person" | "contact") {
                if let Some(vcf) = content.get("vcard").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    (format!("{canon_id}.vcf"), "text/vcard".to_string(), vcf.as_bytes().to_vec())
                } else {
                    (format!("{canon_id}.json"), "application/json".to_string(), serde_json::to_vec_pretty(content).ok()?)
                }
            } else if ctype == "calendarevent" {
                if let Some(ics) = content.get("ics").and_then(Value::as_str).filter(|s| !s.trim().is_empty()) {
                    (format!("{canon_id}.ics"), "text/calendar".to_string(), ics.as_bytes().to_vec())
                } else {
                    (format!("{canon_id}.json"), "application/json".to_string(), serde_json::to_vec_pretty(content).ok()?)
                }
            } else {
                (format!("{canon_id}.json"), "application/json".to_string(), serde_json::to_vec_pretty(content).ok()?)
            };
            if !is_anon_label {
                fname = format!("{}_{fname}", field_label.trim());
            }
            return Some(StagedAttachment {
                filename: fname,
                mime_type: mime,
                bytes,
            });
        }
        if !matches!(
            ctype.as_str(),
            "image"
                | "photo"
                | "audio"
                | "voice"
                | "voicenote"
                | "video"
                | "file"
                | "fileattachment"
                | "attachment"
                | "storedfile"
                | "rawfile"
        ) {
            return None;
        }
        let mut filename = content
            .get("filename")
            .or_else(|| content.get("name"))
            .or_else(|| content.get("alt"))
            .or_else(|| content.get("title"))
            .and_then(Value::as_str)
            .unwrap_or(canon_id)
            .to_string();
        if !is_anon_label {
            filename = format!("{}_{filename}", field_label.trim());
        }
        let default_mime = if matches!(ctype.as_str(), "image" | "photo") {
            "image/png"
        } else if matches!(ctype.as_str(), "audio" | "voice" | "voicenote") {
            "audio/flac"
        } else if ctype == "video" {
            "video/mp4"
        } else {
            "application/octet-stream"
        };
        let mime_type = content
            .get("mime_type")
            .or_else(|| content.get("mime-type"))
            .and_then(Value::as_str)
            .unwrap_or(default_mime)
            .to_string();

        let bytes = self.driver.export_any_attachment_bytes(content).await.ok()?;
        Some(StagedAttachment {
            filename,
            mime_type,
            bytes,
        })
    }

    fn extract_message_parts<'a>(
        &'a self,
        canon_id: &'a str,
        value: &'a Value,
        field_label: &'a str,
        depth: u8,
    ) -> Pin<Box<dyn Future<Output = (String, Vec<StagedAttachment>)> + Send + 'a>> {
        Box::pin(async move {
            if depth > 6 || value.is_null() {
                return (String::new(), Vec::new());
            }
            if let Some(s) = value.as_str() {
                let t = s.trim();
                if t.is_empty() || matches!(t, "✅" | "🔳") {
                    return (String::new(), Vec::new());
                }
                return (t.to_string(), Vec::new());
            }
            if let Some(unwrapped) = crate::scope_isolation::unwrap_assoc_value(value) {
                return self
                    .extract_message_parts(canon_id, &unwrapped, field_label, depth + 1)
                    .await;
            }
            if let Some(arr) = value.as_array() {
                let mut texts = Vec::new();
                let mut atts = Vec::new();
                for (idx, elem) in arr.iter().enumerate() {
                    let sub_id = format!("{canon_id}_{idx}");
                    let (st, sa) = self
                        .extract_message_parts(&sub_id, elem, field_label, depth + 1)
                        .await;
                    if !st.is_empty() {
                        texts.push(st);
                    }
                    atts.extend(sa);
                }
                return (texts.join("\n\n"), atts);
            }
            let Some(obj) = value.as_object() else {
                return (String::new(), Vec::new());
            };
            if let Some(att) = self.extract_attachment(canon_id, value, field_label).await {
                return (String::new(), vec![att]);
            }
            let ctype = obj
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if matches!(
                ctype.as_str(),
                "document" | "documentsummary" | "article" | "blogpost"
            ) {
                let hydrated = if obj.get("doc_stream_id").is_some() && obj.get("body").is_none() {
                    self.driver.export_substream_document(value).await
                } else {
                    None
                };
                let eff_obj = hydrated
                    .as_ref()
                    .and_then(Value::as_object)
                    .unwrap_or(obj);
                let mut atts = Vec::new();
                if let Some(att_arr) = eff_obj.get("attachments").and_then(Value::as_array) {
                    for (idx, a_val) in att_arr.iter().enumerate() {
                        let sub_id = format!("{canon_id}_att{idx}");
                        let (_, sa) = self
                            .extract_message_parts(&sub_id, a_val, "", depth + 1)
                            .await;
                        atts.extend(sa);
                    }
                }
                let title = eff_obj
                    .get("title")
                    .or_else(|| obj.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let body = eff_obj
                    .get("body")
                    .or_else(|| eff_obj.get("markdown"))
                    .or_else(|| eff_obj.get("text"))
                    .or_else(|| obj.get("summary"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                let txt = if !title.is_empty() && !body.is_empty() {
                    format!("# {title}\n\n{body}")
                } else if !body.is_empty() {
                    body.to_string()
                } else {
                    title.to_string()
                };
                return (txt, atts);
            }

            let mut prose_parts = Vec::new();
            let mut kv_parts = Vec::new();
            let mut atts = Vec::new();
            for (k, v) in obj {
                let klow = k.to_ascii_lowercase();
                if matches!(
                    klow.as_str(),
                    "type"
                        | "id"
                        | "doc_id"
                        | "audio_id"
                        | "part_of"
                        | "responds_to"
                        | "reply_to"
                        | "no_branch?"
                        | "no_branch"
                        | "branch_on_input?"
                        | "branch_on_input"
                        | "scope?"
                        | "is_scope"
                        | "replace"
                        | "replace_key"
                        | "half_life"
                        | "half_life_seconds"
                        | "notify"
                        | "notify?"
                        | "sent_at"
                        | "published_at"
                        | "timestamp"
                        | "author"
                        | "author_id"
                        | "author_name"
                        | "format"
                        | "markdown?"
                        | "citations"
                        | "reading_time_mins"
                ) {
                    continue;
                }
                if let Some(s) = v.as_str() {
                    let sv = s.trim();
                    if sv.is_empty() || matches!(sv, "✅" | "🔳") {
                        continue;
                    }
                    if matches!(
                        klow.as_str(),
                        "text"
                            | "body"
                            | "prompt"
                            | "message"
                            | "caption"
                            | "note"
                            | "comment"
                            | "description"
                            | "summary"
                            | "question"
                            | "content"
                            | "title"
                    ) {
                        prose_parts.push(sv.to_string());
                    } else {
                        kv_parts.push(format!("{k}: {sv}"));
                    }
                } else if v.is_number() || v.is_boolean() {
                    kv_parts.push(format!("{k}: {v}"));
                } else if v.is_object() || v.is_array() {
                    let sub_id = format!("{canon_id}_{k}");
                    let (st, sa) = self
                        .extract_message_parts(&sub_id, v, k.as_str(), depth + 1)
                        .await;
                    atts.extend(sa);
                    if !st.is_empty() {
                        prose_parts.push(st);
                    }
                }
            }
            if prose_parts.is_empty() && kv_parts.is_empty() {
                return (String::new(), atts);
            }
            let mut sections = Vec::new();
            if !prose_parts.is_empty() {
                sections.push(prose_parts.join("\n\n"));
            }
            if !kv_parts.is_empty() {
                sections.push(kv_parts.join("\n"));
            }
            (sections.join("\n\n"), atts)
        })
    }

    async fn handle_control_action(
        &self,
        weave_id: &str,
        part_of: Option<&str>,
        action: &str,
        value: &str,
    ) {
        let eff_scope = part_of.unwrap_or(weave_id);
        let mut settings: ScopeSettings = self.engine.load_scope_settings(weave_id, eff_scope);

        let status_note = match action {
            "set_effort" => {
                settings.effort = value.to_string();
                let _ = self.engine.save_scope_settings(&settings).await;
                format!("Thinking effort set to **{}**.", settings.effort)
            }
            "set_research" => {
                settings.research_mode = ResearchMode::from_str_lossy(value);
                let _ = self.engine.save_scope_settings(&settings).await;
                let (s, p) = settings.research_mode.limits();
                format!(
                    "Research mode set to **{}** ({s} searches / {p} scrapes per turn).",
                    settings.research_mode.as_str()
                )
            }
            "set_persona" => {
                settings.agent_persona_id = value.to_string();
                let _ = self.engine.save_scope_settings(&settings).await;
                format!("Active persona set to `{}`.", settings.agent_persona_id)
            }
            "set_model" => {
                settings.model = if value.is_empty() || value == "auto" {
                    None
                } else {
                    Some(value.to_string())
                };
                let _ = self.engine.save_scope_settings(&settings).await;
                format!(
                    "Active model set to `{}`.",
                    settings
                        .model
                        .as_deref()
                        .unwrap_or(&self.localai.config().large_model)
                )
            }
            "list_models" => match self.localai.list_models().await {
                Ok(models) if !models.is_empty() => format!(
                    "Models available on `{}`:\n{}",
                    self.localai.config().api_root(),
                    models
                        .iter()
                        .map(|m| format!("- `{m}`"))
                        .collect::<Vec<_>>()
                        .join("\n")
                ),
                Ok(_) => "LocalAI returned an empty model list.".to_string(),
                Err(e) => format!("Failed querying LocalAI `/v1/models`: {e}"),
            },
            "shared_streams" => {
                let streams = self
                    .isolation
                    .list_visible_streams(weave_id)
                    .unwrap_or_default();
                if streams.is_empty() {
                    "No external streams shared into this conversation scope yet. Push any stream onto your stack and tap `share-stream` + `send`.".to_string()
                } else {
                    let lines: Vec<String> = streams
                        .iter()
                        .map(|s| {
                            format!(
                                "- **{}** (`{}`) — {} nodes, {} edges",
                                s.title, s.stream_id, s.live_nodes, s.live_edges
                            )
                        })
                        .collect();
                    format!(
                        "Streams visible in `{}`:\n{}",
                        weave_id,
                        lines.join("\n")
                    )
                }
            }
            _ => {
                let streams = self
                    .isolation
                    .list_visible_streams(weave_id)
                    .unwrap_or_default();
                let active_model = settings
                    .model
                    .as_deref()
                    .unwrap_or(&self.localai.config().large_model);
                format!(
                    "**{} Status**\n- Model: `{active_model}` (`{}`)\n- Persona: `{}`\n- Effort: `{}`\n- Research budget: `{}`\n- Visible shared streams: `{}`",
                    self.bot_name,
                    self.localai.config().api_root(),
                    settings.agent_persona_id,
                    settings.effort,
                    settings.research_mode.as_str(),
                    streams.len()
                )
            }
        };

        let card_id = format!("status_{eff_scope}");
        let mut card = json!({
            "type": "ReplyText",
            "id": card_id,
            "text": status_note,
            "half_life": self.step_half_life_secs,
            "no_branch?": true,
            "notify": false,
            "replace": true,
            "replace_key": card_id,
        });
        if let Some(p) = part_of {
            card["part_of"] = Value::String(p.to_string());
        }
        let _ = self.driver.send_weave_assoc(weave_id, &card).await;
    }
}

fn canonical_item_id(item: &Value) -> Option<String> {
    let content = item.get("content").unwrap_or(item);
    for cand in [
        content.get("id"),
        content.get("doc_id"),
        item.get("id"),
        item.get("doc_id"),
    ] {
        if let Some(s) = cand.and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_user_text(item: &Value, content: &Value) -> Option<String> {
    if let Some(s) = content.as_str() {
        return Some(s.to_string());
    }
    let ctype = content
        .get("type")
        .or_else(|| item.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("");
    if ctype == "Document" {
        let title = content.get("title").and_then(Value::as_str).unwrap_or("");
        let body = content.get("body").and_then(Value::as_str).unwrap_or("");
        if !body.is_empty() {
            return Some(if title.is_empty() {
                body.to_string()
            } else {
                format!("# {title}\n\n{body}")
            });
        }
    }
    for field in ["text", "body", "message", "caption"] {
        if let Some(s) = content.get(field).or_else(|| item.get(field)).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn extract_responds_to_id(item: &Value, content: &Value) -> Option<String> {
    let raw = item
        .get("responds_to")
        .or_else(|| content.get("responds_to"))?;
    if let Some(s) = raw.as_str() {
        return Some(s.trim().to_string()).filter(|s| !s.is_empty());
    }
    raw.get("target_id")
        .or_else(|| raw.get("id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn is_bot_mentioned(text: &str, bot_name: &str, root_addr: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let name_lower = bot_name.trim().to_ascii_lowercase();
    if !name_lower.is_empty() && lower.contains(&name_lower) {
        return true;
    }
    if !root_addr.is_empty() && text.contains(root_addr) {
        return true;
    }
    false
}

fn strip_bot_mention(text: &str, bot_name: &str, root_addr: &str) -> String {
    let mut s = text.to_string();
    if !root_addr.is_empty() {
        s = s.replace(root_addr, "");
    }
    let at_name = format!("@{bot_name}");
    if s.to_ascii_lowercase().starts_with(&at_name.to_ascii_lowercase()) {
        s = s[at_name.len()..].trim_start_matches([':', ',', ' ']).to_string();
    } else if s
        .to_ascii_lowercase()
        .starts_with(&bot_name.to_ascii_lowercase())
    {
        let rest = &s[bot_name.len()..];
        if rest.starts_with([':', ',']) {
            s = rest[1..].trim().to_string();
        }
    }
    s.trim().to_string()
}

fn parse_slash_command(text: &str) -> Option<(String, String)> {
    let trimmed = text.trim();
    if !trimmed.starts_with('/') {
        return None;
    }
    let mut parts = trimmed.splitn(2, char::is_whitespace);
    let cmd = parts.next()?.to_ascii_lowercase();
    let arg = parts.next().unwrap_or("").trim();
    match cmd.as_str() {
        "/status" => Some(("status".to_string(), "now".to_string())),
        "/models" => Some(("list_models".to_string(), "now".to_string())),
        "/streams" => Some(("shared_streams".to_string(), "now".to_string())),
        "/deep" => Some(("set_research".to_string(), "deep".to_string())),
        "/standard" => Some(("set_research".to_string(), "standard".to_string())),
        "/effort" if matches!(arg, "none" | "low" | "medium" | "high") => {
            Some(("set_effort".to_string(), arg.to_string()))
        }
        "/model" if !arg.is_empty() => Some(("set_model".to_string(), arg.to_string())),
        "/persona" => {
            let pid = match arg {
                "assistant" | "exec" => "persona_executive_assistant",
                "researcher" | "research" | "debater" => "persona_researcher",
                "writer" | "writing" => "persona_writing_partner",
                "therapist" => "persona_therapist",
                other if !other.is_empty() => other,
                _ => return None,
            };
            Some(("set_persona".to_string(), pid.to_string()))
        }
        _ => None,
    }
}
