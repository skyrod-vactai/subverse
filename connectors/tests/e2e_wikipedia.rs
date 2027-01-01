use bzip2::write::BzEncoder;
use bzip2::Compression as BzCompression;
use kcats::types::container::pipe::db as kcats_db;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_connectors::register_connectors_module;
use subverse_core::markdown_doc::resolve_md_anchor;
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, NodeEvent, PlatformHost, SubverseNode,
    UiKind,
};

struct TestHost {
    keystore: Mutex<BTreeMap<String, Vec<u8>>>,
}

impl TestHost {
    fn new() -> Self {
        Self {
            keystore: Mutex::new(BTreeMap::new()),
        }
    }
}

impl PlatformHost for TestHost {
    fn network_state(&self) -> HostNetworkState {
        HostNetworkState {
            online: true,
            metered: false,
            saver: false,
            kind: Some("wifi".to_string()),
        }
    }

    fn power_state(&self) -> HostPowerState {
        HostPowerState {
            source: "ac".to_string(),
            level: Some(100),
            charging: true,
            saver: false,
        }
    }

    fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(num_bytes as usize);
        while out.len() < num_bytes as usize {
            let k = graph_store::generate_signing_key().to_bytes();
            let take = (num_bytes as usize - out.len()).min(32);
            out.extend_from_slice(&k[..take]);
        }
        out
    }

    fn secure_get(&self, key: String) -> Option<Vec<u8>> {
        self.keystore.lock().ok()?.get(&key).cloned()
    }

    fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
        let Ok(mut g) = self.keystore.lock() else {
            return false;
        };
        g.insert(key, value);
        true
    }

    fn set_multicast_lock(&self, _enabled: bool) {}

    fn launch_payment_uri(&self, _uri: String) -> bool {
        true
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

    fn on_event(&self, _event: NodeEvent) {}
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "subverse_wiki_e2e_{tag}_{}_{}",
        std::process::id(),
        ns
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn resolve_cache_dir(fallback_root: &Path) -> PathBuf {
    if let Ok(env_dir) = std::env::var("KCATS_CACHE") {
        let p = PathBuf::from(env_dir.trim());
        if p.exists() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let std_path = PathBuf::from(home).join(".local/share/kcats/cache");
        if std_path.exists() {
            return std_path;
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("org", "skyrod", "kcats") {
        let p = proj.cache_dir().to_path_buf();
        if p.exists() {
            return p;
        }
    }
    let fallback = fallback_root.join("cache");
    std::fs::create_dir_all(&fallback).unwrap();
    fallback
}

fn resolve_schemas_dir() -> PathBuf {
    std::env::var("SUBVERSE_SCHEMAS_PATH")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .or_else(|| {
            let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
            p.exists().then_some(p)
        })
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/schemas")
        })
}

fn bz2_compress(bytes: &[u8]) -> Vec<u8> {
    let mut enc = BzEncoder::new(Vec::new(), BzCompression::fast());
    enc.write_all(bytes).unwrap();
    enc.finish().unwrap()
}

fn write_multistream_wiki_fixture(dir: &Path) -> (PathBuf, PathBuf) {
    let dump_path = dir.join("enwiki-test-pages-articles-multistream.xml.bz2");
    let index_path = dir.join("enwiki-test-pages-articles-multistream-index.txt.bz2");

    let header = br#"<mediawiki xmlns="http://www.mediawiki.org/xml/export-0.11/"><siteinfo><sitename>Wikipedia</sitename></siteinfo>"#;
    let stream1 = br#"<page><title>Albert Einstein</title><ns>0</ns><id>10</id><revision><text>{{Infobox scientist | name = Albert Einstein | field = [[Theoretical physics]] }}
'''Albert Einstein''' was a theoretical physicist who developed [[General relativity]] and contributed to [[Quantum mechanics]].

== Legacy ==
See also [[Rust (programming language)#Syntax|Rust syntax]].</text></revision></page><page><title>General relativity</title><ns>0</ns><id>11</id><revision><text>'''General relativity''' is the geometric theory of gravitation published by [[Albert Einstein]] in 1915.</text></revision></page><page><title>Talk:Albert Einstein</title><ns>1</ns><id>12</id><revision><text>Talk page should be ignored.</text></revision></page>"#;
    let stream2 = br#"<page><title>USA</title><ns>0</ns><id>20</id><redirect title="United States" /><revision><text>#REDIRECT [[United States]]</text></revision></page><page><title>United States</title><ns>0</ns><id>21</id><revision><text>The '''United States''' ('''USA''') is a federal republic in North America.</text></revision></page><page><title>Rust (programming language)</title><ns>0</ns><id>22</id><revision><text>'''Rust''' is a systems programming language emphasizing memory safety.

== Overview ==
Rust prevents data races.

== Syntax ==
Rust uses curly braces, match expressions, and ownership borrowing.</text></revision></page></mediawiki>"#;

    let mut dump_bytes = bz2_compress(header);
    let offset_1 = dump_bytes.len() as u64;
    dump_bytes.extend_from_slice(&bz2_compress(stream1));
    let offset_2 = dump_bytes.len() as u64;
    dump_bytes.extend_from_slice(&bz2_compress(stream2));
    std::fs::write(&dump_path, &dump_bytes).unwrap();

    let index_txt = format!(
        "{offset_1}:10:Albert Einstein\n\
         {offset_1}:11:General relativity\n\
         {offset_1}:12:Talk:Albert Einstein\n\
         {offset_2}:20:USA\n\
         {offset_2}:21:United States\n\
         {offset_2}:22:Rust (programming language)\n"
    );
    std::fs::write(&index_path, &bz2_compress(index_txt.as_bytes())).unwrap();
    (dump_path, index_path)
}

fn eval_text_on_tos(node: &SubverseNode, code: &str) -> String {
    let r = node.eval_kcats("workspace".to_string(), code.to_string());
    assert!(r.ok, "kcats `{code}` failed: {:?}", r.error_message);
    let tree = node.inspect_slot(0).expect("ToS inspect_slot(0)");
    let out = match &tree.nodes[tree.root as usize].kind {
        UiKind::Text { value, .. } => value.clone(),
        other => panic!("expected Text UiKind on ToS, got {other:?}"),
    };
    node.drop_slot(0);
    out
}

fn wait_for_weave_items_len(node: &SubverseNode, weave_id: &str, min_len: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let len_str = eval_text_on_tos(node, &format!("node [weaves items] 🔍 \"{weave_id}\" ask liberator collect •🗑️ 📏 string"));
        let len = len_str.parse::<usize>().unwrap_or(0);
        if len >= min_len {
            return (0..len)
                .map(|i| {
                    eval_text_on_tos(node, &format!("node [weaves items] 🔍 \"{weave_id}\" ask liberator collect •🗑️ [{i}] 🔍 emit"))
                })
                .collect();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for weave `{weave_id}` to emit {min_len} item(s)"
        );
        std::thread::sleep(Duration::from_millis(80));
    }
}

fn lookup_shard_stream_id(node: &SubverseNode, dataset: &str, shard_key: &str) -> String {
    let code = format!(
        "[[s? DatasetShard [[dataset \"{dataset}\"] [shard_key \"{shard_key}\"]]] [limit 1]] [s?] graph-query first [s shard_cap id] 🔍"
    );
    eval_text_on_tos(node, &code)
}

#[test]
fn e2e_wikipedia_p2p_selective_sync_redirects_citations_and_redlinks() {
    std::env::set_var("SUBVERSE_NO_SPAWN", "1");

    let dir = temp_test_dir("p2p");
    let pub_db = dir.join("pub.db");
    let client_db = dir.join("client.db");
    let cache_dir = resolve_cache_dir(&dir);
    let schemas_dir = resolve_schemas_dir();
    let (dump_path, _index_path) = write_multistream_wiki_fixture(&dir);

    // 1. Boot Publisher Node A (with connectors) and Vanilla Consumer Node B (no connectors)
    let node_a = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: pub_db.to_string_lossy().to_string(),
            device_name: "Wikipedia Publisher A".to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
            relays: Vec::new(),
            mdns: false,
            use_default_relay: false,
            relay_server: false,
        },
        Arc::new(TestHost::new()),
    );
    register_connectors_module(&node_a).expect("register connectors module on publisher");

    let node_b = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: client_db.to_string_lossy().to_string(),
            device_name: "Wikipedia Reader B".to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
            relays: Vec::new(),
            mdns: false,
            use_default_relay: false,
            relay_server: false,
        },
        Arc::new(TestHost::new()),
    );

    // 2. Publish multistream Wikipedia fixture with 8 title shards & 32 exact buckets
    let pub_cmd = format!(
        "[[path {:?}] [title-shards 8] [exact-buckets 32]] publish-wikipedia 🗑️",
        dump_path.to_string_lossy()
    );
    let res1 = node_a.eval_kcats("workspace".to_string(), pub_cmd.clone());
    assert!(res1.ok, "publish-wikipedia failed: {:?}", res1.error_message);

    // Confirm Talk: page is excluded and record SQLite node count before idempotent rerun
    let nodes_before: i64 = {
        let pub_shared = kcats_db::open_shared_store(&pub_db).unwrap();
        let pub_store = pub_shared.lock().unwrap();
        let conn = pub_store.connection();
        let meta_cnt: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM current_nodes WHERE id = 'wiki:meta:wikipedia'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(meta_cnt, 1, "expected 1 WikiDatasetMeta row");
        let meta_shards: i64 = conn
            .query_row(
                "SELECT CAST(json_extract(properties, '$.title_shards') AS INTEGER) FROM current_nodes WHERE id = 'wiki:meta:wikipedia'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(meta_shards, 8, "expected WikiDatasetMeta title_shards = 8");
        conn.query_row(
            "SELECT COUNT(*) FROM nodes WHERE type NOT IN ('ProfileSlotBeacon', 'VaultDevice')",
            [],
            |r| r.get(0),
        )
        .unwrap()
    };

    // Verify cleanup removed all subverse_wiki_work_* dirs under fixture dir
    let leftover_work = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .any(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with("subverse_wiki_work_")
        });
    assert!(
        !leftover_work,
        "wikipedia-cleanup must remove temporary subverse_wiki_work_* dir"
    );

    // Re-run publish-wikipedia on unchanged DB (exercises fast `serve-dataset` resume path)
    let res2 = node_a.eval_kcats("workspace".to_string(), pub_cmd);
    assert!(res2.ok, "second publish-wikipedia (serve-dataset) failed: {:?}", res2.error_message);
    {
        let pub_shared = kcats_db::open_shared_store(&pub_db).unwrap();
        let pub_store = pub_shared.lock().unwrap();
        let nodes_after: i64 = pub_store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM nodes WHERE type NOT IN ('ProfileSlotBeacon', 'VaultDevice')",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            nodes_after, nodes_before,
            "idempotent serve-dataset rerun must not duplicate nodes"
        );
    }

    // 3. Connect Consumer B to Publisher A, follow, and launch self-contained Wikipedia Weave
    let mut mesh_a = node_a.peer_mesh_status();
    let mesh_deadline = Instant::now() + Duration::from_secs(5);
    while mesh_a.listen_addrs.is_empty() && Instant::now() < mesh_deadline {
        std::thread::sleep(Duration::from_millis(25));
        mesh_a = node_a.peer_mesh_status();
    }
    let raw_addr = mesh_a.listen_addrs.first().expect("publisher listen addr");
    let pub_dial = if raw_addr.contains("/p2p/") {
        raw_addr.clone()
    } else {
        format!("{raw_addr}/p2p/{}", mesh_a.peer_id)
    };
    let pub_root = node_a.public_identity().address;

    let conn_res = node_b.eval_kcats(
        "workspace".to_string(),
        format!("node [peer] 🔍 \"{pub_dial}\" peer-connect 🗑️"),
    );
    assert!(conn_res.ok, "peer-connect failed: {:?}", conn_res.error_message);
    std::thread::sleep(Duration::from_millis(120));

    let follow_res = node_b.eval_kcats("workspace".to_string(), format!("\"{pub_root}\" follow 🗑️"));
    assert!(follow_res.ok, "follow failed: {:?}", follow_res.error_message);

    let weaves_deadline = Instant::now() + Duration::from_secs(12);
    loop {
        let cnt_str = eval_text_on_tos(&node_b, "weaves trusted graph-query 📏 string");
        if cnt_str.parse::<usize>().unwrap_or(0) >= 1 {
            break;
        }
        assert!(
            Instant::now() < weaves_deadline,
            "timed out waiting for Wikipedia Weave in weaves-db"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    let launch_res = node_b.eval_kcats(
        "workspace".to_string(),
        "weaves trusted graph-query [[w] 🔍 weave] 🚜 ▶️ 🗑️".to_string(),
    );
    assert!(
        launch_res.ok,
        "launching weaves failed: {:?}",
        launch_res.error_message
    );

    // 4. Search `"einstein"` -> returns Albert Einstein `[type Document]` with infobox + wiki links + selective sync
    let q1 = node_b.eval_kcats(
        "workspace".to_string(),
        "node [weaves input] 🔍 \"weave_wikipedia\" ask 📤 •🗑️ \"einstein\" 📮 🗑️".to_string(),
    );
    assert!(q1.ok, "sending 'einstein' failed: {:?}", q1.error_message);
    let items1 = wait_for_weave_items_len(&node_b, "weave_wikipedia", 1);
    assert!(
        items1[0].contains("Albert Einstein") && items1[0].contains("Document"),
        "expected Albert Einstein Document, got: {}",
        items1[0]
    );
    let body1 = eval_text_on_tos(&node_b, "node [weaves items] 🔍 \"weave_wikipedia\" ask liberator collect •🗑️ [0] 🔍 [body] 🔍");
    assert!(
        body1.contains("subverse:wiki:General_relativity"),
        "expected General relativity link, got: {body1}"
    );
    assert!(
        body1.contains("subverse:wiki:Rust_%28programming_language%29#syntax"),
        "expected encoded Rust syntax section link, got: {body1}"
    );
    assert!(
        !body1.contains("Talk page should be ignored"),
        "Talk: namespace must be filtered out"
    );

    // Check selective shard sync on Node B: some title shards synced, other shards NOT synced!
    let mut synced_shards = 0usize;
    let mut unsynced_shards = 0usize;
    for s in 0..8 {
        let sid = lookup_shard_stream_id(&node_b, "wikipedia", &format!("title_{s}"));
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        if c_store.contiguous_readable_seq(&sid).unwrap_or(0) > 0 {
            synced_shards += 1;
        } else {
            unsynced_shards += 1;
        }
    }
    assert!(
        synced_shards >= 1 && unsynced_shards >= 1,
        "expected selective sync (synced={synced_shards}, unsynced={unsynced_shards})"
    );

    // 5. Redirect lookup `"USA"` -> follows `#REDIRECT [[United States]]`
    let q2 = node_b.eval_kcats(
        "workspace".to_string(),
        "node [weaves input] 🔍 \"weave_wikipedia\" ask 📤 •🗑️ \"USA\" 📮 🗑️".to_string(),
    );
    assert!(q2.ok, "sending 'USA' failed: {:?}", q2.error_message);
    let items2 = wait_for_weave_items_len(&node_b, "weave_wikipedia", 2);
    assert!(
        items2[1].contains("United States") && items2[1].contains("wiki:United_States"),
        "expected USA redirect to United States, got: {}",
        items2[1]
    );
    assert!(
        node_b.ensure_document_synced("wiki:USA".to_string()),
        "wiki:USA citation lookup must resolve redirect on demand"
    );
    let usa_tree = node_b
        .inspect_item_by_handle_or_id("wiki:USA".to_string())
        .expect("wiki:USA must resolve via requested_id handle");
    match &usa_tree.nodes[usa_tree.root as usize].kind {
        UiKind::Document { title, .. } => assert_eq!(title, "United States"),
        other => panic!("expected Document for wiki:USA redirect, got {other:?}"),
    }

    // 6. On-demand clickable citation link with `%28`/`%29` + `#Syntax` section anchor
    assert!(
        node_b.ensure_document_synced("wiki:Rust_%28programming_language%29#Syntax".to_string()),
        "ensure_document_synced must resolve wiki:Rust_%28programming_language%29#Syntax on demand"
    );
    let rust_tree = node_b
        .inspect_item_by_handle_or_id("wiki:Rust_%28programming_language%29#Syntax".to_string())
        .expect("inspect_item_by_handle_or_id must strip #Syntax and return Rust Document");
    match &rust_tree.nodes[rust_tree.root as usize].kind {
        UiKind::Document {
            title,
            anchors,
            raw_markdown,
            ..
        } => {
            assert_eq!(title, "Rust (programming language)");
            assert!(raw_markdown.contains("Rust uses curly braces"));
            assert!(
                resolve_md_anchor(anchors, "Syntax").is_some(),
                "expected #Syntax anchor in Rust anchors: {anchors:?}"
            );
        }
        other => panic!("expected Document for Rust citation, got {other:?}"),
    }

    // 7. Missing citation redlink returns false quickly without polluting weave items
    let items_before = eval_text_on_tos(&node_b, "node [weaves items] 🔍 \"weave_wikipedia\" ask liberator collect •🗑️ 📏 string")
        .parse::<usize>()
        .unwrap();
    let t0 = Instant::now();
    let miss = node_b.ensure_document_synced("wiki:Nonexistent_Article_XYZ".to_string());
    let miss_elapsed = t0.elapsed();
    assert!(!miss, "nonexistent wiki article must return false");
    assert!(
        miss_elapsed < Duration::from_secs(3),
        "redlink fast-fail took too long: {miss_elapsed:?}"
    );
    std::thread::sleep(Duration::from_millis(120));
    let items_after = eval_text_on_tos(&node_b, "node [weaves items] 🔍 \"weave_wikipedia\" ask liberator collect •🗑️ 📏 string")
        .parse::<usize>()
        .unwrap();
    assert_eq!(
        items_after, items_before,
        "CitationNotFound must not appear as an item inside weave_wikipedia"
    );

    drop(node_b);
    drop(node_a);
    let _ = std::fs::remove_dir_all(&dir);
}
