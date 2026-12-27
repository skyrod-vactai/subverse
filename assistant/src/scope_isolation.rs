//! Strict per-weave stream isolation built on `graph_store::persona_streams`.
//!
//! Every user-facing Cypher, FTS5, and Spreading Activation query runs under
//! `persona_root = Some("scope:<weave_id>")`. Only streams belonging to that weave,
//! streams explicitly shared inside that weave (`[type Stream]` capabilities),
//! bot streams created for that weave, and globally followed public dataset streams
//! are granted to `scope:<weave_id>`. Internal checkpoint streams (such as
//! `"assistant:runs:v1"`) are never granted to any `scope:<weave_id>`.

use graph_store::GraphStore;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

pub const INTERNAL_RUNS_STREAM_KEY: &str = "assistant:runs:v1";

pub fn weave_scope_key(weave_id: &str) -> String {
    format!("scope:{weave_id}")
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SharedStreamNotice {
    pub stream_id: String,
    pub title: Option<String>,
    pub raw_cap: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VisibleStreamSummary {
    pub stream_id: String,
    pub title: String,
    pub kind: String,
    pub asserter: String,
    pub encrypted: bool,
    pub live_nodes: i64,
    pub live_edges: i64,
}

pub struct ScopeIsolationManager {
    store: Arc<Mutex<GraphStore>>,
    state: Mutex<IsolationState>,
}

#[derive(Default)]
struct IsolationState {
    internal_stream_ids: HashSet<String>,
    global_public_streams: HashSet<String>,
    known_weaves: HashSet<String>,
    weave_shared_streams: HashMap<String, HashSet<String>>,
    announced_shared_streams: HashMap<String, HashSet<String>>,
}

impl ScopeIsolationManager {
    pub fn new(store: Arc<Mutex<GraphStore>>) -> Self {
        Self {
            store,
            state: Mutex::new(IsolationState::default()),
        }
    }

    pub fn store(&self) -> &Arc<Mutex<GraphStore>> {
        &self.store
    }

    /// Marks a stream ID (such as `"assistant:runs:v1"`) as strictly internal so it can never
    /// be granted to any user weave scope, even if referenced accidentally.
    pub fn register_internal_stream(&self, stream_id: &str) {
        let mut st = self.state.lock().unwrap();
        st.internal_stream_ids.insert(stream_id.to_string());
    }

    /// Registers a globally public dataset stream (e.g. Wikipedia/Wikidata/Gutenberg catalog or shard)
    /// and grants it to all currently tracked weave scopes.
    pub fn register_global_public_stream(&self, stream_id: &str) -> Result<(), String> {
        let weaves: Vec<String> = {
            let mut st = self.state.lock().unwrap();
            if st.internal_stream_ids.contains(stream_id) {
                return Err(format!(
                    "refusing to mark internal stream '{stream_id}' as globally public"
                ));
            }
            st.global_public_streams.insert(stream_id.to_string());
            st.known_weaves.iter().cloned().collect()
        };
        for wid in weaves {
            let _ = self.grant_stream_to_weave(&wid, stream_id);
        }
        Ok(())
    }

    /// Ensures `weave_id` is initialized with all globally public streams.
    pub fn ensure_weave_registered(&self, weave_id: &str) -> Result<(), String> {
        let globals: Vec<String> = {
            let mut st = self.state.lock().unwrap();
            st.known_weaves.insert(weave_id.to_string());
            st.global_public_streams.iter().cloned().collect()
        };
        for sid in globals {
            let _ = self.grant_stream_to_weave(weave_id, &sid);
        }
        Ok(())
    }

    /// Grants read visibility of `stream_id` (plus its derived `view:<stream_id>` materialized stream,
    /// if present in `identities`) to `scope:<weave_id>` in `persona_streams`.
    pub fn grant_stream_to_weave(&self, weave_id: &str, stream_id: &str) -> Result<bool, String> {
        let clean = stream_id.trim();
        if clean.is_empty() {
            return Ok(false);
        }
        {
            let mut st = self.state.lock().unwrap();
            if st.internal_stream_ids.contains(clean) {
                return Ok(false);
            }
            st.known_weaves.insert(weave_id.to_string());
        }
        let scope_key = weave_scope_key(weave_id);
        let store = self
            .store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;

        let exists: bool = store
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM identities WHERE identifier = ?1)",
                [clean],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if !exists {
            return Ok(false);
        }

        let already = store
            .persona_has_stream(&scope_key, clean)
            .unwrap_or(false);
        store
            .grant_persona_stream(&scope_key, clean)
            .map_err(|e| format!("grant_persona_stream failed for {clean}: {e}"))?;

        let view_id = format!("view:{clean}");
        let view_exists: bool = store
            .connection()
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM identities WHERE identifier = ?1)",
                [view_id.as_str()],
                |r| r.get(0),
            )
            .unwrap_or(false);
        if view_exists {
            let _ = store.grant_persona_stream(&scope_key, &view_id);
        }

        Ok(!already)
    }

    /// Scans weave items for underlying weave streams and user-shared `[type Stream]` capabilities,
    /// granting them to `scope:<weave_id>` and returning notices for newly shared external streams.
    pub fn sync_weave_items(
        &self,
        weave_id: &str,
        items: &[Value],
        own_root_address: &str,
    ) -> Result<Vec<SharedStreamNotice>, String> {
        self.ensure_weave_registered(weave_id)?;
        let mut notices = Vec::new();

        for item in items {
            // 1. Grant the weave's own conversation backing stream(s) if present on item metadata.
            for field in ["_stream", "_stream_id", "stream_id", "doc_stream_id"] {
                if let Some(sid) = item.get(field).and_then(Value::as_str) {
                    // Only auto-grant as a conversation backing stream if the item itself isn't a Stream cap
                    // (Stream caps are handled explicitly below so we emit a SharedStreamNotice).
                    let top_type = item.get("type").and_then(Value::as_str).unwrap_or("");
                    if !matches!(top_type, "Stream" | "StreamMeta" | "SubverseStream") {
                        let _ = self.grant_stream_to_weave(weave_id, sid);
                    }
                }
            }

            // 2. Detect shared `[type Stream]` / `[type StreamMeta]` / `[type SubverseStream]` capabilities.
            let author = item
                .get("author_id")
                .or_else(|| item.get("_asserter"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut candidate_caps = Vec::new();
            collect_stream_capabilities(item, &mut candidate_caps);

            for cap in candidate_caps {
                let Some(sid) = extract_cap_stream_id(&cap) else {
                    continue;
                };
                {
                    let mut st = self.state.lock().unwrap();
                    st.weave_shared_streams
                        .entry(weave_id.to_string())
                        .or_default()
                        .insert(sid.clone());
                }
                let _ = self.grant_stream_to_weave(weave_id, &sid);
                // Also grant any child substreams already embedded in nodes of `sid`
                let _ = self.grant_embedded_child_streams(weave_id, &sid);

                if !author.is_empty() && author == own_root_address {
                    continue;
                }
                let is_new_announcement = {
                    let mut st = self.state.lock().unwrap();
                    st.announced_shared_streams
                        .entry(weave_id.to_string())
                        .or_default()
                        .insert(sid.clone())
                };
                if is_new_announcement {
                    let title = extract_cap_title(&cap).or_else(|| self.lookup_stream_title(&sid));
                    notices.push(SharedStreamNotice {
                        stream_id: sid,
                        title,
                        raw_cap: cap,
                    });
                }
            }
        }

        Ok(notices)
    }

    /// Re-applies grants for all streams shared into `weave_id` (plus newly synced child substreams
    /// and `view:` streams) right before Graph RAG runs, eliminating P2P sync arrival races.
    pub fn refresh_weave_grants(&self, weave_id: &str) -> Result<(), String> {
        self.ensure_weave_registered(weave_id)?;
        let shared_sids: Vec<String> = {
            let st = self.state.lock().unwrap();
            st.weave_shared_streams
                .get(weave_id)
                .map(|s| s.iter().cloned().collect())
                .unwrap_or_default()
        };
        for sid in shared_sids {
            let _ = self.grant_stream_to_weave(weave_id, &sid);
            let _ = self.grant_embedded_child_streams(weave_id, &sid);
        }
        Ok(())
    }

    /// Recursively grants child substream IDs referenced inside nodes belonging to `parent_stream_id`
    /// (up to depth 4) so parcel/dataset shard trees shared into `weave_id` become queryable automatically.
    pub fn grant_embedded_child_streams(
        &self,
        weave_id: &str,
        parent_stream_id: &str,
    ) -> Result<(), String> {
        let mut frontier = vec![parent_stream_id.to_string()];
        let mut visited: HashSet<String> = frontier.iter().cloned().collect();

        for _depth in 0..4 {
            if frontier.is_empty() {
                break;
            }
            let mut discovered = Vec::new();
            {
                let store = self
                    .store
                    .lock()
                    .map_err(|_| "GraphStore mutex poisoned".to_string())?;
                for sid in &frontier {
                    let Ok(mut stmt) = store.connection().prepare(
                        "SELECT properties FROM current_nodes
                         WHERE _stream_id = ?1
                           AND (properties LIKE '%stream%' OR properties LIKE '%Stream%' OR properties LIKE '%pubkey%')",
                    ) else {
                        continue;
                    };
                    let props_list: Vec<String> = stmt
                        .query_map([sid.as_str()], |r| r.get::<_, String>(0))
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .collect();
                    for raw in props_list {
                        if let Ok(val) = serde_json::from_str::<Value>(&raw) {
                            let mut caps = Vec::new();
                            collect_stream_capabilities(&val, &mut caps);
                            for cap in caps {
                                if let Some(child_sid) = extract_cap_stream_id(&cap) {
                                    if visited.insert(child_sid.clone()) {
                                        discovered.push(child_sid);
                                    }
                                }
                            }
                        }
                    }
                }
            }
            for child_sid in &discovered {
                let _ = self.grant_stream_to_weave(weave_id, child_sid);
            }
            frontier = discovered;
        }
        Ok(())
    }

    pub fn lookup_stream_title(&self, stream_id: &str) -> Option<String> {
        let store = self.store.lock().ok()?;
        let from_meta: Option<String> = store
            .connection()
            .query_row(
                "SELECT COALESCE(NULLIF(name, ''), json_extract(properties, '$.title'))
                 FROM current_nodes
                 WHERE _stream_id = ?1 AND type = 'StreamMeta'
                 LIMIT 1",
                [stream_id],
                |r| r.get(0),
            )
            .ok()
            .flatten();
        if let Some(t) = from_meta.filter(|s| !s.trim().is_empty()) {
            return Some(t);
        }
        store
            .connection()
            .query_row(
                "SELECT json_extract(properties, '$.title') FROM identities WHERE identifier = ?1",
                [stream_id],
                |r| r.get(0),
            )
            .ok()
            .flatten()
            .filter(|s: &String| !s.trim().is_empty())
    }

    pub fn list_visible_streams(&self, weave_id: &str) -> Result<Vec<VisibleStreamSummary>, String> {
        let scope_key = weave_scope_key(weave_id);
        let internal_ids = {
            let st = self.state.lock().unwrap();
            st.internal_stream_ids.clone()
        };
        let store = self
            .store
            .lock()
            .map_err(|_| "GraphStore mutex poisoned".to_string())?;
        let mut stmt = store
            .connection()
            .prepare(
                "SELECT i.identifier, i.kind, i.asserter, i.encrypted, i.properties,
                        (SELECT COUNT(*) FROM current_nodes cn WHERE cn._stream_id = i.identifier),
                        (SELECT COUNT(*) FROM current_edges ce WHERE ce._stream_id = i.identifier),
                        (SELECT COALESCE(NULLIF(cn.name, ''), json_extract(cn.properties, '$.title'))
                         FROM current_nodes cn
                         WHERE cn._stream_id = i.identifier AND cn.type = 'StreamMeta'
                         LIMIT 1)
                 FROM persona_streams ps
                 JOIN identities i ON i.id = ps.stream_row_id
                 WHERE ps.persona_root = ?1 AND i.kind != 'schema'
                 ORDER BY i.updated_at DESC, i.identifier ASC",
            )
            .map_err(|e| format!("list_visible_streams query error: {e}"))?;

        let rows = stmt
            .query_map(params![scope_key], |r| {
                let sid: String = r.get(0)?;
                let kind: String = r.get(1)?;
                let asserter: String = r.get(2)?;
                let enc_int: i64 = r.get(3)?;
                let props_raw: String = r.get(4)?;
                let live_nodes: i64 = r.get(5)?;
                let live_edges: i64 = r.get(6)?;
                let meta_title: Option<String> = r.get(7)?;
                Ok((
                    sid,
                    kind,
                    asserter,
                    enc_int != 0,
                    props_raw,
                    live_nodes,
                    live_edges,
                    meta_title,
                ))
            })
            .map_err(|e| format!("list_visible_streams map error: {e}"))?;

        let mut out = Vec::new();
        for row in rows.flatten() {
            let (sid, kind, asserter, encrypted, props_raw, live_nodes, live_edges, meta_title) =
                row;
            if internal_ids.contains(&sid) {
                continue;
            }
            let prop_title = serde_json::from_str::<Value>(&props_raw)
                .ok()
                .and_then(|v| v.get("title").and_then(Value::as_str).map(ToOwned::to_owned));
            let title = meta_title
                .filter(|s| !s.trim().is_empty())
                .or(prop_title)
                .unwrap_or_else(|| sid.chars().take(16).collect());
            out.push(VisibleStreamSummary {
                stream_id: sid,
                title,
                kind,
                asserter,
                encrypted,
                live_nodes,
                live_edges,
            });
        }
        Ok(out)
    }
}

/// Normalizes a `kcats` pair-list array `[["k", v], ...]` into a JSON Object if needed.
pub fn unwrap_assoc_value(val: &Value) -> Option<Value> {
    let arr = val.as_array()?;
    if arr.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::new();
    for pair in arr {
        let p = pair.as_array()?;
        if p.len() != 2 {
            return None;
        }
        let key = p[0].as_str()?;
        let v = unwrap_assoc_value(&p[1]).unwrap_or_else(|| p[1].clone());
        map.insert(key.to_string(), v);
    }
    Some(Value::Object(map))
}

fn collect_stream_capabilities(val: &Value, out: &mut Vec<Value>) {
    if let Some(unwrapped) = unwrap_assoc_value(val) {
        collect_stream_capabilities(&unwrapped, out);
        return;
    }
    match val {
        Value::Object(map) => {
            let t = map.get("type").and_then(Value::as_str).unwrap_or("");
            if matches!(
                t,
                "Stream" | "StreamMeta" | "SubverseStream" | "DatasetShard"
            ) && extract_cap_stream_id(val).is_some()
            {
                out.push(val.clone());
            }
            for (k, child) in map {
                if matches!(
                    k.as_str(),
                    "content" | "stream" | "capability" | "shard" | "catalog" | "value"
                ) {
                    collect_stream_capabilities(child, out);
                }
            }
        }
        Value::Array(arr) => {
            for el in arr {
                collect_stream_capabilities(el, out);
            }
        }
        _ => {}
    }
}

fn extract_cap_stream_id(cap: &Value) -> Option<String> {
    for key in ["stream_id", "stream-id", "id"] {
        if let Some(s) = cap.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

fn extract_cap_title(cap: &Value) -> Option<String> {
    for key in ["title", "name"] {
        if let Some(s) = cap.get(key).and_then(Value::as_str) {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    cap.get("metadata")
        .and_then(|m| m.get("title").or_else(|| m.get("name")))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph_store::{generate_signing_key, ActivationConfig, CompileConfig};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn isolates_shared_streams_per_weave_and_hides_internal_runs() {
        let mut raw_store = GraphStore::open_in_memory().unwrap();
        let sk = generate_signing_key();
        let pk = sk.verifying_key().to_bytes();

        raw_store
            .create_stream("stream_alice_notes", &pk, "stream", true)
            .unwrap();
        raw_store
            .create_stream("stream_bob_notes", &pk, "stream", true)
            .unwrap();
        raw_store
            .create_stream("stream_runs_internal", &pk, "stream", true)
            .unwrap();
        raw_store
            .create_stream("stream_wiki_public", &pk, "stream", false)
            .unwrap();

        raw_store
            .append_node_upsert(
                "stream_alice_notes",
                "note_alice_secret",
                "Document",
                "Alice Secret Blueprint",
                &json!({"body": "Project Aurora launch code"}),
                100,
            )
            .unwrap();
        raw_store
            .append_node_upsert(
                "stream_bob_notes",
                "note_bob_secret",
                "Document",
                "Bob Private Diary",
                &json!({"body": "Project Borealis budget"}),
                101,
            )
            .unwrap();
        raw_store
            .append_node_upsert(
                "stream_runs_internal",
                "run_internal_1",
                "WorkflowRun",
                "Internal Checkpoint",
                &json!({"messages_json": "Alice Secret Blueprint"}),
                102,
            )
            .unwrap();
        raw_store
            .append_node_upsert(
                "stream_wiki_public",
                "wiki_rust",
                "Document",
                "Rust Programming Language",
                &json!({"body": "Systems programming"}),
                103,
            )
            .unwrap();

        let shared = Arc::new(Mutex::new(raw_store));
        let mgr = ScopeIsolationManager::new(shared.clone());
        mgr.register_internal_stream("stream_runs_internal");
        mgr.register_global_public_stream("stream_wiki_public")
            .unwrap();

        // Alice shares her stream capability in dm_alice
        let alice_items = vec![json!({
            "id": "msg_1",
            "author_id": "alice_root",
            "content": {
                "type": "Stream",
                "id": "stream_alice_notes",
                "title": "Alice Notes"
            }
        })];
        let notices_a = mgr
            .sync_weave_items("dm_alice", &alice_items, "bot_root")
            .unwrap();
        assert_eq!(notices_a.len(), 1);
        assert_eq!(notices_a[0].stream_id, "stream_alice_notes");

        // Bob shares his stream capability in dm_bob
        let bob_items = vec![json!({
            "id": "msg_2",
            "author_id": "bob_root",
            "type": "Stream",
            "id": "stream_bob_notes",
            "title": "Bob Notes"
        })];
        mgr.sync_weave_items("dm_bob", &bob_items, "bot_root")
            .unwrap();

        // Attempting to grant internal runs stream to any weave is rejected
        assert!(!mgr
            .grant_stream_to_weave("dm_bob", "stream_runs_internal")
            .unwrap());

        let store = shared.lock().unwrap();
        let alice_scope = weave_scope_key("dm_alice");
        let bob_scope = weave_scope_key("dm_bob");

        // Bob FTS search for "Aurora" or "Blueprint" returns ZERO hits (neither Alice's stream nor internal runs!)
        let bob_fts = store.fts_search_scoped("Blueprint", Some(&bob_scope)).unwrap();
        assert!(bob_fts.is_empty(), "Bob leaked FTS hits: {bob_fts:?}");

        // Alice FTS search finds her own note
        let alice_fts = store
            .fts_search_scoped("Blueprint", Some(&alice_scope))
            .unwrap();
        assert_eq!(alice_fts, vec!["note_alice_secret".to_string()]);

        // Bob Cypher sees only his note + public wiki, never Alice's note or internal WorkflowRun
        let bob_cypher = store
            .execute_cypher_with_config(
                "MATCH (n) RETURN n.id AS id ORDER BY n.id",
                &HashMap::new(),
                CompileConfig {
                    persona_root: Some(bob_scope.clone()),
                    ..CompileConfig::default()
                },
            )
            .unwrap();
        let bob_ids: Vec<String> = bob_cypher
            .rows
            .iter()
            .filter_map(|r| r.get("id").and_then(Value::as_str).map(ToOwned::to_owned))
            .collect();
        assert!(bob_ids.contains(&"note_bob_secret".to_string()));
        assert!(bob_ids.contains(&"wiki_rust".to_string()));
        assert!(!bob_ids.contains(&"note_alice_secret".to_string()));
        assert!(!bob_ids.contains(&"run_internal_1".to_string()));

        // Bob spreading activation seeded with Alice's exact node ID returns empty!
        let bob_sa = store
            .spreading_activation(
                &["note_alice_secret".to_string()],
                &ActivationConfig {
                    persona_root: Some(bob_scope),
                    ..ActivationConfig::default()
                },
            )
            .unwrap();
        assert!(bob_sa.is_empty());
    }
}
