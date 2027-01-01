#[allow(unused_imports)]
use crate::*;

fn format_kcats_error_summary(err: &kcats::types::container::error::Error) -> String {
    let reason = err
        .reason()
        .and_then(item_as_str)
        .or_else(|| err.data.get(&fit!("reason")).and_then(item_as_str))
        .unwrap_or_else(|| "Execution error".to_string());
    if reason == "word is not defined" {
        if let Some(actual) = err.data.get(&fit!("actual")).map(|v| v.emit()) {
            if !actual.is_empty() {
                return format!("{reason}: {actual}");
            }
        }
    }
    let trace_head = match err.data.get(&fit!("trace")) {
        Some(Item::List(l)) => l.front().map(|v| v.emit()),
        Some(other) => Some(other.emit()),
        None => None,
    }
    .filter(|s| !s.is_empty());
    match trace_head {
        Some(tr) => format!("{reason} (in {tr})"),
        None => reason,
    }
}

#[uniffi::export]
impl SubverseNode {
    #[uniffi::constructor]
    pub fn new(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::InteractiveWithWorkspace,
        )
    }

    #[uniffi::constructor]
    pub fn new_unprovisioned(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::InteractiveIde,
        )
    }

    #[uniffi::constructor]
    pub fn new_clean(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::HeadlessClean,
        )
    }

    pub fn public_identity(&self) -> PublicIdentity {
        self.inner.lock().unwrap().public_identity.clone()
    }

    pub fn loaded_schemas(&self) -> Vec<SchemaSummary> {
        let clock_seq = read_db_commit_seq(&self.db_path);
        if let Some(seq) = clock_seq {
            let guard = self.db_relations_cache.lock().unwrap();
            if guard.schemas_commit_seq == seq {
                if let Some(ref cached) = guard.loaded_schemas {
                    return (**cached).clone();
                }
            }
        }
        let mut query_env = self.inner.lock().unwrap().env.clone();
        query_env.stack = Default::default();
        if serialize::parse_input(&mut query_env, "schemas graph-query".to_string()).is_err() {
            return Vec::new();
        }
        let evaluated = eval_with_scoped_db(&self.db_path, query_env);
        let mut out = Vec::new();
        if let Some(Item::List(rows)) = evaluated.stack.front() {
            for row in rows.iter() {
                if let Some(entries) = extract_assoc_entries(row) {
                    let name = entries
                        .get("name")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let description = entries
                        .get("description")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    let stream_id = entries
                        .get("stream")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    out.push(SchemaSummary {
                        name,
                        description,
                        stream_id,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        if let Some(seq) = clock_seq {
            let mut guard = self.db_relations_cache.lock().unwrap();
            guard.schemas_commit_seq = seq;
            guard.loaded_schemas = Some(Arc::new(out.clone()));
        }
        out
    }

    pub fn set_app_foreground(&self, foreground: bool) {
        let prev = self
            .app_foreground
            .swap(foreground, std::sync::atomic::Ordering::AcqRel);
        if foreground {
            let cur_host_net = self.host.network_state();
            if to_net_snapshot(&cur_host_net) != self.state_hub.latest_network() {
                self.notify_network_changed(cur_host_net);
                return;
            }
        }
        if prev != foreground || foreground {
            self.reconcile_power_and_multicast();
            self.wake_mesh_worker();
        }
    }

    pub fn notify_network_changed(&self, state: HostNetworkState) {
        let prev_online = self.state_hub.latest_network().online;
        let is_online = state.online;
        self.state_hub.update_network(to_net_snapshot(&state));
        self.state_hub
            .update_power(to_power_snapshot(&self.host.power_state()));
        self.reconcile_power_and_multicast();
        self.host
            .on_event(NodeEvent::NetworkChanged { state: state.clone() });
        if is_online || prev_online {
            let (peer_assoc, saved_relays, self_weak) = {
                let guard = self.inner.lock().unwrap();
                (
                    guard.peer_assoc.clone(),
                    guard.saved_relays.clone(),
                    guard.self_ref.clone(),
                )
            };
            let use_default_relay = self.use_default_relay;
            TOKIO_RT.spawn(async move {
                let _ = kcats_p2p::peer_refresh_network(peer_assoc.clone())
                    .into_future()
                    .await;
                if is_online {
                    dial_configured_relays_async(
                        &peer_assoc,
                        &saved_relays,
                        true,
                        use_default_relay,
                    )
                    .await;
                }
                if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
                    node_arc.wake_mesh_worker();
                }
            });
        } else {
            self.wake_mesh_worker();
        }
    }

    pub fn notify_power_changed(&self, state: HostPowerState) {
        self.state_hub.update_power(to_power_snapshot(&state));
        self.reconcile_power_and_multicast();
        self.wake_mesh_worker();
    }

    pub fn peer_mesh_status(&self) -> PeerMeshStatus {
        let (peer_assoc, peer_id, net_online) = {
            let guard = self.inner.lock().unwrap();
            (
                guard.peer_assoc.clone(),
                guard.peer_id.clone(),
                self.state_hub.latest_network().online,
            )
        };
        if let Ok(info) =
            block_on_tokio(kcats_p2p::peer_runtime_info(peer_assoc.clone()).into_future())
        {
            let has_peers = !info.connected_peers.is_empty();
            let is_direct_reachable = matches!(info.nat_status.as_str(), "public" | "ipv6");
            let relay_cnt = info.active_relays_for_us.len();
            let lan_cnt = info.lan_peer_count as u32;
            let reachability_label = if !net_online {
                "Offline".to_string()
            } else if !has_peers && relay_cnt == 0 && lan_cnt == 0 && info.relay_role != "dedicated"
            {
                "Connecting Relay…".to_string()
            } else if is_direct_reachable && relay_cnt > 0 {
                format!(
                    "Direct + {} Relay{}",
                    relay_cnt,
                    if relay_cnt == 1 { "" } else { "s" }
                )
            } else if is_direct_reachable {
                "Direct".to_string()
            } else if relay_cnt > 0 {
                format!("{} Relay{}", relay_cnt, if relay_cnt == 1 { "" } else { "s" })
            } else if lan_cnt > 0 {
                format!("LAN Only ({lan_cnt})")
            } else {
                "Connecting Relay…".to_string()
            };
            let active_relays_for_us = info
                .active_relays_for_us
                .into_iter()
                .map(|r| RelayStatusItem {
                    host_label: r.host_label,
                    transport: r.transport,
                    confirmed: r.confirmed,
                    rtt_ms: r.rtt_ms,
                })
                .collect();
            let recent_syncs = {
                let guard = self.inner.lock().unwrap();
                let mut merged: Vec<(String, String, u32, u64, u64)> = Vec::new();
                for s in info.recent_transfers {
                    let label = resolve_human_sync_label(&guard, &s.target_id);
                    if let Some(existing) = merged
                        .iter_mut()
                        .find(|(lbl, dir, _, _, _)| lbl == &label && dir == &s.direction)
                    {
                        existing.2 = existing.2.saturating_add(s.chunks);
                        existing.3 = existing.3.saturating_add(s.bytes);
                        existing.4 = existing.4.min(s.age_ms);
                    } else {
                        merged.push((label, s.direction, s.chunks, s.bytes, s.age_ms));
                    }
                }
                merged.sort_by_key(|x| x.4);
                merged
                    .into_iter()
                    .take(8)
                    .map(|(label, direction, chunks, bytes, age_ms)| RecentSyncItem {
                        label,
                        direction,
                        detail: format_transfer_detail(chunks, bytes),
                        age_secs: (age_ms / 1000) as u32,
                    })
                    .collect()
            };
            return PeerMeshStatus {
                peer_id: info.peer_id,
                listen_addrs: info.listen_addrs,
                connected_peers: info.connected_peers,
                nat_status: info.nat_status,
                relay_role: info.relay_role,
                known_peer_count: info.known_peer_count as u32,
                reachability_label,
                is_direct_reachable,
                active_relays_for_us,
                target_relays_for_us: info.target_relays_for_us as u32,
                relaying_for_others_peers: info.relaying_for_others_peers as u32,
                relaying_for_others_circuits: info.relaying_for_others_circuits as u32,
                relay_pause_reason: info.relay_pause_reason,
                provided_count: info.provided_count as u32,
                lan_peer_count: lan_cnt,
                recent_syncs,
            };
        }
        let listen_addrs = extract_assoc_entries(&peer_assoc)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => {
                    Some(l.iter().filter_map(item_as_str).collect::<Vec<String>>())
                }
                _ => None,
            })
            .unwrap_or_default();
        let connected_peers = match block_on_tokio(kcats_p2p::peer_peers(peer_assoc).into_future())
        {
            Ok(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
            _ => Vec::new(),
        };
        PeerMeshStatus {
            peer_id,
            listen_addrs,
            connected_peers,
            nat_status: "unknown".to_string(),
            relay_role: "client".to_string(),
            known_peer_count: 0,
            reachability_label: if net_online {
                "Connecting Relay…".to_string()
            } else {
                "Offline".to_string()
            },
            is_direct_reachable: false,
            active_relays_for_us: Vec::new(),
            target_relays_for_us: 0,
            relaying_for_others_peers: 0,
            relaying_for_others_circuits: 0,
            relay_pause_reason: None,
            provided_count: 0,
            lan_peer_count: 0,
            recent_syncs: Vec::new(),
        }
    }

    pub fn saved_relays(&self) -> Vec<String> {
        self.inner.lock().unwrap().saved_relays.clone()
    }

    pub fn remove_saved_relay(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let (peer_assoc, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let before = guard.saved_relays.len();
            guard.saved_relays.retain(|r| r.trim() != clean);
            if guard.saved_relays.len() != before && keys.provisioned {
                let settings_item = build_settings_item(
                    &guard.shipping_address,
                    &guard.saved_relays,
                    &guard.seeded_batteries,
                );
                queue_role_write(
                    &keys,
                    &mut guard,
                    "settings",
                    settings_item,
                    &mut writes,
                );
            }
            (guard.peer_assoc.clone(), guard.env.stack.len() as u32)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        let res = block_on_tokio(
            kcats_p2p::peer_remove_relay(peer_assoc, clean.fit()).into_future(),
        );
        match res {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(format!("{e:?}")),
                stack_depth: depth,
            },
        }
    }

    pub fn connect_relay(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let keys = self.keys_snapshot();
        let (peer_assoc, depth, needs_vault_sync, needs_root_sync) = {
            let guard = self.inner.lock().unwrap();
            let v_needed = keys.provisioned
                && !keys.was_fresh_seed
                && stream_tree_size_in_store(&self.db_path, &keys.vault_cap.stream_id) == 0;
            let r_needed = keys.provisioned
                && !keys.was_fresh_seed
                && stream_tree_size_in_store(&self.db_path, &keys.root_address) == 0;
            (
                guard.peer_assoc.clone(),
                guard.env.stack.len() as u32,
                v_needed,
                r_needed,
            )
        };
        match block_on_tokio(
            kcats_p2p::peer_relay(peer_assoc.clone(), clean.clone().fit()).into_future(),
        ) {
            Ok(_) => {
                if needs_root_sync {
                    let r_spec = assoc::Association::derive_iter([
                        (fit!("id"), keys.root_address.clone().fit()),
                        (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
                        (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), r_spec).into_future(),
                    );
                }
                if needs_vault_sync {
                    let vcap = &keys.vault_cap;
                    let mut v_pairs = vec![
                        (fit!("id"), vcap.stream_id.clone().fit()),
                        (fit!("pubkey"), vcap.pubkey.to_vec().fit()),
                        (fit!("key"), vcap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ];
                    if let Some((_, _, rid)) = vcap.script_auth {
                        v_pairs.push((fit!("script-hash"), rid.to_vec().fit()));
                        v_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    } else if let Some(rid) = vcap.root_id {
                        v_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let vault_spec = assoc::Association::derive_iter(v_pairs).fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), vault_spec).into_future(),
                    );
                    let (vault_items, _) =
                        read_stream_with_frontier(&self.db_path, &vcap.stream_id);
                    if !vault_items.is_empty() {
                        let mut follow_specs: Vec<Item> = Vec::new();
                        {
                            let mut guard = self.inner.lock().unwrap();
                            for item in &vault_items {
                                if let Some(entries) = extract_assoc_entries(item) {
                                    match entries.get("type").and_then(item_as_str).as_deref() {
                                        Some("VaultStream") => {
                                            if let Some(role) = entries.get("role").and_then(item_as_str) {
                                                let expected_sid = keys.derive_role_cap(&role).stream_id;
                                                let item_sid = entries
                                                    .get("stream_id")
                                                    .and_then(item_as_str)
                                                    .unwrap_or_default();
                                                if item_sid == expected_sid {
                                                    guard.recorded_vault_roles.insert(role);
                                                } else if let Some(cap) = StreamWriteCap::from_item(item) {
                                                    let _ =
                                                        register_write_cap_in_store(&self.db_path, &cap);
                                                    guard.role_caps.insert(role.clone(), cap);
                                                    guard.recorded_vault_roles.insert(role);
                                                }
                                            }
                                        }
                                        Some("VaultDevice") => {
                                            if let Some(rec) = parse_vault_device_entry(&entries) {
                                                upsert_vault_device_record(&mut guard.vault_devices, rec);
                                            }
                                        }
                                        Some("VaultCustomStream") => {
                                            let owner = entries
                                                .get("owner_root")
                                                .and_then(item_as_str)
                                                .unwrap_or_default();
                                            let owner_keys_opt = guard
                                                .personas_keys
                                                .get(&owner)
                                                .or_else(|| (owner.is_empty() || owner == keys.root_address).then_some(&keys));
                                            if let Some(spec) = apply_vault_custom_stream_item(
                                                &self.db_path,
                                                owner_keys_opt,
                                                &keys.root_address,
                                                item,
                                            ) {
                                                follow_specs.push(spec);
                                            }
                                        }
                                        Some("VaultFollowedStream") => {
                                            if let Some(spec) = apply_vault_followed_stream_item(
                                                &self.db_path,
                                                &keys.root_address,
                                                item,
                                            ) {
                                                follow_specs.push(spec);
                                            }
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }
                        for spec in follow_specs {
                            let _ = block_on_tokio(
                                kcats_p2p::stream_follow(peer_assoc.clone(), spec).into_future(),
                            );
                        }
                    }
                }

                let (settings_cap, needs_seed_sync) = {
                    let guard = self.inner.lock().unwrap();
                    let scap = guard
                        .role_caps
                        .get("settings")
                        .cloned()
                        .unwrap_or_else(|| keys.derive_role_cap("settings"));
                    let sync_needed = keys.provisioned
                        && !guard.saved_relays.contains(&clean)
                        && !keys.was_fresh_seed
                        && stream_tree_size_in_store(&self.db_path, &scap.stream_id) == 0;
                    (scap, sync_needed)
                };
                if needs_seed_sync {
                    let mut s_pairs = vec![
                        (fit!("id"), settings_cap.stream_id.clone().fit()),
                        (fit!("pubkey"), settings_cap.pubkey.to_vec().fit()),
                        (fit!("key"), settings_cap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ];
                    if let Some((_, _, rid)) = settings_cap.script_auth {
                        s_pairs.push((fit!("script-hash"), rid.to_vec().fit()));
                        s_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    } else if let Some(rid) = settings_cap.root_id {
                        s_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let sync_spec = assoc::Association::derive_iter(s_pairs).fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), sync_spec).into_future(),
                    );
                }

                let (synced_items, _) =
                    read_stream_with_frontier(&self.db_path, &settings_cap.stream_id);
                let mut writes = Vec::new();
                let self_arc_opt = {
                    let mut guard = self.inner.lock().unwrap();
                    let SessionInner {
                        ref mut shipping_address,
                        ref mut saved_relays,
                        ref mut seeded_batteries,
                        ..
                    } = *guard;
                    for item in &synced_items {
                        let _ = apply_node_settings_item(
                            item,
                            shipping_address,
                            saved_relays,
                            seeded_batteries,
                        );
                    }
                    if !clean.is_empty() && !guard.saved_relays.contains(&clean) {
                        guard.saved_relays.push(clean.clone());
                        if keys.provisioned {
                            let settings_item = build_settings_item(
                                &guard.shipping_address,
                                &guard.saved_relays,
                                &guard.seeded_batteries,
                            );
                            queue_role_write(
                                &keys,
                                &mut guard,
                                "settings",
                                settings_item,
                                &mut writes,
                            );
                        }
                    }
                    guard.announced_dm_weaves.clear();
                    guard.history.push(HistoryEntry {
                        action_label: format!("Connected to Relay Hub {clean}"),
                        kcats_source: format!("node [peer] 🔍 \"{clean}\" peer-relay"),
                    });
                    guard.self_ref.as_ref().and_then(Weak::upgrade)
                };
                flush_pending_writes_sync(&peer_assoc, writes);
                if keys.provisioned {
                    if let Some(node_arc) = self_arc_opt {
                        block_on_tokio(async move {
                            sync_device_manifest_async(&node_arc).await;
                            sync_profile_slots_async(&node_arc).await;
                            poll_peer_dm_slots_async(&node_arc).await;
                            poll_contact_profile_slots_async(&node_arc).await;
                        });
                    }
                }

                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(format!("{e:?}")),
                stack_depth: depth,
            },
        }
    }

    pub fn connect_peer(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let (peer_assoc, depth) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.env.stack.len() as u32)
        };
        match block_on_tokio(kcats_p2p::peer_connect(peer_assoc, clean.clone().fit()).into_future())
        {
            Ok(_) => {
                self.inner.lock().unwrap().history.push(HistoryEntry {
                    action_label: format!("Dialed peer {clean}"),
                    kcats_source: format!("node [peer] 🔍 \"{clean}\" peer-connect"),
                });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(format!("{e:?}")),
                stack_depth: depth,
            },
        }
    }

    /// Android Share Target (image MIME types): writes binary bytes into an encrypted `Blob` stream,
    /// creates a schema-conforming `Image` node in `subverse.db`, and pushes it solo onto `ToS`!
    pub fn ingest_shared_image(
        &self,
        filename: String,
        mime_type: String,
        width: u32,
        height: u32,
        image_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_label, media_vault_write) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !keys.root_address.is_empty() {
                keys.root_address.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_label,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, media_vault_write);

        let caption = filename
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .unwrap_or_else(|| filename.clone());

        match build_image_and_blob_stream(
            &peer_assoc,
            media_pipe.as_ref(),
            &filename,
            &caption,
            &author_label,
            None,
            &mime_type,
            width,
            height,
            true,
            image_bytes,
        ) {
            Ok(img_item) => {
                let depth = {
                    let mut guard = self.inner.lock().unwrap();
                    guard.env.stack.push_front(img_item);
                    guard.history.push(HistoryEntry {
                        action_label: format!("Shared image '{filename}' -> Stack"),
                        kcats_source: format!(";; Shared Image ({filename})"),
                    });
                    guard.env.stack.len() as u32
                };
                self.host.on_event(NodeEvent::StackChanged { depth });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
        }
    }

    /// Android Share Target (`text/x-vcard`): converts `.vcf` into native `graph_node` `Person`,
    /// `PhoneNumber`, `EmailAddress`, `PostalAddress` nodes & edges in `subverse.db`, and pushes `Person` onto `ToS`!
    pub fn ingest_shared_vcard(&self, vcf_text: String) -> EvalOutcome {
        let parsed = vcard::parse_vcard_to_graph(&vcf_text);
        if parsed.primary_persons.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("No valid vCard contacts found.".to_string()),
                stack_depth: depth,
            };
        }

        let keys = self.keys_snapshot();
        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();

        // Seal all decomposed nodes & edges (`Person`, `PhoneNumber`, `EmailAddress`, `PostalAddress`, edges)
        // into a verifiable contact sub-stream so both local `graph-query` and remote `stream-sync` get the full graph!
        let (contact_sid, contact_pk, contact_key_opt) =
            match create_populated_stream(&peer_assoc, true, &parsed.all_graph_events) {
                Ok((_, sid, pk, k)) => (sid, pk, k),
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        let mut enriched_persons = Vec::new();
        for p in parsed.primary_persons {
            if let Some(entries) = extract_assoc_entries(&p) {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                    .into_iter()
                    .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v)))
                    .collect();
                pairs.push((fit!("contact_stream_id"), contact_sid.clone().fit()));
                pairs.push((fit!("contact_pubkey"), contact_pk.clone().fit()));
                if let Some(ref k) = contact_key_opt {
                    pairs.push((fit!("contact_key"), k.clone().fit()));
                }
                enriched_persons.push(assoc::Association::derive_iter(pairs).fit());
            } else {
                enriched_persons.push(p);
            }
        }

        let mut contact_writes = Vec::new();
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            if keys.provisioned {
                for ep in &enriched_persons {
                    queue_role_write(
                        &keys,
                        &mut guard,
                        "contacts",
                        ep.clone(),
                        &mut contact_writes,
                    );
                }
            }
            let count = enriched_persons.len();
            if count == 1 {
                guard.env.stack.push_front(enriched_persons.remove(0));
            } else {
                guard
                    .env
                    .stack
                    .push_front(List::derive_iter(enriched_persons).fit());
            }
            guard.history.push(HistoryEntry {
                action_label: format!("Imported {count} vCard contact(s) -> GraphStore & Stack"),
                kcats_source: "contacts".to_string(),
            });
            guard.env.stack.len() as u32
        };
        flush_pending_writes_sync(&peer_assoc, contact_writes);
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Publishes a fresh native OS contacts snapshot into `OsPimHub`, waking subscribed
    /// `node [os contacts]` pipes and `battery_contacts` weaves for incremental `diff-assoc` sync.
    pub fn sync_native_contacts(
        &self,
        contacts: Vec<NativeContactRecord>,
    ) -> OsDomainSyncSummary {
        let perm = self.host.os_permission_status(OsDataDomain::Contacts);
        self.os_pim_hub.publish_contacts(perm, contacts)
    }

    /// Publishes a fresh native OS calendars + events snapshot into `OsPimHub`, waking subscribed
    /// `node [os calendar]` pipes and `battery_calendar` weaves for incremental `diff-assoc` sync.
    pub fn sync_native_calendar(
        &self,
        calendars: Vec<NativeCalendarRecord>,
        events: Vec<NativeCalendarEventRecord>,
    ) -> OsDomainSyncSummary {
        let perm = self.host.os_permission_status(OsDataDomain::Calendar);
        self.os_pim_hub.publish_calendar(perm, calendars, events)
    }

    /// Publishes a fresh native OS location fix into `OsPimHub`, waking subscribed
    /// `node [os location]` watch pipes and active live-location share streams.
    pub fn sync_native_location(&self, location: NativeLocationRecord) -> OsDomainSyncSummary {
        let perm = self.host.os_permission_status(OsDataDomain::Location);
        self.os_pim_hub.publish_location(perm, location)
    }

    /// Starts a one-shot (`duration_ms == 0`) or timed live location stream (`duration_ms > 0`),
    /// pushing the shared stream onto `ToS` or sending it directly into `send_to_weave_id`.
    pub fn share_location(
        &self,
        duration_ms: u64,
        send_to_weave_id: Option<String>,
    ) -> EvalOutcome {
        let self_arc = {
            let g = self.inner.lock().unwrap();
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };
        let Some(node_arc) = self_arc else {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("SubverseNode is shutting down.".to_string()),
                stack_depth: depth,
            };
        };
        let arg = if duration_ms == 0 {
            Item::Nothing
        } else {
            Item::Int(duration_ms.min(i64::MAX as u64) as i64)
        };
        let res = block_on_tokio(start_live_location_share_async(node_arc, arg));
        match res {
            Ok((stream_item, info)) => {
                let kcats_expr = if duration_ms == 0 {
                    "0 share-location".to_string()
                } else if duration_ms % 3_600_000 == 0 {
                    format!("\"{}h\" share-location", duration_ms / 3_600_000)
                } else if duration_ms % 60_000 == 0 {
                    format!("\"{}m\" share-location", duration_ms / 60_000)
                } else {
                    format!("{duration_ms} share-location")
                };
                let target_weave = send_to_weave_id
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty() && s != "workspace");

                let depth = {
                    let mut g = self.inner.lock().unwrap();
                    g.env.stack.push_front(stream_item);
                    if target_weave.is_none() {
                        g.history.push(HistoryEntry {
                            action_label: format!("Shared {} -> Stack", info.title),
                            kcats_source: kcats_expr.clone(),
                        });
                    }
                    g.env.stack.len() as u32
                };

                if let Some(wid) = target_weave {
                    let send_out = self.send_stack_slot_to_weave(0, wid.clone());
                    if send_out.ok {
                        let final_depth = {
                            let mut g = self.inner.lock().unwrap();
                            let _ = g.env.stack.pop_front();
                            g.history.push(HistoryEntry {
                                action_label: format!("Shared {} -> {wid}", info.title),
                                kcats_source: format!("{kcats_expr} send"),
                            });
                            g.env.stack.len() as u32
                        };
                        self.host
                            .on_event(NodeEvent::StackChanged { depth: final_depth });
                        return EvalOutcome {
                            ok: true,
                            error_message: None,
                            stack_depth: final_depth,
                        };
                    }
                    self.host.on_event(NodeEvent::StackChanged { depth });
                    return send_out;
                }

                self.host.on_event(NodeEvent::StackChanged { depth });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
        }
    }

    /// Lists currently active live-location sharing streams owned by this node.
    pub fn active_location_shares(&self) -> Vec<ActiveLocationShareInfo> {
        self.os_pim_hub.active_location_shares()
    }

    /// Stops a specific live-location stream (`Some(stream_id)`) or all active shares (`None`),
    /// sealing `[status "ended"]` and closing the stream immediately.
    pub fn stop_location_share(&self, stream_id: Option<String>) -> EvalOutcome {
        let self_arc = {
            let g = self.inner.lock().unwrap();
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };
        let Some(node_arc) = self_arc else {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("SubverseNode is shutting down.".to_string()),
                stack_depth: depth,
            };
        };
        let kcats_src = match stream_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(sid) => format!("\"{sid}\" stop-location"),
            None => "🔳 stop-location".to_string(),
        };
        let stopped = block_on_tokio(stop_location_share_async(node_arc, stream_id));
        let depth = {
            let mut g = self.inner.lock().unwrap();
            if stopped > 0 {
                g.history.push(HistoryEntry {
                    action_label: format!("Stopped {stopped} live location share(s)"),
                    kcats_source: kcats_src,
                });
            }
            g.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Returns current permission and sync status summaries for Contacts, Calendar, and Location.
    pub fn os_data_status(&self) -> Vec<OsDomainSyncSummary> {
        let c_perm = self.host.os_permission_status(OsDataDomain::Contacts);
        let cal_perm = self.host.os_permission_status(OsDataDomain::Calendar);
        let loc_perm = self.host.os_permission_status(OsDataDomain::Location);
        vec![
            self.os_pim_hub.status_summary(OsDataDomain::Contacts, c_perm),
            self.os_pim_hub
                .status_summary(OsDataDomain::Calendar, cal_perm),
            self.os_pim_hub
                .status_summary(OsDataDomain::Location, loc_perm),
        ]
    }

    /// Share Target (`text/calendar` / `.ics`): converts RFC 5545 iCalendar events into native
    /// `graph_node` `Calendar`, `CalendarEvent`, `RecurrenceRule`, `EventReminder`, `Place`,
    /// `Person`, and `EmailAddress` nodes & edges sealed in a shareable `calendar_stream_id`,
    /// and pushes the `CalendarEvent`(s) onto `ToS`.
    pub fn ingest_shared_ical(&self, ics_text: String) -> EvalOutcome {
        let parsed = ical::parse_ical_to_graph(&ics_text);
        if parsed.primary_events.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("No valid iCalendar events found.".to_string()),
                stack_depth: depth,
            };
        }

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        let (cal_sid, cal_pk, cal_key_opt) =
            match create_populated_stream(&peer_assoc, true, &parsed.all_graph_events) {
                Ok((_, sid, pk, k)) => (sid, pk, k),
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        let mut enriched_events = Vec::new();
        for ev in parsed.primary_events {
            if let Some(entries) = extract_assoc_entries(&ev) {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                    .into_iter()
                    .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v)))
                    .collect();
                pairs.push((fit!("calendar_stream_id"), cal_sid.clone().fit()));
                pairs.push((fit!("calendar_pubkey"), cal_pk.clone().fit()));
                if let Some(ref k) = cal_key_opt {
                    pairs.push((fit!("calendar_key"), k.clone().fit()));
                }
                enriched_events.push(assoc::Association::derive_iter(pairs).fit());
            } else {
                enriched_events.push(ev);
            }
        }

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            let count = enriched_events.len();
            if count == 1 {
                guard.env.stack.push_front(enriched_events.remove(0));
            } else {
                guard
                    .env
                    .stack
                    .push_front(List::derive_iter(enriched_events).fit());
            }
            guard.history.push(HistoryEntry {
                action_label: format!("Imported {count} calendar event(s) -> GraphStore & Stack"),
                kcats_source: "calendar-events".to_string(),
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Returns `"contact"` for `Person` handles, `"calendar_event"` for `CalendarEvent` handles,
    /// or `None` otherwise (unwrapping `[type Message] -> [content]` when present).
    pub fn handle_pim_kind(&self, handle_id: String) -> Option<String> {
        let item = self.inner.lock().unwrap().handles.get(&handle_id)?.clone();
        item_pim_kind(&item).map(str::to_string)
    }

    /// Opens the platform's native Add Contact or Add Calendar Event sheet for `item_handle`.
    pub fn present_handle_in_native_app(&self, item_handle: String) -> EvalOutcome {
        let item_opt = self
            .inner
            .lock()
            .unwrap()
            .handles
            .get(&item_handle)
            .cloned();
        let Some(item) = item_opt else {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Unknown item handle.".to_string()),
                stack_depth: depth,
            };
        };
        match self.present_item_in_native_app(&item) {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: self.inner.lock().unwrap().env.stack.len() as u32,
            },
            Err(msg) => EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: self.inner.lock().unwrap().env.stack.len() as u32,
            },
        }
    }

    /// Ingests an arbitrary MIME attachment onto `ToS` (`Stack`):
    /// - Strictly UTF-8 `.md` (without NUL bytes) is imported as a Subverse `Document`.
    /// - Everything else is stored as an encrypted CAS `Blob` + `File` association pushed onto `ToS`.
    pub fn ingest_file_attachment(
        &self,
        filename: String,
        mime_type: String,
        file_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let safe_name = sanitize_attachment_filename(&filename);
        let lower_name = safe_name.to_ascii_lowercase();
        let lower_mime = mime_type.to_ascii_lowercase();
        if (lower_name.ends_with(".vcf") || lower_mime.contains("vcard"))
            && !file_bytes.contains(&0)
        {
            if let Ok(vcf_text) = std::str::from_utf8(&file_bytes) {
                return self.ingest_shared_vcard(vcf_text.to_string());
            }
        }
        if (lower_name.ends_with(".ics") || lower_mime.contains("text/calendar"))
            && !file_bytes.contains(&0)
        {
            if let Ok(ics_text) = std::str::from_utf8(&file_bytes) {
                return self.ingest_shared_ical(ics_text.to_string());
            }
        }
        if let Some(md_text) = is_markdown_file_candidate(&safe_name, &file_bytes) {
            let title = derive_markdown_title(&safe_name, &md_text);
            return self.create_document_to_stack(title, String::new(), md_text);
        }

        let resolved_mime = infer_mime_type_from_filename(&safe_name, &mime_type);
        let ext = extract_extension_lower(&safe_name);

        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_id, author_label, media_vault_write) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_id,
                author_label,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, media_vault_write);

        let blob_ref = match kcats_db::open_shared_store(&self.db_path) {
            Ok(shared) => {
                let put_res = {
                    let store = kcats_db::lock_shared_store(&shared);
                    store.put_blob_bytes(
                        &file_bytes,
                        graph_store::BlobPutOpts {
                            chunk_size: graph_store::DEFAULT_BLOB_CHUNK_SIZE,
                            encrypted: true,
                            key: None,
                            mime_type: resolved_mime.clone(),
                            filename: safe_name.clone(),
                        },
                    )
                };
                match put_res {
                    Ok(br) => br,
                    Err(e) => {
                        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                        return EvalOutcome {
                            ok: false,
                            error_message: Some(format!("Failed storing attachment blob: {e}")),
                            stack_depth: depth,
                        };
                    }
                }
            }
            Err(e) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Failed opening GraphStore: {e:?}")),
                    stack_depth: depth,
                };
            }
        };

        let _ = block_on_tokio(kcats_db::with_scoped_db_path(
            self.db_path.clone(),
            kcats_p2p::blob_share(peer_assoc, kcats_db::blob_ref_to_item(&blob_ref)).into_future(),
        ));

        let sha_bytes: [u8; 32] = blob_ref
            .sha256
            .unwrap_or_else(|| Sha256::digest(&file_bytes).into());
        let sha_hex = hex::encode(sha_bytes);
        let short_sha = &sha_hex[..12];
        let merkle_b64 = encode_b64(&blob_ref.merkle_root);
        let modified_at = now_epoch_ms();

        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("File")),
            (fit!("id"), format!("file_{short_sha}").fit()),
            (fit!("name"), safe_name.clone().fit()),
            (fit!("filename"), safe_name.clone().fit()),
            (fit!("extension"), ext.fit()),
            (fit!("mime_type"), resolved_mime.fit()),
            (fit!("byte_size"), Item::Int(blob_ref.byte_size as i64)),
            (fit!("sha256"), sha_hex.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("modified_at"), Item::Int(modified_at)),
            (fit!("merkle_root"), merkle_b64.fit()),
            (fit!("chunk_size"), Item::Int(blob_ref.chunk_size as i64)),
            (fit!("chunk_count"), Item::Int(blob_ref.chunk_count as i64)),
            (fit!("encrypted"), true.fit()),
            (fit!("reshare?"), true.fit()),
        ];
        if let Some(k) = blob_ref.key {
            pairs.push((fit!("key"), k.to_vec().fit()));
        }

        let file_item: Item = assoc::Association::derive_iter(pairs).fit();
        if let Some(Item::StreamIn(idx_pipe)) = media_pipe {
            let _ = block_on_tokio(idx_pipe.put(file_item.clone()).into_future());
        }

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            guard.env.stack.push_front(file_item);
            guard.history.push(HistoryEntry {
                action_label: format!("Attached file '{safe_name}' -> Stack"),
                kcats_source: format!(";; File ({safe_name})"),
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Syncs (if needed), verifies, decrypts, and exports a read-only friendly-named file for a
    /// `File` / `Blob` attachment handle or ID. Enforces executable/script safety blocking when
    /// `for_open == true`.
    pub fn export_file_attachment(&self, item_handle: String, for_open: bool) -> ExportedFileResult {
        let (target_opt, peer_assoc) = {
            let guard = self.inner.lock().unwrap();
            (
                guard.handles.get(&item_handle).cloned(),
                guard.peer_assoc.clone(),
            )
        };
        let Some(raw_target) =
            target_opt.or_else(|| mapper::lookup_item_in_store(&self.db_path, &item_handle))
        else {
            return ExportedFileResult {
                ok: false,
                path: None,
                filename: "attachment.bin".to_string(),
                mime_type: "application/octet-stream".to_string(),
                byte_size: 0,
                open_blocked: false,
                open_block_reason: None,
                error_message: Some(format!("Unknown file handle '{item_handle}'.")),
            };
        };

        let target = {
            if let Some(e) = extract_assoc_entries(&raw_target) {
                let is_msg = e
                    .get("type")
                    .and_then(item_as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"));
                if is_msg {
                    e.get("content")
                        .or_else(|| e.get("payload"))
                        .cloned()
                        .unwrap_or_else(|| raw_target.clone())
                } else {
                    raw_target.clone()
                }
            } else {
                raw_target.clone()
            }
        };

        let entries = extract_assoc_entries(&target).unwrap_or_default();
        let nested_blob = entries.get("blob").and_then(extract_assoc_entries);

        let raw_name = entries
            .get("filename")
            .or_else(|| entries.get("name"))
            .or_else(|| entries.get("title"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("filename").or_else(|| be.get("name"))))
            .and_then(item_as_str)
            .unwrap_or_else(|| "attachment.bin".to_string());
        let safe_name = sanitize_attachment_filename(&raw_name);

        let raw_mime = entries
            .get("mime_type")
            .or_else(|| entries.get("mime-type"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("mime_type").or_else(|| be.get("mime-type"))))
            .and_then(item_as_str)
            .unwrap_or_default();
        let mime_type = infer_mime_type_from_filename(&safe_name, &raw_mime);
        let expected_size = entries
            .get("byte_size")
            .or_else(|| entries.get("size_bytes"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("byte_size").or_else(|| be.get("size_bytes"))))
            .and_then(mapper::item_as_i64)
            .map(|n| n.max(0) as u64)
            .unwrap_or(0);

        let block_reason = check_open_safety(&safe_name, &mime_type);
        if for_open {
            if let Some(ref reason) = block_reason {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: expected_size,
                    open_blocked: true,
                    open_block_reason: Some(reason.clone()),
                    error_message: Some(reason.clone()),
                };
            }
        }

        let blob_dir = match kcats_db::open_shared_store(&self.db_path) {
            Ok(shared) => kcats_db::lock_shared_store(&shared).blob_dir().to_path_buf(),
            Err(e) => {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: expected_size,
                    open_blocked: block_reason.is_some(),
                    open_block_reason: block_reason,
                    error_message: Some(format!("Failed opening GraphStore: {e:?}")),
                };
            }
        };

        if let Ok(blob_ref_item) = resolve_blob_ref_item_for_open(&self.db_path, &target) {
            let file_res = block_on_tokio(kcats_db::with_scoped_db_path(
                self.db_path.clone(),
                kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
            ));
            match file_res {
                Ok(file_item) => {
                    let Some(src_str) = item_as_str(&file_item) else {
                        return ExportedFileResult {
                            ok: false,
                            path: None,
                            filename: safe_name,
                            mime_type,
                            byte_size: expected_size,
                            open_blocked: block_reason.is_some(),
                            open_block_reason: block_reason,
                            error_message: Some("blob-file returned no export path".to_string()),
                        };
                    };
                    let src_path = PathBuf::from(&src_str);
                    let src_meta_len = std::fs::metadata(&src_path).map(|m| m.len()).unwrap_or(expected_size);
                    let short_key = src_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.chars().take(16).collect::<String>())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "cas".to_string());
                    let friendly_dir = blob_dir.join("friendly_exports").join(short_key);
                    if let Err(e) = std::fs::create_dir_all(&friendly_dir) {
                        return ExportedFileResult {
                            ok: false,
                            path: None,
                            filename: safe_name,
                            mime_type,
                            byte_size: src_meta_len,
                            open_blocked: block_reason.is_some(),
                            open_block_reason: block_reason,
                            error_message: Some(format!("Failed creating export directory: {e}")),
                        };
                    }
                    let dst_path = friendly_dir.join(&safe_name);
                    let already_ok = std::fs::metadata(&dst_path)
                        .map(|m| m.is_file() && m.len() == src_meta_len)
                        .unwrap_or(false);
                    if !already_ok {
                        if dst_path.exists() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                let _ = std::fs::set_permissions(
                                    &dst_path,
                                    std::fs::Permissions::from_mode(0o644),
                                );
                            }
                            #[cfg(not(unix))]
                            if let Ok(mut p) = std::fs::metadata(&dst_path).map(|m| m.permissions()) {
                                p.set_readonly(false);
                                let _ = std::fs::set_permissions(&dst_path, p);
                            }
                            let _ = std::fs::remove_file(&dst_path);
                        }
                        if std::fs::hard_link(&src_path, &dst_path).is_err() {
                            if let Err(e) = std::fs::copy(&src_path, &dst_path) {
                                return ExportedFileResult {
                                    ok: false,
                                    path: None,
                                    filename: safe_name,
                                    mime_type,
                                    byte_size: src_meta_len,
                                    open_blocked: block_reason.is_some(),
                                    open_block_reason: block_reason,
                                    error_message: Some(format!("Failed exporting file: {e}")),
                                };
                            }
                        }
                    }
                    let _ = set_strict_read_only(&dst_path);
                    let final_len = std::fs::metadata(&dst_path).map(|m| m.len()).unwrap_or(src_meta_len);
                    return ExportedFileResult {
                        ok: true,
                        path: Some(dst_path.to_string_lossy().to_string()),
                        filename: safe_name,
                        mime_type,
                        byte_size: final_len,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: None,
                    };
                }
                Err(e) => {
                    return ExportedFileResult {
                        ok: false,
                        path: None,
                        filename: safe_name,
                        mime_type,
                        byte_size: expected_size,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: Some(format!("File sync/export failed: {e:?}")),
                    };
                }
            }
        }

        // Legacy fallback for inline/substream blobs without a CAS merkle_root
        if let Some(bytes) = mapper::resolve_blob_bytes(&self.db_path, &entries) {
            let sha_hex = hex::encode(Sha256::digest(&bytes));
            let legacy_dir = blob_dir
                .join("friendly_exports")
                .join(format!("legacy_{}", &sha_hex[..12]));
            if let Err(e) = std::fs::create_dir_all(&legacy_dir) {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: bytes.len() as u64,
                    open_blocked: block_reason.is_some(),
                    open_block_reason: block_reason,
                    error_message: Some(format!("Failed creating legacy export dir: {e}")),
                };
            }
            let dst_path = legacy_dir.join(&safe_name);
            let already_ok = std::fs::metadata(&dst_path)
                .map(|m| m.is_file() && m.len() == bytes.len() as u64)
                .unwrap_or(false);
            if !already_ok {
                if dst_path.exists() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &dst_path,
                            std::fs::Permissions::from_mode(0o644),
                        );
                    }
                    #[cfg(not(unix))]
                    if let Ok(mut p) = std::fs::metadata(&dst_path).map(|m| m.permissions()) {
                        p.set_readonly(false);
                        let _ = std::fs::set_permissions(&dst_path, p);
                    }
                    let _ = std::fs::remove_file(&dst_path);
                }
                if let Err(e) = std::fs::write(&dst_path, &bytes) {
                    return ExportedFileResult {
                        ok: false,
                        path: None,
                        filename: safe_name,
                        mime_type,
                        byte_size: bytes.len() as u64,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: Some(format!("Failed writing exported file: {e}")),
                    };
                }
            }
            let _ = set_strict_read_only(&dst_path);
            return ExportedFileResult {
                ok: true,
                path: Some(dst_path.to_string_lossy().to_string()),
                filename: safe_name,
                mime_type,
                byte_size: bytes.len() as u64,
                open_blocked: block_reason.is_some(),
                open_block_reason: block_reason,
                error_message: None,
            };
        }

        ExportedFileResult {
            ok: false,
            path: None,
            filename: safe_name,
            mime_type,
            byte_size: expected_size,
            open_blocked: block_reason.is_some(),
            open_block_reason: block_reason,
            error_message: Some("File payload is not synced locally yet or decryption key is withheld.".to_string()),
        }
    }

    /// Desktop/Mobile rich viewer: creates a Markdown `Document` sealed inside a per-document sub-stream
    /// (`share: true, provide: false`) + indexes its `cites` edges in `GraphStore`, and pushes the lightweight
    /// `Document` capability association onto `ToS`.
    pub fn create_document_to_stack(
        &self,
        title: String,
        summary: String,
        markdown_body: String,
    ) -> EvalOutcome {
        let clean_title = title.trim().to_string();
        if clean_title.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Document title cannot be empty.".to_string()),
                stack_depth: depth,
            };
        }
        let body = markdown_body.trim_end().to_string();
        let (media_refs, citation_refs) = markdown_doc::extract_subverse_refs_from_markdown(&body);
        let auto_summary = if summary.trim().is_empty() {
            markdown_doc::summarize_markdown_excerpt(&body, 180)
        } else {
            summary.trim().to_string()
        };
        let read_mins = markdown_doc::estimate_reading_time_mins(&body) as i64;
        let published_at_ms = now_epoch_ms();

        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_id, author_label, attachments, citations, hero_image, vault_writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };

            let stack_vec = stack_to_vec(&guard.env);
            let resolve_ref = |target_ref: &str| -> Option<Item> {
                let matches = |it: &Item| -> bool {
                    let Some(e) = extract_assoc_entries(it) else {
                        return false;
                    };
                    let id_ok = e
                        .get("id")
                        .or_else(|| e.get("doc_id"))
                        .or_else(|| e.get("audio_id"))
                        .and_then(item_as_str)
                        .is_some_and(|s| s == target_ref);
                    let sid_ok = e
                        .get("blob_stream_id")
                        .or_else(|| e.get("doc_stream_id"))
                        .or_else(|| e.get("stream_id"))
                        .and_then(mapper::resolve_stream_id_field)
                        .is_some_and(|s| s == target_ref);
                    id_ok || sid_ok
                };
                if let Some(found) = stack_vec.iter().find(|it| matches(it)) {
                    return Some(strip_private_keys_if_no_reshare(found));
                }
                if let Some(found) = guard.handles.values().find(|it| matches(it)) {
                    return Some(strip_private_keys_if_no_reshare(found));
                }
                mapper::lookup_item_in_store(&self.db_path, target_ref)
                    .map(|it| strip_private_keys_if_no_reshare(&it))
            };

            let mut attachments = Vec::new();
            let mut hero_image = None;
            for r in &media_refs {
                if let Some(item) = resolve_ref(r) {
                    if hero_image.is_none()
                        && extract_assoc_entries(&item)
                            .and_then(|e| e.get("type").and_then(item_as_str))
                            .is_some_and(|t| {
                                t.eq_ignore_ascii_case("image") || t.eq_ignore_ascii_case("photo")
                            })
                    {
                        hero_image = Some(item.clone());
                    }
                    attachments.push(item);
                }
            }

            let mut citations: Vec<Item> = Vec::new();
            for c in &citation_refs {
                if let Some(item) = resolve_ref(c) {
                    if let Ok(ref_item) = build_item_ref_from_item(&item, &author_id) {
                        citations.push(ref_item);
                    } else {
                        citations.push(c.clone().fit());
                    }
                } else {
                    let fallback_ref = assoc::Association::derive_iter([
                        (fit!("type"), fit!("ItemRef")),
                        (fit!("target_id"), c.clone().fit()),
                        (fit!("title"), c.clone().fit()),
                    ])
                    .fit();
                    citations.push(fallback_ref);
                }
            }

            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_id,
                author_label,
                attachments,
                citations,
                hero_image,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, vault_writes);

        let doc_hash = hex::encode(Sha256::digest(
            format!("{author_id}:{published_at_ms}:{clean_title}:{body}").as_bytes(),
        ));
        let doc_id = format!("doc_{}", &doc_hash[..16]);

        let stream_meta = assoc::Association::derive_iter([
            (fit!("type"), fit!("StreamMeta")),
            (fit!("kind"), fit!("document")),
            (fit!("id"), doc_id.clone().fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("author_id"), author_id.clone().fit()),
        ])
        .fit();

        let mut inner_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("Document")),
            (fit!("id"), doc_id.clone().fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("summary"), auto_summary.clone().fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("body"), body.fit()),
            (fit!("author_id"), author_id.clone().fit()),
            (fit!("author"), author_label.clone().fit()),
            (fit!("published_at"), Item::Int(published_at_ms)),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("attachments"), List::derive_iter(attachments.clone()).fit()),
            (fit!("citations"), List::derive_iter(citations.clone()).fit()),
        ];
        if let Some(ref hero) = hero_image {
            inner_pairs.push((fit!("hero_image"), hero.clone()));
        }
        let inner_doc = assoc::Association::derive_iter(inner_pairs).fit();

        let mut cites_edges: Vec<Item> = Vec::with_capacity(citation_refs.len());
        for c in &citation_refs {
            if c.is_empty() || c == &doc_id {
                continue;
            }
            cites_edges.push(
                assoc::Association::derive_iter([
                    (fit!("edge_id"), format!("cites:{doc_id}:{c}").fit()),
                    (fit!("source"), doc_id.clone().fit()),
                    (fit!("relation"), fit!("cites")),
                    (fit!("target"), c.clone().fit()),
                ])
                .fit(),
            );
        }

        let mut substream_events = Vec::with_capacity(2 + cites_edges.len());
        substream_events.push(stream_meta);
        substream_events.push(inner_doc);
        substream_events.extend(cites_edges.clone());

        let (_doc_pipe, doc_sid, doc_pk, doc_key_opt) =
            match create_populated_substream(&peer_assoc, true, true, &substream_events) {
                Ok(ok) => ok,
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        let mut outer_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("DocumentSummary")),
            (fit!("id"), doc_id.fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("summary"), auto_summary.fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("author_id"), author_id.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("published_at"), Item::Int(published_at_ms)),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("doc_stream_id"), doc_sid.fit()),
            (fit!("doc_pubkey"), doc_pk.fit()),
            (fit!("reshare?"), true.fit()),
            (fit!("citations"), List::derive_iter(citations).fit()),
        ];
        if let Some(k) = doc_key_opt {
            outer_pairs.push((fit!("doc_key"), k.fit()));
        }
        if let Some(hero) = hero_image {
            outer_pairs.push((fit!("hero_image"), hero));
        }
        let outer_doc: Item = assoc::Association::derive_iter(outer_pairs).fit();

        if let Some(Item::StreamIn(idx_pipe)) = media_pipe {
            let _ = block_on_tokio(async {
                let _ = idx_pipe.put(outer_doc.clone()).into_future().await;
                for edge in &cites_edges {
                    let _ = idx_pipe.put(edge.clone()).into_future().await;
                }
            });
        }

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            guard.env.stack.push_front(outer_doc);
            guard.history.push(HistoryEntry {
                action_label: format!("Created Document '{clean_title}' -> Stack"),
                kcats_source: format!(";; Document \"{clean_title}\""),
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Lazily syncs a per-document sub-stream (and its embedded media sub-streams) into local `GraphStore`
    /// when a user opens a remote `Document` card.
    pub fn ensure_document_synced(&self, doc_handle_or_stream_id: String) -> bool {
        let base_key = doc_handle_or_stream_id
            .split('#')
            .next()
            .unwrap_or(&doc_handle_or_stream_id)
            .trim()
            .to_string();
        let (peer_assoc, raw_opt, citation_req) = {
            let mut guard = self.inner.lock().unwrap();
            let raw = guard
                .handles
                .get(&doc_handle_or_stream_id)
                .cloned()
                .or_else(|| {
                    (base_key != doc_handle_or_stream_id)
                        .then(|| guard.handles.get(&base_key).cloned())
                        .flatten()
                });
            let cit = if raw.is_none() {
                guard
                    .weaves
                    .values()
                    .find_map(|w| {
                        if w.kind != WeaveKind::Custom || !w.summary.has_local_input {
                            return None;
                        }
                        let pfx = w.citation_prefix.as_deref()?;
                        let head = base_key.get(..pfx.len())?;
                        if !head.eq_ignore_ascii_case(pfx) {
                            return None;
                        }
                        let tx = w.local_input_pipe.as_ref()?.sender.clone()?;
                        let req_key = format!("{pfx}{}", &base_key[pfx.len()..]);
                        Some((tx, req_key))
                    })
            } else {
                None
            };
            if let Some((_, ref req_key)) = cit {
                guard.citation_misses.remove(req_key);
                guard.citation_misses.remove(&base_key);
            }
            (guard.peer_assoc.clone(), raw, cit)
        };
        let mut target_item = raw_opt
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &doc_handle_or_stream_id))
            .or_else(|| {
                (base_key != doc_handle_or_stream_id)
                    .then(|| mapper::lookup_item_in_store(&self.db_path, &base_key))
                    .flatten()
            });
        if target_item.is_none() {
            if let Some((tx, req_key)) = citation_req {
                let _ = tx.send(req_key.clone().fit());
                target_item = block_on_tokio(async {
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(5000);
                    loop {
                        {
                            let mut guard = self.inner.lock().unwrap();
                            if let Some(found) = guard
                                .handles
                                .get(&req_key)
                                .cloned()
                                .or_else(|| guard.handles.get(&base_key).cloned())
                            {
                                if req_key != base_key {
                                    guard.handles.insert(base_key.clone(), found.clone());
                                }
                                break Some(found);
                            }
                            if guard.citation_misses.remove(&req_key)
                                || guard.citation_misses.remove(&base_key)
                            {
                                break None;
                            }
                        }
                        if tokio::time::Instant::now() >= deadline {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                });
            }
        }
        let Some(item) = target_item else {
            return false;
        };
        let Some(entries) = extract_assoc_entries(&item) else {
            return false;
        };
        let Some(doc_sid) = entries
            .get("doc_stream_id")
            .or_else(|| entries.get("stream_id"))
            .and_then(mapper::resolve_stream_id_field)
        else {
            return true;
        };
        let Some(doc_pk) = entries
            .get("doc_pubkey")
            .or_else(|| entries.get("pubkey"))
            .and_then(mapper::resolve_bytes_field)
        else {
            return read_stream_with_frontier(&self.db_path, &doc_sid).1 > 0;
        };
        let doc_key = entries
            .get("doc_key")
            .or_else(|| entries.get("key"))
            .and_then(mapper::resolve_bytes_32_field);

        let db_path = self.db_path.clone();
        block_on_tokio(async move {
            sync_capability_with_retry(&peer_assoc, &db_path, doc_sid.clone(), &doc_pk, None, doc_key, true)
                .await;
            let items = if let Ok(shared) = kcats_db::open_shared_store(&db_path) {
                shared
                    .lock()
                    .map(|g| kcats_db::read_stream_items_from_store(&g, &doc_sid))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            for sub in items {
                sync_referenced_streams_recursively(&peer_assoc, &db_path, &sub, 0).await;
            }
            read_stream_with_frontier(&db_path, &doc_sid).1 > 0
        })
    }

    /// Encodes captured mono `i16` PCM audio into pure-Rust FLAC (`16 kHz mono`) and ingests it
    /// as an encrypted `Audio` sub-stream straight onto `ToS`.
    pub fn ingest_voice_note_pcm(
        &self,
        title: String,
        sample_rate: u32,
        samples_i16: Vec<i16>,
    ) -> EvalOutcome {
        let clean_title = if title.trim().is_empty() {
            "Voice Note".to_string()
        } else {
            title.trim().to_string()
        };
        match audio::encode_mono_i16_to_flac(&samples_i16, sample_rate) {
            Ok((flac_bytes, waveform, duration_ms)) => self.ingest_audio_blob(
                clean_title,
                "audio/flac".to_string(),
                duration_ms,
                waveform,
                flac_bytes,
            ),
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
        }
    }

    /// Seals encoded audio bytes into a granular `Blob` sub-stream (`share: true, provide: false`)
    /// and pushes the compact `Audio` capability association onto `ToS`.
    pub fn ingest_audio_blob(
        &self,
        title: String,
        mime_type: String,
        duration_ms: u64,
        waveform: Vec<u8>,
        audio_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let clean_title = if title.trim().is_empty() {
            "Voice Note".to_string()
        } else {
            title.trim().to_string()
        };
        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_label, author_id, vault_writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_label,
                author_id,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, vault_writes);

        match build_audio_and_blob_stream(
            &peer_assoc,
            media_pipe.as_ref(),
            &clean_title,
            &author_label,
            &author_id,
            &mime_type,
            duration_ms,
            &waveform,
            true,
            audio_bytes,
        ) {
            Ok(audio_item) => {
                let depth = {
                    let mut guard = self.inner.lock().unwrap();
                    guard.env.stack.push_front(audio_item);
                    guard.history.push(HistoryEntry {
                        action_label: format!("Recorded Voice Note '{clean_title}' -> Stack"),
                        kcats_source: format!(";; Voice Note ({clean_title})"),
                    });
                    guard.env.stack.len() as u32
                };
                self.host.on_event(NodeEvent::StackChanged { depth });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
        }
    }

    /// Reads raw decrypted audio bytes on demand from local `GraphStore` (syncing missing `blob_stream_id`
    /// if a capability key is available).
    pub fn read_audio_bytes(&self, item_handle: String) -> Option<Vec<u8>> {
        let (peer_assoc, raw_opt) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.handles.get(&item_handle).cloned())
        };
        let target = raw_opt
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &item_handle))?;
        let entries = extract_assoc_entries(&target)?;
        if let Some(bytes) = mapper::resolve_blob_bytes(&self.db_path, &entries) {
            return Some(bytes);
        }
        if let (Some(blob_sid), Some(blob_pk)) = (
            entries
                .get("blob_stream_id")
                .or_else(|| entries.get("stream_id"))
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("blob_pubkey")
                .and_then(mapper::resolve_bytes_field),
        ) {
            let blob_key = entries
                .get("blob_key")
                .and_then(mapper::resolve_bytes_32_field);
            let db_path = self.db_path.clone();
            block_on_tokio(sync_capability_with_retry(
                &peer_assoc,
                &db_path,
                blob_sid,
                &blob_pk,
                None,
                blob_key,
                true,
            ));
            return mapper::resolve_blob_bytes(&self.db_path, &entries);
        }
        None
    }

    /// Computes ranked destination choices when responding (`responds_to`) to an item card or stack slot.
    pub fn response_targets_for_handle(
        &self,
        item_handle: String,
        active_weave_id: Option<String>,
    ) -> Vec<ResponseTargetOption> {
        let db_names = self.cached_identity_names();
        let guard = self.inner.lock().unwrap();
        let keys = self.keys_snapshot();
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let mut opts: Vec<ResponseTargetOption> = Vec::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut push_opt = |kind: &str, target_id: String, label: String| {
            if seen.insert((kind.to_string(), target_id.clone())) {
                opts.push(ResponseTargetOption {
                    kind: kind.to_string(),
                    target_id,
                    label,
                });
            }
        };

        let weave_dest_label = |prefix: &str, w: &WeaveInstance| -> String {
            if w.kind == WeaveKind::Custom {
                format!("{prefix} · {} (saved to your stream)", w.summary.title)
            } else {
                format!("{prefix} · {}", w.summary.title)
            }
        };

        // 1. Active weave with a persisted output stream (not workspace or output-less query weaves)
        if let Some(ref wid) = active_weave_id {
            if wid != "workspace" {
                if let Some(w) = guard.weaves.get(wid) {
                    if weave_has_persisted_reply_output(w)
                        && is_weave_writable_by(w, &guard.active_root_address)
                    {
                        push_opt("weave", wid.clone(), weave_dest_label("Current Weave", w));
                    }
                }
            }
        }

        // Inspect target item to find optional attached `discussion_room` and `author_id`
        let target_entries = guard
            .handles
            .get(&item_handle)
            .and_then(extract_assoc_entries)
            .or_else(|| {
                mapper::lookup_item_in_store(&self.db_path, &item_handle)
                    .and_then(|it| extract_assoc_entries(&it))
            });

        if let Some(ref te) = target_entries {
            if let Some(sid) = te
                .get("doc_stream_id")
                .or_else(|| te.get("stream_id"))
                .and_then(mapper::resolve_stream_id_field)
            {
                if let Some(room) = kcats_db::open_shared_store(&self.db_path)
                    .ok()
                    .and_then(|s| {
                        Some(kcats_db::lock_shared_store(&s)).and_then(|g| kcats_db::read_first_stream_item(&g, &sid))
                    })
                    .and_then(|meta| extract_assoc_entries(&meta))
                    .and_then(|me| me.get("discussion_room").and_then(item_as_str))
                    .filter(|s| !s.trim().is_empty())
                {
                    push_opt("room", room.clone(), format!("Discussion Room · #{room}"));
                }
            }

            if let Some(author_id) = te
                .get("author_id")
                .or_else(|| te.get("author"))
                .and_then(item_as_str)
                .filter(|s| {
                    !s.is_empty()
                        && s != "anon"
                        && *s != keys.root_address
                        && !guard.personas_keys.contains_key(s)
                })
            {
                if guard.contacts.contains_key(&author_id)
                    || guard
                        .weaves
                        .values()
                        .any(|w| w.peer_root.as_deref() == Some(author_id.as_str()))
                {
                    let name = author_names
                        .get(&author_id)
                        .cloned()
                        .unwrap_or_else(|| author_id.chars().take(12).collect());
                    push_opt("dm", author_id, format!("DM Author · {name}"));
                }
            }
        }

        // 4. Writable StreamIn pipes currently on the Stack
        for (idx, it) in stack_to_vec(&guard.env).iter().enumerate() {
            if let Item::StreamIn(_) = it {
                let pill = mapper::summarize_stack_item(&self.db_path, idx as u32, it, &guard.handoff_labels);
                push_opt(
                    "stack_stream",
                    idx.to_string(),
                    format!("Stack #{} · Stream ({})", idx, pill.summary),
                );
            }
        }

        // 5. Other weaves with persisted output streams
        for wid in &guard.weave_order {
            if wid == "workspace" {
                continue;
            }
            if let Some(w) = guard.weaves.get(wid) {
                if weave_has_persisted_reply_output(w)
                    && is_weave_writable_by(w, &guard.active_root_address)
                {
                    push_opt("weave", wid.clone(), weave_dest_label("Weave", w));
                }
            }
        }

        // 6. Push to Personal Stack (ToS)
        push_opt("stack", "workspace".to_string(), "Push onto Stack (ToS)".to_string());
        opts
    }

    /// Publishes a text or stack-slot (`Audio`/`Document`/etc.) response carrying `responds_to`
    /// to the chosen destination (`weave`, `room`, `dm`, `stack_stream`, or `stack`).
    pub fn send_response(
        &self,
        target_handle: String,
        dest_kind: String,
        dest_id: String,
        text: String,
        stack_slot: Option<u32>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        if matches!(dest_kind.as_str(), "weave" | "room" | "dm") && keys.provisioned {
            if let Err(msg) = self.ensure_persona_root_published(&keys.root_address) {
                let d = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: d,
                };
            }
        }
        enum RespDelivery {
            None,
            StreamWrite(Item, StreamWriteCap, Vec<Item>),
            PutToStreamPipe(Item, Vec<Item>),
            LocalOnly(String),
        }

        let mut delivery = RespDelivery::None;
        let mut vault_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        let (ok, error_message, depth, touched_wid) = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let target_item_opt = guard
                .handles
                .get(&target_handle)
                .cloned()
                .or_else(|| lookup_live_weave_item(&guard, &target_handle))
                .or_else(|| mapper::lookup_item_in_store(&self.db_path, &target_handle));
            let Some(target_item) = target_item_opt else {
                let d = guard.env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Target item is no longer available.".to_string()),
                    stack_depth: d,
                };
            };
            let item_ref = match build_item_ref_from_item(&target_item, &keys.root_address) {
                Ok(r) => r,
                Err(e) => {
                    let d = guard.env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(e),
                        stack_depth: d,
                    };
                }
            };

            let is_custom_dest_weave = dest_kind == "weave"
                && guard
                    .weaves
                    .get(&dest_id)
                    .is_some_and(|w| w.kind == WeaveKind::Custom);
            let for_weave =
                matches!(dest_kind.as_str(), "weave" | "room" | "dm") && !is_custom_dest_weave;
            let author_id = keys.root_address.clone();
            let author_label = guard.public_identity.display_name.clone();
            let now_ms = now_epoch_ms();

            let payload_res: Result<(Item, Option<usize>), String> = if let Some(slot) = stack_slot {
                let idx = slot as usize;
                let vec = stack_to_vec(&guard.env);
                if idx >= vec.len() {
                    Err("Selected response stack slot is invalid.".to_string())
                } else {
                    let raw = vec[idx].clone();
                    let active_root = guard.active_root_address.clone();
                    match serialize_for_conversation(&self.db_path, Some(&active_root), raw) {
                        Err(e) => Err(e),
                        Ok(wire) if !axiom::is_truthy(&wire) => {
                            Err("Empty stack value cannot be sent as a response.".to_string())
                        }
                        Ok(wire) => {
                            let with_ref = match extract_assoc_entries(&wire) {
                                Some(entries) => {
                                    let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                                        .into_iter()
                                        .filter(|(k, _)| k != "responds_to" && k != "reply_to")
                                        .map(|(k, v)| (key_item_from_str(&k), v))
                                        .collect();
                                    pairs.push((fit!("responds_to"), item_ref.clone()));
                                    assoc::Association::derive_iter(pairs).fit()
                                }
                                None => {
                                    let mut rand_id = [0u8; 8];
                                    let _ = getrandom::getrandom(&mut rand_id);
                                    let cid = format!("resp_{}", hex::encode(rand_id));
                                    assoc::Association::derive_iter([
                                        (fit!("type"), fit!("Comment")),
                                        (fit!("id"), cid.fit()),
                                        (fit!("author_id"), author_id.clone().fit()),
                                        (fit!("author"), author_label.clone().fit()),
                                        (fit!("sent_at"), Item::Int(now_ms)),
                                        (fit!("content"), wire),
                                        (fit!("responds_to"), item_ref.clone()),
                                    ])
                                    .fit()
                                }
                            };
                            Ok((with_ref, Some(idx)))
                        }
                    }
                }
            } else {
                let clean = text.trim().to_string();
                if clean.is_empty() {
                    Err("Enter a response message or attach a stack item.".to_string())
                } else if for_weave {
                    Ok((
                        assoc::Association::derive_iter([
                            (fit!("type"), fit!("ReplyText")),
                            (fit!("text"), clean.fit()),
                            (fit!("responds_to"), item_ref.clone()),
                        ])
                        .fit(),
                        None,
                    ))
                } else {
                    let mut rand_id = [0u8; 8];
                    let _ = getrandom::getrandom(&mut rand_id);
                    let cid = format!("resp_{}", hex::encode(rand_id));
                    Ok((
                        assoc::Association::derive_iter([
                            (fit!("type"), fit!("Comment")),
                            (fit!("id"), cid.fit()),
                            (fit!("author_id"), author_id.clone().fit()),
                            (fit!("author"), author_label.clone().fit()),
                            (fit!("sent_at"), Item::Int(now_ms)),
                            (fit!("text"), clean.fit()),
                            (fit!("responds_to"), item_ref.clone()),
                        ])
                        .fit(),
                        None,
                    ))
                }
            };

            match payload_res {
                Err(e) => (false, Some(e), guard.env.stack.len() as u32, None),
                Ok((resp_item, consumed_slot)) => {
                    let remove_slot_if_any = |g: &mut SessionInner| {
                        if let Some(idx) = consumed_slot {
                            let mut v = stack_to_vec(&g.env);
                            if idx < v.len() {
                                v.remove(idx);
                                set_stack_from_vec(&mut g.env, v);
                            }
                        }
                    };
                    match dest_kind.as_str() {
                        "stack" => {
                            remove_slot_if_any(&mut guard);
                            guard.env.stack.push_front(resp_item);
                            guard.history.push(HistoryEntry {
                                action_label: "Prepared response onto Stack".to_string(),
                                kcats_source: "respond-to".to_string(),
                            });
                            (true, None, guard.env.stack.len() as u32, None)
                        }
                        "stack_stream" => {
                            let s_slot = dest_id.parse::<usize>().ok();
                            let vec = stack_to_vec(&guard.env);
                            if let Some(stream_pipe @ Item::StreamIn(_)) =
                                s_slot.and_then(|i| vec.get(i).cloned())
                            {
                                let edges = extract_relation_edges_from_item(&resp_item);
                                let mut to_put = vec![resp_item];
                                to_put.extend(edges);
                                remove_slot_if_any(&mut guard);
                                delivery = RespDelivery::PutToStreamPipe(stream_pipe, to_put);
                                (true, None, guard.env.stack.len() as u32, None)
                            } else {
                                (
                                    false,
                                    Some("Target stream pipe is no longer in that stack slot.".to_string()),
                                    guard.env.stack.len() as u32,
                                    None,
                                )
                            }
                        }
                        "room" => {
                            let mut writes = Vec::new();
                            let (wid, _pipe, _created, _added, _w) = ensure_group_weave_locked(
                                &self.db_path,
                                &keys,
                                &mut guard,
                                &dest_id,
                                None,
                                &mut writes,
                            );
                            remove_slot_if_any(&mut guard);
                            if let Some((out_cap, msg_item)) =
                                append_outbound_item_to_weave(&self.db_path, &mut guard, &wid, resp_item)
                            {
                                let items = with_relation_edges(msg_item);
                                delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                            } else {
                                delivery = RespDelivery::LocalOnly(wid.clone());
                            }
                            (true, None, guard.env.stack.len() as u32, Some(wid))
                        }
                        "dm" => {
                            let target_wid = guard
                                .weaves
                                .values()
                                .find(|w| {
                                    w.kind == WeaveKind::Peer
                                        && is_weave_writable_by(w, &guard.active_root_address)
                                        && (w.summary.weave_id == dest_id
                                            || w.peer_root.as_deref() == Some(dest_id.as_str()))
                                })
                                .or_else(|| {
                                    guard.weaves.values().find(|w| {
                                        w.kind == WeaveKind::Peer
                                            && (w.summary.weave_id == dest_id
                                                || w.peer_root.as_deref() == Some(dest_id.as_str()))
                                    })
                                })
                                .map(|w| w.summary.weave_id.clone());
                            if let Some(wid) = target_wid {
                                if let Err(msg) =
                                    ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)
                                {
                                    (false, Some(msg), guard.env.stack.len() as u32, None)
                                } else {
                                    remove_slot_if_any(&mut guard);
                                    if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                        &self.db_path,
                                        &mut guard,
                                        &wid,
                                        resp_item,
                                    ) {
                                        let items = with_relation_edges(msg_item);
                                        delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                                    } else {
                                        delivery = RespDelivery::LocalOnly(wid.clone());
                                    }
                                    (true, None, guard.env.stack.len() as u32, Some(wid))
                                }
                            } else {
                                (
                                    false,
                                    Some("No 1:1 DM weave open with this author yet.".to_string()),
                                    guard.env.stack.len() as u32,
                                    None,
                                )
                            }
                        }
                        _ => {
                            let wid = dest_id.clone();
                            let write_check = ensure_weave_writable_by_active(
                                &guard,
                                &guard.active_root_address,
                                &wid,
                            );
                            let is_custom = guard
                                .weaves
                                .get(&wid)
                                .is_some_and(|w| w.kind == WeaveKind::Custom);
                            if let Err(msg) = write_check {
                                (false, Some(msg), guard.env.stack.len() as u32, None)
                            } else if is_custom {
                                if let Some(out_cap) = resolve_weave_persisted_output_cap_locked(
                                    &keys,
                                    &mut guard,
                                    &wid,
                                    &mut vault_writes,
                                ) {
                                    remove_slot_if_any(&mut guard);
                                    let items = with_relation_edges(resp_item);
                                    delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                                    (true, None, guard.env.stack.len() as u32, Some(wid))
                                } else {
                                    (
                                        false,
                                        Some(
                                            "Selected weave does not have a persisted output stream."
                                                .to_string(),
                                        ),
                                        guard.env.stack.len() as u32,
                                        None,
                                    )
                                }
                            } else {
                                let writable = guard
                                    .weaves
                                    .get(&wid)
                                    .is_some_and(|w| w.summary.has_local_input);
                                if !writable {
                                    (
                                        false,
                                        Some("Selected weave does not accept local input.".to_string()),
                                        guard.env.stack.len() as u32,
                                        None,
                                    )
                                } else {
                                    remove_slot_if_any(&mut guard);
                                    if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                        &self.db_path,
                                        &mut guard,
                                        &wid,
                                        resp_item,
                                    ) {
                                        let items = with_relation_edges(msg_item);
                                        delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                                    } else {
                                        delivery = RespDelivery::LocalOnly(wid.clone());
                                    }
                                    (true, None, guard.env.stack.len() as u32, Some(wid))
                                }
                            }
                        }
                    }
                }
            }
        };

        if !vault_writes.is_empty() {
            let pa = self.inner.lock().unwrap().peer_assoc.clone();
            flush_pending_writes_sync(&pa, vault_writes);
        }

        match delivery {
            RespDelivery::None => {}
            RespDelivery::StreamWrite(peer_assoc, out_cap, items) => {
                let active_r = self.keys_snapshot().root_address;
                let root_opt = (!active_r.is_empty()).then_some(active_r.as_str());
                let bundled_items: Vec<Item> = items
                    .into_iter()
                    .map(|it| {
                        bundle_pim_substream_if_needed(&peer_assoc, &self.db_path, root_opt, it)
                    })
                    .collect();
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, bundled_items)]);
            }
            RespDelivery::PutToStreamPipe(Item::StreamIn(pipe), items) => {
                block_on_tokio(async move {
                    for it in items {
                        let _ = pipe.put(it).into_future().await;
                    }
                });
            }
            RespDelivery::PutToStreamPipe(_, _) => {}
            RespDelivery::LocalOnly(wid) => {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }
        }

        if ok {
            self.host.on_event(NodeEvent::StackChanged { depth });
            if let Some(wid) = touched_wid {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }
        }
        EvalOutcome {
            ok,
            error_message,
            stack_depth: depth,
        }
    }

    /// Loads all trusted `responds_to` responses and `cites` backlinks for `target_id`.
    pub fn inspect_item_relations(&self, target_id: String) -> ItemRelationsView {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let id_resolver = IdentityResolver::from_session(
            &raw_id_graph,
            &guard,
            Some(&guard.active_root_address),
        );
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();

        let target_title = mapper::lookup_item_in_store(&self.db_path, &target_id)
            .and_then(|it| extract_assoc_entries(&it))
            .and_then(|e| {
                e.get("title")
                    .or_else(|| e.get("caption"))
                    .or_else(|| e.get("name"))
                    .or_else(|| e.get("summary"))
                    .and_then(item_as_str)
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| target_id.clone());

        let (resp_items, cite_items) =
            query_item_relations(&self.db_path, &target_id, &guard.weaves);

        let db_path = &self.db_path;
        let map_vec = |items: Vec<Item>, prefix: &str, g: &mut SessionInner| -> Vec<WeaveItem> {
            items
                .into_iter()
                .enumerate()
                .map(|(idx, it)| {
                    let SessionInner {
                        ref mut handles,
                        ref mut next_handle_seq,
                        ref handoff_labels,
                        ref intro_statuses,
                        ref subverse_module_ns,
                        ..
                    } = *g;
                    let rid = mapper::canonical_target_id_for_item(&it)
                        .unwrap_or_else(|| format!("{prefix}_{idx}"));
                    let mut builder = ArenaBuilder {
                        db_path,
                        nodes: Vec::new(),
                        handle_registry: handles,
                        slot_drills: None,
                        next_handle_seq,
                        stack_items: &stack_snapshot,
                        handoff_labels,
                        local_identities: &local_ids,
                        author_names: &author_names,
                        identity_resolver: Some(&id_resolver),
                        known_contact_addrs: &known_contact_addrs,
                        intro_statuses,
                        relation_counts: &rel_counts,
                        scope_rollups: None,
                        shallow_drilldown: false,
                        is_tos_slot: false,
                        inspected_slot_index: None,
                        subverse_ns: subverse_module_ns.as_deref(),
                        known_items: None,
                        handle_prefix: Some(format!("rel:{target_id}:{prefix}:{rid}:")),
                        summary_only_docs: false,
                    };
                    WeaveItem {
                        id: rid,
                        content: builder.build_tree(&it, true),
                    }
                })
                .collect()
        };

        let responses = map_vec(resp_items, "resp", &mut guard);
        let cited_by = map_vec(cite_items, "cite", &mut guard);

        ItemRelationsView {
            target_id,
            target_title,
            responses,
            cited_by,
        }
    }

    /// Android Share Target (`text/plain`): pushes shared text/URL onto `ToS`.
    pub fn ingest_shared_text(&self, text: String) -> EvalOutcome {
        let clean = text.trim().to_string();
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            if !clean.is_empty() {
                guard.env.stack.push_front(clean.fit());
                guard.history.push(HistoryEntry {
                    action_label: "Shared text -> Stack".to_string(),
                    kcats_source: ";; Shared text".to_string(),
                });
            }
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn weaves(&self) -> Vec<WeaveSummary> {
        let guard = self.inner.lock().unwrap();
        guard
            .weave_order
            .iter()
            .filter_map(|id| {
                guard.weaves.get(id).map(|w| {
                    let mut s = build_weave_summary(w, &guard.category_defaults);
                    if s.peer_root_address.is_none() && w.kind == WeaveKind::Peer {
                        if let Some(prefix) = peer_prefix_from_weave_id(&w.summary.weave_id) {
                            let search_contacts = w
                                .owner_root
                                .as_deref()
                                .and_then(|r| guard.persona_contacts.get(r))
                                .unwrap_or(&guard.contacts);
                            s.peer_root_address = search_contacts
                                .keys()
                                .find(|addr| addr.starts_with(prefix))
                                .cloned();
                        }
                    }
                    s
                })
            })
            .collect()
    }

    pub fn set_active_foreground_weave(&self, weave_id: Option<String>) {
        let next_wid = weave_id.filter(|s| !s.trim().is_empty());
        let nudge_opt = {
            let mut guard = self.inner.lock().unwrap();
            let changed = guard.active_foreground_weave != next_wid;
            guard.active_foreground_weave = next_wid.clone();
            if changed {
                next_wid.as_deref().and_then(|wid| {
                    let w = guard.weaves.get(wid)?;
                    if w.is_paused || w.input_caps.is_empty() {
                        return None;
                    }
                    Some((guard.peer_assoc.clone(), w.input_caps.clone()))
                })
            } else {
                None
            }
        };
        if let Some((peer_assoc, input_caps)) = nudge_opt {
            let db_path = self.db_path.clone();
            TOKIO_RT.spawn(async move {
                let empty_caps: Vec<StreamReadCap> = {
                    let Ok(store) = kcats_db::open_shared_store(&db_path) else {
                        return;
                    };
                    let g = kcats_db::lock_shared_store(&store);
                    input_caps
                        .into_iter()
                        .filter(|cap| {
                            g.stream_info(&cap.stream_id)
                                .map(|info| info.tree_size == 0)
                                .unwrap_or(true)
                        })
                        .collect()
                };
                for cap in empty_caps {
                    let spec = cap.to_watch_spec(0, true);
                    let _ = kcats_p2p::stream_follow(peer_assoc.clone(), spec)
                        .into_future()
                        .await;
                }
            });
        }
    }

    pub fn set_weave_notify_policy(
        &self,
        weave_id: String,
        predicate: Option<String>,
    ) -> EvalOutcome {
        let parsed_opt = match predicate {
            Some(ref raw) => match parse_notify_predicate_quotation(raw) {
                Ok((canon, _)) => Some(canon),
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            },
            None => None,
        };

        let keys = self.keys_snapshot();
        let (peer_assoc, w_writes, prefs_bytes, depth, err_opt) = {
            let mut guard = self.inner.lock().unwrap();
            let depth = guard.env.stack.len() as u32;
            let cat_defaults = guard.category_defaults.clone();
            let mut writes = Vec::new();
            let peer_assoc = guard.peer_assoc.clone();
            enum PolicyUpdate {
                NotFound,
                WorkspaceFixed,
                Updated,
            }
            let status = match guard.weaves.get_mut(&weave_id) {
                None => PolicyUpdate::NotFound,
                Some(w) if w.category == WeaveCategory::Workspace => PolicyUpdate::WorkspaceFixed,
                Some(w) => {
                    w.explicit_notify_policy = parsed_opt.clone();
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &cat_defaults);
                    PolicyUpdate::Updated
                }
            };
            match status {
                PolicyUpdate::NotFound => (
                    peer_assoc,
                    writes,
                    None,
                    depth,
                    Some(format!("Unknown weave \"{weave_id}\"")),
                ),
                PolicyUpdate::WorkspaceFixed => (
                    peer_assoc,
                    writes,
                    None,
                    depth,
                    Some("Personal Workspace notifications are always silent.".to_string()),
                ),
                PolicyUpdate::Updated => {
                    let action_src = if let Some(ref canon) = parsed_opt {
                        guard
                            .persisted_weave_policies
                            .insert(weave_id.clone(), canon.clone());
                        format!("node [notify policy] 🔍 [\"{weave_id}\" [{canon}]] ask 📤 •🗑️")
                    } else {
                        guard.persisted_weave_policies.remove(&weave_id);
                        format!("node [notify policy] 🔍 [\"{weave_id}\" [🔳]] ask 📤 •🗑️")
                    };
                    guard.history.push(HistoryEntry {
                        action_label: if parsed_opt.is_some() {
                            format!("Updated notification policy for {weave_id}")
                        } else {
                            format!("Reset notification policy for {weave_id}")
                        },
                        kcats_source: action_src,
                    });
                    if keys.provisioned {
                        queue_weave_persist(&keys, &mut guard, &weave_id, &mut writes);
                    }
                    (
                        peer_assoc,
                        writes,
                        serialize_notify_prefs_bytes(&guard),
                        depth,
                        None,
                    )
                }
            }
        };

        if let Some(msg) = err_opt {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }
        flush_pending_writes_sync(&peer_assoc, w_writes);
        if let Some(bytes) = prefs_bytes {
            let _ = self.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }
        self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn test_weave_notify_policy(
        &self,
        weave_id: String,
        predicate: String,
    ) -> NotifyTestReport {
        let canonical = match parse_notify_predicate_quotation(&predicate) {
            Ok((c, _)) => c,
            Err(msg) => {
                return NotifyTestReport {
                    valid: false,
                    canonical_predicate: predicate,
                    matched_count: 0,
                    total_tested: 0,
                    error_message: Some(msg),
                };
            }
        };

        let db_names = self.cached_identity_names();
        let (notify_dict, identity, title, category, is_anon, sample_items, author_names) = {
            let guard = self.inner.lock().unwrap();
            let local_ids = local_identity_list(&guard);
            let author_names = build_known_author_names((*db_names).clone(), &guard);
            let Some(w) = guard.weaves.get(&weave_id) else {
                return NotifyTestReport {
                    valid: false,
                    canonical_predicate: canonical,
                    matched_count: 0,
                    total_tested: 0,
                    error_message: Some(format!("Unknown weave \"{weave_id}\"")),
                };
            };
            let mut non_own: Vec<Item> = w
                .items
                .iter()
                .filter(|rec| {
                    let aid = extract_assoc_entries(&rec.item)
                        .and_then(|e| e.get("author_id").and_then(item_as_str))
                        .unwrap_or_default();
                    aid.is_empty() || !local_ids.contains(&aid)
                })
                .map(|rec| rec.item.clone())
                .collect();
            if non_own.len() > 20 {
                non_own = non_own.split_off(non_own.len() - 20);
            }
            (
                guard.notify_dict.clone(),
                guard.public_identity.clone(),
                w.summary.title.clone(),
                w.category,
                w.summary.is_anonymous,
                non_own,
                author_names,
            )
        };

        let net = self.host.network_state();
        let pow = self.host.power_state();
        let total_tested = sample_items.len() as u32;
        let mut matched_count = 0u32;

        for item in &sample_items {
            let e_opt = extract_assoc_entries(item);
            let aid = e_opt
                .as_ref()
                .and_then(|e| e.get("author_id").and_then(item_as_str))
                .unwrap_or_default();
            let wire_fb = e_opt.as_ref().and_then(|e| {
                e.get("author_name")
                    .or_else(|| e.get("author"))
                    .or_else(|| e.get("sender"))
                    .and_then(item_as_str)
            });
            let resolved = resolve_author_name_from_map(&author_names, &aid, wire_fb.as_deref());
            match eval_notify_predicate_sync(
                &self.db_path,
                &notify_dict,
                &identity,
                &weave_id,
                &title,
                category,
                is_anon,
                &canonical,
                item,
                resolved.as_deref(),
                &net,
                &pow,
            ) {
                Ok(Some(_)) => matched_count += 1,
                Ok(None) => {}
                Err(err_msg) => {
                    return NotifyTestReport {
                        valid: false,
                        canonical_predicate: canonical,
                        matched_count,
                        total_tested,
                        error_message: Some(err_msg),
                    };
                }
            }
        }

        NotifyTestReport {
            valid: true,
            canonical_predicate: canonical,
            matched_count,
            total_tested,
            error_message: None,
        }
    }

    pub fn sync_once_for_background(&self, wait_ms: u64) -> u32 {
        let before = self.inner.lock().unwrap().total_notifications_emitted;
        self.wake_mesh_worker();
        let clamped_ms = wait_ms.clamp(250, 15_000);
        block_on_tokio(async move {
            tokio::time::sleep(Duration::from_millis(clamped_ms)).await;
        });
        let after = self.inner.lock().unwrap().total_notifications_emitted;
        after.saturating_sub(before) as u32
    }

    pub fn set_persona_anonymous(&self, weave_id: String, anonymous: bool) {
        let keys = self.keys_snapshot();
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut w_writes = Vec::new();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                w.summary.is_anonymous = anonymous;
                if keys.provisioned {
                    queue_weave_persist(&keys, &mut guard, &weave_id, &mut w_writes);
                }
            }
            (guard.peer_assoc.clone(), w_writes)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
    }

    pub fn shipping_address(&self) -> String {
        self.inner.lock().unwrap().shipping_address.clone()
    }

    pub fn set_shipping_address(&self, address: String) {
        let keys = self.keys_snapshot();
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            guard.shipping_address = address;
            let mut w = Vec::new();
            if keys.provisioned {
                let item = build_settings_item(
                    &guard.shipping_address,
                    &guard.saved_relays,
                    &guard.seeded_batteries,
                );
                queue_role_write(&keys, &mut guard, "settings", item, &mut w);
            }
            (guard.peer_assoc.clone(), w)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
    }

    pub fn weave_items(&self, weave_id: String) -> Vec<WeaveItem> {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let mut guard = self.inner.lock().unwrap();
        if guard.handles.len() > 24_576 {
            guard.handles.clear();
        }
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let weave_owner = guard
            .weaves
            .get(&weave_id)
            .and_then(|w| w.owner_root.clone());
        let id_resolver =
            IdentityResolver::from_session(&raw_id_graph, &guard, weave_owner.as_deref());
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();
        let items = guard
            .weaves
            .get(&weave_id)
            .map(|w| w.items.clone())
            .unwrap_or_default();
        let known_items = build_weave_known_items_map(&items);

        let db_path = &self.db_path;
        items
            .into_iter()
            .map(|rec| {
                let SessionInner {
                    ref mut handles,
                    ref mut next_handle_seq,
                    ref handoff_labels,
                    ref intro_statuses,
                    ref subverse_module_ns,
                    ..
                } = *guard;
                let mut builder = ArenaBuilder {
                    db_path,
                    nodes: Vec::new(),
                    handle_registry: handles,
                    slot_drills: None,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
                    handoff_labels,
                    local_identities: &local_ids,
                    author_names: &author_names,
                    identity_resolver: Some(&id_resolver),
                    known_contact_addrs: &known_contact_addrs,
                    intro_statuses,
                    relation_counts: &rel_counts,
                    scope_rollups: None,
                    shallow_drilldown: false,
                    is_tos_slot: false,
                    inspected_slot_index: None,
                    subverse_ns: subverse_module_ns.as_deref(),
                    known_items: Some(&known_items),
                    handle_prefix: Some(format!("w:{weave_id}:{}:", rec.id)),
                    summary_only_docs: cfg!(target_os = "android"),
                };
                let tree = builder.build_tree(&rec.item, true);
                WeaveItem {
                    id: rec.id,
                    content: tree,
                }
            })
            .collect()
    }

    /// Returns the scoped slice, breadcrumb chain, rollup metadata, and optional `CollectionView`
    /// projection for `weave_id` at its active `focus_id`.
    pub fn weave_scope_view(&self, weave_id: String) -> WeaveScopeView {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let mut guard = self.inner.lock().unwrap();
        if guard.handles.len() > 24_576 {
            guard.handles.clear();
        }
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let weave_owner = guard
            .weaves
            .get(&weave_id)
            .and_then(|w| w.owner_root.clone());
        let id_resolver =
            IdentityResolver::from_session(&raw_id_graph, &guard, weave_owner.as_deref());
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();

        let computed = match guard.weaves.get(&weave_id) {
            Some(w) => compute_weave_scope_data(&self.db_path, w),
            None => {
                return WeaveScopeView {
                    weave_id,
                    focus_id: None,
                    breadcrumbs: Vec::new(),
                    focused_header: None,
                    branch_on_input: false,
                    active_mode: CollectionMode::List,
                    supports_table: false,
                    table_columns: Vec::new(),
                    items: Vec::new(),
                    collection_tree: None,
                };
            }
        };

        let db_path = &self.db_path;
        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
            ..
        } = *guard;

        let focused_header = computed.focused_header_record.as_ref().map(|rec| {
            let mut builder = ArenaBuilder {
                db_path,
                nodes: Vec::new(),
                handle_registry: handles,
                slot_drills: None,
                next_handle_seq,
                stack_items: &stack_snapshot,
                handoff_labels,
                local_identities: &local_ids,
                author_names: &author_names,
                identity_resolver: Some(&id_resolver),
                known_contact_addrs: &known_contact_addrs,
                intro_statuses,
                relation_counts: &rel_counts,
                scope_rollups: None,
                shallow_drilldown: false,
                is_tos_slot: false,
                inspected_slot_index: None,
                subverse_ns: subverse_module_ns.as_deref(),
                known_items: Some(&computed.known_items),
                handle_prefix: Some(format!("w:{weave_id}:hdr:{}:", rec.id)),
                summary_only_docs: cfg!(target_os = "android"),
            };
            WeaveItem {
                id: rec.id.clone(),
                content: builder.build_tree(&rec.item, true),
            }
        });

        let items: Vec<WeaveItem> = computed
            .slice_records
            .iter()
            .map(|rec| {
                let mut builder = ArenaBuilder {
                    db_path,
                    nodes: Vec::new(),
                    handle_registry: handles,
                    slot_drills: None,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
                    handoff_labels,
                    local_identities: &local_ids,
                    author_names: &author_names,
                    identity_resolver: Some(&id_resolver),
                    known_contact_addrs: &known_contact_addrs,
                    intro_statuses,
                    relation_counts: &rel_counts,
                    scope_rollups: Some(&computed.rollups),
                    shallow_drilldown: false,
                    is_tos_slot: false,
                    inspected_slot_index: None,
                    subverse_ns: subverse_module_ns.as_deref(),
                    known_items: Some(&computed.known_items),
                    handle_prefix: Some(format!("w:{weave_id}:{}:", rec.id)),
                    summary_only_docs: cfg!(target_os = "android"),
                };
                WeaveItem {
                    id: rec.id.clone(),
                    content: builder.build_tree(&rec.item, true),
                }
            })
            .collect();

        let slice_raw_items: Vec<Item> = computed
            .slice_records
            .iter()
            .map(|r| r.item.clone())
            .collect();
        let (supports_table, table_columns, collection_tree) =
            if computed.active_mode == CollectionMode::List {
                let (sup_tbl, tbl_cols) =
                    ArenaBuilder::inspect_scope_table_columns(&slice_raw_items);
                (sup_tbl, tbl_cols, None)
            } else {
                let mut builder = ArenaBuilder {
                    db_path,
                    nodes: Vec::new(),
                    handle_registry: handles,
                    slot_drills: None,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
                    handoff_labels,
                    local_identities: &local_ids,
                    author_names: &author_names,
                    identity_resolver: Some(&id_resolver),
                    known_contact_addrs: &known_contact_addrs,
                    intro_statuses,
                    relation_counts: &rel_counts,
                    scope_rollups: Some(&computed.rollups),
                    shallow_drilldown: false,
                    is_tos_slot: false,
                    inspected_slot_index: None,
                    subverse_ns: subverse_module_ns.as_deref(),
                    known_items: Some(&computed.known_items),
                    handle_prefix: Some(format!("w:{weave_id}:col:")),
                    summary_only_docs: cfg!(target_os = "android"),
                };
                builder.build_scope_collection_tree(&slice_raw_items, computed.active_mode)
            };

        WeaveScopeView {
            weave_id,
            focus_id: computed.effective_focus_id,
            breadcrumbs: computed.breadcrumbs,
            focused_header,
            branch_on_input: computed.branch_on_input,
            active_mode: computed.active_mode,
            supports_table,
            table_columns,
            items,
            collection_tree,
        }
    }

    /// Sets the active right-pane `part_of` zoom cursor (`None` = weave root) for `weave_id`.
    pub fn set_weave_focus(&self, weave_id: String, focus_id: Option<String>) {
        let next_focus = focus_id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let changed = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                if w.focus_id != next_focus {
                    w.focus_id = next_focus;
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };
        if changed {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
        }
    }

    /// Pops `focus_id` one level up to its parent `part_of` scope (or `None` root).
    /// Returns `true` if `focus_id` changed.
    pub fn pop_weave_focus(&self, weave_id: String) -> bool {
        let popped = {
            let mut guard = self.inner.lock().unwrap();
            let Some(w) = guard.weaves.get_mut(&weave_id) else {
                return false;
            };
            let Some(ref cur_fid) = w.focus_id else {
                return false;
            };
            let parent = w
                .items
                .iter()
                .rev()
                .find(|r| {
                    r.id == *cur_fid || extract_weave_item_meta(&r.id, &r.item).matches_id(cur_fid)
                })
                .and_then(|r| extract_weave_item_meta(&r.id, &r.item).parent_id)
                .filter(|pid| {
                    w.items.iter().any(|r| {
                        r.id == *pid || extract_weave_item_meta(&r.id, &r.item).matches_id(pid)
                    })
                });
            w.focus_id = parent;
            true
        };
        if popped {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
        }
        popped
    }

    /// Sets the display projection mode (`List | Grid | Table`) for the active scope of `weave_id`.
    pub fn set_weave_scope_mode(&self, weave_id: String, mode: CollectionMode) {
        let updated = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                let scope_key = w.focus_id.clone().unwrap_or_default();
                w.scope_modes.insert(scope_key, mode);
                true
            } else {
                false
            }
        };
        if updated {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
        }
    }

    /// Returns the horizontal Stack Strip ordered ToS-first (`index = 0` on the left).
    pub fn stack_strip(&self) -> Vec<StackPill> {
        let guard = self.inner.lock().unwrap();
        stack_to_vec(&guard.env)
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                mapper::summarize_stack_item(&self.db_path, idx as u32, item, &guard.handoff_labels)
            })
            .collect()
    }

    /// Projects stack slot `index` into a semantic `UiTree` for the expandable Stack Detail Canvas.
    pub fn inspect_slot(&self, index: u32) -> Option<UiTree> {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let id_resolver = IdentityResolver::from_session(
            &raw_id_graph,
            &guard,
            Some(&guard.active_root_address),
        );
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();
        let target = stack_snapshot.get(index as usize)?.clone();
        let SessionInner {
            ref mut handles,
            ref mut slot_drills,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            db_path: &self.db_path,
            nodes: Vec::new(),
            handle_registry: handles,
            slot_drills: Some(slot_drills),
            next_handle_seq,
            stack_items: &stack_snapshot,
            handoff_labels,
            local_identities: &local_ids,
            author_names: &author_names,
            identity_resolver: Some(&id_resolver),
            known_contact_addrs: &known_contact_addrs,
            intro_statuses,
            relation_counts: &rel_counts,
            scope_rollups: None,
            shallow_drilldown: true,
            is_tos_slot: index == 0,
            inspected_slot_index: Some(index as usize),
            subverse_ns: subverse_module_ns.as_deref(),
            known_items: None,
            handle_prefix: None,
            summary_only_docs: false,
        };
        Some(builder.build_tree(&target, true))
    }

    /// Inspects any handle (`h_...`) or canonical `GraphStore` id (`doc_...`, `aud_...`, `msg_...`),
    /// unwrapping `Message.content` when pointing at an embedded `Document` or matching inner item id.
    pub fn inspect_item_by_handle_or_id(&self, handle_or_id: String) -> Option<UiTree> {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let id_resolver = IdentityResolver::from_session(
            &raw_id_graph,
            &guard,
            Some(&guard.active_root_address),
        );
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();

        let base_key = handle_or_id.split('#').next().unwrap_or(&handle_or_id);
        let raw = lookup_live_weave_item(&guard, &handle_or_id)
            .or_else(|| {
                (base_key != handle_or_id)
                    .then(|| lookup_live_weave_item(&guard, base_key))
                    .flatten()
            })
            .or_else(|| {
                guard
                    .handles
                    .get(&handle_or_id)
                    .or_else(|| {
                        (base_key != handle_or_id)
                            .then(|| guard.handles.get(base_key))
                            .flatten()
                    })
                    .map(|h_item| {
                        let cid = mapper::canonical_target_id_for_item(h_item)
                            .or_else(|| extract_weave_item_meta("", h_item).replace_id);
                        cid.and_then(|id| lookup_live_weave_item(&guard, &id))
                            .unwrap_or_else(|| h_item.clone())
                    })
            })
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &handle_or_id))
            .or_else(|| {
                (base_key != handle_or_id)
                    .then(|| mapper::lookup_item_in_store(&self.db_path, base_key))
                    .flatten()
            })?;

        let target = if let Some(entries) = extract_assoc_entries(&raw) {
            let outer_type = entries
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default()
                .to_lowercase();
            let outer_id = entries.get("id").and_then(item_as_str).unwrap_or_default();
            if matches!(outer_type.as_str(), "message" | "chatmessage") {
                if let Some(content) = entries
                    .get("content")
                    .or_else(|| entries.get("payload"))
                    .or_else(|| entries.get("text"))
                {
                    if let Some(inner_entries) = extract_assoc_entries(content) {
                        let inner_type = inner_entries
                            .get("type")
                            .and_then(item_as_str)
                            .unwrap_or_default()
                            .to_lowercase();
                        let inner_matches =
                            mapper::canonical_target_id_for_entries(&inner_entries)
                                .is_some_and(|cid| cid == handle_or_id || cid == base_key);
                        if matches!(
                            inner_type.as_str(),
                            "document" | "documentsummary" | "article" | "blogpost"
                        ) || (inner_matches && outer_id != handle_or_id)
                        {
                            content.clone()
                        } else {
                            raw
                        }
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            } else {
                raw
            }
        } else {
            raw
        };

        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            db_path: &self.db_path,
            nodes: Vec::new(),
            handle_registry: handles,
            slot_drills: None,
            next_handle_seq,
            stack_items: &stack_snapshot,
            handoff_labels,
            local_identities: &local_ids,
            author_names: &author_names,
            identity_resolver: Some(&id_resolver),
            known_contact_addrs: &known_contact_addrs,
            intro_statuses,
            relation_counts: &rel_counts,
            scope_rollups: None,
            shallow_drilldown: false,
            is_tos_slot: false,
            inspected_slot_index: None,
            subverse_ns: subverse_module_ns.as_deref(),
            known_items: None,
            handle_prefix: Some(format!("insp:{base_key}:")),
            summary_only_docs: false,
        };
        Some(builder.build_tree(&target, true))
    }

    /// Formats a Stack slot as a Markdown `![caption](subverse:<id>)` embed or
    /// `[title](subverse:<id>)` citation snippet for the Markdown Document Composer.
    pub fn stack_slot_markdown_snippet(&self, index: u32) -> Option<String> {
        let guard = self.inner.lock().unwrap();
        let stack_vec = stack_to_vec(&guard.env);
        let item = stack_vec.get(index as usize)?;
        let entries = extract_assoc_entries(item)?;
        let id = mapper::canonical_target_id_for_entries(&entries)
            .or_else(|| {
                entries
                    .get("doc_stream_id")
                    .or_else(|| entries.get("blob_stream_id"))
                    .or_else(|| entries.get("stream_id"))
                    .and_then(mapper::resolve_stream_id_field)
            })
            .filter(|s| !s.trim().is_empty())?;
        let type_name = entries
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_else(|| "Item".to_string());
        let raw_label = entries
            .get("title")
            .or_else(|| entries.get("caption"))
            .or_else(|| entries.get("alt"))
            .or_else(|| entries.get("name"))
            .or_else(|| entries.get("file_name"))
            .or_else(|| entries.get("summary"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| type_name.clone());
        let clean_label: String = raw_label
            .chars()
            .filter(|&c| c != '[' && c != ']' && c != '\n' && c != '\r')
            .collect();
        let label = if clean_label.trim().is_empty() {
            "item"
        } else {
            clean_label.trim()
        };
        let lower = type_name.to_lowercase();
        if matches!(lower.as_str(), "image" | "photo" | "audio" | "voicenote" | "voice") {
            Some(format!("![{label}](subverse:{id})"))
        } else {
            Some(format!("[{label}](subverse:{id})"))
        }
    }

    /// Renders a transient Markdown document draft (`UiTree`) for the composer's live split preview,
    /// resolving any referenced `subverse:<id>` media/citations from the current Stack or GraphStore.
    pub fn preview_markdown_draft(
        &self,
        title: String,
        summary: String,
        markdown_body: String,
    ) -> UiTree {
        let (db_names, rel_counts) = self.cached_db_relations();
        let raw_id_graph = self.cached_identity_link_graph();
        let keys = self.keys_snapshot();
        let (media_refs, citation_refs) =
            markdown_doc::extract_subverse_refs_from_markdown(&markdown_body);

        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names((*db_names).clone(), &guard);
        let id_resolver = IdentityResolver::from_session(
            &raw_id_graph,
            &guard,
            Some(&guard.active_root_address),
        );
        let known_contact_addrs: HashSet<String> = guard.contacts.keys().cloned().collect();
        let author_id = keys.root_address.clone();
        let author_label = if !guard.public_identity.display_name.trim().is_empty()
            && guard.public_identity.display_name != guard.device_name
        {
            guard.public_identity.display_name.clone()
        } else if !author_id.is_empty() {
            author_id.clone()
        } else {
            "You".to_string()
        };

        let resolve_ref = |target_ref: &str| -> Option<Item> {
            let matches = |it: &Item| -> bool {
                let Some(e) = extract_assoc_entries(it) else {
                    return false;
                };
                let id_ok = e
                    .get("id")
                    .or_else(|| e.get("doc_id"))
                    .or_else(|| e.get("audio_id"))
                    .and_then(item_as_str)
                    .is_some_and(|s| s == target_ref);
                let sid_ok = e
                    .get("blob_stream_id")
                    .or_else(|| e.get("doc_stream_id"))
                    .or_else(|| e.get("stream_id"))
                    .and_then(mapper::resolve_stream_id_field)
                    .is_some_and(|s| s == target_ref);
                id_ok || sid_ok
            };
            stack_snapshot
                .iter()
                .find(|it| matches(it))
                .cloned()
                .or_else(|| guard.handles.values().find(|it| matches(it)).cloned())
                .or_else(|| mapper::lookup_item_in_store(&self.db_path, target_ref))
        };

        let mut attachments = Vec::new();
        let mut hero_image = None;
        for r in &media_refs {
            if let Some(it) = resolve_ref(r) {
                if hero_image.is_none()
                    && extract_assoc_entries(&it)
                        .and_then(|e| e.get("type").and_then(item_as_str))
                        .is_some_and(|t| {
                            t.eq_ignore_ascii_case("image") || t.eq_ignore_ascii_case("photo")
                        })
                {
                    hero_image = Some(it.clone());
                }
                attachments.push(it);
            }
        }
        let mut citations = Vec::new();
        for c in &citation_refs {
            if let Some(it) = resolve_ref(c) {
                if let Ok(ref_item) = build_item_ref_from_item(&it, &author_id) {
                    citations.push(ref_item);
                }
            }
        }

        let clean_title = if title.trim().is_empty() {
            "Untitled Document".to_string()
        } else {
            title.trim().to_string()
        };
        let auto_summary = if summary.trim().is_empty() {
            markdown_doc::summarize_markdown_excerpt(&markdown_body, 180)
        } else {
            summary.trim().to_string()
        };
        let read_mins = markdown_doc::estimate_reading_time_mins(&markdown_body) as i64;
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("Document")),
            (fit!("id"), fit!("draft_preview")),
            (fit!("title"), clean_title.fit()),
            (fit!("summary"), auto_summary.fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("body"), markdown_body.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("published_at"), Item::Int(now_epoch_ms())),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("attachments"), List::derive_iter(attachments).fit()),
            (fit!("citations"), List::derive_iter(citations).fit()),
        ];
        if let Some(hero) = hero_image {
            pairs.push((fit!("hero_image"), hero));
        }
        let draft_item: Item = assoc::Association::derive_iter(pairs).fit();

        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            db_path: &self.db_path,
            nodes: Vec::new(),
            handle_registry: handles,
            slot_drills: None,
            next_handle_seq,
            stack_items: &stack_snapshot,
            handoff_labels,
            local_identities: &local_ids,
            author_names: &author_names,
            identity_resolver: Some(&id_resolver),
            known_contact_addrs: &known_contact_addrs,
            intro_statuses,
            relation_counts: &rel_counts,
            scope_rollups: None,
            shallow_drilldown: false,
            is_tos_slot: false,
            inspected_slot_index: None,
            subverse_ns: subverse_module_ns.as_deref(),
            known_items: None,
            handle_prefix: None,
            summary_only_docs: false,
        };
        builder.build_tree(&draft_item, false)
    }

    pub fn suggested_words(&self, weave_id: String) -> Vec<SuggestedWord> {
        self.suggest_words_for_draft(weave_id, String::new()).words
    }

    pub fn suggest_words_for_draft(
        &self,
        weave_id: String,
        draft_before_cursor: String,
    ) -> WordSuggestionsResult {
        let (overlay, subverse_ns, mru_words, schema_registry) = {
            let guard = self.inner.lock().unwrap();
            (
                build_weave_overlay_env(&self.db_path, &guard, &weave_id),
                guard.subverse_module_ns.clone(),
                guard.mru_words.clone(),
                guard.schema_registry.clone(),
            )
        };
        let active_quots = overlay.active_suggest_quotations;
        let boost_fn = |proj: &[word_help::ProjectedSlot]| {
            eval_suggest_boosts(&schema_registry, &active_quots, proj, &mru_words, &weave_id)
        };
        let ctx = word_help::SuggestContext {
            subverse_ns: subverse_ns.as_deref(),
            local_modules: Some(&overlay.local_modules),
            peer_modules: Some(&overlay.peer_modules),
            dynamic_boost_fn: Some(&boost_fn),
        };
        word_help::suggest_words_for_draft_with_context(
            &overlay.env,
            &weave_id,
            &draft_before_cursor,
            &ctx,
            &mru_words,
        )
    }

    pub fn complete_kcats_token(
        &self,
        weave_id: String,
        prefix: String,
        draft_before_cursor: String,
    ) -> Vec<WordCompletion> {
        let (overlay, subverse_ns, mru_words, schema_registry) = {
            let guard = self.inner.lock().unwrap();
            (
                build_weave_overlay_env(&self.db_path, &guard, &weave_id),
                guard.subverse_module_ns.clone(),
                guard.mru_words.clone(),
                guard.schema_registry.clone(),
            )
        };
        let active_quots = overlay.active_suggest_quotations;
        let boost_fn = |proj: &[word_help::ProjectedSlot]| {
            eval_suggest_boosts(&schema_registry, &active_quots, proj, &mru_words, &weave_id)
        };
        let ctx = word_help::SuggestContext {
            subverse_ns: subverse_ns.as_deref(),
            local_modules: Some(&overlay.local_modules),
            peer_modules: Some(&overlay.peer_modules),
            dynamic_boost_fn: Some(&boost_fn),
        };
        word_help::complete_token_with_context(
            &overlay.env,
            &prefix,
            &draft_before_cursor,
            &weave_id,
            &ctx,
            &mru_words,
        )
    }

    pub fn command_history(&self) -> Vec<HistoryEntry> {
        self.inner.lock().unwrap().history.clone()
    }

    pub fn inspect_weave_program(&self, weave_id: String) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .weaves
            .get(&weave_id)
            .and_then(|w| w.program_source.clone())
    }

    pub fn eval_kcats(&self, weave_id: String, code: String) -> EvalOutcome {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            };
        }

        let _eval_guard = self.eval_lock.lock().unwrap();
        let active_writer = self.keys_snapshot();
        let active_writer_opt = active_writer
            .provisioned
            .then(|| active_writer.root_address.clone());
        let (overlay, self_weak, prev_running, prev_top_err) = {
            let guard = self.inner.lock().unwrap();
            let pr: Vec<(String, bool)> = guard
                .weaves
                .iter()
                .map(|(id, w)| (id.clone(), w.summary.is_running))
                .collect();
            let p_err = guard
                .env
                .stack
                .front()
                .filter(|it| matches!(it, Item::Error(_)))
                .cloned();
            (
                build_weave_overlay_env(&self.db_path, &guard, &weave_id),
                guard.self_ref.clone(),
                pr,
                p_err,
            )
        };
        let mut env_val = overlay.env;
        let overlay_namespaces = overlay.overlay_namespaces;
        let pre_overlay_dict = overlay.pre_overlay_dict;
        let overlay_words_ptr = overlay.overlay_words_ptr;
        let overlay_modules_len = overlay.overlay_modules_len;
        let program_with_handler = format!("{trimmed} handle");
        let parse_res = serialize::parse_input(&mut env_val, program_with_handler);

        let mut tutorial_forwarded_input: Option<Item> = None;

        let (outcome, peer_assoc_out, msg_writes, updated_weaves) = match parse_res {
            Ok(_) => {
                env_val = eval_with_scoped_db_and_writer(
                    &self.db_path,
                    active_writer_opt,
                    env_val,
                );

                // Unwrap top-of-stack Subverse axiom errors cleanly while preserving restored inputs
                let mut unwrapped_subverse_err: Option<String> = None;
                if let Some(Item::Error(err)) = env_val.stack.front().cloned() {
                    let is_new_err = prev_top_err.as_ref() != env_val.stack.front();
                    let is_subverse = err
                        .data
                        .get(&fit!("asked"))
                        .and_then(|v| match v {
                            Item::List(l) => l.front().and_then(item_as_str),
                            _ => None,
                        })
                        .is_some_and(|s| s == "subverse");
                    if is_subverse {
                        let reason = err
                            .data
                            .get(&fit!("reason"))
                            .and_then(item_as_str)
                            .unwrap_or_else(|| format_kcats_error_summary(&err));
                        env_val.stack.pop_front();
                        unwrapped_subverse_err = Some(reason);
                    } else if is_new_err && weave_id == "weave_kcats_tutorial" {
                        let trace_words: Vec<String> = match err.data.get(&fit!("trace")) {
                            Some(Item::List(l)) => l.iter().map(|v| v.emit()).collect(),
                            Some(other) => vec![other.emit()],
                            None => Vec::new(),
                        };
                        let unwound_words: Vec<String> = match err.data.get(&fit!("unwound")) {
                            Some(Item::List(l)) => l.iter().map(|v| v.emit()).collect(),
                            Some(other) => vec![other.emit()],
                            None => Vec::new(),
                        };
                        let reason = err
                            .reason()
                            .and_then(item_as_str)
                            .or_else(|| err.data.get(&fit!("reason")).and_then(item_as_str))
                            .unwrap_or_else(|| "Execution error".to_string());
                        let is_empty_check_answer = reason == "not enough items on stack"
                            && (trace_words.iter().any(|w| w == "check-answer")
                                || trimmed == "check-answer");
                        let unwound_check_answer =
                            unwound_words.iter().any(|w| w == "check-answer");
                        if is_empty_check_answer {
                            env_val.stack.pop_front();
                            tutorial_forwarded_input = Some(
                                assoc::Association::derive_iter([(
                                    fit!("cmd"),
                                    "empty-check".to_string().fit(),
                                )])
                                .fit(),
                            );
                        } else if unwound_check_answer {
                            env_val.stack.pop_front();
                            let trace_str = trace_words.first().cloned().unwrap_or_default();
                            let actual_word = if reason == "word is not defined" {
                                err.data
                                    .get(&fit!("actual"))
                                    .map(|v| v.emit())
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            let full_reason = if !actual_word.is_empty() {
                                format!("{reason}: {actual_word}")
                            } else {
                                reason
                            };
                            tutorial_forwarded_input = Some(
                                assoc::Association::derive_iter([
                                    (fit!("cmd"), "check-error".to_string().fit()),
                                    (fit!("code"), trimmed.to_string().fit()),
                                    (fit!("reason"), full_reason.fit()),
                                    (fit!("trace"), trace_str.fit()),
                                ])
                                .fit(),
                            );
                        }
                    }
                }

                let recognized_words = if unwrapped_subverse_err.is_none()
                    && !matches!(env_val.stack.front(), Some(Item::Error(_)))
                {
                    word_help::extract_recognized_words(&env_val, trimmed)
                } else {
                    Vec::new()
                };
                strip_weave_overlay(
                    &mut env_val,
                    &overlay_namespaces,
                    pre_overlay_dict,
                    overlay_words_ptr,
                    overlay_modules_len,
                );

                let mut guard = self.inner.lock().unwrap();
                guard.env = env_val;
                for canonical in recognized_words {
                    if let Some(pos) = guard.mru_words.iter().position(|x| x == &canonical) {
                        guard.mru_words.remove(pos);
                    }
                    guard.mru_words.insert(0, canonical);
                }
                guard.mru_words.truncate(32);
                guard.history.push(HistoryEntry {
                    action_label: "Eval".to_string(),
                    kcats_source: trimmed.to_string(),
                });
                if guard.history.len() > 256 {
                    let excess = guard.history.len() - 256;
                    guard.history.drain(..excess);
                }

                let cat_defaults_snap = guard.category_defaults.clone();
                let mut status_changed_weaves = Vec::new();
                for (wid, was_running) in prev_running {
                    if let Some(w) = guard.weaves.get_mut(&wid) {
                        sync_weave_notify_summary(w, &cat_defaults_snap);
                        if w.summary.is_running != was_running {
                            status_changed_weaves.push(wid);
                        }
                    }
                }

                if let Some(job_err) = unwrapped_subverse_err {
                    let depth = guard.env.stack.len() as u32;
                    let peer_assoc = guard.peer_assoc.clone();
                    (
                        EvalOutcome {
                            ok: false,
                            error_message: Some(job_err),
                            stack_depth: depth,
                        },
                        peer_assoc,
                        Vec::new(),
                        status_changed_weaves,
                    )
                } else {
                    // Drain any items sent into weave local-input Handoff pipes via `📮`!
                    let (mut touched, writes, blocked_errs) =
                        drain_weave_receivers(&self.db_path, &mut guard);
                    for wid in status_changed_weaves {
                        if !touched.contains(&wid) {
                            touched.push(wid);
                        }
                    }
                    let err_msg = blocked_errs.into_iter().next().or_else(|| {
                        if prev_top_err.as_ref() == guard.env.stack.front() {
                            return None;
                        }
                        match guard.env.stack.front() {
                            Some(Item::Error(e)) => Some(format_kcats_error_summary(e)),
                            _ => None,
                        }
                    });
                    let depth = guard.env.stack.len() as u32;
                    let peer_assoc = guard.peer_assoc.clone();
                    (
                        EvalOutcome {
                            ok: err_msg.is_none(),
                            error_message: err_msg,
                            stack_depth: depth,
                        },
                        peer_assoc,
                        writes,
                        touched,
                    )
                }
            }
            Err(e) => {
                strip_weave_overlay(
                    &mut env_val,
                    &overlay_namespaces,
                    pre_overlay_dict,
                    overlay_words_ptr,
                    overlay_modules_len,
                );
                let depth = env_val.stack.len() as u32;
                let mut guard = self.inner.lock().unwrap();
                guard.env = env_val;
                let peer_assoc = guard.peer_assoc.clone();
                let parse_reason = e
                    .reason()
                    .and_then(item_as_str)
                    .or_else(|| e.data.get(&fit!("reason")).and_then(item_as_str))
                    .unwrap_or_else(|| format_kcats_error_summary(&e));
                if weave_id == "weave_kcats_tutorial" && trimmed.contains("check-answer") {
                    tutorial_forwarded_input = Some(
                        assoc::Association::derive_iter([
                            (fit!("cmd"), "check-error".to_string().fit()),
                            (fit!("code"), trimmed.to_string().fit()),
                            (fit!("reason"), parse_reason.fit()),
                            (fit!("trace"), String::new().fit()),
                        ])
                        .fit(),
                    );
                    (
                        EvalOutcome {
                            ok: true,
                            error_message: None,
                            stack_depth: depth,
                        },
                        peer_assoc,
                        Vec::new(),
                        Vec::new(),
                    )
                } else {
                    (
                        EvalOutcome {
                            ok: false,
                            error_message: Some(parse_reason),
                            stack_depth: depth,
                        },
                        peer_assoc,
                        Vec::new(),
                        Vec::new(),
                    )
                }
            }
        };

        if let Some(tut_payload) = tutorial_forwarded_input {
            let tx_opt = {
                let guard = self.inner.lock().unwrap();
                guard
                    .weaves
                    .get("weave_kcats_tutorial")
                    .and_then(|w| w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()))
            };
            if let Some(tx) = tx_opt {
                let _ = tx.send(wrap_weave_input_envelope("module", tut_payload));
            }
        }

        if !msg_writes.is_empty() {
            let publish_root = self.keys_snapshot();
            if publish_root.provisioned {
                let _ = self.ensure_persona_root_published(&publish_root.root_address);
            }
        }
        flush_pending_writes_sync(&peer_assoc_out, msg_writes);
        if let Some(weak_node) = self_weak.and_then(|w| w.upgrade()) {
            spawn_unwatched_contact_profiles(&weak_node);
        }

        self.host.on_event(NodeEvent::StackChanged {
            depth: outcome.stack_depth,
        });
        for wid in updated_weaves {
            self.host
                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        outcome
    }

    pub fn send_to_weave(&self, weave_id: String, text: String) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        let active_keys = self.keys_snapshot();
        if active_keys.provisioned {
            let needs_pub = {
                let g = self.inner.lock().unwrap();
                g.weaves
                    .get(&weave_id)
                    .is_some_and(|w| {
                        is_weave_writable_by(w, &g.active_root_address)
                            && w.kind != WeaveKind::Custom
                            && w.kind != WeaveKind::Workspace
                    })
            };
            if needs_pub && self.ensure_persona_root_published(&active_keys.root_address).is_err() {
                return;
            }
        }
        let wire_item: Item = clean.to_string().fit();
        enum Delivery {
            DirectToCustomWeave(flume::Sender<Item>, Item),
            StreamPublish(Item, StreamWriteCap, Item),
            LocalOnly,
            Rejected,
        }
        let delivery = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let Some(w) = guard.weaves.get(&weave_id) else {
                return;
            };
            if !w.summary.has_local_input || !is_weave_writable_by(w, &guard.active_root_address) {
                Delivery::Rejected
            } else if w.kind == WeaveKind::Custom {
                if let Some(tx) = w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()) {
                    let scoped = attach_part_of_if_assoc(wire_item, w.focus_id.as_deref());
                    let item_to_send = if w.wrap_local_input {
                        wrap_weave_input_envelope("text", scoped)
                    } else {
                        scoped
                    };
                    Delivery::DirectToCustomWeave(tx, item_to_send)
                } else {
                    Delivery::Rejected
                }
            } else if let Some((out_cap, msg_item)) =
                append_outbound_item_to_weave(&self.db_path, &mut guard, &weave_id, wire_item)
            {
                Delivery::StreamPublish(peer_assoc, out_cap, msg_item)
            } else {
                Delivery::LocalOnly
            }
        };

        match delivery {
            Delivery::Rejected => {}
            Delivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            Delivery::StreamPublish(peer_assoc, out_cap, msg_item) => {
                let active_r = self.keys_snapshot().root_address;
                let bundled = bundle_pim_substream_if_needed(
                    &peer_assoc,
                    &self.db_path,
                    (!active_r.is_empty()).then_some(active_r.as_str()),
                    msg_item,
                );
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, with_relation_edges(bundled))]);
                self.host
                    .on_event(NodeEvent::WeaveUpdated { weave_id });
            }
            Delivery::LocalOnly => {
                self.host
                    .on_event(NodeEvent::WeaveUpdated { weave_id });
            }
        }
    }

    /// Sends stack slot `slot_idx` into `weave_id` (used when dragging a stack pill into a weave).
    /// Rejects read-only weaves and non-stream pipes; serializes `StreamIn`/`StreamOut` capabilities for P2P sync!
    pub fn send_stack_slot_to_weave(&self, slot_idx: u32, weave_id: String) -> EvalOutcome {
        let active_keys = self.keys_snapshot();
        if active_keys.provisioned {
            let needs_pub = {
                let g = self.inner.lock().unwrap();
                g.weaves
                    .get(&weave_id)
                    .is_some_and(|w| {
                        is_weave_writable_by(w, &g.active_root_address)
                            && w.kind != WeaveKind::Custom
                            && w.kind != WeaveKind::Workspace
                    })
            };
            if needs_pub {
                if let Err(msg) = self.ensure_persona_root_published(&active_keys.root_address) {
                    let d = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            }
        }
        enum SlotDelivery {
            None,
            DirectToCustomWeave(flume::Sender<Item>, Item),
            StreamPublish(Item, StreamWriteCap, Item),
            LocalOnly,
        }

        let mut delivery = SlotDelivery::None;
        let (depth, ok, error_message) = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let write_err = ensure_weave_writable_by_active(&guard, &guard.active_root_address, &weave_id);
            let accepts_input = guard
                .weaves
                .get(&weave_id)
                .map(|w| w.summary.has_local_input)
                .unwrap_or(false);
            if let Err(msg) = write_err {
                (guard.env.stack.len() as u32, false, Some(msg))
            } else if !accepts_input {
                (
                    guard.env.stack.len() as u32,
                    false,
                    Some("This weave does not accept local input.".to_string()),
                )
            } else {
                let idx = slot_idx as usize;
                let mut vec = stack_to_vec(&guard.env);
                if idx >= vec.len() {
                    (
                        vec.len() as u32,
                        false,
                        Some("Invalid stack slot.".to_string()),
                    )
                } else {
                    let active_root = guard.active_root_address.clone();
                    match serialize_for_conversation(&self.db_path, Some(&active_root), vec[idx].clone()) {
                        Ok(wire_item) => {
                            let custom_info = guard
                                .weaves
                                .get(&weave_id)
                                .filter(|w| w.kind == WeaveKind::Custom)
                                .map(|w| {
                                    (
                                        w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()),
                                        w.wrap_local_input,
                                        w.focus_id.clone(),
                                    )
                                });
                            if matches!(custom_info, Some((_, false, _)))
                                && !axiom::is_truthy(&wire_item)
                            {
                                (
                                    vec.len() as u32,
                                    false,
                                    Some(
                                        "Empty value (🔳 / \"\") cannot be sent to a non-wrapped weave (it would close its input pipe)."
                                            .to_string(),
                                    ),
                                )
                            } else {
                                vec.remove(idx);
                                set_stack_from_vec(&mut guard.env, vec);
                                if let Some((Some(tx), wrap_input, fid_opt)) = custom_info {
                                    let scoped =
                                        attach_part_of_if_assoc(wire_item, fid_opt.as_deref());
                                    let item_to_send = if wrap_input {
                                        wrap_weave_input_envelope("stack", scoped)
                                    } else {
                                        scoped
                                    };
                                    delivery = SlotDelivery::DirectToCustomWeave(tx, item_to_send);
                                } else if custom_info.is_none() {
                                    if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                        &self.db_path,
                                        &mut guard,
                                        &weave_id,
                                        wire_item,
                                    ) {
                                        delivery =
                                            SlotDelivery::StreamPublish(peer_assoc, out_cap, msg_item);
                                    } else {
                                        delivery = SlotDelivery::LocalOnly;
                                    }
                                } else {
                                    delivery = SlotDelivery::LocalOnly;
                                }
                                guard.history.push(HistoryEntry {
                                    action_label: format!(
                                        "Sent stack item #{slot_idx} to {weave_id}"
                                    ),
                                    kcats_source: format!("\"{weave_id}\" weave-pipe 🔀 📮 •🗑️"),
                                });
                                (guard.env.stack.len() as u32, true, None)
                            }
                        }
                        Err(msg) => (vec.len() as u32, false, Some(msg)),
                    }
                }
            }
        };

        match delivery {
            SlotDelivery::None => {}
            SlotDelivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            SlotDelivery::StreamPublish(peer_assoc, out_cap, msg_item) => {
                let active_r = self.keys_snapshot().root_address;
                let bundled = bundle_pim_substream_if_needed(
                    &peer_assoc,
                    &self.db_path,
                    (!active_r.is_empty()).then_some(active_r.as_str()),
                    msg_item,
                );
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, with_relation_edges(bundled))]);
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
            }
            SlotDelivery::LocalOnly => {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
            }
        }

        if ok {
            self.host.on_event(NodeEvent::StackChanged { depth });
        }
        EvalOutcome {
            ok,
            error_message,
            stack_depth: depth,
        }
    }

    pub fn push_weave_pipe(&self, weave_id: String) {
        let mut guard = self.inner.lock().unwrap();
        let Some(pipe) = guard
            .weaves
            .get(&weave_id)
            .filter(|w| w.summary.has_local_input && is_weave_writable_by(w, &guard.active_root_address))
            .and_then(|w| w.local_input_pipe.clone())
        else {
            return;
        };

        guard.env.stack.push_front(Item::Handoff(Box::new(pipe)));
        guard.history.push(HistoryEntry {
            action_label: format!("Pushed {weave_id} local-input Pipe"),
            kcats_source: format!("\"{weave_id}\" weave-pipe"),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    /// Pure `kcats` manual selection: tapping `+` on an item pushes that single `Item` solo onto `ToS`.
    pub fn tap_item_handle(&self, handle: String) {
        let slot_drill_job = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(item) = guard.handles.get(&handle).cloned() {
                guard.env.stack.push_front(item);
                guard.history.push(HistoryEntry {
                    action_label: "Pushed item onto ToS".to_string(),
                    kcats_source: handle,
                });
                let depth = guard.env.stack.len() as u32;
                drop(guard);
                self.host.on_event(NodeEvent::StackChanged { depth });
                return;
            }
            if let Some((slot_idx, drill_expr)) = guard.slot_drills.get(&handle).cloned() {
                let slot_item = guard.env.stack.get(slot_idx).cloned();
                let dict = guard.env.dictionary.clone();
                slot_item.map(|it| (slot_idx, drill_expr, it, dict))
            } else {
                None
            }
        };

        let Some((slot_idx, drill_expr, slot_item, dict)) = slot_drill_job else {
            return;
        };

        let mut temp_env = Environment::default();
        temp_env.dictionary = dict;
        temp_env.stack.push_front(slot_item);
        if serialize::parse_input(&mut temp_env, drill_expr.clone()).is_err() {
            return;
        }
        temp_env = eval_with_scoped_db(&self.db_path, temp_env);
        let extracted = if temp_env.stack.len() >= 2 {
            temp_env.stack.front().cloned()
        } else {
            None
        };
        let Some(item) = extracted.filter(|it| !matches!(it, Item::Error(_))) else {
            return;
        };

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            guard.env.stack.push_front(item);
            guard.history.push(HistoryEntry {
                action_label: format!("Drilled slot #{slot_idx}"),
                kcats_source: drill_expr,
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn drop_slot(&self, index: u32) {
        let mut guard = self.inner.lock().unwrap();
        let idx = index as usize;
        let mut vec = stack_to_vec(&guard.env);
        if idx < vec.len() {
            vec.remove(idx);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: format!("Dropped slot #{index}"),
                kcats_source: if idx == 0 {
                    "🗑️".to_string()
                } else {
                    "•🗑️".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn reorder_stack(&self, from_idx: u32, to_idx: u32) {
        let mut guard = self.inner.lock().unwrap();
        let f = from_idx as usize;
        let t = to_idx as usize;
        let mut vec = stack_to_vec(&guard.env);
        if f < vec.len() && t <= vec.len() && f != t {
            let item = vec.remove(f);
            let insert_at = t.min(vec.len());
            vec.insert(insert_at, item);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: "Reordered stack".to_string(),
                kcats_source: if (f == 0 && t == 1) || (f == 1 && t == 0) {
                    "🔀".to_string()
                } else {
                    ";; stack reorder".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn put_into(&self, value_idx: u32, container_idx: u32) -> EvalOutcome {
        let (prep_outcome, pre_stack_opt) = {
            let mut guard = self.inner.lock().unwrap();
            let v_i = value_idx as usize;
            let c_i = container_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            let depth = vec.len() as u32;
            if v_i >= vec.len() || c_i >= vec.len() || v_i == c_i {
                (Err("Invalid stack slot.".to_string()), None)
            } else {
                let val = vec[v_i].clone();
                let container = vec[c_i].clone();
                if !mapper::is_put_target(&container) {
                    (
                        Err(
                            "Target stack item is not a writable stream, pipe, or receptacle."
                                .to_string(),
                        ),
                        None,
                    )
                } else if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && is_non_stream_pipe(&val)
                {
                    (
                        Err("Local pipes cannot be put into a stream or channel pipe.".to_string()),
                        None,
                    )
                } else if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && !axiom::is_truthy(&val)
                {
                    (
                        Err(
                            "Empty value (🔳 / \"\") cannot be appended by drag-and-drop (use 📮 in REPL to close a pipe)."
                                .to_string(),
                        ),
                        None,
                    )
                } else {
                    let is_stream_meta = extract_assoc_entries(&val)
                        .and_then(|e| e.get("type").and_then(item_as_str))
                        .is_some_and(|t| t == "StreamMeta");
                    let val_res = if matches!(container, Item::StreamIn(_))
                        && (matches!(val, Item::StreamIn(_))
                            || is_stream_meta
                            || item_pim_kind(&val).is_some())
                    {
                        let active_root = guard.active_root_address.clone();
                        serialize_for_conversation(&self.db_path, Some(&active_root), val)
                    } else {
                        Ok(val)
                    };
                    match val_res {
                        Ok(val_to_put) => {
                            let pre_stack = guard.env.stack.clone();
                            if v_i > c_i {
                                vec.remove(v_i);
                                vec.remove(c_i);
                            } else {
                                vec.remove(c_i);
                                vec.remove(v_i);
                            }
                            vec.insert(0, container);
                            vec.insert(0, val_to_put);
                            set_stack_from_vec(&mut guard.env, vec);
                            (Ok(depth), Some(pre_stack))
                        }
                        Err(msg) => (Err(msg), None),
                    }
                }
            }
        };

        match prep_outcome {
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
            Ok(_) => {
                let pim_bundle_req = {
                    let guard = self.inner.lock().unwrap();
                    let stack_vec = stack_to_vec(&guard.env);
                    match (stack_vec.first(), stack_vec.get(1)) {
                        (Some(v), Some(Item::StreamIn(_))) if item_pim_kind(v).is_some() => {
                            Some((
                                guard.peer_assoc.clone(),
                                guard.active_root_address.clone(),
                                v.clone(),
                            ))
                        }
                        _ => None,
                    }
                };
                if let Some((peer_assoc, active_r, raw_v)) = pim_bundle_req {
                    let bundled = bundle_pim_substream_if_needed(
                        &peer_assoc,
                        &self.db_path,
                        (!active_r.is_empty()).then_some(active_r.as_str()),
                        raw_v,
                    );
                    let mut guard = self.inner.lock().unwrap();
                    let mut vec = stack_to_vec(&guard.env);
                    if !vec.is_empty() {
                        vec[0] = bundled;
                        set_stack_from_vec(&mut guard.env, vec);
                    }
                }
                let pending_edges = {
                    let guard = self.inner.lock().unwrap();
                    let stack_vec = stack_to_vec(&guard.env);
                    match (stack_vec.first(), stack_vec.get(1)) {
                        (Some(v), Some(Item::StreamIn(_))) => extract_relation_edges_from_item(v),
                        _ => Vec::new(),
                    }
                };
                let outcome = self.eval_kcats("workspace".to_string(), "📮".to_string());
                if !outcome.ok {
                    if let Some(pre_stack) = pre_stack_opt {
                        let depth = {
                            let mut guard = self.inner.lock().unwrap();
                            guard.env.stack = pre_stack;
                            guard.env.stack.len() as u32
                        };
                        self.host.on_event(NodeEvent::StackChanged { depth });
                        return EvalOutcome {
                            ok: false,
                            error_message: outcome.error_message,
                            stack_depth: depth,
                        };
                    }
                } else if !pending_edges.is_empty() {
                    let target_pipe = self.inner.lock().unwrap().env.stack.front().cloned();
                    if let Some(Item::StreamIn(pipe)) = target_pipe {
                        block_on_tokio(async move {
                            for edge in pending_edges {
                                let _ = pipe.put(edge).into_future().await;
                            }
                        });
                    }
                }
                outcome
            }
        }
    }

    pub fn pay_invoice(&self, weave_id: String, invoice_id: String) -> bool {
        let mut bolt11_uri = String::new();
        {
            let mut guard = self.inner.lock().unwrap();
            if ensure_weave_writable_by_active(&guard, &guard.active_root_address, &weave_id).is_err() {
                return false;
            }
            guard.next_msg_seq += 1;
            let rcpt_id = format!("m_{}", guard.next_msg_seq);
            let addr = guard.shipping_address.clone();

            let Some(weave) = guard.weaves.get_mut(&weave_id) else {
                return false;
            };
            for rec in weave.items.iter_mut() {
                if let Some((updated_item, uri)) = mark_invoice_paid_if_matching(&rec.item, &invoice_id) {
                    rec.item = updated_item;
                    if !uri.is_empty() {
                        bolt11_uri = uri;
                    }
                } else if let Some(msg_entries) = extract_assoc_entries(&rec.item) {
                    let is_msg = msg_entries
                        .get("type")
                        .and_then(item_as_str)
                        .map(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"))
                        .unwrap_or(false);
                    if is_msg {
                        if let Some(inner) = msg_entries.get("content") {
                            if let Some((updated_inner, uri)) =
                                mark_invoice_paid_if_matching(inner, &invoice_id)
                            {
                                let mut rebuilt: Vec<(assoc::KeyItem, Item)> = msg_entries
                                    .iter()
                                    .filter(|(k, _)| k.as_str() != "content")
                                    .filter_map(|(k, v)| {
                                        assoc::KeyItem::try_derive(k.as_str())
                                            .ok()
                                            .map(|ki| (ki, v.clone()))
                                    })
                                    .collect();
                                rebuilt.push((fit!("content"), updated_inner));
                                rec.item = assoc::Association::derive_iter(rebuilt).fit();
                                if !uri.is_empty() {
                                    bolt11_uri = uri;
                                }
                            }
                        }
                    }
                }
            }
            let sender_id = weave.summary.weave_id.clone();
            let sender_name = weave.summary.title.clone();
            let rcpt_ts = now_epoch_ms();
            weave.items.push(WeaveRecord {
                id: rcpt_id,
                sent_at: rcpt_ts,
                item: make_message_item(
                    &sender_id,
                    &sender_name,
                    rcpt_ts,
                    format!("Payment confirmed! Order #{invoice_id} shipping to {addr}.").fit(),
                ),
            });
            guard.history.push(HistoryEntry {
                action_label: format!("Paid invoice {invoice_id}"),
                kcats_source: format!("\"{invoice_id}\" pay"),
            });
        }

        if !bolt11_uri.is_empty() {
            let _ = self.host.launch_payment_uri(bolt11_uri);
        }
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id });
        true
    }

    pub fn onboarding_status(&self) -> OnboardingStatus {
        let guard = self.inner.lock().unwrap();
        build_onboarding_status_snapshot(&guard)
    }

    pub fn record_user_entropy(&self, event_bytes: Vec<u8>, timestamp_nanos: u64) -> OnboardingStatus {
        let mut guard = self.inner.lock().unwrap();
        guard
            .entropy_collector
            .record_event(&event_bytes, timestamp_nanos);
        build_onboarding_status_snapshot(&guard)
    }

    pub fn suggest_mnemonic_words(&self, prefix: String, limit: u32) -> Vec<String> {
        seed::suggest_bip39_words(&prefix, limit as usize)
    }

    pub fn generate_onboarding_seed(&self) -> EvalOutcome {
        let host_ent = self.host.os_entropy(32);
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let ent128 = match seed::extract_bip39_entropy_128(
                &host_ent,
                &guard.entropy_collector,
                true,
                &guard.device_name,
            ) {
                Ok(e) => e,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            };
            let quiz_rng = match seed::os_csprng_32() {
                Ok(r) => r,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            };
            let idx_a = (quiz_rng[0] as u32) % 12;
            let mut idx_b = (quiz_rng[1] as u32) % 11;
            if idx_b >= idx_a {
                idx_b += 1;
            }
            let (quiz_index_a, quiz_index_b) = if idx_a < idx_b {
                (idx_a, idx_b)
            } else {
                (idx_b, idx_a)
            };

            let words = seed::entropy_to_mnemonic_12(&*ent128);
            let bip39_seed = seed::mnemonic_to_bip39_seed(&words, "");
            let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
            guard.onboarding = OnboardingInternalStage::AwaitingBackup(Box::new(
                EphemeralOnboardingSeed {
                    words: (*words).clone(),
                    master_seed: *master_seed,
                    quiz_index_a,
                    quiz_index_b,
                },
            ));
            guard.entropy_collector.reset();
            d
        };
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn confirm_seed_backup(&self, word_a: String, word_b: String) -> EvalOutcome {
        let (master_seed, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let OnboardingInternalStage::AwaitingBackup(ref eph) = guard.onboarding else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No pending seed backup to confirm.".to_string()),
                    stack_depth: d,
                };
            };
            let exp_a = &eph.words[eph.quiz_index_a as usize];
            let exp_b = &eph.words[eph.quiz_index_b as usize];
            if !word_a.trim().eq_ignore_ascii_case(exp_a)
                || !word_b.trim().eq_ignore_ascii_case(exp_b)
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!(
                        "Word #{} or Word #{} didn't match — go back to view your 12 words, or confirm below if you accept starting over.",
                        eph.quiz_index_a + 1,
                        eph.quiz_index_b + 1
                    )),
                    stack_depth: d,
                };
            }
            let ms = Zeroizing::new(eph.master_seed);
            // Immediately zeroize and drop EphemeralOnboardingSeed (`words` + `master_seed`)
            guard.onboarding = OnboardingInternalStage::Unprovisioned;
            (ms, d)
        };

        self.finalize_pending_seed_backup(master_seed, depth)
    }

    pub fn skip_seed_backup_accepting_risk(&self) -> EvalOutcome {
        let (master_seed, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let OnboardingInternalStage::AwaitingBackup(ref eph) = guard.onboarding else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No pending seed backup to skip.".to_string()),
                    stack_depth: d,
                };
            };
            let ms = Zeroizing::new(eph.master_seed);
            // Immediately zeroize and drop EphemeralOnboardingSeed (`words` + `master_seed`)
            guard.onboarding = OnboardingInternalStage::Unprovisioned;
            (ms, d)
        };

        self.finalize_pending_seed_backup(master_seed, depth)
    }

    pub fn restore_from_mnemonic(&self, phrase: String, passphrase: String) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        let (words, _ent) = match seed::validate_and_decode_mnemonic(&phrase) {
            Ok(pair) => pair,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (raw_cold_sk, _cold_pk) = kem_keypair_from_seed(&*hierarchy.cold_recovery_dh_seed);
        let cold_recovery_dh_sk = Zeroizing::new(raw_cold_sk);
        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        let (raw_tmp_rsk, tmp_root_pk) = slh_dsa_keypair_from_seed(&*hierarchy.root_sk_seed);
        let tmp_root_sk = Zeroizing::new(raw_tmp_rsk);
        let probe_root_id = {
            let (tmp_wsk, tmp_wpk) = signing_keypair_from_seed(&[0x01u8; 32]);
            build_kcats_delegated_bundle(&tmp_root_pk, &*tmp_root_sk, &tmp_wpk, &tmp_wsk)
                .map(|v| v.3)
                .unwrap_or([0u8; 32])
        };
        drop(tmp_root_sk);

        // Deterministically probe root slot indices `0, 1, 2, ...` in batches of 3 (gap limit = 2).
        let mut discovered_slots: Vec<String> = Vec::new();
        let mut found_root_indices: Vec<u32> = Vec::new();
        let mut max_nonempty_root_idx: Option<u32> = None;
        let mut consecutive_empty = 0u32;
        let mut r_idx = 0u32;
        while consecutive_empty < 2 && r_idx < 12 && probe_root_id != [0u8; 32] {
            let batch: Vec<u32> = (r_idx..r_idx + 3).collect();
            let db_path = self.db_path.clone();
            let pa = peer_assoc.clone();
            let tok_key = *hierarchy.slot_token_key;
            let ep0_sec = *hierarchy.vault_master_secret;
            let results = block_on_tokio(join_all_tokio(batch.into_iter().map(|idx| {
                let pa = pa.clone();
                let db_path = db_path.clone();
                async move {
                    let slot = seed::derive_slot_hex_for_path(&tok_key, &[idx]);
                    let info = vault_info_for_epoch(0, &slot);
                    let secret = hkdf_derive_32(&ep0_sec, b"subverse-vault-v2", info.as_bytes());
                    let (stream_id, key) = derive_stream_capability(&secret);
                    let cap = StreamReadCap {
                        stream_id: stream_id.clone(),
                        pubkey: probe_root_id.to_vec(),
                        script_hash: Some(probe_root_id),
                        root_id: Some(probe_root_id),
                        key: Some(key),
                        secret: Some(secret),
                    };
                    let _ = register_read_cap_in_store(&db_path, &cap);
                    let spec: Item = assoc::Association::derive_iter([
                        (fit!("id"), stream_id.clone().fit()),
                        (fit!("pubkey"), probe_root_id.to_vec().fit()),
                        (fit!("script-hash"), probe_root_id.to_vec().fit()),
                        (fit!("root-id"), probe_root_id.to_vec().fit()),
                        (fit!("key"), key.to_vec().fit()),
                        (fit!("secret"), secret.to_vec().fit()),
                        (fit!("encrypted"), true.fit()),
                        (fit!("share"), true.fit()),
                        (fit!("timeout-ms"), Item::Int(450)),
                    ])
                    .fit();
                    let _ = kcats_p2p::stream_sync(pa, spec).into_future().await;
                    let ts = stream_tree_size_in_store(&db_path, &stream_id);
                    (idx, slot, ts > 0)
                }
            })));
            for (idx, slot, found) in results {
                if found {
                    discovered_slots.push(slot);
                    found_root_indices.push(idx);
                    max_nonempty_root_idx = Some(max_nonempty_root_idx.map_or(idx, |m| m.max(idx)));
                    consecutive_empty = 0;
                } else {
                    consecutive_empty = consecutive_empty.saturating_add(1);
                }
            }
            r_idx = r_idx.saturating_add(3);
        }
        // Also probe immediate child slots ([r, 0], [r, 1]) for discovered roots so paired device
        // vaults (e.g. holding epoch rotations) are picked up immediately when already connected.
        if !found_root_indices.is_empty() && probe_root_id != [0u8; 32] {
            let child_paths: Vec<[u32; 2]> = found_root_indices
                .iter()
                .flat_map(|&r| [[r, 0], [r, 1]])
                .collect();
            let db_path = self.db_path.clone();
            let pa = peer_assoc.clone();
            let tok_key = *hierarchy.slot_token_key;
            let ep0_sec = *hierarchy.vault_master_secret;
            let child_results = block_on_tokio(join_all_tokio(child_paths.into_iter().map(|path| {
                let pa = pa.clone();
                let db_path = db_path.clone();
                async move {
                    let slot = seed::derive_slot_hex_for_path(&tok_key, &path);
                    let info = vault_info_for_epoch(0, &slot);
                    let secret = hkdf_derive_32(&ep0_sec, b"subverse-vault-v2", info.as_bytes());
                    let (stream_id, key) = derive_stream_capability(&secret);
                    let cap = StreamReadCap {
                        stream_id: stream_id.clone(),
                        pubkey: probe_root_id.to_vec(),
                        script_hash: Some(probe_root_id),
                        root_id: Some(probe_root_id),
                        key: Some(key),
                        secret: Some(secret),
                    };
                    let _ = register_read_cap_in_store(&db_path, &cap);
                    let spec: Item = assoc::Association::derive_iter([
                        (fit!("id"), stream_id.clone().fit()),
                        (fit!("pubkey"), probe_root_id.to_vec().fit()),
                        (fit!("script-hash"), probe_root_id.to_vec().fit()),
                        (fit!("root-id"), probe_root_id.to_vec().fit()),
                        (fit!("key"), key.to_vec().fit()),
                        (fit!("secret"), secret.to_vec().fit()),
                        (fit!("encrypted"), true.fit()),
                        (fit!("share"), true.fit()),
                        (fit!("timeout-ms"), Item::Int(450)),
                    ])
                    .fit();
                    let _ = kcats_p2p::stream_sync(pa, spec).into_future().await;
                    let ts = stream_tree_size_in_store(&db_path, &stream_id);
                    (slot, ts > 0)
                }
            })));
            for (slot, found) in child_results {
                if found && !discovered_slots.contains(&slot) {
                    discovered_slots.push(slot);
                }
            }
        }
        // Always assign recovery root slot index >= 1 so offline restore never collides with onboarding slot [0].
        let next_recovery_root_idx = max_nonempty_root_idx.map(|m| m + 1).unwrap_or(1).max(1);

        // Restoring an existing 12-word phrase marks `profile_completed = true` and `publish_default_if_empty = false`
        // so the restored device never writes a competing genesis chunk that could fork an existing `root` stream
        // before connecting to a relay!
        let mut drawer = match provision_drawer_from_master_seed(
            &*master_seed,
            Some(vec![next_recovery_root_idx]),
            true,
        ) {
            Ok(dr) => dr,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        for slot in &discovered_slots {
            if !drawer.known_device_slots.contains(slot) {
                drawer.known_device_slots.push(slot.clone());
            }
        }
        // Retain cold_recovery_dh_sk transiently in RAM (never persisted) so rotations/personas arriving
        // after connect_relay can still open cold recovery boxes during disaster recovery.
        self.inner.lock().unwrap().pending_cold_recovery_dh_sk =
            Some(Zeroizing::new(*cold_recovery_dh_sk));

        let r_spec = assoc::Association::derive_iter([
            (fit!("id"), drawer.root_address.clone().fit()),
            (fit!("root-id"), drawer.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), drawer.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(1500)),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_spec).into_future());

        // Best-effort sync of VaultEpochRotation chains + `"personas"` role streams from discovered slots.
        let anchor_rec_init = drawer.normalized_personas()[0].clone();
        let mut anchor_keys_init = NodeKeys::from_drawer_and_persona(
            &drawer,
            &anchor_rec_init,
            &anchor_rec_init,
            false,
        );
        let mut known_epochs: Vec<(u32, [u8; 32])> = anchor_keys_init.all_vault_epoch_secrets();
        let mut ep_idx = 0usize;
        while ep_idx < known_epochs.len() {
            let (ep, ep_sec) = known_epochs[ep_idx];
            ep_idx += 1;
            for slot in discovered_slots.clone() {
                let vcap = anchor_keys_init.derive_vault_read_cap_for_slot_at_epoch(&slot, ep, &ep_sec);
                let _ = register_read_cap_in_store(&self.db_path, &vcap);
                let _ = block_on_tokio(
                    kcats_p2p::stream_sync(peer_assoc.clone(), vcap.to_watch_spec(0, true))
                        .into_future(),
                );
                let (v_items, _) = read_stream_with_frontier(&self.db_path, &vcap.stream_id);
                for v_item in &v_items {
                    if let Some(e) = extract_assoc_entries(v_item) {
                        if let Some(rot) = parse_vault_epoch_rotation_entry(&e) {
                            if !known_epochs.iter().any(|(x, _)| *x == rot.epoch) {
                                if let Some(new_sec) = try_open_vault_epoch_rotation(
                                    &rot,
                                    &drawer.device_slot_hex,
                                    &drawer.working_dh_sk,
                                    Some(&*cold_recovery_dh_sk),
                                ) {
                                    known_epochs.push((rot.epoch, new_sec));
                                    if rot.epoch > drawer.vault_epoch {
                                        let prev_ep = drawer.vault_epoch;
                                        let prev_sec = drawer.vault_master_secret;
                                        if !drawer
                                            .historical_vault_secrets
                                            .iter()
                                            .any(|(h, _)| *h == prev_ep)
                                        {
                                            drawer.historical_vault_secrets.push((prev_ep, prev_sec));
                                        }
                                        drawer.vault_epoch = rot.epoch;
                                        drawer.vault_master_secret = new_sec;
                                        anchor_keys_init = NodeKeys::from_drawer_and_persona(
                                            &drawer,
                                            &anchor_rec_init,
                                            &anchor_rec_init,
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let remote_slots = discovered_slots;
        for slot in &remote_slots {
            if !drawer.known_device_slots.contains(slot) {
                drawer.known_device_slots.push(slot.clone());
            }
            for (ep, ep_sec) in &known_epochs {
                let pcap = anchor_keys_init.derive_role_read_cap_for_slot_at_epoch(
                    "personas",
                    slot,
                    *ep,
                    ep_sec,
                );
                let _ = register_read_cap_in_store(&self.db_path, &pcap);
                let _ = block_on_tokio(
                    kcats_p2p::stream_sync(peer_assoc.clone(), pcap.to_watch_spec(0, true))
                        .into_future(),
                );
                let (p_items, _) = read_stream_with_frontier(&self.db_path, &pcap.stream_id);
                for p_item in &p_items {
                    let Some(e) = extract_assoc_entries(p_item) else {
                        continue;
                    };
                    if e.get("type").and_then(item_as_str).as_deref() != Some("VaultPersona") {
                        continue;
                    }
                    let Some(parsed) = parse_vault_persona_entry(&e) else {
                        continue;
                    };
                    if parsed.index == 0
                        || drawer
                            .personas
                            .iter()
                            .any(|p| p.root_address == parsed.root_address)
                    {
                        continue;
                    }
                    let eff_label = if !parsed.label.trim().is_empty() {
                        parsed.label.clone()
                    } else if parsed.is_anonymous {
                        format!("Anon #{}", parsed.index)
                    } else {
                        format!("Persona #{}", parsed.index)
                    };
                    let rec_opt = if parsed.cold_derived {
                        reconstruct_cold_persona_record(
                            &*master_seed,
                            parsed.index,
                            parsed.is_anonymous,
                            eff_label,
                            parsed.avatar_glyph.clone(),
                        )
                        .ok()
                    } else {
                        hydrate_isolated_persona_record(
                            &parsed,
                            &anchor_rec_init,
                            &drawer.device_slot_hex,
                            Some(&*cold_recovery_dh_sk),
                            eff_label,
                        )
                    };
                    if let Some(mut nr) = rec_opt {
                        if nr.root_address == parsed.root_address {
                            nr.root_published = parsed.root_published;
                            if nr.root_published {
                                let psync = assoc::Association::derive_iter([
                                    (fit!("id"), nr.root_address.clone().fit()),
                                    (fit!("root-id"), nr.root_id_bytes.to_vec().fit()),
                                    (fit!("script-hash"), nr.root_id_bytes.to_vec().fit()),
                                    (fit!("kind"), fit!("root")),
                                    (fit!("encrypted"), false.fit()),
                                    (fit!("timeout-ms"), Item::Int(800)),
                                    (fit!("min-tree-size"), Item::Int(1)),
                                    (fit!("share"), true.fit()),
                                ])
                                .fit();
                                let _ = block_on_tokio(
                                    kcats_p2p::stream_sync(peer_assoc.clone(), psync).into_future(),
                                );
                            }
                            drawer.personas.push(nr);
                        }
                    }
                }
            }
        }
        drawer.sync_legacy_fields_from_active();
        drop(cold_recovery_dh_sk);
        drop(master_seed);

        if let Err(msg) = save_drawer_state(&self.host, &self.db_path, &drawer) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.activate_provisioned_drawer(&drawer, false, false);
        {
            let mut rec_writes = Vec::new();
            let pa = {
                let mut g = self.inner.lock().unwrap();
                let anchor_k = g
                    .personas_order
                    .first()
                    .and_then(|r| g.personas_keys.get(r).cloned())
                    .unwrap_or_else(|| self.keys_snapshot());
                maybe_queue_own_vault_device_write(&anchor_k, &mut g, &mut rec_writes);
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&pa, rec_writes);
        }
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn parse_vcard_for_profile(&self, vcf_text: String) -> ParsedProfileDraft {
        intro::build_profile_draft_from_vcard(&vcf_text)
    }

    pub fn complete_profile_setup(
        &self,
        display_name: String,
        bio: String,
        checked_fields: Vec<ProfileFieldItem>,
        avatar: Option<AvatarUpload>,
        private_shipping_address: Option<String>,
    ) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        match self.apply_active_persona_profile_patch(PersonaProfilePatch {
            display_name: Some(display_name),
            avatar_glyph: None,
            bio: Some(bio),
            checked_fields: Some(checked_fields),
            avatar,
            clear_avatar: false,
            private_shipping_address,
        }) {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(msg) => EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            },
        }
    }

    pub fn qr_intro_status(&self) -> QrIntroStage {
        self.inner.lock().unwrap().qr_session.stage.clone()
    }

    pub fn cancel_qr_introduction(&self) {
        {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut sk) = guard.qr_session.secret_k.take() {
                sk.zeroize();
            }
            guard.qr_session = ActiveQrSession::default();
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
    }

    pub fn start_qr_introduction(&self) -> QrIntroStage {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return QrIntroStage::Failed {
                message: "Complete Getting Started key setup before introducing contacts."
                    .to_string(),
            };
        }
        if let Err(msg) = self.ensure_persona_root_published(&keys.root_address) {
            return QrIntroStage::Failed { message: msg };
        }
        self.start_qr_introduction_with_keys(&keys)
    }

    pub fn submit_scanned_qr(&self, qr_payload: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Complete Getting Started key setup before scanning an introduction QR."
                        .to_string(),
                ),
                stack_depth: depth,
            };
        }
        if let Err(msg) = self.ensure_persona_root_published(&keys.root_address) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }
        self.submit_scanned_qr_with_keys(qr_payload, &keys)
    }

    pub fn confirm_qr_introduction(
        &self,
        session_id: String,
        local_name: String,
        intro_policy: IntroPolicy,
    ) -> EvalOutcome {
        let acting_root_opt = {
            let guard = self.inner.lock().unwrap();
            guard.qr_session.acting_root.clone()
        };
        if let Some(ref ar) = acting_root_opt {
            if let Err(msg) = self.ensure_persona_root_published(ar) {
                let d = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: d,
                };
            }
        }
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let (peer_assoc, peer_addr, peer_dh_for_poll, weave_id, acting_root_used, self_weak, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            if guard.qr_session.session_id != session_id
                || !matches!(guard.qr_session.stage, QrIntroStage::Confirming { .. })
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No matching QR introduction awaiting confirmation.".to_string()),
                    stack_depth: d,
                };
            }
            let Some(peer_addr) = guard.qr_session.peer_address.clone() else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing peer address in QR session.".to_string()),
                    stack_depth: d,
                };
            };
            let Some(peer_dh) = guard.qr_session.peer_dh_pub.clone() else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing peer DH key in QR session.".to_string()),
                    stack_depth: d,
                };
            };
            let dm_out_opt = guard.qr_session.dm_out_secret.take();
            let dm_in_opt = guard.qr_session.dm_in_secret.take();
            let eff_name = if local_name.trim().is_empty() {
                guard
                    .qr_session
                    .peer_display_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| crate::UNKNOWN_PUBLIC_NAME.to_string())
            } else {
                local_name.trim().to_string()
            };

            let peer_slot = guard.qr_session.peer_device_slot.clone();
            let peer_slots: Vec<String> = peer_slot.into_iter().collect();
            let acting_keys = guard
                .qr_session
                .acting_root
                .as_deref()
                .and_then(|r| guard.personas_keys.get(r).cloned())
                .unwrap_or_else(|| keys.clone());

            let wid = commit_trusted_introduction_locked(
                &self.db_path,
                &acting_keys,
                &mut guard,
                &acting_keys.root_address,
                &peer_addr,
                &peer_dh,
                &peer_slots,
                &eff_name,
                "self",
                intro_policy,
                dm_out_opt,
                dm_in_opt,
                None,
                &mut writes,
                &mut watchers,
            );

            guard.qr_session.stage = QrIntroStage::Completed {
                peer_address: peer_addr.clone(),
                weave_id: wid.clone(),
            };
            (
                guard.peer_assoc.clone(),
                peer_addr,
                peer_dh,
                wid,
                acting_keys.root_address,
                guard.self_ref.clone(),
                d,
            )
        };
        if self.inner.lock().unwrap().active_root_address != acting_root_used {
            let _ = self.switch_active_persona_internal(&acting_root_used);
        }

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_public_profile_watcher(&node_arc, &peer_addr);
            node_arc.wake_mesh_worker();
            let node_poll = Arc::clone(&node_arc);
            let peer_addr_poll = peer_addr.clone();
            let acting_poll = acting_root_used.clone();
            TOKIO_RT.spawn(async move {
                announce_dm_slot_async(
                    &node_poll,
                    Some(acting_poll),
                    &peer_addr_poll,
                    peer_dh_for_poll,
                )
                .await;
                poll_peer_dm_slots_async(&node_poll).await;
            });
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn pending_introductions(&self) -> Vec<PendingIntroView> {
        self.inner
            .lock()
            .unwrap()
            .pending_intros
            .values()
            .cloned()
            .collect()
    }

    pub fn accept_introduction(
        &self,
        invite_id: String,
        local_name: String,
        intro_policy: IntroPolicy,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let (
            peer_assoc,
            subject_addr,
            subject_dh_for_poll,
            owner_root_for_poll,
            new_wid,
            introducer_wid_opt,
            self_weak,
            depth,
        ) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let Some(view) = guard.pending_intros.remove(&invite_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Introduction invite not found or already handled.".to_string()),
                    stack_depth: d,
                };
            };
            let Some(subject_dh) = guard.pending_intro_dh.remove(&invite_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing subject encryption key for introduction.".to_string()),
                    stack_depth: d,
                };
            };
            let intro_rv_opt = guard.pending_intro_rv.remove(&invite_id);
            let subject_slots = guard
                .pending_intro_slots
                .remove(&invite_id)
                .unwrap_or_default();
            guard
                .intro_statuses
                .insert(invite_id.clone(), "accepted".to_string());
            let owner_keys = guard
                .weaves
                .get(&view.introducer_weave_id)
                .and_then(|w| w.owner_root.as_deref())
                .and_then(|r| guard.personas_keys.get(r).cloned())
                .unwrap_or_else(|| keys.clone());
            queue_role_write(
                &owner_keys,
                &mut guard,
                "contacts",
                build_intro_decision_item(&invite_id, "accepted"),
                &mut writes,
            );

            let eff_name = if local_name.trim().is_empty() {
                view.subject_display_name.clone()
            } else {
                local_name.trim().to_string()
            };

            let wid = commit_trusted_introduction_locked(
                &self.db_path,
                &owner_keys,
                &mut guard,
                &view.introducer_address,
                &view.subject_address,
                &subject_dh,
                &subject_slots,
                &eff_name,
                "brokered",
                intro_policy,
                None,
                None,
                intro_rv_opt,
                &mut writes,
                &mut watchers,
            );
            let intro_wid = find_peer_weave_id(
                &guard.weaves,
                &view.introducer_address,
                &owner_keys.root_address,
            )
            .unwrap_or_else(|| {
                peer_weave_id_for_persona(
                    owner_keys.persona_index,
                    &owner_keys.root_address,
                    &view.introducer_address,
                )
            });
            let intro_wid_opt = guard.weaves.contains_key(&intro_wid).then_some(intro_wid);
            (
                guard.peer_assoc.clone(),
                view.subject_address,
                subject_dh,
                owner_keys.root_address,
                wid,
                intro_wid_opt,
                guard.self_ref.clone(),
                d,
            )
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_public_profile_watcher(&node_arc, &subject_addr);
            node_arc.wake_mesh_worker();
            let weak_poll = Arc::downgrade(&node_arc);
            let node_poll = Arc::clone(&node_arc);
            let subj_poll = subject_addr.clone();
            let wid_poll = new_wid.clone();
            TOKIO_RT.spawn(async move {
                announce_dm_slot_async(
                    &node_poll,
                    Some(owner_root_for_poll),
                    &subj_poll,
                    subject_dh_for_poll,
                )
                .await;
                poll_peer_dm_slots_async(&node_poll).await;
                drop(node_poll);
                for delay_ms in [350u64, 750, 1200, 1800, 2500] {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let Some(n) = weak_poll.upgrade() else {
                        return;
                    };
                    let already_in = n
                        .inner
                        .lock()
                        .unwrap()
                        .weaves
                        .get(&wid_poll)
                        .is_none_or(|w| w.dm_in_secret.is_some());
                    if already_in {
                        return;
                    }
                    poll_peer_dm_slots_async(&n).await;
                }
            });
        }
        if let Some(iwid) = introducer_wid_opt {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: iwid });
        }
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id: new_wid });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn ignore_introduction(&self, invite_id: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let (peer_assoc, touched_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let view_opt = guard.pending_intros.remove(&invite_id);
            guard.pending_intro_dh.remove(&invite_id);
            guard.pending_intro_rv.remove(&invite_id);
            guard.pending_intro_slots.remove(&invite_id);
            guard
                .intro_statuses
                .insert(invite_id.clone(), "ignored".to_string());
            let owner_keys = view_opt
                .as_ref()
                .and_then(|v| guard.weaves.get(&v.introducer_weave_id))
                .and_then(|w| w.owner_root.as_deref())
                .and_then(|r| guard.personas_keys.get(r).cloned())
                .unwrap_or_else(|| keys.clone());
            if owner_keys.provisioned {
                queue_role_write(
                    &owner_keys,
                    &mut guard,
                    "contacts",
                    build_intro_decision_item(&invite_id, "ignored"),
                    &mut writes,
                );
            }
            let twid = view_opt.and_then(|v| {
                let wid = find_peer_weave_id(
                    &guard.weaves,
                    &v.introducer_address,
                    &owner_keys.root_address,
                )
                .unwrap_or_else(|| {
                    peer_weave_id_for_persona(
                        owner_keys.persona_index,
                        &owner_keys.root_address,
                        &v.introducer_address,
                    )
                });
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.items.retain(|rec| {
                        extract_assoc_entries(&rec.item)
                            .and_then(|me| me.get("content").cloned())
                            .and_then(|c| extract_assoc_entries(&c))
                            .and_then(|ie| ie.get("id").or_else(|| ie.get("invite_id")).and_then(item_as_str))
                            .as_deref()
                            != Some(invite_id.as_str())
                    });
                    Some(wid)
                } else {
                    None
                }
            });
            (guard.peer_assoc.clone(), twid, d)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(wid) = touched_wid {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn contact_provenance(&self, peer_address: String) -> Option<ContactProvenance> {
        let active_keys = self.keys_snapshot();
        if !active_keys.provisioned {
            return None;
        }
        let (owner_keys, resolved_addr, contacts_sids, contacts) = {
            let guard = self.inner.lock().unwrap();
            let weave_owner = guard
                .weaves
                .get(&peer_address)
                .and_then(|w| w.owner_root.as_deref())
                .and_then(|r| guard.personas_keys.get(r).cloned());
            let owner_keys = weave_owner.unwrap_or(active_keys);
            let resolved_addr = guard
                .weaves
                .get(&peer_address)
                .and_then(|w| w.peer_root.clone())
                .unwrap_or(peer_address);
            let owner_role_caps = guard
                .persona_role_caps
                .get(&owner_keys.root_address)
                .unwrap_or(&guard.role_caps);
            let owner_contacts = guard
                .persona_contacts
                .get(&owner_keys.root_address)
                .unwrap_or(&guard.contacts)
                .clone();
            let contacts_sids = owner_keys.all_contacts_stream_ids(owner_role_caps);
            (owner_keys, resolved_addr, contacts_sids, owner_contacts)
        };
        if contacts_sids.is_empty() {
            return None;
        }
        let shared = kcats_db::open_shared_store(&self.db_path).ok()?;
        let store = kcats_db::lock_shared_store(&shared);
        lookup_contact_provenance_in_store(
            &store,
            &owner_keys,
            &contacts,
            &contacts_sids,
            &resolved_addr,
        )
    }

    pub fn trusted_contacts(&self) -> Vec<ContactProvenance> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return Vec::new();
        }
        let (addrs, contacts_sids, contacts) = {
            let guard = self.inner.lock().unwrap();
            let owner_role_caps = guard
                .persona_role_caps
                .get(&keys.root_address)
                .unwrap_or(&guard.role_caps);
            let owner_contacts = guard
                .persona_contacts
                .get(&keys.root_address)
                .unwrap_or(&guard.contacts);
            let contacts_sids = keys.all_contacts_stream_ids(owner_role_caps);
            let addrs: Vec<String> = owner_contacts
                .keys()
                .filter(|a| *a != &keys.root_address)
                .cloned()
                .collect();
            (addrs, contacts_sids, owner_contacts.clone())
        };
        if addrs.is_empty() || contacts_sids.is_empty() {
            return Vec::new();
        }
        let Ok(shared) = kcats_db::open_shared_store(&self.db_path) else {
            return Vec::new();
        };
        let store = kcats_db::lock_shared_store(&shared);
        let mut list: Vec<ContactProvenance> = addrs
            .into_iter()
            .filter_map(|addr| {
                lookup_contact_provenance_in_store(&store, &keys, &contacts, &contacts_sids, &addr)
            })
            .collect();
        list.sort_by(|a, b| {
            a.local_name
                .to_lowercase()
                .cmp(&b.local_name.to_lowercase())
                .then_with(|| a.address.cmp(&b.address))
        });
        list
    }

    pub fn identity_profile(&self, address_or_weave_id: String) -> IdentityProfileView {
        let keys = self.keys_snapshot();
        let (resolved_addr, contacts_view_sids, is_contact, is_own, own_fallback_name) = {
            let guard = self.inner.lock().unwrap();
            let raw = address_or_weave_id.trim().to_string();
            let resolved_addr = guard
                .weaves
                .get(&raw)
                .and_then(|w| w.peer_root.clone().or_else(|| w.publisher_root.clone()))
                .unwrap_or(raw);
            let owner_roles = guard
                .persona_role_caps
                .get(&keys.root_address)
                .unwrap_or(&guard.role_caps);
            let contacts_view_sids: Vec<String> = keys
                .all_contacts_stream_ids(owner_roles)
                .into_iter()
                .map(|sid| format!("view:{sid}"))
                .collect();
            let is_contact = guard
                .persona_contacts
                .get(&keys.root_address)
                .is_some_and(|m| m.contains_key(&resolved_addr))
                || guard.contacts.contains_key(&resolved_addr);
            let is_own = !resolved_addr.is_empty()
                && (guard.personas_keys.contains_key(&resolved_addr)
                    || resolved_addr == keys.root_address);
            let own_fallback_name = guard
                .persona_profiles
                .get(&resolved_addr)
                .map(|p| p.display_name.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (resolved_addr == guard.public_identity.address)
                        .then(|| guard.public_identity.display_name.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_default();
            (
                resolved_addr,
                contacts_view_sids,
                is_contact,
                is_own,
                own_fallback_name,
            )
        };

        let ((mut public_display_name, public_bio, public_fields), ours_opt) =
            load_identity_assertions_for_address(
                &self.db_path,
                &resolved_addr,
                &contacts_view_sids,
            );
        if public_display_name.is_empty() && is_own && !own_fallback_name.is_empty() {
            public_display_name = own_fallback_name;
        }
        let (overlay_display_name, overlay_bio, overlay_fields, has_overlay) = match ours_opt {
            Some((n, b, fs)) => (n, b, fs, true),
            None => (String::new(), String::new(), Vec::new(), false),
        };
        let effective_display_name = if !overlay_display_name.trim().is_empty() {
            overlay_display_name.trim().to_string()
        } else if !public_display_name.trim().is_empty() {
            public_display_name.trim().to_string()
        } else if resolved_addr.is_empty() {
            String::new()
        } else {
            crate::UNKNOWN_PUBLIC_NAME.to_string()
        };

        IdentityProfileView {
            address: resolved_addr,
            public_display_name,
            public_bio,
            public_fields,
            overlay_display_name,
            overlay_bio,
            overlay_fields,
            effective_display_name,
            has_overlay,
            is_contact,
            is_own,
        }
    }

    pub fn set_local_profile_overlay(
        &self,
        subject_address: String,
        patch: LocalProfileOverlayPatch,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Complete Getting Started key setup before editing contacts.".to_string(),
                ),
                stack_depth: d,
            };
        }
        let resolved_addr = {
            let guard = self.inner.lock().unwrap();
            let raw = subject_address.trim().to_string();
            guard
                .weaves
                .get(&raw)
                .and_then(|w| w.peer_root.clone().or_else(|| w.publisher_root.clone()))
                .unwrap_or(raw)
        };
        if resolved_addr.is_empty() {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Target identity address cannot be empty.".to_string()),
                stack_depth: d,
            };
        }

        let clean_name = patch.display_name.trim().to_string();
        let clean_bio = patch.bio.trim().to_string();
        let clean_fields: Vec<ProfileFieldItem> = patch
            .fields
            .into_iter()
            .filter_map(|f| {
                let val = f.value.trim().to_string();
                if val.is_empty() {
                    return None;
                }
                let lbl = f.label.trim().to_string();
                let eff_lbl = if lbl.is_empty() {
                    match f.kind {
                        ProfileFieldKind::Phone => "Phone".to_string(),
                        ProfileFieldKind::Email => "Email".to_string(),
                        ProfileFieldKind::Organization => "Organization".to_string(),
                        ProfileFieldKind::Address => "Address".to_string(),
                    }
                } else {
                    lbl
                };
                Some(ProfileFieldItem {
                    kind: f.kind,
                    label: eff_lbl,
                    value: val,
                    publish_public: false,
                })
            })
            .collect();

        if let Err(err) = self.write_contact_identity_assertion_sync(
            &keys,
            &resolved_addr,
            &clean_name,
            &clean_bio,
            &clean_fields,
        ) {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some(err),
                stack_depth: d,
            };
        }

        let (pub_name, _, _) = load_public_profile_for_address(&self.db_path, &resolved_addr);
        let eff_title = if !clean_name.is_empty() {
            clean_name
        } else if !pub_name.is_empty() {
            pub_name
        } else {
            crate::UNKNOWN_PUBLIC_NAME.to_string()
        };

        let mut writes = Vec::new();
        let (peer_assoc, all_wids, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;

            // Keep peer contact device_name and peer weave title aligned with the effective display name.
            if let Some(c) = guard
                .persona_contacts
                .entry(keys.root_address.clone())
                .or_default()
                .get_mut(&resolved_addr)
            {
                c.device_name = eff_title.clone();
                let c_item = build_peer_contact_item(c);
                queue_role_write(&keys, &mut guard, "contacts", c_item, &mut writes);
            }
            if keys.root_address == guard.active_root_address {
                if let Some(c) = guard.contacts.get_mut(&resolved_addr) {
                    c.device_name = eff_title.clone();
                }
            }
            if let Some(wid) =
                find_peer_weave_id(&guard.weaves, &resolved_addr, &keys.root_address)
            {
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.summary.title = eff_title.clone();
                    queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                }
            }

            let all_wids: Vec<String> = guard.weaves.keys().cloned().collect();
            (guard.peer_assoc.clone(), all_wids, d)
        };

        if !writes.is_empty() {
            flush_pending_writes_sync(&peer_assoc, writes);
        }
        for wid in all_wids {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn check_intro_conflicts(
        &self,
        party_a_address: String,
        party_b_address: String,
    ) -> IntroConflictCheck {
        let keys = self.keys_snapshot();
        let (addr_a, addr_b, contacts_view_sids) = {
            let guard = self.inner.lock().unwrap();
            let resolve = |raw: &str| {
                let trimmed = raw.trim().to_string();
                guard
                    .weaves
                    .get(&trimmed)
                    .and_then(|w| w.peer_root.clone())
                    .unwrap_or(trimmed)
            };
            let a = resolve(&party_a_address);
            let b = resolve(&party_b_address);
            let owner_roles = guard
                .persona_role_caps
                .get(&keys.root_address)
                .unwrap_or(&guard.role_caps);
            let vsids: Vec<String> = keys
                .all_contacts_stream_ids(owner_roles)
                .into_iter()
                .map(|sid| format!("view:{sid}"))
                .collect();
            (a, b, vsids)
        };

        let mut conflicts = Vec::new();
        for addr in [&addr_a, &addr_b] {
            let ((pub_name, pub_bio, pub_fields), ours_opt) =
                load_identity_assertions_for_address(&self.db_path, addr, &contacts_view_sids);
            let Some((ov_name, ov_bio, ov_fields)) = ours_opt else {
                continue;
            };
            let party_label = if !ov_name.trim().is_empty() {
                ov_name.trim().to_string()
            } else if !pub_name.trim().is_empty() {
                pub_name.trim().to_string()
            } else {
                crate::UNKNOWN_PUBLIC_NAME.to_string()
            };
            if !ov_name.trim().is_empty() && ov_name.trim() != pub_name.trim() {
                conflicts.push(IntroFieldConflict {
                    party_address: addr.clone(),
                    party_label: party_label.clone(),
                    field_key: "display_name".to_string(),
                    field_label: "Display Name".to_string(),
                    public_value: pub_name.trim().to_string(),
                    overlay_value: ov_name.trim().to_string(),
                });
            }
            if !ov_bio.trim().is_empty() && ov_bio.trim() != pub_bio.trim() {
                conflicts.push(IntroFieldConflict {
                    party_address: addr.clone(),
                    party_label: party_label.clone(),
                    field_key: "bio".to_string(),
                    field_label: "Bio".to_string(),
                    public_value: pub_bio.trim().to_string(),
                    overlay_value: ov_bio.trim().to_string(),
                });
            }
            for of in &ov_fields {
                let ov_val = of.value.trim();
                if ov_val.is_empty() {
                    continue;
                }
                let matching_pub = pub_fields
                    .iter()
                    .find(|pf| {
                        pf.kind == of.kind
                            && pf.label.trim().eq_ignore_ascii_case(of.label.trim())
                    })
                    .or_else(|| pub_fields.iter().find(|pf| pf.kind == of.kind));
                let pub_val = matching_pub.map(|pf| pf.value.trim()).unwrap_or("");
                if ov_val != pub_val {
                    let fkey = format!(
                        "field:{}:{}",
                        profile_field_kind_to_str(of.kind),
                        of.label.trim().to_ascii_lowercase()
                    );
                    conflicts.push(IntroFieldConflict {
                        party_address: addr.clone(),
                        party_label: party_label.clone(),
                        field_key: fkey,
                        field_label: of.label.trim().to_string(),
                        public_value: pub_val.to_string(),
                        overlay_value: ov_val.to_string(),
                    });
                }
            }
        }

        IntroConflictCheck {
            party_a_address: addr_a,
            party_b_address: addr_b,
            conflicts,
        }
    }

    pub fn introduce_contacts(
        &self,
        party_a_address: String,
        party_b_address: String,
        note: Option<String>,
    ) -> EvalOutcome {
        self.introduce_contacts_with_choices(party_a_address, party_b_address, note, Vec::new())
    }

    pub fn introduce_contacts_with_choices(
        &self,
        party_a_address: String,
        party_b_address: String,
        note: Option<String>,
        choices: Vec<IntroFieldChoice>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Complete Getting Started key setup before introducing contacts.".to_string(),
                ),
                stack_depth: d,
            };
        }
        let choice_map: HashMap<(String, String), bool> = choices
            .into_iter()
            .map(|c| ((c.party_address, c.field_key), c.use_overlay))
            .collect();

        let (addr_a, addr_b, contacts_view_sids) = {
            let guard = self.inner.lock().unwrap();
            let resolve = |raw: &str| {
                let trimmed = raw.trim().to_string();
                guard
                    .weaves
                    .get(&trimmed)
                    .and_then(|w| w.peer_root.clone())
                    .unwrap_or(trimmed)
            };
            let a = resolve(&party_a_address);
            let b = resolve(&party_b_address);
            let owner_roles = guard
                .persona_role_caps
                .get(&keys.root_address)
                .unwrap_or(&guard.role_caps);
            let vsids: Vec<String> = keys
                .all_contacts_stream_ids(owner_roles)
                .into_iter()
                .map(|sid| format!("view:{sid}"))
                .collect();
            (a, b, vsids)
        };

        let compute_chosen_fields = |addr: &str| {
            let ((pub_name, pub_bio, pub_fields), ours_opt) =
                load_identity_assertions_for_address(&self.db_path, addr, &contacts_view_sids);
            let use_ov = |key: &str| {
                choice_map
                    .get(&(addr.to_string(), key.to_string()))
                    .copied()
                    .unwrap_or(false)
            };
            let eff_name = if use_ov("display_name") {
                ours_opt
                    .as_ref()
                    .map(|(n, _, _)| n.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| pub_name.trim().to_string())
            } else {
                pub_name.trim().to_string()
            };
            let eff_bio = if use_ov("bio") {
                ours_opt
                    .as_ref()
                    .map(|(_, b, _)| b.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| pub_bio.trim().to_string())
            } else {
                pub_bio.trim().to_string()
            };
            let mut eff_fields = pub_fields;
            if let Some((_, _, ref ov_fields)) = ours_opt {
                for of in ov_fields {
                    let ov_val = of.value.trim();
                    if ov_val.is_empty() {
                        continue;
                    }
                    let fkey = format!(
                        "field:{}:{}",
                        profile_field_kind_to_str(of.kind),
                        of.label.trim().to_ascii_lowercase()
                    );
                    if use_ov(&fkey) {
                        if let Some(existing) = eff_fields.iter_mut().find(|pf| {
                            pf.kind == of.kind
                                && pf.label.trim().eq_ignore_ascii_case(of.label.trim())
                        }) {
                            existing.value = ov_val.to_string();
                            existing.publish_public = true;
                        } else if let Some(existing) =
                            eff_fields.iter_mut().find(|pf| pf.kind == of.kind)
                        {
                            existing.value = ov_val.to_string();
                            existing.publish_public = true;
                        } else {
                            eff_fields.push(ProfileFieldItem {
                                kind: of.kind,
                                label: of.label.trim().to_string(),
                                value: ov_val.to_string(),
                                publish_public: true,
                            });
                        }
                    }
                }
            }
            let vcard_opt = if !eff_fields.is_empty() || !eff_bio.is_empty() {
                Some(intro::checked_fields_to_vcard(&eff_name, &eff_bio, &eff_fields))
            } else {
                None
            };
            let bio_opt = (!eff_bio.is_empty()).then_some(eff_bio);
            (eff_name, bio_opt, vcard_opt)
        };

        let (name_a, bio_a, vcard_a) = compute_chosen_fields(&addr_a);
        let (name_b, bio_b, vcard_b) = compute_chosen_fields(&addr_b);

        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let mut touched_weaves = Vec::new();
        let (peer_assoc, self_weak, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let make_id_item = |addr: String, display_name: String| {
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("SubverseIdentity")),
                    (fit!("address"), addr.fit()),
                    (fit!("display_name"), display_name.fit()),
                ])
                .fit()
            };
            let mut party_a = match resolve_intro_party_locked(
                &self.db_path,
                &keys,
                &guard,
                &make_id_item(addr_a, name_a),
            ) {
                Ok(p) => p,
                Err(e) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(e),
                        stack_depth: d,
                    };
                }
            };
            party_a.bio = bio_a;
            party_a.vcard = vcard_a;
            let mut party_b = match resolve_intro_party_locked(
                &self.db_path,
                &keys,
                &guard,
                &make_id_item(addr_b, name_b),
            ) {
                Ok(p) => p,
                Err(e) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(e),
                        stack_depth: d,
                    };
                }
            };
            party_b.bio = bio_b;
            party_b.vcard = vcard_b;
            if let Err(e) = send_brokered_introduction_locked(
                &self.db_path,
                &keys,
                &mut guard,
                &party_a,
                &party_b,
                note.as_deref(),
                &mut writes,
                &mut watchers,
                &mut touched_weaves,
            ) {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(e),
                    stack_depth: d,
                };
            }
            (guard.peer_assoc.clone(), guard.self_ref.clone(), d)
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_unwatched_contact_profiles(&node_arc);
            node_arc.wake_mesh_worker();
        }
        for wid in touched_weaves {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn update_contact_trust(
        &self,
        peer_address: String,
        local_name: String,
        intro_policy: IntroPolicy,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let Some(prov) = self.contact_provenance(peer_address) else {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Contact not found in trust graph.".to_string()),
                stack_depth: d,
            };
        };
        let target_addr = prov.address.clone();
        let introducer_addr = prov
            .introduced_by_address
            .unwrap_or_else(|| keys.root_address.clone());
        let trimmed_local = local_name.trim().to_string();
        if !trimmed_local.is_empty() {
            let cur = self.identity_profile(target_addr.clone());
            if trimmed_local != cur.public_display_name.trim() || cur.has_overlay {
                let _ = self.write_contact_identity_assertion_sync(
                    &keys,
                    &target_addr,
                    &trimmed_local,
                    &cur.overlay_bio,
                    &cur.overlay_fields,
                );
            }
        }
        let eff_name = if trimmed_local.is_empty() {
            prov.local_name
        } else {
            trimmed_local
        };

        let mut writes = Vec::new();
        let (peer_assoc, touched_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let edge_item = build_introduced_edge_item(
                &introducer_addr,
                &target_addr,
                &prov.method,
                intro_policy,
                &eff_name,
                now_epoch_ms(),
            );
            queue_role_write(&keys, &mut guard, "contacts", edge_item, &mut writes);

            if let Some(c) = guard
                .persona_contacts
                .entry(keys.root_address.clone())
                .or_default()
                .get_mut(&target_addr)
            {
                c.device_name = eff_name.clone();
                let c_item = build_peer_contact_item(c);
                queue_role_write(&keys, &mut guard, "contacts", c_item, &mut writes);
            }
            if keys.root_address == guard.active_root_address {
                if let Some(c) = guard.contacts.get_mut(&target_addr) {
                    c.device_name = eff_name.clone();
                }
            }

            let wid = find_peer_weave_id(&guard.weaves, &target_addr, &keys.root_address)
                .unwrap_or_else(|| {
                    peer_weave_id_for_persona(keys.persona_index, &keys.root_address, &target_addr)
                });
            let twid = if let Some(w) = guard.weaves.get_mut(&wid) {
                w.summary.title = eff_name;
                queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                Some(wid)
            } else {
                None
            };
            (guard.peer_assoc.clone(), twid, d)
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(wid) = touched_wid {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn device_pair_status(&self) -> PairDeviceStage {
        self.inner.lock().unwrap().pair_session.stage.clone()
    }

    pub fn cancel_device_pairing(&self) {
        {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession::default();
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
    }

    pub fn device_delegation_info(&self) -> DeviceDelegationInfo {
        let keys = self.keys_snapshot();
        let vault_len = self.inner.lock().unwrap().vault_devices.len();
        DeviceDelegationInfo {
            root_address: keys.root_address,
            device_slot_hex: keys.device_slot_hex,
            child_hash_b64: encode_b64(&keys.child_hash),
            hop_depth: keys.hop_depth,
            known_device_count: keys.known_device_slots.len().max(vault_len) as u32,
            can_upgrade_to_direct: keys.provisioned && keys.hop_depth > 1,
            supports_chain_delegation: true,
        }
    }

    pub fn known_devices(&self) -> Vec<VaultDeviceInfo> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return Vec::new();
        }
        let mut records: HashMap<String, VaultDeviceRecord> = {
            let guard = self.inner.lock().unwrap();
            let mut m = guard.vault_devices.clone();
            if !keys.device_slot_hex.is_empty() && !m.contains_key(&keys.device_slot_hex) {
                m.insert(
                    keys.device_slot_hex.clone(),
                    VaultDeviceRecord {
                        device_slot_hex: keys.device_slot_hex.clone(),
                        child_hash_b64: encode_b64(&keys.child_hash),
                        device_name: guard.device_name.clone(),
                        hop_depth: keys.hop_depth.max(1),
                        updated_at_ms: 0,
                        slot_path: keys.slot_path.clone(),
                        working_pk: (keys.author_pk != [0u8; 32]).then_some(keys.author_pk),
                        working_dh_pk: (keys.working_dh_pk != [0u8; 32])
                            .then_some(keys.working_dh_pk),
                    },
                );
            }
            m
        };
        for slot in &keys.known_device_slots {
            if !slot.is_empty() && !records.contains_key(slot) {
                records.insert(
                    slot.clone(),
                    VaultDeviceRecord {
                        device_slot_hex: slot.clone(),
                        child_hash_b64: String::new(),
                        device_name: format!("Device {}", &slot[..8.min(slot.len())]),
                        hop_depth: 1,
                        updated_at_ms: 0,
                        slot_path: Vec::new(),
                        working_pk: None,
                        working_dh_pk: None,
                    },
                );
            }
        }
        let shared = kcats_db::open_shared_store(&self.db_path).ok();
        let store_guard = shared.as_ref().map(|s| kcats_db::lock_shared_store(s));
        let mut out: Vec<VaultDeviceInfo> = records
            .into_values()
            .map(|r| {
                let is_revoked = store_guard
                    .as_ref()
                    .and_then(|st| {
                        decode_digest_32(&r.child_hash_b64)
                            .ok()
                            .and_then(|ch| st.is_key_revoked(&keys.root_id_bytes, &ch).ok())
                    })
                    .unwrap_or(false);
                VaultDeviceInfo {
                    is_current_device: r.device_slot_hex == keys.device_slot_hex,
                    device_slot_hex: r.device_slot_hex,
                    child_hash_b64: r.child_hash_b64,
                    device_name: r.device_name,
                    hop_depth: r.hop_depth,
                    is_revoked,
                    updated_at_ms: r.updated_at_ms,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_current_device
                .cmp(&a.is_current_device)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| a.device_slot_hex.cmp(&b.device_slot_hex))
        });
        out
    }

    pub fn start_pair_new_device(&self) -> PairDeviceStage {
        let keys = self.keys_snapshot();
        if keys.provisioned {
            return PairDeviceStage::Failed {
                message: "This device already has an active Subverse identity.".to_string(),
            };
        }
        let secret_k = match seed::os_csprng_32() {
            Ok(sk) => *sk,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let ephem_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let wk_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let wdh_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let (ephem_dh_sk, ephem_dh_pk) = kem_keypair_from_seed(&*ephem_seed);
        let (new_working_sk, new_working_pk) = signing_keypair_from_seed(&*wk_seed);
        let (new_working_dh_sk, new_working_dh_pk) = kem_keypair_from_seed(&*wdh_seed);
        let new_device_slot = derive_device_slot_from_pubkey(&new_working_pk);

        let session_id = hex::encode(&secret_k[..8]);
        let expires_at_ms = now_epoch_ms() + intro::QR_TTL_MS;
        let mesh = self.peer_mesh_status();
        let mut dial_hints: Vec<String> = Vec::new();
        {
            let g = self.inner.lock().unwrap();
            if let Some(r) = g.saved_relays.first() {
                dial_hints.push(r.clone());
            } else if self.use_default_relay {
                if let Some(r) = crate::mesh_watchers::configured_default_relay_multiaddrs().into_iter().next() {
                    dial_hints.push(r);
                }
            }
        }
        for addr in &mesh.listen_addrs {
            if dial_hints.len() >= 2 {
                break;
            }
            if addr.contains("/p2p-circuit") {
                dial_hints.push(addr.clone());
            } else if !mesh.peer_id.is_empty() && !addr.contains("/p2p/") {
                dial_hints.push(format!("{addr}/p2p/{}", mesh.peer_id));
            } else {
                dial_hints.push(addr.clone());
            }
        }

        let qr_payload =
            intro::encode_pair_qr_payload(&new_working_pk, &ephem_dh_pk, &secret_k, &dial_hints);
        let stage = PairDeviceStage::WaitingForExistingDevice {
            session_id: session_id.clone(),
            qr_payload,
            expires_at_ms,
        };

        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession {
                session_id: session_id.clone(),
                stage: stage.clone(),
                secret_k: Some(secret_k),
                ephemeral_dh_sk: Some(ephem_dh_sk),
                pair_shared_key: None,
                new_working_sk: Some(new_working_sk),
                new_working_pk: Some(new_working_pk),
                new_working_dh_sk: Some(new_working_dh_sk),
                new_working_dh_pk: Some(new_working_dh_pk),
                new_device_slot: Some(new_device_slot),
                peer_ephemeral_dh_pub: None,
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_pair_new_device_watcher(&node_arc, session_id, secret_k);
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
        stage
    }

    pub fn submit_scanned_pair_qr(&self, qr_payload: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Set up your identity on this device before authorizing another device."
                        .to_string(),
                ),
                stack_depth: depth,
            };
        }
        let decoded = match intro::decode_pair_qr_payload(&qr_payload) {
            Ok(d) => d,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let (peer_assoc, auth_name, saved_relays) = {
            let guard = self.inner.lock().unwrap();
            (
                guard.peer_assoc.clone(),
                guard.device_name.clone(),
                guard.saved_relays.clone(),
            )
        };
        let db_path = self.db_path.clone();
        let hints = decoded.dial_hints.clone();
        let secret_k = decoded.secret_k;
        let exp_wpk_hash = decoded.new_working_pk_hash;
        let exp_ekem_hash = decoded.new_ephem_kem_hash;
        let peer_assoc_hello = peer_assoc.clone();
        let db_path_hello = db_path.clone();
        let hints_hello = hints.clone();

        let hello_res: Result<(Vec<u8>, Vec<u8>), String> = block_on_tokio(async move {
            for hint in &hints_hello {
                if hint.contains("/p2p-circuit") || hint.contains("/p2p/") {
                    let _ = kcats_p2p::peer_connect(peer_assoc_hello.clone(), hint.clone().fit())
                        .into_future()
                        .await;
                } else {
                    let _ = kcats_p2p::peer_relay(peer_assoc_hello.clone(), hint.clone().fit())
                        .into_future()
                        .await;
                }
            }
            let rv_hello = intro::derive_qr_rendezvous_channel(&secret_k, b"pair-new-to-auth");
            let hello_cap = StreamReadCap {
                stream_id: rv_hello.stream_id.clone(),
                pubkey: rv_hello.signing_pk,
                script_hash: None,
                root_id: None,
                key: Some(rv_hello.stream_key),
                secret: Some(rv_hello.stream_secret),
            };
            let _ = register_read_cap_in_store(&db_path_hello, &hello_cap);
            let stream_out = follow_and_watch_stream_nodes(
                &db_path_hello,
                peer_assoc_hello.clone(),
                hello_cap.to_watch_spec(0, true),
                &hello_cap.stream_id,
                0,
            )
            .await
            .map_err(|e| format!("Failed watching device pairing channel: {e}"))?;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            while let Some(ev_item) = recv_rendezvous_with_resync_slice(
                &stream_out.receiver,
                &peer_assoc_hello,
                &hello_cap,
                deadline,
                Duration::from_millis(600),
            )
            .await
            {
                let Some(entries) = extract_assoc_entries(&ev_item) else {
                    continue;
                };
                if entries.get("type").and_then(item_as_str).as_deref() != Some("PairHello") {
                    continue;
                }
                let Some(wpk) = entries.get("new_working_pk").and_then(extract_var_bytes) else {
                    continue;
                };
                let Some(ekem) = entries.get("new_ephem_kem_pk").and_then(extract_var_bytes) else {
                    continue;
                };
                let wpk_h: [u8; 32] = Sha256::digest(&wpk).into();
                let ekem_h: [u8; 32] = Sha256::digest(&ekem).into();
                if wpk_h == exp_wpk_hash && ekem_h == exp_ekem_hash {
                    return Ok((wpk, ekem));
                }
            }
            Err("Timed out fetching new device PQ keys over LAN/relay.".to_string())
        });

        let (new_working_pk, new_ephem_kem_pk) = match hello_res {
            Ok(pair) => pair,
            Err(msg) => {
                self.inner.lock().unwrap().pair_session.stage = PairDeviceStage::Failed {
                    message: msg.clone(),
                };
                self.host.on_event(NodeEvent::DevicePairChanged);
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let (kem_ct, mut kem_ss) = match kem_encapsulate(&new_ephem_kem_pk, b"subverse-pair2-kem") {
            Ok(v) => v,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg.to_string()),
                    stack_depth: depth,
                };
            }
        };
        let pair_shared_key =
            intro::derive_qr_kem_psk_key(&kem_ss, &decoded.secret_k, b"pair-master-v2");
        kem_ss.zeroize();

        let session_id = hex::encode(&decoded.secret_k[..8]);
        let (sas_emoji, sas_code) = intro::derive_pair_sas(
            &decoded.secret_k,
            &keys.root_id_bytes,
            &new_working_pk,
        );
        let stage = PairDeviceStage::Confirming {
            session_id: session_id.clone(),
            peer_device_name: "New Device".to_string(),
            sas_emoji,
            sas_code,
            is_authorizer: true,
        };

        {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession {
                session_id,
                stage,
                secret_k: Some(decoded.secret_k),
                ephemeral_dh_sk: None,
                pair_shared_key: Some(pair_shared_key),
                new_working_sk: None,
                new_working_pk: Some(new_working_pk.clone()),
                new_working_dh_sk: None,
                new_working_dh_pk: None,
                new_device_slot: Some(derive_device_slot_from_pubkey(&new_working_pk)),
                peer_ephemeral_dh_pub: Some(new_ephem_kem_pk),
                watcher_abort: None,
            };
        }

        let offer_pt = serde_json::json!({
            "root_address": keys.root_address,
            "authorizer_device_name": auth_name,
            "authorizer_slot": keys.device_slot_hex,
            "saved_relays": saved_relays,
        })
        .to_string();
        let ct = match intro::seal_qr_keyed_envelope(
            &pair_shared_key,
            b"pair-offer-v2",
            offer_pt.as_bytes(),
        ) {
            Ok(c) => c,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let rv_auth =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"pair-auth-to-new");
        let write_res = block_on_tokio(async move {
            let cap =
                derive_write_cap_from_parts(rv_auth.stream_secret, rv_auth.signing_sk, None);
            let _ = register_write_cap_in_store(&db_path, &cap);
            let offer_item = assoc::Association::derive_iter([
                (fit!("type"), fit!("PairOffer")),
                (fit!("kem_ciphertext"), kem_ct.fit()),
                (fit!("ciphertext"), ct.fit()),
            ])
            .fit();
            let res = put_items_to_write_stream_async(&peer_assoc, &cap, &[offer_item]).await;
            if res.is_ok() {
                kcats_p2p::peer_push_head_to_dial_hints(&peer_assoc, &hints, &cap.stream_id);
            }
            res
        });

        if let Err(msg) = write_res {
            self.inner.lock().unwrap().pair_session.stage = PairDeviceStage::Failed {
                message: msg.clone(),
            };
            self.host.on_event(NodeEvent::DevicePairChanged);
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn confirm_device_pairing(&self, session_id: String) -> EvalOutcome {
        let keys = {
            let g = self.inner.lock().unwrap();
            g.personas_order
                .first()
                .and_then(|r| g.personas_keys.get(r).cloned())
                .unwrap_or_else(|| self.keys_snapshot())
        };
        if !keys.provisioned {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: d,
            };
        }
        let (peer_assoc, pair_shared_key, secret_k, new_working_pk, new_slot, saved_relays, disp_name, personas_list, next_idx, self_weak, depth) = {
            let guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            if guard.pair_session.session_id != session_id
                || !matches!(
                    guard.pair_session.stage,
                    PairDeviceStage::Confirming { is_authorizer: true, .. }
                )
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No matching device pairing awaiting approval.".to_string()),
                    stack_depth: d,
                };
            }
            let (Some(shared_k), Some(sk), Some(nwpk), Some(nslot)) = (
                guard.pair_session.pair_shared_key,
                guard.pair_session.secret_k,
                guard.pair_session.new_working_pk.clone(),
                guard.pair_session.new_device_slot.clone(),
            ) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Incomplete pairing session state.".to_string()),
                    stack_depth: d,
                };
            };
            let anchor_disp = guard
                .persona_profiles
                .get(&keys.root_address)
                .map(|p| p.display_name.clone())
                .unwrap_or_else(|| guard.public_identity.display_name.clone());
            let plist: Vec<PairGrantPersonaMeta> = guard
                .drawer_state
                .as_ref()
                .map(|d| {
                    d.normalized_personas()
                        .into_iter()
                        .map(|p| {
                            let grant_edn = if p.index > 0 && !p.deleg_bundle_edn.is_empty() {
                                build_kcats_chain_grant(&p.deleg_bundle_edn, &nwpk)
                                    .map(|v| v.0)
                                    .unwrap_or_default()
                            } else {
                                String::new()
                            };
                            PairGrantPersonaMeta {
                                index: p.index,
                                is_anonymous: p.is_anonymous,
                                cold_derived: p.cold_derived,
                                label: p.label.clone(),
                                avatar_glyph: p.avatar_glyph.clone(),
                                root_address: p.root_address.clone(),
                                root_published: p.root_published,
                                root_pk: p.root_pk.clone(),
                                grant_edn,
                                persona_dh_sk: p.persona_dh_sk,
                                persona_dh_pk: p.persona_dh_pk.clone(),
                                persona_group_secret: p.persona_group_secret,
                                persona_slot_key: p.persona_slot_key,
                                cold_recovery_box: p.cold_recovery_box.clone(),
                            }
                        })
                        .collect()
                })
                .unwrap_or_default();
            let nidx = guard
                .drawer_state
                .as_ref()
                .map(|d| d.next_persona_index)
                .unwrap_or(1);
            (
                guard.peer_assoc.clone(),
                shared_k,
                sk,
                nwpk,
                nslot,
                guard.saved_relays.clone(),
                anchor_disp,
                plist,
                nidx,
                guard.self_ref.clone(),
                d,
            )
        };

        let (grant_edn, _child_hash, grant_hop_depth) =
            match build_kcats_chain_grant(&keys.deleg_bundle_edn, &new_working_pk) {
                Ok(v) => v,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        // Best-effort sync of latest root head (e.g. prior delegations/revocations) before assigning child.
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), keys.root_address.clone().fit()),
            (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(400)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());
        let root_tree_size = stream_tree_size_in_store(&self.db_path, &keys.root_address).max(1);

        // Allocate deterministic child slot path from authorizer's slot tree.
        let (assigned_slot_path, assigned_device_slot, updated_drawer_counter) = {
            let mut guard = self.inner.lock().unwrap();
            let base_path = guard
                .drawer_state
                .as_ref()
                .map(|d| {
                    if d.slot_path.is_empty() {
                        vec![0u32]
                    } else {
                        d.slot_path.clone()
                    }
                })
                .unwrap_or_else(|| vec![0u32]);
            let mut child_idx = guard
                .drawer_state
                .as_ref()
                .map(|d| d.pair_child_counter)
                .unwrap_or(0);
            let mut candidate_path = base_path.clone();
            candidate_path.push(child_idx);
            let mut candidate_slot =
                seed::derive_slot_hex_for_path(&keys.slot_token_key, &candidate_path);
            while keys.base_known_device_slots.contains(&candidate_slot) && child_idx < 1024 {
                child_idx = child_idx.saturating_add(1);
                candidate_path = base_path.clone();
                candidate_path.push(child_idx);
                candidate_slot =
                    seed::derive_slot_hex_for_path(&keys.slot_token_key, &candidate_path);
            }
            if let Some(ref mut dr) = guard.drawer_state {
                dr.pair_child_counter = child_idx.saturating_add(1);
            }
            (candidate_path, candidate_slot, child_idx.saturating_add(1))
        };
        let _ = new_slot;
        let new_slot = assigned_device_slot.clone();

        let mut merged_slots = keys.base_known_device_slots.clone();
        if !merged_slots.contains(&new_slot) {
            merged_slots.push(new_slot.clone());
        }

        let payload = PairGrantPayload {
            grant_edn,
            root_pk: keys.root_pk.clone(),
            vault_master_secret: keys.vault_master_secret,
            cold_recovery_dh_pk: keys.cold_recovery_dh_pk.clone(),
            slot_token_key: keys.slot_token_key,
            assigned_device_slot,
            assigned_slot_path,
            vault_epoch: keys.vault_epoch,
            historical_vault_secrets: keys.historical_vault_secrets.clone(),
            persona0_group_secret: keys.persona_group_secret,
            persona0_slot_key: keys.persona_slot_key,
            persona_dh_sk: keys.dh_secret,
            persona_dh_pk: keys.dh_public.clone(),
            known_device_slots: merged_slots.clone(),
            saved_relays,
            display_name: disp_name,
            root_tree_size,
            personas: personas_list,
            next_persona_index: next_idx,
        };
        let payload_json = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(e) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Failed serializing pair grant: {e}")),
                    stack_depth: depth,
                };
            }
        };
        let ct = match intro::seal_qr_keyed_envelope(
            &pair_shared_key,
            b"pair-grant-v2",
            &payload_json,
        ) {
            Ok(c) => c,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let rv_auth = intro::derive_qr_rendezvous_channel(&secret_k, b"pair-auth-to-new");
        let grant_cap =
            derive_write_cap_from_parts(rv_auth.stream_secret, rv_auth.signing_sk, None);
        let _ = register_write_cap_in_store(&self.db_path, &grant_cap);
        let grant_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("PairGrant")),
            (fit!("ciphertext"), ct.fit()),
        ])
        .fit();
        if let Err(msg) =
            block_on_tokio(put_items_to_write_stream_async(&peer_assoc, &grant_cap, &[grant_msg]))
        {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&self.host, &self.db_path) {
            dr.known_device_slots = merged_slots.clone();
            dr.pair_child_counter = updated_drawer_counter;
            let _ = save_drawer_state(&self.host, &self.db_path, &dr);
        }
        {
            let mut kw = self.keys.write().unwrap();
            kw.base_known_device_slots = merged_slots.clone();
            let p_slot = seed::derive_persona_device_slot_with_key(
                &kw.persona_slot_key,
                &new_slot,
                kw.persona_index,
            );
            if !p_slot.is_empty() && !kw.known_device_slots.contains(&p_slot) {
                kw.known_device_slots.push(p_slot);
            }
        }
        let own_vault_writes = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ref mut dr) = guard.drawer_state {
                dr.known_device_slots = merged_slots.clone();
            }
            for pk in guard.personas_keys.values_mut() {
                pk.base_known_device_slots = merged_slots.clone();
                let ps = seed::derive_persona_device_slot_with_key(
                    &pk.persona_slot_key,
                    &new_slot,
                    pk.persona_index,
                );
                if !ps.is_empty() && !pk.known_device_slots.contains(&ps) {
                    pk.known_device_slots.push(ps);
                }
            }
            let anchor_k = guard
                .personas_order
                .first()
                .and_then(|r| guard.personas_keys.get(r).cloned())
                .unwrap_or_else(|| keys.clone());
            let mut vw = Vec::new();
            maybe_queue_own_vault_device_write(&anchor_k, &mut guard, &mut vw);
            guard.pair_session.abort_and_zeroize();
            guard.pair_session.stage = PairDeviceStage::Completed {
                root_address: keys.root_address.clone(),
                hop_depth: grant_hop_depth,
            };
            vw
        };
        flush_pending_writes_sync(&peer_assoc, own_vault_writes);

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            attach_sibling_device_slot(&node_arc, &new_slot);
            block_on_tokio(sync_device_manifest_async(&node_arc));
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn upgrade_delegation_with_mnemonic(&self, phrase: String, passphrase: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let (anchor_keys, depth) = {
            let g = self.inner.lock().unwrap();
            let ak = g
                .personas_order
                .first()
                .and_then(|r| g.personas_keys.get(r))
                .cloned()
                .unwrap_or_else(|| keys.clone());
            (ak, g.env.stack.len() as u32)
        };
        if !anchor_keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: depth,
            };
        }
        let (words, _ent) = match seed::validate_and_decode_mnemonic(&phrase) {
            Ok(p) => p,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (raw_root_sk, root_pk) = slh_dsa_keypair_from_seed(&*hierarchy.root_sk_seed);
        let root_sk = Zeroizing::new(raw_root_sk);
        let (raw_cold_sk, _) = kem_keypair_from_seed(&*hierarchy.cold_recovery_dh_seed);
        let cold_sk = Zeroizing::new(raw_cold_sk);

        let (new_bundle_edn, new_lock_edn, new_signer_edn, derived_root_id, derived_child_hash) =
            match build_kcats_delegated_bundle(
                &root_pk,
                &*root_sk,
                &anchor_keys.author_pk,
                &anchor_keys.author_sk,
            ) {
                Ok(v) => v,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };
        if derived_root_id != anchor_keys.root_id_bytes || root_pk != anchor_keys.root_pk {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Recovery phrase does not match this Subverse identity.".to_string(),
                ),
                stack_depth: depth,
            };
        }
        if anchor_keys.child_hash != [0u8; 32] && derived_child_hash != anchor_keys.child_hash {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Upgraded child key hash mismatch for this device key.".to_string(),
                ),
                stack_depth: depth,
            };
        }

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        // Best-effort sync of latest root head (e.g. to pull prior revocations) before publishing 1-hop delegation
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &anchor_keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), anchor_keys.root_address.clone().fit()),
            (fit!("root-id"), anchor_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), anchor_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(600)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());

        let mut upgraded_personas: HashMap<String, (String, String, String, [u8; 32])> =
            HashMap::new();
        upgraded_personas.insert(
            anchor_keys.root_address.clone(),
            (
                new_bundle_edn.clone(),
                new_lock_edn.clone(),
                new_signer_edn.clone(),
                derived_child_hash,
            ),
        );

        let updated_drawer_opt =
            if let Some((mut dr, _)) = load_or_migrate_drawer_state(&self.host, &self.db_path) {
            let mut norm = dr.normalized_personas();
            for rec in &mut norm {
                if rec.index == 0 {
                    rec.deleg_bundle_edn = new_bundle_edn.clone();
                    rec.hop_depth = 1;
                    rec.child_hash = derived_child_hash;
                    upgraded_personas.insert(
                        rec.root_address.clone(),
                        (
                            new_bundle_edn.clone(),
                            new_lock_edn.clone(),
                            new_signer_edn.clone(),
                            derived_child_hash,
                        ),
                    );
                } else if !rec.cold_derived && !rec.cold_recovery_box.is_empty() {
                    if let Ok((p_rsk, p_rpk)) = derive_hot_persona_root_keypair_from_cold_box(
                        &*cold_sk,
                        rec.index,
                        &rec.cold_recovery_box,
                    ) {
                        if let Ok((pb, pl, ps, _psh, pch)) = build_kcats_delegated_bundle(
                            &p_rpk,
                            &*p_rsk,
                            &rec.working_pk,
                            &rec.working_sk,
                        ) {
                            rec.deleg_bundle_edn = pb.clone();
                            rec.hop_depth = 1;
                            rec.child_hash = pch;
                            upgraded_personas.insert(rec.root_address.clone(), (pb, pl, ps, pch));
                        }
                    }
                }
            }
            dr.personas = norm;
            dr.sync_legacy_fields_from_active();
            if let Err(msg) = save_drawer_state(&self.host, &self.db_path, &dr) {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
            Some(dr)
        } else {
            let mem_recs: Vec<seed::PersistedPersonaRecord> = self
                .inner
                .lock()
                .unwrap()
                .persona_records
                .values()
                .cloned()
                .collect();
            for rec in &mem_recs {
                if rec.index > 0 && !rec.cold_derived && !rec.cold_recovery_box.is_empty() {
                    if let Ok((p_rsk, p_rpk)) = derive_hot_persona_root_keypair_from_cold_box(
                        &*cold_sk,
                        rec.index,
                        &rec.cold_recovery_box,
                    ) {
                        if let Ok((pb, pl, ps, _psh, pch)) = build_kcats_delegated_bundle(
                            &p_rpk,
                            &*p_rsk,
                            &rec.working_pk,
                            &rec.working_sk,
                        ) {
                            upgraded_personas.insert(rec.root_address.clone(), (pb, pl, ps, pch));
                        }
                    }
                }
            }
            None
        };
        drop(cold_sk);
        drop(root_sk);
        drop(master_seed);

        // Upgrade in-place keystore & stream_keyring for ALL local writable script-authenticated streams!
        let mut sids_with_auth: Vec<(String, String, String)> = Vec::new();
        let mut upgraded_vault_writes = Vec::new();
        let upgraded_bundles: Vec<String> = upgraded_personas
            .values()
            .map(|(pb, _, _, _)| pb.clone())
            .collect();
        {
            let mut guard = self.inner.lock().unwrap();
            if let Some(dr) = updated_drawer_opt {
                guard.drawer_state = Some(dr);
            } else if let Some(ref mut gdr) = guard.drawer_state {
                let mut norm = gdr.normalized_personas();
                for rec in &mut norm {
                    if let Some((pb, _, _, pch)) = upgraded_personas.get(&rec.root_address) {
                        rec.deleg_bundle_edn = pb.clone();
                        rec.hop_depth = 1;
                        rec.child_hash = *pch;
                    }
                }
                gdr.personas = norm;
                gdr.sync_legacy_fields_from_active();
            }
            for (proot, (pb, pl, ps, pch)) in &upgraded_personas {
                if let Some(pr) = guard.persona_records.get_mut(proot) {
                    pr.deleg_bundle_edn = pb.clone();
                    pr.hop_depth = 1;
                    pr.child_hash = *pch;
                }
                if let Some(pk) = guard.personas_keys.get_mut(proot) {
                    pk.deleg_bundle_edn = pb.clone();
                    pk.deleg_lock_edn = pl.clone();
                    pk.deleg_signer_edn = ps.clone();
                    pk.hop_depth = 1;
                    pk.supports_chain_delegation = true;
                    pk.child_hash = *pch;
                    if let Some((_, _, rid)) = pk.vault_cap.script_auth {
                        pk.vault_cap.script_auth = Some((pl.clone(), ps.clone(), rid));
                    }
                    sids_with_auth.push((pk.vault_cap.stream_id.clone(), pl.clone(), ps.clone()));
                    sids_with_auth.push((
                        derive_profile_stream_id_for_slot(&pk.root_id_bytes, &pk.device_slot_hex),
                        pl.clone(),
                        ps.clone(),
                    ));
                }
                if let Some(rcaps) = guard.persona_role_caps.get_mut(proot) {
                    for cap in rcaps.values_mut() {
                        sids_with_auth.push((cap.stream_id.clone(), pl.clone(), ps.clone()));
                        if let Some((_, _, rid)) = cap.script_auth {
                            cap.script_auth = Some((pl.clone(), ps.clone(), rid));
                        }
                    }
                }
            }
            for w in guard.weaves.values_mut() {
                let auth_opt = w
                    .owner_root
                    .as_deref()
                    .and_then(|r| upgraded_personas.get(r))
                    .or_else(|| upgraded_personas.get(&anchor_keys.root_address));
                if let Some((_, pl, ps, _)) = auth_opt {
                    for ocap in &mut w.output_caps {
                        sids_with_auth.push((ocap.stream_id.clone(), pl.clone(), ps.clone()));
                        if let Some((_, _, rid)) = ocap.script_auth {
                            ocap.script_auth = Some((pl.clone(), ps.clone(), rid));
                        }
                    }
                }
            }
            let active_root_now = guard.active_root_address.clone();
            if let Some(active_pk) = guard.personas_keys.get(&active_root_now).cloned() {
                let mut kw = self.keys.write().unwrap();
                *kw = active_pk;
            }
            if let Some(active_rcaps) = guard.persona_role_caps.get(&active_root_now).cloned() {
                guard.role_caps = active_rcaps;
            }
            if let Some(mcap) = guard.role_caps.get("media").cloned() {
                guard.media_index_pipe = block_on_tokio(
                    kcats_p2p::stream_open(peer_assoc.clone(), mcap.to_open_opts()).into_future(),
                )
                .ok();
            }
            let anchor_keys_after = guard
                .personas_keys
                .get(&anchor_keys.root_address)
                .cloned()
                .unwrap_or_else(|| anchor_keys.clone());
            maybe_queue_own_vault_device_write(
                &anchor_keys_after,
                &mut guard,
                &mut upgraded_vault_writes,
            );
        }
        flush_pending_writes_sync(&peer_assoc, upgraded_vault_writes);
        if let Ok(shared) = kcats_db::open_shared_store(&self.db_path) {
            {
        let store = kcats_db::lock_shared_store(&shared);
                for pb in &upgraded_bundles {
                    for (h, l_edn) in build_lock_preimage_map_from_bundle_edn(pb) {
                        let _ = store.put_lock_script(&h, &l_edn);
                    }
                }
                for (sid, pl, ps) in &sids_with_auth {
                    if store.stream_info(sid).is_ok() {
                        let _ = store.put_script_keyring(sid, Some(pl.as_str()), Some(ps.as_str()));
                    }
                }
            }
        }

        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn revoke_device_with_mnemonic(
        &self,
        phrase: String,
        passphrase: String,
        target_child_hash_b64: String,
        reason: Option<String>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let (anchor_keys, depth) = {
            let g = self.inner.lock().unwrap();
            let ak = g
                .personas_order
                .first()
                .and_then(|r| g.personas_keys.get(r))
                .cloned()
                .unwrap_or_else(|| keys.clone());
            (ak, g.env.stack.len() as u32)
        };
        if !anchor_keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: depth,
            };
        }
        let Ok(target_hash) = decode_digest_32(target_child_hash_b64.trim()) else {
            return EvalOutcome {
                ok: false,
                error_message: Some("Invalid 32-byte target child hash.".to_string()),
                stack_depth: depth,
            };
        };
        let (words, _ent) = match seed::validate_and_decode_mnemonic(&phrase) {
            Ok(p) => p,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (raw_root_sk, root_pk) = slh_dsa_keypair_from_seed(&*hierarchy.root_sk_seed);
        let root_sk = Zeroizing::new(raw_root_sk);
        let (raw_cold_sk, _) = kem_keypair_from_seed(&*hierarchy.cold_recovery_dh_seed);
        let cold_sk = Zeroizing::new(raw_cold_sk);

        if root_pk != anchor_keys.root_pk {
            return EvalOutcome {
                ok: false,
                error_message: Some("Recovery phrase does not match this Subverse root.".to_string()),
                stack_depth: depth,
            };
        }

        let (peer_assoc, published_hot_personas) = {
            let g = self.inner.lock().unwrap();
            let hot = g
                .persona_records
                .values()
                .filter(|rec| rec.index > 0 && rec.root_published && !rec.cold_recovery_box.is_empty())
                .cloned()
                .collect::<Vec<_>>();
            (g.peer_assoc.clone(), hot)
        };
        // Best-effort sync of latest root head before appending a revocation so we never fork root_address.
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &anchor_keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), anchor_keys.root_address.clone().fit()),
            (fit!("root-id"), anchor_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), anchor_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(600)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());

        let root_kp: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("slh-dsa-key")),
            (fit!("algorithm"), "slh-dsa-sha2-192s".to_string().fit()),
            (fit!("public"), root_pk.clone().fit()),
            (fit!("secret"), root_sk.to_vec().fit()),
        ])
        .fit();
        let mut target_pairs = vec![
            (fit!("child-hash"), target_hash.to_vec().fit()),
        ];
        if let Some(r) = reason.filter(|s| !s.trim().is_empty()) {
            target_pairs.push((fit!("reason"), r.fit()));
        }
        let target_item: Item = assoc::Association::derive_iter(target_pairs).fit();
        let peer_assoc_for_rot = peer_assoc.clone();
        let peer_assoc_for_hot = peer_assoc.clone();
        let target_item_for_hot = target_item.clone();
        let revoke_res = block_on_tokio(async move {
            let rs = kcats_p2p::root_create(peer_assoc, root_kp)
                .into_future()
                .await
                .map_err(|e| format!("root-create failed: {e:?}"))?;
            kcats_p2p::root_revoke(rs, target_item, Item::Nothing)
                .into_future()
                .await
                .map_err(|e| format!("root-revoke failed: {e:?}"))
        });
        if revoke_res.is_ok() {
            for rec in &published_hot_personas {
                if let Ok((p_rsk, p_rpk)) = derive_hot_persona_root_keypair_from_cold_box(
                    &*cold_sk,
                    rec.index,
                    &rec.cold_recovery_box,
                ) {
                    let cur_hot_ts = stream_tree_size_in_store(&self.db_path, &rec.root_address);
                    let hot_sync = assoc::Association::derive_iter([
                        (fit!("id"), rec.root_address.clone().fit()),
                        (fit!("root-id"), rec.root_id_bytes.to_vec().fit()),
                        (fit!("script-hash"), rec.root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("timeout-ms"), Item::Int(600)),
                        (fit!("min-tree-size"), Item::Int((cur_hot_ts + 1) as i64)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc_for_hot.clone(), hot_sync).into_future(),
                    );
                    let hot_kp: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("slh-dsa-key")),
                        (fit!("algorithm"), "slh-dsa-sha2-192s".to_string().fit()),
                        (fit!("public"), p_rpk.clone().fit()),
                        (fit!("secret"), p_rsk.to_vec().fit()),
                    ])
                    .fit();
                    let pa_h = peer_assoc_for_hot.clone();
                    let ti_h = target_item_for_hot.clone();
                    let _ = block_on_tokio(async move {
                        let rs = kcats_p2p::root_create(pa_h, hot_kp)
                            .into_future()
                            .await
                            .map_err(|e| format!("hot root-create failed: {e:?}"))?;
                        kcats_p2p::root_revoke(rs, ti_h, Item::Nothing)
                            .into_future()
                            .await
                            .map_err(|e| format!("hot root-revoke failed: {e:?}"))
                    });
                    drop(p_rsk);
                }
            }
        }
        drop(cold_sk);
        drop(root_sk);
        drop(master_seed);

        match revoke_res {
            Ok(_) => {
                // Rotate the Vault epoch immediately so the revoked device cannot decrypt any future
                // VaultDevice, VaultPersona, settings, contacts, or weaves updates!
                if let Ok(new_secret_z) = seed::os_csprng_32() {
                    let new_vault_secret = *new_secret_z;
                    let (old_vault_cap, new_epoch, cold_pk, vd_snap, self_weak, anchor_root_bytes) = {
                        let g = self.inner.lock().unwrap();
                        let ak = g
                            .personas_order
                            .first()
                            .and_then(|r| g.personas_keys.get(r))
                            .cloned()
                            .unwrap_or_else(|| keys.clone());
                        (
                            ak.vault_cap.clone(),
                            ak.vault_epoch.saturating_add(1),
                            ak.cold_recovery_dh_pk,
                            g.vault_devices.clone(),
                            g.self_ref.clone(),
                            ak.root_id_bytes,
                        )
                    };
                    let rot_item_res = {
                        let shared_st = kcats_db::open_shared_store(&self.db_path).ok();
                        let st_guard = shared_st.as_ref().map(|s| kcats_db::lock_shared_store(s));
                        build_vault_epoch_rotation_item(
                            new_epoch,
                            target_child_hash_b64.trim(),
                            &new_vault_secret,
                            &cold_pk,
                            &vd_snap,
                            st_guard.as_deref(),
                            &anchor_root_bytes,
                            now_epoch_ms(),
                        )
                    };
                    if let Ok(rot_item) = rot_item_res {
                        flush_pending_writes_sync(
                            &peer_assoc_for_rot,
                            vec![(old_vault_cap, vec![rot_item])],
                        );
                        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
                            block_on_tokio(rotate_local_vault_epoch_async(
                                &node_arc,
                                new_epoch,
                                new_vault_secret,
                                true,
                            ));
                        }
                    }
                }
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(msg) => EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            },
        }
    }

    pub fn send_identity_link(
        &self,
        weave_id: String,
        other_root_address: String,
        other_dh_secret: Vec<u8>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let other_clean = other_root_address.trim().to_string();
        let other_dh_arr: [u8; 32] = match other_dh_secret.as_slice().try_into() {
            Ok(a) => a,
            Err(_) => {
                let d = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some("other_dh_secret must be 32 bytes.".to_string()),
                    stack_depth: d,
                };
            }
        };
        if keys.provisioned {
            if let Err(msg) = self.ensure_persona_root_published(&keys.root_address) {
                let d = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: d,
                };
            }
            let other_is_local = self.inner.lock().unwrap().personas_keys.contains_key(&other_clean);
            if other_is_local {
                if let Err(msg) = self.ensure_persona_root_published(&other_clean) {
                    let d = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            }
        }
        let mut writes = Vec::new();
        let (peer_assoc, resolved_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let Some(wid) = lookup_weave_id_for_active(&guard, &weave_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Unknown weave: \"{weave_id}\"")),
                    stack_depth: d,
                };
            };
            if let Err(msg) = ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: d,
                };
            }
            let w_kind = guard.weaves.get(&wid).unwrap().kind;
            match w_kind {
                WeaveKind::Peer => {
                    let peer_root = {
                        let w = guard.weaves.get(&wid).unwrap();
                        let Some(pr) = w.peer_root.clone() else {
                            return EvalOutcome {
                                ok: false,
                                error_message: Some(
                                    "Peer weave is missing peer identity.".to_string(),
                                ),
                                stack_depth: d,
                            };
                        };
                        pr
                    };
                    let nonce = seed::os_csprng_32()
                        .map(|z| *z)
                        .unwrap_or_else(|_| {
                            hkdf_derive_32(
                                &other_dh_arr,
                                b"subverse-link-intent-id-v2",
                                peer_root.as_bytes(),
                            )
                        });
                    let challenge_id = format!("link_{}", hex::encode(&nonce[..16]));
                    guard.pending_outgoing_link_seeds.insert(
                        (peer_root.clone(), other_clean.clone()),
                        Zeroizing::new(other_dh_arr),
                    );
                    let link_item: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("IdentityLinkIntent")),
                        (fit!("id"), challenge_id.fit()),
                        (fit!("current_address"), keys.root_address.clone().fit()),
                        (fit!("linked_address"), other_clean.clone().fit()),
                        (fit!("peer_address"), peer_root.fit()),
                        (fit!("sent_at"), Item::Int(now_epoch_ms())),
                    ])
                    .fit();
                    if let Some((out_cap, msg_item)) =
                        append_outbound_item_to_weave(&self.db_path, &mut guard, &wid, link_item)
                    {
                        writes.push((out_cap, vec![msg_item]));
                    }
                }
                WeaveKind::Group => {
                    let now_ms = now_epoch_ms();
                    let claim_item: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("IdentityLinkClaim")),
                        (fit!("target"), other_clean.clone().fit()),
                        (fit!("role"), fit!("persona")),
                        (fit!("sent_at"), Item::Int(now_ms)),
                    ])
                    .fit();
                    if let Some((out_cap, edge_item)) =
                        append_outbound_item_to_weave(&self.db_path, &mut guard, &wid, claim_item)
                    {
                        writes.push((out_cap, vec![edge_item]));
                    }
                    let other_keys_opt = guard.personas_keys.get(&other_clean).cloned();
                    let room_id_opt = guard.weaves.get(&wid).and_then(|w| w.room_id.clone());
                    if let (Some(other_keys), Some(room_id)) = (other_keys_opt, room_id_opt) {
                        let other_room_cap = other_keys.derive_group_room_cap(&room_id);
                        let _ = register_write_cap_in_store(&self.db_path, &other_room_cap);
                        grant_stream_to_persona(
                            &self.db_path,
                            &keys.root_address,
                            &other_room_cap.stream_id,
                        );
                        let oread = other_room_cap.to_read_cap();
                        if let Some(w) = guard.weaves.get_mut(&wid) {
                            if !w.input_caps.iter().any(|c| c.stream_id == oread.stream_id) {
                                w.input_caps.push(oread);
                            }
                        }
                        let rev_edge = build_same_actor_edge_item_ext(
                            &other_clean,
                            &keys.root_address,
                            now_ms,
                            &other_clean,
                            Some("persona"),
                            None,
                            None,
                            false,
                        );
                        writes.push((other_room_cap, vec![rev_edge]));
                    }
                    queue_verified_links_locked(
                        &self.db_path,
                        &keys,
                        &mut guard,
                        vec![(keys.root_address.clone(), other_clean.clone(), now_ms)],
                        &mut writes,
                    );
                }
                _ => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(
                            "Identity links can only be sent in a peer DM or group weave."
                                .to_string(),
                        ),
                        stack_depth: d,
                    };
                }
            }
            let is_local_linked = guard.personas_keys.contains_key(&other_clean);
            if is_local_linked {
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    if !w.linked_local_roots.contains(&other_clean) {
                        w.linked_local_roots.push(other_clean);
                    }
                }
                queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
            }
            (guard.peer_assoc.clone(), wid, d)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id: resolved_wid });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn linked_identities(&self) -> Vec<LinkedIdentityView> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return Vec::new();
        }
        let contacts_sids = {
            let guard = self.inner.lock().unwrap();
            keys.all_contacts_stream_ids(&guard.role_caps)
        };
        if contacts_sids.is_empty() {
            return Vec::new();
        }
        let Ok(shared) = kcats_db::open_shared_store(&self.db_path) else {
            return Vec::new();
        };
        let store = kcats_db::lock_shared_store(&shared);
        let Ok(mut stmt) = store.connection().prepare(
            "SELECT e._stream_id, e.source_id, e.target_id, COALESCE(json_extract(e.properties, '$.verified_at_ms'), e.timestamp * 1000)
             FROM current_edges e
             WHERE e.relation = 'same_actor_as'
             ORDER BY e.timestamp DESC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3).unwrap_or(0),
            ))
        }) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (sid, src, dst, ts) in rows.flatten() {
            if !contacts_sids.contains(&sid) {
                continue;
            }
            let s_addr = src.strip_prefix("subverse_").unwrap_or(&src).to_string();
            let t_addr = dst.strip_prefix("subverse_").unwrap_or(&dst).to_string();
            if seen.insert((s_addr.clone(), t_addr.clone())) {
                out.push(LinkedIdentityView {
                    source_address: s_addr,
                    target_address: t_addr,
                    verified_at_ms: ts,
                });
            }
        }
        out
    }

    /// Explains how `signer_address` resolves to a canonical display identity, including all
    /// members in its equivalence group and verified `same_actor_as` assertions.
    pub fn explain_identity_resolution(
        &self,
        signer_address: String,
        weave_id: Option<String>,
    ) -> IdentityResolutionView {
        let db_names = (*self.cached_identity_names()).clone();
        let raw_id_graph = self.cached_identity_link_graph();
        let guard = self.inner.lock().unwrap();
        let author_names = build_known_author_names(db_names, &guard);
        let weave_owner = weave_id
            .as_deref()
            .and_then(|wid| lookup_weave_id_flexible(&guard.weaves, wid))
            .and_then(|wid| guard.weaves.get(&wid))
            .and_then(|w| w.owner_root.clone())
            .or_else(|| Some(guard.active_root_address.clone()));
        let resolver =
            IdentityResolver::from_session(&raw_id_graph, &guard, weave_owner.as_deref());
        resolver.explain(&signer_address, &author_names)
    }

    /// Asserts a signed `same_actor_as` edge from the active persona to `target_address`
    /// (`role = "persona" | "proxy"`), writing to `weave_id` (when supplied) and to the
    /// active persona's `"contacts"` vault role stream.
    pub fn assert_identity_link(
        &self,
        weave_id: Option<String>,
        target_address: String,
        role: String,
        label: Option<String>,
    ) -> EvalOutcome {
        self.write_identity_link_assertion(
            weave_id,
            target_address,
            role,
            label,
            None,
            false,
            false,
        )
    }

    /// Revokes the active persona's `same_actor_as` assertion to `target_address` in `weave_id`
    /// (when supplied) and in the active persona's `"contacts"` vault role stream.
    pub fn revoke_identity_link(
        &self,
        weave_id: Option<String>,
        target_address: String,
    ) -> EvalOutcome {
        self.write_identity_link_assertion(
            weave_id,
            target_address,
            "persona".to_string(),
            None,
            None,
            false,
            true,
        )
    }

    pub fn starter_weaves(&self) -> Vec<StarterWeaveInfo> {
        let guard = self.inner.lock().unwrap();
        build_starter_weaves_list(&guard)
    }

    pub fn enable_battery_weave(&self, battery_id: String) -> EvalOutcome {
        self.run_weave_lifecycle_op(|keys, guard, writes, pumps, _watchers, touched, _pd, deferred| {
            enable_battery_weave_locked(
                &self.db_path,
                keys,
                guard,
                &battery_id,
                writes,
                pumps,
                touched,
                deferred,
            )
        })
    }

    pub fn pause_weave(&self, weave_id: String) -> EvalOutcome {
        self.run_weave_lifecycle_op(|keys, guard, writes, _pumps, _watchers, touched, _pd, _| {
            pause_weave_locked(keys, guard, &weave_id, writes, touched)
        })
    }

    pub fn resume_weave(&self, weave_id: String) -> EvalOutcome {
        self.run_weave_lifecycle_op(|keys, guard, writes, pumps, watchers, touched, _pd, deferred| {
            resume_weave_locked(
                &self.db_path,
                keys,
                guard,
                &weave_id,
                writes,
                pumps,
                watchers,
                touched,
                deferred,
            )
        })
    }

    pub fn set_weave_hidden(&self, weave_id: String, hidden: bool) -> EvalOutcome {
        self.run_weave_lifecycle_op(|keys, guard, writes, _pumps, _watchers, touched, _pd, _| {
            set_weave_hidden_locked(keys, guard, &weave_id, hidden, writes, touched)
        })
    }

    pub fn delete_weave(&self, weave_id: String) -> EvalOutcome {
        self.run_weave_lifecycle_op(|keys, guard, writes, _pumps, _watchers, touched, prefs_dirty, _| {
            delete_weave_locked(keys, guard, &weave_id, writes, touched, prefs_dirty)
        })
    }

    pub fn personas(&self) -> Vec<PersonaInfo> {
        self.personas_internal()
    }

    pub fn active_persona(&self) -> PersonaInfo {
        self.active_persona_internal()
    }

    pub fn weave_persona_status(&self, weave_id: String) -> Option<WeavePersonaStatus> {
        self.weave_persona_status_internal(weave_id)
    }

    pub fn active_persona_profile_draft(&self) -> ParsedProfileDraft {
        self.active_persona_profile_draft_internal()
    }

    pub fn switch_active_persona(&self, root_or_label: String) -> PersonaActionResult {
        match self.set_active_persona(root_or_label) {
            Ok(p) => PersonaActionResult {
                ok: true,
                error_message: None,
                persona: Some(p),
                weave_id: None,
            },
            Err(e) => PersonaActionResult {
                ok: false,
                error_message: Some(e),
                persona: None,
                weave_id: None,
            },
        }
    }

    pub fn select_weave_as_owner(&self, weave_id: String) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        match self.select_weave_and_act_as(weave_id) {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(e),
                stack_depth: depth,
            },
        }
    }

    pub fn create_named_persona_action(
        &self,
        display_name: String,
        avatar_glyph: Option<String>,
    ) -> PersonaActionResult {
        match self.create_named_persona(display_name, avatar_glyph) {
            Ok(p) => PersonaActionResult {
                ok: true,
                error_message: None,
                persona: Some(p),
                weave_id: None,
            },
            Err(e) => PersonaActionResult {
                ok: false,
                error_message: Some(e),
                persona: None,
                weave_id: None,
            },
        }
    }

    pub fn create_anonymous_persona_action(&self, label_hint: Option<String>) -> PersonaActionResult {
        match self.create_anonymous_persona(label_hint) {
            Ok(p) => PersonaActionResult {
                ok: true,
                error_message: None,
                persona: Some(p),
                weave_id: None,
            },
            Err(e) => PersonaActionResult {
                ok: false,
                error_message: Some(e),
                persona: None,
                weave_id: None,
            },
        }
    }

    pub fn start_fresh_anon_chat_weave(&self, existing_peer_weave_id: String) -> PersonaActionResult {
        match self.start_fresh_anon_chat(existing_peer_weave_id) {
            Ok(wid) => PersonaActionResult {
                ok: true,
                error_message: None,
                persona: Some(self.active_persona_internal()),
                weave_id: Some(wid),
            },
            Err(e) => PersonaActionResult {
                ok: false,
                error_message: Some(e),
                persona: None,
                weave_id: None,
            },
        }
    }

    pub fn link_persona_in_weave(&self, weave_id: String, target_root_address: String) -> EvalOutcome {
        self.link_local_persona_in_weave(weave_id, target_root_address)
    }

    pub fn start_qr_intro_with_choice(&self, choice: IntroIdentityChoice) -> QrIntroStage {
        match self.start_qr_introduction_as(choice) {
            Ok(st) => st,
            Err(e) => QrIntroStage::Failed { message: e },
        }
    }

    pub fn apply_profile_patch(&self, patch: PersonaProfilePatch) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        match self.apply_active_persona_profile_patch(patch) {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(e),
                stack_depth: depth,
            },
        }
    }

    /// Resolves visible `256×256` Web Mercator PNG tiles (with immediate ancestor-tile UV upscale
    /// fallback) for an interactive `UiKind::Map` viewport and lazily follows/unfollows QuadKey
    /// spatial substreams along the visible root-to-leaf pyramid.
    pub fn map_viewport_tiles(&self, query: MapViewportQuery) -> Vec<MapRenderedTile> {
        self.map_tiles.viewport_tiles(self, query)
    }

    /// Releases any dynamic QuadKey spatial substream subscriptions held by a closed `UiKind::Map` viewport.
    pub fn close_map_viewport(&self, map_id: String) {
        self.map_tiles.close_viewport(self, &map_id);
    }
}

