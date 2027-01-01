//! Real 3-node P2P integration test (Assistant + Alice + Bob) verifying:
//! 1. Counterparty `Assistant` `KcatsModule` publication & DM pairing over real `libp2p`.
//! 2. Human stream sharing (`parcel` + `share-stream` / `stream-cap`) into Alice's DM weave.
//! 3. End-to-end `WeaveRouter` -> DB-persisted `StateGraphEngine` (`wf_assistant_turn` + child
//!    `wf_graph_query` `WorkflowRun`s on private `"assistant:runs:v1"`) -> scoped Text2Cypher
//!    over Alice's shared parcel stream -> P2P reply delivered back to Alice.
//! 4. Strict multi-peer isolation: Bob paired to the SAME Assistant node sees zero leaks from
//!    Alice's shared stream and zero internal `WorkflowRun` checkpoints.
//! 5. Bot-authored stream sharing (`create_parcel_stream` + `append_stream_items` + `stream_cap`)
//!    received and synced by Alice over P2P.

use kcats::types::container::pipe::db as kcats_db;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_assistant::kcats_driver::{kcats_str, KcatsDriver};
use subverse_assistant::localai::{LocalAiClient, LocalAiConfig};
use subverse_assistant::scope_isolation::{ScopeIsolationManager, INTERNAL_RUNS_STREAM_KEY};
use subverse_assistant::state_graph::{KcatsCheckpointBackend, StateGraphEngine};
use subverse_assistant::tools::graph_rag::AskGraphTool;
use subverse_assistant::tools::{SpawnSubtaskTool, ToolRegistry};
use subverse_assistant::weave_router::{WeaveRouter, WeaveTurnObserver};
use subverse_assistant::ASSISTANT_MODULE_KCATS;
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, NodeEvent, PlatformHost, SubverseNode,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct TestNodeHost {
    keystore: Mutex<BTreeMap<String, Vec<u8>>>,
    event_tx: Option<flume::Sender<NodeEvent>>,
}

impl TestNodeHost {
    fn new(event_tx: Option<flume::Sender<NodeEvent>>) -> Self {
        Self {
            keystore: Mutex::new(BTreeMap::new()),
            event_tx,
        }
    }
}

impl PlatformHost for TestNodeHost {
    fn network_state(&self) -> HostNetworkState {
        HostNetworkState {
            online: true,
            metered: false,
            saver: false,
            kind: Some("wired".to_string()),
        }
    }

    fn power_state(&self) -> HostPowerState {
        HostPowerState {
            source: "ac".to_string(),
            level: None,
            charging: true,
            saver: false,
        }
    }

    fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
        let mut buf = vec![0u8; num_bytes as usize];
        let _ = getrandom::getrandom(&mut buf);
        buf
    }

    fn secure_get(&self, key: String) -> Option<Vec<u8>> {
        self.keystore.lock().ok()?.get(&key).cloned()
    }

    fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
        if let Ok(mut g) = self.keystore.lock() {
            g.insert(key, value);
            true
        } else {
            false
        }
    }

    fn set_multicast_lock(&self, _enabled: bool) {}

    fn launch_payment_uri(&self, _uri: String) -> bool {
        false
    }

    fn os_permission_status(
        &self,
        _domain: subverse_core::OsDataDomain,
    ) -> subverse_core::OsPermissionStatus {
        subverse_core::OsPermissionStatus::Unsupported
    }

    fn ensure_os_domain_started(&self, _domain: subverse_core::OsDataDomain) -> bool {
        false
    }

    fn stop_os_domain(&self, _domain: subverse_core::OsDataDomain) {}

    fn present_native_add_contact(&self, _contact: subverse_core::NativeContactRecord) -> bool {
        false
    }

    fn present_native_add_calendar_event(
        &self,
        _event: subverse_core::NativeCalendarEventRecord,
    ) -> bool {
        false
    }

    fn on_event(&self, event: NodeEvent) {
        if let Some(ref tx) = self.event_tx {
            let _ = tx.send(event);
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "subverse_asst_e2e_{tag}_{}_{}",
        std::process::id(),
        ns
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn resolve_cache_dir() -> PathBuf {
    let mut cands = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        cands.push(PathBuf::from(home).join(".local/share/kcats/cache"));
    }
    cands.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/cache"),
    );
    subverse_core::resolve_preferred_kcats_cache_dir(&cands).unwrap()
}

