use crate::markdown_doc;
use crate::ui_model::*;
use crate::word_help;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::Emit;
use kcats::types::container::associative::{self as assoc, KeyItem};
use kcats::types::container::dictionary::{Entry as DictEntry, Executable};
use kcats::types::container::environment::Environment;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::{Item, Word};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Formats a UTC `epoch_ms` timestamp in the system's local time zone as `"HH:MM"` when on
/// today's local date, or `"YYYY-MM-DD HH:MM"` otherwise.
pub fn format_epoch_ms(ms: i64) -> String {
    crate::timezone::format_epoch_ms(ms)
}

fn read_stream_items_at_db(db_path: &Path, stream_id: &str) -> Vec<Item> {
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        {
        let guard = kcats_db::lock_shared_store(&shared);
            return kcats_db::read_stream_items_from_store(&guard, stream_id);
        }
    }
    kcats_db::read_local_stream_items(stream_id).unwrap_or_default()
}

pub fn hash_type_hue(type_name: &str) -> u16 {
    let mut h: u32 = 2166136261;
    for b in type_name.bytes() {
        h ^= b as u32;
        h = h.wrapping_mul(16777619);
    }
    let palette: [u16; 10] = [215, 155, 275, 28, 340, 185, 48, 125, 250, 10];
    palette[(h as usize) % palette.len()]
}

pub fn key_to_string(k: &KeyItem) -> String {
    match k {
        KeyItem::Word(w) => w.data.to_string(),
        KeyItem::String(s) => s.clone(),
        KeyItem::Int(i) => i.to_string(),
        KeyItem::Char(c) => c.to_string(),
        other => Item::derive(other.clone()).emit(),
    }
}

/// Returns `true` for local/ephemeral non-stream pipes that cannot be serialized into a conversation.
pub fn is_non_stream_pipe(item: &Item) -> bool {
    matches!(
        item,
        Item::Standard
            | Item::Handoff(_)
            | Item::Socket(_)
            | Item::ServerSocket(_)
            | Item::StaticFile(_)
            | Item::Time
            | Item::Timer(_)
            | Item::Watch(_)
            | Item::GraphWatch(_)
            | Item::Task(_)
            | Item::Error(_)
    )
}

/// Returns `true` if `item` is or recursively contains a local/ephemeral non-stream pipe.
pub fn contains_non_stream_pipe(item: &Item) -> bool {
    if is_non_stream_pipe(item) {
        return true;
    }
    match item {
        Item::List(l) => l.iter().any(contains_non_stream_pipe),
        Item::Program(p) => kcats::types::container::List::derive((**p).clone())
            .iter()
            .any(contains_non_stream_pipe),
        Item::Assoc(a) => a.iter().any(|(_, v)| contains_non_stream_pipe(v)),
        _ => false,
    }
}

/// Extracts ordered `(key, value)` pairs from either an `Item::Assoc` or an association-shaped
/// pair-list `[[k1 v1] [k2 v2] ...]`.
pub fn extract_assoc_entries(item: &Item) -> Option<BTreeMap<String, Item>> {
    match item {
        Item::Assoc(a) => {
            let mut out = BTreeMap::new();
            for (k, v) in a.iter() {
                out.insert(key_to_string(k), v.clone());
            }
            Some(out)
        }
        Item::List(l) if !l.is_empty() => {
            let mut out = BTreeMap::new();
            for elem in l.iter() {
                let pair = match elem {
                    Item::List(p) if p.len() == 2 => p,
                    Item::Program(p) => {
                        let pl = kcats::types::container::List::derive((**p).clone());
                        if pl.len() != 2 {
                            return None;
                        }
                        let k = item_as_key(&pl[0])?;
                        if out.contains_key(&k) {
                            return None;
                        }
                        out.insert(k, pl[1].clone());
                        continue;
                    }
                    _ => return None,
                };
                let k = item_as_key(&pair[0])?;
                if out.contains_key(&k) {
                    return None;
                }
                out.insert(k, pair[1].clone());
            }
            Some(out)
        }
        _ => None,
    }
}

fn item_as_key(i: &Item) -> Option<String> {
    match i {
        Item::Word(w) if !w.quoted => Some(w.data.to_string()),
        Item::String(s) => Some((**s).clone()),
        _ => None,
    }
}

pub fn item_as_str(i: &Item) -> Option<String> {
    match i {
        Item::String(s) => Some((**s).clone()),
        Item::Word(w) => Some(w.data.to_string()),
        _ => None,
    }
}

pub fn item_as_i64(i: &Item) -> Option<i64> {
    match i {
        Item::Int(n) => Some(*n),
        _ => None,
    }
}

pub fn item_as_f64(i: &Item) -> Option<f64> {
    match i {
        Item::Float(f) => Some(*f),
        Item::Int(n) => Some(*n as f64),
        _ => None,
    }
}

pub fn item_as_bool(i: &Item) -> bool {
    match i {
        Item::Nothing => false,
        Item::String(s) => !s.is_empty(),
        Item::List(l) => !l.is_empty(),
        _ => true,
    }
}

/// Decodes an arbitrary binary payload from `Item::Bytes` or a JSON-deserialized `Item::List` of byte ints (`0..=255`).
pub fn resolve_bytes_field(item: &Item) -> Option<Vec<u8>> {
    match item {
        Item::Bytes(b) if !b.is_empty() => Some(b.to_vec()),
        Item::List(l) if !l.is_empty() => {
            let mut out = Vec::with_capacity(l.len());
            for elem in l.iter() {
                if let Item::Int(n) = elem {
                    if (0..=255).contains(n) {
                        out.push(*n as u8);
                        continue;
                    }
                }
                return None;
            }
            Some(out)
        }
        _ => None,
    }
}

/// Decodes a 32-byte digest/key from `Item::Bytes(32)`, a 32-int `Item::List`, base64url/hex string, or `[public ...]` assoc.
pub fn resolve_bytes_32_field(item: &Item) -> Option<[u8; 32]> {
    match item {
        Item::Bytes(b) if b.len() == 32 => {
            let mut arr = [0u8; 32];
            arr.copy_from_slice(b.as_slice());
            Some(arr)
        }
        Item::List(l) if l.len() == 32 => resolve_bytes_field(item)?.try_into().ok(),
        Item::String(s) => {
            let trimmed = s.trim();
            kcats_db::decode_stream_id_32(trimmed).or_else(|| {
                hex::decode(trimmed)
                    .ok()
                    .and_then(|v| v.try_into().ok())
            })
        }
        other => {
            let entries = extract_assoc_entries(other)?;
            let pub_item = entries.get("public")?;
            resolve_bytes_32_field(pub_item)
        }
    }
}

/// Resolves a canonical 43-char Base64 `stream_id` from a 32-byte `Item::Bytes`, 32-int `Item::List`, or string.
pub fn resolve_stream_id_field(id_item: &Item) -> Option<String> {
    match id_item {
        Item::Bytes(_) | Item::List(_) => {
            resolve_bytes_32_field(id_item).map(|b| kcats_db::encode_stream_id_32(&b))
        }
        Item::String(s) if !s.is_empty() => Some((**s).clone()),
        Item::Word(w) => Some(w.data.to_string()),
        _ => None,
    }
}

/// Reconstructs the original `kcats::Item` stored in a `GraphStore` node/edge `properties` JSON column.
pub fn item_from_properties_json(props_json: &str) -> Option<Item> {
    let val: serde_json::Value = serde_json::from_str(props_json).ok()?;
    if let Some(edn_str) = val.get("_kcats").and_then(|v| v.as_str()) {
        if let Ok(mut parsed) = kcats::serialize::parse(edn_str.to_string()) {
            if let Some(first) = parsed.pop_front() {
                return Some(first);
            }
        }
    }
    kcats_db::json_to_item(&val).ok()
}

/// Looks up the latest non-Message (preferred) or any `kcats::Item` with `id == target_id` in `GraphStore`.
pub fn lookup_item_in_store(db_path: &Path, target_id: &str) -> Option<Item> {
    if target_id.trim().is_empty() {
        return None;
    }
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let guard = kcats_db::lock_shared_store(&shared);
    let sql = "SELECT properties FROM current_nodes \
               WHERE id = ?1 \
               ORDER BY CASE \
                            WHEN LOWER(type) = 'documentsummary' THEN 0 \
                            WHEN LOWER(type) IN ('message', 'chatmessage') THEN 2 \
                            ELSE 1 \
                        END, \
                        row_id DESC \
               LIMIT 1";
    let props_json: String = guard
        .connection()
        .query_row(sql, [target_id], |row| row.get(0))
        .or_else(|_| {
            guard.connection().query_row(
                "SELECT properties FROM current_nodes \
                 WHERE LOWER(type) IN ('message', 'chatmessage') \
                   AND json_extract(properties, '$.content.id') = ?1 \
                 ORDER BY row_id DESC LIMIT 1",
                [target_id],
                |row| row.get(0),
            )
        })
        .ok()?;
    item_from_properties_json(&props_json)
}

/// Resolves the canonical stable ID for an association (`Document`/`Image`/`Audio`/`Message`/etc.).
/// For a `Message` envelope wrapping an entity that already carries its own domain `id`, returns the
/// wrapped entity's `id` so responses across Blogs, DMs, and Groups attach to the same item.
pub fn canonical_target_id_for_entries(entries: &BTreeMap<String, Item>) -> Option<String> {
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if matches!(t.as_str(), "message" | "chatmessage") {
        if let Some(content) = entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .or_else(|| entries.get("text"))
        {
            if let Some(inner_entries) = extract_assoc_entries(content) {
                if let Some(inner_id) = inner_entries
                    .get("id")
                    .or_else(|| inner_entries.get("doc_id"))
                    .or_else(|| inner_entries.get("audio_id"))
                    .and_then(item_as_str)
                    .filter(|s| !s.is_empty())
                {
                    return Some(inner_id);
                }
            }
        }
    }
    entries
        .get("id")
        .or_else(|| entries.get("doc_id"))
        .or_else(|| entries.get("audio_id"))
        .and_then(item_as_str)
        .filter(|s| !s.is_empty())
}

pub fn canonical_target_id_for_item(item: &Item) -> Option<String> {
    let entries = extract_assoc_entries(item)?;
    canonical_target_id_for_entries(&entries)
}

fn format_duration_compact(ms: u64) -> String {
    let total_secs = ms / 1000;
    format!("{:02}:{:02}", total_secs / 60, total_secs % 60)
}

fn extract_blob_data_from_properties(props_json: &str) -> Option<Vec<u8>> {
    let item = item_from_properties_json(props_json)?;
    let entries = extract_assoc_entries(&item)?;
    entries.get("data").and_then(resolve_bytes_field)
}

fn extract_merkle_and_key(
    entries: &BTreeMap<String, Item>,
    depth: u8,
) -> Option<([u8; 32], Option<[u8; 32]>)> {
    if depth > 2 {
        return None;
    }
    if let Some(root) = entries
        .get("merkle_root")
        .or_else(|| entries.get("merkle-root"))
        .and_then(resolve_bytes_32_field)
    {
        let key_opt = entries
            .get("key")
            .or_else(|| entries.get("blob_key"))
            .and_then(resolve_bytes_32_field);
        return Some((root, key_opt));
    }
    if let Some(nested_blob) = entries.get("blob").and_then(extract_assoc_entries) {
        return extract_merkle_and_key(&nested_blob, depth + 1);
    }
    None
}

/// Returns `true` when `entries` or the local `stream_keyring` has a key for `sid`, or the
/// substream is explicitly unencrypted.
pub(crate) fn has_decryption_key_for_substream(
    db_path: &Path,
    sid: &str,
    entries: &BTreeMap<String, Item>,
) -> bool {
    if entries
        .get("blob_key")
        .or_else(|| entries.get("doc_key"))
        .or_else(|| entries.get("contact_key"))
        .or_else(|| entries.get("key"))
        .and_then(resolve_bytes_32_field)
        .is_some()
    {
        return true;
    }
    if entries.get("encrypted").is_some_and(|v| !item_as_bool(v)) {
        return true;
    }
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        {
        let guard = kcats_db::lock_shared_store(&shared);
            if guard.stream_info(sid).is_ok_and(|i| !i.encrypted) {
                return true;
            }
            if guard
                .get_keyring(sid)
                .ok()
                .flatten()
                .and_then(|kr| kr.stream_key)
                .is_some()
            {
                return true;
            }
        }
    }
    false
}

