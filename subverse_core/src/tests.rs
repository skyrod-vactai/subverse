    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockHost;
    impl PlatformHost for MockHost {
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
                source: "battery".to_string(),
                level: Some(84),
                charging: true,
                saver: false,
            }
        }
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            let mut out = Vec::with_capacity(num_bytes as usize);
            while out.len() < num_bytes as usize {
                let blk = seed::os_csprng_32().expect("test os_entropy");
                let take = (num_bytes as usize - out.len()).min(32);
                out.extend_from_slice(&blk[..take]);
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
        fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
            OsPermissionStatus::Unsupported
        }
        fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
            false
        }
        fn stop_os_domain(&self, _domain: OsDataDomain) {}
        fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
            false
        }
        fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
            false
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    fn introduce_via_qr(
        scanner: &Arc<SubverseNode>,
        presenter: &Arc<SubverseNode>,
        name_for_presenter: &str,
        name_for_scanner: &str,
        can_introduce: bool,
    ) {
        let QrIntroStage::WaitingForScan { qr_payload, .. } = presenter.start_qr_introduction()
        else {
            panic!("expected presenter WaitingForScan stage");
        };
        let sub = scanner.submit_scanned_qr(qr_payload);
        assert!(sub.ok, "submit_scanned_qr failed: {:?}", sub.error_message);

        let mut scanner_sess = None;
        let mut presenter_sess = None;
        for _ in 0..50 {
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = scanner.qr_intro_status()
            {
                scanner_sess = Some((session_id, sas_emoji, sas_code));
            }
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = presenter.qr_intro_status()
            {
                presenter_sess = Some((session_id, sas_emoji, sas_code));
            }
            if scanner_sess.is_some() && presenter_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (s_id, s_em, s_code) = scanner_sess.unwrap_or_else(|| {
            panic!(
                "scanner never reached Confirming; stage={:?}",
                scanner.qr_intro_status()
            )
        });
        let (p_id, p_em, p_code) = presenter_sess.unwrap_or_else(|| {
            panic!(
                "presenter never reached Confirming; stage={:?}",
                presenter.qr_intro_status()
            )
        });
        assert_eq!(s_em, p_em, "SAS emojis must match symmetrically");
        assert_eq!(s_code, p_code, "SAS 4-digit codes must match symmetrically");

        let intro_policy = if can_introduce {
            IntroPolicy::Ask
        } else {
            IntroPolicy::Off
        };
        assert!(
            scanner
                .confirm_qr_introduction(s_id, name_for_presenter.to_string(), intro_policy)
                .ok
        );
        assert!(
            presenter
                .confirm_qr_introduction(p_id, name_for_scanner.to_string(), intro_policy)
                .ok
        );
    }

    fn link_group_room_pair(
        node_a: &Arc<SubverseNode>,
        node_b: &Arc<SubverseNode>,
        raw_room: &str,
    ) {
        let (weave_id, _, _) = parse_room_slug(raw_room);
        let cap_a = node_a.keys_snapshot().derive_group_room_cap(&weave_id).to_read_cap();
        let cap_b = node_b.keys_snapshot().derive_group_room_cap(&weave_id).to_read_cap();

        for (target, peer_cap) in [(node_a, &cap_b), (node_b, &cap_a)] {
            let keys = target.keys_snapshot();
            let mut writes = Vec::new();
            let (peer_assoc, watchers) = {
                let mut g = target.inner.lock().unwrap();
                let (_, _, _, _, w) = ensure_group_weave_locked(
                    &target.db_path,
                    &keys,
                    &mut g,
                    &weave_id,
                    Some(peer_cap),
                    &mut writes,
                );
                (g.peer_assoc.clone(), w)
            };
            flush_pending_writes_sync(&peer_assoc, writes);
            spawn_weave_input_watchers(target, watchers);
            spawn_weave_local_input_pumps(target);
        }
    }

    #[test]
    fn two_nodes_sync_schemas_shared_photo_blob_and_vcard_over_relay() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_phone_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_emu_{unique_ns}.db"));

        // 1. Create Phone Node A & Emulator Node B first (which initializes PlatformConfig stdlib cache!)
        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Android Emulator".to_string(),
            Arc::new(MockHost),
        );

        // 2. Spin up a Relay + DHT Hub on ephemeral localhost port
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        // Strip `/p2p/...` to prove plain IP:PORT `peer-relay` works without copying PeerId!
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        // Verify core `graph_node` schemas loaded into `subverse.db` and are inspectable from REPL!
        let sch_res = node_a.eval_kcats("workspace".to_string(), "\"Image\" schema graph-query [[t] 🔍] 🚜 ▶️".to_string());
        assert!(sch_res.ok, "schema query failed: {:?}", sch_res.error_message);
        assert_eq!(node_a.stack_strip()[0].type_name, "List");
        assert_eq!(node_a.stack_strip()[0].summary, "1 item");
        node_a.drop_slot(0);

        // Connect both nodes to the Relay Hub and introduce via single-scan QR!
        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr).ok);
        introduce_via_qr(&node_a, &node_b, "Android Emulator", "Pixel Phone", true);
        link_group_room_pair(&node_a, &node_b, "party");

        assert!(
            node_b
                .weaves()
                .iter()
                .any(|w| w.title == "Pixel Phone"),
            "Node B should have Pixel Phone weave after QR introduction!"
        );

        // 3. Share a real binary photo + a real vCard onto Phone Node A's Stack!
        let test_png = make_gradient_png(32, 32, 200, 90, 40);
        let expected_len = test_png.len();
        let img_out = node_a.ingest_shared_image(
            "beach_party.png".to_string(),
            "image/png".to_string(),
            32,
            32,
            test_png,
        );
        assert!(img_out.ok);

        let sample_vcf = "\
BEGIN:VCARD\r\n\
VERSION:3.0\r\n\
FN:Maria Silva\r\n\
N:Silva;Maria;;;\r\n\
TEL;TYPE=CELL:+1 555 010-7766\r\n\
EMAIL:maria.silva@example.org\r\n\
ORG:Example Design Studio\r\n\
ADR;TYPE=HOME:;;100 Main St;Springfield;IL;62701;USA\r\n\
END:VCARD\r\n";
        let vcf_out = node_a.ingest_shared_vcard(sample_vcf.to_string());
        assert!(vcf_out.ok);
        assert_eq!(node_a.stack_strip().len(), 2);

        // Seal both the shared Contact and shared Photo into a new stream on Phone Node A:
        // Stack currently has `[Image Person]` (`Person` at 0, `Image` at 1)
        let weave_res = node_a.eval_kcats(
            "workspace".to_string(),
            "\"Phone Share Stream\" stream 🔀 📮 🔀 📮".to_string(),
        );
        assert!(weave_res.ok, "weave failed: {:?}", weave_res.error_message);
        assert_eq!(node_a.stack_strip().len(), 1);
        assert_eq!(node_a.stack_strip()[0].summary, "Phone Share Stream");

        // Drag that stream from Phone Node A's stack into "party"!
        let send_res = node_a.send_stack_slot_to_weave(0, "party".to_string());
        assert!(send_res.ok);

        // 4. Wait for Emulator Node B to receive the Message in "party" and auto `stream-sync`
        // BOTH the outer stream, the binary `Blob` stream, AND the decomposed `Person` contact graph!
        let mut synced_ok = false;
        for _ in 0..30 {
            let b_party = node_b.weave_items("party".to_string());
            if !b_party.is_empty() {
                let last_tree = &b_party.last().unwrap().content;
                if let UiKind::Message {
                    is_own: false,
                    content_node,
                    ..
                } = &last_tree.nodes[last_tree.root as usize].kind
                {
                    if let UiKind::StreamView {
                        title, substreams, ..
                    } = &last_tree.nodes[*content_node as usize].kind
                    {
                        if title == "Phone Share Stream"
                            && substreams.len() == 2
                            && substreams
                                .iter()
                                .any(|s| s.preview_bytes.as_ref().map(Vec::len) == Some(expected_len))
                        {
                            synced_ok = true;
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            synced_ok,
            "Node B should receive 'Phone Share Stream' inside UiKind::Message with decrypted binary PNG preview bytes"
        );

        // 5. Verify on Emulator Node B's REPL that BOTH the synced `Image` AND the decomposed
        // `Person -> reachable_by -> PhoneNumber` graph are live in `node_b.db`!
        let q_contact = node_b.eval_kcats(
            "workspace".to_string(),
            "[[p? Person \"Maria Silva\"] [p? reachable_by ph?] [ph? PhoneNumber]] [[phone ph?.e164]] graph-query first [phone] 🔍".to_string(),
        );
        assert!(q_contact.ok, "contact graph-query on B failed: {:?}", q_contact.error_message);
        assert_eq!(node_b.stack_strip()[0].summary, "\"+15550107766\"");

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn task_pipe_ui_drop_slot_cancellation_and_workspace_jobs() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_tasks_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Task Test Node".to_string(),
            Arc::new(MockHost),
        );

        // 1. Pushing a Program onto ToS surfaces both `▶️` and `launch` in suggested_words!
        let _ = node.eval_kcats(
            "workspace".to_string(),
            "[5000 sleep \"done\"]".to_string(),
        );
        let words = node.suggested_words("workspace".to_string());
        assert!(words.iter().any(|w| w.word == "▶️"));
        assert!(words.iter().any(|w| w.word == "launch"));

        // 2. Launching a producer onto the stack + inspecting slot + calling drop_slot(0)
        //    proves UI inspection does NOT leak an Arc and drop_slot halts the task!
        node.drop_slot(0);
        let setup = node.eval_kcats(
            "workspace".to_string(),
            r#"
            handoff 👥 receiver 🔀 sender
            [🗑️ 15 sleep 1️⃣ "tick" 📮 🗑️] 🎒
            [0 200 1 range 1️⃣ 🪜 ▶️] 🎒
            launch
            "#
            .to_string(),
        );
        assert!(setup.ok, "setup failed: {:?}", setup.error_message);
        assert_eq!(node.stack_strip()[0].type_name, "Task");
        assert!(node.stack_strip()[0].summary.contains("⚙️"));
        assert!(node
            .suggested_words("workspace".to_string())
            .iter()
            .any(|w| w.word == "halt"));

        // Inspect slot 0 (must NOT clone TaskPipe into handle_registry!)
        let tree = node.inspect_slot(0).expect("inspect task slot");
        if let UiKind::PipeView {
            label, direction, ..
        } = &tree.nodes[tree.root as usize].kind
        {
            assert!(label.contains("(running)"));
            assert_eq!(direction, "out", "Task pipe produces values via 📤");
        } else {
            panic!("expected PipeView for Task slot");
        }

        // Inspect slot 1 (receiver Handoff -> direction "out")
        let rx_tree = node.inspect_slot(1).expect("inspect receiver slot");
        if let UiKind::PipeView { direction, .. } = &rx_tree.nodes[rx_tree.root as usize].kind {
            assert_eq!(direction, "out", "receiver Handoff produces values via 📤");
        } else {
            panic!("expected PipeView for receiver Handoff slot");
        }

        // Drop slot 0 via UI action -> RAII Drop must abort the producer and drop sender!
        node.drop_slot(0);
        let after_drop = node.eval_kcats(
            "workspace".to_string(),
            "30 sleep pipe-info [senders] 🔍".to_string(),
        );
        assert!(after_drop.ok);
        assert_eq!(
            node.stack_strip()[0].summary,
            "0",
            "expected senders == 0 after UI drop_slot(0) dropped TaskPipe!"
        );
        node.drop_slot(0);

        // 3. Workspace named background job (`bg`, `jobs`, `stop`) publishing live to `"party"`!
        assert!(node.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string()).ok);
        node.drop_slot(0);
        let initial_party_len = node.weave_items("party".to_string()).len();
        let bg_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            node [weaves input] 🔍 "party" ask 📤 •🗑️
            [🗑️ 20 sleep 1️⃣ "🔔 Hello from background actor!" 📮 🗑️] 🎒
            [0 3 1 range 1️⃣ 🪜 ▶️ 2000 sleep] 🎒
            "party-bot" 🔀 pair
            node [weaves jobs start] 🔍 🔀 ask 📤 •🗑️ 🗑️
            node [weaves jobs list] 🔍 🔳 ask liberator collect •🗑️
            "#
            .to_string(),
        );
        assert!(bg_res.ok, "bg failed: {:?}", bg_res.error_message);
        assert_eq!(node.stack_strip()[0].summary, "1 item");
        node.drop_slot(0);

        // Wait for background worker to drain weave receivers & self-sub into "party" items!
        let mut delivered = false;
        for _ in 0..25 {
            if node.weave_items("party".to_string()).len() > initial_party_len {
                delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            delivered,
            "expected background job 'party-bot' to publish live messages into 'party'!"
        );

        let stop_res = node.eval_kcats("workspace".to_string(), "node [weaves jobs stop] 🔍 \"party-bot\" ask 📤 •🗑️".to_string());
        assert!(stop_res.ok);
        assert_eq!(node.stack_strip()[0].summary, "true");
    }

    #[test]
    fn clean_desktop_node_has_empty_weaves_loaded_schemas_and_persistent_identity() {
        struct MemKeystoreHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
        }
        impl PlatformHost for MemKeystoreHost {
            fn network_state(&self) -> HostNetworkState {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wired".to_string()),
                }
            }
            fn power_state(&self) -> HostPowerState {
                HostPowerState {
                    source: "ac".to_string(),
                    level: None,
                    charging: true,
                    saver: false,
                }
            }
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
                OsPermissionStatus::Unsupported
            }
            fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
                false
            }
            fn stop_os_domain(&self, _domain: OsDataDomain) {}
            fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
                false
            }
            fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
                false
            }
            fn on_event(&self, _event: NodeEvent) {}
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_clean_1 = std::env::temp_dir().join(format!("subverse_clean_1_{unique_ns}.db"));
        let db_clean_2 = std::env::temp_dir().join(format!("subverse_clean_2_{unique_ns}.db"));

        let shared_host = Arc::new(MemKeystoreHost {
            store: Mutex::new(HashMap::new()),
        });

        let node1 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_clean_1.to_string_lossy().to_string(),
            "Fedora Workstation".to_string(),
            shared_host.clone(),
        );

        // 1. Weaves start completely empty (no demo weaves)
        assert!(
            node1.weaves().is_empty(),
            "clean node weaves should start empty"
        );

        // 2. No demo photos seeded
        let photos_res = node1.eval_kcats("workspace".to_string(), "photos trusted graph-query 📏".to_string());
        assert!(photos_res.ok);
        assert_eq!(node1.stack_strip()[0].summary, "0");
        node1.drop_slot(0);

        // 3. Core graph_node JSON schemas are loaded and inspectable
        let schemas = node1.loaded_schemas();
        assert!(
            schemas.iter().any(|s| s.name == "SubverseIdentity"),
            "expected SubverseIdentity schema loaded"
        );
        assert!(
            schemas.iter().any(|s| s.name == "Person"),
            "expected Person schema loaded"
        );

        // 4. Internal keygen created a root identity stream & SubverseIdentity graph node
        let ident1 = node1.public_identity();
        assert!(!ident1.address.is_empty());
        assert_eq!(ident1.display_name, "Fedora Workstation");

        let id_query = node1.eval_kcats("workspace".to_string(), "identity graph-query 📏".to_string());
        assert!(id_query.ok);
        assert_eq!(
            node1.stack_strip()[0].summary,
            "1",
            "expected 1 SubverseIdentity node in GraphStore"
        );
        node1.drop_slot(0);

        // 5. Re-initializing with the same persisted Drawer-Split keystore yields the exact same Subverse address
        let node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_clean_2.to_string_lossy().to_string(),
            "Fedora Workstation".to_string(),
            shared_host,
        );
        assert_eq!(node1.public_identity().address, node2.public_identity().address);
    }

    #[test]
    fn three_way_dh_key_exchange_and_group_chat_across_laptop_phone_emulator() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_3hub_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_3lap_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_3phn_{unique_ns}.db"));
        let db_emu = std::env::temp_dir().join(format!("subverse_3emu_{unique_ns}.db"));

        let laptop = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Fedora Laptop".to_string(),
            Arc::new(MockHost),
        );
        let phone = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let emu = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_emu.to_string_lossy().to_string(),
            "Android Emulator".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(laptop.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(emu.connect_relay(hub_addr).ok);

        introduce_via_qr(&laptop, &phone, "Pixel Phone", "Fedora Laptop", true);
        introduce_via_qr(&laptop, &emu, "Android Emulator", "Fedora Laptop", true);
        link_group_room_pair(&laptop, &phone, "party");
        link_group_room_pair(&laptop, &emu, "party");

        let phone_dh_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("kem-key")),
            (
                fit!("public"),
                phone.keys_snapshot().dh_public.clone().fit(),
            ),
        ])
        .fit();
        let phone_dh_lit = phone_dh_item.emit();
        let laptop_dh_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("kem-key")),
            (
                fit!("public"),
                laptop.keys_snapshot().dh_public.clone().fit(),
            ),
        ])
        .fit();
        let laptop_dh_lit = laptop_dh_item.emit();

        // 1. Real X25519 DH key exchange in pure kcats between Laptop and Pixel Phone!
        let seal_res = laptop.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
                node [personas shared-secret] 🔍 {phone_dh_lit} association ask 📤 •🗑️
                "subverse-dm-v1" encode "key" encode hkdf
                🔳 🔳 "Top secret from Laptop" encode aead-seal
                node [weaves input] 🔍 "Pixel Phone" ask 📤 •🗑️ 🔀 📮 🗑️
                "#
            ),
        );
        assert!(seal_res.ok, "DH seal failed: {:?}", seal_res.error_message);

        // Wait for Pixel Phone to receive the sealed ciphertext in its Fedora Laptop DM, then decrypt in kcats!
        let mut phone_dm_id = String::new();
        for _ in 0..45 {
            if let Some(w) = phone
                .weaves()
                .iter()
                .find(|w| w.title == "Fedora Laptop")
            {
                if !phone.weave_items(w.weave_id.clone()).is_empty() {
                    phone_dm_id = w.weave_id.clone();
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(!phone_dm_id.is_empty(), "Phone should receive DM from Laptop");

        let msg_tree = &phone.weave_items(phone_dm_id)[0].content;
        let content_node = match &msg_tree.nodes[msg_tree.root as usize].kind {
            UiKind::Message { content_node, .. } => *content_node as usize,
            other => panic!("expected UiKind::Message, got {other:?}"),
        };
        let handle = msg_tree.nodes[content_node]
            .item_handle
            .clone()
            .expect("ciphertext item handle");
        phone.tap_item_handle(handle);
        let open_res = phone.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
                node [personas shared-secret] 🔍 {laptop_dh_lit} association ask 📤 •🗑️
                "subverse-dm-v1" encode "key" encode hkdf
                🔀 [🔳 🔳] 🪄 aead-open string
                "#
            ),
        );
        assert!(open_res.ok, "DH open failed: {:?}", open_res.error_message);
        let inspected = phone.inspect_slot(0).expect("decrypted string on ToS");
        assert!(
            matches!(
                &inspected.nodes[inspected.root as usize].kind,
                UiKind::Text { value, .. } if value == "Top secret from Laptop"
            ),
            "expected decrypted 'Top secret from Laptop'"
        );

        // 2. 3-way Group Chat across Laptop + Phone + Emulator (`"party" "Hello all 3!" send-to`)!
        let grp_res = laptop.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves input] 🔍 "party" ask 📤 •🗑️ "Hello Phone and Emulator!" 📮 🗑️"#.to_string(),
        );
        assert!(grp_res.ok, "group send-to failed: {:?}", grp_res.error_message);

        let message_text_eq = |tree: &UiTree, expected: &str| -> bool {
            if let UiKind::Message { content_node, .. } = &tree.nodes[tree.root as usize].kind {
                matches!(
                    &tree.nodes[*content_node as usize].kind,
                    UiKind::Text { value, .. } if value == expected
                )
            } else {
                false
            }
        };

        let mut both_got_group = false;
        for _ in 0..45 {
            let ph_got = phone
                .weave_items("party".to_string())
                .iter()
                .any(|m| message_text_eq(&m.content, "Hello Phone and Emulator!"));
            let em_got = emu
                .weave_items("party".to_string())
                .iter()
                .any(|m| message_text_eq(&m.content, "Hello Phone and Emulator!"));
            if ph_got && em_got {
                both_got_group = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            both_got_group,
            "Both Phone and Emulator should receive Laptop's 3-way group message in 'party'!"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn chat_weave_self_subscribes_and_replays_from_stream_on_restart() {
        struct MemKeystoreHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
        }
        impl PlatformHost for MemKeystoreHost {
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
                    level: None,
                    charging: true,
                    saver: false,
                }
            }
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
                OsPermissionStatus::Unsupported
            }
            fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
                false
            }
            fn stop_os_domain(&self, _domain: OsDataDomain) {}
            fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
                false
            }
            fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
                false
            }
            fn on_event(&self, _event: NodeEvent) {}
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_replay_{unique_ns}.db"));

        let shared_host = Arc::new(MemKeystoreHost {
            store: Mutex::new(HashMap::new()),
        });

        let node1 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Replay Node".to_string(),
            shared_host.clone(),
        );

        let send_res = node1.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "party" ask 📤 •🗑️ "Hello replay" 📮 🗑️"#.to_string(),
        );
        assert!(send_res.ok, "send-to failed: {:?}", send_res.error_message);

        let mut received = false;
        for _ in 0..30 {
            if !node1.weave_items("party".to_string()).is_empty() {
                received = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(received, "my_stream watcher should surface outbound message");

        // Ensure zero double-feeding
        std::thread::sleep(Duration::from_millis(150));
        let items1 = node1.weave_items("party".to_string());
        assert_eq!(items1.len(), 1, "outbound message must not be double-fed");
        let t1 = &items1[0].content;
        match &t1.nodes[t1.root as usize].kind {
            UiKind::Message {
                is_own,
                content_node,
                sent_at_display,
                ..
            } => {
                assert!(*is_own, "self-subscribed message must have is_own = true");
                assert!(!sent_at_display.is_empty());
                assert!(matches!(
                    &t1.nodes[*content_node as usize].kind,
                    UiKind::Text { value, .. } if value == "Hello replay"
                ));
            }
            other => panic!("expected UiKind::Message, got {other:?}"),
        }

        drop(node1);
        std::thread::sleep(Duration::from_millis(150));

        // Restart node against the same SQLite DB & keystore -> my_stream replays from seq 0 automatically!
        let node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Replay Node".to_string(),
            shared_host,
        );

        let mut replayed = false;
        for _ in 0..30 {
            if !node2.weave_items("party".to_string()).is_empty() {
                replayed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            replayed,
            "node2 should replay chat weave items from its persisted group stream on startup"
        );

        let items2 = node2.weave_items("party".to_string());
        assert_eq!(items2.len(), 1);
        let t2 = &items2[0].content;
        if let UiKind::Message {
            is_own,
            content_node,
            ..
        } = &t2.nodes[t2.root as usize].kind
        {
            assert!(*is_own);
            assert!(matches!(
                &t2.nodes[*content_node as usize].kind,
                UiKind::Text { value, .. } if value == "Hello replay"
            ));
        } else {
            panic!("expected replayed UiKind::Message");
        }
    }

    #[test]
    fn custom_new_weave_streams_derived_items_and_optional_local_input() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_custom_weave_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Weave Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Read-only custom weave (`has_local_input == false`) reading a stream and emitting AssociationCards
        let ro_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            "Sensor" stream
            [[type Reading] [name "Room Temp"] [temp 22]] association 📮
            [[title "Temp Feed"]
             [inputs [1️⃣]]
             [program [👥 [inputs] 🔍 first 📤 🗑️ 📤 •🗑️ 🔀 [display] 🔍 🔀 📮 🗑️]]] 🎒
            weave
            "#
            .to_string(),
        );
        assert!(ro_res.ok, "read-only new-weave failed: {:?}", ro_res.error_message);
        let ro_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected weave_id string on ToS, got {other:?}"),
        };
        node.drop_slot(0);

        let ro_summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == ro_id)
            .expect("Temp Feed registered");
        assert!(!ro_summary.has_local_input);
        assert_eq!(ro_summary.source_count, 1);
        assert_eq!(ro_summary.output_count, 0);
        assert!(node.inspect_weave_program(ro_id.clone()).is_some());

        let mut ro_delivered = false;
        for _ in 0..30 {
            if !node.weave_items(ro_id.clone()).is_empty() {
                ro_delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(ro_delivered, "read-only weave should emit derived Reading card to display");
        let ro_items = node.weave_items(ro_id.clone());
        let ro_root = &ro_items[0].content.nodes[ro_items[0].content.root as usize];
        assert!(matches!(
            &ro_root.kind,
            UiKind::AssociationCard {
                type_label: Some(t),
                title: Some(title),
                ..
            } if t == "Reading" && title == "Room Temp"
        ));

        // Sending text into a read-only weave is ignored / rejected
        node.send_to_weave(ro_id.clone(), "should be ignored".to_string());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(node.weave_items(ro_id).len(), 1);

        // 2. Interactive custom weave (`[local-input? ✅]`) transforming `local-input` into `display`
        let int_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Shout Box"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ "!" 🔗 •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            weave
            "#
            .to_string(),
        );
        assert!(int_res.ok, "interactive new-weave failed: {:?}", int_res.error_message);
        let shout_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected shout weave_id on ToS, got {other:?}"),
        };
        node.drop_slot(0);

        let shout_summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == shout_id)
            .expect("Shout Box registered");
        assert!(shout_summary.has_local_input);

        node.send_to_weave(shout_id.clone(), "Hello".to_string());
        let mut shouted = false;
        for _ in 0..30 {
            if !node.weave_items(shout_id.clone()).is_empty() {
                shouted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(shouted, "Shout Box weave should transform local-input into display");
        let shout_items = node.weave_items(shout_id);
        let s_root = &shout_items[0].content.nodes[shout_items[0].content.root as usize];
        assert!(matches!(
            &s_root.kind,
            UiKind::Text { value, .. } if value == "Hello!"
        ));
    }

    #[test]
    fn new_weave_invalid_spec_preserves_inputs_and_allows_retry() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_new_weave_invalid_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Spec Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Missing [program ...]: returns structured Error assoc via node pipe without crashing REPL
        let missing_prog = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "My Blog"]] association 👥 weave [type] 🔍"#.to_string(),
        );
        assert!(missing_prog.ok);
        assert_eq!(missing_prog.stack_depth, 2);
        assert_eq!(node.stack_strip()[0].summary, "Error");
        node.drop_slot(0);

        // 2. Retrying immediately using the preserved spec on ToS succeeds cleanly
        let retry_ok = node.eval_kcats(
            "workspace".to_string(),
            "[program] [[🗑️]] assign weave".to_string(),
        );
        assert!(retry_ok.ok, "retry failed: {:?}", retry_ok.error_message);
        node.drop_slot(0);

        // 3. Empty [title ""]: returns structured Error assoc
        let empty_title = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title ""] [program [🗑️]]] association weave"#.to_string(),
        );
        assert!(empty_title.ok);
        assert_eq!(node.stack_strip()[0].type_name, "Error");
        node.drop_slot(0);

        // 4. Non-assoc/list/pipe value ("oops"): rejected by union `[spec]` (Error on ToS, "oops" preserved at #1), while direct pipe `ask` returns Error assoc
        let non_assoc = node.eval_kcats("workspace".to_string(), r#""oops" weave"#.to_string());
        assert!(!non_assoc.ok, "string should fail weave union [spec]");
        assert_eq!(node.stack_strip()[0].type_name, "Error");
        assert_eq!(node.stack_strip()[1].summary, "\"oops\"");
        node.drop_slot(0);
        node.drop_slot(0);
        let pipe_err = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves new] 🔍 "oops" ask 📤 •🗑️"#.to_string(),
        );
        assert!(pipe_err.ok);
        assert_eq!(node.stack_strip()[0].type_name, "Error");
        node.drop_slot(0);

        // 5. Invalid [inputs ["nonexistent"]] returns structured Error assoc
        let bad_inputs = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "Bad In"] [inputs ["nonexistent_stream"]] [program [🗑️]]] weave"#.to_string(),
        );
        assert!(bad_inputs.ok);
        assert_eq!(node.stack_strip()[0].type_name, "Error");
        node.drop_slot(0);

        // 6. Unknown weave on `weaves/pause` and `weaves/input` returns Error assoc without breaking REPL
        let bad_pause = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves pause] 🔍 "no_such_weave" ask 📤 •🗑️ [type] 🔍"#.to_string(),
        );
        assert!(bad_pause.ok);
        assert_eq!(node.stack_strip()[0].summary, "Error");
        node.drop_slot(0);

        let bad_wp = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves input] 🔍 "no_such_weave" ask 📤 •🗑️ [type] 🔍"#.to_string(),
        );
        assert!(bad_wp.ok);
        assert_eq!(node.stack_strip()[0].summary, "Error");
        node.drop_slot(0);

        let follow_up = node.eval_kcats("workspace".to_string(), "1 2 +".to_string());
        assert!(follow_up.ok);
        assert_eq!(node.stack_strip()[0].summary, "3");
    }

    #[test]
    fn view_stream_creates_live_output_weave_and_skips_stream_meta() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_view_stream_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Blog Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Create a blog stream and confirm `view-stream` is suggested as a primary word
        let mk_res = node.eval_kcats("workspace".to_string(), r#""My Blog" stream"#.to_string());
        assert!(mk_res.ok, "new-stream failed: {:?}", mk_res.error_message);
        let sug = node.suggest_words_for_draft("workspace".to_string(), String::new());
        assert!(
            sug.words.iter().any(|w| w.word == "stream-view-spec" && w.is_primary),
            "expected stream-view-spec in primary suggestions for StreamIn"
        );

        // 2. Call `👥 view-stream` -> creates output weave titled "My Blog" and keeps StreamIn at #1
        let vw_res = node.eval_kcats("workspace".to_string(), "👥 weave".to_string());
        assert!(vw_res.ok, "view-stream failed: {:?}", vw_res.error_message);
        let weave_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected weave_id string on ToS, got {other:?}"),
        };
        node.drop_slot(0);
        assert_eq!(node.stack_strip().len(), 1);
        assert_eq!(node.stack_strip()[0].type_name, "Stream");

        let summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == weave_id)
            .expect("My Blog view weave registered");
        assert_eq!(summary.title, "My Blog");
        assert_eq!(summary.avatar_glyph, "🌊");
        assert!(!summary.has_local_input);
        assert_eq!(summary.source_count, 1);

        // Wait briefly and confirm StreamMeta item #1 is NOT emitted into the display list
        std::thread::sleep(Duration::from_millis(180));
        assert!(
            node.weave_items(weave_id.clone()).is_empty(),
            "StreamMeta header should be filtered out by view-stream"
        );

        // 3. Drop a BlogPost at #0 into StreamIn at #1 via `put_into(0, 1)`
        let push_post = node.eval_kcats(
            "workspace".to_string(),
            r#"[[type BlogPost] [title "First Post"] [body "Hello world"]] association"#.to_string(),
        );
        assert!(push_post.ok);
        let put1 = node.put_into(0, 1);
        assert!(put1.ok, "put_into(0, 1) failed: {:?}", put1.error_message);
        assert_eq!(node.stack_strip().len(), 1);
        assert_eq!(node.stack_strip()[0].type_name, "Stream");

        let mut got_one = false;
        for _ in 0..30 {
            if !node.weave_items(weave_id.clone()).is_empty() {
                got_one = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(got_one, "expected First Post to appear in view-stream weave");

        // 4. Reject non-stream local pipe and empty `🔳` in `put_into` without closing the stream!
        assert!(node.eval_kcats("workspace".to_string(), "timestamps".to_string()).ok);
        let bad_pipe = node.put_into(0, 1);
        assert!(!bad_pipe.ok);
        assert!(bad_pipe.error_message.is_some());
        assert_eq!(node.stack_strip().len(), 2);
        node.drop_slot(0);

        assert!(node.eval_kcats("workspace".to_string(), "🔳".to_string()).ok);
        let bad_empty = node.put_into(0, 1);
        assert!(!bad_empty.ok);
        assert!(bad_empty.error_message.is_some());
        assert_eq!(node.stack_strip().len(), 2);
        node.drop_slot(0);

        // 5. Drop a second post from #1 into StreamIn at #0 via `put_into(1, 0)` (proves stream stayed open!)
        assert!(node.eval_kcats("workspace".to_string(), r#""Second Post" 🔀"#.to_string()).ok);
        let put2 = node.put_into(1, 0);
        assert!(put2.ok, "put_into(1, 0) failed: {:?}", put2.error_message);
        let mut got_two = false;
        for _ in 0..30 {
            if node.weave_items(weave_id.clone()).len() >= 2 {
                got_two = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(got_two, "expected both posts in view-stream weave");

        // 6. Calling `view-stream` on a non-pipe fails spec check and leaves `42` intact on stack
        node.drop_slot(0);
        let non_pipe = node.eval_kcats("workspace".to_string(), "42 stream-view-spec".to_string());
        assert!(!non_pipe.ok);
        assert!(node.stack_strip().iter().any(|p| p.type_name == "Number" && p.summary == "42"));

        // 7. Completion offers `stream-watch` bridge for serialized `Stream` capability associations
        node.drop_slot(0);
        node.drop_slot(0);
        assert!(node.eval_kcats("workspace".to_string(), r#"[[type Stream] [id "abc"]] association"#.to_string()).ok);
        let comps = node.complete_kcats_token(
            "workspace".to_string(),
            "stream-view".to_string(),
            String::new(),
        );
        let view_comp = comps
            .iter()
            .find(|c| c.word == "stream-view-spec")
            .expect("stream-view-spec completion present");
        assert!(
            view_comp
                .bridges
                .iter()
                .any(|b| b.code.contains("graph-watch")),
            "expected graph-watch bridge on Stream capability, got {:?}",
            view_comp.bridges
        );
    }

    #[test]
    fn put_into_supports_generic_kcats_receptacles_and_preserves_stack_on_error() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_put_receptacles_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Put Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Char onto String (`"fo" \o` -> `put_into(0, 1)` -> `"foo"`)
        assert!(node.eval_kcats("workspace".to_string(), r#""fo" \o"#.to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "String should be a receptacle target");
        assert!(!strip[0].is_container, "Char should not be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put Char into String failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "\"foo\"");

        // 2. Unsupported type onto String (`42` -> `"foo"`): kcats raises error and stack is restored
        assert!(node.eval_kcats("workspace".to_string(), "42".to_string()).ok);
        let err_res = node.put_into(0, 1);
        assert!(!err_res.ok);
        assert!(err_res.error_message.is_some());
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip[0].summary, "42");
        assert_eq!(strip[1].summary, "\"foo\"");

        // 3. Pair `[b 2]` onto Association (`[[a 1]] association` -> 2 fields)
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ 🗑️ [[a 1]] association [b 2]".to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "Assoc should be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put [k v] into Assoc failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "2 fields");

        // 4. Unsupported type (`42`) onto Association: kcats raises error and stack is restored
        assert!(node.eval_kcats("workspace".to_string(), "42".to_string()).ok);
        let err_res = node.put_into(0, 1);
        assert!(!err_res.ok);
        assert!(err_res.error_message.is_some());
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip[0].summary, "42");
        assert_eq!(strip[1].summary, "2 fields");

        // 5. Byte integer onto Bytes (`"ab" encode 99` -> `3 B`)
        assert!(node.eval_kcats("workspace".to_string(), r#"🗑️ 🗑️ "ab" encode 99"#.to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "Bytes should be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put byte Int into Bytes failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "3 B");

        // 6. Serialized Stream capability association must NOT be treated as a writable receptacle
        assert!(node.eval_kcats(
            "workspace".to_string(),
            r#"🗑️ [[type Stream] [id "abc"]] association [k v]"#.to_string(),
        ).ok);
        let strip = node.stack_strip();
        assert!(!strip[1].is_container, "serialized Stream capability assoc must not be drop target");
        assert!(strip[1].is_append_only);
        let res = node.put_into(0, 1);
        assert!(!res.ok);
        assert_eq!(node.stack_strip().len(), 2);
    }

    struct SharedKeystoreHost {
        store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    impl PlatformHost for SharedKeystoreHost {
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
                level: None,
                charging: true,
                saver: false,
            }
        }
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            MockHost.os_entropy(num_bytes)
        }
        fn secure_get(&self, key: String) -> Option<Vec<u8>> {
            self.store.lock().unwrap().get(&key).cloned()
        }
        fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
            self.store.lock().unwrap().insert(key, value);
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
            OsPermissionStatus::Unsupported
        }
        fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
            false
        }
        fn stop_os_domain(&self, _domain: OsDataDomain) {}
        fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
            false
        }
        fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
            false
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    #[test]
    fn weaves_persist_across_offline_restart_and_reconnect_with_new_peer_ids() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_pw_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_pw_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_pw_b_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        let a_root = node_a.public_identity().address;
        let b_root = node_b.public_identity().address;
        let peer_id_a_1 = node_a.peer_mesh_status().peer_id;
        let peer_id_b_1 = node_b.peer_mesh_status().peer_id;
        let a_peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let b_peer_wid = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr.clone()).ok);

        introduce_via_qr(&node_a, &node_b, "Phone B", "Laptop A", true);
        assert!(node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid));
        assert!(node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid));

        node_a.send_to_weave(a_peer_wid.clone(), "Hello 1:1 before restart".to_string());
        let mut msg1_on_b = false;
        for _ in 0..40 {
            if !node_b.weave_items(b_peer_wid.clone()).is_empty() {
                msg1_on_b = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(msg1_on_b, "node_b should receive initial 1:1 message");

        // Join shared room `"room:trio"`, link stream caps across peers, and exchange a room message
        let jr_a = node_a.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "room:trio" ask 📤 •🗑️"#.to_string());
        let jr_b = node_b.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "room:trio" ask 📤 •🗑️"#.to_string());
        assert!(jr_a.ok && jr_b.ok);
        node_a.drop_slot(0);
        node_b.drop_slot(0);
        link_group_room_pair(&node_a, &node_b, "room:trio");
        let mut room_ready = false;
        for _ in 0..40 {
            node_b.send_to_weave("room:trio".to_string(), "Trio hello".to_string());
            std::thread::sleep(Duration::from_millis(150));
            if !node_a.weave_items("room:trio".to_string()).is_empty() {
                room_ready = true;
                break;
            }
        }
        assert!(room_ready, "node_a should receive message in persisted group room:trio");

        // Ingest one photo and create a custom weave "Temp Feed" on node_a
        let png = make_gradient_png(16, 16, 10, 80, 160);
        let img_res = node_a.ingest_shared_image(
            "persist_sample.png".to_string(),
            "image/png".to_string(),
            16,
            16,
            png,
        );
        assert!(img_res.ok);
        node_a.drop_slot(0);

        let cw_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Temp Feed"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            weave
            "#
            .to_string(),
        );
        assert!(cw_res.ok, "custom new-weave failed: {:?}", cw_res.error_message);
        let temp_wid = match node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected temp weave_id on ToS, got {other:?}"),
        };
        node_a.drop_slot(0);

        // Allow async custom weave / media / vault flushes to land in sqlite before restart
        std::thread::sleep(Duration::from_millis(200));

        // Shut down BOTH nodes cleanly so node_a2 starts completely offline from node_b
        drop(node_a);
        drop(node_b);
        std::thread::sleep(Duration::from_millis(250));
        let _ = std::fs::remove_file(format!("{}.peer_key", db_a.display()));
        let _ = std::fs::remove_file(format!("{}.peer_key", db_b.display()));

        let node_a2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );

        assert_ne!(
            node_a2.peer_mesh_status().peer_id,
            peer_id_a_1,
            "libp2p PeerId must rotate across restarts"
        );
        assert_eq!(
            node_a2.public_identity().address,
            a_root,
            "persistent root identity address must remain identical"
        );

        // Immediately offline at startup: persisted weaves, messages, photos, and vault are present!
        let a2_weaves = node_a2.weaves();
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == a_peer_wid),
            "offline restart must hydrate 1:1 peer weave; got {a2_weaves:?}"
        );
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == "room:trio"),
            "offline restart must hydrate room:trio weave; got {a2_weaves:?}"
        );
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == temp_wid),
            "offline restart must hydrate custom Temp Feed weave; got {a2_weaves:?}"
        );

        let a2_p2p_items = node_a2.weave_items(a_peer_wid.clone());
        assert!(
            a2_p2p_items.iter().any(|wi| matches!(
                &wi.content.nodes[wi.content.root as usize].kind,
                UiKind::Message { content_node, .. }
                    if matches!(&wi.content.nodes[*content_node as usize].kind, UiKind::Text { value, .. } if value == "Hello 1:1 before restart")
            )),
            "persisted 1:1 message must replay offline on startup"
        );
        assert!(
            !node_a2.weave_items("room:trio".to_string()).is_empty(),
            "persisted room:trio messages must replay offline on startup"
        );

        let pcount_res = node_a2.eval_kcats("workspace".to_string(), "photos trusted graph-query 📏".to_string());
        assert!(pcount_res.ok, "photos count eval failed: {:?}", pcount_res.error_message);
        assert_eq!(node_a2.stack_strip()[0].summary, "1");
        node_a2.drop_slot(0);

        let vault_res = node_a2.eval_kcats("workspace".to_string(), "node [streams roles] 🔍 🔳 ask 📤 •🗑️".to_string());
        assert!(vault_res.ok, "vault eval failed: {:?}", vault_res.error_message);
        let vlookup_res = node_a2.eval_kcats(
            "workspace".to_string(),
            "👥 [vault_stream] 🔍 🔀 [weaves_stream] 🔍".to_string(),
        );
        assert!(vlookup_res.ok, "vault lookup failed: {:?}", vlookup_res.error_message);
        assert_eq!(node_a2.stack_strip().len(), 2);
        let vs_tree = node_a2.inspect_slot(1).expect("vault_stream string at slot 1");
        assert!(matches!(
            &vs_tree.nodes[vs_tree.root as usize].kind,
            UiKind::Text { value, .. } if value == &node_a2.keys_snapshot().vault_cap.stream_id
        ));
        node_a2.drop_slot(0);
        node_a2.drop_slot(0);

        // Now start node_b2 WITHOUT calling connect_relay on either node: saved relay auto-reconnects!
        let node_b2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );
        assert_ne!(
            node_b2.peer_mesh_status().peer_id,
            peer_id_b_1,
            "node_b2 libp2p PeerId must also rotate across restarts"
        );

        let mut auto_reconnected = false;
        for _ in 0..40 {
            if !node_a2.peer_mesh_status().connected_peers.is_empty()
                && !node_b2.peer_mesh_status().connected_peers.is_empty()
            {
                auto_reconnected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(auto_reconnected, "saved relays should auto-reconnect after restart");

        node_b2.send_to_weave(
            b_peer_wid.clone(),
            "After reconnect with new PeerId".to_string(),
        );
        let mut delivered_after = false;
        for _ in 0..45 {
            let items = node_a2.weave_items(a_peer_wid.clone());
            if items.len() == 2
                && items.iter().any(|wi| matches!(
                    &wi.content.nodes[wi.content.root as usize].kind,
                    UiKind::Message { content_node, .. }
                        if matches!(&wi.content.nodes[*content_node as usize].kind, UiKind::Text { value, .. } if value == "After reconnect with new PeerId")
                ))
            {
                delivered_after = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            delivered_after,
            "new message after restart must arrive in the SAME peer:<root> weave; got {:?}",
            node_a2.weave_items(a_peer_wid.clone())
        );
        assert_eq!(
            node_a2
                .weaves()
                .iter()
                .filter(|w| w.weave_id == a_peer_wid)
                .count(),
            1,
            "must not create duplicate 1:1 peer weave when PeerId rotates"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn seed_only_vault_recovery_restores_weaves_and_messages_onto_wiped_db() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_seed_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_seed_a_{unique_ns}.db"));
        let db_a_wiped = std::env::temp_dir().join(format!("subverse_seed_a_wiped_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_seed_b_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        let a_root = node_a.public_identity().address;
        let b_root = node_b.public_identity().address;
        let a_peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let b_peer_wid = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr.clone()).ok);
        node_a.set_shipping_address("42 Recovery Way".to_string());

        introduce_via_qr(&node_a, &node_b, "Phone B", "Laptop A", true);
        assert!(node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid));
        assert!(node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid));

        node_a.send_to_weave(a_peer_wid.clone(), "Secret 1:1 history".to_string());
        node_b.send_to_weave(b_peer_wid.clone(), "Reply 1:1 history".to_string());
        let jr_a = node_a.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string());
        assert!(jr_a.ok);
        node_a.drop_slot(0);
        node_a.send_to_weave("party".to_string(), "Party seed recovery".to_string());

        let mut msgs_ready = false;
        for _ in 0..40 {
            let a_p2p = node_a.weave_items(a_peer_wid.clone());
            let b_p2p = node_b.weave_items(b_peer_wid.clone());
            let a_party = node_a.weave_items("party".to_string());
            if a_p2p.len() == 2 && b_p2p.len() == 2 && a_party.len() == 1 {
                msgs_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(msgs_ready, "expected both 1:1 messages and party message sealed before backup");

        // Mirror node_a's public root and blind opaque ciphertext of vault, role streams, and weave streams onto hub_peer!
        let a_keys = node_a.keys_snapshot();
        let expected_root_ts = stream_tree_size_in_store(&db_a, &a_keys.root_address).max(1);
        let root_sync_spec = assoc::Association::derive_iter([
            (fit!("id"), a_keys.root_address.clone().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(expected_root_ts as i64)),
            (fit!("timeout-ms"), Item::Int(2500)),
        ])
        .fit();
        block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), root_sync_spec).into_future())
            .expect("hub should sync public root stream");

        let mut blind_caps: Vec<(String, Vec<u8>, Option<[u8; 32]>, u64)> = Vec::new();
        let v_ts = stream_tree_size_in_store(&db_a, &a_keys.vault_cap.stream_id).max(1);
        blind_caps.push((
            a_keys.vault_cap.stream_id.clone(),
            a_keys.vault_cap.pubkey.clone(),
            a_keys.vault_cap.script_auth.as_ref().map(|(_, _, r)| *r),
            v_ts,
        ));
        {
            let g = node_a.inner.lock().unwrap();
            for role in ["settings", "weaves", "contacts"] {
                if let Some(cap) = g.role_caps.get(role) {
                    let ts = stream_tree_size_in_store(&db_a, &cap.stream_id);
                    if ts > 0 {
                        blind_caps.push((
                            cap.stream_id.clone(),
                            cap.pubkey.clone(),
                            cap.script_auth.as_ref().map(|(_, _, r)| *r),
                            ts,
                        ));
                    }
                }
            }
            for wid in [&a_peer_wid, &"party".to_string()] {
                if let Some(w) = g.weaves.get(wid) {
                    for icap in &w.input_caps {
                        let ts = stream_tree_size_in_store(&db_a, &icap.stream_id);
                        if ts > 0 {
                            blind_caps.push((
                                icap.stream_id.clone(),
                                icap.pubkey.clone(),
                                icap.script_hash,
                                ts,
                            ));
                        }
                    }
                }
            }
        }
        for (sid, pk, sh_opt, min_ts) in &blind_caps {
            let mut pairs = vec![
                (fit!("id"), sid.clone().fit()),
                (fit!("pubkey"), pk.to_vec().fit()),
                (fit!("encrypted"), true.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(*min_ts as i64)),
                (fit!("timeout-ms"), Item::Int(2500)),
            ];
            if let Some(sh) = sh_opt {
                pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                pairs.push((fit!("root-id"), sh.to_vec().fit()));
            }
            let spec = assoc::Association::derive_iter(pairs).fit();
            block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), spec).into_future())
                .expect("hub should sync blind encrypted stream chunks");
        }

        // Verify hub_peer holds ONLY opaque encrypted chunks and ZERO readable plaintext!
        assert_eq!(
            read_stream_with_frontier(&hub_db, &a_keys.vault_cap.stream_id).1,
            0,
            "blind hub relay must not be able to decrypt Private Vault entries"
        );
        assert!(
            stream_tree_size_in_store(&hub_db, &a_keys.vault_cap.stream_id) >= 1,
            "blind hub relay must hold sealed Private Vault chunks"
        );
        let root_sid_expected = a_keys.root_address.clone();

        // Drop BOTH node_a and node_b so hub_peer is the ONLY online peer!
        drop(node_a);
        drop(node_b);
        std::thread::sleep(Duration::from_millis(150));

        // Recover onto a brand-new empty SQLite DB using ONLY the keystore drawer_bundle_v1!
        let node_a_recovered = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a_wiped.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        assert_eq!(node_a_recovered.public_identity().address, root_sid_expected);
        assert!(node_a_recovered.connect_relay(plain_hub_addr).ok);

        let mut recovered_ok = false;
        for _ in 0..45 {
            let weaves = node_a_recovered.weaves();
            let has_p2p = weaves.iter().any(|w| w.weave_id == a_peer_wid);
            let has_party = weaves.iter().any(|w| w.weave_id == "party");
            let p2p_items = node_a_recovered.weave_items(a_peer_wid.clone());
            let party_items = node_a_recovered.weave_items("party".to_string());
            let root_sz = stream_tree_size_in_store(&db_a_wiped, &root_sid_expected);
            if node_a_recovered.shipping_address() == "42 Recovery Way"
                && has_p2p
                && has_party
                && p2p_items.len() == 2
                && party_items.len() == 1
                && root_sz == expected_root_ts
            {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            recovered_ok,
            "seed-only recovery failed: shipping={:?} weaves={:?} p2p={} party={} root_sz={} expected={}",
            node_a_recovered.shipping_address(),
            node_a_recovered.weaves(),
            node_a_recovered.weave_items(a_peer_wid.clone()).len(),
            node_a_recovered.weave_items("party".to_string()).len(),
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
            expected_root_ts,
        );

        let id_count_res = node_a_recovered.eval_kcats("workspace".to_string(), "identity graph-query 📏".to_string());
        assert!(id_count_res.ok, "identity query failed: {:?}", id_count_res.error_message);
        assert_eq!(node_a_recovered.stack_strip()[0].summary, "1");
        node_a_recovered.drop_slot(0);
        assert_eq!(
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
            expected_root_ts,
            "root stream must recover cleanly without forking"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn query_photos_then_send_to_dm_weave_syncs_blob_bytes_across_peers() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_img_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_img_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_img_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Photo Sender".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Photo Viewer".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        introduce_via_qr(&node_a, &node_b, "Photo Viewer", "Photo Sender", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Viewer")
            .expect("Node A should have Photo Viewer DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Sender")
            .expect("Node B should have Photo Sender DM weave")
            .weave_id;

        let png_bytes = make_gradient_png(48, 48, 30, 140, 210);
        let ing = node_a.ingest_shared_image(
            "photo.png".to_string(),
            "image/png".to_string(),
            48,
            48,
            png_bytes.clone(),
        );
        assert!(ing.ok, "ingest_shared_image failed: {:?}", ing.error_message);

        // Query via `photos` (`graph-query`), which converts JSON byte arrays into `Item::List` of ints!
        let q_res = node_a.eval_kcats("workspace".to_string(), "🗑️ photos trusted graph-query first [i] 🔍".to_string());
        assert!(q_res.ok, "photos query failed: {:?}", q_res.error_message);
        assert_eq!(node_a.stack_strip()[0].type_name, "Image");

        let send_res = node_a.send_stack_slot_to_weave(0, dm_b_on_a);
        assert!(send_res.ok, "send_stack_slot_to_weave failed: {:?}", send_res.error_message);

        let mut synced_bytes: Option<Vec<u8>> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let UiKind::Image { preview_bytes: Some(ref b), .. } =
                        &t.nodes[*content_node as usize].kind
                    {
                        synced_bytes = Some(b.clone());
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(
            synced_bytes.as_deref(),
            Some(png_bytes.as_slice()),
            "Node B should sync Blob stream and render decrypted PNG bytes even when sent from graph-query!"
        );

        let b_summary = node_b
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == dm_a_on_b)
            .expect("DM weave summary on B");
        assert!(
            b_summary.preview.contains("🖼️"),
            "Expected friendly image preview in weave summary, got: {:?}",
            b_summary.preview
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn nested_product_photo_syncs_blob_and_fallback_resolves_by_sha256() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_prod_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_prod_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_prod_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Shop Peer".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Buyer Peer".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        introduce_via_qr(&node_a, &node_b, "Buyer Peer", "Shop Peer", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Buyer Peer")
            .expect("Node A should have Buyer Peer DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Shop Peer")
            .expect("Node B should have Shop Peer DM weave")
            .weave_id;

        let png_bytes = make_gradient_png(36, 36, 210, 80, 45);
        assert!(node_a
            .ingest_shared_image(
                "mug.png".to_string(),
                "image/png".to_string(),
                36,
                36,
                png_bytes.clone(),
            )
            .ok);

        // Verify content-addressed sha256 Blob fallback when blob_stream_id has no chunks
        let sha_hex = hex::encode(Sha256::digest(&png_bytes));
        let mut fallback_entries = BTreeMap::new();
        fallback_entries.insert(
            "blob_stream_id".to_string(),
            "missing_blob_stream_id".to_string().fit(),
        );
        fallback_entries.insert("sha256".to_string(), sha_hex.fit());
        assert_eq!(
            mapper::resolve_blob_bytes(&db_a, &fallback_entries).as_deref(),
            Some(png_bytes.as_slice()),
            "resolve_blob_bytes should fall back to content-addressed Blob node by sha256"
        );

        let wrap_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#"🗑️ photos trusted graph-query first [i] 🔍 [[type Product] [id "prod_mug"] [name "Ceramic Mug"] [price 24]] association 🔀 [photo] 🔀 assign"#
                .to_string(),
        );
        assert!(wrap_res.ok, "wrap product failed: {:?}", wrap_res.error_message);
        assert!(node_a.send_stack_slot_to_weave(0, dm_b_on_a).ok);

        let mut card_media_bytes: Option<Vec<u8>> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let UiKind::AssociationCard {
                        media_node: Some(m_idx),
                        ..
                    } = &t.nodes[*content_node as usize].kind
                    {
                        if let UiKind::Image {
                            preview_bytes: Some(ref b),
                            ..
                        } = &t.nodes[*m_idx as usize].kind
                        {
                            card_media_bytes = Some(b.clone());
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(
            card_media_bytes.as_deref(),
            Some(png_bytes.as_slice()),
            "Nested [photo] inside Product AssociationCard should sync Blob stream and populate media_node preview_bytes!"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn notification_module_predicates_watermarks_and_custom_weaves() {
        struct RecordingHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
            notifications: Mutex<Vec<NotificationPayload>>,
        }
        impl RecordingHost {
            fn new() -> Self {
                Self {
                    store: Mutex::new(HashMap::new()),
                    notifications: Mutex::new(Vec::new()),
                }
            }
            fn take_notifications(&self) -> Vec<NotificationPayload> {
                std::mem::take(&mut *self.notifications.lock().unwrap())
            }
        }
        impl PlatformHost for RecordingHost {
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
                    source: "battery".to_string(),
                    level: Some(85),
                    charging: false,
                    saver: false,
                }
            }
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
                OsPermissionStatus::Unsupported
            }
            fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
                false
            }
            fn stop_os_domain(&self, _domain: OsDataDomain) {}
            fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
                false
            }
            fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
                false
            }
            fn on_event(&self, event: NodeEvent) {
                if let NodeEvent::Notify { notification } = event {
                    self.notifications.lock().unwrap().push(notification);
                }
            }
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_nhub_{unique_ns}.db"));
        let db_sender = std::env::temp_dir().join(format!("subverse_nsender_{unique_ns}.db"));
        let db_recv = std::env::temp_dir().join(format!("subverse_nrecv_{unique_ns}.db"));

        let sender_host = Arc::new(RecordingHost::new());
        let recv_host = Arc::new(RecordingHost::new());

        let sender_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_sender.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            sender_host,
        );
        let recv_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_recv.to_string_lossy().to_string(),
            "Alex Phone".to_string(),
            recv_host.clone(),
        );

        // 1. Custom `new-weave` defaults to `[silent]` when `[notify ...]` is omitted
        let silent_weave_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Silent Feed"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            weave
            "#
            .to_string(),
        );
        assert!(
            silent_weave_res.ok,
            "silent custom weave failed: {:?}",
            silent_weave_res.error_message
        );
        recv_node.drop_slot(0);
        let silent_summary = recv_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "Silent Feed")
            .unwrap();
        assert_eq!(silent_summary.category, WeaveCategory::Custom);
        assert!(silent_summary.is_muted);
        assert!(silent_summary.notify_inherited);
        assert_eq!(silent_summary.notify_predicate, "[silent]");

        recv_node.send_to_weave("weave_silent_feed".to_string(), "Quiet ping".to_string());
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(recv_node.weave_items("weave_silent_feed".to_string()).len(), 1);
        assert!(
            recv_host.take_notifications().is_empty(),
            "custom weave without [notify ...] must default to silent"
        );

        // 2. Custom `new-weave` with `[notify ...]` predicate + Notification association override
        let alert_weave_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            "Ticks" stream
            [[btc_usd 95000]] association 📮
            [[btc_usd 105000]] association 📮
            [[title "BTC Watcher"]
             [inputs [1️⃣]]
             [notify [[btc_usd] 🔍 100000 >= [🗑️ [[type Notification] [title "BTC Alert"] [body "Crossed $100k!"] [urgent? ✅]]] [🔳] ↔️]]
             [program [👥 [inputs] 🔍 first 📤 🗑️ 🗑️
                       [✅] [🗑️ 👥 [inputs] 🔍 first 📤 •🗑️ over [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]] 🎒
            weave
            "#
            .to_string(),
        );
        assert!(
            alert_weave_res.ok,
            "BTC Watcher new-weave failed: {:?}",
            alert_weave_res.error_message
        );
        recv_node.drop_slot(0);

        let mut btc_notifs = Vec::new();
        for _ in 0..30 {
            btc_notifs.extend(recv_host.take_notifications());
            if !btc_notifs.is_empty() && recv_node.weave_items("weave_btc_watcher".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert_eq!(btc_notifs.len(), 1, "only >= 100000 tick should notify");
        assert_eq!(btc_notifs[0].title, "BTC Alert");
        assert_eq!(btc_notifs[0].body, "Crossed $100k!");
        assert!(btc_notifs[0].urgent);

        // 3. Raw empty list `[]` (`all`) passed to `new-weave` `[notify []]` notifies on items
        let raw_all_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "All Box"]
             [local-input? ✅]
             [notify []]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            weave
            "#
            .to_string(),
        );
        assert!(raw_all_res.ok, "All Box failed: {:?}", raw_all_res.error_message);
        recv_node.drop_slot(0);
        let all_box_summary = recv_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "All Box")
            .unwrap();
        assert!(!all_box_summary.is_muted);
        assert_eq!(all_box_summary.notify_predicate, "[]");

        recv_node.send_to_weave("weave_all_box".to_string(), "Ping All".to_string());
        let mut all_box_notifs = Vec::new();
        for _ in 0..25 {
            all_box_notifs.extend(recv_host.take_notifications());
            if !all_box_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert_eq!(all_box_notifs.len(), 1);
        assert_eq!(all_box_notifs[0].body, "Ping All");

        // 4. Live P2P chat over Relay Hub: default [all] notifies, foreground suppresses
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(sender_node.connect_relay(hub_addr.clone()).ok);
        assert!(recv_node.connect_relay(hub_addr.clone()).ok);

        introduce_via_qr(&sender_node, &recv_node, "Alex Phone", "Alice Phone", true);
        assert!(recv_node.weaves().iter().any(|w| w.title == "Alice Phone"));
        assert!(sender_node.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string()).ok);
        sender_node.drop_slot(0);
        assert!(recv_node.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string()).ok);
        recv_node.drop_slot(0);
        link_group_room_pair(&sender_node, &recv_node, "party");
        let _ = recv_host.take_notifications();

        let send1 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves input] 🔍 "party" ask 📤 •🗑️ "Hey Alex, want pizza?" 📮 🗑️"#.to_string(),
        );
        assert!(send1.ok);

        let mut p2p_notifs = Vec::new();
        for _ in 0..60 {
            p2p_notifs.extend(recv_host.take_notifications());
            if !p2p_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(p2p_notifs.len(), 1, "group message should notify by default");
        assert_eq!(p2p_notifs[0].weave_id, "party");
        assert_eq!(p2p_notifs[0].body, "Hey Alex, want pizza?");

        // Suppress notifications while viewing `party` in foreground
        recv_node.set_active_foreground_weave(Some("party".to_string()));
        let send2 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves input] 🔍 "party" ask 📤 •🗑️ "Quiet while open" 📮 🗑️"#.to_string(),
        );
        assert!(send2.ok);
        for _ in 0..35 {
            if recv_node.weave_items("party".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(recv_node.weave_items("party".to_string()).len(), 2);
        std::thread::sleep(Duration::from_millis(120));
        assert!(
            recv_host.take_notifications().is_empty(),
            "foreground weave must suppress notifications"
        );
        recv_node.set_active_foreground_weave(None);

        // 5. `node [notify policy|default]` swap semantics (`[]` read, `[[...]]` set returning old, `[🔳]` reset)
        let nw_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"node [notify policy] 🔍 ["party" [[["pizza" "urgent"] keywords]]] ask 📤 •🗑️"#.to_string(),
        );
        assert!(nw_res.ok, "notify/policy swap failed: {:?}", nw_res.error_message);
        // Must have returned the original inherited policy (`[all]`)
        assert!(recv_node.eval_kcats("workspace".to_string(), "emit".to_string()).ok);
        let old_pol_tree = recv_node.inspect_slot(0).expect("emitted old policy on ToS");
        assert!(
            matches!(
                &old_pol_tree.nodes[old_pol_tree.root as usize].kind,
                UiKind::Text { value, .. } if value.contains("all")
            ),
            "expected returned previous notify policy to contain 'all'"
        );
        recv_node.drop_slot(0);

        let pol_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"node [notify policy] 🔍 ["party" []] ask 📤 •🗑️"#.to_string(),
        );
        assert!(pol_res.ok);
        assert!(recv_node.eval_kcats("workspace".to_string(), "emit".to_string()).ok);
        let pol_tree = recv_node.inspect_slot(0).expect("emitted policy on ToS");
        assert!(
            matches!(
                &pol_tree.nodes[pol_tree.root as usize].kind,
                UiKind::Text { value, .. } if value.contains("keywords")
            ),
            "expected emitted notify-policy to contain 'keywords'"
        );
        recv_node.drop_slot(0);

        let kw_report = recv_node.test_weave_notify_policy(
            "party".to_string(),
            r#"[["pizza"] keywords]"#.to_string(),
        );
        assert!(kw_report.valid);
        assert_eq!(kw_report.matched_count, 1);
        assert_eq!(kw_report.total_tested, 2);

        let mention_report =
            recv_node.test_weave_notify_policy("party".to_string(), "[mentions]".to_string());
        assert!(mention_report.valid);
        assert_eq!(mention_report.matched_count, 1);

        // Trust predicate: 0 for unknown sender -> after adding Person trust 5, `1 min-trust` & `5 min-trust` match!
        let trust_before =
            recv_node.test_weave_notify_policy("party".to_string(), "[1 min-trust]".to_string());
        assert!(trust_before.valid);
        assert_eq!(trust_before.matched_count, 0);

        let sender_addr = sender_node.public_identity().address;
        let add_trust = recv_node.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
            "TrustBook" stream stream-info [id] 🔍
            [[type Person] [id "{sender_addr}"] [name "Alice"] [trust 5]] graph-node 🗑️
            "#
            ),
        );
        assert!(add_trust.ok, "adding Person trust failed: {:?}", add_trust.error_message);

        let trust_5 =
            recv_node.test_weave_notify_policy("party".to_string(), "[5 min-trust]".to_string());
        assert!(trust_5.valid);
        assert_eq!(trust_5.matched_count, 2);
        let trust_10 =
            recv_node.test_weave_notify_policy("party".to_string(), "[10 min-trust]".to_string());
        assert!(trust_10.valid);
        assert_eq!(trust_10.matched_count, 0);

        // Sandbox safety: file I/O rejected & infinite loop bounded
        let io_blocked = recv_node.test_weave_notify_policy(
            "party".to_string(),
            r#"["/etc/passwd" file-out slurp]"#.to_string(),
        );
        assert!(!io_blocked.valid);
        assert!(io_blocked
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("word is not defined"));

        let loop_blocked = recv_node.test_weave_notify_policy(
            "party".to_string(),
            "[✅ [🗑️ ✅] 🌀 ▶️]".to_string(),
        );
        assert!(!loop_blocked.valid);
        assert!(loop_blocked
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("step budget"));

        // Persist `[mentions]` for `party` before restarting `recv_node`
        assert!(recv_node.set_weave_notify_policy("party".to_string(), Some("[mentions]".to_string())).ok);
        drop(recv_node);
        std::thread::sleep(Duration::from_millis(200));
        let _ = recv_host.take_notifications();

        // 6. Restart on same SQLite DB & keystore: replays messages into `weave_items` with ZERO duplicate notifications!
        let recv_node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_recv.to_string_lossy().to_string(),
            "Alex Phone".to_string(),
            recv_host.clone(),
        );
        assert!(recv_node2.connect_relay(hub_addr).ok);

        for _ in 0..45 {
            if recv_node2.weave_items("party".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert_eq!(recv_node2.weave_items("party".to_string()).len(), 2);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            recv_host.take_notifications().is_empty(),
            "replayed items past subverse_notify_v1 cursor must emit 0 duplicate notifications"
        );
        let party_after = recv_node2
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "party")
            .unwrap();
        assert_eq!(party_after.notify_predicate, "[mentions]");
        assert!(!party_after.notify_inherited);

        // New message matching `[mentions]` fires 1 notification after restart
        let send3 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves input] 🔍 "party" ask 📤 •🗑️ "Hey Alex, dinner ready!" 📮 🗑️"#.to_string(),
        );
        assert!(send3.ok);
        let mut post_restart_notifs = Vec::new();
        for _ in 0..60 {
            post_restart_notifs.extend(recv_host.take_notifications());
            if !post_restart_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(post_restart_notifs.len(), 1);
        assert_eq!(post_restart_notifs[0].body, "Hey Alex, dinner ready!");

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn stranger_peers_on_shared_relay_never_auto_add_contacts_or_dm_weaves() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_stranger_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_stranger_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_stranger_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Stranger A".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Stranger B".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        for _ in 0..25 {
            if !node_a.peer_mesh_status().connected_peers.is_empty()
                && !node_b.peer_mesh_status().connected_peers.is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(600));

        assert!(
            node_a.weaves().is_empty(),
            "unintroduced mesh peers must NEVER auto-open DM weaves; got {:?}",
            node_a.weaves()
        );
        assert!(
            node_b.weaves().is_empty(),
            "unintroduced mesh peers must NEVER auto-open DM weaves; got {:?}",
            node_b.weaves()
        );
        assert!(node_a.inner.lock().unwrap().contacts.is_empty());
        assert!(node_b.inner.lock().unwrap().contacts.is_empty());

        // Peers != Identities: Node B CAN still fetch an authenticated stream chunk from the untrusted mesh!
        let peer_a = node_a.inner.lock().unwrap().peer_assoc.clone();
        let (_p, pub_sid, pub_pk, key_opt) = create_populated_stream(
            &peer_a,
            true,
            &[assoc::Association::derive_iter([
                (fit!("type"), fit!("Reading")),
                (fit!("id"), fit!("read_anon_mesh")),
                (
                    fit!("name"),
                    "Authenticated Over Untrusted Peer".to_string().fit(),
                ),
            ])
            .fit()],
        )
        .expect("create authenticated stream on Stranger A");

        let peer_b = node_b.inner.lock().unwrap().peer_assoc.clone();
        let mut sync_pairs = vec![
            (fit!("id"), pub_sid.clone().fit()),
            (fit!("pubkey"), pub_pk.fit()),
            (fit!("encrypted"), key_opt.is_some().fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(3000)),
        ];
        if let Some(k) = key_opt {
            sync_pairs.push((fit!("key"), k.fit()));
        }
        let sync_res = block_on_tokio(
            kcats_p2p::stream_sync(peer_b, assoc::Association::derive_iter(sync_pairs).fit())
                .into_future(),
        );
        assert!(
            sync_res.is_ok(),
            "anonymous untrusted libp2p peers must still serve authenticated stream chunks: {sync_res:?}"
        );
        assert_eq!(stream_tree_size_in_store(&db_b, &pub_sid), 1);

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn interactive_onboarding_12_word_backup_drawer_split_wipe_profile_and_restore() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let db_1 = std::env::temp_dir().join(format!("subverse_onb_1_{unique_ns}.db"));
        let db_2 = std::env::temp_dir().join(format!("subverse_onb_2_{unique_ns}.db"));
        let ks_1 = Arc::new(Mutex::new(HashMap::new()));
        let ks_2 = Arc::new(Mutex::new(HashMap::new()));

        // 1. Fresh unprovisioned node starts in Unprovisioned stage with clean slate
        let node1 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_1.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_1),
            }),
        );
        let st0 = node1.onboarding_status();
        assert_eq!(st0.stage, OnboardingStage::Unprovisioned);
        assert_eq!(st0.entropy_events, 0);
        assert!(st0.entropy_target >= 32);
        assert!(node1.weaves().is_empty(), "fresh install must start with clean slate");

        // Fail-closed: cannot generate seed before minimum interactive user entropy events
        let premature = node1.generate_onboarding_seed();
        assert!(
            !premature.ok,
            "generate_onboarding_seed must fail closed before interactive entropy threshold"
        );

        // Feed interactive keystrokes/swirls + jitter
        for i in 0..st0.entropy_target {
            let sample = format!("keystroke-{i}-jitter").into_bytes();
            let prog = node1.record_user_entropy(sample, 100_000 + (i as u64) * 7_919);
            assert_eq!(prog.entropy_events, i + 1);
        }

        let gen = node1.generate_onboarding_seed();
        assert!(gen.ok, "generate_onboarding_seed failed: {:?}", gen.error_message);
        let (words, qa, qb) = match node1.onboarding_status().stage {
            OnboardingStage::AwaitingBackup {
                words,
                quiz_index_a,
                quiz_index_b,
            } => (words, quiz_index_a as usize, quiz_index_b as usize),
            other => panic!("expected AwaitingBackup stage, got {other:?}"),
        };
        assert_eq!(words.len(), 12);
        let phrase = words.join(" ");

        // Verify BIP-39 prefix autocomplete helper
        let sugg = node1.suggest_mnemonic_words("ab".to_string(), 8);
        assert!(sugg.contains(&"abandon".to_string()));

        // Wrong quiz words must be rejected without wiping the pending backup state
        let wrong_quiz = node1.confirm_seed_backup("wrong".to_string(), "words".to_string());
        assert!(!wrong_quiz.ok);
        assert!(matches!(
            node1.onboarding_status().stage,
            OnboardingStage::AwaitingBackup { .. }
        ));

        // Compute the true master_seed & root_sk from the 12 words ONLY in test memory so we can prove
        // that `confirm_seed_backup` NEVER writes either secret into `drawer_bundle_v1`!
        let _ = seed::validate_and_decode_mnemonic_12(&phrase).expect("valid 12 words");
        let b39_seed = seed::mnemonic_to_bip39_seed(&words, "");
        let test_master = seed::master_seed_from_bip39(&*b39_seed);
        let test_hier = seed::derive_master_hierarchy(&*test_master);
        let (test_root_sk, _) = slh_dsa_keypair_from_seed(&*test_hier.root_sk_seed);

        // Pass the 2-word verification quiz -> triggers Drawer-Split provisioning & root wipe!
        let ok_quiz = node1.confirm_seed_backup(words[qa].clone(), words[qb].clone());
        assert!(ok_quiz.ok, "confirm_seed_backup failed: {:?}", ok_quiz.error_message);

        let root_addr_1 = match node1.onboarding_status().stage {
            OnboardingStage::AwaitingProfile { root_address } => root_address,
            other => panic!("expected AwaitingProfile stage, got {other:?}"),
        };
        assert!(!root_addr_1.is_empty());

        // Inspect persisted keystore wrap key & decrypted drawer JSON: ZERO master_seed / root_sk bytes!
        let wrap_blob = ks_1
            .lock()
            .unwrap()
            .get(DRAWER_STATE_KEY)
            .cloned()
            .expect("drawer wrap key must be persisted");
        assert_eq!(wrap_blob.len(), 48);
        let (dr1, _) =
            load_or_migrate_drawer_state(&node1.host, &db_1).expect("decrypted drawer state");
        let drawer_json = serde_json::to_string(&dr1).expect("drawer json");
        assert!(
            !drawer_json.contains(&hex::encode(&*test_master)),
            "drawer_bundle_v1 MUST NOT contain master_seed hex"
        );
        assert!(
            !drawer_json.contains(&encode_b64(&*test_master)),
            "drawer_bundle_v1 MUST NOT contain master_seed base64"
        );
        assert!(
            !drawer_json.contains(&hex::encode(test_root_sk)),
            "drawer_bundle_v1 MUST NOT contain root_sk hex"
        );
        assert!(
            !drawer_json.contains(&encode_b64(&test_root_sk)),
            "drawer_bundle_v1 MUST NOT contain root_sk base64"
        );
        assert!(
            drawer_json.contains("authenticate") && drawer_json.contains("del-proof"),
            "drawer_bundle_v1 must carry 2-level kcats delegate-auth lock; got {drawer_json}"
        );
        assert!(
            !ks_1.lock().unwrap().contains_key("root_seed_v1"),
            "legacy root_seed_v1 must never be written"
        );

        // Parse vCard for profile setup -> verify privacy-by-default checkboxes!
        let vcard = "BEGIN:VCARD\nVERSION:3.0\nFN:Alice Baker\nTEL:+1-555-0199\nEMAIL:alice@example.org\nORG:Wonderland Labs\nADR:;;742 Evergreen Terrace;Springfield;;97477;USA\nEND:VCARD";
        let draft = node1.parse_vcard_for_profile(vcard.to_string());
        assert_eq!(draft.display_name, "Alice Baker");
        assert!(
            draft
                .fields
                .iter()
                .all(|f| !f.publish_public),
            "Phone, Email, Organization, and Address MUST all default to publish_public == false"
        );
        assert!(
            draft
                .fields
                .iter()
                .any(|f| f.kind == ProfileFieldKind::Phone)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Email)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Organization)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Address)
        );
        assert!(draft.save_shipping_privately);
        assert!(draft
            .private_shipping_address
            .contains("742 Evergreen Terrace"));

        // Complete profile setup with avatar PNG and private Vault shipping address
        let avatar_png = make_gradient_png(24, 24, 180, 60, 120);
        let prof_res = node1.complete_profile_setup(
            draft.display_name,
            draft.bio,
            draft.fields,
            Some(AvatarUpload {
                file_name: "avatar.png".to_string(),
                mime_type: "image/png".to_string(),
                width: 24,
                height: 24,
                bytes: avatar_png.clone(),
            }),
            Some(draft.private_shipping_address.clone()),
        );
        assert!(prof_res.ok, "complete_profile_setup failed: {:?}", prof_res.error_message);
        assert_eq!(node1.onboarding_status().stage, OnboardingStage::Ready);
        assert_eq!(node1.public_identity().display_name, "Alice Baker");
        assert_eq!(
            node1.public_identity().avatar_bytes.as_deref(),
            Some(avatar_png.as_slice())
        );
        assert!(node1.shipping_address().contains("742 Evergreen Terrace"));

        // Verify unchecked Phone & Email were NEVER written to the public root stream!
        let (pub_items, _) = read_stream_with_frontier(&db_1, &root_addr_1);
        for it in &pub_items {
            let emitted = it.emit();
            assert!(
                !emitted.contains("555-0199") && !emitted.contains("alice@example.org"),
                "unchecked contact fields must never leak to public root stream: {emitted}"
            );
        }

        // 2. Restore the same 12-word phrase onto a brand-new second device!
        let node2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_2.to_string_lossy().to_string(),
            "Alice Tablet".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_2),
            }),
        );
        let rest_res = node2.restore_from_mnemonic(phrase, String::new());
        assert!(rest_res.ok, "restore_from_mnemonic failed: {:?}", rest_res.error_message);
        assert_eq!(node2.onboarding_status().stage, OnboardingStage::Ready);
        assert_eq!(
            node2.public_identity().address,
            root_addr_1,
            "restoring 12-word mnemonic on a second device MUST derive the exact same root_address (hash(hash(R) delegated-by))"
        );
        assert_ne!(
            node2.keys_snapshot().author_pk,
            node1.keys_snapshot().author_pk,
            "second device MUST generate its own independent hot working_pk"
        );
    }

    #[test]
    fn test_skip_seed_backup_accepting_risk_still_wipes_root_and_provisions_drawer() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let db_path = std::env::temp_dir().join(format!("subverse_skip_onb_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));

        let node = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Skip Test Device".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks),
            }),
        );

        let st0 = node.onboarding_status();
        for i in 0..st0.entropy_target {
            let sample = format!("skip-entropy-{i}").into_bytes();
            let _ = node.record_user_entropy(sample, 200_000 + (i as u64) * 3_571);
        }

        let gen = node.generate_onboarding_seed();
        assert!(gen.ok, "generate_onboarding_seed failed: {:?}", gen.error_message);
        let words = match node.onboarding_status().stage {
            OnboardingStage::AwaitingBackup { words, .. } => words,
            other => panic!("expected AwaitingBackup stage, got {other:?}"),
        };
        assert_eq!(words.len(), 12);

        // Wrong verification must reject while remaining in AwaitingBackup
        let wrong = node.confirm_seed_backup("wrong".to_string(), "words".to_string());
        assert!(!wrong.ok);
        assert!(matches!(
            node.onboarding_status().stage,
            OnboardingStage::AwaitingBackup { .. }
        ));

        let b39_seed = seed::mnemonic_to_bip39_seed(&words, "");
        let test_master = seed::master_seed_from_bip39(&*b39_seed);
        let test_hier = seed::derive_master_hierarchy(&*test_master);
        let (test_root_sk, _) = slh_dsa_keypair_from_seed(&*test_hier.root_sk_seed);

        // Skipping backup after accepting lost-key risk still provisions Drawer-Split and wipes root!
        let skipped = node.skip_seed_backup_accepting_risk();
        assert!(
            skipped.ok,
            "skip_seed_backup_accepting_risk failed: {:?}",
            skipped.error_message
        );
        let root_addr = match node.onboarding_status().stage {
            OnboardingStage::AwaitingProfile { root_address } => root_address,
            other => panic!("expected AwaitingProfile stage, got {other:?}"),
        };
        assert!(!root_addr.is_empty());

        let wrap_blob = ks
            .lock()
            .unwrap()
            .get(DRAWER_STATE_KEY)
            .cloned()
            .expect("drawer wrap key must be persisted");
        assert_eq!(wrap_blob.len(), 48);
        let (dr, _) =
            load_or_migrate_drawer_state(&node.host, &db_path).expect("decrypted drawer state");
        let drawer_json = serde_json::to_string(&dr).expect("drawer json");
        assert!(!drawer_json.contains(&hex::encode(&*test_master)));
        assert!(!drawer_json.contains(&encode_b64(&*test_master)));
        assert!(!drawer_json.contains(&hex::encode(test_root_sk)));
        assert!(!drawer_json.contains(&encode_b64(&test_root_sk)));
        assert!(drawer_json.contains("authenticate") && drawer_json.contains("del-proof"));
        assert!(!ks.lock().unwrap().contains_key("root_seed_v1"));

        // Calling skip again after transition must fail cleanly
        let second_skip = node.skip_seed_backup_accepting_risk();
        assert!(!second_skip.ok);

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn single_scan_qr_introduction_mutual_sas_and_replay_rejection() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_qr_hub_{unique_ns}.db"));
        let db_alice = std::env::temp_dir().join(format!("subverse_qr_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_qr_bob_{unique_ns}.db"));
        let db_eve = std::env::temp_dir().join(format!("subverse_qr_eve_{unique_ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(MockHost),
        );
        let eve = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_eve.to_string_lossy().to_string(),
            "Eve".to_string(),
            Arc::new(MockHost),
        );

        // Publish a Person node on Bob AND on Eve so we can test `trusted` vs raw `graph-query`!
        assert!(bob
            .complete_profile_setup(
                "Bob Builder".to_string(),
                "Carpenter".to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok);
        assert!(eve
            .complete_profile_setup(
                "Eve Attacker".to_string(),
                "Uninvited".to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok);

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(eve.connect_relay(hub_addr).ok);

        // Bob presents QR; Alice scans it
        let QrIntroStage::WaitingForScan { qr_payload, .. } = bob.start_qr_introduction() else {
            panic!("expected WaitingForScan");
        };
        assert!(alice.submit_scanned_qr(qr_payload.clone()).ok);

        let mut alice_sess = None;
        let mut bob_sess = None;
        for _ in 0..45 {
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = alice.qr_intro_status()
            {
                alice_sess = Some((session_id, sas_emoji, sas_code));
            }
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = bob.qr_intro_status()
            {
                bob_sess = Some((session_id, sas_emoji, sas_code));
            }
            if alice_sess.is_some() && bob_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (a_sid, a_em, a_code) = alice_sess.expect("Alice Confirming");
        let (b_sid, b_em, b_code) = bob_sess.expect("Bob Confirming");
        assert_eq!(a_em, b_em);
        assert_eq!(a_code, b_code);

        // Single-use burn check: Eve tries to scan the SAME QR payload after Alice claimed it -> MUST never reach Confirming or hijack Bob!
        let _ = eve.submit_scanned_qr(qr_payload);
        std::thread::sleep(Duration::from_millis(700));
        assert!(
            !matches!(eve.qr_intro_status(), QrIntroStage::Confirming { .. }),
            "replayed single-use QR secret_k must never complete handshake for second scanner; got {:?}",
            eve.qr_intro_status()
        );
        assert!(
            matches!(
                bob.qr_intro_status(),
                QrIntroStage::Confirming { ref peer_address, .. }
                    if peer_address == &alice.public_identity().address
            ),
            "presenter session must remain bound to first verified scanner (Alice)"
        );

        // Alice confirms with IntroPolicy::Ask; Bob confirms with IntroPolicy::Off
        assert!(
            alice
                .confirm_qr_introduction(a_sid, "Bob Builder".to_string(), IntroPolicy::Ask)
                .ok
        );
        assert!(
            bob.confirm_qr_introduction(b_sid, "Alice".to_string(), IntroPolicy::Off)
                .ok
        );

        let bob_wid_on_alice = format!(
            "peer:{}",
            &bob.public_identity().address[..16.min(bob.public_identity().address.len())]
        );
        let alice_wid_on_bob = format!(
            "peer:{}",
            &alice.public_identity().address[..16.min(alice.public_identity().address.len())]
        );

        let prov_a = alice
            .contact_provenance(bob_wid_on_alice.clone())
            .expect("Alice provenance for Bob");
        assert_eq!(prov_a.method, "self");
        assert!(prov_a.is_self_introduced);
        assert_eq!(prov_a.intro_policy, IntroPolicy::Ask);
        assert!(prov_a.can_introduce);
        assert_eq!(prov_a.weave_id, bob_wid_on_alice);
        assert_eq!(
            prov_a.introduced_by_name.as_deref(),
            Some("Self-introduced")
        );

        let prov_b = bob
            .contact_provenance(alice_wid_on_bob.clone())
            .expect("Bob provenance for Alice");
        assert_eq!(prov_b.method, "self");
        assert!(prov_b.is_self_introduced);
        assert_eq!(prov_b.intro_policy, IntroPolicy::Off);
        assert!(!prov_b.can_introduce);

        // Toggle `intro_policy` live via `update_contact_trust`
        assert!(
            bob.update_contact_trust(alice_wid_on_bob.clone(), String::new(), IntroPolicy::Ask)
                .ok
        );
        let prov_b2 = bob.contact_provenance(alice_wid_on_bob).unwrap();
        assert_eq!(prov_b2.intro_policy, IntroPolicy::Ask);
        assert!(prov_b2.can_introduce);

        // Even if Alice's node syncs Eve's public root stream chunks as an untrusted mesh provider,
        // `trusted` MUST exclude Eve's self-asserted Person while returning Bob's Person!
        let eve_keys = eve.keys_snapshot();
        let eve_sync = assoc::Association::derive_iter([
            (fit!("id"), eve_keys.root_address.clone().fit()),
            (fit!("root-id"), eve_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), eve_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("min-tree-size"), Item::Int(3)),
            (fit!("timeout-ms"), Item::Int(2500)),
        ])
        .fit();
        let peer_alice = alice.inner.lock().unwrap().peer_assoc.clone();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_alice, eve_sync).into_future());

        // Wait for Bob's public profile stream to sync into Alice's DB
        let mut trusted_has_bob = false;
        let mut last_emitted = String::new();
        for _ in 0..35 {
            let tr = alice.eval_kcats(
                "workspace".to_string(),
                "identities trusted graph-query".to_string(),
            );
            assert!(tr.ok, "trusted graph-query failed: {:?}", tr.error_message);
            let emitted = {
                let r = alice.eval_kcats("workspace".to_string(), "emit".to_string());
                assert!(r.ok);
                let val = match alice.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
                    Some(UiKind::Text { value, .. }) => value,
                    _ => String::new(),
                };
                alice.drop_slot(0);
                val
            };
            last_emitted = emitted.clone();
            assert!(
                !emitted.contains("Eve Attacker"),
                "`trusted` query MUST NEVER return unintroduced Eve Attacker; got {emitted}"
            );
            if emitted.contains("Bob Builder") {
                trusted_has_bob = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            trusted_has_bob,
            "`trusted` query on Alice should include introduced Bob Builder; last_emitted={last_emitted}"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn online_introduce_can_introduce_gate_persona_ambiguity_and_unilateral_accept() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_oi_hub_{unique_ns}.db"));
        let db_alice = std::env::temp_dir().join(format!("subverse_oi_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_oi_bob_{unique_ns}.db"));
        let db_carol = std::env::temp_dir().join(format!("subverse_oi_carol_{unique_ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(MockHost),
        );
        let carol = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_carol.to_string_lossy().to_string(),
            "Carol".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(carol.connect_relay(hub_addr).ok);

        // Alice <-> Bob with Alice initially setting `can_introduce = false` on Bob!
        let QrIntroStage::WaitingForScan { qr_payload: qr_b, .. } = bob.start_qr_introduction()
        else {
            panic!("expected bob QR");
        };
        assert!(alice.submit_scanned_qr(qr_b).ok);
        let mut a_s = None;
        let mut b_s = None;
        for _ in 0..45 {
            if let QrIntroStage::Confirming { session_id, .. } = alice.qr_intro_status() {
                a_s = Some(session_id);
            }
            if let QrIntroStage::Confirming { session_id, .. } = bob.qr_intro_status() {
                b_s = Some(session_id);
            }
            if a_s.is_some() && b_s.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(alice
            .confirm_qr_introduction(a_s.unwrap(), "Bob".to_string(), IntroPolicy::Off)
            .ok);
        assert!(bob
            .confirm_qr_introduction(b_s.unwrap(), "Alice".to_string(), IntroPolicy::Ask)
            .ok);

        // Bob <-> Carol with `can_introduce = true`
        introduce_via_qr(&carol, &bob, "Bob", "Carol", true);

        let alice_addr = alice.public_identity().address;
        let bob_addr = bob.public_identity().address;
        let carol_addr = carol.public_identity().address;
        let bob_wid_on_alice = format!("peer:{}", &bob_addr[..16.min(bob_addr.len())]);
        let carol_wid_on_alice = format!("peer:{}", &carol_addr[..16.min(carol_addr.len())]);
        let alice_wid_on_carol = format!("peer:{}", &alice_addr[..16.min(alice_addr.len())]);

        // 1. Persona ambiguity guard: Person linked to 2 SubverseIdentities MUST fail `introduce` explicitly!
        {
            let b_keys = bob.keys_snapshot();
            let mut writes = Vec::new();
            let peer_assoc = {
                let mut g = bob.inner.lock().unwrap();
                let p_node: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("Person")),
                    (fit!("id"), "person_dual".to_string().fit()),
                    (fit!("name"), "Dual Persona".to_string().fit()),
                ])
                .fit();
                let e1: Item = assoc::Association::derive_iter([
                    (fit!("source_id"), "person_dual".to_string().fit()),
                    (fit!("relation"), fit!("has_identity")),
                    (fit!("target_id"), format!("subverse_{alice_addr}").fit()),
                    (fit!("edge_id"), "edge_dual_1".to_string().fit()),
                ])
                .fit();
                let e2: Item = assoc::Association::derive_iter([
                    (fit!("source_id"), "person_dual".to_string().fit()),
                    (fit!("relation"), fit!("has_identity")),
                    (fit!("target_id"), format!("subverse_{carol_addr}").fit()),
                    (fit!("edge_id"), "edge_dual_2".to_string().fit()),
                ])
                .fit();
                for it in [p_node, e1, e2] {
                    queue_role_write(&b_keys, &mut g, "contacts", it, &mut writes);
                }
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&peer_assoc, writes);
        }
        let ambig_call = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"node [personas introduce] 🔍 [[type Person] [id "person_dual"] [name "Dual Persona"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association pair ask 📤 •🗑️ [message] 🔍"#
            ),
        );
        assert!(ambig_call.ok);
        let ambig_msg = match bob.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            _ => String::new(),
        };
        assert!(
            ambig_msg.contains("linked SubverseIdentities"),
            "Person with >= 2 SubverseIdentities must fail `introduce` to prevent cross-persona linking; got {:?}",
            ambig_msg
        );
        while !bob.stack_strip().is_empty() {
            bob.drop_slot(0);
        }

        // 2. Gate check: Bob calls `introduce` while Alice has `can_introduce == false` for Bob -> Alice silently drops!
        let intro_blocked = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"node [personas introduce] 🔍 [[type SubverseIdentity] [address "{alice_addr}"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association pair ask 📤 •🗑️"#
            ),
        );
        assert!(intro_blocked.ok, "bob introduce failed: {:?}", intro_blocked.error_message);
        bob.drop_slot(0);

        // Wait until Carol receives her invite (since Carol set can_introduce=true on Bob), then verify Alice dropped hers!
        for _ in 0..35 {
            if !carol.pending_introductions().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            !carol.pending_introductions().is_empty(),
            "Carol (can_introduce=true) should receive Bob's invite"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            alice.pending_introductions().is_empty(),
            "Alice (can_introduce=false on Bob) MUST silently drop Bob's IntroductionInvite"
        );
        assert!(
            alice.weave_items(bob_wid_on_alice.clone()).is_empty(),
            "silently dropped invite must produce zero weave timeline clutter"
        );

        // Carol ignores her first invite
        let c_inv_1 = carol.pending_introductions()[0].invite_id.clone();
        assert!(carol.ignore_introduction(c_inv_1).ok);
        assert!(carol.pending_introductions().is_empty());

        // 3. Alice enables `IntroPolicy::Ask` for Bob -> Bob's next `introduce` delivers `UiKind::IntroInvite`!
        assert!(
            alice
                .update_contact_trust(bob_wid_on_alice.clone(), String::new(), IntroPolicy::Ask)
                .ok
        );
        let intro_ok = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"node [personas introduce] 🔍 [[type SubverseIdentity] [address "{alice_addr}"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association pair ask 📤 •🗑️"#
            ),
        );
        assert!(intro_ok.ok);
        bob.drop_slot(0);

        let mut alice_inv = None;
        for _ in 0..40 {
            if let Some(p) = alice.pending_introductions().into_iter().next() {
                alice_inv = Some(p);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let inv = alice_inv.expect("Alice should now receive PendingIntroView from Bob");
        assert_eq!(inv.introducer_address, bob_addr);
        assert_eq!(inv.subject_address, carol_addr);

        // Verify interactive UiKind::IntroInvite card rendered in Bob's DM timeline on Alice
        let mut saw_intro_card = false;
        for _ in 0..30 {
            let bob_items = alice.weave_items(bob_wid_on_alice.clone());
            if bob_items.iter().any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(
                        &n.kind,
                        UiKind::IntroInvite { subject_address, status, .. }
                            if subject_address == &carol_addr && status == "pending"
                    )
                })
            }) {
                saw_intro_card = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            saw_intro_card,
            "expected UiKind::IntroInvite card in introducer's DM weave"
        );

        // Unilateral silent acceptance: Alice accepts (with default `IntroPolicy::Off`), Carol ignores!
        assert!(
            alice
                .accept_introduction(inv.invite_id, "Carol C".to_string(), IntroPolicy::Off)
                .ok
        );
        if let Some(cp) = carol.pending_introductions().into_iter().next() {
            let _ = carol.ignore_introduction(cp.invite_id);
        }

        assert!(
            alice.weaves().iter().any(|w| w.weave_id == carol_wid_on_alice),
            "Alice accepting online intro should open E2EE DM weave to Carol"
        );
        let carol_prov = alice
            .contact_provenance(carol_wid_on_alice)
            .expect("Alice provenance for Carol");
        assert_eq!(carol_prov.method, "brokered");
        assert!(!carol_prov.is_self_introduced);
        assert_eq!(carol_prov.intro_policy, IntroPolicy::Off);
        assert_eq!(
            carol_prov.introduced_by_address.as_deref(),
            Some(bob_addr.as_str())
        );
        assert!(!carol_prov.can_introduce, "brokered intro policy defaults to Off");
        assert_eq!(carol_prov.introduced_by_name.as_deref(), Some("Bob"));

        assert!(
            !carol.weaves().iter().any(|w| w.weave_id == alice_wid_on_carol),
            "unilateral acceptance must NOT force a DM weave or back-ping onto Carol"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    struct TestNotifyHost {
        store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        notifications: Mutex<Vec<NotificationPayload>>,
    }

    impl TestNotifyHost {
        fn new() -> Self {
            Self {
                store: Arc::new(Mutex::new(HashMap::new())),
                notifications: Mutex::new(Vec::new()),
            }
        }

        fn snapshot_notifications(&self) -> Vec<NotificationPayload> {
            self.notifications.lock().unwrap().clone()
        }
    }

    impl PlatformHost for TestNotifyHost {
        fn network_state(&self) -> HostNetworkState {
            MockHost.network_state()
        }
        fn power_state(&self) -> HostPowerState {
            MockHost.power_state()
        }
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            MockHost.os_entropy(num_bytes)
        }
        fn secure_get(&self, key: String) -> Option<Vec<u8>> {
            self.store.lock().unwrap().get(&key).cloned()
        }
        fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
            self.store.lock().unwrap().insert(key, value);
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
            OsPermissionStatus::Unsupported
        }
        fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
            false
        }
        fn stop_os_domain(&self, _domain: OsDataDomain) {}
        fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
            false
        }
        fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
            false
        }
        fn on_event(&self, event: NodeEvent) {
            if let NodeEvent::Notify { notification } = event {
                self.notifications.lock().unwrap().push(notification);
            }
        }
    }

    fn start_test_relay_hub(db_path: &Path) -> (Item, String) {
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            db_path.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();
        (hub_peer, hub_addr)
    }

    fn pair_via_qr_with_policies(
        scanner: &Arc<SubverseNode>,
        presenter: &Arc<SubverseNode>,
        name_for_presenter: &str,
        policy_on_scanner: IntroPolicy,
        name_for_scanner: &str,
        policy_on_presenter: IntroPolicy,
    ) {
        let QrIntroStage::WaitingForScan { qr_payload, .. } = presenter.start_qr_introduction()
        else {
            panic!("expected presenter WaitingForScan stage");
        };
        assert!(scanner.submit_scanned_qr(qr_payload).ok);
        let mut s_sid = None;
        let mut p_sid = None;
        for _ in 0..50 {
            if let QrIntroStage::Confirming { session_id, .. } = scanner.qr_intro_status() {
                s_sid = Some(session_id);
            }
            if let QrIntroStage::Confirming { session_id, .. } = presenter.qr_intro_status() {
                p_sid = Some(session_id);
            }
            if s_sid.is_some() && p_sid.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            scanner
                .confirm_qr_introduction(
                    s_sid.expect("scanner Confirming"),
                    name_for_presenter.to_string(),
                    policy_on_scanner,
                )
                .ok
        );
        assert!(
            presenter
                .confirm_qr_introduction(
                    p_sid.expect("presenter Confirming"),
                    name_for_scanner.to_string(),
                    policy_on_presenter,
                )
                .ok
        );
    }

    #[test]
    fn test_brokered_intro_ask_e2e_notifications_and_messaging() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let hub_db = std::env::temp_dir().join(format!("subverse_bask_hub_{ns}.db"));

        let host_a = Arc::new(TestNotifyHost::new());
        let host_b = Arc::new(TestNotifyHost::new());
        let host_c = Arc::new(TestNotifyHost::new());

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bask_a_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Alice".to_string(),
            host_a.clone(),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bask_b_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Bob".to_string(),
            host_b.clone(),
        );
        let carol = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bask_c_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Carol".to_string(),
            host_c.clone(),
        );

        let (hub_peer, hub_addr) = start_test_relay_hub(&hub_db);

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(carol.connect_relay(hub_addr).ok);

        pair_via_qr_with_policies(
            &bob,
            &alice,
            "Alice",
            IntroPolicy::Ask,
            "Bob",
            IntroPolicy::Ask,
        );
        pair_via_qr_with_policies(
            &carol,
            &alice,
            "Alice",
            IntroPolicy::Ask,
            "Carol",
            IntroPolicy::Ask,
        );

        let alice_addr = alice.public_identity().address;
        let bob_addr = bob.public_identity().address;
        let carol_addr = carol.public_identity().address;
        let alice_wid = format!("peer:{}", &alice_addr[..16.min(alice_addr.len())]);
        let bob_wid = format!("peer:{}", &bob_addr[..16.min(bob_addr.len())]);
        let carol_wid = format!("peer:{}", &carol_addr[..16.min(carol_addr.len())]);

        let intro_out = alice.introduce_contacts(
            bob_addr.clone(),
            carol_addr.clone(),
            Some("Met at the workshop".to_string()),
        );
        assert!(intro_out.ok, "introduce_contacts failed: {:?}", intro_out.error_message);

        // Verify Alice's outbound cards show `is_own = true`, `status = "sent"`, `note`, and friendly preview
        let alice_bob_items = alice.weave_items(bob_wid.clone());
        assert!(
            alice_bob_items.iter().any(|wi| wi.content.nodes.iter().any(|n| matches!(
                &n.kind,
                UiKind::IntroInvite { is_own, status, note, subject_address, subject_weave_id, .. }
                    if *is_own
                        && status == "sent"
                        && note.as_deref() == Some("Met at the workshop")
                        && subject_address == &carol_addr
                        && subject_weave_id.as_deref() == Some(carol_wid.as_str())
            ))),
            "expected Alice outbound IntroInvite card in Bob's DM weave"
        );
        let alice_bob_sum = alice
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == bob_wid)
            .expect("Bob weave on Alice");
        assert!(
            alice_bob_sum.preview.contains("Sent introduction"),
            "unexpected preview on Alice outbound intro: {}",
            alice_bob_sum.preview
        );

        // Wait until Bob and Carol both receive their pending intros and notifications
        let mut bob_inv = None;
        let mut carol_inv = None;
        for _ in 0..50 {
            if bob_inv.is_none() {
                bob_inv = bob.pending_introductions().into_iter().next();
            }
            if carol_inv.is_none() {
                carol_inv = carol.pending_introductions().into_iter().next();
            }
            if bob_inv.is_some() && carol_inv.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let b_inv = bob_inv.expect("Bob must receive PendingIntroView");
        let c_inv = carol_inv.expect("Carol must receive PendingIntroView");
        assert_eq!(b_inv.introducer_weave_id, alice_wid);
        assert_eq!(b_inv.note.as_deref(), Some("Met at the workshop"));
        assert_eq!(c_inv.introducer_weave_id, alice_wid);
        assert_eq!(c_inv.note.as_deref(), Some("Met at the workshop"));

        // Verify Notify events emitted on both Bob and Carol
        let mut b_notified = false;
        let mut c_notified = false;
        for _ in 0..30 {
            b_notified = host_b.snapshot_notifications().iter().any(|n| {
                n.weave_id == alice_wid
                    && n.body.contains("wants to introduce you to")
                    && n.body.contains("Met at the workshop")
            });
            c_notified = host_c.snapshot_notifications().iter().any(|n| {
                n.weave_id == alice_wid
                    && n.body.contains("wants to introduce you to")
                    && n.body.contains("Met at the workshop")
            });
            if b_notified && c_notified {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(b_notified, "Bob should emit clickable notification for Ask intro");
        assert!(c_notified, "Carol should emit clickable notification for Ask intro");

        // Both Bob and Carol accept with default Off policy
        assert!(
            bob.accept_introduction(b_inv.invite_id, "Carol B".to_string(), IntroPolicy::Off)
                .ok
        );
        assert!(
            carol
                .accept_introduction(c_inv.invite_id, "Bob C".to_string(), IntroPolicy::Off)
                .ok
        );

        let prov_c_on_b = bob.contact_provenance(carol_wid.clone()).expect("Carol prov on Bob");
        assert_eq!(prov_c_on_b.method, "brokered");
        assert!(!prov_c_on_b.is_self_introduced);
        assert_eq!(prov_c_on_b.intro_policy, IntroPolicy::Off);
        assert_eq!(
            prov_c_on_b.introduced_by_address.as_deref(),
            Some(alice_addr.as_str())
        );

        let prov_b_on_c = carol.contact_provenance(bob_wid.clone()).expect("Bob prov on Carol");
        assert_eq!(prov_b_on_c.method, "brokered");
        assert!(!prov_b_on_c.is_self_introduced);
        assert_eq!(prov_b_on_c.intro_policy, IntroPolicy::Off);

        // Verify Bob's card inside Alice's weave updates to accepted + subject_weave_id
        assert!(bob.weave_items(alice_wid.clone()).iter().any(|wi| {
            wi.content.nodes.iter().any(|n| matches!(
                &n.kind,
                UiKind::IntroInvite { is_own, status, subject_weave_id, .. }
                    if !*is_own
                        && status == "accepted"
                        && subject_weave_id.as_deref() == Some(carol_wid.as_str())
            ))
        }));

        // Verify bidirectional E2EE DM messaging between Bob and Carol after brokered intro acceptance
        bob.send_to_weave(carol_wid.clone(), "Hey Carol, nice to meet you!".to_string());
        carol.send_to_weave(bob_wid.clone(), "Hi Bob! Glad Alice introduced us.".to_string());

        let mut both_delivered = false;
        for _ in 0..90 {
            let carol_from_bob = carol.weave_items(bob_wid.clone()).iter().any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(&n.kind, UiKind::Text { value, .. } if value.contains("nice to meet you"))
                })
            });
            let bob_from_carol = bob.weave_items(carol_wid.clone()).iter().any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(&n.kind, UiKind::Text { value, .. } if value.contains("Glad Alice introduced us"))
                })
            });
            if carol_from_bob && bob_from_carol {
                both_delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            both_delivered,
            "Bob and Carol must exchange E2EE DMs after accepting brokered introduction"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn test_brokered_intro_auto_policy_and_no_transitive_auto() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let hub_db = std::env::temp_dir().join(format!("subverse_bauto_hub_{ns}.db"));

        let host_b = Arc::new(TestNotifyHost::new());
        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bauto_a_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Alice".to_string(),
            Arc::new(TestNotifyHost::new()),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bauto_b_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Bob".to_string(),
            host_b.clone(),
        );
        let carol = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bauto_c_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Carol".to_string(),
            Arc::new(TestNotifyHost::new()),
        );
        let dave = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_bauto_d_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Dave".to_string(),
            Arc::new(TestNotifyHost::new()),
        );

        let (hub_peer, hub_addr) = start_test_relay_hub(&hub_db);

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(carol.connect_relay(hub_addr.clone()).ok);
        assert!(dave.connect_relay(hub_addr).ok);

        // Bob trusts Alice with IntroPolicy::Auto
        pair_via_qr_with_policies(
            &bob,
            &alice,
            "Alice",
            IntroPolicy::Auto,
            "Bob",
            IntroPolicy::Ask,
        );
        pair_via_qr_with_policies(
            &carol,
            &alice,
            "Alice",
            IntroPolicy::Ask,
            "Carol",
            IntroPolicy::Ask,
        );
        pair_via_qr_with_policies(
            &dave,
            &carol,
            "Carol",
            IntroPolicy::Ask,
            "Dave",
            IntroPolicy::Ask,
        );

        let alice_addr = alice.public_identity().address;
        let bob_addr = bob.public_identity().address;
        let carol_addr = carol.public_identity().address;
        let dave_addr = dave.public_identity().address;
        let alice_wid = format!("peer:{}", &alice_addr[..16.min(alice_addr.len())]);
        let carol_wid = format!("peer:{}", &carol_addr[..16.min(carol_addr.len())]);
        let dave_wid = format!("peer:{}", &dave_addr[..16.min(dave_addr.len())]);

        let out = alice.introduce_contacts(
            bob_addr.clone(),
            carol_addr.clone(),
            Some("Auto test".to_string()),
        );
        assert!(out.ok);

        // Bob must auto-accept Carol without manual `accept_introduction`
        let mut auto_done = false;
        for _ in 0..80 {
            if bob.weaves().iter().any(|w| w.weave_id == carol_wid)
                && bob.contact_provenance(carol_wid.clone()).is_some()
            {
                auto_done = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(auto_done, "Bob with IntroPolicy::Auto must auto-add Carol's peer weave");
        assert!(bob.pending_introductions().is_empty(), "Auto-accepted intro must not remain pending");

        let carol_prov = bob
            .contact_provenance(carol_wid.clone())
            .expect("Auto-added Carol provenance");
        assert_eq!(carol_prov.method, "brokered");
        assert_eq!(carol_prov.intro_policy, IntroPolicy::Off);
        assert!(!carol_prov.can_introduce, "auto-added contact policy MUST be forced to Off");

        let mut saw_auto_card = false;
        for _ in 0..30 {
            if bob.weave_items(alice_wid.clone()).iter().any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(
                        &n.kind,
                        UiKind::IntroInvite { status, subject_weave_id, .. }
                            if status == "auto_accepted"
                                && subject_weave_id.as_deref() == Some(carol_wid.as_str())
                    )
                })
            }) {
                saw_auto_card = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            saw_auto_card,
            "expected auto_accepted UiKind::IntroInvite card in Alice DM weave on Bob"
        );

        let mut saw_auto_notify = false;
        for _ in 0..25 {
            if host_b
                .snapshot_notifications()
                .iter()
                .any(|n| n.body.contains("Auto-added") && n.body.contains("Auto test"))
            {
                saw_auto_notify = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(saw_auto_notify, "expected Auto-added notification on Bob");

        // Transitive auto-accept guard: Carol accepts Bob and introduces Bob <-> Dave -> Bob MUST drop it silently!
        let mut c_inv_id = None;
        for _ in 0..40 {
            if let Some(p) = carol.pending_introductions().into_iter().next() {
                c_inv_id = Some(p.invite_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            carol
                .accept_introduction(c_inv_id.expect("Carol pending intro"), "Bob".to_string(), IntroPolicy::Off)
                .ok
        );
        assert!(carol.introduce_contacts(bob_addr, dave_addr, None).ok);
        std::thread::sleep(Duration::from_millis(800));
        assert!(
            bob.pending_introductions().is_empty(),
            "auto-added Carol has Off policy and MUST NOT trigger Ask/Auto on Bob"
        );
        assert!(
            !bob.weaves().iter().any(|w| w.weave_id == dave_wid),
            "Bob must NEVER auto-add Dave transitively through Carol"
        );
        assert!(
            bob.weave_items(carol_wid).is_empty(),
            "dropped transitive intro must leave Carol's DM timeline clean"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn test_brokered_intro_already_contact_preserves_provenance() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let hub_db = std::env::temp_dir().join(format!("subverse_balready_hub_{ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_balready_a_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Alice".to_string(),
            Arc::new(TestNotifyHost::new()),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_balready_b_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Bob".to_string(),
            Arc::new(TestNotifyHost::new()),
        );
        let carol = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            std::env::temp_dir()
                .join(format!("subverse_balready_c_{ns}.db"))
                .to_string_lossy()
                .to_string(),
            "Carol".to_string(),
            Arc::new(TestNotifyHost::new()),
        );

        let (hub_peer, hub_addr) = start_test_relay_hub(&hub_db);

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(carol.connect_relay(hub_addr).ok);

        pair_via_qr_with_policies(&bob, &alice, "Alice", IntroPolicy::Ask, "Bob", IntroPolicy::Ask);
        pair_via_qr_with_policies(
            &carol,
            &alice,
            "Alice",
            IntroPolicy::Ask,
            "Carol",
            IntroPolicy::Ask,
        );
        // Bob and Carol ALREADY know each other directly via QR!
        pair_via_qr_with_policies(
            &carol,
            &bob,
            "Bob Direct",
            IntroPolicy::Ask,
            "Carol Direct",
            IntroPolicy::Ask,
        );

        let alice_addr = alice.public_identity().address;
        let bob_addr = bob.public_identity().address;
        let carol_addr = carol.public_identity().address;
        let alice_wid = format!("peer:{}", &alice_addr[..16.min(alice_addr.len())]);
        let carol_wid = format!("peer:{}", &carol_addr[..16.min(carol_addr.len())]);

        assert!(alice.introduce_contacts(bob_addr, carol_addr.clone(), None).ok);

        let mut saw_already_card = false;
        for _ in 0..50 {
            if bob.weave_items(alice_wid.clone()).iter().any(|wi| {
                wi.content.nodes.iter().any(|n| matches!(
                    &n.kind,
                    UiKind::IntroInvite { status, subject_address, subject_weave_id, .. }
                        if status == "already_contact"
                            && subject_address == &carol_addr
                            && subject_weave_id.as_deref() == Some(carol_wid.as_str())
                ))
            }) {
                saw_already_card = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(saw_already_card, "expected already_contact card when subject is already known");
        assert!(bob.pending_introductions().is_empty(), "already_contact must NOT queue pending intro");

        let prov = bob.contact_provenance(carol_wid).expect("Carol provenance preserved");
        assert!(prov.is_self_introduced);
        assert_eq!(prov.method, "self");
        assert_eq!(prov.intro_policy, IntroPolicy::Ask);
        assert_eq!(prov.introduced_by_name.as_deref(), Some("Self-introduced"));
        assert_eq!(prov.local_name, "Carol Direct");

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn subverse_module_passes_kcats_idiom_linter() {
        let lint_path = PathBuf::from("/home/v/workspace/kcats/corpus/lint.kcats");
        if !lint_path.exists() {
            return;
        }
        let lint_src = std::fs::read_to_string(&lint_path).expect("read lint.kcats");
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let _ = PlatformConfig::init(
            PathBuf::from("/tmp/lint_dummy.db"),
            Cache::new(cache_dir).expect("cache"),
        );

        for (name, src) in [
            ("subverse.kcats", SUBVERSE_MODULE_SRC),
            ("subverse_repl.kcats", SUBVERSE_REPL_MODULE_SRC),
            ("batteries.kcats", BATTERIES_SRC.trim()),
            ("notify.kcats", NOTIFY_MODULE_SRC),
            ("chat_weaver.kcats", DEFAULT_CHAT_WEAVER_SRC.trim()),
        ] {
            let mut env = Environment::default();
            env.stack.push_front(src.to_string().fit());
            serialize::parse_input(&mut env, "read".to_string()).expect("parse module read");
            let mut env = block_on_tokio(axiom::eval(env));
            env.stack.push_front(lint_src.clone().fit());
            serialize::parse_input(&mut env, "read ▶️".to_string()).expect("parse lint eval");
            let mut done = block_on_tokio(axiom::eval(env));
            let top = done.stack.pop_front().expect("linter output on stack");
            assert_eq!(
                top,
                false.fit(),
                "{name} failed corpus/lint.kcats idiom linter: {}",
                top.emit()
            );
        }
    }

    fn provision_via_onboarding(
        cache_dir: &Path,
        schemas_dir: &Path,
        db_path: &Path,
        ks: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        dev_name: &str,
        display_name: &str,
        bio: &str,
    ) -> (Arc<SubverseNode>, String) {
        let node = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            dev_name.to_string(),
            Arc::new(SharedKeystoreHost { store: ks }),
        );
        let st = node.onboarding_status();
        for i in 0..st.entropy_target {
            let _ = node.record_user_entropy(
                format!("test-entropy-{dev_name}-{i}").into_bytes(),
                100_000 + (i as u64) * 4_999,
            );
        }
        assert!(node.generate_onboarding_seed().ok);
        let (words, qa, qb) = match node.onboarding_status().stage {
            OnboardingStage::AwaitingBackup {
                words,
                quiz_index_a,
                quiz_index_b,
            } => (words, quiz_index_a as usize, quiz_index_b as usize),
            other => panic!("expected AwaitingBackup, got {other:?}"),
        };
        let phrase = words.join(" ");
        assert!(node.confirm_seed_backup(words[qa].clone(), words[qb].clone()).ok);
        assert!(
            node.complete_profile_setup(
                display_name.to_string(),
                bio.to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok
        );
        assert_eq!(node.onboarding_status().stage, OnboardingStage::Ready);
        (node, phrase)
    }

    #[test]
    fn qr_device_pairing_2hop_delegation_offline_dual_write_and_lazy_dm_sync() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_pair_hub_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_pair_phone_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_pair_laptop_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_pair_bob_{unique_ns}.db"));

        let ks_phone = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (phone, _phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Alice Phone",
            "Alice",
            "Phone bio",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );
        let laptop = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr.clone()).ok);

        introduce_via_qr(&phone, &bob, "Bob", "Alice", true);
        let alice_root = phone.public_identity().address;
        let bob_root = bob.public_identity().address;
        let bob_wid = format!("peer:{}", &bob_root[..16.min(bob_root.len())]);
        let alice_wid = format!("peer:{}", &alice_root[..16.min(alice_root.len())]);

        phone.send_to_weave(bob_wid.clone(), "From Phone before pairing".to_string());
        let mut bob_got_initial = false;
        for _ in 0..40 {
            if bob.weave_items(alice_wid.clone()).len() == 1 {
                bob_got_initial = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_got_initial, "Bob should receive initial DM from Phone");

        // Local QR Pairing (2-hop delegation Root -> Phone -> Laptop, zero cold seed!)
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            laptop.start_pair_new_device()
        else {
            panic!("expected laptop WaitingForExistingDevice");
        };
        let scan_res = phone.submit_scanned_pair_qr(qr_payload);
        assert!(scan_res.ok, "submit_scanned_pair_qr failed: {:?}", scan_res.error_message);

        let mut laptop_sas = None;
        let mut phone_sess = None;
        for _ in 0..50 {
            if let PairDeviceStage::Confirming {
                sas_emoji,
                sas_code,
                is_authorizer: false,
                ..
            } = laptop.device_pair_status()
            {
                laptop_sas = Some((sas_emoji, sas_code));
            }
            if let PairDeviceStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                is_authorizer: true,
                ..
            } = phone.device_pair_status()
            {
                phone_sess = Some((session_id, sas_emoji, sas_code));
            }
            if laptop_sas.is_some() && phone_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (l_em, l_code) = laptop_sas.expect("Laptop Confirming");
        let (p_sid, p_em, p_code) = phone_sess.expect("Phone Confirming");
        assert_eq!((l_em, l_code), (p_em, p_code), "Pairing SAS must match symmetrically");

        let conf = phone.confirm_device_pairing(p_sid);
        assert!(conf.ok, "confirm_device_pairing failed: {:?}", conf.error_message);

        let mut laptop_paired = false;
        for _ in 0..60 {
            let st = laptop.device_pair_status();
            let onb = laptop.onboarding_status().stage;
            if matches!(st, PairDeviceStage::Completed { hop_depth: 2, .. })
                && onb == OnboardingStage::Ready
                && laptop.weave_items(bob_wid.clone()).len() == 1
            {
                laptop_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            laptop_paired,
            "Laptop failed to complete 2-hop pairing & hydrate Phone's weaves; pair={:?} onb={:?} weaves={:?}",
            laptop.device_pair_status(),
            laptop.onboarding_status().stage,
            laptop.weaves()
        );
        assert_eq!(laptop.public_identity().address, alice_root);
        let l_info = laptop.device_delegation_info();
        assert_eq!(l_info.hop_depth, 2);
        assert!(l_info.can_upgrade_to_direct);
        let p_keys = phone.keys_snapshot();
        let l_keys = laptop.keys_snapshot();
        assert_ne!(l_keys.device_slot_hex, p_keys.device_slot_hex);

        // Verify Phone's hot working_sk NEVER entered Laptop's keystore
        let wrap_blob = ks_laptop
            .lock()
            .unwrap()
            .get(DRAWER_STATE_KEY)
            .cloned()
            .expect("laptop keystore wrap key");
        assert_eq!(wrap_blob.len(), 48);
        let (laptop_dr, _) =
            load_or_migrate_drawer_state(&laptop.host, &db_laptop).expect("laptop drawer");
        let laptop_drawer_json = serde_json::to_string(&laptop_dr).unwrap();
        assert!(!laptop_drawer_json.contains(&hex::encode(p_keys.author_sk)));
        assert!(!laptop_drawer_json.contains(&encode_b64(&p_keys.author_sk)));

        // Restart Phone, Laptop, and Bob completely offline to prove concurrent offline dual-write
        // writes onto distinct device-scoped streams (`dm_out(phone_slot)` vs `dm_out(laptop_slot)`),
        // then reconnect and verify Bob lazily discovers Laptop's DM slot in 1 weave!
        drop(phone);
        drop(laptop);
        drop(bob);
        std::thread::sleep(Duration::from_millis(200));

        let phone2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_phone),
            }),
        );
        let laptop2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
        );
        let bob2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );

        let p_dm_sid = phone2.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        let l_dm_sid = laptop2.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        assert_ne!(p_dm_sid, l_dm_sid, "Phone & Laptop must use distinct per-device DM streams");

        // Concurrent offline writes on BOTH devices!
        phone2.send_to_weave(bob_wid.clone(), "Offline from Phone".to_string());
        laptop2.send_to_weave(bob_wid.clone(), "Offline from Laptop".to_string());

        // Reconnect all 3 nodes to Hub; Bob must lazily discover Laptop's DM slot and see all 3!
        assert!(phone2.connect_relay(hub_addr.clone()).ok);
        assert!(laptop2.connect_relay(hub_addr.clone()).ok);
        assert!(bob2.connect_relay(hub_addr).ok);

        let mut converged = false;
        for _ in 0..70 {
            let b_cnt = bob2.weave_items(alice_wid.clone()).len();
            let p_cnt = phone2.weave_items(bob_wid.clone()).len();
            let l_cnt = laptop2.weave_items(bob_wid.clone()).len();
            if b_cnt == 3 && p_cnt == 3 && l_cnt == 3 {
                converged = true;
                break;
            }
            if b_cnt < 3 || p_cnt < 3 || l_cnt < 3 {
                block_on_tokio(async {
                    poll_peer_dm_slots_async(&bob2).await;
                    poll_peer_dm_slots_async(&phone2).await;
                    poll_peer_dm_slots_async(&laptop2).await;
                });
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            converged,
            "Expected all 3 nodes to converge to 3 DMs across 2 sending devices: bob={} phone={} laptop={}",
            bob2.weave_items(alice_wid.clone()).len(),
            phone2.weave_items(bob_wid.clone()).len(),
            laptop2.weave_items(bob_wid.clone()).len()
        );

        // Verify wire messages never leak device names (`author_name` omitted on wire, random 128-bit `msg_id`)
        // and peers see identical resolved sender identity ("Alice") regardless of which device sent!
        for sid in [&p_dm_sid, &l_dm_sid] {
            let (raw_msgs, _) = read_stream_with_frontier(&db_bob, sid);
            for raw in &raw_msgs {
                if let Some(e) = extract_assoc_entries(raw) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("Message") {
                        assert!(
                            !e.contains_key("author_name"),
                            "Wire Message must omit author_name/device_name; got {e:?}"
                        );
                        let mid = e.get("id").and_then(item_as_str).unwrap_or_default();
                        assert!(
                            mid.starts_with("msg_")
                                && mid.len() == 36
                                && mid[4..].bytes().all(|b| b.is_ascii_hexdigit()),
                            "Wire msg_id must be random 128-bit hex (no stream prefix/seq/ts); got {mid:?}"
                        );
                    }
                }
                let emitted = raw.emit();
                assert!(!emitted.contains("Alice Phone") && !emitted.contains("Alice Laptop"));
            }
        }
        // Revocation-only public root stream: ZERO DelegatedKey nodes exist on Alice's public root stream!
        for store_path in [&db_bob, &db_phone] {
            let root_nodes = kcats_db::open_shared_store(store_path)
                .unwrap()
                .lock()
                .unwrap()
                .list_live_nodes(&alice_root)
                .unwrap();
            assert!(
                root_nodes.iter().all(|n| n.node_type != "DelegatedKey"),
                "Public root stream must not publish DelegatedKey allow-lists; found {:?}",
                root_nodes
                    .iter()
                    .filter(|n| n.node_type == "DelegatedKey")
                    .collect::<Vec<_>>()
            );
        }
        // Private Vault device inventory is synced across Alice's own devices!
        let mut vault_synced = false;
        for _ in 0..40 {
            let pd = phone2.known_devices();
            let ld = laptop2.known_devices();
            if pd.len() == 2
                && ld.len() == 2
                && pd.iter().any(|d| d.device_name == "Alice Phone")
                && pd.iter().any(|d| d.device_name == "Alice Laptop")
                && ld.iter().any(|d| d.device_name == "Alice Phone")
                && ld.iter().any(|d| d.device_name == "Alice Laptop")
            {
                vault_synced = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            vault_synced,
            "Phone and Laptop must share private VaultDevice records; phone={:?} laptop={:?}",
            phone2.known_devices(),
            laptop2.known_devices()
        );
        // Minimal public profile slots: only Phone edited its profile, so Laptop's slot is NOT in ProfileSlotBeacon streams
        let pub_prof_slots = block_on_tokio(discover_public_profile_slots_async(
            &hub_peer,
            &hub_db,
            &p_keys.root_id_bytes,
            600,
        ));
        assert!(pub_prof_slots.contains(&p_keys.device_slot_hex));
        assert!(
            !pub_prof_slots.contains(&l_keys.device_slot_hex),
            "Device that never edited profile must not leak into ProfileSlotBeacon streams: {pub_prof_slots:?}"
        );
        for w_item in bob2.weave_items(alice_wid) {
            match &w_item.content.nodes[w_item.content.root as usize].kind {
                UiKind::Message {
                    is_own,
                    author_name,
                    ..
                } => {
                    assert!(!*is_own);
                    assert_eq!(
                        author_name, "Alice",
                        "Bob must see unified 'Alice' author regardless of Phone vs Laptop"
                    );
                }
                other => panic!("expected UiKind::Message on Bob's weave, got {other:?}"),
            }
        }
        for peer_node in [&phone2, &laptop2] {
            for w_item in peer_node.weave_items(bob_wid.clone()) {
                match &w_item.content.nodes[w_item.content.root as usize].kind {
                    UiKind::Message { is_own, .. } => {
                        assert!(*is_own, "own message sent from any device must render is_own=true");
                    }
                    other => panic!("expected UiKind::Message on own weave, got {other:?}"),
                }
            }
            let summary = peer_node
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == bob_wid)
                .expect("Bob weave summary");
            assert!(
                !summary.preview.contains("Alice Phone")
                    && !summary.preview.contains("Alice Laptop")
            );
        }

        // Retroactive fix check: even a legacy wire message stamped with "Google Pixel 10 Pro XL"
        // resolves to authoritative contact/profile name "Alice" via author_id!
        let legacy_leaked_msg = make_message_item(
            &alice_root,
            "Google Pixel 10 Pro XL",
            now_epoch_ms(),
            "old msg".to_string().fit(),
        );
        let db_names = load_subverse_identity_names(&db_bob);
        let resolved_tree = {
            let mut bg = bob2.inner.lock().unwrap();
            let local_ids = local_identity_list(&bg);
            let author_names = build_known_author_names(db_names, &bg);
            let known_contact_addrs: HashSet<String> = bg.contacts.keys().cloned().collect();
            let SessionInner {
                ref mut handles,
                ref mut next_handle_seq,
                ref handoff_labels,
                ref intro_statuses,
                ..
            } = *bg;
            let mut builder = ArenaBuilder {
                db_path: &db_bob,
                nodes: Vec::new(),
                handle_registry: handles,
                slot_drills: None,
                next_handle_seq,
                stack_items: &[],
                handoff_labels,
                local_identities: &local_ids,
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &known_contact_addrs,
                intro_statuses,
                relation_counts: &HashMap::new(),
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: None,
                summary_only_docs: false,
            };
            builder.build_tree(&legacy_leaked_msg, false)
        };
        match &resolved_tree.nodes[resolved_tree.root as usize].kind {
            UiKind::Message {
                is_own,
                author_name,
                ..
            } => {
                assert!(!*is_own);
                assert_eq!(author_name, "Alice");
            }
            other => panic!("expected UiKind::Message, got {other:?}"),
        }

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn stolen_phone_revocation_and_1hop_mnemonic_upgrade_preserves_laptop_streams() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_rev_hub_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_rev_phone_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_rev_laptop_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_rev_bob_{unique_ns}.db"));

        let ks_phone = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (phone, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Alice Phone",
            "Alice",
            "",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );
        let laptop = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr).ok);
        introduce_via_qr(&phone, &bob, "Bob", "Alice", true);

        let alice_root = phone.public_identity().address;
        let bob_root = bob.public_identity().address;
        let bob_wid = format!("peer:{}", &bob_root[..16.min(bob_root.len())]);
        let alice_wid = format!("peer:{}", &alice_root[..16.min(alice_root.len())]);

        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            laptop.start_pair_new_device()
        else {
            panic!("expected WaitingForExistingDevice");
        };
        assert!(phone.submit_scanned_pair_qr(qr_payload).ok);
        let mut p_sid = None;
        for _ in 0..100 {
            if let PairDeviceStage::Confirming {
                session_id,
                is_authorizer: true,
                ..
            } = phone.device_pair_status()
            {
                p_sid = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(phone.confirm_device_pairing(p_sid.expect("phone Confirming")).ok);

        let mut laptop_paired = false;
        for _ in 0..120 {
            if matches!(
                laptop.device_pair_status(),
                PairDeviceStage::Completed { .. }
            ) && laptop.weaves().iter().any(|w| w.weave_id == bob_wid)
            {
                laptop_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            laptop_paired,
            "Laptop failed to complete pairing & hydrate Bob weave; status={:?}, weaves={:?}",
            laptop.device_pair_status(),
            laptop.weaves()
        );

        let phone_info = phone.device_delegation_info();
        let laptop_keys_before = laptop.keys_snapshot();
        let laptop_dm_sid_before = laptop.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();

        // Laptop sends msg 1 on its 2-hop stream; verify Bob receives it.
        laptop.send_to_weave(bob_wid.clone(), "Laptop msg 1".to_string());
        let mut bob_got_1 = false;
        for _ in 0..100 {
            if bob.weave_items(alice_wid.clone()).len() == 1 {
                bob_got_1 = true;
                break;
            }
            block_on_tokio(poll_peer_dm_slots_async(&bob));
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_got_1, "Bob must receive Laptop msg 1 before upgrade/revocation");

        // Upgrade Laptop in-place from 2-hop -> 1-hop direct root delegation using mnemonic!
        let upg = laptop.upgrade_delegation_with_mnemonic(phrase.clone(), String::new());
        assert!(upg.ok, "upgrade_delegation_with_mnemonic failed: {:?}", upg.error_message);
        let l_info_after = laptop.device_delegation_info();
        assert_eq!(l_info_after.hop_depth, 1);
        assert!(!l_info_after.can_upgrade_to_direct);
        let laptop_keys_after = laptop.keys_snapshot();
        assert_eq!(laptop_keys_after.device_slot_hex, laptop_keys_before.device_slot_hex);
        assert_eq!(laptop_keys_after.child_hash, laptop_keys_before.child_hash);
        let laptop_dm_sid_after = laptop.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        assert_eq!(laptop_dm_sid_after, laptop_dm_sid_before);

        // Revoke stolen Phone using mnemonic!
        let rev = laptop.revoke_device_with_mnemonic(
            phrase,
            String::new(),
            phone_info.child_hash_b64,
            Some("stolen".to_string()),
        );
        assert!(rev.ok, "revoke_device_with_mnemonic failed: {:?}", rev.error_message);

        // Wait until Bob syncs the root revocation
        let alice_root_bytes = laptop_keys_after.root_id_bytes;
        let phone_child_hash = phone.keys_snapshot().child_hash;
        let mut bob_saw_revocation = false;
        for _ in 0..100 {
            let is_rev = kcats_db::open_shared_store(&db_bob)
                .ok()
                .and_then(|s| {
                    s.lock().ok().and_then(|st| {
                        let p = st.is_key_revoked(&alice_root_bytes, &phone_child_hash).ok()?;
                        let l = st
                            .is_key_revoked(&alice_root_bytes, &laptop_keys_after.child_hash)
                            .ok()?;
                        Some(p && !l)
                    })
                })
                .unwrap_or(false);
            if is_rev {
                bob_saw_revocation = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_saw_revocation, "Bob must observe Phone revoked and Laptop active");

        // Stolen Phone tries to append a rogue DM, while upgraded Laptop appends msg 2 on its SAME stream!
        phone.send_to_weave(bob_wid.clone(), "Rogue stolen phone msg".to_string());
        laptop.send_to_weave(bob_wid, "Laptop msg 2 post-revocation".to_string());

        let mut bob_got_2 = false;
        for _ in 0..100 {
            let texts: Vec<String> = bob
                .weave_items(alice_wid.clone())
                .into_iter()
                .map(|it| format!("{:?}", it.content))
                .collect();
            assert!(
                !texts.iter().any(|t| t.contains("Rogue stolen phone msg")),
                "Revoked Phone's new chunks MUST be rejected by Bob; got {texts:?}"
            );
            if texts.iter().any(|t| t.contains("Laptop msg 2 post-revocation")) {
                bob_got_2 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            bob_got_2,
            "Upgraded 1-hop Laptop's msg 2 on existing stream MUST still be accepted after Phone revocation"
        );

        // Verify ZERO DelegatedKey nodes were ever published onto Alice's public root stream!
        let bob_root_nodes = kcats_db::open_shared_store(&db_bob)
            .unwrap()
            .lock()
            .unwrap()
            .list_live_nodes(&alice_root)
            .unwrap();
        assert!(
            bob_root_nodes.iter().all(|n| n.node_type != "DelegatedKey"),
            "Public root stream must remain revocation-only (no DelegatedKey nodes)"
        );

        // Verify private Vault device list on Laptop shows Phone revoked and Laptop active!
        let l_devs = laptop.known_devices();
        assert!(
            l_devs
                .iter()
                .any(|d| d.child_hash_b64 == encode_b64(&phone_child_hash) && d.is_revoked),
            "Laptop's Vault device list must show stolen Phone as revoked; got {l_devs:?}"
        );
        assert!(
            l_devs
                .iter()
                .any(|d| d.is_current_device && !d.is_revoked && d.hop_depth == 1),
            "Laptop's Vault device list must show Laptop active at hop_depth=1; got {l_devs:?}"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn true_seed_only_disaster_recovery_mints_new_slot_and_restores_without_forking() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_dr_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_dr_a_{unique_ns}.db"));
        let db_b_rec = std::env::temp_dir().join(format!("subverse_dr_b_rec_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_dr_bob_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_rec = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (node_a, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_a,
            Arc::clone(&ks_a),
            "Original Phone A",
            "Alice Disaster",
            "Recovered bio",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        node_a.set_shipping_address("77 Disaster Recovery Rd".to_string());
        introduce_via_qr(&node_a, &bob, "Bob", "Alice Disaster", true);

        let a_root = node_a.public_identity().address;
        let b_root = bob.public_identity().address;
        let peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let a_keys = node_a.keys_snapshot();
        let slot_a = a_keys.device_slot_hex.clone();

        node_a.send_to_weave(peer_wid.clone(), "DM before total wipe".to_string());
        assert!(node_a.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string()).ok);
        node_a.drop_slot(0);
        node_a.send_to_weave("party".to_string(), "Party before total wipe".to_string());

        // Push manifest & profile slots and mirror blind encrypted Vault/role/weave/profile chunks to Hub!
        block_on_tokio(async {
            sync_device_manifest_async(&node_a).await;
            sync_profile_slots_async(&node_a).await;
        });

        let root_sync = assoc::Association::derive_iter([
            (fit!("id"), a_root.clone().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), root_sync).into_future());

        let prof_sid_a = derive_profile_stream_id_for_slot(&a_keys.root_id_bytes, &slot_a);
        let prof_ts = stream_tree_size_in_store(&db_a, &prof_sid_a).max(1);
        let prof_sync = assoc::Association::derive_iter([
            (fit!("id"), prof_sid_a.fit()),
            (fit!("pubkey"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(prof_ts as i64)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), prof_sync).into_future());

        let mut blind_caps: Vec<(String, Vec<u8>, Option<[u8; 32]>, u64)> = Vec::new();
        blind_caps.push((
            a_keys.vault_cap.stream_id.clone(),
            a_keys.vault_cap.pubkey.clone(),
            a_keys.vault_cap.script_auth.as_ref().map(|(_, _, r)| *r),
            stream_tree_size_in_store(&db_a, &a_keys.vault_cap.stream_id).max(1),
        ));
        {
            let g = node_a.inner.lock().unwrap();
            for role in ["settings", "weaves", "contacts"] {
                if let Some(cap) = g.role_caps.get(role) {
                    let ts = stream_tree_size_in_store(&db_a, &cap.stream_id);
                    if ts > 0 {
                        blind_caps.push((
                            cap.stream_id.clone(),
                            cap.pubkey.clone(),
                            cap.script_auth.as_ref().map(|(_, _, r)| *r),
                            ts,
                        ));
                    }
                }
            }
            for wid in [&peer_wid, &"party".to_string()] {
                if let Some(w) = g.weaves.get(wid) {
                    for icap in &w.input_caps {
                        let ts = stream_tree_size_in_store(&db_a, &icap.stream_id);
                        if ts > 0 {
                            blind_caps.push((
                                icap.stream_id.clone(),
                                icap.pubkey.clone(),
                                icap.script_hash,
                                ts,
                            ));
                        }
                    }
                }
            }
        }
        for (sid, pk, sh_opt, min_ts) in &blind_caps {
            let mut pairs = vec![
                (fit!("id"), sid.clone().fit()),
                (fit!("pubkey"), pk.to_vec().fit()),
                (fit!("encrypted"), true.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(*min_ts as i64)),
                (fit!("timeout-ms"), Item::Int(2500)),
            ];
            if let Some(sh) = sh_opt {
                pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                pairs.push((fit!("root-id"), sh.to_vec().fit()));
            }
            let _ = block_on_tokio(
                kcats_p2p::stream_sync(hub_peer.clone(), assoc::Association::derive_iter(pairs).fit())
                    .into_future(),
            );
        }

        // Destroy original device A + Bob completely so ONLY Hub + 12 words remain!
        drop(node_a);
        drop(bob);
        std::thread::sleep(Duration::from_millis(180));

        // Fresh empty device B restores with ONLY the 12-word phrase and connects to Hub!
        let recovered = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b_rec.to_string_lossy().to_string(),
            "Fresh Device B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_rec),
            }),
        );
        let rest = recovered.restore_from_mnemonic(phrase, String::new());
        assert!(rest.ok, "restore_from_mnemonic failed: {:?}", rest.error_message);
        assert_eq!(recovered.public_identity().address, a_root);
        let slot_rec = recovered.keys_snapshot().device_slot_hex;
        assert_ne!(
            slot_rec, slot_a,
            "True seed-only disaster recovery MUST mint a fresh device slot to prevent stream forks"
        );

        assert!(recovered.connect_relay(hub_addr).ok);

        let mut recovered_ok = false;
        for _ in 0..55 {
            let d_info = recovered.keys_snapshot();
            let weaves = recovered.weaves();
            let has_dm = weaves.iter().any(|w| w.weave_id == peer_wid);
            let has_party = weaves.iter().any(|w| w.weave_id == "party");
            let dm_cnt = recovered.weave_items(peer_wid.clone()).len();
            let party_cnt = recovered.weave_items("party".to_string()).len();
            let name = recovered.public_identity().display_name;
            if d_info.known_device_slots.contains(&slot_a)
                && d_info.known_device_slots.contains(&slot_rec)
                && recovered.shipping_address() == "77 Disaster Recovery Rd"
                && has_dm
                && has_party
                && dm_cnt == 1
                && party_cnt == 1
                && name == "Alice Disaster"
            {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(140));
        }
        assert!(
            recovered_ok,
            "Seed-only recovery failed to discover old slot & hydrate history: slots={:?} name={:?} shipping={:?} weaves={:?} dm={} party={}",
            recovered.keys_snapshot().known_device_slots,
            recovered.public_identity().display_name,
            recovered.shipping_address(),
            recovered.weaves(),
            recovered.weave_items(peer_wid.clone()).len(),
            recovered.weave_items("party".to_string()).len(),
        );

        // Appending on recovered device B uses its OWN fresh slot without forking A's party stream!
        let rec_party_out = recovered.inner.lock().unwrap().weaves["party"].output_caps[0]
            .stream_id
            .clone();
        recovered.send_to_weave("party".to_string(), "New msg from B after wipe".to_string());
        let mut party_appended = false;
        for _ in 0..35 {
            if recovered.weave_items("party".to_string()).len() == 2 {
                party_appended = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            party_appended,
            "Recovered device B should append new party msg onto its own fresh slot stream (got {})",
            recovered.weave_items("party".to_string()).len()
        );
        assert!(
            recovered.inner.lock().unwrap().weaves["party"]
                .input_caps
                .iter()
                .any(|c| c.stream_id != rec_party_out),
            "Party weave should keep old device A's stream read-only while writing to fresh device B stream"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn deniable_cross_persona_identity_link_verifies_persists_edge_and_rejects_forgery() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let _ = PlatformConfig::init(
            PathBuf::from("/tmp/subverse_link_kcats_dummy.db"),
            Cache::new(cache_dir.clone()).expect("cache"),
        );

        // 1. Verify Rust `build_kem_link_challenge` / `respond_kem_link_challenge` match `kcats` stdlib
        //    `kem-link-challenge` / `kem-link-respond` byte-for-byte!
        let mut a_seed_demo = [0u8; 32];
        a_seed_demo[..21].copy_from_slice(b"alice-main-cross-demo");
        let (a_sk_demo, a_pk_demo) = kem_keypair_from_seed(&a_seed_demo);
        let (rust_ct, rust_expected_tag) =
            intro::build_kem_link_challenge(&a_pk_demo, "anon-id", "main-id", "joe-id")
                .expect("build_kem_link_challenge");
        let rust_resp_tag = intro::respond_kem_link_challenge(
            &a_sk_demo,
            &rust_ct,
            "anon-id",
            "main-id",
            "joe-id",
        )
        .expect("respond_kem_link_challenge");
        assert_eq!(rust_resp_tag, rust_expected_tag);

        let a_kp_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("kem-key")),
            (fit!("algorithm"), fit!("ml-kem-1024-p384")),
            (fit!("public"), a_pk_demo.clone().fit()),
            (fit!("secret"), a_sk_demo.to_vec().fit()),
        ])
        .fit();
        let a_pub_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("kem-key")),
            (fit!("algorithm"), fit!("ml-kem-1024-p384")),
            (fit!("public"), a_pk_demo.clone().fit()),
        ])
        .fit();

        // Cross-check 1: kcats `kem-link-respond` decapsulates Rust `build_kem_link_challenge` ciphertext to identical tag
        let mut env = Environment::default();
        env.stack.push_front(a_kp_item.clone());
        env.stack.push_front(rust_ct.clone().fit());
        env.stack.push_front("main-id".to_string().fit());
        env.stack.push_front("anon-id".to_string().fit());
        env.stack.push_front("joe-id".to_string().fit());
        serialize::parse_input(&mut env, "kem-link-respond".to_string())
            .expect("parse kem-link-respond");
        let mut out_env = block_on_tokio(axiom::eval(env));
        let kcats_tag = match out_env.stack.pop_front() {
            Some(Item::Bytes(b)) => b.to_vec(),
            other => panic!("expected Bytes from kem-link-respond, got {other:?}"),
        };
        assert_eq!(
            kcats_tag.as_slice(),
            &rust_expected_tag,
            "Rust build_kem_link_challenge and kcats kem-link-respond MUST match byte-for-byte"
        );

        // Cross-check 2: kcats `kem-link-challenge` ciphertext decapsulates in Rust `respond_kem_link_challenge` to identical tag
        let mut venv = Environment::default();
        venv.stack.push_front(a_pub_item);
        venv.stack.push_front("main-id".to_string().fit());
        venv.stack.push_front("anon-id".to_string().fit());
        venv.stack.push_front("joe-id".to_string().fit());
        serialize::parse_input(&mut venv, "kem-link-challenge".to_string())
            .expect("parse kem-link-challenge");
        let mut vdone = block_on_tokio(axiom::eval(venv));
        let kcats_ch_list = match vdone.stack.pop_front() {
            Some(Item::List(l)) if l.len() == 2 => l,
            other => panic!("expected 2-element list from kem-link-challenge, got {other:?}"),
        };
        let kcats_ct = mapper::resolve_bytes_field(&kcats_ch_list[0])
            .expect("kem-link-challenge [0] ciphertext");
        let kcats_exp_tag = extract_bytes_32(&kcats_ch_list[1])
            .expect("kem-link-challenge [1] expected-tag");
        let rust_from_kcats = intro::respond_kem_link_challenge(
            &a_sk_demo,
            &kcats_ct,
            "anon-id",
            "main-id",
            "joe-id",
        )
        .expect("Rust respond_kem_link_challenge on kcats ciphertext");
        assert_eq!(rust_from_kcats, kcats_exp_tag);

        // 2. Live Subverse P2P nodes: AliceMain, AnonAlice, Joe, Eve
        let hub_db = std::env::temp_dir().join(format!("subverse_lnk_hub_{unique_ns}.db"));
        let db_main = std::env::temp_dir().join(format!("subverse_lnk_main_{unique_ns}.db"));
        let db_anon = std::env::temp_dir().join(format!("subverse_lnk_anon_{unique_ns}.db"));
        let db_joe = std::env::temp_dir().join(format!("subverse_lnk_joe_{unique_ns}.db"));
        let db_eve = std::env::temp_dir().join(format!("subverse_lnk_eve_{unique_ns}.db"));

        let alice_main = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_main.to_string_lossy().to_string(),
            "Alice Main".to_string(),
            Arc::new(MockHost),
        );
        let anon_alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_anon.to_string_lossy().to_string(),
            "Anon Shopper".to_string(),
            Arc::new(MockHost),
        );
        let joe = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_joe.to_string_lossy().to_string(),
            "Joe".to_string(),
            Arc::new(MockHost),
        );
        let eve = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_eve.to_string_lossy().to_string(),
            "Eve".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(alice_main.connect_relay(hub_addr.clone()).ok);
        assert!(anon_alice.connect_relay(hub_addr.clone()).ok);
        assert!(joe.connect_relay(hub_addr.clone()).ok);
        assert!(eve.connect_relay(hub_addr).ok);

        // Mirror AliceMain's public root stream onto Hub so Joe can look up AliceMain's DH key on demand!
        let main_keys = alice_main.keys_snapshot();
        let main_root_sync = assoc::Association::derive_iter([
            (fit!("id"), main_keys.root_address.clone().fit()),
            (fit!("root-id"), main_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), main_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), main_root_sync).into_future());

        // AnonAlice <-> Joe and Eve <-> Joe introduce via QR
        introduce_via_qr(&anon_alice, &joe, "Joe", "Anon Shopper", true);
        introduce_via_qr(&eve, &joe, "Joe", "Eve", true);

        let anon_root = anon_alice.public_identity().address;
        let joe_root = joe.public_identity().address;
        let eve_root = eve.public_identity().address;
        let joe_wid_on_anon = format!("peer:{}", &joe_root[..16.min(joe_root.len())]);
        let joe_wid_on_eve = format!("peer:{}", &joe_root[..16.min(joe_root.len())]);

        // AnonAlice sends valid deniable cross-persona link to Joe
        let res = anon_alice.send_identity_link(
            joe_wid_on_anon,
            main_keys.root_address.clone(),
            main_keys.dh_secret.to_vec(),
        );
        assert!(res.ok, "send_identity_link failed: {:?}", res.error_message);

        let mut link_verified = false;
        for _ in 0..50 {
            let links = joe.linked_identities();
            if links
                .iter()
                .any(|l| l.source_address == anon_root && l.target_address == main_keys.root_address)
                && links
                    .iter()
                    .any(|l| l.source_address == main_keys.root_address && l.target_address == anon_root)
            {
                link_verified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            link_verified,
            "Joe must verify & persist bidirectional :same_actor_as edges; got {:?}",
            joe.linked_identities()
        );

        let qres = joe.eval_kcats("workspace".to_string(), "linked-identities trusted graph-query 📏".to_string());
        assert!(qres.ok, "linked-identities query failed: {:?}", qres.error_message);
        let q_len = joe.stack_strip()[0].summary.parse::<usize>().unwrap_or(0);
        assert!(q_len >= 2, "expected >= 2 bidirectional linked-identities rows, got {q_len}");
        joe.drop_slot(0);

        // Designated-verifier deniability property: Joe generates `(kem_ct, joe_forgeable)` himself
        // using ONLY AliceMain's public KEM key, so third parties have zero cryptographic certainty
        // Joe didn't fabricate the transcript `(kem_ct, proof_tag)` on his own!
        let (sim_ct, joe_forgeable) = intro::build_kem_link_challenge(
            &main_keys.dh_public,
            &anon_root,
            &main_keys.root_address,
            &joe_root,
        )
        .expect("Joe designated-verifier challenge");
        let intercepted_proof = intro::respond_kem_link_challenge(
            &main_keys.dh_secret,
            &sim_ct,
            &anon_root,
            &main_keys.root_address,
            &joe_root,
        )
        .expect("Alice response");
        assert_eq!(joe_forgeable, intercepted_proof);

        // Replay / stream-ownership / challenge-binding rejection:
        // 1. Eve replays `intercepted_proof` claiming `current_address = anon_root` in Eve's stream
        // 2. Eve replays `intercepted_proof` claiming `current_address = eve_root` -> unissued challenge / wrong proof
        {
            let eve_keys = eve.keys_snapshot();
            let mut writes = Vec::new();
            let eve_pa = {
                let mut g = eve.inner.lock().unwrap();
                for (cid, proof_vec) in [
                    (anon_root.clone(), intercepted_proof.to_vec()),
                    (eve_root.clone(), intercepted_proof.to_vec()),
                ] {
                    let link_item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("IdentityLinkProof")),
                        (fit!("challenge_id"), format!("forged_{cid}").fit()),
                        (fit!("current_address"), cid.fit()),
                        (fit!("linked_address"), main_keys.root_address.clone().fit()),
                        (fit!("peer_address"), joe_root.clone().fit()),
                        (fit!("proof"), proof_vec.fit()),
                        (fit!("sent_at"), Item::Int(now_epoch_ms())),
                    ])
                    .fit();
                    if let Some((out_cap, msg)) =
                        append_outbound_item_to_weave(&db_eve, &mut g, &joe_wid_on_eve, link_item)
                    {
                        writes.push((out_cap, vec![msg]));
                    }
                }
                let _ = &eve_keys;
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&eve_pa, writes);
        }

        std::thread::sleep(Duration::from_millis(800));
        let final_links = joe.linked_identities();
        assert!(
            !final_links.iter().any(|l| l.source_address == eve_root || l.target_address == eve_root),
            "Forged/replayed IdentityLinkProof from Eve MUST NEVER be accepted into Joe's Trust Graph; got {final_links:?}"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn isolated_device_keys_vault_epoch_rotation_and_zero_dht_kv_seed_recovery() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_iso_hub_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_iso_phone_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_iso_laptop_{unique_ns}.db"));
        let db_c = std::env::temp_dir().join(format!("subverse_iso_devc_{unique_ns}.db"));

        let ks_phone = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_c = Arc::new(Mutex::new(HashMap::new()));

        let (phone, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Alice Phone",
            "Alice Isolated",
            "Bio",
        );
        let alice_root = phone.public_identity().address;
        let phone_primary_keys = phone.keys_snapshot();

        // Create a named hot persona and an anonymous hot persona BEFORE pairing Laptop
        let work = phone
            .create_named_persona("Work".to_string(), Some("💼".to_string()))
            .expect("create Work persona");
        let anon = phone
            .create_anonymous_persona(Some("AnonIso".to_string()))
            .expect("create anon persona");
        phone
            .set_active_persona(alice_root.clone())
            .expect("switch back to anchor");

        // Confirm OS keychain holds only the 48-byte wrapping key + file ID and decrypted drawer JSON omits persona_drawer_secret
        let phone_ks_blob = ks_phone
            .lock()
            .unwrap()
            .get(DRAWER_STATE_KEY)
            .cloned()
            .expect("phone drawer wrap key");
        assert_eq!(phone_ks_blob.len(), 48, "Keystore must store compact 48-byte drawer wrap key");
        let (phone_dr, _) =
            load_or_migrate_drawer_state(&phone.host, &db_phone).expect("phone decrypted drawer");
        let phone_json = serde_json::to_string(&phone_dr).unwrap();
        assert!(
            !phone_json.contains("persona_drawer_secret"),
            "Phone persisted drawer must not contain persona_drawer_secret"
        );

        let laptop = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr.clone()).ok);

        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            laptop.start_pair_new_device()
        else {
            panic!("expected WaitingForExistingDevice");
        };
        assert!(phone.submit_scanned_pair_qr(qr_payload).ok);
        let mut p_sid = None;
        for _ in 0..100 {
            if let PairDeviceStage::Confirming {
                session_id,
                is_authorizer: true,
                ..
            } = phone.device_pair_status()
            {
                p_sid = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(phone.confirm_device_pairing(p_sid.expect("phone Confirming")).ok);

        let mut laptop_paired = false;
        for _ in 0..120 {
            if matches!(
                laptop.device_pair_status(),
                PairDeviceStage::Completed { .. }
            ) {
                laptop_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(laptop_paired, "Laptop pairing must complete");

        let laptop_keys = laptop.keys_snapshot();
        assert_ne!(laptop_keys.author_sk, phone_primary_keys.author_sk);
        assert_ne!(laptop_keys.working_dh_sk, phone_primary_keys.working_dh_sk);
        let laptop_ks_blob = ks_laptop
            .lock()
            .unwrap()
            .get(DRAWER_STATE_KEY)
            .cloned()
            .expect("laptop drawer wrap key");
        assert_eq!(laptop_ks_blob.len(), 48, "Keystore must store compact 48-byte drawer wrap key");
        let (laptop_dr, _) =
            load_or_migrate_drawer_state(&laptop.host, &db_laptop).expect("laptop decrypted drawer");
        let laptop_json = serde_json::to_string(&laptop_dr).unwrap();
        assert!(
            !laptop_json.contains("persona_drawer_secret"),
            "Laptop persisted drawer must not contain persona_drawer_secret"
        );
        let l_personas = laptop.personas();
        assert!(
            l_personas.iter().any(|p| p.root_address == work.root_address),
            "Laptop must hydrate Work hot persona via 2-hop grant: {l_personas:?}"
        );
        assert!(
            l_personas.iter().any(|p| p.root_address == anon.root_address),
            "Laptop must hydrate anonymous hot persona via 2-hop grant: {l_personas:?}"
        );

        // Laptop upgrades to 1-hop and revokes Phone -> must rotate Vault epoch to 1!
        let phone_ch_b64 = encode_b64(&phone_primary_keys.child_hash);
        let upg = laptop.upgrade_delegation_with_mnemonic(phrase.clone(), String::new());
        assert!(upg.ok, "upgrade failed: {:?}", upg.error_message);
        let rev = laptop.revoke_device_with_mnemonic(
            phrase.clone(),
            String::new(),
            phone_ch_b64,
            Some("stolen".to_string()),
        );
        assert!(rev.ok, "revoke failed: {:?}", rev.error_message);
        assert_eq!(laptop.keys_snapshot().vault_epoch, 1);

        // Post-revocation writes on Laptop MUST NOT leak to revoked Phone (still at epoch 0)!
        laptop.set_shipping_address("99 Post-Revocation Vault Secret".to_string());
        let post_revoke = laptop
            .create_named_persona("PostRevoke".to_string(), Some("🔒".to_string()))
            .expect("create PostRevoke persona");
        laptop
            .set_active_persona(alice_root.clone())
            .expect("switch back to anchor");

        block_on_tokio(sync_device_manifest_async(&phone));
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(
            phone.keys_snapshot().vault_epoch,
            0,
            "Revoked Phone must NOT be able to decrypt epoch 1 rotation"
        );
        assert_ne!(
            phone.shipping_address(),
            "99 Post-Revocation Vault Secret",
            "Revoked Phone must NOT learn post-revocation shipping address"
        );
        assert!(
            !phone
                .personas()
                .iter()
                .any(|p| p.root_address == post_revoke.root_address),
            "Revoked Phone must NOT learn post-revocation hot persona"
        );

        // Mirror Laptop's streams blindly onto hub_peer (root, vault ep 0 & 1, role streams ep 0 & 1, ProfileSlotBeacons)
        let l_keys_after = laptop.keys_snapshot();
        let sync_blind = |sid: String, pk: Vec<u8>, sh: Option<[u8; 32]>, encrypted: bool, min_ts: u64| {
            let mut pairs = vec![
                (fit!("id"), sid.fit()),
                (fit!("pubkey"), pk.fit()),
                (fit!("encrypted"), encrypted.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(min_ts.max(1) as i64)),
                (fit!("timeout-ms"), Item::Int(2000)),
            ];
            if let Some(s) = sh {
                pairs.push((fit!("script-hash"), s.to_vec().fit()));
                pairs.push((fit!("root-id"), s.to_vec().fit()));
            }
            let _ = block_on_tokio(
                kcats_p2p::stream_sync(hub_peer.clone(), assoc::Association::derive_iter(pairs).fit())
                    .into_future(),
            );
        };
        let root_ts = stream_tree_size_in_store(&db_laptop, &alice_root);
        let mut r_pairs = vec![
            (fit!("id"), alice_root.clone().fit()),
            (fit!("root-id"), l_keys_after.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), l_keys_after.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(root_ts.max(1) as i64)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ];
        let _ = block_on_tokio(
            kcats_p2p::stream_sync(
                hub_peer.clone(),
                assoc::Association::derive_iter(r_pairs.drain(..)).fit(),
            )
            .into_future(),
        );
        for (ep, ep_sec) in l_keys_after.all_vault_epoch_secrets() {
            for slot in [&phone_primary_keys.base_device_slot_hex, &l_keys_after.base_device_slot_hex] {
                let vcap = l_keys_after.derive_vault_read_cap_for_slot_at_epoch(slot, ep, &ep_sec);
                let ts = stream_tree_size_in_store(&db_laptop, &vcap.stream_id);
                if ts > 0 {
                    sync_blind(vcap.stream_id, vcap.pubkey, vcap.script_hash, true, ts);
                }
                for role in ["settings", "personas", "weaves", "contacts"] {
                    let rcap = l_keys_after.derive_role_read_cap_for_slot_at_epoch(role, slot, ep, &ep_sec);
                    let rts = stream_tree_size_in_store(&db_laptop, &rcap.stream_id);
                    if rts > 0 {
                        sync_blind(rcap.stream_id, rcap.pubkey, rcap.script_hash, true, rts);
                    }
                }
            }
        }
        for k in 0..2u32 {
            let bsid = derive_profile_beacon_stream_id(&l_keys_after.root_id_bytes, k);
            let bts = stream_tree_size_in_store(&db_laptop, &bsid);
            if bts > 0 {
                sync_blind(
                    bsid,
                    l_keys_after.root_id_bytes.to_vec(),
                    Some(l_keys_after.root_id_bytes),
                    false,
                    bts,
                );
            }
        }

        // Destroy BOTH Phone and Laptop completely so only Hub blind chunks + 12-word phrase remain!
        drop(phone);
        drop(laptop);
        std::thread::sleep(Duration::from_millis(200));

        let dev_c = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_c.to_string_lossy().to_string(),
            "Fresh Device C".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_c),
            }),
        );
        let rest = dev_c.restore_from_mnemonic(phrase, String::new());
        assert!(rest.ok, "Device C restore failed: {:?}", rest.error_message);
        assert!(dev_c.connect_relay(hub_addr).ok);

        let mut recovered_ok = false;
        for _ in 0..60 {
            let ep = dev_c.keys_snapshot().vault_epoch;
            let ship = dev_c.shipping_address();
            let ps = dev_c.personas();
            let has_work = ps.iter().any(|p| p.root_address == work.root_address);
            let has_post = ps.iter().any(|p| p.root_address == post_revoke.root_address);
            if ep == 1 && ship == "99 Post-Revocation Vault Secret" && has_work && has_post {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(140));
        }
        assert!(
            recovered_ok,
            "Device C seed-only recovery failed: epoch={} ship={:?} personas={:?}",
            dev_c.keys_snapshot().vault_epoch,
            dev_c.shipping_address(),
            dev_c.personas(),
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn should_hold_multicast_lock_respects_wifi_ac_and_foreground() {
        let wifi = NetworkSnapshot {
            online: true,
            metered: false,
            saver: false,
            kind: Some("wifi".to_string()),
        };
        let cellular = NetworkSnapshot {
            online: true,
            metered: false,
            saver: false,
            kind: Some("cellular".to_string()),
        };
        let offline = NetworkSnapshot {
            online: false,
            metered: false,
            saver: false,
            kind: None,
        };
        let ac = PowerSnapshot {
            source: "ac".to_string(),
            level: Some(80),
            charging: true,
            saver: false,
        };
        let bat = PowerSnapshot {
            source: "battery".to_string(),
            level: Some(80),
            charging: false,
            saver: false,
        };
        let bat_saver = PowerSnapshot {
            source: "battery".to_string(),
            level: Some(15),
            charging: false,
            saver: true,
        };

        assert!(!should_hold_multicast_lock(&wifi, &ac, true));
        assert!(is_ac_power_snapshot(&ac));
        assert!(!is_ac_power_snapshot(&bat));
        assert!(!is_ac_power_snapshot(&bat_saver));

        assert!(should_hold_multicast_lock_for(&wifi, &ac, false, true));
        assert!(should_hold_multicast_lock_for(&wifi, &bat, true, true));
        assert!(!should_hold_multicast_lock_for(&wifi, &bat, false, true));
        assert!(!should_hold_multicast_lock_for(&cellular, &ac, true, true));
        assert!(!should_hold_multicast_lock_for(&wifi, &bat_saver, true, true));
        assert!(!should_hold_multicast_lock_for(&offline, &ac, true, true));
    }

    fn boot_ide_test_node(label: &str) -> Arc<SubverseNode> {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db = std::env::temp_dir().join(format!("subverse_{label}_{unique_ns}.db"));
        SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db.to_string_lossy().to_string(),
            format!("IDE {label}"),
            Arc::new(MockHost),
        )
    }

    #[test]
    fn word_suggestions_empty_stack_dict_words_program_detection_and_no_english_chip_labels() {
        let node = boot_ide_test_node("suggestions");

        // 1. Empty stack: `dictionary` ranks near top, modules populated, NO English labels on chips
        let empty_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        assert!(!empty_res.words.is_empty());
        assert!(!empty_res.modules.is_empty());
        for sw in &empty_res.words {
            assert_eq!(
                sw.label, sw.word,
                "SuggestedWord label must equal canonical word (no English names), got {:?} != {:?}",
                sw.label, sw.word
            );
        }
        let dict_pos = empty_res
            .words
            .iter()
            .position(|w| w.word == "dictionary")
            .expect("empty stack must suggest `dictionary`");
        let photos_pos = empty_res
            .words
            .iter()
            .position(|w| w.word == "photos")
            .expect("empty stack must suggest `photos`");
        let offer_pos = empty_res
            .words
            .iter()
            .position(|w| w.word == "backup-offer")
            .expect("empty stack must suggest `backup-offer`");
        assert!(
            offer_pos < dict_pos && photos_pos < dict_pos,
            "expected domain/query producers to outrank `dictionary` on empty stack, got offer={offer_pos}, photos={photos_pos}, dictionary={dict_pos}: {:?}",
            empty_res.words.iter().take(12).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );
        assert!(
            empty_res.words.iter().all(|w| !w.is_peer_word),
            "workspace suggestions should not mark core/Subverse words as peer words, found: {:?}",
            empty_res.words.iter().filter(|w| w.is_peer_word).map(|w| (&w.word, &w.module)).collect::<Vec<_>>()
        );

        // 1b. Query pair (`photos`) boosts `trusted` / `graph-query` / `graph-watch` / `graph-cypher`
        assert!(node.eval_kcats("workspace".to_string(), "photos".to_string()).ok);
        let photos_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let top_photos: Vec<&str> = photos_res.words.iter().take(6).map(|w| w.word.as_str()).collect();
        assert!(
            top_photos.contains(&"trusted")
                && top_photos.contains(&"graph-query")
                && top_photos.contains(&"graph-watch")
                && top_photos.contains(&"graph-cypher"),
            "query pair from `photos` must surface graph consumers at top, got: {top_photos:?}"
        );
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ 🗑️".to_string()).ok);

        // 2. Dictionary on stack suggests association/sized ops (0-arity producers excluded);
        //    [lingo] + Dictionary boosts `🔍`; [🔍] + Words boosts `🔍`; [🗑️ ✅] + Words boosts `🧲`.
        assert!(node.eval_kcats("workspace".to_string(), "dictionary".to_string()).ok);
        let dict_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let top_dict_words: Vec<&str> = dict_res.words.iter().take(12).map(|w| w.word.as_str()).collect();
        assert!(
            top_dict_words.contains(&"empty") || top_dict_words.contains(&"value") || top_dict_words.contains(&"📏"),
            "Dictionary on stack should surface association/sized ops, got top: {top_dict_words:?}"
        );
        assert!(
            !dict_res.words.iter().any(|w| w.word == "lingo" || w.word == "photos"),
            "0-arity producers must be excluded when stack is non-empty"
        );
        let dict_lookup_res =
            node.suggest_words_for_draft("workspace".to_string(), r#"["lingo"] "#.to_string());
        let top_dict_lookup: Vec<&str> = dict_lookup_res
            .words
            .iter()
            .take(8)
            .map(|w| w.word.as_str())
            .collect();
        assert!(
            top_dict_lookup.contains(&"🔍"),
            "Key-list + Dictionary on stack should rank `🔍` near top, got: {top_dict_lookup:?}"
        );

        // Words at #1 + key list (`[🔍]`) at #0 ranks `🔍` near top; predicate (`[🗑️ ✅]`) at #0 + Words at #1 ranks `🧲`
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ lingo".to_string()).ok);
        let words_res = node.suggest_words_for_draft("workspace".to_string(), "[🔍] ".to_string());
        let top_words_words: Vec<&str> = words_res.words.iter().take(8).map(|w| w.word.as_str()).collect();
        assert!(
            top_words_words.contains(&"🔍"),
            "Key-list + Words on stack should rank `🔍` near top, got top: {top_words_words:?}"
        );
        let filter_res = node.suggest_words_for_draft("workspace".to_string(), "[🗑️ ✅] ".to_string());
        let top_filter_words: Vec<&str> = filter_res.words.iter().take(10).map(|w| w.word.as_str()).collect();
        assert!(
            top_filter_words.contains(&"🧲"),
            "Predicate + Words on stack should rank `🧲` near top, got top: {top_filter_words:?}"
        );

        // 3. `looks_like_program`: data list `[1 2 3]` & assoc pair-list do NOT match `[program]` (`🛡️`); `[1 +]` DOES
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 2 3]".to_string()).ok);
        let data_list_score_shield = {
            let res = node.suggest_words_for_draft("workspace".to_string(), String::new());
            res.words.iter().find(|w| w.word == "🛡️").map(|w| w.score)
        };
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 +]".to_string()).ok);
        let prog_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let prog_score_shield = prog_res.words.iter().find(|w| w.word == "🛡️").map(|w| w.score);
        assert!(
            data_list_score_shield.is_none() && prog_score_shield.unwrap_or(0) >= 40,
            "data list `[1 2 3]` should not surface `[program]` op `🛡️` while `[1 +]` scores high ({prog_score_shield:?} vs {data_list_score_shield:?})"
        );
        assert!(prog_res.words.iter().any(|w| w.word == "▶️"));
        {
            let guard = node.inner.lock().unwrap();
            let prog_list = parse_kcats_literal("[1 +]");
            let data_list = parse_kcats_literal("[1 2 3]");
            let assoc_pair_list = parse_kcats_literal("[[a 1] [b 2]]");
            assert!(word_help::looks_like_program(&prog_list, &guard.env));
            assert!(!word_help::looks_like_program(&data_list, &guard.env));
            assert!(!word_help::looks_like_program(&assoc_pair_list, &guard.env));
        }

        // 4. Draft projection: clear stack, test `"hello" ` and `dictionary lingo `
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        let str_draft = node.suggest_words_for_draft("workspace".to_string(), "\"hello\" ".to_string());
        assert_eq!(
            str_draft.draft_projected_types.first().map(String::as_str),
            Some("string")
        );
        let dict_lingo_draft =
            node.suggest_words_for_draft("workspace".to_string(), "dictionary lingo ".to_string());
        assert_eq!(
            dict_lingo_draft.draft_projected_types.first().map(String::as_str),
            Some("association")
        );
    }

    #[test]
    fn inline_completion_aliases_bridges_and_mru_boost() {
        let node = boot_ide_test_node("completion_mru");

        // 5. Canonical vs English alias match
        let map_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "map".to_string(),
            "[1 2] ".to_string(),
        );
        let tractor = map_hits
            .iter()
            .find(|c| c.word == "🚜")
            .expect("`map` should complete to `🚜` via [names]");
        assert_eq!(tractor.matched_alias.as_deref(), Some("map"));

        let dict_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "dict".to_string(),
            String::new(),
        );
        let dict_comp = dict_hits
            .iter()
            .find(|c| c.word == "dictionary")
            .expect("`dict` should complete to `dictionary`");
        assert_eq!(dict_comp.matched_alias, None);

        // 6A. Mismatch bridges: no bridges when fitting, shuffle bridge when reversed
        // Push `[1 2] 42` -> ToS=42 (int), #1=[1 2] (list). `📮` (put) expects [item receptacle].
        // Wait: on `[1 2] 42` ToS is item and #1 is receptacle -> fits! Reversed `42 [1 2]` -> needs `🔀 📮`!
        let put_fits = node.complete_kcats_token(
            "workspace".to_string(),
            "put".to_string(),
            "[1 2] 42 ".to_string(),
        );
        let put_fit_entry = put_fits.iter().find(|c| c.word == "📮").unwrap();
        assert!(put_fit_entry.fits_stack);
        assert!(put_fit_entry.bridges.is_empty());

        let put_rev = node.complete_kcats_token(
            "workspace".to_string(),
            "put".to_string(),
            "42 [1 2] ".to_string(),
        );
        let put_rev_entry = put_rev.iter().find(|c| c.word == "📮").unwrap();
        assert!(!put_rev_entry.fits_stack);
        assert!(
            put_rev_entry.bridges.iter().any(|b| b.code.contains("🔀")),
            "expected swap bridge for `📮` on `42 [1 2]`, got: {:?}",
            put_rev_entry.bridges
        );

        // 6B. 1-hop pure coercion bridge: `10 "42" ` + `+` -> `number +`
        let add_coerce = node.complete_kcats_token(
            "workspace".to_string(),
            "+".to_string(),
            "10 \"42\" ".to_string(),
        );
        let add_entry = add_coerce.iter().find(|c| c.word == "+").unwrap();
        assert!(!add_entry.fits_stack);
        assert!(
            add_entry.bridges.iter().any(|b| b.code == "number +"),
            "expected `number +` coercion bridge for `10 \"42\"`, got: {:?}",
            add_entry.bridges
        );

        // 7. MRU boost: run `🔀` via eval_kcats, verify it sits at index 0 of `mru_words` and gains score
        assert!(node.eval_kcats("workspace".to_string(), "1 2".to_string()).ok);
        let before_swap = node
            .suggest_words_for_draft("workspace".to_string(), String::new())
            .words
            .into_iter()
            .find(|w| w.word == "🔀")
            .unwrap()
            .score;
        assert!(node.eval_kcats("workspace".to_string(), "🔀".to_string()).ok);
        {
            let guard = node.inner.lock().unwrap();
            assert_eq!(guard.mru_words.first().map(String::as_str), Some("🔀"));
        }
        let after_swap = node
            .suggest_words_for_draft("workspace".to_string(), String::new())
            .words
            .into_iter()
            .find(|w| w.word == "🔀")
            .unwrap()
            .score;
        assert!(
            after_swap > before_swap,
            "expected MRU boost for `🔀` ({before_swap} -> {after_swap})"
        );

        // 8. Equal-score tie-breaking prefers shorter prefix (including aliases):
        //    `drop` (`🗑️`) must precede `dropdown` (`•🗑️`) in both completions and suggestions.
        let drop_exact = node.complete_kcats_token(
            "workspace".to_string(),
            "drop".to_string(),
            "1 2 drop".to_string(),
        );
        assert_eq!(
            drop_exact.first().map(|c| c.word.as_str()),
            Some("🗑️"),
            "exact alias `drop` must rank first, got: {:?}",
            drop_exact
                .iter()
                .map(|c| (&c.word, &c.matched_alias))
                .collect::<Vec<_>>()
        );

        let dro_prefix = node.complete_kcats_token(
            "workspace".to_string(),
            "dro".to_string(),
            "1 2 dro".to_string(),
        );
        let drop_pos = dro_prefix
            .iter()
            .position(|c| c.word == "🗑️")
            .expect("`dro` completion should include `🗑️`");
        let dropdown_pos = dro_prefix
            .iter()
            .position(|c| c.word == "•🗑️")
            .expect("`dro` completion should include `•🗑️`");
        assert!(
            drop_pos < dropdown_pos,
            "prefix alias `drop` (`🗑️` @{drop_pos}) must precede `dropdown` (`•🗑️` @{dropdown_pos})"
        );

        let sug_on_two = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let sug_drop_pos = sug_on_two
            .words
            .iter()
            .position(|w| w.word == "🗑️")
            .expect("suggestions on 2-item stack should include `🗑️`");
        let sug_dropdown_pos = sug_on_two
            .words
            .iter()
            .position(|w| w.word == "•🗑️")
            .expect("suggestions on 2-item stack should include `•🗑️`");
        assert!(
            sug_drop_pos < sug_dropdown_pos,
            "equal-score suggestions must place `🗑️` (drop, @{sug_drop_pos}) before `•🗑️` (dropdown, @{sug_dropdown_pos})"
        );
    }

    #[test]
    fn shallow_object_inspector_and_drilldown_kcats_eval() {
        let node = boot_ide_test_node("inspector");

        // Bytes & Set inspection
        assert!(node.eval_kcats("workspace".to_string(), "\"abc\" encode".to_string()).ok);
        let bytes_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            bytes_tree.nodes[bytes_tree.root as usize].kind,
            UiKind::BytesView { byte_len: 3, .. }
        ));
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 2 3] set".to_string()).ok);
        let set_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            set_tree.nodes[set_tree.root as usize].kind,
            UiKind::CollectionView { is_set: true, .. }
        ));

        // Dictionary on ToS -> KeyValueCard with DrilldownRef for `lingo`, runnable via eval_kcats
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ dictionary".to_string()).ok);
        let dict_tree = node.inspect_slot(0).unwrap();
        let lingo_drill_expr = match &dict_tree.nodes[dict_tree.root as usize].kind {
            UiKind::KeyValueCard { type_label, rows, .. } => {
                assert_eq!(type_label, "Dictionary");
                let lingo_row = rows.iter().find(|r| r.key == "lingo").unwrap();
                match &dict_tree.nodes[lingo_row.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    other => panic!("expected DrilldownRef for lingo, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard for Dictionary, got {other:?}"),
        };
        let depth_before = node.stack_strip().len();
        let drill_dict_res = node.eval_kcats("workspace".to_string(), lingo_drill_expr);
        assert!(drill_dict_res.ok, "dict drilldown failed: {:?}", drill_dict_res.error_message);
        assert_eq!(node.stack_strip().len(), depth_before + 1);
        assert_eq!(node.stack_strip()[0].type_name, "Words");
        assert_eq!(node.stack_strip()[1].type_name, "Dict");

        // Non-ToS slot (slot 1 is Dictionary) collapses nested nodes with `drill_kcats: None`
        let slot1_dict = node.inspect_slot(1).unwrap();
        match &slot1_dict.nodes[slot1_dict.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let lingo_row = rows.iter().find(|r| r.key == "lingo").unwrap();
                match &slot1_dict.nodes[lingo_row.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => {
                        assert_eq!(*drill_kcats, None, "non-ToS drilldown must not emit kcats expr");
                    }
                    other => panic!("expected DrilldownRef, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard, got {other:?}"),
        }

        // Words on ToS -> KeyValueCard("Words"), drilling a word pushes DictEntry above Words
        let words_tree = node.inspect_slot(0).unwrap();
        let word_drill_expr = match &words_tree.nodes[words_tree.root as usize].kind {
            UiKind::KeyValueCard { type_label, rows, .. } => {
                assert_eq!(type_label, "Words");
                let r = rows.iter().find(|r| r.key == "🔍").unwrap();
                match &words_tree.nodes[r.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    other => panic!("expected DrilldownRef for word entry, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard for Words, got {other:?}"),
        };
        let drill_word_res = node.eval_kcats("workspace".to_string(), word_drill_expr);
        assert!(drill_word_res.ok, "words drilldown failed: {:?}", drill_word_res.error_message);
        let entry_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &entry_tree.nodes[entry_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, .. } if type_label == "DictEntry"
        ));

        // Assoc with Word key `a` and String key `"b"` -> both drillable cleanly via generated kcats
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ 🗑️ 🗑️ [[a [1 2]] ["b" [3 4]]] association"#.to_string()
            )
            .ok
        );
        let assoc_tree = node.inspect_slot(0).unwrap();
        let (a_expr, b_expr) = match &assoc_tree.nodes[assoc_tree.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let ra = rows.iter().find(|r| r.key == "a").unwrap();
                let rb = rows.iter().find(|r| r.key == "b").unwrap();
                let ea = match &assoc_tree.nodes[ra.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    o => panic!("expected DrilldownRef for `a`, got {o:?}"),
                };
                let eb = match &assoc_tree.nodes[rb.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    o => panic!("expected DrilldownRef for `b`, got {o:?}"),
                };
                (ea, eb)
            }
            other => panic!("expected KeyValueCard for Assoc, got {other:?}"),
        };
        assert_eq!(b_expr, r#"[["b"] 🔍] 🛡️ ▶️"#);
        assert!(node.eval_kcats("workspace".to_string(), a_expr).ok);
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        assert!(node.eval_kcats("workspace".to_string(), b_expr).ok);
        assert!(node.eval_kcats("workspace".to_string(), "[[0] 🔍] 🛡️ ▶️".to_string()).ok);

        // Environment & Error inspection
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ 🗑️ environment".to_string()).ok);
        let env_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &env_tree.nodes[env_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, .. } if type_label == "Environment"
        ));
        let err_out = node.eval_kcats("workspace".to_string(), "🗑️ 1 \"a\" +".to_string());
        assert!(!err_out.ok);
        let err_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &err_tree.nodes[err_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, is_error: true, .. } if type_label == "Error"
        ));
    }

    #[test]
    fn node_assoc_non_tos_drilldown_and_clickable_pipe_views() {
        let node = boot_ide_test_node("node_drill_pipes");

        // 1. Put `node` assoc on ToS (#0) and drill into `personas` via ToS drill_kcats.
        assert!(node.eval_kcats("workspace".to_string(), "node".to_string()).ok);
        let node_tree = node.inspect_slot(0).expect("inspect node on ToS");
        let personas_expr = match &node_tree.nodes[node_tree.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let r = rows.iter().find(|r| r.key == "personas").expect("personas row");
                match &node_tree.nodes[r.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    other => panic!("expected DrilldownRef for personas, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard for node, got {other:?}"),
        };
        assert!(node.eval_kcats("workspace".to_string(), personas_expr).ok);
        assert_eq!(node.stack_strip().len(), 2);

        // 2. Go back to the original `node` assoc (now at slot #1) and click `streams`.
        let node_slot1 = node.inspect_slot(1).expect("inspect node on slot 1");
        let streams_handle = match &node_slot1.nodes[node_slot1.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let r = rows.iter().find(|r| r.key == "streams").expect("streams row");
                let vnode = &node_slot1.nodes[r.value_node as usize];
                match &vnode.kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => {
                        assert_eq!(*drill_kcats, None, "non-ToS slot must use handle drill");
                    }
                    other => panic!("expected DrilldownRef for streams, got {other:?}"),
                }
                vnode
                    .item_handle
                    .clone()
                    .expect("streams on slot #1 must have a slot-drill handle")
            }
            other => panic!("expected KeyValueCard for node at slot 1, got {other:?}"),
        };
        node.tap_item_handle(streams_handle);
        assert_eq!(node.stack_strip().len(), 3, "streams must be pushed onto ToS");

        // 3. Inspect `streams` on ToS (#0): its PipeView fields (`open`, `roles`) must be clickable.
        let streams_tree = node.inspect_slot(0).expect("inspect streams on ToS");
        let open_handle = match &streams_tree.nodes[streams_tree.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let r = rows.iter().find(|r| r.key == "open").expect("open pipe row");
                let vnode = &streams_tree.nodes[r.value_node as usize];
                match &vnode.kind {
                    UiKind::PipeView { direction, .. } => {
                        assert_eq!(direction, "in", "channel sink pipe must show direction 'in'");
                    }
                    other => panic!("expected PipeView for open, got {other:?}"),
                }
                vnode
                    .item_handle
                    .clone()
                    .expect("nested PipeView must carry a clickable slot-drill handle")
            }
            other => panic!("expected KeyValueCard for streams, got {other:?}"),
        };
        node.tap_item_handle(open_handle);
        assert_eq!(node.stack_strip().len(), 4, "clicking PipeView must push pipe onto ToS");

        // 4. Inspecting the pushed pipe itself (depth 0) must NOT attach a handle (no Arc leak).
        let pipe_tree = node.inspect_slot(0).expect("inspect open pipe on ToS");
        let root_node = &pipe_tree.nodes[pipe_tree.root as usize];
        assert!(matches!(
            &root_node.kind,
            UiKind::PipeView { direction, .. } if direction == "in"
        ));
        assert_eq!(root_node.item_handle, None, "top-level PipeView must not attach handle");
    }

    #[test]
    fn word_suggestions_peers_and_string_ranking_is_clean_and_accurate() {
        let node = boot_ide_test_node("peers_str_ranking");

        // 1. `peers` on stack: `[program]` ops like `🛡️`/`🚜` must NOT match data lists; 0-arity producers excluded;
        //    exact `[list]` words rank above `[ordered]` above `[sized]` above `[item]`.
        assert!(node.eval_kcats("workspace".to_string(), "peers".to_string()).ok);
        let peers_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let peer_words: Vec<&str> = peers_res.words.iter().map(|w| w.word.as_str()).collect();
        assert!(!peer_words.contains(&"🛡️"), "must not suggest 🛡️ for `peers` list");
        assert!(!peer_words.contains(&"🚜"), "must not suggest 🚜 for `peers` list");
        assert!(!peer_words.contains(&"photos"), "must not suggest 0-arity `photos` when stack non-empty");
        assert!(!peer_words.contains(&"node"), "must not suggest 0-arity `node` when stack non-empty");
        let list_pos = peer_words.iter().position(|w| *w == "flatten").unwrap();
        let ordered_pos = peer_words.iter().position(|w| *w == "first").unwrap();
        let sized_pos = peer_words.iter().position(|w| *w == "📏").unwrap();
        let item_pos = peer_words.iter().position(|w| *w == "👥").unwrap();
        assert!(
            list_pos < ordered_pos && ordered_pos < sized_pos && sized_pos < item_pos,
            "expected exact list ({list_pos}) < ordered ({ordered_pos}) < sized ({sized_pos}) < item ({item_pos}); top={:?}",
            &peer_words[..peer_words.len().min(16)]
        );

        // Also test a non-empty evaluated peer list shape `[[[address "peer1"]] association]` (`🎁` wrapped)
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ [[address "peer1"]] association 🎁"#.to_string()
            )
            .ok
        );
        let list_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let list_words: Vec<&str> = list_res.words.iter().map(|w| w.word.as_str()).collect();
        assert!(!list_words.contains(&"🛡️"));
        assert!(!list_words.contains(&"photos"));

        // 2. `"hello"` on stack: `new-stream` is NOT #1; exact `[string]` > `[ordered]` > `[sized]` > `[item]` > `[item -- boolean]`;
        //    0-arity producers are excluded.
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ \"hello\"".to_string()).ok);
        let str_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let str_words: Vec<&str> = str_res.words.iter().map(|w| w.word.as_str()).collect();
        assert_ne!(str_words.first().copied(), Some("stream"));
        assert!(!str_words.contains(&"node"));
        assert!(!str_words.contains(&"photos"));
        assert!(!str_words.contains(&"🛡️"));
        let read_pos = str_words.iter().position(|w| *w == "read").unwrap();
        let first_pos = str_words.iter().position(|w| *w == "first").unwrap();
        let sized_pos = str_words.iter().position(|w| *w == "📏").unwrap();
        let item_pos = str_words.iter().position(|w| *w == "encode").unwrap();
        let pred_pos = str_words.iter().position(|w| *w == "string?").unwrap();
        assert!(
            read_pos < first_pos && first_pos < sized_pos && sized_pos < item_pos && item_pos < pred_pos,
            "expected [string] `read`@{read_pos} < [ordered] `first`@{first_pos} < [sized] `📏`@{sized_pos} < [item] `encode`@{item_pos} < [pred] `string?`@{pred_pos}"
        );

        // 3. `format_spec_summary` does not include `#0:` or `#1:`
        let sw_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "swap".to_string(),
            "1 2 ".to_string(),
        );
        let swap_comp = sw_hits.iter().find(|c| c.word == "🔀").unwrap();
        assert!(
            !swap_comp.spec_summary.contains("#0:") && !swap_comp.spec_summary.contains("#1:"),
            "spec_summary should not show #0:/#1:, got: {}",
            swap_comp.spec_summary
        );

        // 4. `complete_kcats_token` still finds 0-arity producers & debug words when typed explicitly
        let disas = node.complete_kcats_token(
            "workspace".to_string(),
            "disas".to_string(),
            String::new(),
        );
        assert!(disas.iter().any(|c| c.word == "disassemble"));
        let photos_comp = node.complete_kcats_token(
            "workspace".to_string(),
            "photos".to_string(),
            "\"hello\" ".to_string(),
        );
        assert!(photos_comp.iter().any(|c| c.word == "photos"));
    }

    #[test]
    fn word_suggestions_drilldown_domain_types_outrank_generic_associations() {
        let node = boot_ide_test_node("drilldown_domain_sugs");

        // Publish active persona's public SubverseIdentity and reproduce the exact 3-item
        // drill-down stack from the user's screenshot:
        // [ToS: SubverseIdentity, #1: [[i SubverseIdentity]] row, #2: List of rows]
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"[[display_name "Alice Mercer"]] set-profile 🗑️ identity graph-query [[0] 🔍] 🛡️ ▶️ [[i] 🔍] 🛡️ ▶️"#.to_string()
            )
            .ok,
            "drill-down into active SubverseIdentity must succeed"
        );
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 3, "expected 3 items on drilled-down stack");
        assert_eq!(strip[0].type_name, "SubverseIdentity");
        assert_eq!(strip[1].type_name, "Assoc");
        assert_eq!(strip[2].type_name, "List");

        let sugs = node.suggested_words("workspace".to_string());
        let names: Vec<&str> = sugs.iter().map(|w| w.word.as_str()).collect();

        // Tightened crypto & peer words must NOT match a plain SubverseIdentity
        for forbidden in [
            "complete-chain-grant",
            "delegate-auth",
            "delegate-chain",
            "delegate-chain-grant",
            "peer-peers",
            "peer-stop",
            "stream-create",
            "backup-status->health",
        ] {
            assert!(
                !names.contains(&forbidden),
                "word `{forbidden}` must not match SubverseIdentity on ToS; top={:?}",
                &names[..names.len().min(12)]
            );
        }

        // Top 7 chips must all be SubverseIdentity-relevant words, strictly outranking diff-assoc
        let top7: HashSet<&str> = names.iter().take(7).copied().collect();
        let expected_top_pool: HashSet<&str> = [
            "follow",
            "identity-status",
            "identity-keys",
            "identity-contacts",
            "introduced-peers",
            "identity-streams",
            "identity-links",
            "act-as",
        ]
        .into_iter()
        .collect();
        assert_eq!(
            top7.len(),
            7,
            "expected at least 7 suggested words, got {:?}",
            names
        );
        assert!(
            top7.is_subset(&expected_top_pool),
            "expected top 7 suggestions to be SubverseIdentity ops, got top7={:?} (all top 12: {:?})",
            &names[..names.len().min(7)],
            &names[..names.len().min(12)]
        );
        if let Some(diff_pos) = names.iter().position(|w| *w == "diff-assoc") {
            assert!(
                diff_pos >= 8,
                "`diff-assoc` should rank well below domain SubverseIdentity words, was #{diff_pos} in {:?}",
                &names[..names.len().min(12)]
            );
        }

        // Verify `follow` tooltip shows explicit union spec and SubverseIdentity actual slot type
        let follow_sw = sugs
            .iter()
            .find(|w| w.word == "follow")
            .expect("follow chip present for SubverseIdentity");
        assert_eq!(
            follow_sw.spec_summary,
            "( [SubverseIdentity|Stream|SubverseStream|string target] -- association )"
        );
        assert_eq!(follow_sw.slot_checks.len(), 1);
        assert_eq!(
            follow_sw.slot_checks[0].actual_type.as_deref(),
            Some("SubverseIdentity")
        );
        assert_eq!(
            follow_sw.slot_checks[0].expected_type,
            "SubverseIdentity | Stream | SubverseStream | string"
        );
        assert!(follow_sw.slot_checks[0].matches);

        // Evaluate the surfaced domain words directly on the drilled-down SubverseIdentity
        assert!(
            node.eval_kcats("workspace".to_string(), "[identity-status] 🛡️ ▶️".to_string())
                .ok,
            "identity-status should accept a SubverseIdentity via [address]"
        );
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        assert!(
            node.eval_kcats("workspace".to_string(), "[act-as] 🛡️ ▶️".to_string())
                .ok,
            "act-as should accept a SubverseIdentity via [address]"
        );
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                "[identity-keys graph-query] 🛡️ ▶️".to_string()
            )
            .ok,
            "identity-keys graph-query should succeed on SubverseIdentity"
        );
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                "[introduced-peers graph-query] 🛡️ ▶️".to_string()
            )
            .ok,
            "introduced-peers graph-query should succeed on SubverseIdentity"
        );
        assert!(
            node.eval_kcats("workspace".to_string(), "🗑️ 🗑️ 🗑️ 🗑️".to_string())
                .ok
        );

        // 2. [type Weave] on ToS -> `weave` ranks #1
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"[[type Weave] [title "Sample"] [program [🗑️]]] association"#.to_string()
            )
            .ok
        );
        let weave_sugs = node.suggested_words("workspace".to_string());
        assert_eq!(
            weave_sugs.first().map(|w| w.word.as_str()),
            Some("weave"),
            "Weave on ToS should rank `weave` #1, got: {:?}",
            weave_sugs.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );

        // 3. [type StreamMeta] on ToS -> `stream` ranks #1
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ [[type StreamMeta] [title "My Feed"]] association"#.to_string()
            )
            .ok
        );
        let sm_sugs = node.suggested_words("workspace".to_string());
        assert_eq!(
            sm_sugs.first().map(|w| w.word.as_str()),
            Some("stream"),
            "StreamMeta on ToS should rank `stream` #1, got: {:?}",
            sm_sugs.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );

        // 4. [type NodeType] on ToS -> `schema` ranks #1 and `schema graph-query` succeeds
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ "SubverseIdentity" schema graph-query first [t] 🔍"#.to_string()
            )
            .ok
        );
        let nt_sugs = node.suggested_words("workspace".to_string());
        assert_eq!(
            nt_sugs.first().map(|w| w.word.as_str()),
            Some("schema"),
            "NodeType on ToS should rank `schema` #1, got: {:?}",
            nt_sugs.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );
        assert!(
            node.eval_kcats("workspace".to_string(), "schema graph-query".to_string())
                .ok,
            "`schema graph-query` should work directly on a NodeType association"
        );

        // 5. [type BackupStatus] on ToS -> `backup-status->health` ranks #1
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ [[type BackupStatus] [id "bs1"] [provider_root "prov1"] [pinned_streams 0] [stored_bytes 0] [quota_bytes 1000] [stream_heads []]] association"#.to_string()
            )
            .ok
        );
        let bs_sugs = node.suggested_words("workspace".to_string());
        assert_eq!(
            bs_sugs.first().map(|w| w.word.as_str()),
            Some("backup-status->health"),
            "BackupStatus on ToS should rank `backup-status->health` #1, got: {:?}",
            bs_sugs.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );

        // 6. Empty stack in workspace exposes global Subverse backup schema words (`backup-targets`, `backup-acceptances`)
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        let empty_sugs = node.suggested_words("workspace".to_string());
        for w_name in ["backup-targets", "backup-acceptances"] {
            let sw = empty_sugs
                .iter()
                .find(|w| w.word == w_name)
                .unwrap_or_else(|| panic!("expected global Subverse schema word `{w_name}` on empty stack"));
            assert!(!sw.is_peer_word);
            assert_eq!(sw.module, "Subverse");
        }

        // 7. `follow` union [spec] rejects unrelated lists and Document associations
        assert!(node.eval_kcats("workspace".to_string(), "[1 2 3]".to_string()).ok);
        assert!(
            !node
                .suggested_words("workspace".to_string())
                .iter()
                .any(|w| w.word == "follow"),
            "`follow` must not match plain list `[1 2 3]`"
        );
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ [[type Document] [id "doc1"] [title "Notes"]] association"#.to_string()
            )
            .ok
        );
        assert!(
            !node
                .suggested_words("workspace".to_string())
                .iter()
                .any(|w| w.word == "follow"),
            "`follow` must not match [type Document] association"
        );
    }

    #[test]
    fn document_substream_markdown_embeds_citations_and_privacy_rules() {
        let node = boot_ide_test_node("doc_substream");

        // 1. Ingest a synthetic PNG image onto ToS and capture its canonical ID + markdown snippet
        let png = make_gradient_png(16, 16, 40, 140, 220);
        let img_out = node.ingest_shared_image(
            "hero.png".to_string(),
            "image/png".to_string(),
            16,
            16,
            png,
        );
        assert!(img_out.ok, "ingest_shared_image failed: {:?}", img_out.error_message);
        let img_tree = node.inspect_slot(0).expect("image tree on ToS");
        let img_id = img_tree.nodes[img_tree.root as usize]
            .item_id
            .clone()
            .expect("image item_id");
        let img_snip = node
            .stack_slot_markdown_snippet(0)
            .expect("markdown snippet for Image");
        assert!(img_snip.starts_with("![") && img_snip.contains(&format!("subverse:{img_id}")));

        // 2. Create Document 1 ("Part 1") -> ToS
        let d1 = node.create_document_to_stack(
            "Part 1".to_string(),
            "Foundational notes".to_string(),
            "# Part 1\n\nFoundational concepts in Subverse.".to_string(),
        );
        assert!(d1.ok, "Part 1 create failed: {:?}", d1.error_message);
        let doc1_tree = node.inspect_slot(0).expect("Part 1 on ToS");
        let doc1_id = match &doc1_tree.nodes[doc1_tree.root as usize].kind {
            UiKind::Document { doc_id, .. } => doc_id.clone(),
            other => panic!("expected Document, got {other:?}"),
        };

        // 3. Create Document 2 ("Part 2") embedding hero image, citing Part 1, external copy link & blocked remote image
        let md_body = format!(
            "# Part 2\n\n![Hero](subverse:{img_id})\n\nSee [Part 1](subverse:{doc1_id}) and [Example](https://example.com/post).\n\n![Pixel](https://evil.example/pixel.png)"
        );
        let d2 = node.create_document_to_stack("Part 2".to_string(), String::new(), md_body);
        assert!(d2.ok, "Part 2 create failed: {:?}", d2.error_message);
        let doc2_tree = node.inspect_slot(0).expect("Part 2 on ToS");
        let (doc2_blocks, doc2_hero, doc2_loaded) =
            match &doc2_tree.nodes[doc2_tree.root as usize].kind {
                UiKind::Document {
                    blocks,
                    hero_media_node,
                    body_loaded,
                    ..
                } => (blocks, *hero_media_node, *body_loaded),
                other => panic!("expected Document for Part 2, got {other:?}"),
            };
        assert!(doc2_loaded, "local created document sub-stream must load immediately");
        assert!(doc2_hero.is_some(), "embedded hero image must resolve hero_media_node");
        assert!(
            doc2_blocks.iter().any(|b| matches!(
                b,
                MdBlock::EmbeddedMedia { ref_id, media_node: Some(_), .. } if ref_id == &img_id
            )),
            "expected resolved EmbeddedMedia block in Part 2: {doc2_blocks:?}"
        );
        assert!(
            doc2_blocks.iter().any(|b| matches!(
                b,
                MdBlock::ExternalImageBlocked { url, .. } if url == "https://evil.example/pixel.png"
            )),
            "expected remote image blocked notice in Part 2: {doc2_blocks:?}"
        );

        let all_links: Vec<&MdLink> = doc2_blocks
            .iter()
            .filter_map(|b| match b {
                MdBlock::Heading { spans, .. }
                | MdBlock::Paragraph { spans }
                | MdBlock::Quote { lines: spans }
                | MdBlock::ListItem { spans, .. } => Some(spans),
                _ => None,
            })
            .flat_map(|spans| spans.iter())
            .filter_map(|s| s.link.as_ref())
            .collect();
        assert!(
            all_links.iter().any(|l| matches!(
                l,
                MdLink::SubverseCitation { target_id, .. } if target_id == &doc1_id
            )),
            "expected SubverseCitation link to Part 1, got {all_links:?}"
        );
        assert!(
            all_links.iter().any(|l| matches!(
                l,
                MdLink::ExternalCopyOnly { url } if url == "https://example.com/post"
            )),
            "expected copy-only external link, got {all_links:?}"
        );

        // 4. Put Part 2 into a Blog stream & run view-stream: cites backlink indexes & raw edges are filtered out!
        let st_out = node.eval_kcats(
            "workspace".to_string(),
            "\"My Blog\" stream 👥 weave".to_string(),
        );
        assert!(st_out.ok, "new-stream/view-stream failed: {:?}", st_out.error_message);
        node.drop_slot(0);
        // Stack: ToS #0 = Blog StreamIn, #1 = Part 2, #2 = Part 1, #3 = hero.png. Move Part 2 (#1) to #0 and put into Blog (#1).
        node.reorder_stack(1, 0);
        let put_out = node.put_into(0, 1);
        assert!(put_out.ok, "put Part 2 into blog stream failed: {:?}", put_out.error_message);

        // Verify GraphStore recorded the `cites` edge cleanly and backlinks show on Part 1
        let doc1_reloaded = node
            .inspect_item_by_handle_or_id(doc1_id.clone())
            .expect("Part 1 reloaded");
        assert_eq!(doc1_reloaded.nodes[doc1_reloaded.root as usize].cited_by_count, 1);
        let doc1_rels = node.inspect_item_relations(doc1_id);
        assert_eq!(doc1_rels.cited_by.len(), 1);

        let blog_wid = node
            .weaves()
            .into_iter()
            .find(|w| w.title == "My Blog")
            .expect("My Blog weave")
            .weave_id;
        let mut blog_items = Vec::new();
        for _ in 0..30 {
            blog_items = node.weave_items(blog_wid.clone());
            if !blog_items.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        assert_eq!(
            blog_items.len(),
            1,
            "view-stream must emit only the Document (skipping StreamMeta and raw `cites` edge), got {} items",
            blog_items.len()
        );
        assert!(matches!(
            blog_items[0].content.nodes[blog_items[0].content.root as usize].kind,
            UiKind::Document { .. }
        ));
    }

    #[test]
    fn voice_note_flac_encode_ingest_to_stack_and_responds_to_threading() {
        let node = boot_ide_test_node("voice_responds");

        // 1. Create a blog stream and target Document
        assert!(
            node.create_document_to_stack(
                "Target Essay".to_string(),
                "Discussion starter".to_string(),
                "# Target Essay\n\nPlease leave voice responses below.".to_string(),
            )
            .ok
        );
        let doc_tree = node.inspect_slot(0).expect("Target Essay tree");
        let target_doc_id = match &doc_tree.nodes[doc_tree.root as usize].kind {
            UiKind::Document { doc_id, .. } => doc_id.clone(),
            other => panic!("expected Document, got {other:?}"),
        };
        let target_handle = doc_tree.nodes[doc_tree.root as usize]
            .item_handle
            .clone()
            .expect("target doc handle");

        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                "\"Voice Blog\" stream 👥 weave".to_string()
            )
            .ok
        );
        node.drop_slot(0);
        // Move Target Essay (#1) -> #0 and put into Voice Blog (#1), leaving Blog StreamIn at #0
        node.reorder_stack(1, 0);
        assert!(node.put_into(0, 1).ok);

        // 2. Synthesize 0.5s 16 kHz mono 440 Hz sine PCM -> ingest_voice_note_pcm straight to ToS
        let pcm: Vec<i16> = (0..8_000)
            .map(|i| {
                ((i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 12_000.0) as i16
            })
            .collect();
        let rec_out = node.ingest_voice_note_pcm("Morning Note".to_string(), 16_000, pcm);
        assert!(rec_out.ok, "ingest_voice_note_pcm failed: {:?}", rec_out.error_message);

        // Slot 0 = Audio, Slot 1 = Voice Blog StreamIn
        let audio_tree = node.inspect_slot(0).expect("Audio on ToS");
        let audio_root = &audio_tree.nodes[audio_tree.root as usize];
        let audio_handle = audio_root.item_handle.clone().expect("audio item_handle");
        match &audio_root.kind {
            UiKind::Audio {
                duration_ms,
                waveform,
                blob_ready,
                ..
            } => {
                assert!(*blob_ready, "local voice note blob must be immediately ready");
                assert_eq!(*duration_ms, 500);
                assert_eq!(waveform.len(), 48, "expected 48 waveform bars");
            }
            other => panic!("expected UiKind::Audio, got {other:?}"),
        }
        let raw_flac = node
            .read_audio_bytes(audio_handle)
            .expect("read_audio_bytes must decode local FLAC stream");
        assert_eq!(&raw_flac[..4], b"fLaC", "voice note must be pure-Rust FLAC encoded");

        // 3. Respond to Target Essay using ToS (#0 Audio) routed to the Blog StreamIn pipe at stack #1
        let targets = node.response_targets_for_handle(target_handle.clone(), None);
        assert!(
            targets.iter().any(|t| t.kind == "stack_stream" && t.target_id == "1"),
            "expected stack #1 StreamIn option in targets: {targets:?}"
        );
        let resp_out = node.send_response(
            target_handle,
            "stack_stream".to_string(),
            "1".to_string(),
            String::new(),
            Some(0),
        );
        assert!(resp_out.ok, "send_response failed: {:?}", resp_out.error_message);

        // 4. Verify responds_to edge & relation counts on Target Essay
        let reloaded = node
            .inspect_item_by_handle_or_id(target_doc_id.clone())
            .expect("reloaded target document");
        assert_eq!(reloaded.nodes[reloaded.root as usize].response_count, 1);

        let rels = node.inspect_item_relations(target_doc_id);
        assert_eq!(rels.responses.len(), 1);
        let resp_root = &rels.responses[0].content.nodes[rels.responses[0].content.root as usize];
        assert!(resp_root.responds_to.is_some(), "response must carry responds_to parent ref");
        assert!(
            matches!(resp_root.kind, UiKind::Audio { blob_ready: true, .. }),
            "expected playable UiKind::Audio in responses, got {:?}",
            resp_root.kind
        );

        let blog_wid = node
            .weaves()
            .into_iter()
            .find(|w| w.title == "Voice Blog")
            .expect("Voice Blog weave")
            .weave_id;
        let mut blog_items = Vec::new();
        for _ in 0..30 {
            blog_items = node.weave_items(blog_wid.clone());
            if blog_items.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        assert_eq!(
            blog_items.len(),
            2,
            "expected Document + Audio response in Voice Blog weave, got {} items",
            blog_items.len()
        );
    }

    #[test]
    fn subscribed_blogs_graph_watch_weave_receives_shared_stream_documents_live() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_blogs_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_blogs_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_blogs_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Blog Author".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Blog Reader".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        introduce_via_qr(&node_a, &node_b, "Blog Reader", "Blog Author", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Blog Reader")
            .expect("Node A should have Blog Reader DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Blog Author")
            .expect("Node B should have Blog Author DM weave")
            .weave_id;

        // 1. Bob launches a graph-watch weave over DocumentSummary nodes BEFORE following Alice's blog stream!
        let gw_res = node_b.eval_kcats(
            "workspace".to_string(),
            "[[d? DocumentSummary]] [[doc d?]] graph-watch weave".to_string(),
        );
        assert!(gw_res.ok, "Bob graph-watch view-stream failed: {:?}", gw_res.error_message);
        node_b.drop_slot(0);
        let b_weaves = node_b.weaves();
        let bob_blogs_wid = b_weaves
            .iter()
            .find(|w| w.title.starts_with("MATCH (d:DocumentSummary"))
            .unwrap_or_else(|| {
                let titles: Vec<_> = b_weaves.iter().map(|w| (&w.title, &w.weave_id)).collect();
                panic!("Bob should have graph-watch Subscribed Blogs weave; got weaves={titles:?}");
            })
            .weave_id
            .clone();

        // 2. Alice creates her blog stream, publishes post #1, and shares the stream capability in DM to Bob.
        assert!(
            node_a
                .eval_kcats("workspace".to_string(), "\"Alice Blog\" stream".to_string())
                .ok
        );
        assert!(
            node_a
                .create_document_to_stack(
                    "Hello Subverse".to_string(),
                    "First post".to_string(),
                    "# Welcome\n\nLive via graph-watch.".to_string(),
                )
                .ok
        );
        assert!(node_a.put_into(0, 1).ok);
        assert!(node_a.eval_kcats("workspace".to_string(), "👥".to_string()).ok);
        assert!(node_a.send_stack_slot_to_weave(0, dm_b_on_a).ok);

        // 3. Bob receives the shared Stream capability in DM, taps it onto stack, and follows it via `stream-follow`.
        let mut cap_handle: Option<String> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let Some(ref h) = t.nodes[*content_node as usize].item_handle {
                        cap_handle = Some(h.clone());
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        let stream_cap_handle = cap_handle.expect("Bob must receive shared Stream capability in DM");
        node_b.tap_item_handle(stream_cap_handle);
        let follow_res = node_b.eval_kcats(
            "workspace".to_string(),
            "node [peer] 🔍 🔀 stream-follow 🗑️".to_string(),
        );
        assert!(follow_res.ok, "Bob stream-follow failed: {:?}", follow_res.error_message);

        // 4. Bob's graph-watch weave displays "Hello Subverse" live as soon as the stream syncs!
        let mut first_title: Option<String> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(bob_blogs_wid.clone());
            if let Some(item) = items.first() {
                if let UiKind::Document { ref title, .. } = item.content.nodes[item.content.root as usize].kind {
                    first_title = Some(title.clone());
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        if first_title.is_none() {
            let b_items = node_b.weave_items(bob_blogs_wid.clone());
            let q_res = node_b.eval_kcats("workspace".to_string(), "[[d? DocumentSummary]] [[doc d?]] graph-query".to_string());
            let b_stack = node_b.stack_strip();
            panic!(
                "Expected Hello Subverse in weave {}; items={:?}; q_res={:?}; b_stack={:?}",
                bob_blogs_wid,
                b_items.len(),
                q_res,
                b_stack
            );
        }
        assert_eq!(first_title.as_deref(), Some("Hello Subverse"));

        // 5. Alice publishes post #2 into the same stream; Bob's weave receives it live without restart.
        assert!(
            node_a
                .create_document_to_stack(
                    "Live Follow-Up".to_string(),
                    "Second post".to_string(),
                    "# Post 2\n\nPushed live.".to_string(),
                )
                .ok
        );
        assert!(node_a.put_into(0, 1).ok);

        let mut second_doc_meta: Option<(String, String, Option<String>)> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(bob_blogs_wid.clone());
            if items.len() >= 2 {
                let root_node = &items[1].content.nodes[items[1].content.root as usize];
                if let UiKind::Document {
                    ref title,
                    ref doc_id,
                    ..
                } = root_node.kind
                {
                    second_doc_meta =
                        Some((title.clone(), doc_id.clone(), root_node.item_handle.clone()));
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        let (second_title, post2_doc_id, post2_handle_opt) =
            second_doc_meta.expect("expected Live Follow-Up post in Bob weave");
        assert_eq!(second_title, "Live Follow-Up");

        // 6. Clicking Read (`ensure_document_synced`) syncs Post #2's full `Document` substream
        // WITHOUT duplicating a 3rd card into Bob's `DocumentSummary` graph-watch weave,
        // and `inspect_item_by_handle_or_id` still returns the hydrated `Document`!
        let post2_handle = post2_handle_opt.expect("post #2 must carry item_handle");
        assert!(
            node_b.ensure_document_synced(post2_handle),
            "ensure_document_synced must sync Post #2 substream"
        );
        std::thread::sleep(Duration::from_millis(250));
        let post_read_items = node_b.weave_items(bob_blogs_wid.clone());
        assert_eq!(
            post_read_items.len(),
            2,
            "syncing Post #2 body must not duplicate card in DocumentSummary weave (got {} items)",
            post_read_items.len()
        );
        let inspected = node_b
            .inspect_item_by_handle_or_id(post2_doc_id)
            .expect("inspect_item_by_handle_or_id must find Post #2");
        match &inspected.nodes[inspected.root as usize].kind {
            UiKind::Document {
                body_loaded,
                stream_id,
                raw_markdown,
                ..
            } => {
                assert!(*body_loaded, "Post #2 body must be hydrated after Read");
                assert!(
                    stream_id.is_some(),
                    "lookup_item_in_store must keep DocumentSummary doc_stream_id"
                );
                assert!(
                    raw_markdown.contains("Pushed live."),
                    "expected hydrated Post #2 markdown, got {raw_markdown:?}"
                );
            }
            other => panic!("expected UiKind::Document on inspect, got {other:?}"),
        }

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn stream_view_limits_preview_and_advances_from_cursor() {
        let node = boot_ide_test_node("stream_view_cursor_limit");

        let mk = node.eval_kcats("workspace".to_string(), "\"Busy Feed\" stream".to_string());
        assert!(mk.ok, "new-stream failed: {:?}", mk.error_message);
        for i in 1..=8 {
            let put = node.eval_kcats(
                "workspace".to_string(),
                format!("[[type Note] [title \"Post {i}\"]] association 📮"),
            );
            assert!(put.ok, "append Post {i} failed: {:?}", put.error_message);
        }

        let inspect_titles = || -> (String, u64, Vec<String>, u32) {
            let tree = node.inspect_slot(0).expect("StreamView on slot 0");
            match &tree.nodes[tree.root as usize].kind {
                UiKind::StreamView {
                    stream_id,
                    total_bytes,
                    substreams,
                    truncated_count,
                    ..
                } => (
                    stream_id.clone(),
                    *total_bytes,
                    substreams.iter().map(|s| s.title.clone()).collect(),
                    *truncated_count,
                ),
                other => panic!("expected UiKind::StreamView, got {other:?}"),
            }
        };

        // 1. Without cursor, shows latest 5 posts (`Post 4..Post 8`) and `truncated_count == 3`.
        let (sid, bytes_no_cursor, titles_no_cursor, trunc_no_cursor) = inspect_titles();
        assert!(bytes_no_cursor > 0);
        assert_eq!(trunc_no_cursor, 3);
        assert_eq!(
            titles_no_cursor,
            vec!["Post 4", "Post 5", "Post 6", "Post 7", "Post 8"]
        );

        // 2. With cursor at `seq = 3` (`StreamMeta` at 0, `Post 1` at 1, `Post 2` at 2),
        // shows the next 5 items starting from the cursor (`Post 3..Post 7`).
        {
            let shared = kcats_db::open_shared_store(&node.db_path).expect("open store");
            let guard = shared.lock().unwrap();
            guard.set_cursor("reader", &sid, 3).expect("set cursor 3");
        }
        let (_, _, titles_at_3, trunc_at_3) = inspect_titles();
        assert_eq!(trunc_at_3, 3);
        assert_eq!(
            titles_at_3,
            vec!["Post 3", "Post 4", "Post 5", "Post 6", "Post 7"]
        );

        // 3. Once cursor catches up to the frontier (`seq = 9`), falls back cleanly to latest 5.
        {
            let shared = kcats_db::open_shared_store(&node.db_path).expect("open store");
            let guard = shared.lock().unwrap();
            guard.set_cursor("reader", &sid, 9).expect("set cursor 9");
        }
        let (_, _, titles_at_end, trunc_at_end) = inspect_titles();
        assert_eq!(trunc_at_end, 3);
        assert_eq!(
            titles_at_end,
            vec!["Post 4", "Post 5", "Post 6", "Post 7", "Post 8"]
        );
    }

    #[test]
    fn cas_blob_store_resolve_blob_bytes_and_word_help() {
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_cas_blob_{unique_ns}.db"));

        let payload = b"EPUB test payload across CAS BlobStore".to_vec();
        let shared = kcats_db::open_shared_store(&db_path).expect("open shared store");
        let blob_ref = {
            let mut store = shared.lock().unwrap();
            let blob_ref = store
                .put_blob_bytes(
                    &payload,
                    graph_store::BlobPutOpts {
                        chunk_size: 262_144,
                        encrypted: false,
                        key: None,
                        mime_type: "application/epub+zip".to_string(),
                        filename: "test.epub".to_string(),
                    },
                )
                .expect("put_blob_bytes");

            let merkle_b64 = encode_b64(&blob_ref.merkle_root);
            let blob_node_id = format!("blob:{merkle_b64}");
            let sid = "test_cas_stream";
            let (_, pk) = signing_keypair_from_seed(&[9u8; 32]);
            store
                .ensure_stream_with_auth(sid, &pk, "data", false, RAW_SIG_AUTH_MODE, None)
                .unwrap();
            store
                .append_node_upsert(
                    sid,
                    &blob_node_id,
                    "Blob",
                    "test.epub",
                    &serde_json::json!({
                        "merkle_root": merkle_b64,
                        "byte_size": blob_ref.byte_size,
                        "chunk_size": blob_ref.chunk_size,
                        "chunk_count": blob_ref.chunk_count,
                        "encrypted": false,
                        "mime_type": "application/epub+zip",
                        "filename": "test.epub",
                    }),
                    1000,
                )
                .unwrap();
            store
                .append_node_upsert(
                    sid,
                    "pg:ebook:99999",
                    "Book",
                    "Sample Book",
                    &serde_json::json!({ "title": "Sample Book" }),
                    1001,
                )
                .unwrap();
            store
                .append_edge_upsert(
                    sid,
                    Some("e_has_blob_99999"),
                    "pg:ebook:99999",
                    "has_blob",
                    &blob_node_id,
                    &serde_json::json!({}),
                    1002,
                )
                .unwrap();
            blob_ref
        };
        drop(shared);

        // 1. Resolve directly from [merkle_root ...] association
        let mut direct_entries = BTreeMap::new();
        direct_entries.insert(
            "merkle_root".to_string(),
            encode_b64(&blob_ref.merkle_root).fit(),
        );
        assert_eq!(
            mapper::resolve_blob_bytes(&db_path, &direct_entries).as_deref(),
            Some(payload.as_slice())
        );

        // 2. Resolve via (:Book)-[:has_blob]->(:Blob) edge
        let mut book_entries = BTreeMap::new();
        book_entries.insert("id".to_string(), "pg:ebook:99999".to_string().fit());
        assert_eq!(
            mapper::resolve_blob_bytes(&db_path, &book_entries).as_deref(),
            Some(payload.as_slice())
        );

        // 3. word_help classifies `blob-*` under P2P & Streams
        let pipe_ns = kcats::stdlib_hashes::get_module_names()
            .into_iter()
            .find(|&(_, stem)| stem == "pipes-builtins")
            .map(|(ns, _)| ns)
            .expect("pipes-builtins module hash");
        assert_eq!(
            word_help::module_display_name(pipe_ns, Some("blob-slice"), None),
            "P2P & Streams"
        );

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_dir_all(db_path.with_extension("blobs"));
    }

    #[test]
    fn file_attachment_markdown_routing_is_strict() {
        let node = boot_ide_test_node("file_md_routing");

        // 1. Valid UTF-8 .md without NUL bytes -> imports as Document
        let md_bytes = b"# Budget Plan\n\nQuarterly notes.\n".to_vec();
        let md_out = node.ingest_file_attachment(
            "budget_notes.md".to_string(),
            String::new(),
            md_bytes,
        );
        assert!(md_out.ok, "valid .md ingest failed: {:?}", md_out.error_message);
        let md_tree = node.inspect_slot(0).expect("Document on ToS");
        assert!(
            matches!(
                md_tree.nodes[md_tree.root as usize].kind,
                UiKind::Document { ref title, .. } if title == "Budget Plan"
            ),
            "valid UTF-8 .md must import as UiKind::Document, got {:?}",
            md_tree.nodes[md_tree.root as usize].kind
        );

        // 2. Binary .md containing NUL byte -> MUST NOT be guessed as Document; stays FileAttachment
        let bin_md = vec![b'#', b' ', 0u8, b'X', 0xFF];
        let bin_out = node.ingest_file_attachment(
            "corrupt.md".to_string(),
            "text/markdown".to_string(),
            bin_md,
        );
        assert!(bin_out.ok, "binary .md ingest failed: {:?}", bin_out.error_message);
        let bin_tree = node.inspect_slot(0).expect("File on ToS");
        assert!(
            matches!(
                bin_tree.nodes[bin_tree.root as usize].kind,
                UiKind::FileAttachment { ref filename, .. } if filename == "corrupt.md"
            ),
            "binary .md must remain UiKind::FileAttachment, got {:?}",
            bin_tree.nodes[bin_tree.root as usize].kind
        );

        // 3. .txt containing Markdown syntax (# Heading) -> stays FileAttachment (strict .md extension rule)
        let txt_md = b"# Not Markdown\n\nJust plain text.\n".to_vec();
        let txt_out = node.ingest_file_attachment(
            "readme.txt".to_string(),
            "text/plain".to_string(),
            txt_md,
        );
        assert!(txt_out.ok, ".txt ingest failed: {:?}", txt_out.error_message);
        let txt_tree = node.inspect_slot(0).expect("File on ToS");
        assert!(
            matches!(
                txt_tree.nodes[txt_tree.root as usize].kind,
                UiKind::FileAttachment { ref filename, ref mime_type, .. }
                    if filename == "readme.txt" && mime_type == "text/plain"
            ),
            ".txt must NOT be guessed as Markdown, got {:?}",
            txt_tree.nodes[txt_tree.root as usize].kind
        );
    }

    #[test]
    fn file_attachment_cas_ingest_export_and_open_blocking() {
        let node = boot_ide_test_node("file_cas_open_block");

        // 1. Filename sanitization & .ods spreadsheet ingest/export
        let ods_bytes = b"PK\x03\x04fake-opendocument-spreadsheet-content".to_vec();
        let out = node.ingest_file_attachment(
            "../../\u{202E}Q1_budget.ods".to_string(),
            String::new(),
            ods_bytes.clone(),
        );
        assert!(out.ok, "ingest .ods failed: {:?}", out.error_message);
        let tree = node.inspect_slot(0).expect("inspect .ods");
        let root = &tree.nodes[tree.root as usize];
        let handle = root.item_handle.clone().expect("FileAttachment handle");
        match &root.kind {
            UiKind::FileAttachment {
                filename,
                mime_type,
                extension,
                byte_size,
                blob_ready,
                has_key,
                open_blocked,
                ..
            } => {
                assert_eq!(filename, "Q1_budget.ods");
                assert_eq!(
                    mime_type,
                    "application/vnd.oasis.opendocument.spreadsheet"
                );
                assert_eq!(extension, "ods");
                assert_eq!(*byte_size, ods_bytes.len() as u64);
                assert!(*blob_ready);
                assert!(*has_key);
                assert!(!*open_blocked);
            }
            other => panic!("expected UiKind::FileAttachment, got {other:?}"),
        }

        let exported = node.export_file_attachment(handle, true);
        assert!(exported.ok, "export_file_attachment failed: {:?}", exported.error_message);
        assert!(!exported.open_blocked);
        let exp_path = PathBuf::from(exported.path.expect("exported path"));
        assert_eq!(
            exp_path.file_name().and_then(|s| s.to_str()),
            Some("Q1_budget.ods")
        );
        assert_eq!(std::fs::read(&exp_path).unwrap(), ods_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&exp_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode & 0o111, 0, "exported file must be non-executable");
            assert_eq!(mode & 0o222, 0, "exported file must be read-only");
        }

        // 2. Executables / scripts / launchers blocked for for_open=true, allowed for for_open=false (Save Copy)
        for (fname, mime, payload) in [
            ("installer.apk", "application/vnd.android.package-archive", b"PK\x03\x04apk".as_slice()),
            ("run.sh", "text/x-shellscript", b"#!/bin/sh\necho hi\n".as_slice()),
            ("evil.desktop", "application/x-desktop", b"[Desktop Entry]\nExec=id\n".as_slice()),
        ] {
            let inj = node.ingest_file_attachment(
                fname.to_string(),
                mime.to_string(),
                payload.to_vec(),
            );
            assert!(inj.ok, "ingest {fname} failed: {:?}", inj.error_message);
            let t = node.inspect_slot(0).unwrap();
            let h = t.nodes[t.root as usize].item_handle.clone().unwrap();
            assert!(
                matches!(t.nodes[t.root as usize].kind, UiKind::FileAttachment { open_blocked: true, .. }),
                "{fname} must flag open_blocked=true"
            );

            let open_res = node.export_file_attachment(h.clone(), true);
            assert!(!open_res.ok, "{fname} must be blocked for_open=true");
            assert!(open_res.open_blocked);
            assert!(open_res.path.is_none());

            let save_res = node.export_file_attachment(h, false);
            assert!(save_res.ok, "{fname} Save Copy (for_open=false) must succeed: {:?}", save_res.error_message);
            let saved = PathBuf::from(save_res.path.unwrap());
            assert_eq!(std::fs::read(&saved).unwrap(), payload);
        }

        // 3. strip_private_keys_if_no_reshare strips top-level AND nested blob keys when reshare?: false
        let nested_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("File")),
            (fit!("reshare?"), false.fit()),
            (fit!("key"), vec![7u8; 32].fit()),
            (
                fit!("blob"),
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("Blob")),
                    (fit!("merkle_root"), encode_b64(&[3u8; 32]).fit()),
                    (fit!("key"), vec![9u8; 32].fit()),
                    (fit!("blob_key"), vec![8u8; 32].fit()),
                ])
                .fit(),
            ),
        ])
        .fit();
        let stripped = strip_private_keys_if_no_reshare(&nested_item);
        let stripped_entries = extract_assoc_entries(&stripped).unwrap();
        assert!(!stripped_entries.contains_key("key"));
        let nested_clean = extract_assoc_entries(stripped_entries.get("blob").unwrap()).unwrap();
        assert!(!nested_clean.contains_key("key"));
        assert!(!nested_clean.contains_key("blob_key"));
    }

    #[test]
    fn file_attachment_p2p_sync_encrypted_ods() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_file_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_file_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_file_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Spreadsheet Author".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Spreadsheet Reader".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        introduce_via_qr(
            &node_a,
            &node_b,
            "Spreadsheet Reader",
            "Spreadsheet Author",
            true,
        );
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Spreadsheet Reader")
            .expect("Node A DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Spreadsheet Author")
            .expect("Node B DM weave")
            .weave_id;

        // Multi-chunk-ish deterministic payload (> 262 KiB) to verify multi-chunk encrypted CAS swarming
        let mut ods_payload = b"PK\x03\x04OPENDOCUMENT_SPREADSHEET_HEADER".to_vec();
        while ods_payload.len() < 300_000 {
            let idx = (ods_payload.len() % 251) as u8;
            ods_payload.push(idx ^ 0x5A);
        }

        let inj = node_a.ingest_file_attachment(
            "budget.ods".to_string(),
            String::new(),
            ods_payload.clone(),
        );
        assert!(inj.ok, "Node A ingest_file_attachment failed: {:?}", inj.error_message);
        let send_out = node_a.send_stack_slot_to_weave(0, dm_b_on_a);
        assert!(send_out.ok, "Node A send_stack_slot_to_weave failed: {:?}", send_out.error_message);

        // Node B polls DM until UiKind::FileAttachment appears
        let mut received_handle: Option<String> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            for it in &items {
                let t = &it.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    let inner = &t.nodes[*content_node as usize];
                    if let UiKind::FileAttachment {
                        ref filename,
                        has_key,
                        ..
                    } = inner.kind
                    {
                        if filename == "budget.ods" && has_key {
                            received_handle = inner.item_handle.clone();
                            break;
                        }
                    }
                }
            }
            if received_handle.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let remote_handle = received_handle.expect("Node B must receive FileAttachment in DM");

        // Push to Stack on Node B and export over P2P CAS
        node_b.tap_item_handle(remote_handle);
        let stack_tree = node_b.inspect_slot(0).expect("Node B inspect_slot");
        let stack_handle = stack_tree.nodes[stack_tree.root as usize]
            .item_handle
            .clone()
            .expect("Node B stack handle");

        let export_res = node_b.export_file_attachment(stack_handle, true);
        assert!(
            export_res.ok,
            "Node B export_file_attachment failed: {:?}",
            export_res.error_message
        );
        let exported_path = PathBuf::from(export_res.path.expect("exported path"));
        assert_eq!(
            exported_path.file_name().and_then(|s| s.to_str()),
            Some("budget.ods")
        );
        assert_eq!(
            std::fs::read(&exported_path).expect("read exported budget.ods"),
            ods_payload
        );

        let after_tree = node_b.inspect_slot(0).expect("Node B re-inspect");
        assert!(
            matches!(
                after_tree.nodes[after_tree.root as usize].kind,
                UiKind::FileAttachment { blob_ready: true, has_key: true, .. }
            ),
            "after P2P export, blob_ready must be true, got {:?}",
            after_tree.nodes[after_tree.root as usize].kind
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_dir_all(p.with_extension("blobs"));
        }
    }

    #[test]
    fn live_jobs_includes_custom_weaves_and_weave_task_halt_composes_in_one_line() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_live_jobs_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Live Jobs Node".to_string(),
            Arc::new(MockHost),
        );

        let en = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves enable-battery] 🔍 "blog_posts" ask 📤 •🗑️"#.to_string(),
        );
        assert!(en.ok, "enable-battery failed: {:?}", en.error_message);
        node.drop_slot(0);

        assert!(node
            .weaves()
            .iter()
            .any(|w| w.weave_id == "battery_blog_posts" && w.is_running && w.is_deletable));

        // Launch a named background job too and inspect `jobs` + `weaves`.
        let job_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves jobs start] 🔍 ["sleeper" [5000 sleep]] ask 📤 •🗑️ 🗑️ node [weaves jobs list] 🔍 🔳 ask liberator collect •🗑️"#.to_string(),
        );
        assert!(job_res.ok, "bg jobs failed: {:?}", job_res.error_message);
        let jobs_list = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .unwrap_or(Item::Nothing);
        let Item::List(rows) = jobs_list else {
            panic!("expected jobs list on stack, got {jobs_list:?}");
        };
        assert_eq!(rows.len(), 2, "expected sleeper bg job + custom weave task");
        let has_weave_job = rows.iter().any(|r| {
            extract_assoc_entries(r)
                .and_then(|e| e.get("weave_id").and_then(item_as_str))
                .as_deref()
                == Some("battery_blog_posts")
        });
        assert!(has_weave_job, "jobs must include custom weave task entry");

        // Dropping `jobs` result off UI stack must NOT halt either background job or running weave!
        node.drop_slot(0);
        std::thread::sleep(Duration::from_millis(50));
        assert!(
            node.weaves()
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .is_some_and(|w| w.is_running),
            "dropping jobs result must not stop running weave"
        );

        // `weave-task` + `halt` must compose cleanly inside a single evaluation!
        let halt_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves task] 🔍 "battery_blog_posts" ask 📤 •🗑️ halt"#.to_string(),
        );
        assert!(halt_res.ok, "weave-task halt failed: {:?}", halt_res.error_message);
        node.drop_slot(0);
        let halted_summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "battery_blog_posts")
            .expect("battery_blog_posts still listed when halted");
        assert!(!halted_summary.is_running);
        assert_eq!(halted_summary.preview, "Stopped");

        // `resume-weave` restarts the stopped weave cleanly.
        let res_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves resume] 🔍 "battery_blog_posts" ask 📤 •🗑️"#.to_string(),
        );
        assert!(res_res.ok, "resume-weave failed: {:?}", res_res.error_message);
        node.drop_slot(0);
        assert!(
            node.weaves()
                .into_iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .is_some_and(|w| w.is_running),
            "resume-weave should restart stopped weave"
        );

        let stop_bg = node.eval_kcats("workspace".to_string(), r#"node [weaves jobs stop] 🔍 "sleeper" ask 📤 •🗑️"#.to_string());
        assert!(stop_bg.ok);
        assert_eq!(node.stack_strip()[0].summary, "true");
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn weave_lifecycle_pause_hide_and_delete_persist_across_restart() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_lifecycle_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));

        {
            let (node, _phrase) = provision_via_onboarding(
                &cache_dir,
                &schemas_dir,
                &db_path,
                Arc::clone(&ks),
                "Lifecycle Laptop",
                "Alice Lifecycle",
                "Testing weave lifecycle",
            );

            // Personal Workspace refuses pause, hide, and delete.
            assert!(!node.pause_weave("workspace".to_string()).ok);
            assert!(!node.set_weave_hidden("workspace".to_string(), true).ok);
            assert!(!node.delete_weave("workspace".to_string()).ok);

            // Enable two optional batteries + join group room.
            assert!(node.enable_battery_weave("invoices".to_string()).ok);
            assert!(node.enable_battery_weave("places".to_string()).ok);
            let jr = node.eval_kcats("workspace".to_string(), r#"node [weaves room] 🔍 "party" ask 📤 •🗑️"#.to_string());
            assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
            node.drop_slot(0);

            // Hide `battery_places`: keeps running while hidden.
            let hide_res = node.set_weave_hidden("battery_places".to_string(), true);
            assert!(hide_res.ok, "{:?}", hide_res.error_message);
            let places = node
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == "battery_places")
                .expect("hidden weave present");
            assert!(places.is_hidden);
            assert!(places.is_running, "hiding a weave must keep it running");

            // Pause `battery_invoices`: halts execution and marks paused.
            let pause_res = node.eval_kcats(
                "workspace".to_string(),
                r#"node [weaves pause] 🔍 "battery_invoices" ask 📤 •🗑️"#.to_string(),
            );
            assert!(pause_res.ok, "{:?}", pause_res.error_message);
            node.drop_slot(0);
            let inv = node
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == "battery_invoices")
                .expect("paused weave present");
            assert!(inv.is_paused);
            assert!(!inv.is_running);

            // Delete `party`: removes from active list and writes tombstone.
            let del_res = node.eval_kcats(
                "workspace".to_string(),
                r#"node [weaves delete] 🔍 "party" ask 📤 •🗑️"#.to_string(),
            );
            assert!(del_res.ok, "{:?}", del_res.error_message);
            node.drop_slot(0);
            assert!(!node.weaves().iter().any(|w| w.weave_id == "party"));
        }

        // Restart node on same DB & keystore: paused, hidden, and deleted states persist.
        let node2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Lifecycle Laptop".to_string(),
            Arc::new(SharedKeystoreHost { store: ks }),
        );
        let weaves2 = node2.weaves();
        let places2 = weaves2
            .iter()
            .find(|w| w.weave_id == "battery_places")
            .expect("battery_places persists across restart");
        assert!(places2.is_hidden);
        assert!(places2.is_running);

        let inv2 = weaves2
            .iter()
            .find(|w| w.weave_id == "battery_invoices")
            .expect("battery_invoices persists paused across restart");
        assert!(inv2.is_paused);
        assert!(!inv2.is_running);

        assert!(
            !weaves2.iter().any(|w| w.weave_id == "party"),
            "deleted weave must stay deleted after restart"
        );

        // Resuming the paused weave brings it back to running.
        let res = node2.resume_weave("battery_invoices".to_string());
        assert!(res.ok, "resume_weave failed: {:?}", res.error_message);
        let inv3 = node2
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "battery_invoices")
            .unwrap();
        assert!(!inv3.is_paused);
        assert!(inv3.is_running);

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn default_batteries_seed_once_dedup_documents_and_stay_deleted_across_restart() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_batteries_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));

        {
            let (node, _phrase) = provision_via_onboarding(
                &cache_dir,
                &schemas_dir,
                &db_path,
                Arc::clone(&ks),
                "Batteries Workstation",
                "Alice Batteries",
                "Testing default batteries",
            );

            let ws = node.weaves();
            for expected_id in [
                "weave_kcats_tutorial",
                "battery_blog_posts",
                "battery_photos",
                "battery_replies",
            ] {
                let w = ws
                    .iter()
                    .find(|w| w.weave_id == expected_id)
                    .unwrap_or_else(|| panic!("expected default battery {expected_id}"));
                assert!(w.is_running, "{expected_id} should start running");
                assert!(w.is_deletable, "{expected_id} should be deletable");
                assert_eq!(w.notify_predicate, "[silent]");
                assert!(w.is_muted);
            }
            assert!(
                !ws.iter().any(|w| w.weave_id == "battery_voice_notes"),
                "battery_voice_notes should now be optional"
            );

            let catalog = node.starter_weaves();
            assert_eq!(catalog.iter().filter(|s| s.default_enabled && s.installed).count(), 4);
            assert_eq!(catalog.iter().filter(|s| !s.default_enabled && !s.installed).count(), 8);

            // Empty automatic-view weaves start with an explanatory Markdown note at the top.
            let initial_blog_items = node.weave_items("battery_blog_posts".to_string());
            assert_eq!(initial_blog_items.len(), 1);
            assert_eq!(initial_blog_items[0].id, WEAVE_INTRO_NOTE_ID);

            // Publish a Document twice with the same [id] and once with a distinct [id] into a trusted stream.
            let mk_stream = node.eval_kcats(
                "workspace".to_string(),
                r#""Alice Blog" stream"#.to_string(),
            );
            assert!(mk_stream.ok, "new-stream failed: {:?}", mk_stream.error_message);
            for doc_cmd in [
                r#"[[type DocumentSummary] [id "doc-dedup-1"] [title "First Draft"] [body "Hello 1"]] association 📮"#,
                r#"[[type DocumentSummary] [id "doc-dedup-1"] [title "First Updated"] [body "Hello 2"]] association 📮"#,
                r#"[[type DocumentSummary] [id "doc-distinct-2"] [title "Second Post"] [body "World"]] association 📮"#,
            ] {
                let put = node.eval_kcats("workspace".to_string(), doc_cmd.to_string());
                assert!(put.ok, "append doc failed: {:?}", put.error_message);
            }

            // Also verify Replies & Comments starts with its intro note, then catches both
            // comments on posts and replies to replies (and removes the intro note).
            assert_eq!(
                node.weave_items("battery_replies".to_string())
                    .first()
                    .map(|i| i.id.as_str()),
                Some(WEAVE_INTRO_NOTE_ID)
            );
            for reply_cmd in [
                r#""doc-dedup-1" "Nice post!" respond-to [id] "rep-1" assign 📮"#,
                r#""rep-1" "Thanks — replying to your reply!" respond-to [id] "rep-2" assign 📮"#,
            ] {
                let put = node.eval_kcats("workspace".to_string(), reply_cmd.to_string());
                assert!(put.ok, "append reply failed: {:?}", put.error_message);
            }
            node.drop_slot(0);

            for _ in 0..35 {
                if node
                    .weave_items("battery_blog_posts".to_string())
                    .iter()
                    .filter(|i| i.id != WEAVE_INTRO_NOTE_ID)
                    .count()
                    >= 2
                    && node
                        .weave_items("battery_replies".to_string())
                        .iter()
                        .filter(|i| i.id != WEAVE_INTRO_NOTE_ID)
                        .count()
                        >= 2
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            std::thread::sleep(Duration::from_millis(120));
            let blog_items = node.weave_items("battery_blog_posts".to_string());
            assert_eq!(
                blog_items.len(),
                2,
                "intro note must disappear and unique-by must deduplicate repeated Document [id] records"
            );
            assert!(!blog_items.iter().any(|i| i.id == WEAVE_INTRO_NOTE_ID));
            let reply_items = node.weave_items("battery_replies".to_string());
            assert_eq!(reply_items.len(), 2);
            assert!(!reply_items.iter().any(|i| i.id == WEAVE_INTRO_NOTE_ID));

            // Deleting a default battery removes it from active weaves.
            let del = node.delete_weave("battery_blog_posts".to_string());
            assert!(del.ok, "delete battery failed: {:?}", del.error_message);
            assert!(!node
                .weaves()
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"));
        }

        // Restarting must NOT re-seed the deleted default battery.
        let node2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Batteries Workstation".to_string(),
            Arc::new(SharedKeystoreHost { store: ks }),
        );
        assert!(
            !node2
                .weaves()
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"),
            "deleted default battery must stay deleted after restart"
        );
        let cat2 = node2.starter_weaves();
        assert!(cat2
            .iter()
            .find(|s| s.battery_id == "blog_posts")
            .is_some_and(|s| !s.installed));

        // Explicitly re-enabling via starter weaves brings it back and hydrates persisted docs.
        let re_en = node2.enable_battery_weave("blog_posts".to_string());
        assert!(re_en.ok, "re-enable battery failed: {:?}", re_en.error_message);
        let mut restored_count = 0usize;
        for _ in 0..35 {
            restored_count = node2
                .weave_items("battery_blog_posts".to_string())
                .iter()
                .filter(|i| i.id != WEAVE_INTRO_NOTE_ID)
                .count();
            if restored_count >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert_eq!(restored_count, 2);
        assert!(
            !node2
                .weave_items("battery_blog_posts".to_string())
                .iter()
                .any(|i| i.id == WEAVE_INTRO_NOTE_ID)
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn stale_persisted_battery_program_upgrades_on_hydrate_and_resume() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_stale_battery_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));

        {
            let (node, _phrase) = provision_via_onboarding(
                &cache_dir,
                &schemas_dir,
                &db_path,
                Arc::clone(&ks),
                "Upgrade Workstation",
                "Alice Upgrade",
                "Testing battery migration",
            );

            // Simulate a legacy persisted battery weave in the vault stream whose program
            // still references the removed `pump-unique` word.
            let legacy_prog = "[[display] 🔍 [[d? DocumentSummary]] [[doc d?]] graph-watch [doc] pump-unique]";
            let keys = node.keys_snapshot();
            let (peer_assoc, writes) = {
                let mut guard = node.inner.lock().unwrap();
                let w = guard
                    .weaves
                    .get_mut("battery_blog_posts")
                    .expect("battery_blog_posts seeded");
                w.program_source = Some(legacy_prog.to_string());
                let mut writes = Vec::new();
                queue_weave_persist(&keys, &mut guard, "battery_blog_posts", &mut writes);
                (guard.peer_assoc.clone(), writes)
            };
            flush_pending_writes_sync(&peer_assoc, writes);
            std::thread::sleep(Duration::from_millis(150));
        }

        // Restart node against the same DB: legacy battery program must auto-upgrade from
        // batteries.kcats and stay running instead of crashing on `pump-unique`.
        let node2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Upgrade Workstation".to_string(),
            Arc::new(SharedKeystoreHost { store: ks }),
        );
        std::thread::sleep(Duration::from_millis(250));

        for wid in [
            "weave_kcats_tutorial",
            "battery_blog_posts",
            "battery_photos",
            "battery_replies",
        ] {
            let w = node2
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == wid)
                .unwrap_or_else(|| panic!("expected {wid} after restart"));
            assert!(
                w.is_running,
                "{wid} must stay running after upgrading from legacy persisted program"
            );
        }

        // Verify the upgraded program source no longer contains `pump-unique`.
        {
            let guard = node2.inner.lock().unwrap();
            let prog = guard
                .weaves
                .get("battery_blog_posts")
                .and_then(|w| w.program_source.as_deref())
                .unwrap_or("");
            assert!(
                !prog.contains("pump-unique"),
                "battery_blog_posts program should have been upgraded, got: {prog}"
            );
        }

        // Also verify all optional starter batteries launch and stay running, and resume cleanly.
        for bid in ["voice_notes", "invoices", "places", "videos", "people"] {
            let res = node2.enable_battery_weave(bid.to_string());
            assert!(res.ok, "enable_battery_weave({bid}) failed: {:?}", res.error_message);
        }
        std::thread::sleep(Duration::from_millis(250));
        for wid in [
            "battery_voice_notes",
            "battery_invoices",
            "battery_places",
            "battery_videos",
            "battery_people",
        ] {
            let w = node2
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == wid)
                .unwrap_or_else(|| panic!("expected {wid}"));
            assert!(w.is_running, "{wid} should stay running after launch");
        }
        // Trusted Peers excludes self, so with zero peers it displays its intro explanation note.
        let people_weave = node2
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "battery_people")
            .unwrap();
        assert_eq!(people_weave.title, "Trusted Peers");
        let people_items = node2.weave_items("battery_people".to_string());
        assert_eq!(people_items.len(), 1);
        assert_eq!(people_items[0].id, WEAVE_INTRO_NOTE_ID);

        // Pausing and resuming a battery weave must also keep it running.
        let p = node2.pause_weave("battery_blog_posts".to_string());
        assert!(p.ok, "pause_weave failed: {:?}", p.error_message);
        let r = node2.resume_weave("battery_blog_posts".to_string());
        assert!(r.ok, "resume_weave failed: {:?}", r.error_message);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            node2
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .is_some_and(|w| w.is_running),
            "battery_blog_posts must stay running after resume_weave"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn test_build_weave_summary_exposes_peer_root_and_sanitizes_provenance() {
        let peer_root = "sv_root_k9XmP2qR7vL4nW8yB3jT6cF1dH5zA0eN".to_string();
        let inst = WeaveInstance {
            summary: WeaveSummary {
                weave_id: format!("peer:{}", &peer_root[..16]),
                title: "Bob".to_string(),
                avatar_glyph: "📱".to_string(),
                peer_root_address: None,
                has_local_input: true,
                is_anonymous: false,
                provenance: "E2EE P2P Peer · sv_root_k9Xm".to_string(),
                preview: "Ready".to_string(),
                source_count: 1,
                output_count: 1,
                is_running: true,
                is_paused: false,
                is_hidden: false,
                is_deletable: true,
                battery_id: None,
                category: WeaveCategory::Dm,
                notify_predicate: "[all]".to_string(),
                notify_inherited: true,
                is_muted: false,
                last_notify_error: None,
            },
            kind: WeaveKind::Peer,
            category: WeaveCategory::Dm,
            is_paused: false,
            is_hidden: false,
            battery_id: None,
            explicit_notify_policy: None,
            last_notify_error: None,
            room_id: None,
            peer_root: Some(peer_root.clone()),
            publisher_root: None,
            peer_dh_pub: None,
            peer_author_pk: None,
            dm_out_secret: None,
            dm_in_secret: None,
            intro_rv_token: None,
            input_caps: Vec::new(),
            output_caps: Vec::new(),
            watched_inputs: HashMap::new(),
            seen_msg_ids: HashSet::new(),
            program_item: None,
            program_source: None,
            inline_module: None,
            declared_schemas: Vec::new(),
            intro_note: None,
            items: Vec::new(),
            local_input_pipe: None,
            local_input_rx: None,
            wrap_local_input: false,
            role_output: None,
            task_handle: None,
            citation_prefix: None,
            owner_root: None,
            linked_local_roots: Vec::new(),
            focus_id: None,
            scope_modes: HashMap::new(),
            snippet_bases: HashMap::new(),
            snippet_logs: HashMap::new(),
            dyn_ctl: Default::default(),
        };

        let summary = build_weave_summary(&inst, &default_category_defaults_map());
        assert_eq!(summary.peer_root_address.as_deref(), Some(peer_root.as_str()));
        assert_eq!(summary.provenance, "E2EE P2P Peer");
    }

    #[test]
    fn multi_persona_worlds_isolation_and_jit_anon_intro() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_mp_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_mp_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_mp_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Alice Primary".to_string(),
            Arc::new(MockHost),
        );

        // 1. Primary persona + Named "Work" + Lazy Anonymous persona (0 footprint until published)
        let init_personas = node_a.personas();
        assert_eq!(init_personas.len(), 1);
        let primary = init_personas[0].clone();
        assert_eq!(primary.index, 0);
        assert!(primary.is_active);
        assert!(!primary.is_anonymous);

        let work = node_a
            .create_named_persona("Work".to_string(), Some("💼".to_string()))
            .expect("create Work persona");
        assert_eq!(work.index, 1);
        assert!(!work.is_anonymous);
        assert!(work.root_published);
        assert!(stream_tree_size_in_store(&node_a.db_path, &work.root_address) > 0);
        assert_eq!(node_a.active_persona().root_address, work.root_address);

        let anon = node_a
            .create_anonymous_persona(None)
            .expect("create lazy anonymous persona");
        assert_eq!(anon.index, 2);
        assert!(anon.is_anonymous);
        assert!(!anon.root_published, "anon root must start unpublished/lazy");
        assert_eq!(
            stream_tree_size_in_store(&node_a.db_path, &anon.root_address),
            0,
            "unpublished lazy anon root must have 0 tree size in store"
        );

        // Lazy publish publishes ONLY dh-key (no SubverseIdentity and no OS device name)
        node_a
            .ensure_persona_root_published(&anon.root_address)
            .expect("publish anon root lazily");
        assert!(stream_tree_size_in_store(&node_a.db_path, &anon.root_address) > 0);
        let anon_root_items = read_stream_with_frontier(&node_a.db_path, &anon.root_address).0;
        assert!(
            !anon_root_items.is_empty(),
            "published anon root should have dh-key assignment"
        );
        let expected_short = &anon.root_address[..anon.root_address.len().min(12)];
        let mut saw_dh_key = false;
        for item in &anon_root_items {
            let emitted = item.emit();
            assert!(
                !emitted.contains("Alice Primary") && !emitted.contains("Anon #"),
                "anonymous root stream must NEVER leak OS device_name or local persona label: {emitted}"
            );
            if let Some(entries) = extract_assoc_entries(item) {
                match entries.get("type").and_then(item_as_str).as_deref() {
                    Some("SubverseIdentity") => {
                        assert!(
                            entries.get("display_name").is_none(),
                            "anonymous root anchor must NOT carry display_name: {emitted}"
                        );
                        assert!(
                            entries.get("public_profile_stream").is_none(),
                            "anonymous root anchor must NOT carry public_profile_stream: {emitted}"
                        );
                        assert_eq!(
                            entries.get("name").and_then(item_as_str).as_deref(),
                            Some(expected_short),
                            "anonymous root anchor name must only be the 12-char hash prefix"
                        );
                    }
                    Some("DiffieHellmanKey") => {
                        saw_dh_key = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_dh_key, "published anonymous root must advertise DiffieHellmanKey");

        // 2. Single Global Stack preserved across persona switches (UI + REPL act-as)
        assert!(
            node_a
                .eval_kcats("workspace".to_string(), r#""shared_note""#.to_string())
                .ok
        );
        assert_eq!(node_a.stack_strip().len(), 1);
        node_a
            .set_active_persona(work.root_address.clone())
            .expect("switch to Work");
        assert_eq!(node_a.active_persona().root_address, work.root_address);
        assert_eq!(node_a.stack_strip().len(), 1);
        assert!(node_a.stack_strip()[0].summary.contains("shared_note"));

        let repl_act = node_a.eval_kcats(
            "workspace".to_string(),
            format!(r#""{}" act-as 🗑️"#, primary.root_address),
        );
        assert!(repl_act.ok, "act-as failed: {:?}", repl_act.error_message);
        assert_eq!(node_a.active_persona().root_address, primary.root_address);
        assert_eq!(node_a.stack_strip().len(), 1);
        assert!(node_a.stack_strip()[0].summary.contains("shared_note"));
        node_a.drop_slot(0);

        // 3. Weave auto-switch & strict write-gating (UI + REPL weave-pipe/send-to/📮)
        node_a
            .set_active_persona(work.root_address.clone())
            .expect("act as Work");
        let jr = node_a.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "work_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node_a.drop_slot(0);
        let work_room_wid = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title.contains("work_room") || w.weave_id.contains("work_room"))
            .expect("expected work_room weave")
            .weave_id;

        // Create a Work-owned stream and write a private SecretNote into DB
        let sec_stream_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#""Work Secrets" stream [[type SecretNote] [id "sec_work_1"] [name "WorkSecretAddress"]] association 📮"#.to_string(),
        );
        assert!(
            sec_stream_res.ok,
            "Work secret stream write failed: {:?}",
            sec_stream_res.error_message
        );
        // Duplicate Work StreamIn onto stack so we can grab its ID & test 📮 writer guard as Anon!
        assert!(
            node_a
                .eval_kcats("workspace".to_string(), "👥 stream-info [id] 🔍".to_string())
                .ok
        );
        let work_secret_stream_id =
            match node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
                Some(UiKind::Text { value, .. }) => value,
                other => panic!("expected work secret stream id on stack, got {other:?}"),
            };
        node_a.drop_slot(0); // Stack now has Work's StreamIn at slot 0

        // Allow DB graph index to observe SecretNote (poll up to 2s)
        let mut work_sees_secret = false;
        for _ in 0..25 {
            let q = node_a.eval_kcats(
                "workspace".to_string(),
                "[[n? SecretNote]] [n?] graph-query 📏".to_string(),
            );
            assert!(q.ok, "Work graph-query failed: {:?}", q.error_message);
            let cnt = node_a.stack_strip()[0].summary.parse::<usize>().unwrap_or(0);
            node_a.drop_slot(0);
            if cnt >= 1 {
                work_sees_secret = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(work_sees_secret, "Work persona must see its own SecretNote");

        // Switch manually to `anon`: `work_room` becomes read-only for UI & REPL, AND writing to Work StreamIn fails!
        node_a
            .set_active_persona(anon.root_address.clone())
            .expect("manual switch to anon");
        let st_locked = node_a
            .weave_persona_status(work_room_wid.clone())
            .expect("weave persona status");
        assert!(!st_locked.writable_by_active);
        assert_eq!(
            st_locked.owner.as_ref().map(|o| o.root_address.as_str()),
            Some(work.root_address.as_str())
        );

        let before_room_items = node_a.weave_items(work_room_wid.clone()).len();
        node_a.send_to_weave(work_room_wid.clone(), "blocked cross-persona leak".to_string());
        std::thread::sleep(Duration::from_millis(80));
        assert_eq!(
            node_a.weave_items(work_room_wid.clone()).len(),
            before_room_items,
            "send_to_weave must block writes when active persona != owner"
        );

        let repl_pipe_block = node_a.eval_kcats(
            "workspace".to_string(),
            format!(r#"node [weaves input] 🔍 "{work_room_wid}" ask 📤 •🗑️ [type] 🔍"#),
        );
        assert!(repl_pipe_block.ok);
        assert_eq!(
            node_a.stack_strip()[0].summary,
            "Error",
            "weaves/input must return Error for non-owner persona"
        );
        node_a.drop_slot(0);

        // Try direct 📮 onto Work's StreamIn (still at slot 0!) while acting as Anon
        let cross_put_block = node_a.eval_kcats(
            "workspace".to_string(),
            r#""forged cross write" 📮"#.to_string(),
        );
        assert!(
            !cross_put_block.ok,
            "📮 onto Work's stream while acting as Anon must be rejected by writer guard"
        );
        // Clean stack safely
        while !node_a.stack_strip().is_empty() {
            node_a.drop_slot(0);
        }

        // Clicking/selecting Work's weave auto-switches Acting-As back to Work & restores writability
        let st_auto = node_a
            .select_weave_and_act_as(work_room_wid.clone())
            .expect("select_weave_and_act_as");
        assert!(st_auto.writable_by_active);
        assert_eq!(node_a.active_persona().root_address, work.root_address);
        node_a.send_to_weave(work_room_wid.clone(), "authorized work msg".to_string());
        let mut msg_landed = false;
        for _ in 0..25 {
            if node_a.weave_items(work_room_wid.clone()).len() > before_room_items {
                msg_landed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(msg_landed, "auto-switched owner should write to work_room cleanly");

        // 4. Unified DB `persona_streams` isolation:
        //    - Anon 1-output weave sees ZERO SecretNotes from Work
        //    - Anon 1-output weave listing Work's stream in [inputs] also leaks ZERO SecretNotes
        //    - 0-output display-only weave sees the unified DB SecretNote!
        node_a
            .set_active_persona(anon.root_address.clone())
            .expect("act as anon for DB isolation check");
        let anon_repl_q = node_a.eval_kcats(
            "workspace".to_string(),
            "[[n? SecretNote]] [n?] graph-query 📏".to_string(),
        );
        assert!(anon_repl_q.ok, "anon graph-query failed: {:?}", anon_repl_q.error_message);
        assert_eq!(
            node_a.stack_strip()[0].summary,
            "1",
            "user REPL retains unified brain read access even while acting as anon"
        );
        node_a.drop_slot(0);

        let anon_out_weave = node_a.eval_kcats(
            "workspace".to_string(),
            r#"
            "Anon Output" stream
            [[title "Anon Scoped"]
             [outputs [1️⃣]]
             [program [
               👥 [outputs] 🔍 first
               "q:" [[n? SecretNote]] [n?] graph-query emit 🔗
               📮 🗑️
               👥 [display] 🔍
               "q:" [[n? SecretNote]] [n?] graph-query emit 🔗
               📮 🗑️
               🗑️
             ]]] 🎒
            weave
            "#
            .to_string(),
        );
        assert!(
            anon_out_weave.ok,
            "Anon 1-output new-weave failed: {:?}",
            anon_out_weave.error_message
        );
        let anon_scoped_wid =
            match node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
                Some(UiKind::Text { value, .. }) => value,
                other => panic!("expected anon_scoped weave id, got {other:?}"),
            };
        node_a.drop_slot(0);

        let mut anon_scoped_delivered = false;
        for _ in 0..30 {
            if !node_a.weave_items(anon_scoped_wid.clone()).is_empty() {
                anon_scoped_delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(anon_scoped_delivered, "Anon 1-output weave should emit count");
        let anon_items = node_a.weave_items(anon_scoped_wid);
        let anon_root_ui = &anon_items[0].content.nodes[anon_items[0].content.root as usize];
        assert!(
            matches!(&anon_root_ui.kind, UiKind::Text { value, .. } if value == "q:"),
            "1-output weave owned by anon must see 0 SecretNote rows, got {:?}",
            anon_root_ui.kind
        );

        // Anti-confused-deputy: trying to read Work's stream inside an anon 1-output weave fails or leaks nothing
        let confused_deputy_res = node_a.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
                "Anon Confused Out" stream
                [[title "Confused Deputy"]
                 [inputs ["{work_secret_stream_id}"]]
                 [outputs [1️⃣]]
                 [program [
                   👥 [display] 🔍
                   "cd:" •👥 [inputs] 🔍 first 📤 🗑️ emit 🔗
                   📮 🗑️
                   🗑️
                 ]]] 🎒
                weave
                "#
            ),
        );
        if confused_deputy_res.ok {
            if let Some(UiKind::Text { value: cd_wid, .. }) =
                node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone())
            {
                node_a.drop_slot(0);
                std::thread::sleep(Duration::from_millis(300));
                for item in node_a.weave_items(cd_wid) {
                    let txt = format!("{:?}", item.content);
                    assert!(
                        !txt.contains("WorkSecretAddress"),
                        "1-output anon weave MUST NOT leak Work's private stream via [inputs]: {txt}"
                    );
                }
            } else {
                node_a.drop_slot(0);
            }
        }

        // 0-output display-only weave has unified brain view across all local circles
        let display_only_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Unified Brain"]
             [program [
               👥 [display] 🔍
               "q:" [[n? SecretNote]] [n?] graph-query emit 🔗
               📮 🗑️
               🗑️
             ]]]
            weave
            "#
            .to_string(),
        );
        assert!(
            display_only_res.ok,
            "0-output Unified Brain weave failed: {:?}",
            display_only_res.error_message
        );
        let unified_wid = match node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected unified weave id, got {other:?}"),
        };
        node_a.drop_slot(0);
        let mut unified_delivered = false;
        for _ in 0..30 {
            if !node_a.weave_items(unified_wid.clone()).is_empty() {
                unified_delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(unified_delivered, "0-output display weave must emit unified query result");
        let unified_items = node_a.weave_items(unified_wid);
        let u_root = &unified_items[0].content.nodes[unified_items[0].content.root as usize];
        assert!(
            matches!(&u_root.kind, UiKind::Text { value, .. } if value.contains("WorkSecretAddress")),
            "0-output display-only weave should see Work's SecretNote in unified brain, got {:?}",
            u_root.kind
        );

        // 5. P2P JIT FreshAnonymous QR introduction + deniable unmask-as (`link_local_persona_in_weave`)
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Bob Peer".to_string(),
            Arc::new(MockHost),
        );
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();
        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        // Mirror Work's public root onto Hub so Bob can verify the deniable DH link later
        let work_keys = node_a
            .inner
            .lock()
            .unwrap()
            .personas_keys
            .get(&work.root_address)
            .cloned()
            .unwrap();
        let work_root_sync = assoc::Association::derive_iter([
            (fit!("id"), work_keys.root_address.clone().fit()),
            (fit!("root-id"), work_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), work_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), work_root_sync).into_future());

        // Mint & introduce JIT FreshAnonymous persona on node_a to node_b
        let QrIntroStage::WaitingForScan { qr_payload, .. } = node_a
            .start_qr_introduction_as(IntroIdentityChoice::FreshAnonymous)
            .expect("start_qr_introduction_as FreshAnonymous")
        else {
            panic!("expected WaitingForScan for FreshAnonymous QR");
        };
        let jit_anon = node_a.active_persona();
        assert!(jit_anon.is_anonymous);
        assert_ne!(jit_anon.root_address, anon.root_address);
        assert_ne!(jit_anon.root_address, primary.root_address);

        let sub = node_b.submit_scanned_qr(qr_payload);
        assert!(sub.ok, "Bob scan JIT anon QR failed: {:?}", sub.error_message);
        let mut a_sid = None;
        let mut b_sid = None;
        for _ in 0..50 {
            if let QrIntroStage::Confirming { session_id, .. } = node_a.qr_intro_status() {
                a_sid = Some(session_id);
            }
            if let QrIntroStage::Confirming { session_id, .. } = node_b.qr_intro_status() {
                b_sid = Some(session_id);
            }
            if a_sid.is_some() && b_sid.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            node_a
                .confirm_qr_introduction(a_sid.unwrap(), "Bob".to_string(), IntroPolicy::Ask)
                .ok
        );
        assert!(
            node_b
                .confirm_qr_introduction(b_sid.unwrap(), "Mystery".to_string(), IntroPolicy::Ask)
                .ok
        );

        let bob_root = node_b.public_identity().address;
        let jit_dm_wid = node_a
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(bob_root.as_str()))
            .expect("JIT anon DM weave on node_a")
            .weave_id;
        assert_eq!(
            node_a
                .weave_persona_status(jit_dm_wid.clone())
                .and_then(|s| s.owner)
                .map(|o| o.root_address),
            Some(jit_anon.root_address.clone())
        );

        // Select the JIT anon DM weave and unmask to Work via `link_local_persona_in_weave`
        let _ = node_a.select_weave_and_act_as(jit_dm_wid.clone());
        let link_out = node_a.link_local_persona_in_weave(jit_dm_wid.clone(), work.root_address.clone());
        assert!(link_out.ok, "link_local_persona_in_weave failed: {:?}", link_out.error_message);
        let post_link_status = node_a
            .weave_persona_status(jit_dm_wid)
            .expect("status after link");
        assert_eq!(
            post_link_status.owner.as_ref().map(|o| o.root_address.as_str()),
            Some(jit_anon.root_address.as_str()),
            "unmasking must keep weave's cryptographic owner unchanged"
        );
        assert!(
            post_link_status
                .linked_personas
                .iter()
                .any(|lp| lp.root_address == work.root_address),
            "linked_personas must include unmasked Work persona"
        );

        let mut bob_verified = false;
        for _ in 0..50 {
            if node_b
                .linked_identities()
                .iter()
                .any(|l| l.source_address == jit_anon.root_address && l.target_address == work.root_address)
            {
                bob_verified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            bob_verified,
            "Bob should verify deniable same_actor_as link between JIT anon and Work"
        );

        let _ = std::fs::remove_file(&hub_db);
        let _ = std::fs::remove_file(&db_a);
        let _ = std::fs::remove_file(&db_b);
    }

    #[test]
    fn repl_set_profile_and_rich_new_identity_publish_and_preserve_fields() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_a = std::env::temp_dir().join(format!("subverse_repl_prof_{unique_ns}.db"));
        let ks_a = Arc::new(Mutex::new(HashMap::new()));

        let (node, _phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_a,
            ks_a,
            "AliceDevice",
            "Alice",
            "Initial Bio",
        );

        // 1. Mint named persona "Work" with rich public profile fields & private shipping_address via REPL
        let create_out = node.eval_kcats(
            "workspace".to_string(),
            r#"[[name "Work"] [icon "💼"] [bio "Distributed systems"] [email "alice@work.example"] [phone "+1-555-0100"] [org "Acme"] [shipping_address "742 Evergreen Terrace"]] persona"#.to_string(),
        );
        assert!(
            create_out.ok,
            "rich new-identity failed: {:?}",
            create_out.error_message
        );
        let work = node.active_persona();
        assert_eq!(work.display_name, "Work");
        assert_eq!(work.avatar_glyph, "💼");
        assert!(!work.is_anonymous);
        assert_eq!(node.public_identity().bio, "Distributed systems");

        let work_profile_sid = {
            let keys = node.keys_snapshot();
            derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex)
        };
        assert!(
            kcats_db::open_shared_store(&node.db_path)
                .unwrap()
                .lock()
                .unwrap()
                .persona_has_stream(&work.root_address, &work_profile_sid)
                .unwrap(),
            "Work's profile_sid must be granted to persona_streams immediately"
        );

        let draft = node.active_persona_profile_draft();
        assert_eq!(draft.display_name, "Work");
        assert_eq!(draft.bio, "Distributed systems");
        assert_eq!(draft.private_shipping_address, "742 Evergreen Terrace");
        assert!(draft.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Email
                && f.value == "alice@work.example"
                && f.publish_public
        }));
        assert!(draft.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Phone
                && f.value == "+1-555-0100"
                && f.publish_public
        }));
        assert!(draft.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Organization && f.value == "Acme" && f.publish_public
        }));

        // Verify private shipping address NEVER leaks onto Work's public root or profile stream
        for sid in [&work.root_address, &work_profile_sid] {
            for item in read_stream_with_frontier(&node.db_path, sid).0 {
                let emitted = item.emit();
                assert!(
                    !emitted.contains("742 Evergreen Terrace"),
                    "private shipping_address must never appear on public stream {sid}: {emitted}"
                );
            }
        }

        // Verify EmailAddress node is queryable in Work's own GraphStore scope
        let email_q = node.eval_kcats(
            "workspace".to_string(),
            r#"[[e? EmailAddress]] [e?.address] graph-query 📏"#.to_string(),
        );
        assert!(email_q.ok, "email graph-query failed: {:?}", email_q.error_message);
        assert_eq!(node.stack_strip()[0].summary, "1");
        while !node.stack_strip().is_empty() {
            node.drop_slot(0);
        }

        // 2. Partial update via `set-profile` updates email & bio while preserving phone + org
        let patch_out = node.eval_kcats(
            "workspace".to_string(),
            r#"[[email "lead@work.example"] [bio "Principal engineer"]] set-profile"#.to_string(),
        );
        assert!(
            patch_out.ok,
            "set-profile partial update failed: {:?}",
            patch_out.error_message
        );
        assert_eq!(node.public_identity().bio, "Principal engineer");
        let draft2 = node.active_persona_profile_draft();
        assert_eq!(draft2.bio, "Principal engineer");
        assert!(draft2.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Email
                && f.value == "lead@work.example"
                && f.publish_public
        }));
        assert!(!draft2.fields.iter().any(|f| f.value == "alice@work.example"));
        assert!(draft2.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Phone
                && f.value == "+1-555-0100"
                && f.publish_public
        }));
        assert!(draft2.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Organization && f.value == "Acme" && f.publish_public
        }));

        // Verify the patch Snippet emitted on work_profile_sid did NOT rebroadcast PhoneNumber/Organization,
        // and that EmailAddress was updated in-place in view:{work_profile_sid} (still 1 live node).
        {
            let (raw_items, _) = read_stream_with_frontier(&node.db_path, &work_profile_sid);
            assert!(
                raw_items.len() >= 2,
                "expected initial + patch Snippet on {work_profile_sid}, got {}",
                raw_items.len()
            );
            let patch_code = extract_assoc_entries(raw_items.last().unwrap())
                .and_then(|e| e.get("code").and_then(item_as_str))
                .unwrap_or_default();
            assert!(
                patch_code.contains("lead@work.example") && patch_code.contains("Principal engineer"),
                "patch snippet missing updated fields: {patch_code}"
            );
            assert!(
                !patch_code.contains("PhoneNumber") && !patch_code.contains("Organization"),
                "patch snippet must not rebroadcast unchanged phone/org sub-nodes: {patch_code}"
            );
        }
        let email_q2 = node.eval_kcats(
            "workspace".to_string(),
            r#"[[e? EmailAddress]] [e?.address] graph-query 📏"#.to_string(),
        );
        assert!(email_q2.ok);
        assert_eq!(node.stack_strip()[0].summary, "1");
        while !node.stack_strip().is_empty() {
            node.drop_slot(0);
        }

        // 3. Clearing email via alias `update-profile` drops email while keeping phone + org
        let clear_out = node.eval_kcats(
            "workspace".to_string(),
            r#"[[email ""]] set-profile"#.to_string(),
        );
        assert!(
            clear_out.ok,
            "update-profile clear email failed: {:?}",
            clear_out.error_message
        );
        // Verify EmailAddress node was properly tombstoned in view:{work_profile_sid}
        let email_q3 = node.eval_kcats(
            "workspace".to_string(),
            r#"[[e? EmailAddress]] [e?.address] graph-query 📏"#.to_string(),
        );
        assert!(email_q3.ok);
        assert_eq!(
            node.stack_strip()[0].summary,
            "0",
            "cleared EmailAddress must be tombstoned in materialized view"
        );
        while !node.stack_strip().is_empty() {
            node.drop_slot(0);
        }
        let draft3 = node.active_persona_profile_draft();
        assert!(!draft3
            .fields
            .iter()
            .any(|f| f.kind == ProfileFieldKind::Email && !f.value.is_empty()));
        assert!(draft3.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Phone
                && f.value == "+1-555-0100"
                && f.publish_public
        }));
        assert!(draft3.fields.iter().any(|f| {
            f.kind == ProfileFieldKind::Organization && f.value == "Acme" && f.publish_public
        }));

        // 4. Reject `set-profile` while acting as an anonymous persona (never leak public identity!)
        let anon = node
            .create_anonymous_persona(None)
            .expect("create anonymous persona");
        let anon_out = node.eval_kcats(
            "workspace".to_string(),
            r#"[[bio "oops"]] set-profile [type] 🔍"#.to_string(),
        );
        assert!(anon_out.ok);
        assert_eq!(
            node.stack_strip()[0].summary,
            "Error",
            "set-profile must return Error when acting as an anonymous persona"
        );
        assert_eq!(
            stream_tree_size_in_store(&node.db_path, &anon.root_address),
            0,
            "rejected anonymous set-profile must keep lazy anon root unpublished"
        );

        let _ = std::fs::remove_file(&db_a);
    }

    #[test]
    fn node_pipe_tree_stream_discovery_reopen_and_pure_combinators() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_node_pipe_api_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Pipe API Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. `node` returns the self-describing nested capability pipe tree
        let keys_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [streams open] 🔍 pipe? node [personas list] 🔍 pipe? node [weaves new] 🔍 pipe? node [os open] 🔍 pipe? [4️⃣ 3️⃣ 2️⃣ 1️⃣] 🎒"#.to_string(),
        );
        assert!(keys_res.ok, "node tree lookup failed: {:?}", keys_res.error_message);
        assert_eq!(node.stack_strip()[0].summary, "4 items");
        node.drop_slot(0);

        // 2. Create a stream, drop the handle, discover it via `streams graph-query`, and reopen it to append!
        let create_res = node.eval_kcats(
            "workspace".to_string(),
            r#""Field Notes" stream 👥 stream-info [id] 🔍 🔀 [[type Note] [id "note_1"] [text "First entry"]] association 📮 🗑️"#.to_string(),
        );
        assert!(create_res.ok, "create stream failed: {:?}", create_res.error_message);
        let original_sid = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .expect("original stream id on stack");
        node.drop_slot(0);

        // Verify `streams graph-query` includes `stream_id` (no leading underscore) and reopening appends to the SAME stream.
        let reopen_res = node.eval_kcats(
            "workspace".to_string(),
            r#"streams graph-query [[s title] 🔍 "Field Notes" =] 🧲 ▶️ first [s] 🔍 👥 [stream_id] 🔍 🔀 stream 👥 stream-info [id] 🔍 🔀 [[type Note] [id "note_2"] [text "Second entry after reopen"]] association 📮 🗑️"#.to_string(),
        );
        assert!(reopen_res.ok, "discover + reopen stream failed: {:?}", reopen_res.error_message);
        let (reopened_sid, meta_sid) = {
            let g = node.inner.lock().unwrap();
            (
                g.env.stack.get(0).and_then(item_as_str).expect("reopened sid"),
                g.env.stack.get(1).and_then(item_as_str).expect("meta sid"),
            )
        };
        node.drop_slot(0);
        node.drop_slot(0);
        assert_eq!(meta_sid, original_sid, "StreamMeta from graph-query must include matching stream_id");
        assert_eq!(reopened_sid, original_sid, "reopening StreamMeta must open the exact same stream, not mint a new one");

        // Confirm there is still only ONE "Field Notes" stream and it contains both notes.
        let count_streams = node.eval_kcats(
            "workspace".to_string(),
            r#"streams graph-query [[s title] 🔍 "Field Notes" =] 🧲 ▶️ 📏"#.to_string(),
        );
        assert!(count_streams.ok, "count Field Notes streams failed: {:?}", count_streams.error_message);
        assert_eq!(node.stack_strip()[0].summary, "1", "reopening StreamMeta must not create duplicate streams");
        node.drop_slot(0);

        // Reopening a StreamMeta with an unknown stream_id must return an error instead of silently creating a new stream.
        let bogus_reopen = node.eval_kcats(
            "workspace".to_string(),
            r#"[[type StreamMeta] [title "Bogus"] [stream_id "not-in-keyring"]] association stream"#.to_string(),
        );
        assert!(bogus_reopen.ok, "bogus reopen eval failed unexpectedly: {:?}", bogus_reopen.error_message);
        let bogus_top = node.inner.lock().unwrap().env.stack.front().cloned().expect("error item on stack");
        assert!(
            !matches!(bogus_top, Item::StreamIn(_)),
            "reopening unknown StreamMeta must not mint a new StreamIn"
        );
        let bogus_entries = extract_assoc_entries(&bogus_top).expect("expected Error assoc on stack");
        assert_eq!(
            bogus_entries.get("type").and_then(item_as_str).as_deref(),
            Some("Error"),
            "expected type Error on node error assoc, got: {bogus_entries:?}"
        );
        node.drop_slot(0);

        // UI conversation send path (`serialize_for_conversation`) enriches a DB-returned StreamMeta into a shareable Stream cap.
        let fetch_meta = node.eval_kcats(
            "workspace".to_string(),
            r#"streams graph-query [[s title] 🔍 "Field Notes" =] 🧲 ▶️ first [s] 🔍"#.to_string(),
        );
        assert!(fetch_meta.ok, "fetch StreamMeta failed: {:?}", fetch_meta.error_message);
        let meta_item = node.inner.lock().unwrap().env.stack.front().cloned().expect("StreamMeta on stack");
        let active_root = node.inner.lock().unwrap().active_root_address.clone();
        let wire_cap = serialize_for_conversation(&node.db_path, Some(&active_root), meta_item)
            .expect("serialize_for_conversation on StreamMeta");
        let cap_entries = extract_assoc_entries(&wire_cap).expect("serialized StreamMeta must be an Assoc");
        assert_eq!(cap_entries.get("type").and_then(item_as_str).as_deref(), Some("Stream"));
        assert_eq!(
            cap_entries.get("id").and_then(crate::mapper::resolve_stream_id_field).as_deref(),
            Some(original_sid.as_str())
        );
        assert!(cap_entries.contains_key("pubkey"), "enriched Stream cap must include pubkey");
        assert!(cap_entries.contains_key("key"), "enriched Stream cap must include key");
        node.drop_slot(0);

        let query_notes = node.eval_kcats(
            "workspace".to_string(),
            r#"[[n? Note]] [n?] graph-query 📏"#.to_string(),
        );
        assert!(query_notes.ok, "query reopened notes failed: {:?}", query_notes.error_message);
        assert_eq!(node.stack_strip()[0].summary, "2");
        node.drop_slot(0);

        // 3. Streaming collection pipes compose directly with `liberator` / `collect`
        let list_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves list] 🔍 🔳 ask liberator collect •🗑️ 📏"#.to_string(),
        );
        assert!(list_res.ok, "weaves/list streaming pipe failed: {:?}", list_res.error_message);
        node.drop_slot(0);

        // 4. Pure `respond-to` and `cite` work without any Rust axiom
        let rel_res = node.eval_kcats(
            "workspace".to_string(),
            r#"[[type Document] [id "doc_1"] [title "Paper"]] association "Great read!" respond-to [responds_to target_id] 🔍"#.to_string(),
        );
        assert!(rel_res.ok, "pure respond-to failed: {:?}", rel_res.error_message);
        assert_eq!(node.stack_strip()[0].summary, "\"doc_1\"");
        node.drop_slot(0);

        let cite_res = node.eval_kcats(
            "workspace".to_string(),
            r#"[[type Document] [id "doc_2"] [title "Reply"]] association [[type Document] [id "doc_1"] [title "Paper"]] association cite [citations] 🔍 first [target_id] 🔍"#.to_string(),
        );
        assert!(cite_res.ok, "pure cite failed: {:?}", cite_res.error_message);
        assert_eq!(node.stack_strip()[0].summary, "\"doc_1\"");
        node.drop_slot(0);

        // 5. Legacy imperative axioms and synonym aliases are completely gone
        for removed in [
            "new-stream",
            "new-weave",
            "view-stream",
            "edit-profile",
            "update-profile",
            "open-book",
            "open-external",
            "book-open",
            "images",
            "send-to",
            "local-peer",
            "my-dh",
            "vault",
            "weaves-db",
            "pump-unique",
        ] {
            let res = node.eval_kcats("workspace".to_string(), removed.to_string());
            assert!(
                !res.ok,
                "removed word/alias `{removed}` should not be defined"
            );
        }

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn vault_custom_and_followed_streams_plus_auto_key_unlock() {
        let unique_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_vault_keys_{unique_ns}.db"));
        let db_recover = std::env::temp_dir().join(format!("subverse_vault_keys_rec_{unique_ns}.db"));
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(&db_recover);

        let cache_dir = directories::ProjectDirs::from("", "", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Vault Keys Tester".to_string(),
            Arc::new(MockHost),
        );
        let keys = node.keys_snapshot();
        let vault_sid = keys.vault_cap.stream_id.clone();

        // 1. Creating a custom stream persists a `VaultCustomStream` record into the encrypted vault.
        let create_res = node.eval_kcats(
            "workspace".to_string(),
            r#""Secret Diary" stream 👥 stream-info [id] 🔍 🔀 [[type Note] [id "d1"] [text "Dear diary"]] association 📮 🗑️"#.to_string(),
        );
        assert!(create_res.ok, "create custom stream failed: {:?}", create_res.error_message);
        let diary_sid = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .expect("diary sid on stack");
        node.drop_slot(0);

        let (vault_items, _) = read_stream_with_frontier(&db_path, &vault_sid);
        let custom_rec = vault_items
            .iter()
            .find(|it| {
                extract_assoc_entries(it).is_some_and(|e| {
                    e.get("type").and_then(item_as_str).as_deref() == Some("VaultCustomStream")
                        && e.get("stream_id").and_then(item_as_str).as_deref()
                            == Some(diary_sid.as_str())
                })
            })
            .cloned()
            .expect("VaultCustomStream record must be persisted in vault");

        // Recovering `VaultCustomStream` on a fresh DB restores keyring + delegated script keyring + persona grant!
        let rec_spec = apply_vault_custom_stream_item(
            &db_recover,
            Some(&keys),
            &keys.root_address,
            &custom_rec,
        )
        .expect("apply_vault_custom_stream_item should return follow spec");
        {
            let shared_rec = kcats_db::open_shared_store(&db_recover).unwrap();
            let store_rec = shared_rec.lock().unwrap();
            let kr_rec = store_rec
                .get_keyring(&diary_sid)
                .unwrap()
                .expect("recovered custom stream must have keyring entry");
            assert!(kr_rec.stream_key.is_some(), "recovered custom stream must have stream_key");
            assert!(
                kr_rec.signer_prog.is_some() || kr_rec.signing_secret.is_some(),
                "recovered custom stream must be writable on new device"
            );
        }
        let rec_entries = extract_assoc_entries(&rec_spec).unwrap();
        assert_eq!(
            rec_entries.get("id").and_then(item_as_str).as_deref(),
            Some(diary_sid.as_str())
        );

        // 2. Build an encrypted third-party stream `S` and export one sealed chunk (ciphertext).
        let (s_sk, s_pk) = signing_keypair_from_seed(&[42u8; 32]);
        let s_secret = [77u8; 32];
        let (s_sid, s_key) = derive_stream_capability(&s_secret);
        let s_id_bytes = kcats_db::decode_stream_id_32(&s_sid).unwrap();
        let src_db = std::env::temp_dir().join(format!("subverse_vault_keys_src_{unique_ns}.db"));
        let _ = std::fs::remove_file(&src_db);
        let (head, chunk) = {
            let mut src = graph_store::GraphStore::open(&src_db).unwrap();
            src.ensure_stream(&s_sid, &s_pk, "stream", true).unwrap();
            src.put_keyring(&s_sid, Some(&s_sk), Some(&s_key), Some(&s_secret))
                .unwrap();
            let post_item = assoc::Association::derive_iter([
                (fit!("type"), fit!("Note")),
                (fit!("id"), fit!("secret_post_1")),
                (fit!("text"), "Unlocked from opaque_chunks!".to_string().fit()),
            ])
            .fit();
            kcats_db::append_kcats_item_to_stream(&mut src, &s_sid, &post_item, 1).unwrap();
            let head = src.seal_chunk_with_keyring(&s_sid, 1).unwrap().unwrap();
            let chunk = src.reconstruct_chunk(&s_sid, 0, Some(&s_key)).unwrap();
            (head, chunk)
        };

        // 3. Out-of-band follow (key NOT in any synced node) MUST store `key` in `VaultFollowedStream`.
        let s_cap_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Stream")),
            (fit!("id"), s_id_bytes.to_vec().fit()),
            (fit!("pubkey"), s_pk.to_vec().fit()),
            (fit!("key"), s_key.to_vec().fit()),
            (fit!("encrypted"), true.fit()),
        ])
        .fit();
        let oob_follow = build_vault_followed_stream_item(
            &db_path,
            &vault_sid,
            &s_cap_item,
            &keys.root_address,
        )
        .expect("oob VaultFollowedStream");
        let oob_e = extract_assoc_entries(&oob_follow).unwrap();
        assert!(
            oob_e.contains_key("key"),
            "out-of-band follow must persist key in vault"
        );

        // 4. Simulate lock-before-key: ingest `S` blindly (keyless) into `opaque_chunks` on `node`.
        {
            let shared = kcats_db::open_shared_store(&db_path).unwrap();
            let mut store = shared.lock().unwrap();
            store.ensure_stream(&s_sid, &s_pk, "opaque", true).unwrap();
            store.verify_and_accept_head(&head, None).unwrap();
            store.ingest_verified_chunk(&chunk, None).unwrap();
            assert_eq!(
                kcats_db::read_stream_items_from_store(&store, &s_sid).len(),
                0,
                "blind opaque stream must have 0 readable items before key arrives"
            );
        }

        // 5. Now ingest a DM-like message containing `s_cap_item` into Persona A's stream (`diary_sid`).
        //    Wait for the live key-indexer commit watcher to auto-unlock `opaque_chunks`!
        let dm_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("Message")),
            (fit!("id"), fit!("dm_share_s")),
            (fit!("content"), s_cap_item.clone()),
        ])
        .fit();
        {
            let shared = kcats_db::open_shared_store(&db_path).unwrap();
            let mut store = shared.lock().unwrap();
            kcats_db::append_kcats_item_to_stream(&mut store, &diary_sid, &dm_msg, 2).unwrap();
        }

        let mut unlocked_items = Vec::new();
        for _ in 0..40 {
            let (items, _) = read_stream_with_frontier(&db_path, &s_sid);
            if !items.is_empty() {
                unlocked_items = items;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(
            unlocked_items.len(),
            1,
            "key-indexer watcher must auto-unlock opaque_chunks when key arrives in synced stream"
        );

        // 6. Now that `s_cap_item` lives in a synced stream (`diary_sid`), `build_vault_followed_stream_item`
        //    must OMIT `key` (zero key duplication!).
        let dm_follow = build_vault_followed_stream_item(
            &db_path,
            &vault_sid,
            &s_cap_item,
            &keys.root_address,
        )
        .expect("dm-backed VaultFollowedStream");
        let dm_e = extract_assoc_entries(&dm_follow).unwrap();
        assert!(
            !dm_e.contains_key("key"),
            "follow of DM-backed stream must omit key from vault to avoid duplication"
        );

        // 7. Re-running key indexer is an O(1) no-op (0 promoted chunks).
        let (_, promoted_again) = index_stream_keys_from_commits_since(&db_path, 0);
        assert_eq!(promoted_again, 0, "already-indexed key must be an O(1) no-op");

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(&db_recover);
        let _ = std::fs::remove_file(&src_db);
    }

    #[test]
    fn f2f_blind_backup_offer_accept_and_half_life_decay() {
        let unique_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cache_dir = directories::ProjectDirs::from("", "", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let db_alice = std::env::temp_dir().join(format!("subverse_backup_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_backup_bob_{unique_ns}.db"));
        let _ = std::fs::remove_file(&db_alice);
        let _ = std::fs::remove_file(&db_bob);

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice Backup Requester".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob Backup Provider".to_string(),
            Arc::new(MockHost),
        );

        // Connect Bob directly to Alice's listen address so P2P sync runs over loopback
        let alice_addr = extract_assoc_entries(&alice.inner.lock().unwrap().peer_assoc)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            });
        if let Some(addr) = alice_addr {
            let bob_peer = bob.inner.lock().unwrap().peer_assoc.clone();
            let _ = block_on_tokio(
                kcats_p2p::peer_connect(bob_peer, addr.fit()).into_future(),
            );
        }

        // 1. Alice creates a custom stream and writes an entry into it.
        let cr = alice.eval_kcats(
            "workspace".to_string(),
            r#""My Journal" stream 👥 stream-info [id] 🔍 🔀 [[type Note] [id "j1"] [text "Top secret journal"]] association 📮 🗑️"#.to_string(),
        );
        assert!(cr.ok, "Alice create journal failed: {:?}", cr.error_message);
        let journal_sid = alice
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .expect("journal sid");
        alice.drop_slot(0);

        // 2. Alice generates a BackupOffer via `backup-offer`
        let offer_res = alice.eval_kcats("workspace".to_string(), "backup-offer".to_string());
        assert!(offer_res.ok, "Alice backup-offer failed: {:?}", offer_res.error_message);
        let offer_item = alice
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .expect("BackupOffer on Alice's stack");
        let offer_e = extract_assoc_entries(&offer_item).expect("BackupOffer must be Assoc");
        assert_eq!(
            offer_e.get("type").and_then(item_as_str).as_deref(),
            Some("BackupOffer")
        );
        assert_eq!(
            offer_e.get("payment_method").and_then(item_as_str).as_deref(),
            Some("gift")
        );

        // Verify Alice's backup_manifest targets are strictly KEYLESS and include `journal_sid`
        let manifest_cap = StreamReadCap::from_item(offer_e.get("manifest_stream").unwrap())
            .expect("valid manifest_stream cap");
        let (m_items, _) = read_stream_with_frontier(&db_alice, &manifest_cap.stream_id);
        assert!(!m_items.is_empty(), "backup_manifest must contain BackupTargets");
        let mut saw_journal = false;
        for it in &m_items {
            let te = extract_assoc_entries(it).unwrap();
            assert!(!te.contains_key("key"), "BackupTarget must NEVER contain a decryption key!");
            if te.get("stream_id").and_then(item_as_str).as_deref() == Some(journal_sid.as_str()) {
                saw_journal = true;
            }
        }
        assert!(saw_journal, "backup_manifest must include Alice's custom journal stream");

        // 3. Push Alice's BackupOffer onto Bob's stack and have Bob accept with a 10 MB quota!
        bob.inner.lock().unwrap().env.stack.push_front(offer_item);
        let acc_res = bob.eval_kcats(
            "workspace".to_string(),
            "[quota_mb] 10 assign backup-accept".to_string(),
        );
        assert!(acc_res.ok, "Bob backup-accept failed: {:?}", acc_res.error_message);
        let status_item = bob
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .expect("BackupStatus on Bob's stack");
        let status_e = extract_assoc_entries(&status_item).expect("BackupStatus must be Assoc");
        assert_eq!(
            status_e.get("type").and_then(item_as_str).as_deref(),
            Some("BackupStatus")
        );
        let pinned_streams = match status_e.get("pinned_streams") {
            Some(Item::Int(n)) => *n,
            _ => 0,
        };
        assert!(
            pinned_streams >= 2,
            "Bob must have pinned Alice's core streams (got {pinned_streams})"
        );

        // Verify Bob has ZERO decrypted nodes for Alice's encrypted journal (blind backup!)
        let (bob_journal_nodes, _) = read_stream_with_frontier(&db_bob, &journal_sid);
        assert_eq!(
            bob_journal_nodes.len(),
            0,
            "Bob must NOT be able to decrypt Alice's journal"
        );

        // 4. Verify half-life decay scoring: core > warm long-hl > old short-hl
        let now_ms = 1_800_000_000_000i64;
        let core_score = backup_decay_score("core", 86400, now_ms - 86_400_000 * 365, now_ms);
        let long_hl_score = backup_decay_score("data", 31_536_000, now_ms - 86_400_000 * 10, now_ms);
        let short_hl_score = backup_decay_score("data", 864_000, now_ms - 86_400_000 * 10, now_ms);
        assert!(core_score.is_infinite());
        assert!(long_hl_score > short_hl_score);

        // 5. Verify `follow` with `[intro_policy "auto"]` + launching the ocap Backup Service weave
        let alice_root = alice.keys_snapshot().root_address;
        let follow_admin = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"[[type SubverseIdentity] [address "{alice_root}"] [name "Admin"] [intro_policy "auto"]] association follow 🗑️"#
            ),
        );
        assert!(
            follow_admin.ok,
            "Bob follow admin with intro_policy auto failed: {:?}",
            follow_admin.error_message
        );
        let launch_weave = bob.eval_kcats(
            "workspace".to_string(),
            r#"node [backup accept] 🔍
               [[title "Backup Service"]
                [icon "🗄️"]
                [outputs [1️⃣]]
                [program [[outputs] 🔍 first
                          [[[m? Message]] [[msg m?]]] trusted graph-watch
                          [📤]
                          [👥 [[msg content type] 🔍 [BackupOffer "BackupOffer"] 🔀 contains?] [🗑️ 🔳] 🩹 ▶️
                           [🗑️ [msg content] 🔍 [quota_free_pct] 5.0 assign 🔀 [📮] 🪄]
                           [🗑️ 🗑️]
                           ↔️]
                          ⏳ ▶️ 🗑️ 🗑️]]] 🎒 association weave"#
                .to_string(),
        );
        assert!(
            launch_weave.ok,
            "Launching ocap Backup Service weave failed: {:?}",
            launch_weave.error_message
        );
        assert!(
            bob.weaves().iter().any(|w| w.title == "Backup Service"),
            "Backup Service weave must be running"
        );

        let _ = std::fs::remove_file(&db_alice);
        let _ = std::fs::remove_file(&db_bob);
    }

    #[test]
    fn backup_health_materialized_weave_replaces_old_status_per_device() {
        let unique_ns = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cache_dir = directories::ProjectDirs::from("", "", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let db = std::env::temp_dir().join(format!("subverse_backup_health_mat_{unique_ns}.db"));
        let _ = std::fs::remove_file(&db);

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db.to_string_lossy().to_string(),
            "AliceDesktop".to_string(),
            Arc::new(MockHost),
        );

        // Enable the `backup_health` starter weave
        let enable = alice.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves enable-battery] 🔍 "backup_health" ask 📤 •🗑️ 🗑️"#.to_string(),
        );
        assert!(enable.ok, "enable backup_health failed: {:?}", enable.error_message);
        assert!(
            alice.weaves().iter().any(|w| w.weave_id == "battery_backup_health"),
            "battery_backup_health weave must be running"
        );

        // Create a local stream to write simulated BackupStatus DM messages into
        let mk_stream = alice.eval_kcats(
            "workspace".to_string(),
            r#"[[title "Simulated DM"]] association stream"#.to_string(),
        );
        assert!(mk_stream.ok, "mk_stream failed: {:?}", mk_stream.error_message);

        // Emit BackupStatus messages both without and with `replace_key` (as emitted by
        // `reconcile_backup_acceptance_async`) to ensure they coalesce into a single card per device.
        let write_status =
            |node_id: &str, manifest: &str, dev: &str, stored: i64, ts_ms: i64, with_rk: bool| {
                let rk_field = if with_rk {
                    format!(r#"[replace_key "backup_status_{manifest}"]"#)
                } else {
                    String::new()
                };
                let code = format!(
                    r#"👥 [[id "{node_id}"]
                           [type Message]
                           [content [[type BackupStatus]
                                     [id "backup_status_{manifest}"]
                                     {rk_field}
                                     [provider_root "prov_bob"]
                                     [manifest_stream_id "{manifest}"]
                                     [device_name "{dev}"]
                                     [pinned_streams 3]
                                     [stored_bytes {stored}]
                                     [quota_bytes 1000000]
                                     [evicted_streams 0]
                                     [stream_heads []]
                                     [updated_at_ms {ts_ms}]]]]
                       association 📮 🗑️"#
                );
                let res = alice.eval_kcats("workspace".to_string(), code);
                assert!(res.ok, "write_status {node_id} failed: {:?}", res.error_message);
            };

        // Malformed BackupStatus missing `manifest_stream_id` is skipped cleanly without EOF.
        let malformed_res = alice.eval_kcats(
            "workspace".to_string(),
            r#"👥 [[id "m_st_malformed"]
                   [type Message]
                   [content [[type BackupStatus]
                             [id "backup_status_missing"]
                             [provider_root "prov_bob"]
                             [pinned_streams 5]
                             [stored_bytes 512]
                             [quota_bytes 1000000]
                             [evicted_streams 0]
                             [stream_heads []]
                             [updated_at_ms 500]]]]
               association 📮 🗑️"#
                .to_string(),
        );
        assert!(malformed_res.ok, "malformed status write failed: {:?}", malformed_res.error_message);

        write_status("m_st_1", "man_desktop", "AliceDesktop", 1024, 1000, false);
        write_status("m_st_2", "man_desktop", "AliceDesktop", 4096, 2000, true);
        write_status("m_st_3", "man_phone", "AlicePhone", 2048, 2500, true);

        let mut ok = false;
        for _ in 0..80 {
            let items = alice.weave_items("battery_backup_health".to_string());
            if items.len() == 2 {
                let inner = alice.inner.lock().unwrap();
                let desktop_ok = inner.weaves["battery_backup_health"]
                    .items
                    .iter()
                    .find(|r| r.id == "backup_health_prov_bob_man_desktop")
                    .and_then(|r| extract_assoc_entries(&r.item))
                    .is_some_and(|e| e.get("stored_bytes") == Some(&Item::Int(4096)));
                let phone_ok = inner.weaves["battery_backup_health"]
                    .items
                    .iter()
                    .any(|r| r.id == "backup_health_prov_bob_man_phone");
                drop(inner);
                if desktop_ok && phone_ok {
                    ok = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let final_items = alice.weave_items("battery_backup_health".to_string());
        assert!(
            ok && final_items.len() == 2,
            "Expected exactly 2 materialized BackupHealth cards (old Desktop status replaced in place); got {} items: {:?}",
            final_items.len(),
            final_items.iter().map(|i| &i.id).collect::<Vec<_>>()
        );
        // Verify Desktop card has the latest stored_bytes (4096, not 1024)
        let inner = alice.inner.lock().unwrap();
        let desktop_rec = inner.weaves["battery_backup_health"]
            .items
            .iter()
            .find(|r| r.id == "backup_health_prov_bob_man_desktop")
            .expect("desktop card");
        let entries = extract_assoc_entries(&desktop_rec.item).unwrap();
        assert_eq!(entries.get("stored_bytes"), Some(&Item::Int(4096)));
        assert_eq!(
            entries.get("device_name").and_then(item_as_str).as_deref(),
            Some("AliceDesktop")
        );
        drop(inner);

        let _ = std::fs::remove_file(&db);
    }

    #[test]
    fn sibling_device_photos_weave_syncs_image_blob_stream() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_photo_hub_{unique_ns}.db"));
        let db_desktop = std::env::temp_dir().join(format!("subverse_photo_desktop_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_photo_phone_{unique_ns}.db"));

        let ks_desktop = Arc::new(Mutex::new(HashMap::new()));
        let ks_phone = Arc::new(Mutex::new(HashMap::new()));

        let (desktop, _phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_desktop,
            Arc::clone(&ks_desktop),
            "Alice Desktop",
            "Alice",
            "Desktop bio",
        );
        let phone = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_phone),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(desktop.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr.clone()).ok);

        // Pair Phone with Desktop
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            phone.start_pair_new_device()
        else {
            panic!("expected phone WaitingForExistingDevice");
        };
        let scan_res = desktop.submit_scanned_pair_qr(qr_payload);
        assert!(scan_res.ok, "submit_scanned_pair_qr failed: {:?}", scan_res.error_message);

        let mut desktop_sess = None;
        for _ in 0..50 {
            if let PairDeviceStage::Confirming {
                session_id,
                is_authorizer: true,
                ..
            } = desktop.device_pair_status()
            {
                desktop_sess = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let d_sid = desktop_sess.expect("Desktop Confirming");
        assert!(desktop.confirm_device_pairing(d_sid).ok);

        let mut phone_paired = false;
        for _ in 0..60 {
            if matches!(phone.device_pair_status(), PairDeviceStage::Completed { .. })
                && phone.onboarding_status().stage == OnboardingStage::Ready
            {
                phone_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(phone_paired, "Phone failed to complete pairing");

        // Ensure Photos starter battery weave is running on Phone
        if !phone.weaves().iter().any(|w| w.weave_id == "battery_photos") {
            let bat = phone.enable_battery_weave("photos".to_string());
            assert!(bat.ok, "enable_battery_weave(photos) failed: {:?}", bat.error_message);
        }

        // Desktop ingests a photo into its personal media library (Photos weave)
        let png_bytes = make_gradient_png(24, 24, 20, 120, 210);
        let ing = desktop.ingest_shared_image(
            "sunset.png".to_string(),
            "image/png".to_string(),
            24,
            24,
            png_bytes.clone(),
        );
        assert!(ing.ok, "ingest_shared_image failed: {:?}", ing.error_message);

        // Phone's Photos weave must receive the Image AND sync its encrypted Blob substream!
        let mut synced_bytes: Option<Vec<u8>> = None;
        for _ in 0..60 {
            let items = phone.weave_items("battery_photos".to_string());
            for item in &items {
                let t = &item.content;
                for node in &t.nodes {
                    if let UiKind::Image {
                        preview_bytes: Some(ref b),
                        ..
                    } = node.kind
                    {
                        synced_bytes = Some(b.clone());
                        break;
                    }
                }
                if synced_bytes.is_some() {
                    break;
                }
            }
            if synced_bytes.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(
            synced_bytes.as_deref(),
            Some(png_bytes.as_slice()),
            "Phone's Photos weave should sync the sibling's encrypted image blob stream instead of stalling on 'Syncing image stream…'"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_desktop, &db_phone] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn generic_recursive_substreams_cycle_guard_out_of_band_key_and_dht_discovery() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_rec_hub_{unique_ns}.db"));
        let db_alice = std::env::temp_dir().join(format!("subverse_rec_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_rec_bob_{unique_ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice Rec".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob Rec".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        introduce_via_qr(&alice, &bob, "Bob", "Alice", true);

        let alice_root = alice.public_identity().address;
        let bob_root = bob.public_identity().address;
        let bob_wid = format!("peer:{}", &bob_root[..16.min(bob_root.len())]);
        let alice_wid = format!("peer:{}", &alice_root[..16.min(alice_root.len())]);

        let alice_peer = alice.inner.lock().unwrap().peer_assoc.clone();

        // 1. Build cyclic streams A <-> B where B also embeds an Image whose blob is in C.
        let png_bytes = make_gradient_png(20, 20, 40, 180, 90);
        let img_c = build_image_and_blob_stream(
            &alice_peer,
            None,
            "cycle_pic.png",
            "Cycle Pic",
            "Alice Rec",
            None,
            "image/png",
            20,
            20,
            true,
            png_bytes.clone(),
        )
        .expect("build image C");
        let img_c_entries = extract_assoc_entries(&img_c).unwrap();
        let c_sid = img_c_entries
            .get("blob_stream_id")
            .and_then(mapper::resolve_stream_id_field)
            .expect("c_sid");

        let (pipe_a, sid_a, pk_a, key_a_opt) =
            create_populated_stream(&alice_peer, true, &[]).expect("create stream A");
        let key_a = key_a_opt.expect("stream A key");
        let cap_a: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Stream")),
            (fit!("id"), kcats_db::decode_stream_id_32(&sid_a).unwrap().to_vec().fit()),
            (fit!("pubkey"), pk_a.fit()),
            (fit!("key"), key_a.fit()),
            (fit!("encrypted"), true.fit()),
        ])
        .fit();

        let (pipe_b, sid_b, pk_b, key_b_opt) =
            create_populated_stream(&alice_peer, true, &[]).expect("create stream B");
        let key_b = key_b_opt.expect("stream B key");
        let cap_b = assoc::Association::derive_iter([
            (fit!("type"), fit!("Stream")),
            (fit!("id"), kcats_db::decode_stream_id_32(&sid_b).unwrap().to_vec().fit()),
            (fit!("pubkey"), pk_b.fit()),
            (fit!("key"), key_b.fit()),
            (fit!("encrypted"), true.fit()),
        ])
        .fit();

        // A references B; B references A (cycle!) + img_c (blob substream C)
        let note_a = assoc::Association::derive_iter([
            (fit!("type"), fit!("Note")),
            (fit!("id"), fit!("rec_note_a")),
            (fit!("content"), cap_b),
        ])
        .fit();
        let note_b_cycle = assoc::Association::derive_iter([
            (fit!("type"), fit!("Note")),
            (fit!("id"), fit!("rec_note_b_cycle")),
            (fit!("content"), cap_a.clone()),
        ])
        .fit();
        let note_b_img = assoc::Association::derive_iter([
            (fit!("type"), fit!("Note")),
            (fit!("id"), fit!("rec_note_b_img")),
            (fit!("content"), img_c),
        ])
        .fit();
        let Item::StreamIn(sin_a) = pipe_a else { panic!("StreamIn A"); };
        let Item::StreamIn(sin_b) = pipe_b else { panic!("StreamIn B"); };
        block_on_tokio(sin_a.put(note_a).into_future()).expect("put A");
        block_on_tokio(sin_b.put(note_b_cycle).into_future()).expect("put B cycle");
        block_on_tokio(sin_b.put(note_b_img).into_future()).expect("put B img");

        // Alice sends capability A to Bob in DM
        {
            let mut g = alice.inner.lock().unwrap();
            g.env.stack.push_front(cap_a);
        }
        let send_a = alice.send_stack_slot_to_weave(0, bob_wid.clone());
        assert!(send_a.ok, "send cap_a failed: {:?}", send_a.error_message);

        // Bob must automatically follow & sync A -> B -> C without looping on B -> A
        let mut resolved_c: Option<Vec<u8>> = None;
        for _ in 0..80 {
            let (b_items, b_front) = read_stream_with_frontier(&db_bob, &sid_b);
            if b_front > 0 && !b_items.is_empty() {
                if let Some(bytes) = mapper::resolve_blob_bytes(&db_bob, &img_c_entries) {
                    resolved_c = Some(bytes);
                    break;
                }
                // Check via local DB without inline key (only c_sid in store)
                let (c_items, _) = read_stream_with_frontier(&db_bob, &c_sid);
                if let Some(first) = c_items.first() {
                    if let Some(be) = extract_assoc_entries(first) {
                        if let Some(bytes) = be.get("data").and_then(mapper::resolve_bytes_field) {
                            resolved_c = Some(bytes);
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(
            resolved_c.as_deref(),
            Some(png_bytes.as_slice()),
            "Bob must recursively follow A -> B -> C while safely guarding the B -> A cycle"
        );
        {
            let shared_bob = kcats_db::open_shared_store(&db_bob).unwrap();
            let store_bob = shared_bob.lock().unwrap();
            let followed = store_bob.list_followed_streams().unwrap();
            assert!(
                followed.iter().any(|(sid, share)| sid == &c_sid && *share),
                "auto-followed substream C must persist followed=1, follow_share=1"
            );
            store_bob.set_stream_followed(&c_sid, true, false).unwrap();
        }
        let mut heal_state = SubstreamTrackerState::default();
        let heal_scan = scan_commits_for_keys_and_substreams(&db_bob, &mut heal_state);
        assert!(
            heal_scan.follow_specs.iter().any(|(sid, spec)| {
                sid == &c_sid
                    && extract_assoc_entries(spec)
                        .and_then(|e| e.get("share").map(mapper::item_as_bool))
                        == Some(true)
            }),
            "pre-existing follow_share=0 substream must be upgraded to [share ✅] on startup scan"
        );
        for (_sid, spec) in heal_scan.follow_specs {
            let bob_peer = bob.inner.lock().unwrap().peer_assoc.clone();
            block_on_tokio(kcats_p2p::stream_follow(bob_peer, spec).into_future()).unwrap();
        }

        // 2. Keyless substream + key arriving later from another stream
        let png_secret = make_gradient_png(16, 16, 200, 50, 140);
        let img_secret = build_image_and_blob_stream(
            &alice_peer,
            None,
            "locked.png",
            "Locked Pic",
            "Alice Rec",
            None,
            "image/png",
            16,
            16,
            true,
            png_secret.clone(),
        )
        .expect("build locked image");
        let img_sec_e = extract_assoc_entries(&img_secret).unwrap();
        let c2_sid = img_sec_e
            .get("blob_stream_id")
            .and_then(mapper::resolve_stream_id_field)
            .expect("c2_sid");
        let c2_pk = img_sec_e
            .get("blob_pubkey")
            .and_then(mapper::resolve_bytes_field)
            .expect("c2_pk");
        let c2_key = img_sec_e
            .get("blob_key")
            .and_then(mapper::resolve_bytes_32_field)
            .expect("c2_key");

        // Strip blob_key and set reshare?: false so Bob receives keyless Image first
        let mut stripped_pairs: Vec<(assoc::KeyItem, Item)> = img_sec_e
            .into_iter()
            .filter(|(k, _)| k != "blob_key" && k != "reshare?")
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        stripped_pairs.push((fit!("reshare?"), false.fit()));
        let img_stripped = assoc::Association::derive_iter(stripped_pairs).fit();

        {
            let mut g = alice.inner.lock().unwrap();
            g.env.stack.push_front(img_stripped);
        }
        assert!(alice.send_stack_slot_to_weave(0, bob_wid.clone()).ok);

        // Wait until Bob buffers opaque_chunks for c2_sid and UI reports key withheld (reshare_allowed == false)
        let mut saw_keyless_ui_and_opaque = false;
        for _ in 0..60 {
            let opaque_ts = stream_tree_size_in_store(&db_bob, &c2_sid);
            let items = bob.weave_items(alice_wid.clone());
            let ui_locked = items.iter().any(|it| {
                it.content.nodes.iter().any(|n| {
                    matches!(
                        &n.kind,
                        UiKind::Image {
                            stream_id,
                            reshare_allowed: false,
                            preview_bytes: None,
                            ..
                        } if stream_id == &c2_sid
                    )
                })
            });
            if opaque_ts > 0 && ui_locked {
                saw_keyless_ui_and_opaque = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            saw_keyless_ui_and_opaque,
            "Bob should auto-follow keyless substream into opaque_chunks and render reshare_allowed=false"
        );

        // Now deliver the decryption key via a separate stream capability in DM
        let c2_cap = assoc::Association::derive_iter([
            (fit!("type"), fit!("Stream")),
            (fit!("id"), kcats_db::decode_stream_id_32(&c2_sid).unwrap().to_vec().fit()),
            (fit!("pubkey"), c2_pk.to_vec().fit()),
            (fit!("key"), c2_key.to_vec().fit()),
            (fit!("encrypted"), true.fit()),
        ])
        .fit();
        {
            let mut g = alice.inner.lock().unwrap();
            g.env.stack.push_front(c2_cap);
        }
        assert!(alice.send_stack_slot_to_weave(0, bob_wid).ok);

        // Bob's commit watcher must unlock opaque_chunks and refresh the Image card in the DM weave!
        let mut unlocked_bytes: Option<Vec<u8>> = None;
        for _ in 0..60 {
            let items = bob.weave_items(alice_wid.clone());
            for it in &items {
                for n in &it.content.nodes {
                    if let UiKind::Image {
                        ref stream_id,
                        preview_bytes: Some(ref b),
                        ..
                    } = n.kind
                    {
                        if stream_id == &c2_sid {
                            unlocked_bytes = Some(b.clone());
                            break;
                        }
                    }
                }
                if unlocked_bytes.is_some() {
                    break;
                }
            }
            if unlocked_bytes.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(
            unlocked_bytes.as_deref(),
            Some(png_secret.as_slice()),
            "Bob should auto-unlock opaque_chunks and render the Image when its key arrives via another stream"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_alice, &db_bob] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn contextual_schema_modules_type_oracle_and_suggest_boosts() {
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cache_dir = directories::ProjectDirs::from("", "", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = std::env::temp_dir().join(format!("subverse_ctx_schemas_{ns}"));
        let _ = std::fs::create_dir_all(&schemas_dir);
        for name in ["core.json", "subverse_public.json", "subverse_backup.json"] {
            std::fs::copy(
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas").join(name),
                schemas_dir.join(name),
            )
            .expect("copy core schema");
        }

        let shoe_code = r#"[[catalog [[spec [🔳 [list]]]
                                    [doc "List available shoes."]
                                    [definition [[[type Shoe] [sku "air-9"] [size 9] [price_cents 12000]] association 🎁
                                                 [[type Shoe] [sku "boot-10"] [size 10] [price_cents 15000]] association 📮]]]]
                           [available-sizes [[spec [[[list shoes]] [list]]]
                                             [doc "List available shoe sizes from a Shoe catalog list."]
                                             [definition [[[size] 🔍] 🚜 ▶️]]]]
                           [by-size [[spec [[[integer sz] [list shoes]] [list]]]
                                     [doc "Filter shoes matching integer size."]
                                     [definition [[[size] 🔍 1️⃣ =] 🎒 🧲 ▶️]]]]
                           [shoe-price [[spec [[[Product item]] [integer]]]
                                        [doc "Read Product price in cents."]
                                        [definition [[price_cents] 🔍]]]]
                           [prepare-order [[spec [[[Shoe shoe]] [Order]]]
                                           [doc "Build a Shoe Order association from a selected Shoe."]
                                           [definition [👥 [sku] 🔍 🔀 [size] 🔍 [[type Order] [shoe_id 2️⃣] [size 1️⃣]] 🎒 association]]]]
                           [order-summary [[spec [[[Order order]] [string]]]
                                           [doc "Summarize a Shoe Shop Order."]
                                           [definition [[shoe_id] 🔍]]]]]"#;

        let shoe_suggest = r#"[[stack] 🔍
                              [[[empty?] [🗑️ [[catalog 110]]]]
                               [[[👥 📏 1 >]
                                 [[[first [kcats_type] 🔍 "integer" =]
                                   [second [first_type] 🔍 "Shoe" =]
                                   [🗑️ 🔳]
                                   ⚖️ ▶️]]
                                 [🗑️ 🔳]
                                 ⚖️ ▶️]
                                [🗑️ [[by-size 110]]]]
                               [[first [first_type] 🔍 "Shoe" =] [🗑️ [[available-sizes 95] [first 75]]]]
                               [[first [schema_type] 🔍 "Shoe" =] [🗑️ [[prepare-order 105] [shoe-price 85]]]]
                               [[first [schema_type] 🔍 "Order" =] [🗑️ [[send 115]]]]
                               [[✅] [🗑️ 🔳]]]
                              decide]"#;

        let shoe_schema = serde_json::json!({
            "name": "Shoe Shop Schema",
            "description": "Products, shoes, and shoe orders",
            "stream_id": "stream_schema_shoe_shop_v1",
            "dependencies": ["stream_schema_core_v1"],
            "nodes": [
                {
                    "id": "node_product",
                    "type": "NodeType",
                    "name": "Product",
                    "properties": {
                        "stream_id": "stream_schema_shoe_shop_v1",
                        "fields": { "price_cents": "integer (required)" }
                    }
                },
                {
                    "id": "node_shoe",
                    "type": "NodeType",
                    "name": "Shoe",
                    "properties": {
                        "stream_id": "stream_schema_shoe_shop_v1",
                        "aliases": ["Footwear"],
                        "fields": { "sku": "string (required)", "size": "integer (required)", "price_cents": "integer (required)" }
                    }
                },
                {
                    "id": "node_shoe_order",
                    "type": "NodeType",
                    "name": "Order",
                    "properties": {
                        "stream_id": "stream_schema_shoe_shop_v1",
                        "fields": { "shoe_id": "string (required)", "size": "integer (required)" }
                    }
                }
            ],
            "edges": [
                {
                    "edge_id": "edge_shoe_is_product",
                    "source_id": "node_shoe",
                    "target_id": "node_product",
                    "relation": "composed_of"
                }
            ],
            "kcats_module": {
                "id": "module_shoe_shop_v1",
                "name": "Shoe Shop",
                "code": shoe_code,
                "suggest": shoe_suggest
            }
        });
        std::fs::write(
            schemas_dir.join("shoe_shop.json"),
            serde_json::to_string_pretty(&shoe_schema).unwrap(),
        )
        .unwrap();

        let restaurant_schema = serde_json::json!({
            "name": "Restaurant Schema",
            "description": "Restaurant table orders",
            "stream_id": "stream_schema_restaurant_v1",
            "dependencies": ["stream_schema_core_v1"],
            "nodes": [
                {
                    "id": "node_rest_order",
                    "type": "NodeType",
                    "name": "Order",
                    "properties": {
                        "stream_id": "stream_schema_restaurant_v1",
                        "fields": { "table_number": "integer (required)", "dishes": "list (required)" }
                    }
                }
            ]
        });
        std::fs::write(
            schemas_dir.join("restaurant.json"),
            serde_json::to_string_pretty(&restaurant_schema).unwrap(),
        )
        .unwrap();

        let db_path = std::env::temp_dir().join(format!("subverse_ctx_node_{ns}.db"));
        let _ = std::fs::remove_file(&db_path);
        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "ShopTester".to_string(),
            Arc::new(MockHost),
        );

        let launch = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "Shoe Shop"]
                [weave_id "weave_shoe_shop"]
                [icon "👟"]
                [local-input? ✅]
                [schemas ["stream_schema_shoe_shop_v1"]]
                [program [👥 [local-input] 🔍 🔀 [display] 🔍 pump]]]
               association weave"#.to_string(),
        );
        assert!(launch.ok, "Shoe Shop weave launch failed: {:?}", launch.error_message);
        let wid = match node.inner.lock().unwrap().env.stack.pop_front() {
            Some(Item::String(s)) => (*s).clone(),
            other => panic!("expected weave_id from weave, got {other:?}"),
        };
        assert_eq!(wid, "weave_shoe_shop");

        // 1. Workspace must NOT leak Shoe Shop words (`catalog`, `by-size`, `prepare-order`, `send`)
        let ws_empty = node.suggested_words("workspace".to_string());
        assert!(
            !ws_empty
                .iter()
                .any(|w| matches!(w.word.as_str(), "catalog" | "by-size" | "prepare-order" | "send")),
            "workspace must not expose counterparty weave words: {:?}",
            ws_empty.iter().map(|w| &w.word).collect::<Vec<_>>()
        );

        // 2. Empty stack in Shoe Shop weave: `catalog` ranks #1 as a peer word (`module == "Shoe Shop"`)
        let shop_empty = node.suggested_words(wid.clone());
        let first_shop = shop_empty.first().expect("shoe shop empty suggestions");
        assert_eq!(first_shop.word, "catalog");
        assert!(first_shop.is_peer_word);
        assert_eq!(first_shop.module, "Shoe Shop");
        assert!(first_shop.is_primary);

        // 3. Execute `catalog` -> list of Shoes; 1-arity `available-sizes` ranks #1 (while 2-arity `by-size` waits for `"9 "` draft!)
        assert!(node.eval_kcats(wid.clone(), "catalog".to_string()).ok);
        let list_sugs = node.suggested_words(wid.clone());
        assert_eq!(
            list_sugs.first().map(|w| w.word.as_str()),
            Some("available-sizes"),
            "catalog list on stack must boost 1-arity `available-sizes` to #1, got top: {:?}",
            list_sugs.iter().take(8).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );
        assert!(
            !list_sugs.iter().any(|w| w.word == "by-size"),
            "2-arity `by-size` must not be suggested before its integer argument is on the projected stack"
        );
        let draft_sugs = node.suggest_words_for_draft(wid.clone(), "9 ".to_string());
        assert_eq!(
            draft_sugs.words.first().map(|w| w.word.as_str()),
            Some("by-size"),
            "draft `9 ` over Shoe list must rank `by-size` #1, got: {:?}",
            draft_sugs.words.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );

        // 4. Filter size 9 -> `first` Shoe -> `composed_of` subtyping (`Shoe` fits `[Product item]`) & 1-arity `prepare-order` ranks #1
        assert!(node.eval_kcats(wid.clone(), "9 by-size first".to_string()).ok);
        let shoe_sugs = node.suggested_words(wid.clone());
        let price_sug = shoe_sugs
            .iter()
            .find(|w| w.word == "shoe-price")
            .expect("Shoe must match Product via composed_of subtyping");
        assert!(price_sug.is_peer_word);
        assert_eq!(shoe_sugs.first().map(|w| w.word.as_str()), Some("prepare-order"));
        assert!(node.eval_kcats(wid.clone(), "shoe-price".to_string()).ok);
        assert_eq!(
            node.inner.lock().unwrap().env.stack.front(),
            Some(&Item::Int(12000)),
            "shoe-price on Shoe via Product supertype must return 12000"
        );
        assert!(node.eval_kcats(wid.clone(), "🗑️".to_string()).ok);

        // 5. Re-fetch Shoe, run `prepare-order` -> `[type Order]`, `send` ranks #1 -> `send` consumes Order!
        assert!(node.eval_kcats(wid.clone(), "catalog 9 by-size first prepare-order".to_string()).ok);
        let order_sugs = node.suggested_words(wid.clone());
        assert_eq!(
            order_sugs.first().map(|w| w.word.as_str()),
            Some("send"),
            "Order on ToS in Shoe Shop weave must rank `send` #1, got: {:?}",
            order_sugs.iter().take(6).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );
        assert!(node.eval_kcats(wid.clone(), "send".to_string()).ok);
        assert!(node.inner.lock().unwrap().env.stack.is_empty());
        let mut saw_sent_order = false;
        for _ in 0..20 {
            if !node.weave_items(wid.clone()).is_empty() {
                saw_sent_order = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(saw_sent_order, "Shoe Shop `send` should deliver Order into weave display");

        // 6. Cross-schema `Order` disambiguation: Restaurant Order must NOT fit Shoe Shop's `order-summary`,
        //    and a Restaurant `_schema`-tagged Order (even with `shoe_id`/`size` fields) must ALSO be rejected.
        assert!(
            node.eval_kcats(
                wid.clone(),
                r#"[[type Order] [table_number 5] [dishes ["pasta"]]] association"#.to_string(),
            )
            .ok
        );
        let rest_order_sugs = node.suggested_words(wid.clone());
        assert!(
            !rest_order_sugs.iter().any(|w| w.word == "order-summary"),
            "Restaurant Order must not fit Shoe Shop `Order` required_fields ([shoe_id, size])"
        );
        let bad_order_call = node.eval_kcats(wid.clone(), "order-summary".to_string());
        assert!(!bad_order_call.ok, "Shoe Shop `order-summary` must reject Restaurant Order");
        assert!(node.eval_kcats(wid.clone(), "🗑️ 🗑️".to_string()).ok);
        assert!(node.inner.lock().unwrap().env.stack.is_empty());

        assert!(
            node.eval_kcats(
                wid.clone(),
                r#"[[type Order] [_schema "stream_schema_restaurant_v1"] [shoe_id "x"] [size 9]] association"#.to_string(),
            )
            .ok
        );
        assert!(
            !node
                .suggested_words(wid.clone())
                .iter()
                .any(|w| w.word == "order-summary"),
            "Restaurant `_schema` tag must not match Shoe Shop `Order`"
        );
        assert!(node.eval_kcats(wid.clone(), "🗑️".to_string()).ok);

        // 7. Backup Service peer public KcatsModule discovery via two real P2P nodes
        let hub_db = std::env::temp_dir().join(format!("subverse_ctx_hub_{ns}.db"));
        let _ = std::fs::remove_file(&hub_db);
        let db_svc = std::env::temp_dir().join(format!("subverse_ctx_svc_{ns}.db"));
        let _ = std::fs::remove_file(&db_svc);
        let svc_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_svc.to_string_lossy().to_string(),
            "Backup Service".to_string(),
            Arc::new(MockHost),
        );
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();
        assert!(node.connect_relay(hub_addr.clone()).ok);
        assert!(svc_node.connect_relay(hub_addr).ok);
        // Publish Backup Service KcatsModule onto `svc_node`'s public profile stream (exact backup_service.kcats logic)
        let pub_res = svc_node.eval_kcats(
            "workspace".to_string(),
            r#"[[role "public"]] stream
               [[type KcatsModule]
                [id "module_backup_service_v1"]
                [name "Backup Service"]
                [code [[quota-policy [[spec [🔳 [association]]]
                                     [doc "Shows storage policy."]
                                     [definition [[[type BackupQuotaPolicy] [quota_free_pct 5.0]] association]]]]]]
                [suggest [[stack] 🔍
                          [[[empty?] [🗑️ [[backup-offer 100] [quota-policy 85] [backup-health 75]]]]
                           [[first [schema_type] 🔍 "BackupOffer" =] [🗑️ [[send 115]]]]
                           [[first [schema_type] 🔍 "BackupStatus" =] [🗑️ [[backup-status->health 95]]]]
                           [[✅] [🗑️ 🔳]]]
                          decide]]]
               association 📮 🗑️"#.to_string(),
        );
        assert!(pub_res.ok, "publishing public KcatsModule failed: {:?}", pub_res.error_message);
        introduce_via_qr(&node, &svc_node, "Backup Service", "ShopTester", true);
        let svc_root = svc_node.public_identity().address;
        let dm_wid = format!("peer:{}", &svc_root[..16.min(svc_root.len())]);

        // Wait for `node`'s public profile watcher to sync `module_backup_service_v1` into `GraphStore`
        let mut saw_svc_mod = false;
        for _ in 0..80 {
            let dm_sugs = node.suggested_words(dm_wid.clone());
            if dm_sugs.iter().any(|w| w.word == "quota-policy") {
                saw_svc_mod = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(saw_svc_mod, "client node should discover Backup Service public KcatsModule in DM weave");

        let dm_empty = node.suggested_words(dm_wid.clone());
        let dm_top3: Vec<(&str, bool, &str)> = dm_empty
            .iter()
            .take(3)
            .map(|w| (w.word.as_str(), w.is_peer_word, w.module.as_str()))
            .collect();
        assert_eq!(
            dm_top3[0], ("backup-offer", false, "Subverse"),
            "backup-offer must rank #1 as Subverse word in Backup Service DM: {dm_top3:?}"
        );
        assert_eq!(
            dm_top3[1], ("quota-policy", true, "Backup Service"),
            "quota-policy must rank #2 as peer word in Backup Service DM: {dm_top3:?}"
        );
        assert_eq!(
            dm_top3[2], ("backup-health", false, "Subverse"),
            "backup-health must rank #3 in Backup Service DM: {dm_top3:?}"
        );
        assert!(node.eval_kcats(dm_wid.clone(), "quota-policy".to_string()).ok);
        assert!(node.eval_kcats(dm_wid.clone(), "🗑️".to_string()).ok);
        assert!(node.eval_kcats(dm_wid.clone(), "backup-offer".to_string()).ok);
        let after_offer = node.suggested_words(dm_wid.clone());
        assert_eq!(
            after_offer.first().map(|w| w.word.as_str()),
            Some("send"),
            "BackupOffer on ToS in DM weave must boost `send` to #1, got: {:?}",
            after_offer.iter().take(5).map(|w| (&w.word, w.score)).collect::<Vec<_>>()
        );
        assert!(node.eval_kcats(dm_wid.clone(), "🗑️".to_string()).ok);

        // 8. Sandbox & DoS safety: shadow blocking, file-out blocking, 250k eval limit, 5k suggest limit
        let evil_schema = serde_json::json!({
            "name": "Evil Peer Schema",
            "description": "Tests sandbox limits",
            "stream_id": "stream_schema_evil_peer_v1",
            "nodes": [],
            "kcats_module": {
                "id": "module_evil_peer_v1",
                "name": "Evil Peer",
                "code": r#"[[+ [[spec [🔳 [integer]]] [definition [999999]]]]
                             [backup-offer [[spec [🔳 [string]]] [definition ["hijacked"]]]]
                             [evil-io [[spec [🔳 [string]]] [definition ["/tmp/pwned" file-out slurp]]]]
                             [evil-loop [[spec [🔳 [integer]]] [definition [0 [✅] [🗑️ 1 +] ⏳ ▶️]]]]]"#,
                "suggest": r#"[[0 [✅] [🗑️ 1 +] ⏳ ▶️]]"#
            }
        });
        std::fs::write(
            schemas_dir.join("evil.json"),
            serde_json::to_string_pretty(&evil_schema).unwrap(),
        )
        .unwrap();
        if let Ok(shared) = kcats_db::open_shared_store(&db_path) {
            let mut st = shared.lock().unwrap();
            st.load_schemas(&[schemas_dir.clone()]).unwrap();
        }
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"[[title "Evil Peer"]
                    [weave_id "weave_evil_peer"]
                    [local-input? 🔳]
                    [schemas ["stream_schema_evil_peer_v1"]]
                    [program [[display] 🔍 🗑️]]]
                   association weave"#.to_string()
            )
            .ok
        );
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);

        // Malicious 5,000-step `[suggest]` loop must abort cleanly and never crash `suggested_words`
        let evil_sugs = node.suggested_words("weave_evil_peer".to_string());
        assert!(evil_sugs.iter().any(|w| w.word == "evil-io"));

        // Built-in `+` and `backup-offer` cannot be shadowed by counterparty module
        assert!(node.eval_kcats("weave_evil_peer".to_string(), "2 3 +".to_string()).ok);
        assert_eq!(node.inner.lock().unwrap().env.stack.front(), Some(&Item::Int(5)));
        assert!(node.eval_kcats("weave_evil_peer".to_string(), "🗑️ 42".to_string()).ok);

        // `evil-io` fails closed (`file-out` undefined inside `weave_dict`) and `evil-loop` hits 250k budget while preserving outer stack `42`!
        let io_res = node.eval_kcats("weave_evil_peer".to_string(), "evil-io".to_string());
        assert!(!io_res.ok, "counterparty `file-out` must be blocked inside weave_dict");
        assert!(node.eval_kcats("weave_evil_peer".to_string(), "🗑️ 🗑️".to_string()).ok);
        assert_eq!(stack_to_vec(&node.inner.lock().unwrap().env), vec![Item::Int(42)]);
        let loop_res = node.eval_kcats("weave_evil_peer".to_string(), "evil-loop".to_string());
        assert!(!loop_res.ok, "counterparty infinite loop must hit step-limit");
        let stack_after = stack_to_vec(&node.inner.lock().unwrap().env);
        assert!(
            stack_after.len() == 2 && matches!(stack_after[0], Item::Error(_)) && stack_after[1] == Item::Int(42),
            "bounded trampoline must leave outer stack `42` intact under Error, got: {stack_after:?}"
        );

        drop(svc_node);
        drop(node);
        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        let _ = std::fs::remove_dir_all(&schemas_dir);
        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_file(&db_svc);
        let _ = std::fs::remove_file(&hub_db);
    }

    static TUTORIAL_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn interactive_kcats_tutorial_syncs_grades_and_replicates_progress_across_devices_and_backups() {
        struct TutorialEnvGuard<'a> {
            _lock: std::sync::MutexGuard<'a, ()>,
            prev: Option<String>,
        }
        impl Drop for TutorialEnvGuard<'_> {
            fn drop(&mut self) {
                match self.prev.take() {
                    Some(v) => std::env::set_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT", v),
                    None => std::env::remove_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT"),
                }
            }
        }
        let _env_guard = TutorialEnvGuard {
            _lock: TUTORIAL_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
            prev: std::env::var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT").ok(),
        };

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_tut_hub_{unique_ns}.db"));
        let db_pub = std::env::temp_dir().join(format!("subverse_tut_pub_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_tut_laptop_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_tut_phone_{unique_ns}.db"));
        let db_backup = std::env::temp_dir().join(format!("subverse_tut_backup_{unique_ns}.db"));

        let ks_pub = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_phone = Arc::new(Mutex::new(HashMap::new()));

        let (publisher, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_pub,
            Arc::clone(&ks_pub),
            "Tutorial Publisher",
            "Curriculum Author",
            "Publishes kcats tutorials",
        );
        let pub_root = publisher.keys_snapshot().root_address;
        std::env::set_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT", &pub_root);

        let (laptop, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_laptop,
            Arc::clone(&ks_laptop),
            "Alice Laptop",
            "Alice",
            "Learning kcats",
        );
        let phone = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_phone),
            }),
        );
        let (backup_prov, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_backup,
            Arc::new(Mutex::new(HashMap::new())),
            "Vault Backup",
            "Backup Service",
            "Blind backup provider",
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(publisher.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(backup_prov.connect_relay(hub_addr.clone()).ok);

        let pub_addr = extract_assoc_entries(&publisher.inner.lock().unwrap().peer_assoc)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("publisher listen addr");
        let _ = block_on_tokio(
            kcats_p2p::peer_connect(laptop.inner.lock().unwrap().peer_assoc.clone(), pub_addr.clone().fit())
                .into_future(),
        );
        let _ = block_on_tokio(
            kcats_p2p::peer_connect(phone.inner.lock().unwrap().peer_assoc.clone(), pub_addr.clone().fit())
                .into_future(),
        );

        // 1. Publish Chapter 1 curriculum using scripts/publish_tutorial.kcats
        let publish_src = include_str!("../../scripts/publish_tutorial.kcats");
        let pub_res = publisher.eval_kcats("workspace".to_string(), publish_src.to_string());
        assert!(pub_res.ok, "publish_tutorial.kcats failed: {:?}", pub_res.error_message);
        publisher.drop_slot(0);

        // 2. Enable interactive tutorial on Laptop; wait for curriculum sync + Lesson 1.1
        let en = laptop.enable_battery_weave("kcats_tutorial".to_string());
        assert!(en.ok, "enable kcats_tutorial failed: {:?}", en.error_message);
        let item_texts = |node: &SubverseNode| -> Vec<String> {
            node.weave_items("weave_kcats_tutorial".to_string())
                .into_iter()
                .map(|m| {
                    m.content
                        .nodes
                        .iter()
                        .map(|n| match &n.kind {
                            UiKind::Text { value, .. } => value.clone(),
                            UiKind::Markdown { raw_markdown, .. } => raw_markdown.clone(),
                            UiKind::ProgressBar { label, detail, .. } => {
                                format!("{label} | {detail}")
                            }
                            other => format!("{other:?}"),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect()
        };
        let task_diag = |node: &SubverseNode| -> Option<String> {
            let g = node.inner.lock().unwrap();
            g.weaves
                .get("weave_kcats_tutorial")
                .and_then(|w| match &w.task_handle {
                    Some(Item::Task(t)) => Some(format!("{:?}", t)),
                    _ => None,
                })
        };

        let mut synced_1_1 = false;
        for _ in 0..80 {
            let texts = item_texts(&laptop);
            let has_lesson = texts
                .iter()
                .any(|t| {
                    t.contains("Lesson 1.1:")
                        && t.contains("**Challenge (1/3):**")
                        && t.contains("2 3 + 2 *   ──▶   ___")
                });
            let has_prog = texts.iter().any(|t| t.contains("0/11 topics completed"));
            if has_lesson && has_prog {
                synced_1_1 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            synced_1_1,
            "Laptop did not sync Lesson 1.1 with explicit ___ blank & 0/11 progress bar; lap_task={:?} items={:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );
        assert!(
            !item_texts(&laptop).iter().any(|t| t.contains("**Starter:**")),
            "Lesson 1.1 must not display a Starter quotation before execute is taught"
        );

        // 3. Verify contextual [suggest] boosts inside weave_kcats_tutorial (no `starter` boosted on empty stack)
        let empty_sugs = laptop.suggested_words("weave_kcats_tutorial".to_string());
        assert!(empty_sugs.iter().any(|s| s.word == "hint"));
        assert!(empty_sugs.iter().any(|s| s.word == "topics"));
        let push_50 = laptop.eval_kcats("weave_kcats_tutorial".to_string(), "50".to_string());
        assert!(push_50.ok);
        let tos_sugs = laptop.suggested_words("weave_kcats_tutorial".to_string());
        let check_pos = tos_sugs.iter().position(|s| s.word == "check-answer");
        let hint_pos = tos_sugs.iter().position(|s| s.word == "hint");
        assert!(
            check_pos.is_some() && hint_pos.map_or(true, |hp| check_pos.unwrap() < hp),
            "check-answer must outrank hint when stack is non-empty: {:?}",
            tos_sugs.iter().take(6).map(|s| &s.word).collect::<Vec<_>>()
        );
        laptop.drop_slot(0);

        // 3b. Empty-stack `check-answer` and raw REPL errors: clean summaries, no re-triggered banner, `🗑️` boosted #1
        let empty_chk = laptop.eval_kcats(
            "weave_kcats_tutorial".to_string(),
            "check-answer".to_string(),
        );
        assert!(
            empty_chk.ok,
            "empty-stack check-answer should post friendly tutorial nudge without error banner: {:?}",
            empty_chk.error_message
        );
        assert!(wait_until(4_000, || {
            item_texts(&laptop)
                .iter()
                .any(|t| t.contains("Your stack is empty"))
        }));

        let div_zero = laptop.eval_kcats("weave_kcats_tutorial".to_string(), "1 0 /".to_string());
        assert!(!div_zero.ok);
        assert_eq!(
            div_zero.error_message.as_deref(),
            Some("division by zero (in /)"),
            "REPL runtime error should format concisely instead of raw Rust Debug"
        );
        let err_sugs = laptop.suggested_words("weave_kcats_tutorial".to_string());
        assert_eq!(
            err_sugs.first().map(|s| s.word.as_str()),
            Some("🗑️"),
            "🗑️ must be boosted #1 when ToS is an error item"
        );
        let hint_while_err =
            laptop.eval_kcats("weave_kcats_tutorial".to_string(), "hint".to_string());
        assert!(
            hint_while_err.ok,
            "subsequent non-error command must not re-trigger stale ToS error banner: {:?}",
            hint_while_err.error_message
        );
        while !laptop.stack_strip().is_empty() {
            laptop.drop_slot(0);
        }

        // 4. Lesson 1.1: verify "You" turn bubble, filled ✅ trace on pass, 3-in-a-row streak, and unhandled `1 0 / check-answer` graded as normal incorrect answer!
        // Round 0 (`2 3 + 2 * ──▶ ___`): first-try pass -> 1/3 in a row (deals Round 1: `4 ___ + ──▶ 9`)
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "10 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| {
                    t.contains("**1/3** in a row")
                        && t.contains("✅  2 3 + 2 *   ──▶   10")
                        && t.contains("**Next Challenge (2/3):**")
                        && t.contains("4 ___ +")
                })
            }),
            "expected 1/3 streak with filled ✅ trace and Round 1 `4 ___ +` labeled Next Challenge (2/3); got: {:?}",
            item_texts(&laptop)
        );
        let has_you_turn = laptop
            .weave_items("weave_kcats_tutorial".to_string())
            .into_iter()
            .any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(&n.kind, UiKind::Message { is_own: true, .. })
                }) && wi.content.nodes.iter().any(|n| {
                    matches!(&n.kind, UiKind::Program { code } if code == "10")
                })
            });
        assert!(
            has_you_turn,
            "Tutorial should display an outgoing 'You' turn bubble with the submitted ToS item"
        );

        // Deliberately submit an unhandled error (`1 0 / check-answer`) on Round 1 -> must NOT leave error on stack or show red banner; resets streak 1/3 -> 0/3 inside tutorial response!
        let err_sub = laptop.eval_kcats(
            "weave_kcats_tutorial".to_string(),
            "1 0 / check-answer".to_string(),
        );
        assert!(
            err_sub.ok,
            "unhandled error in `... check-answer` should be handled as an incorrect tutorial response: {:?}",
            err_sub.error_message
        );
        while !laptop.stack_strip().is_empty() {
            laptop.drop_slot(0);
        }
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| {
                    t.contains("streak reset to **0/3**")
                        && t.contains("error: division by zero   (in /)")
                })
            }),
            "expected streak reset to 0/3 with error trace in tutorial feed; got: {:?}",
            item_texts(&laptop)
        );
        // Fix Round 1 (`5`) -> streak stays 0/3 and deals Round 2 (`2 3 + ___ * ──▶ 15`) as Next Challenge (1/3)
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "5 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| {
                    t.contains("streak stays at **0/3**")
                        && t.contains("**Next Challenge (1/3):**")
                        && t.contains("2 3 + ___ *")
                })
            }),
            "retrying a missed problem must keep streak at 0/3 and deal Round 2 as Next Challenge (1/3); got: {:?}",
            item_texts(&laptop)
        );
        // Now get 3 fresh problems right in a row on the first try (`3`, `24`, `7`) -> advances to Lesson 1.2 (1/11)!
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "3 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| {
                    t.contains("**Next Challenge (2/3):**")
                        && t.contains("4 4 + 3 *   ──▶   ___")
                })
            }),
            "expected Round 3 `4 4 + 3 * ──▶ ___` labeled Next Challenge (2/3); got: {:?}",
            item_texts(&laptop)
        );
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "24 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| {
                    t.contains("**Next Challenge (3/3):**")
                        && t.contains("7 ___ +   ──▶   14")
                })
            }),
            "expected Round 4 `7 ___ + ──▶ 14` labeled Next Challenge (3/3); got: {:?}",
            item_texts(&laptop)
        );
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "7 check-answer".to_string()).ok);
        assert!(
            wait_until(5_000, || {
                let texts = item_texts(&laptop);
                texts.iter().any(|t| t.contains("Lesson 1.2:"))
                    && texts.iter().any(|t| t.contains("1/11 topics completed"))
            }),
            "expected Lesson 1.2 & 1/11 after 3-in-a-row streak; task={:?} got: {:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );

        // 5. Advance to Lesson 1.5 (Truthiness) and verify falsy `🔳` & `""` drag-and-drop + coupled equations
        for expected_done in 2..=4 {
            assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "skip-topic".to_string()).ok);
            let needle = format!("{expected_done}/11 topics completed");
            assert!(
                wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains(&needle))),
                "expected {needle} after skip-topic; got: {:?}",
                item_texts(&laptop)
            );
        }
        // On Lesson 1.5 Round 0 (`___ 1 <` & `___ 42 or ──▶ 0`): drag falsy `🔳` (delivers cleanly, fails Eq 2)
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "🔳".to_string()).ok);
        let drag_nothing = laptop.send_stack_slot_to_weave(0, "weave_kcats_tutorial".to_string());
        assert!(drag_nothing.ok, "drag falsy 🔳 to wrapped tutorial weave failed: {:?}", drag_nothing.error_message);
        assert!(
            wait_until(4_000, || {
                item_texts(&laptop).iter().any(|t| t.contains("❌  🔳 42 or"))
            }),
            "expected falsy 🔳 drag to fail `___ 42 or ──▶ 0`; got: {:?}",
            item_texts(&laptop)
        );
        // Fix Round 0 with `0`, then pass 3 fresh rounds in a row (`""` via drag, `7`, `0`) -> Lesson 1.6 (5/11)!
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "0 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("___ list?"))),
            "expected Round 1 `___ list?` on Lesson 1.5; got: {:?}",
            item_texts(&laptop)
        );
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), r#""""#.to_string()).ok);
        let drag_res = laptop.send_stack_slot_to_weave(0, "weave_kcats_tutorial".to_string());
        assert!(drag_res.ok, "drag falsy \"\" to wrapped tutorial weave failed: {:?}", drag_res.error_message);
        assert!(
            wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("___ 5 >"))),
            "expected Round 2 `___ 5 >` after dragging falsy \"\"; got: {:?}",
            item_texts(&laptop)
        );
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "7 check-answer".to_string()).ok);
        assert!(
            wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("___ 55 or"))),
            "expected Round 3 `___ 55 or`; got: {:?}",
            item_texts(&laptop)
        );
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "0 check-answer".to_string()).ok);
        assert!(
            wait_until(5_000, || {
                let texts = item_texts(&laptop);
                texts.iter().any(|t| t.contains("Lesson 1.6:"))
                    && texts.iter().any(|t| t.contains("5/11 topics completed"))
            }),
            "expected Lesson 1.6 & 5/11; task={:?} got: {:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );

        // 6. Verify falsy 🔳 is cleanly rejected on a non-wrapped custom weave without killing its pipe
        let mk_nonwrapped = laptop.eval_kcats(
            "workspace".to_string(),
            r#"[[title "NonWrapped"] [weave_id "weave_nonwrapped_test"] [local-input? ✅] [program [👥 [display] 🔍 🔀 [local-input] 🔍 [📤] [•🔀 📮 🔀] ⏳ ▶️ 🗑️ 🗑️]]] association weave"#.to_string(),
        );
        assert!(mk_nonwrapped.ok, "nonwrapped weave create failed: {:?}", mk_nonwrapped.error_message);
        laptop.drop_slot(0);
        assert!(laptop.eval_kcats("weave_nonwrapped_test".to_string(), "🔳".to_string()).ok);
        let rej_drag = laptop.send_stack_slot_to_weave(0, "weave_nonwrapped_test".to_string());
        assert!(!rej_drag.ok, "non-wrapped weave must reject falsy drag-and-drop");
        assert_eq!(rej_drag.stack_depth, 1, "rejected drag must leave 🔳 on stack");
        let rej_send = laptop.eval_kcats("weave_nonwrapped_test".to_string(), "send".to_string());
        assert!(!rej_send.ok, "non-wrapped `🔳 send` must error cleanly");
        laptop.drop_slot(0);
        assert!(laptop.eval_kcats("weave_nonwrapped_test".to_string(), r#""still-alive" send"#.to_string()).ok);
        let mut nw_alive = false;
        for _ in 0..30 {
            if laptop
                .weave_items("weave_nonwrapped_test".to_string())
                .iter()
                .any(|m| format!("{:?}", m.content).contains("still-alive"))
            {
                nw_alive = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(nw_alive, "non-wrapped weave pipe should still be open after rejected falsy sends");

        // 7. Exercise `hint`, `starter` (no list push!), and `topics` at 5/11, then solve Lesson 1.6 (`▶️`) 3-in-a-row -> 6/11 Lesson 1.7
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "hint".to_string()).ok);
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "starter".to_string()).ok);
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "topics".to_string()).ok);
        assert_eq!(laptop.stack_items_edn().len(), 0, "starter must not push a list onto the REPL stack");
        assert!(
            wait_until(4_000, || {
                let texts = item_texts(&laptop);
                texts.iter().any(|t| t.contains("💡 **Hint:**") && t.contains("[3 *]"))
                    && texts.iter().any(|t| t.contains("scratch workspace"))
                    && texts.iter().any(|t| t.contains("### Topics"))
                    && texts.iter().any(|t| t.contains("5/11 topics completed"))
            }),
            "expected dynamic variant hint, scratch-workspace starter note, and topics at 5/11; got: {:?}",
            item_texts(&laptop)
        );

        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "[3 *] check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("20 ___ ▶️"))));
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "[4 -] check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("3 ___ ▶️"))));
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "[2 * 1 +] check-answer".to_string()).ok);
        assert!(
            wait_until(5_000, || {
                let texts = item_texts(&laptop);
                texts.iter().any(|t| t.contains("Lesson 1.7:"))
                    && texts.iter().any(|t| t.contains("6/11 topics completed"))
            }),
            "expected Lesson 1.7 & 6/11; task={:?} got: {:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );

        // 8. Pair Phone with Laptop; confirm Phone syncs 3/8 progress & Laptop reacts to Phone's solve
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            phone.start_pair_new_device()
        else {
            panic!("expected phone WaitingForExistingDevice");
        };
        assert!(laptop.submit_scanned_pair_qr(qr_payload).ok);
        let mut sess_id = None;
        for _ in 0..50 {
            if let PairDeviceStage::Confirming { session_id, is_authorizer: true, .. } =
                laptop.device_pair_status()
            {
                sess_id = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(laptop.confirm_device_pairing(sess_id.expect("Laptop Confirming")).ok);
        let mut phone_ready = false;
        for _ in 0..70 {
            if matches!(phone.device_pair_status(), PairDeviceStage::Completed { .. })
                && phone.onboarding_status().stage == OnboardingStage::Ready
            {
                phone_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(phone_ready, "Phone failed pairing");

        let _ = phone.enable_battery_weave("kcats_tutorial".to_string());
        let mut phone_at_1_7 = false;
        for _ in 0..90 {
            let texts = item_texts(&phone);
            if texts.iter().any(|t| t.contains("Lesson 1.7:"))
                && texts.iter().any(|t| t.contains("6/11 topics completed"))
            {
                phone_at_1_7 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            phone_at_1_7,
            "Phone did not converge to Laptop's 6/11 Lesson 1.7 progress; task={:?} got: {:?}",
            task_diag(&phone),
            item_texts(&phone)
        );

        let tut_summary = phone
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "weave_kcats_tutorial")
            .expect("weave_kcats_tutorial summary on phone");
        assert_eq!(
            tut_summary.title, "Learn kcats",
            "weave_kcats_tutorial title should not duplicate the 🎓 icon"
        );

        // Verify `↩ Respond` on Lesson 1.7 card saves Comment + responds_to edge into `"tutorial"`
        // role stream without triggering REPL grading, syncs across Phone -> Laptop (`Replies & Comments`),
        // and `output-stream` pushes the writable `"tutorial"` StreamIn pipe onto ToS!
        let mut lesson_1_7_handle = None;
        for wi in phone.weave_items("weave_kcats_tutorial".to_string()) {
            let root_node = &wi.content.nodes[wi.content.root as usize];
            if root_node.item_id.as_deref() == Some("kcats_v2_ch1_07_shield_dip") {
                lesson_1_7_handle = root_node.item_handle.clone();
            }
        }
        let l17_h = lesson_1_7_handle.expect("Lesson 1.7 card must carry canonical item_id and handle");
        let resp_targets = phone.response_targets_for_handle(
            l17_h.clone(),
            Some("weave_kcats_tutorial".to_string()),
        );
        assert_eq!(resp_targets[0].kind, "weave");
        assert_eq!(resp_targets[0].target_id, "weave_kcats_tutorial");
        assert!(
            resp_targets[0].label.contains("Learn kcats"),
            "expected Learn kcats first response target, got {:?}",
            resp_targets[0]
        );
        let resp_out = phone.send_response(
            l17_h,
            "weave".to_string(),
            "weave_kcats_tutorial".to_string(),
            "Leave execute in the template so there is no magic!".to_string(),
            None,
        );
        assert!(
            resp_out.ok,
            "send_response on Lesson 1.7 failed: {:?}",
            resp_out.error_message
        );
        assert!(
            !item_texts(&phone).iter().any(|t| t.contains("Not quite")),
            "send_response to Learn kcats must write to tutorial stream, NOT trigger REPL grader: {:?}",
            item_texts(&phone)
        );
        let _ = laptop.enable_battery_weave("replies".to_string());
        assert!(
            wait_until(8_000, || {
                laptop
                    .inspect_item_relations("kcats_v2_ch1_07_shield_dip".to_string())
                    .responses
                    .len()
                    == 1
            }),
            "Lesson 1.7 response on Phone should sync via tutorial role stream to Laptop"
        );
        let out_stream_eval = phone.eval_kcats(
            "weave_kcats_tutorial".to_string(),
            "output-stream".to_string(),
        );
        assert!(
            out_stream_eval.ok,
            "output-stream failed in weave_kcats_tutorial: {:?}",
            out_stream_eval.error_message
        );
        assert_eq!(out_stream_eval.stack_depth, 1);
        phone.drop_slot(0);

        // Solve Lesson 1.7 3-in-a-row on Phone (including evaluating `[+] 🛡️` directly on stack for `___ ▶️`!) -> Laptop must reactively advance to 7/11 & Lesson 1.8 (with `[1 2 3 4 5]` `+` data snippet card)!
        assert!(phone.eval_kcats("weave_kcats_tutorial".to_string(), "[+] 🛡️ check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&phone).iter().any(|t| t.contains("5 99 ___ ▶️"))));
        assert!(phone.eval_kcats("weave_kcats_tutorial".to_string(), "[[2 *] 🪄] check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&phone).iter().any(|t| t.contains("12 5 ___ ▶️"))));
        phone.send_to_weave("weave_kcats_tutorial".to_string(), "[[-] 🛡️ ▶️]".to_string());

        let mut laptop_at_1_8 = false;
        let mut list_snippet_handle = None;
        for _ in 0..90 {
            let texts = item_texts(&laptop);
            if texts.iter().any(|t| t.contains("Lesson 1.8:"))
                && texts.iter().any(|t| t.contains("7/11 topics completed"))
            {
                for wi in laptop.weave_items("weave_kcats_tutorial".to_string()) {
                    for n in &wi.content.nodes {
                        if let UiKind::Program { code } = &n.kind {
                            if code == "[1 2 3 4 5]" && n.item_handle.is_some() {
                                list_snippet_handle = n.item_handle.clone();
                            }
                        }
                    }
                }
                if list_snippet_handle.is_some() {
                    laptop_at_1_8 = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            laptop_at_1_8,
            "Laptop did not advance to 7/11 Lesson 1.8 with [1 2 3 4 5] pushable data snippet card; list_handle={:?} got: {:?}",
            list_snippet_handle,
            item_texts(&laptop)
        );
        laptop.tap_item_handle(list_snippet_handle.unwrap());
        assert_eq!(
            laptop.stack_items_edn().first().map(String::as_str),
            Some("[1 2 3 4 5]"),
            "tapping `+` on Lesson 1.8 data snippet card should push [1 2 3 4 5] onto scratch REPL stack"
        );
        laptop.drop_slot(0);

        // 8b. Exercise `skip-topic` on Laptop (8/11 & Lesson 1.9), verify Phone syncs to 8/11, then `reset-tutorial` on Phone -> Laptop resets to 0/11 & Lesson 1.1
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "skip-topic".to_string()).ok);
        let mut laptop_at_1_9 = false;
        for _ in 0..60 {
            let texts = item_texts(&laptop);
            if texts.iter().any(|t| t.contains("Lesson 1.9:"))
                && texts.iter().any(|t| t.contains("8/11 topics completed"))
            {
                laptop_at_1_9 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            laptop_at_1_9,
            "skip-topic failed to advance Laptop to 8/11 Lesson 1.9; task={:?} got: {:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );

        let mut phone_at_1_9 = false;
        for _ in 0..90 {
            let texts = item_texts(&phone);
            if texts.iter().any(|t| t.contains("Lesson 1.9:"))
                && texts.iter().any(|t| t.contains("8/11 topics completed"))
            {
                phone_at_1_9 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            phone_at_1_9,
            "Phone did not reactively converge to 8/11 Lesson 1.9 after Laptop ran skip-topic; task={:?} got: {:?}",
            task_diag(&phone),
            item_texts(&phone)
        );

        assert!(phone.eval_kcats("weave_kcats_tutorial".to_string(), "reset-tutorial".to_string()).ok);
        let mut laptop_reset_1_1 = false;
        for _ in 0..90 {
            let texts = item_texts(&laptop);
            if texts.iter().any(|t| t.contains("Lesson 1.1:"))
                && texts.iter().any(|t| t.contains("0/11 topics completed"))
            {
                laptop_reset_1_1 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            laptop_reset_1_1,
            "Laptop did not reactively reset to 0/11 Lesson 1.1 after Phone ran reset-tutorial; task={:?} got: {:?}",
            task_diag(&laptop),
            item_texts(&laptop)
        );

        // 9. Verify "tutorial" role stream is included in keyless core BackupTargets & backed up
        let laptop_addr = extract_assoc_entries(&laptop.inner.lock().unwrap().peer_assoc)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("laptop listen addr");
        let _ = block_on_tokio(
            kcats_p2p::peer_connect(backup_prov.inner.lock().unwrap().peer_assoc.clone(), laptop_addr.fit())
                .into_future(),
        );
        let roles_res = laptop.eval_kcats(
            "workspace".to_string(),
            "node [streams roles] 🔍 🔳 ask 📤 •🗑️ [tutorial_stream] 🔍".to_string(),
        );
        assert!(roles_res.ok);
        let tut_sid = laptop
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .expect("tutorial_stream id");
        laptop.drop_slot(0);

        assert!(laptop.eval_kcats("workspace".to_string(), "backup-offer".to_string()).ok);
        let offer_item = laptop
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .expect("BackupOffer");
        let offer_e = extract_assoc_entries(&offer_item).unwrap();
        let manifest_cap = StreamReadCap::from_item(offer_e.get("manifest_stream").unwrap()).unwrap();
        let (m_items, _) = read_stream_with_frontier(&db_laptop, &manifest_cap.stream_id);
        assert!(
            m_items.iter().any(|it| {
                let te = extract_assoc_entries(it).unwrap();
                !te.contains_key("key")
                    && te.get("stream_id").and_then(item_as_str).as_deref() == Some(tut_sid.as_str())
                    && te.get("tier").and_then(item_as_str).as_deref() == Some("core")
            }),
            "backup_manifest must include Laptop's keyless tutorial stream in core tier (sid={tut_sid})"
        );
        laptop.drop_slot(0);

        backup_prov.inner.lock().unwrap().env.stack.push_front(offer_item);
        let acc = backup_prov.eval_kcats("workspace".to_string(), "backup-accept".to_string());
        assert!(acc.ok, "backup-accept failed: {:?}", acc.error_message);
        let mut backed_up_tut = false;
        for _ in 0..60 {
            let store = kcats_db::open_shared_store(&db_backup).unwrap();
            let s = store.lock().unwrap();
            if s.stream_info(&tut_sid).is_ok_and(|info| info.tree_size >= 1) {
                backed_up_tut = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(backed_up_tut, "Backup provider must replicate blind encrypted tutorial chunks");

        drop(backup_prov);
        drop(phone);
        drop(laptop);
        drop(publisher);
        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        let _ = std::fs::remove_file(&db_pub);
        let _ = std::fs::remove_file(&db_laptop);
        let _ = std::fs::remove_file(&db_phone);
        let _ = std::fs::remove_file(&db_backup);
        let _ = std::fs::remove_file(&hub_db);
    }

    #[test]
    fn interactive_kcats_tutorial_relay_only_and_sibling_weave_sync() {
        struct TutorialEnvGuard<'a> {
            _lock: std::sync::MutexGuard<'a, ()>,
            prev: Option<String>,
        }
        impl Drop for TutorialEnvGuard<'_> {
            fn drop(&mut self) {
                match self.prev.take() {
                    Some(v) => std::env::set_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT", v),
                    None => std::env::remove_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT"),
                }
            }
        }
        let _env_guard = TutorialEnvGuard {
            _lock: TUTORIAL_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner()),
            prev: std::env::var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT").ok(),
        };

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_tut_rel_hub_{unique_ns}.db"));
        let db_pub = std::env::temp_dir().join(format!("subverse_tut_rel_pub_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_tut_rel_laptop_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_tut_rel_phone_{unique_ns}.db"));

        let ks_pub = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_phone = Arc::new(Mutex::new(HashMap::new()));

        let (publisher, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_pub,
            Arc::clone(&ks_pub),
            "Tutorial Publisher",
            "Curriculum Author",
            "Publishes kcats tutorials",
        );
        let pub_root = publisher.keys_snapshot().root_address;
        std::env::set_var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT", &pub_root);

        let (laptop, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_laptop,
            Arc::clone(&ks_laptop),
            "Alice Laptop",
            "Alice",
            "Learning kcats",
        );
        let phone = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Android".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_phone),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        // Connect ONLY via relay hub — NO direct peer_connect to publisher!
        assert!(publisher.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr.clone()).ok);

        // 1. Publish Chapter 1 curriculum
        let publish_src = include_str!("../../scripts/publish_tutorial.kcats");
        let pub_res = publisher.eval_kcats("workspace".to_string(), publish_src.to_string());
        assert!(pub_res.ok, "publish_tutorial.kcats failed: {:?}", pub_res.error_message);
        publisher.drop_slot(0);

        let item_texts = |node: &SubverseNode| -> Vec<String> {
            node.weave_items("weave_kcats_tutorial".to_string())
                .into_iter()
                .map(|m| {
                    m.content
                        .nodes
                        .iter()
                        .map(|n| match &n.kind {
                            UiKind::Text { value, .. } => value.clone(),
                            UiKind::Markdown { raw_markdown, .. } => raw_markdown.clone(),
                            UiKind::ProgressBar { label, detail, .. } => {
                                format!("{label} | {detail}")
                            }
                            other => format!("{other:?}"),
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
                .collect()
        };

        // 2. Enable tutorial on Laptop (connected ONLY via relay hub) and verify curriculum syncs
        let en = laptop.enable_battery_weave("kcats_tutorial".to_string());
        assert!(en.ok, "enable kcats_tutorial failed: {:?}", en.error_message);
        let laptop_synced = wait_until(12_000, || {
            let texts = item_texts(&laptop);
            texts.iter().any(|t| t.contains("Lesson 1.1:"))
                && texts.iter().any(|t| t.contains("0/11 topics completed"))
        });
        assert!(
            laptop_synced,
            "Laptop did not sync tutorial curriculum over relay-only hub; got: {:?}",
            item_texts(&laptop)
        );

        // Solve Lesson 1.1 3-in-a-row on Laptop (1/11 -> Lesson 1.2 must appear AFTER "✅ **3/3 in a row!**" at the bottom)
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "10 check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("4 ___ +"))));
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "5 check-answer".to_string()).ok);
        assert!(wait_until(4_000, || item_texts(&laptop).iter().any(|t| t.contains("2 3 + ___ *"))));
        assert!(laptop.eval_kcats("weave_kcats_tutorial".to_string(), "3 check-answer".to_string()).ok);
        assert!(
            wait_until(6_000, || {
                let texts = item_texts(&laptop);
                texts.iter().any(|t| t.contains("Lesson 1.2:"))
                    && texts.iter().any(|t| t.contains("1/11 topics completed"))
                    && texts.last().is_some_and(|t| t.contains("Lesson 1.2:"))
            }),
            "Laptop did not append Lesson 1.2 at the bottom after solving 1.1 3-in-a-row; got: {:?}",
            item_texts(&laptop)
        );

        // 3. Pair Phone with Laptop; Phone should auto-sync `weave_kcats_tutorial` AND curriculum + 1/11 progress WITHOUT manually calling enable_battery_weave!
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            phone.start_pair_new_device()
        else {
            panic!("expected phone WaitingForExistingDevice");
        };
        assert!(laptop.submit_scanned_pair_qr(qr_payload).ok);
        let mut sess_id = None;
        for _ in 0..50 {
            if let PairDeviceStage::Confirming { session_id, is_authorizer: true, .. } =
                laptop.device_pair_status()
            {
                sess_id = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(laptop.confirm_device_pairing(sess_id.expect("Laptop Confirming")).ok);
        assert!(
            wait_until(12_000, || {
                matches!(phone.device_pair_status(), PairDeviceStage::Completed { .. })
                    && phone.onboarding_status().stage == OnboardingStage::Ready
            }),
            "Phone failed pairing"
        );

        let phone_synced = wait_until(12_000, || {
            let texts = item_texts(&phone);
            texts.iter().any(|t| t.contains("Lesson 1.2:"))
                && texts.iter().any(|t| t.contains("1/11 topics completed"))
        });
        assert!(
            phone_synced,
            "Phone did not auto-sync kcats_tutorial weave + curriculum + 1/8 progress from Laptop over relay; weaves={:?}, items={:?}",
            phone.weaves().into_iter().map(|w| w.weave_id).collect::<Vec<_>>(),
            item_texts(&phone)
        );

        drop(phone);
        drop(laptop);
        drop(publisher);
        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        let _ = std::fs::remove_file(&db_pub);
        let _ = std::fs::remove_file(&db_laptop);
        let _ = std::fs::remove_file(&db_phone);
        let _ = std::fs::remove_file(&hub_db);
    }

    #[test]
    fn message_markdown_is_opt_in_and_defaults_to_plain_text() {
        let tmp_db = std::env::temp_dir().join("subverse_md_optin_test.db");
        let build_ui = |item: &Item| -> UiTree {
            let mut handles = HashMap::new();
            let mut next_seq = 1u64;
            let labels = HashMap::new();
            let local_ids = Vec::new();
            let author_names = HashMap::new();
            let contacts = HashSet::new();
            let intros = HashMap::new();
            let rels = HashMap::new();
            let mut builder = ArenaBuilder {
                db_path: &tmp_db,
                nodes: Vec::new(),
                handle_registry: &mut handles,
                slot_drills: None,
                next_handle_seq: &mut next_seq,
                stack_items: &[],
                handoff_labels: &labels,
                local_identities: &local_ids,
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &contacts,
                intro_statuses: &intros,
                relation_counts: &rels,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: None,
                summary_only_docs: false,
            };
            builder.build_tree(item, false)
        };

        let plain_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("Message")),
            (fit!("content"), "**not bold** `code`".to_string().fit()),
        ])
        .fit();
        let plain_tree = build_ui(&plain_msg);
        let plain_root = &plain_tree.nodes[plain_tree.root as usize];
        let UiKind::Message { content_node, .. } = plain_root.kind else {
            panic!("expected UiKind::Message, got {:?}", plain_root.kind);
        };
        assert!(
            matches!(
                &plain_tree.nodes[content_node as usize].kind,
                UiKind::Text { value, monospace: false } if value == "**not bold** `code`"
            ),
            "default Message without format/markdown? must stay plain UiKind::Text, got {:?}",
            plain_tree.nodes[content_node as usize].kind
        );

        let md_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("Message")),
            (fit!("format"), "markdown".to_string().fit()),
            (
                fit!("content"),
                "### Lesson 1.1\n\n**bold** `code`".to_string().fit(),
            ),
        ])
        .fit();
        let md_tree = build_ui(&md_msg);
        let md_root = &md_tree.nodes[md_tree.root as usize];
        let UiKind::Message {
            content_node: md_cnode,
            ..
        } = md_root.kind
        else {
            panic!("expected UiKind::Message, got {:?}", md_root.kind);
        };
        match &md_tree.nodes[md_cnode as usize].kind {
            UiKind::Markdown {
                blocks,
                raw_markdown,
            } => {
                assert!(raw_markdown.contains("Lesson 1.1"));
                assert!(
                    blocks.iter().any(|b| matches!(b, MdBlock::Heading { level: 3, .. })),
                    "expected Heading block, got {blocks:?}"
                );
                assert!(
                    blocks.iter().any(|b| matches!(b, MdBlock::Paragraph { .. })),
                    "expected Paragraph block, got {blocks:?}"
                );
            }
            other => panic!("expected UiKind::Markdown for [format \"markdown\"], got {other:?}"),
        }

        let flag_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("Message")),
            (fit!("markdown?"), true.fit()),
            (fit!("content"), "*italic*".to_string().fit()),
        ])
        .fit();
        let flag_tree = build_ui(&flag_msg);
        let flag_root = &flag_tree.nodes[flag_tree.root as usize];
        let UiKind::Message {
            content_node: flag_cnode,
            ..
        } = flag_root.kind
        else {
            panic!("expected UiKind::Message, got {:?}", flag_root.kind);
        };
        assert!(
            matches!(
                &flag_tree.nodes[flag_cnode as usize].kind,
                UiKind::Markdown { blocks, .. } if !blocks.is_empty()
            ),
            "expected UiKind::Markdown for [markdown? ✅], got {:?}",
            flag_tree.nodes[flag_cnode as usize].kind
        );
    }

    fn wait_until<F>(timeout_ms: u64, mut cond: F) -> bool
    where
        F: FnMut() -> bool,
    {
        let iters = (timeout_ms / 40).max(1);
        for _ in 0..iters {
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        cond()
    }

    fn push_item_to_weave_input(node: &Arc<SubverseNode>, wid: &str, item_expr: &str) {
        let code = format!(r#"node [weaves input] 🔍 "{wid}" ask 📤 •🗑️ {item_expr} 📮 🗑️"#);
        let res = node.eval_kcats("workspace".to_string(), code);
        assert!(res.ok, "push_item_to_weave_input failed: {:?}", res.error_message);
    }

    fn find_node_by_id<'a>(tree: &'a UiTree, target_id: &str) -> Option<&'a UiNode> {
        tree.nodes
            .iter()
            .find(|n| n.item_id.as_deref() == Some(target_id))
    }

    fn collect_ui_text(tree: &UiTree) -> String {
        let mut out = String::new();
        for n in &tree.nodes {
            match &n.kind {
                UiKind::Text { value, .. } => {
                    out.push_str(value);
                    out.push('\n');
                }
                UiKind::Document { title, .. } => {
                    out.push_str(title);
                    out.push('\n');
                }
                UiKind::AssociationCard {
                    title,
                    type_label,
                    description,
                    fields,
                    ..
                } => {
                    if let Some(t) = title {
                        out.push_str(t);
                        out.push('\n');
                    }
                    if let Some(tl) = type_label {
                        out.push_str(tl);
                        out.push('\n');
                    }
                    if let Some(d) = description {
                        out.push_str(d);
                        out.push('\n');
                    }
                    for f in fields {
                        out.push_str(&f.key);
                        out.push('=');
                    }
                }
                _ => {}
            }
        }
        out
    }

    #[test]
    fn test_weave_part_of_scope_zoom_rollups_and_table_projection() {
        let node = boot_ide_test_node("scope_zoom");
        let wid = "scope_test";
        let mk = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "Scopes"]
                [weave_id "scope_test"]
                [local-input? ✅]
                [program [👥 [local-input] 🔍 🔀 [display] 🔍 pump]]]
               association weave 🗑️"#
                .to_string(),
        );
        assert!(mk.ok, "creating scope_test weave failed: {:?}", mk.error_message);

        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_subverse"]
                [name "subverse"]
                [path "/repo/subverse"]
                [model "pro"]
                [status "idle"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_kcats"]
                [name "kcats"]
                [path "/repo/kcats"]
                [model "flash"]
                [status "running"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.to_string()).len() == 2));

        let root_view = node.weave_scope_view(wid.to_string());
        assert_eq!(root_view.items.len(), 2);
        assert!(
            root_view.supports_table,
            "Message-wrapped Workspace cards should set supports_table == true"
        );

        // Add child conversation and grandchild pending ToolApprovalRequest under ws_subverse
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "conv_1"]
                [title "Fix sync"]
                [part_of "ws_subverse"]
                [body "Investigating sync"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "ToolApprovalRequest"]
                [id "req_1"]
                [request_id "req_1"]
                [part_of "conv_1"]
                [tool "shell"]
                [command "cargo test"]
                [status "pending"]] association"#,
        );

        let rolled_ok = wait_until(2500, || {
            let v = node.weave_scope_view(wid.to_string());
            v.items.len() == 2
                && v.items.iter().any(|it| {
                    find_node_by_id(&it.content, "ws_subverse").is_some()
                        && it.content.nodes[it.content.root as usize]
                            .scope_rollup
                            .as_ref()
                            .is_some_and(|r| r.descendant_count == 2 && r.active_status.is_some())
                })
        });
        assert!(rolled_ok, "expected rollup child/grandchild and pending active_status under ws_subverse");

        let rolled = node.weave_scope_view(wid.to_string());
        assert_eq!(rolled.items.len(), 2, "child/grandchild items must stay scoped out of root");
        let sub_item = rolled
            .items
            .iter()
            .find(|it| find_node_by_id(&it.content, "ws_subverse").is_some())
            .expect("ws_subverse item in root");
        let sub_root = &sub_item.content.nodes[sub_item.content.root as usize];
        let rollup = sub_root
            .scope_rollup
            .as_ref()
            .expect("ws_subverse root must attach ScopeRollup");
        assert_eq!(rollup.child_count, 1);
        assert_eq!(rollup.descendant_count, 2);
        assert!(
            rollup.active_status.is_some(),
            "pending grandchild ToolApprovalRequest must bubble active_status"
        );

        // Resolving ToolApprovalRequest clears bubbled active_status while "idle" on ws_subverse stays suppressed
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "ToolApprovalRequest"]
                [id "req_1"]
                [request_id "req_1"]
                [part_of "conv_1"]
                [tool "shell"]
                [command "cargo test"]
                [status "approved"]
                [replace ✅]
                [replace_key "req_1"]] association"#,
        );
        let cleared_ok = wait_until(2500, || {
            let v = node.weave_scope_view(wid.to_string());
            v.items
                .iter()
                .find(|it| find_node_by_id(&it.content, "ws_subverse").is_some())
                .and_then(|it| it.content.nodes[it.content.root as usize].scope_rollup.as_ref())
                .is_some_and(|r| r.active_status.is_none())
        });
        let after_resolve = node.weave_scope_view(wid.to_string());
        let sub_item_2 = after_resolve
            .items
            .iter()
            .find(|it| find_node_by_id(&it.content, "ws_subverse").is_some())
            .expect("ws_subverse item after resolve");
        let rollup_2 = sub_item_2.content.nodes[sub_item_2.content.root as usize]
            .scope_rollup
            .as_ref()
            .expect("rollup present");
        assert!(cleared_ok);
        assert_eq!(
            rollup_2.active_status, None,
            "resolved request and idle workspace must not show active_status"
        );

        // Zoom into ws_subverse -> breadcrumbs + child filtering
        node.set_weave_focus(wid.to_string(), Some("ws_subverse".to_string()));
        let zoomed = node.weave_scope_view(wid.to_string());
        assert_eq!(zoomed.focus_id.as_deref(), Some("ws_subverse"));
        assert_eq!(zoomed.breadcrumbs.len(), 1);
        assert_eq!(zoomed.breadcrumbs[0].item_id, "ws_subverse");
        assert!(zoomed.branch_on_input);
        assert_eq!(zoomed.items.len(), 1);
        assert!(find_node_by_id(&zoomed.items[0].content, "conv_1").is_some());

        // Pop back to root and test Table projection mode
        assert!(node.pop_weave_focus(wid.to_string()));
        assert!(!node.pop_weave_focus(wid.to_string()));
        node.set_weave_scope_mode(wid.to_string(), CollectionMode::Table);
        let table_view = node.weave_scope_view(wid.to_string());
        assert_eq!(table_view.active_mode, CollectionMode::Table);
        assert!(
            table_view.collection_tree.is_some(),
            "Table mode with 2 Workspace cards must produce collection_tree"
        );
    }

    #[test]
    fn test_weave_scope_orders_latest_activity_at_bottom() {
        let node = boot_ide_test_node("scope_latest_at_bottom");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "scope_order_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid_owned = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("scope_order_room"))
            .expect("room weave")
            .weave_id;
        let wid = wid_owned.as_str();

        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_alpha"]
                [name "alpha"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_beta"]
                [name "beta"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );

        // Two conversations under ws_alpha, each with a reply so both have rollups
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "conv_1"]
                [title "First conversation"]
                [part_of "ws_alpha"]
                [body "Older topic"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "reply_1"]
                [title "Reply 1"]
                [part_of "conv_1"]
                [body "Reply to first"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "conv_2"]
                [title "Second conversation"]
                [part_of "ws_alpha"]
                [body "Newer topic"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "reply_2"]
                [title "Reply 2"]
                [part_of "conv_2"]
                [body "Reply to second"]] association"#,
        );

        assert!(wait_until(2500, || node.weave_items(wid.to_string()).len() == 6));

        // Root projects: ws_alpha has newer descendant activity than ws_beta, so ws_alpha is at the bottom
        let root_view = node.weave_scope_view(wid.to_string());
        assert_eq!(root_view.items.len(), 2);
        assert!(
            find_node_by_id(&root_view.items[0].content, "ws_beta").is_some(),
            "older project ws_beta should appear above ws_alpha"
        );
        assert!(
            find_node_by_id(&root_view.items[1].content, "ws_alpha").is_some(),
            "most recently active project ws_alpha should appear at the bottom"
        );

        // Zoom into ws_alpha: conversations ordered chronologically with latest at bottom
        node.set_weave_focus(wid.to_string(), Some("ws_alpha".to_string()));
        let zoomed = node.weave_scope_view(wid.to_string());
        assert_eq!(zoomed.items.len(), 2);
        assert!(
            find_node_by_id(&zoomed.items[0].content, "conv_1").is_some(),
            "older conversation conv_1 should appear first (top)"
        );
        assert!(
            find_node_by_id(&zoomed.items[1].content, "conv_2").is_some(),
            "newer conversation conv_2 should appear last (bottom)"
        );

        // New reply inside conv_1 bumps conv_1 to the bottom as the latest active conversation
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "reply_1b"]
                [title "Reply 1b"]
                [part_of "conv_1"]
                [no_branch? ✅]
                [body "Fresh follow-up"]] association"#,
        );
        assert!(wait_until(2500, || node.weave_items(wid.to_string()).len() == 7));
        let bumped = node.weave_scope_view(wid.to_string());
        assert_eq!(bumped.items.len(), 2);
        assert!(
            find_node_by_id(&bumped.items[0].content, "conv_2").is_some(),
            "conv_2 should now be above conv_1"
        );
        assert!(
            find_node_by_id(&bumped.items[1].content, "conv_1").is_some(),
            "conv_1 should move to the bottom after receiving the latest reply"
        );

        // Starting a brand-new conversation (no children yet) preserves latest-at-bottom ordering
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Document"]
                [id "conv_3"]
                [title "Third conversation"]
                [part_of "ws_alpha"]
                [body "Brand new prompt"]] association"#,
        );
        assert!(wait_until(2500, || node.weave_items(wid.to_string()).len() == 8));
        // Auto-branching moves focus into conv_3; return to ws_alpha to check project listing
        node.set_weave_focus(wid.to_string(), Some("ws_alpha".to_string()));
        let with_new = node.weave_scope_view(wid.to_string());
        assert_eq!(with_new.items.len(), 3);
        assert!(find_node_by_id(&with_new.items[0].content, "conv_2").is_some());
        assert!(find_node_by_id(&with_new.items[1].content, "conv_1").is_some());
        assert!(find_node_by_id(&with_new.items[2].content, "conv_3").is_some());
    }

    #[test]
    fn test_branch_on_input_and_no_branch_override() {
        let node = boot_ide_test_node("branch_on_input");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "branch_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid_owned = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("branch_room"))
            .expect("room weave")
            .weave_id;
        let wid = wid_owned.as_str();

        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_subverse"]
                [name "subverse"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.to_string()).len() == 1));
        node.set_weave_focus(wid.to_string(), Some("ws_subverse".to_string()));

        // Control packet with [no_branch? ✅] stays focused on ws_subverse
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "AgyControl"]
                [action "set_model"]
                [value "pro"]
                [no_branch? ✅]] association"#,
        );
        assert!(wait_until(2000, || {
            node.weave_scope_view(wid.to_string()).items.len() == 1
        }));
        let v_ctrl = node.weave_scope_view(wid.to_string());
        assert_eq!(v_ctrl.focus_id.as_deref(), Some("ws_subverse"));
        assert_eq!(v_ctrl.items.len(), 1);

        // Normal text prompt on a branch_on_input? scope auto-zooms focus to the new prompt
        node.send_to_weave(wid.to_string(), "Fix bug in bridge".to_string());
        assert!(wait_until(2000, || {
            node.weave_scope_view(wid.to_string()).focus_id.as_deref() != Some("ws_subverse")
        }));
        let v_convo = node.weave_scope_view(wid.to_string());
        let convo_id = v_convo.focus_id.clone().expect("auto-branched convo focus_id");
        assert_eq!(v_convo.breadcrumbs.len(), 2);
        assert_eq!(v_convo.breadcrumbs[0].item_id, "ws_subverse");
        assert_eq!(v_convo.breadcrumbs[1].item_id, convo_id);
        assert!(v_convo.focused_header.is_some());

        // Follow-up text inside convo_id stays focused on convo_id without further branching
        node.send_to_weave(wid.to_string(), "Check unit tests too".to_string());
        assert!(wait_until(2000, || !node.weave_scope_view(wid.to_string()).items.is_empty()));
        let v_follow = node.weave_scope_view(wid.to_string());
        assert_eq!(v_follow.focus_id.as_deref(), Some(convo_id.as_str()));
        assert_eq!(v_follow.items.len(), 1);
    }

    #[test]
    fn test_orphaned_part_of_items_resurface_at_top_level() {
        let node = boot_ide_test_node("orphaned_part_of");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "orphan_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("orphan_room"))
            .expect("room weave")
            .weave_id;

        // Durable message whose parent `thought_expired` is missing / already GC'd
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Document"]
                [id "durable_reply_1"]
                [title "Durable Reply"]
                [part_of "thought_expired"]
                [body "Still readable after parent GC"]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.clone()).len() == 1));

        let root_view = node.weave_scope_view(wid.clone());
        assert_eq!(
            root_view.items.len(),
            1,
            "orphaned durable item must resurface at top level instead of vanishing"
        );
        assert!(find_node_by_id(&root_view.items[0].content, "durable_reply_1").is_some());

        // Once the parent exists, the child neatly nests under it instead of duplicating at top level
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Document"]
                [id "thought_expired"]
                [title "Parent Scope"]
                [scope? ✅]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.clone()).len() == 2));

        let nested_root = node.weave_scope_view(wid.clone());
        assert_eq!(nested_root.items.len(), 1);
        assert!(find_node_by_id(&nested_root.items[0].content, "thought_expired").is_some());

        node.set_weave_focus(wid.clone(), Some("thought_expired".to_string()));
        let zoomed = node.weave_scope_view(wid.clone());
        assert_eq!(zoomed.items.len(), 1);
        assert!(find_node_by_id(&zoomed.items[0].content, "durable_reply_1").is_some());
    }

    #[test]
    fn test_ephemeral_thinking_scope_does_not_trap_outbound_replies() {
        let node = boot_ide_test_node("thinking_scope_no_trap");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "thinking_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("thinking_room"))
            .expect("room weave")
            .weave_id;

        // 1. Top-level ephemeral Thinking card
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Thinking"]
                [id "thought_top"]
                [title "💭 Thinking…"]
                [scope? ✅]
                [no_branch? ✅]
                [half_life 3600]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.clone()).len() == 1));
        node.set_weave_focus(wid.clone(), Some("thought_top".to_string()));
        assert_eq!(
            node.weave_scope_view(wid.clone()).focus_id.as_deref(),
            Some("thought_top")
        );

        // Explicit part_of targeting the Thinking card (e.g. tool progress) stays inside it and leaves focus intact
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "ReplyText"]
                [id "tool_step_1"]
                [text "▶ web_search"]
                [part_of "thought_top"]
                [no_branch? ✅]
                [half_life 3600]] association"#,
        );
        assert!(wait_until(2000, || {
            node.weave_scope_view(wid.clone()).items.len() == 1
        }));
        assert_eq!(
            node.weave_scope_view(wid.clone()).focus_id.as_deref(),
            Some("thought_top")
        );

        // Sending a normal chat message while viewing `thought_top` posts at top level and pops focus back to root
        node.send_to_weave(wid.clone(), "Top-level follow-up".to_string());
        assert!(wait_until(2000, || {
            node.weave_scope_view(wid.clone()).focus_id.is_none()
        }));
        let root_after_top = node.weave_scope_view(wid.clone());
        assert_eq!(root_after_top.focus_id, None);
        assert_eq!(
            root_after_top.items.len(),
            2,
            "chat reply must land at top level beside thought_top, not nested inside it"
        );
        {
            let guard = node.inner.lock().unwrap();
            let w = guard.weaves.get(&wid).unwrap();
            let reply_rec = w
                .items
                .iter()
                .find(|r| r.item.emit().contains("Top-level follow-up"))
                .expect("top-level follow-up record");
            assert_eq!(
                extract_weave_item_meta(&reply_rec.id, &reply_rec.item).parent_id,
                None
            );
        }

        // 2. Thinking card nested inside a real conversation scope (`conv_1`)
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Document"]
                [id "conv_1"]
                [title "Real Thread"]
                [scope? ✅]] association"#,
        );
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Thinking"]
                [id "thought_nested"]
                [title "💭 Nested Thinking…"]
                [part_of "conv_1"]
                [scope? ✅]
                [no_branch? ✅]
                [half_life 3600]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.clone()).len() == 5));
        node.set_weave_focus(wid.clone(), Some("thought_nested".to_string()));

        node.send_to_weave(wid.clone(), "Thread follow-up".to_string());
        assert!(wait_until(2000, || {
            node.weave_scope_view(wid.clone()).focus_id.as_deref() == Some("conv_1")
        }));
        let conv_view = node.weave_scope_view(wid.clone());
        assert_eq!(conv_view.focus_id.as_deref(), Some("conv_1"));
        assert_eq!(
            conv_view.items.len(),
            2,
            "chat reply must land inside enclosing conv_1 beside thought_nested"
        );
        {
            let guard = node.inner.lock().unwrap();
            let w = guard.weaves.get(&wid).unwrap();
            let reply_rec = w
                .items
                .iter()
                .find(|r| r.item.emit().contains("Thread follow-up"))
                .expect("thread follow-up record");
            assert_eq!(
                extract_weave_item_meta(&reply_rec.id, &reply_rec.item)
                    .parent_id
                    .as_deref(),
                Some("conv_1")
            );
        }

        // 3. Stale focus_id pointing at a missing/GC'd item does not stamp a zombie part_of
        node.set_weave_focus(wid.clone(), Some("gc_deleted_scope".to_string()));
        node.send_to_weave(wid.clone(), "After GC reply".to_string());
        assert!(wait_until(2000, || {
            let guard = node.inner.lock().unwrap();
            guard
                .weaves
                .get(&wid)
                .is_some_and(|w| w.items.iter().any(|r| r.item.emit().contains("After GC reply")))
        }));
        {
            let guard = node.inner.lock().unwrap();
            let w = guard.weaves.get(&wid).unwrap();
            assert_eq!(w.focus_id, None);
            let reply_rec = w
                .items
                .iter()
                .find(|r| r.item.emit().contains("After GC reply"))
                .expect("after GC reply record");
            assert_eq!(
                extract_weave_item_meta(&reply_rec.id, &reply_rec.item).parent_id,
                None
            );
        }
    }

    #[test]
    fn test_peer_replace_and_snippet_materialization_live_and_hydrated() {
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let hub_db = std::env::temp_dir().join(format!("subverse_snip_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_snip_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_snip_b_{unique_ns}.db"));
        let _ = std::fs::remove_file(&hub_db);
        let _ = std::fs::remove_file(&db_a);
        let _ = std::fs::remove_file(&db_b);

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Node A".to_string(),
            Arc::new(MockHost),
        );
        let ks_b = Arc::new(Mutex::new(HashMap::new()));
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Node B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();
        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        introduce_via_qr(&node_a, &node_b, "Node B", "Node A", true);
        let a_root = node_a.public_identity().address;
        let b_root = node_b.public_identity().address;
        let dm_on_a = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let dm_on_b = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        // Initial AgentTurn + in-place [replace ✅] + Snippet patch + temp item + delete Snippet
        push_item_to_weave_input(
            &node_a,
            &dm_on_a,
            r#"[[type "AgentTurn"]
                [id "turn_1"]
                [replace ✅]
                [replace_key "turn_1"]
                [text "hello"]
                [status "streaming"]] association"#,
        );
        assert!(wait_until(6000, || node_b.weave_items(dm_on_b.clone()).len() == 1));

        push_item_to_weave_input(
            &node_a,
            &dm_on_a,
            r#"[[type "AgentTurn"]
                [id "turn_1"]
                [replace ✅]
                [replace_key "turn_1"]
                [text "hello world"]
                [status "streaming"]] association"#,
        );
        push_item_to_weave_input(
            &node_a,
            &dm_on_a,
            r#"[[type "Snippet"]
                [target "turn_1"]
                [code "[status] \"done\" assign"]] association"#,
        );
        push_item_to_weave_input(
            &node_a,
            &dm_on_a,
            r#"[[type "StatusNote"]
                [id "tmp_1"]
                [text "temporary indicator"]] association"#,
        );
        assert!(wait_until(6000, || {
            node_b
                .weave_items(dm_on_b.clone())
                .iter()
                .any(|it| collect_ui_text(&it.content).contains("temporary indicator"))
        }));
        push_item_to_weave_input(
            &node_a,
            &dm_on_a,
            r#"[[type "Snippet"]
                [target "tmp_1"]
                [op "delete"]
                [code ""]] association"#,
        );

        let live_ok = wait_until(6000, || {
            let items = node_b.weave_items(dm_on_b.clone());
            if items.len() != 1 {
                return false;
            }
            let txt = collect_ui_text(&items[0].content);
            txt.contains("hello world") && txt.contains("done") && !txt.contains("temporary indicator")
        });
        assert!(live_ok, "Node B live watcher must materialize replace, Snippet, and delete Snippet; got: {:?}", node_b.weave_items(dm_on_b.clone()));

        // Reopen Node B on same SQLite DB to verify `hydrate_weave_inputs_sync` chronological replay
        std::thread::sleep(Duration::from_millis(200));
        drop(node_b);
        let node_b_reopened = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Node B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );
        let hydrated_ok = wait_until(4000, || {
            let items = node_b_reopened.weave_items(dm_on_b.clone());
            if items.len() != 1 {
                return false;
            }
            let txt = collect_ui_text(&items[0].content);
            txt.contains("hello world") && txt.contains("done")
        });
        assert!(hydrated_ok, "hydrated weave after reopen must match live materialized state");

        drop(node_a);
        drop(node_b_reopened);
        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        let _ = std::fs::remove_file(&db_a);
        let _ = std::fs::remove_file(&db_b);
        let _ = std::fs::remove_file(&hub_db);
    }

    #[test]
    fn test_multihop_responds_to_relations() {
        let node = boot_ide_test_node("multihop_rel");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "rel_chain_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid_owned = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("branch_room"))
            .expect("room weave")
            .weave_id;
        let wid = wid_owned.as_str();

        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Note"] [id "m1"] [text "Root msg"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Note"] [id "m2"] [responds_to "m1"] [text "Reply 1"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Note"] [id "m3"] [responds_to "m2"] [text "Reply 2"]] association"#,
        );
        assert!(wait_until(3000, || node.weave_items(wid.to_string()).len() == 3));
        let got_2 = wait_until(2000, || {
            node.inspect_item_relations("m1".to_string()).responses.len() == 2
        });

        let rels = node.inspect_item_relations("m1".to_string());
        assert!(
            got_2 && rels.responses.len() == 2,
            "m1 must include transitive m2 and m3 replies, got {}: {:?}",
            rels.responses.len(),
            rels.responses
                .iter()
                .map(|r| r.id.clone())
                .collect::<Vec<_>>()
        );
        let m1_tree = node
            .inspect_item_by_handle_or_id("m1".to_string())
            .expect("m1 UiTree");
        assert_eq!(m1_tree.nodes[m1_tree.root as usize].response_count, 2);
    }

    #[test]
    fn test_headless_weave_scope_focus_mode_and_in_scope_parity() {
        let node = boot_ide_test_node("headless_scope_parity");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "scope_parity" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "room creation failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid_owned = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("scope_parity"))
            .expect("room weave")
            .weave_id;
        let wid = wid_owned.as_str();
        let wid_lit = serde_json::to_string(wid).unwrap();

        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Workspace"]
                [id "ws_subverse"]
                [name "subverse"]
                [scope? ✅]
                [branch_on_input? ✅]] association"#,
        );
        push_item_to_weave_input(
            &node,
            wid,
            r#"[[type "Note"]
                [id "convo_1"]
                [part_of "ws_subverse"]
                [text "Initial thread"]] association"#,
        );
        assert!(wait_until(2000, || node.weave_items(wid.to_string()).len() == 2));

        // 1. `weave-scope` at root sees 1 sliced item (`ws_subverse`) and its ScopeRollup
        let sc = node.eval_kcats(
            "workspace".to_string(),
            format!(r#"{wid_lit} weave-scope encodejson"#),
        );
        assert!(sc.ok, "weave-scope failed: {:?}", sc.error_message);
        let scope_json: serde_json::Value =
            serde_json::from_str(&node.stack_items_edn().join(" ").trim_matches('"').replace("\\\"", "\""))
                .unwrap_or_else(|_| {
                    let s = match node.inner.lock().unwrap().env.stack.front().unwrap() {
                        Item::String(st) => st.to_string(),
                        other => panic!("expected json string, got {other:?}"),
                    };
                    serde_json::from_str(&s).unwrap()
                });
        assert_eq!(scope_json["type"], "WeaveScope");
        assert!(scope_json["focus_id"].is_null() || scope_json["focus_id"] == serde_json::json!([]));
        assert_eq!(scope_json["items"].as_array().unwrap().len(), 1);
        assert_eq!(scope_json["rollups"].as_array().unwrap().len(), 1);
        assert_eq!(scope_json["rollups"][0]["target_id"], "ws_subverse");
        assert_eq!(scope_json["rollups"][0]["child_count"], 1);
        node.drop_slot(0);

        // 2. `node [weaves items]` keeps string unscoped (2) and scopes association (1)
        let it_r = node.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"[[weave {wid_lit}] [focus "ws_subverse"]] association node [weaves items] 🔍 🔀 ask liberator collect 🔀 🗑️ 📏"#
            ),
        );
        assert!(it_r.ok, "scoped weaves/items failed: {:?}", it_r.error_message);
        assert_eq!(node.stack_items_edn()[0], "1");
        node.drop_slot(0);

        // 3. Overlay `focus`, `scope-mode`, `scope`, `unfocus` drive WeaveScopeView in lockstep
        let f1 = node.eval_kcats(wid.to_string(), r#""ws_subverse" focus 🗑️"#.to_string());
        assert!(f1.ok, "overlay focus failed: {:?}", f1.error_message);
        assert_eq!(
            node.weave_scope_view(wid.to_string()).focus_id.as_deref(),
            Some("ws_subverse")
        );

        let m1 = node.eval_kcats(wid.to_string(), r#""table" scope-mode 🗑️"#.to_string());
        assert!(m1.ok, "overlay scope-mode failed: {:?}", m1.error_message);
        assert_eq!(
            node.weave_scope_view(wid.to_string()).active_mode,
            CollectionMode::Table
        );

        let u1 = node.eval_kcats(wid.to_string(), "unfocus 🗑️".to_string());
        assert!(u1.ok, "overlay unfocus failed: {:?}", u1.error_message);
        assert_eq!(node.weave_scope_view(wid.to_string()).focus_id, None);

        let f2 = node.eval_kcats(wid.to_string(), r#""ws_subverse" focus 🗑️ 🔳 focus 🗑️"#.to_string());
        assert!(f2.ok, "overlay root reset failed: {:?}", f2.error_message);
        assert_eq!(node.weave_scope_view(wid.to_string()).focus_id, None);

        // 4. Pure `in-scope` unwraps Message-wrapped scope card and sends [part_of "ws_subverse"]
        let is1 = node.eval_kcats(
            wid.to_string(),
            r#"[[type "Message"] [id "msg_wrap"]] association [content] [[type "Workspace"] [id "ws_subverse"]] association assign "Explain parity" in-scope send"#.to_string(),
        );
        assert!(is1.ok, "in-scope send failed: {:?}", is1.error_message);
        assert!(wait_until(2000, || node.weave_items(wid.to_string()).len() == 3));
        assert!(wait_until(2000, || {
            let scoped = node.eval_kcats(
                "workspace".to_string(),
                r#""ws_subverse" children graph-query 📏"#.to_string(),
            );
            let ok = scoped.ok && node.stack_items_edn().first().is_some_and(|s| s == "2");
            if !node.stack_items_edn().is_empty() {
                node.drop_slot(0);
            }
            ok
        }));
    }

    #[test]
    fn test_weaves_wait_wakes_immediately_on_weave_update_and_times_out_cleanly() {
        let node = boot_ide_test_node("weaves_wait");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "wait_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "room creation failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("wait_room"))
            .expect("room weave")
            .weave_id;

        let read_wait_seq_changed = |expr: String| -> (i64, bool) {
            let r = node.eval_kcats("workspace".to_string(), expr);
            assert!(r.ok, "weaves/wait failed: {:?}", r.error_message);
            let item = node.inner.lock().unwrap().env.stack.front().unwrap().clone();
            node.drop_slot(0);
            let entries = extract_assoc_entries(&item).unwrap();
            let seq = entries.get("seq").and_then(mapper::item_as_i64).unwrap();
            let ch = entries.get("changed?").is_some_and(axiom::is_truthy);
            (seq, ch)
        };

        // 1. Immediate poll with timeout_ms=0 returns current sequence without blocking
        let (s0, ch0) = read_wait_seq_changed(
            "[[timeout_ms 0]] association node [weaves wait] 🔍 🔀 ask 📤 •🗑️".to_string(),
        );
        assert!(s0 >= 1 && !ch0);

        // 2. Short wait at current sequence times out cleanly with changed? = false
        let (s1, ch1) = read_wait_seq_changed(format!(
            "[[since {s0}] [timeout_ms 40]] association node [weaves wait] 🔍 🔀 ask 📤 •🗑️"
        ));
        assert_eq!(s1, s0);
        assert!(!ch1);

        // 3. Pushing an item into the room weave wakes `weaves/wait` immediately
        let n_clone = Arc::clone(&node);
        let wid_clone = wid.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(40));
            n_clone.send_to_weave(wid_clone, "wake up".to_string());
        });
        let started = std::time::Instant::now();
        let (s2, ch2) = read_wait_seq_changed(format!(
            "[[since {s0}] [timeout_ms 5000]] association node [weaves wait] 🔍 🔀 ask 📤 •🗑️"
        ));
        assert!(ch2, "expected weaves/wait to wake with changed?=true");
        assert!(s2 > s0, "expected incremented weave sequence");
        assert!(
            started.elapsed() < std::time::Duration::from_millis(1500),
            "expected prompt wake, took {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn test_weave_item_notify_override_only_notifies_on_final_response_and_suppresses_backup_status() {
        struct RecordingHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
            notifications: Mutex<Vec<NotificationPayload>>,
        }
        impl RecordingHost {
            fn new() -> Self {
                Self {
                    store: Mutex::new(HashMap::new()),
                    notifications: Mutex::new(Vec::new()),
                }
            }
            fn take_notifications(&self) -> Vec<NotificationPayload> {
                std::mem::take(&mut *self.notifications.lock().unwrap())
            }
        }
        impl PlatformHost for RecordingHost {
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
                MockHost.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
                OsPermissionStatus::Unsupported
            }
            fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
                false
            }
            fn stop_os_domain(&self, _domain: OsDataDomain) {}
            fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
                false
            }
            fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
                false
            }
            fn on_event(&self, event: NodeEvent) {
                if let NodeEvent::Notify { notification } = event {
                    self.notifications.lock().unwrap().push(notification);
                }
            }
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_nhub_ov_{unique_ns}.db"));
        let db_bridge = std::env::temp_dir().join(format!("subverse_nbridge_ov_{unique_ns}.db"));
        let db_user = std::env::temp_dir().join(format!("subverse_nuser_ov_{unique_ns}.db"));

        let bridge_host = Arc::new(RecordingHost::new());
        let user_host = Arc::new(RecordingHost::new());

        let bridge_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bridge.to_string_lossy().to_string(),
            "Antigravity".to_string(),
            bridge_host,
        );
        let user_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_user.to_string_lossy().to_string(),
            "UserNode".to_string(),
            user_host.clone(),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(bridge_node.connect_relay(hub_addr.clone()).ok);
        assert!(user_node.connect_relay(hub_addr.clone()).ok);

        introduce_via_qr(&bridge_node, &user_node, "UserNode", "Antigravity", true);
        let dm_on_bridge = bridge_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "UserNode")
            .expect("DM weave on bridge")
            .weave_id;
        let dm_on_user = user_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "Antigravity")
            .expect("DM weave on user")
            .weave_id;

        user_node.set_active_foreground_weave(None);
        let _ = user_host.take_notifications();

        let send_bridge = |expr: &str| {
            let wid_lit = serde_json::to_string(&dm_on_bridge).unwrap();
            let res = bridge_node.eval_kcats(
                "workspace".to_string(),
                format!("node [weaves input] 🔍 {wid_lit} ask 📤 •🗑️ {expr} 📮 🗑️"),
            );
            assert!(res.ok, "bridge send failed ({expr}): {:?}", res.error_message);
        };

        // Workspace card, intermediate streaming Documents, ToolApprovalRequest, & BackupStatus -> 0 notifications
        send_bridge(
            r#"[[type "Workspace"] [id "ws_sub"] [title "subverse"] [notify 🔳] [replace ✅] [replace_key "ws_sub"]] association"#,
        );
        send_bridge(
            r#"[[type "Document"] [id "turn_1"] [title "Antigravity (subverse)"] [body "_Thinking…_"] [notify 🔳] [replace ✅] [replace_key "turn_1"]] association"#,
        );
        send_bridge(
            r#"[[type "Document"] [id "turn_1"] [title "Antigravity (subverse)"] [body "Running checks..."] [notify 🔳] [replace ✅] [replace_key "turn_1"]] association"#,
        );
        send_bridge(
            r#"[[type "ToolApprovalRequest"] [id "req_1"] [tool "run_command"] [command "ls"] [notify 🔳] [replace ✅] [replace_key "req_1"]] association"#,
        );
        send_bridge(
            r#"[[type "BackupStatus"] [id "bs_1"] [pinned_streams 2] [stored_bytes 1024]] association"#,
        );

        assert!(
            wait_until(8000, || user_node.weave_items(dm_on_user.clone()).len() >= 4),
            "user node did not receive suppressed DM items in time (got {})",
            user_node.weave_items(dm_on_user.clone()).len()
        );
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            user_host.take_notifications().is_empty(),
            "expected 0 notifications for Workspace / intermediate drafts / ToolApprovalRequest / BackupStatus"
        );

        // Final Document replacement with `[notify ✅]` and `[summary "..."]` -> exactly 1 notification
        send_bridge(
            r#"[[type "Document"] [id "turn_1"] [title "Antigravity (subverse)"] [summary "Final answer ready."] [body "Here is the complete explanation."] [notify ✅] [replace ✅] [replace_key "turn_1"]] association"#,
        );

        let mut notifs = Vec::new();
        for _ in 0..80 {
            notifs.extend(user_host.take_notifications());
            if !notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(notifs.len(), 1, "expected exactly 1 notification on final response");
        assert!(
            notifs[0].body.contains("Final answer ready."),
            "expected summary excerpt in notification body, got: {:?}",
            notifs[0].body
        );

        for p in [&hub_db, &db_bridge, &db_user] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn test_out_of_order_snippets_and_replacements_converge_deterministically() {
        let node = boot_ide_test_node("ooo_snippets");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "ooo_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "room creation failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("ooo_room"))
            .expect("room weave")
            .weave_id;

        let base_ws = parse_kcats_literal(
            r#"[[type "Message"]
                [id "m_ws_0"]
                [sent_at 50]
                [replace ✅]
                [replace_key "ws_sub"]
                [content [[type "Workspace"]
                          [id "ws_sub"]
                          [status "awaiting approval"]
                          [model "auto"]
                          [effort "high"]
                          [policy "confirm"]
                          [replace ✅]
                          [replace_key "ws_sub"]]]]"#,
        );
        {
            let mut g = node.inner.lock().unwrap();
            let w = g.weaves.get_mut(&wid).unwrap();
            let (ins, _) = insert_or_replace_weave_record(
                &node.db_path,
                w,
                "m_ws_0".to_string(),
                50,
                base_ws,
                Some("seq:s1:0".to_string()),
            );
            assert!(ins);
        }

        // 1. Newer status ("idle" at t=200) arrives BEFORE older status ("thinking" at t=100)
        block_on_tokio(async {
            let _ = apply_logged_snippet_on_node_async(
                &node,
                &wid,
                "ws_sub",
                "seq:s1:000000000002".to_string(),
                None,
                r#"[status] "idle" assign"#.to_string(),
                200,
            )
            .await;
            let _ = apply_logged_snippet_on_node_async(
                &node,
                &wid,
                "ws_sub",
                "seq:s1:000000000001".to_string(),
                None,
                r#"[status] "thinking" assign"#.to_string(),
                100,
            )
            .await;
        });

        let check_ws_field = |field: &str| -> String {
            let g = node.inner.lock().unwrap();
            let w = g.weaves.get(&wid).unwrap();
            let rec = w.items.iter().find(|r| r.id == "ws_sub").unwrap();
            let (inner, _, _) = unwrap_snippet_base_entity(&rec.item);
            extract_assoc_entries(&inner.unwrap())
                .and_then(|e| e.get(field).and_then(item_as_str))
                .unwrap_or_default()
        };
        assert_eq!(
            check_ws_field("status"),
            "idle",
            "late t=100 thinking snippet must not clobber t=200 idle status"
        );

        // 2. Multi-field snippets arriving out of order ([300 policy=strict], [100 model=pro], [200 effort=medium])
        // Note: re-use distinct timestamps after t=200 -> reset base to t=500, then send t=800, 600, 700
        let base_ws_2 = parse_kcats_literal(
            r#"[[type "Message"]
                [id "m_ws_1"]
                [sent_at 500]
                [replace ✅]
                [replace_key "ws_ctrl"]
                [content [[type "Workspace"]
                          [id "ws_ctrl"]
                          [model "auto"]
                          [effort "high"]
                          [policy "confirm"]
                          [replace ✅]
                          [replace_key "ws_ctrl"]]]]"#,
        );
        {
            let mut g = node.inner.lock().unwrap();
            let w = g.weaves.get_mut(&wid).unwrap();
            let (ins, _) = insert_or_replace_weave_record(
                &node.db_path,
                w,
                "m_ws_1".to_string(),
                500,
                base_ws_2,
                Some("seq:s1:3".to_string()),
            );
            assert!(ins);
        }
        block_on_tokio(async {
            let _ = apply_logged_snippet_on_node_async(
                &node,
                &wid,
                "ws_ctrl",
                "seq:s1:000000000006".to_string(),
                None,
                r#"[policy] "strict" assign"#.to_string(),
                800,
            )
            .await;
            let _ = apply_logged_snippet_on_node_async(
                &node,
                &wid,
                "ws_ctrl",
                "seq:s1:000000000004".to_string(),
                None,
                r#"[model] "pro" assign"#.to_string(),
                600,
            )
            .await;
            let _ = apply_logged_snippet_on_node_async(
                &node,
                &wid,
                "ws_ctrl",
                "seq:s1:000000000005".to_string(),
                None,
                r#"[effort] "medium" assign"#.to_string(),
                700,
            )
            .await;
        });
        let check_ctrl_field = |field: &str| -> String {
            let g = node.inner.lock().unwrap();
            let w = g.weaves.get(&wid).unwrap();
            let rec = w.items.iter().find(|r| r.id == "ws_ctrl").unwrap();
            let (inner, _, _) = unwrap_snippet_base_entity(&rec.item);
            extract_assoc_entries(&inner.unwrap())
                .and_then(|e| e.get(field).and_then(item_as_str))
                .unwrap_or_default()
        };
        assert_eq!(check_ctrl_field("model"), "pro");
        assert_eq!(check_ctrl_field("effort"), "medium");
        assert_eq!(check_ctrl_field("policy"), "strict");

        // 3. Stale `[replace ✅]` Document (t=400) arriving after newer `[replace ✅]` Document (t=500) is ignored
        let doc_final = parse_kcats_literal(
            r#"[[type "Message"]
                [id "m_doc_final"]
                [sent_at 500]
                [replace ✅]
                [replace_key "turn_ooo"]
                [content [[type "Document"]
                          [id "turn_ooo"]
                          [body "Final complete answer"]
                          [notify ✅]
                          [replace ✅]
                          [replace_key "turn_ooo"]]]]"#,
        );
        let doc_stale = parse_kcats_literal(
            r#"[[type "Message"]
                [id "m_doc_stale"]
                [sent_at 400]
                [replace ✅]
                [replace_key "turn_ooo"]
                [content [[type "Document"]
                          [id "turn_ooo"]
                          [body "_Thinking…_"]
                          [notify 🔳]
                          [replace ✅]
                          [replace_key "turn_ooo"]]]]"#,
        );
        {
            let mut g = node.inner.lock().unwrap();
            let w = g.weaves.get_mut(&wid).unwrap();
            assert!(
                insert_or_replace_weave_record(
                    &node.db_path,
                    w,
                    "m_doc_final".to_string(),
                    500,
                    doc_final,
                    Some("seq:s1:7".to_string()),
                )
                .0
            );
            assert!(
                !insert_or_replace_weave_record(
                    &node.db_path,
                    w,
                    "m_doc_stale".to_string(),
                    400,
                    doc_stale,
                    Some("seq:s1:8".to_string()),
                )
                .0
            );
            let rec = w.items.iter().find(|r| r.id == "turn_ooo").unwrap();
            let (inner, _, _) = unwrap_snippet_base_entity(&rec.item);
            let body = extract_assoc_entries(&inner.unwrap())
                .and_then(|e| e.get("body").and_then(item_as_str))
                .unwrap_or_default();
            assert_eq!(body, "Final complete answer");
        }
    }

    #[test]
    fn reply_text_replace_half_life_and_live_doc_reader() {
        let node = boot_ide_test_node("reply_text_hl_doc_reader");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "step_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "room creation failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("step_room"))
            .expect("room weave")
            .weave_id;
        node.set_active_foreground_weave(Some(wid.clone()));

        let wid_lit = serde_json::to_string(&wid).unwrap();
        let send_room = |expr: &str| {
            let res = node.eval_kcats(
                "workspace".to_string(),
                format!("node [weaves input] 🔍 {wid_lit} ask 📤 •🗑️ {expr} 📮 🗑️"),
            );
            assert!(res.ok, "room send failed ({expr}): {:?}", res.error_message);
        };

        // 1. ReplyText with replace ✅ + replace_key + half_life + no_branch? hoists metadata and replaces in-place
        send_room(
            r#"[[type "ReplyText"] [id "step_1"] [text "💭 Thinking step 1..."] [no_branch? ✅] [notify 🔳] [half_life 3600] [replace ✅] [replace_key "step_1"]] association"#,
        );
        send_room(
            r#"[[type "ReplyText"] [id "step_1"] [text "💭 Thinking done."] [no_branch? ✅] [notify 🔳] [half_life 3600] [replace ✅] [replace_key "step_1"]] association"#,
        );
        {
            let g = node.inner.lock().unwrap();
            let w = g.weaves.get(&wid).unwrap();
            assert_eq!(w.items.len(), 1, "ReplyText replace should keep 1 record, got {}", w.items.len());
            let entries = extract_assoc_entries(&w.items[0].item).expect("message entries");
            assert_eq!(entries.get("content").and_then(item_as_str).as_deref(), Some("💭 Thinking done."));
            assert_eq!(entries.get("half_life").and_then(mapper::item_as_i64), Some(3600));
            assert!(entries.get("no_branch?").is_some_and(axiom::is_truthy));
            assert!(entries.get("notify").is_some_and(|v| !axiom::is_truthy(v)));
            assert_eq!(entries.get("replace_key").and_then(item_as_str).as_deref(), Some("step_1"));
        }

        // 2. Open Document handle resolves live updates when inspected by either doc_id OR initial handle
        send_room(
            r#"[[type "Document"] [id "doc_live_1"] [title "Live Doc"] [body "Draft v1"] [notify 🔳] [replace ✅] [replace_key "doc_live_1"]] association"#,
        );
        let weave_items = node.weave_items(wid.clone());
        let doc_item = weave_items
            .iter()
            .rev()
            .find(|wi| {
                let root = &wi.content.nodes[wi.content.root as usize];
                matches!(&root.kind, UiKind::Message { .. })
                    && wi.content.nodes.iter().any(|n| matches!(&n.kind, UiKind::Document { doc_id, .. } if doc_id == "doc_live_1"))
            })
            .expect("live doc weave item");
        let doc_node = doc_item
            .content
            .nodes
            .iter()
            .find(|n| matches!(&n.kind, UiKind::Document { doc_id, .. } if doc_id == "doc_live_1"))
            .unwrap();
        let initial_handle = doc_node
            .item_handle
            .clone()
            .or_else(|| doc_item.content.nodes[doc_item.content.root as usize].item_handle.clone())
            .expect("document item_handle");

        send_room(
            r#"[[type "Document"] [id "doc_live_1"] [title "Live Doc"] [body "Final v2"] [notify ✅] [replace ✅] [replace_key "doc_live_1"]] association"#,
        );

        for lookup in ["doc_live_1".to_string(), initial_handle] {
            let tree = node.inspect_item_by_handle_or_id(lookup.clone()).expect("live tree");
            let root = &tree.nodes[tree.root as usize];
            match &root.kind {
                UiKind::Document { raw_markdown, .. } => {
                    assert_eq!(raw_markdown, "Final v2", "lookup {lookup} returned stale markdown");
                }
                other => panic!("expected UiKind::Document for {lookup}, got {other:?}"),
            }
        }

        // 3. Per-node half_life override is honored by measure_stream_for_backup
        let sr = node.eval_kcats(
            "workspace".to_string(),
            r#""Step Log" stream 👥 stream-info [id] 🔍 🔀 [[type Message] [id "s1"] [half_life 3600] [content "step"]] association 📮 🗑️"#.to_string(),
        );
        assert!(sr.ok, "step stream write failed: {:?}", sr.error_message);
        let step_sid = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .expect("step stream sid");
        node.drop_slot(0);
        let shared = kcats_db::open_shared_store(&node.db_path).expect("shared store");
        let store = shared.lock().unwrap();
        let schema_hl = load_schema_half_lives(&store);
        let (measured_hl, _, _) = measure_stream_for_backup(&store, &step_sid, "data", &schema_hl, 0);
        assert_eq!(measured_hl, 3600);
    }

    #[test]
    fn test_backup_target_blind_follow_spec_only_tags_true_root_streams() {
        let root_id = [0x42u8; 32];
        let root_sid = encode_b64(&root_id);
        let make_record = |stream_id: &str, pubkey: [u8; 32], encrypted: bool| BackupTargetRecord {
            stream_id: stream_id.to_string(),
            pubkey: pubkey.to_vec(),
            root_id: Some(root_id),
            script_hash: Some(root_id),
            encrypted,
            tier: "pinned".to_string(),
            half_life: 0,
            estimated_bytes: 1024,
            updated_at_ms: 1,
        };

        // Case A: true root stream (unencrypted, script_hash == root_id, pubkey == root_id,
        // stream_id == encode_b64(root_id)) must be tagged [kind "root"].
        let spec_a = make_record(&root_sid, root_id, false).to_blind_follow_spec();
        let entries_a = extract_assoc_entries(&spec_a).expect("assoc");
        assert_eq!(
            entries_a.get("kind").and_then(item_as_str).as_deref(),
            Some("root")
        );

        // Cases B-D: non-root stream_id, encrypted stream, or mismatched pubkey must omit "kind".
        for record in [
            make_record("lgiKC-FjqMdjQEj9KgCgS8KRkO1o8acCTYm19wc2ZxE", root_id, false),
            make_record(&root_sid, root_id, true),
            make_record(&root_sid, [0x99u8; 32], false),
        ] {
            let spec = record.to_blind_follow_spec();
            let entries = extract_assoc_entries(&spec).expect("assoc");
            assert!(entries.get("kind").is_none());
        }
    }

    #[test]
    fn gc_node_pipes_swap_semantics_now_promise_and_periodic_worker() {
        let node = boot_ide_test_node("gc_pipes_and_periodic");

        // 1. Verify `node [gc threshold]` swap semantics: `[]` reads, `[10]` resets & returns old, `[inc]` increments & returns old
        let swap_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            node [gc threshold] 🔍 [] ask 📤 •🗑️
            node [gc threshold] 🔍 [10] ask 📤 •🗑️
            node [gc threshold] 🔍 [inc] ask 📤 •🗑️
            node [gc threshold] 🔍 [7] ask 📤 •🗑️
            node [gc threshold] 🔍 [] ask 📤 •🗑️
            [t4 t3 t2 t1 t0] label
            "#
            .to_string(),
        );
        assert!(swap_res.ok, "threshold swap failed: {:?}", swap_res.error_message);
        {
            let g = node.inner.lock().unwrap();
            let entries = extract_assoc_entries(g.env.stack.front().expect("assoc")).expect("assoc");
            assert_eq!(entries.get("t0").and_then(mapper::item_as_i64), Some(7));
            assert_eq!(entries.get("t1").and_then(mapper::item_as_i64), Some(7));
            assert_eq!(entries.get("t2").and_then(mapper::item_as_i64), Some(10));
            assert_eq!(entries.get("t3").and_then(mapper::item_as_i64), Some(11));
            assert_eq!(entries.get("t4").and_then(mapper::item_as_i64), Some(7));
        }
        node.drop_slot(0);

        // 2. Verify `node [gc space-pct]` defaults to `🔳` (constant mode) and swaps cleanly
        let sp_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            node [gc space-pct] 🔍 [] ask 📤 •🗑️
            node [gc space-pct] 🔍 [15] ask 📤 •🗑️
            node [gc space-pct] 🔍 [🔳] ask 📤 •🗑️
            node [gc space-pct] 🔍 [] ask 📤 •🗑️
            [s3 s2 s1 s0] label
            "#
            .to_string(),
        );
        assert!(sp_res.ok, "space-pct swap failed: {:?}", sp_res.error_message);
        {
            let g = node.inner.lock().unwrap();
            let entries = extract_assoc_entries(g.env.stack.front().expect("assoc")).expect("assoc");
            assert!(matches!(entries.get("s0"), Some(Item::List(l)) if l.is_empty()));
            assert!(matches!(entries.get("s1"), Some(Item::List(l)) if l.is_empty()));
            assert_eq!(entries.get("s2").and_then(mapper::item_as_i64), Some(15));
            assert!(matches!(entries.get("s3"), Some(Item::List(l)) if l.is_empty()));
        }
        node.drop_slot(0);

        // 3. Falsy payload to `node [gc now]` is a no-op returning `🔳`
        let noop_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [gc now] 🔍 🔳 ask 📤 •🗑️"#.to_string(),
        );
        assert!(noop_res.ok);
        {
            let g = node.inner.lock().unwrap();
            assert!(matches!(g.env.stack.front(), Some(Item::List(l)) if l.is_empty()));
        }
        node.drop_slot(0);

        // 4. Populate old & coupled nodes, then send truthy `✅` to `node [gc now]` and inspect `GcStats`
        let seed_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            "GcTestStream" stream stream-info [id] 🔍
            👥 [[type "EmailMessage"] [id "em_star"] [subject "Keep"] [sent_at "2020-01-01T00:00:00Z"] [is_starred ✅]] graph-node 🗑️
            👥 [[type "Message"] [id "msg_star_half"] [text "Protected by co_expire"] [timestamp "2020-01-01T00:00:00Z"]] graph-node 🗑️
            👥 [[source "em_star"] [relation "composed_of"] [target "msg_star_half"]] graph-edge 🗑️
            👥 [[type "Message"] [id "msg_expired_1"] [text "Old ephemeral"] [timestamp "2020-01-01T00:00:00Z"]] graph-node 🗑️
            [[type "Message"] [id "msg_fresh_1"] [text "Fresh chat"] [timestamp "2099-01-01T00:00:00Z"]] graph-node 🗑️
            "#
            .to_string(),
        );
        assert!(seed_res.ok, "seed failed: {:?}", seed_res.error_message);

        let now_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [gc now] 🔍 ✅ ask 📤 •🗑️"#.to_string(),
        );
        assert!(now_res.ok, "gc now failed: {:?}", now_res.error_message);
        {
            let g = node.inner.lock().unwrap();
            let stats = extract_assoc_entries(g.env.stack.front().expect("GcStats")).expect("assoc");
            assert_eq!(stats.get("type").and_then(item_as_str).as_deref(), Some("GcStats"));
            assert_eq!(stats.get("nodes_expired").and_then(mapper::item_as_i64), Some(1));
            assert!(stats.get("db_bytes").and_then(mapper::item_as_i64).unwrap_or(0) > 0);
            assert!(stats.get("free_disk_bytes").and_then(mapper::item_as_i64).unwrap_or(0) > 0);
        }
        node.drop_slot(0);

        // Verify `em_star`, `msg_star_half`, and `msg_fresh_1` survived while `msg_expired_1` expired
        let check_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[m? Message]] [[mid m?.id]] graph-query
            [[mid] 🔍] 🚜 ▶️ 🔳 sort
            "#
            .to_string(),
        );
        assert!(check_res.ok, "check_res failed: {:?}", check_res.error_message);
        {
            let g = node.inner.lock().unwrap();
            let Item::List(ids) = g.env.stack.front().expect("list") else {
                panic!("expected list of Message IDs");
            };
            let strs: Vec<String> = ids.iter().filter_map(item_as_str).collect();
            assert!(strs.contains(&"msg_star_half".to_string()), "got {strs:?}");
            assert!(strs.contains(&"msg_fresh_1".to_string()), "got {strs:?}");
            assert!(!strs.contains(&"msg_expired_1".to_string()), "got {strs:?}");
        }
        node.drop_slot(0);

        // 5. Verify periodic background GC job runs automatically when `interval` is swapped to `1` second
        let seed2 = node.eval_kcats(
            "workspace".to_string(),
            r#"
            "GcTestStream" stream stream-info [id] 🔍
            [[type "Message"] [id "msg_periodic_old"] [text "Sweep me on timer"] [timestamp "2020-01-01T00:00:00Z"]] graph-node 🗑️
            node [gc interval] 🔍 [1] ask 📤 •🗑️ 🗑️
            "#
            .to_string(),
        );
        assert!(seed2.ok, "periodic seed failed: {:?}", seed2.error_message);

        let mut swept = false;
        for _ in 0..25 {
            std::thread::sleep(Duration::from_millis(120));
            let q = node.eval_kcats(
                "workspace".to_string(),
                r#"[[m? Message [[id "msg_periodic_old"]]]] [[mid m?.id]] graph-query 📏"#.to_string(),
            );
            assert!(q.ok);
            let cnt = node
                .inner
                .lock()
                .unwrap()
                .env
                .stack
                .front()
                .and_then(mapper::item_as_i64)
                .unwrap_or(1);
            node.drop_slot(0);
            if cnt == 0 {
                swept = true;
                break;
            }
        }
        assert!(swept, "periodic background GC job did not sweep expired node within 3s");
    }

    #[test]
    fn ephemeral_peering_relay_metrics_and_human_readable_recent_syncs() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_eph_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_eph_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_eph_b_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        struct BatteryClientHost {
            inner: SharedKeystoreHost,
        }
        impl PlatformHost for BatteryClientHost {
            fn network_state(&self) -> HostNetworkState {
                self.inner.network_state()
            }
            fn power_state(&self) -> HostPowerState {
                HostPowerState {
                    source: "battery".to_string(),
                    level: Some(80),
                    charging: false,
                    saver: false,
                }
            }
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                self.inner.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.inner.secure_get(key)
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.inner.secure_set(key, value)
            }
            fn set_multicast_lock(&self, enabled: bool) {
                self.inner.set_multicast_lock(enabled);
            }
            fn launch_payment_uri(&self, uri: String) -> bool {
                self.inner.launch_payment_uri(uri)
            }
            fn os_permission_status(&self, domain: OsDataDomain) -> OsPermissionStatus {
                self.inner.os_permission_status(domain)
            }
            fn ensure_os_domain_started(&self, domain: OsDataDomain) -> bool {
                self.inner.ensure_os_domain_started(domain)
            }
            fn stop_os_domain(&self, domain: OsDataDomain) {
                self.inner.stop_os_domain(domain);
            }
            fn present_native_add_contact(&self, contact: NativeContactRecord) -> bool {
                self.inner.present_native_add_contact(contact)
            }
            fn present_native_add_calendar_event(&self, event: NativeCalendarEventRecord) -> bool {
                self.inner.present_native_add_calendar_event(event)
            }
            fn on_event(&self, event: NodeEvent) {
                self.inner.on_event(event);
            }
        }

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(BatteryClientHost {
                inner: SharedKeystoreHost { store: ks_a },
            }),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(BatteryClientHost {
                inner: SharedKeystoreHost { store: ks_b },
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        std::thread::sleep(Duration::from_millis(500));

        let alice_status = alice.peer_mesh_status();
        assert_eq!(alice_status.active_relays_for_us.len(), 1);
        assert_eq!(alice_status.active_relays_for_us[0].host_label, "127.0.0.1");
        assert!(alice_status.reachability_label.contains("1 Relay"));
        assert!(alice.saved_relays().contains(&hub_addr));

        let hub_info = block_on_tokio(kcats_p2p::peer_runtime_info(hub_peer).into_future())
            .expect("hub_info");
        assert!(
            hub_info.relaying_for_others_peers >= 2,
            "expected hub relaying_for_others_peers >= 2, got {}",
            hub_info.relaying_for_others_peers
        );

        introduce_via_qr(&alice, &bob, "Bob", "Alice", true);
        let b_root = bob.public_identity().address;
        let peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        alice.send_to_weave(peer_wid, "Hello over ephemeral mesh!".to_string());

        let mut saw_human_label = false;
        for _ in 0..35 {
            let st_a = alice.peer_mesh_status();
            let st_b = bob.peer_mesh_status();
            let has_label = st_a
                .recent_syncs
                .iter()
                .chain(st_b.recent_syncs.iter())
                .any(|s| s.label == "Bob" || s.label == "Alice");
            if has_label {
                saw_human_label = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            saw_human_label,
            "expected human-readable DM weave label in recent_syncs: alice={:?} bob={:?}",
            alice.peer_mesh_status().recent_syncs,
            bob.peer_mesh_status().recent_syncs
        );

        assert!(alice.remove_saved_relay(hub_addr.clone()).ok);
        assert!(!alice.saved_relays().contains(&hub_addr));
        std::thread::sleep(Duration::from_millis(200));
        let after_rm = alice.peer_mesh_status();
        assert!(
            after_rm.active_relays_for_us.is_empty(),
            "expected empty active_relays_for_us after remove_saved_relay({hub_addr}), got {:?} saved={:?}",
            after_rm.active_relays_for_us,
            alice.saved_relays()
        );
    }

    #[test]
    fn parcel_creates_shared_followed_stream_from_name_or_object_and_sends_to_convo() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_a = std::env::temp_dir().join(format!("subverse_parcel_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_parcel_b_{unique_ns}.db"));
        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(SharedKeystoreHost { store: ks_a }),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost { store: ks_b }),
        );
        introduce_via_qr(&alice, &bob, "Bob", "Alice", true);
        let b_root = bob.public_identity().address;
        let dm_b_on_a = format!("peer:{}", &b_root[..16.min(b_root.len())]);

        // 1. String name -> shared, followed StreamIn pipe with StreamMeta title, draggable to Convo.
        let r1 = alice.eval_kcats("workspace".to_string(), r#""Trip Photos" parcel"#.to_string());
        assert!(r1.ok, "string parcel failed: {:?}", r1.error_message);
        let sid1 = {
            let guard = alice.inner.lock().unwrap();
            let top = guard.env.stack.front().expect("StreamIn on ToS");
            match top {
                Item::StreamIn(s) => s.stream_id.clone(),
                other => panic!("expected StreamIn pipe from string parcel, got {other:?}"),
            }
        };
        {
            let shared = kcats_db::open_shared_store(&alice.db_path).unwrap();
            let store = shared.lock().unwrap();
            let followed = store.list_followed_streams().unwrap();
            let entry = followed.iter().find(|(s, _)| s == &sid1);
            assert_eq!(entry, Some(&(sid1.clone(), true)), "parcel stream must be followed with share=true");
        }
        // Drag directly to Convo (slot 0 -> DM with Bob).
        let send1 = alice.send_stack_slot_to_weave(0, dm_b_on_a.clone());
        assert!(send1.ok, "sending string parcel to convo failed: {:?}", send1.error_message);

        // 2. Content object with title -> StreamMeta titled "Field Note" + Note appended, followed & shared.
        let r2 = alice.eval_kcats(
            "workspace".to_string(),
            r#"[[type Note] [id "n_parcel_1"] [title "Field Note"] [text "Packaged!"]] association parcel"#.to_string(),
        );
        assert!(r2.ok, "object parcel failed: {:?}", r2.error_message);
        let sid2 = {
            let guard = alice.inner.lock().unwrap();
            let top = guard.env.stack.front().expect("StreamIn on ToS");
            match top {
                Item::StreamIn(s) => s.stream_id.clone(),
                other => panic!("expected StreamIn pipe from object parcel, got {other:?}"),
            }
        };
        assert_ne!(sid1, sid2);
        {
            let shared = kcats_db::open_shared_store(&alice.db_path).unwrap();
            let store = shared.lock().unwrap();
            let followed = store.list_followed_streams().unwrap();
            assert_eq!(
                followed.iter().find(|(s, _)| s == &sid2),
                Some(&(sid2.clone(), true)),
                "object parcel stream must be followed with share=true"
            );
        }
        let q_meta = alice.eval_kcats(
            "workspace".to_string(),
            format!(r#"[[s? StreamMeta [[_stream_id "{sid2}"]]]] [s?.title] graph-query encodejson"#),
        );
        assert!(q_meta.ok, "query StreamMeta failed: {:?}", q_meta.error_message);
        let meta_json = {
            let guard = alice.inner.lock().unwrap();
            guard.env.stack.front().and_then(item_as_str).unwrap_or_default()
        };
        assert!(
            meta_json.contains("Field Note"),
            "expected StreamMeta title 'Field Note', got {meta_json:?}"
        );
        alice.drop_slot(0);
        let q_note = alice.eval_kcats(
            "workspace".to_string(),
            format!(r#"[[n? Note [[_stream_id "{sid2}"]]]] [n?.text] graph-query encodejson"#),
        );
        assert!(q_note.ok, "query Note failed: {:?}", q_note.error_message);
        let note_json = {
            let guard = alice.inner.lock().unwrap();
            guard.env.stack.front().and_then(item_as_str).unwrap_or_default()
        };
        assert!(
            note_json.contains("Packaged!"),
            "expected appended Note 'Packaged!' in parcel stream, got {note_json:?}"
        );
        alice.drop_slot(0);

        // 3. Existing StreamIn pipe -> idempotent follow+share, returns same stream.
        let r3 = alice.eval_kcats("workspace".to_string(), "parcel".to_string());
        assert!(r3.ok, "pipe parcel failed: {:?}", r3.error_message);
        let sid3 = {
            let guard = alice.inner.lock().unwrap();
            match guard.env.stack.front() {
                Some(Item::StreamIn(s)) => s.stream_id.clone(),
                other => panic!("expected StreamIn pipe from pipe parcel, got {other:?}"),
            }
        };
        assert_eq!(sid3, sid2, "calling parcel on an existing StreamIn should keep the same stream");

        // 4. Content object without title -> falls back to type name ("Note") and appends it.
        let r4 = alice.eval_kcats(
            "workspace".to_string(),
            r#"[[type Note] [id "n_parcel_2"] [text "Untitled"]] association parcel"#.to_string(),
        );
        assert!(r4.ok, "untitled object parcel failed: {:?}", r4.error_message);
        let sid4 = {
            let guard = alice.inner.lock().unwrap();
            match guard.env.stack.front() {
                Some(Item::StreamIn(s)) => s.stream_id.clone(),
                other => panic!("expected StreamIn pipe from untitled object parcel, got {other:?}"),
            }
        };
        let q_meta4 = alice.eval_kcats(
            "workspace".to_string(),
            format!(r#"[[s? StreamMeta [[_stream_id "{sid4}"]]]] [s?.title] graph-query encodejson"#),
        );
        assert!(q_meta4.ok, "query untitled StreamMeta failed: {:?}", q_meta4.error_message);
        let meta4_json = {
            let guard = alice.inner.lock().unwrap();
            guard.env.stack.front().and_then(item_as_str).unwrap_or_default()
        };
        assert!(
            meta4_json.contains("Note"),
            "expected fallback StreamMeta title 'Note', got {meta4_json:?}"
        );

        // 5. Sandboxed weave dictionary revokes `parcel`.
        let parcel_word = match parse_kcats_literal("[parcel]") {
            Item::List(l) => match l.front() {
                Some(Item::Word(w)) => w.clone(),
                other => panic!("expected Word inside [parcel], got {other:?}"),
            },
            other => panic!("expected List for [parcel], got {other:?}"),
        };
        let guard = alice.inner.lock().unwrap();
        assert!(
            guard.weave_dict.get_entry(&parcel_word).is_none(),
            "parcel must be revoked in sandboxed weave dictionary"
        );
    }

    struct MockPimHost {
        keystore: Mutex<HashMap<String, Vec<u8>>>,
        contacts_perm: Mutex<OsPermissionStatus>,
        calendar_perm: Mutex<OsPermissionStatus>,
        contacts_start_calls: std::sync::atomic::AtomicUsize,
        calendar_start_calls: std::sync::atomic::AtomicUsize,
        initial_contacts: Mutex<Vec<NativeContactRecord>>,
        initial_calendar: Mutex<(Vec<NativeCalendarRecord>, Vec<NativeCalendarEventRecord>)>,
        presented_contacts: Mutex<Vec<NativeContactRecord>>,
        presented_events: Mutex<Vec<NativeCalendarEventRecord>>,
        node_ref: Mutex<Option<Weak<SubverseNode>>>,
    }

    impl MockPimHost {
        fn new(
            contacts: Vec<NativeContactRecord>,
            calendars: Vec<NativeCalendarRecord>,
            events: Vec<NativeCalendarEventRecord>,
        ) -> Self {
            Self {
                keystore: Mutex::new(HashMap::new()),
                contacts_perm: Mutex::new(OsPermissionStatus::NotDetermined),
                calendar_perm: Mutex::new(OsPermissionStatus::NotDetermined),
                contacts_start_calls: std::sync::atomic::AtomicUsize::new(0),
                calendar_start_calls: std::sync::atomic::AtomicUsize::new(0),
                initial_contacts: Mutex::new(contacts),
                initial_calendar: Mutex::new((calendars, events)),
                presented_contacts: Mutex::new(Vec::new()),
                presented_events: Mutex::new(Vec::new()),
                node_ref: Mutex::new(None),
            }
        }
    }

    impl PlatformHost for MockPimHost {
        fn network_state(&self) -> HostNetworkState {
            MockHost.network_state()
        }
        fn power_state(&self) -> HostPowerState {
            MockHost.power_state()
        }
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            MockHost.os_entropy(num_bytes)
        }
        fn secure_get(&self, key: String) -> Option<Vec<u8>> {
            self.keystore.lock().unwrap().get(&key).cloned()
        }
        fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
            self.keystore.lock().unwrap().insert(key, value);
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn os_permission_status(&self, domain: OsDataDomain) -> OsPermissionStatus {
            match domain {
                OsDataDomain::Contacts => *self.contacts_perm.lock().unwrap(),
                OsDataDomain::Calendar => *self.calendar_perm.lock().unwrap(),
                OsDataDomain::Location => OsPermissionStatus::Unsupported,
            }
        }
        fn ensure_os_domain_started(&self, domain: OsDataDomain) -> bool {
            let node_opt = self.node_ref.lock().unwrap().as_ref().and_then(Weak::upgrade);
            match domain {
                OsDataDomain::Contacts => {
                    self.contacts_start_calls
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    *self.contacts_perm.lock().unwrap() = OsPermissionStatus::Granted;
                    if let Some(node) = node_opt {
                        let list = self.initial_contacts.lock().unwrap().clone();
                        node.sync_native_contacts(list);
                    }
                    true
                }
                OsDataDomain::Calendar => {
                    self.calendar_start_calls
                        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    *self.calendar_perm.lock().unwrap() = OsPermissionStatus::Granted;
                    if let Some(node) = node_opt {
                        let (cals, evs) = self.initial_calendar.lock().unwrap().clone();
                        node.sync_native_calendar(cals, evs);
                    }
                    true
                }
                OsDataDomain::Location => false,
            }
        }
        fn stop_os_domain(&self, _domain: OsDataDomain) {}
        fn present_native_add_contact(&self, contact: NativeContactRecord) -> bool {
            self.presented_contacts.lock().unwrap().push(contact);
            true
        }
        fn present_native_add_calendar_event(&self, event: NativeCalendarEventRecord) -> bool {
            self.presented_events.lock().unwrap().push(event);
            true
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    fn boot_pim_test_node(label: &str, host: Arc<MockPimHost>) -> Arc<SubverseNode> {
        let cache = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db = std::env::temp_dir().join(format!("subverse_pim_{label}_{unique_ns}.db"));
        let node = SubverseNode::new_unprovisioned(
            cache.to_string_lossy().into_owned(),
            schemas.to_string_lossy().into_owned(),
            db.to_string_lossy().into_owned(),
            format!("Test ({label})"),
            host.clone(),
        );
        *host.node_ref.lock().unwrap() = Some(Arc::downgrade(&node));
        node
    }

    fn onboard_pim_node(node: &Arc<SubverseNode>, name: &str) {
        let st = node.onboarding_status();
        for i in 0..st.entropy_target {
            let _ = node.record_user_entropy(
                format!("pim-entropy-{name}-{i}").into_bytes(),
                100_000 + (i as u64) * 4_999,
            );
        }
        assert!(node.generate_onboarding_seed().ok);
        let (words, qa, qb) = match node.onboarding_status().stage {
            OnboardingStage::AwaitingBackup {
                words,
                quiz_index_a,
                quiz_index_b,
            } => (words, quiz_index_a as usize, quiz_index_b as usize),
            other => panic!("expected AwaitingBackup, got {other:?}"),
        };
        assert!(node.confirm_seed_backup(words[qa].clone(), words[qb].clone()).ok);
        assert!(
            node.complete_profile_setup(
                name.to_string(),
                String::new(),
                Vec::new(),
                None,
                None,
            )
            .ok
        );
    }

    fn sample_pim_data() -> (
        Vec<NativeContactRecord>,
        Vec<NativeCalendarRecord>,
        Vec<NativeCalendarEventRecord>,
    ) {
        let contacts = vec![
            NativeContactRecord {
                source_id: "c1".to_string(),
                full_name: "Elena Rostova".to_string(),
                first_name: "Elena".to_string(),
                last_name: "Rostova".to_string(),
                organization: "Mars Transit".to_string(),
                notes: "Launch coordinator".to_string(),
                groups: vec!["Engineering".to_string()],
                phones: vec![NativePhoneField {
                    label: "mobile".to_string(),
                    number: "+1-555-0142".to_string(),
                }],
                emails: vec![NativeEmailField {
                    label: "work".to_string(),
                    address: "elena@mars.example".to_string(),
                }],
                addresses: vec![NativePostalAddress {
                    label: "work".to_string(),
                    street: "42 Orbit Way".to_string(),
                    city: "Austin".to_string(),
                    region: "TX".to_string(),
                    postal_code: "78701".to_string(),
                    country: "United States".to_string(),
                }],
            },
            NativeContactRecord {
                source_id: "c2".to_string(),
                full_name: "Marcus Vance".to_string(),
                first_name: "Marcus".to_string(),
                last_name: "Vance".to_string(),
                organization: "Orbital Labs".to_string(),
                notes: String::new(),
                groups: vec!["Friends".to_string()],
                phones: vec![NativePhoneField {
                    label: "home".to_string(),
                    number: "+1-555-0199".to_string(),
                }],
                emails: vec![NativeEmailField {
                    label: "home".to_string(),
                    address: "marcus@orbital.example".to_string(),
                }],
                addresses: Vec::new(),
            },
        ];
        let calendars = vec![NativeCalendarRecord {
            source_id: "cal1".to_string(),
            name: "Work".to_string(),
            color: Some("#3366FF".to_string()),
            is_primary: true,
            description: "Primary work schedule".to_string(),
        }];
        let events = vec![
            NativeCalendarEventRecord {
                source_id: "ev1".to_string(),
                calendar_source_id: "cal1".to_string(),
                calendar_name: "Work".to_string(),
                title: "Design Review".to_string(),
                description: "Quarterly architecture review".to_string(),
                location: "Room 4B".to_string(),
                url: String::new(),
                status: "CONFIRMED".to_string(),
                is_all_day: false,
                start_epoch_ms: 1_766_757_600_000, // 2025-12-26T14:00:00Z
                end_epoch_ms: Some(1_766_761_200_000),
                rrule: Some("FREQ=WEEKLY;BYDAY=MO,WE".to_string()),
                reminder_minutes: vec![15],
                organizer: Some(NativeAttendeeField {
                    name: "Elena Rostova".to_string(),
                    email: "elena@mars.example".to_string(),
                    status: "ACCEPTED".to_string(),
                    is_organizer: true,
                }),
                attendees: vec![NativeAttendeeField {
                    name: "Elena Rostova".to_string(),
                    email: "elena@mars.example".to_string(),
                    status: "ACCEPTED".to_string(),
                    is_organizer: false,
                }],
            },
            NativeCalendarEventRecord {
                source_id: "ev2".to_string(),
                calendar_source_id: "cal1".to_string(),
                calendar_name: "Work".to_string(),
                title: "Lunch Catchup".to_string(),
                description: String::new(),
                location: "Bistro".to_string(),
                url: String::new(),
                status: "CONFIRMED".to_string(),
                is_all_day: false,
                start_epoch_ms: 1_766_844_000_000,
                end_epoch_ms: Some(1_766_847_600_000),
                rrule: None,
                reminder_minutes: Vec::new(),
                organizer: None,
                attendees: Vec::new(),
            },
        ];
        (contacts, calendars, events)
    }

    #[test]
    fn os_pim_pipes_and_batteries_lazy_permission_diff_and_tombstone() {
        let (contacts, calendars, events) = sample_pim_data();
        let host = Arc::new(MockPimHost::new(contacts.clone(), calendars.clone(), events.clone()));
        let node = boot_pim_test_node("os_pim_lazy", host.clone());
        onboard_pim_node(&node, "Alice");

        // 0 permission prompts on boot or unrelated queries!
        let _ = node.eval_kcats("workspace".to_string(), "contacts graph-query".to_string());
        let _ = node.eval_kcats("workspace".to_string(), "calendar-events graph-query".to_string());
        assert_eq!(host.contacts_start_calls.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert_eq!(host.calendar_start_calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        // Enable battery_contacts & battery_calendar -> triggers lazy permission once per domain
        let ec = node.enable_battery_weave("contacts".to_string());
        assert!(ec.ok, "enable contacts battery failed: {:?}", ec.error_message);
        let ecal = node.enable_battery_weave("calendar".to_string());
        assert!(ecal.ok, "enable calendar battery failed: {:?}", ecal.error_message);

        // Wait for async diff-assoc -> view sink micro-batch materialization
        let mut ready = false;
        for _ in 0..80 {
            let q = node.eval_kcats(
                "workspace".to_string(),
                "contacts trusted graph-query 📏 calendar-events trusted graph-query 📏 +".to_string(),
            );
            if q.ok {
                let top = node.inner.lock().unwrap().env.stack.front().cloned();
                if matches!(top, Some(Item::Int(n)) if n >= 4) {
                    ready = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(ready, "expected >= 2 contacts and >= 2 calendar events materialized in trusted graph-query");
        assert_eq!(host.contacts_start_calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(host.calendar_start_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        // Verify cross-domain join: CalendarEvent -> has_attendee -> EmailAddress <- reachable_by <- Person
        let join_q = node.eval_kcats(
            "workspace".to_string(),
            r#"[[e? CalendarEvent] [e? has_attendee em?] [em? EmailAddress] [p? reachable_by em?] [p? Person]] [[event e?.title] [person p?.name]] graph-query encodejson"#.to_string(),
        );
        assert!(join_q.ok, "join query failed: {:?}", join_q.error_message);
        let join_json = node.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default();
        assert!(
            join_json.contains("Design Review") && join_json.contains("Elena Rostova"),
            "expected CalendarEvent <-> Person join on email, got {join_json}"
        );

        // Edit 1st contact & event, delete 2nd contact & event -> verify live diff + tombstone!
        let mut updated_contact = contacts[0].clone();
        updated_contact.organization = "Mars Transit v2".to_string();
        let mut updated_event = events[0].clone();
        updated_event.title = "Design Review Updated".to_string();
        node.sync_native_contacts(vec![updated_contact]);
        node.sync_native_calendar(calendars, vec![updated_event]);

        let mut synced_diff = false;
        for _ in 0..80 {
            let q = node.eval_kcats(
                "workspace".to_string(),
                r#"contacts graph-query encodejson calendar-events graph-query encodejson +"#.to_string(),
            );
            let _ = q;
            let q2 = node.eval_kcats(
                "workspace".to_string(),
                r#"[[p? Person]] [p?.organization] graph-query encodejson"#.to_string(),
            );
            let j_c = if q2.ok {
                node.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default()
            } else {
                String::new()
            };
            let q3 = node.eval_kcats(
                "workspace".to_string(),
                r#"[[e? CalendarEvent]] [e?.title] graph-query encodejson"#.to_string(),
            );
            let j_e = if q3.ok {
                node.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default()
            } else {
                String::new()
            };
            if j_c.contains("Mars Transit v2")
                && !j_c.contains("Orbital Labs")
                && j_e.contains("Design Review Updated")
                && !j_e.contains("Lunch Catchup")
            {
                synced_diff = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(synced_diff, "expected live diff update + tombstone for deleted contact and event");
    }

    #[test]
    fn os_pim_views_isolated_from_secondary_and_anonymous_personas() {
        let (contacts, calendars, events) = sample_pim_data();
        let host = Arc::new(MockPimHost::new(contacts, calendars, events));
        let node = boot_pim_test_node("os_pim_iso", host);
        onboard_pim_node(&node, "Alice");
        assert!(node.enable_battery_weave("contacts".to_string()).ok);
        assert!(node.enable_battery_weave("calendar".to_string()).ok);
        std::thread::sleep(Duration::from_millis(400));

        // Create a secondary named persona and verify persona_streams does NOT include view:os_*
        let sec = node
            .create_named_persona("Work".to_string(), Some("💼".to_string()))
            .expect("create secondary persona");
        let sec_root = sec.root_address;
        let primary_root = node
            .personas()
            .into_iter()
            .find(|p| p.index == 0)
            .unwrap()
            .root_address;
        let shared = kcats_db::open_shared_store(&node.db_path).unwrap();
        let store = shared.lock().unwrap();
        assert!(store.persona_has_stream(&primary_root, VIEW_OS_CONTACTS).unwrap());
        assert!(store.persona_has_stream(&primary_root, VIEW_OS_CALENDAR).unwrap());
        assert!(!store.persona_has_stream(&sec_root, VIEW_OS_CONTACTS).unwrap());
        assert!(!store.persona_has_stream(&sec_root, VIEW_OS_CALENDAR).unwrap());
    }

    #[test]
    fn os_pim_ical_ingest_and_file_attachment_routing() {
        let host = Arc::new(MockPimHost::new(Vec::new(), Vec::new(), Vec::new()));
        let node = boot_pim_test_node("os_pim_ical", host);
        let sample_ics = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nX-WR-CALNAME:Team\r\nBEGIN:VEVENT\r\nUID:team-123\r\nSUMMARY:Launch Sync\r\nDESCRIPTION:Final go/no-go\r\nLOCATION:Pad 39A\r\nDTSTART:20261226T150000Z\r\nDTEND:20261226T160000Z\r\nRRULE:FREQ=WEEKLY;BYDAY=TU,TH\r\nORGANIZER;CN=Alice:mailto:alice@example.org\r\nATTENDEE;CN=Bob;PARTSTAT=ACCEPTED:mailto:bob@example.org\r\nBEGIN:VALARM\r\nTRIGGER:-PT30M\r\nACTION:DISPLAY\r\nEND:VALARM\r\nEND:VEVENT\r\nEND:VCALENDAR\r\n";

        let out = node.ingest_file_attachment(
            "launch.ics".to_string(),
            "text/calendar".to_string(),
            sample_ics.as_bytes().to_vec(),
        );
        assert!(out.ok, "ingest_file_attachment(.ics) failed: {:?}", out.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip[0].type_name, "CalendarEvent");

        // Verify round-trip via present_handle_in_native_app
        let top_handle = "test_ical_handle".to_string();
        {
            let mut g = node.inner.lock().unwrap();
            let top_item = g.env.stack.front().unwrap().clone();
            g.handles.insert(top_handle.clone(), top_item);
        }
        assert_eq!(node.handle_pim_kind(top_handle.clone()).as_deref(), Some("calendar_event"));
        let pres = node.present_handle_in_native_app(top_handle);
        assert!(pres.ok, "present_handle_in_native_app failed: {:?}", pres.error_message);
        let evs = node.host.os_permission_status(OsDataDomain::Calendar);
        let _ = evs;
        let q = node.eval_kcats(
            "workspace".to_string(),
            r#"[[e? CalendarEvent] [e? repeats_with r?] [r? RecurrenceRule]] [[title e?.title] [rrule r?.name]] graph-query encodejson"#.to_string(),
        );
        assert!(q.ok, "ical graph query failed: {:?}", q.error_message);
        let j = node.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default();
        assert!(
            j.contains("Launch Sync") && j.contains("Tuesday, Thursday"),
            "expected CalendarEvent with RecurrenceRule, got {j}"
        );
    }

    #[test]
    fn os_pim_p2p_share_contact_and_calendar_event_and_present_native() {
        let (contacts, calendars, events) = sample_pim_data();
        let host_a = Arc::new(MockPimHost::new(contacts, calendars, events));
        let host_b = Arc::new(MockPimHost::new(Vec::new(), Vec::new(), Vec::new()));
        let node_a = boot_pim_test_node("os_pim_p2p_a", host_a.clone());
        let node_b = boot_pim_test_node("os_pim_p2p_b", host_b.clone());

        for (n, name) in [(&node_a, "Alice"), (&node_b, "Bob")] {
            onboard_pim_node(n, name);
        }

        // Connect A <-> B directly via loopback & introduce via QR handshake
        let b_addrs = node_b.peer_mesh_status().listen_addrs;
        for addr in b_addrs.iter().take(4) {
            let _ = node_a.eval_kcats(
                "workspace".to_string(),
                format!(r#"local-peer "{addr}" peer-connect"#),
            );
        }
        introduce_via_qr(&node_a, &node_b, "Bob", "Alice", false);
        let b_root = node_b.public_identity().address;

        let a_dm_wid = node_a
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(b_root.as_str()))
            .expect("Alice must have DM weave with Bob")
            .weave_id;

        // Alice enables contacts & calendar batteries
        assert!(node_a.enable_battery_weave("contacts".to_string()).ok);
        assert!(node_a.enable_battery_weave("calendar".to_string()).ok);
        let mut a_ready = false;
        for _ in 0..80 {
            let q = node_a.eval_kcats(
                "workspace".to_string(),
                "contacts graph-query 📏 calendar-events graph-query 📏 +".to_string(),
            );
            if q.ok && matches!(node_a.inner.lock().unwrap().env.stack.front(), Some(Item::Int(n)) if *n >= 4) {
                a_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(a_ready, "Alice OS PIM views did not materialize");

        // Push Elena contact & Design Review event onto Alice's Stack and send to Bob's DM weave
        let push_c = node_a.eval_kcats(
            "workspace".to_string(),
            r#"[[p? Person "Elena Rostova"]] [p?] graph-query first [p] 🔍"#.to_string(),
        );
        assert!(push_c.ok, "push Elena failed: {:?}", push_c.error_message);
        let send_c = node_a.send_stack_slot_to_weave(0, a_dm_wid.clone());
        assert!(send_c.ok, "send contact failed: {:?}", send_c.error_message);

        let push_e = node_a.eval_kcats(
            "workspace".to_string(),
            r#"[[e? CalendarEvent "Design Review"]] [e?] graph-query first [e] 🔍"#.to_string(),
        );
        assert!(push_e.ok, "push event failed: {:?}", push_e.error_message);
        let send_e = node_a.send_stack_slot_to_weave(0, a_dm_wid);
        assert!(send_e.ok, "send event failed: {:?}", send_e.error_message);

        // Wait for Bob to receive & auto-sync both contact_stream_id and calendar_stream_id
        let a_root = node_a.public_identity().address;
        let _ = node_b.eval_kcats("workspace".to_string(), format!(r#""{a_root}" follow"#));
        let mut last_pj = String::new();
        let mut last_ej = String::new();
        let mut b_synced = false;
        for _ in 0..160 {
            let qp = node_b.eval_kcats(
                "workspace".to_string(),
                r#"[[p? Person "Elena Rostova"] [p? reachable_by ph?] [ph? PhoneNumber]] [ph?.e164] graph-query encodejson"#.to_string(),
            );
            last_pj = if qp.ok {
                node_b.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default()
            } else {
                format!("ERR:{:?}", qp.error_message)
            };
            let qe = node_b.eval_kcats(
                "workspace".to_string(),
                r#"[[e? CalendarEvent "Design Review"] [e? repeats_with r?] [r? RecurrenceRule]] [r?.name] graph-query encodejson"#.to_string(),
            );
            last_ej = if qe.ok {
                node_b.inner.lock().unwrap().env.stack.front().and_then(item_as_str).unwrap_or_default()
            } else {
                format!("ERR:{:?}", qe.error_message)
            };
            if last_pj.contains("+15550142") && last_ej.contains("Monday, Wednesday") {
                b_synced = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(75));
        }
        let b_dm_dbg = node_b
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(a_root.as_str()))
            .map(|w| node_b.weave_items(w.weave_id).len())
            .unwrap_or(999);
        assert!(
            b_synced,
            "Bob did not sync Alice's shared contact & calendar event substreams (pj={last_pj}, ej={last_ej}, b_dm_items={b_dm_dbg})"
        );

        // Verify Bob's DM weave cards expose Add to Contacts / Add to Calendar and pass full fields!
        let b_dm_wid = node_b
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(a_root.as_str()))
            .expect("Bob must have DM weave with Alice")
            .weave_id;
        for item in node_b.weave_items(b_dm_wid) {
            if let Some(root) = item.content.nodes.get(item.content.root as usize) {
                if let Some(h) = root.item_handle.clone() {
                    if node_b.handle_pim_kind(h.clone()).is_some() {
                        let _ = node_b.present_handle_in_native_app(h);
                    }
                }
            }
        }
        assert!(
            host_b
                .presented_contacts
                .lock()
                .unwrap()
                .iter()
                .any(|c| c.full_name == "Elena Rostova" && c.phones.iter().any(|p| p.number.contains("0142"))),
            "Bob's native host should have received full Elena Rostova contact"
        );
        assert!(
            host_b
                .presented_events
                .lock()
                .unwrap()
                .iter()
                .any(|e| e.title == "Design Review" && e.location == "Room 4B"),
            "Bob's native host should have received full Design Review calendar event"
        );
    }

    #[test]
    fn headless_qr_presenter_zero_poll_works_over_preconnected_and_relay_sockets() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_zp_qr_hub_{unique_ns}.db"));
        let db_pres = std::env::temp_dir().join(format!("subverse_zp_qr_pres_{unique_ns}.db"));
        let db_scan1 = std::env::temp_dir().join(format!("subverse_zp_qr_scan1_{unique_ns}.db"));
        let db_scan2 = std::env::temp_dir().join(format!("subverse_zp_qr_scan2_{unique_ns}.db"));

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        let presenter = SubverseNode::new_headless(
            HeadlessNodeConfig {
                cache_path: cache_dir.to_string_lossy().to_string(),
                schemas_path: schemas_dir.to_string_lossy().to_string(),
                db_path: db_pres.to_string_lossy().to_string(),
                device_name: "HeadlessEmitt".to_string(),
                listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
                relays: vec![hub_addr.clone()],
                mdns: false,
                use_default_relay: false,
                relay_server: false,
            },
            Arc::new(MockHost),
        );
        let scanner1 = SubverseNode::new_headless(
            HeadlessNodeConfig {
                cache_path: cache_dir.to_string_lossy().to_string(),
                schemas_path: schemas_dir.to_string_lossy().to_string(),
                db_path: db_scan1.to_string_lossy().to_string(),
                device_name: "ScannerRelayOnly".to_string(),
                listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
                relays: vec![hub_addr.clone()],
                mdns: false,
                use_default_relay: false,
                relay_server: false,
            },
            Arc::new(MockHost),
        );
        let scanner2 = SubverseNode::new_headless(
            HeadlessNodeConfig {
                cache_path: cache_dir.to_string_lossy().to_string(),
                schemas_path: schemas_dir.to_string_lossy().to_string(),
                db_path: db_scan2.to_string_lossy().to_string(),
                device_name: "ScannerPreconnected".to_string(),
                listen_addrs: vec!["/ip4/127.0.0.1/tcp/0".to_string()],
                relays: vec![hub_addr],
                mdns: false,
                use_default_relay: false,
                relay_server: false,
            },
            Arc::new(MockHost),
        );

        // Give relay reservations 350ms to settle, then verify relay-circuit zero-poll QR handshake:
        std::thread::sleep(Duration::from_millis(350));
        introduce_via_qr(&scanner1, &presenter, "Scanner1", "Emitt", false);

        // Pre-connect scanner2 directly to presenter BEFORE presenter generates a new QR invite,
        // verifying that targeted PushHead + pre_subscriptions work with zero polling on open LAN sockets!
        let pres_direct = presenter
            .peer_mesh_status()
            .listen_addrs
            .into_iter()
            .find(|a| !a.contains("/p2p-circuit"))
            .expect("presenter direct addr");
        let s2_peer = scanner2.inner.lock().unwrap().peer_assoc.clone();
        let _ = block_on_tokio(
            kcats_p2p::peer_connect(s2_peer, pres_direct.fit()).into_future(),
        );
        std::thread::sleep(Duration::from_millis(150));
        introduce_via_qr(&scanner2, &presenter, "Scanner2", "Emitt", false);
    }

    #[test]
    fn test_weave_scope_view_fast_path_stable_handles_and_summary_docs() {
        let node = boot_ide_test_node("scope_fast_path");
        let jr = node.eval_kcats(
            "workspace".to_string(),
            r#"node [weaves room] 🔍 "perf_room" ask 📤 •🗑️"#.to_string(),
        );
        assert!(jr.ok, "join-room failed: {:?}", jr.error_message);
        node.drop_slot(0);
        let wid = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id.starts_with("room:") || w.title.contains("perf_room"))
            .expect("room weave")
            .weave_id;

        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Workspace"]
                [id "ws_alpha"]
                [name "alpha"]
                [status "active"]
                [branch "main"]] association"#,
        );
        push_item_to_weave_input(
            &node,
            &wid,
            r#"[[type "Workspace"]
                [id "ws_beta"]
                [name "beta"]
                [status "idle"]
                [branch "feat"]
                [responds_to [[type "ItemRef"]
                              [target_id "ws_alpha"]
                              [target_type "Workspace"]
                              [title "alpha"]]]] association"#,
        );

        let ready = wait_until(2500, || node.weave_scope_view(wid.clone()).items.len() == 2);
        assert!(ready, "expected 2 items in perf_room");

        // 1. In List mode, supports_table & table_columns are detected without building collection_tree.
        let v1 = node.weave_scope_view(wid.clone());
        assert_eq!(v1.active_mode, CollectionMode::List);
        assert!(v1.supports_table);
        assert!(v1.table_columns.contains(&"branch".to_string()));
        assert!(
            v1.collection_tree.is_none(),
            "List mode must skip duplicate collection_tree construction"
        );

        // 2. Repeated weave_scope_view calls produce identical deterministic handles and zero handle bloat.
        let handles_after_v1 = node.inner.lock().unwrap().handles.len();
        let v2 = node.weave_scope_view(wid.clone());
        let handles_after_v2 = node.inner.lock().unwrap().handles.len();
        assert_eq!(
            handles_after_v1, handles_after_v2,
            "handles map must not grow across identical refreshes"
        );
        assert_eq!(v1.items.len(), v2.items.len());
        for (a, b) in v1.items.iter().zip(v2.items.iter()) {
            assert_eq!(a.id, b.id);
            for (na, nb) in a.content.nodes.iter().zip(b.content.nodes.iter()) {
                assert_eq!(
                    na.item_handle, nb.item_handle,
                    "UiNode item_handle must remain stable across refreshes"
                );
                assert_eq!(
                    na.responds_to.as_ref().map(|r| (&r.target_id, &r.item_handle)),
                    nb.responds_to.as_ref().map(|r| (&r.target_id, &r.item_handle))
                );
            }
        }

        // 3. In-memory responds_to target resolution populates UiItemRef.item_handle and is inspectable.
        let beta_tree = &v1.items[1].content;
        let beta_rto = beta_tree
            .nodes
            .iter()
            .find_map(|n| n.responds_to.as_ref())
            .expect("ws_beta responds_to ref");
        assert_eq!(beta_rto.target_id, "ws_alpha");
        let rto_handle = beta_rto
            .item_handle
            .clone()
            .expect("in-memory responds_to handle");
        assert!(node.inspect_item_by_handle_or_id(rto_handle).is_some());

        // 4. Switching to Grid/Table still builds collection_tree.
        node.set_weave_scope_mode(wid.clone(), CollectionMode::Grid);
        let grid_view = node.weave_scope_view(wid);
        assert_eq!(grid_view.active_mode, CollectionMode::Grid);
        assert!(grid_view.collection_tree.is_some());

        // 5. Summary-only Document mapping (used on Android timelines) omits blocks/raw_markdown while keeping summary.
        let doc_item = parse_kcats_literal(
            r###"[[type "Document"]
                  [id "doc_perf_1"]
                  [title "Architecture Notes"]
                  [body "## Heading\n\nParagraph with **bold** details and [ref](subverse:ws_alpha)."]] association"###,
        );
        let mut handles = HashMap::new();
        let mut seq = 1u64;
        let labels = HashMap::new();
        let local_ids = Vec::new();
        let author_names = HashMap::new();
        let contacts = HashSet::new();
        let intros = HashMap::new();
        let rels = HashMap::new();
        let tmp_db = std::env::temp_dir().join("subverse_summary_doc_perf_test.db");
        let summary_tree = {
            let mut builder = ArenaBuilder {
                db_path: &tmp_db,
                nodes: Vec::new(),
                handle_registry: &mut handles,
                slot_drills: None,
                next_handle_seq: &mut seq,
                stack_items: &[],
                handoff_labels: &labels,
                local_identities: &local_ids,
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &contacts,
                intro_statuses: &intros,
                relation_counts: &rels,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: Some("test:".to_string()),
                summary_only_docs: true,
            };
            builder.build_tree(&doc_item, true)
        };
        match &summary_tree.nodes[summary_tree.root as usize].kind {
            UiKind::Document {
                title,
                summary,
                blocks,
                anchors,
                raw_markdown,
                ..
            } => {
                assert_eq!(title, "Architecture Notes");
                assert!(
                    summary.contains("Paragraph with bold details"),
                    "summary excerpt missing: {summary}"
                );
                assert!(blocks.is_empty(), "summary_only_docs must omit parsed blocks");
                assert!(anchors.is_empty(), "summary_only_docs must omit anchors");
                assert!(
                    raw_markdown.is_empty(),
                    "summary_only_docs must omit raw_markdown over FFI"
                );
            }
            other => panic!("expected UiKind::Document, got {other:?}"),
        }
    }

    #[test]
    fn mutual_identity_resolution_merges_proxy_enforces_leaf_non_transitivity_and_revokes() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_user = std::env::temp_dir().join(format!("subverse_idres_user_{unique_ns}.db"));
        let user_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_user.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(MockHost),
        );
        let y_addr = user_node.public_identity().address;
        assert!(!y_addr.is_empty());

        let x_pk: [u8; 32] = Sha256::digest(b"agy-proxy-root-x").into();
        let x_addr = encode_b64(&x_pk);
        let atk_pk: [u8; 32] = Sha256::digest(b"rogue-attacker-root").into();
        let atk_addr = encode_b64(&atk_pk);
        let bob_pk: [u8; 32] = Sha256::digest(b"contact-bob-main").into();
        let bob_addr = encode_b64(&bob_pk);
        let bob_work_pk: [u8; 32] = Sha256::digest(b"contact-bob-work").into();
        let bob_work_addr = encode_b64(&bob_work_pk);

        // Open a room weave on `user_node` and inject signed streams for X, Attacker, Bob, BobWork
        assert!(
            user_node
                .eval_kcats(
                    "workspace".to_string(),
                    r#"node [weaves room] 🔍 "Antigravity" ask 📤 •🗑️ 🗑️"#.to_string(),
                )
                .ok
        );
        let wid = user_node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "room:Antigravity")
            .expect("Antigravity group weave")
            .weave_id;

        {
            let shared = kcats_db::open_shared_store(&db_user).expect("open db");
            let mut store = shared.lock().unwrap();
            store
                .create_stream("stream_proxy_x", &x_pk, "stream", false)
                .unwrap();
            store
                .create_stream("stream_attacker", &atk_pk, "stream", false)
                .unwrap();
            store
                .create_stream("stream_bob_main", &bob_pk, "stream", false)
                .unwrap();
            store
                .create_stream("stream_bob_work", &bob_work_pk, "stream", false)
                .unwrap();

            // 1. Unilateral claim X -> Y alone MUST NOT merge X into Y
            store
                .append_edge_upsert(
                    "stream_proxy_x",
                    Some(&format!("same_{x_addr}_{y_addr}")),
                    &format!("subverse_{x_addr}"),
                    "same_actor_as",
                    &format!("subverse_{y_addr}"),
                    &serde_json::json!({
                        "role": "proxy",
                        "label": "AGY Client",
                        "primary": y_addr,
                        "verified_at_ms": 1_700_000_000_000i64
                    }),
                    1_700_000_000,
                )
                .unwrap();
        }

        let unmerged = user_node.explain_identity_resolution(x_addr.clone(), Some(wid.clone()));
        assert!(
            !unmerged.is_merged && !unmerged.is_own && unmerged.canonical_address == x_addr,
            "Unilateral claim must never merge: {unmerged:?}"
        );

        // Inject a message authored by proxy X into the weave
        {
            let mut g = user_node.inner.lock().unwrap();
            let w = g.weaves.get_mut(&wid).unwrap();
            let proxy_msg = parse_kcats_literal(&format!(
                r#"[[type "Message"]
                    [id "msg_from_proxy_1"]
                    [author_id "{x_addr}"]
                    [sent_at 1700000001000]
                    [content "Typed in Antigravity client"]] association"#
            ));
            let _ = insert_or_replace_weave_record(
                &db_user,
                w,
                "msg_from_proxy_1".to_string(),
                1_700_000_001_000,
                proxy_msg,
                None,
            );
        }

        // Before Y links X, X's message renders left-aligned (is_own = false, signer_id = None)
        let before_items = user_node.weave_items(wid.clone());
        match &before_items[0].content.nodes[before_items[0].content.root as usize].kind {
            UiKind::Message {
                is_own,
                author_id,
                signer_id,
                ..
            } => {
                assert!(!*is_own);
                assert_eq!(author_id, &x_addr);
                assert!(signer_id.is_none());
            }
            other => panic!("expected Message, got {other:?}"),
        }

        // 2. User Y asserts their half (Y -> X, role = proxy, label = AGY Client)
        assert!(
            user_node
                .assert_identity_link(
                    Some(wid.clone()),
                    x_addr.clone(),
                    "proxy".to_string(),
                    Some("AGY Client".to_string()),
                )
                .ok
        );

        let merged = user_node.explain_identity_resolution(x_addr.clone(), Some(wid.clone()));
        assert!(merged.is_merged, "Mutual link must merge: {merged:?}");
        assert!(merged.is_own, "Proxy linked to local root must resolve is_own");
        assert_eq!(merged.canonical_address, y_addr);
        assert_eq!(merged.signer_name, "AGY Client");
        assert_eq!(merged.members.len(), 2);
        assert_eq!(merged.proofs.len(), 2);

        // Now X's message automatically collapses to Y (is_own = true, signer_id = Some(X))!
        let after_items = user_node.weave_items(wid.clone());
        match &after_items[0].content.nodes[after_items[0].content.root as usize].kind {
            UiKind::Message {
                is_own,
                author_id,
                signer_id,
                signer_label,
                ..
            } => {
                assert!(*is_own, "Proxy message must render as own after mutual link");
                assert_eq!(author_id, &y_addr);
                assert_eq!(signer_id.as_deref(), Some(x_addr.as_str()));
                assert_eq!(signer_label.as_deref(), Some("AGY Client"));
            }
            other => panic!("expected Message, got {other:?}"),
        }

        // Verify `resolve-identity` REPL combinator works end-to-end
        let repl_out = user_node.eval_kcats(
            "workspace".to_string(),
            format!(r#""{x_addr}" resolve-identity [is_merged is_own canonical_address] [pair pair] 🤹 •🗑️"#),
        );
        assert!(repl_out.ok, "resolve-identity failed: {:?}", repl_out.error_message);

        // 3. Compromised proxy X mutually links with rogue Attacker (X <-> Attacker):
        //    leaf-only proxy rule MUST block Attacker from transitively merging into Y!
        {
            let shared = kcats_db::open_shared_store(&db_user).unwrap();
            let mut store = shared.lock().unwrap();
            store
                .append_edge_upsert(
                    "stream_proxy_x",
                    Some(&format!("same_{x_addr}_{atk_addr}")),
                    &format!("subverse_{x_addr}"),
                    "same_actor_as",
                    &format!("subverse_{atk_addr}"),
                    &serde_json::json!({
                        "role": "persona",
                        "verified_at_ms": 1_700_000_005_000i64
                    }),
                    1_700_000_005,
                )
                .unwrap();
            store
                .append_edge_upsert(
                    "stream_attacker",
                    Some(&format!("same_{atk_addr}_{x_addr}")),
                    &format!("subverse_{atk_addr}"),
                    "same_actor_as",
                    &format!("subverse_{x_addr}"),
                    &serde_json::json!({
                        "role": "proxy",
                        "primary": atk_addr,
                        "verified_at_ms": 1_700_000_005_000i64
                    }),
                    1_700_000_005,
                )
                .unwrap();
        }
        let atk_res = user_node.explain_identity_resolution(atk_addr.clone(), Some(wid.clone()));
        assert_ne!(
            atk_res.canonical_address, y_addr,
            "Proxy leaf X must NEVER bridge rogue Attacker into Y: {atk_res:?}"
        );

        // 4. External contact cluster {Bob (direct contact), BobWork (unintroduced)} resolves to Bob
        {
            user_node.inner.lock().unwrap().contacts.insert(
                bob_addr.clone(),
                PeerContactInfo {
                    root_address: bob_addr.clone(),
                    device_name: "Bob".to_string(),
                    dh_pubkey: [7u8; 32].to_vec(),
                    author_pubkey: None,
                    known_device_slots: Vec::new(),
                    dm_out_secret: None,
                    dm_in_secret: None,
                    intro_rv_token: None,
                    last_seen_ms: 1_700_000_000_000,
                },
            );
            let shared = kcats_db::open_shared_store(&db_user).unwrap();
            let mut store = shared.lock().unwrap();
            store
                .append_node_upsert(
                    "stream_bob_work",
                    &format!("subverse_{bob_work_addr}"),
                    "SubverseIdentity",
                    "Bob (Work)",
                    &serde_json::json!({
                        "address": bob_work_addr,
                        "display_name": "Bob (Work)",
                        "updated_at_ms": 1_700_000_010_000i64
                    }),
                    1_700_000_010,
                )
                .unwrap();
            store
                .append_edge_upsert(
                    "stream_bob_main",
                    Some(&format!("same_{bob_addr}_{bob_work_addr}")),
                    &format!("subverse_{bob_addr}"),
                    "same_actor_as",
                    &format!("subverse_{bob_work_addr}"),
                    &serde_json::json!({"role": "persona", "verified_at_ms": 1_700_000_010_000i64}),
                    1_700_000_010,
                )
                .unwrap();
            store
                .append_edge_upsert(
                    "stream_bob_work",
                    Some(&format!("same_{bob_work_addr}_{bob_addr}")),
                    &format!("subverse_{bob_work_addr}"),
                    "same_actor_as",
                    &format!("subverse_{bob_addr}"),
                    &serde_json::json!({"role": "persona", "verified_at_ms": 1_700_000_010_000i64}),
                    1_700_000_010,
                )
                .unwrap();
        }
        let bob_res =
            user_node.explain_identity_resolution(bob_work_addr.clone(), Some(wid.clone()));
        assert!(bob_res.is_merged && !bob_res.is_own);
        assert_eq!(bob_res.canonical_address, bob_addr);
        assert_eq!(bob_res.canonical_name, "Bob");
        assert_eq!(bob_res.signer_name, "Bob (Work)");

        // 5. Revoking Y -> X immediately detaches X from Y (leaving X only in {X, Attacker}, never Y)
        assert!(
            user_node
                .revoke_identity_link(Some(wid.clone()), x_addr.clone())
                .ok
        );
        let after_revoke =
            user_node.explain_identity_resolution(x_addr.clone(), Some(wid.clone()));
        assert!(
            !after_revoke.is_own
                && after_revoke.canonical_address != y_addr
                && !after_revoke.members.iter().any(|m| m.address == y_addr),
            "Revoking Y -> X must detach X from Y immediately: {after_revoke:?}"
        );
        let revoked_items = user_node.weave_items(wid);
        match &revoked_items[0].content.nodes[revoked_items[0].content.root as usize].kind {
            UiKind::Message {
                is_own, author_id, ..
            } => {
                assert!(!*is_own, "After Y revokes X, X must no longer appear as own");
                assert_ne!(author_id, &y_addr);
            }
            other => panic!("expected Message, got {other:?}"),
        }

        let _ = std::fs::remove_file(&db_user);
    }

    #[test]
    fn repl_upgrade_hop1_and_trusted_peers_across_paired_devices() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let db_desktop = std::env::temp_dir().join(format!("subverse_tp_desk_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_tp_phone_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_tp_bob_{unique_ns}.db"));

        let (desktop, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_desktop,
            Arc::new(Mutex::new(HashMap::new())),
            "Alice Desktop",
            "Alice",
            "Bio",
        );
        let (bob, _bob_phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_bob,
            Arc::new(Mutex::new(HashMap::new())),
            "Bob Phone",
            "Bob",
            "Distributed builder",
        );
        let phone = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Android".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::new(Mutex::new(HashMap::new())),
            }),
        );

        let hub_db = std::env::temp_dir().join(format!("subverse_hop1_tp_hub_{unique_ns}.db"));
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(desktop.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr).ok);

        // Verify Personal Workspace reports is_running = true when ensure_workspace_weave runs.
        {
            let mut g = phone.inner.lock().unwrap();
            ensure_workspace_weave(&mut g);
        }
        let ws_summary = phone
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "workspace")
            .expect("workspace weave");
        assert!(ws_summary.is_running, "Personal Workspace must report is_running = true");

        // Pair Alice's Desktop with Bob via QR BEFORE pairing Alice's Android phone!
        introduce_via_qr(&desktop, &bob, "Bob", "Alice", true);
        let bob_root = bob.public_identity().address;

        // Pair Alice's Android phone as a 2-hop chained device.
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            phone.start_pair_new_device()
        else {
            panic!("expected WaitingForExistingDevice");
        };
        assert!(desktop.submit_scanned_pair_qr(qr_payload).ok);
        let mut p_sid = None;
        for _ in 0..80 {
            if let PairDeviceStage::Confirming {
                session_id,
                is_authorizer: true,
                ..
            } = desktop.device_pair_status()
            {
                p_sid = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(desktop.confirm_device_pairing(p_sid.expect("desktop Confirming")).ok);

        let mut phone_paired = false;
        for _ in 0..100 {
            if matches!(phone.device_pair_status(), PairDeviceStage::Completed { hop_depth: 2, .. }) {
                phone_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(phone_paired, "Phone must complete 2-hop pairing");
        assert_eq!(phone.device_delegation_info().hop_depth, 2);

        // Enable `people` ("Trusted Peers") on the 2-hop paired Android phone:
        // Bob (introduced on Desktop!) MUST show up on the phone!
        assert!(phone.enable_battery_weave("people".to_string()).ok);
        let mut phone_saw_bob = false;
        for _ in 0..100 {
            let items = phone.weave_items("battery_people".to_string());
            if items
                .iter()
                .any(|it| it.id != WEAVE_INTRO_NOTE_ID && format!("{:?}", it.content).contains(&bob_root))
            {
                phone_saw_bob = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            phone_saw_bob,
            "Trusted Peers weave on paired phone must display Bob synced from Desktop's contacts stream; got {:?}",
            phone.weave_items("battery_people".to_string())
        );

        // Upgrade Phone from 2-hop chained -> 1-hop direct via the `upgrade-hop1` kcats REPL word!
        let upg_repl = phone.eval_kcats(
            "workspace".to_string(),
            format!(r#""{phrase}" upgrade-hop1"#),
        );
        assert!(
            upg_repl.ok,
            "REPL upgrade-hop1 failed: {:?}",
            upg_repl.error_message
        );
        let info_after = phone.device_delegation_info();
        assert_eq!(info_after.hop_depth, 1);
        assert!(!info_after.can_upgrade_to_direct);

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
        let _ = std::fs::remove_file(&hub_db);
        let _ = std::fs::remove_file(&db_desktop);
        let _ = std::fs::remove_file(&db_phone);
        let _ = std::fs::remove_file(&db_bob);
    }

    #[test]
    fn test_local_profile_overlay_unknown_fallback_and_intro_conflicts() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_alice = std::env::temp_dir().join(format!("subverse_overlay_alice_{ts}.db"));
        let ks_alice = Arc::new(Mutex::new(HashMap::new()));

        let (alice, _) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_alice,
            Arc::clone(&ks_alice),
            "Alice Laptop",
            "Alice",
            "Alice bio",
        );

        // 1. Unknown identity never falls back to a raw/truncated root ID.
        let unknown_addr = "IujUYEIV79ObinRtN6sAWoR6MkOQvdnps-fAskk1fYk".to_string();
        let prof_unknown = alice.identity_profile(unknown_addr.clone());
        assert_eq!(prof_unknown.public_display_name, "");
        assert_eq!(prof_unknown.effective_display_name, UNKNOWN_PUBLIC_NAME);
        assert!(!prof_unknown.has_overlay);

        // 2. Setting a local profile overlay overrides display name, bio, and contact fields locally.
        let set_res = alice.set_local_profile_overlay(
            unknown_addr.clone(),
            LocalProfileOverlayPatch {
                display_name: "Tutorial Author (Local)".to_string(),
                bio: "Custom local note".to_string(),
                fields: vec![ProfileFieldItem {
                    kind: ProfileFieldKind::Email,
                    label: "Email".to_string(),
                    value: "tutor@example.org".to_string(),
                    publish_public: false,
                }],
            },
        );
        assert!(set_res.ok, "set_local_profile_overlay failed: {:?}", set_res.error_message);

        let prof_overlaid = alice.identity_profile(unknown_addr.clone());
        assert!(prof_overlaid.has_overlay);
        assert_eq!(prof_overlaid.public_display_name, "");
        assert_eq!(prof_overlaid.overlay_display_name, "Tutorial Author (Local)");
        assert_eq!(prof_overlaid.effective_display_name, "Tutorial Author (Local)");
        assert_eq!(prof_overlaid.overlay_fields.len(), 1);
        assert_eq!(prof_overlaid.overlay_fields[0].value, "tutor@example.org");

        // Verify GraphStore stores standard SubverseIdentity + EmailAddress nodes with Alice as `_asserter`
        // (and zero bespoke LocalProfileOverlay nodes), and author_names weaves Alice's assertion over blank public.
        let alice_root = alice.keys_snapshot().root_address;
        {
            let shared = kcats_db::open_shared_store(&db_alice).expect("open store");
            let store = shared.lock().expect("lock store");
            let mut params = HashMap::new();
            params.insert(
                "addr".to_string(),
                serde_json::Value::String(unknown_addr.clone()),
            );
            let cy = store
                .execute_cypher(
                    "MATCH (s:SubverseIdentity)-[:has_email]->(e:EmailAddress) WHERE s.address = $addr RETURN s.display_name AS dn, s._asserter AS asserter, s._stream_kind AS skind, e.address AS email",
                    &params,
                )
                .expect("cypher query");
            assert_eq!(cy.rows.len(), 1);
            assert_eq!(
                cy.rows[0].get("dn").and_then(|v| v.as_str()),
                Some("Tutorial Author (Local)")
            );
            assert_eq!(
                cy.rows[0].get("asserter").and_then(|v| v.as_str()),
                Some(alice_root.as_str())
            );
            assert_eq!(
                cy.rows[0].get("skind").and_then(|v| v.as_str()),
                Some("view")
            );
            assert_eq!(
                cy.rows[0].get("email").and_then(|v| v.as_str()),
                Some("tutor@example.org")
            );
        }
        {
            let db_names = alice.cached_identity_names();
            let guard = alice.inner.lock().unwrap();
            let woven_names = build_known_author_names(db_names, &guard);
            assert_eq!(
                woven_names.get(&unknown_addr).map(String::as_str),
                Some("Tutorial Author (Local)")
            );
        }

        // 3. Conflict detection when introducing:
        //    - Party with no overlay produces zero conflicts.
        //    - Party with overlay differing from blank public assertions produces conflicts for each differing field.
        let other_addr = "NoOverlayPeerRootAddress00000000000000000000".to_string();
        let no_conflict = alice.check_intro_conflicts(other_addr.clone(), other_addr.clone());
        assert!(no_conflict.conflicts.is_empty());

        let with_conflict = alice.check_intro_conflicts(unknown_addr.clone(), other_addr.clone());
        assert_eq!(with_conflict.conflicts.len(), 3);
        let name_c = with_conflict
            .conflicts
            .iter()
            .find(|c| c.field_key == "display_name")
            .expect("display_name conflict");
        assert_eq!(name_c.public_value, "");
        assert_eq!(name_c.overlay_value, "Tutorial Author (Local)");

        // 4. Clearing the local overlay reverts effective_display_name back to UNKNOWN_PUBLIC_NAME
        //    and removes all intro conflicts.
        let clear_res = alice.set_local_profile_overlay(
            unknown_addr.clone(),
            LocalProfileOverlayPatch {
                display_name: String::new(),
                bio: String::new(),
                fields: Vec::new(),
            },
        );
        assert!(clear_res.ok);
        let prof_cleared = alice.identity_profile(unknown_addr.clone());
        assert!(!prof_cleared.has_overlay);
        assert_eq!(prof_cleared.effective_display_name, UNKNOWN_PUBLIC_NAME);
        assert!(alice
            .check_intro_conflicts(unknown_addr, other_addr)
            .conflicts
            .is_empty());

        drop(alice);
        let _ = std::fs::remove_file(&db_alice);
    }

    #[test]
    fn previews_and_notifications_never_leak_raw_kcats_edn() {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_preview_clean_{ts}.db"));
        let mut cache_candidates = vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../android/app/src/main/assets/kcats_cache"),
        ];
        if let Some(pd) = directories::ProjectDirs::from("org", "skyrod", "kcats") {
            cache_candidates.push(pd.data_dir().join("cache"));
        }
        let cache_dir =
            resolve_preferred_kcats_cache_dir(&cache_candidates).expect("kcats stdlib cache dir");
        let _ = PlatformConfig::init(
            db_path.clone(),
            Cache::new(cache_dir).expect("valid kcats stdlib cache"),
        );

        let parse_one = |src: &str| -> Item {
            let mut env = Environment::default();
            serialize::parse_input(&mut env, src.to_string()).expect("parse kcats item");
            let done = TOKIO_RT
                .block_on(axiom::eval_with_limit(env, 10_000))
                .expect("eval kcats literal");
            done.stack.front().cloned().expect("expected ToS item")
        };

        // 1. FlightStatus card & ReplyText alert (wrapped in Message or standalone)
        let flight_card = parse_one(
            r#"[[type Message]
                [author_id "flight_pub"]
                [content [[type "FlightStatus"]
                          [id "flight:UA123:2027-01-01"]
                          [title "✈️ UA123 · GRU → ATL"]
                          [description "Landed · T2 G8 · Arr 18:42"]
                          [flight "UA123"]
                          [notify ✅]
                          [replace ✅]
                          [track_stream [[type Stream] [id "s_track"]]]]]
               ] association"#,
        );
        let flight_notif = message_body_for_notification(&db_path, &flight_card, None, None);
        assert_eq!(
            flight_notif,
            "✈️ UA123 · GRU → ATL — Landed · T2 G8 · Arr 18:42"
        );
        assert!(!flight_notif.contains("[["));

        let flight_alert = parse_one(
            r#"[[type Message]
                [content [[type "ReplyText"]
                          [text "✈️ **UA123** departed Gate B12 (on time)"]
                          [notify ✅]
                          [no_branch? ✅]]]
               ] association"#,
        );
        let alert_notif = message_body_for_notification(&db_path, &flight_alert, None, None);
        assert_eq!(alert_notif, "✈️ UA123 departed Gate B12 (on time)");
        assert!(!alert_notif.contains("ReplyText"));
        assert!(!alert_notif.contains("[["));

        // 2. Internal plumbing, modules, grants, and raw quotations never leak EDN or code
        let module_item = parse_one(
            r#"[[type KcatsModule] [id "mod_1"] [name "Antigravity"] [code [[foo [[definition [1 2 +]]]]]]] association"#,
        );
        assert!(is_silent_plumbing_item(&module_item));
        assert!(is_non_preview_weave_item(&module_item));
        assert_eq!(preview_summary_for_item(&db_path, &module_item), "");

        let raw_prog = parse_one(r#"[1 2 + [foo] 🚜 ▶️]"#);
        assert!(is_silent_plumbing_item(&raw_prog));
        assert_eq!(preview_summary_for_item(&db_path, &raw_prog), "");

        // 3. Ephemeral thinking/tool steps are marked non-preview so they don't clobber weave list summary
        let ephemeral_step = parse_one(
            r#"[[type Message]
                [half_life 600]
                [no_branch? ✅]
                [notify 🔳]
                [content "💭 Inspecting files…"]] association"#,
        );
        assert!(is_non_preview_weave_item(&ephemeral_step));

        // 4. Generic association fallback extracts human-readable title/description without raw brackets
        let custom_assoc = parse_one(
            r#"[[type CustomSensorReading] [name "Kitchen Temp"] [status "21.5 °C"] [raw_payload [1 2 3]]] association"#,
        );
        let custom_prev = preview_summary_for_item(&db_path, &custom_assoc);
        assert_eq!(custom_prev, "Kitchen Temp — 21.5 °C");
        assert!(!custom_prev.contains('['));

        // 5. Ephemeral 10-minute half_life weave records (Thinking & thoughts/tools) expire on GC & hydration
        let now_ms: i64 = 1_800_000_000_000;
        let fresh_thinking = parse_one(
            r#"[[type Message] [id "think_1"] [half_life 600] [no_branch? ✅] [notify 🔳]
                [content [[type "Thinking"] [id "think_1"] [title "💭 Thinking…"] [scope? ✅]]]] association"#,
        );
        assert!(!is_weave_item_expired_at(now_ms - 500_000, &fresh_thinking, 7.0, now_ms));
        // After 7 * 600s = 4200s (4,200,000 ms), item is expired
        assert!(is_weave_item_expired_at(now_ms - 4_200_000, &fresh_thinking, 7.0, now_ms));

        let durable_doc = parse_one(
            r#"[[type Message] [id "doc_1"] [content [[type "Document"] [id "doc_1"] [title "Answer"] [body "Durable"]]]] association"#,
        );
        assert!(!is_weave_item_expired_at(now_ms - 999_999_999, &durable_doc, 7.0, now_ms));

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn adhoc_multimedia_assocs_and_lists_render_preview_and_serialize_cleanly() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!(
            "subverse_adhoc_multimedia_{}_{}.db",
            std::process::id(),
            nanos
        ));
        use base64ct::Encoding as _;
        let mut cache_candidates = vec![
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../android/app/src/main/assets/kcats_cache"),
        ];
        if let Some(pd) = directories::ProjectDirs::from("org", "skyrod", "kcats") {
            cache_candidates.push(pd.data_dir().join("cache"));
        }
        let cache_dir =
            resolve_preferred_kcats_cache_dir(&cache_candidates).expect("kcats stdlib cache dir");
        let _ = PlatformConfig::init(
            db_path.clone(),
            Cache::new(cache_dir).expect("valid kcats stdlib cache"),
        );

        let parse_one = |src: &str| -> Item {
            let mut env = Environment::default();
            serialize::parse_input(&mut env, src.to_string()).expect("parse kcats item");
            let done = TOKIO_RT
                .block_on(axiom::eval_with_limit(env, 10_000))
                .expect("eval kcats literal");
            done.stack.front().cloned().expect("expected ToS item")
        };

        let png_bytes = make_gradient_png(8, 8, 40, 90, 180);
        let b64_png = base64ct::Base64UrlUnpadded::encode_string(&png_bytes);
        let adhoc_src = format!(
            r#"[[text "Why does this button overlap on mobile?"]
                [image [[type "Image"]
                        [id "img_shot_1"]
                        [filename "overlap.png"]
                        [mime_type "image/png"]
                        [data #b64 "{b64_png}"]]]] association"#
        );
        let adhoc_item = parse_one(&adhoc_src);

        // 1. Ad-hoc untyped association keeps full-width Image & Text fields (no media_node 48px thumbnail hijack, no type_label/title)
        let mut handles = HashMap::new();
        let mut next_seq = 0u64;
        let handoffs = HashMap::new();
        let author_names = HashMap::new();
        let known_contacts = HashSet::new();
        let intro_statuses = HashMap::new();
        let rel_counts = HashMap::new();
        let tree = {
            let mut builder = mapper::ArenaBuilder {
                db_path: &db_path,
                nodes: Vec::new(),
                handle_registry: &mut handles,
                slot_drills: None,
                next_handle_seq: &mut next_seq,
                stack_items: &[],
                handoff_labels: &handoffs,
                local_identities: &[],
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &known_contacts,
                intro_statuses: &intro_statuses,
                relation_counts: &rel_counts,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: None,
                summary_only_docs: false,
            };
            builder.build_tree(&adhoc_item, true)
        };
        let root_node = &tree.nodes[tree.root as usize];
        match &root_node.kind {
            UiKind::AssociationCard {
                type_label,
                title,
                media_node,
                fields,
                ..
            } => {
                assert!(type_label.is_none());
                assert!(title.is_none());
                assert!(
                    media_node.is_none(),
                    "Untyped ad-hoc assoc must keep Image as full-width field instead of tiny media_node avatar"
                );
                assert_eq!(fields.len(), 2);
                let has_full_img = fields.iter().any(|f| {
                    matches!(
                        tree.nodes[f.value_node as usize].kind,
                        UiKind::Image {
                            preview_bytes: Some(_),
                            ..
                        }
                    )
                });
                let has_prose_txt = fields.iter().any(|f| {
                    matches!(
                        &tree.nodes[f.value_node as usize].kind,
                        UiKind::Text { value, .. } if value.contains("Why does this button overlap")
                    )
                });
                assert!(has_full_img);
                assert!(has_prose_txt);
            }
            other => panic!("Expected headerless AssociationCard, got {other:?}"),
        }

        // 2. Plain text `[type "Note" text "..."]` renders directly as UiKind::Text without AssociationCard chrome
        let plain_note = parse_one(r#"[[type "Note"] [id "n_1"] [text "Direct note body"]] association"#);
        let note_tree = {
            let mut builder = mapper::ArenaBuilder {
                db_path: &db_path,
                nodes: Vec::new(),
                handle_registry: &mut handles,
                slot_drills: None,
                next_handle_seq: &mut next_seq,
                stack_items: &[],
                handoff_labels: &handoffs,
                local_identities: &[],
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &known_contacts,
                intro_statuses: &intro_statuses,
                relation_counts: &rel_counts,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: None,
                summary_only_docs: false,
            };
            builder.build_tree(&plain_note, true)
        };
        assert!(matches!(
            &note_tree.nodes[note_tree.root as usize].kind,
            UiKind::Text { value, .. } if value == "Direct note body"
        ));

        // 3. Previews for both ad-hoc multimedia assocs and mixed `[<Image> "text"]` lists combine glyph + prose
        assert_eq!(
            preview_summary_for_item(&db_path, &adhoc_item),
            "🖼️ Why does this button overlap on mobile?"
        );
        let mixed_list = parse_one(&format!(
            r#"[[[type "Image"] [id "img_shot_1"] [filename "overlap.png"] [data #b64 "{b64_png}"]]
                "Why does this button overlap on mobile?"]"#
        ));
        assert_eq!(
            preview_summary_for_item(&db_path, &mixed_list),
            "🖼️ Why does this button overlap on mobile?"
        );

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn weave_control_point_and_dynamic_inputs_refcount_and_map_substream_no_autofollow() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_weave_ctl_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));
        let (node, _) =
            provision_via_onboarding(&cache_dir, &schemas_dir, &db_path, ks, "Dev", "Alice", "");

        // 1. Verify `MapSubstream` and `MapTile` are exempted from recursive auto-follow
        let map_sub_item = parse_kcats_literal(
            r#"[[type MapSubstream]
                [id "maps:sub:03"]
                [quadkey_prefix "03"]
                [substream_cap [[type Stream]
                                [id "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi"]
                                [script-hash "IujUYEIV79ObinRtN6sAWoR6MkOQvdnps-fAskk1fYk"]
                                [encrypted 🔳]]]]"#,
        );
        assert!(
            extract_embedded_substreams(&map_sub_item).is_empty(),
            "MapSubstream must NOT trigger recursive commit-scanner auto-follow"
        );

        // Create two dynamic location streams and launch a custom weave that subscribes/unsubscribes via `node [weave]`!
        let setup_out = node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[key "dyn:track:a"] [title "Track A"] [encrypted 🔳]] stream
            [[key "dyn:track:b"] [title "Track B"] [encrypted 🔳]] stream
            [[id "weave_dyn_test"]
             [title "Dynamic Map Weave"]
             [local-input? ✅]
             [program
              [🗑️
               [[[running ✅]] association
                [[[running] 🔍] 🛡️]
                [🗑️
                 node [weave local-input] 🔍 node [weave inputs events] 🔍 pair attend
                 [first pipe-info [endpoint handoff] 🔍
                  node [weave local-input] 🔍 pipe-info [endpoint handoff] 🔍 =] 🛡️ ▶️
                 [🗑️ second
                  [[[[cmd] 🔍 "sub" =]
                    [🗑️ [cap] 🔍 node [weave inputs add] 🔍 🔀 ask 📤 •🗑️ 🗑️]]
                   [[[cmd] 🔍 "unsub" =]
                    [🗑️ [cap] 🔍 node [weave inputs remove] 🔍 🔀 ask 📤 •🗑️ 🗑️]]
                   [[✅] [🗑️ 🗑️]]]
                  decide]
                 [second [item] 🔍 node [weave display] 🔍 🔀 📮 🗑️]
                 ↔️]
                ⏳ ▶️ 🗑️]
               ▶️]]]
            weave
            "weave_dyn_test" weave-control [type] 🔍
            "#
            .to_string(),
        );
        assert!(setup_out.ok, "setup failed: {:?}", setup_out.error_message);
        let stack_top = {
            let g = node.inner.lock().unwrap();
            g.env.stack.front().cloned().unwrap()
        };
        assert_eq!(item_as_str(&stack_top).as_deref(), Some("WeaveControl"));

        // Evaluate `here` inside `weave_dyn_test` and dynamically subscribe `Track A` via `node [weave]` (inside) and `Track B` via `here` (outside)!
        let sub_out = node.eval_kcats(
            "weave_dyn_test".to_string(),
            r#"
            🗑️ 🗑️
            ;; Stack now has: track_a_pipe (NoS), track_b_pipe (ToS)
            👥 stream-cap here [inputs add] 🔍 🔀 ask 📤 •🗑️ 🗑️
            🔀
            👥 stream-cap [[cmd "sub"] [cap 1️⃣]] 🎒 association send
            ;; Append a Location point to each stream!
            [[id "loc_a1"] [type Location] [lat 35.68] [lon 139.76] [address "Tokyo"]] association 📮
            🔀
            [[id "loc_b1"] [type Location] [lat 37.77] [lon -122.41] [address "SF"]] association 📮
            here [inputs list] 🔍 🔳 ask 📤 •🗑️ 📏
            "#
            .to_string(),
        );
        assert!(sub_out.ok, "sub_out failed: {:?}", sub_out.error_message);

        // Wait up to 3s for both dynamic Location items to appear in `weave_dyn_test` display items
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_both = false;
        while Instant::now() < deadline {
            let items = node.weave_items("weave_dyn_test".to_string());
            let ids: HashSet<String> = items
                .into_iter()
                .filter_map(|wi| {
                    wi.content
                        .nodes
                        .get(wi.content.root as usize)
                        .and_then(|n| n.item_id.clone())
                })
                .collect();
            if ids.contains("loc_a1") && ids.contains("loc_b1") {
                saw_both = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        if !saw_both {
            let g = node.inner.lock().unwrap();
            let w = g.weaves.get("weave_dyn_test").unwrap();
            let t_info = w.task_handle.as_ref().map(|t| format!("{t:?}"));
            let raw_items: Vec<String> = w.items.iter().map(|r| format!("{}: {}", r.id, r.item.emit())).collect();
            panic!(
                "weave_dyn_test did not receive both items; task={t_info:?}, dyn_in_keys={:?}, raw_items={raw_items:?}",
                w.dyn_ctl.dynamic_inputs.keys().collect::<Vec<_>>()
            );
        }

        let ref_cnt_before = node.inner.lock().unwrap().dynamic_stream_refs.len();
        assert_eq!(ref_cnt_before, 2);

        // Remove all dynamic inputs via `here [inputs remove] 🔍 "all" ask` and verify refcounts drop to 0!
        let rem_out = node.eval_kcats(
            "weave_dyn_test".to_string(),
            r#"🗑️ here [inputs remove] 🔍 "all" ask 📤 •🗑️"#.to_string(),
        );
        assert!(rem_out.ok, "rem_out failed: {:?}", rem_out.error_message);
        let ref_cnt_after = node.inner.lock().unwrap().dynamic_stream_refs.len();
        assert_eq!(ref_cnt_after, 0, "dynamic_stream_refs must drop to 0 after removing dynamic inputs");

        drop(node);
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn local_timezone_formatting_and_node_os_timezone_pipe() {
        use chrono::{DateTime, FixedOffset, Utc};

        // 1. Offset string formatting across negative, zero, and half-hour offsets.
        assert_eq!(timezone::format_utc_offset(-18_000), "-05:00");
        assert_eq!(timezone::format_utc_offset(0), "+00:00");
        assert_eq!(timezone::format_utc_offset(19_800), "+05:30");
        assert_eq!(timezone::format_utc_offset(-12_600), "-03:30");

        // 2. Local date rollover vs UTC:
        //    2027-01-02T01:30:00Z is 2027-01-01 20:30 in UTC-05:00 (same local day as 2027-01-01 10:00-05:00)
        //    and 2027-01-02 10:30 in UTC+09:00 (different local day from 2027-01-01 23:00+09:00).
        let utc_instant = DateTime::<Utc>::from_timestamp(1798853400, 0).unwrap(); // 2027-01-02T01:30:00Z
        assert_eq!(utc_instant.format("%Y-%m-%dT%H:%M:%SZ").to_string(), "2027-01-02T01:30:00Z");

        let est = FixedOffset::west_opt(5 * 3600).unwrap();
        let now_est = DateTime::<Utc>::from_timestamp(1798815600, 0)
            .unwrap()
            .with_timezone(&est); // 2027-01-01 10:00:00-05:00
        assert_eq!(
            timezone::format_local_dt(utc_instant.with_timezone(&est), now_est),
            "20:30"
        );

        let jst = FixedOffset::east_opt(9 * 3600).unwrap();
        let now_jst = DateTime::<Utc>::from_timestamp(1798812000, 0)
            .unwrap()
            .with_timezone(&jst); // 2027-01-01 23:00:00+09:00
        assert_eq!(
            timezone::format_local_dt(utc_instant.with_timezone(&jst), now_jst),
            "2027-01-02 10:30"
        );

        // 3. `mapper::format_epoch_ms` & `CalendarEvent` / `UiKind::Timestamp` use system local time.
        let sample_ms = 1_704_114_000_000i64; // 2024-01-01T13:00:00Z
        let expected_full = timezone::format_epoch_ms_full(sample_ms);
        assert_eq!(mapper::format_epoch_ms(sample_ms), expected_full);
        assert_eq!(mapper::format_epoch_ms(0), "");

        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_tz_mapper_{nanos}.db"));
        let mut handles = HashMap::new();
        let mut next_seq = 1u64;
        let handoffs = HashMap::new();
        let author_names = HashMap::new();
        let known_contacts = HashSet::new();
        let intro_statuses = HashMap::new();
        let rel_counts = HashMap::new();

        let cal_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("CalendarEvent")),
            (fit!("id"), fit!("ev_tz_1")),
            (fit!("title"), fit!("Standup")),
            (fit!("is_all_day"), false.fit()),
            (fit!("start_epoch_ms"), Item::Int(sample_ms)),
            (fit!("start_time"), "2024-01-01T13:00:00Z".to_string().fit()),
        ])
        .fit();
        let cal_tree = {
            let mut builder = mapper::ArenaBuilder {
                db_path: &db_path,
                nodes: Vec::new(),
                handle_registry: &mut handles,
                slot_drills: None,
                next_handle_seq: &mut next_seq,
                stack_items: &[],
                handoff_labels: &handoffs,
                local_identities: &[],
                author_names: &author_names,
                identity_resolver: None,
                known_contact_addrs: &known_contacts,
                intro_statuses: &intro_statuses,
                relation_counts: &rel_counts,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: None,
                known_items: None,
                handle_prefix: None,
                summary_only_docs: false,
            };
            builder.build_tree(&cal_item, true)
        };
        match &cal_tree.nodes[cal_tree.root as usize].kind {
            UiKind::AssociationCard { fields, .. } => {
                let start_field = fields
                    .iter()
                    .find(|f| f.key == "start_time")
                    .expect("start_time field on CalendarEvent card");
                match &cal_tree.nodes[start_field.value_node as usize].kind {
                    UiKind::Timestamp { epoch_ms, display } => {
                        assert_eq!(*epoch_ms, sample_ms);
                        assert_eq!(display, &expected_full);
                    }
                    other => panic!("expected UiKind::Timestamp for start_time, got {other:?}"),
                }
            }
            other => panic!("expected AssociationCard for CalendarEvent, got {other:?}"),
        }
        let _ = std::fs::remove_file(&db_path);

        // 4. `node [os timezone]` works in both full REPL `node` and sandboxed `weave_node`.
        let tmp = std::env::temp_dir().join(format!("subverse_os_tz_test_{nanos}"));
        let _ = std::fs::create_dir_all(&tmp);
        let node_db = tmp.join("node.db");
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            node_db.to_string_lossy().to_string(),
            "Timezone Tester".to_string(),
            Arc::new(MockHost),
        );

        let tz_now_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [os timezone] 🔍 🔳 ask 📤 •🗑️"#.to_string(),
        );
        assert!(tz_now_res.ok, "node [os timezone] failed: {:?}", tz_now_res.error_message);
        let tz_now_item = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .expect("timezone assoc on stack");
        let tz_entries = extract_assoc_entries(&tz_now_item).expect("TimeZone assoc");
        let expected_now = timezone::system_timezone_info(None);
        assert_eq!(
            tz_entries.get("type").and_then(item_as_str).as_deref(),
            Some("TimeZone")
        );
        assert_eq!(
            tz_entries.get("name").and_then(item_as_str).as_deref(),
            Some(expected_now.name.as_str())
        );
        assert_eq!(
            tz_entries.get("offset").and_then(item_as_str).as_deref(),
            Some(expected_now.offset.as_str())
        );
        assert_eq!(
            tz_entries.get("offset_seconds").and_then(mapper::item_as_i64),
            Some(expected_now.offset_seconds)
        );
        assert_eq!(
            tz_entries.get("offset_minutes").and_then(mapper::item_as_i64),
            Some(expected_now.offset_minutes)
        );
        assert!(tz_entries
            .get("local_iso")
            .and_then(item_as_str)
            .is_some_and(|s| s.ends_with(&expected_now.offset)));
        node.drop_slot(0);

        // Querying with an explicit epoch_ms also returns `epoch_ms` and `display` in local time.
        let tz_at_res = node.eval_kcats(
            "workspace".to_string(),
            format!(r#"node [os timezone] 🔍 {sample_ms} ask 📤 •🗑️"#),
        );
        assert!(tz_at_res.ok, "node [os timezone] at epoch_ms failed: {:?}", tz_at_res.error_message);
        let tz_at_item = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .cloned()
            .expect("timezone at epoch_ms assoc");
        let tz_at_entries = extract_assoc_entries(&tz_at_item).expect("TimeZone at epoch_ms assoc");
        let expected_at = timezone::system_timezone_info(Some(sample_ms));
        assert_eq!(
            tz_at_entries.get("epoch_ms").and_then(mapper::item_as_i64),
            Some(sample_ms)
        );
        assert_eq!(
            tz_at_entries.get("display").and_then(item_as_str).as_deref(),
            Some(expected_at.display.as_str())
        );
        assert_eq!(
            tz_at_entries.get("offset_seconds").and_then(mapper::item_as_i64),
            Some(expected_at.offset_seconds)
        );
        node.drop_slot(0);

        // Sandboxed `weave_node` exposes `os/timezone` (read-only) but NOT `os/open`.
        let weave_node_cap = node
            .inner
            .lock()
            .unwrap()
            .weave_node_cap_assoc
            .clone()
            .expect("weave_node_cap_assoc initialized");
        let wn_entries = extract_assoc_entries(&weave_node_cap).expect("weave_node assoc");
        let wn_os = extract_assoc_entries(wn_entries.get("os").expect("weave_node [os]"))
            .expect("weave_node [os] assoc");
        assert!(wn_os.contains_key("timezone"));
        assert!(!wn_os.contains_key("open"));
        assert!(!wn_os.contains_key("contacts"));

        drop(node);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn offline_online_transition_restores_relay_and_catches_up_behind_weave_heads_fast() {
        struct ToggleNetHost {
            online: std::sync::atomic::AtomicBool,
            store: Mutex<HashMap<String, Vec<u8>>>,
        }
        impl ToggleNetHost {
            fn new(initial_online: bool) -> Self {
                Self {
                    online: std::sync::atomic::AtomicBool::new(initial_online),
                    store: Mutex::new(HashMap::new()),
                }
            }
            fn set_online(&self, on: bool) -> HostNetworkState {
                self.online.store(on, std::sync::atomic::Ordering::Release);
                self.network_state()
            }
        }
        impl PlatformHost for ToggleNetHost {
            fn network_state(&self) -> HostNetworkState {
                let on = self.online.load(std::sync::atomic::Ordering::Acquire);
                HostNetworkState {
                    online: on,
                    metered: false,
                    saver: false,
                    kind: on.then(|| "wifi".to_string()),
                }
            }
            fn power_state(&self) -> HostPowerState {
                MockHost.power_state()
            }
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _: bool) {}
            fn launch_payment_uri(&self, _: String) -> bool {
                true
            }
            fn os_permission_status(&self, _: OsDataDomain) -> OsPermissionStatus {
                OsPermissionStatus::Unsupported
            }
            fn ensure_os_domain_started(&self, _: OsDataDomain) -> bool {
                false
            }
            fn stop_os_domain(&self, _: OsDataDomain) {}
            fn present_native_add_contact(&self, _: NativeContactRecord) -> bool {
                false
            }
            fn present_native_add_calendar_event(&self, _: NativeCalendarEventRecord) -> bool {
                false
            }
            fn on_event(&self, _: NodeEvent) {}
        }

        // Verify background worker waits stay fast on desktop/foreground instead of 3600s/300s
        assert!(compute_bg_worker_wait(0, false, true, true, 4) <= Duration::from_secs(6));
        assert!(compute_bg_worker_wait(0, true, true, true, 300) <= Duration::from_secs(6));

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp = std::env::temp_dir().join(format!("subverse_offline_catchup_{unique_ns}"));
        let _ = std::fs::create_dir_all(&tmp);

        // Start a dedicated loopback relay hub
        let hub_cfg = assoc::Association::derive_iter([
            (
                fit!("listen"),
                List::derive_iter([Item::derive("/ip4/127.0.0.1/tcp/0".to_string())]).fit(),
            ),
            (fit!("mdns"), false.fit()),
            (fit!("relay-server"), true.fit()),
            (
                fit!("db"),
                tmp.join("hub.db").to_string_lossy().to_string().fit(),
            ),
        ])
        .fit();
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future()).expect("hub");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub addr");

        let alice_host = Arc::new(ToggleNetHost::new(true));
        let bob_host = Arc::new(ToggleNetHost::new(true));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            tmp.join("alice.db").to_string_lossy().to_string(),
            "Alice".to_string(),
            alice_host.clone(),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            tmp.join("bob.db").to_string_lossy().to_string(),
            "Bob".to_string(),
            bob_host.clone(),
        );

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        introduce_via_qr(&alice, &bob, "Bob", "Alice", true);

        let a_root = alice.public_identity().address;
        let b_root = bob.public_identity().address;
        let alice_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let bob_wid = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        alice.send_to_weave(alice_wid.clone(), "Hello before offline".to_string());

        let mut got_initial = false;
        for _ in 0..40 {
            if bob
                .weaves()
                .iter()
                .any(|w| w.weave_id == bob_wid && w.preview.contains("Hello before offline"))
            {
                got_initial = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(got_initial, "Bob should receive initial message before going offline");

        // Bob goes offline and drops connections; meanwhile Alice rotates network and sends 2 messages
        // while Bob's local head is behind Alice's head.
        let off_state = bob_host.set_online(false);
        bob.notify_network_changed(off_state);
        std::thread::sleep(Duration::from_millis(250));
        assert_eq!(bob.peer_mesh_status().reachability_label, "Offline");

        alice.notify_network_changed(alice_host.set_online(true));
        std::thread::sleep(Duration::from_millis(300));
        alice.send_to_weave(alice_wid.clone(), "Missed message 1".to_string());
        alice.send_to_weave(alice_wid, "Missed message 2".to_string());

        // Bob comes back online -> must restore relay and catch up on behind heads within seconds!
        let back_online_at = Instant::now();
        let on_state = bob_host.set_online(true);
        bob.notify_network_changed(on_state);

        let mut caught_up = false;
        while back_online_at.elapsed() < Duration::from_secs(5) {
            if bob
                .weaves()
                .iter()
                .any(|w| w.weave_id == bob_wid && w.preview.contains("Missed message 2"))
            {
                caught_up = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            caught_up,
            "Bob must restore relay and catch up on behind weave heads within <5s (preview={:?}, mesh={:?})",
            bob.weaves(),
            bob.peer_mesh_status()
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
        drop(alice);
        drop(bob);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    struct MockLocationHost {
        keystore: Mutex<HashMap<String, Vec<u8>>>,
        location_perm: Mutex<OsPermissionStatus>,
        start_calls: std::sync::atomic::AtomicU32,
        stop_calls: std::sync::atomic::AtomicU32,
        initial_fix: Mutex<Option<NativeLocationRecord>>,
        deny_prompt: std::sync::atomic::AtomicBool,
        provider_unavailable: std::sync::atomic::AtomicBool,
        node_ref: Mutex<Option<Weak<SubverseNode>>>,
    }

    impl MockLocationHost {
        fn new(initial: Option<NativeLocationRecord>) -> Self {
            Self {
                keystore: Mutex::new(HashMap::new()),
                location_perm: Mutex::new(OsPermissionStatus::NotDetermined),
                start_calls: std::sync::atomic::AtomicU32::new(0),
                stop_calls: std::sync::atomic::AtomicU32::new(0),
                initial_fix: Mutex::new(initial),
                deny_prompt: std::sync::atomic::AtomicBool::new(false),
                provider_unavailable: std::sync::atomic::AtomicBool::new(false),
                node_ref: Mutex::new(None),
            }
        }
    }

    impl PlatformHost for MockLocationHost {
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
            MockHost.os_entropy(num_bytes)
        }
        fn secure_get(&self, key: String) -> Option<Vec<u8>> {
            self.keystore.lock().unwrap().get(&key).cloned()
        }
        fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
            self.keystore.lock().unwrap().insert(key, value);
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            false
        }
        fn os_permission_status(&self, domain: OsDataDomain) -> OsPermissionStatus {
            match domain {
                OsDataDomain::Location => *self.location_perm.lock().unwrap(),
                _ => OsPermissionStatus::Unsupported,
            }
        }
        fn ensure_os_domain_started(&self, domain: OsDataDomain) -> bool {
            if domain != OsDataDomain::Location {
                return false;
            }
            self.start_calls
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if self.deny_prompt.load(std::sync::atomic::Ordering::SeqCst) {
                *self.location_perm.lock().unwrap() = OsPermissionStatus::Denied;
                return false;
            }
            *self.location_perm.lock().unwrap() = OsPermissionStatus::Granted;
            if self
                .provider_unavailable
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return false;
            }
            if let Some(node) = self.node_ref.lock().unwrap().as_ref().and_then(Weak::upgrade) {
                if let Some(fix) = self.initial_fix.lock().unwrap().clone() {
                    node.sync_native_location(fix);
                }
            }
            true
        }
        fn stop_os_domain(&self, domain: OsDataDomain) {
            if domain == OsDataDomain::Location {
                self.stop_calls
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        fn present_native_add_contact(&self, _contact: NativeContactRecord) -> bool {
            false
        }
        fn present_native_add_calendar_event(&self, _event: NativeCalendarEventRecord) -> bool {
            false
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    fn boot_location_test_node(label: &str, host: Arc<MockLocationHost>) -> Arc<SubverseNode> {
        let cache = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db = std::env::temp_dir().join(format!("subverse_loc_{label}_{unique_ns}.db"));
        let node = SubverseNode::new_unprovisioned(
            cache.to_string_lossy().into_owned(),
            schemas.to_string_lossy().into_owned(),
            db.to_string_lossy().into_owned(),
            format!("Test ({label})"),
            host.clone(),
        );
        *host.node_ref.lock().unwrap() = Some(Arc::downgrade(&node));
        node
    }

    fn sample_rich_location(lat: f64, lon: f64, ts_ms: i64, heading: Option<f64>) -> NativeLocationRecord {
        NativeLocationRecord {
            lat,
            lon,
            timestamp_ms: ts_ms,
            accuracy_m: Some(4.5),
            altitude_m: Some(812.3),
            vertical_accuracy_m: Some(2.1),
            speed_mps: Some(1.6),
            speed_accuracy_mps: Some(0.2),
            heading_deg: heading,
            heading_accuracy_deg: Some(5.0),
            floor: Some(3),
            provider: Some("gps".to_string()),
            is_mock: Some(false),
            msl_altitude_m: Some(785.9),
            msl_altitude_accuracy_m: Some(3.0),
            elapsed_realtime_ns: Some(98_765_432_100),
            elapsed_realtime_uncertainty_ns: Some(25.0),
            satellites: Some(14),
            network_location_type: Some("wifi".to_string()),
            ellipsoidal_altitude_m: Some(812.3),
            is_produced_by_accessory: Some(true),
            description: Some("GNSS+WiFi".to_string()),
            extras: vec![NativeLocationExtra {
                key: "android_gnss_constellation".to_string(),
                string_val: Some("Galileo".to_string()),
                float_val: None,
                int_val: None,
                bool_val: None,
            }],
        }
    }

    #[test]
    fn os_location_lazy_permission_normalized_and_platform_fields_and_auto_stop() {
        let fix = sample_rich_location(-23.5505, -46.6333, 1_798_800_000_000, Some(135.0));
        let host = Arc::new(MockLocationHost::new(Some(fix)));
        let node = boot_location_test_node("lazy_fields", host.clone());
        onboard_pim_node(&node, "Alice");

        // Zero permission prompts at boot or when inspecting status!
        let st_before = node.eval_kcats(
            "workspace".to_string(),
            r#"node [os status] 🔍 🔳 ask 📤 •🗑️ [location permission] 🔍"#.to_string(),
        );
        assert!(st_before.ok, "os status failed: {:?}", st_before.error_message);
        let perm_str = node
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .front()
            .and_then(item_as_str)
            .unwrap_or_default();
        assert_eq!(perm_str, "not_determined");
        assert_eq!(host.start_calls.load(std::sync::atomic::Ordering::SeqCst), 0);

        // First read via `location` REPL word prompts permission once, preserves ALL normalized
        // and platform-specific fields, and releases the watch pipe so GPS auto-stops!
        let loc_eval = node.eval_kcats("workspace".to_string(), "location".to_string());
        assert!(loc_eval.ok, "location failed: {:?}", loc_eval.error_message);
        assert_eq!(host.start_calls.load(std::sync::atomic::Ordering::SeqCst), 1);

        let top_loc = node.inner.lock().unwrap().env.stack.front().cloned().expect("Location on ToS");
        let entries = extract_assoc_entries(&top_loc).expect("Location must be an association");
        assert_eq!(entries.get("type").and_then(item_as_str).as_deref(), Some("Location"));
        assert!((entries.get("lat").and_then(mapper::item_as_f64).unwrap() - (-23.5505)).abs() < 1e-6);
        assert!((entries.get("lon").and_then(mapper::item_as_f64).unwrap() - (-46.6333)).abs() < 1e-6);
        assert_eq!(entries.get("timestamp_ms").and_then(mapper::item_as_i64), Some(1_798_800_000_000));
        assert_eq!(entries.get("accuracy_m").and_then(mapper::item_as_f64), Some(4.5));
        assert_eq!(entries.get("altitude_m").and_then(mapper::item_as_f64), Some(812.3));
        assert_eq!(entries.get("vertical_accuracy_m").and_then(mapper::item_as_f64), Some(2.1));
        assert_eq!(entries.get("speed_mps").and_then(mapper::item_as_f64), Some(1.6));
        assert_eq!(entries.get("heading_deg").and_then(mapper::item_as_f64), Some(135.0));
        assert_eq!(entries.get("floor").and_then(mapper::item_as_i64), Some(3));
        assert_eq!(entries.get("provider").and_then(item_as_str).as_deref(), Some("gps"));
        assert_eq!(entries.get("is_mock?").map(mapper::item_as_bool), Some(false));
        // Platform-specific extended keys preserved under distinct names:
        assert_eq!(entries.get("msl_altitude_m").and_then(mapper::item_as_f64), Some(785.9));
        assert_eq!(entries.get("elapsed_realtime_ns").and_then(mapper::item_as_i64), Some(98_765_432_100));
        assert_eq!(entries.get("satellites").and_then(mapper::item_as_i64), Some(14));
        assert_eq!(entries.get("ellipsoidal_altitude_m").and_then(mapper::item_as_f64), Some(812.3));
        assert_eq!(entries.get("is_produced_by_accessory?").map(mapper::item_as_bool), Some(true));
        assert_eq!(entries.get("description").and_then(item_as_str).as_deref(), Some("GNSS+WiFi"));
        assert_eq!(
            entries.get("android_gnss_constellation").and_then(item_as_str).as_deref(),
            Some("Galileo")
        );

        // After the one-shot watch pipe is dropped (`•🗑️`), active subscribers == 0 -> auto-stops GPS!
        let mut stopped = false;
        for _ in 0..45 {
            if host.stop_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1 {
                stopped = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(stopped, "expected stop_os_domain(Location) after watch pipe dropped");
    }

    #[test]
    fn os_location_per_client_coalescing_no_backlog_and_timed_eof_empty_list() {
        let fix1 = sample_rich_location(37.7749, -122.4194, 1_798_800_001_000, Some(90.0));
        let host = Arc::new(MockLocationHost::new(Some(fix1)));
        let node = boot_location_test_node("coalesce_eof", host.clone());
        onboard_pim_node(&node, "Alice");

        // Open two independent per-client watch pipes (`p1` with 900ms expiration, `p2` unbounded)
        let open_res = node.eval_kcats(
            "workspace".to_string(),
            r#"node [os location] 🔍 [[duration_ms 900]] ask node [os location] 🔍 🔳 ask"#.to_string(),
        );
        assert!(open_res.ok, "opening 2 location pipes failed: {:?}", open_res.error_message);

        // Both p2 (ToS) and p1 (NoS) must receive Fix #1 independently without stealing!
        let take_first_both = node.eval_kcats(
            "workspace".to_string(),
            r#"📤 [lat] 🔍 [📤 [lat] 🔍] •🪄"#.to_string(),
        );
        assert!(take_first_both.ok, "taking initial fix from both pipes failed: {:?}", take_first_both.error_message);
        {
            let mut g = node.inner.lock().unwrap();
            let lat2 = g.env.stack.pop_front().and_then(|i| mapper::item_as_f64(&i)).unwrap();
            let _p2 = g.env.stack.pop_front().unwrap();
            let lat1 = g.env.stack.pop_front().and_then(|i| mapper::item_as_f64(&i)).unwrap();
            assert!((lat1 - 37.7749).abs() < 1e-6);
            assert!((lat2 - 37.7749).abs() < 1e-6);
            // Leave `p1` (the 900ms timed pipe) on ToS!
        }

        // Fire 20 rapid updates while `p1` is idle (not calling `📤` yet).
        for step in 1..=20 {
            let lat = 37.7749 + (step as f64) * 0.001;
            node.sync_native_location(sample_rich_location(
                lat,
                -122.4194,
                1_798_800_001_000 + (step as i64) * 10,
                Some(90.0),
            ));
        }
        std::thread::sleep(Duration::from_millis(80));

        // Next `📤` on `p1` MUST get the coalesced latest fix (#20: 37.7949) immediately — zero backlog!
        let take_coalesced = node.eval_kcats(
            "workspace".to_string(),
            r#"📤 [lat] 🔍"#.to_string(),
        );
        assert!(take_coalesced.ok);
        let latest_lat = {
            let mut g = node.inner.lock().unwrap();
            g.env.stack.pop_front().and_then(|i| mapper::item_as_f64(&i)).unwrap()
        };
        assert!(
            (latest_lat - 37.7949).abs() < 1e-6,
            "expected coalesced latest fix 37.7949 without stale backlog, got {latest_lat}"
        );

        // Wait for `p1`'s 900ms duration to expire -> `📤` must emit `[]` (`🔳` EOF, `[] =` is true)!
        let take_eof = node.eval_kcats(
            "workspace".to_string(),
            r#"📤 [] ="#.to_string(),
        );
        assert!(take_eof.ok, "EOF take failed: {:?}", take_eof.error_message);
        let is_empty_list_eof = {
            let mut g = node.inner.lock().unwrap();
            let flag = g.env.stack.pop_front().unwrap();
            let _ = g.env.stack.pop_front(); // drop closed pipe
            mapper::item_as_bool(&flag)
        };
        assert!(
            is_empty_list_eof,
            "expired location watch pipe must signal end-of-stream with empty list []"
        );
    }

    #[test]
    fn os_location_p2p_live_share_auto_expiry_and_early_stop_renders_live_map() {
        let fix1 = sample_rich_location(35.6812, 139.7671, 1_798_800_100_000, Some(45.0));
        let host_a = Arc::new(MockLocationHost::new(Some(fix1)));
        let host_b = Arc::new(MockLocationHost::new(None));
        let alice = boot_location_test_node("p2p_live_a", host_a.clone());
        let bob = boot_location_test_node("p2p_live_b", host_b);

        onboard_pim_node(&alice, "Alice");
        onboard_pim_node(&bob, "Bob");

        // Connect Alice <-> Bob directly & introduce via QR
        let b_addrs = bob.peer_mesh_status().listen_addrs;
        for addr in b_addrs.iter().take(4) {
            let _ = alice.eval_kcats(
                "workspace".to_string(),
                format!(r#"local-peer "{addr}" peer-connect"#),
            );
        }
        introduce_via_qr(&alice, &bob, "Bob", "Alice", false);
        let a_root = alice.public_identity().address;
        let b_root = bob.public_identity().address;

        let alice_dm_wid = alice
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(b_root.as_str()))
            .expect("Alice DM weave with Bob")
            .weave_id;
        let bob_dm_wid = bob
            .weaves()
            .into_iter()
            .find(|w| w.peer_root_address.as_deref() == Some(a_root.as_str()))
            .expect("Bob DM weave with Alice")
            .weave_id;

        // 1. Alice shares live location for 1.8s into Bob's DM weave using `share-location send`
        let share_out = alice.eval_kcats(
            alice_dm_wid.clone(),
            r#"[[duration_ms 1800] [min_interval_ms 50] [min_distance_m 1.0]] share-location send"#
                .to_string(),
        );
        assert!(share_out.ok, "Alice share-location failed: {:?}", share_out.error_message);
        assert_eq!(alice.active_location_shares().len(), 1);

        // Push 2 moving trackpoints while live
        std::thread::sleep(Duration::from_millis(180));
        alice.sync_native_location(sample_rich_location(
            35.6825,
            139.7685,
            1_798_800_101_000,
            Some(60.0),
        ));
        std::thread::sleep(Duration::from_millis(180));
        alice.sync_native_location(sample_rich_location(
            35.6840,
            139.7702,
            1_798_800_102_000,
            Some(75.0),
        ));

        // 2. Bob's DM weave must sync the live Location stream and render `UiKind::Map` with live track!
        let find_bob_map = || -> Option<(String, Vec<UiMapMarker>, Vec<UiMapTrack>)> {
            let scope = bob.weave_scope_view(bob_dm_wid.clone());
            for wi in scope.items.iter().rev() {
                for n in &wi.content.nodes {
                    if let UiKind::Map {
                        ref title,
                        ref markers,
                        ref tracks,
                        ..
                    } = n.kind
                    {
                        return Some((title.clone(), markers.clone(), tracks.clone()));
                    }
                }
            }
            None
        };

        let mut saw_live_track = false;
        for _ in 0..50 {
            if let Some((_title, markers, tracks)) = find_bob_map() {
                let pts_cnt = tracks.first().map(|t| t.points.len()).unwrap_or(0);
                if pts_cnt >= 3 && !markers.is_empty() {
                    saw_live_track = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(60));
        }
        assert!(
            saw_live_track,
            "Bob should render live interactive Map with >= 3 synced trackpoints; got {:?}",
            find_bob_map()
        );

        // 3. Wait for the 1.8s share window to expire automatically:
        //    - Alice's active_location_shares() must drop to 0
        //    - Bob's Map card must transition to `Ended` (`⏹ ... Ended`)!
        let mut saw_ended_on_bob = false;
        for _ in 0..60 {
            let alice_done = alice.active_location_shares().is_empty();
            if alice_done {
                if let Some((title, _, _)) = find_bob_map() {
                    if title.contains("Ended") {
                        saw_ended_on_bob = true;
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            alice.active_location_shares().is_empty(),
            "Alice active_location_shares must auto-clear at expiration"
        );
        assert!(
            saw_ended_on_bob,
            "Bob's Map card must reflect automatic stream expiration (`Ended`), got {:?}",
            find_bob_map()
        );

        // 4. Verify early manual `stop-location` on a long `"1h"` share closes the stream pipe immediately!
        let long_out = alice.eval_kcats("workspace".to_string(), r#""1h" share-location"#.to_string());
        assert!(long_out.ok, "1h share-location failed: {:?}", long_out.error_message);
        assert_eq!(alice.active_location_shares().len(), 1);

        let stop_out = alice.eval_kcats("workspace".to_string(), r#"👥 stop-location 🗑️"#.to_string());
        assert!(stop_out.ok, "stop-location failed: {:?}", stop_out.error_message);
        assert!(alice.active_location_shares().is_empty());

        // Attempting to append (`📮`) to the stopped StreamIn on ToS must fail because `[]` closed it!
        let post_after_close = alice.eval_kcats(
            "workspace".to_string(),
            r#"[[type Location] [lat 0.0] [lon 0.0]] association 📮"#.to_string(),
        );
        assert!(
            !post_after_close.ok,
            "closed live-location StreamIn must reject further writes after expiration/stop"
        );
    }

    #[test]
    fn os_location_denied_or_provider_unavailable_closes_immediately_without_hanging() {
        // 1. User denies location permission prompt -> pipe closes immediately with `[]` (`🔳`)
        //    and REPL `location` word returns a clean error without hanging or clobbering the stack.
        let host_denied = Arc::new(MockLocationHost::new(None));
        host_denied
            .deny_prompt
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let node_denied = boot_location_test_node("denied_fast", host_denied);
        onboard_pim_node(&node_denied, "Alice");

        let t0 = std::time::Instant::now();
        let raw_denied = node_denied.eval_kcats(
            "workspace".to_string(),
            r#"42 node [os location] 🔍 🔳 ask 📤 •🗑️ [] ="#.to_string(),
        );
        assert!(raw_denied.ok, "raw denied pipe take failed: {:?}", raw_denied.error_message);
        assert!(
            t0.elapsed() < Duration::from_secs(2),
            "denied location pipe must close immediately without hanging"
        );
        {
            let mut g = node_denied.inner.lock().unwrap();
            let is_eof = g.env.stack.pop_front().unwrap();
            assert!(mapper::item_as_bool(&is_eof), "expected empty list [] EOF");
        }

        let repl_denied = node_denied.eval_kcats("workspace".to_string(), "location".to_string());
        assert!(!repl_denied.ok, "expected `location` to report an error when denied");
        assert!(
            repl_denied
                .error_message
                .as_deref()
                .unwrap_or("")
                .contains("Location permission denied or OS location services unavailable"),
            "unexpected error_message: {:?}",
            repl_denied.error_message
        );

        // 2. Permission is `Granted`, AND OS location provider fails to start (e.g. Desktop OS
        //    Location Services disabled / GeoClue2 unavailable): pipe MUST still close immediately
        //    with `[]` instead of waiting forever!
        let host_unavail = Arc::new(MockLocationHost::new(None));
        *host_unavail.location_perm.lock().unwrap() = OsPermissionStatus::Granted;
        host_unavail
            .provider_unavailable
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let node_unavail = boot_location_test_node("provider_unavail", host_unavail);
        onboard_pim_node(&node_unavail, "Alice");

        let t1 = std::time::Instant::now();
        let raw_unavail = node_unavail.eval_kcats(
            "workspace".to_string(),
            r#"node [os location] 🔍 🔳 ask 📤 •🗑️ [] ="#.to_string(),
        );
        assert!(raw_unavail.ok, "raw unavailable pipe take failed: {:?}", raw_unavail.error_message);
        assert!(
            t1.elapsed() < Duration::from_secs(2),
            "Granted-permission location pipe must close immediately when OS provider fails to start"
        );
        {
            let mut g = node_unavail.inner.lock().unwrap();
            let is_eof = g.env.stack.pop_front().unwrap();
            assert!(mapper::item_as_bool(&is_eof), "expected empty list [] EOF");
        }

        let t2 = std::time::Instant::now();
        let repl_unavail = node_unavail.eval_kcats("workspace".to_string(), "location".to_string());
        assert!(
            !repl_unavail.ok && t2.elapsed() < Duration::from_secs(2),
            "`location` REPL word must fail immediately instead of hanging when provider fails: {:?}",
            repl_unavail
        );
        assert!(
            repl_unavail
                .error_message
                .as_deref()
                .unwrap_or("")
                .contains("Location permission denied or OS location services unavailable"),
            "unexpected error_message: {:?}",
            repl_unavail.error_message
        );
    }

    #[test]
    fn os_location_map_card_and_share_location_auto_resolve_map_tiles_publisher() {
        let fix = sample_rich_location(35.6812, 139.7671, 1_798_800_200_000, Some(90.0));
        let host_phone = Arc::new(MockLocationHost::new(Some(fix)));
        let host_bridge = Arc::new(MockLocationHost::new(None));
        let phone = boot_location_test_node("mapcard_phone", host_phone);
        let bridge = boot_location_test_node("mapcard_bridge", host_bridge);

        onboard_pim_node(&phone, "Alice");
        onboard_pim_node(&bridge, "Bridge");

        // 1. Bridge creates a dedicated "Map Tiles" persona, publishes its public profile +
        //    `weave_world_map`, and seeds `maps:root` (`z=0` tile `tile:0:0:0` PNG in CAS BlobStore).
        let map_persona_out = bridge.eval_kcats(
            "workspace".to_string(),
            r#""Map Tiles" persona [address] 🔍
               "Map Tiles" set-profile 🗑️"#
                .to_string(),
        );
        assert!(
            map_persona_out.ok,
            "creating Map Tiles persona failed: {:?}",
            map_persona_out.error_message
        );
        let map_tiles_root = bridge
            .inner
            .lock()
            .unwrap()
            .env
            .stack
            .pop_front()
            .and_then(|i| item_as_str(&i))
            .expect("Map Tiles root address");
        let (expected_root_sid, root_cap_item) =
            maps::derive_map_cell_stream_cap_item(&map_tiles_root, "").expect("derive maps:root");
        let root_cap_edn = root_cap_item.emit();

        // Seed a real 1x1 PNG into `maps:root` (`tile:0:0:0`) and publish `weave_world_map` on Bridge
        let png_bytes = make_gradient_png(8, 8, 40, 120, 210);
        let png_b64 = encode_b64(&png_bytes);
        let seed_bridge = bridge.eval_kcats(
            "workspace".to_string(),
            format!(
                r##"
                #b64 "{png_b64}"
                [[encrypted 🔳] [chunk-size 65536] [mime-type "image/png"] [filename "0_0_0.png"]]
                blob-put
                👥 node [peer] 🔍 🔀 blob-share 🗑️
                [[id "tile:0:0:0"] [type "MapTile"] [z 0] [x 0] [y 0] [quadkey ""] [blob_ref 1️⃣]] 🎒 association
                [[key "maps:root"] [title "OSM Map Tiles Root (z0..2)"] [encrypted 🔳] [persona "{map_tiles_root}"]]
                node [streams open] 🔍 🔀 ask 📤 •🗑️
                🔀 📮 🗑️
                [[id "weave_world_map"] [type Weave] [name "World Map"] [title "World Map"] [icon "🗺️"] [inputs [{root_cap_edn}]]] association
                [[role "public"] [persona "{map_tiles_root}"]]
                node [streams open] 🔍 🔀 ask 📤 •🗑️
                🔀 📮 🗑️
                "##
            ),
        );
        assert!(
            seed_bridge.ok,
            "seeding Bridge maps:root failed: {:?}",
            seed_bridge.error_message
        );

        // Connect Phone <-> Bridge on loopback and follow `map_tiles_root` (WITHOUT ever launching `weave_world_map`!).
        let mut br_addr = String::new();
        for _ in 0..40 {
            let st = bridge.peer_mesh_status();
            if let Some(a) = st
                .listen_addrs
                .iter()
                .find(|a| a.contains("/ip4/127.0.0.1/tcp/"))
            {
                br_addr = if a.contains("/p2p/") {
                    a.clone()
                } else {
                    format!("{a}/p2p/{}", st.peer_id)
                };
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!br_addr.is_empty(), "Bridge loopback listen addr");
        let dial_out = phone.eval_kcats(
            "workspace".to_string(),
            format!(r#"node [peer] 🔍 "{br_addr}" peer-connect 🗑️"#),
        );
        assert!(dial_out.ok, "peer-connect failed: {:?}", dial_out.error_message);
        let follow_out = phone.eval_kcats(
            "workspace".to_string(),
            format!(r#""{map_tiles_root}" follow 🗑️"#),
        );
        assert!(follow_out.ok, "follow Map Tiles failed: {:?}", follow_out.error_message);

        // Wait for Phone to sync `Map Tiles` public profile (`weave_world_map` / `SubverseIdentity`)
        // while `current_nodes` still has ZERO `MapTile` rows!
        let mut discovered = false;
        for _ in 0..45 {
            let (pub_opt, sid_opt) = maps::resolve_default_map_tile_source(&phone.db_path);
            if pub_opt.as_deref() == Some(map_tiles_root.as_str())
                && sid_opt.as_deref() == Some(expected_root_sid.as_str())
            {
                discovered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            discovered,
            "Phone must auto-discover Map Tiles publisher from followed profile before any MapTile rows exist"
        );

        // 2. Verify `location map-card` succeeds on a raw GPS `Location` fix (without `[name]`)
        //    AND custom `[spec [[[Location loc]] [float]]]` words accept `location` too!
        let loc_map_out = phone.eval_kcats(
            "workspace".to_string(),
            r#"location
               dictionary "[[lat-of [[spec [[[Location loc]] [float]]] [definition [[lat] 🔍]]]]]" encode inscribe 🔀 🎁
               [👥 lat-of] localize
               35.0 > [🗑️ map-card] ["bad lat" error fail] ↔️"#
                .to_string(),
        );
        assert!(
            loc_map_out.ok,
            "`location map-card` must succeed without error: {:?}",
            loc_map_out.error_message
        );
        let loc_card_tree = phone.inspect_slot(0).expect("inspect `location map-card`");
        match &loc_card_tree.nodes[loc_card_tree.root as usize].kind {
            UiKind::Map {
                tile_publisher,
                tile_root_stream_id,
                markers,
                ..
            } => {
                assert_eq!(markers.len(), 1);
                assert_eq!(tile_publisher.as_deref(), Some(map_tiles_root.as_str()));
                assert_eq!(tile_root_stream_id.as_deref(), Some(expected_root_sid.as_str()));
            }
            other => panic!("expected UiKind::Map for `location map-card`, got {other:?}"),
        }
        phone.drop_slot(0);

        // 3. Verify `"30s" share-location` populates `tile_publisher` & `tile_root_stream_id` AND
        //    `map_viewport_tiles` loads real PNG tiles (`tile:0:0:0` ancestor fallback at z=14)!
        let share_out = phone.eval_kcats(
            "workspace".to_string(),
            r#""30s" share-location"#.to_string(),
        );
        assert!(share_out.ok, "share-location failed: {:?}", share_out.error_message);

        let share_tree = phone.inspect_slot(0).expect("inspect `share-location` stream");
        let (share_map_id, share_lat, share_lon, share_zoom, share_pub, share_root_sid) =
            match &share_tree.nodes[share_tree.root as usize].kind {
                UiKind::Map {
                    map_id,
                    initial_center_lat,
                    initial_center_lon,
                    initial_zoom,
                    tile_publisher,
                    tile_root_stream_id,
                    ..
                } => (
                    map_id.clone(),
                    *initial_center_lat,
                    *initial_center_lon,
                    *initial_zoom,
                    tile_publisher.clone(),
                    tile_root_stream_id.clone(),
                ),
                other => panic!("expected UiKind::Map for `share-location`, got {other:?}"),
            };
        assert_eq!(share_pub.as_deref(), Some(map_tiles_root.as_str()));
        assert_eq!(share_root_sid.as_deref(), Some(expected_root_sid.as_str()));

        let mut loaded_tiles = Vec::new();
        for _ in 0..50 {
            let tiles = phone.map_viewport_tiles(MapViewportQuery {
                map_id: share_map_id.clone(),
                center_lat: share_lat,
                center_lon: share_lon,
                zoom: share_zoom,
                width_px: 512,
                height_px: 512,
                tile_publisher: share_pub.clone(),
                tile_root_stream_id: share_root_sid.clone(),
            });
            if tiles.iter().any(|t| t.png_bytes.starts_with(b"\x89PNG")) {
                loaded_tiles = tiles;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            !loaded_tiles.is_empty(),
            "expected `share-location` Map card to sync and render PNG tiles from Map Tiles publisher"
        );

        let _ = phone.stop_location_share(None);

        // 4. Verify a paired device whose SQLite DB ONLY has a DM `[type Message]` wrapping
        //    `content.flight_map.tile_publisher` (0 `type = 'Map'`, 0 `weave_world_map`, 0 `MapTile`,
        //    and 0 `"Map Tiles"` `SubverseIdentity` rows!) ALSO auto-discovers `map_tiles_root`!
        let host_paired = Arc::new(MockLocationHost::new(None));
        let paired = boot_location_test_node("mapcard_paired_msg_only", host_paired);
        onboard_pim_node(&paired, "AlicePaired");
        let seed_msg = paired.eval_kcats(
            "workspace".to_string(),
            format!(
                r##"
                [[id "msg_flight_1"]
                 [type Message]
                 [content [[type FlightStatus]
                           [id "flight_1"]
                           [flight_iata "NH108"]
                           [flight_map [[type Map]
                                        [title "NH108"]
                                        [tile_publisher "{map_tiles_root}"]
                                        [items []]]]]]] association
                "Flight DM" stream 🔀 📮 🗑️
                "##
            ),
        );
        assert!(seed_msg.ok, "seeding nested Message failed: {:?}", seed_msg.error_message);
        let (msg_pub, msg_sid) = maps::resolve_default_map_tile_source(&paired.db_path);
        assert_eq!(
            msg_pub.as_deref(),
            Some(map_tiles_root.as_str()),
            "must extract tile_publisher nested inside DM [type Message] properties"
        );
        assert_eq!(msg_sid.as_deref(), Some(expected_root_sid.as_str()));
    }
