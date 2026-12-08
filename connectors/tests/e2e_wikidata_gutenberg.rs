use bzip2::write::BzEncoder;
use bzip2::Compression as BzCompression;
use flate2::write::GzEncoder;
use flate2::Compression as GzCompression;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::Emit;
use kcats::types::container::associative::Association;
use kcats::types::container::pipe::{db as kcats_db, p2p as kcats_p2p};
use kcats::types::container::List;
use kcats::types::Item;
use std::future::IntoFuture;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use subverse_connectors::{
    catalog_capability_item, ingest_gutenberg, ingest_wikidata, share_published_dataset,
    GutenbergConfig, WikidataConfig,
};
use subverse_core::{
    HostNetworkState, HostPowerState, NodeEvent, PlatformHost, SubverseNode, UiKind,
};

struct TestHost;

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

    fn secure_get(&self, _key: String) -> Option<Vec<u8>> {
        None
    }

    fn secure_set(&self, _key: String, _value: Vec<u8>) -> bool {
        true
    }

    fn set_multicast_lock(&self, _enabled: bool) {}

    fn launch_payment_uri(&self, _uri: String) -> bool {
        true
    }

    fn on_event(&self, _event: NodeEvent) {}
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("subverse_conn_{tag}_{}_{}", std::process::id(), ns));
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
    match &tree.nodes[tree.root as usize].kind {
        UiKind::Text { value, .. } => value.clone(),
        other => panic!("expected Text UiKind on ToS, got {other:?}"),
    }
}

