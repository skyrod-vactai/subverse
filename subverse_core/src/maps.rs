//! Web Mercator (`EPSG:3857`) & `Δz = 2` QuadKey spatial stream tree geometry, plus client-side
//! lazy viewport tile resolution (`MapTileManager`).

use crate::*;

pub const MAX_MAP_ZOOM: u8 = 18;
pub const TILE_SIZE_PX: f64 = 256.0;
pub const MAX_MERCATOR_LAT: f64 = 85.051_128_78;

/// Clamps latitude to Web Mercator's valid projection domain `[-85.05112878, 85.05112878]`.
pub fn clamp_mercator_lat(lat: f64) -> f64 {
    if !lat.is_finite() {
        0.0
    } else {
        lat.clamp(-MAX_MERCATOR_LAT, MAX_MERCATOR_LAT)
    }
}

/// Wraps longitude into `[-180.0, 180.0)`.
pub fn wrap_mercator_lon(lon: f64) -> f64 {
    if !lon.is_finite() {
        return 0.0;
    }
    let mut wrapped = (lon + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped >= 180.0 {
        wrapped -= 360.0;
    }
    wrapped
}

/// Projects `(lat, lon)` to global Web Mercator pixel coordinates `(wx, wy)` at continuous `zoom`.
/// World size at `zoom` is `256.0 * 2.0_f64.powf(zoom)`.
pub fn lat_lon_to_world_px(lat: f64, lon: f64, zoom: f64) -> (f64, f64) {
    let clat = clamp_mercator_lat(lat);
    let wlon = wrap_mercator_lon(lon);
    let z = zoom.clamp(0.0, MAX_MAP_ZOOM as f64);
    let world_px = TILE_SIZE_PX * 2.0_f64.powf(z);
    let x = ((wlon + 180.0) / 360.0) * world_px;
    let lat_rad = clat.to_radians();
    let merc_y = (1.0 - (lat_rad.tan() + (1.0 / lat_rad.cos())).ln() / std::f64::consts::PI) * 0.5;
    let y = (merc_y * world_px).clamp(0.0, world_px);
    (x, y)
}

/// Unprojects global Web Mercator pixel coordinates `(wx, wy)` at continuous `zoom` back to `(lat, lon)`.
pub fn world_px_to_lat_lon(wx: f64, wy: f64, zoom: f64) -> (f64, f64) {
    let z = zoom.clamp(0.0, MAX_MAP_ZOOM as f64);
    let world_px = TILE_SIZE_PX * 2.0_f64.powf(z);
    let norm_x = (wx / world_px).rem_euclid(1.0);
    let norm_y = (wy / world_px).clamp(0.0, 1.0);
    let lon = norm_x * 360.0 - 180.0;
    let n = std::f64::consts::PI * (1.0 - 2.0 * norm_y);
    let lat = n.sinh().atan().to_degrees();
    (clamp_mercator_lat(lat), wrap_mercator_lon(lon))
}

/// Converts `(lat, lon)` at integer zoom `z` (`0..=18`) to slippy tile coordinates `(x, y)`.
pub fn lat_lon_to_tile(lat: f64, lon: f64, z: u8) -> (u32, u32) {
    let zc = z.min(MAX_MAP_ZOOM);
    let n = 1u32 << zc;
    let max_idx = n.saturating_sub(1);
    let (wx, wy) = lat_lon_to_world_px(lat, lon, zc as f64);
    let tx = ((wx / TILE_SIZE_PX).floor() as i64).rem_euclid(n as i64) as u32;
    let ty = ((wy / TILE_SIZE_PX).floor() as i64).clamp(0, max_idx as i64) as u32;
    (tx, ty)
}

/// Returns `(north_lat, west_lon, south_lat, east_lon)` bounds of slippy tile `(z, x, y)`.
pub fn tile_bounds_lat_lon(z: u8, x: u32, y: u32) -> (f64, f64, f64, f64) {
    let zc = z.min(MAX_MAP_ZOOM);
    let n = (1u32 << zc) as f64;
    let west = (x as f64 / n) * 360.0 - 180.0;
    let east = ((x + 1) as f64 / n) * 360.0 - 180.0;
    let north_n = std::f64::consts::PI * (1.0 - 2.0 * (y as f64 / n));
    let south_n = std::f64::consts::PI * (1.0 - 2.0 * ((y + 1) as f64 / n));
    let north = north_n.sinh().atan().to_degrees();
    let south = south_n.sinh().atan().to_degrees();
    (north, west, south, east)
}

/// Encodes `(z, x, y)` into a length-`z` base-4 Web Mercator QuadKey (`'0'..'3'`).
/// At `z == 0`, returns `""`.
pub fn tile_to_quadkey(z: u8, x: u32, y: u32) -> String {
    let zc = z.min(MAX_MAP_ZOOM);
    if zc == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(zc as usize);
    for i in (0..zc).rev() {
        let mut digit = b'0';
        if ((x >> i) & 1) != 0 {
            digit += 1;
        }
        if ((y >> i) & 1) != 0 {
            digit += 2;
        }
        out.push(digit as char);
    }
    out
}

/// Decodes a base-4 QuadKey string (`""` for `z=0`, `"0".."3"` for `z=1..=18`) into `(z, x, y)`.
pub fn quadkey_to_tile(qk: &str) -> Option<(u8, u32, u32)> {
    let trimmed = qk.trim();
    if trimmed.len() > MAX_MAP_ZOOM as usize {
        return None;
    }
    let mut x = 0u32;
    let mut y = 0u32;
    for b in trimmed.bytes() {
        x <<= 1;
        y <<= 1;
        match b {
            b'0' => {}
            b'1' => x |= 1,
            b'2' => y |= 1,
            b'3' => {
                x |= 1;
                y |= 1;
            }
            _ => return None,
        }
    }
    Some((trimmed.len() as u8, x, y))
}

/// Returns `true` if `prefix` is a valid `Δz = 2` spatial cell prefix (`""` for root `z=0..2`,
/// or an even-length base-4 string of length `2, 4, ..., 16`).
pub fn is_valid_cell_prefix(prefix: &str) -> bool {
    prefix.len() <= 16
        && prefix.len() % 2 == 0
        && prefix.bytes().all(|b| matches!(b, b'0'..=b'3'))
}

/// Canonical keyed-stream key for a spatial QuadKey cell (`"maps:root"` for `""`, else `"maps:q:<prefix>"`).
pub fn cell_stream_key(prefix: &str) -> String {
    if prefix.is_empty() {
        "maps:root".to_string()
    } else {
        format!("maps:q:{prefix}")
    }
}

/// Human-readable stream title for a spatial QuadKey cell.
pub fn cell_stream_title(prefix: &str) -> String {
    if prefix.is_empty() {
        "OSM Map Tiles Root (z0..2)".to_string()
    } else {
        let l = prefix.len();
        format!("OSM Map Tiles {prefix} (z{}..{})", l + 1, l + 2)
    }
}

/// Returns the `Δz = 2` cell prefix (`""`, `q2`, `q4`, ..., `q16`) whose stream stores `(z, x, y)`.
pub fn owning_cell_prefix(z: u8, x: u32, y: u32) -> String {
    let zc = z.min(MAX_MAP_ZOOM);
    if zc <= 2 {
        return String::new();
    }
    let qk = tile_to_quadkey(zc, x, y);
    let even_len = (((zc as usize) - 1) / 2) * 2;
    qk[..even_len].to_string()
}

/// Returns the ancestor cell prefixes from root `""` down to `cell_prefix` (inclusive).
pub fn cell_ancestor_prefixes(cell_prefix: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let clean = cell_prefix.trim();
    let max_even = (clean.len().min(16) / 2) * 2;
    let mut len = 2usize;
    while len <= max_even {
        out.push(clean[..len].to_string());
        len += 2;
    }
    out
}

/// Lists progressive zoom tiers of `(z, x, y, quadkey)` tiles belonging to `cell_prefix`:
/// - `""` (`maps:root`): Tier 0 (`z=0`, 1 tile), Tier 1 (`z=1`, 4 tiles), Tier 2 (`z=2`, 16 tiles) = 21 tiles.
/// - Even `prefix` of length `L` (`2..=16`): Tier 0 (`z=L+1`, 4 tiles), Tier 1 (`z=L+2`, 16 tiles) = 20 tiles.
pub fn cell_zoom_tiers(cell_prefix: &str) -> Option<Vec<Vec<(u8, u32, u32, String)>>> {
    if !is_valid_cell_prefix(cell_prefix) {
        return None;
    }
    if cell_prefix.is_empty() {
        let tier0 = vec![(0u8, 0u32, 0u32, String::new())];
        let mut tier1 = Vec::with_capacity(4);
        for d0 in ['0', '1', '2', '3'] {
            let qk = d0.to_string();
            let (z, x, y) = quadkey_to_tile(&qk)?;
            tier1.push((z, x, y, qk));
        }
        let mut tier2 = Vec::with_capacity(16);
        for d0 in ['0', '1', '2', '3'] {
            for d1 in ['0', '1', '2', '3'] {
                let qk = format!("{d0}{d1}");
                let (z, x, y) = quadkey_to_tile(&qk)?;
                tier2.push((z, x, y, qk));
            }
        }
        Some(vec![tier0, tier1, tier2])
    } else {
        let mut tier_a = Vec::with_capacity(4);
        for d0 in ['0', '1', '2', '3'] {
            let qk = format!("{cell_prefix}{d0}");
            let (z, x, y) = quadkey_to_tile(&qk)?;
            tier_a.push((z, x, y, qk));
        }
        let mut tier_b = Vec::with_capacity(16);
        for d0 in ['0', '1', '2', '3'] {
            for d1 in ['0', '1', '2', '3'] {
                let qk = format!("{cell_prefix}{d0}{d1}");
                let (z, x, y) = quadkey_to_tile(&qk)?;
                tier_b.push((z, x, y, qk));
            }
        }
        Some(vec![tier_a, tier_b])
    }
}

/// Lists the 16 child `(child_prefix, min_zoom, max_zoom)` spatial substreams of `cell_prefix`
/// (or empty Vec when `cell_prefix.len() == 16`, which is the `z=17..18` leaf tier).
pub fn cell_child_prefixes(cell_prefix: &str) -> Vec<(String, u8, u8)> {
    if !is_valid_cell_prefix(cell_prefix) || cell_prefix.len() >= 16 {
        return Vec::new();
    }
    let min_z = (cell_prefix.len() as u8) + 3;
    let max_z = min_z + 1;
    let mut out = Vec::with_capacity(16);
    for d0 in ['0', '1', '2', '3'] {
        for d1 in ['0', '1', '2', '3'] {
            out.push((format!("{cell_prefix}{d0}{d1}"), min_z, max_z));
        }
    }
    out
}

/// Deterministically derives the unencrypted public `Stream` capability association and `stream_id`
/// for `(publisher_root, cell_prefix)`.
pub fn derive_map_cell_stream_cap_item(
    publisher_root: &str,
    cell_prefix: &str,
) -> Result<(String, Item), String> {
    let skey = cell_stream_key(cell_prefix);
    let cap = derive_public_keyed_stream_cap(publisher_root, &skey)?;
    let sid = cap.stream_id.clone();
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Stream")),
        (fit!("id"), sid.clone().fit()),
        (fit!("pubkey"), cap.pubkey.to_vec().fit()),
        (fit!("encrypted"), false.fit()),
    ];
    if let Some(sh) = cap.script_hash {
        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(rid) = cap.root_id {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    Ok((sid, assoc::Association::derive_iter(pairs).fit()))
}

fn extract_valid_publisher_digest(val: &Item) -> Option<String> {
    match val {
        Item::Bytes(b) if b.len() == 32 => Some(encode_b64(b)),
        _ => item_as_str(val)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && decode_digest_32(s).is_ok()),
    }
}

fn extract_pub_root_from_raw_props(raw: &str) -> Option<String> {
    for marker in [
        "\"tile_publisher\":\"",
        "\"tile-publisher\":\"",
        "[pub-root [\"",
        "[tile_publisher \"",
        "[tile-publisher \"",
    ] {
        let mut search = raw;
        while let Some(idx) = search.find(marker) {
            let after = &search[idx + marker.len()..];
            if let Some(end_q) = after.find('"') {
                let cand = after[..end_q].trim();
                if !cand.is_empty() && decode_digest_32(cand).is_ok() {
                    return Some(cand.to_string());
                }
                search = &after[end_q + 1..];
            } else {
                break;
            }
        }
    }
    None
}

fn extract_tile_publisher_from_item_rec(item: &Item, depth: usize) -> Option<String> {
    if depth > 6 {
        return None;
    }
    if let Some(entries) = extract_assoc_entries(item) {
        if let Some(pub_r) = entries
            .get("tile_publisher")
            .or_else(|| entries.get("tile-publisher"))
            .and_then(extract_valid_publisher_digest)
        {
            return Some(pub_r);
        }
        if let Some(prog_item) = entries.get("program") {
            let emitted = prog_item.emit();
            if let Some(pub_r) = extract_pub_root_from_raw_props(&emitted) {
                return Some(pub_r);
            }
        }
        for key in ["content", "flight_map", "map", "value", "payload"] {
            if let Some(sub) = entries.get(key) {
                if let Some(pub_r) = extract_tile_publisher_from_item_rec(sub, depth + 1) {
                    return Some(pub_r);
                }
            }
        }
    } else if let Item::List(list) = item {
        for elem in list.iter().take(16) {
            if let Some(pub_r) = extract_tile_publisher_from_item_rec(elem, depth + 1) {
                return Some(pub_r);
            }
        }
    }
    None
}

/// Discovers the active `🗺️ Map Tiles` publisher root address and `maps:root` stream ID from
/// environment override or SQLite (`Message`/`Map`/`Weave` properties carrying `tile_publisher`,
/// `weave_world_map`, `MapTile`/`MapSubstream` replicas, or followed `"Map Tiles"` profiles) so
/// `share-location` and `location map-card` load QuadKey tiles even before `World Map` is opened
/// or after 2-day GC.
pub(crate) fn resolve_default_map_tile_source_from_store(
    store: &graph_store::GraphStore,
) -> (Option<String>, Option<String>) {
    let finalize = |pub_root: String| -> (Option<String>, Option<String>) {
        let root_sid = derive_map_cell_stream_cap_item(&pub_root, "")
            .ok()
            .map(|(sid, _)| sid);
        (Some(pub_root), root_sid)
    };

    if let Ok(env_pub) = std::env::var("SUBVERSE_MAPS_PUBLISHER_ROOT") {
        let trimmed = env_pub.trim();
        if !trimmed.is_empty() && decode_digest_32(trimmed).is_ok() {
            return finalize(trimmed.to_string());
        }
    }

    let conn = store.connection();

    // 1. Any node (`Message` wrapping a `FlightStatus` map, custom `Weave`, standalone `Map`, etc.)
    //    carrying an explicit `tile_publisher` / `tile-publisher` / `pub-root` in `properties`.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT properties FROM current_nodes
         WHERE properties LIKE '%tile_publisher%'
            OR properties LIKE '%tile-publisher%'
            OR properties LIKE '%pub-root%'
         ORDER BY _row_id DESC LIMIT 24",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for props in rows.flatten() {
                if let Some(pub_r) = extract_pub_root_from_raw_props(&props) {
                    return finalize(pub_r);
                }
                if let Some(it) = mapper::item_from_properties_json(&props) {
                    if let Some(pub_r) = extract_tile_publisher_from_item_rec(&it, 0) {
                        return finalize(pub_r);
                    }
                }
            }
        }
    }

    // 2. Child `Stream` input cap on `weave_world_map` (`root-id` / `script-hash` or `stream_info`),
    //    followed by `weave_world_map`'s public `_asserter`.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT properties FROM current_nodes
         WHERE id LIKE 'weave_world_map/%' AND type = 'Stream'
         ORDER BY _row_id DESC LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for props in rows.flatten() {
                if let Some(entries) =
                    mapper::item_from_properties_json(&props).and_then(|it| extract_assoc_entries(&it))
                {
                    if let Some(pub_r) = entries
                        .get("root-id")
                        .or_else(|| entries.get("root_id"))
                        .or_else(|| entries.get("script-hash"))
                        .or_else(|| entries.get("script_hash"))
                        .and_then(extract_valid_publisher_digest)
                    {
                        return finalize(pub_r);
                    }
                    if let Some(sid) = entries.get("id").and_then(item_as_str) {
                        if let Ok(inf) = store.stream_info(sid.trim()) {
                            if let Some(rid) = inf.root_id {
                                return finalize(encode_b64(&rid));
                            }
                        }
                    }
                }
            }
        }
    }

    if let Ok(mut stmt) = conn.prepare(
        "SELECT _asserter, properties FROM current_nodes
         WHERE type = 'Weave' AND (id = 'weave_world_map' OR name = 'World Map')
         ORDER BY _row_id DESC LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            let mut asserter_fallback: Option<String> = None;
            for (asserter, props) in rows.flatten() {
                if let Some(pub_r) = extract_pub_root_from_raw_props(&props) {
                    return finalize(pub_r);
                }
                if let Some(it) = mapper::item_from_properties_json(&props) {
                    if let Some(pub_r) = extract_tile_publisher_from_item_rec(&it, 0) {
                        return finalize(pub_r);
                    }
                }
                let trimmed_a = asserter.trim();
                if asserter_fallback.is_none()
                    && !trimmed_a.is_empty()
                    && decode_digest_32(trimmed_a).is_ok()
                {
                    asserter_fallback = Some(trimmed_a.to_string());
                }
            }
            if let Some(pub_r) = asserter_fallback {
                return finalize(pub_r);
            }
        }
    }

    // 3. Most recent `MapTile` or `MapSubstream` replica in `current_nodes`.
    if let Ok(asserter) = conn.query_row(
        "SELECT _asserter FROM current_nodes
         WHERE type IN ('MapTile', 'MapSubstream')
           AND _asserter IS NOT NULL AND _asserter <> ''
         ORDER BY _row_id DESC LIMIT 1",
        [],
        |r| r.get::<_, String>(0),
    ) {
        let trimmed = asserter.trim();
        if !trimmed.is_empty() && decode_digest_32(trimmed).is_ok() {
            return finalize(trimmed.to_string());
        }
    }

    // 4. Followed or local `SubverseIdentity` profile whose display name is `"Map Tiles"`.
    if let Ok(mut stmt) = conn.prepare(
        "SELECT _asserter, name, properties FROM current_nodes
         WHERE type = 'SubverseIdentity'
           AND (name = 'Map Tiles' OR properties LIKE '%Map Tiles%')
         ORDER BY _row_id DESC LIMIT 8",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) {
            for (asserter, col_name, props) in rows.flatten() {
                let entries_opt =
                    mapper::item_from_properties_json(&props).and_then(|it| extract_assoc_entries(&it));
                let disp = entries_opt
                    .as_ref()
                    .and_then(|e| {
                        e.get("display_name")
                            .or_else(|| e.get("name"))
                            .and_then(item_as_str)
                    })
                    .unwrap_or_else(|| col_name.clone());
                if disp.trim().eq_ignore_ascii_case("Map Tiles") {
                    if let Some(addr) = entries_opt
                        .as_ref()
                        .and_then(|e| e.get("address").and_then(extract_valid_publisher_digest))
                    {
                        return finalize(addr);
                    }
                    let trimmed_a = asserter.trim();
                    if !trimmed_a.is_empty() && decode_digest_32(trimmed_a).is_ok() {
                        return finalize(trimmed_a.to_string());
                    }
                }
            }
        }
    }

    (None, None)
}

