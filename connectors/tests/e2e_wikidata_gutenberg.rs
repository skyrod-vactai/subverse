use bzip2::write::BzEncoder;
use bzip2::Compression as BzCompression;
use flate2::write::GzEncoder;
use flate2::Compression as GzCompression;
use kcats::derivation::*;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::Item;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_connectors::register_connectors_module;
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
    let dir =
        std::env::temp_dir().join(format!("subverse_conn_{tag}_{}_{}", std::process::id(), ns));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn resolve_cache_dir() -> PathBuf {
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
    directories::ProjectDirs::from("org", "skyrod", "kcats")
        .unwrap()
        .data_dir()
        .join("cache")
}

fn write_wikidata_fixtures(dir: &Path) -> (PathBuf, PathBuf) {
    let dump_path = dir.join("wikidata.json.bz2");
    let abstracts_path = dir.join("enwiki-abstract.xml.gz");

    let q36322 = serde_json::json!({
        "type": "item",
        "id": "Q36322",
        "labels": {"en": {"language": "en", "value": "Jane Austen"}},
        "descriptions": {"en": {"language": "en", "value": "English novelist (1775–1817)"}},
        "aliases": {"en": [{"language": "en", "value": "Austen"}]},
        "claims": {
            "P31": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q5"}}}}],
            "P1938": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": "68"}}}],
            "P800": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q170583"}}}}],
            "P569": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"time": "+1775-12-16T00:00:00Z"}}}}]
        },
        "sitelinks": {
            "enwiki": {"site": "enwiki", "title": "Jane Austen"},
            "frwiki": {"site": "frwiki", "title": "Jane Austen"},
            "dewiki": {"site": "dewiki", "title": "Jane Austen"}
        }
    });

    let q170583 = serde_json::json!({
        "type": "item",
        "id": "Q170583",
        "labels": {"en": {"language": "en", "value": "Pride and Prejudice"}},
        "descriptions": {"en": {"language": "en", "value": "1813 novel by Jane Austen"}},
        "aliases": {"en": []},
        "claims": {
            "P31": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q7725634"}}}}],
            "P50": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q36322"}}}}],
            "P2034": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": "1342"}}}],
            "P577": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"time": "+1813-01-28T00:00:00Z"}}}}]
        },
        "sitelinks": {
            "enwiki": {"site": "enwiki", "title": "Pride and Prejudice"},
            "frwiki": {"site": "frwiki", "title": "Orgueil et Préjugés"}
        }
    });

    let q84 = serde_json::json!({
        "type": "item",
        "id": "Q84",
        "labels": {"en": {"language": "en", "value": "London"}},
        "descriptions": {"en": {"language": "en", "value": "capital city of England and the United Kingdom"}},
        "claims": {
            "P31": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q515"}}}}]
        },
        "sitelinks": {
            "enwiki": {"site": "enwiki", "title": "London"}
        }
    });

    let q999999 = serde_json::json!({
        "type": "item",
        "id": "Q999999",
        "labels": {"de": {"language": "de", "value": "Nur Deutsch"}},
        "claims": {
            "P31": [{"mainsnak": {"snaktype": "value", "datavalue": {"value": {"id": "Q5"}}}}]
        },
        "sitelinks": {
            "dewiki": {"site": "dewiki", "title": "Nur Deutsch"}
        }
    });

    // Two concatenated bz2 streams to verify MultiBzDecoder does not truncate after stream #1
    let part1 = format!("[\n{},\n", serde_json::to_string(&q36322).unwrap());
    let part2 = format!(
        "{},\n{},\n{}\n]\n",
        serde_json::to_string(&q170583).unwrap(),
        serde_json::to_string(&q84).unwrap(),
        serde_json::to_string(&q999999).unwrap()
    );

    let mut bz_bytes = Vec::new();
    {
        let mut e1 = BzEncoder::new(&mut bz_bytes, BzCompression::fast());
        e1.write_all(part1.as_bytes()).unwrap();
        e1.finish().unwrap();
    }
    {
        let mut e2 = BzEncoder::new(&mut bz_bytes, BzCompression::fast());
        e2.write_all(part2.as_bytes()).unwrap();
        e2.finish().unwrap();
    }
    std::fs::write(&dump_path, bz_bytes).unwrap();

    let abstracts_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed>
  <doc>
    <title>Wikipedia: Jane Austen</title>
    <abstract>Jane Austen was an English novelist known primarily for her six major novels.</abstract>
  </doc>
  <doc>
    <title>Wikipedia: Pride and Prejudice</title>
    <abstract>Pride and Prejudice is an 1813 novel of manners written by Jane Austen.</abstract>
  </doc>
