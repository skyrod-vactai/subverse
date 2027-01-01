//! OpenStreetMap (`256×256` Web Mercator PNG) / `.mbtiles` Bridge connector & `Δz = 2` QuadKey
//! spatial stream materializer (`🗺️ Map Tiles` persona).

use crate::{
    axiom_record_err, extract_assoc_entries, item_as_str, item_as_usize, key_item_from_str,
    make_bounded_handoff,
};
use kcats::axiom::{self, Builtin};
use kcats::derivation::*;
use kcats::types::container::associative as assoc;
use kcats::types::container::environment::Environment;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::List;
use kcats::types::{Item, StepResult};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_core::maps::{
    cell_ancestor_prefixes, cell_child_prefixes, cell_stream_key, cell_stream_title,
    cell_zoom_tiers, derive_map_cell_stream_cap_item, is_valid_cell_prefix, MAX_MAP_ZOOM,
};

pub const DEFAULT_OSM_TILE_URL: &str = "https://tile.openstreetmap.org/{z}/{x}/{y}.png";
pub const DEFAULT_MAP_BRIDGE_USER_AGENT: &str =
    "SubverseMapBridge/0.1 (+https://skyrod.me/subverse; P2P spatial tile cache)";
pub const DEFAULT_OSM_MAX_RPS: f64 = 8.0;
pub const DEFAULT_BRIDGE_BURST_TILES: f64 = 40.0;
pub const DEFAULT_BRIDGE_CONCURRENCY: usize = 6;
pub const MAX_QUEUED_CELL_FETCHES: usize = 16;
pub const DEFAULT_BRIDGE_REVALIDATE_DAYS: u64 = 60;

#[derive(Debug, Clone)]
pub struct MapBridgeConfig {
    pub tile_url: String,
    pub user_agent: String,
    pub mbtiles_path: Option<PathBuf>,
    pub rps: f64,
    pub revalidate_days: u64,
}

impl Default for MapBridgeConfig {
    fn default() -> Self {
        Self {
            tile_url: std::env::var("SUBVERSE_MAP_TILE_URL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| DEFAULT_OSM_TILE_URL.to_string()),
            user_agent: std::env::var("SUBVERSE_MAP_USER_AGENT")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| DEFAULT_MAP_BRIDGE_USER_AGENT.to_string()),
            mbtiles_path: std::env::var("SUBVERSE_MAP_MBTILES")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .map(PathBuf::from),
            rps: DEFAULT_OSM_MAX_RPS,
            revalidate_days: DEFAULT_BRIDGE_REVALIDATE_DAYS,
        }
    }
}

