//! Rust port of `graph_node/test_qwen_cypher.py` and `schema_discovery.py`, strictly
//! confined to `persona_root = Some(scope_key)` (`scope:<weave_id>`).
//!
//! Pipeline stages (executable step-by-step inside `wf_graph_query` or via `ask_graph`):
//! 1. Scoped Grounding: FTS5 + exact ID / Person / Organization seeds + degree-normalized
//!    `spreading_activation` separating data nodes/paths from schema elements.
//! 2. Optional Fast Short-Circuit (`reasoning_effort = "none"`) for 1-2 hop non-aggregate queries.
//! 3. Multi-Round `SchemaDiscoverer` (stemming + alias ranking + template edges + LLM sufficiency check).
//! 4. Text2Cypher Generation + Pre-Execution Validation (`compile_cypher_to_sql` + label/relation checks)
//!    + Scoped Execution with bounded self-healing repair loop.

use crate::localai::{ChatMessage, CompletionRequest, LocalAiClient};
use crate::tools::{json_schema_for, summarize_line, AgentTool, ToolExecContext, ToolOutput};
use graph_store::{
    compile_cypher_to_sql, ActivatedNode, ActivationConfig, CompileConfig, GraphStore,
};
use regex::Regex;
use rusqlite::params;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};

const SCHEMA_META_TYPES: &[&str] = &[
    "Type",
    "NodeType",
    "RelationType",
    "DerivedRelation",
    "ValueType",
    "SchemaStream",
    "NamedQuery",
    "PathSummary",
    "QueryFunction",
];

/// Internal workflow engine metadata types that live in schema/system streams and should not
/// crowd out user data anchors during conversational pre-grounding.
const INTERNAL_ENGINE_TYPES: &[&str] = &[
    "State",
    "Workflow",
    "AgentPersona",
    "WorkflowRun",
    "WorkflowStep",
    "ToolCall",
];

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "how"
            | "many"
            | "what"
            | "who"
            | "whom"
            | "whose"
            | "where"
            | "when"
            | "why"
            | "which"
            | "is"
            | "are"
            | "was"
            | "were"
            | "be"
            | "been"
            | "being"
            | "do"
            | "does"
            | "did"
            | "done"
            | "can"
            | "could"
            | "would"
            | "should"
            | "will"
            | "shall"
            | "may"
            | "might"
            | "must"
            | "tell"
            | "me"
            | "us"
            | "please"
            | "in"
            | "on"
            | "at"
            | "to"
            | "for"
            | "of"
            | "with"
            | "about"
            | "my"
            | "our"
            | "your"
            | "his"
            | "her"
            | "their"
            | "its"
            | "the"
            | "a"
            | "an"
            | "and"
            | "or"
            | "that"
            | "this"
            | "these"
            | "those"
            | "show"
            | "find"
            | "list"
            | "get"
            | "give"
            | "all"
            | "any"
            | "some"
            | "not"
            | "no"
            | "none"
            | "have"
            | "has"
            | "had"
            | "from"
            | "by"
            | "into"
            | "lives"
            | "live"
            | "living"
    )
}

pub fn get_stems(word: &str) -> Vec<String> {
    let mut stems = vec![word.to_string()];
    if word.ends_with("ies") && word.len() > 4 {
        stems.push(format!("{}y", &word[..word.len() - 3]));
    } else if word.ends_with("es") && word.len() > 4 {
        stems.push(word[..word.len() - 1].to_string());
        stems.push(word[..word.len() - 2].to_string());
    } else if word.ends_with('s') && !word.ends_with("ss") && word.len() > 3 {
        stems.push(word[..word.len() - 1].to_string());
    } else if word.ends_with("ing") && word.len() > 5 {
        let base = &word[..word.len() - 3];
        stems.push(base.to_string());
        stems.push(format!("{base}e"));
    }
    let mut uniq = Vec::new();
    for s in stems {
        if !uniq.contains(&s) {
            uniq.push(s);
        }
    }
    uniq
}