pub(crate) fn resolve_default_map_tile_source(db_path: &Path) -> (Option<String>, Option<String>) {
    if let Ok(env_pub) = std::env::var("SUBVERSE_MAPS_PUBLISHER_ROOT") {
        let trimmed = env_pub.trim();
        if !trimmed.is_empty() && decode_digest_32(trimmed).is_ok() {
            let root_sid = derive_map_cell_stream_cap_item(trimmed, "")
                .ok()
                .map(|(sid, _)| sid);
            return (Some(trimmed.to_string()), root_sid);
        }
    }
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return (None, None);
    };
    let store = kcats_db::lock_shared_store(&shared);
    resolve_default_map_tile_source_from_store(&store)
}

/// Computes an automatic `(center_lat, center_lon, zoom)` fitting a set of `(lat, lon)` coordinates
/// inside a `width_px × height_px` viewport with padding.
pub fn auto_fit_bounds_camera(
    points: &[(f64, f64)],
    width_px: f64,
    height_px: f64,
) -> (f64, f64, f64) {
    if points.is_empty() {
        return (20.0, 0.0, 2.0);
    }
    if points.len() == 1 {
        let (lat, lon) = points[0];
        return (clamp_mercator_lat(lat), wrap_mercator_lon(lon), 13.0);
    }
    let mut min_lat = f64::INFINITY;
    let mut max_lat = f64::NEG_INFINITY;
    let mut min_lon = f64::INFINITY;
    let mut max_lon = f64::NEG_INFINITY;
    for &(lat, lon) in points {
        let clat = clamp_mercator_lat(lat);
        let wlon = wrap_mercator_lon(lon);
        min_lat = min_lat.min(clat);
        max_lat = max_lat.max(clat);
        min_lon = min_lon.min(wlon);
        max_lon = max_lon.max(wlon);
    }
    let center_lat = (min_lat + max_lat) * 0.5;
    let center_lon = (min_lon + max_lon) * 0.5;
    let usable_w = (width_px - 96.0).max(160.0);
    let usable_h = (height_px - 96.0).max(140.0);

    let mut chosen_z = 2.0;
    for z_int in (2..=15).rev() {
        let z = z_int as f64;
        let (x0, y0) = lat_lon_to_world_px(max_lat, min_lon, z);
        let (x1, y1) = lat_lon_to_world_px(min_lat, max_lon, z);
        let dx = (x1 - x0).abs();
        let dy = (y1 - y0).abs();
        if dx <= usable_w && dy <= usable_h {
            chosen_z = z;
            break;
        }
    }
    (center_lat, center_lon, chosen_z)
}