</feed>
"#;
    let mut gz_bytes = Vec::new();
    {
        let mut gz = GzEncoder::new(&mut gz_bytes, GzCompression::fast());
        gz.write_all(abstracts_xml.as_bytes()).unwrap();
        gz.finish().unwrap();
    }
    std::fs::write(&abstracts_path, gz_bytes).unwrap();

    (dump_path, abstracts_path)
}

fn write_gutenberg_fixtures(dir: &Path) -> (PathBuf, PathBuf, Vec<u8>) {
    let rdf_tar_bz2 = dir.join("rdf-files.tar.bz2");
    let epub_mirror = dir.join("epub_mirror");
    let epub_dir = epub_mirror.join("1342");
    std::fs::create_dir_all(&epub_dir).unwrap();

    let rdf_1342 = r#"<?xml version="1.0" encoding="utf-8"?>
<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
         xmlns:dcterms="http://purl.org/dc/terms/"
         xmlns:pgterms="http://www.gutenberg.org/2009/pgterms/">
  <pgterms:ebook rdf:about="ebooks/1342">
    <dcterms:publisher>Project Gutenberg</dcterms:publisher>
    <dcterms:title>Pride and Prejudice</dcterms:title>
    <dcterms:issued rdf:datatype="http://www.w3.org/2001/XMLSchema#date">1998-06-01</dcterms:issued>
    <dcterms:rights>Public domain in the USA.</dcterms:rights>
    <pgterms:downloads rdf:datatype="http://www.w3.org/2001/XMLSchema#integer">55000</pgterms:downloads>
    <dcterms:language>
      <rdf:Description rdf:nodeID="Nlang">
        <rdf:value rdf:datatype="http://purl.org/dc/terms/RFC4646">en</rdf:value>
      </rdf:Description>
    </dcterms:language>
    <dcterms:creator>
      <pgterms:agent rdf:about="2009/agents/68">
        <pgterms:name>Austen, Jane</pgterms:name>
        <pgterms:birthdate rdf:datatype="http://www.w3.org/2001/XMLSchema#integer">1775</pgterms:birthdate>
        <pgterms:deathdate rdf:datatype="http://www.w3.org/2001/XMLSchema#integer">1817</pgterms:deathdate>
      </pgterms:agent>
    </dcterms:creator>
    <dcterms:subject>
      <rdf:Description rdf:nodeID="Nsubj1">
        <rdf:value>Courtship -- Fiction</rdf:value>
      </rdf:Description>
    </dcterms:subject>
  </pgterms:ebook>
</rdf:RDF>
"#;

    let mut tar_buf = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_buf);
        let raw = rdf_1342.as_bytes();
        let mut header = tar::Header::new_gnu();
        header.set_size(raw.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "cache/epub/1342/pg1342.rdf", raw)
            .unwrap();
        builder.finish().unwrap();
    }
    let mut bz_buf = Vec::new();
    {
        let mut bz = BzEncoder::new(&mut bz_buf, BzCompression::fast());
        bz.write_all(&tar_buf).unwrap();
        bz.finish().unwrap();
    }
    std::fs::write(&rdf_tar_bz2, bz_buf).unwrap();

    // 650,000-byte deterministic EPUB -> 3 chunks at 256 KiB (262144 + 262144 + 125712)
    let mut epub_bytes = vec![0u8; 650_000];
    epub_bytes[0] = b'P';
    epub_bytes[1] = b'K';
    epub_bytes[2] = 0x03;
    epub_bytes[3] = 0x04;
    for (i, b) in epub_bytes.iter_mut().enumerate().skip(4) {
        *b = ((i.wrapping_mul(131).wrapping_add(17)) & 0xff) as u8;
    }
    std::fs::write(epub_dir.join("pg1342.epub"), &epub_bytes).unwrap();

    (rdf_tar_bz2, epub_mirror, epub_bytes)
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

fn eval_edn_tos(node: &SubverseNode, code: &str) -> String {
    let r = node.eval_kcats("workspace".to_string(), code.to_string());
    assert!(r.ok, "kcats `{code}` failed: {:?}", r.error_message);
    let items = node.stack_items_edn();
    assert!(!items.is_empty(), "expected non-empty stack after `{code}`");
    let tos = items[0].clone();
    node.drop_slot(0);
    tos
}

