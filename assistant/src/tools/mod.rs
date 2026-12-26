//! Typed async Tool registry, `schemars` OpenAI JSON-schema builder, shared root-turn
//! research budget enforcement, and system prompt construction.

use crate::kcats_driver::KcatsDriver;
use crate::localai::{LocalAiClient, ToolSpec};
use crate::scope_isolation::{ScopeIsolationManager, VisibleStreamSummary};
use graph_store::GraphStore;
use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

pub mod graph_rag;
pub mod web;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ResearchMode {
    Standard,
    Deep,
}

impl Default for ResearchMode {
    fn default() -> Self {
        Self::Standard
    }
}

impl ResearchMode {
    pub fn limits(self) -> (u32, u32) {
        match self {
            Self::Standard => (3, 5),
            Self::Deep => (8, 14),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Standard => "standard",
            Self::Deep => "deep",
        }
    }

    pub fn from_str_lossy(s: &str) -> Self {
        if s.trim().eq_ignore_ascii_case("deep") {
            Self::Deep
        } else {
            Self::Standard
        }
    }
}

#[derive(Debug, Default)]
struct BudgetCounts {
    searches: u32,
    scrapes: u32,
}

/// Shared across a root `WorkflowRun` and any child sub-task runs so sub-tasks
/// cannot multiply web search/scrape budgets beyond the turn limit.
#[derive(Clone)]
pub struct ResearchBudget {
    mode: ResearchMode,
    counts: Arc<Mutex<BudgetCounts>>,
}

impl ResearchBudget {
    pub fn new(mode: ResearchMode, initial_searches: u32, initial_scrapes: u32) -> Self {
        Self {
            mode,
            counts: Arc::new(Mutex::new(BudgetCounts {
                searches: initial_searches,
                scrapes: initial_scrapes,
            })),
        }
    }

    pub fn snapshot(&self) -> (u32, u32) {
        let g = self.counts.lock().unwrap();
        (g.searches, g.scrapes)
    }

    pub fn try_consume_search(&self) -> Result<(u32, u32), String> {
        let (max_searches, _) = self.mode.limits();
        let mut g = self.counts.lock().unwrap();
        if g.searches >= max_searches {
            return Err(format!(
                "Search budget exhausted ({max_searches}/{max_searches} searches used in {} mode). Synthesize findings from existing results or note what remains unverified.",
                self.mode.as_str()
            ));
        }
        g.searches += 1;
        Ok((g.searches, max_searches))
    }

    pub fn try_consume_scrape(&self) -> Result<(u32, u32), String> {
        let (_, max_scrapes) = self.mode.limits();
        let mut g = self.counts.lock().unwrap();
        if g.scrapes >= max_scrapes {
            return Err(format!(
                "Webpage scrape budget exhausted ({max_scrapes}/{max_scrapes} scrapes used in {} mode). Synthesize findings from pages already fetched.",
                self.mode.as_str()
            ));
        }
        g.scrapes += 1;
        Ok((g.scrapes, max_scrapes))
    }
}

/// Hook allowing `spawn_subtask` or `ask_graph` to execute as a persisted child `WorkflowRun`
/// inside `StateGraphEngine` while enforcing `depth < max_depth`. Returns `(child_run_id, summary)`.
pub trait SubtaskExecutor: Send + Sync {
    fn run_subtask<'a>(
        &'a self,
        parent_ctx: &'a ToolExecContext,
        call_id: &'a str,
        workflow_id: &'a str,
        goal: String,
    ) -> Pin<Box<dyn Future<Output = Result<(String, String), String>> + Send + 'a>>;
}