pub fn extract_keywords(query: &str) -> Vec<String> {
    static TOK_RE: OnceLock<Regex> = OnceLock::new();
    static QUOTE_RE: OnceLock<Regex> = OnceLock::new();
    let tok_re = TOK_RE.get_or_init(|| Regex::new(r"[A-Za-z0-9_-]+").unwrap());
    let quote_re = QUOTE_RE.get_or_init(|| Regex::new(r#""([^"]+)""#).unwrap());

    let clean = query.replace("'s", "").replace("’s", "");
    let mut keywords = Vec::new();
    for m in tok_re.find_iter(&clean) {
        let tl = m.as_str().to_ascii_lowercase();
        if tl.len() >= 2 && !is_stopword(&tl) {
            for stem in get_stems(&tl) {
                if !keywords.contains(&stem) {
                    keywords.push(stem);
                }
            }
        }
    }
    for cap in quote_re.captures_iter(query) {
        if let Some(m) = cap.get(1) {
            let p = m.as_str().trim().to_ascii_lowercase();
            if !p.is_empty() && !keywords.contains(&p) {
                keywords.push(p);
            }
        }
    }
    keywords
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct GroundingReport {
    pub data_anchors: Vec<ActivatedNode>,
    pub schema_anchors: Vec<ActivatedNode>,
    pub formatted_context: String,
}

/// Extracts FTS5 + exact ID / Person / Organization seeds strictly within `scope_key`
/// (`persona_streams`) and runs degree-normalized `spreading_activation`.
pub fn ground_query_scoped(
    store: &Arc<Mutex<GraphStore>>,
    scope_key: &str,
    query: &str,
) -> Result<GroundingReport, String> {
    static CAP_RE: OnceLock<Regex> = OnceLock::new();
    static ID_RE: OnceLock<Regex> = OnceLock::new();
    static WORD_RE: OnceLock<Regex> = OnceLock::new();
    let cap_re =
        CAP_RE.get_or_init(|| Regex::new(r"\b[A-Z][a-z]+(?:\s+[A-Z][a-z]+)*\b").unwrap());
    let id_re = ID_RE.get_or_init(|| Regex::new(r"[A-Za-z0-9_:-]+").unwrap());
    let word_re = WORD_RE.get_or_init(|| Regex::new(r"\w+").unwrap());

    let clean_possessive = query.replace("'s", "").replace("’s", "");
    let content_tokens: Vec<String> = word_re
        .find_iter(&clean_possessive)
        .map(|m| m.as_str().to_string())
        .filter(|w| w.len() >= 3 && !is_stopword(&w.to_ascii_lowercase()))
        .collect();

    let guard = store
        .lock()
        .map_err(|_| "GraphStore mutex poisoned".to_string())?;

    let mut fts_ids: Vec<String> = Vec::new();
    for m in cap_re.find_iter(query) {
        let phrase = m.as_str().trim();
        if !is_stopword(&phrase.to_ascii_lowercase()) {
            if let Ok(hits) = guard.fts_search_scoped(phrase, Some(scope_key)) {
                fts_ids.extend(hits.into_iter().take(6));
            }
        }
    }
    if !content_tokens.is_empty() {
        let joined = content_tokens.join(" ");
        if let Ok(hits) = guard.fts_search_scoped(&joined, Some(scope_key)) {
            fts_ids.extend(hits.into_iter().take(6));
        }
    }

    // 1. Scoped exact ID matches (since `id` is unindexed in `nodes_fts`)
    let mut id_seeds = Vec::new();
    let mut seen_seed = HashSet::new();
    for m in id_re.find_iter(&clean_possessive) {
        let tok = m.as_str();
        if !(tok.contains('_') || tok.contains('-') || tok.contains(':') || tok.len() >= 8) {
            continue;
        }
        let found: Option<String> = guard
            .connection()
            .query_row(
                "SELECT cn.id
                 FROM current_nodes cn
                 WHERE cn.id = ?1
                   AND (cn._stream_kind = 'schema'
                        OR cn.identity_id IN (SELECT stream_row_id FROM persona_streams WHERE persona_root = ?2))
                 LIMIT 1",
                params![tok, scope_key],
                |r| r.get(0),
            )
            .ok();
        if let Some(id) = found {
            if seen_seed.insert(id.clone()) {
                id_seeds.push(id);
            }
        }
    }

    // 2. Scoped Person / Organization substring matches + per-token FTS
    let mut entity_seeds = Vec::new();
    for tok in &content_tokens {
        let pat = format!("%{}%", tok.to_ascii_lowercase());
        if let Ok(mut stmt) = guard.connection().prepare(
            "SELECT cn.id
             FROM current_nodes cn
             WHERE cn.type IN ('Person', 'Organization', 'SubverseIdentity')
               AND lower(cn.name) LIKE ?1
               AND cn.identity_id IN (SELECT stream_row_id FROM persona_streams WHERE persona_root = ?2)
             LIMIT 3",
        ) {
            if let Ok(rows) = stmt.query_map(params![pat, scope_key], |r| r.get::<_, String>(0)) {
                for id in rows.flatten() {
                    if seen_seed.insert(id.clone()) {
                        entity_seeds.push(id);
                    }
                }
            }
        }
        if let Ok(hits) = guard.fts_search_scoped(tok, Some(scope_key)) {
            fts_ids.extend(hits.into_iter().take(3));
        }
    }

    let mut ordered_seeds = Vec::new();
    let mut dedup = HashSet::new();
    let pool: Vec<String> = if !id_seeds.is_empty() {
        id_seeds.into_iter().chain(entity_seeds).collect()
    } else {
        entity_seeds.into_iter().chain(fts_ids).collect()
    };
    for sid in pool {
        if dedup.insert(sid.clone()) {
            ordered_seeds.push(sid);
        }
        if ordered_seeds.len() >= 8 {
            break;
        }
    }

    if ordered_seeds.is_empty() {
        return Ok(GroundingReport::default());
    }

    let activated = guard
        .spreading_activation(
            &ordered_seeds,
            &ActivationConfig {
                max_depth: 3,
                limit: 20,
                include_schema: true,
                schema_limit: 8,
                persona_root: Some(scope_key.to_string()),
                ..ActivationConfig::default()
            },
        )
        .map_err(|e| format!("spreading_activation failed: {e}"))?;

    let mut data_anchors = Vec::new();
    let mut schema_anchors = Vec::new();
    for node in activated {
        if node.node_type == "ValueType"
            || INTERNAL_ENGINE_TYPES.contains(&node.node_type.as_str())
        {
            continue;
        }
        if SCHEMA_META_TYPES.contains(&node.node_type.as_str()) {
            schema_anchors.push(node);
        } else {
            data_anchors.push(node);
        }
    }

    let formatted_context = format_anchor_context(&data_anchors, &schema_anchors);
    Ok(GroundingReport {
        data_anchors,
        schema_anchors,
        formatted_context,
    })
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let kept: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{kept}…")
    } else {
        kept
    }
}

fn clean_anchor_props(props: &Value) -> Value {
    let Some(map) = props.as_object() else {
        return json!({});
    };
    let mut out = serde_json::Map::new();
    for (k, v) in map {
        if k.starts_with('_')
            || matches!(
                k.as_str(),
                "stream_id"
                    | "body_text"
                    | "text"
                    | "body"
                    | "responds_to"
                    | "replace_key"
                    | "replace"
                    | "notify"
                    | "ui"
                    | "ui_tree"
            )
        {
            continue;
        }
        if let Some(s) = v.as_str() {
            out.insert(k.clone(), Value::String(truncate_chars(s, 200)));
            continue;
        }
        if v.is_object() || v.is_array() {
            let serialized = v.to_string();
            if serialized.chars().count() > 200 {
                out.insert(k.clone(), Value::String(truncate_chars(&serialized, 200)));
                continue;
            }
        }
        out.insert(k.clone(), v.clone());
    }
    Value::Object(out)
}

fn format_anchor_context(
    data_anchors: &[ActivatedNode],
    schema_anchors: &[ActivatedNode],
) -> String {
    let mut sections = Vec::new();
    if !data_anchors.is_empty() {
        let mut lines = Vec::with_capacity(data_anchors.len());
        for a in data_anchors {
            let props = clean_anchor_props(&a.properties);
            let via = if !a.path.is_empty() && a.path != a.name {
                format!(" (via: {})", a.path)
            } else {
                String::new()
            };
            lines.push(format!(
                "- [{}] '{}' (id: '{}'){}: {}",
                a.node_type, a.name, a.id, via, props
            ));
        }
        sections.push(format!(
            "Activated Data Nodes & Traversal Paths (candidate answers or 1-2 hops from answer):\n{}",
            lines.join("\n")
        ));
    }
    if !schema_anchors.is_empty() {
        let mut lines = Vec::with_capacity(schema_anchors.len());
        for a in schema_anchors {
            let desc = a
                .properties
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("");
            lines.push(format!(
                "- [{}] '{}' (id: '{}'): {}",
                a.node_type, a.name, a.id, desc
            ));
        }
        sections.push(format!(
            "Activated Schema Elements:\n{}",
            lines.join("\n")
        ));
    }
    sections.join("\n\n")
}

pub fn is_aggregate_question(query: &str) -> bool {
    static AGG_RE: OnceLock<Regex> = OnceLock::new();
    let re = AGG_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(how many|count|list all|all the|every|total|average|most|fewest)\b")
            .unwrap()
    });
    re.is_match(query)
}

