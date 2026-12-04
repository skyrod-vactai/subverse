use crate::ui_model::*;
use kcats::derivation::*;
use kcats::serialize::Emit;
use kcats::types::container::associative::KeyItem;
use kcats::types::container::environment::{check_type, Environment};
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::{Item, Word};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m as u32, d as u32)
}

/// Formats a UTC `epoch_ms` timestamp as `"HH:MM"` when on today's UTC date or `"YYYY-MM-DD HH:MM"` otherwise.
pub fn format_epoch_ms(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let secs = ms.div_euclid(1000);
    let days = secs.div_euclid(86400);
    let day_secs = secs.rem_euclid(86400);
    let hour = day_secs / 3600;
    let min = (day_secs % 3600) / 60;
    let today_days = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() as i64).div_euclid(86400))
        .unwrap_or(days);
    if days == today_days {
        format!("{hour:02}:{min:02}")
    } else {
        let (y, m, d) = civil_from_days(days);
        format!("{y:04}-{m:02}-{d:02} {hour:02}:{min:02}")
    }
}

fn read_stream_items_at_db(db_path: &Path, stream_id: &str) -> Vec<Item> {
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        if let Ok(guard) = shared.lock() {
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
            | Item::Task(_)
            | Item::Error(_)
    )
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

fn extract_blob_data_from_properties(props_json: &str) -> Option<Vec<u8>> {
    let val: serde_json::Value = serde_json::from_str(props_json).ok()?;
    if let Some(edn_str) = val.get("_kcats").and_then(|v| v.as_str()) {
        if let Ok(parsed) = kcats::serialize::parse(edn_str.to_string()) {
            for item in parsed {
                if let Some(entries) = extract_assoc_entries(&item) {
                    if let Some(bytes) = entries.get("data").and_then(resolve_bytes_field) {
                        return Some(bytes);
                    }
                }
            }
        }
    }
    let item = kcats_db::json_to_item(&val).ok()?;
    let entries = extract_assoc_entries(&item)?;
    entries.get("data").and_then(resolve_bytes_field)
}

/// Reads the binary `data` payload from a granular `Blob` stream in `db_path`, if available,
/// falling back to content-addressed `Blob` lookup by `sha256` / `blob_<hash>` in `nodes`.
pub fn resolve_blob_bytes(db_path: &Path, entries: &BTreeMap<String, Item>) -> Option<Vec<u8>> {
    if let Some(bytes) = entries.get("data").and_then(resolve_bytes_field) {
        return Some(bytes);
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
        if trimmed.len() >= 12 {
            blob_candidates.push(format!("blob_{}", &trimmed[..12]));
        }
    }
    if let Some(id_str) = entries.get("id").and_then(item_as_str) {
        if let Some(suffix) = id_str.trim().strip_prefix("image_") {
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
            if let Ok(guard) = shared.lock() {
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

/// Fetches a stream's metadata (item #1) and sealed content items from `db_path` (or pipe handle).
pub fn inspect_stream_contents(
    db_path: &Path,
    stream_id: &str,
    cached_meta: Option<Item>,
    explicit_items: Option<Vec<Item>>,
) -> (String, u64, Vec<SubstreamEntry>) {
    let items = explicit_items.unwrap_or_else(|| read_stream_items_at_db(db_path, stream_id));

    let short_fallback = format!("Stream {}", truncate_str(stream_id, 10));

    let (title, start_idx) = if let Some(first) = items.first() {
        if is_metadata_header(first) {
            let t = extract_meta_title(first).unwrap_or_else(|| short_fallback.clone());
            (t, 1usize)
        } else {
            let t = cached_meta
                .as_ref()
                .filter(|m| is_metadata_header(m))
                .and_then(extract_meta_title)
                .unwrap_or_else(|| short_fallback.clone());
            (t, 0usize)
        }
    } else {
        let t = cached_meta
            .as_ref()
            .and_then(extract_meta_title)
            .unwrap_or(short_fallback);
        (t, 0usize)
    };

    let mut total_bytes = 0u64;
    let mut subs = Vec::new();

    for it in items.iter().skip(start_idx) {
        if let Some(se) = extract_assoc_entries(it) {
            let sid = se
                .get("blob_stream_id")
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
            total_bytes += sz;
            let reshare = se.get("reshare?").map(item_as_bool).unwrap_or(true);
            let inc_key = se.get("include_key?").map(item_as_bool).unwrap_or(reshare);
            let preview_bytes = resolve_blob_bytes(db_path, &se);
            subs.push(SubstreamEntry {
                stream_id: sid,
                title: item_title,
                author,
                size_bytes: sz,
                reshare_allowed: reshare,
                include_key: inc_key,
                preview_bytes,
            });
        } else {
            let emitted = it.emit();
            let sz = emitted.len() as u64;
            total_bytes += sz;
            subs.push(SubstreamEntry {
                stream_id: String::new(),
                title: emitted,
                author: "You".to_string(),
                size_bytes: sz,
                reshare_allowed: true,
                include_key: true,
                preview_bytes: None,
            });
        }
    }

    (title, total_bytes, subs)
}

/// Classifies the semantic type badge & short summary for the thin horizontal Stack Strip.
pub fn summarize_stack_item(
    db_path: &Path,
    index: u32,
    item: &Item,
    handoff_labels: &HashMap<usize, String>,
) -> StackPill {
    let can_send_to_weave = !is_non_stream_pipe(item);

    let (type_name, summary, is_container, is_append_only) = match item {
        Item::Nothing => ("List".to_string(), "0 items".to_string(), true, false),
        Item::Program(p) => {
            let s = Item::Program(p.clone()).emit();
            let short = truncate_str(&s, 26);
            ("Program".to_string(), short, false, false)
        }
        Item::StreamIn(s) => {
            let label = s
                .metadata()
                .and_then(|m| extract_meta_title(&m))
                .unwrap_or_else(|| truncate_str(&s.stream_id, 14));
            ("Stream".to_string(), truncate_str(&label, 22), true, true)
        }
        Item::StreamOut(s) => {
            let label = s
                .metadata()
                .and_then(|m| extract_meta_title(&m))
                .unwrap_or_else(|| truncate_str(&s.stream_id, 14));
            ("Stream".to_string(), truncate_str(&label, 22), false, true)
        }
        Item::Handoff(h) => {
            let target = handoff_labels
                .get(&h.id)
                .cloned()
                .unwrap_or_else(|| "channel".to_string());
            ("Pipe".to_string(), truncate_str(&target, 20), true, true)
        }
        Item::Watch(w) => (
            "Pipe".to_string(),
            format!("platform/{}", w.topic),
            false,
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
                false,
                true,
            )
        }
        Item::Time => ("Pipe".to_string(), "timestamps".to_string(), false, true),
        Item::Timer(_) => ("Pipe".to_string(), "timer".to_string(), false, true),
        Item::Int(n) => ("Number".to_string(), n.to_string(), false, false),
        Item::Float(f) => ("Number".to_string(), format!("{f}"), false, false),
        Item::String(s) => (
            "Text".to_string(),
            format!("\"{}\"", truncate_str(s, 18)),
            false,
            false,
        ),
        Item::Word(w) if w.data.as_str() == "✅" => {
            ("Bool".to_string(), "true".to_string(), false, false)
        }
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
                    let (resolved_title, _, _) =
                        inspect_stream_contents(db_path, &sid, None, None);
                    (
                        "Stream".to_string(),
                        truncate_str(&resolved_title, 22),
                        false,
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
                        false,
                    )
                } else {
                    let title = entries
                        .get("title")
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .and_then(item_as_str)
                        .unwrap_or_else(|| format!("{} fields", entries.len()));
                    (
                        capitalize_first(&raw_t),
                        truncate_str(&title, 22),
                        false,
                        false,
                    )
                }
            } else if let Item::List(l) = other {
                (
                    "List".to_string(),
                    format!("{} item{}", l.len(), if l.len() == 1 { "" } else { "s" }),
                    true,
                    false,
                )
            } else {
                (
                    "Item".to_string(),
                    truncate_str(&other.emit(), 20),
                    false,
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
    pub next_handle_seq: &'a mut u64,
    pub stack_items: &'a [Item],
    pub handoff_labels: &'a HashMap<usize, String>,
    pub local_identities: &'a [String],
    pub author_names: &'a HashMap<String, String>,
    pub intro_statuses: &'a HashMap<String, String>,
}

impl<'a> ArenaBuilder<'a> {
    pub fn build_tree(&mut self, item: &Item, register_handles: bool) -> UiTree {
        let root = self.build_node(item, register_handles);
        UiTree {
            root,
            nodes: std::mem::take(&mut self.nodes),
        }
    }

    fn alloc(&mut self, kind: UiKind, raw_item: Option<&Item>) -> u32 {
        let id = self.nodes.len() as u32;
        // Never clone local/ephemeral pipes (especially `Item::Task`) into `handle_registry`,
        // so dropping a Task pill off the stack drops its sole `Arc` and halts it immediately!
        let safe_raw = raw_item.filter(|it| !is_non_stream_pipe(it));
        let (handle, on_stack, sealed_in_tos) = if let Some(it) = safe_raw {
            let h = format!("h_{}", *self.next_handle_seq);
            *self.next_handle_seq += 1;
            self.handle_registry.insert(h.clone(), it.clone());
            let on_st = self.is_item_on_stack(it);
            let sealed = self.is_sealed_in_tos_stream(it);
            (Some(h), on_st, sealed)
        } else {
            (None, false, false)
        };

        self.nodes.push(UiNode {
            id,
            kind,
            item_handle: handle,
            on_stack,
            sealed_in_tos_stream: sealed_in_tos,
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
            Item::StreamOut(s) => s.read_items(),
            _ => return false,
        };
        sealed_items
            .iter()
            .any(|existing| Self::items_match_domain_identity(existing, target))
    }

    pub fn build_node(&mut self, item: &Item, register_handle: bool) -> u32 {
        let raw_opt = if register_handle { Some(item) } else { None };

        match item {
            Item::String(s) => self.alloc(
                UiKind::Text {
                    value: (**s).clone(),
                    monospace: false,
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
            Item::Word(w) if w.data.as_str() == "✅" => {
                self.alloc(UiKind::Bool { value: true }, raw_opt)
            }
            Item::Nothing => self.alloc(
                UiKind::CollectionView {
                    default_mode: CollectionMode::List,
                    supports_table: false,
                    table_columns: Vec::new(),
                    items: Vec::new(),
                },
                raw_opt,
            ),
            Item::Program(p) => {
                let code = Item::Program(p.clone()).emit();
                self.alloc(UiKind::Program { code }, raw_opt)
            }
            Item::StreamIn(s) => {
                let (title, total_bytes, substreams) = inspect_stream_contents(
                    self.db_path,
                    &s.stream_id,
                    s.metadata(),
                    Some(s.read_items()),
                );
                self.alloc(
                    UiKind::StreamView {
                        stream_id: s.stream_id.clone(),
                        title,
                        total_bytes,
                        substreams,
                    },
                    raw_opt,
                )
            }
            Item::StreamOut(s) => {
                let (title, total_bytes, substreams) = inspect_stream_contents(
                    self.db_path,
                    &s.stream_id,
                    s.metadata(),
                    Some(s.read_items()),
                );
                self.alloc(
                    UiKind::StreamView {
                        stream_id: s.stream_id.clone(),
                        title,
                        total_bytes,
                        substreams,
                    },
                    raw_opt,
                )
            }
            Item::Watch(w) => self.alloc(
                UiKind::PipeView {
                    label: format!("platform/{}", w.topic),
                    direction: "in".to_string(),
                    hint: "Take (📤) yields OS snapshot; subsequent takes await changes."
                        .to_string(),
                },
                None,
            ),
            Item::Task(t) => {
                let st = t.status_str();
                let err_suffix = t
                    .last_error
                    .lock()
                    .ok()
                    .and_then(|g| g.as_ref().map(|e| format!(" · Error: {}", e.emit())))
                    .unwrap_or_default();
                self.alloc(
                    UiKind::PipeView {
                        label: format!("Task #{} ({st}) · {}", t.id, t.label),
                        direction: "in".to_string(),
                        hint: format!(
                            "Take (📤) awaits finished Environment; dropping (🗑️) or `halt` aborts immediately.{err_suffix}"
                        ),
                    },
                    None,
                )
            }
            Item::Handoff(h) => {
                let target = self
                    .handoff_labels
                    .get(&h.id)
                    .cloned()
                    .unwrap_or_else(|| "Channel Pipe".to_string());
                self.alloc(
                    UiKind::PipeView {
                        label: target.clone(),
                        direction: "out".to_string(),
                        hint: format!(
                            "Put (📮) a value on ToS into this Pipe beneath it to send to {target}."
                        ),
                    },
                    None,
                )
            }
            other => {
                if let Some(entries) = extract_assoc_entries(other) {
                    return self.build_assoc_node(other, &entries, register_handle);
                }
                if let Item::List(list) = other {
                    return self.build_collection_node(other, list, register_handle);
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

    fn build_assoc_node(
        &mut self,
        raw_item: &Item,
        entries: &BTreeMap<String, Item>,
        register_handle: bool,
    ) -> u32 {
        let raw_opt = if register_handle { Some(raw_item) } else { None };
        let type_tag = entries
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();

        match type_tag.as_str() {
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
                    .unwrap_or_else(|| format!("{ms}"));
                return self.alloc(
                    UiKind::Timestamp {
                        epoch_ms: ms,
                        display: disp,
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
                let reshare_allowed = entries
                    .get("reshare?")
                    .map(item_as_bool)
                    .unwrap_or(true);
                let preview_bytes = resolve_blob_bytes(self.db_path, entries);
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
            "audio" | "voice" => {
                let sid = entries
                    .get("stream_id")
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                let title = entries
                    .get("title")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Voice Note".to_string());
                let dur = entries
                    .get("duration_secs")
                    .and_then(item_as_i64)
                    .map(|n| n as u32);
                return self.alloc(
                    UiKind::Audio {
                        stream_id: sid,
                        title,
                        duration_secs: dur,
                    },
                    Some(raw_item),
                );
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
            "introductioninvite" => {
                let invite_id = entries
                    .get("invite_id")
                    .or_else(|| entries.get("id"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let introducer_address = entries
                    .get("introducer_address")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let introducer_name = entries
                    .get("introducer_name")
                    .and_then(item_as_str)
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
                    .unwrap_or_else(|| {
                        format!(
                            "Peer {}",
                            &subject_address[..8.min(subject_address.len())]
                        )
                    });
                let status = self
                    .intro_statuses
                    .get(&invite_id)
                    .cloned()
                    .or_else(|| entries.get("status").and_then(item_as_str))
                    .unwrap_or_else(|| "pending".to_string());
                return self.alloc(
                    UiKind::IntroInvite {
                        invite_id,
                        introducer_address,
                        introducer_name,
                        subject_address,
                        subject_display_name,
                        status,
                    },
                    Some(raw_item),
                );
            }
            "stream" => {
                // Serialized stream reference (`[[type Stream] [id <32-byte Bytes>]]`):
                // Fetch metadata (item #1) and items dynamically from local `GraphStore`!
                let sid = entries
                    .get("id")
                    .and_then(resolve_stream_id_field)
                    .unwrap_or_default();
                let (title, total_bytes, substreams) =
                    inspect_stream_contents(self.db_path, &sid, None, None);
                return self.alloc(
                    UiKind::StreamView {
                        stream_id: sid,
                        title,
                        total_bytes,
                        substreams,
                    },
                    Some(raw_item),
                );
            }
            "message" | "chatmessage" => {
                let author_id = entries
                    .get("author_id")
                    .or_else(|| entries.get("author"))
                    .or_else(|| entries.get("sender"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let is_own = !author_id.is_empty()
                    && self
                        .local_identities
                        .iter()
                        .any(|id| !id.is_empty() && id == &author_id);
                let author_name = if author_id == "anon" {
                    "Anonymous".to_string()
                } else if let Some(resolved) = self
                    .author_names
                    .get(&author_id)
                    .filter(|s| !s.trim().is_empty())
                {
                    resolved.clone()
                } else {
                    entries
                        .get("author_name")
                        .or_else(|| entries.get("author"))
                        .or_else(|| entries.get("sender"))
                        .and_then(item_as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| truncate_str(&author_id, 12))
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
                let content_node = match entries
                    .get("content")
                    .or_else(|| entries.get("payload"))
                    .or_else(|| entries.get("text"))
                {
                    Some(c_item) => self.build_node(c_item, true),
                    None => self.alloc(
                        UiKind::Text {
                            value: String::new(),
                            monospace: false,
                        },
                        None,
                    ),
                };
                return self.alloc(
                    UiKind::Message {
                        author_id,
                        author_name,
                        is_own,
                        sent_at_ms,
                        sent_at_display,
                        content_node,
                    },
                    raw_opt,
                );
            }
            _ => {}
        }

        // Smart Structural AssociationCard:
        let type_label = entries
            .get("type")
            .and_then(item_as_str)
            .map(|s| capitalize_first(&s));
        let title = entries
            .get("name")
            .filter(|v| item_as_str(v).as_deref() != Some(""))
            .or_else(|| entries.get("title"))
            .and_then(item_as_str);
        let description = entries
            .get("description")
            .or_else(|| entries.get("note"))
            .and_then(item_as_str);

        let mut media_node: Option<u32> = None;
        let mut metric_node: Option<u32> = None;
        let mut fields: Vec<UiField> = Vec::new();

        for (k, v) in entries.iter() {
            if matches!(
                k.as_str(),
                "type"
                    | "id"
                    | "name"
                    | "title"
                    | "description"
                    | "note"
                    | "blob_stream_id"
                    | "blob_key"
                    | "blob_pubkey"
                    | "contact_stream_id"
                    | "contact_key"
                    | "contact_pubkey"
            ) {
                continue;
            }
            if k == "price" && metric_node.is_none() {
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

            let child_id = self.build_node(v, false);
            let child_kind = &self.nodes[child_id as usize].kind;
            match child_kind {
                UiKind::Image { .. } | UiKind::Video { .. } | UiKind::Audio { .. }
                    if media_node.is_none() =>
                {
                    media_node = Some(child_id);
                }
                UiKind::Money { .. } | UiKind::Timestamp { .. } if metric_node.is_none() => {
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

    fn build_collection_node(
        &mut self,
        raw_item: &Item,
        list: &kcats::types::container::List,
        register_handle: bool,
    ) -> u32 {
        let mut child_ids = Vec::with_capacity(list.len());
        let mut all_images = !list.is_empty();
        let mut all_cards = !list.is_empty();
        let mut shared_cols: Vec<String> = Vec::new();

        for (idx, elem) in list.iter().enumerate() {
            if let Some(entries) = extract_assoc_entries(elem) {
                if idx == 0 {
                    shared_cols = entries
                        .keys()
                        .filter(|k| !matches!(k.as_str(), "type" | "id" | "photo" | "image"))
                        .cloned()
                        .collect();
                } else {
                    shared_cols.retain(|col| entries.contains_key(col));
                }
            } else {
                all_cards = false;
            }

            let cid = self.build_node(elem, true);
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
        let supports_table = all_cards && list.len() >= 2 && !shared_cols.is_empty();

        self.alloc(
            UiKind::CollectionView {
                default_mode,
                supports_table,
                table_columns: if supports_table {
                    shared_cols
                } else {
                    Vec::new()
                },
                items: child_ids,
            },
            if register_handle { Some(raw_item) } else { None },
        )
    }
}

/// Real `[spec]`-driven word suggestion matcher over `Environment.dictionary`!
pub fn suggest_words_from_specs(env: &Environment, weave_id: &str) -> Vec<SuggestedWord> {
    let stack_vec: Vec<Item> = env.stack.to_list().iter().cloned().collect();
    let mut out: Vec<SuggestedWord> = Vec::new();

    let candidate_words = [
        "▶️",
        "launch",
        "halt",
        "📮",
        "introduce",
        "checkout",
        "new-stream",
        "new-weave",
        "🔀",
        "🗑️",
        "👥",
        "pair",
        "photos",
        "contacts",
        "identity",
        "schemas",
        "peers",
        "jobs",
    ];

    for w_str in candidate_words {
        let Ok(w) = Word::try_derive(w_str) else {
            continue;
        };
        let Some(entry) = env.dictionary.get_entry(&w) else {
            continue;
        };
        let Some((in_spec, _out_spec)) = &entry.spec else {
            continue;
        };
        if in_spec.len() > stack_vec.len() {
            continue;
        }
        let matches = in_spec
            .iter()
            .enumerate()
            .all(|(idx, spec_el)| check_type(&stack_vec[idx], &spec_el.elemtype));
        if !matches {
            continue;
        }

        if matches!(w_str, "▶️" | "launch") {
            let is_quotation = match stack_vec.first() {
                Some(Item::Program(_)) => true,
                Some(Item::List(l)) => !l.is_empty() && extract_assoc_entries(&stack_vec[0]).is_none(),
                _ => false,
            };
            if !is_quotation {
                continue;
            }
        }

        if w_str == "halt" && !matches!(stack_vec.first(), Some(Item::Task(_))) {
            continue;
        }

        if w_str == "📮" {
            let nos = &stack_vec[1];
            let valid_container = matches!(
                nos,
                Item::Nothing | Item::List(_) | Item::StreamIn(_) | Item::Handoff(_)
            ) && extract_assoc_entries(nos).is_none();
            if !valid_container {
                continue;
            }
            // Non-stream pipes cannot be put into streams or weave pipes
            if matches!(nos, Item::StreamIn(_) | Item::Handoff(_))
                && is_non_stream_pipe(&stack_vec[0])
            {
                continue;
            }
        }

        if w_str == "checkout" {
            if weave_id != "shoes" {
                continue;
            }
            // Must be an actual non-empty List of items on ToS (not an association or Program)
            let is_plain_list = match stack_vec.first() {
                Some(Item::List(l)) => !l.is_empty() && extract_assoc_entries(&stack_vec[0]).is_none(),
                _ => false,
            };
            if !is_plain_list {
                continue;
            }
        }

        if w_str == "new-stream" {
            // Surface `new-stream` when ToS is a stream title String or a metadata Association
            let looks_like_meta = match stack_vec.first() {
                Some(Item::String(s)) => !s.trim().is_empty(),
                Some(other) => extract_assoc_entries(other)
                    .map(|e| {
                        let t = e
                            .get("type")
                            .and_then(item_as_str)
                            .unwrap_or_default()
                            .to_lowercase();
                        (t.is_empty() || t == "streammeta" || t == "metadata")
                            && e.contains_key("title")
                    })
                    .unwrap_or(false),
                None => false,
            };
            if !looks_like_meta {
                continue;
            }
        }

        if w_str == "new-weave" {
            let looks_like_weave_spec = stack_vec
                .first()
                .and_then(extract_assoc_entries)
                .map(|e| e.contains_key("title") && e.contains_key("program"))
                .unwrap_or(false);
            if !looks_like_weave_spec {
                continue;
            }
        }

        if w_str == "introduce" {
            let is_intro_party = |it: &Item| -> bool {
                extract_assoc_entries(it)
                    .map(|e| {
                        let t = e
                            .get("type")
                            .and_then(item_as_str)
                            .unwrap_or_default()
                            .to_lowercase();
                        t == "subverseidentity"
                            || t == "person"
                            || (e.contains_key("address") && e.contains_key("display_name"))
                    })
                    .unwrap_or(false)
            };
            if stack_vec.len() < 2
                || !is_intro_party(&stack_vec[0])
                || !is_intro_party(&stack_vec[1])
            {
                continue;
            }
        }

        if matches!(w_str, "photos" | "contacts" | "identity" | "schemas" | "peers" | "jobs")
            && weave_id != "workspace"
        {
            continue;
        }

        let is_primary = matches!(
            w_str,
            "▶️" | "halt" | "📮" | "introduce" | "checkout" | "new-stream" | "new-weave"
        ) || (w_str == "photos" && stack_vec.is_empty());

        out.push(SuggestedWord {
            word: w_str.to_string(),
            label: match w_str {
                "📮" => "📮 put".to_string(),
                "🔀" => "🔀 swap".to_string(),
                "▶️" => "▶️ run".to_string(),
                other => other.to_string(),
            },
            doc: entry.doc.clone(),
            is_primary,
            is_peer_word: w_str == "checkout",
        });
    }

    // Surface `🔳` (empty list literal) in workspace or when stack has items without an empty/mutable list container yet
    let has_list_container = stack_vec.iter().take(2).any(|it| {
        matches!(it, Item::Nothing)
            || (matches!(it, Item::List(_)) && extract_assoc_entries(it).is_none())
    });
    if weave_id == "workspace" || (!stack_vec.is_empty() && !has_list_container) {
        out.push(SuggestedWord {
            word: "🔳".to_string(),
            label: "🔳".to_string(),
            doc: Some("Push empty mutable list onto ToS".to_string()),
            is_primary: false,
            is_peer_word: false,
        });
    }

    out
}

fn truncate_str(s: &str, max_chars: usize) -> String {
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