/// Reads the binary `data` payload from the hybrid CAS `BlobStore` (`merkle_root` or
/// `has_blob` edge), falling back to legacy granular `Blob` streams and `nodes` JSON blobs.
pub fn resolve_blob_bytes(db_path: &Path, entries: &BTreeMap<String, Item>) -> Option<Vec<u8>> {
    if let Some(bytes) = entries.get("data").and_then(resolve_bytes_field) {
        return Some(bytes);
    }
    if let Some((merkle_root, key_opt)) = extract_merkle_and_key(entries, 0) {
        if let Ok(shared) = kcats_db::open_shared_store(db_path) {
            {
        let guard = kcats_db::lock_shared_store(&shared);
                if let Ok(bytes) = guard.read_blob_all(&merkle_root, key_opt.as_ref()) {
                    return Some(bytes);
                }
            }
        }
    }
    if let Some(node_id) = entries.get("id").and_then(item_as_str) {
        let trimmed = node_id.trim();
        if !trimmed.is_empty() {
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                {
        let guard = kcats_db::lock_shared_store(&shared);
                    if let Ok(props_json) = guard.connection().query_row(
                        "SELECT b.properties
                         FROM current_edges e
                         JOIN current_nodes b ON b.id = e.target_id
                         WHERE e.source_id = ?1 AND e.relation = 'has_blob' AND b.type = 'Blob'
                         ORDER BY b.row_id DESC LIMIT 1",
                        [trimmed],
                        |row| row.get::<_, String>(0),
                    ) {
                        if let Some(blob_item) = item_from_properties_json(&props_json) {
                            if let Some(be) = extract_assoc_entries(&blob_item) {
                                if let Some((merkle_root, key_opt)) = extract_merkle_and_key(&be, 0)
                                {
                                    if let Ok(bytes) =
                                        guard.read_blob_all(&merkle_root, key_opt.as_ref())
                                    {
                                        return Some(bytes);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    if let Some(blob_sid) = entries
        .get("blob_stream_id")
        .or_else(|| entries.get("stream_id"))
        .and_then(resolve_stream_id_field)
        .filter(|s| !s.is_empty())
    {
        let items = read_stream_items_at_db(db_path, &blob_sid);
        for it in items {
            if let Some(bytes) = resolve_bytes_field(&it) {
                return Some(bytes);
            } else if let Some(be) = extract_assoc_entries(&it) {
                if let Some(bytes) = be.get("data").and_then(resolve_bytes_field) {
                    return Some(bytes);
                }
            }
        }
    }

    let mut blob_candidates: Vec<String> = Vec::new();
    if let Some(sha) = entries.get("sha256").and_then(item_as_str) {
        let trimmed = sha.trim();
        let short_sha: String = trimmed.chars().take(12).collect();
        if short_sha.len() == 12 {
            blob_candidates.push(format!("blob_{short_sha}"));
        }
    }
    if let Some(id_str) = entries.get("id").and_then(item_as_str) {
        let trimmed = id_str.trim();
        if let Some(suffix) = trimmed
            .strip_prefix("image_")
            .or_else(|| trimmed.strip_prefix("audio_"))
        {
            if !suffix.is_empty() {
                let candidate = format!("blob_{suffix}");
                if !blob_candidates.contains(&candidate) {
                    blob_candidates.push(candidate);
                }
            }
        }
    }
    if !blob_candidates.is_empty() {
        if let Ok(shared) = kcats_db::open_shared_store(db_path) {
            {
        let guard = kcats_db::lock_shared_store(&shared);
                for blob_id in blob_candidates {
                    if let Ok(props_json) = guard.connection().query_row(
                        "SELECT properties FROM nodes WHERE type = 'Blob' AND id = ?1 ORDER BY row_id DESC LIMIT 1",
                        [blob_id.as_str()],
                        |row| row.get::<_, String>(0),
                    ) {
                        if let Some(bytes) = extract_blob_data_from_properties(&props_json) {
                            return Some(bytes);
                        }
                    }
                }
            }
        }
    }
    None
}

fn extract_meta_title(meta: &Item) -> Option<String> {
    if let Some(s) = item_as_str(meta) {
        if !s.is_empty() {
            return Some(s);
        }
    }
    let entries = extract_assoc_entries(meta)?;
    entries
        .get("title")
        .or_else(|| entries.get("name"))
        .and_then(item_as_str)
        .filter(|s| !s.is_empty())
}

fn is_metadata_header(item: &Item) -> bool {
    let Some(entries) = extract_assoc_entries(item) else {
        return false;
    };
    let Some(t) = entries.get("type").and_then(item_as_str) else {
        return entries.contains_key("title") && !entries.contains_key("stream_id");
    };
    t.eq_ignore_ascii_case("streammeta") || t.eq_ignore_ascii_case("metadata")
}

pub const MAX_STREAM_PREVIEW_ITEMS: usize = 5;

fn is_raw_relation_edge(item: &Item) -> bool {
    let Some(entries) = extract_assoc_entries(item) else {
        return false;
    };
    entries.contains_key("relation")
        && (entries.contains_key("source") || entries.contains_key("source_id"))
        && (entries.contains_key("target") || entries.contains_key("target_id"))
}

fn item_to_substream_entry(db_path: &Path, it: &Item) -> (u64, SubstreamEntry) {
    if let Some(se) = extract_assoc_entries(it) {
        let sid = se
            .get("blob_stream_id")
            .or_else(|| se.get("doc_stream_id"))
            .or_else(|| se.get("stream_id"))
            .or_else(|| se.get("id"))
            .and_then(resolve_stream_id_field)
            .unwrap_or_default();
        let item_title = se
            .get("caption")
            .or_else(|| se.get("title"))
            .or_else(|| se.get("name").filter(|v| item_as_str(v).as_deref() != Some("")))
            .or_else(|| se.get("filename"))
            .and_then(item_as_str)
            .unwrap_or_else(|| it.emit());
        let author = se
            .get("author")
            .and_then(item_as_str)
            .unwrap_or_else(|| "You".to_string());
        let sz = se
            .get("byte_size")
            .or_else(|| se.get("size_bytes"))
            .and_then(item_as_i64)
            .map(|n| n.max(0) as u64)
            .unwrap_or_else(|| it.emit().len() as u64);
        let reshare = se.get("reshare?").map(item_as_bool).unwrap_or(true);
        let inc_key = se.get("include_key?").map(item_as_bool).unwrap_or(reshare);
        let item_type = se
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();
        let preview_bytes = if matches!(item_type.as_str(), "" | "image" | "photo" | "picture") {
            resolve_blob_bytes(db_path, &se)
        } else {
            None
        };
        let entry = SubstreamEntry {
            stream_id: sid,
            title: item_title,
            author,
            size_bytes: sz,
            reshare_allowed: reshare,
            include_key: inc_key,
            preview_bytes,
        };
        (sz, entry)
    } else {
        let emitted = it.emit();
        let sz = emitted.len() as u64;
        let entry = SubstreamEntry {
            stream_id: String::new(),
            title: emitted,
            author: "You".to_string(),
            size_bytes: sz,
            reshare_allowed: true,
            include_key: true,
            preview_bytes: None,
        };
        (sz, entry)
    }
}

/// Fetches a stream's metadata (item #1) and a bounded preview of content items from `db_path` (or explicit items).
pub fn inspect_stream_contents(
    db_path: &Path,
    stream_id: &str,
    cached_meta: Option<Item>,
    explicit_items: Option<Vec<Item>>,
) -> (String, u64, Vec<SubstreamEntry>, u32) {
    let short_fallback = format!("Stream {}", truncate_str(stream_id, 10));
    let title_from_cached = || {
        cached_meta
            .as_ref()
            .filter(|m| is_metadata_header(m))
            .and_then(extract_meta_title)
            .or_else(|| cached_meta.as_ref().and_then(extract_meta_title))
            .unwrap_or_else(|| short_fallback.clone())
    };

    if let Some(items) = explicit_items {
        let (title, start_idx) = if let Some(first) = items.first() {
            if is_metadata_header(first) {
                let t = extract_meta_title(first).unwrap_or_else(|| short_fallback.clone());
                (t, 1usize)
            } else {
                (title_from_cached(), 0usize)
            }
        } else {
            (title_from_cached(), 0usize)
        };

        let filtered: Vec<&Item> = items
            .iter()
            .skip(start_idx)
            .filter(|it| !is_metadata_header(it) && !is_raw_relation_edge(it))
            .collect();

        let mut total_bytes = 0u64;
        for it in &filtered {
            let sz = extract_assoc_entries(it)
                .and_then(|se| {
                    se.get("byte_size")
                        .or_else(|| se.get("size_bytes"))
                        .and_then(item_as_i64)
                        .map(|n| n.max(0) as u64)
                })
                .unwrap_or_else(|| it.emit().len() as u64);
            total_bytes += sz;
        }

        let preview_start = filtered.len().saturating_sub(MAX_STREAM_PREVIEW_ITEMS);
        let subs: Vec<SubstreamEntry> = filtered[preview_start..]
            .iter()
            .map(|it| item_to_substream_entry(db_path, it))
            .map(|(_, entry)| entry)
            .collect();
        let truncated_count = filtered.len().saturating_sub(subs.len()) as u32;
        return (title, total_bytes, subs, truncated_count);
    }

    let (title, total_items, total_bytes, raw_props) = {
        let Ok(shared) = kcats_db::open_shared_store(db_path) else {
            return (title_from_cached(), 0, Vec::new(), 0);
        };
        let guard = kcats_db::lock_shared_store(&shared);
        let Ok(ident_id) = guard.connection().query_row(
            "SELECT id FROM identities WHERE identifier = ?1 LIMIT 1",
            [stream_id],
            |r| r.get::<_, i64>(0),
        ) else {
            return (title_from_cached(), 0, Vec::new(), 0);
        };
        let frontier = guard.contiguous_readable_seq(stream_id).unwrap_or(0);
        if frontier == 0 {
            return (title_from_cached(), 0, Vec::new(), 0);
        }

        let first_node_item = guard
            .connection()
            .query_row(
                "SELECT properties FROM nodes WHERE identity_id = ?1 AND seq = 0 AND op = 'upsert' LIMIT 1",
                [ident_id],
                |r| r.get::<_, String>(0),
            )
            .ok()
            .as_deref()
            .and_then(item_from_properties_json);

        let (title, start_seq) = match first_node_item {
            Some(ref first) if is_metadata_header(first) => (
                extract_meta_title(first).unwrap_or_else(|| short_fallback.clone()),
                1u64,
            ),
            _ => (title_from_cached(), 0u64),
        };

        if start_seq >= frontier {
            return (title, 0, Vec::new(), 0);
        }

        let (total_items, total_bytes): (usize, u64) = guard
            .connection()
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(COALESCE(
                    CAST(json_extract(properties, '$.byte_size') AS INTEGER),
                    CAST(json_extract(properties, '$.size_bytes') AS INTEGER),
                    LENGTH(COALESCE(json_extract(properties, '$._kcats'), properties))
                )), 0)
                 FROM nodes
                 WHERE identity_id = ?1 AND seq >= ?2 AND seq < ?3 AND op = 'upsert'",
                (ident_id, start_seq as i64, frontier as i64),
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?.max(0) as usize,
                        r.get::<_, i64>(1)?.max(0) as u64,
                    ))
                },
            )
            .unwrap_or((0, 0));

        if total_items == 0 {
            return (title, total_bytes, Vec::new(), 0);
        }

        let direct_cursor: Option<u64> = guard
            .connection()
            .query_row(
                "SELECT MAX(next_seq) FROM stream_cursors WHERE stream_id = ?1 AND consumer_id <> 'subverse_notify_v1'",
                [stream_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .ok()
            .flatten()
            .and_then(|n| if n > 0 { Some(n as u64) } else { None });

        let watch_commit_cursor: Option<u64> = guard
            .connection()
            .query_row(
                "SELECT next_seq FROM stream_cursors WHERE consumer_id = ?1 AND stream_id = '__graph_watch__'",
                [stream_id],
                |r| r.get::<_, i64>(0),
            )
            .ok()
            .and_then(|n| if n > 0 { Some(n as u64) } else { None });

        let watch_seq_cursor: Option<u64> = watch_commit_cursor.map(|c| {
            guard
                .connection()
                .query_row(
                    "SELECT MIN(seq) FROM nodes
                     WHERE identity_id = ?1 AND seq >= ?2 AND seq < ?3 AND op = 'upsert' AND commit_seq > ?4",
                    (ident_id, start_seq as i64, frontier as i64, c as i64),
                    |r| r.get::<_, Option<i64>>(0),
                )
                .ok()
                .flatten()
                .map(|s| s.max(0) as u64)
                .unwrap_or(frontier)
        });

        let cursor_seq_opt = match (direct_cursor, watch_seq_cursor) {
            (Some(a), Some(b)) => Some(a.max(b)),
            (a, b) => a.or(b),
        };

        let mut raw_props: Vec<String> = Vec::new();
        if let Some(cseq) = cursor_seq_opt {
            let eff_start = cseq.max(start_seq);
            if eff_start < frontier {
                if let Ok(mut stmt) = guard.connection().prepare(
                    "SELECT properties FROM nodes
                     WHERE identity_id = ?1 AND seq >= ?2 AND seq < ?3 AND op = 'upsert'
                     ORDER BY seq ASC LIMIT ?4",
                ) {
                    if let Ok(rows) = stmt.query_map(
                        (
                            ident_id,
                            eff_start as i64,
                            frontier as i64,
                            MAX_STREAM_PREVIEW_ITEMS as i64,
                        ),
                        |r| r.get::<_, String>(0),
                    ) {
                        for props in rows.flatten() {
                            raw_props.push(props);
                        }
                    }
                }
            }
        }
        if raw_props.is_empty() {
            if let Ok(mut stmt) = guard.connection().prepare(
                "SELECT properties FROM (
                     SELECT seq, properties FROM nodes
                     WHERE identity_id = ?1 AND seq >= ?2 AND seq < ?3 AND op = 'upsert'
                     ORDER BY seq DESC LIMIT ?4
                 ) AS sub ORDER BY seq ASC",
            ) {
                if let Ok(rows) = stmt.query_map(
                    (
                        ident_id,
                        start_seq as i64,
                        frontier as i64,
                        MAX_STREAM_PREVIEW_ITEMS as i64,
                    ),
                    |r| r.get::<_, String>(0),
                ) {
                    for props in rows.flatten() {
                        raw_props.push(props);
                    }
                }
            }
        }

        (title, total_items, total_bytes, raw_props)
    };

    // Mutex guard from `open_shared_store` is dropped here so `resolve_blob_bytes` cannot deadlock.
    let mut subs = Vec::with_capacity(raw_props.len());
    for props_json in raw_props {
        if let Some(it) = item_from_properties_json(&props_json) {
            let (_, entry) = item_to_substream_entry(db_path, &it);
            subs.push(entry);
        }
    }
    let truncated_count = total_items.saturating_sub(subs.len()) as u32;
    (title, total_bytes, subs, truncated_count)
}

/// Returns `true` when `item` is a serialized read-only `Stream` capability association
/// (`[[type Stream] [id ...] ...]`). Even though it is an `Assoc`/`List` receptacle in kcats,
/// it renders as a `"Stream"` pill and must not accept drag-and-drop `put_into` (otherwise
/// dropping a 2-element list would silently mutate capability metadata instead of appending).
fn is_stream_capability_assoc(item: &Item) -> bool {
    extract_assoc_entries(item)
        .and_then(|e| e.get("type").and_then(item_as_str))
        .is_some_and(|t| t.eq_ignore_ascii_case("stream"))
}

/// Returns `true` when `item` is a `kcats` `receptacle` eligible as a drag-and-drop `📮` target.
/// Delegates to `kcats`'s own `receptacle` type check instead of duplicating element-type rules;
/// unsupported element types fail cleanly inside `📮` with the stack restored.
pub fn is_put_target(item: &Item) -> bool {
    if matches!(item, Item::Error(_))
        || matches!(item, Item::Handoff(h) if h.sender.is_none())
        || is_stream_capability_assoc(item)
    {
        return false;
    }
    kcats::types::container::environment::check_type(item, &kcats::types::S_RECEPTACLE)
}

/// Classifies the semantic type badge & short summary for the thin horizontal Stack Strip.
pub fn summarize_stack_item(
    db_path: &Path,
    index: u32,
    item: &Item,
    handoff_labels: &HashMap<usize, String>,
) -> StackPill {
    let can_send_to_weave = !contains_non_stream_pipe(item);
    let is_container = is_put_target(item);

    let (type_name, summary, is_append_only) = match item {
        Item::Nothing => ("List".to_string(), "0 items".to_string(), false),
        Item::Program(p) => {
            let s = Item::Program(p.clone()).emit();
            let short = truncate_str(&s, 26);
            ("Program".to_string(), short, false)
        }
        Item::StreamIn(s) => {
            let label = s
                .metadata()
                .and_then(|m| extract_meta_title(&m))
                .unwrap_or_else(|| truncate_str(&s.stream_id, 14));
            ("Stream".to_string(), truncate_str(&label, 22), true)
        }
        Item::GraphWatch(g) => (
            "Query".to_string(),
            truncate_str(&g.cypher.replace('\n', " "), 24),
            true,
        ),
        Item::Handoff(h) => {
            let target = handoff_labels
                .get(&h.id)
                .cloned()
                .unwrap_or_else(|| "channel".to_string());
            ("Pipe".to_string(), truncate_str(&target, 20), true)
        }
        Item::Watch(w) => (
            "Pipe".to_string(),
            format!("platform/{}", w.topic),
            true,
        ),
        Item::Task(t) => {
            let icon = match t.status_str() {
                "running" => "⚙️",
                "finished" => "✅",
                "errored" => "⚠️",
                "halted" => "⏹️",
                _ => "•",
            };
            (
                "Task".to_string(),
                format!("{icon} #{} {}", t.id, truncate_str(&t.label, 14)),
                true,
            )
        }
        Item::Time => ("Pipe".to_string(), "timestamps".to_string(), true),
        Item::Timer(_) => ("Pipe".to_string(), "timer".to_string(), true),
        Item::Int(n) => ("Number".to_string(), n.to_string(), false),
        Item::Float(f) => ("Number".to_string(), format!("{f}"), false),
        Item::String(s) => (
            "Text".to_string(),
            format!("\"{}\"", truncate_str(s, 18)),
            false,
        ),
        Item::Char(c) => ("Char".to_string(), format!("\\{c}"), false),
        Item::Bytes(b) => ("Bytes".to_string(), format!("{} B", b.len()), false),
        Item::Dictionary(d) => (
            "Dict".to_string(),
            format!("{} words", d.lingo.len()),
            false,
        ),
        Item::Words(w) => ("Words".to_string(), format!("{} entries", w.len()), false),
        Item::DictEntry(e) => {
            let preview = e
                .doc
                .as_deref()
                .and_then(|d| d.lines().map(str::trim).find(|l| !l.is_empty()))
                .map(|l| truncate_str(l, 22))
                .unwrap_or_else(|| "word entry".to_string());
            ("DictEntry".to_string(), preview, false)
        }
        Item::Env(e) => (
            "Env".to_string(),
            format!("stack {}", e.stack.len()),
            false,
        ),
        Item::Error(e) => {
            let msg = e
                .reason()
                .and_then(item_as_str)
                .map(|r| truncate_str(&r, 22))
                .unwrap_or_else(|| "error".to_string());
            ("Error".to_string(), msg, false)
        }
        Item::Set(s) => (
            "Set".to_string(),
            format!("{} item{}", s.len(), if s.len() == 1 { "" } else { "s" }),
            false,
        ),
        Item::Word(w) if w.data.as_str() == "✅" => {
            ("Bool".to_string(), "true".to_string(), false)
        }
        Item::Word(w) => (
            "Word".to_string(),
            truncate_str(w.data.as_str(), 22),
            false,
        ),
        other => {
            if let Some(entries) = extract_assoc_entries(other) {
                let raw_t = entries
                    .get("type")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Assoc".to_string());
                if raw_t.eq_ignore_ascii_case("stream") {
                    let sid = entries
                        .get("id")
                        .and_then(resolve_stream_id_field)
                        .unwrap_or_default();
                    let (resolved_title, _, _, _) =
                        inspect_stream_contents(db_path, &sid, None, None);
                    (
                        "Stream".to_string(),
                        truncate_str(&resolved_title, 22),
                        true,
                    )
                } else if raw_t.eq_ignore_ascii_case("message")
                    || raw_t.eq_ignore_ascii_case("chatmessage")
                {
                    let author = entries
                        .get("author_name")
                        .or_else(|| entries.get("author"))
                        .or_else(|| entries.get("sender"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_default();
                    let preview = entries
                        .get("content")
                        .or_else(|| entries.get("payload"))
                        .or_else(|| entries.get("text"))
                        .map(|v| item_as_str(v).unwrap_or_else(|| v.emit()))
                        .unwrap_or_default();
                    let label = if author.is_empty() {
                        preview
                    } else {
                        format!("{author}: {preview}")
                    };
                    (
                        "Message".to_string(),
                        truncate_str(&label, 22),
                        false,
                    )
                } else if raw_t.eq_ignore_ascii_case("document")
                    || raw_t.eq_ignore_ascii_case("documentsummary")
                    || raw_t.eq_ignore_ascii_case("article")
                    || raw_t.eq_ignore_ascii_case("blogpost")
                {
                    let title = entries
                        .get("title")
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Document".to_string());
                    ("Document".to_string(), truncate_str(&title, 22), false)
                } else if raw_t.eq_ignore_ascii_case("audio")
                    || raw_t.eq_ignore_ascii_case("voice")
                    || raw_t.eq_ignore_ascii_case("voicenote")
                {
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Voice Note".to_string());
                    let dur_ms = entries
                        .get("duration_ms")
                        .and_then(item_as_i64)
                        .map(|v| v.max(0) as u64)
                        .or_else(|| {
                            entries
                                .get("duration_secs")
                                .and_then(item_as_i64)
                                .map(|v| (v.max(0) as u64) * 1000)
                        })
                        .unwrap_or(0);
                    let label = if dur_ms > 0 {
                        format!("{} ({})", truncate_str(&title, 13), format_duration_compact(dur_ms))
                    } else {
                        truncate_str(&title, 22)
                    };
                    ("Audio".to_string(), label, false)
                } else if raw_t.eq_ignore_ascii_case("file")
                    || raw_t.eq_ignore_ascii_case("attachment")
                    || raw_t.eq_ignore_ascii_case("storedfile")
                    || raw_t.eq_ignore_ascii_case("rawfile")
                {
                    let raw_name = entries
                        .get("filename")
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .or_else(|| entries.get("title"))
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "attachment.bin".to_string());
                    let fname = crate::sanitize_attachment_filename(&raw_name);
                    ("File".to_string(), truncate_str(&fname, 22), false)
                } else {
                    let title = entries
                        .get("title")
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .or_else(|| {
                            entries
                                .get("text")
                                .or_else(|| entries.get("body"))
                                .or_else(|| entries.get("prompt"))
                                .or_else(|| entries.get("caption"))
                                .or_else(|| entries.get("note"))
                                .filter(|v| item_as_str(v).is_some_and(|s| !s.trim().is_empty()))
                        })
                        .and_then(item_as_str)
                        .map(|s| s.split_whitespace().collect::<Vec<_>>().join(" "))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("{} fields", entries.len()));
                    (
                        capitalize_first(&raw_t),
                        truncate_str(&title, 22),
                        false,
                    )
                }
            } else if let Item::List(l) = other {
                (
                    "List".to_string(),
                    format!("{} item{}", l.len(), if l.len() == 1 { "" } else { "s" }),
                    false,
                )
            } else {
                (
                    "Item".to_string(),
                    truncate_str(&other.emit(), 20),
                    false,
                )
            }
        }
    };

    StackPill {
        index,
        type_hue: hash_type_hue(&type_name),
        type_name,
        summary,
        is_container,
        is_append_only,
        can_send_to_weave,
    }
}

pub struct ArenaBuilder<'a> {
    pub db_path: &'a Path,
    pub nodes: Vec<UiNode>,
    pub handle_registry: &'a mut HashMap<String, Item>,
    pub slot_drills: Option<&'a mut HashMap<String, (usize, String)>>,
    pub next_handle_seq: &'a mut u64,
    pub stack_items: &'a [Item],
    pub handoff_labels: &'a HashMap<usize, String>,
    pub local_identities: &'a [String],
    pub author_names: &'a HashMap<String, String>,
    pub(crate) identity_resolver: Option<&'a crate::identity_resolution::IdentityResolver>,
    pub known_contact_addrs: &'a HashSet<String>,
    pub intro_statuses: &'a HashMap<String, String>,
    pub relation_counts: &'a HashMap<String, (u32, u32)>,
    pub scope_rollups: Option<&'a HashMap<String, ScopeRollup>>,
    pub shallow_drilldown: bool,
    pub is_tos_slot: bool,
    pub inspected_slot_index: Option<usize>,
    pub subverse_ns: Option<&'a [u8]>,
    pub known_items: Option<&'a HashMap<String, Item>>,
    pub handle_prefix: Option<String>,
    pub summary_only_docs: bool,
}

fn format_key_literal(key: &KeyItem) -> Option<String> {
    match key {
        KeyItem::Word(w) => {
            if w.namespace.is_some() {
                return None;
            }
            let s = w.data.as_str();
            if s.is_empty()
                || s.chars()
                    .any(|c| c.is_whitespace() || matches!(c, '[' | ']' | '"' | ';'))
            {
                None
            } else {
                Some(s.to_string())
            }
        }
        KeyItem::String(s) => {
            let escaped = s.replace('\\', "\\\\").replace('"', "\\\"");
            Some(format!("\"{escaped}\""))
        }
        KeyItem::Int(n) => Some(n.to_string()),
        _ => None,
    }
}

fn format_assoc_key_literal(key_str: &str) -> Option<String> {
    if key_str.is_empty() {
        return None;
    }
    if !key_str
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '[' | ']' | '"' | ';'))
    {
        if let Ok(w) = Word::try_derive(key_str) {
            if w.namespace.is_none() {
                return Some(key_str.to_string());
            }
        }
    }
    let escaped = key_str.replace('\\', "\\\\").replace('"', "\\\"");
    Some(format!("\"{escaped}\""))
}

fn format_bytes_preview(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return "empty (0 B)".to_string();
    }
    let hex_str: String = bytes
        .iter()
        .take(24)
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    if bytes.len() > 24 {
        format!("{hex_str} …")
    } else {
        hex_str
    }
}

impl<'a> ArenaBuilder<'a> {
    pub fn build_tree(&mut self, item: &Item, register_handles: bool) -> UiTree {
        let root = self.build_node_at_depth(item, register_handles, 0, None);
        for n in &mut self.nodes {
            if n.id != root {
                n.scope_rollup = None;
            }
        }
        UiTree {
            root,
            nodes: std::mem::take(&mut self.nodes),
        }
    }

    fn extract_responds_to_ref(
        &mut self,
        entries: &BTreeMap<String, Item>,
    ) -> Option<UiItemRef> {
        let raw_ref = entries
            .get("responds_to")
            .or_else(|| entries.get("reply_to"))
            .cloned()
            .or_else(|| {
                let t = entries.get("type").and_then(item_as_str)?;
                if t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage") {
                    entries
                        .get("content")
                        .or_else(|| entries.get("payload"))
                        .and_then(extract_assoc_entries)
                        .and_then(|ce| ce.get("responds_to").or_else(|| ce.get("reply_to")).cloned())
                } else {
                    None
                }
            })?;