/// Step 1b from `test_qwen_cypher.py`: fast `reasoning_effort = "none"` short-circuit
/// when 1-2 hop activated anchors already unambiguously answer the question.
pub async fn try_short_circuit(
    localai: &LocalAiClient,
    small_model: &str,
    query: &str,
    grounding: &GroundingReport,
) -> Result<Option<String>, String> {
    if grounding.data_anchors.is_empty() || is_aggregate_question(query) {
        return Ok(None);
    }
    let out = localai
        .complete(CompletionRequest {
            model: Some(small_model.to_string()),
            messages: vec![
                ChatMessage::system(
                    "You are a factual knowledge graph assistant. You are given activated graph nodes and 1-2 hop traversal paths.\n\
                     If these activated nodes and paths COMPLETELY and UNAMBIGUOUSLY answer the user's question, output the concise final answer.\n\
                     If ANY information might be missing, incomplete, or requires querying the full graph, reply with ONLY the exact token: NEED_CYPHER",
                ),
                ChatMessage::user(format!(
                    "User Question: {query}\n\n{}",
                    grounding.formatted_context
                )),
            ],
            tools: Vec::new(),
            temperature: 0.0,
            max_tokens: Some(512),
            reasoning_effort: Some("none".to_string()),
        })
        .await
        .map_err(|e| e.to_string())?;

    let trimmed = out.content.trim();
    if trimmed.is_empty() || trimmed.to_ascii_uppercase().contains("NEED_CYPHER") {
        Ok(None)
    } else {
        Ok(Some(trimmed.to_string()))
    }
}

#[derive(Debug, Clone)]
struct SchemaCandidate {
    id: String,
    meta_type: String,
    name: String,
    description: String,
    fields: Value,
    inverse: Option<String>,
    score: i32,
}

#[derive(Debug, Deserialize)]
struct SchemaEvalReply {
    #[serde(default)]
    status: String,
    #[serde(default)]
    suggested_keywords: Vec<String>,
}