pub(crate) fn attach_part_of_if_assoc(item: Item, focus_id: Option<&str>) -> Item {
    let Some(fid) = focus_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return item;
    };
    let Some(entries) = extract_assoc_entries(&item) else {
        return item;
    };
    if entries.contains_key("part_of") {
        return item;
    }
    let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
        .into_iter()
        .map(|(k, v)| (key_item_from_str(&k), v))
        .collect();
    pairs.push((fit!("part_of"), fid.to_string().fit()));
    assoc::Association::derive_iter(pairs).fit()
}

fn format_transfer_detail(chunks: u32, bytes: u64) -> String {
    let size_str = if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{} KB", (bytes + 512) / 1024)
    } else if bytes > 0 {
        format!("{bytes} B")
    } else {
        String::new()
    };
    if chunks > 0 && !size_str.is_empty() {
        format!(
            "{chunks} chunk{} · {size_str}",
            if chunks == 1 { "" } else { "s" }
        )
    } else if chunks > 0 {
        format!("{chunks} chunk{}", if chunks == 1 { "" } else { "s" })
    } else {
        "updated".to_string()
    }
}

fn resolve_human_sync_label(guard: &SessionInner, target_id: &str) -> String {
    if target_id.starts_with("blob:") {
        return "File / Media Attachment".to_string();
    }
    for pk in guard.personas_keys.values() {
        if pk.root_address == target_id {
            return if pk.persona_index == 0 {
                "Identity Root".to_string()
            } else {
                "Persona Root".to_string()
            };
        }
        for k in 0..4u32 {
            if derive_profile_beacon_stream_id(&pk.root_id_bytes, k) == target_id {
                return "Public Profile".to_string();
            }
        }
        let mut all_base_slots = pk.base_known_device_slots.clone();
        if !pk.base_device_slot_hex.is_empty()
            && !all_base_slots.contains(&pk.base_device_slot_hex)
        {
            all_base_slots.push(pk.base_device_slot_hex.clone());
        }
        for (ep, ep_sec) in pk.all_vault_epoch_secrets() {
            for bslot in &all_base_slots {
                if pk
                    .derive_vault_read_cap_for_slot_at_epoch(bslot, ep, &ep_sec)
                    .stream_id
                    == target_id
                {
                    return "Device Vault".to_string();
                }
                for (role, label) in [
                    ("settings", "Settings"),
                    ("weaves", "Weave Directory"),
                    ("personas", "Personas"),
                    ("tutorial", "Getting Started"),
                ] {
                    if pk
                        .derive_role_read_cap_for_slot_at_epoch(role, bslot, ep, &ep_sec)
                        .stream_id
                        == target_id
                    {
                        return label.to_string();
                    }
                }
                let pslot = seed::derive_persona_device_slot_with_key(
                    &pk.persona_slot_key,
                    bslot,
                    pk.persona_index,
                );
                if !pslot.is_empty() {
                    if derive_profile_stream_id_for_slot(&pk.root_id_bytes, &pslot) == target_id {
                        return "Public Profile".to_string();
                    }
                    for (role, label) in [("contacts", "Contacts"), ("media", "Media Library")] {
                        if pk
                            .derive_role_read_cap_for_slot_at_epoch(role, &pslot, ep, &ep_sec)
                            .stream_id
                            == target_id
                        {
                            return label.to_string();
                        }
                    }
                }
            }
        }
    }
    for w in guard.weaves.values() {
        if w.input_caps.iter().any(|c| c.stream_id == target_id)
            || w.output_caps.iter().any(|c| c.stream_id == target_id)
        {
            return if !w.summary.title.trim().is_empty() {
                w.summary.title.clone()
            } else {
                w.summary.weave_id.clone()
            };
        }
    }
    let all_contacts = guard
        .contacts
        .values()
        .chain(guard.persona_contacts.values().flat_map(|m| m.values()));
    for c in all_contacts {
        if c.root_address == target_id {
            let name = if c.device_name.trim().is_empty() {
                "Contact"
            } else {
                c.device_name.as_str()
            };
            return format!("{name} (Profile)");
        }
        if let Ok(rbytes) = decode_digest_32(&c.root_address) {
            let beacon_match = (0..4u32)
                .any(|k| derive_profile_beacon_stream_id(&rbytes, k) == target_id);
            let slot_match = c
                .known_device_slots
                .iter()
                .any(|s| derive_profile_stream_id_for_slot(&rbytes, s) == target_id);
            if beacon_match || slot_match {
                let name = if c.device_name.trim().is_empty() {
                    "Contact"
                } else {
                    c.device_name.as_str()
                };
                return format!("{name} (Profile)");
            }
        }
    }
    "Shared Stream".to_string()
}
