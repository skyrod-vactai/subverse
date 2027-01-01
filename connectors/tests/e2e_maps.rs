use kcats::types::container::pipe::db as kcats_db;
use std::collections::{BTreeMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_connectors::register_connectors_module;
use subverse_core::maps::{cell_ancestor_prefixes, derive_map_cell_stream_cap_item, lat_lon_to_tile, owning_cell_prefix};
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, MapViewportQuery, NodeEvent,
    PlatformHost, SubverseNode,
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

fn make_tiny_png(r0: u8, g0: u8, b0: u8) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }
    fn adler32(bytes: &[u8]) -> u32 {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &x in bytes {
            a = (a + x as u32) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }
    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(tag);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }

    let w = 8u32;
    let h = 8u32;
    let mut raw = Vec::with_capacity(((w * 3 + 1) * h) as usize);
    for y in 0..h {
        raw.push(0u8);
        for x in 0..w {
            raw.push(r0.wrapping_add(x as u8));
            raw.push(g0.wrapping_add(y as u8));
            raw.push(b0);
        }
    }
    let mut zlib = vec![0x78, 0x01, 0x01];
    let len = raw.len() as u16;
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// Spawns a local loopback mock OSM tile HTTP server supporting `ETag` / `If-None-Match` `304`.
fn start_mock_osm_server() -> (String, Arc<AtomicUsize>, Arc<AtomicBool>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock OSM server");
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();

    let hits = Arc::new(AtomicUsize::new(0));
    let stop = Arc::new(AtomicBool::new(false));
    let hits_c = hits.clone();
    let stop_c = stop.clone();

    std::thread::spawn(move || {
        while !stop_c.load(Ordering::Relaxed) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let Ok(n) = stream.read(&mut buf) else {
                        continue;
                    };
                    if n == 0 {
                        continue;
                    }
                    hits_c.fetch_add(1, Ordering::SeqCst);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let first_line = req.lines().next().unwrap_or("");
                    let path = first_line.split_whitespace().nth(1).unwrap_or("/");
                    let clean = path.trim_start_matches('/').trim_end_matches(".png");
                    let parts: Vec<&str> = clean.split('/').collect();
                    let (z, x, y) = if parts.len() == 3 {
                        (
                            parts[0].parse::<u8>().unwrap_or(0),
                            parts[1].parse::<u32>().unwrap_or(0),
                            parts[2].parse::<u32>().unwrap_or(0),
                        )
                    } else {
                        (0, 0, 0)
                    };
                    let etag = format!("\"osm-{z}-{x}-{y}\"");
                    let has_matching_inm = req.lines().any(|l| {
                        let low = l.to_ascii_lowercase();
                        low.starts_with("if-none-match:") && l.contains(&etag)
                    });
                    if has_matching_inm {
                        let resp = format!(
                            "HTTP/1.1 304 Not Modified\r\nETag: {etag}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    } else {
                        let body = make_tiny_png(
                            (z as u8).wrapping_mul(13),
                            (x & 0xFF) as u8,
                            (y & 0xFF) as u8,
                        );
                        let hdr = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nETag: {etag}\r\nLast-Modified: Wed, 01 Jan 2027 00:00:00 GMT\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(hdr.as_bytes());
                        let _ = stream.write_all(&body);
                    }
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => break,
            }
        }
    });

    (
        format!("http://127.0.0.1:{port}/{{z}}/{{x}}/{{y}}.png"),
        hits,
        stop,
    )
}

fn temp_test_dir(tag: &str) -> PathBuf {
    let ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "subverse_maps_e2e_{tag}_{}_{}",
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
    let fallback = fallback_root.join("cache");
    std::fs::create_dir_all(&fallback).unwrap();
    fallback
}

fn resolve_schemas_dir() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    for c in [
        manifest_dir.join("../android/app/src/main/assets/schemas"),
        manifest_dir.join("../../graph_node/schemas"),
    ] {
        if c.exists() {
            return c;
        }
    }
    panic!("could not locate schemas directory");
}