/// Multi-round schema discovery & template-edge guide builder (Rust port of `SchemaDiscoverer`).
pub async fn discover_schema_guide(
    store: &Arc<Mutex<GraphStore>>,
    localai: &LocalAiClient,
    small_model: &str,
    query: &str,
    grounding: &GroundingReport,
    max_rounds: usize,
) -> Result<String, String> {
    let mut keywords = extract_keywords(query);
    for a in &grounding.data_anchors {
        let tl = a.node_type.to_ascii_lowercase();
        if !tl.is_empty() && !keywords.contains(&tl) {
            keywords.push(tl);
        }
    }
    for s in &grounding.schema_anchors {
        let tl = s.name.to_ascii_lowercase();
        if !tl.is_empty() && !keywords.contains(&tl) {
            keywords.push(tl);
        }
    }

    let mut accumulated: HashMap<String, SchemaCandidate> = HashMap::new();
    let mut tried_kw: HashSet<String> = HashSet::new();

    for round in 0..max_rounds.max(1) {
        let round_kws: Vec<String> = keywords
            .iter()
            .filter(|k| tried_kw.insert((*k).clone()))
            .cloned()
            .collect();
        if !round_kws.is_empty() {
            let found = search_schema_candidates(store, &round_kws)?;
            for cand in found {
                accumulated
                    .entry(cand.id.clone())
                    .and_modify(|existing| {
                        if cand.score > existing.score {
                            existing.score = cand.score;
                        }
                    })
                    .or_insert(cand);
            }
        }
        let guide = format_schema_guide(store, &accumulated)?;
        if round + 1 >= max_rounds || accumulated.is_empty() {
            return Ok(guide);
        }

        // Fast `reasoning_effort = "none"` sufficiency check ("Is This It?")
        let eval_resp = localai
            .complete(CompletionRequest {
                model: Some(small_model.to_string()),
                messages: vec![
                    ChatMessage::system(
                        "Evaluate whether the discovered graph schema types and relations are sufficient to write an openCypher query for the user's question.\n\
                         Reply with ONLY valid JSON: {\"status\": \"SUFFICIENT\" | \"INSUFFICIENT\" | \"NO_HELP\", \"suggested_keywords\": [\"...\"]}",
                    ),
                    ChatMessage::user(format!("Question: {query}\n\nDiscovered Schema:\n{guide}")),
                ],
                tools: Vec::new(),
                temperature: 0.0,
                max_tokens: Some(256),
                reasoning_effort: Some("none".to_string()),
            })
            .await;

        let Ok(out) = eval_resp else {
            return Ok(guide);
        };
        let Some(parsed) = parse_loose_json::<SchemaEvalReply>(&out.content) else {
            return Ok(guide);
        };
        if parsed.status.eq_ignore_ascii_case("SUFFICIENT")
            || parsed.status.eq_ignore_ascii_case("NO_HELP")
            || parsed.suggested_keywords.is_empty()
        {
            return Ok(guide);
        }
        for kw in parsed.suggested_keywords {
            for stem in get_stems(&kw.trim().to_ascii_lowercase()) {
                if stem.len() >= 2 && !keywords.contains(&stem) {
                    keywords.push(stem);
                }
            }
        }
    }

    format_schema_guide(store, &accumulated)
}

fn search_schema_candidates(
    store: &Arc<Mutex<GraphStore>>,
    keywords: &[String],
) -> Result<Vec<SchemaCandidate>, String> {
    let guard = store
        .lock()
        .map_err(|_| "GraphStore mutex poisoned".to_string())?;

    let mut stmt = guard
        .connection()
        .prepare(
            "SELECT id, type, name, properties
             FROM current_nodes
             WHERE _stream_kind = 'schema'
               AND type IN ('NodeType', 'RelationType', 'DerivedRelation', 'QueryFunction')",
        )
        .map_err(|e| format!("schema candidate SQL error: {e}"))?;

    let all_rows: Vec<(String, String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .map_err(|e| format!("schema candidate map error: {e}"))?
        .flatten()
        .collect();

    let mut best: HashMap<String, SchemaCandidate> = HashMap::new();
    for kw in keywords {
        if kw.len() < 2 || is_stopword(kw) {
            continue;
        }
        let mut kw_hits: Vec<SchemaCandidate> = Vec::new();
        for (id, meta_type, name, props_raw) in &all_rows {
            let props: Value = serde_json::from_str(props_raw).unwrap_or_else(|_| json!({}));
            let name_lower = name.to_ascii_lowercase();
            let desc = props
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let desc_lower = desc.to_ascii_lowercase();
            let aliases: Vec<String> = props
                .get("aliases")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(|s| s.to_ascii_lowercase())
                        .collect()
                })
                .unwrap_or_default();

            let score = if name_lower == *kw {
                100
            } else if aliases.iter().any(|a| a == kw) {
                90
            } else if name_lower.contains(kw.as_str()) {
                70
            } else if aliases.iter().any(|a| a.contains(kw.as_str())) {
                60
            } else if desc_lower.contains(kw.as_str()) {
                35
            } else {
                0
            };
            if score == 0 {
                continue;
            }
            kw_hits.push(SchemaCandidate {
                id: id.clone(),
                meta_type: meta_type.clone(),
                name: name.clone(),
                description: desc,
                fields: props.get("fields").cloned().unwrap_or_else(|| json!({})),
                inverse: props
                    .get("inverse")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                score,
            });
        }
        kw_hits.sort_by(|a, b| b.score.cmp(&a.score));
        for hit in kw_hits.into_iter().take(6) {
            best.entry(hit.id.clone())
                .and_modify(|e| {
                    if hit.score > e.score {
                        e.score = hit.score;
                    }
                })
                .or_insert(hit);
        }
    }
    let mut vec_out: Vec<SchemaCandidate> = best.into_values().collect();
    vec_out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));
    vec_out.truncate(24);
    Ok(vec_out)
}

