pub mod flights;
pub mod gutenberg;
pub mod maps;
pub mod wikidata;
pub mod wikipedia;

pub use flights::{
    parse_flight_code, parse_tracker_config, parse_user_text_command, FlightChange,
    FlightSnapshot, FlightTrackerConfig, NormalizedFlight, PersistedFlightsState, TrackPoint,
    UserFlightCommand, AXIOM_FLIGHT_POLL_ONCE, AXIOM_FLIGHT_TRACKER_START,
};
pub use gutenberg::{
    open_gutenberg_records_pipe, parse_gutenberg_config, GutenbergConfig, AXIOM_GUTENBERG_RECORDS,
};
pub use maps::{
    format_tile_url, parse_map_bridge_config, read_mbtiles_tile, resolve_demanded_prefixes,
    spawn_map_bridge_worker, MapBridgeConfig, AXIOM_MAP_BRIDGE_START, AXIOM_MAP_CELL_META,
    AXIOM_MAP_RESOLVE_DEMAND, DEFAULT_BRIDGE_REVALIDATE_DAYS, DEFAULT_MAP_BRIDGE_USER_AGENT,
    DEFAULT_OSM_MAX_RPS, DEFAULT_OSM_TILE_URL,
};
pub use wikidata::{
    open_wikidata_records_pipe, parse_wikidata_config, WikidataConfig, AXIOM_WIKIDATA_RECORDS,
};
pub use wikipedia::{
    convert_wiki_page, encode_wiki_link_target, exact_bucket_for_norm, normalize_wiki_title,
    parse_wikipedia_config, prepare_wikipedia_dataset, search_shard_for_prefix, WikipediaConfig,
    AXIOM_WIKIPEDIA_CLEANUP, AXIOM_WIKIPEDIA_PREPARE,
};

use kcats::axiom::Builtin;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::Emit;
use kcats::types::container::associative as assoc;
use kcats::types::container::environment::Environment;
use kcats::types::container::error::Error as KcatsError;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::List;
use kcats::types::Item;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

pub const CONNECTORS_MODULE_SRC: &str = include_str!("connectors.kcats");

pub static CONNECTORS_AXIOMS: &[(&'static str, &'static Builtin)] = &[
    ("wikidata-records", &wikidata::AXIOM_WIKIDATA_RECORDS),
    ("gutenberg-records", &gutenberg::AXIOM_GUTENBERG_RECORDS),
    ("wikipedia-prepare", &wikipedia::AXIOM_WIKIPEDIA_PREPARE),
    ("wikipedia-cleanup", &wikipedia::AXIOM_WIKIPEDIA_CLEANUP),
    ("flight-tracker-start", &flights::AXIOM_FLIGHT_TRACKER_START),
    ("flight-poll-once", &flights::AXIOM_FLIGHT_POLL_ONCE),
    ("map-cell-meta", &maps::AXIOM_MAP_CELL_META),
    ("map-bridge-start", &maps::AXIOM_MAP_BRIDGE_START),
    ("map-resolve-demand", &maps::AXIOM_MAP_RESOLVE_DEMAND),
];

/// Registers `wikidata-records`, `gutenberg-records`, and the `connectors.kcats` publishing
/// and Weave builder library words on a `SubverseNode`.
pub fn register_connectors_module(node: &subverse_core::SubverseNode) -> Result<(), String> {
    node.register_module(CONNECTORS_MODULE_SRC, CONNECTORS_AXIOMS)
}

pub(crate) fn normalize_tokens(text: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in text.split(|c: char| !c.is_ascii_alphanumeric()) {
        let lower = raw.to_ascii_lowercase();
        if lower.len() >= 2 && seen.insert(lower.clone()) {
            out.push(lower);
        }
    }
    out
}

pub(crate) fn prefix_shard_key(two_ascii: &[u8; 2], prefix_shards: usize) -> String {
    let digest = Sha256::digest(two_ascii);
    format!("prefix_{}", (digest[0] as usize) % prefix_shards.max(1))
}

pub(crate) fn key_item_from_str(k: &str) -> assoc::KeyItem {
    assoc::KeyItem::try_derive(k).unwrap_or_else(|_| assoc::KeyItem::String(k.to_string()))
}