        let re = extract_assoc_entries(&raw_ref)?;
        let target_id = re
            .get("target_id")
            .or_else(|| re.get("id"))
            .and_then(item_as_str)
            .filter(|s| !s.is_empty())?;
        let stream_id = re
            .get("stream_id")
            .and_then(resolve_stream_id_field)
            .filter(|s| !s.is_empty());
        let raw_author_id = re
            .get("author_id")
            .or_else(|| re.get("author"))
            .and_then(item_as_str)
            .filter(|s| !s.is_empty());
        let wire_ref_name = re.get("author_name").and_then(item_as_str);
        let (author_id, author_name) = match (raw_author_id.as_deref(), self.identity_resolver) {
            (Some(aid), Some(resolver)) => {
                let res = resolver.resolve_fast(aid, self.author_names, wire_ref_name.as_deref());
                (Some(res.canonical_id), res.canonical_name)
            }
            _ => {
                let name = raw_author_id
                    .as_deref()
                    .and_then(|aid| {
                        self.author_names
                            .get(aid)
                            .filter(|s| !s.trim().is_empty())
                            .cloned()
                    })
                    .or(wire_ref_name)
                    .or_else(|| {
                        raw_author_id
                            .as_deref()
                            .filter(|aid| !aid.trim().is_empty())
                            .map(|_| crate::UNKNOWN_PUBLIC_NAME.to_string())
                    })
                    .unwrap_or_default();
                (raw_author_id, name)
            }
        };
        let target_type = re
            .get("target_type")
            .and_then(item_as_str)
            .unwrap_or_else(|| "Item".to_string());
        let title = re
            .get("title")
            .or_else(|| re.get("excerpt"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| truncate_str(&target_id, 24));
        let ref_handle_key = format!("h_ref_{target_id}");
        let target_opt = self
            .known_items
            .and_then(|m| m.get(&target_id))
            .cloned()
            .or_else(|| self.handle_registry.get(&ref_handle_key).cloned())
            .or_else(|| lookup_item_in_store(self.db_path, &target_id));
        let item_handle = target_opt.map(|target_item| {
            self.handle_registry.insert(ref_handle_key.clone(), target_item);
            ref_handle_key
        });
        Some(UiItemRef {
            target_id,
            stream_id,
            author_id,
            author_name,
            target_type,
            title,
            item_handle,
        })
    }

    fn alloc(&mut self, kind: UiKind, raw_item: Option<&Item>) -> u32 {
        self.alloc_at_depth(kind, raw_item, 0)
    }

    fn alloc_at_depth(&mut self, kind: UiKind, raw_item: Option<&Item>, depth: usize) -> u32 {
        let id = self.nodes.len() as u32;
        // Never clone local/ephemeral pipes (especially `Item::Task`) into `handle_registry`,
        // so dropping a Task pill off the stack drops its sole `Arc` and halts it immediately!
        let safe_raw = raw_item.filter(|it| !contains_non_stream_pipe(it));
        let (handle, on_stack, sealed_in_tos, item_id, responds_to, response_count, cited_by_count) =
            if let Some(it) = safe_raw {
                let h = if let Some(ref pfx) = self.handle_prefix {
                    format!("h_{pfx}{id}")
                } else {
                    let h = format!("h_{}", *self.next_handle_seq);
                    *self.next_handle_seq += 1;
                    h
                };
                self.handle_registry.insert(h.clone(), it.clone());
                let on_st = self.is_item_on_stack(it);
                let sealed = self.is_sealed_in_tos_stream(it);
                let (item_id, responds_to) = if let Some(entries) = extract_assoc_entries(it) {
                    let cid = canonical_target_id_for_entries(&entries);
                    let rto = self.extract_responds_to_ref(&entries);
                    (cid, rto)
                } else {
                    (None, None)
                };
                let (rc, cc) = item_id
                    .as_deref()
                    .and_then(|cid| self.relation_counts.get(cid).copied())
                    .unwrap_or((0, 0));
                (Some(h), on_st, sealed, item_id, responds_to, rc, cc)
            } else {
                (None, false, false, None, None, 0, 0)
            };

        let scope_rollup = if depth == 0 {
            item_id
                .as_deref()
                .and_then(|cid| self.scope_rollups.and_then(|m| m.get(cid).cloned()))
        } else {
            None
        };

        self.nodes.push(UiNode {
            id,
            kind,
            item_handle: handle,
            item_id,
            responds_to,
            response_count,
            cited_by_count,
            on_stack,
            sealed_in_tos_stream: sealed_in_tos,
            scope_rollup,
        });
        id
    }

    fn items_match_domain_identity(a: &Item, b: &Item) -> bool {
        if a == b {
            return true;
        }
        let (Some(ea), Some(eb)) = (extract_assoc_entries(a), extract_assoc_entries(b)) else {
            return false;
        };
        if let (Some(sa), Some(sb)) = (
            ea.get("stream_id").and_then(resolve_stream_id_field),
            eb.get("stream_id").and_then(resolve_stream_id_field),
        ) {
            if !sa.is_empty() && sa == sb {
                return true;
            }
        }
        if let (Some(ia), Some(ib)) = (ea.get("id").and_then(item_as_str), eb.get("id").and_then(item_as_str)) {
            if !ia.is_empty() && ia == ib {
                return true;
            }
        }
        false
    }

    fn is_item_on_stack(&self, target: &Item) -> bool {
        for st_item in self.stack_items {
            if Self::items_match_domain_identity(st_item, target) {
                return true;
            }
            if let Item::List(l) = st_item {
                if extract_assoc_entries(st_item).is_none()
                    && l.iter().any(|x| Self::items_match_domain_identity(x, target))
                {
                    return true;
                }
            }
        }
        false
    }

    fn is_sealed_in_tos_stream(&self, target: &Item) -> bool {
        let Some(tos) = self.stack_items.first() else {
            return false;
        };
        let sealed_items = match tos {
            Item::StreamIn(s) => s.read_items(),
            _ => return false,
        };
        sealed_items
            .iter()
            .any(|existing| Self::items_match_domain_identity(existing, target))
    }

    pub fn build_node(&mut self, item: &Item, register_handle: bool) -> u32 {
        self.build_node_at_depth(item, register_handle, 0, None)
    }