fn format_schema_guide(
    store: &Arc<Mutex<GraphStore>>,
    candidates: &HashMap<String, SchemaCandidate>,
) -> Result<String, String> {
    let mut node_types = Vec::new();
    let mut rel_types = Vec::new();
    let mut node_type_ids = HashSet::new();

    let mut ordered: Vec<&SchemaCandidate> = candidates.values().collect();
    ordered.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.name.cmp(&b.name)));

    for c in ordered {
        match c.meta_type.as_str() {
            "NodeType" => {
                node_type_ids.insert(c.id.clone());
                let fields_str = c
                    .fields
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .map(|(k, v)| format!("{k}: {}", v.as_str().unwrap_or("any")))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                node_types.push(format!(
                    "- (:{} {{name, {fields_str}}}) — {}",
                    c.name, c.description
                ));
            }
            "RelationType" | "DerivedRelation" => {
                let inv = c
                    .inverse
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .map(|s| format!(" (inverse: :{s})"))
                    .unwrap_or_default();
                rel_types.push(format!("- [:{}]{inv} — {}", c.name, c.description));
            }
            _ => {}
        }
    }

    // Resolve connecting template edges `(NodeType)-[rel]->(NodeType)` from schema streams
    let mut template_lines = Vec::new();
    if !node_type_ids.is_empty() {
        let guard = store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;
        if let Ok(mut stmt) = guard.connection().prepare(
            "SELECT s.id, s.name, e.relation, t.id, t.name
             FROM current_edges e
             JOIN current_nodes s ON s.id = e.source_id AND s.type = 'NodeType'
             JOIN current_nodes t ON t.id = e.target_id AND t.type = 'NodeType'
             WHERE e._stream_kind = 'schema' AND e.relation != 'defines_type'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                ))
            }) {
                for (sid, sname, rel, tid, tname) in rows.flatten() {
                    if node_type_ids.contains(&sid) || node_type_ids.contains(&tid) {
                        let line = format!("- (:{sname})-[:{rel}]->(:{tname})");
                        if !template_lines.contains(&line) {
                            template_lines.push(line);
                        }
                    }
                }
            }
        };
    }

    let mut out = String::from("### Graph Schema Reference\n");
    if !node_types.is_empty() {
        out.push_str("Node Labels & Properties (every node also has `id` and `name`):\n");
        out.push_str(&node_types.join("\n"));
        out.push_str("\n\n");
    }
    if !rel_types.is_empty() {
        out.push_str("Relationship Types:\n");
        out.push_str(&rel_types.join("\n"));
        out.push_str("\n\n");
    }
    if !template_lines.is_empty() {
        out.push_str("Canonical Schema Edge Patterns:\n");
        out.push_str(&template_lines.join("\n"));
        out.push('\n');
    }
    Ok(out)
}

/// Validates that `cypher_query` is read-only, compiles cleanly via `graph_store::compile_cypher_to_sql`,
/// and only references registered `NodeType` labels and `RelationType` / `DerivedRelation` names.
pub fn validate_cypher_scoped(
    store: &Arc<Mutex<GraphStore>>,
    scope_key: &str,
    cypher_query: &str,
) -> Vec<String> {
    static MUT_RE: OnceLock<Regex> = OnceLock::new();
    static NODE_LBL_RE: OnceLock<Regex> = OnceLock::new();
    static REL_LBL_RE: OnceLock<Regex> = OnceLock::new();

    let mut_re = MUT_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(CREATE|MERGE|DELETE|DETACH|SET|REMOVE|DROP)\b").unwrap()
    });
    let node_lbl_re =
        NODE_LBL_RE.get_or_init(|| Regex::new(r"\(\s*[A-Za-z0-9_]*\s*:\s*([A-Za-z][A-Za-z0-9_]*)").unwrap());
    let rel_lbl_re =
        REL_LBL_RE.get_or_init(|| Regex::new(r"\[\s*[A-Za-z0-9_]*\s*:\s*([A-Za-z][A-Za-z0-9_|]*)").unwrap());

    let trimmed = cypher_query.trim();
    if trimmed.is_empty() {
        return vec!["Cypher query is empty.".to_string()];
    }
    // Strip string literals before regex checks so words like 'create' inside quotes don't false-positive
    let unquoted = strip_quoted_literals(trimmed);
    if mut_re.is_match(&unquoted) {
        return vec![
            "Mutating Cypher clauses (CREATE/MERGE/SET/DELETE) are forbidden in read-only graph queries."
                .to_string(),
        ];
    }

    let mut errors = Vec::new();
    if let Err(e) = compile_cypher_to_sql(
        trimmed,
        &HashMap::new(),
        &[],
        CompileConfig {
            persona_root: Some(scope_key.to_string()),
            ..CompileConfig::default()
        },
    ) {
        errors.push(format!("Cypher Syntax/Compiler Error: {e}"));
        return errors;
    }

    let Ok(guard) = store.lock() else {
        return errors;
    };
    let mut known_labels = HashSet::new();
    let mut known_rels = HashSet::new();

    if let Ok(mut stmt) = guard.connection().prepare(
        "SELECT type, name, json_extract(properties, '$.inverse')
         FROM current_nodes
         WHERE _stream_kind = 'schema'
           AND type IN ('NodeType', 'RelationType', 'DerivedRelation')",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, Option<String>>(2)?,
            ))
        }) {
            for (meta, name, inv) in rows.flatten() {
                if meta == "NodeType" {
                    known_labels.insert(name);
                } else {
                    known_rels.insert(name);
                    if let Some(i) = inv.filter(|s| !s.is_empty()) {
                        known_rels.insert(i);
                    }
                }
            }
        }
    }
    // Also allow any labels/relations actually live inside this weave's granted streams!
    if let Ok(mut stmt) = guard.connection().prepare(
        "SELECT DISTINCT type FROM current_nodes
         WHERE identity_id IN (SELECT stream_row_id FROM persona_streams WHERE persona_root = ?1)",
    ) {
        if let Ok(rows) = stmt.query_map([scope_key], |r| r.get::<_, String>(0)) {
            for t in rows.flatten() {
                if !t.is_empty() {
                    known_labels.insert(t);
                }
            }
        }
    }
    if let Ok(mut stmt) = guard.connection().prepare(
        "SELECT DISTINCT relation FROM current_edges
         WHERE identity_id IN (SELECT stream_row_id FROM persona_streams WHERE persona_root = ?1)",
    ) {
        if let Ok(rows) = stmt.query_map([scope_key], |r| r.get::<_, String>(0)) {
            for rel in rows.flatten() {
                if !rel.is_empty() {
                    known_rels.insert(rel);
                }
            }
        }
    }

    if !known_labels.is_empty() {
        for cap in node_lbl_re.captures_iter(&unquoted) {
            let lbl = &cap[1];
            if !known_labels.contains(lbl) {
                let sug = closest_match(lbl, &known_labels)
                    .map(|m| format!(" Did you mean '{m}'?"))
                    .unwrap_or_default();
                errors.push(format!("Unknown Node label '{lbl}'.{sug}"));
            }
        }
    }
    if !known_rels.is_empty() {
        for cap in rel_lbl_re.captures_iter(&unquoted) {
            for rel in cap[1].split('|') {
                let r = rel.trim();
                if !r.is_empty() && !known_rels.contains(r) {
                    let sug = closest_match(r, &known_rels)
                        .map(|m| format!(" Did you mean '{m}'?"))
                        .unwrap_or_default();
                    errors.push(format!("Unknown relationship type '{r}'.{sug}"));
                }
            }
        }
    }

    errors
}

