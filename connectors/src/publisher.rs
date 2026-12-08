use graph_store::{
    decode_digest_32, encode_b64, hkdf_derive_32, signing_keypair_from_seed, BlobPutOpts, BlobRef,
    GraphStore,
};
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::Emit;
use kcats::types::container::associative::{Association, KeyItem};
use kcats::types::container::pipe::{db as kcats_db, p2p as kcats_p2p};
use kcats::types::Item;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::future::IntoFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// Wrapper around a 32-byte deterministic publisher seed.
#[derive(Clone, Debug)]
pub struct PublisherSeed(pub [u8; 32]);

/// Loads a deterministic 32-byte seed from `--seed` (64-char hex, existing file path, or passphrase)
/// or persists/reuses `<db_path>.publisher_seed`.
pub fn load_or_create_seed(seed_opt: Option<&str>, db_path: &Path) -> Result<PublisherSeed, String> {
    if let Some(raw) = seed_opt {
        let trimmed = raw.trim();
        if trimmed.len() == 64 {
            if let Ok(bytes) = hex::decode(trimmed) {
                if let Ok(arr) = bytes.try_into() {
                    return Ok(PublisherSeed(arr));
                }
            }
        }
        let p = Path::new(trimmed);
        if p.is_file() {
            let content = fs::read(p).map_err(|e| format!("failed reading seed file: {e}"))?;
            if content.len() == 32 {
                let mut arr = [0u8; 32];
                arr.copy_from_slice(&content);
                return Ok(PublisherSeed(arr));
            }
            if let Ok(s) = std::str::from_utf8(&content) {
                let s_trim = s.trim();
                if s_trim.len() == 64 {
                    if let Ok(bytes) = hex::decode(s_trim) {
                        if let Ok(arr) = bytes.try_into() {
                            return Ok(PublisherSeed(arr));
                        }
                    }
                }
            }
        }
        let digest: [u8; 32] = Sha256::digest(trimmed.as_bytes()).into();
        return Ok(PublisherSeed(digest));
    }

    let sidecar = PathBuf::from(format!("{}.publisher_seed", db_path.display()));
    if sidecar.is_file() {
        let s = fs::read_to_string(&sidecar)
            .map_err(|e| format!("failed reading {}: {e}", sidecar.display()))?;
        let trimmed = s.trim();
        let bytes = hex::decode(trimmed)
            .map_err(|e| format!("invalid hex seed in {}: {e}", sidecar.display()))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| format!("seed in {} must decode to 32 bytes", sidecar.display()))?;
        return Ok(PublisherSeed(arr));
    }

    if let Some(parent) = sidecar.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed creating seed parent {}: {e}", parent.display()))?;
    }
    let sk = graph_store::generate_signing_key();
    let arr = sk.to_bytes();
    fs::write(&sidecar, format!("{}\n", hex::encode(arr)))
        .map_err(|e| format!("failed writing {}: {e}", sidecar.display()))?;
    Ok(PublisherSeed(arr))
}

/// Folds common Latin diacritics and splits text into ASCII lowercase alphanumeric tokens
/// of length >= 2 for uniform 256-way Wikidata prefix sharding.
pub fn normalize_wikidata_tokens(text: &str) -> Vec<String> {
    let mut clean = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'Á' | 'À' | 'Â' | 'Ä' | 'Ã' | 'Å' => {
                clean.push('a');
            }
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => clean.push('e'),
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => clean.push('i'),
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'Ó' | 'Ò' | 'Ô' | 'Ö' | 'Õ' | 'Ø' => {
                clean.push('o');
            }
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => clean.push('u'),
            'ñ' | 'Ñ' => clean.push('n'),
            'ç' | 'Ç' => clean.push('c'),
            'ý' | 'ÿ' | 'Ý' => clean.push('y'),
            'ß' => clean.push_str("ss"),
            c if c.is_ascii_alphanumeric() => clean.push(c.to_ascii_lowercase()),
            _ => clean.push(' '),
        }
    }
    clean
        .split_whitespace()
        .filter(|tok| tok.len() >= 2)
        .map(ToString::to_string)
        .collect()
}