fn boot_node(dir: &Path, name: &str, register_connectors: bool) -> Arc<SubverseNode> {
    let db_path = dir.join("subverse.db");
    let cache_dir = resolve_cache_dir(dir);
    let schemas_dir = resolve_schemas_dir();
    let host = Arc::new(TestHost::new());
    let node = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
            device_name: name.to_string(),
            listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
            relays: vec![],
            mdns: false,
            use_default_relay: false,
            relay_server: false,
        },
        host,
    );
    if register_connectors {
        register_connectors_module(&node).expect("register connectors module");
    }
    node
}

fn eval_ok(node: &SubverseNode, code: &str) -> Vec<String> {
    let outcome = node.eval_kcats("workspace".to_string(), code.to_string());
    assert!(
        outcome.ok,
        "kcats eval failed for `{code}`: {:?}",
        outcome.error_message
    );
    node.stack_items_edn()
}

fn wait_for_listen_addr(node: &SubverseNode) -> String {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        let status = node.peer_mesh_status();
        if let Some(addr) = status
            .listen_addrs
            .iter()
            .find(|a| a.contains("/ip4/127.0.0.1/tcp/"))
        {
            if addr.contains("/p2p/") {
                return addr.clone();
            }
            return format!("{addr}/p2p/{}", status.peer_id);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("node did not report a loopback listen address");
}

#[test]
fn e2e_cohosted_map_bridge_lazy_quadkey_zoom_mobile_expiry_and_zero_upstream_redownload() {
    let (tile_url, http_hits, stop_http) = start_mock_osm_server();
    let server_dir = temp_test_dir("server");
    let phone_dir = temp_test_dir("phone");

    let server = boot_node(&server_dir, "Subverse Bridge Daemon", true);
    let phone = boot_node(&phone_dir, "Mobile Client", false);

    let starter_root = server.public_identity().address.clone();
    let server_addr = wait_for_listen_addr(&server);
    let _phone_addr = wait_for_listen_addr(&phone);

    // Connect phone -> server on loopback
    eval_ok(
        &phone,
        &format!(r#"node [peer] 🔍 "{server_addr}" peer-connect 🗑️"#),
    );
    std::thread::sleep(Duration::from_millis(250));

    // 1. Co-host BOTH `Flight Status` and `Map Tiles` personas in the SAME server process!
    let flight_state = server_dir.join("flights_state.json");
    let start_edn = eval_ok(
        &server,
        &format!(
            r#"[[state-path "{}"]] publish-flight-service [persona] 🔍
               [[tile-url "{tile_url}"] [rps 250] [revalidate-days 60]] publish-map-service [persona] 🔍
               pair encodejson"#,
            flight_state.to_string_lossy()
        ),
    );
    let personas_pair: Vec<String> =
        serde_json::from_str(&serde_json::from_str::<String>(&start_edn[0]).unwrap()).unwrap();
    let flight_persona = personas_pair[0].clone();
    let map_persona = personas_pair[1].clone();
    assert_ne!(flight_persona, map_persona, "Flight Status and Map Tiles must have distinct personas");
    assert_ne!(map_persona, starter_root, "Map Tiles must be distinct from default persona");

    // Wait for `maps:root` (21 tiles + 16 MapSubstream children = 37 nodes) to finish seeding on server
    let (root_sid, _) = derive_map_cell_stream_cap_item(&map_persona, "").unwrap();
    let seed_deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let count: i64 = {
            let shared = kcats_db::open_shared_store(&server_dir.join("subverse.db")).unwrap();
            let store = kcats_db::lock_shared_store(&shared);
            store
                .connection()
                .query_row(
                    "SELECT COUNT(*) FROM current_nodes WHERE _stream_id = ?1 AND type = 'MapTile'",
                    [&root_sid],
                    |r| r.get(0),
                )
                .unwrap_or(0)
        };
        if count >= 21 {
            break;
        }
        assert!(
            Instant::now() < seed_deadline,
            "timed out waiting for maps:root 21 tiles on Bridge (got {count})"
        );
        std::thread::sleep(Duration::from_millis(80));
    }

    // 2. Client zooms directly to Tokyo Station (`35.6812, 139.7671`) at `zoom = 8.0`!
    //    `owning_cell_prefix(8, tx, ty)` is a 6-char `q6` cell (`"" -> q2 -> q4 -> q6`).
    let tokyo_lat = 35.6812;
    let tokyo_lon = 139.7671;
    let target_z = 8u8;
    let (tokyo_tx, tokyo_ty) = lat_lon_to_tile(tokyo_lat, tokyo_lon, target_z);
    let tokyo_cell_pfx = owning_cell_prefix(target_z, tokyo_tx, tokyo_ty);
    assert_eq!(tokyo_cell_pfx.len(), 6);
    let (tokyo_cell_sid, _) = derive_map_cell_stream_cap_item(&map_persona, &tokyo_cell_pfx).unwrap();

    let query = MapViewportQuery {
        map_id: "map_tokyo".to_string(),
        center_lat: tokyo_lat,
        center_lon: tokyo_lon,
        zoom: target_z as f64,
        width_px: 256,
        height_px: 256,
        tile_publisher: Some(map_persona.clone()),
        tile_root_stream_id: Some(root_sid.clone()),
    };

    let zoom_deadline = Instant::now() + Duration::from_secs(25);
    let exact_tokyo_tiles = loop {
        let tiles = phone.map_viewport_tiles(query.clone());
        let exact: Vec<_> = tiles
            .into_iter()
            .filter(|t| t.z == target_z && t.source_z == target_z && t.png_bytes.starts_with(b"\x89PNG"))
            .collect();
        if exact.iter().any(|t| t.x == tokyo_tx && t.y == tokyo_ty) {
            break exact;
        }
        if Instant::now() >= zoom_deadline {
            let server_streams: Vec<(String, i64)> = {
                let sh = kcats_db::open_shared_store(&server_dir.join("subverse.db")).unwrap();
                let st = kcats_db::lock_shared_store(&sh);
                let mut stmt = st
                    .connection()
                    .prepare("SELECT _stream_id, COUNT(*) FROM current_nodes WHERE type = 'MapTile' GROUP BY _stream_id")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .flatten()
                    .collect()
            };
            let phone_streams: Vec<(String, i64)> = {
                let sh = kcats_db::open_shared_store(&phone_dir.join("subverse.db")).unwrap();
                let st = kcats_db::lock_shared_store(&sh);
                let mut stmt = st
                    .connection()
                    .prepare("SELECT _stream_id, COUNT(*) FROM current_nodes WHERE type = 'MapTile' GROUP BY _stream_id")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                    .unwrap()
                    .flatten()
                    .collect()
            };
            let phone_idents: Vec<(String, i64, i64)> = {
                let sh = kcats_db::open_shared_store(&phone_dir.join("subverse.db")).unwrap();
                let st = kcats_db::lock_shared_store(&sh);
                let mut stmt = st
                    .connection()
                    .prepare("SELECT identifier, tree_size, followed FROM identities")
                    .unwrap();
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .unwrap()
                    .flatten()
                    .collect()
            };
            panic!(
                "timed out waiting for lazy QuadKey sync of Tokyo z={target_z} tile ({tokyo_tx},{tokyo_ty}) (cell={tokyo_cell_pfx} sid={tokyo_cell_sid} root_sid={root_sid}) on mobile client;\n  http_hits={}\n  server_map_streams={server_streams:?}\n  phone_map_streams={phone_streams:?}\n  phone_idents={phone_idents:?}\n  phone_peers={:?}",
                http_hits.load(Ordering::SeqCst),
                phone.peer_mesh_status().connected_peers
            );
        }
        std::thread::sleep(Duration::from_millis(120));
    };
    assert!(!exact_tokyo_tiles.is_empty());

    // 3. Prove spatial tree laziness: ONLY the visible QuadKey ancestor chains were synced on phone
    //    (sibling continents like `"00"`, `"21"`, and deeper street levels `z >= 9` remain 0 rows!).
    {
        let allowed_sids: HashSet<String> = {
            let mut s = HashSet::new();
            // A 256x256 viewport centered near a tile edge can touch up to 4 neighboring z=8 tiles
            for dx in -1i32..=1 {
                for dy in -1i32..=1 {
                    let nx = (tokyo_tx as i32 + dx).max(0) as u32;
                    let ny = (tokyo_ty as i32 + dy).max(0) as u32;
                    let lp = owning_cell_prefix(target_z, nx, ny);
                    for anc in cell_ancestor_prefixes(&lp) {
                        s.insert(derive_map_cell_stream_cap_item(&map_persona, &anc).unwrap().0);
                    }
                }
            }
            s
        };
        let shared_phone = kcats_db::open_shared_store(&phone_dir.join("subverse.db")).unwrap();
        let store_phone = kcats_db::lock_shared_store(&shared_phone);
        let mut stmt = store_phone
            .connection()
            .prepare("SELECT DISTINCT _stream_id FROM current_nodes WHERE type = 'MapTile'")
            .unwrap();
        let synced_sids: Vec<String> = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .flatten()
            .collect();
        assert!(
            !synced_sids.is_empty(),
            "phone must have synced MapTile streams along the Tokyo QuadKey chain"
        );
        for sid in &synced_sids {
            assert!(
                allowed_sids.contains(sid),
                "unexpected non-ancestor QuadKey stream '{sid}' synced! recursive auto-follow must be disabled for MapSubstream"
            );
        }
        let deeper_tiles: i64 = store_phone
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM current_nodes WHERE type = 'MapTile' AND CAST(json_extract(properties, '$.z') AS INTEGER) > ?1",
                [target_z as i64],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(deeper_tiles, 0, "unzoomed street-level tiles z > {target_z} must never be pre-fetched");
    }

    // 4. Close the mobile viewport and advance GC clock by 20 days (> 7 * 2-day half-life = 14 days)!
    phone.close_map_viewport("map_tokyo".to_string());
    std::thread::sleep(Duration::from_millis(200));

    let future_now_secs = (SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64)
        + 20 * 86_400;

    // Run GC at `future_now_secs` on BOTH the Bridge server and the mobile phone!
    let server_gc_edn = eval_ok(
        &server,
        &format!(r#"[] restore node [gc now] 🔍 [[now {future_now_secs}]] ask 📤 •🗑️ encodejson"#),
    );
    let server_gc: serde_json::Value =
        serde_json::from_str(&serde_json::from_str::<String>(&server_gc_edn[0]).unwrap()).unwrap();
    assert_eq!(
        server_gc["replica_streams_evicted"].as_i64(),
        Some(0),
        "Bridge server owns signing keys and must NOT evict its long-term cached map streams: {server_gc}"
    );
    assert_eq!(
        server_gc["blobs_deleted"].as_i64(),
        Some(0),
        "Bridge server must retain its warm CAS tile blobs across client half-life sweeps: {server_gc}"
    );

    let phone_gc_edn = eval_ok(
        &phone,
        &format!(r#"[] restore node [gc now] 🔍 [[now {future_now_secs}]] ask 📤 •🗑️ encodejson"#),
    );
    let phone_gc: serde_json::Value =
        serde_json::from_str(&serde_json::from_str::<String>(&phone_gc_edn[0]).unwrap()).unwrap();
    assert!(
        phone_gc["replica_streams_evicted"].as_i64().unwrap_or(0) >= 4,
        "Mobile client must evict expired local_cache QuadKey replica streams: {phone_gc}"
    );
    assert!(
        phone_gc["blobs_deleted"].as_i64().unwrap_or(0) > 0,
        "Mobile client must reclaim unreferenced CAS .blob files on tile expiry: {phone_gc}"
    );

    // Confirm Tokyo cell replica stream was reset to `tree_size == 0` on mobile client
    {
        let shared_phone = kcats_db::open_shared_store(&phone_dir.join("subverse.db")).unwrap();
        let store_phone = kcats_db::lock_shared_store(&shared_phone);
        let ts = store_phone
            .stream_info(&tokyo_cell_sid)
            .map(|i| i.tree_size)
            .unwrap_or(0);
        assert_eq!(
            ts, 0,
            "Evicted Tokyo replica stream must reset tree_size -> 0 so revisit triggers fresh P2P sync"
        );
    }

    // 5. Revisit Tokyo on the mobile client!
    //    Record upstream HTTP request count on the mock OSM server BEFORE revisiting:
    //    Bridge must serve the re-download completely from its warm cache (`0` extra OSM HTTP requests!).
    std::thread::sleep(Duration::from_millis(200));
    let upstream_hits_before_revisit = http_hits.load(Ordering::SeqCst);
    assert!(upstream_hits_before_revisit > 0);

    let revisit_deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let tiles = phone.map_viewport_tiles(query.clone());
        let hit = tiles.iter().any(|t| {
            t.z == target_z
                && t.source_z == target_z
                && t.x == tokyo_tx
                && t.y == tokyo_ty
                && t.png_bytes.starts_with(b"\x89PNG")
        });
        if hit {
            break;
        }
        assert!(
            Instant::now() < revisit_deadline,
            "timed out waiting for expired Tokyo tiles to re-download cleanly on revisit!"
        );
        std::thread::sleep(Duration::from_millis(120));
    }

    let upstream_hits_after_revisit = http_hits.load(Ordering::SeqCst);
    assert_eq!(
        upstream_hits_after_revisit, upstream_hits_before_revisit,
        "Bridge must serve returning clients from its warm local cache with 0 extra upstream HTTP requests!"
    );

    // 6. Fast pinch-zoom stress test: sweep rapidly through z=2 -> 5 -> 8 -> 11 -> 14 -> 16
    //    (10ms per intermediate frame, bypassing intermediate tile levels) over Washington DC
    //    (38.8977, -77.0365) on a 1080x1600 mobile viewport and prove z=16 street tiles converge!
    let dc_lat = 38.8977;
    let dc_lon = -77.0365;
    for sweep_z in [2.0, 5.0, 8.0, 11.0, 14.0, 16.0] {
        let _ = phone.map_viewport_tiles(MapViewportQuery {
            map_id: "map_fast_zoom_dc".to_string(),
            center_lat: dc_lat,
            center_lon: dc_lon,
            zoom: sweep_z,
            width_px: 1080,
            height_px: 1600,
            tile_publisher: Some(map_persona.clone()),
            tile_root_stream_id: Some(root_sid.clone()),
        });
        std::thread::sleep(Duration::from_millis(10));
    }

    let (dc_tx, dc_ty) = lat_lon_to_tile(dc_lat, dc_lon, 16);
    let dc_deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let tiles = phone.map_viewport_tiles(MapViewportQuery {
            map_id: "map_fast_zoom_dc".to_string(),
            center_lat: dc_lat,
            center_lon: dc_lon,
            zoom: 16.0,
            width_px: 1080,
            height_px: 1600,
            tile_publisher: Some(map_persona.clone()),
            tile_root_stream_id: Some(root_sid.clone()),
        });
        let center_sharp = tiles.iter().any(|t| {
            t.z == 16
                && t.source_z == 16
                && t.x == dc_tx
                && t.y == dc_ty
                && t.png_bytes.starts_with(b"\x89PNG")
        });
        if center_sharp {
            break;
        }
        assert!(
            Instant::now() < dc_deadline,
            "timed out waiting for fast-zoomed Washington DC z=16 tile ({dc_tx},{dc_ty}) after rapid z=2..16 sweep!"
        );
        std::thread::sleep(Duration::from_millis(200));
    }

    stop_http.store(true, Ordering::Relaxed);
    drop(phone);
    drop(server);
    let _ = std::fs::remove_dir_all(&phone_dir);
    let _ = std::fs::remove_dir_all(&server_dir);
}