pub(crate) fn build_edge_record(
    src: &str,
    rel: &str,
    dst: &str,
    extra: Vec<(String, Item)>,
) -> Item {
    let digest = Sha256::digest(format!("{src}|{rel}|{dst}").as_bytes());
    let edge_id = format!("e_{}", hex::encode(&digest[..16]));
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("edge_id"), edge_id.fit()),
        (fit!("source"), src.to_string().fit()),
        (fit!("relation"), rel.to_string().fit()),
        (fit!("target"), dst.to_string().fit()),
    ];
    for (k, v) in extra {
        pairs.push((key_item_from_str(&k), v));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn item_as_str(item: &Item) -> Option<String> {
    match item {
        Item::String(s) => Some(s.as_str().to_string()),
        Item::Word(w) => Some(w.data.to_string()),
        _ => None,
    }
}

pub(crate) fn item_as_usize(item: &Item) -> Option<usize> {
    match item {
        Item::Int(n) if *n >= 0 => Some(*n as usize),
        _ => None,
    }
}

fn key_to_string(k: &assoc::KeyItem) -> String {
    match k {
        assoc::KeyItem::Word(w) => w.data.to_string(),
        assoc::KeyItem::String(s) => s.clone(),
        assoc::KeyItem::Int(i) => i.to_string(),
        assoc::KeyItem::Char(c) => c.to_string(),
        other => Item::derive(other.clone()).emit(),
    }
}

fn item_as_key(item: &Item) -> Option<String> {
    match item {
        Item::Word(w) if !w.quoted => Some(w.data.to_string()),
        Item::String(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

pub(crate) fn extract_assoc_entries(item: &Item) -> Option<BTreeMap<String, Item>> {
    match item {
        Item::Assoc(a) => {
            let mut out = BTreeMap::new();
            for (k, v) in a.iter() {
                out.insert(key_to_string(k), v.clone());
            }
            Some(out)
        }
        Item::List(l) if !l.is_empty() => extract_assoc_entries_from_list(l),
        Item::Program(p) => {
            let l = List::derive((**p).clone());
            if l.is_empty() {
                None
            } else {
                extract_assoc_entries_from_list(&l)
            }
        }
        _ => None,
    }
}

fn extract_assoc_entries_from_list(l: &List) -> Option<BTreeMap<String, Item>> {
    let mut out = BTreeMap::new();
    for elem in l.iter() {
        match elem {
            Item::List(p) if p.len() == 2 => {
                let k = item_as_key(&p[0])?;
                if out.contains_key(&k) {
                    return None;
                }
                out.insert(k, p[1].clone());
            }
            Item::Program(p) => {
                let pl = List::derive((**p).clone());
                if pl.len() != 2 {
                    return None;
                }
                let k = item_as_key(&pl[0])?;
                if out.contains_key(&k) {
                    return None;
                }
                out.insert(k, pl[1].clone());
            }
            _ => return None,
        }
    }
    Some(out)
}

pub(crate) fn make_bounded_handoff(cap: usize) -> (flume::Sender<Item>, Handoff<Item>) {
    let (id_alloc, _) = Handoff::<Item>::unbounded_sink();
    let (tx, rx) = flume::bounded(cap);
    (
        tx,
        Handoff {
            receiver: Some(rx),
            sender: None,
            bidirectional: false,
            id: id_alloc.id,
        },
    )
}

pub(crate) fn wrap_shard_record(shard: &str, record: Item) -> Item {
    assoc::Association::derive_iter([
        (fit!("shard"), shard.to_string().fit()),
        (fit!("record"), record),
    ])
    .fit()
}

pub(crate) fn axiom_record_err(
    env: &mut Environment,
    op: &'static str,
    restored_bottom_to_top: Vec<Item>,
    msg: &str,
) {
    for it in restored_bottom_to_top {
        env.stack.push_front(it);
    }
    let items: [Item; 2] = [fit!("subverse"), op.to_string().fit()];
    let asked: List = List::derive_iter(items);
    env.stack
        .push_front(KcatsError::create(asked, msg, Option::<Item>::None).fit());
}