#[derive(Clone)]
pub struct ToolExecContext {
    pub run_id: String,
    pub root_run_id: String,
    pub depth: u32,
    pub max_depth: u32,
    pub weave_id: String,
    pub scope_id: Option<String>,
    pub scope_key: String,
    pub scope_model: Option<String>,
    pub scope_effort: Option<String>,
    pub budget: ResearchBudget,
    pub store: Arc<Mutex<GraphStore>>,
    pub isolation: Arc<ScopeIsolationManager>,
    pub localai: LocalAiClient,
    pub kcats: Option<KcatsDriver>,
    pub subtask_executor: Option<Arc<dyn SubtaskExecutor>>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ToolOutput {
    pub content: String,
    pub preview: Option<String>,
    pub topic_change: Option<String>,
    pub child_run_id: Option<String>,
}

impl ToolOutput {
    pub fn text(content: impl Into<String>) -> Self {
        let s = content.into();
        let preview = summarize_line(&s, 140);
        Self {
            content: s,
            preview: Some(preview),
            topic_change: None,
            child_run_id: None,
        }
    }
}

pub fn summarize_line(s: &str, max_chars: usize) -> String {
    let single = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if single.chars().count() <= max_chars {
        single
    } else {
        let head: String = single.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{head}…")
    }
}

pub trait AgentTool: Send + Sync {
    fn name(&self) -> &str;
    fn description(&self) -> &str;
    fn parameters_schema(&self) -> Value;
    fn allow_at_depth(&self, _depth: u32, _max_depth: u32) -> bool {
        true
    }
    fn call<'a>(
        &'a self,
        ctx: &'a ToolExecContext,
        call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>>;
}

pub fn json_schema_for<T: JsonSchema>() -> Value {
    let root = schema_for!(T);
    let mut val = serde_json::to_value(&root).unwrap_or_else(|_| json!({ "type": "object" }));
    if let Some(obj) = val.as_object_mut() {
        obj.remove("$schema");
        obj.remove("title");
    }
    val
}

#[derive(Default, Clone)]
pub struct ToolRegistry {
    tools: HashMap<String, Arc<dyn AgentTool>>,
    order: Vec<String>,
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, tool: Arc<dyn AgentTool>) {
        let name = tool.name().to_string();
        if !self.tools.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.tools.insert(name, tool);
    }

    pub fn get(&self, name: &str) -> Option<Arc<dyn AgentTool>> {
        self.tools.get(name).cloned().or_else(|| match name {
            // Backward-compatible aliases if a local model uses mybot's legacy names
            "search" => self.tools.get("web_search").cloned(),
            "scrape_url" => self.tools.get("scrape_webpage").cloned(),
            "topic" => self.tools.get("signal_topic_change").cloned(),
            _ => None,
        })
    }

    pub fn specs_for_depth(&self, depth: u32, max_depth: u32) -> Vec<ToolSpec> {
        let mut out = Vec::new();
        for name in &self.order {
            if let Some(t) = self.tools.get(name) {
                if t.allow_at_depth(depth, max_depth) {
                    out.push(ToolSpec::function(
                        t.name(),
                        t.description(),
                        t.parameters_schema(),
                    ));
                }
            }
        }
        out
    }
}

/// Depth-bounded sub-task delegation tool (`spawn_subtask`).
/// Automatically hidden when `depth + 1 >= max_depth` and deterministically rejected if called at max depth.
pub struct SpawnSubtaskTool;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct SpawnSubtaskArgs {
    /// Clear, self-contained objective for the focused sub-task (e.g., "Research and summarize benchmarks for X with source URLs").
    pub goal: String,
}

impl AgentTool for SpawnSubtaskTool {
    fn name(&self) -> &str {
        "spawn_subtask"
    }

    fn description(&self) -> &str {
        "Delegates a focused sub-question or parallel research branch into an isolated child WorkflowRun so raw search/scrape text does not bloat the main conversation, returning a concise cited summary."
    }

    fn parameters_schema(&self) -> Value {
        json_schema_for::<SpawnSubtaskArgs>()
    }