// ---------------------------------------------------------------------------
// Client-Side Lazy QuadKey Viewport Tile Resolver (`MapTileManager`)
// ---------------------------------------------------------------------------

const MAX_ACTIVE_CELLS_PER_MAP: usize = 96;
const MAX_VISIBLE_LEAF_CELLS: usize = 16;
const MAX_CACHED_PNG_TILES: usize = 512;
const MAX_PARALLEL_TILE_BLOB_SYNCS: usize = 8;
const ZOOM_SETTLE_DEBOUNCE_MS: u64 = 160;

#[derive(Default)]
struct ViewportCellSubscriptions {
    /// MRU-ordered `(stream_id, cell_prefix)` held via `dynamic_stream_refs` for this `map_id`.
    mru_cells: std::collections::VecDeque<(String, String)>,
    last_target_z: Option<u8>,
    zoom_changed_at: Option<Instant>,
    zoom_seq: u64,
}

#[derive(Default)]
struct MapTileManagerInner {
    png_lru: std::collections::VecDeque<((String, u8, u32, u32), Vec<u8>)>,
    viewports: HashMap<String, ViewportCellSubscriptions>,
    inflight_blobs: HashSet<[u8; 32]>,
    last_follow_at: HashMap<String, Instant>,
}

impl MapTileManagerInner {
    fn get_cached_png(&mut self, pub_key: &str, z: u8, x: u32, y: u32) -> Option<Vec<u8>> {
        let key = (pub_key.to_string(), z, x, y);
        if let Some(pos) = self.png_lru.iter().position(|(k, _)| k == &key) {
            let entry = self.png_lru.remove(pos)?;
            let bytes = entry.1.clone();
            self.png_lru.push_back(entry);
            return Some(bytes);
        }
        None
    }