fn boot_test_node(
    dir: &PathBuf,
    name: &str,
    event_tx: Option<flume::Sender<NodeEvent>>,
) -> Arc<SubverseNode> {
    let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
    let cache_dir = resolve_cache_dir();
    let db_path = dir.join("subverse.db");
    SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
            device_name: name.to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
            relays: Vec::new(),
            mdns: false,
            use_default_relay: false,
            relay_server: false,
        },
        Arc::new(TestNodeHost::new(event_tx)),
    )
}

async fn dial_addr_of(driver: &KcatsDriver) -> String {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let info = driver.eval_json("node [peer] 🔍").await.unwrap();
        let pid = info["peer-id"].as_str().unwrap_or("");
        if let Some(addrs) = info["addrs"].as_array() {
            if let Some(first) = addrs.first().and_then(Value::as_str) {
                if !pid.is_empty() {
                    return if first.contains("/p2p/") {
                        first.to_string()
                    } else {
                        format!("{first}/p2p/{pid}")
                    };
                }
            }
        }
        assert!(Instant::now() < deadline, "timed out waiting for listen addr");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn find_dm_weave_id(driver: &KcatsDriver, peer_name_hint: &str) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Ok(weaves) = driver.list_weaves().await {
            for w in weaves {
                let wid = w["weave_id"].as_str().unwrap_or("");
                let title = w["title"].as_str().unwrap_or("");
                if wid.starts_with("peer:")
                    && (title.contains(peer_name_hint) || peer_name_hint.is_empty())
                {
                    return wid.to_string();
                }
            }
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for DM weave with '{peer_name_hint}'"
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn spawn_smart_mock_localai() -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let req_counter = Arc::new(AtomicUsize::new(0));
    let counter_clone = req_counter.clone();

    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let cnt = counter_clone.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut tmp = [0u8; 8192];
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
                            let hdr = String::from_utf8_lossy(&buf[..pos]);
                            for line in hdr.lines() {
                                if let Some(v) =
                                    line.to_ascii_lowercase().strip_prefix("content-length:")
                                {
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
                cnt.fetch_add(1, Ordering::SeqCst);
                let body = match header_end {
                    Some(he) => &buf[he..buf.len().min(he + content_len)],
                    None => &[],
                };
                let req: Value = serde_json::from_slice(body).unwrap_or_else(|_| json!({}));
                let messages = req["messages"].as_array().cloned().unwrap_or_default();
                let sys_text = messages
                    .first()
                    .and_then(|m| m["content"].as_str())
                    .unwrap_or("");
                let last_msg = messages.last().cloned().unwrap_or_else(|| json!({}));
                let last_role = last_msg["role"].as_str().unwrap_or("");
                let last_content = last_msg["content"].as_str().unwrap_or("");
                let has_tools = req
                    .get("tools")
                    .and_then(Value::as_array)
                    .is_some_and(|a| !a.is_empty());

                // Route mock responses based on which state in wf_assistant_turn / wf_graph_query is calling:
                let resp = if sys_text.contains("NEED_CYPHER") {
                    // Step 1b short-circuit check: force full Cypher pipeline so we exercise SchemaDiscoverer + Cypher execution!
                    json!({
                        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "NEED_CYPHER"}}]
                    })
                } else if sys_text.contains("SUFFICIENT") {
                    json!({
                        "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "{\"status\":\"SUFFICIENT\",\"suggested_keywords\":[]}"}}]
                    })
                } else if sys_text.contains("CRITICAL CYPHER RULES") {
                    json!({
                        "choices": [{
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": "```cypher\nMATCH (p:Person) WHERE toLower(p.name) CONTAINS 'clara' RETURN p.name AS name, p.city AS city\n```"
                            }
                        }]
                    })
                } else if sys_text.contains("Database Results:") || last_content.contains("Database Results:") {
                    if last_content.contains("Boulder") {
                        json!({
                            "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "Clara lives in Boulder (from shared graph)."}}]
                        })
                    } else {
                        json!({
                            "choices": [{"finish_reason": "stop", "message": {"role": "assistant", "content": "No matching Person named Clara was found in your accessible streams."}}]
                        })
                    }
                } else if has_tools && last_role == "user" {
                    // Main `state_asst_reason`: invoke `ask_graph`!
                    json!({
                        "choices": [{
                            "finish_reason": "tool_calls",
                            "message": {
                                "role": "assistant",
                                "reasoning": "Querying conversation's scoped Graph DB for Clara.",
                                "tool_calls": [{
                                    "id": "call_graph_1",
                                    "type": "function",
                                    "function": {
                                        "name": "ask_graph",
                                        "arguments": "{\"question\":\"Where does Clara live?\"}"
                                    }
                                }]
                            }
                        }]
                    })
                } else {
                    // Main `state_asst_reason` after receiving tool result: emit final reply
                    json!({
                        "choices": [{
                            "finish_reason": "stop",
                            "message": {
                                "role": "assistant",
                                "content": format!("Final Answer: {last_content}")
                            }
                        }]
                    })
                };

                let s = serde_json::to_string(&resp).unwrap();
                let wire = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    s.len(),
                    s
                );
                let _ = stream.write_all(wire.as_bytes()).await;
            });
        }
    });

    (format!("http://{addr}/v1"), req_counter)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn p2p_stream_sharing_scoped_graph_rag_isolation_and_bot_streams() {
    let asst_dir = temp_dir("assistant");
    let alice_dir = temp_dir("alice");
    let bob_dir = temp_dir("bob");

    let (event_tx, event_rx) = flume::unbounded::<NodeEvent>();
    let asst_node = boot_test_node(&asst_dir, "Emitt", Some(event_tx));
    let alice_node = boot_test_node(&alice_dir, "Alice", None);
    let bob_node = boot_test_node(&bob_dir, "Bob", None);

    let asst_driver = KcatsDriver::spawn(asst_node.clone());
    let alice_driver = KcatsDriver::spawn(alice_node.clone());
    let bob_driver = KcatsDriver::spawn(bob_node.clone());

    // Publish assistant public profile & counterparty KcatsModule
    asst_driver
        .eval_unit(r#"[[name "Emitt"] [icon "🤖"]] association set-profile"#)
        .await
        .unwrap();
    asst_driver
        .publish_public_module(ASSISTANT_MODULE_KCATS)
        .await
        .unwrap();

    // Open private internal WorkflowRun checkpoint stream (`[share 🔳]`)
    let runs_sid = asst_driver
        .ensure_keyed_stream(
            INTERNAL_RUNS_STREAM_KEY,
            "Assistant Runs",
            true,
            false,
            true,
        )
        .await
        .unwrap();

    let asst_db_path = asst_dir.join("subverse.db");
    let shared_store = kcats_db::open_shared_store(&asst_db_path).unwrap();
    let isolation = Arc::new(ScopeIsolationManager::new(shared_store.clone()));
    isolation.register_internal_stream(&runs_sid);

    let (mock_url, _req_cnt) = spawn_smart_mock_localai().await;
    let localai = LocalAiClient::new(LocalAiConfig {
        base_url: mock_url,
        large_model: "mock-qwen".to_string(),
        small_model: "mock-qwen".to_string(),
        ..LocalAiConfig::default()
    })
    .unwrap();

    let mut tools = ToolRegistry::new();
    tools.register(Arc::new(AskGraphTool));
    tools.register(Arc::new(SpawnSubtaskTool));

    let checkpoints = Arc::new(KcatsCheckpointBackend::new(
        asst_driver.clone(),
        runs_sid.clone(),
    ));
    let observer = Arc::new(WeaveTurnObserver::new(asst_driver.clone(), 3600));
    let engine = StateGraphEngine::new(
        "Emitt",
        shared_store.clone(),
        isolation.clone(),
        checkpoints,
        localai.clone(),
        tools,
        Some(asst_driver.clone()),
        observer,
    );

    let asst_root = asst_node.public_identity().address;
    let alice_root = alice_node.public_identity().address;
    let bob_root = bob_node.public_identity().address;

    let router = WeaveRouter::new(
        asst_node.clone(),
        asst_driver.clone(),
        engine.clone(),
        isolation.clone(),
        localai,
        asst_root.clone(),
        "Emitt".to_string(),
        true,
        3600,
        None,
    );
    let _router_handle = tokio::spawn(router.run_event_loop(event_rx));

    // Connect Alice <-> Assistant and Bob <-> Assistant over real localhost libp2p TCP
    let asst_dial = dial_addr_of(&asst_driver).await;
    alice_driver
        .eval_unit(format!(
            "node [peer] 🔍 {} peer-connect 🗑️",
            kcats_str(&asst_dial)
        ))
        .await
        .unwrap();
    bob_driver
        .eval_unit(format!(
            "node [peer] 🔍 {} peer-connect 🗑️",
            kcats_str(&asst_dial)
        ))
        .await
        .unwrap();

    // Open reciprocal DM weaves
    asst_driver
        .follow_peer(&alice_root, Some("Alice"), true)
        .await
        .unwrap();
    alice_driver
        .follow_peer(&asst_root, Some("Emitt"), true)
        .await
        .unwrap();

    asst_driver
        .follow_peer(&bob_root, Some("Bob"), true)
        .await
        .unwrap();
    bob_driver
        .follow_peer(&asst_root, Some("Emitt"), true)
        .await
        .unwrap();

    let alice_dm_on_alice = find_dm_weave_id(&alice_driver, "").await;
    let bob_dm_on_bob = find_dm_weave_id(&bob_driver, "").await;

    // 1. Alice creates a shared stream using `parcel` (just like a human!), adds Clara in Boulder,
    //    and shares its `stream-cap` into her DM weave with Emitt!
    let alice_parcel_sid = alice_driver
        .create_parcel_stream("Alice Family Contacts")
        .await
        .unwrap();
    alice_driver
        .append_stream_items(
            &alice_parcel_sid,
            &[json!({
                "type": "Person",
                "id": "person_clara_aurora",
                "name": "Clara",
                "city": "Boulder",
            })],
        )
        .await
        .unwrap();
    let alice_cap = alice_driver.stream_cap(&alice_parcel_sid).await.unwrap();
    alice_driver
        .send_weave_assoc(&alice_dm_on_alice, &alice_cap)
        .await
        .unwrap();

    // Wait for Emitt to acknowledge subscribing to Alice's shared stream AND sync Clara into Emitt's DB
    let sync_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let items = alice_driver.weave_items(&alice_dm_on_alice).await.unwrap();
        let raw = serde_json::to_string(&items).unwrap();
        let node_synced = {
            let g = shared_store.lock().unwrap();
            g.connection()
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM current_nodes WHERE id = 'person_clara_aurora')",
                    [],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap_or(false)
        };
        if raw.contains("Subscribed to shared stream") && node_synced {
            break;
        }
        assert!(
            Instant::now() < sync_deadline,
            "timed out waiting for Emitt to sync Alice's shared parcel stream (ack_in_weave={}, node_synced={node_synced})",
            raw.contains("Subscribed to shared stream")
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // 2. Alice asks Emitt "Where does Clara live?" in her DM weave
    alice_driver
        .send_weave_assoc(
            &alice_dm_on_alice,
            &json!({
                "type": "Note",
                "id": "alice_q1",
                "text": "Where does Clara live?",
            }),
        )
        .await
        .unwrap();

    let reply_deadline = Instant::now() + Duration::from_secs(15);
    let alice_items = loop {
        let items = alice_driver.weave_items(&alice_dm_on_alice).await.unwrap();
        let dump = serde_json::to_string(&items).unwrap();
        if dump.contains("Final Answer:") && dump.contains("Boulder") {
            break items;
        }
        assert!(
            Instant::now() < reply_deadline,
            "timed out waiting for Emitt's Boulder answer in Alice's DM; items={dump}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    };

    // Verify thoughts & tool calls are nested inside a single `Thinking` trace scope (`part_of: <trace_id>`)
    // rather than spamming the top-level DM timeline, while the final reply remains top-level.
    let mut trace_parent_id: Option<String> = None;
    let mut nested_steps = 0usize;
    let mut found_top_level_final = false;
    for it in &alice_items {
        let raw_content = it.get("content").unwrap_or(it);
        let unwrapped_holder = subverse_assistant::scope_isolation::unwrap_assoc_value(raw_content);
        let content = unwrapped_holder.as_ref().unwrap_or(raw_content);
        let ctype = content.get("type").and_then(Value::as_str).unwrap_or("");
        let part_of = it
            .get("part_of")
            .or_else(|| content.get("part_of"))
            .and_then(Value::as_str);
        if ctype == "Thinking" {
            let tid = content
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            assert!(
                tid.starts_with("thought_"),
                "unexpected Thinking trace parent id: {content}"
            );
            assert!(
                part_of.is_none(),
                "Thinking trace parent should live at top-level of DM, got part_of={part_of:?}"
            );
            assert!(
                content.get("active_status").is_none(),
                "Thinking trace parent should clear active_status on completion: {content}"
            );
            trace_parent_id = Some(tid);
        }
    }
    let trace_id = trace_parent_id.unwrap_or_else(|| {
        panic!(
            "expected top-level Thinking trace parent card; items={}",
            serde_json::to_string(&alice_items).unwrap()
        )
    });
    for it in &alice_items {
        let raw_content = it.get("content").unwrap_or(it);
        let unwrapped_holder = subverse_assistant::scope_isolation::unwrap_assoc_value(raw_content);
        let content = unwrapped_holder.as_ref().unwrap_or(raw_content);
        let part_of = it
            .get("part_of")
            .or_else(|| content.get("part_of"))
            .and_then(Value::as_str);
        if let Some(txt) = content.as_str() {
            if txt.starts_with("💭 ") || txt.starts_with("▶ `") || txt.starts_with("✓ `") || txt.starts_with("✗ `") {
                assert_eq!(
                    part_of,
                    Some(trace_id.as_str()),
                    "thought/tool card must be nested via part_of into Thinking trace: {it}"
                );
                nested_steps += 1;
            }
            if txt.contains("Final Answer:") && txt.contains("Boulder") {
                assert!(
                    part_of.is_none(),
                    "final reply must stay at top-level (not nested inside Thinking trace): {it}"
                );
                found_top_level_final = true;
            }
        }
    }
    assert!(
        nested_steps >= 2,
        "expected nested thought + tool steps under `{trace_id}`, got {nested_steps}; items={}",
        serde_json::to_string(&alice_items).unwrap()
    );
    assert!(
        found_top_level_final,
        "expected top-level final reply outside Thinking trace; items={}",
        serde_json::to_string(&alice_items).unwrap()
    );

    // Also verify Subverse's actual UI scope projection (`weave_scope_view`) collapses the nested
    // thought & tool cards under `trace_id` with a `ScopeRollup` (`child_count >= 2`).
    let scope_view = alice_node.weave_scope_view(alice_dm_on_alice.clone());
    let trace_rollup = scope_view.items.iter().find_map(|item| {
        item.content
            .nodes
            .get(item.content.root as usize)
            .and_then(|n| n.scope_rollup.as_ref())
            .filter(|r| r.target_id == trace_id)
    });
    assert!(
        trace_rollup.is_some_and(|r| r.child_count >= 2),
        "expected top-level Thinking trace `{trace_id}` to have ScopeRollup with child_count >= 2; top-level count={}",
        scope_view.items.len()
    );

    // 3. Bob asks the SAME Emitt instance "Where does Clara live?" in Bob's DM weave
    //    -> MUST NOT leak Alice's shared stream!
    bob_driver
        .send_weave_assoc(
            &bob_dm_on_bob,
            &json!({
                "type": "Note",
                "id": "bob_q1",
                "text": "Where does Clara live?",
            }),
        )
        .await
        .unwrap();

    let bob_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let items = bob_driver.weave_items(&bob_dm_on_bob).await.unwrap();
        let dump = serde_json::to_string(&items).unwrap();
        if dump.contains("Final Answer:") {
            assert!(
                !dump.contains("Boulder"),
                "SECURITY VIOLATION: Bob's DM leaked Alice's private shared stream! {dump}"
            );
            assert!(
                dump.contains("No matching Person named Clara"),
                "unexpected Bob reply: {dump}"
            );
            break;
        }
        assert!(
            Instant::now() < bob_deadline,
            "timed out waiting for Emitt's reply in Bob's DM; items={dump}"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    // 4. Verify persisted DB StateGraph topology in Emitt's `subverse.db`:
    //    root `wf_assistant_turn` + child `wf_graph_query` linked via `[:spawned_subtask]` and `[:part_of]`!
    {
        let g = shared_store.lock().unwrap();
        let child_count: i64 = g
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM current_edges e
                 JOIN current_nodes child ON child.id = e.target_id AND child.type = 'WorkflowRun'
                 WHERE e.relation = 'spawned_subtask'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert!(
            child_count >= 2,
            "expected persisted wf_graph_query child WorkflowRuns for Alice and Bob turns, got {child_count}"
        );
    }

    // 5. Verify Emitt can author its own stream (as its own cryptographic identity via `parcel` + `📮`)
    //    and share `stream-cap` into Alice's DM weave so Alice syncs it over P2P!
    let bot_stream_sid = asst_driver
        .create_parcel_stream("Emitt Research Feed")
        .await
        .unwrap();
    asst_driver
        .append_stream_items(
            &bot_stream_sid,
            &[json!({
                "type": "Document",
                "id": "doc_bot_digest_1",
                "name": "Weekly Digest",
                "title": "Weekly Digest",
                "body": "Verified P2P knowledge synthesis.",
            })],
        )
        .await
        .unwrap();
    let bot_cap = asst_driver.stream_cap(&bot_stream_sid).await.unwrap();

    // Find Alice's DM weave ID on Emitt's side and send the bot-authored stream capability
    let alice_dm_on_asst = {
        let weaves = asst_driver.list_weaves().await.unwrap();
        weaves
            .iter()
            .find(|w| {
                w["title"]
                    .as_str()
                    .is_some_and(|t| t.contains("Alice"))
            })
            .and_then(|w| w["weave_id"].as_str())
            .unwrap()
            .to_string()
    };
    asst_driver
        .send_weave_assoc(&alice_dm_on_asst, &bot_cap)
        .await
        .unwrap();

    // Alice's commit watcher automatically unlocks & syncs Emitt's stream; verify `doc_bot_digest_1` lands in Alice's DB signed by `asst_root`!
    let alice_db_path = alice_dir.join("subverse.db");
    let alice_store = kcats_db::open_shared_store(&alice_db_path).unwrap();
    let bot_sync_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let asserter_opt: Option<String> = {
            let g = alice_store.lock().unwrap();
            g.connection()
                .query_row(
                    "SELECT _asserter FROM current_nodes WHERE id = 'doc_bot_digest_1' LIMIT 1",
                    [],
                    |r| r.get(0),
                )
                .ok()
        };
        if let Some(asserter) = asserter_opt {
            assert_eq!(
                asserter, asst_root,
                "bot-authored stream item must carry Emitt's cryptographic root address"
            );
            break;
        }
        assert!(
            Instant::now() < bot_sync_deadline,
            "timed out waiting for Alice to sync Emitt's bot-authored stream"
        );
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    _router_handle.abort();
    let _ = std::fs::remove_dir_all(&asst_dir);
    let _ = std::fs::remove_dir_all(&alice_dir);
    let _ = std::fs::remove_dir_all(&bob_dir);
}
