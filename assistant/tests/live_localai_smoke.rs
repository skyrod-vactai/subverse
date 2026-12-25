//! Opt-in live smoke test against the real LocalAI server (`http://192.168.11.22:8080/v1`,
//! `qwen3.8-27b`) verifying native tool calling + `wf_graph_query` Text2Cypher synthesis.
//! Run with: `cargo test --test live_localai_smoke -- --ignored --nocapture`

use graph_store::{generate_signing_key, load_schemas_from_paths, GraphStore};
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, Mutex};
use subverse_assistant::localai::{ChatMessage, LocalAiClient, LocalAiConfig};
use subverse_assistant::scope_isolation::ScopeIsolationManager;
use subverse_assistant::state_graph::{
    DirectStoreCheckpointBackend, NoopObserver, StateGraphEngine,
};
use subverse_assistant::tools::graph_rag::AskGraphTool;
use subverse_assistant::tools::{SpawnSubtaskTool, ToolRegistry};

#[tokio::test]
#[ignore]
async fn live_qwen_tool_call_and_scoped_graph_rag() {
    let mut raw_store = GraphStore::open_in_memory().unwrap();
    load_schemas_from_paths(
        &mut raw_store,
        &[Path::new("/home/jweiss/workspace/graph_node/schemas")],
    )
    .unwrap();
    let sk = generate_signing_key();
    let pk = sk.verifying_key().to_bytes();

    raw_store
        .create_stream("runs_live", &pk, "stream", true)
        .unwrap();
    raw_store
        .create_stream("shared_family", &pk, "stream", true)
        .unwrap();

    raw_store
        .append_node_upsert(
            "shared_family",
            "person_serena",
            "Person",
            "Serena",
            &json!({"city": "Boulder"}),
            100,
        )
        .unwrap();
    raw_store
        .append_node_upsert(
            "shared_family",
            "person_joanne",
            "Person",
            "Joanne",
            &json!({"gender": "female", "city": "Denver"}),
            101,
        )
        .unwrap();
    raw_store
        .append_edge_upsert(
            "shared_family",
            None,
            "person_serena",
            "child_of",
            "person_joanne",
            &json!({}),
            102,
        )
        .unwrap();

    let store = Arc::new(Mutex::new(raw_store));
    let isolation = Arc::new(ScopeIsolationManager::new(store.clone()));
    isolation
        .grant_stream_to_weave("dm_live", "shared_family")
        .unwrap();

    let checkpoints = Arc::new(DirectStoreCheckpointBackend::new(store.clone(), "runs_live"));
    let localai = LocalAiClient::new(LocalAiConfig::default()).unwrap();

    let mut tools = ToolRegistry::new();
    tools.register(Arc::new(AskGraphTool));
    tools.register(Arc::new(SpawnSubtaskTool));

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
            "dm_live",
            None,
            "msg_live_1",
            Some("user_root"),
            vec![ChatMessage::user(
                "Use ask_graph to check my shared stream: who is Serena's parent and what city does that parent live in?",
            )],
        )
        .await
        .unwrap();

    eprintln!("Live Qwen final summary:\n{}", run.result_summary.as_deref().unwrap_or(""));
    assert_eq!(run.status, "completed");
    let ans = run.result_summary.unwrap_or_default();
    assert!(ans.contains("Joanne"), "expected Joanne in answer: {ans}");
    assert!(ans.contains("Denver"), "expected Denver in answer: {ans}");
}