/// Generates, validates, executes, repairs (up to 2 retries), and synthesizes a scoped answer.
pub async fn generate_exec_and_synthesize_cypher(
    store: &Arc<Mutex<GraphStore>>,
    localai: &LocalAiClient,
    large_model: &str,
    small_model: &str,
    effort: Option<&str>,
    scope_key: &str,
    query: &str,
    grounding: &GroundingReport,
    schema_guide: &str,
) -> Result<String, String> {
    let sys_prompt = format!(
        "{schema_guide}\n\n{}\n\n\
         CRITICAL CYPHER RULES:\n\
         - Output ONLY a single read-only openCypher query inside ```cypher ... ```.\n\
         - Follow the exact `[:relation]` and `:NodeType` chains shown in the Schema Reference and Activated Traversal Paths (do NOT invent 1-hop shortcuts).\n\
         - Prefer exact `id` matches or case-insensitive `toLower(n.name) CONTAINS '...'` from the surfaced entities.",
        grounding.formatted_context
    );

    let mut msgs = vec![
        ChatMessage::system(sys_prompt),
        ChatMessage::user(format!("Write an openCypher query to answer: {query}")),
    ];

    let mut cypher_query = String::new();
    for attempt in 0..=2 {
        let resp = localai
            .complete(CompletionRequest {
                model: Some(large_model.to_string()),
                messages: msgs.clone(),
                tools: Vec::new(),
                temperature: 0.0,
                max_tokens: Some(2048),
                reasoning_effort: effort.map(ToOwned::to_owned),
            })
            .await
            .map_err(|e| e.to_string())?;
        cypher_query = extract_cypher_block(&resp.content);
        let errs = validate_cypher_scoped(store, scope_key, &cypher_query);
        if errs.is_empty() || attempt == 2 {
            break;
        }
        msgs.push(ChatMessage::assistant(
            format!("```cypher\n{cypher_query}\n```"),
            &[],
        ));
        msgs.push(ChatMessage::user(format!(
            "The openCypher query has validation errors:\n{}\nRewrite ONLY the corrected ```cypher ... ``` query.",
            errs.iter()
                .map(|e| format!("- {e}"))
                .collect::<Vec<_>>()
                .join("\n")
        )));
    }

    let mut rows: Vec<serde_json::Map<String, Value>> = Vec::new();
    let mut exec_err: Option<String> = None;

    for exec_attempt in 0..=2 {
        // Double-check read-only invariant before every execution attempt
        let val_errs = validate_cypher_scoped(store, scope_key, &cypher_query);
        if val_errs
            .iter()
            .any(|e| e.contains("Mutating Cypher clauses"))
        {
            exec_err = Some(val_errs.join("; "));
            break;
        }

        let exec_res = {
            let guard = store
                .lock()
                .map_err(|_| "GraphStore mutex poisoned".to_string())?;
            guard.execute_cypher_with_config(
                &cypher_query,
                &HashMap::new(),
                CompileConfig {
                    persona_root: Some(scope_key.to_string()),
                    ..CompileConfig::default()
                },
            )
        };
        match exec_res {
            Ok(res) => {
                rows = res.rows;
                exec_err = None;
                if !rows.is_empty() || exec_attempt == 2 {
                    break;
                }
            }
            Err(e) => {
                exec_err = Some(e.to_string());
                if exec_attempt == 2 {
                    break;
                }
            }
        }

        let reason = match &exec_err {
            Some(err) => format!("failed with error: {err}"),
            None => "returned 0 rows".to_string(),
        };
        msgs.truncate(2);
        let prev_q = if cypher_query.len() > 800 {
            format!("{}...", &cypher_query[..800])
        } else {
            cypher_query.clone()
        };
        msgs.push(ChatMessage::assistant(
            format!("```cypher\n{prev_q}\n```"),
            &[],
        ));
        msgs.push(ChatMessage::user(format!(
            "Executing that openCypher query {reason}.\n\
             Original User Question: {query}\n\
             Do NOT drop relationship constraints just to return rows. Double-check exact node IDs, relation directions, and property names from the schema and activated paths, and output ONLY a corrected ```cypher ... ``` query."
        )));
        let rep = localai
            .complete(CompletionRequest {
                model: Some(large_model.to_string()),
                messages: msgs.clone(),
                tools: Vec::new(),
                temperature: 0.0,
                max_tokens: Some(1536),
                reasoning_effort: effort.map(ToOwned::to_owned),
            })
            .await
            .map_err(|e| e.to_string())?;
        cypher_query = extract_cypher_block(&rep.content);
    }

    let formatted_results = if let Some(err) = exec_err {
        format!("Query failed with error: {err}")
    } else {
        let truncated_rows: Vec<Value> = rows
            .iter()
            .take(25)
            .map(|r| truncate_json_value(&serde_json::to_value(r).unwrap_or(Value::Null)))
            .collect();
        let mut s = serde_json::to_string_pretty(&truncated_rows).unwrap_or_default();
        if rows.len() > 25 {
            s.push_str(&format!(
                "\n(Total {} rows returned; showing first 25.)",
                rows.len()
            ));
        }
        if s.len() > 12_000 {
            s.truncate(12_000);
            s.push_str("\n... (truncated)");
        }
        s
    };

    let synth = localai
        .complete(CompletionRequest {
            model: Some(small_model.to_string()),
            messages: vec![
                ChatMessage::system(
                    "You are a factual knowledge graph assistant. Answer clearly and concisely relying strictly on the database query results and verified graph paths. Include relevant entity names and IDs. If ambiguous or empty, state so honestly.",
                ),
                ChatMessage::user(format!(
                    "User Question: {query}\n\n{}\n\nCypher Executed:\n{cypher_query}\n\nDatabase Results:\n{formatted_results}",
                    grounding.formatted_context
                )),
            ],
            tools: Vec::new(),
            temperature: 0.1,
            max_tokens: Some(1536),
            reasoning_effort: Some("none".to_string()),
        })
        .await
        .map_err(|e| e.to_string())?;

    Ok(synth.content.trim().to_string())
}