    fn put_cached_png(&mut self, pub_key: &str, z: u8, x: u32, y: u32, bytes: Vec<u8>) {
        let key = (pub_key.to_string(), z, x, y);
        if let Some(pos) = self.png_lru.iter().position(|(k, _)| k == &key) {
            self.png_lru.remove(pos);
        }
        self.png_lru.push_back((key, bytes));
        while self.png_lru.len() > MAX_CACHED_PNG_TILES {
            self.png_lru.pop_front();
        }
    }
}

pub(crate) struct MapTileManager {
    inner: Mutex<MapTileManagerInner>,
}

impl MapTileManager {
    pub(crate) fn new() -> Self {
        Self {
            inner: Mutex::new(MapTileManagerInner::default()),
        }
    }

    pub(crate) fn clear_tile_cache(&self) {
        if let Ok(mut g) = self.inner.lock() {
            g.png_lru.clear();
            g.last_follow_at.clear();
        }
    }

    pub(crate) fn has_any_held_stream(&self, sids: &HashSet<String>) -> bool {
        let Ok(g) = self.inner.lock() else {
            return false;
        };
        g.viewports
            .values()
            .any(|vp| vp.mru_cells.iter().any(|(sid, _)| sids.contains(sid)))
    }

    pub(crate) fn close_viewport(&self, node: &SubverseNode, map_id: &str) {
        let released: Vec<String> = {
            let Ok(mut g) = self.inner.lock() else {
                return;
            };
            let sids: Vec<String> = g
                .viewports
                .remove(map_id)
                .map(|vp| vp.mru_cells.into_iter().map(|(sid, _)| sid).collect())
                .unwrap_or_default();
            for s in &sids {
                g.last_follow_at.remove(s);
            }
            sids
        };
        if released.is_empty() {
            return;
        }
        let (peer_assoc, to_unfollow) = {
            let mut sg = node.inner.lock().unwrap();
            let unf = decrement_dynamic_stream_refs_locked(&mut sg, released);
            (sg.peer_assoc.clone(), unf)
        };
        if !to_unfollow.is_empty() {
            TOKIO_RT.spawn(async move {
                for sid in to_unfollow {
                    let _ = kcats_p2p::stream_unfollow(peer_assoc.clone(), sid.fit())
                        .into_future()
                        .await;
                }
            });
        }
    }

