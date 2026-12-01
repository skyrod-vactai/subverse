use crate::ui_model::*;
use kcats::derivation::*;
use kcats::serialize::Emit;
use kcats::types::container::associative::KeyItem;
use kcats::types::container::environment::{check_type, Environment};
use kcats::types::{Item, Word};
use std::collections::{BTreeMap, HashMap};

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

/// Classifies the semantic type badge & short summary for the thin horizontal Stack Strip.
pub fn summarize_stack_item(index: u32, item: &Item) -> StackPill {
    let (type_name, summary, is_container, is_append_only) = match item {
        Item::Nothing => ("List".to_string(), "0 items".to_string(), true, false),
        Item::Program(p) => {
            let s = Item::Program(p.clone()).emit();
            let short = truncate_str(&s, 26);
            ("Program".to_string(), short, false, false)
        }
        Item::StreamIn(s) => (
            "Stream".to_string(),
            truncate_str(&s.stream_id, 16),
            true,
            true,
        ),
        Item::StreamOut(s) => (
            "Stream".to_string(),
            truncate_str(&s.stream_id, 16),
            false,
            true,
        ),
        Item::Handoff(_) => ("Pipe".to_string(), "channel".to_string(), true, true),
        Item::Watch(w) => ("Pipe".to_string(), w.topic.to_string(), false, true),
        Item::Time => ("Pipe".to_string(), "timestamps".to_string(), false, true),
        Item::Timer(_) => ("Pipe".to_string(), "timer".to_string(), false, true),
        Item::Int(n) => ("Number".to_string(), n.to_string(), false, false),
        Item::Float(f) => ("Number".to_string(), format!("{f}"), false, false),
        Item::String(s) => ("Text".to_string(), format!("\"{}\"", truncate_str(s, 18)), false, false),
        Item::Word(w) if w.data.as_str() == "✅" => ("Bool".to_string(), "true".to_string(), false, false),
        other => {
            if let Some(entries) = extract_assoc_entries(other) {
                let raw_t = entries
                    .get("type")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Assoc".to_string());
                let title = entries
                    .get("title")
                    .or_else(|| entries.get("name"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| format!("{} fields", entries.len()));
                let is_stream = raw_t.eq_ignore_ascii_case("stream");
                let is_pipe = raw_t.eq_ignore_ascii_case("pipe");
                (
                    capitalize_first(&raw_t),
                    truncate_str(&title, 22),
                    is_stream || is_pipe,
                    is_stream || is_pipe,
                )
            } else if let Item::List(l) = other {
                (
                    "List".to_string(),
                    format!("{} item{}", l.len(), if l.len() == 1 { "" } else { "s" }),
                    true,
                    false,
                )
            } else {
                ("Item".to_string(), truncate_str(&other.emit(), 20), false, false)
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
    }
}

pub struct ArenaBuilder<'a> {
    pub nodes: Vec<UiNode>,
    pub handle_registry: &'a mut HashMap<String, Item>,
    pub next_handle_seq: &'a mut u64,
    pub stack_items: &'a [Item],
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
        let (handle, on_stack, sealed_in_tos) = if let Some(it) = raw_item {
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

    fn is_item_on_stack(&self, target: &Item) -> bool {
        if self.stack_items.iter().any(|x| x == target) {
            return true;
        }
        // Check if ToS is a mutable List containing target
        if let Some(Item::List(tos_list)) = self.stack_items.first() {
            if extract_assoc_entries(&self.stack_items[0]).is_none()
                && tos_list.iter().any(|x| x == target)
            {
                return true;
            }
        }
        false
    }

    fn is_sealed_in_tos_stream(&self, target: &Item) -> bool {
        let Some(tos) = self.stack_items.first() else {
            return false;
        };
        let Some(tos_entries) = extract_assoc_entries(tos) else {
            return false;
        };
        let is_stream = tos_entries
            .get("type")
            .and_then(item_as_str)
            .map(|t| t.eq_ignore_ascii_case("stream"))
            .unwrap_or(false);
        if !is_stream {
            return false;
        }
        let Some(target_entries) = extract_assoc_entries(target) else {
            return false;
        };
        let target_sid = target_entries
            .get("stream_id")
            .or_else(|| target_entries.get("substream"))
            .or_else(|| target_entries.get("id"))
            .and_then(item_as_str);
        let Some(tsid) = target_sid else {
            return false;
        };
        if let Some(Item::List(subs)) = tos_entries.get("substreams") {
            for s in subs.iter() {
                if let Some(se) = extract_assoc_entries(s) {
                    if se.get("stream_id").and_then(item_as_str).as_deref() == Some(tsid.as_str()) {
                        return true;
                    }
                }
            }
        }
        false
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
            Item::StreamIn(s) => self.alloc(
                UiKind::StreamView {
                    stream_id: s.stream_id.clone(),
                    title: s.stream_id.clone(),
                    total_bytes: 0,
                    substreams: Vec::new(),
                },
                raw_opt,
            ),
            Item::StreamOut(s) => self.alloc(
                UiKind::StreamView {
                    stream_id: s.stream_id.clone(),
                    title: s.stream_id.clone(),
                    total_bytes: 0,
                    substreams: Vec::new(),
                },
                raw_opt,
            ),
            Item::Watch(w) => self.alloc(
                UiKind::PipeView {
                    label: format!("platform/{}", w.topic),
                    direction: "in".to_string(),
                    hint: "Take (📤) yields OS snapshot; subsequent takes await changes.".to_string(),
                },
                raw_opt,
            ),
            Item::Handoff(_) => self.alloc(
                UiKind::PipeView {
                    label: "Channel Pipe".to_string(),
                    direction: "tunnel".to_string(),
                    hint: "Put (📮) value on ToS into this Pipe beneath it.".to_string(),
                },
                raw_opt,
            ),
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

        // 1. Fixed Native Leaf Primitives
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
                    .get("stream_id")
                    .or_else(|| entries.get("substream"))
                    .or_else(|| entries.get("id"))
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let alt = entries
                    .get("title")
                    .or_else(|| entries.get("alt"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| sid.clone());
                let size_bytes = entries
                    .get("size_bytes")
                    .and_then(item_as_i64)
                    .map(|n| n as u64);
                let author = entries.get("author").and_then(item_as_str);
                let reshare_allowed = entries
                    .get("reshare?")
                    .map(item_as_bool)
                    .unwrap_or(true);
                return self.alloc(
                    UiKind::Image {
                        stream_id: sid,
                        alt,
                        size_bytes,
                        author,
                        reshare_allowed,
                    },
                    Some(raw_item),
                );
            }
            "audio" | "voice" => {
                let sid = entries
                    .get("stream_id")
                    .and_then(item_as_str)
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
                    .and_then(item_as_str)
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
            "stream" => {
                let sid = entries
                    .get("id")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "stream".to_string());
                let title = entries
                    .get("title")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| sid.clone());
                let mut subs = Vec::new();
                let mut total_bytes = 0u64;
                if let Some(Item::List(sub_list)) = entries.get("substreams") {
                    for s in sub_list.iter() {
                        if let Some(se) = extract_assoc_entries(s) {
                            let sz = se
                                .get("size_bytes")
                                .and_then(item_as_i64)
                                .unwrap_or(3_200_000) as u64;
                            total_bytes += sz;
                            let reshare = se.get("reshare?").map(item_as_bool).unwrap_or(true);
                            let inc_key = se
                                .get("include_key?")
                                .map(item_as_bool)
                                .unwrap_or(reshare);
                            subs.push(SubstreamEntry {
                                stream_id: se
                                    .get("stream_id")
                                    .and_then(item_as_str)
                                    .unwrap_or_default(),
                                title: se.get("title").and_then(item_as_str).unwrap_or_default(),
                                author: se.get("author").and_then(item_as_str).unwrap_or_default(),
                                size_bytes: sz,
                                reshare_allowed: reshare,
                                include_key: inc_key,
                            });
                        }
                    }
                }
                return self.alloc(
                    UiKind::StreamView {
                        stream_id: sid,
                        title,
                        total_bytes,
                        substreams: subs,
                    },
                    Some(raw_item),
                );
            }
            "pipe" => {
                let target = entries
                    .get("target")
                    .or_else(|| entries.get("topic"))
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "pipe".to_string());
                return self.alloc(
                    UiKind::PipeView {
                        label: target.clone(),
                        direction: "out".to_string(),
                        hint: format!("Put (📮) a value on ToS into this Pipe beneath it to send to {target}."),
                    },
                    Some(raw_item),
                );
            }
            _ => {}
        }

        // 2. Smart Structural AssociationCard:
        // Hoist Media, Title, Money/Timestamp metric, and Description based on primitive value types!
        let type_label = entries
            .get("type")
            .and_then(item_as_str)
            .map(|s| capitalize_first(&s));
        let title = entries
            .get("name")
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
            if matches!(k.as_str(), "type" | "id" | "name" | "title" | "description" | "note") {
                continue;
            }
            // Auto-promote scalar `price` integer into Money primitive for clean presentation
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

/// Real `[spec]`-driven word suggestion matcher over `Environment.dictionary.lingo`!
pub fn suggest_words_from_specs(env: &Environment, chat_id: &str) -> Vec<SuggestedWord> {
    let stack_vec: Vec<Item> = env.stack.to_list().iter().cloned().collect();
    let mut out: Vec<SuggestedWord> = Vec::new();

    // Curated candidate words whose real `Dictionary` `[spec]`s are verified against `stack_vec`!
    let candidate_words = ["▶️", "📮", "🔀", "🗑️", "👥", "pair"];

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

        // Refine `▶️` & `📮` so generic `item` specs only surface when meaningfully applicable!
        if w_str == "▶️" && !matches!(stack_vec.first(), Some(Item::Program(_))) {
            continue;
        }
        if w_str == "📮" {
            // `📮` spec is `[item receptacle]`: verify NoS (`stack_vec[1]`) is an intentional container
            // (List, Nothing `🔳`, Stream, or Pipe), not a plain String/Bytes!
            let nos = &stack_vec[1];
            let valid_container = matches!(
                nos,
                Item::Nothing | Item::List(_) | Item::StreamIn(_) | Item::Handoff(_)
            ) || extract_assoc_entries(nos)
                .and_then(|e| e.get("type").and_then(item_as_str))
                .map(|t| t.eq_ignore_ascii_case("stream") || t.eq_ignore_ascii_case("pipe"))
                .unwrap_or(false);
            if !valid_container {
                continue;
            }
            // Don't suggest putting a Pipe into a Stream
            let tos_is_pipe = extract_assoc_entries(&stack_vec[0])
                .and_then(|e| e.get("type").and_then(item_as_str))
                .map(|t| t.eq_ignore_ascii_case("pipe"))
                .unwrap_or(false);
            if tos_is_pipe {
                continue;
            }
        }

        let is_primary = matches!(w_str, "▶️" | "📮");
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
            is_peer_word: false,
        });
    }

    // Subverse workspace & peer module words checked against current stack state
    if let Some(Item::List(l)) = stack_vec.first() {
        if extract_assoc_entries(&stack_vec[0]).is_none() && !l.is_empty() {
            out.insert(
                0,
                SuggestedWord {
                    word: "new-stream".to_string(),
                    label: "new-stream".to_string(),
                    doc: Some("Seal ToS list into a new append-only Subverse stream".to_string()),
                    is_primary: true,
                    is_peer_word: false,
                },
            );
        }
    }

    if chat_id == "workspace" {
        out.push(SuggestedWord {
            word: "photos".to_string(),
            label: "photos".to_string(),
            doc: Some("Load local photo sub-streams onto stack".to_string()),
            is_primary: stack_vec.is_empty(),
            is_peer_word: false,
        });
        out.push(SuggestedWord {
            word: "🔳".to_string(),
            label: "🔳".to_string(),
            doc: Some("Push empty mutable list onto ToS".to_string()),
            is_primary: false,
            is_peer_word: false,
        });
    } else if chat_id == "shoes" {
        let has_products = stack_vec.iter().any(|it| {
            extract_assoc_entries(it)
                .and_then(|e| e.get("type").and_then(item_as_str))
                .map(|t| t.eq_ignore_ascii_case("product"))
                .unwrap_or(false)
        });
        if has_products {
            out.insert(
                0,
                SuggestedWord {
                    word: "checkout".to_string(),
                    label: "checkout".to_string(),
                    doc: Some("Request Lightning invoice for selected shoes".to_string()),
                    is_primary: true,
                    is_peer_word: true,
                },
            );
        }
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