    fn allow_at_depth(&self, depth: u32, max_depth: u32) -> bool {
        depth + 1 < max_depth
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolExecContext,
        call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
        Box::pin(async move {
            if ctx.depth + 1 >= ctx.max_depth {
                return Err(format!(
                    "Sub-task depth limit reached (depth {} / max_depth {}). Execute leaf tools directly instead of spawning deeper sub-tasks.",
                    ctx.depth, ctx.max_depth
                ));
            }
            let parsed: SpawnSubtaskArgs = serde_json::from_value(args)
                .map_err(|e| format!("invalid spawn_subtask arguments: {e}"))?;
            let Some(ref exec) = ctx.subtask_executor else {
                return Err("sub-task executor is not configured on this context".to_string());
            };
            let (child_run_id, summary) = exec
                .run_subtask(ctx, call_id, "wf_subtask", parsed.goal.clone())
                .await?;
            Ok(ToolOutput {
                preview: Some(summarize_line(&summary, 140)),
                content: summary,
                topic_change: None,
                child_run_id: Some(child_run_id),
            })
        })
    }
}

pub fn build_system_prompt(
    bot_name: &str,
    persona_system_prompt: Option<&str>,
    research_mode: ResearchMode,
    visible_streams: &[VisibleStreamSummary],
    is_subtask: bool,
) -> String {
    let (max_searches, max_scrapes) = research_mode.limits();
    let persona_section = persona_system_prompt
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("You are a direct, rigorous technical thought partner and research assistant.");

    let streams_section = if visible_streams.is_empty() {
        "No external user streams are shared into this conversation scope yet (only loaded ontologies and conversation items).".to_string()
    } else {
        let lines: Vec<String> = visible_streams
            .iter()
            .take(20)
            .map(|s| {
                format!(
                    "- `{}` (id: `{}`, {} nodes, {} edges)",
                    s.title, s.stream_id, s.live_nodes, s.live_edges
                )
            })
            .collect();
        format!(
            "Streams currently shared into this conversation's isolated Graph DB scope (queryable via `ask_graph`):\n{}",
            lines.join("\n")
        )
    };

    let scope_role = if is_subtask {
        "You are executing a focused child sub-task. Gather the exact facts needed, verify sources, and return a dense, well-cited synthesis to the parent workflow."
    } else {
        "You operate natively inside Subverse encrypted P2P weaves (1:1 DMs and group conversations) with scoped threads (`part_of`) and graph-backed streams."
    };

    format!(
        "## Identity & Role\n\
You are {bot_name}.\n\
{persona_section}\n\
{scope_role}\n\n\
## Graph Context & Shared Streams\n\
{streams_section}\n\
- Use `ask_graph` whenever a question may relate to people, organizations, notes, events, documents, or datasets in the user's shared Subverse streams.\n\n\
## Operational & Cognitive Search Protocol\n\
1. **Parallelism is mandatory**: When multiple independent lookups are needed (e.g. scraping 3 promising URLs from search results, or querying `ask_graph` alongside `web_search`), invoke those tools together in the SAME turn.\n\
2. **Never invent URLs**: Only pass URLs to `scrape_webpage` that came verbatim from the user or from `web_search` results.\n\
3. **Fast, Decisive Research Protocol**:\n\
   - *Stop early once you have enough facts*: Aim to finish standard questions in 1–2 parallel tool rounds (2–3 strong sources). Do NOT keep chasing 403/paywalled URLs or running extra searches once you can answer accurately.\n\
   - *Smart Budgeting*: Research budget for this turn is **{max_searches} web searches** and **{max_scrapes} webpage scrapes** ({mode} mode). If a page lacks relevant facts or returns 403, move on and synthesize from what succeeded; note honestly if anything remained unverified.\n\
4. **Strict Citations**:\n\
   - Always cite external web facts inline at the end of the relevant paragraph as `[Title](URL)`.\n\
   - When citing entities from `ask_graph`, include their human name (and node/document reference when helpful).\n\
5. **Communication Style**:\n\
   - Skip sycophantic filler openers; go straight to the substantive answer using clear Markdown (headings, tables, fenced code blocks where helpful).",
        mode = research_mode.as_str()
    )
}