    pub(crate) fn viewport_tiles(
        &self,
        node: &SubverseNode,
        query: MapViewportQuery,
    ) -> Vec<MapRenderedTile> {
        let w = (query.width_px.clamp(64, 4096)) as f64;
        let h = (query.height_px.clamp(64, 4096)) as f64;
        let zoom = if query.zoom.is_finite() {
            query.zoom.clamp(0.0, MAX_MAP_ZOOM as f64)
        } else {
            2.0
        };
        let target_z = (zoom.round() as i32).clamp(0, MAX_MAP_ZOOM as i32) as u8;
        let n = 1u32 << target_z;
        let scale = 2.0_f64.powf(zoom - (target_z as f64));
        let half_w_z = (w * 0.5) / scale;
        let half_h_z = (h * 0.5) / scale;
        let (cx_world, cy_world) =
            lat_lon_to_world_px(query.center_lat, query.center_lon, target_z as f64);

        let min_tx_raw = ((cx_world - half_w_z) / TILE_SIZE_PX).floor() as i64;
        let mut max_tx_raw = ((cx_world + half_w_z) / TILE_SIZE_PX).floor() as i64;
        if max_tx_raw - min_tx_raw >= (n as i64) {
            max_tx_raw = min_tx_raw + (n as i64) - 1;
        }
        let max_idx = (n as i64) - 1;
        let min_ty = (((cy_world - half_h_z) / TILE_SIZE_PX).floor() as i64).clamp(0, max_idx) as u32;
        let max_ty = (((cy_world + half_h_z) / TILE_SIZE_PX).floor() as i64).clamp(0, max_idx) as u32;

        let center_tx_f = cx_world / TILE_SIZE_PX - 0.5;
        let center_ty_f = cy_world / TILE_SIZE_PX - 0.5;
        let n_f = n as f64;
        let mut visible_coords: Vec<(u32, u32)> = Vec::new();
        for ty in min_ty..=max_ty {
            for tx_i in min_tx_raw..=max_tx_raw {
                let tx = tx_i.rem_euclid(n as i64) as u32;
                visible_coords.push((tx, ty));
            }
        }
        // Order visible tiles center-outward so center crosshair tiles & blobs render and sync first.
        visible_coords.sort_by(|&(ax, ay), &(bx, by)| {
            let adx = {
                let raw = (ax as f64 - center_tx_f).abs();
                raw.min(n_f - raw)
            };
            let ady = (ay as f64 - center_ty_f).abs();
            let bdx = {
                let raw = (bx as f64 - center_tx_f).abs();
                raw.min(n_f - raw)
            };
            let bdy = (by as f64 - center_ty_f).abs();
            (adx * adx + ady * ady)
                .partial_cmp(&(bdx * bdx + bdy * bdy))
                .unwrap_or(std::cmp::Ordering::Equal)
        });

        // Collect all candidate `(z, x, y)` IDs including ancestors `0..=target_z` for seamless fallback.
        let mut candidate_tile_ids: HashSet<String> = HashSet::new();
        for &(tx, ty) in &visible_coords {
            for anc_z in 0..=target_z {
                let shift = target_z - anc_z;
                let ax = tx >> shift;
                let ay = ty >> shift;
                candidate_tile_ids.insert(format!("tile:{anc_z}:{ax}:{ay}"));
            }
        }

        // Resolve publisher root and inspect SQLite + local CAS BlobStore in one brief lock.
        struct DbTileEntry {
            stream_id: String,
            blob_item: Option<Item>,
            merkle_root: Option<[u8; 32]>,
            local_bytes: Option<Vec<u8>>,
        }

        let mut resolved_publisher = query
            .tile_publisher
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && decode_digest_32(s).is_ok())
            .map(ToOwned::to_owned)
            .or_else(|| {
                std::env::var("SUBVERSE_MAPS_PUBLISHER_ROOT")
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && decode_digest_32(s).is_ok())
            });

        let mut db_tiles: HashMap<(u8, u32, u32), DbTileEntry> = HashMap::new();
        let mut local_tree_sizes: HashMap<String, u64> = HashMap::new();

        let mut pub_root_followed = false;
        if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
            let store = kcats_db::lock_shared_store(&shared);
            if resolved_publisher.is_none() {
                if let Some(ref root_sid) = query
                    .tile_root_stream_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if let Ok(inf) = store.stream_info(root_sid) {
                        if let Some(rid) = inf.root_id {
                            resolved_publisher = Some(encode_b64(&rid));
                        }
                    }
                }
            }
            if resolved_publisher.is_none() {
                resolved_publisher = resolve_default_map_tile_source_from_store(&store).0;
            }

            if !candidate_tile_ids.is_empty() {
                let id_vec: Vec<String> = candidate_tile_ids.into_iter().collect();
                if let Ok(ids_json) = serde_json::to_string(&id_vec) {
                    if let Ok(mut stmt) = store.connection().prepare(
                        "SELECT id, _stream_id, properties FROM current_nodes
                         WHERE type = 'MapTile' AND id IN (SELECT value FROM json_each(?1))",
                    ) {
                        if let Ok(rows) = stmt.query_map([ids_json.as_str()], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        }) {
                            for (tid, sid, props) in rows.flatten() {
                                let mut parts = tid.split(':');
                                let ("tile", Some(zs), Some(xs), Some(ys)) = (
                                    parts.next().unwrap_or(""),
                                    parts.next(),
                                    parts.next(),
                                    parts.next(),
                                ) else {
                                    continue;
                                };
                                let (Ok(z), Ok(x), Ok(y)) =
                                    (zs.parse::<u8>(), xs.parse::<u32>(), ys.parse::<u32>())
                                else {
                                    continue;
                                };
                                if let Some(ref pub_r) = resolved_publisher {
                                    if let Ok((expected_sid, _)) =
                                        derive_map_cell_stream_cap_item(
                                            pub_r,
                                            &owning_cell_prefix(z, x, y),
                                        )
                                    {
                                        if sid != expected_sid {
                                            continue;
                                        }
                                    }
                                }
                                let item_opt = mapper::item_from_properties_json(&props);
                                let entries_opt = item_opt.as_ref().and_then(extract_assoc_entries);
                                let blob_item = entries_opt
                                    .as_ref()
                                    .and_then(|e| e.get("blob_ref").cloned());
                                let blob_ref_opt = blob_item
                                    .as_ref()
                                    .and_then(|bi| kcats_db::blob_ref_from_item(bi).ok());
                                let merkle_root = blob_ref_opt.as_ref().map(|br| br.merkle_root);
                                let local_bytes = if let Some(ref br) = blob_ref_opt {
                                    let _ = store.register_blob_manifest(br);
                                    if store
                                        .blob_status(&br.merkle_root)
                                        .ok()
                                        .flatten()
                                        .is_some_and(|st| st.complete)
                                    {
                                        store.read_blob_all(&br.merkle_root, None).ok()
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                };
                                db_tiles.insert(
                                    (z, x, y),
                                    DbTileEntry {
                                        stream_id: sid,
                                        blob_item,
                                        merkle_root,
                                        local_bytes,
                                    },
                                );
                            }
                        }
                    }
                }
            }

            // Touch `last_accessed_at` for viewed replica streams & blobs so active regions stay warm,
            // and inspect `tree_size` along visible QuadKey ancestor chains.
            let mut touched_sids: HashSet<String> = HashSet::new();
            for entry in db_tiles.values() {
                if touched_sids.insert(entry.stream_id.clone()) {
                    let _ = store.touch_stream_access(&entry.stream_id, None);
                }
                if let Some(ref mr) = entry.merkle_root {
                    if entry.local_bytes.is_some() {
                        let _ = store.touch_blob_access(mr, None);
                    }
                }
            }
            if let Some(ref pub_r) = resolved_publisher {
                pub_root_followed = store
                    .connection()
                    .query_row(
                        "SELECT followed FROM identities WHERE identifier = ?1",
                        [pub_r.as_str()],
                        |r| r.get::<_, i64>(0),
                    )
                    .map(|v| v != 0)
                    .unwrap_or(false);
                let mut check_prefixes: HashSet<String> = HashSet::new();
                for &(tx, ty) in &visible_coords {
                    let leaf_pfx = owning_cell_prefix(target_z, tx, ty);
                    for anc in cell_ancestor_prefixes(&leaf_pfx) {
                        check_prefixes.insert(anc);
                    }
                }
                for pfx in check_prefixes {
                    if let Ok((sid, _)) = derive_map_cell_stream_cap_item(pub_r, &pfx) {
                        let ts = store
                            .stream_info(&sid)
                            .map(|inf| inf.tree_size)
                            .unwrap_or(0);
                        local_tree_sizes.insert(sid, ts);
                    }
                }
            }
        }

        let pub_cache_key = resolved_publisher.clone().unwrap_or_default();
        let mut rendered: Vec<MapRenderedTile> = Vec::with_capacity(visible_coords.len());
        let mut blobs_to_fetch: Vec<([u8; 32], Item)> = Vec::new();
        let mut desired_cells: Vec<(String, String, Item)> = Vec::new();
        let mut seen_desired: HashSet<String> = HashSet::new();

        {
            let mut mg = self.inner.lock().unwrap();
            for &(tx, ty) in &visible_coords {
                let mut matched = false;
                for anc_z in (0..=target_z).rev() {
                    let shift = target_z - anc_z;
                    let ax = tx >> shift;
                    let ay = ty >> shift;

                    let png_opt = if let Some(cached) =
                        mg.get_cached_png(&pub_cache_key, anc_z, ax, ay)
                    {
                        Some(cached)
                    } else if let Some(db_e) = db_tiles.get(&(anc_z, ax, ay)) {
                        if let Some(ref bytes) = db_e.local_bytes {
                            mg.put_cached_png(&pub_cache_key, anc_z, ax, ay, bytes.clone());
                            Some(bytes.clone())
                        } else {
                            if let (Some(mr), Some(ref bi)) = (db_e.merkle_root, &db_e.blob_item) {
                                if mg.inflight_blobs.insert(mr) {
                                    blobs_to_fetch.push((mr, bi.clone()));
                                }
                            }
                            None
                        }
                    } else {
                        None
                    };

                    if let Some(png_bytes) = png_opt {
                        let (uv_min_x, uv_min_y, uv_max_x, uv_max_y) = if shift == 0 {
                            (0.0, 0.0, 1.0, 1.0)
                        } else {
                            let span = (1u32 << shift) as f32;
                            let mask = (1u32 << shift) - 1;
                            let sub_x = (tx & mask) as f32;
                            let sub_y = (ty & mask) as f32;
                            (
                                sub_x / span,
                                sub_y / span,
                                (sub_x + 1.0) / span,
                                (sub_y + 1.0) / span,
                            )
                        };
                        rendered.push(MapRenderedTile {
                            z: target_z,
                            x: tx,
                            y: ty,
                            source_z: anc_z,
                            source_x: ax,
                            source_y: ay,
                            uv_min_x,
                            uv_min_y,
                            uv_max_x,
                            uv_max_y,
                            png_bytes,
                        });
                        matched = true;
                        break;
                    }
                }
                let _ = matched;
            }

            // Determine QuadKey spatial substreams to follow along the top-down visible chains.
            if let Some(ref pub_r) = resolved_publisher {
                if let Ok(root_bytes) = decode_digest_32(pub_r) {
                    if !pub_root_followed {
                        let root_spec: Item = assoc::Association::derive_iter([
                            (fit!("id"), pub_r.clone().fit()),
                            (fit!("script-hash"), root_bytes.to_vec().fit()),
                            (fit!("root-id"), root_bytes.to_vec().fit()),
                            (fit!("kind"), fit!("root")),
                            (fit!("encrypted"), false.fit()),
                            (fit!("share"), true.fit()),
                        ])
                        .fit();
                        if seen_desired.insert(pub_r.clone()) {
                            desired_cells.push((pub_r.clone(), "__root__".to_string(), root_spec));
                        }
                    }
                    let mut leaf_prefixes: Vec<String> = Vec::new();
                    for &(tx, ty) in &visible_coords {
                        let pfx = owning_cell_prefix(target_z, tx, ty);
                        if !leaf_prefixes.contains(&pfx) {
                            leaf_prefixes.push(pfx);
                            if leaf_prefixes.len() >= MAX_VISIBLE_LEAF_CELLS {
                                break;
                            }
                        }
                    }
                    let any_leaf_unsynced = leaf_prefixes.iter().any(|lp| {
                        derive_map_cell_stream_cap_item(pub_r, lp)
                            .ok()
                            .is_some_and(|(sid, _)| {
                                local_tree_sizes.get(&sid).copied().unwrap_or(0) == 0
                            })
                    });
                    // Pipeline the unbroken QuadKey ancestor spine (`"" -> q2 -> ... -> leaf`)
                    // sorted shallow-to-deep (and center-outward within each depth) so:
                    //   1. Even after a fast multi-level zoom or Bridge restart, no intermediate
                    //      QuadKey level can ever be bypassed or self-evicted from `vp.mru_cells`.
                    //   2. `vp.mru_cells` places deepest center `leaf` cells at the MRU tail.
                    let mut candidate_cells: Vec<(usize, usize, String, String, Item)> = Vec::new();
                    for (leaf_idx, leaf) in leaf_prefixes.iter().enumerate() {
                        for anc in cell_ancestor_prefixes(leaf) {
                            let Ok((sid, cap_item)) = derive_map_cell_stream_cap_item(pub_r, &anc)
                            else {
                                break;
                            };
                            let is_leaf = anc == *leaf;
                            let is_unsynced = local_tree_sizes.get(&sid).copied().unwrap_or(0) == 0;
                            let keep_spine = any_leaf_unsynced && leaf_idx < 4;
                            if (is_leaf || is_unsynced || keep_spine || anc.is_empty())
                                && seen_desired.insert(sid.clone())
                            {
                                candidate_cells.push((anc.len(), leaf_idx, anc, sid, cap_item));
                            }
                        }
                    }
                    candidate_cells.sort_by(|a, b| {
                        a.0.cmp(&b.0)
                            .then_with(|| b.1.cmp(&a.1))
                            .then_with(|| a.2.cmp(&b.2))
                    });
                    for (_, _, anc, sid, cap_item) in candidate_cells {
                        desired_cells.push((sid, anc, cap_item));
                    }
                }
            }
        }

        // Reconcile MRU cell subscriptions for `query.map_id` (`<= 96` cells) with a 160ms
        // fast-zoom settle debounce so rapid pinch/wheel sweeps through intermediate zooms
        // do not flood the Bridge or drain its burst token bucket.
        if !desired_cells.is_empty() {
            let map_key = if query.map_id.trim().is_empty() {
                "default_map".to_string()
            } else {
                query.map_id.clone()
            };
            let mut newly_acquired_caps: Vec<(String, Item)> = Vec::new();
            let mut evicted_sids: Vec<String> = Vec::new();
            let mut schedule_settle_wakeup: Option<u64> = None;
            let now_inst = Instant::now();
            let any_desired_unsynced = desired_cells.iter().any(|(sid, pfx, _)| {
                pfx != "__root__" && local_tree_sizes.get(sid).copied().unwrap_or(0) == 0
            });
            {
                let mut mg = self.inner.lock().unwrap();
                let MapTileManagerInner {
                    ref mut viewports,
                    ref mut last_follow_at,
                    ..
                } = *mg;
                let vp = viewports.entry(map_key.clone()).or_default();
                let defer_for_fast_zoom = match vp.last_target_z {
                    None => {
                        vp.last_target_z = Some(target_z);
                        vp.zoom_changed_at = None;
                        false
                    }
                    Some(prev_z) if prev_z != target_z => {
                        vp.last_target_z = Some(target_z);
                        vp.zoom_changed_at = Some(now_inst);
                        vp.zoom_seq = vp.zoom_seq.wrapping_add(1);
                        schedule_settle_wakeup = Some(vp.zoom_seq);
                        true
                    }
                    Some(_) => vp.zoom_changed_at.is_some_and(|t| {
                        now_inst.duration_since(t) < Duration::from_millis(ZOOM_SETTLE_DEBOUNCE_MS)
                    }),
                };

                if !defer_for_fast_zoom {
                    vp.zoom_changed_at = None;
                    for (sid, pfx, cap_item) in desired_cells {
                        if pfx == "__root__" {
                            let due = last_follow_at.get(&sid).is_none_or(|t| {
                                now_inst.duration_since(*t) >= Duration::from_secs(2)
                            });
                            if due {
                                last_follow_at.insert(sid.clone(), now_inst);
                                newly_acquired_caps.push((String::new(), cap_item));
                            }
                            continue;
                        }
                        if let Some(pos) = vp.mru_cells.iter().position(|(s, _)| s == &sid) {
                            let existing = vp.mru_cells.remove(pos).unwrap();
                            vp.mru_cells.push_back(existing);
                            let is_unsynced =
                                local_tree_sizes.get(&sid).copied().unwrap_or(0) == 0;
                            if is_unsynced || any_desired_unsynced {
                                let retry_iv = if is_unsynced {
                                    Duration::from_secs(2)
                                } else {
                                    Duration::from_secs(5)
                                };
                                let due = last_follow_at
                                    .get(&sid)
                                    .is_none_or(|t| now_inst.duration_since(*t) >= retry_iv);
                                if due {
                                    last_follow_at.insert(sid, now_inst);
                                    newly_acquired_caps.push((String::new(), cap_item));
                                }
                            }
                        } else {
                            vp.mru_cells.push_back((sid.clone(), pfx));
                            last_follow_at.insert(sid.clone(), now_inst);
                            newly_acquired_caps.push((sid, cap_item));
                        }
                    }
                    while vp.mru_cells.len() > MAX_ACTIVE_CELLS_PER_MAP {
                        if let Some((old_sid, _)) = vp.mru_cells.pop_front() {
                            last_follow_at.remove(&old_sid);
                            evicted_sids.push(old_sid);
                        }
                    }
                }
            }

            if let Some(seq_snap) = schedule_settle_wakeup {
                let (weak_opt, fg_wid) = {
                    let sg = node.inner.lock().unwrap();
                    (sg.self_ref.clone(), sg.active_foreground_weave.clone())
                };
                if let Some(weak) = weak_opt {
                    let map_key_c = map_key.clone();
                    TOKIO_RT.spawn(async move {
                        tokio::time::sleep(Duration::from_millis(ZOOM_SETTLE_DEBOUNCE_MS + 15))
                            .await;
                        let Some(node_live) = weak.upgrade() else {
                            return;
                        };
                        let settled = if let Ok(mut mg) = node_live.map_tiles.inner.lock() {
                            if let Some(vp) = mg.viewports.get_mut(&map_key_c) {
                                if vp.zoom_seq == seq_snap {
                                    vp.zoom_changed_at = None;
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        } else {
                            false
                        };
                        if settled {
                            let wid = fg_wid.unwrap_or_else(|| "map_tiles".to_string());
                            node_live
                                .host
                                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                        }
                    });
                }
            }

            let (peer_assoc, active_owner, to_unfollow) = {
                let mut sg = node.inner.lock().unwrap();
                for (sid, _) in &newly_acquired_caps {
                    if !sid.is_empty() {
                        let _ = acquire_dynamic_stream_ref_locked(&mut sg, sid);
                    }
                }
                let unf = decrement_dynamic_stream_refs_locked(&mut sg, evicted_sids);
                (
                    sg.peer_assoc.clone(),
                    sg.active_root_address.clone(),
                    unf,
                )
            };

            if !newly_acquired_caps.is_empty() || !to_unfollow.is_empty() {
                let db_path = node.db_path.clone();
                TOKIO_RT.spawn(async move {
                    let mut batch_caps: Vec<Item> = Vec::with_capacity(newly_acquired_caps.len());
                    for (sid, cap_item) in newly_acquired_caps {
                        if !sid.is_empty() && !active_owner.is_empty() {
                            grant_stream_to_persona(&db_path, &active_owner, &sid);
                        }
                        batch_caps.push(cap_item);
                    }
                    if !batch_caps.is_empty() {
                        let peer_c = peer_assoc.clone();
                        let list_item: Item = List::derive_iter(batch_caps).fit();
                        let _ = kcats_db::with_scoped_db_path(
                            db_path.clone(),
                            kcats_p2p::stream_follow(peer_c, list_item).into_future(),
                        )
                        .await;
                    }
                    if !to_unfollow.is_empty() {
                        let peer_c = peer_assoc.clone();
                        let unf_list: Item = List::derive_iter(
                            to_unfollow.into_iter().map(|s| -> Item { s.fit() }),
                        )
                        .fit();
                        let _ = kcats_db::with_scoped_db_path(
                            db_path,
                            kcats_p2p::stream_unfollow(peer_c, unf_list).into_future(),
                        )
                        .await;
                    }
                });
            }
        }

        // Background download visible tile CAS blobs in parallel (`<= 6` concurrent transfers)
        // so one slow/missing tile never head-of-line blocks the rest of the viewport.
        if !blobs_to_fetch.is_empty() {
            let (peer_assoc, weak_opt, fg_wid) = {
                let sg = node.inner.lock().unwrap();
                (
                    sg.peer_assoc.clone(),
                    sg.self_ref.clone(),
                    sg.active_foreground_weave.clone(),
                )
            };
            let db_path = node.db_path.clone();
            let sem = Arc::new(tokio::sync::Semaphore::new(MAX_PARALLEL_TILE_BLOB_SYNCS));
            for (mr, blob_item) in blobs_to_fetch {
                let sem_c = sem.clone();
                let peer_c = peer_assoc.clone();
                let db_c = db_path.clone();
                let weak_c = weak_opt.clone();
                let fg_c = fg_wid.clone();
                TOKIO_RT.spawn(async move {
                    let _permit = sem_c.acquire_owned().await;
                    let _ = tokio::time::timeout(
                        Duration::from_secs(8),
                        kcats_db::with_scoped_db_path(
                            db_c,
                            kcats_p2p::blob_sync(peer_c, blob_item).into_future(),
                        ),
                    )
                    .await;
                    if let Some(ref weak) = weak_c {
                        if let Some(node_live) = weak.upgrade() {
                            if let Ok(mut mg) = node_live.map_tiles.inner.lock() {
                                mg.inflight_blobs.remove(&mr);
                            }
                            let wid = fg_c.unwrap_or_else(|| "map_tiles".to_string());
                            node_live
                                .host
                                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                        }
                    }
                });
            }
        }

        rendered
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quadkey_and_cell_hierarchy_roundtrip_across_all_zooms() {
        assert_eq!(tile_to_quadkey(0, 0, 0), "");
        assert_eq!(quadkey_to_tile(""), Some((0, 0, 0)));

        // Tokyo Station (~35.6812, 139.7671) across z = 0..=18
        for z in 0..=MAX_MAP_ZOOM {
            let (tx, ty) = lat_lon_to_tile(35.6812, 139.7671, z);
            let qk = tile_to_quadkey(z, tx, ty);
            assert_eq!(qk.len(), z as usize);
            assert_eq!(quadkey_to_tile(&qk), Some((z, tx, ty)));

            let cell = owning_cell_prefix(z, tx, ty);
            assert!(is_valid_cell_prefix(&cell));
            let tiers = cell_zoom_tiers(&cell).expect("valid cell tiers");
            let total_tiles: usize = tiers.iter().map(Vec::len).sum();
            assert_eq!(total_tiles, if cell.is_empty() { 21 } else { 20 });
            let found = tiers
                .iter()
                .flatten()
                .any(|&(tz, x, y, ref tqk)| tz == z && x == tx && y == ty && tqk == &qk);
            assert!(
                found,
                "tile ({z},{tx},{ty}) qk={qk} must exist in owning cell '{cell}'"
            );
        }

        // Verify world pixel <-> lat/lon inverse accuracy
        let (wx, wy) = lat_lon_to_world_px(-23.5505, -46.6333, 14.5);
        let (lat2, lon2) = world_px_to_lat_lon(wx, wy, 14.5);
        assert!((lat2 - (-23.5505)).abs() < 1e-5);
        assert!((lon2 - (-46.6333)).abs() < 1e-5);
    }
}