fn item_as_f64(item: &Item) -> Option<f64> {
    match item {
        Item::Float(f) => Some(*f),
        Item::Int(i) => Some(*i as f64),
        Item::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
}

fn item_as_i64(item: &Item) -> Option<i64> {
    match item {
        Item::Int(i) => Some(*i),
        Item::Float(f) => Some(*f as i64),
        Item::String(s) => s.trim().parse::<i64>().ok(),
        _ => None,
    }
}

pub fn parse_map_bridge_config(opts_item: &Item) -> MapBridgeConfig {
    let mut cfg = MapBridgeConfig::default();
    let Some(entries) = extract_assoc_entries(opts_item) else {
        return cfg;
    };
    if let Some(url) = entries
        .get("tile-url")
        .or_else(|| entries.get("tile_url"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.tile_url = url;
    }
    if let Some(ua) = entries
        .get("user-agent")
        .or_else(|| entries.get("user_agent"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.user_agent = ua;
    }
    if let Some(mb) = entries
        .get("mbtiles-path")
        .or_else(|| entries.get("mbtiles_path"))
        .or_else(|| entries.get("mbtiles"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.mbtiles_path = Some(PathBuf::from(mb));
    }
    if let Some(rps) = entries.get("rps").and_then(item_as_f64) {
        if rps.is_finite() && rps > 0.0 {
            cfg.rps = rps.clamp(0.1, 500.0);
        }
    }
    if let Some(days) = entries
        .get("revalidate-days")
        .or_else(|| entries.get("revalidate_days"))
        .and_then(item_as_usize)
    {
        cfg.revalidate_days = days as u64;
    }
    cfg
}

/// Formats a slippy tile URL template (`{z}`, `{x}`, `{y}`, `{-y}`, `{s}`).
pub fn format_tile_url(template: &str, z: u8, x: u32, y: u32) -> String {
    let zc = z.min(MAX_MAP_ZOOM);
    let tms_y = (1u32 << zc).saturating_sub(1).saturating_sub(y);
    let sub = ["a", "b", "c"][((x ^ y) % 3) as usize];
    template
        .replace("{s}", sub)
        .replace("{z}", &zc.to_string())
        .replace("{x}", &x.to_string())
        .replace("{-y}", &tms_y.to_string())
        .replace("{y}", &y.to_string())
}

fn now_epoch_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn assoc_pairs(pairs: Vec<(&str, Item)>) -> Item {
    assoc::Association::derive_iter(
        pairs
            .into_iter()
            .map(|(k, v)| (key_item_from_str(k), v))
            .collect::<Vec<_>>(),
    )
    .fit()
}

pub fn looks_like_raster_tile(bytes: &[u8]) -> bool {
    const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    const JPEG_MAGIC: &[u8; 3] = b"\xff\xd8\xff";
    if bytes.len() < 16 {
        return false;
    }
    bytes.starts_with(PNG_MAGIC)
        || bytes.starts_with(JPEG_MAGIC)
        || (bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP")
}

fn sniff_tile_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\xff\xd8\xff") {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/png"
    }
}

/// Reads a single `(z, x, y)` tile from a local MBTiles 1.3 SQLite archive
/// (`tile_row` uses OSGeo TMS orientation: `(1 << z) - 1 - y`).
pub fn read_mbtiles_tile(path: &Path, z: u8, x: u32, y: u32) -> Result<Option<Vec<u8>>, String> {
    let conn = rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("mbtiles open '{}': {e}", path.display()))?;
    let tms_y = (1u32 << z.min(MAX_MAP_ZOOM))
        .saturating_sub(1)
        .saturating_sub(y);
    let mut stmt = conn
        .prepare(
            "SELECT tile_data FROM tiles
             WHERE zoom_level = ?1 AND tile_column = ?2 AND tile_row = ?3
             LIMIT 1",
        )
        .map_err(|e| format!("mbtiles prepare: {e}"))?;
    let mut rows = stmt
        .query(rusqlite::params![z as i64, x as i64, tms_y as i64])
        .map_err(|e| format!("mbtiles query: {e}"))?;
    if let Some(row) = rows.next().map_err(|e| format!("mbtiles row: {e}"))? {
        let data: Vec<u8> = row.get(0).map_err(|e| format!("mbtiles blob: {e}"))?;
        if looks_like_raster_tile(&data) {
            return Ok(Some(data));
        }
    }
    Ok(None)
}

#[derive(Debug, Clone)]
struct ExistingTileState {
    fetched_at: i64,
    etag: Option<String>,
    last_modified: Option<String>,
    complete: bool,
    existing_node: Item,
}

fn parse_existing_tiles(item: &Item) -> HashMap<(u8, u32, u32), ExistingTileState> {
    let mut out = HashMap::new();
    let Item::List(list) = item else {
        return out;
    };
    for elem in list.iter() {
        let Some(e) = extract_assoc_entries(elem) else {
            continue;
        };
        let Some(z) = e.get("z").and_then(item_as_i64).filter(|&v| (0..=18).contains(&v)) else {
            continue;
        };
        let Some(x) = e.get("x").and_then(item_as_i64).filter(|&v| v >= 0) else {
            continue;
        };
        let Some(y) = e.get("y").and_then(item_as_i64).filter(|&v| v >= 0) else {
            continue;
        };
        let raw_ts = e.get("fetched_at").and_then(item_as_i64).unwrap_or(0);
        let fetched_at = if raw_ts > 1_000_000_000_000 {
            raw_ts / 1000
        } else {
            raw_ts
        };
        let etag = e
            .get("etag")
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let last_modified = e
            .get("last_modified")
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let complete = e
            .get("blob_complete")
            .map(axiom::is_truthy)
            .unwrap_or(false);
        let existing_node = e.get("node").cloned().unwrap_or_else(|| elem.clone());
        out.insert(
            (z as u8, x as u32, y as u32),
            ExistingTileState {
                fetched_at,
                etag,
                last_modified,
                complete,
                existing_node,
            },
        );
    }
    out
}

struct TokenBucketState {
    tokens: f64,
    last_refill: Instant,
}

#[derive(Clone)]
struct TokenBucketLimiter {
    refill_per_sec: f64,
    burst: f64,
    state: Arc<Mutex<TokenBucketState>>,
}

impl TokenBucketLimiter {
    fn new(rps: f64) -> Self {
        let clamped = if rps.is_finite() && rps > 0.0 {
            rps.clamp(0.2, 500.0)
        } else {
            DEFAULT_OSM_MAX_RPS
        };
        let burst = DEFAULT_BRIDGE_BURST_TILES.max(clamped);
        Self {
            refill_per_sec: clamped,
            burst,
            state: Arc::new(Mutex::new(TokenBucketState {
                tokens: burst,
                last_refill: Instant::now(),
            })),
        }
    }

    async fn acquire(&self) {
        let wait_dur = {
            let mut st = self.state.lock().unwrap();
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(st.last_refill).as_secs_f64();
            if elapsed > 0.0 {
                st.tokens = (st.tokens + elapsed * self.refill_per_sec).min(self.burst);
                st.last_refill = now;
            }
            st.tokens -= 1.0;
            if st.tokens >= 0.0 {
                None
            } else {
                Some(Duration::from_secs_f64((-st.tokens) / self.refill_per_sec))
            }
        };
        if let Some(d) = wait_dur {
            tokio::time::sleep(d).await;
        }
    }
}

enum TileFetchOutcome {
    CachedFresh,
    NotModified {
        existing_node: Item,
        fetched_at: i64,
    },
    Fetched {
        z: u8,
        x: u32,
        y: u32,
        quadkey: String,
        png_bytes: Vec<u8>,
        mime_type: &'static str,
        etag: String,
        last_modified: String,
        fetched_at: i64,
    },
    MissingOrFailed,
}

async fn fetch_or_revalidate_single_tile(
    client: &reqwest::Client,
    cfg: &MapBridgeConfig,
    limiter: &TokenBucketLimiter,
    z: u8,
    x: u32,
    y: u32,
    quadkey: &str,
    existing: Option<&ExistingTileState>,
    warm_fetched_at: Option<i64>,
) -> TileFetchOutcome {
    let now = now_epoch_secs();
    let revalidate_secs = (cfg.revalidate_days as i64).saturating_mul(86_400);

    if let Some(warm_ts) = warm_fetched_at {
        if revalidate_secs <= 0 || now.saturating_sub(warm_ts) < revalidate_secs {
            return TileFetchOutcome::CachedFresh;
        }
    }

    if let Some(ex) = existing {
        if ex.complete && (revalidate_secs <= 0 || now.saturating_sub(ex.fetched_at) < revalidate_secs)
        {
            return TileFetchOutcome::CachedFresh;
        }
    }

    if let Some(ref mb_path) = cfg.mbtiles_path {
        if mb_path.is_file() {
            if let Ok(Some(bytes)) = read_mbtiles_tile(mb_path, z, x, y) {
                let mime = sniff_tile_mime(&bytes);
                return TileFetchOutcome::Fetched {
                    z,
                    x,
                    y,
                    quadkey: quadkey.to_string(),
                    png_bytes: bytes,
                    mime_type: mime,
                    etag: String::new(),
                    last_modified: String::new(),
                    fetched_at: now,
                };
            }
        }
    }

    limiter.acquire().await;
    let url = format_tile_url(&cfg.tile_url, z, x, y);
    let mut req = client.get(&url);
    if let Some(ex) = existing.filter(|e| e.complete) {
        if let Some(ref et) = ex.etag {
            req = req.header(reqwest::header::IF_NONE_MATCH, et);
        }
        if let Some(ref lm) = ex.last_modified {
            req = req.header(reqwest::header::IF_MODIFIED_SINCE, lm);
        }
    }

    let Ok(resp) = req.send().await else {
        return TileFetchOutcome::MissingOrFailed;
    };
    let status = resp.status();
    if status == reqwest::StatusCode::NOT_MODIFIED {
        if let Some(ex) = existing.filter(|e| e.complete) {
            return TileFetchOutcome::NotModified {
                existing_node: ex.existing_node.clone(),
                fetched_at: now,
            };
        }
        return TileFetchOutcome::MissingOrFailed;
    }
    if !status.is_success() {
        return TileFetchOutcome::MissingOrFailed;
    }

    let etag = resp
        .headers()
        .get(reqwest::header::ETAG)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let last_modified = resp
        .headers()
        .get(reqwest::header::LAST_MODIFIED)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let Ok(body) = resp.bytes().await else {
        return TileFetchOutcome::MissingOrFailed;
    };
    let bytes = body.to_vec();
    if !looks_like_raster_tile(&bytes) {
        return TileFetchOutcome::MissingOrFailed;
    }
    let mime = sniff_tile_mime(&bytes);
    TileFetchOutcome::Fetched {
        z,
        x,
        y,
        quadkey: quadkey.to_string(),
        png_bytes: bytes,
        mime_type: mime,
        etag,
        last_modified,
        fetched_at: now_epoch_secs(),
    }
}

struct QueuedCellFetch {
    prefix: String,
    existing_map: HashMap<(u8, u32, u32), ExistingTileState>,
    seq: u64,
    queued_at: Instant,
}

fn ingest_bridge_cmd(
    pending_queue: &mut Vec<QueuedCellFetch>,
    seq_counter: &mut u64,
    cmd_item: Item,
) -> bool {
    if !axiom::is_truthy(&cmd_item) {
        return false;
    }
    let Some(entries) = extract_assoc_entries(&cmd_item) else {
        return true;
    };
    let kind = entries
        .get("kind")
        .and_then(item_as_str)
        .unwrap_or_default();
    if kind == "stop" {
        return false;
    }
    if kind != "fetch_cell" {
        return true;
    }
    let prefix = entries
        .get("prefix")
        .and_then(item_as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if !is_valid_cell_prefix(&prefix) {
        return true;
    }
    let existing_map = entries
        .get("existing")
        .map(parse_existing_tiles)
        .unwrap_or_default();

    *seq_counter = seq_counter.saturating_add(1);
    let seq = *seq_counter;
    let now = Instant::now();

    if let Some(existing_q) = pending_queue.iter_mut().find(|q| q.prefix == prefix) {
        existing_q.seq = seq;
        existing_q.queued_at = now;
        for (k, v) in existing_map {
            existing_q.existing_map.insert(k, v);
        }
    } else {
        pending_queue.push(QueuedCellFetch {
            prefix,
            existing_map,
            seq,
            queued_at: now,
        });
    }
    true
}

fn pop_highest_priority_cell(pending_queue: &mut Vec<QueuedCellFetch>) -> Option<QueuedCellFetch> {
    if pending_queue.is_empty() {
        return None;
    }
    let now = Instant::now();
    // Prioritize cells demanded within the active zoom gesture (< 6s), deepest zoom first (`prefix.len()`),
    // then most-recently demanded (`seq` LIFO), so zooming into street level never blocks behind
    // stale continent-level cells from earlier pan/zoom frames.
    let best_idx = pending_queue
        .iter()
        .enumerate()
        .max_by_key(|(_, q)| {
            let is_active_gesture = now.saturating_duration_since(q.queued_at) < Duration::from_secs(6);
            (is_active_gesture, q.prefix.len(), q.seq)
        })
        .map(|(idx, _)| idx)?;
    Some(pending_queue.swap_remove(best_idx))
}

/// Bounds `pending_queue` to `MAX_QUEUED_CELL_FETCHES` by evicting the lowest-priority stale/shallow
/// transient cells (never evicting root `""`), returning evicted prefixes so `st.pending` can clear them.
fn prune_low_priority_cells(pending_queue: &mut Vec<QueuedCellFetch>) -> Vec<String> {
    let mut evicted = Vec::new();
    let now = Instant::now();
    while pending_queue.len() > MAX_QUEUED_CELL_FETCHES {
        let worst_idx_opt = pending_queue
            .iter()
            .enumerate()
            .filter(|(_, q)| !q.prefix.is_empty())
            .min_by_key(|(_, q)| {
                let is_active_gesture =
                    now.saturating_duration_since(q.queued_at) < Duration::from_secs(6);
                (is_active_gesture, q.prefix.len(), q.seq)
            })
            .map(|(idx, _)| idx);
        let Some(worst_idx) = worst_idx_opt else {
            break;
        };
        let dropped = pending_queue.swap_remove(worst_idx);
        evicted.push(dropped.prefix);
    }
    evicted
}

pub fn spawn_map_bridge_worker(cfg: MapBridgeConfig) -> (Handoff<Item>, Handoff<Item>) {
    let (cmd_sink, cmd_rx) = Handoff::<Item>::unbounded_sink();
    let (event_tx, event_rx_pipe) = make_bounded_handoff(256);

    std::thread::Builder::new()
        .name("subverse-map-bridge".to_string())
        .spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            rt.block_on(async move {
                let Ok(client) = reqwest::Client::builder()
                    .timeout(Duration::from_secs(15))
                    .user_agent(cfg.user_agent.clone())
                    .build()
                else {
                    return;
                };
                let limiter = TokenBucketLimiter::new(cfg.rps);
                let cfg_arc = Arc::new(cfg);
                let mut pending_queue: Vec<QueuedCellFetch> = Vec::new();
                let mut seq_counter: u64 = 0;
                let mut warm_tiles: HashMap<(u8, u32, u32), i64> = HashMap::new();

                loop {
                    if pending_queue.is_empty() {
                        let Ok(first_cmd) = cmd_rx.recv_async().await else {
                            break;
                        };
                        if !ingest_bridge_cmd(&mut pending_queue, &mut seq_counter, first_cmd) {
                            break;
                        }
                    }
                    while let Ok(more_cmd) = cmd_rx.try_recv() {
                        if !ingest_bridge_cmd(&mut pending_queue, &mut seq_counter, more_cmd) {
                            return;
                        }
                    }
                    for cancelled_pfx in prune_low_priority_cells(&mut pending_queue) {
                        let cancel_ev = assoc_pairs(vec![
                            ("kind", "cell_cancelled".to_string().fit()),
                            ("prefix", cancelled_pfx.fit()),
                            ("cancelled", true.fit()),
                        ]);
                        if event_tx.send_async(cancel_ev).await.is_err() {
                            return;
                        }
                    }

                    let Some(job) = pop_highest_priority_cell(&mut pending_queue) else {
                        continue;
                    };
                    let prefix = job.prefix;
                    let existing_map = Arc::new(job.existing_map);

                    if let Some(tiers) = cell_zoom_tiers(&prefix) {
                        let num_tiers = tiers.len();
                        for (tier_idx, tier_tiles) in tiers.into_iter().enumerate() {
                            let is_final = tier_idx + 1 == num_tiers;
                            let mut fetched_items: Vec<Item> = Vec::new();
                            let mut revalidated_items: Vec<Item> = Vec::new();

                            for chunk in tier_tiles.chunks(DEFAULT_BRIDGE_CONCURRENCY) {
                                let mut join_set = tokio::task::JoinSet::new();
                                for &(z, x, y, ref qk) in chunk {
                                    let client_c = client.clone();
                                    let cfg_c = cfg_arc.clone();
                                    let lim_c = limiter.clone();
                                    let ex_c = existing_map.clone();
                                    let qk_c = qk.clone();
                                    let warm_ts = warm_tiles.get(&(z, x, y)).copied();
                                    join_set.spawn(async move {
                                        let outcome = fetch_or_revalidate_single_tile(
                                            &client_c,
                                            &cfg_c,
                                            &lim_c,
                                            z,
                                            x,
                                            y,
                                            &qk_c,
                                            ex_c.get(&(z, x, y)),
                                            warm_ts,
                                        )
                                        .await;
                                        ((z, x, y), outcome)
                                    });
                                }
                                while let Some(Ok(((tz, tx, ty), outcome))) =
                                    join_set.join_next().await
                                {
                                    match outcome {
                                        TileFetchOutcome::CachedFresh => {
                                            let ts = existing_map
                                                .get(&(tz, tx, ty))
                                                .map(|e| e.fetched_at)
                                                .filter(|&t| t > 0)
                                                .unwrap_or_else(now_epoch_secs);
                                            warm_tiles.entry((tz, tx, ty)).or_insert(ts);
                                        }
                                        TileFetchOutcome::NotModified {
                                            existing_node,
                                            fetched_at,
                                        } => {
                                            warm_tiles.insert((tz, tx, ty), fetched_at);
                                            revalidated_items.push(assoc_pairs(vec![
                                                ("node", existing_node),
                                                ("fetched_at", Item::Int(fetched_at)),
                                            ]));
                                        }
                                        TileFetchOutcome::Fetched {
                                            z,
                                            x,
                                            y,
                                            quadkey,
                                            png_bytes,
                                            mime_type,
                                            etag,
                                            last_modified,
                                            fetched_at,
                                        } => {
                                            if warm_tiles.len() > 65_536 {
                                                warm_tiles.clear();
                                            }
                                            warm_tiles.insert((z, x, y), fetched_at);
                                            let filename = format!("tile_{z}_{x}_{y}.png");
                                            fetched_items.push(assoc_pairs(vec![
                                                ("id", format!("tile:{z}:{x}:{y}").fit()),
                                                ("name", format!("Tile {z}/{x}/{y}").fit()),
                                                ("z", Item::Int(z as i64)),
                                                ("x", Item::Int(x as i64)),
                                                ("y", Item::Int(y as i64)),
                                                ("quadkey", quadkey.fit()),
                                                ("bytes", png_bytes.fit()),
                                                ("mime_type", mime_type.to_string().fit()),
                                                ("filename", filename.fit()),
                                                ("etag", etag.fit()),
                                                ("last_modified", last_modified.fit()),
                                                ("fetched_at", Item::Int(fetched_at)),
                                            ]));
                                        }
                                        TileFetchOutcome::MissingOrFailed => {}
                                    }
                                }
                            }

                            if !fetched_items.is_empty()
                                || !revalidated_items.is_empty()
                                || is_final
                            {
                                let ev = assoc_pairs(vec![
                                    ("kind", "cell_tier".to_string().fit()),
                                    ("prefix", prefix.clone().fit()),
                                    ("is_final", is_final.fit()),
                                    ("tiles", List::derive_iter(fetched_items).fit()),
                                    ("revalidated", List::derive_iter(revalidated_items).fit()),
                                ]);
                                if event_tx.send_async(ev).await.is_err() {
                                    return;
                                }
                            }

                            while let Ok(more_cmd) = cmd_rx.try_recv() {
                                if !ingest_bridge_cmd(
                                    &mut pending_queue,
                                    &mut seq_counter,
                                    more_cmd,
                                ) {
                                    return;
                                }
                            }
                            for cancelled_pfx in prune_low_priority_cells(&mut pending_queue) {
                                let cancel_ev = assoc_pairs(vec![
                                    ("kind", "cell_cancelled".to_string().fit()),
                                    ("prefix", cancelled_pfx.fit()),
                                    ("cancelled", true.fit()),
                                ]);
                                if event_tx.send_async(cancel_ev).await.is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            });
        })
        .ok();

    (cmd_sink, event_rx_pipe)
}

pub static AXIOM_MAP_CELL_META: Builtin = Builtin {
    f: &axiom_map_cell_meta,
    name: "map-cell-meta",
};

fn axiom_map_cell_meta(env: &mut Environment) -> StepResult {
    let Some(arg) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "map-cell-meta",
            Vec::new(),
            "map-cell-meta expects [[publisher \"<root>\"] [prefix \"<quadkey>\"]] on ToS.",
        );
        return StepResult::Done;
    };
    let Some(entries) = extract_assoc_entries(&arg) else {
        axiom_record_err(
            env,
            "map-cell-meta",
            vec![arg],
            "map-cell-meta expects an association with [publisher] and optional [prefix].",
        );
        return StepResult::Done;
    };
    let Some(publisher) = entries
        .get("publisher")
        .or_else(|| entries.get("persona"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        axiom_record_err(
            env,
            "map-cell-meta",
            vec![arg],
            "map-cell-meta requires a non-empty [publisher \"<root_address>\"].",
        );
        return StepResult::Done;
    };
    let prefix = entries
        .get("prefix")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    if !is_valid_cell_prefix(&prefix) {
        axiom_record_err(
            env,
            "map-cell-meta",
            vec![arg],
            &format!("map-cell-meta invalid even base-4 QuadKey prefix: '{prefix}'"),
        );
        return StepResult::Done;
    };

    let (stream_id, stream_cap) = match derive_map_cell_stream_cap_item(&publisher, &prefix) {
        Ok(v) => v,
        Err(msg) => {
            axiom_record_err(env, "map-cell-meta", vec![arg], &msg);
            return StepResult::Done;
        }
    };

    let mut children_nodes: Vec<Item> = Vec::new();
    let mut child_sid_pairs: Vec<(assoc::KeyItem, Item)> = Vec::new();
    for (child_pfx, min_z, max_z) in cell_child_prefixes(&prefix) {
        let (child_sid, child_cap) = match derive_map_cell_stream_cap_item(&publisher, &child_pfx) {
            Ok(v) => v,
            Err(msg) => {
                axiom_record_err(env, "map-cell-meta", vec![arg], &msg);
                return StepResult::Done;
            }
        };
        child_sid_pairs.push((assoc::KeyItem::String(child_sid), child_pfx.clone().fit()));
        children_nodes.push(assoc_pairs(vec![
            ("id", format!("mapsub:{child_pfx}").fit()),
            ("type", "MapSubstream".to_string().fit()),
            (
                "name",
                format!("QuadKey {child_pfx} (z{min_z}..{max_z})").fit(),
            ),
            ("quadkey_prefix", child_pfx.fit()),
            ("min_zoom", Item::Int(min_z as i64)),
            ("max_zoom", Item::Int(max_z as i64)),
            ("substream_cap", child_cap),
        ]));
    }

    let out = assoc_pairs(vec![
        ("prefix", prefix.clone().fit()),
        ("stream_key", cell_stream_key(&prefix).fit()),
        ("title", cell_stream_title(&prefix).fit()),
        ("stream_id", stream_id.fit()),
        ("stream_cap", stream_cap),
        ("children", List::derive_iter(children_nodes).fit()),
        (
            "child_sids",
            assoc::Association::derive_iter(child_sid_pairs).fit(),
        ),
    ]);
    env.stack.push_front(out);
    StepResult::Done
}

pub static AXIOM_MAP_BRIDGE_START: Builtin = Builtin {
    f: &axiom_map_bridge_start,
    name: "map-bridge-start",
};

fn axiom_map_bridge_start(env: &mut Environment) -> StepResult {
    let Some(opts_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "map-bridge-start",
            Vec::new(),
            "map-bridge-start expects an options association (or 🔳) on ToS.",
        );
        return StepResult::Done;
    };
    let cfg = parse_map_bridge_config(&opts_item);
    let (cmd_sink, event_rx) = spawn_map_bridge_worker(cfg);
    let handle = assoc_pairs(vec![
        ("cmd", Item::Handoff(Box::new(cmd_sink))),
        ("events", Item::Handoff(Box::new(event_rx))),
    ]);
    env.stack.push_front(handle);
    StepResult::Done
}

pub static AXIOM_MAP_RESOLVE_DEMAND: Builtin = Builtin {
    f: &axiom_map_resolve_demand,
    name: "map-resolve-demand",
};

/// Pure order-independent demand resolver & pending deduplicator for `publish-map-service`:
/// `( st stream_id -- st' [prefix1 prefix2 ...] )`
///
/// - If `stream_id` is not yet in `st.sids` (e.g. an out-of-order deep QuadKey child arrived
///   ahead of its parent in a `HashMap`-ordered `GetHeads` batch), buffers `stream_id` in
///   `st.unmatched` (bounded to 256 entries) and returns `(st' [])`.
/// - When `stream_id` matches `st.sids`, registers its 16 child QuadKey stream IDs in `st.sids`,
///   cascades through any buffered descendants in `st.unmatched`, filters/marks `st.pending`,
///   and returns `(st' matched_prefixes)`.
/// Expands up to 2 hops across the deepest unexpanded QuadKey frontier in `sids_map` (`<= 128`
/// frontier cells per hop) so even if 1–2 intermediate QuadKey levels were bypassed (e.g. a
/// warm parent already had `has_head == true` on disk so libp2p suppressed `peer-demand` for it,
/// or a fast zoom jumped across levels), the deeper descendant unlocks immediately.
fn try_frontier_lookahead(
    publisher: &str,
    sids_map: &mut BTreeMap<String, String>,
    target_sid: &str,
) -> Option<String> {
    for _hop in 0..2 {
        let known_prefixes: HashSet<String> = sids_map.values().cloned().collect();
        let mut frontier: Vec<String> = known_prefixes
            .iter()
            .filter(|p| p.len() < 16 && !known_prefixes.contains(&format!("{p}00")))
            .cloned()
            .collect();
        if frontier.is_empty() {
            break;
        }
        frontier.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        frontier.truncate(128);
        for fp in frontier {
            for (child_pfx, _, _) in cell_child_prefixes(&fp) {
                if let Ok((child_sid, _)) = derive_map_cell_stream_cap_item(publisher, &child_pfx) {
                    sids_map.insert(child_sid, child_pfx);
                }
            }
        }
        if let Some(hit) = sids_map.get(target_sid).cloned() {
            return Some(hit);
        }
    }
    None
}

pub fn resolve_demanded_prefixes(
    publisher: &str,
    sids_map: &mut BTreeMap<String, String>,
    unmatched: &mut Vec<String>,
    pending_set: &mut BTreeSet<String>,
    demanded_sid: &str,
) -> Vec<String> {
    let clean_sid = demanded_sid.trim();
    if clean_sid.is_empty() {
        return Vec::new();
    }
    let first_pfx_opt = sids_map
        .get(clean_sid)
        .cloned()
        .or_else(|| try_frontier_lookahead(publisher, sids_map, clean_sid));
    let Some(first_pfx) = first_pfx_opt else {
        if !unmatched.iter().any(|u| u == clean_sid) {
            if unmatched.len() >= 2048 {
                unmatched.remove(0);
            }
            unmatched.push(clean_sid.to_string());
        }
        return Vec::new();
    };

    let mut queue: VecDeque<String> = VecDeque::from([first_pfx]);
    let mut visited: HashSet<String> = HashSet::new();
    let mut to_fetch: Vec<String> = Vec::new();

    while let Some(pfx) = queue.pop_front() {
        if !visited.insert(pfx.clone()) {
            continue;
        }
        for anc in cell_ancestor_prefixes(&pfx) {
            if let Ok((anc_sid, _)) = derive_map_cell_stream_cap_item(publisher, &anc) {
                sids_map.insert(anc_sid, anc.clone());
            }
            for (child_pfx, _, _) in cell_child_prefixes(&anc) {
                if let Ok((child_sid, _)) = derive_map_cell_stream_cap_item(publisher, &child_pfx) {
                    sids_map.insert(child_sid, child_pfx);
                }
            }
        }
        if pending_set.insert(pfx.clone()) {
            to_fetch.push(pfx);
        }
        let mut newly_unlocked: Vec<String> = Vec::new();
        unmatched.retain(|u_sid| {
            let matched_opt = sids_map
                .get(u_sid)
                .cloned()
                .or_else(|| try_frontier_lookahead(publisher, sids_map, u_sid));
            if let Some(unlocked_pfx) = matched_opt {
                newly_unlocked.push(unlocked_pfx);
                false
            } else {
                true
            }
        });
        for upfx in newly_unlocked {
            queue.push_back(upfx);
        }
    }

    to_fetch
}

fn axiom_map_resolve_demand(env: &mut Environment) -> StepResult {
    let Some(sid_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "map-resolve-demand",
            Vec::new(),
            "map-resolve-demand expects (st stream-id) on stack.",
        );
        return StepResult::Done;
    };
    let Some(st_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "map-resolve-demand",
            vec![sid_item],
            "map-resolve-demand expects (st stream-id) on stack.",
        );
        return StepResult::Done;
    };
    let Some(demanded_sid) = item_as_str(&sid_item) else {
        axiom_record_err(
            env,
            "map-resolve-demand",
            vec![st_item, sid_item],
            "map-resolve-demand expects stream-id to be a string.",
        );
        return StepResult::Done;
    };
    let Item::Assoc(st_assoc) = &st_item else {
        let Some(entries) = extract_assoc_entries(&st_item) else {
            axiom_record_err(
                env,
                "map-resolve-demand",
                vec![st_item, sid_item],
                "map-resolve-demand expects st to be an association.",
            );
            return StepResult::Done;
        };
        let rebuilt = assoc::Association::derive_iter(
            entries
                .into_iter()
                .map(|(k, v)| (key_item_from_str(&k), v)),
        );
        env.stack.push_front(rebuilt.fit());
        env.stack.push_front(sid_item);
        return axiom_map_resolve_demand(env);
    };

    let st_entries = extract_assoc_entries(&st_item).unwrap_or_default();
    let publisher = st_entries
        .get("my_root")
        .or_else(|| st_entries.get("publisher"))
        .and_then(item_as_str)
        .unwrap_or_default();
    if publisher.trim().is_empty() {
        env.stack.push_front(st_item);
        env.stack.push_front(List::default().fit());
        return StepResult::Done;
    }

    let mut sids_map: BTreeMap<String, String> = BTreeMap::new();
    if let Some(sids_item) = st_entries.get("sids") {
        if let Some(se) = extract_assoc_entries(sids_item) {
            for (k, v) in se {
                if let Some(pfx) = item_as_str(&v) {
                    sids_map.insert(k, pfx);
                }
            }
        }
    }

    let mut unmatched: Vec<String> = Vec::new();
    if let Some(Item::List(ulist)) = st_entries.get("unmatched") {
        for elem in ulist.iter() {
            if let Some(s) = item_as_str(elem) {
                unmatched.push(s);
            }
        }
    }

    let mut pending_set: BTreeSet<String> = BTreeSet::new();
    if let Some(p_item) = st_entries.get("pending") {
        if let Some(pe) = extract_assoc_entries(p_item) {
            for (k, v) in pe {
                if axiom::is_truthy(&v) {
                    pending_set.insert(k);
                }
            }
        }
    }

    let to_fetch = resolve_demanded_prefixes(
        &publisher,
        &mut sids_map,
        &mut unmatched,
        &mut pending_set,
        &demanded_sid,
    );

    let new_sids = assoc::Association::derive_iter(
        sids_map
            .into_iter()
            .map(|(k, v)| (assoc::KeyItem::String(k), v.fit())),
    )
    .fit();
    let new_unmatched =
        List::derive_iter(unmatched.into_iter().map(|s| -> Item { s.fit() })).fit();
    let new_pending = assoc::Association::derive_iter(
        pending_set
            .into_iter()
            .map(|k| (assoc::KeyItem::String(k), true.fit())),
    )
    .fit();

    let mut updated_st = (**st_assoc).clone();
    updated_st.insert(key_item_from_str("sids"), new_sids);
    updated_st.insert(key_item_from_str("unmatched"), new_unmatched);
    updated_st.insert(key_item_from_str("pending"), new_pending);

    let out_prefixes =
        List::derive_iter(to_fetch.into_iter().map(|p| -> Item { p.fit() })).fit();
    env.stack.push_front(updated_st.fit());
    env.stack.push_front(out_prefixes);
    StepResult::Done
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tile_url_formatting_and_mbtiles_reader() {
        assert_eq!(
            format_tile_url(DEFAULT_OSM_TILE_URL, 14, 14552, 6451),
            "https://tile.openstreetmap.org/14/14552/6451.png"
        );
        // TMS `{-y}` flip at z=2 (n=4): y=1 -> tms_y = 4 - 1 - 1 = 2
        assert_eq!(
            format_tile_url("https://{s}.tiles.local/{z}/{x}/{-y}.png", 2, 3, 1),
            "https://c.tiles.local/2/3/2.png"
        );

        let dir = std::env::temp_dir().join(format!("subverse_mbtiles_test_{}", now_epoch_secs()));
        let _ = std::fs::create_dir_all(&dir);
        let mb_path = dir.join("sample.mbtiles");
        {
            let conn = rusqlite::Connection::open(&mb_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE tiles (zoom_level INTEGER, tile_column INTEGER, tile_row INTEGER, tile_data BLOB);",
            )
            .unwrap();
            let fake_png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x01\x00".to_vec();
            // z=2, x=3, slippy y=1 -> TMS tile_row = 2
            conn.execute(
                "INSERT INTO tiles (zoom_level, tile_column, tile_row, tile_data) VALUES (2, 3, 2, ?1)",
                rusqlite::params![fake_png],
            )
            .unwrap();
        }
        let hit = read_mbtiles_tile(&mb_path, 2, 3, 1).unwrap();
        assert!(hit.is_some());
        let miss = read_mbtiles_tile(&mb_path, 2, 3, 2).unwrap();
        assert!(miss.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn out_of_order_demand_cascade_and_deepest_first_priority_queue() {
        let publisher = "2Xdnj8ewQJJiLWe3HzaIitemdAk9t9vTiKJOVC8RPAg";
        let mut sids_map = BTreeMap::new();
        for (child_pfx, _, _) in cell_child_prefixes("") {
            let (csid, _) = derive_map_cell_stream_cap_item(publisher, &child_pfx).unwrap();
            sids_map.insert(csid, child_pfx);
        }
        let mut unmatched = Vec::new();
        let mut pending = BTreeSet::new();

        let (sid_q2, _) = derive_map_cell_stream_cap_item(publisher, "03").unwrap();
        let (sid_q4, _) = derive_map_cell_stream_cap_item(publisher, "0320").unwrap();
        let (sid_q6, _) = derive_map_cell_stream_cap_item(publisher, "032010").unwrap();
        let (sid_q8, _) = derive_map_cell_stream_cap_item(publisher, "03201003").unwrap();
        let (sid_q12, _) = derive_map_cell_stream_cap_item(publisher, "032010031201").unwrap();

        // Simulate random HashMap arrival order where q12 (5 hops deep) arrives first -> buffered in unmatched
        assert!(resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q12).is_empty());
        assert_eq!(unmatched.len(), 1);

        // Bypassing BOTH q2 ("03") AND q4 ("0320"), demanding q6 ("032010") directly unlocks via 2-hop frontier lookahead,
        // AND automatically cascades buffered q12 ("032010031201") even with q8 & q10 completely bypassed!
        let unlocked = resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q6);
        assert_eq!(unlocked, vec!["032010", "032010031201"]);
        assert!(unmatched.is_empty());

        // Subsequent demands for q2/q4/q8 also resolve immediately
        assert_eq!(resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q2), vec!["03"]);
        assert_eq!(resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q4), vec!["0320"]);
        assert_eq!(resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q8), vec!["03201003"]);

        // Duplicate demands while still pending return empty (zero queue flooding)
        assert!(resolve_demanded_prefixes(publisher, &mut sids_map, &mut unmatched, &mut pending, &sid_q8).is_empty());

        // Priority queue pops deepest active zoom cell ("03201003") ahead of wide continent cells ("00", "01", "03")
        let mut pq = Vec::new();
        let mut seq = 0u64;
        for pfx in ["00", "01", "10", "03", "0320", "032010", "03201003"] {
            let cmd = assoc_pairs(vec![
                ("kind", "fetch_cell".to_string().fit()),
                ("prefix", pfx.to_string().fit()),
            ]);
            assert!(ingest_bridge_cmd(&mut pq, &mut seq, cmd));
        }
        // Re-ingesting duplicate "03" updates seq in-place without growing queue length
        assert_eq!(pq.len(), 7);
        let dup_cmd = assoc_pairs(vec![
            ("kind", "fetch_cell".to_string().fit()),
            ("prefix", "03".to_string().fit()),
        ]);
        assert!(ingest_bridge_cmd(&mut pq, &mut seq, dup_cmd));
        assert_eq!(pq.len(), 7);

        let first_popped = pop_highest_priority_cell(&mut pq).unwrap();
        assert_eq!(first_popped.prefix, "03201003");
        let second_popped = pop_highest_priority_cell(&mut pq).unwrap();
        assert_eq!(second_popped.prefix, "032010");
        let third_popped = pop_highest_priority_cell(&mut pq).unwrap();
        assert_eq!(third_popped.prefix, "0320");
        // Among the z=3..4 cells, the most recently re-demanded "03" (Washington) beats "00"/"01"/"10"!
        let fourth_popped = pop_highest_priority_cell(&mut pq).unwrap();
        assert_eq!(fourth_popped.prefix, "03");
    }
}