#[test]
fn e2e_wikidata_and_gutenberg_p2p_selective_sync_partial_slice_and_book_open() {
    std::env::set_var("SUBVERSE_NO_SPAWN", "1");
    std::env::set_var("SUBVERSE_NO_MDNS", "1");

    let dir = temp_test_dir("e2e");
    let pub_db = dir.join("publisher.db");
    let client_db = dir.join("client.db");
    let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
        .unwrap()
        .data_dir()
        .join("cache");
    let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");

    let (wiki_dump, wiki_abs) = write_wikidata_fixtures(&dir);
    let (rdf_tar_bz2, epub_mirror, expected_epub) = write_gutenberg_fixtures(&dir);

    // Initialize Client SubverseNode first (also sets PlatformConfig stdlib cache!)
    let node_b = SubverseNode::new_clean(
        cache_dir.to_string_lossy().to_string(),
        schemas_dir.to_string_lossy().to_string(),
        client_db.to_string_lossy().to_string(),
        "Reader Peer B".to_string(),
        Arc::new(TestHost),
    );

    // 1. Peer A (Publisher) ingests compressed Wikidata & Gutenberg fixtures
    let seed_wiki = [0x11u8; 32];
    let seed_pg = [0x22u8; 32];
    let wiki_cfg = WikidataConfig {
        db_path: pub_db.clone(),
        dump_path: wiki_dump,
        abstracts_path: Some(wiki_abs),
        seed: seed_wiki,
        limit: None,
        full_snapshot: false,
    };
    let wiki_report = ingest_wikidata(&wiki_cfg).expect("wikidata ingest");
    assert_eq!(wiki_report.blobs.len(), 0);
    assert!(
        wiki_report.shard_streams.contains_key("bucket_0482"), // 36322 % 1024
        "Q36322 bucket missing"
    );
    assert!(
        wiki_report.shard_streams.contains_key("bucket_0599"), // 170583 % 1024
        "Q170583 bucket missing"
    );
    assert!(
        wiki_report.shard_streams.contains_key("bucket_0084"), // 84 % 1024
        "Q84 bucket missing"
    );

    let pg_cfg = GutenbergConfig {
        db_path: pub_db.clone(),
        rdf_path: rdf_tar_bz2,
        epub_mirror: Some(epub_mirror),
        seed: seed_pg,
        limit: None,
        full_snapshot: false,
    };
    let pg_report = ingest_gutenberg(&pg_cfg).expect("gutenberg ingest");
    assert_eq!(pg_report.blobs.len(), 1);
    assert_eq!(pg_report.blobs[0].chunk_count, 3);
    assert_eq!(pg_report.blobs[0].byte_size, 650_000);
    let expected_merkle_root = pg_report.blobs[0].merkle_root;

    // Verify German-only Q999999 was filtered out
    {
        let pub_shared = kcats_db::open_shared_store(&pub_db).unwrap();
        let pub_store = pub_shared.lock().unwrap();
        let q999_count: i64 = pub_store
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM current_nodes WHERE id = 'wikidata:Q999999'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(q999_count, 0, "non-enwiki entity Q999999 must be filtered out");
    }

    // Re-running on unchanged inputs must be a zero-mutation no-op
    let wiki_rerun = ingest_wikidata(&wiki_cfg).expect("wikidata rerun");
    assert_eq!(wiki_rerun.nodes_upserted, 0);
    assert_eq!(wiki_rerun.edges_upserted, 0);
    assert_eq!(wiki_rerun.streams_sealed, 0);

    let pg_rerun = ingest_gutenberg(&pg_cfg).expect("gutenberg rerun");
    assert_eq!(pg_rerun.nodes_upserted, 0);
    assert_eq!(pg_rerun.edges_upserted, 0);
    assert_eq!(pg_rerun.streams_sealed, 0);

    // 2. Start Publisher Peer A over libp2p and share both datasets
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (peer_a, pub_addr) = rt.block_on(async {
        let listen_list: List = vec!["/ip4/127.0.0.1/tcp/0".to_string().fit()]
            .into_iter()
            .collect();
        let cfg: Item = Association::derive_iter([
            (fit!("listen"), listen_list.fit()),
            (fit!("db"), pub_db.to_string_lossy().to_string().fit()),
            (fit!("mdns"), false.fit()),
        ])
        .fit();
        let peer_a = kcats_p2p::peer_start(cfg)
            .into_future()
            .await
            .expect("publisher peer_start");
        share_published_dataset(&peer_a, &wiki_report)
            .await
            .expect("share wikidata");
        share_published_dataset(&peer_a, &pg_report)
            .await
            .expect("share gutenberg");

        let info = kcats_p2p::peer_runtime_info(peer_a.clone())
            .into_future()
            .await
            .expect("publisher runtime info");
        let pub_addr = info.listen_addrs[0].clone();
        (peer_a, pub_addr)
    });

    // 3. Connect Reader Peer B to Publisher Peer A and sync ONLY:
    //    - Wikidata Root Catalog
    //    - Gutenberg Root Catalog + bucket_62 (1342 % 64)
    let conn_res = node_b.eval_kcats(
        "workspace".to_string(),
        format!("local-peer \"{pub_addr}\" peer-connect 🗑️"),
    );
    assert!(conn_res.ok, "peer-connect failed: {:?}", conn_res.error_message);

    let wiki_cat_cap = catalog_capability_item(&wiki_report);
    let pg_cat_cap = catalog_capability_item(&pg_report);
    let pg_b62 = pg_report.shard_streams.get("bucket_62").expect("bucket_62");
    let pg_b62_cap: Item = Association::derive_iter([
        (fit!("type"), fit!("Stream")),
        (fit!("id"), pg_b62.pubkey.to_vec().fit()),
        (fit!("pubkey"), pg_b62.pubkey.to_vec().fit()),
        (fit!("encrypted"), false.fit()),
    ])
    .fit();

    for (label, cap) in [
        ("wiki_catalog", wiki_cat_cap),
        ("pg_catalog", pg_cat_cap),
        ("pg_bucket_62", pg_b62_cap),
    ] {
        let sync_res = node_b.eval_kcats(
            "workspace".to_string(),
            format!("local-peer {} stream-sync 🗑️", cap.emit()),
        );
        assert!(sync_res.ok, "sync {label} failed: {:?}", sync_res.error_message);
    }

    // 4. Selective Prefix + Q-ID Bucket Sync via `wiki-lookup` ("Jane Austen")
    let ja_lookup = node_b.eval_kcats("workspace".to_string(), "\"Jane Austen\" wiki-lookup".to_string());
    assert!(ja_lookup.ok, "Jane Austen wiki-lookup failed: {:?}", ja_lookup.error_message);
    let ja_edn = eval_text_on_tos(&node_b, "emit");
    let _ = node_b.eval_kcats("workspace".to_string(), "🗑️".to_string());
    assert!(
        ja_edn.contains("wikidata:Q36322")
            && ja_edn.contains("Person")
            && ja_edn.contains("six major novels")
            && ja_edn.contains("pg:author:68"),
        "expected Q36322 Person with abstract and pg:author:68 join, got: {ja_edn}"
    );

    let sid_q36322 = &wiki_report.shard_streams["bucket_0482"].stream_id;
    let sid_q170583 = &wiki_report.shard_streams["bucket_0599"].stream_id;
    let sid_q84 = &wiki_report.shard_streams["bucket_0084"].stream_id;
    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        assert!(c_store.contiguous_readable_seq(sid_q36322).unwrap_or(0) > 0);
        assert_eq!(c_store.contiguous_readable_seq(sid_q170583).unwrap_or(0), 0);
        assert_eq!(c_store.contiguous_readable_seq(sid_q84).unwrap_or(0), 0);
    }

    // 5. Direct Q-ID Bucket Sync + Cross-Dataset Join (`Q170583`)
    let pp_lookup = node_b.eval_kcats("workspace".to_string(), "\"Q170583\" wiki-lookup".to_string());
    assert!(pp_lookup.ok, "Q170583 wiki-lookup failed: {:?}", pp_lookup.error_message);
    let pp_edn = eval_text_on_tos(&node_b, "emit");
    let _ = node_b.eval_kcats("workspace".to_string(), "🗑️".to_string());
    assert!(
        pp_edn.contains("wikidata:Q170583")
            && pp_edn.contains("Book")
            && pp_edn.contains("pg:ebook:1342"),
        "expected Q170583 Book with same_entity_as pg:ebook:1342, got: {pp_edn}"
    );
    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        assert!(c_store.contiguous_readable_seq(sid_q170583).unwrap_or(0) > 0);
        assert_eq!(
            c_store.contiguous_readable_seq(sid_q84).unwrap_or(0),
            0,
            "London shard bucket_0084 must still remain unsynced"
        );
    }

    // 6. Partial Range-Verified Blob Fetch (`blob-slice`: 1 of 3 chunks)
    let expected_slice_item: Item = expected_epub[300_000..304_096].to_vec().fit();
    let slice_code = format!(
        "local-peer [[b? Book [[id \"pg:ebook:1342\"]]] [b? has_blob f?] [f? Blob]] [f?] graph-query first [f] 🔍 300000 4096 blob-slice {} =",
        expected_slice_item.emit()
    );
    let slice_ok = node_b.eval_kcats("workspace".to_string(), slice_code);
    assert!(slice_ok.ok, "blob-slice check failed: {:?}", slice_ok.error_message);
    assert_eq!(node_b.stack_strip()[0].summary, "true");
    let _ = node_b.eval_kcats("workspace".to_string(), "🗑️".to_string());

    {
        let c_shared = kcats_db::open_shared_store(&client_db).unwrap();
        let c_store = c_shared.lock().unwrap();
        let st = c_store
            .blob_status(&expected_merkle_root)
            .unwrap()
            .expect("blob status must exist after slice");
        assert_eq!(st.present_chunks, 1, "only middle chunk 1 should be fetched");
        assert_eq!(st.chunk_count, 3);
        assert!(!st.complete);
    }

    // 7. Full Sync & Zero-Copy Read-Only File Export (`book-open`)
    let exported_path_str = eval_text_on_tos(&node_b, "\"pg:ebook:1342\" book-open");
    let _ = node_b.eval_kcats("workspace".to_string(), "🗑️".to_string());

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
        let hex_root = hex::encode(expected_merkle_root);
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

    rt.block_on(async {
        let _ = kcats_p2p::peer_stop(peer_a).into_future().await;
    });
    drop(node_b);
    let _ = std::fs::remove_dir_all(&dir);
}