    fn collapse_nested_summary(&self, item: &Item) -> Option<(String, String)> {
        match item {
            Item::Nothing => Some(("List".to_string(), "0 items (🔳)".to_string())),
            Item::List(l) => {
                if let Some(entries) = extract_assoc_entries(item) {
                    let t = entries
                        .get("type")
                        .and_then(item_as_str)
                        .map(|s| capitalize_first(&s))
                        .unwrap_or_else(|| "Assoc".to_string());
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty());
                    let summary = match title {
                        Some(name) => format!("{} ({} fields)", truncate_str(&name, 22), entries.len()),
                        None => format!("{} fields", entries.len()),
                    };
                    Some((t, summary))
                } else {
                    Some((
                        "List".to_string(),
                        format!("{} item{}", l.len(), if l.len() == 1 { "" } else { "s" }),
                    ))
                }
            }
            Item::Set(s) => Some((
                "Set".to_string(),
                format!("{} item{}", s.len(), if s.len() == 1 { "" } else { "s" }),
            )),
            Item::Assoc(a) => {
                let entries = extract_assoc_entries(item).unwrap_or_default();
                let t = entries
                    .get("type")
                    .and_then(item_as_str)
                    .map(|s| capitalize_first(&s))
                    .unwrap_or_else(|| "Assoc".to_string());
                let title = entries
                    .get("title")
                    .or_else(|| entries.get("name"))
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty());
                let summary = match title {
                    Some(name) => format!("{} ({} fields)", truncate_str(&name, 22), a.len()),
                    None => format!("{} fields", a.len()),
                };
                Some((t, summary))
            }
            Item::Dictionary(d) => Some(("Dict".to_string(), format!("{} words", d.lingo.len()))),
            Item::Words(w) => Some(("Words".to_string(), format!("{} entries", w.len()))),
            Item::DictEntry(e) => {
                let spec_s = word_help::format_spec_summary(e);
                let hint = e
                    .doc
                    .as_deref()
                    .and_then(|d| d.lines().map(str::trim).find(|l| !l.is_empty()))
                    .map(|l| truncate_str(l, 28))
                    .unwrap_or_else(|| {
                        if spec_s.is_empty() {
                            "entry".to_string()
                        } else {
                            spec_s
                        }
                    });
                Some(("DictEntry".to_string(), hint))
            }
            Item::Env(e) => Some(("Env".to_string(), format!("stack {}", e.stack.len()))),
            Item::Error(e) => {
                let reason = e
                    .reason()
                    .and_then(item_as_str)
                    .map(|r| truncate_str(&r, 26))
                    .unwrap_or_else(|| "error".to_string());
                Some(("Error".to_string(), reason))
            }
            Item::Program(p) => Some((
                "Program".to_string(),
                truncate_str(&Item::Program(p.clone()).emit(), 34),
            )),
            Item::StreamIn(s) => Some((
                "Stream".to_string(),
                s.metadata()
                    .and_then(|m| extract_meta_title(&m))
                    .map(|t| truncate_str(&t, 24))
                    .unwrap_or_else(|| truncate_str(&s.stream_id, 14)),
            )),
            Item::GraphWatch(g) => Some((
                "Query".to_string(),
                truncate_str(&g.cypher.replace('\n', " "), 24),
            )),
            Item::Bytes(b) if b.len() > 32 => {
                Some(("Bytes".to_string(), format!("{} B", b.len())))
            }
            _ => None,
        }
    }

    fn alloc_slot_drill_handle(&mut self, drill_kcats: Option<&str>) -> Option<String> {
        let slot_idx = self.inspected_slot_index?;
        let expr = drill_kcats?;
        let drills = self.slot_drills.as_deref_mut()?;
        if drills.len() > 2048 {
            drills.clear();
        }
        let h = format!("sd_{}", *self.next_handle_seq);
        *self.next_handle_seq += 1;
        drills.insert(h.clone(), (slot_idx, expr.to_string()));
        Some(h)
    }

    fn build_node_at_depth(
        &mut self,
        item: &Item,
        register_handle: bool,
        depth: usize,
        drill_kcats: Option<String>,
    ) -> u32 {
        let raw_opt = if register_handle { Some(item) } else { None };

        if self.shallow_drilldown && depth >= 1 {
            if let Some((type_name, summary)) = self.collapse_nested_summary(item) {
                let kcats_expr = if self.is_tos_slot {
                    drill_kcats.clone()
                } else {
                    None
                };
                let id = self.alloc(
                    UiKind::DrilldownRef {
                        type_hue: hash_type_hue(&type_name),
                        type_name,
                        summary,
                        drill_kcats: kcats_expr,
                    },
                    Some(item),
                );
                if self.nodes[id as usize].item_handle.is_none() {
                    self.nodes[id as usize].item_handle =
                        self.alloc_slot_drill_handle(drill_kcats.as_deref());
                }
                return id;
            }
        }

        match item {
            Item::String(s) => self.alloc(
                UiKind::Text {
                    value: (**s).clone(),
                    monospace: false,
                },
                raw_opt,
            ),
            Item::Char(c) => self.alloc(
                UiKind::Text {
                    value: format!("\\{c}"),
                    monospace: true,
                },
                raw_opt,
            ),
            Item::Word(w) if w.data.as_str() == "✅" => {
                self.alloc(UiKind::Bool { value: true }, raw_opt)
            }
            Item::Word(w) => self.alloc(
                UiKind::Text {
                    value: w.data.to_string(),
                    monospace: true,
                },
                raw_opt,
            ),
            Item::Bytes(b) => self.alloc(
                UiKind::BytesView {
                    byte_len: b.len() as u64,
                    preview: format_bytes_preview(b),
                },
                raw_opt,
            ),
            Item::Int(n) => self.alloc(
                UiKind::Number {
                    value: n.to_string(),
                },
                raw_opt,
            ),
            Item::Float(f) => self.alloc(
                UiKind::Number {
                    value: format!("{f}"),
                },
                raw_opt,
            ),
            Item::Nothing => self.alloc(
                UiKind::CollectionView {
                    default_mode: CollectionMode::List,
                    supports_table: false,
                    table_columns: Vec::new(),
                    items: Vec::new(),
                    is_set: false,
                    truncated_count: 0,
                },
                raw_opt,
            ),
            Item::Dictionary(d) => self.build_dictionary_node(d, raw_opt, depth),
            Item::Words(w) => self.build_words_node(w, raw_opt, depth),
            Item::DictEntry(e) => self.build_dict_entry_node(e, raw_opt, depth),
            Item::Env(e) => self.build_env_node(e, raw_opt, depth),
            Item::Error(e) => self.build_error_node(e, raw_opt, depth),
            Item::Set(s) => self.build_set_node(s, raw_opt, depth),
            Item::Program(p) => {
                let code = Item::Program(p.clone()).emit();
                self.alloc(UiKind::Program { code }, raw_opt)
            }
            Item::StreamIn(s) => {
                if !self.shallow_drilldown || depth == 0 {
                    if let Some(map_node) =
                        self.try_build_location_stream_map_node(raw_opt, &s.stream_id, depth)
                    {
                        return map_node;
                    }
                }
                let has_local = kcats_db::open_shared_store(self.db_path)
                    .ok()
                    .and_then(|shared| {
                        Some(kcats_db::lock_shared_store(&shared)).map(|g| g.stream_info(&s.stream_id).is_ok())
                    })
                    .unwrap_or(false);
                let explicit = if has_local {
                    None
                } else {
                    Some(s.read_items())
                };
                let (title, total_bytes, substreams, truncated_count) = inspect_stream_contents(
                    self.db_path,
                    &s.stream_id,
                    s.metadata(),
                    explicit,
                );
                self.alloc(
                    UiKind::StreamView {
                        stream_id: s.stream_id.clone(),
                        title,
                        total_bytes,
                        substreams,
                        truncated_count,
                    },
                    raw_opt,
                )
            }
            Item::GraphWatch(g) => {
                let id = self.alloc(
                    UiKind::PipeView {
                        label: format!("graph-watch #{}", g.id),
                        direction: "out".to_string(),
                        hint: truncate_str(&g.cypher.replace('\n', " "), 80),
                    },
                    None,
                );
                if depth >= 1 {
                    self.nodes[id as usize].item_handle =
                        self.alloc_slot_drill_handle(drill_kcats.as_deref());
                }
                id
            }
            Item::Watch(w) => {
                let id = self.alloc(
                    UiKind::PipeView {
                        label: format!("platform/{}", w.topic),
                        direction: "out".to_string(),
                        hint: "Take (📤) yields OS snapshot; subsequent takes await changes."
                            .to_string(),
                    },
                    None,
                );
                if depth >= 1 {
                    self.nodes[id as usize].item_handle =
                        self.alloc_slot_drill_handle(drill_kcats.as_deref());
                }
                id
            }
            Item::Task(t) => {
                let st = t.status_str();
                let err_suffix = t
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|e| format!(" · Error: {}", e.emit())))
                    .unwrap_or_default();
                let id = self.alloc(
                    UiKind::PipeView {
                        label: format!("Task #{} ({st}) · {}", t.id, t.label),
                        direction: "out".to_string(),
                        hint: format!(
                            "Take (📤) awaits finished Environment; dropping (🗑️) or `halt` aborts immediately.{err_suffix}"
                        ),
                    },
                    None,
                );
                if depth >= 1 {
                    self.nodes[id as usize].item_handle =
                        self.alloc_slot_drill_handle(drill_kcats.as_deref());
                }
                id
            }
            Item::Handoff(h) => {
                let target = self
                    .handoff_labels
                    .get(&h.id)
                    .cloned()
                    .unwrap_or_else(|| "Channel Pipe".to_string());
                let (direction, hint) = match (h.sender.is_some(), h.receiver.is_some()) {
                    (true, false) => (
                        "in",
                        format!(
                            "Put (📮) a value on ToS into this Pipe beneath it to send to {target}."
                        ),
                    ),
                    (false, true) => (
                        "out",
                        format!("Take (📤) a value from this Pipe to receive from {target}."),
                    ),
                    (true, true) => (
                        "tunnel",
                        format!("Put (📮) a value into or Take (📤) a value from {target}."),
                    ),
                    (false, false) => ("closed", format!("This Pipe to {target} is closed.")),
                };
                let id = self.alloc(
                    UiKind::PipeView {
                        label: target,
                        direction: direction.to_string(),
                        hint,
                    },
                    None,
                );
                if depth >= 1 {
                    self.nodes[id as usize].item_handle =
                        self.alloc_slot_drill_handle(drill_kcats.as_deref());
                }
                id
            }
            other => {
                if let Some(entries) = extract_assoc_entries(other) {
                    return self.build_assoc_node(other, &entries, register_handle, depth);
                }
                if let Item::List(list) = other {
                    return self.build_collection_node(other, list, register_handle, depth);
                }
                self.alloc(
                    UiKind::Text {
                        value: other.emit(),
                        monospace: true,
                    },
                    raw_opt,
                )
            }
        }
    }

    fn alloc_drilldown_kv_row(
        &mut self,
        key_label: String,
        val_item: &Item,
        depth: usize,
        drill_kcats: Option<String>,
        preview_hint: Option<String>,
    ) -> UiKeyValueRow {
        let value_node = self.build_node_at_depth(val_item, true, depth + 1, drill_kcats);
        UiKeyValueRow {
            key: key_label,
            value_node,
            preview_hint,
        }
    }

    fn build_dictionary_node(
        &mut self,
        d: &kcats::types::container::dictionary::Dictionary,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        let lingo_item = Item::Words(d.lingo.clone());
        let words_item = Item::Words(d.words.clone());
        let mod_names: Vec<String> = d
            .modules
            .iter()
            .map(|m| word_help::module_display_name(m.as_slice(), None, self.subverse_ns))
            .collect();
        let mut uniq_mods: Vec<String> = Vec::new();
        for mn in mod_names {
            if !uniq_mods.contains(&mn) {
                uniq_mods.push(mn);
            }
        }
        let mods_list: kcats::types::container::List = d
            .modules
            .iter()
            .map(|m| Item::Bytes(Box::new(m.as_ref().clone())))
            .collect();
        let mods_item = if mods_list.is_empty() {
            Item::Nothing
        } else {
            Item::List(Box::new(mods_list))
        };

        let rows = vec![
            self.alloc_drilldown_kv_row(
                "lingo".to_string(),
                &lingo_item,
                depth,
                Some("[[lingo] 🔍] 🛡️ ▶️".to_string()),
                Some("Active resolved word lookup table".to_string()),
            ),
            self.alloc_drilldown_kv_row(
                "words".to_string(),
                &words_item,
                depth,
                Some("[[words] 🔍] 🛡️ ▶️".to_string()),
                Some("All module-namespaced word definitions".to_string()),
            ),
            self.alloc_drilldown_kv_row(
                "modules".to_string(),
                &mods_item,
                depth,
                Some("[[modules] 🔍] 🛡️ ▶️".to_string()),
                Some(uniq_mods.join(", ")),
            ),
        ];

        self.alloc(
            UiKind::KeyValueCard {
                type_label: "Dictionary".to_string(),
                type_hue: hash_type_hue("Dict"),
                subtitle: Some(format!("{} active words · {} modules", d.lingo.len(), d.modules.len())),
                is_error: false,
                rows,
                truncated_count: 0,
            },
            raw_opt,
        )
    }

    fn build_words_node(
        &mut self,
        w: &kcats::types::container::dictionary::Words,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        let mut entries: Vec<(Word, &DictEntry)> = w.iter().map(|(k, v)| (*k, v)).collect();
        entries.sort_by(|(wa, _), (wb, _)| {
            wa.data
                .as_str()
                .cmp(wb.data.as_str())
                .then_with(|| wa.namespace.cmp(&wb.namespace))
        });

        const MAX_WORDS_ROWS: usize = 500;
        let total = entries.len();
        let truncated_count = total.saturating_sub(MAX_WORDS_ROWS) as u32;

        let mut rows = Vec::with_capacity(total.min(MAX_WORDS_ROWS));
        for (word, entry) in entries.into_iter().take(MAX_WORDS_ROWS) {
            let key_str = word.data.to_string();
            let spec_s = word_help::format_spec_summary(entry);
            let doc_line = entry
                .doc
                .as_deref()
                .and_then(|d| d.lines().map(str::trim).find(|l| !l.is_empty()))
                .map(|l| truncate_str(l, 52));
            let mod_name = word_help::module_display_name(
                entry.namespace.as_slice(),
                Some(key_str.as_str()),
                self.subverse_ns,
            );
            let hint = match (spec_s.is_empty(), doc_line) {
                (false, Some(d)) => Some(format!("[{mod_name}] {spec_s} · {d}")),
                (false, None) => Some(format!("[{mod_name}] {spec_s}")),
                (true, Some(d)) => Some(format!("[{mod_name}] {d}")),
                (true, None) => Some(format!("[{mod_name}]")),
            };

            let drill_kcats = format_key_literal(&KeyItem::Word(word))
                .map(|lit| format!("[[{lit}] 🔍] 🛡️ ▶️"));
            let val_item = Item::DictEntry(Box::new(entry.clone()));
            let value_node =
                self.build_node_at_depth(&val_item, true, depth + 1, drill_kcats);
            rows.push(UiKeyValueRow {
                key: key_str,
                value_node,
                preview_hint: hint,
            });
        }

        self.alloc(
            UiKind::KeyValueCard {
                type_label: "Words".to_string(),
                type_hue: hash_type_hue("Words"),
                subtitle: Some(format!("{total} entries")),
                is_error: false,
                rows,
                truncated_count,
            },
            raw_opt,
        )
    }

    fn build_dict_entry_node(
        &mut self,
        e: &DictEntry,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        let mod_name =
            word_help::module_display_name(e.namespace.as_slice(), None, self.subverse_ns);
        let mut rows = Vec::new();

        let spec_s = word_help::format_spec_summary(e);
        if !spec_s.is_empty() {
            let v = self.alloc(
                UiKind::Text {
                    value: spec_s,
                    monospace: true,
                },
                None,
            );
            rows.push(UiKeyValueRow {
                key: "spec".to_string(),
                value_node: v,
                preview_hint: None,
            });
        }

        if let Some(ref doc) = e.doc {
            let v = self.alloc(
                UiKind::Text {
                    value: doc.trim().to_string(),
                    monospace: false,
                },
                None,
            );
            rows.push(UiKeyValueRow {
                key: "doc".to_string(),
                value_node: v,
                preview_hint: None,
            });
        }

        if !e.names.is_empty() {
            let v = self.alloc(
                UiKind::Text {
                    value: e.names.join(", "),
                    monospace: true,
                },
                None,
            );
            rows.push(UiKeyValueRow {
                key: "names".to_string(),
                value_node: v,
                preview_hint: None,
            });
        }

        let def_node = match &e.definition {
            Executable::Axiom(a) => self.alloc(
                UiKind::Text {
                    value: format!("builtin_{}", a.name),
                    monospace: true,
                },
                None,
            ),
            Executable::Derived(chunk) => {
                let code_list = kcats::compile::decompile(chunk);
                let code_item = Item::List(Box::new(code_list));
                self.build_node_at_depth(
                    &code_item,
                    true,
                    depth + 1,
                    Some("[[definition] 🔍] 🛡️ ▶️".to_string()),
                )
            }
        };
        rows.push(UiKeyValueRow {
            key: "definition".to_string(),
            value_node: def_node,
            preview_hint: None,
        });

        if let Some(ref ex) = e.examples {
            let ex_item = Item::List(Box::new(ex.clone()));
            rows.push(self.alloc_drilldown_kv_row(
                "examples".to_string(),
                &ex_item,
                depth,
                Some("[[examples] 🔍] 🛡️ ▶️".to_string()),
                None,
            ));
        }

        let ns_hash_short = if e.namespace.is_empty() {
            "core".to_string()
        } else {
            truncate_str(&hex::encode(e.namespace.as_slice()), 12)
        };
        let ns_node = self.alloc(
            UiKind::Text {
                value: format!("{mod_name} ({ns_hash_short})"),
                monospace: true,
            },
            None,
        );
        rows.push(UiKeyValueRow {
            key: "module".to_string(),
            value_node: ns_node,
            preview_hint: None,
        });

        self.alloc(
            UiKind::KeyValueCard {
                type_label: "DictEntry".to_string(),
                type_hue: hash_type_hue("DictEntry"),
                subtitle: Some(mod_name),
                is_error: false,
                rows,
                truncated_count: 0,
            },
            raw_opt,
        )
    }

    fn build_env_node(
        &mut self,
        e: &Environment,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        let stack_item = {
            let l = e.stack.to_list();
            if l.is_empty() {
                Item::Nothing
            } else {
                Item::List(Box::new(l))
            }
        };
        let prog_item = Item::Program(Box::new(e.program.clone()));
        let dict_item = Item::Dictionary(Box::new(e.dictionary.clone()));

        let rows = vec![
            self.alloc_drilldown_kv_row(
                "stack".to_string(),
                &stack_item,
                depth,
                Some("[[stack] 🔍] 🛡️ ▶️".to_string()),
                None,
            ),
            self.alloc_drilldown_kv_row(
                "program".to_string(),
                &prog_item,
                depth,
                Some("[[program] 🔍] 🛡️ ▶️".to_string()),
                None,
            ),
            self.alloc_drilldown_kv_row(
                "dictionary".to_string(),
                &dict_item,
                depth,
                Some("[[dictionary] 🔍] 🛡️ ▶️".to_string()),
                None,
            ),
        ];

        self.alloc(
            UiKind::KeyValueCard {
                type_label: "Environment".to_string(),
                type_hue: hash_type_hue("Env"),
                subtitle: Some(format!("stack {} · {} words", e.stack.len(), e.dictionary.lingo.len())),
                is_error: false,
                rows,
                truncated_count: 0,
            },
            raw_opt,
        )
    }

    fn build_error_node(
        &mut self,
        e: &kcats::types::container::error::Error,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        let mut rows = Vec::new();
        let handled_node = self.alloc(UiKind::Bool { value: e.is_handled }, None);
        rows.push(UiKeyValueRow {
            key: "handled?".to_string(),
            value_node: handled_node,
            preview_hint: None,
        });

        for (k, v) in e.data.iter() {
            let key_str = key_to_string(k);
            if key_str == "type" {
                continue;
            }
            let drill = format_key_literal(k).map(|lit| format!("[[{lit}] 🔍] 🛡️ ▶️"));
            rows.push(self.alloc_drilldown_kv_row(key_str, v, depth, drill, None));
        }

        let subtitle = e.reason().and_then(item_as_str);
        self.alloc(
            UiKind::KeyValueCard {
                type_label: "Error".to_string(),
                type_hue: hash_type_hue("Error"),
                subtitle,
                is_error: true,
                rows,
                truncated_count: 0,
            },
            raw_opt,
        )
    }

    fn build_set_node(
        &mut self,
        s: &kcats::types::container::Set,
        raw_opt: Option<&Item>,
        depth: usize,
    ) -> u32 {
        const MAX_SET_ITEMS: usize = 120;
        let total = s.len();
        let truncated_count = total.saturating_sub(MAX_SET_ITEMS) as u32;
        let mut child_ids = Vec::with_capacity(total.min(MAX_SET_ITEMS));
        for elem in s.iter().take(MAX_SET_ITEMS) {
            // Sets are unordered, so drill via handle (`drill_kcats = None`)
            let elem_item: Item = elem.clone().fit();
            let cid = self.build_node_at_depth(&elem_item, true, depth + 1, None);
            child_ids.push(cid);
        }
        self.alloc(
            UiKind::CollectionView {
                default_mode: CollectionMode::List,
                supports_table: false,
                table_columns: Vec::new(),
                items: child_ids,
                is_set: true,
                truncated_count,
            },
            raw_opt,
        )
    }

    fn build_assoc_node(
        &mut self,
        raw_item: &Item,
        entries: &BTreeMap<String, Item>,
        register_handle: bool,
        depth: usize,
    ) -> u32 {
        let raw_opt = if register_handle { Some(raw_item) } else { None };
        let type_tag = entries
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();

        match type_tag.as_str() {
            "program" => {
                let val_opt = entries.get("value");
                let code = entries
                    .get("code")
                    .and_then(item_as_str)
                    .or_else(|| val_opt.map(|v| v.emit()))
                    .unwrap_or_default();
                let handle_target = if register_handle {
                    val_opt.or(Some(raw_item))
                } else {
                    None
                };
                return self.alloc_at_depth(UiKind::Program { code }, handle_target, depth);
            }
            "money" => {
                let currency = entries
                    .get("currency")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "USD".to_string());
                let amt = entries
                    .get("amount")
                    .map(|i| match i {
                        Item::Int(n) => {
                            if currency == "USD" {
                                format!("${n}")
                            } else {
                                format!("{n} {currency}")
                            }
                        }
                        Item::Float(f) => format!("${f:.2}"),
                        _ => i.emit(),
                    })
                    .unwrap_or_else(|| "$0".to_string());
                let sats = entries.get("sats").and_then(item_as_i64).map(|v| v as u64);
                return self.alloc(
                    UiKind::Money {
                        amount_display: amt,
                        currency,
                        sats,
                    },
                    raw_opt,
                );
            }
            "timestamp" => {
                let ms = entries.get("epoch_ms").and_then(item_as_i64).unwrap_or(0);
                let disp = entries
                    .get("display")
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        let formatted = format_epoch_ms(ms);
                        if formatted.is_empty() {
                            format!("{ms}")
                        } else {
                            formatted
                        }
                    });
                return self.alloc(
                    UiKind::Timestamp {
                        epoch_ms: ms,
                        display: disp,
                    },
                    raw_opt,
                );
            }
            "progressbar" | "progress" => {
                let num = |k: &str| {
                    entries.get(k).and_then(|v| match v {
                        Item::Float(f) => Some(*f),
                        Item::Int(i) => Some(*i as f64),
                        _ => None,
                    })
                };
                let frac = num("value")
                    .or_else(|| num("fraction"))
                    .or_else(|| num("progress"))
                    .or_else(|| {
                        let cur = num("current")?;
                        let tot = num("total")?;
                        if tot <= 0.0 { Some(1.0) } else { Some(cur / tot) }
                    })
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                let label = entries
                    .get("label")
                    .or_else(|| entries.get("title"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Progress".to_string());
                let detail = entries
                    .get("detail")
                    .or_else(|| entries.get("subtitle"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| format!("{:.0}%", frac * 100.0));
                let tone = entries
                    .get("tone")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| {
                        if frac >= 0.999 {
                            "ok".to_string()
                        } else {
                            "info".to_string()
                        }
                    });
                return self.alloc(
                    UiKind::ProgressBar {
                        label,
                        value: frac,
                        detail,
                        tone,
                    },
                    raw_opt,
                );
            }
            "backuphealth" => {
                let fmt_b = |b: u64| -> String {
                    if b >= 1024 * 1024 * 1024 {
                        format!("{:.1} GB", (b as f64) / (1024.0 * 1024.0 * 1024.0))
                    } else if b >= 1024 * 1024 {
                        format!("{:.1} MB", (b as f64) / (1024.0 * 1024.0))
                    } else if b >= 1024 {
                        format!("{:.1} KB", (b as f64) / 1024.0)
                    } else {
                        format!("{b} B")
                    }
                };
                let u64_f = |k: &str| {
                    entries
                        .get(k)
                        .and_then(item_as_i64)
                        .map(|n| n.max(0) as u64)
                        .unwrap_or(0)
                };
                let total_bytes = u64_f("total_bytes");
                let backed_up_bytes = u64_f("backed_up_bytes");
                let missing_bytes = u64_f("missing_bytes");
                let total_streams = u64_f("total_streams");
                let synced_streams = u64_f("synced_streams");
                let ahead_streams = u64_f("ahead_streams");
                let pinned_streams = u64_f("pinned_streams");
                let stored_bytes = u64_f("stored_bytes");
                let quota_bytes = u64_f("quota_bytes");
                let evicted = u64_f("evicted_streams");
                let manifest_sid_opt = entries
                    .get("manifest_stream_id")
                    .and_then(resolve_stream_id_field)
                    .filter(|s| !s.trim().is_empty());
                let device_label = manifest_sid_opt
                    .as_deref()
                    .and_then(|sid| self.author_names.get(sid).cloned())
                    .or_else(|| {
                        entries
                            .get("device_name")
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                    })
                    .or_else(|| {
                        manifest_sid_opt.as_deref().map(|sid| {
                            let short: String = sid.chars().take(10).collect();
                            format!("Device {short}…")
                        })
                    })
                    .unwrap_or_else(|| "Backup Health".to_string());
                let provider_label = entries
                    .get("provider_root")
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                    .and_then(|prov| self.author_names.get(&prov).cloned());
                let device_title = match provider_label {
                    Some(prov) => format!("{device_label} · {prov}"),
                    None => device_label,
                };
                let is_remote_device = total_streams == 0 && (pinned_streams > 0 || stored_bytes > 0);
                let prog = if is_remote_device {
                    if stored_bytes > 0 { 1.0 } else { 0.0 }
                } else {
                    entries
                        .get("progress")
                        .and_then(|v| match v {
                            Item::Float(f) => Some(*f),
                            Item::Int(i) => Some(*i as f64),
                            _ => None,
                        })
                        .unwrap_or_else(|| {
                            if total_bytes == 0 {
                                1.0
                            } else {
                                (backed_up_bytes as f64) / (total_bytes as f64)
                            }
                        })
                        .clamp(0.0, 1.0)
                };
                let sync_detail = if is_remote_device {
                    format!(
                        "Remote device · {} on server · {} streams pinned",
                        fmt_b(stored_bytes),
                        pinned_streams
                    )
                } else if ahead_streams == 0 && missing_bytes == 0 {
                    format!(
                        "100% · {} / {} · {}/{} streams synced",
                        fmt_b(backed_up_bytes),
                        fmt_b(total_bytes),
                        synced_streams,
                        total_streams
                    )
                } else {
                    format!(
                        "{:.0}% · {} / {} · {} missing · {}/{} streams synced",
                        prog * 100.0,
                        fmt_b(backed_up_bytes),
                        fmt_b(total_bytes),
                        fmt_b(missing_bytes),
                        synced_streams,
                        total_streams
                    )
                };
                let sync_tone = if is_remote_device {
                    if stored_bytes > 0 { "info" } else { "warn" }
                } else if ahead_streams == 0 {
                    "ok"
                } else {
                    "warn"
                }
                .to_string();
                let sync_bar = self.alloc(
                    UiKind::ProgressBar {
                        label: "Backed Up".to_string(),
                        value: prog,
                        detail: sync_detail,
                        tone: sync_tone,
                    },
                    None,
                );
                let quota_frac = if quota_bytes == 0 {
                    0.0
                } else {
                    ((stored_bytes as f64) / (quota_bytes as f64)).clamp(0.0, 1.0)
                };
                let quota_tone = if evicted > 0 || quota_frac >= 0.9 {
                    "error"
                } else if quota_frac >= 0.75 {
                    "warn"
                } else {
                    "info"
                }
                .to_string();
                let quota_detail = if evicted > 0 {
                    format!(
                        "{} / {} ({:.1}%) · {} evicted",
                        fmt_b(stored_bytes),
                        fmt_b(quota_bytes),
                        quota_frac * 100.0,
                        evicted
                    )
                } else {
                    format!(
                        "{} / {} ({:.1}%)",
                        fmt_b(stored_bytes),
                        fmt_b(quota_bytes),
                        quota_frac * 100.0
                    )
                };
                let quota_bar = self.alloc(
                    UiKind::ProgressBar {
                        label: "Server Quota".to_string(),
                        value: quota_frac,
                        detail: quota_detail,
                        tone: quota_tone,
                    },
                    None,
                );
                let mut fields = vec![
                    UiField {
                        key: "backup".to_string(),
                        value_node: sync_bar,
                    },
                    UiField {
                        key: "quota".to_string(),
                        value_node: quota_bar,
                    },
                ];
                if let Some(ahead_item) = entries.get("ahead") {
                    if ahead_streams > 0 {
                        let ahead_node = self.build_node(ahead_item, false);
                        fields.push(UiField {
                            key: "ahead".to_string(),
                            value_node: ahead_node,
                        });
                    }
                }
                return self.alloc(
                    UiKind::AssociationCard {
                        type_label: Some("BackupHealth".to_string()),
                        title: Some(device_title),
                        metric_node: None,
                        media_node: None,
                        description: None,
                        fields,
                    },
                    raw_opt,
                );
            }
            "image" | "photo" => {
                let sid = entries
                    .get("blob_stream_id")
                    .or_else(|| entries.get("stream_id"))
                    .or_else(|| entries.get("substream"))
                    .or_else(|| entries.get("id"))
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                let alt = entries
                    .get("caption")
                    .or_else(|| entries.get("title"))
                    .or_else(|| entries.get("filename"))
                    .or_else(|| entries.get("alt"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| sid.clone());
                let size_bytes = entries
                    .get("byte_size")
                    .or_else(|| entries.get("size_bytes"))
                    .and_then(item_as_i64)
                    .map(|n| n as u64);
                let author = entries.get("author").and_then(item_as_str);
                let mut reshare_allowed = entries
                    .get("reshare?")
                    .map(item_as_bool)
                    .unwrap_or(true);
                let preview_bytes = resolve_blob_bytes(self.db_path, entries);
                if preview_bytes.is_none()
                    && !sid.is_empty()
                    && kcats_db::decode_stream_id_32(&sid).is_some()
                    && !has_decryption_key_for_substream(self.db_path, &sid, entries)
                {
                    reshare_allowed = false;
                }
                return self.alloc(
                    UiKind::Image {
                        stream_id: sid,
                        alt,
                        size_bytes,
                        author,
                        reshare_allowed,
                        preview_bytes,
                    },
                    Some(raw_item),
                );
            }
            "audio" | "voice" | "voicenote" => {
                let audio_id = entries
                    .get("id")
                    .or_else(|| entries.get("audio_id"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let sid = entries
                    .get("blob_stream_id")
                    .or_else(|| entries.get("stream_id"))
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_else(|| audio_id.clone());
                let title = entries
                    .get("title")
                    .or_else(|| entries.get("name"))
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| "Voice Note".to_string());
                let duration_ms = entries
                    .get("duration_ms")
                    .and_then(item_as_i64)
                    .map(|n| n.max(0) as u64)
                    .or_else(|| {
                        entries
                            .get("duration_secs")
                            .and_then(item_as_i64)
                            .map(|n| (n.max(0) as u64) * 1000)
                    })
                    .unwrap_or(0);
                let waveform: Vec<u8> = match entries.get("waveform") {
                    Some(Item::List(l)) if !l.is_empty() => l
                        .iter()
                        .filter_map(|it| item_as_i64(it).map(|n| n.clamp(4, 100) as u8))
                        .collect(),
                    _ => vec![28; 48],
                };
                let size_bytes = entries
                    .get("byte_size")
                    .or_else(|| entries.get("size_bytes"))
                    .and_then(item_as_i64)
                    .map(|n| n.max(0) as u64);
                let author = entries
                    .get("author")
                    .or_else(|| entries.get("author_id"))
                    .and_then(item_as_str)
                    .map(|a| {
                        self.author_names
                            .get(&a)
                            .filter(|n| !n.trim().is_empty())
                            .cloned()
                            .unwrap_or(a)
                    });
                let mut reshare_allowed = entries
                    .get("reshare?")
                    .map(item_as_bool)
                    .unwrap_or(true);
                let blob_ready = resolve_blob_bytes(self.db_path, entries).is_some();
                if !blob_ready
                    && !sid.is_empty()
                    && kcats_db::decode_stream_id_32(&sid).is_some()
                    && !has_decryption_key_for_substream(self.db_path, &sid, entries)
                {
                    reshare_allowed = false;
                }
                return self.alloc(
                    UiKind::Audio {
                        audio_id,
                        stream_id: sid,
                        title,
                        duration_ms,
                        waveform,
                        size_bytes,
                        author,
                        reshare_allowed,
                        blob_ready,
                    },
                    Some(raw_item),
                );
            }
            "document" | "documentsummary" | "article" | "blogpost" => {
                return self.build_document_node(raw_item, entries, depth);
            }
            "video" => {
                let sid = entries
                    .get("stream_id")
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                let title = entries
                    .get("title")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Video".to_string());
                let dur = entries
                    .get("duration_secs")
                    .and_then(item_as_i64)
                    .map(|n| n as u32);
                return self.alloc(
                    UiKind::Video {
                        stream_id: sid,
                        title,
                        duration_secs: dur,
                    },
                    Some(raw_item),
                );
            }
            "file" | "attachment" | "storedfile" | "rawfile" => {
                let nested_blob = entries.get("blob").and_then(extract_assoc_entries);
                let raw_name = entries
                    .get("filename")
                    .or_else(|| {
                        entries
                            .get("name")
                            .filter(|v| item_as_str(v).as_deref() != Some(""))
                    })
                    .or_else(|| entries.get("title"))
                    .or_else(|| {
                        nested_blob
                            .as_ref()
                            .and_then(|be| be.get("filename").or_else(|| be.get("name")))
                    })
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "attachment.bin".to_string());
                let filename = crate::sanitize_attachment_filename(&raw_name);
                let extension = entries
                    .get("extension")
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
                    .unwrap_or_else(|| crate::extract_extension_lower(&filename));
                let raw_mime = entries
                    .get("mime_type")
                    .or_else(|| entries.get("mime-type"))
                    .or_else(|| {
                        nested_blob
                            .as_ref()
                            .and_then(|be| be.get("mime_type").or_else(|| be.get("mime-type")))
                    })
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let mime_type = crate::infer_mime_type_from_filename(&filename, &raw_mime);
                let byte_size = entries
                    .get("byte_size")
                    .or_else(|| entries.get("size_bytes"))
                    .or_else(|| {
                        nested_blob
                            .as_ref()
                            .and_then(|be| be.get("byte_size").or_else(|| be.get("size_bytes")))
                    })
                    .and_then(item_as_i64)
                    .map(|n| n.max(0) as u64)
                    .unwrap_or(0);
                let sha256_short = entries
                    .get("sha256")
                    .or_else(|| entries.get("merkle_root"))
                    .or_else(|| entries.get("merkle-root"))
                    .or_else(|| nested_blob.as_ref().and_then(|be| be.get("sha256").or_else(|| be.get("merkle_root"))))
                    .and_then(|v| match v {
                        Item::String(s) => Some(s.trim().to_string()),
                        Item::Bytes(b) => Some(hex::encode(b.as_slice())),
                        _ => None,
                    })
                    .map(|s| s.chars().take(12).collect::<String>())
                    .unwrap_or_default();
                let file_id = entries
                    .get("id")
                    .or_else(|| entries.get("file_id"))
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        if sha256_short.is_empty() {
                            filename.clone()
                        } else {
                            format!("file_{sha256_short}")
                        }
                    });
                let author = entries
                    .get("author")
                    .or_else(|| entries.get("author_id"))
                    .and_then(item_as_str)
                    .map(|a| {
                        self.author_names
                            .get(&a)
                            .filter(|n| !n.trim().is_empty())
                            .cloned()
                            .unwrap_or(a)
                    });
                let reshare_allowed = entries
                    .get("reshare?")
                    .map(item_as_bool)
                    .unwrap_or(true);
                let item_encrypted = entries
                    .get("encrypted")
                    .map(item_as_bool)
                    .or_else(|| {
                        nested_blob
                            .as_ref()
                            .and_then(|be| be.get("encrypted").map(item_as_bool))
                    })
                    .unwrap_or(false);

                let (blob_ready, has_key) =
                    if let Some((merkle_root, key_opt)) = extract_merkle_and_key(entries, 0) {
                        let status_opt = kcats_db::open_shared_store(self.db_path)
                            .ok()
                            .and_then(|shared| Some(kcats_db::lock_shared_store(&shared)).and_then(|g| g.blob_status(&merkle_root).ok().flatten()));
                        if let Some(status) = status_opt {
                            let hk = !status.encrypted || key_opt.is_some() || status.has_key;
                            (status.complete && hk, hk)
                        } else {
                            (false, !item_encrypted || key_opt.is_some())
                        }
                    } else if entries.contains_key("data") {
                        (true, true)
                    } else if let Some(blob_sid) = entries
                        .get("blob_stream_id")
                        .or_else(|| entries.get("stream_id"))
                        .and_then(resolve_stream_id_field)
                        .filter(|s| !s.is_empty())
                    {
                        let ready = kcats_db::open_shared_store(self.db_path)
                            .ok()
                            .and_then(|shared| Some(kcats_db::lock_shared_store(&shared)).map(|g| g.contiguous_readable_seq(&blob_sid).unwrap_or(0) > 0))
                            .unwrap_or(false);
                        let hk = !item_encrypted
                            || entries.contains_key("blob_key")
                            || entries.contains_key("key");
                        (ready && hk, hk)
                    } else {
                        (false, !item_encrypted)
                    };
                let open_blocked = crate::is_open_blocked(&filename, &mime_type);
                return self.alloc(
                    UiKind::FileAttachment {
                        file_id,
                        filename,
                        mime_type,
                        extension,
                        byte_size,
                        sha256_short,
                        author,
                        reshare_allowed,
                        blob_ready,
                        has_key,
                        open_blocked,
                    },
                    Some(raw_item),
                );
            }
            "location" | "postaladdress" | "geopoint" => {
                let lat = entries.get("lat").and_then(item_as_f64);
                let lon = entries.get("lon").and_then(item_as_f64);
                let address = entries
                    .get("address")
                    .or_else(|| entries.get("label"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| match (lat, lon) {
                        (Some(a), Some(b)) => format!("{a:.4}, {b:.4}"),
                        _ => "Location".to_string(),
                    });
                return self.alloc(UiKind::Location { lat, lon, address }, raw_opt);
            }
            "map" | "mapview" | "mapcard" | "interactivemap" => {
                return self.build_map_node(raw_item, entries, depth);
            }
            "invoice" => {
                let invoice_id = entries
                    .get("id")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "inv".to_string());
                let bolt11 = entries
                    .get("bolt11")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let usd = entries.get("amount_usd").and_then(item_as_i64).unwrap_or(0);
                let sats = entries
                    .get("sats")
                    .and_then(item_as_i64)
                    .unwrap_or(usd * 1020) as u64;
                let memo = entries
                    .get("memo")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let shipping_address = entries.get("shipping").and_then(item_as_str);
                let paid = entries.get("paid?").map(item_as_bool).unwrap_or(false);
                return self.alloc(
                    UiKind::Invoice {
                        invoice_id,
                        bolt11,
                        fiat_display: format!("${usd}.00"),
                        sats,
                        memo,
                        shipping_address,
                        paid,
                    },
                    Some(raw_item),
                );
            }
            "introductioninvite" | "introinvite" => {
                let invite_id = entries
                    .get("invite_id")
                    .or_else(|| entries.get("id"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let introducer_address = entries
                    .get("introducer_address")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let is_own = !introducer_address.is_empty()
                    && self.local_identities.contains(&introducer_address);
                let introducer_name = self
                    .author_names
                    .get(&introducer_address)
                    .cloned()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| {
                        entries
                            .get("introducer_name")
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                    })
                    .unwrap_or_else(|| "Contact".to_string());
                let subj_entries = entries.get("subject").and_then(extract_assoc_entries);
                let subject_address = entries
                    .get("subject_address")
                    .and_then(item_as_str)
                    .or_else(|| {
                        subj_entries
                            .as_ref()
                            .and_then(|se| se.get("address").and_then(item_as_str))
                    })
                    .unwrap_or_default();
                let subject_display_name = entries
                    .get("subject_display_name")
                    .and_then(item_as_str)
                    .or_else(|| {
                        subj_entries.as_ref().and_then(|se| {
                            se.get("display_name")
                                .or_else(|| se.get("name"))
                                .and_then(item_as_str)
                        })
                    })
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| crate::UNKNOWN_PUBLIC_NAME.to_string());
                let note = entries
                    .get("note")
                    .and_then(item_as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let is_known_contact =
                    !subject_address.is_empty() && self.known_contact_addrs.contains(&subject_address);
                let status = if is_own {
                    "sent".to_string()
                } else if let Some(st) = self.intro_statuses.get(&invite_id) {
                    if st == "pending" && is_known_contact {
                        "already_contact".to_string()
                    } else {
                        st.clone()
                    }
                } else if is_known_contact {
                    "already_contact".to_string()
                } else {
                    entries
                        .get("status")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "pending".to_string())
                };
                let subject_weave_id = if !subject_address.is_empty()
                    && (is_known_contact
                        || matches!(
                            status.as_str(),
                            "accepted" | "auto_accepted" | "already_contact"
                        )) {
                    let short_subj: String = subject_address.chars().take(16).collect();
                    Some(format!("peer:{short_subj}"))
                } else {
                    None
                };
                return self.alloc(
                    UiKind::IntroInvite {
                        invite_id,
                        introducer_address,
                        introducer_name,
                        subject_address,
                        subject_display_name,
                        note,
                        is_own,
                        subject_weave_id,
                        status,
                    },
                    Some(raw_item),
                );
            }
            "stream" => {
                // Serialized stream reference (`[[type Stream] [id <32-byte Bytes>]]`):
                // Fetch metadata (item #1) and bounded items dynamically from local `GraphStore`!
                let sid = entries
                    .get("id")
                    .or_else(|| entries.get("stream_id"))
                    .or_else(|| entries.get("stream-id"))
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                if (!self.shallow_drilldown || depth == 0) && !sid.is_empty() {
                    if let Some(map_node) =
                        self.try_build_location_stream_map_node(Some(raw_item), &sid, depth)
                    {
                        return map_node;
                    }
                }
                let (title, total_bytes, substreams, truncated_count) =
                    inspect_stream_contents(self.db_path, &sid, None, None);
                return self.alloc(
                    UiKind::StreamView {
                        stream_id: sid,
                        title,
                        total_bytes,
                        substreams,
                        truncated_count,
                    },
                    Some(raw_item),
                );
            }
            "message" | "chatmessage" => {
                let raw_author_id = entries
                    .get("author_id")
                    .or_else(|| entries.get("author"))
                    .or_else(|| entries.get("sender"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let wire_fb = entries
                    .get("author_name")
                    .or_else(|| entries.get("author"))
                    .or_else(|| entries.get("sender"))
                    .and_then(item_as_str)
                    .filter(|s| !s.is_empty());
                let (author_id, author_name, is_own, signer_id, signer_label) =
                    if let Some(resolver) = self.identity_resolver {
                        let res = resolver.resolve_fast(
                            &raw_author_id,
                            self.author_names,
                            wire_fb.as_deref(),
                        );
                        (
                            res.canonical_id,
                            res.canonical_name,
                            res.is_own,
                            res.signer_id,
                            res.signer_label,
                        )
                    } else {
                        let own = !raw_author_id.is_empty()
                            && self
                                .local_identities
                                .iter()
                                .any(|id| !id.is_empty() && id == &raw_author_id);
                        let name = if raw_author_id == "anon" {
                            "Anonymous".to_string()
                        } else if let Some(resolved) = self
                            .author_names
                            .get(&raw_author_id)
                            .filter(|s| !s.trim().is_empty())
                        {
                            resolved.clone()
                        } else {
                            wire_fb.unwrap_or_else(|| {
                                if raw_author_id.trim().is_empty() {
                                    String::new()
                                } else {
                                    crate::UNKNOWN_PUBLIC_NAME.to_string()
                                }
                            })
                        };
                        (raw_author_id, name, own, None, None)
                    };
                let sent_at_ms = entries
                    .get("sent_at")
                    .or_else(|| entries.get("timestamp"))
                    .and_then(|v| {
                        item_as_i64(v).or_else(|| {
                            extract_assoc_entries(v)
                                .and_then(|te| te.get("epoch_ms").and_then(item_as_i64))
                        })
                    });
                let sent_at_display = sent_at_ms.map(format_epoch_ms).unwrap_or_default();
                let is_markdown = entries
                    .get("format")
                    .and_then(item_as_str)
                    .is_some_and(|f| {
                        f.eq_ignore_ascii_case("markdown") || f.eq_ignore_ascii_case("md")
                    })
                    || entries.get("markdown?").is_some_and(item_as_bool);
                let content_node = match entries
                    .get("content")
                    .or_else(|| entries.get("payload"))
                    .or_else(|| entries.get("text"))
                {
                    Some(c_item) if is_markdown => {
                        if let Some(raw_markdown) = item_as_str(c_item) {
                            let parsed = markdown_doc::parse_markdown_raw(&raw_markdown);
                            self.alloc_at_depth(
                                UiKind::Markdown {
                                    blocks: parsed.blocks,
                                    raw_markdown,
                                },
                                None,
                                depth + 1,
                            )
                        } else {
                            self.build_node_at_depth(c_item, true, depth + 1, None)
                        }
                    }
                    Some(c_item) => self.build_node_at_depth(c_item, true, depth + 1, None),
                    None => self.alloc_at_depth(
                        UiKind::Text {
                            value: String::new(),
                            monospace: false,
                        },
                        None,
                        depth + 1,
                    ),
                };
                if let Some(cn) = self.nodes.get_mut(content_node as usize) {
                    cn.scope_rollup = None;
                }
                return self.alloc_at_depth(
                    UiKind::Message {
                        author_id,
                        author_name,
                        is_own,
                        sent_at_ms,
                        sent_at_display,
                        content_node,
                        signer_id,
                        signer_label,
                    },
                    raw_opt,
                    depth,
                );
            }
            _ => {}
        }

        // Smart Structural AssociationCard (or crisp KeyValueCard for shallow Stack Inspector without media/metric):
        let raw_type_name = entries.get("type").and_then(item_as_str);
        let is_note_or_comment = raw_type_name
            .as_deref()
            .is_some_and(|t| t.eq_ignore_ascii_case("note") || t.eq_ignore_ascii_case("comment"));
        let title = entries
            .get("name")
            .filter(|v| item_as_str(v).as_deref() != Some(""))
            .or_else(|| entries.get("title"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());

        let is_skipped_assoc_meta_key = |k: &str| -> bool {
            matches!(
                k,
                "type"
                    | "id"
                    | "name"
                    | "title"
                    | "blob_stream_id"
                    | "blob_key"
                    | "blob_pubkey"
                    | "contact_stream_id"
                    | "contact_key"
                    | "contact_pubkey"
                    | "calendar_stream_id"
                    | "calendar_key"
                    | "calendar_pubkey"
                    | "vcard"
                    | "ics"
                    | "rrule_raw"
                    | "source_id"
                    | "start_epoch_ms"
                    | "end_epoch_ms"
                    | "time_range"
                    | "doc_stream_id"
                    | "doc_key"
                    | "doc_pubkey"
                    | "responds_to"
                    | "reply_to"
                    | "part_of"
                    | "scope?"
                    | "is_scope"
                    | "branch_on_input?"
                    | "branch_on_input"
                    | "no_branch?"
                    | "no_branch"
                    | "replace"
                    | "replace_key"
                    | "half_life"
                    | "half_life_seconds"
                    | "notify"
                    | "notify?"
                    | "active_status"
                    | "view_mode"
                    | "child_view_mode"
                    | "format"
                    | "markdown?"
            )
        };

        // Plain text `[type "Note"]` / `[type "Comment"]` with no extra media/fields renders directly as Text/Markdown.
        if !self.shallow_drilldown && is_note_or_comment && title.is_none() {
            let visible_keys: Vec<&str> = entries
                .keys()
                .map(String::as_str)
                .filter(|k| !is_skipped_assoc_meta_key(k))
                .collect();
            if visible_keys.len() == 1 && matches!(visible_keys[0], "text" | "body") {
                if let Some(body_str) = entries.get(visible_keys[0]).and_then(item_as_str) {
                    let is_md = entries
                        .get("format")
                        .and_then(item_as_str)
                        .is_some_and(|f| {
                            f.eq_ignore_ascii_case("markdown") || f.eq_ignore_ascii_case("md")
                        })
                        || entries.get("markdown?").is_some_and(item_as_bool);
                    if is_md {
                        let parsed = markdown_doc::parse_markdown_raw(&body_str);
                        return self.alloc_at_depth(
                            UiKind::Markdown {
                                blocks: parsed.blocks,
                                raw_markdown: body_str,
                            },
                            raw_opt,
                            depth,
                        );
                    }
                    return self.alloc_at_depth(
                        UiKind::Text {
                            value: body_str,
                            monospace: false,
                        },
                        raw_opt,
                        depth,
                    );
                }
            }
        }

        let type_label = raw_type_name
            .filter(|_| !is_note_or_comment || title.is_some())
            .map(|s| capitalize_first(&s));
        let has_card_header = title.is_some() || type_label.is_some();
        let description = if has_card_header {
            entries
                .get("description")
                .or_else(|| entries.get("note"))
                .and_then(item_as_str)
        } else {
            None
        };

        if self.shallow_drilldown && !entries.contains_key("blob_stream_id") && !entries.contains_key("price") {
            let mut orig_literals: HashMap<String, String> = HashMap::new();
            let has_exact_keys = matches!(raw_item, Item::Assoc(_) | Item::List(_));
            match raw_item {
                Item::Assoc(a) => {
                    for (k, _) in a.iter() {
                        if let Some(lit) = format_key_literal(k) {
                            orig_literals.insert(key_to_string(k), lit);
                        }
                    }
                }
                Item::List(l) => {
                    for elem in l.iter() {
                        let first_opt = match elem {
                            Item::List(p) if p.len() == 2 => Some(p[0].clone()),
                            Item::Program(p) => {
                                let pl = kcats::types::container::List::derive((**p).clone());
                                if pl.len() == 2 {
                                    Some(pl[0].clone())
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(k_item) = first_opt {
                            if let Some(key_str) = item_as_key(&k_item) {
                                let lit_opt = match &k_item {
                                    Item::Word(w) => format_key_literal(&KeyItem::Word(w.clone())),
                                    Item::String(s) => {
                                        format_key_literal(&KeyItem::String((**s).clone()))
                                    }
                                    Item::Int(n) => Some(n.to_string()),
                                    _ => None,
                                };
                                if let Some(lit) = lit_opt {
                                    orig_literals.insert(key_str, lit);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
            let mut rows = Vec::with_capacity(entries.len());
            for (k, v) in entries.iter() {
                if k == "type" && type_label.is_some() {
                    continue;
                }
                let drill_lit = if has_exact_keys {
                    orig_literals.get(k).cloned()
                } else {
                    format_assoc_key_literal(k)
                };
                let drill = drill_lit.map(|lit| format!("[[{lit}] 🔍] 🛡️ ▶️"));
                rows.push(self.alloc_drilldown_kv_row(k.clone(), v, depth, drill, None));
            }
            let lbl = type_label.unwrap_or_else(|| "Association".to_string());
            return self.alloc(
                UiKind::KeyValueCard {
                    type_hue: hash_type_hue(&lbl),
                    type_label: lbl,
                    subtitle: title.or(description),
                    is_error: false,
                    rows,
                    truncated_count: 0,
                },
                raw_opt,
            );
        }

        let mut media_node: Option<u32> = None;
        let mut metric_node: Option<u32> = None;
        let mut fields: Vec<UiField> = Vec::new();

        let is_calendar_event = type_tag == "calendarevent";
        let is_all_day_event = is_calendar_event
            && entries
                .get("is_all_day")
                .or_else(|| entries.get("all_day"))
                .is_some_and(item_as_bool);

        for (k, v) in entries.iter() {
            if is_skipped_assoc_meta_key(k.as_str())
                || (has_card_header && matches!(k.as_str(), "description" | "note"))
            {
                continue;
            }
            if is_calendar_event && !is_all_day_event && matches!(k.as_str(), "start_time" | "end_time") {
                let epoch_key = if k == "start_time" {
                    "start_epoch_ms"
                } else {
                    "end_epoch_ms"
                };
                let epoch_opt = entries
                    .get(epoch_key)
                    .and_then(item_as_i64)
                    .filter(|&ms| ms > 0)
                    .or_else(|| {
                        item_as_str(v)
                            .and_then(|s| crate::ical::parse_datetime_to_epoch_ms(&s))
                            .and_then(|(ms, all_day)| (!all_day && ms > 0).then_some(ms))
                    });
                if let Some(ms) = epoch_opt {
                    let disp = crate::timezone::format_epoch_ms_full(ms);
                    if !disp.is_empty() {
                        let ts_id = self.alloc(
                            UiKind::Timestamp {
                                epoch_ms: ms,
                                display: disp,
                            },
                            None,
                        );
                        fields.push(UiField {
                            key: k.clone(),
                            value_node: ts_id,
                        });
                        continue;
                    }
                }
            }
            if has_card_header && k == "price" && metric_node.is_none() {
                if let Some(n) = item_as_i64(v) {
                    metric_node = Some(self.alloc(
                        UiKind::Money {
                            amount_display: format!("${n}"),
                            currency: "USD".to_string(),
                            sats: None,
                        },
                        None,
                    ));
                    continue;
                }
            }

            let drill = format_assoc_key_literal(k).map(|lit| format!("[[{lit}] 🔍] 🛡️ ▶️"));
            let child_id = self.build_node_at_depth(v, false, depth + 1, drill);
            let child_kind = &self.nodes[child_id as usize].kind;
            match child_kind {
                UiKind::Image { .. } | UiKind::Video { .. } | UiKind::Audio { .. }
                    if has_card_header && media_node.is_none() =>
                {
                    media_node = Some(child_id);
                }
                UiKind::Money { .. } | UiKind::Timestamp { .. }
                    if has_card_header && metric_node.is_none() =>
                {
                    metric_node = Some(child_id);
                }
                _ => {
                    fields.push(UiField {
                        key: k.clone(),
                        value_node: child_id,
                    });
                }
            }
        }

        if media_node.is_none() && entries.contains_key("blob_stream_id") {
            if let Some(bytes) = resolve_blob_bytes(self.db_path, entries) {
                let img_sid = entries
                    .get("blob_stream_id")
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                let alt = title
                    .clone()
                    .or_else(|| entries.get("caption").and_then(item_as_str))
                    .or_else(|| entries.get("filename").and_then(item_as_str))
                    .unwrap_or_else(|| img_sid.clone());
                let size_bytes = entries
                    .get("byte_size")
                    .or_else(|| entries.get("size_bytes"))
                    .and_then(item_as_i64)
                    .map(|n| n as u64);
                let author = entries.get("author").and_then(item_as_str);
                let reshare_allowed = entries.get("reshare?").map(item_as_bool).unwrap_or(true);
                let img_id = self.alloc(
                    UiKind::Image {
                        stream_id: img_sid,
                        alt,
                        size_bytes,
                        author,
                        reshare_allowed,
                        preview_bytes: Some(bytes),
                    },
                    None,
                );
                media_node = Some(img_id);
            }
        }

        self.alloc(
            UiKind::AssociationCard {
                type_label,
                title,
                metric_node,
                media_node,
                description,
                fields,
            },
            Some(raw_item),
        )
    }

    fn resolve_embedded_or_cited_item(
        &self,
        ref_id: &str,
        attachments: &[Item],
        citations: &[Item],
        hero_opt: Option<&Item>,
    ) -> Option<Item> {
        let matches_id = |it: &Item| -> bool {
            let Some(e) = extract_assoc_entries(it) else {
                return false;
            };
            let id_match = e
                .get("id")
                .or_else(|| e.get("doc_id"))
                .or_else(|| e.get("audio_id"))
                .and_then(item_as_str)
                .is_some_and(|s| s == ref_id);
            let sid_match = e
                .get("blob_stream_id")
                .or_else(|| e.get("doc_stream_id"))
                .or_else(|| e.get("stream_id"))
                .and_then(resolve_stream_id_field)
                .is_some_and(|s| s == ref_id);
            id_match || sid_match
        };

        for list in [attachments, citations, self.stack_items] {
            if let Some(found) = list.iter().find(|it| matches_id(it)) {
                return Some(found.clone());
            }
        }
        if let Some(h) = hero_opt {
            if matches_id(h) {
                return Some(h.clone());
            }
        }
        if let Some(found) = self.known_items.and_then(|m| m.get(ref_id)) {
            return Some(found.clone());
        }
        if let Some(found) = self
            .handle_registry
            .get(&format!("h_cite_{ref_id}"))
            .or_else(|| self.handle_registry.get(&format!("h_ref_{ref_id}")))
        {
            return Some(found.clone());
        }
        lookup_item_in_store(self.db_path, ref_id)
    }

    fn build_document_node(
        &mut self,
        raw_item: &Item,
        entries: &BTreeMap<String, Item>,
        depth: usize,
    ) -> u32 {
        let doc_id = entries
            .get("id")
            .or_else(|| entries.get("doc_id"))
            .and_then(item_as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_default();
        let doc_stream_id = entries
            .get("doc_stream_id")
            .or_else(|| entries.get("stream_id"))
            .and_then(resolve_stream_id_field)
            .filter(|s| !s.is_empty());

        let mut title = entries
            .get("title")
            .or_else(|| entries.get("name"))
            .and_then(item_as_str)
            .unwrap_or_default();
        let mut summary = entries
            .get("summary")
            .or_else(|| entries.get("description"))
            .and_then(item_as_str)
            .unwrap_or_default();
        let mut raw_markdown = entries
            .get("body")
            .or_else(|| entries.get("markdown"))
            .or_else(|| entries.get("content"))
            .and_then(item_as_str)
            .unwrap_or_default();

        let extract_item_vec = |map: &BTreeMap<String, Item>, key: &str| -> Vec<Item> {
            match map.get(key) {
                Some(Item::List(l)) => l.iter().cloned().collect(),
                _ => Vec::new(),
            }
        };
        let mut attachments = extract_item_vec(entries, "attachments");
        let mut citations = extract_item_vec(entries, "citations");
        let mut hero_opt = entries.get("hero_image").cloned();
        let mut reading_time_mins = entries
            .get("reading_time_mins")
            .and_then(item_as_i64)
            .map(|n| n.max(1) as u32);

        let needs_substream_read = !self.summary_only_docs
            || title.is_empty()
            || (summary.is_empty() && raw_markdown.is_empty());
        if needs_substream_read {
            if let Some(ref doc_sid) = doc_stream_id {
                let sub_items = read_stream_items_at_db(self.db_path, doc_sid);
                for sub in sub_items.iter().rev() {
                    let Some(se) = extract_assoc_entries(sub) else {
                        continue;
                    };
                    let st = se
                        .get("type")
                        .and_then(item_as_str)
                        .unwrap_or_default()
                        .to_lowercase();
                    if matches!(
                        st.as_str(),
                        "document" | "documentsummary" | "article" | "blogpost"
                    ) {
                        if raw_markdown.is_empty() {
                            raw_markdown = se
                                .get("body")
                                .or_else(|| se.get("markdown"))
                                .or_else(|| se.get("content"))
                                .and_then(item_as_str)
                                .unwrap_or_default();
                        }
                        if title.is_empty() {
                            title = se
                                .get("title")
                                .or_else(|| se.get("name"))
                                .and_then(item_as_str)
                                .unwrap_or_default();
                        }
                        if summary.is_empty() {
                            summary = se
                                .get("summary")
                                .or_else(|| se.get("description"))
                                .and_then(item_as_str)
                                .unwrap_or_default();
                        }
                        if attachments.is_empty() {
                            attachments = extract_item_vec(&se, "attachments");
                        }
                        if citations.is_empty() {
                            citations = extract_item_vec(&se, "citations");
                        }
                        if hero_opt.is_none() {
                            hero_opt = se.get("hero_image").cloned();
                        }
                        if reading_time_mins.is_none() {
                            reading_time_mins = se
                                .get("reading_time_mins")
                                .and_then(item_as_i64)
                                .map(|n| n.max(1) as u32);
                        }
                        break;
                    }
                }
            }
        }

        if title.is_empty() {
            title = "Untitled Document".to_string();
        }
        let body_loaded = !raw_markdown.is_empty() || doc_stream_id.is_none();
        if summary.is_empty() && !raw_markdown.is_empty() {
            summary = markdown_doc::summarize_markdown_excerpt(&raw_markdown, 180);
        }
        let reading_time_mins = reading_time_mins.unwrap_or_else(|| {
            if raw_markdown.is_empty() {
                1
            } else {
                markdown_doc::estimate_reading_time_mins(&raw_markdown)
            }
        });

        let raw_author_id = entries
            .get("author_id")
            .or_else(|| entries.get("author"))
            .and_then(item_as_str)
            .unwrap_or_default();
        let doc_wire_fb = entries
            .get("author")
            .or_else(|| entries.get("author_name"))
            .and_then(item_as_str)
            .filter(|s| !s.is_empty());
        let (author_id, author_name) = if raw_author_id.is_empty() {
            (
                String::new(),
                doc_wire_fb.unwrap_or_default(),
            )
        } else if let Some(resolver) = self.identity_resolver {
            let res =
                resolver.resolve_fast(&raw_author_id, self.author_names, doc_wire_fb.as_deref());
            (res.canonical_id, res.canonical_name)
        } else if let Some(resolved) = self
            .author_names
            .get(&raw_author_id)
            .filter(|s| !s.trim().is_empty())
        {
            (raw_author_id, resolved.clone())
        } else {
            let name = doc_wire_fb.unwrap_or_else(|| crate::UNKNOWN_PUBLIC_NAME.to_string());
            (raw_author_id, name)
        };

        let published_at_ms = entries
            .get("published_at")
            .or_else(|| entries.get("sent_at"))
            .or_else(|| entries.get("timestamp"))
            .and_then(item_as_i64);
        let published_at_display = published_at_ms.map(format_epoch_ms).unwrap_or_default();

        let mut hero_media_node = hero_opt
            .as_ref()
            .map(|h_item| self.build_node_at_depth(h_item, true, depth + 1, None));

        if self.summary_only_docs {
            if hero_media_node.is_none() && raw_markdown.contains("subverse:") {
                let (media_refs, _) =
                    markdown_doc::extract_subverse_refs_from_markdown(&raw_markdown);
                for ref_id in &media_refs {
                    if let Some(m_item) = self.resolve_embedded_or_cited_item(
                        ref_id,
                        &attachments,
                        &citations,
                        hero_opt.as_ref(),
                    ) {
                        let cid = self.build_node_at_depth(&m_item, true, depth + 1, None);
                        if matches!(
                            self.nodes.get(cid as usize).map(|n| &n.kind),
                            Some(UiKind::Image { .. })
                        ) {
                            hero_media_node = Some(cid);
                            break;
                        }
                    }
                }
            }
            return self.alloc(
                UiKind::Document {
                    doc_id,
                    stream_id: doc_stream_id,
                    title,
                    summary,
                    author_id,
                    author_name,
                    published_at_ms,
                    published_at_display,
                    reading_time_mins,
                    hero_media_node,
                    blocks: Vec::new(),
                    anchors: Vec::new(),
                    raw_markdown: String::new(),
                    body_loaded,
                },
                Some(raw_item),
            );
        }

        let mut parsed = markdown_doc::parse_markdown_raw(&raw_markdown);
        for block in &mut parsed.blocks {
            match block {
                MdBlock::EmbeddedMedia {
                    ref_id,
                    media_node,
                    ..
                } => {
                    if let Some(m_item) = self.resolve_embedded_or_cited_item(
                        ref_id,
                        &attachments,
                        &citations,
                        hero_opt.as_ref(),
                    ) {
                        let cid = self.build_node_at_depth(&m_item, true, depth + 1, None);
                        if hero_media_node.is_none()
                            && matches!(
                                self.nodes.get(cid as usize).map(|n| &n.kind),
                                Some(UiKind::Image { .. })
                            )
                        {
                            hero_media_node = Some(cid);
                        }
                        *media_node = Some(cid);
                    }
                }
                MdBlock::Heading { spans, .. }
                | MdBlock::Paragraph { spans }
                | MdBlock::Quote { lines: spans }
                | MdBlock::ListItem { spans, .. } => {
                    for span in spans {
                        if let Some(MdLink::SubverseCitation {
                            target_id,
                            stream_id,
                            item_handle,
                        }) = &mut span.link
                        {
                            if let Some(c_item) = self.resolve_embedded_or_cited_item(
                                target_id,
                                &attachments,
                                &citations,
                                None,
                            ) {
                                if stream_id.is_none() {
                                    *stream_id = extract_assoc_entries(&c_item).and_then(|ce| {
                                        ce.get("doc_stream_id")
                                            .or_else(|| ce.get("stream_id"))
                                            .or_else(|| ce.get("blob_stream_id"))
                                            .and_then(resolve_stream_id_field)
                                    });
                                }
                                let h = format!("h_cite_{target_id}");
                                self.handle_registry.insert(h.clone(), c_item);
                                *item_handle = Some(h);
                            }
                        }
                    }
                }
                MdBlock::Table { headers, rows, .. } => {
                    let all_cells = headers
                        .iter_mut()
                        .chain(rows.iter_mut().flat_map(|r| r.cells.iter_mut()));
                    for cell in all_cells {
                        for span in &mut cell.spans {
                            if let Some(MdLink::SubverseCitation {
                                target_id,
                                stream_id,
                                item_handle,
                            }) = &mut span.link
                            {
                                if let Some(c_item) = self.resolve_embedded_or_cited_item(
                                    target_id,
                                    &attachments,
                                    &citations,
                                    None,
                                ) {
                                    if stream_id.is_none() {
                                        *stream_id = extract_assoc_entries(&c_item).and_then(|ce| {
                                            ce.get("doc_stream_id")
                                                .or_else(|| ce.get("stream_id"))
                                                .or_else(|| ce.get("blob_stream_id"))
                                                .and_then(resolve_stream_id_field)
                                        });
                                    }
                                    let h = format!("h_cite_{target_id}");
                                    self.handle_registry.insert(h.clone(), c_item);
                                    *item_handle = Some(h);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }

        self.alloc(
            UiKind::Document {
                doc_id,
                stream_id: doc_stream_id,
                title,
                summary,
                author_id,
                author_name,
                published_at_ms,
                published_at_display,
                reading_time_mins,
                hero_media_node,
                blocks: parsed.blocks,
                anchors: parsed.anchors,
                raw_markdown,
                body_loaded,
            },
            Some(raw_item),
        )
    }

    fn alloc_raw_handle(&mut self, item: &Item) -> Option<String> {
        if contains_non_stream_pipe(item) {
            return None;
        }
        let h = format!("h_{}", *self.next_handle_seq);
        *self.next_handle_seq += 1;
        self.handle_registry.insert(h.clone(), item.clone());
        Some(h)
    }

    fn build_map_node(
        &mut self,
        raw_item: &Item,
        entries: &BTreeMap<String, Item>,
        depth: usize,
    ) -> u32 {
        let explicit_map_id = entries
            .get("id")
            .or_else(|| entries.get("map_id"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let map_node_slot = self.nodes.len();
        let title = entries
            .get("title")
            .or_else(|| entries.get("name"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Map".to_string());
        let tile_publisher = entries
            .get("tile_publisher")
            .or_else(|| entries.get("tile-publisher"))
            .or_else(|| entries.get("publisher"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let tile_root_stream_id = entries
            .get("tile_stream")
            .or_else(|| entries.get("tile-stream"))
            .and_then(|v| {
                resolve_stream_id_field(v).or_else(|| {
                    extract_assoc_entries(v)
                        .and_then(|e| e.get("id").and_then(resolve_stream_id_field))
                })
            })
            .filter(|s| !s.is_empty());

        let mut raw_items: Vec<Item> = Vec::new();
        for key in ["items", "markers", "places", "locations"] {
            if let Some(val) = entries.get(key) {
                if extract_assoc_entries(val).is_some() {
                    raw_items.push(val.clone());
                } else if let Item::List(list) = val {
                    raw_items.extend(list.iter().cloned());
                }
            }
        }

        let mut markers: Vec<UiMapMarker> = Vec::new();
        let mut tracks: Vec<UiMapTrack> = Vec::new();
        let mut all_coords: Vec<(f64, f64)> = Vec::new();

        // Optional top-level `tracks` list (`[[[id "..."] [color "#..."] [points [...]]] ...]`)
        if let Some(Item::List(tlist)) = entries.get("tracks") {
            for (t_idx, t_item) in tlist.iter().enumerate() {
                if let Some(te) = extract_assoc_entries(t_item) {
                    let tid = te
                        .get("id")
                        .or_else(|| te.get("track_id"))
                        .and_then(item_as_str)
                        .unwrap_or_else(|| format!("track_{t_idx}"));
                    let color_hex = te
                        .get("color")
                        .or_else(|| te.get("color_hex"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty());
                    if let Some(pts_item) = te.get("points").or_else(|| te.get("path")) {
                        let pts = parse_map_points_list(pts_item);
                        if pts.len() >= 2 {
                            for p in &pts {
                                all_coords.push((p.lat, p.lon));
                            }
                            tracks.push(UiMapTrack {
                                track_id: tid,
                                color_hex,
                                points: pts,
                            });
                        }
                    }
                } else {
                    let pts = parse_map_points_list(t_item);
                    if pts.len() >= 2 {
                        for p in &pts {
                            all_coords.push((p.lat, p.lon));
                        }
                        tracks.push(UiMapTrack {
                            track_id: format!("track_{t_idx}"),
                            color_hex: None,
                            points: pts,
                        });
                    }
                }
            }
        }

        for (idx, elem) in raw_items.iter().enumerate() {
            let unwrapped = Self::unwrap_scope_collection_elem(elem);
            if let Some(s) = item_as_str(&unwrapped) {
                if let Some((lat, lon, label)) = parse_coord_string_shorthand(&s) {
                    let clat = crate::maps::clamp_mercator_lat(lat);
                    let wlon = crate::maps::wrap_mercator_lon(lon);
                    let m_title = if label.is_empty() {
                        format!("{clat:.4}, {wlon:.4}")
                    } else {
                        label
                    };
                    let sub = format!("{clat:.4}, {wlon:.4}");
                    let md = format!("**Coordinates:** `{clat:.5}, {wlon:.5}`");
                    let doc_node = Some(self.build_synthesized_place_doc(
                        &format!("marker_{idx}"),
                        &m_title,
                        &sub,
                        &md,
                    ));
                    all_coords.push((clat, wlon));
                    markers.push(UiMapMarker {
                        marker_id: format!("marker_{idx}"),
                        lat: clat,
                        lon: wlon,
                        icon: "📍".to_string(),
                        color_hex: None,
                        heading_deg: None,
                        title: m_title,
                        subtitle: sub,
                        summary_markdown: md,
                        doc_node,
                        citation_target: None,
                        item_handle: self.alloc_raw_handle(&unwrapped),
                    });
                }
                continue;
            }

            let Some(me) = extract_assoc_entries(&unwrapped) else {
                continue;
            };
            let m_type_raw = me
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default();
            let m_type_low = m_type_raw.trim().to_ascii_lowercase();

            // Extract track polyline if present on this item (inline `track`/`points` or `track_stream` / `flight_id`)
            let item_color = me
                .get("color")
                .or_else(|| me.get("color_hex"))
                .or_else(|| me.get("marker_color"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let mut db_track_pts: Vec<(f64, f64, Option<f64>)> = Vec::new();
            if let Some(inline_track) = me
                .get("track")
                .or_else(|| me.get("points"))
                .or_else(|| me.get("path"))
                .filter(|v| matches!(v, Item::List(_)))
            {
                let pts = parse_map_points_list(inline_track);
                for p in &pts {
                    db_track_pts.push((p.lat, p.lon, None));
                }
                if pts.len() >= 2 {
                    for p in &pts {
                        all_coords.push((p.lat, p.lon));
                    }
                    tracks.push(UiMapTrack {
                        track_id: format!("item_track_{idx}"),
                        color_hex: item_color.clone(),
                        points: pts,
                    });
                }
            } else {
                let track_sid = me
                    .get("track_stream")
                    .or_else(|| me.get("track-stream"))
                    .and_then(|v| {
                        resolve_stream_id_field(v).or_else(|| {
                            extract_assoc_entries(v)
                                .and_then(|e| e.get("id").and_then(resolve_stream_id_field))
                        })
                    })
                    .or_else(|| {
                        (m_type_low == "stream").then(|| {
                            me.get("id")
                                .or_else(|| me.get("stream_id"))
                                .or_else(|| me.get("stream-id"))
                                .and_then(resolve_stream_id_field)
                        })
                        .flatten()
                    });
                let flight_id_opt = me
                    .get("flight_id")
                    .or_else(|| {
                        matches!(
                            m_type_low.as_str(),
                            "flightstatus" | "flightstate" | "flightcatalogentry"
                        )
                        .then(|| me.get("id"))
                        .flatten()
                    })
                    .and_then(item_as_str)
                    .filter(|s| !s.is_empty());
                if track_sid.is_some() || flight_id_opt.is_some() {
                    db_track_pts = query_db_track_points(
                        self.db_path,
                        track_sid.as_deref(),
                        flight_id_opt.as_deref(),
                    );
                    if db_track_pts.len() >= 2 {
                        let pts: Vec<UiMapPoint> = db_track_pts
                            .iter()
                            .map(|&(la, lo, _)| UiMapPoint { lat: la, lon: lo })
                            .collect();
                        for p in &pts {
                            all_coords.push((p.lat, p.lon));
                        }
                        tracks.push(UiMapTrack {
                            track_id: flight_id_opt
                                .unwrap_or_else(|| format!("track_{idx}")),
                            color_hex: item_color
                                .clone()
                                .or_else(|| Some("#38BDF8".to_string())),
                            points: pts,
                        });
                    }
                }
            }

            // If this item is a FlightState/FlightStatus carrying dep_lat/dep_lon or arr_lat/arr_lon,
            // synthesize departure (`🛫`) and arrival (`🛬`) airport markers automatically.
            if matches!(m_type_low.as_str(), "flightstate" | "flightstatus") {
                let dep_pair = me
                    .get("dep_lat")
                    .and_then(item_as_f64)
                    .zip(me.get("dep_lon").and_then(item_as_f64))
                    .filter(|&(la, lo)| la.is_finite() && lo.is_finite() && !(la.abs() < 1e-6 && lo.abs() < 1e-6));
                let arr_pair = me
                    .get("arr_lat")
                    .and_then(item_as_f64)
                    .zip(me.get("arr_lon").and_then(item_as_f64))
                    .filter(|&(la, lo)| la.is_finite() && lo.is_finite() && !(la.abs() < 1e-6 && lo.abs() < 1e-6));
                let fid_base = me
                    .get("id")
                    .or_else(|| me.get("flight_id"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "flight".to_string());
                if let Some((dla, dlo)) = dep_pair {
                    let clat = crate::maps::clamp_mercator_lat(dla);
                    let wlon = crate::maps::wrap_mercator_lon(dlo);
                    let dep_code = me
                        .get("dep_iata")
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "DEP".to_string());
                    let sub = format!("Departure · {clat:.4}, {wlon:.4}");
                    let md = format!("# 🛫 {dep_code} · Departure\n\n**Coordinates:** `{clat:.4}, {wlon:.4}`");
                    let mid = format!("dep:{fid_base}:{idx}");
                    let doc_node = Some(self.build_synthesized_place_doc(&mid, &dep_code, &sub, &md));
                    all_coords.push((clat, wlon));
                    markers.push(UiMapMarker {
                        marker_id: mid,
                        lat: clat,
                        lon: wlon,
                        icon: "🛫".to_string(),
                        color_hex: Some("#6366F1".to_string()),
                        heading_deg: None,
                        title: dep_code,
                        subtitle: sub,
                        summary_markdown: md,
                        doc_node,
                        citation_target: None,
                        item_handle: None,
                    });
                }
                if let Some((ala, alo)) = arr_pair {
                    let clat = crate::maps::clamp_mercator_lat(ala);
                    let wlon = crate::maps::wrap_mercator_lon(alo);
                    let arr_code = me
                        .get("arr_iata")
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "ARR".to_string());
                    let is_landed = me
                        .get("status")
                        .and_then(item_as_str)
                        .is_some_and(|s| matches!(s.to_ascii_lowercase().as_str(), "landed" | "arrived"));
                    let sub = format!("Arrival · {clat:.4}, {wlon:.4}");
                    let md = format!("# 🛬 {arr_code} · Arrival\n\n**Coordinates:** `{clat:.4}, {wlon:.4}`");
                    let mid = format!("arr:{fid_base}:{idx}");
                    let doc_node = Some(self.build_synthesized_place_doc(&mid, &arr_code, &sub, &md));
                    all_coords.push((clat, wlon));
                    markers.push(UiMapMarker {
                        marker_id: mid,
                        lat: clat,
                        lon: wlon,
                        icon: "🛬".to_string(),
                        color_hex: Some(if is_landed { "#22C55E" } else { "#F59E0B" }.to_string()),
                        heading_deg: None,
                        title: arr_code,
                        subtitle: sub,
                        summary_markdown: md,
                        doc_node,
                        citation_target: None,
                        item_handle: None,
                    });
                }
            }

            let coords_opt = extract_item_lat_lon(&me)
                .or_else(|| db_track_pts.last().map(|&(la, lo, _)| (la, lo)));
            let Some((raw_lat, raw_lon)) = coords_opt else {
                continue;
            };
            let lat = crate::maps::clamp_mercator_lat(raw_lat);
            let lon = crate::maps::wrap_mercator_lon(raw_lon);
            all_coords.push((lat, lon));

            let marker_id = me
                .get("id")
                .or_else(|| me.get("marker_id"))
                .or_else(|| me.get("flight_id"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("marker_{idx}"));
            let icon = me
                .get("icon")
                .or_else(|| me.get("marker_icon"))
                .or_else(|| me.get("glyph"))
                .or_else(|| me.get("emoji"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| default_marker_icon_for_type(&m_type_low).to_string());
            let heading_deg = me
                .get("heading_deg")
                .or_else(|| me.get("heading"))
                .and_then(item_as_f64)
                .or_else(|| db_track_pts.last().and_then(|&(_, _, h)| h))
                .filter(|h| h.is_finite());

            let m_title = me
                .get("title")
                .or_else(|| me.get("name"))
                .or_else(|| me.get("label"))
                .or_else(|| me.get("flight_iata"))
                .or_else(|| me.get("address"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| format!("{lat:.4}, {lon:.4}"));
            let mut m_subtitle = me
                .get("subtitle")
                .or_else(|| me.get("route"))
                .or_else(|| me.get("address"))
                .or_else(|| me.get("category"))
                .or_else(|| me.get("status"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if m_subtitle == m_title {
                m_subtitle = format!("{lat:.4}, {lon:.4}");
            }

            let citation_target = me
                .get("citation")
                .or_else(|| me.get("wiki"))
                .or_else(|| me.get("citation_target"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());

            let summary_markdown = synthesize_marker_summary_markdown(&me, lat, lon, citation_target.as_deref());
            let doc_node = if let Some(explicit_doc) = me.get("document").or_else(|| me.get("doc")) {
                if let Some(de) = extract_assoc_entries(explicit_doc) {
                    Some(self.build_document_node(explicit_doc, &de, depth + 1))
                } else if let Some(doc_md) = item_as_str(explicit_doc).filter(|s| !s.trim().is_empty()) {
                    Some(self.build_synthesized_place_doc(&marker_id, &m_title, &m_subtitle, &doc_md))
                } else {
                    Some(self.build_synthesized_place_doc(
                        &marker_id,
                        &m_title,
                        &m_subtitle,
                        &summary_markdown,
                    ))
                }
            } else if matches!(
                m_type_low.as_str(),
                "document" | "documentsummary" | "article" | "blogpost"
            ) {
                Some(self.build_document_node(&unwrapped, &me, depth + 1))
            } else {
                Some(self.build_synthesized_place_doc(
                    &marker_id,
                    &m_title,
                    &m_subtitle,
                    &summary_markdown,
                ))
            };

            markers.push(UiMapMarker {
                marker_id,
                lat,
                lon,
                icon,
                color_hex: item_color,
                heading_deg,
                title: m_title,
                subtitle: m_subtitle,
                summary_markdown,
                doc_node,
                citation_target,
                item_handle: self.alloc_raw_handle(&unwrapped),
            });
        }

        let (fit_lat, fit_lon, fit_zoom) =
            crate::maps::auto_fit_bounds_camera(&all_coords, 560.0, 340.0);
        let explicit_center = entries
            .get("center")
            .and_then(|c| extract_assoc_entries(c).and_then(|ce| extract_item_lat_lon(&ce)).or_else(|| parse_lat_lon_pair(c)));
        let (initial_center_lat, initial_center_lon) = explicit_center
            .map(|(la, lo)| {
                (
                    crate::maps::clamp_mercator_lat(la),
                    crate::maps::wrap_mercator_lon(lo),
                )
            })
            .unwrap_or((fit_lat, fit_lon));
        let initial_zoom = entries
            .get("zoom")
            .and_then(item_as_f64)
            .filter(|z| z.is_finite())
            .map(|z| z.clamp(1.0, crate::maps::MAX_MAP_ZOOM as f64))
            .unwrap_or(fit_zoom);
        let map_id = explicit_map_id.unwrap_or_else(|| {
            format!(
                "map_{map_node_slot}_{:.4}_{:.4}",
                initial_center_lat, initial_center_lon
            )
        });
        let (tile_publisher, tile_root_stream_id) = match (tile_publisher, tile_root_stream_id) {
            (Some(tp), Some(ts)) => (Some(tp), Some(ts)),
            (Some(tp), None) => {
                let derived_sid = crate::maps::derive_map_cell_stream_cap_item(&tp, "")
                    .ok()
                    .map(|(sid, _)| sid);
                (Some(tp), derived_sid)
            }
            (None, explicit_ts) => {
                let (def_pub, def_sid) = crate::maps::resolve_default_map_tile_source(self.db_path);
                (def_pub, explicit_ts.or(def_sid))
            }
        };

        self.alloc(
            UiKind::Map {
                map_id,
                title,
                initial_center_lat,
                initial_center_lon,
                initial_zoom,
                tile_publisher,
                tile_root_stream_id,
                markers,
                tracks,
            },
            Some(raw_item),
        )
    }

    fn try_build_location_stream_map_node(
        &mut self,
        raw_opt: Option<&Item>,
        stream_id: &str,
        _depth: usize,
    ) -> Option<u32> {
        if stream_id.is_empty() {
            return None;
        }
        let snap = inspect_location_stream_snapshot(self.db_path, stream_id)?;
        let last_fix = snap.points.last()?;

        let now_ms = crate::now_epoch_ms();
        let is_snapshot = snap.kind == "location_snapshot" || snap.status == "snapshot";
        let is_ended = !is_snapshot
            && (snap.status == "ended"
                || snap.ended_at_ms.is_some()
                || snap.expires_at_ms.is_some_and(|exp| exp <= now_ms));
        let is_live = !is_snapshot && !is_ended;

        let author_display = snap
            .author_id
            .as_ref()
            .and_then(|aid| self.author_names.get(aid))
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| snap.author_name.clone().filter(|s| !s.trim().is_empty()));

        let base_title = if !snap.title.trim().is_empty() {
            snap.title.trim().to_string()
        } else if let Some(ref auth) = author_display {
            if is_snapshot {
                format!("{auth} · Location")
            } else {
                format!("{auth} · Live Location")
            }
        } else if is_snapshot {
            "Shared Location".to_string()
        } else {
            "Live Location".to_string()
        };

        let map_title = if is_snapshot {
            format!("📍 {base_title}")
        } else if is_live {
            if let Some(exp) = snap.expires_at_ms {
                format!("🟢 {base_title} · until {}", format_epoch_ms(exp))
            } else {
                format!("🟢 {base_title}")
            }
        } else {
            format!("⏹ {base_title} · Ended")
        };

        let mut all_coords: Vec<(f64, f64)> = Vec::with_capacity(snap.points.len());
        let mut track_pts: Vec<UiMapPoint> = Vec::with_capacity(snap.points.len());
        for pt in &snap.points {
            all_coords.push((pt.lat, pt.lon));
            track_pts.push(UiMapPoint {
                lat: pt.lat,
                lon: pt.lon,
            });
        }

        let mut tracks = Vec::new();
        if track_pts.len() >= 2 {
            tracks.push(UiMapTrack {
                track_id: format!("loc_track:{stream_id}"),
                color_hex: Some(
                    if is_live {
                        "#22C55E"
                    } else {
                        "#38BDF8"
                    }
                    .to_string(),
                ),
                points: track_pts,
            });
        }

        let mut markers: Vec<UiMapMarker> = Vec::new();
        if let Some(first_pt) = snap.points.first() {
            if snap.points.len() >= 2 {
                let moved_m = crate::os_pim::haversine_meters(
                    first_pt.lat,
                    first_pt.lon,
                    last_fix.lat,
                    last_fix.lon,
                );
                if moved_m >= 25.0 {
                    let start_sub = format!(
                        "Start · {} · {:.4}, {:.4}",
                        format_epoch_ms(first_pt.timestamp_ms),
                        first_pt.lat,
                        first_pt.lon
                    );
                    let start_md = format!(
                        "# 🏁 Start Position\n\n- **Time:** {}\n- **Coordinates:** `{:.5}, {:.5}`",
                        crate::timezone::format_epoch_ms_full(first_pt.timestamp_ms),
                        first_pt.lat,
                        first_pt.lon
                    );
                    let start_mid = format!("loc_start:{stream_id}");
                    let start_doc = Some(self.build_synthesized_place_doc(
                        &start_mid,
                        "Start Position",
                        &start_sub,
                        &start_md,
                    ));
                    markers.push(UiMapMarker {
                        marker_id: start_mid,
                        lat: first_pt.lat,
                        lon: first_pt.lon,
                        icon: "🏁".to_string(),
                        color_hex: Some("#64748B".to_string()),
                        heading_deg: None,
                        title: "Start".to_string(),
                        subtitle: start_sub,
                        summary_markdown: start_md,
                        doc_node: start_doc,
                        citation_target: None,
                        item_handle: None,
                    });
                }
            }
        }

        let pin_title = author_display.unwrap_or_else(|| base_title.clone());
        let mut sub_parts: Vec<String> = Vec::new();
        if is_snapshot {
            sub_parts.push(format!("Snapshot · {}", format_epoch_ms(last_fix.timestamp_ms)));
        } else if is_live {
            sub_parts.push(format!("Live · {}", format_epoch_ms(last_fix.timestamp_ms)));
        } else {
            let end_t = snap.ended_at_ms.unwrap_or(last_fix.timestamp_ms);
            sub_parts.push(format!("Ended · {}", format_epoch_ms(end_t)));
        }
        if let Some(acc) = last_fix.accuracy_m {
            sub_parts.push(format!("±{acc:.0} m"));
        }
        if let Some(spd) = last_fix.speed_mps.filter(|&s| s >= 0.3) {
            sub_parts.push(format!("{:.1} km/h", spd * 3.6));
        }
        let pin_subtitle = sub_parts.join(" · ");

        let mut md_lines: Vec<String> = Vec::new();
        md_lines.push(format!(
            "- **Status:** {}",
            if is_snapshot {
                "Snapshot"
            } else if is_live {
                "Live"
            } else {
                "Ended"
            }
        ));
        md_lines.push(format!(
            "- **Updated:** {}",
            crate::timezone::format_epoch_ms_full(last_fix.timestamp_ms)
        ));
        if !is_snapshot {
            if is_live {
                if let Some(exp) = snap.expires_at_ms {
                    md_lines.push(format!(
                        "- **Ends at:** {}",
                        crate::timezone::format_epoch_ms_full(exp)
                    ));
                }
            } else if let Some(ended) = snap.ended_at_ms.or(snap.expires_at_ms) {
                md_lines.push(format!(
                    "- **Ended at:** {}",
                    crate::timezone::format_epoch_ms_full(ended)
                ));
            }
            md_lines.push(format!("- **Trackpoints:** {}", snap.points.len()));
        }
        let extra_md = synthesize_marker_summary_markdown(&last_fix.entries, last_fix.lat, last_fix.lon, None);
        if !extra_md.is_empty() {
            md_lines.push(extra_md);
        }
        let summary_md = md_lines.join("\n");
        let cur_mid = format!("loc_head:{stream_id}");
        let doc_node = Some(self.build_synthesized_place_doc(
            &cur_mid,
            &pin_title,
            &pin_subtitle,
            &summary_md,
        ));
        let pin_icon = if is_live {
            if last_fix.heading_deg.is_some() {
                "🧭"
            } else {
                "🟢"
            }
        } else {
            "📍"
        };
        markers.push(UiMapMarker {
            marker_id: cur_mid,
            lat: last_fix.lat,
            lon: last_fix.lon,
            icon: pin_icon.to_string(),
            color_hex: Some(
                if is_live {
                    "#22C55E"
                } else {
                    "#6366F1"
                }
                .to_string(),
            ),
            heading_deg: last_fix.heading_deg,
            title: pin_title,
            subtitle: pin_subtitle,
            summary_markdown: summary_md,
            doc_node,
            citation_target: None,
            item_handle: self.alloc_raw_handle(&last_fix.raw_item),
        });

        let (initial_center_lat, initial_center_lon, fit_zoom) =
            crate::maps::auto_fit_bounds_camera(&all_coords, 560.0, 340.0);
        let initial_zoom = if all_coords.len() == 1 {
            fit_zoom.clamp(14.0, 16.0)
        } else {
            fit_zoom
        };

        let (tile_publisher, tile_root_stream_id) =
            crate::maps::resolve_default_map_tile_source(self.db_path);

        Some(self.alloc(
            UiKind::Map {
                map_id: format!("loc_map:{stream_id}"),
                title: map_title,
                initial_center_lat,
                initial_center_lon,
                initial_zoom,
                tile_publisher,
                tile_root_stream_id,
                markers,
                tracks,
            },
            raw_opt,
        ))
    }

    fn build_synthesized_place_doc(
        &mut self,
        marker_id: &str,
        title: &str,
        subtitle: &str,
        markdown_body: &str,
    ) -> u32 {
        let doc_id = format!("place_doc:{marker_id}");
        let parsed = markdown_doc::parse_markdown_raw(markdown_body);
        let words = markdown_body.split_whitespace().count();
        let reading_time_mins = ((words as u32).saturating_add(199) / 200).max(1);
        let synth_doc_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Document")),
            (fit!("id"), doc_id.clone().fit()),
            (fit!("title"), title.to_string().fit()),
            (fit!("summary"), subtitle.to_string().fit()),
            (fit!("reading_time_mins"), Item::Int(reading_time_mins as i64)),
            (fit!("body"), markdown_body.to_string().fit()),
        ])
        .fit();
        self.alloc(
            UiKind::Document {
                doc_id,
                stream_id: None,
                title: title.to_string(),
                summary: subtitle.to_string(),
                author_id: String::new(),
                author_name: String::new(),
                published_at_ms: None,
                published_at_display: String::new(),
                reading_time_mins,
                hero_media_node: None,
                blocks: parsed.blocks,
                anchors: parsed.anchors,
                raw_markdown: markdown_body.to_string(),
                body_loaded: true,
            },
            Some(&synth_doc_item),
        )
    }

    fn is_skipped_table_col(col: &str) -> bool {
        matches!(
            col,
            "type"
                | "id"
                | "doc_id"
                | "audio_id"
                | "photo"
                | "image"
                | "part_of"
                | "scope?"
                | "is_scope"
                | "branch_on_input?"
                | "branch_on_input"
                | "no_branch?"
                | "no_branch"
                | "replace"
                | "replace_key"
                | "active_status"
                | "view_mode"
                | "child_view_mode"
                | "responds_to"
                | "reply_to"
                | "sent_at"
                | "author_id"
        )
    }

    fn unwrap_scope_collection_elem(elem: &Item) -> Item {
        let Some(outer) = extract_assoc_entries(elem) else {
            return elem.clone();
        };
        let outer_type = outer
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();
        if !matches!(outer_type.as_str(), "message" | "chatmessage") {
            return elem.clone();
        }
        let Some(inner_item) = outer.get("content").or_else(|| outer.get("payload")) else {
            return elem.clone();
        };
        let Some(inner) = extract_assoc_entries(inner_item) else {
            return elem.clone();
        };
        if !inner.contains_key("type") {
            return elem.clone();
        }
        let mut pairs: Vec<(KeyItem, Item)> = inner
            .iter()
            .map(|(k, v)| (crate::key_item_from_str(k), v.clone()))
            .collect();
        if !inner.contains_key("id") && !inner.contains_key("doc_id") && !inner.contains_key("audio_id")
        {
            if let Some(oid) = outer.get("id") {
                pairs.push((fit!("id"), oid.clone()));
            }
        }
        if !inner.contains_key("part_of") {
            if let Some(po) = outer.get("part_of") {
                pairs.push((fit!("part_of"), po.clone()));
            }
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    fn is_non_card_assoc_type_tag(type_tag: &str) -> bool {
        matches!(
            type_tag,
            "program"
                | "money"
                | "timestamp"
                | "progressbar"
                | "progress"
                | "image"
                | "photo"
                | "audio"
                | "voice"
                | "voicenote"
                | "document"
                | "documentsummary"
                | "article"
                | "blogpost"
                | "video"
                | "file"
                | "attachment"
                | "storedfile"
                | "rawfile"
                | "location"
                | "postaladdress"
                | "geopoint"
                | "invoice"
                | "introductioninvite"
                | "introinvite"
                | "stream"
                | "message"
                | "chatmessage"
        )
    }

    /// Lightweight metadata pass over `slice_items` to check Table projection eligibility and
    /// shared column names without building a duplicate `UiTree` when `active_mode == List`.
    pub fn inspect_scope_table_columns(slice_items: &[Item]) -> (bool, Vec<String>) {
        if slice_items.len() < 2 {
            return (false, Vec::new());
        }
        let mut shared_cols: Vec<String> = Vec::new();
        for (idx, raw) in slice_items.iter().enumerate() {
            let elem = Self::unwrap_scope_collection_elem(raw);
            let Some(entries) = extract_assoc_entries(&elem) else {
                return (false, Vec::new());
            };
            let type_tag = entries
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default()
                .to_lowercase();
            if Self::is_non_card_assoc_type_tag(&type_tag) {
                return (false, Vec::new());
            }
            if idx == 0 {
                shared_cols = entries
                    .keys()
                    .filter(|k| !Self::is_skipped_table_col(k.as_str()))
                    .cloned()
                    .collect();
            } else {
                shared_cols.retain(|col| entries.contains_key(col));
            }
            if shared_cols.is_empty() {
                return (false, Vec::new());
            }
        }
        (true, shared_cols)
    }

    pub fn build_scope_collection_tree(
        &mut self,
        slice_items: &[Item],
        requested_mode: CollectionMode,
    ) -> (bool, Vec<String>, Option<UiTree>) {
        if slice_items.is_empty() {
            return (false, Vec::new(), None);
        }
        self.nodes.clear();
        let mut child_ids = Vec::with_capacity(slice_items.len());
        let mut all_images = true;
        let mut all_cards = true;
        let mut shared_cols: Vec<String> = Vec::new();

        for (idx, raw) in slice_items.iter().enumerate() {
            let elem = Self::unwrap_scope_collection_elem(raw);
            if let Some(entries) = extract_assoc_entries(&elem) {
                if idx == 0 {
                    shared_cols = entries
                        .keys()
                        .filter(|k| !Self::is_skipped_table_col(k.as_str()))
                        .cloned()
                        .collect();
                } else {
                    shared_cols.retain(|col| entries.contains_key(col));
                }
            } else {
                all_cards = false;
            }

            let cid = self.build_node_at_depth(&elem, true, 0, None);
            match &self.nodes[cid as usize].kind {
                UiKind::Image { .. } => {
                    all_cards = false;
                }
                UiKind::AssociationCard { .. } => {
                    all_images = false;
                }
                _ => {
                    all_images = false;
                    all_cards = false;
                }
            }
            child_ids.push(cid);
        }

        let supports_table = all_cards && slice_items.len() >= 2 && !shared_cols.is_empty();
        let table_columns = if supports_table {
            shared_cols
        } else {
            Vec::new()
        };
        let default_mode = match requested_mode {
            CollectionMode::Table if supports_table => CollectionMode::Table,
            CollectionMode::Table => CollectionMode::List,
            CollectionMode::Grid => CollectionMode::Grid,
            CollectionMode::List if all_images && slice_items.len() >= 2 => CollectionMode::List,
            other => other,
        };
        let root = self.alloc_at_depth(
            UiKind::CollectionView {
                default_mode,
                supports_table,
                table_columns: table_columns.clone(),
                items: child_ids.clone(),
                is_set: true,
                truncated_count: 0,
            },
            None,
            1,
        );
        let child_set: HashSet<u32> = child_ids.into_iter().collect();
        for n in &mut self.nodes {
            if !child_set.contains(&n.id) {
                n.scope_rollup = None;
            }
        }
        let tree = UiTree {
            root,
            nodes: std::mem::take(&mut self.nodes),
        };
        (supports_table, table_columns, Some(tree))
    }

    fn build_collection_node(
        &mut self,
        raw_item: &Item,
        list: &kcats::types::container::List,
        register_handle: bool,
        depth: usize,
    ) -> u32 {
        const MAX_LIST_ITEMS: usize = 120;
        let total = list.len();
        let cap = if self.shallow_drilldown {
            total.min(MAX_LIST_ITEMS)
        } else {
            total
        };
        let truncated_count = if self.shallow_drilldown {
            total.saturating_sub(MAX_LIST_ITEMS) as u32
        } else {
            0
        };

        let mut child_ids = Vec::with_capacity(cap);
        let mut all_images = !list.is_empty();
        let mut all_cards = !list.is_empty();
        let mut shared_cols: Vec<String> = Vec::new();

        for (idx, elem) in list.iter().take(cap).enumerate() {
            if let Some(entries) = extract_assoc_entries(elem) {
                if idx == 0 {
                    shared_cols = entries
                        .keys()
                        .filter(|k| !Self::is_skipped_table_col(k.as_str()))
                        .cloned()
                        .collect();
                } else {
                    shared_cols.retain(|col| entries.contains_key(col));
                }
            } else {
                all_cards = false;
            }

            let drill = if self.shallow_drilldown {
                Some(format!("[[{idx}] 🔍] 🛡️ ▶️"))
            } else {
                None
            };
            let cid = self.build_node_at_depth(elem, true, depth + 1, drill);
            match &self.nodes[cid as usize].kind {
                UiKind::Image { .. } => {
                    all_cards = false;
                }
                UiKind::AssociationCard { .. } => {
                    all_images = false;
                }
                _ => {
                    all_images = false;
                    all_cards = false;
                }
            }
            child_ids.push(cid);
        }

        let default_mode = if all_images {
            CollectionMode::Grid
        } else {
            CollectionMode::List
        };
        let supports_table = !self.shallow_drilldown && all_cards && list.len() >= 2 && !shared_cols.is_empty();

        self.alloc_at_depth(
            UiKind::CollectionView {
                default_mode,
                supports_table,
                table_columns: if supports_table {
                    shared_cols
                } else {
                    Vec::new()
                },
                items: child_ids,
                is_set: false,
                truncated_count,
            },
            if register_handle { Some(raw_item) } else { None },
            depth,
        )
    }
}

/// Real `[spec]`-driven word suggestion matcher over `Environment.dictionary`!
pub fn suggest_words_from_specs(env: &Environment, weave_id: &str) -> Vec<SuggestedWord> {
    word_help::suggest_words_for_draft(env, weave_id, "", None, &[]).words
}

pub(crate) fn truncate_str(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn capitalize_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        None => String::new(),
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
    }
}

fn parse_lat_lon_pair(item: &Item) -> Option<(f64, f64)> {
    if let Item::List(l) = item {
        if l.len() == 2 {
            let lat = item_as_f64(&l[0])?;
            let lon = item_as_f64(&l[1])?;
            if lat.is_finite() && lon.is_finite() && (-90.0..=90.0).contains(&lat) {
                return Some((lat, lon));
            }
        }
    }
    None
}

fn extract_item_lat_lon(entries: &BTreeMap<String, Item>) -> Option<(f64, f64)> {
    let lat = entries
        .get("lat")
        .or_else(|| entries.get("latitude"))
        .and_then(item_as_f64);
    let lon = entries
        .get("lon")
        .or_else(|| entries.get("lng"))
        .or_else(|| entries.get("longitude"))
        .and_then(item_as_f64);
    if let (Some(a), Some(b)) = (lat, lon) {
        if a.is_finite() && b.is_finite() {
            return Some((a, b));
        }
    }
    for nested_key in ["location", "geo", "coordinates", "position", "point"] {
        if let Some(sub) = entries.get(nested_key) {
            if let Some((a, b)) = parse_lat_lon_pair(sub) {
                return Some((a, b));
            }
            if let Some(se) = extract_assoc_entries(sub) {
                if let Some((a, b)) = extract_item_lat_lon(&se) {
                    return Some((a, b));
                }
            }
        }
    }
    None
}

fn parse_map_points_list(item: &Item) -> Vec<UiMapPoint> {
    let mut out = Vec::new();
    let Item::List(list) = item else {
        return out;
    };
    for elem in list.iter() {
        if let Some(pe) = extract_assoc_entries(elem) {
            if let Some((lat, lon)) = extract_item_lat_lon(&pe) {
                out.push(UiMapPoint {
                    lat: crate::maps::clamp_mercator_lat(lat),
                    lon: crate::maps::wrap_mercator_lon(lon),
                });
            }
        } else if let Some((lat, lon)) = parse_lat_lon_pair(elem) {
            out.push(UiMapPoint {
                lat: crate::maps::clamp_mercator_lat(lat),
                lon: crate::maps::wrap_mercator_lon(lon),
            });
        }
    }
    out
}

fn parse_coord_string_shorthand(raw: &str) -> Option<(f64, f64, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace(',', " ");
    let mut parts = normalized.split_whitespace();
    let lat_s = parts.next()?;
    let lon_s = parts.next()?;
    let lat = lat_s.parse::<f64>().ok()?;
    let lon = lon_s.parse::<f64>().ok()?;
    if !lat.is_finite()
        || !lon.is_finite()
        || !(-90.0..=90.0).contains(&lat)
        || !(-180.0..=180.0).contains(&lon)
    {
        return None;
    }
    let label: String = parts.collect::<Vec<_>>().join(" ");
    Some((lat, lon, label))
}

fn default_marker_icon_for_type(t_low: &str) -> &'static str {
    match t_low {
        "flightstatus" | "flightstate" | "flightcatalogentry" => "✈️",
        "person" | "contact" => "👤",
        "calendarevent" | "event" => "📅",
        "restaurant" | "cafe" | "food" => "🍽️",
        "hotel" | "lodging" => "🏨",
        "airport" => "🛫",
        "document" | "documentsummary" | "article" => "📄",
        _ => "📍",
    }
}

fn query_db_track_points(
    db_path: &Path,
    track_stream_id: Option<&str>,
    flight_id: Option<&str>,
) -> Vec<(f64, f64, Option<f64>)> {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return Vec::new();
    };
    let store = kcats_db::lock_shared_store(&shared);
    let mut pts: Vec<(i64, f64, f64, Option<f64>)> = Vec::new();

    let parse_row = |props_str: String, row_ts: i64| -> Option<(i64, f64, f64, Option<f64>)> {
        let it = item_from_properties_json(&props_str)?;
        let e = extract_assoc_entries(&it)?;
        let (lat, lon) = extract_item_lat_lon(&e)?;
        let ts = e
            .get("timestamp_ms")
            .and_then(item_as_i64)
            .unwrap_or(row_ts.saturating_mul(1000));
        let heading = e
            .get("heading_deg")
            .or_else(|| e.get("heading"))
            .and_then(item_as_f64);
        Some((
            ts,
            crate::maps::clamp_mercator_lat(lat),
            crate::maps::wrap_mercator_lon(lon),
            heading,
        ))
    };

    if let Some(sid) = track_stream_id.filter(|s| !s.is_empty()) {
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT properties, timestamp FROM current_nodes
             WHERE _stream_id = ?1 AND type = 'Location'
             ORDER BY seq ASC, timestamp ASC LIMIT 500",
        ) {
            if let Ok(rows) = stmt.query_map([sid], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            }) {
                for (p, t) in rows.flatten() {
                    if let Some(pt) = parse_row(p, t) {
                        pts.push(pt);
                    }
                }
            }
        }
    }
    if pts.is_empty() {
        if let Some(fid) = flight_id.filter(|s| !s.is_empty()) {
            if let Ok(mut stmt) = store.connection().prepare(
                "SELECT properties, timestamp FROM current_nodes
                 WHERE type = 'Location' AND json_extract(properties, '$.part_of') = ?1
                 ORDER BY timestamp ASC LIMIT 500",
            ) {
                if let Ok(rows) = stmt.query_map([fid], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
                }) {
                    for (p, t) in rows.flatten() {
                        if let Some(pt) = parse_row(p, t) {
                            pts.push(pt);
                        }
                    }
                }
            }
        }
    }
    pts.sort_by_key(|p| p.0);
    pts.into_iter().map(|(_, la, lo, h)| (la, lo, h)).collect()
}

fn synthesize_marker_summary_markdown(
    me: &BTreeMap<String, Item>,
    lat: f64,
    lon: f64,
    citation_target: Option<&str>,
) -> String {
    if let Some(body) = me
        .get("body")
        .or_else(|| me.get("markdown"))
        .or_else(|| me.get("description"))
        .or_else(|| me.get("summary"))
        .or_else(|| me.get("notes"))
        .or_else(|| me.get("content"))
        .or_else(|| me.get("text"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        if let Some(cit) = citation_target {
            let link = if cit.starts_with("subverse:") {
                cit.to_string()
            } else {
                format!("subverse:{cit}")
            };
            return format!("{body}\n\n[Read linked article]({link})");
        }
        return body;
    }

    let mut lines: Vec<String> = Vec::new();
    for (key, label) in [
        ("airline", "Airline"),
        ("route", "Route"),
        ("status", "Status"),
        ("address", "Address"),
        ("category", "Category"),
        ("altitude_ft", "Altitude (ft)"),
        ("altitude_m", "Altitude (m)"),
        ("accuracy_m", "Accuracy (m)"),
        ("ground_speed_kt", "Ground Speed (kt)"),
        ("speed_mps", "Speed (m/s)"),
        ("heading_deg", "Heading (°)"),
        ("floor", "Floor"),
        ("provider", "Provider"),
        ("dep_gate", "Departure Gate"),
        ("arr_gate", "Arrival Gate"),
        ("arr_estimated", "Estimated Arrival"),
        ("start_time", "Starts"),
        ("phone", "Phone"),
        ("email", "Email"),
    ] {
        if let Some(val) = me.get(key) {
            let s = item_as_str(val)
                .or_else(|| item_as_i64(val).map(|n| n.to_string()))
                .or_else(|| item_as_f64(val).map(|f| format!("{f:.1}")))
                .unwrap_or_default();
            if !s.trim().is_empty() {
                lines.push(format!("- **{label}:** {}", s.trim()));
            }
        }
    }
    lines.push(format!("- **Coordinates:** `{lat:.5}, {lon:.5}`"));
    if let Some(cit) = citation_target {
        let link = if cit.starts_with("subverse:") {
            cit.to_string()
        } else {
            format!("subverse:{cit}")
        };
        lines.push(format!("\n[Read linked article]({link})"));
    }
    lines.join("\n")
}

struct LocationStreamPoint {
    sort_seq: i64,
    timestamp_ms: i64,
    lat: f64,
    lon: f64,
    accuracy_m: Option<f64>,
    speed_mps: Option<f64>,
    heading_deg: Option<f64>,
    raw_item: Item,
    entries: BTreeMap<String, Item>,
}

struct LocationStreamSnapshot {
    kind: String,
    status: String,
    title: String,
    author_id: Option<String>,
    author_name: Option<String>,
    expires_at_ms: Option<i64>,
    ended_at_ms: Option<i64>,
    points: Vec<LocationStreamPoint>,
}

fn inspect_location_stream_snapshot(
    db_path: &Path,
    stream_id: &str,
) -> Option<LocationStreamSnapshot> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = kcats_db::lock_shared_store(&shared);

    let mut kind = String::new();
    let mut status = String::new();
    let mut title = String::new();
    let mut author_id: Option<String> = None;
    let mut author_name: Option<String> = None;
    let mut expires_at_ms: Option<i64> = None;
    let mut ended_at_ms: Option<i64> = None;
    let mut has_explicit_location_kind = false;
    let mut non_location_count = 0usize;
    let mut points: Vec<LocationStreamPoint> = Vec::new();

    let mut stmt = store
        .connection()
        .prepare(
            "SELECT type, properties, timestamp
             FROM current_nodes
             WHERE _stream_id = ?1
             ORDER BY timestamp ASC
             LIMIT 512",
        )
        .ok()?;
    let rows = stmt
        .query_map([stream_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })
        .ok()?;

    for (row_idx, row_res) in rows.enumerate() {
        let Ok((ty, props_str, row_ts)) = row_res else {
            continue;
        };
        if ty == "StreamMeta" {
            if let Some(it) = item_from_properties_json(&props_str) {
                if let Some(me) = extract_assoc_entries(&it) {
                    if let Some(k) = me.get("kind").and_then(item_as_str) {
                        kind = k.trim().to_ascii_lowercase();
                        if matches!(
                            kind.as_str(),
                            "live_location" | "location_snapshot" | "location_stream"
                        ) {
                            has_explicit_location_kind = true;
                        }
                    }
                    if let Some(st) = me.get("status").and_then(item_as_str) {
                        status = st.trim().to_ascii_lowercase();
                    }
                    if let Some(t) = me.get("title").and_then(item_as_str) {
                        if !t.trim().is_empty() {
                            title = t.trim().to_string();
                        }
                    }
                    author_id = me
                        .get("author_id")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    author_name = me
                        .get("author_name")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                    expires_at_ms = me.get("expires_at_ms").and_then(item_as_i64);
                    ended_at_ms = me.get("ended_at_ms").and_then(item_as_i64);
                }
            }
            continue;
        }
        if ty != "Location" {
            non_location_count += 1;
            continue;
        }
        let Some(raw_item) = item_from_properties_json(&props_str) else {
            continue;
        };
        let Some(entries) = extract_assoc_entries(&raw_item) else {
            continue;
        };
        let Some((raw_lat, raw_lon)) = extract_item_lat_lon(&entries) else {
            continue;
        };
        let ts_ms = entries
            .get("timestamp_ms")
            .and_then(item_as_i64)
            .unwrap_or_else(|| row_ts.saturating_mul(1000));
        let sort_seq = entries
            .get("seq")
            .and_then(item_as_i64)
            .unwrap_or(ts_ms.saturating_add(row_idx as i64));
        let accuracy_m = entries
            .get("accuracy_m")
            .and_then(item_as_f64)
            .filter(|a| a.is_finite() && *a >= 0.0);
        let speed_mps = entries
            .get("speed_mps")
            .and_then(item_as_f64)
            .filter(|s| s.is_finite() && *s >= 0.0);
        let heading_deg = entries
            .get("heading_deg")
            .or_else(|| entries.get("heading"))
            .and_then(item_as_f64)
            .filter(|h| h.is_finite());
        points.push(LocationStreamPoint {
            sort_seq,
            timestamp_ms: ts_ms,
            lat: crate::maps::clamp_mercator_lat(raw_lat),
            lon: crate::maps::wrap_mercator_lon(raw_lon),
            accuracy_m,
            speed_mps,
            heading_deg,
            raw_item,
            entries,
        });
    }

    if points.is_empty() {
        return None;
    }
    if !has_explicit_location_kind && non_location_count > 0 {
        return None;
    }
    points.sort_by_key(|p| (p.sort_seq, p.timestamp_ms));
    Some(LocationStreamSnapshot {
        kind,
        status,
        title,
        author_id,
        author_name,
        expires_at_ms,
        ended_at_ms,
        points,
    })
}