pub fn extract_cypher_block(raw: &str) -> String {
    static FENCE_RE: OnceLock<Regex> = OnceLock::new();
    let re = FENCE_RE
        .get_or_init(|| Regex::new(r"(?is)```(?:cypher)?\s*(.*?)\s*```").unwrap());
    if let Some(cap) = re.captures(raw) {
        if let Some(m) = cap.get(1) {
            return m.as_str().trim().to_string();
        }
    }
    raw.trim().to_string()
}

fn parse_loose_json<T: for<'de> Deserialize<'de>>(raw: &str) -> Option<T> {
    if let Ok(v) = serde_json::from_str::<T>(raw.trim()) {
        return Some(v);
    }
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end > start {
        serde_json::from_str::<T>(&raw[start..=end]).ok()
    } else {
        None
    }
}

fn strip_quoted_literals(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut quote: Option<char> = None;
    let mut esc = false;
    for ch in s.chars() {
        if esc {
            esc = false;
            continue;
        }
        if let Some(q) = quote {
            if ch == '\\' {
                esc = true;
            } else if ch == q {
                quote = None;
                out.push_str("''");
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
        } else {
            out.push(ch);
        }
    }
    out
}

fn closest_match<'a>(target: &str, vocab: &'a HashSet<String>) -> Option<&'a str> {
    let tl = target.to_ascii_lowercase();
    vocab
        .iter()
        .map(|cand| (cand.as_str(), edit_distance(&tl, &cand.to_ascii_lowercase())))
        .filter(|(_, dist)| *dist <= 3)
        .min_by_key(|(_, dist)| *dist)
        .map(|(cand, _)| cand)
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn truncate_json_value(val: &Value) -> Value {
    match val {
        Value::String(s) if s.chars().count() > 260 => {
            let head: String = s.chars().take(260).collect();
            Value::String(format!("{head}…"))
        }
        Value::Array(arr) => Value::Array(arr.iter().take(25).map(truncate_json_value).collect()),
        Value::Object(map) => {
            let mut m = serde_json::Map::new();
            for (k, v) in map {
                if k == "_kcats" {
                    continue;
                }
                m.insert(k.clone(), truncate_json_value(v));
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

// ---------------------------------------------------------------------------
// `ask_graph` AgentTool
// ---------------------------------------------------------------------------

pub struct AskGraphTool;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AskGraphArgs {
    /// Natural-language question to answer against the streams shared into this conversation's Graph DB scope.
    pub question: String,
}

impl AgentTool for AskGraphTool {
    fn name(&self) -> &str {
        "ask_graph"
    }

    fn description(&self) -> &str {
        "Queries the Subverse property graph (streams shared in this conversation, contacts, notes, documents, and followed datasets) using FTS5, Spreading Activation, Schema Discovery, and validated openCypher."
    }

    fn parameters_schema(&self) -> Value {
        json_schema_for::<AskGraphArgs>()
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolExecContext,
        call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
        Box::pin(async move {
            let parsed: AskGraphArgs = serde_json::from_value(args)
                .map_err(|e| format!("invalid ask_graph arguments: {e}"))?;
            let q = parsed.question.trim().to_string();
            if q.is_empty() {
                return Err("question cannot be empty".to_string());
            }

            // When running inside StateGraphEngine with remaining depth, execute as a persisted `wf_graph_query` child WorkflowRun!
            if let Some(ref exec) = ctx.subtask_executor {
                if ctx.depth < ctx.max_depth {
                    let (child_id, ans) =
                        exec.run_subtask(ctx, call_id, "wf_graph_query", q).await?;
                    return Ok(ToolOutput {
                        preview: Some(summarize_line(&ans, 140)),
                        content: ans,
                        topic_change: None,
                        child_run_id: Some(child_id),
                    });
                }
            }

            // Direct execution fallback (e.g. when already at max_depth leaf)
            let grounding = ground_query_scoped(&ctx.store, &ctx.scope_key, &q)?;
            let (small_model, _) =
                ctx.localai
                    .resolve_tier(Some("small"), ctx.scope_model.as_deref(), ctx.scope_effort.as_deref());
            let (large_model, effort) =
                ctx.localai
                    .resolve_tier(Some("large"), ctx.scope_model.as_deref(), ctx.scope_effort.as_deref());

            if let Some(short) =
                try_short_circuit(&ctx.localai, &small_model, &q, &grounding).await?
            {
                return Ok(ToolOutput::text(short));
            }
            let guide =
                discover_schema_guide(&ctx.store, &ctx.localai, &small_model, &q, &grounding, 3)
                    .await?;
            let ans = generate_exec_and_synthesize_cypher(
                &ctx.store,
                &ctx.localai,
                &large_model,
                &small_model,
                effort.as_deref(),
                &ctx.scope_key,
                &q,
                &grounding,
                &guide,
            )
            .await?;
            Ok(ToolOutput::text(ans))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope_isolation::{weave_scope_key, ScopeIsolationManager};
    use graph_store::{generate_signing_key, load_schemas_from_paths};
    use std::path::PathBuf;

    #[test]
    fn scoped_grounding_and_cypher_validation_respect_weave_isolation() {
        let mut raw_store = GraphStore::open_in_memory().unwrap();
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        load_schemas_from_paths(&mut raw_store, &[schemas_dir]).unwrap();

        let sk = generate_signing_key();
        let pk = sk.verifying_key().to_bytes();
        raw_store
            .create_stream("alice_family_stream", &pk, "stream", true)
            .unwrap();
        raw_store
            .create_stream("bob_family_stream", &pk, "stream", true)
            .unwrap();

        raw_store
            .append_node_upsert(
                "alice_family_stream",
                "person_clara",
                "Person",
                "Clara",
                &json!({"city": "Boulder"}),
                100,
            )
            .unwrap();
        raw_store
            .append_node_upsert(
                "alice_family_stream",
                "person_elena",
                "Person",
                "Elena",
                &json!({"gender": "female"}),
                101,
            )
            .unwrap();
        raw_store
            .append_edge_upsert(
                "alice_family_stream",
                None,
                "person_clara",
                "child_of",
                "person_elena",
                &json!({}),
                102,
            )
            .unwrap();

        raw_store
            .append_node_upsert(
                "bob_family_stream",
                "person_charlie",
                "Person",
                "Charlie",
                &json!({"city": "Austin"}),
                103,
            )
            .unwrap();

        let shared = Arc::new(Mutex::new(raw_store));
        let mgr = ScopeIsolationManager::new(shared.clone());
        mgr.grant_stream_to_weave("dm_alice", "alice_family_stream")
            .unwrap();
        mgr.grant_stream_to_weave("dm_bob", "bob_family_stream")
            .unwrap();

        let alice_scope = weave_scope_key("dm_alice");
        let bob_scope = weave_scope_key("dm_bob");

        // Alice's grounding activates both Clara and 1-hop parent Elena + schema elements
        let g_alice =
            ground_query_scoped(&shared, &alice_scope, "Who are Clara's parents?").unwrap();
        let alice_ids: Vec<&str> = g_alice
            .data_anchors
            .iter()
            .map(|a| a.id.as_str())
            .collect();
        assert!(alice_ids.contains(&"person_clara"), "got: {alice_ids:?}");
        assert!(alice_ids.contains(&"person_elena"), "got: {alice_ids:?}");
        assert!(!alice_ids.contains(&"person_charlie"));

        // Bob's grounding for the exact same question returns ZERO anchors from Alice's stream
        let g_bob =
            ground_query_scoped(&shared, &bob_scope, "Who are Clara's parents?").unwrap();
        assert!(g_bob.data_anchors.is_empty());

        // Cypher validation rejects mutating queries and typos in labels
        let errs_mut = validate_cypher_scoped(
            &shared,
            &alice_scope,
            "CREATE (p:Person {name: ' Mallory'}) RETURN p",
        );
        assert!(!errs_mut.is_empty());

        let errs_typo = validate_cypher_scoped(
            &shared,
            &alice_scope,
            "MATCH (p:Persn) RETURN p.name",
        );
        assert!(
            errs_typo.iter().any(|e| e.contains("Person")),
            "expected fuzzy suggestion for Persn -> Person, got: {errs_typo:?}"
        );

        let errs_valid = validate_cypher_scoped(
            &shared,
            &alice_scope,
            "MATCH (c:Person)-[:child_of]->(p:Person) RETURN p.name",
        );
        assert!(errs_valid.is_empty(), "unexpected errors: {errs_valid:?}");
    }
}