/// Computes the uniform 256-way FNV-1a shard key `prefix_XXX` for a 2-char lowercase ASCII prefix.
pub fn wikidata_prefix_shard_key(p2: &[u8; 2]) -> String {
    let mut h: u32 = 2166136261;
    h = (h ^ (p2[0] as u32)).wrapping_mul(16777619);
    h = (h ^ (p2[1] as u32)).wrapping_mul(16777619);
    format!("prefix_{:03}", h % 256)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ShardStreamInfo {
    pub shard_kind: String,
    pub stream_id: String,
    pub pubkey: [u8; 32],
    pub item_count: usize,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PublishReport {
    pub dataset: String,
    pub catalog_stream_id: String,
    pub catalog_pubkey: [u8; 32],
    pub shard_streams: BTreeMap<String, ShardStreamInfo>,
    pub blobs: Vec<BlobRef>,
    pub nodes_upserted: usize,
    pub nodes_skipped_unchanged: usize,
    pub nodes_tombstoned: usize,
    pub edges_upserted: usize,
    pub edges_skipped_unchanged: usize,
    pub streams_sealed: usize,
}

struct DerivedStream {
    stream_id: String,
    sk_bytes: [u8; 32],
    pk_bytes: [u8; 32],
    shard_kind: String,
    item_count: usize,
    seen_node_ids: HashSet<String>,
}

pub struct DatasetPublisher {
    shared_store: Arc<Mutex<GraphStore>>,
    master_seed: [u8; 32],
    dataset_name: String,
    streams: BTreeMap<String, DerivedStream>,
    report: PublishReport,
}

fn sha256_hex(input: &[u8]) -> String {
    hex::encode(Sha256::digest(input))
}

fn key_item_from_str(k: &str) -> KeyItem {
    KeyItem::try_derive(k).unwrap_or_else(|_| KeyItem::String(k.to_string()))
}

fn compute_content_hash(kind_tag: &str, a: &str, b: &str, extra_pairs: &[(String, Item)]) -> String {
    let mut sorted: Vec<(&str, String)> = extra_pairs
        .iter()
        .map(|(k, v)| (k.as_str(), v.emit()))
        .collect();
    sorted.sort_by(|x, y| x.0.cmp(y.0).then_with(|| x.1.cmp(&y.1)));

    let mut hasher = Sha256::new();
    hasher.update(kind_tag.as_bytes());
    hasher.update(b"|");
    hasher.update(a.as_bytes());
    hasher.update(b"|");
    hasher.update(b.as_bytes());
    for (k, v) in sorted {
        hasher.update(b"|");
        hasher.update(k.as_bytes());
        hasher.update(b"=");
        hasher.update(v.as_bytes());
    }
    hex::encode(hasher.finalize())
}

impl DatasetPublisher {
    pub fn open(
        db_path: &Path,
        master_seed: [u8; 32],
        dataset_name: &str,
        catalog_title: &str,
    ) -> Result<Self, String> {
        let shared_store = kcats_db::open_shared_store(db_path)
            .map_err(|e| format!("failed opening GraphStore at {}: {e:?}", db_path.display()))?;
        let mut pub_inst = Self {
            shared_store,
            master_seed,
            dataset_name: dataset_name.to_string(),
            streams: BTreeMap::new(),
            report: PublishReport {
                dataset: dataset_name.to_string(),
                ..PublishReport::default()
            },
        };
        let (cat_sid, cat_pk) = pub_inst.ensure_logical_stream("catalog", "catalog", catalog_title)?;
        pub_inst.report.catalog_stream_id = cat_sid;
        pub_inst.report.catalog_pubkey = cat_pk;
        Ok(pub_inst)
    }

    pub fn shared_store(&self) -> Arc<Mutex<GraphStore>> {
        Arc::clone(&self.shared_store)
    }

    pub fn ensure_logical_stream(
        &mut self,
        logical_key: &str,
        shard_kind: &str,
        title: &str,
    ) -> Result<(String, [u8; 32]), String> {
        if let Some(existing) = self.streams.get(logical_key) {
            return Ok((existing.stream_id.clone(), existing.pk_bytes));
        }

        let info_label = format!("{}/{}", self.dataset_name, logical_key);
        let stream_seed = hkdf_derive_32(
            &self.master_seed,
            b"subverse/republish/stream/v1",
            info_label.as_bytes(),
        );
        let (sk_bytes, pk_bytes) = signing_keypair_from_seed(&stream_seed);
        let stream_id = encode_b64(&pk_bytes);

        {
            let mut store = self
                .shared_store
                .lock()
                .map_err(|_| "GraphStore lock poisoned".to_string())?;
            store
                .ensure_stream_with_auth(&stream_id, &pk_bytes, "data", false, "ed25519", None)
                .map_err(|e| format!("ensure_stream_with_auth failed: {e:?}"))?;
            store
                .put_keyring(&stream_id, Some(&sk_bytes), None, None)
                .map_err(|e| format!("put_keyring failed: {e:?}"))?;
            let info = store
                .stream_info(&stream_id)
                .map_err(|e| format!("stream_info failed: {e:?}"))?;
            if info.next_seq == 0 {
                let meta_item: Item = Association::derive_iter([
                    (fit!("type"), fit!("StreamMeta")),
                    (fit!("title"), title.to_string().fit()),
                    (fit!("dataset"), self.dataset_name.clone().fit()),
                    (fit!("shard_key"), logical_key.to_string().fit()),
                    (fit!("shard_kind"), shard_kind.to_string().fit()),
                ])
                .fit();
                kcats_db::append_kcats_item_to_stream(
                    &mut store,
                    &stream_id,
                    &meta_item,
                    kcats_db::now_unix(),
                )
                .map_err(|e| format!("append StreamMeta failed: {e:?}"))?;
            }
        }

        self.streams.insert(
            logical_key.to_string(),
            DerivedStream {
                stream_id: stream_id.clone(),
                sk_bytes,
                pk_bytes,
                shard_kind: shard_kind.to_string(),
                item_count: 0,
                seen_node_ids: HashSet::new(),
            },
        );

        Ok((stream_id, pk_bytes))
    }

    pub fn upsert_node_if_changed(
        &mut self,
        logical_key: &str,
        shard_kind: &str,
        stream_title: &str,
        node_id: &str,
        node_type: &str,
        name: &str,
        extra_pairs: Vec<(String, Item)>,
    ) -> Result<bool, String> {
        let (stream_id, _) = self.ensure_logical_stream(logical_key, shard_kind, stream_title)?;
        if let Some(ds) = self.streams.get_mut(logical_key) {
            ds.seen_node_ids.insert(node_id.to_string());
        }

        let content_hash = compute_content_hash("node", node_type, name, &extra_pairs);
        let mut store = self
            .shared_store
            .lock()
            .map_err(|_| "GraphStore lock poisoned".to_string())?;
        let prev_hash: Option<String> = store
            .connection()
            .query_row(
                "SELECT json_extract(properties, '$._content_hash')
                 FROM current_nodes
                 WHERE _stream_id = ?1 AND id = ?2
                 LIMIT 1",
                [stream_id.as_str(), node_id],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten();

        if prev_hash.as_deref() == Some(content_hash.as_str()) {
            self.report.nodes_skipped_unchanged += 1;
            return Ok(false);
        }

        let mut pairs: Vec<(KeyItem, Item)> = Vec::with_capacity(extra_pairs.len() + 4);
        pairs.push((fit!("id"), node_id.to_string().fit()));
        pairs.push((fit!("type"), node_type.to_string().fit()));
        pairs.push((fit!("name"), name.to_string().fit()));
        pairs.push((fit!("_content_hash"), content_hash.fit()));
        for (k, v) in extra_pairs {
            if matches!(k.as_str(), "id" | "type" | "name" | "_content_hash") {
                continue;
            }
            pairs.push((key_item_from_str(&k), v));
        }

        let node_item: Item = Association::derive_iter(pairs).fit();
        kcats_db::append_kcats_item_to_stream(
            &mut store,
            &stream_id,
            &node_item,
            kcats_db::now_unix(),
        )
        .map_err(|e| format!("append_kcats_item_to_stream node failed: {e:?}"))?;

        if let Some(ds) = self.streams.get_mut(logical_key) {
            ds.item_count += 1;
        }
        self.report.nodes_upserted += 1;
        Ok(true)
    }

    pub fn upsert_edge_if_changed(
        &mut self,
        logical_key: &str,
        shard_kind: &str,
        stream_title: &str,
        src: &str,
        rel: &str,
        dst: &str,
        extra_pairs: Vec<(String, Item)>,
    ) -> Result<bool, String> {
        let (stream_id, _) = self.ensure_logical_stream(logical_key, shard_kind, stream_title)?;
        let edge_id = format!("e_{}", &sha256_hex(format!("{src}|{rel}|{dst}").as_bytes())[..20]);
        let content_hash = compute_content_hash("edge", rel, &format!("{src}->{dst}"), &extra_pairs);

        let mut store = self
            .shared_store
            .lock()
            .map_err(|_| "GraphStore lock poisoned".to_string())?;
        let prev_hash: Option<String> = store
            .connection()
            .query_row(
                "SELECT json_extract(properties, '$._content_hash')
                 FROM current_edges
                 WHERE _stream_id = ?1 AND edge_id = ?2
                 LIMIT 1",
                [stream_id.as_str(), edge_id.as_str()],
                |r| r.get::<_, Option<String>>(0),
            )
            .ok()
            .flatten();

        if prev_hash.as_deref() == Some(content_hash.as_str()) {
            self.report.edges_skipped_unchanged += 1;
            return Ok(false);
        }

        let mut pairs: Vec<(KeyItem, Item)> = Vec::with_capacity(extra_pairs.len() + 5);
        pairs.push((fit!("edge_id"), edge_id.fit()));
        pairs.push((fit!("source"), src.to_string().fit()));
        pairs.push((fit!("relation"), rel.to_string().fit()));
        pairs.push((fit!("target"), dst.to_string().fit()));
        pairs.push((fit!("_content_hash"), content_hash.fit()));
        for (k, v) in extra_pairs {
            if matches!(
                k.as_str(),
                "edge_id" | "source" | "source_id" | "relation" | "target" | "target_id" | "_content_hash"
            ) {
                continue;
            }
            pairs.push((key_item_from_str(&k), v));
        }

        let edge_item: Item = Association::derive_iter(pairs).fit();
        kcats_db::append_kcats_item_to_stream(
            &mut store,
            &stream_id,
            &edge_item,
            kcats_db::now_unix(),
        )
        .map_err(|e| format!("append_kcats_item_to_stream edge failed: {e:?}"))?;

        self.report.edges_upserted += 1;
        Ok(true)
    }

    pub fn put_blob_bytes(
        &mut self,
        bytes: &[u8],
        chunk_size: u64,
        encrypted: bool,
        mime_type: &str,
        filename: &str,
    ) -> Result<BlobRef, String> {
        let store = self
            .shared_store
            .lock()
            .map_err(|_| "GraphStore lock poisoned".to_string())?;
        let opts = BlobPutOpts {
            chunk_size,
            encrypted,
            key: None,
            mime_type: mime_type.to_string(),
            filename: filename.to_string(),
        };
        let blob_ref = store
            .put_blob_bytes(bytes, opts)
            .map_err(|e| format!("put_blob_bytes failed: {e:?}"))?;
        if !self
            .report
            .blobs
            .iter()
            .any(|b| b.merkle_root == blob_ref.merkle_root)
        {
            self.report.blobs.push(blob_ref.clone());
        }
        Ok(blob_ref)
    }

    pub fn finalize_and_seal(
        mut self,
        _catalog_title: &str,
        full_snapshot: bool,
    ) -> Result<PublishReport, String> {
        if full_snapshot {
            let keys: Vec<String> = self
                .streams
                .keys()
                .filter(|k| k.as_str() != "catalog")
                .cloned()
                .collect();
            let now = kcats_db::now_unix();
            for lk in keys {
                let Some(ds) = self.streams.get(&lk) else {
                    continue;
                };
                let sid = ds.stream_id.clone();
                let seen = ds.seen_node_ids.clone();
                let mut store = self
                    .shared_store
                    .lock()
                    .map_err(|_| "GraphStore lock poisoned".to_string())?;
                let mut stale_ids: Vec<String> = Vec::new();
                if let Ok(mut stmt) = store.connection().prepare(
                    "SELECT id FROM current_nodes WHERE _stream_id = ?1 AND type <> 'StreamMeta'",
                ) {
                    if let Ok(rows) = stmt.query_map([sid.as_str()], |r| r.get::<_, String>(0)) {
                        for nid in rows.flatten() {
                            if !seen.contains(&nid) {
                                stale_ids.push(nid);
                            }
                        }
                    }
                }
                for nid in stale_ids {
                    store
                        .append_node_tombstone(&sid, &nid, now)
                        .map_err(|e| format!("append_node_tombstone failed: {e:?}"))?;
                    self.report.nodes_tombstoned += 1;
                }
            }
        }

        // Write DatasetShard descriptors into catalog stream for every non-catalog shard stream
        let non_catalog: Vec<(String, String, [u8; 32], String, usize)> = self
            .streams
            .iter()
            .filter(|(k, _)| k.as_str() != "catalog")
            .map(|(k, ds)| {
                (
                    k.clone(),
                    ds.shard_kind.clone(),
                    ds.pk_bytes,
                    ds.stream_id.clone(),
                    ds.seen_node_ids.len(),
                )
            })
            .collect();

        for (shard_key, shard_kind, pk_bytes, target_sid, unique_count) in non_catalog {
            let shard_id = format!("{}:shard:{}", self.dataset_name, shard_key);
            let target_pk_b64 = encode_b64(&pk_bytes);
            self.upsert_node_if_changed(
                "catalog",
                "catalog",
                &self.dataset_name.clone(),
                &shard_id,
                "DatasetShard",
                &shard_key,
                vec![
                    ("dataset".to_string(), self.dataset_name.clone().fit()),
                    ("shard_kind".to_string(), shard_kind.clone().fit()),
                    ("shard_key".to_string(), shard_key.clone().fit()),
                    ("target_stream_id".to_string(), target_sid.clone().fit()),
                    ("target_pubkey".to_string(), target_pk_b64.fit()),
                    ("item_count".to_string(), Item::Int(unique_count as i64)),
                ],
            )?;

            self.report.shard_streams.insert(
                shard_key,
                ShardStreamInfo {
                    shard_kind,
                    stream_id: target_sid,
                    pubkey: pk_bytes,
                    item_count: unique_count,
                },
            );
        }

        // Seal ONLY streams with unsealed events (`next_seq > tree_size` or `sealed_seq`)
        let now = kcats_db::now_unix();
        for (_lk, ds) in &self.streams {
            let mut store = self
                .shared_store
                .lock()
                .map_err(|_| "GraphStore lock poisoned".to_string())?;
            let info = store
                .stream_info(&ds.stream_id)
                .map_err(|e| format!("stream_info before seal failed: {e:?}"))?;
            if info.next_seq > info.sealed_seq {
                let sk = graph_store::ed25519_dalek::SigningKey::from_bytes(&ds.sk_bytes);
                if store
                    .seal_chunk(&ds.stream_id, &sk, None, now)
                    .map_err(|e| format!("seal_chunk failed for {}: {e:?}", ds.stream_id))?
                    .is_some()
                {
                    self.report.streams_sealed += 1;
                }
            }
        }

        Ok(self.report)
    }
}

/// Builds a `[type Stream]` capability association for a published dataset's Root Catalog stream.
pub fn catalog_capability_item(report: &PublishReport) -> Item {
    let id_bytes = decode_digest_32(&report.catalog_stream_id)
        .unwrap_or(report.catalog_pubkey)
        .to_vec();
    Association::derive_iter([
        (fit!("type"), fit!("Stream")),
        (fit!("id"), id_bytes.fit()),
        (fit!("pubkey"), report.catalog_pubkey.to_vec().fit()),
        (fit!("encrypted"), false.fit()),
    ])
    .fit()
}

/// Announces the Root Catalog stream, all shard streams, and all ingested Blobs over libp2p / Kademlia DHT.
pub async fn share_published_dataset(
    peer_assoc: &Item,
    report: &PublishReport,
) -> Result<(), String> {
    kcats_p2p::stream_share(peer_assoc.clone(), report.catalog_stream_id.clone().fit())
        .into_future()
        .await
        .map_err(|e| format!("stream_share failed for catalog: {e:?}"))?;

    for (key, shard) in &report.shard_streams {
        kcats_p2p::stream_share(peer_assoc.clone(), shard.stream_id.clone().fit())
            .into_future()
            .await
            .map_err(|e| format!("stream_share failed for shard {key}: {e:?}"))?;
    }

    for blob_ref in &report.blobs {
        let blob_item = kcats_db::blob_ref_to_item(blob_ref);
        kcats_p2p::blob_share(peer_assoc.clone(), blob_item)
            .into_future()
            .await
            .map_err(|e| {
                format!(
                    "blob_share failed for {}: {e:?}",
                    encode_b64(&blob_ref.merkle_root)
                )
            })?;
    }

    Ok(())
}