fn wait_for_weave_items_len(node: &SubverseNode, weave_id: &str, min_len: usize) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(12);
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
fn e2e_wikidata_and_gutenberg_pure_kcats_p2p_selective_sync_slice_and_sandbox() {
    std::env::set_var("SUBVERSE_NO_SPAWN", "1");

    let dir = temp_test_dir("e2e_kcats");
    let pub_db = dir.join("publisher.db");
    let client_db = dir.join("client.db");
    let cache_dir = resolve_cache_dir();
    let schemas_dir = std::env::var("SUBVERSE_SCHEMAS_DIR")
        .ok()
        .map(PathBuf::from)
        .filter(|p| p.exists())
        .or_else(|| {
            let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
            p.exists().then_some(p)
        })
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/schemas")
        });

    let (wiki_dump, wiki_abs) = write_wikidata_fixtures(&dir);
    let (rdf_tar_bz2, epub_mirror, expected_epub) = write_gutenberg_fixtures(&dir);

    // 1. Boot Headless Publisher Node A (with connectors registered) & Vanilla Consumer Node B (without connectors)
    let node_a = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: pub_db.to_string_lossy().to_string(),
            device_name: "Dataset Publisher A".to_string(),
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
            device_name: "Vanilla Reader B".to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
            relays: Vec::new(),
            mdns: false,
            use_default_relay: false,
            relay_server: false,
        },
        Arc::new(TestHost::new()),
    );

    // 2. Publisher runs pure .kcats pipelines (`publish-wikidata` & `publish-gutenberg`)
    let pub_wiki_cmd = format!(
        "[[path {:?}] [abstracts-path {:?}] [entity-buckets 16] [prefix-shards 16]] publish-wikidata 🗑️",
        wiki_dump.to_string_lossy(),
        wiki_abs.to_string_lossy()
    );
    let rw1 = node_a.eval_kcats("workspace".to_string(), pub_wiki_cmd.clone());
    assert!(rw1.ok, "publish-wikidata failed: {:?}", rw1.error_message);

    let pub_pg_cmd = format!(
        "[[path {:?}] [epubs-dir {:?}] [book-buckets 16] [prefix-shards 16]] publish-gutenberg 🗑️",
        rdf_tar_bz2.to_string_lossy(),
        epub_mirror.to_string_lossy()
    );
    let rp1 = node_a.eval_kcats("workspace".to_string(), pub_pg_cmd.clone());
    assert!(rp1.ok, "publish-gutenberg failed: {:?}", rp1.error_message);

    // Verify German-only Q999999 was filtered out & inspect row counts before idempotent rerun
    let (nodes_before, edges_before, pg_merkle_root) = {
        let pub_shared = kcats_db::open_shared_store(&pub_db).unwrap();
        let pub_store = pub_shared.lock().unwrap();
        let conn = pub_store.connection();
        let q999_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM current_nodes WHERE id = 'wikidata:Q999999'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(q999_count, 0, "non-enwiki entity Q999999 must be filtered out");

        let root_b64: String = conn
            .query_row(
                "SELECT json_extract(properties, '$.merkle_root') FROM current_nodes WHERE id = 'pg:ebook:1342'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let root_bytes = graph_store::decode_digest_32(&root_b64).expect("valid merkle_root");

        let nc: i64 = conn.query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0)).unwrap();
        let ec: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0)).unwrap();
        (nc, ec, root_bytes)
    };

    // Re-running on unchanged inputs must be a zero-mutation no-op (`[skip-unchanged ✅]`)
    assert!(node_a.eval_kcats("workspace".to_string(), pub_wiki_cmd).ok);
    assert!(node_a.eval_kcats("workspace".to_string(), pub_pg_cmd).ok);
    {
        let pub_shared = kcats_db::open_shared_store(&pub_db).unwrap();
        let pub_store = pub_shared.lock().unwrap();
        let conn = pub_store.connection();
        let nc: i64 = conn.query_row("SELECT COUNT(*) FROM nodes", [], |r| r.get(0)).unwrap();
        let ec: i64 = conn.query_row("SELECT COUNT(*) FROM edges", [], |r| r.get(0)).unwrap();
        assert_eq!(nc, nodes_before, "idempotent rerun must not append duplicate nodes");
        assert_eq!(ec, edges_before, "idempotent rerun must not append duplicate edges");
    }

    // 3. Vanilla Consumer Node B connects to Publisher A and calls `follow` + discovers both Weaves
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

    // Wait for both published `[type Weave]` items to appear in `weaves-db` on Consumer Node B
    let weaves_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let cnt_str = eval_text_on_tos(&node_b, "weaves trusted graph-query 📏 string");
        if cnt_str.parse::<usize>().unwrap_or(0) >= 2 {
            break;
        }
        assert!(
            Instant::now() < weaves_deadline,
            "timed out waiting for 2 discovered Weaves in weaves-db (got {cnt_str})"
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // Verify `handle_is_weave` on an inert `[type Weave]` handle before and after launching
    let first_handle_r = node_b.eval_kcats("workspace".to_string(), "weaves trusted graph-query first [w] 🔍".to_string());
    assert!(first_handle_r.ok);
    let tree0 = node_b.inspect_slot(0).expect("inspect_slot(0)");
    let h0 = tree0.nodes[tree0.root as usize]
        .item_handle
        .clone()
        .expect("root item_handle on Weave");
    assert_eq!(node_b.handle_is_weave(&h0), Some(None));
    node_b.drop_slot(0);

    // Launch all discovered weaves via pure kcats `weaves-db [new-weave] 🚜 ▶️ 🗑️`
    let launch_res = node_b.eval_kcats(
        "workspace".to_string(),
        "weaves trusted graph-query [[w] 🔍 weave] 🚜 ▶️ 🗑️".to_string(),
    );
    assert!(launch_res.ok, "launching weaves failed: {:?}", launch_res.error_message);

    // Verify `handle_is_weave` now reports running weave ID
    let check_handle_r = node_b.eval_kcats("workspace".to_string(), "weaves trusted graph-query first [w] 🔍".to_string());
    assert!(check_handle_r.ok);
    let tree0_run = node_b.inspect_slot(0).expect("inspect_slot(0)");
    let h0_run = tree0_run.nodes[tree0_run.root as usize]
        .item_handle
        .clone()
        .expect("root item_handle on running Weave");
    assert!(matches!(node_b.handle_is_weave(&h0_run), Some(Some(_))));
    node_b.drop_slot(0);

    // 4. Selective Prefix + Bucket Sync inside the self-contained Wikidata Weave ("Jane Austen")
    assert!(
        node_b
            .eval_kcats("workspace".to_string(), "node [weaves input] 🔍 \"weave_wikidata\" ask 📤 •🗑️ \"Jane Austen\" 📮 🗑️".to_string())
            .ok
    );
    let ja_items = wait_for_weave_items_len(&node_b, "weave_wikidata", 1);
    assert!(
        ja_items[0].contains("wikidata:Q36322")
            && ja_items[0].contains("Person")
            && ja_items[0].contains("six major novels")
            && ja_items[0].contains("pg:author:68"),
        "expected Q36322 Person with abstract and pg:author:68 join, got: {}",
        ja_items[0]
    );

    let sid_q36322 = lookup_shard_stream_id(&node_b, "wikidata", "bucket_2"); // 36322 % 16
    let sid_q170583 = lookup_shard_stream_id(&node_b, "wikidata", "bucket_7"); // 170583 % 16
    let sid_q84 = lookup_shard_stream_id(&node_b, "wikidata", "bucket_4"); // 84 % 16
    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        assert!(c_store.contiguous_readable_seq(&sid_q36322).unwrap_or(0) > 0);
        assert_eq!(c_store.contiguous_readable_seq(&sid_q170583).unwrap_or(0), 0);
        assert_eq!(c_store.contiguous_readable_seq(&sid_q84).unwrap_or(0), 0);
    }

    // 5. Direct Q-ID Bucket Sync (`Q170583`), leaving unrelated London `bucket_4` unsynced
    assert!(
        node_b
            .eval_kcats("workspace".to_string(), "node [weaves input] 🔍 \"weave_wikidata\" ask 📤 •🗑️ \"Q170583\" 📮 🗑️".to_string())
            .ok
    );
    let pp_items = wait_for_weave_items_len(&node_b, "weave_wikidata", 2);
    assert!(
        pp_items[1].contains("wikidata:Q170583")
            && pp_items[1].contains("Book")
            && pp_items[1].contains("pg:ebook:1342"),
        "expected Q170583 Book with same_entity_as pg:ebook:1342, got: {}",
        pp_items[1]
    );
    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        assert!(c_store.contiguous_readable_seq(&sid_q170583).unwrap_or(0) > 0);
        assert_eq!(
            c_store.contiguous_readable_seq(&sid_q84).unwrap_or(0),
            0,
            "London shard bucket_4 must still remain unsynced"
        );
    }

    // 6. Self-contained Project Gutenberg Weave + Partial Range-Verified `blob-slice` + `book-open`
    assert!(
        node_b
            .eval_kcats(
                "workspace".to_string(),
                "node [weaves input] 🔍 \"weave_gutenberg\" ask 📤 •🗑️ \"Pride and Prejudice\" 📮 🗑️".to_string(),
            )
            .ok
    );
    let pg_items = wait_for_weave_items_len(&node_b, "weave_gutenberg", 1);
    assert!(
        pg_items[0].contains("pg:ebook:1342") && pg_items[0].contains("650000"),
        "expected Book pg:ebook:1342 with 650000 byte_size, got: {}",
        pg_items[0]
    );
    assert!(
        node_b
            .eval_kcats("workspace".to_string(), "node [weaves items] 🔍 \"weave_gutenberg\" ask liberator collect •🗑️ first".to_string())
            .ok
    );
    let book_tree = node_b.inspect_slot(0).expect("inspect_slot(0) Book");
    let book_handle = book_tree.nodes[book_tree.root as usize]
        .item_handle
        .clone()
        .expect("root item_handle on Book");
    assert!(node_b.handle_has_blob(&book_handle));
    node_b.drop_slot(0);

    let expected_slice_item: Item = expected_epub[300_000..304_096].to_vec().fit();
    let slice_code = format!(
        "node [peer] 🔍 node [weaves items] 🔍 \"weave_gutenberg\" ask liberator collect •🗑️ first 300000 4096 blob-slice {} =",
        kcats::serialize::Emit::emit(&expected_slice_item)
    );
    let slice_res = eval_edn_tos(&node_b, &slice_code);
    assert_eq!(slice_res, "✅", "partial range-verified blob-slice must match fixture slice");

    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        let st = c_store
            .blob_status(&pg_merkle_root)
            .unwrap()
            .expect("blob status must exist after slice");
        assert_eq!(st.present_chunks, 1, "only middle chunk 1 should be fetched");
        assert_eq!(st.chunk_count, 3);
        assert!(!st.complete);
    }

    let exported_path_str = eval_text_on_tos(&node_b, "node [os open] 🔍 node [weaves items] 🔍 \"weave_gutenberg\" ask liberator collect •🗑️ first ask 📤 •🗑️");
    let exported_path = PathBuf::from(&exported_path_str);
    assert_eq!(
        std::fs::read(&exported_path).expect("exported epub must be readable"),
        expected_epub
    );
    assert!(
        std::fs::metadata(&exported_path)
            .unwrap()
            .permissions()
            .readonly(),
        "exported EPUB must be read-only"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let hex_root = hex::encode(pg_merkle_root);
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let cas_path = {
            let c_store = c_shared.lock().unwrap();
            c_store
                .blob_dir()
                .join(&hex_root[0..2])
                .join(&hex_root[2..4])
                .join(format!("{hex_root}.blob"))
        };
        assert_eq!(
            std::fs::metadata(&cas_path).unwrap().ino(),
            std::fs::metadata(&exported_path).unwrap().ino(),
            "exported unencrypted EPUB must share inode (zero-copy hardlink) with CAS .blob"
        );
    }

    // 7. Weave Sandbox Security Verification: revoked words fail with `"word is not defined"`
    let sandbox_probe = r#"
    [[id "weave_sandbox_probe"]
     [title "Sandbox Probe"]
     [program [[display] 🔍
               [[["/tmp/subverse_probe.txt" file-out] [[reason] 🔍] 🩹 ▶️]
                [[vault] [[reason] 🔍] 🩹 ▶️]
                [[my-dh] [[reason] 🔍] 🩹 ▶️]
                [["x" stream] [[reason] 🔍] 🩹 ▶️]
                [[node [os open] 🔍 "x" ask 📤 •🗑️] [[reason] 🔍] 🩹 ▶️]]
               [▶️] 🚜 ▶️
               📮 🗑️]]]
    weave 🗑️
    "#;
    let probe_launch = node_b.eval_kcats("workspace".to_string(), sandbox_probe.to_string());
    assert!(
        probe_launch.ok,
        "sandbox probe weave launch failed: {:?}",
        probe_launch.error_message
    );
    let probe_items = wait_for_weave_items_len(&node_b, "weave_sandbox_probe", 1);
    let reasons = &probe_items[0];
    let match_count = reasons.matches("word is not defined").count()
        + reasons.matches("type mismatch").count();
    assert_eq!(
        match_count, 5,
        "all 5 revoked capabilities inside Weave sandbox must fail, got: {reasons}"
    );

    drop(node_b);
    drop(node_a);
    let _ = std::fs::remove_dir_all(&dir);
}
