use kcats::types::container::pipe::db as kcats_db;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use subverse_connectors::register_connectors_module;
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, IntroPolicy, NodeEvent, PlatformHost,
    QrIntroStage, SubverseNode,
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
    let dir = std::env::temp_dir().join(format!(
        "subverse_flights_e2e_{tag}_{}_{}",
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
    if let Some(proj) = directories::ProjectDirs::from("org", "skyrod", "kcats") {
        let p = proj.cache_dir().to_path_buf();
        if p.exists() {
            return p;
        }
    }
    let fallback = fallback_root.join("cache");
    std::fs::create_dir_all(&fallback).unwrap();
    fallback
}

fn resolve_schemas_dir() -> PathBuf {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest_dir.join("../android/app/src/main/assets/schemas"),
        manifest_dir.join("../../graph_node/schemas"),
    ];
    for c in candidates {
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
fn e2e_flight_status_separate_persona_hybrid_cards_timeline_and_map_track_substream() {
    let server_dir = temp_test_dir("server");
    let phone_dir = temp_test_dir("phone");

    let server = boot_node(&server_dir, "Subverse Starter Content", true);
    let phone = boot_node(&phone_dir, "Traveler Phone", false);

    let starter_root = server.public_identity().address.clone();
    let server_addr = wait_for_listen_addr(&server);
    let _phone_addr = wait_for_listen_addr(&phone);

    // Connect mesh directly over loopback
    eval_ok(
        &phone,
        &format!(r#"node [peer] 🔍 "{server_addr}" peer-connect 🗑️"#),
    );
    std::thread::sleep(Duration::from_millis(300));

    let state_path = server_dir.join("flights_state.json");
    let state_path_str = state_path.to_string_lossy();
    let today = subverse_connectors::flights::today_utc_date();

    // Launch the Flight Status service on a dedicated separate persona with a 5-stage flight lifecycle mock:
    // 1. Scheduled (Gate A12)
    // 2. Gate change (A12 -> B14) + Delayed +25m
    // 3. En Route (trackpoint #1 over SFO)
    // 4. En Route (trackpoint #2 cruising at FL350)
    // 5. Landed (Arrival Gate A7, Baggage 4, trackpoint #3 at JFK)
    let start_prog = format!(
        r#"
        [[persona-name "Flight Status"]
         [state-path "{state_path_str}"]
         [poll-tick-ms 450]
         [monthly-cap 900]
         [mock-script
          [[UA123
            [[[flight_iata "UA123"] [flight_date "{today}"] [airline "United Airlines"]
              [aircraft "B738"] [registration "N12345"] [hex "a1b2c3"]
              [status "scheduled"] [dep_iata "SFO"] [dep_terminal "3"] [dep_gate "A12"]
              [dep_scheduled "14:00"] [dep_estimated "14:00"] [dep_delayed_mins 0]
              [arr_iata "JFK"] [arr_scheduled "22:10"] [arr_estimated "22:10"] [source "mock"]]
             [[flight_iata "UA123"] [flight_date "{today}"] [airline "United Airlines"]
              [aircraft "B738"] [registration "N12345"] [hex "a1b2c3"]
              [status "scheduled"] [dep_iata "SFO"] [dep_terminal "3"] [dep_gate "B14"]
              [dep_scheduled "14:00"] [dep_estimated "14:25"] [dep_delayed_mins 25]
              [arr_iata "JFK"] [arr_scheduled "22:10"] [arr_estimated "22:35"] [source "mock"]]
             [[flight_iata "UA123"] [flight_date "{today}"] [airline "United Airlines"]
              [aircraft "B738"] [registration "N12345"] [hex "a1b2c3"]
              [status "en-route"] [dep_iata "SFO"] [dep_terminal "3"] [dep_gate "B14"]
              [dep_scheduled "14:00"] [dep_actual "14:26"] [dep_delayed_mins 26]
              [arr_iata "JFK"] [arr_scheduled "22:10"] [arr_estimated "22:35"]
              [lat 37.6188] [lon -122.3754] [altitude_ft 12500] [ground_speed_kt 320]
              [heading_deg 84.0] [vertical_rate_fpm 1800] [on_ground? 🔳] [source "adsb.lol"]]
             [[flight_iata "UA123"] [flight_date "{today}"] [airline "United Airlines"]
              [aircraft "B738"] [registration "N12345"] [hex "a1b2c3"]
              [status "en-route"] [dep_iata "SFO"] [dep_terminal "3"] [dep_gate "B14"]
              [dep_scheduled "14:00"] [dep_actual "14:26"] [dep_delayed_mins 26]
              [arr_iata "JFK"] [arr_scheduled "22:10"] [arr_estimated "22:32"]
              [lat 39.8561] [lon -104.6737] [altitude_ft 35000] [ground_speed_kt 465]
              [heading_deg 86.5] [vertical_rate_fpm 0] [on_ground? 🔳] [source "adsb.lol"]]
             [[flight_iata "UA123"] [flight_date "{today}"] [airline "United Airlines"]
              [aircraft "B738"] [registration "N12345"] [hex "a1b2c3"]
              [status "landed"] [dep_iata "SFO"] [dep_terminal "3"] [dep_gate "B14"]
              [dep_scheduled "14:00"] [dep_actual "14:26"] [dep_delayed_mins 26]
              [arr_iata "JFK"] [arr_terminal "4"] [arr_gate "A7"] [arr_baggage "4"]
              [arr_scheduled "22:10"] [arr_actual "22:31"]
              [lat 40.6413] [lon -73.7781] [altitude_ft 0] [ground_speed_kt 12]
              [heading_deg 130.0] [on_ground? ✅] [source "airlabs+adsb.lol"]]]]]]]
        association publish-flight-service
        "#
    );
    let started_stack = eval_ok(&server, &start_prog);
    assert!(
        started_stack
            .iter()
            .any(|s| s.contains("FlightServiceStarted")),
        "expected FlightServiceStarted, got: {started_stack:?}"
    );

    // Verify dedicated separate persona was created and activated
    let flight_root = server.public_identity().address.clone();
    assert_ne!(
        flight_root, starter_root,
        "Flight Status must run under a separate persona from Starter Content"
    );
    assert_eq!(server.public_identity().display_name, "Flight Status");

    // Mutual QR introduction between Traveler Phone and the Flight Status persona
    let qr_payload = match server.start_qr_introduction() {
        QrIntroStage::WaitingForScan { qr_payload, .. } => qr_payload,
        other => panic!("expected WaitingForScan from Flight Status persona, got: {other:?}"),
    };
    let scan_res = phone.submit_scanned_qr(qr_payload);
    assert!(scan_res.ok, "submit_scanned_qr failed: {:?}", scan_res.error_message);

    // Wait for both sides to reach Confirming and confirm
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut phone_confirmed = false;
    let mut server_confirmed = false;
    while Instant::now() < deadline && (!phone_confirmed || !server_confirmed) {
        if !phone_confirmed {
            if let QrIntroStage::Confirming {
                session_id,
                peer_display_name,
                ..
            } = phone.qr_intro_status()
            {
                let r = phone.confirm_qr_introduction(session_id, peer_display_name, IntroPolicy::Off);
                assert!(r.ok, "phone confirm failed: {:?}", r.error_message);
                phone_confirmed = true;
            }
        }
        if !server_confirmed {
            if let QrIntroStage::Confirming {
                session_id,
                peer_display_name,
                ..
            } = server.qr_intro_status()
            {
                let r = server.confirm_qr_introduction(session_id, peer_display_name, IntroPolicy::Off);
                assert!(r.ok, "server confirm failed: {:?}", r.error_message);
                server_confirmed = true;
            }
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    assert!(phone_confirmed && server_confirmed, "QR handshake did not complete");

    // Find the Flight Status DM weave on Traveler Phone
    let dm_wid = {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut found = None;
        while Instant::now() < deadline {
            if let Some(w) = phone
                .weaves()
                .into_iter()
                .find(|w| w.peer_root_address.as_deref() == Some(flight_root.as_str()))
            {
                found = Some(w.weave_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        found.expect("Traveler Phone did not open Flight Status DM weave")
    };

    // Wait briefly for bidirectional DM streams to attach, then send "UA123" from Traveler Phone
    std::thread::sleep(Duration::from_millis(500));
    eval_ok(
        &phone,
        &format!(r#"[[weave_id "{dm_wid}"] [payload "UA123"]] association node [weaves send] 🔍 🔀 ask 📤 •🗑️ 🗑️"#),
    );

    // Wait for all 5 mocked lifecycle stages to replicate onto Traveler Phone's DM weave
    let deadline = Instant::now() + Duration::from_secs(25);
    let mut final_items: Vec<String> = Vec::new();
    while Instant::now() < deadline {
        let out = eval_ok(
            &phone,
            &format!(r#"node [weaves items] 🔍 "{dm_wid}" ask liberator collect •🗑️"#),
        );
        let top = out.first().cloned().unwrap_or_default();
        final_items = vec![top.clone()];
        if top.contains("Landed")
            && top.contains("Arrival gate assigned")
            && top.contains("Baggage claim")
            && top.contains("B14")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if !final_items.join("\n").contains("Landed") {
        let srv_weaves = eval_ok(&server, r#"node [weaves list] 🔍 🔳 ask liberator collect •🗑️"#);
        let srv_msgs = eval_ok(&server, r#"[[m? Message]] [m?] graph-query [[m] 🔍] 🚜 ▶️"#);
        eprintln!("SERVER WEAVES: {srv_weaves:?}");
        eprintln!("SERVER MSGS: {srv_msgs:?}");
    }
    let all_text = final_items.join("\n");
    assert!(
        all_text.contains("FlightStatus") && all_text.contains("Landed"),
        "expected materialized FlightStatus card updated to Landed, got:\n{all_text}"
    );
    assert!(
        all_text.contains("Departure gate changed") && all_text.contains("A12") && all_text.contains("B14"),
        "expected departure gate change timeline alert, got:\n{all_text}"
    );
    assert!(
        all_text.contains("Delayed +25m"),
        "expected delay timeline alert, got:\n{all_text}"
    );
    assert!(
        all_text.contains("Departed"),
        "expected departure timeline alert, got:\n{all_text}"
    );
    assert!(
        all_text.contains("Arrival gate assigned") && all_text.contains("A7"),
        "expected arrival gate timeline alert, got:\n{all_text}"
    );
    assert!(
        all_text.contains("Baggage claim"),
        "expected baggage claim timeline alert, got:\n{all_text}"
    );
    assert!(
        !all_text.contains("track_stream") && !all_text.contains("status_stream"),
        "DM FlightStatus card should not embed raw StreamView fields (status_stream/track_stream), got:\n{all_text}"
    );
    assert!(
        all_text.contains("Map") && all_text.contains("🛫") && all_text.contains("🛬") && all_text.contains("flown:"),
        "materialized DM FlightStatus card must embed interactive [type Map] with origin/destination pins and flown polyline, got:\n{all_text}"
    );

    // Verify mapper.rs renders an embedded UiKind::Map node inside the DM weave's UiTree
    let dm_items = phone.weave_items(dm_wid.clone());
    let has_embedded_ui_map = dm_items.iter().any(|wi| {
        wi.content.nodes.iter().any(|n| {
            matches!(
                &n.kind,
                subverse_core::UiKind::Map { markers, tracks, .. }
                    if markers.iter().any(|m| m.title == "SFO" && m.icon == "🛫")
                        && markers.iter().any(|m| m.title == "JFK" && m.icon == "🛬")
                        && !tracks.is_empty()
            )
        })
    });
    assert!(
        has_embedded_ui_map,
        "DM weave UiTree must contain an embedded UiKind::Map with SFO (🛫), JFK (🛬), and flown track"
    );

    // Verify in-place replacement: only ONE FlightStatus card for flight:UA123:<today> in the weave!
    let flight_card_count = eval_ok(
        &phone,
        &format!(
            r#"node [weaves items] 🔍 "{dm_wid}" ask liberator collect •🗑️ [[[content type] 🔍 [FlightStatus "FlightStatus"] 🔀 contains?] [🗑️ 🔳] 🩹 ▶️] 🧲 ▶️ 📏"#
        ),
    );
    assert_eq!(
        flight_card_count.first().map(String::as_str),
        Some("1"),
        "materialized FlightStatus card should replace in place (count=1), got {flight_card_count:?}"
    );

    // Verify server DB has the has_track edge linking flight:UA123:<today> to its track sub-stream
    let server_db = server_dir.join("subverse.db");
    let shared = kcats_db::open_shared_store(&server_db).expect("open server db");
    let has_track_count: i64 = shared
        .lock()
        .unwrap()
        .connection()
        .query_row(
            "SELECT COUNT(*) FROM current_edges WHERE relation = 'has_track'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(
        has_track_count >= 1,
        "expected has_track edge linking FlightState to Location track sub-stream"
    );

    // Verify "list" and "untrack UA123" commands reply cleanly
    eval_ok(
        &phone,
        &format!(r#"[[weave_id "{dm_wid}"] [payload "list"]] association node [weaves send] 🔍 🔀 ask 📤 •🗑️ 🗑️"#),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got_list = false;
    while Instant::now() < deadline {
        let out = eval_ok(
            &phone,
            &format!(r#"node [weaves items] 🔍 "{dm_wid}" ask liberator collect •🗑️"#),
        );
        if out.first().is_some_and(|s| s.contains("Tracking 1 flight")) {
            got_list = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(got_list, "expected 'Tracking 1 flight' reply to `list` command");

    eval_ok(
        &phone,
        &format!(r#"[[weave_id "{dm_wid}"] [payload "untrack UA123"]] association node [weaves send] 🔍 🔀 ask 📤 •🗑️ 🗑️"#),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut got_untrack = false;
    while Instant::now() < deadline {
        let out = eval_ok(
            &phone,
            &format!(r#"node [weaves items] 🔍 "{dm_wid}" ask liberator collect •🗑️"#),
        );
        if out.first().is_some_and(|s| s.contains("Stopped following UA123")) {
            got_untrack = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    assert!(got_untrack, "expected 'Stopped following UA123' reply");

    // Also verify the published custom weave (`weave_flights`) works read-only over flights:catalog
    // AND syncs the dedicated `flight:UA123:<today>:track` sub-stream with all 3 ordered Location trackpoints!
    let weave_out = eval_ok(
        &phone,
        &format!(
            r#"
            "{flight_root}" follow 🗑️ 1000 sleep
            weaves trusted graph-query [[w] 🔍] 🚜 ▶️
            [[id] 🔍 "weave_flights" =] 🧲 ▶️
            [📏 positive?] 🛡️
            [🗑️ first weave 🗑️ 500 sleep
             node [weaves input] 🔍 "weave_flights" ask 📤 •🗑️ "UA123" 📮 🗑️
             2500 sleep
             node [weaves items] 🔍 "weave_flights" ask liberator collect •🗑️]
            [🗑️ "NO_WEAVE_FOUND"]
            ⚖️ ▶️
            "#
        ),
    );
    let weave_joined = weave_out.first().cloned().unwrap_or_default();
    assert!(
        weave_joined.contains("Map") && weave_joined.contains("FlightState") && weave_joined.contains("Location"),
        "expected published Flight Tracker custom weave to display Map + FlightState + Location trackpoint, got:\n{weave_joined}"
    );

    let track_sync_out = eval_ok(
        &phone,
        r#"
        [[c? FlightCatalogEntry [[flight_iata "UA123"]]] [limit 1]] [c?] graph-query
        [[c] 🔍] 🚜 ▶️ first [track_stream] 🔍
        node [peer] 🔍 🔀 stream-sync 🗑️
        [[l? Location [[flight_iata "UA123"]]] [order-by [l?.timestamp_ms asc]]] [l?] graph-query
        [[l] 🔍] 🚜 ▶️ 📏
        "#,
    );
    let track_pts: usize = track_sync_out
        .first()
        .and_then(|s| s.trim().parse().ok())
        .unwrap_or(0);
    assert_eq!(
        track_pts, 3,
        "expected 3 Location trackpoints in flight:UA123:track sub-stream (SFO -> FL350 -> JFK), got: {track_sync_out:?}"
    );

    let _ = std::fs::remove_dir_all(&server_dir);
    let _ = std::fs::remove_dir_all(&phone_dir);
}
