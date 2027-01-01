#[allow(unused_imports)]
use crate::*;


pub(crate) async fn join_all_tokio<F, T>(futs: impl IntoIterator<Item = F>) -> Vec<T>
where
    F: std::future::Future<Output = T> + Send + 'static,
    T: Send + 'static,
{
    let mut set = tokio::task::JoinSet::new();
    for f in futs {
        set.spawn(f);
    }
    let mut out = Vec::new();
    while let Some(res) = set.join_next().await {
        if let Ok(v) = res {
            out.push(v);
        }
    }
    out
}

pub(crate) fn sanitize_slot_list(slots: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for s in slots {
        let clean = s.trim().to_ascii_lowercase();
        if !clean.is_empty() && clean.len() <= 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
            set.insert(clean);
        }
    }
    set.into_iter().collect()
}

/// Rotates this node's local Vault epoch in place to `(new_epoch, new_vault_secret)`,
/// preserving prior epoch secrets in `historical_vault_secrets`, spawning watchers for the
/// new epoch's Vault & role streams, and optionally flushing a full state checkpoint.
pub(crate) async fn rotate_local_vault_epoch_async(
    node: &Arc<SubverseNode>,
    new_epoch: u32,
    new_vault_secret: [u8; 32],
    flush_checkpoint: bool,
) {
    let (drawer_to_save, peer_assoc, new_anchor_keys, role_watchers, sibling_slots, checkpoint_writes) = {
        let mut g = node.inner.lock().unwrap();
        let Some(mut drawer) = g.drawer_state.clone() else {
            return;
        };
        if new_epoch <= drawer.vault_epoch {
            return;
        }
        let old_epoch = drawer.vault_epoch;
        let old_secret = drawer.vault_master_secret;
        if !drawer
            .historical_vault_secrets
            .iter()
            .any(|(ep, _)| *ep == old_epoch)
        {
            drawer.historical_vault_secrets.push((old_epoch, old_secret));
        }
        drawer.vault_epoch = new_epoch;
        drawer.vault_master_secret = new_vault_secret;
        drawer.sync_legacy_fields_from_active();
        g.drawer_state = Some(drawer.clone());

        let norm = drawer.normalized_personas();
        let anchor_rec = norm[0].clone();
        let mut new_persona_keys_map = HashMap::new();
        let mut new_persona_roles_map = HashMap::new();
        let mut r_watchers: Vec<(String, StreamReadCap, u64, Option<String>)> = Vec::new();
        for rec in &norm {
            let pkeys = NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec, rec, false);
            let (proles, _) = register_persona_role_caps_for_record(&node.db_path, &pkeys, None, None);
            for (role, cap) in &proles {
                let owner = if is_global_vault_role(role) {
                    None
                } else {
                    Some(pkeys.root_address.clone())
                };
                let f = read_stream_with_frontier(&node.db_path, &cap.stream_id).1;
                r_watchers.push((role.clone(), cap.to_read_cap(), f, owner));
            }
            new_persona_keys_map.insert(pkeys.root_address.clone(), pkeys);
            new_persona_roles_map.insert(rec.root_address.clone(), proles);
        }

        let active_root = g.active_root_address.clone();
        let new_anchor_keys = new_persona_keys_map
            .get(&anchor_rec.root_address)
            .cloned()
            .expect("anchor keys present");
        let new_active_keys = new_persona_keys_map
            .get(&active_root)
            .cloned()
            .unwrap_or_else(|| new_anchor_keys.clone());
        let new_active_roles = new_persona_roles_map
            .get(&active_root)
            .cloned()
            .or_else(|| new_persona_roles_map.get(&anchor_rec.root_address).cloned())
            .unwrap_or_default();

        g.personas_keys = new_persona_keys_map;
        g.persona_role_caps = new_persona_roles_map;
        g.role_caps = new_active_roles;
        {
            let mut kw = node.keys.write().unwrap();
            *kw = new_active_keys;
        }

        let mut cp_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        if flush_checkpoint {
            maybe_queue_own_vault_device_write(&new_anchor_keys, &mut g, &mut cp_writes);
            // Force a VaultDevice write into the new epoch vault stream even if metadata didn't change.
            if cp_writes.is_empty() && new_anchor_keys.child_hash != [0u8; 32] {
                let ts = now_epoch_ms();
                cp_writes.push((
                    new_anchor_keys.vault_cap.clone(),
                    vec![build_vault_device_item(
                        &new_anchor_keys.base_device_slot_hex,
                        &encode_b64(&new_anchor_keys.child_hash),
                        &g.device_name,
                        new_anchor_keys.hop_depth.max(1),
                        ts,
                        &new_anchor_keys.slot_path,
                        (!new_anchor_keys.author_pk.is_empty())
                            .then_some(new_anchor_keys.author_pk.as_slice()),
                        (!new_anchor_keys.working_dh_pk.is_empty())
                            .then_some(new_anchor_keys.working_dh_pk.as_slice()),
                    )],
                ));
            }
            let settings_item = build_settings_item(
                &g.shipping_address,
                &g.saved_relays,
                &g.seeded_batteries,
            );
            queue_role_write(&new_anchor_keys, &mut g, "settings", settings_item, &mut cp_writes);

            let shared_st = kcats_db::open_shared_store(&node.db_path).ok();
            let st_guard = shared_st.as_ref().map(|s| kcats_db::lock_shared_store(s));
            let persona_recs: Vec<seed::PersistedPersonaRecord> = g
                .personas_order
                .iter()
                .filter_map(|r| g.persona_records.get(r).cloned())
                .collect();
            let vd_snap = g.vault_devices.clone();
            let now_ms = now_epoch_ms();
            for rec in &persona_recs {
                let vp_item = build_vault_persona_item_for_siblings(
                    rec,
                    &vd_snap,
                    &new_anchor_keys.base_device_slot_hex,
                    st_guard.as_deref(),
                    &new_anchor_keys.root_id_bytes,
                    now_ms,
                );
                queue_role_write(&new_anchor_keys, &mut g, "personas", vp_item, &mut cp_writes);
            }
            drop(st_guard);

            let p_roots: Vec<String> = g.personas_order.clone();
            for proot in p_roots {
                let Some(pk) = g.personas_keys.get(&proot).cloned() else {
                    continue;
                };
                let c_list: Vec<PeerContactInfo> = g
                    .persona_contacts
                    .get(&proot)
                    .map(|m| m.values().cloned().collect())
                    .unwrap_or_default();
                for c in &c_list {
                    queue_role_write(&pk, &mut g, "contacts", build_peer_contact_item(c), &mut cp_writes);
                }
            }

            let wids: Vec<String> = g.weave_order.clone();
            for wid in wids {
                queue_weave_persist(&new_anchor_keys, &mut g, &wid, &mut cp_writes);
            }
        }

        let sibs: Vec<String> = new_anchor_keys
            .base_known_device_slots
            .iter()
            .filter(|s| s.as_str() != new_anchor_keys.base_device_slot_hex.as_str())
            .cloned()
            .collect();

        (drawer, g.peer_assoc.clone(), new_anchor_keys, r_watchers, sibs, cp_writes)
    };

    let _ = save_drawer_state(&node.host, &node.db_path, &drawer_to_save);
    if !checkpoint_writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, checkpoint_writes).await;
    }

    let v_rcap = new_anchor_keys.vault_cap.to_read_cap();
    let vf = read_stream_with_frontier(&node.db_path, &v_rcap.stream_id).1;
    spawn_sibling_vault_watcher(node, v_rcap, vf);
    for (role, rcap, rf, owner_opt) in role_watchers {
        spawn_role_stream_watcher(node, &role, rcap, rf, false, owner_opt);
    }
    for slot in &sibling_slots {
        attach_sibling_device_slot_for_epoch(node, slot, new_epoch, &new_vault_secret);
    }
    node.host.on_event(NodeEvent::DevicePairChanged);
}

/// Re-emits `VaultPersona` grants for any local 1-hop hot personas whenever a new unrevoked
/// sibling `VaultDevice` (carrying `working_pk` + `working_dh_pk`) is discovered.
pub(crate) async fn republish_hot_persona_grants_for_new_sibling_async(
    node: &Arc<SubverseNode>,
    sibling_rec: &VaultDeviceRecord,
) {
    if sibling_rec.working_pk.is_none() || sibling_rec.working_dh_pk.is_none() {
        return;
    }
    let (peer_assoc, writes) = {
        let mut g = node.inner.lock().unwrap();
        let Some(anchor_root) = g.personas_order.first().cloned() else {
            return;
        };
        let Some(anchor_keys) = g.personas_keys.get(&anchor_root).cloned() else {
            return;
        };
        if !anchor_keys.provisioned || sibling_rec.device_slot_hex == anchor_keys.base_device_slot_hex {
            return;
        }
        let shared_st = kcats_db::open_shared_store(&node.db_path).ok();
        let st_guard = shared_st.as_ref().map(|s| kcats_db::lock_shared_store(s));
        let is_revoked = st_guard
            .as_ref()
            .and_then(|st| {
                decode_digest_32(&sibling_rec.child_hash_b64)
                    .ok()
                    .and_then(|ch| st.is_key_revoked(&anchor_keys.root_id_bytes, &ch).ok())
            })
            .unwrap_or(false);
        if is_revoked {
            return;
        }
        let hot_recs: Vec<seed::PersistedPersonaRecord> = g
            .persona_records
            .values()
            .filter(|r| r.index > 0 && !r.cold_derived && r.hop_depth == 1 && !r.deleg_bundle_edn.is_empty())
            .cloned()
            .collect();
        if hot_recs.is_empty() {
            return;
        }
        let vd_snap = g.vault_devices.clone();
        let mut ws = Vec::new();
        let now_ms = now_epoch_ms();
        for rec in &hot_recs {
            let vp_item = build_vault_persona_item_for_siblings(
                rec,
                &vd_snap,
                &anchor_keys.base_device_slot_hex,
                st_guard.as_deref(),
                &anchor_keys.root_id_bytes,
                now_ms,
            );
            queue_role_write(&anchor_keys, &mut g, "personas", vp_item, &mut ws);
        }
        (g.peer_assoc.clone(), ws)
    };
    if !writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, writes).await;
    }
}

pub(crate) fn spawn_own_profile_slot_watcher(node: &Arc<SubverseNode>, slot_hex: &str) {
    let keys = {
        let g = node.inner.lock().unwrap();
        g.personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot())
    };
    if !keys.provisioned || slot_hex.trim().is_empty() {
        return;
    }
    let prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, slot_hex);
    let already_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&prof_sid);
    if already_watched {
        return;
    }
    let cap = StreamReadCap {
        stream_id: prof_sid.clone(),
        pubkey: keys.root_id_bytes.to_vec(),
        script_hash: Some(keys.root_id_bytes),
        root_id: Some(keys.root_id_bytes),
        key: None,
        secret: None,
    };
    let from_seq = register_read_cap_in_store(&node.db_path, &cap);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let root_id_bytes = keys.root_id_bytes;
    let sid_key = prof_sid.clone();
    let stream_id = prof_sid.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = assoc::Association::derive_iter([
            (fit!("id"), prof_sid.clone().fit()),
            (fit!("pubkey"), root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), root_id_bytes.to_vec().fit()),
            (fit!("root-id"), root_id_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) =
            follow_and_watch_stream_nodes(&db_path, peer_assoc.clone(), spec, &stream_id, from_seq)
                .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            if let Some(e) = extract_assoc_entries(&ev_item) {
                match e.get("type").and_then(item_as_str).as_deref() {
                    Some("SubverseIdentity") => {
                        apply_own_profile_event(&node_live, &peer_assoc, root_id_bytes, &e).await;
                    }
                    Some("Snippet") => {
                        if let Ok(Some((view_sid, target_id))) = materialize_snippet_event_async(
                            &node_live.db_path,
                            &stream_id,
                            &root_id_bytes,
                            &ev_item,
                        )
                        .await
                        {
                            let hydrated = kcats_db::open_shared_store(&node_live.db_path)
                                .ok()
                                .and_then(|arc| {
                                    let store = kcats_db::lock_shared_store(&arc);
                                    let snap =
                                        store.load_view_entity_tree(&view_sid, &target_id).ok()?;
                                    kcats::types::container::pipe::materialize::hydrate_typed_item(
                                        &target_id, &snap,
                                    )
                                    .ok()
                                    .flatten()
                                });
                            if let Some(he) = hydrated.as_ref().and_then(extract_assoc_entries) {
                                apply_own_profile_event(
                                    &node_live,
                                    &peer_assoc,
                                    root_id_bytes,
                                    &he,
                                )
                                .await;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(sid_key, ah);
    }
}

pub(crate) async fn apply_own_profile_event(
    node_live: &Arc<SubverseNode>,
    pa: &Item,
    root_id_bytes: [u8; 32],
    e: &BTreeMap<String, Item>,
) {
    let av_sid_opt = e.get("avatar_stream").and_then(item_as_str);
    if let Some(ref av_sid) = av_sid_opt {
        sync_capability_with_retry(
            pa,
            &node_live.db_path,
            av_sid.clone(),
            &root_id_bytes,
            Some(root_id_bytes),
            None,
            true,
        )
        .await;
    }
    let av_bytes = av_sid_opt
        .as_deref()
        .and_then(|s| resolve_avatar_bytes_from_store(&node_live.db_path, s));
    let target_root = encode_b64(&root_id_bytes);
    let ts = parse_subverse_identity_timestamp(e);
    let mut onboarding_promoted = false;
    {
        let mut g = node_live.inner.lock().unwrap();
        let is_anchor = g
            .personas_order
            .first()
            .is_some_and(|r| r == &target_root);
        let existing_dn = g
            .persona_profiles
            .get(&target_root)
            .map(|p| p.display_name.clone())
            .unwrap_or_default();
        let is_genesis_shadow = ts == 0
            && !existing_dn.is_empty()
            && (!is_anchor || !matches!(g.onboarding, OnboardingInternalStage::AwaitingProfile { .. }));
        if !is_genesis_shadow {
            let mut updated_prof = g.persona_profiles.get(&target_root).cloned().unwrap_or_else(|| PublicIdentity {
                address: target_root.clone(),
                display_name: existing_dn,
                handle: "@subverse".to_string(),
                initials: "🙂".to_string(),
                bio: String::new(),
                avatar_bytes: None,
            });
            if let Some(dn) = e
                .get("display_name")
                .or_else(|| e.get("name"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let (initials, handle) = compute_initials_and_handle(&dn);
                updated_prof.display_name = dn;
                updated_prof.initials = initials;
                updated_prof.handle = handle;
            }
            if let Some(b) = e.get("bio").and_then(item_as_str) {
                updated_prof.bio = b;
            }
            if av_bytes.is_some() {
                updated_prof.avatar_bytes = av_bytes;
            }
            g.persona_profiles.insert(target_root.clone(), updated_prof.clone());
            if g.active_root_address == target_root {
                g.public_identity = updated_prof;
            }
        }
        if is_anchor && matches!(g.onboarding, OnboardingInternalStage::AwaitingProfile { .. }) {
            g.onboarding = OnboardingInternalStage::Ready;
            onboarding_promoted = true;
        }
    }
    if onboarding_promoted {
        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&node_live.host, &node_live.db_path)
        {
            dr.profile_completed = true;
            let _ = save_drawer_state(&node_live.host, &node_live.db_path, &dr);
        }
        node_live.host.on_event(NodeEvent::OnboardingChanged);
    }
}

pub(crate) fn spawn_sibling_vault_watcher(node: &Arc<SubverseNode>, v_cap: StreamReadCap, from_seq: u64) {
    let v_sid_key = v_cap.stream_id.clone();
    if node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&v_sid_key)
    {
        return;
    }
    let weak_v = Arc::downgrade(node);
    let pa = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = v_cap.to_watch_spec(from_seq, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            pa.clone(),
            spec,
            &v_cap.stream_id,
            from_seq,
        )
        .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_v.upgrade() else {
                return;
            };
            let Some(e) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            match e.get("type").and_then(item_as_str).as_deref() {
                Some("VaultStream") => {
                    let (Some(role), Some(cap)) = (
                        e.get("role").and_then(item_as_str),
                        StreamReadCap::from_item(&ev_item),
                    ) else {
                        continue;
                    };
                    let f = register_read_cap_in_store(&node_live.db_path, &cap);
                    spawn_role_stream_watcher(&node_live, &role, cap, f, true, None);
                }
                Some("VaultDevice") => {
                    if let Some(rec) = parse_vault_device_entry(&e) {
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            upsert_vault_device_record(&mut g.vault_devices, rec.clone());
                        }
                        republish_hot_persona_grants_for_new_sibling_async(&node_live, &rec).await;
                        node_live.host.on_event(NodeEvent::DevicePairChanged);
                    }
                }
                Some("VaultEpochRotation") => {
                    if let Some(rot) = parse_vault_epoch_rotation_entry(&e) {
                        let opened = {
                            let g = node_live.inner.lock().unwrap();
                            let ak = g
                                .personas_order
                                .first()
                                .and_then(|r| g.personas_keys.get(r))
                                .cloned()
                                .unwrap_or_else(|| node_live.keys_snapshot());
                            if rot.epoch > ak.vault_epoch {
                                try_open_vault_epoch_rotation(
                                    &rot,
                                    &ak.base_device_slot_hex,
                                    &ak.working_dh_sk,
                                    g.pending_cold_recovery_dh_sk.as_deref(),
                                )
                            } else {
                                None
                            }
                        };
                        if let Some(new_sec) = opened {
                            rotate_local_vault_epoch_async(&node_live, rot.epoch, new_sec, false)
                                .await;
                        }
                    }
                }
                Some("VaultCustomStream") => {
                    let (peer_live, default_owner, owner_keys_opt) = {
                        let g = node_live.inner.lock().unwrap();
                        let owner = e
                            .get("owner_root")
                            .and_then(item_as_str)
                            .unwrap_or_default();
                        let ok = g.personas_keys.get(&owner).cloned();
                        (g.peer_assoc.clone(), g.active_root_address.clone(), ok)
                    };
                    if let Some(spec) = apply_vault_custom_stream_item(
                        &node_live.db_path,
                        owner_keys_opt.as_ref(),
                        &default_owner,
                        &ev_item,
                    ) {
                        let _ = kcats_p2p::stream_follow(peer_live, spec).into_future().await;
                    }
                }
                Some("VaultFollowedStream") => {
                    let (peer_live, default_owner) = {
                        let g = node_live.inner.lock().unwrap();
                        (g.peer_assoc.clone(), g.active_root_address.clone())
                    };
                    if let Some(spec) = apply_vault_followed_stream_item(
                        &node_live.db_path,
                        &default_owner,
                        &ev_item,
                    ) {
                        let _ = kcats_p2p::stream_follow(peer_live, spec).into_future().await;
                    }
                }
                _ => {}
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&v_sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(v_sid_key, ah);
    }
}

/// Synchronously registers and hydrates any already-persisted role streams
/// (`settings`, `contacts`, `weaves`) for `sibling_slot` in read-only mode across all known vault epochs,
/// deferring any custom weave launches so `SessionInner` is never locked across `block_on_tokio`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn hydrate_sibling_role_streams_deferred(
    db_path: &Path,
    keys: &NodeKeys,
    sibling_slot: &str,
    guard: &mut SessionInner,
    watchers_out: &mut Vec<(String, StreamReadCap, u64)>,
    display_pumps_out: &mut Vec<(String, flume::Receiver<Item>)>,
    links_out: &mut Vec<(String, String, i64)>,
    auto_intros_out: &mut Vec<PendingAutoIntro>,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) -> Vec<(String, StreamReadCap, u64, Option<String>)> {
    let mut role_caps_frontiers: Vec<(String, StreamReadCap, u64, Option<String>)> = Vec::new();
    for (epoch, ep_secret) in keys.all_vault_epoch_secrets() {
        role_caps_frontiers.extend(hydrate_sibling_role_streams_for_epoch_deferred(
            db_path,
            keys,
            sibling_slot,
            epoch,
            &ep_secret,
            guard,
            watchers_out,
            display_pumps_out,
            links_out,
            auto_intros_out,
            deferred_launches,
        ));
    }
    role_caps_frontiers
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn hydrate_sibling_role_streams_for_epoch_deferred(
    db_path: &Path,
    keys: &NodeKeys,
    sibling_slot: &str,
    epoch: u32,
    ep_secret: &[u8; 32],
    guard: &mut SessionInner,
    watchers_out: &mut Vec<(String, StreamReadCap, u64)>,
    display_pumps_out: &mut Vec<(String, flume::Receiver<Item>)>,
    links_out: &mut Vec<(String, String, i64)>,
    auto_intros_out: &mut Vec<PendingAutoIntro>,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) -> Vec<(String, StreamReadCap, u64, Option<String>)> {
    let mut role_caps_frontiers: Vec<(String, StreamReadCap, u64, Option<String>)> = Vec::new();

    // 1. Global `"personas"` FIRST so any secondary personas exist before contacts/weaves hydrate.
    {
        let pcap =
            keys.derive_role_read_cap_for_slot_at_epoch("personas", sibling_slot, epoch, ep_secret);
        let pf = register_read_cap_in_store(db_path, &pcap);
        let (p_items, _) = read_stream_with_frontier(db_path, &pcap.stream_id);
        for item in &p_items {
            if let Some(e) = extract_assoc_entries(item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultPersona") {
                    if let Some(parsed) = parse_vault_persona_entry(&e) {
                        let _ = reconcile_vault_persona_locked(db_path, &parsed, guard);
                    }
                }
            }
        }
        role_caps_frontiers.push(("personas".to_string(), pcap, pf, None));
    }

    // 2. Global `"settings"`.
    {
        let scap =
            keys.derive_role_read_cap_for_slot_at_epoch("settings", sibling_slot, epoch, ep_secret);
        let sf = register_read_cap_in_store(db_path, &scap);
        let (items, _) = read_stream_with_frontier(db_path, &scap.stream_id);
        for item in &items {
            let _ = apply_node_settings_item(
                item,
                &mut guard.shipping_address,
                &mut guard.saved_relays,
                &mut guard.seeded_batteries,
            );
        }
        role_caps_frontiers.push(("settings".to_string(), scap, sf, None));
    }

    // 2b. Global `"tutorial"` progress role stream.
    {
        let tcap =
            keys.derive_role_read_cap_for_slot_at_epoch("tutorial", sibling_slot, epoch, ep_secret);
        let tf = register_read_cap_in_store(db_path, &tcap);
        grant_stream_to_persona(db_path, &keys.root_address, &tcap.stream_id);
        role_caps_frontiers.push(("tutorial".to_string(), tcap, tf, None));
    }

    // 3. Per-persona `"contacts"` & `"media"` across ALL registered personas.
    let persona_keys_list: Vec<NodeKeys> = guard
        .personas_order
        .iter()
        .filter_map(|r| guard.personas_keys.get(r).cloned())
        .collect();
    let persona_keys_list = if persona_keys_list.is_empty() {
        vec![keys.clone()]
    } else {
        persona_keys_list
    };
    for pkeys in persona_keys_list {
        let p_sib_slot = seed::derive_persona_device_slot_with_key(
            &pkeys.persona_slot_key,
            sibling_slot,
            pkeys.persona_index,
        );
        if p_sib_slot.is_empty() {
            continue;
        }
        let ccap = pkeys.derive_role_read_cap_for_slot_at_epoch(
            "contacts",
            &p_sib_slot,
            epoch,
            ep_secret,
        );
        let cf = register_read_cap_in_store(db_path, &ccap);
        grant_stream_to_persona(db_path, &pkeys.root_address, &ccap.stream_id);
        let (c_items, _) = read_stream_with_frontier(db_path, &ccap.stream_id);
        let p_contacts = guard
            .persona_contacts
            .entry(pkeys.root_address.clone())
            .or_default();
        apply_contacts_role_items(&c_items, p_contacts, &mut guard.intro_statuses);
        if pkeys.root_address == guard.active_root_address {
            guard.contacts = p_contacts.clone();
        }
        role_caps_frontiers.push((
            "contacts".to_string(),
            ccap,
            cf,
            Some(pkeys.root_address.clone()),
        ));

        let mcap =
            pkeys.derive_role_read_cap_for_slot_at_epoch("media", &p_sib_slot, epoch, ep_secret);
        let mf = register_read_cap_in_store(db_path, &mcap);
        grant_stream_to_persona(db_path, &pkeys.root_address, &mcap.stream_id);
        role_caps_frontiers.push(("media".to_string(), mcap, mf, Some(pkeys.root_address)));
    }

    // 4. Global `"weaves"` LAST so every weave resolves its `owner_root` and per-persona contacts cleanly.
    // Pre-scan `last_idx_by_wid` so historical superseded Custom weave revisions in a sibling stream
    // are skipped instead of redundantly compiling/launching.
    {
        let wcap =
            keys.derive_role_read_cap_for_slot_at_epoch("weaves", sibling_slot, epoch, ep_secret);
        let wf = register_read_cap_in_store(db_path, &wcap);
        let (items, _) = read_stream_with_frontier(db_path, &wcap.stream_id);
        let mut last_idx_by_wid: HashMap<String, usize> = HashMap::new();
        for (idx, item) in items.iter().enumerate() {
            if let Some(entries) = extract_assoc_entries(item) {
                if let Some(wid) = entries
                    .get("id")
                    .or_else(|| entries.get("weave_id"))
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty())
                {
                    last_idx_by_wid.insert(wid, idx);
                }
            }
        }
        for (idx, item) in items.iter().enumerate() {
            if let Some(entries) = extract_assoc_entries(item) {
                let kind_str = entries
                    .get("weave_kind")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                if kind_str.eq_ignore_ascii_case("custom") {
                    if let Some(wid) = entries
                        .get("id")
                        .or_else(|| entries.get("weave_id"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                    {
                        if last_idx_by_wid.get(&wid).copied().unwrap_or(idx) > idx {
                            if let Some(bid) = entries
                                .get("battery_id")
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                if !guard.seeded_batteries.contains(&bid) {
                                    guard.seeded_batteries.push(bid);
                                }
                            }
                            continue;
                        }
                    }
                }
            }
            if let Some((_wid, ws, p_opt, links, autos)) = apply_persisted_weave_item_deferred(
                db_path,
                keys,
                true,
                guard,
                item,
                deferred_launches,
            ) {
                watchers_out.extend(ws);
                if let Some(p) = p_opt {
                    display_pumps_out.push(p);
                }
                links_out.extend(links);
                auto_intros_out.extend(autos);
            }
        }
        role_caps_frontiers.push(("weaves".to_string(), wcap, wf, None));
    }

    role_caps_frontiers
}

/// Attaches a sibling slot's Vault and role stream watchers for a specific Vault epoch
/// (used after local Vault epoch rotation without being suppressed by `attached_sibling_slots`).
pub(crate) fn attach_sibling_device_slot_for_epoch(
    node: &Arc<SubverseNode>,
    sibling_slot: &str,
    epoch: u32,
    ep_secret: &[u8; 32],
) {
    let clean_slot = sibling_slot.trim().to_ascii_lowercase();
    if clean_slot.is_empty() {
        return;
    }
    let anchor_keys = {
        let g = node.inner.lock().unwrap();
        g.personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot())
    };
    if !anchor_keys.provisioned || clean_slot == anchor_keys.base_device_slot_hex {
        return;
    }
    let v_cap = anchor_keys.derive_vault_read_cap_for_slot_at_epoch(&clean_slot, epoch, ep_secret);
    let _ = register_read_cap_in_store(&node.db_path, &v_cap);
    let (v_items, vf) = read_stream_with_frontier(&node.db_path, &v_cap.stream_id);
    spawn_sibling_vault_watcher(node, v_cap, vf);
    let (rcfs, new_watchers, mut pump_list, deferred_launches) = {
        let mut guard = node.inner.lock().unwrap();
        for v_item in &v_items {
            if let Some(e) = extract_assoc_entries(v_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultDevice") {
                    if let Some(rec) = parse_vault_device_entry(&e) {
                        upsert_vault_device_record(&mut guard.vault_devices, rec);
                    }
                }
            }
        }
        let mut new_watchers = Vec::new();
        let mut pump_list = Vec::new();
        let mut all_links = Vec::new();
        let mut all_auto_intros = Vec::new();
        let mut deferred_launches = Vec::new();
        let rcfs = hydrate_sibling_role_streams_for_epoch_deferred(
            &node.db_path,
            &anchor_keys,
            &clean_slot,
            epoch,
            ep_secret,
            &mut guard,
            &mut new_watchers,
            &mut pump_list,
            &mut all_links,
            &mut all_auto_intros,
            &mut deferred_launches,
        );
        (rcfs, new_watchers, pump_list, deferred_launches)
    };
    if !deferred_launches.is_empty() {
        let mut launched_ok = Vec::new();
        for pending in deferred_launches {
            if let Ok(l) = execute_pending_custom_weave_launch_sync(&node.db_path, pending) {
                launched_ok.push(l);
            }
        }
        if !launched_ok.is_empty() {
            let mut guard = node.inner.lock().unwrap();
            let mut dummy_writes = Vec::new();
            let mut dummy_touched = Vec::new();
            for l in launched_ok {
                let _ = commit_launched_custom_weave_locked(
                    &anchor_keys,
                    &mut guard,
                    l,
                    &mut dummy_writes,
                    &mut pump_list,
                    &mut dummy_touched,
                );
            }
        }
    }
    for (role, rcap, rf, owner_opt) in rcfs {
        spawn_role_stream_watcher(node, &role, rcap, rf, true, owner_opt);
    }
    let mut pump_wids = Vec::new();
    for (pwid, rx) in pump_list {
        pump_wids.push(pwid.clone());
        spawn_weave_display_pump(Arc::downgrade(node), pwid, rx);
    }
    if !new_watchers.is_empty() {
        spawn_weave_input_watchers(node, new_watchers);
    }
    if !pump_wids.is_empty() {
        spawn_weave_local_input_pumps(node);
        for pwid in pump_wids {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: pwid });
        }
    }
}

/// Mounts a paired sibling device's Vault, role streams, profile stream, and weave outputs
/// **strictly read-only** so offline history & updates converge without ever sharing write keys.
pub(crate) fn attach_sibling_device_slot(node: &Arc<SubverseNode>, sibling_slot: &str) {
    let clean_slot = sibling_slot.trim().to_ascii_lowercase();
    if clean_slot.is_empty() {
        return;
    }
    let anchor_keys = {
        let mut g = node.inner.lock().unwrap();
        let ak = g
            .personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        if !ak.provisioned || clean_slot == ak.base_device_slot_hex {
            return;
        }
        if !g.attached_sibling_slots.insert(clean_slot.clone()) {
            return;
        }
        if let Some(ref mut dr) = g.drawer_state {
            if !dr.known_device_slots.contains(&clean_slot) {
                dr.known_device_slots.push(clean_slot.clone());
            }
        }
        for pk in g.personas_keys.values_mut() {
            if !pk.base_known_device_slots.contains(&clean_slot) {
                pk.base_known_device_slots.push(clean_slot.clone());
            }
            let ps = seed::derive_persona_device_slot_with_key(
                &pk.persona_slot_key,
                &clean_slot,
                pk.persona_index,
            );
            if !ps.is_empty() && !pk.known_device_slots.contains(&ps) {
                pk.known_device_slots.push(ps);
            }
        }
        ak
    };
    {
        let mut kw = node.keys.write().unwrap();
        if !kw.base_known_device_slots.contains(&clean_slot) {
            kw.base_known_device_slots.push(clean_slot.clone());
        }
        let ps = seed::derive_persona_device_slot_with_key(
            &kw.persona_slot_key,
            &clean_slot,
            kw.persona_index,
        );
        if !ps.is_empty() && !kw.known_device_slots.contains(&ps) {
            kw.known_device_slots.push(ps);
        }
    }
    let keys = anchor_keys;

    let mut all_v_items: Vec<Item> = Vec::new();
    for (ep, ep_sec) in keys.all_vault_epoch_secrets() {
        let v_cap = keys.derive_vault_read_cap_for_slot_at_epoch(&clean_slot, ep, &ep_sec);
        let _ = register_read_cap_in_store(&node.db_path, &v_cap);
        let (v_items, vf) = read_stream_with_frontier(&node.db_path, &v_cap.stream_id);
        all_v_items.extend(v_items);
        spawn_sibling_vault_watcher(node, v_cap, vf);
    }

    let (
        role_caps_frontiers,
        watchers_to_spawn,
        mut pump_list,
        mut updated_wids,
        pending_links,
        pending_autos,
        contact_roots,
        drawer_to_save,
        peer_assoc,
        mut deferred_launches,
        module_refresh_inputs,
    ) = {
        let mut guard = node.inner.lock().unwrap();
        for v_item in &all_v_items {
            if let Some(e) = extract_assoc_entries(v_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultDevice") {
                    if let Some(rec) = parse_vault_device_entry(&e) {
                        upsert_vault_device_record(&mut guard.vault_devices, rec);
                    }
                }
            }
        }
        let mut new_watchers = Vec::new();
        let mut pump_list = Vec::new();
        let mut all_links = Vec::new();
        let mut all_auto_intros = Vec::new();
        let mut deferred_launches = Vec::new();
        let role_caps_frontiers = hydrate_sibling_role_streams_deferred(
            &node.db_path,
            &keys,
            &clean_slot,
            &mut guard,
            &mut new_watchers,
            &mut pump_list,
            &mut all_links,
            &mut all_auto_intros,
            &mut deferred_launches,
        );
        let mut contact_roots_set: HashSet<String> = guard.contacts.keys().cloned().collect();
        for cmap in guard.persona_contacts.values() {
            for r in cmap.keys() {
                contact_roots_set.insert(r.clone());
            }
        }
        let contact_roots: Vec<String> = contact_roots_set.into_iter().collect();

        let active_keys_now = guard
            .personas_keys
            .get(&guard.active_root_address)
            .cloned()
            .unwrap_or_else(|| keys.clone());
        {
            let mut kw = node.keys.write().unwrap();
            *kw = active_keys_now.clone();
        }
        guard.role_caps = guard
            .persona_role_caps
            .get(&guard.active_root_address)
            .cloned()
            .unwrap_or_else(|| guard.role_caps.clone());

        let module_refresh_inputs = (
            guard.env.clone(),
            guard.peer_assoc.clone(),
            active_keys_now,
            guard.role_caps.clone(),
            guard.subverse_module_ns.clone(),
            guard.subverse_repl_ns.clone(),
            guard.extra_module_ns.clone(),
            guard.extra_modules.clone(),
            guard.schema_registry.clone(),
        );

        let (touched_wids, peer_assoc_out) = {
            let SessionInner {
                ref mut weaves,
                ref personas_keys,
                ref persona_role_caps,
                ref contacts,
                ref persona_contacts,
                ref mut pending_intros,
                ref mut pending_intro_dh,
                ref mut pending_intro_rv,
                ref mut pending_intro_slots,
                ref mut intro_statuses,
                ref role_caps,
                ref peer_assoc,
                ..
            } = *guard;

            let mut touched_wids = Vec::new();
            for (wid, weave) in weaves.iter_mut() {
                let wkeys = weave
                    .owner_root
                    .as_deref()
                    .and_then(|r| personas_keys.get(r))
                    .unwrap_or(&keys);
                let p_sib_slot = seed::derive_persona_device_slot_with_key(
                    &wkeys.persona_slot_key,
                    &clean_slot,
                    wkeys.persona_index,
                );
                if p_sib_slot.is_empty() {
                    continue;
                }
                let mut added_cap = false;
                match weave.kind {
                    WeaveKind::Peer => {
                        let dm_out_opt = weave.dm_out_secret.or_else(|| {
                            weave.peer_root.as_deref().and_then(|pr| {
                                persona_contacts
                                    .get(&wkeys.root_address)
                                    .and_then(|m| m.get(pr))
                                    .or_else(|| contacts.get(pr))
                                    .and_then(|c| c.dm_out_secret)
                            })
                        });
                        if let (Some(pr), Some(out_sec)) = (weave.peer_root.clone(), dm_out_opt) {
                            let rcap =
                                wkeys.derive_my_dm_read_cap_for_slot(&pr, &out_sec, &p_sib_slot);
                            grant_stream_to_persona(&node.db_path, &wkeys.root_address, &rcap.stream_id);
                            if !weave
                                .input_caps
                                .iter()
                                .any(|c| c.stream_id == rcap.stream_id)
                            {
                                weave.input_caps.push(rcap);
                                added_cap = true;
                            }
                        }
                    }
                    WeaveKind::Group => {
                        let rkey = weave.room_id.as_deref().unwrap_or(wid);
                        let rcap = wkeys.derive_group_read_cap_for_slot(rkey, &p_sib_slot);
                        grant_stream_to_persona(&node.db_path, &wkeys.root_address, &rcap.stream_id);
                        if !weave
                            .input_caps
                            .iter()
                            .any(|c| c.stream_id == rcap.stream_id)
                        {
                            weave.input_caps.push(rcap);
                            added_cap = true;
                        }
                    }
                    _ => {}
                }
                if added_cap {
                    let w_roles = persona_role_caps
                        .get(&wkeys.root_address)
                        .unwrap_or(role_caps);
                    let w_contacts = persona_contacts
                        .get(&wkeys.root_address)
                        .unwrap_or(contacts);
                    let w_csids = wkeys.all_contacts_stream_ids(w_roles);
                    let mut ictx = HydrateIntroContext {
                        self_root: &wkeys.root_address,
                        self_dh_sk: &wkeys.dh_secret,
                        contacts_sids: w_csids,
                        contacts: w_contacts,
                        pending_intros,
                        pending_intro_dh,
                        pending_intro_rv,
                        pending_intro_slots,
                        intro_statuses,
                        pending_links: Vec::new(),
                        pending_auto_intros: Vec::new(),
                    };
                    for (c, f) in hydrate_weave_inputs_sync(&node.db_path, weave, Some(&mut ictx))
                    {
                        new_watchers.push((wid.clone(), c, f));
                    }
                    all_links.extend(ictx.pending_links);
                    all_auto_intros.extend(ictx.pending_auto_intros);
                    touched_wids.push(wid.clone());
                }
            }
            (touched_wids, peer_assoc.clone())
        };
        let drawer_snap = guard.drawer_state.clone();
        (
            role_caps_frontiers,
            new_watchers,
            pump_list,
            touched_wids,
            all_links,
            all_auto_intros,
            contact_roots,
            drawer_snap,
            peer_assoc_out,
            deferred_launches,
            module_refresh_inputs,
        )
    };
    {
        let (
            env_in,
            pa_in,
            active_keys_now,
            rc_in,
            sub_ns_in,
            repl_ns_in,
            extra_ns_in,
            extra_mods_in,
            schema_reg_in,
        ) = module_refresh_inputs;
        let (mut new_env, new_subverse_ns, new_repl_ns, new_extra_ns) = install_subverse_module(
            env_in,
            &pa_in,
            &active_keys_now,
            &rc_in,
            sub_ns_in.as_deref(),
            repl_ns_in.as_deref(),
            &extra_ns_in,
            &extra_mods_in,
        );
        new_env.dictionary.type_oracle = Some(schema_reg_in);
        let new_notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
        let new_weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);
        for pending in &mut deferred_launches {
            pending.weave_dict = new_weave_dict.clone();
        }
        let mut launched_ok = Vec::new();
        for pending in deferred_launches {
            if let Ok(l) = execute_pending_custom_weave_launch_sync(&node.db_path, pending) {
                launched_ok.push(l);
            }
        }
        let mut guard = node.inner.lock().unwrap();
        guard.notify_dict = new_notify_dict;
        guard.weave_dict = new_weave_dict;
        guard.env = new_env;
        guard.subverse_module_ns = new_subverse_ns;
        guard.subverse_repl_ns = new_repl_ns;
        guard.extra_module_ns = new_extra_ns;
        let mut dummy_writes = Vec::new();
        for l in launched_ok {
            let _ = commit_launched_custom_weave_locked(
                &keys,
                &mut guard,
                l,
                &mut dummy_writes,
                &mut pump_list,
                &mut updated_wids,
            );
        }
    }
    if let Some(ref dr) = drawer_to_save {
        let _ = save_drawer_state(&node.host, &node.db_path, dr);
    }

    for (role, rcap, rf, owner_opt) in role_caps_frontiers {
        spawn_role_stream_watcher(node, &role, rcap, rf, true, owner_opt);
    }
    spawn_own_profile_slot_watcher(node, &clean_slot);
    for c_root in contact_roots {
        spawn_public_profile_watcher(node, &c_root);
    }
    let mut extra_wids = updated_wids;
    let has_pumps = !pump_list.is_empty();
    for (pwid, rx) in pump_list {
        if !extra_wids.contains(&pwid) {
            extra_wids.push(pwid.clone());
        }
        spawn_weave_display_pump(Arc::downgrade(node), pwid, rx);
    }
    let mut final_watchers = watchers_to_spawn;
    if !pending_links.is_empty() || !pending_autos.is_empty() {
        let mut writes = Vec::new();
        {
            let mut guard = node.inner.lock().unwrap();
            queue_verified_links_locked(&node.db_path, &keys, &mut guard, pending_links, &mut writes);
            let added = queue_auto_intros_locked(
                &node.db_path,
                &keys,
                &mut guard,
                pending_autos,
                &mut writes,
                &mut final_watchers,
            );
            for (awid, iwid, _) in added {
                if !extra_wids.contains(&awid) {
                    extra_wids.push(awid);
                }
                if guard.weaves.contains_key(&iwid) && !extra_wids.contains(&iwid) {
                    extra_wids.push(iwid);
                }
            }
        }
        flush_pending_writes_sync(&peer_assoc, writes);
        spawn_unwatched_contact_profiles(node);
    }
    let has_watchers = !final_watchers.is_empty();
    if has_watchers {
        spawn_weave_input_watchers(node, final_watchers);
    }
    if has_watchers || has_pumps {
        spawn_weave_local_input_pumps(node);
    }
    for wid in extra_wids {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
}

/// Collects deterministic BIP-32-style slot-tree candidates for sibling vault discovery
/// without ever writing mutable state into Kademlia DHT.
fn build_candidate_vault_slots(
    slot_token_key: &[u8; 32],
    own_slot: &str,
    known_slots: &[String],
    vault_devices: &HashMap<String, VaultDeviceRecord>,
) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    let mut active_roots: std::collections::BTreeSet<u32> = [0u32].into_iter().collect();
    let mut max_root = 0u32;
    for dev in vault_devices.values() {
        if let Some(&r0) = dev.slot_path.first() {
            active_roots.insert(r0);
            if r0 > max_root {
                max_root = r0;
            }
        }
        if !dev.device_slot_hex.is_empty() {
            set.insert(dev.device_slot_hex.to_ascii_lowercase());
        }
    }
    for s in known_slots {
        let clean = s.trim().to_ascii_lowercase();
        if !clean.is_empty() {
            set.insert(clean);
        }
    }
    let root_upper = max_root.saturating_add(2).max(2);
    for r in 0..=root_upper {
        set.insert(seed::derive_slot_hex_for_path(slot_token_key, &[r]));
    }
    for r in active_roots {
        for c in 0..=1u32 {
            set.insert(seed::derive_slot_hex_for_path(slot_token_key, &[r, c]));
        }
    }
    set.remove(&own_slot.to_ascii_lowercase());
    set.into_iter().collect()
}

pub(crate) async fn sync_device_manifest_async(node: &Arc<SubverseNode>) {
    let (keys, peer_assoc, candidates, attached) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        if !ak.provisioned {
            return;
        }
        let cands = build_candidate_vault_slots(
            &ak.slot_token_key,
            &ak.base_device_slot_hex,
            &ak.base_known_device_slots,
            &g.vault_devices,
        );
        (ak, g.peer_assoc.clone(), cands, g.attached_sibling_slots.clone())
    };
    if !keys.provisioned {
        return;
    }

    let epochs = keys.all_vault_epoch_secrets();
    let probe_slots: Vec<String> = candidates
        .into_iter()
        .filter(|s| !attached.contains(s))
        .collect();
    let mut discovered_slots: Vec<String> = Vec::new();
    let mut rotation_candidates: Vec<ParsedVaultEpochRotation> = Vec::new();

    for chunk in probe_slots.chunks(4) {
        let futs = chunk.iter().map(|slot| {
            let slot = slot.clone();
            let pa = peer_assoc.clone();
            let db_path = node.db_path.clone();
            let keys_c = keys.clone();
            let epochs_c = epochs.clone();
            async move {
                let mut found = false;
                let mut rots = Vec::new();
                for (ep, ep_sec) in &epochs_c {
                    let vcap = keys_c.derive_vault_read_cap_for_slot_at_epoch(&slot, *ep, ep_sec);
                    let _ = register_read_cap_in_store(&db_path, &vcap);
                    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                        (fit!("id"), vcap.stream_id.clone().fit()),
                        (fit!("pubkey"), vcap.pubkey.to_vec().fit()),
                        (fit!("encrypted"), true.fit()),
                        (fit!("share"), true.fit()),
                        (fit!("timeout-ms"), Item::Int(450)),
                    ];
                    if let Some(ref k) = vcap.key {
                        pairs.push((fit!("key"), k.to_vec().fit()));
                    }
                    if let Some(ref s) = vcap.secret {
                        pairs.push((fit!("secret"), s.to_vec().fit()));
                    }
                    if let Some(ref sh) = vcap.script_hash {
                        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                    }
                    if let Some(ref rid) = vcap.root_id {
                        pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let _ = kcats_p2p::stream_sync(pa.clone(), assoc::Association::derive_iter(pairs).fit())
                        .into_future()
                        .await;
                    if stream_tree_size_in_store(&db_path, &vcap.stream_id) > 0 {
                        found = true;
                        let (items, _) = read_stream_with_frontier(&db_path, &vcap.stream_id);
                        for it in &items {
                            if let Some(e) = extract_assoc_entries(it) {
                                if let Some(rot) = parse_vault_epoch_rotation_entry(&e) {
                                    rots.push(rot);
                                }
                            }
                        }
                    }
                }
                (slot, found, rots)
            }
        });
        for (slot, found, rots) in join_all_tokio(futs).await {
            if found {
                discovered_slots.push(slot);
            }
            rotation_candidates.extend(rots);
        }
    }

    // Apply any discovered VaultEpochRotation chains (epoch -> epoch+1) using device box or pending cold box.
    rotation_candidates.sort_by_key(|r| r.epoch);
    for rot in rotation_candidates {
        let opened = {
            let g = node.inner.lock().unwrap();
            let ak = g
                .personas_order
                .first()
                .and_then(|r| g.personas_keys.get(r))
                .cloned()
                .unwrap_or_else(|| node.keys_snapshot());
            if rot.epoch > ak.vault_epoch {
                try_open_vault_epoch_rotation(
                    &rot,
                    &ak.base_device_slot_hex,
                    &ak.working_dh_sk,
                    g.pending_cold_recovery_dh_sk.as_deref(),
                )
            } else {
                None
            }
        };
        if let Some(new_sec) = opened {
            rotate_local_vault_epoch_async(node, rot.epoch, new_sec, false).await;
        }
    }

    let mut local_plus = keys.base_known_device_slots.clone();
    if !keys.base_device_slot_hex.is_empty() {
        local_plus.push(keys.base_device_slot_hex.clone());
    }
    local_plus.extend(discovered_slots.iter().cloned());
    let merged = sanitize_slot_list(local_plus);
    let prev_sorted = sanitize_slot_list(keys.base_known_device_slots.clone());
    if merged != prev_sorted {
        {
            let mut kw = node.keys.write().unwrap();
            kw.base_known_device_slots = merged.clone();
            let mut pk_slots = Vec::new();
            for bs in &merged {
                let ps = seed::derive_persona_device_slot_with_key(
                    &kw.persona_slot_key,
                    bs,
                    kw.persona_index,
                );
                if !ps.is_empty() && !pk_slots.contains(&ps) {
                    pk_slots.push(ps);
                }
            }
            if !kw.device_slot_hex.is_empty() && !pk_slots.contains(&kw.device_slot_hex) {
                pk_slots.push(kw.device_slot_hex.clone());
            }
            kw.known_device_slots = pk_slots;
        }
        {
            let mut g = node.inner.lock().unwrap();
            for pk in g.personas_keys.values_mut() {
                pk.base_known_device_slots = merged.clone();
                let mut pk_slots = Vec::new();
                for bs in &merged {
                    let ps = seed::derive_persona_device_slot_with_key(
                        &pk.persona_slot_key,
                        bs,
                        pk.persona_index,
                    );
                    if !ps.is_empty() && !pk_slots.contains(&ps) {
                        pk_slots.push(ps);
                    }
                }
                if !pk.device_slot_hex.is_empty() && !pk_slots.contains(&pk.device_slot_hex) {
                    pk_slots.push(pk.device_slot_hex.clone());
                }
                pk.known_device_slots = pk_slots;
            }
            if let Some(ref mut dr) = g.drawer_state {
                dr.known_device_slots = merged.clone();
            }
        }
        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&node.host, &node.db_path) {
            dr.known_device_slots = merged.clone();
            let _ = save_drawer_state(&node.host, &node.db_path, &dr);
        }
    }

    for slot in &merged {
        if slot != &keys.base_device_slot_hex {
            attach_sibling_device_slot(node, slot);
        }
    }
}

/// Discovers published per-device public profile slots for `target_root_bytes` by scanning
/// authenticated `ProfileSlotBeacon` streams in windows of 2 (no mutable Kademlia KV).
pub(crate) async fn discover_public_profile_slots_async(
    peer_assoc: &Item,
    db_path: &Path,
    target_root_bytes: &[u8; 32],
    per_probe_timeout_ms: i64,
) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    let mut k = 0u32;
    while k < 16 {
        let end = (k + 2).min(16);
        let indices: Vec<u32> = (k..end).collect();
        let futs = indices.iter().map(|&idx| {
            let pa = peer_assoc.clone();
            let dbp = db_path.to_path_buf();
            let root = *target_root_bytes;
            async move {
                let beacon_sid = derive_profile_beacon_stream_id(&root, idx);
                let cap = StreamReadCap {
                    stream_id: beacon_sid.clone(),
                    pubkey: root.to_vec(),
                    script_hash: Some(root),
                    root_id: Some(root),
                    key: None,
                    secret: None,
                };
                let _ = register_read_cap_in_store(&dbp, &cap);
                let spec: Item = assoc::Association::derive_iter([
                    (fit!("id"), beacon_sid.clone().fit()),
                    (fit!("pubkey"), root.to_vec().fit()),
                    (fit!("script-hash"), root.to_vec().fit()),
                    (fit!("root-id"), root.to_vec().fit()),
                    (fit!("encrypted"), false.fit()),
                    (fit!("share"), true.fit()),
                    (fit!("timeout-ms"), Item::Int(per_probe_timeout_ms)),
                ])
                .fit();
                let _ = kcats_p2p::stream_sync(pa, spec).into_future().await;
                let ts = stream_tree_size_in_store(&dbp, &beacon_sid);
                let mut slots = Vec::new();
                if ts > 0 {
                    let (items, _) = read_stream_with_frontier(&dbp, &beacon_sid);
                    for it in &items {
                        if let Some(e) = extract_assoc_entries(it) {
                            if e.get("type").and_then(item_as_str).as_deref()
                                == Some("ProfileSlotBeacon")
                            {
                                if let Some(s) = e.get("slot").and_then(item_as_str) {
                                    slots.push(s);
                                }
                            }
                        }
                    }
                }
                (idx, ts, slots)
            }
        });
        let results = join_all_tokio(futs).await;
        let mut saw_empty = false;
        for (_idx, ts, slots) in results {
            found.extend(slots);
            if ts == 0 {
                saw_empty = true;
            }
        }
        if saw_empty {
            break;
        }
        k = end;
    }
    sanitize_slot_list(found)
}

pub(crate) async fn sync_profile_slots_async(node: &Arc<SubverseNode>) {
    let keys = node.keys_snapshot();
    if !keys.provisioned
        || keys.is_anonymous
        || keys.device_slot_hex.is_empty()
        || keys.deleg_lock_edn.is_empty()
        || keys.deleg_signer_edn.is_empty()
    {
        return;
    }
    let my_prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
    if stream_tree_size_in_store(&node.db_path, &my_prof_sid) == 0 {
        return;
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    for k in 0..16u32 {
        let beacon_sid = derive_profile_beacon_stream_id(&keys.root_id_bytes, k);
        let rcap = StreamReadCap {
            stream_id: beacon_sid.clone(),
            pubkey: keys.root_id_bytes.to_vec(),
            script_hash: Some(keys.root_id_bytes),
            root_id: Some(keys.root_id_bytes),
            key: None,
            secret: None,
        };
        let _ = register_read_cap_in_store(&node.db_path, &rcap);
        if stream_tree_size_in_store(&node.db_path, &beacon_sid) == 0 {
            let spec: Item = assoc::Association::derive_iter([
                (fit!("id"), beacon_sid.clone().fit()),
                (fit!("pubkey"), keys.root_id_bytes.to_vec().fit()),
                (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
                (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
                (fit!("encrypted"), false.fit()),
                (fit!("share"), true.fit()),
                (fit!("timeout-ms"), Item::Int(400)),
            ])
            .fit();
            let _ = kcats_p2p::stream_sync(peer_assoc.clone(), spec).into_future().await;
        }
        if stream_tree_size_in_store(&node.db_path, &beacon_sid) > 0 {
            let (items, _) = read_stream_with_frontier(&node.db_path, &beacon_sid);
            let already = items.iter().any(|it| {
                extract_assoc_entries(it).is_some_and(|e| {
                    e.get("type").and_then(item_as_str).as_deref() == Some("ProfileSlotBeacon")
                        && e.get("slot").and_then(item_as_str).as_deref()
                            == Some(keys.device_slot_hex.as_str())
                })
            });
            if already {
                return;
            }
            continue;
        }
        let lock_item = serialize::parse(keys.deleg_lock_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front());
        let signer_item = serialize::parse(keys.deleg_signer_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front());
        let (Some(lock_item), Some(signer_item)) = (lock_item, signer_item) else {
            return;
        };
        let opts: Item = assoc::Association::derive_iter([
            (fit!("id"), beacon_sid.clone().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("provide"), true.fit()),
            (fit!("lock"), lock_item),
            (fit!("signer"), signer_item),
            (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
            (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
        ])
        .fit();
        if let Ok(Item::StreamIn(s)) = kcats_p2p::stream_open(peer_assoc.clone(), opts)
            .into_future()
            .await
        {
            let beacon_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("ProfileSlotBeacon")),
                (fit!("id"), fit!("profile_beacon")),
                (fit!("slot"), keys.device_slot_hex.clone().fit()),
            ])
            .fit();
            let _ = s.put(beacon_item).into_future().await;
            return;
        }
    }
}

/// Materializes a `Snippet` event from `source_stream_id` into the local derived view stream
/// `view:{source_stream_id}` in `graph_store`, inheriting the source stream's `root_id`/`asserter`
/// and propagating `persona_streams` visibility grants.
///
/// Returns `Ok(Some((view_stream_id, target_id)))` when `ev_item` was a `Snippet` node and was
/// materialized, or `Ok(None)` if `ev_item` is not a `Snippet`.
pub(crate) async fn materialize_snippet_event_async(
    db_path: &Path,
    source_stream_id: &str,
    fallback_pk: &[u8],
    ev_item: &Item,
) -> Result<Option<(String, String)>, String> {
    let raw_snip = unwrap_snippet_item(ev_item);
    let Some(ref snip_item) = raw_snip else {
        return Ok(None);
    };
    let Some(e) = extract_assoc_entries(snip_item) else {
        return Ok(None);
    };
    if !e
        .get("type")
        .and_then(item_as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("Snippet"))
    {
        return Ok(None);
    }
    let target_id = e
        .get("target")
        .and_then(item_as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "root".to_string());
    let code = e.get("code").and_then(item_as_str).unwrap_or_default();
    let op = e.get("op").and_then(item_as_str);
    let view_sid = format!("view:{source_stream_id}");
    let ts = now_epoch_ms() / 1000;

    let store_arc = kcats_db::open_shared_store(db_path)
        .map_err(|err| format!("open_shared_store failed: {err:?}"))?;

    // Hydrate current entity tree under short lock (never hold mutex across async eval)
    let current = {
        let store = kcats_db::lock_shared_store(&store_arc);
        store
            .ensure_view_stream(&view_sid, Some(source_stream_id), fallback_pk)
            .map_err(|err| format!("ensure_view_stream({view_sid}) failed: {err:?}"))?;
        let _ = store.sync_view_persona_grants(&view_sid, &[source_stream_id]);
        if op.as_deref() == Some("tombstone") {
            None
        } else {
            let snap = store
                .load_view_entity_tree(&view_sid, &target_id)
                .map_err(|err| format!("load_view_entity_tree({view_sid}, {target_id}) failed: {err:?}"))?;
            kcats::types::container::pipe::materialize::hydrate_typed_item(&target_id, &snap)
                .map_err(|err| format!("hydrate_typed_item failed: {err:?}"))?
        }
    };

    let (nodes, edges) = if op
        .as_deref()
        .is_some_and(|o| o.eq_ignore_ascii_case("tombstone") || o.eq_ignore_ascii_case("delete"))
    {
        (Vec::new(), Vec::new())
    } else {
        let next_opt = kcats::types::container::pipe::materialize::eval_snippet_on_entity(
            current,
            &code,
            kcats::types::container::pipe::materialize::DEFAULT_SNIPPET_MAX_STEPS,
        )
        .await
        .map_err(|err| format!("eval_snippet_on_entity({view_sid}, {target_id}) failed: {err:?}"))?;
        match next_opt {
            None => (Vec::new(), Vec::new()),
            Some(next_item) => kcats::types::container::pipe::materialize::flatten_typed_item(
                &target_id,
                &next_item,
                kcats::types::container::pipe::materialize::DEFAULT_SNIPPET_MAX_NODES,
            )
            .map_err(|err| format!("flatten_typed_item({view_sid}, {target_id}) failed: {err:?}"))?,
        }
    };

    let stats = {
        let mut store = kcats_db::lock_shared_store(&store_arc);
        let st = store
            .apply_view_entity_diff(&view_sid, &target_id, &nodes, &edges, ts)
            .map_err(|err| format!("apply_view_entity_diff({view_sid}, {target_id}) failed: {err:?}"))?;
        if st.total_writes() > 0 {
            let _ = store
                .connection()
                .execute("UPDATE commit_clock SET seq = seq + 1 WHERE id = 1", []);
        }
        st
    };
    if stats.total_writes() > 0 {
        kcats_db::notify_local_stream(db_path, &view_sid);
    }
    Ok(Some((view_sid, target_id)))
}

pub(crate) fn spawn_public_profile_slot_watcher(
    node: &Arc<SubverseNode>,
    peer_root: &str,
    peer_root_bytes: [u8; 32],
    slot_hex: &str,
) {
    let clean_slot = slot_hex.trim().to_ascii_lowercase();
    if clean_slot.is_empty() {
        return;
    }
    let prof_sid = derive_profile_stream_id_for_slot(&peer_root_bytes, &clean_slot);
    if node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&prof_sid)
    {
        return;
    }
    let cap = StreamReadCap {
        stream_id: prof_sid.clone(),
        pubkey: peer_root_bytes.to_vec(),
        script_hash: Some(peer_root_bytes),
        root_id: Some(peer_root_bytes),
        key: None,
        secret: None,
    };
    let from_seq = register_read_cap_in_store(&node.db_path, &cap);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let _peer_root_owned = peer_root.to_string();
    let sid_key = prof_sid.clone();
    let stream_id = prof_sid.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = assoc::Association::derive_iter([
            (fit!("id"), prof_sid.fit()),
            (fit!("pubkey"), peer_root_bytes.to_vec().fit()),
            (fit!("script-hash"), peer_root_bytes.to_vec().fit()),
            (fit!("root-id"), peer_root_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) =
            follow_and_watch_stream_nodes(&db_path, peer_assoc.clone(), spec, &stream_id, from_seq)
                .await
        else {
            return;
        };
        sync_capability_with_retry(
            &peer_assoc,
            &db_path,
            stream_id.clone(),
            &peer_root_bytes,
            Some(peer_root_bytes),
            None,
            true,
        )
        .await;
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            let mut avatar_sid_to_sync: Option<String> = None;
            let mut profile_changed = false;
            if let Some(e) = extract_assoc_entries(&ev_item) {
                match e.get("type").and_then(item_as_str).as_deref() {
                    Some("Snippet") => {
                        if let Ok(Some((view_sid, target_id))) = materialize_snippet_event_async(
                            &node_live.db_path,
                            &stream_id,
                            &peer_root_bytes,
                            &ev_item,
                        )
                        .await
                        {
                            profile_changed = true;
                            if let Ok(store_arc) = kcats_db::open_shared_store(&node_live.db_path) {
                                let store = kcats_db::lock_shared_store(&store_arc);
                                if let Ok(snap) = store.load_view_entity_tree(&view_sid, &target_id) {
                                    for n in &snap.nodes {
                                        if n.node_type == "SubverseIdentity" {
                                            if let Ok(val) =
                                                serde_json::from_str::<serde_json::Value>(&n.properties)
                                            {
                                                if let Some(av) = val
                                                    .get("avatar_stream")
                                                    .and_then(|v| v.as_str())
                                                    .filter(|s| !s.is_empty())
                                                {
                                                    avatar_sid_to_sync = Some(av.to_string());
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Some("SubverseIdentity") => {
                        profile_changed = true;
                        if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                            avatar_sid_to_sync = Some(av_sid);
                        }
                    }
                    _ => {}
                }
            }
            if let Some(av_sid) = avatar_sid_to_sync {
                sync_capability_with_retry(
                    &peer_assoc,
                    &node_live.db_path,
                    av_sid,
                    &peer_root_bytes,
                    Some(peer_root_bytes),
                    None,
                    true,
                )
                .await;
            }
            if profile_changed {
                let wids: Vec<String> = {
                    let g = node_live.inner.lock().unwrap();
                    g.weaves.keys().cloned().collect()
                };
                for wid in wids {
                    node_live
                        .host
                        .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                }
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(sid_key, ah);
    }
}

pub(crate) async fn poll_contact_profile_slots_async(node: &Arc<SubverseNode>) {
    let (peer_assoc, contacts_list) = {
        let g = node.inner.lock().unwrap();
        let mut by_root: HashMap<String, Vec<String>> = HashMap::new();
        for (r, c) in &g.contacts {
            by_root.entry(r.clone()).or_default().extend(c.known_device_slots.iter().cloned());
        }
        for cmap in g.persona_contacts.values() {
            for (r, c) in cmap {
                by_root.entry(r.clone()).or_default().extend(c.known_device_slots.iter().cloned());
            }
        }
        for w in g.weaves.values() {
            if let Some(ref pr) = w.publisher_root {
                let clean = pr.trim();
                if !clean.is_empty() {
                    by_root.entry(clean.to_string()).or_default();
                }
            }
        }
        let list: Vec<(String, Vec<String>)> = by_root
            .into_iter()
            .map(|(r, slots)| (r, sanitize_slot_list(slots)))
            .collect();
        (g.peer_assoc.clone(), list)
    };
    for chunk in contacts_list.chunks(4) {
        let futs = chunk.iter().filter_map(|(root_addr, existing_slots)| {
            let root_bytes = decode_digest_32(root_addr).ok()?;
            let pa = peer_assoc.clone();
            let dbp = node.db_path.clone();
            let ra = root_addr.clone();
            let ex = existing_slots.clone();
            Some(async move {
                let remote_slots =
                    discover_public_profile_slots_async(&pa, &dbp, &root_bytes, 650).await;
                (ra, root_bytes, ex, remote_slots)
            })
        });
        for (root_addr, root_bytes, existing_slots, remote_slots) in join_all_tokio(futs).await {
            let mut combined = existing_slots.clone();
            combined.extend(remote_slots);
            let merged = sanitize_slot_list(combined);
            if merged != existing_slots {
                let mut g = node.inner.lock().unwrap();
                if let Some(c) = g.contacts.get_mut(&root_addr) {
                    c.known_device_slots = merged.clone();
                }
                for cmap in g.persona_contacts.values_mut() {
                    if let Some(c) = cmap.get_mut(&root_addr) {
                        c.known_device_slots = merged.clone();
                    }
                }
            }
            for slot in &merged {
                spawn_public_profile_slot_watcher(node, &root_addr, root_bytes, slot);
            }
        }
    }
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct DmBeaconGrantPayload {
    slot: String,
    dm_secret: [u8; 32],
}

fn parse_dm_beacon_item_for_viewer(
    item: &Item,
    sender_root: &str,
    recipient_root: &str,
    recipient_kem_sk: Option<&[u8; 32]>,
    sender_dm_out_secret: Option<&[u8; 32]>,
) -> Option<(String, Option<[u8; 32]>)> {
    let e = extract_assoc_entries(item)?;
    if e.get("type").and_then(item_as_str).as_deref() != Some("DmSlotBeacon") {
        return None;
    }
    if let Some(recip_sk) = recipient_kem_sk {
        if let Some(sealed) = e.get("sealed_grant").and_then(mapper::resolve_bytes_field) {
            let ctx = format!("subverse-dm-grant-v2:{sender_root}->{recipient_root}");
            if let Ok(pt) = seed::open_with_kem_secret(recip_sk, ctx.as_bytes(), &sealed) {
                if let Ok(parsed) = serde_json::from_slice::<DmBeaconGrantPayload>(&pt) {
                    let clean = parsed.slot.trim().to_ascii_lowercase();
                    if !clean.is_empty() {
                        return Some((clean, Some(parsed.dm_secret)));
                    }
                }
            }
        }
    }
    if let Some(out_sec) = sender_dm_out_secret {
        if let Some(self_box) = e.get("self_box").and_then(mapper::resolve_bytes_field) {
            let self_key = hkdf_derive_32(out_sec, b"subverse-dm-self-box-v2", b"slot");
            if let Ok(pt) = aead_open(&self_key, &[], b"dm-self-slot-v2", &self_box) {
                if let Ok(s) = String::from_utf8(pt) {
                    let clean = s.trim().to_ascii_lowercase();
                    if !clean.is_empty() {
                        return Some((clean, Some(*out_sec)));
                    }
                }
            }
        }
    }
    None
}

fn preferred_dm_beacon_index(keys: &NodeKeys) -> u32 {
    match keys.slot_path.as_slice() {
        [] | [0] => 0,
        [r0] => (*r0).clamp(1, 7),
        [0, c0] => (1 + *c0).min(15),
        [r0, c0, rest @ ..] => {
            let extra: u32 = rest.iter().copied().fold(0u32, u32::wrapping_add);
            2 + ((*r0)
                .wrapping_add(*c0)
                .wrapping_add(extra)
                .wrapping_add(rest.len() as u32)
                % 14)
        }
    }
}

pub(crate) async fn discover_dm_slots_from_beacons_async(
    node: &Arc<SubverseNode>,
    peer_assoc: &Item,
    keys: &NodeKeys,
    sender_root: &str,
    recipient_root: &str,
    rv_token: Option<[u8; 32]>,
    sender_dm_out_secret: Option<[u8; 32]>,
) -> Vec<(String, Option<[u8; 32]>)> {
    let is_incoming = recipient_root == keys.root_address;
    let cursor_key = match rv_token {
        Some(ref t) => format!("{sender_root}->{recipient_root}:rv:{}", hex::encode(&t[..6])),
        None => format!("{sender_root}->{recipient_root}"),
    };
    let saved_window = {
        let g = node.inner.lock().unwrap();
        g.dm_beacon_cursors.get(&cursor_key).copied().unwrap_or(3)
    };
    let mut found: Vec<(String, Option<[u8; 32]>)> = Vec::new();
    let mut local_ts = [0u64; 16];
    let mut max_occupied: Option<u32> = None;
    for idx in 0..16u32 {
        let Some(rcap) =
            derive_dm_beacon_read_cap(sender_root, recipient_root, rv_token.as_ref(), idx)
        else {
            break;
        };
        let ts = stream_tree_size_in_store(&node.db_path, &rcap.stream_id);
        local_ts[idx as usize] = ts;
        if ts > 0 {
            max_occupied = Some(idx);
            let (items, _) = read_stream_with_frontier(&node.db_path, &rcap.stream_id);
            for it in &items {
                if let Some(hit) = parse_dm_beacon_item_for_viewer(
                    it,
                    sender_root,
                    recipient_root,
                    is_incoming.then_some(&keys.dh_secret),
                    sender_dm_out_secret.as_ref(),
                ) {
                    found.push(hit);
                }
            }
        }
    }

    let is_online = kcats_p2p::peer_runtime_info(peer_assoc.clone())
        .into_future()
        .await
        .is_ok_and(|info| !info.connected_peers.is_empty());
    let mut window_end = saved_window
        .max(max_occupied.map(|m| m + 2).unwrap_or(3))
        .clamp(3, 16);
    if is_online {
        let mut probed_empty: HashSet<u32> = HashSet::new();
        loop {
            let indices: Vec<u32> = (0..window_end)
                .filter(|&idx| local_ts[idx as usize] == 0 && !probed_empty.contains(&idx))
                .collect();
            if indices.is_empty() {
                break;
            }
            let s_root_owned = sender_root.to_string();
            let r_root_owned = recipient_root.to_string();
            let my_kem_sk = is_incoming.then_some(keys.dh_secret);
            let futs = indices.iter().filter_map(|&idx| {
                let rcap = derive_dm_beacon_read_cap(
                    &s_root_owned,
                    &r_root_owned,
                    rv_token.as_ref(),
                    idx,
                )?;
                let pa = peer_assoc.clone();
                let dbp = node.db_path.clone();
                let sr = s_root_owned.clone();
                let rr = r_root_owned.clone();
                Some(async move {
                    let _ = register_read_cap_in_store(&dbp, &rcap);
                    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                        (fit!("id"), rcap.stream_id.clone().fit()),
                        (fit!("pubkey"), rcap.pubkey.clone().fit()),
                        (fit!("encrypted"), false.fit()),
                        (fit!("share"), true.fit()),
                        (fit!("timeout-ms"), Item::Int(450)),
                    ];
                    if let Some(ref sh) = rcap.script_hash {
                        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                    }
                    if let Some(ref rid) = rcap.root_id {
                        pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let _ =
                        kcats_p2p::stream_sync(pa, assoc::Association::derive_iter(pairs).fit())
                            .into_future()
                            .await;
                    let ts = stream_tree_size_in_store(&dbp, &rcap.stream_id);
                    let mut hits = Vec::new();
                    if ts > 0 {
                        let (items, _) = read_stream_with_frontier(&dbp, &rcap.stream_id);
                        for it in &items {
                            if let Some(hit) = parse_dm_beacon_item_for_viewer(
                                it,
                                &sr,
                                &rr,
                                my_kem_sk.as_ref(),
                                sender_dm_out_secret.as_ref(),
                            ) {
                                hits.push(hit);
                            }
                        }
                    }
                    (idx, ts, hits)
                })
            });
            let mut results = join_all_tokio(futs).await;
            results.sort_by_key(|(idx, _, _)| *idx);
            for (idx, ts, hits) in results {
                local_ts[idx as usize] = ts;
                if ts > 0 {
                    found.extend(hits);
                    max_occupied = Some(max_occupied.map_or(idx, |m| m.max(idx)));
                } else {
                    probed_empty.insert(idx);
                }
            }
            if max_occupied.is_some_and(|m| m + 1 >= window_end) && window_end < 16 {
                window_end = (window_end + 3).min(16);
            } else {
                break;
            }
        }
    }
    node.inner
        .lock()
        .unwrap()
        .dm_beacon_cursors
        .insert(cursor_key, window_end);
    found
}

pub(crate) async fn announce_dm_slot_async(
    node: &Arc<SubverseNode>,
    owner_root_opt: Option<String>,
    peer_root: &str,
    peer_dh_pub: Vec<u8>,
) {
    if peer_dh_pub.is_empty() {
        return;
    }
    let (keys, wid, peer_assoc, dm_out_secret, rv_token, persist_writes) = {
        let mut g = node.inner.lock().unwrap();
        let keys = owner_root_opt
            .as_deref()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        if !keys.provisioned || keys.device_slot_hex.is_empty() {
            return;
        }
        let wid = peer_weave_id_for_persona(keys.persona_index, &keys.root_address, peer_root);
        let c_opt = g
            .persona_contacts
            .get(&keys.root_address)
            .and_then(|m| m.get(peer_root))
            .or_else(|| g.contacts.get(peer_root));
        let mut out_opt = c_opt
            .and_then(|c| c.dm_out_secret)
            .or_else(|| g.weaves.get(&wid).and_then(|w| w.dm_out_secret));
        let rv_opt = c_opt
            .and_then(|c| c.intro_rv_token)
            .or_else(|| g.weaves.get(&wid).and_then(|w| w.intro_rv_token));
        let mut writes = Vec::new();
        let out_sec = out_opt.take().unwrap_or_else(|| {
            let s = seed::os_csprng_32()
                .map(|z| *z)
                .unwrap_or_else(|_| {
                    hkdf_derive_32(
                        &keys.dh_secret,
                        b"subverse-dm-out-fallback-v2",
                        peer_root.as_bytes(),
                    )
                });
            if let Some(w) = g.weaves.get_mut(&wid) {
                w.dm_out_secret = Some(s);
            }
            let mut updated_c = None;
            if let Some(c) = g
                .persona_contacts
                .entry(keys.root_address.clone())
                .or_default()
                .get_mut(peer_root)
            {
                c.dm_out_secret = Some(s);
                updated_c = Some(c.clone());
            }
            if keys.root_address == g.active_root_address {
                if let Some(c) = g.contacts.get_mut(peer_root) {
                    c.dm_out_secret = Some(s);
                    if updated_c.is_none() {
                        updated_c = Some(c.clone());
                    }
                }
            }
            if let Some(c) = updated_c {
                queue_role_write(
                    &keys,
                    &mut g,
                    "contacts",
                    build_peer_contact_item(&c),
                    &mut writes,
                );
            }
            s
        });
        (keys, wid, g.peer_assoc.clone(), out_sec, rv_opt, writes)
    };
    if !persist_writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, persist_writes).await;
    }

    let is_online = kcats_p2p::peer_runtime_info(peer_assoc.clone())
        .into_future()
        .await
        .is_ok_and(|info| !info.connected_peers.is_empty());
    if !is_online {
        return;
    }

    let grant_payload = DmBeaconGrantPayload {
        slot: keys.device_slot_hex.clone(),
        dm_secret: dm_out_secret,
    };
    let Ok(raw_grant) = serde_json::to_vec(&grant_payload) else {
        return;
    };
    let raw_grant_z = Zeroizing::new(raw_grant);
    let ctx = format!("subverse-dm-grant-v2:{}->{peer_root}", keys.root_address);
    let Ok(sealed_grant) = seed::seal_for_kem_pubkey(&peer_dh_pub, ctx.as_bytes(), &raw_grant_z)
    else {
        return;
    };
    let self_key = hkdf_derive_32(&dm_out_secret, b"subverse-dm-self-box-v2", b"slot");
    let Ok(self_box) = aead_seal(
        &self_key,
        &[],
        b"dm-self-slot-v2",
        keys.device_slot_hex.as_bytes(),
    ) else {
        return;
    };

    let preferred_k = preferred_dm_beacon_index(&keys);
    let mut candidate_order: Vec<u32> = Vec::with_capacity(16);
    candidate_order.push(preferred_k);
    for k in 0..16u32 {
        if k != preferred_k {
            candidate_order.push(k);
        }
    }

    let token_modes: Vec<Option<[u8; 32]>> = match rv_token {
        Some(tok) => vec![Some(tok)],
        None => vec![None],
    };
    let mut all_announced = true;
    for tok_opt in token_modes {
        let mut this_mode_ok = false;
        for k in 0..16u32 {
            let Some(rcap) = derive_dm_beacon_read_cap(
                &keys.root_address,
                peer_root,
                tok_opt.as_ref(),
                k,
            ) else {
                break;
            };
            if stream_tree_size_in_store(&node.db_path, &rcap.stream_id) > 0 {
                let (items, _) = read_stream_with_frontier(&node.db_path, &rcap.stream_id);
                let already = items.iter().any(|it| {
                    parse_dm_beacon_item_for_viewer(
                        it,
                        &keys.root_address,
                        peer_root,
                        None,
                        Some(&dm_out_secret),
                    )
                    .is_some_and(|(s, _)| s == keys.device_slot_hex)
                });
                if already {
                    if let Some(opts) =
                        keys.derive_dm_beacon_open_opts(peer_root, tok_opt.as_ref(), k)
                    {
                        let _ = kcats_p2p::stream_open(peer_assoc.clone(), opts)
                            .into_future()
                            .await;
                    }
                    this_mode_ok = true;
                    break;
                }
            }
        }
        if this_mode_ok {
            continue;
        }
        for &k in &candidate_order {
            let Some(rcap) = derive_dm_beacon_read_cap(
                &keys.root_address,
                peer_root,
                tok_opt.as_ref(),
                k,
            ) else {
                break;
            };
            let _ = register_read_cap_in_store(&node.db_path, &rcap);
            if stream_tree_size_in_store(&node.db_path, &rcap.stream_id) == 0 {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                    (fit!("id"), rcap.stream_id.clone().fit()),
                    (fit!("pubkey"), rcap.pubkey.clone().fit()),
                    (fit!("encrypted"), false.fit()),
                    (fit!("share"), true.fit()),
                    (fit!("timeout-ms"), Item::Int(500)),
                ];
                if let Some(ref sh) = rcap.script_hash {
                    pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                }
                if let Some(ref rid) = rcap.root_id {
                    pairs.push((fit!("root-id"), rid.to_vec().fit()));
                }
                let _ = kcats_p2p::stream_sync(
                    peer_assoc.clone(),
                    assoc::Association::derive_iter(pairs).fit(),
                )
                .into_future()
                .await;
            }
            if stream_tree_size_in_store(&node.db_path, &rcap.stream_id) > 0 {
                let (items, _) = read_stream_with_frontier(&node.db_path, &rcap.stream_id);
                let already = items.iter().any(|it| {
                    parse_dm_beacon_item_for_viewer(
                        it,
                        &keys.root_address,
                        peer_root,
                        None,
                        Some(&dm_out_secret),
                    )
                    .is_some_and(|(s, _)| s == keys.device_slot_hex)
                });
                if already {
                    if let Some(opts) =
                        keys.derive_dm_beacon_open_opts(peer_root, tok_opt.as_ref(), k)
                    {
                        let _ = kcats_p2p::stream_open(peer_assoc.clone(), opts)
                            .into_future()
                            .await;
                    }
                    this_mode_ok = true;
                    break;
                }
                continue;
            }
            let Some(opts) = keys.derive_dm_beacon_open_opts(peer_root, tok_opt.as_ref(), k) else {
                break;
            };
            if let Ok(Item::StreamIn(s)) = kcats_p2p::stream_open(peer_assoc.clone(), opts)
                .into_future()
                .await
            {
                let beacon_item: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("DmSlotBeacon")),
                    (fit!("id"), fit!("dm_beacon")),
                    (fit!("self_box"), self_box.clone().fit()),
                    (fit!("sealed_grant"), sealed_grant.clone().fit()),
                ])
                .fit();
                let _ = s.put_batch(&[beacon_item]).into_future().await;
                this_mode_ok = true;
                break;
            }
        }
        if !this_mode_ok {
            all_announced = false;
        }
    }
    if all_announced {
        node.inner.lock().unwrap().announced_dm_weaves.insert(wid);
    }
}

pub(crate) async fn poll_peer_dm_slots_async(node: &Arc<SubverseNode>) {
    let active_keys = node.keys_snapshot();
    if !active_keys.provisioned {
        return;
    }
    let (peer_assoc, peers) = {
        let g = node.inner.lock().unwrap();
        let list: Vec<(
            String,
            String,
            Vec<u8>,
            Option<Vec<u8>>,
            Option<String>,
            Option<[u8; 32]>,
            Option<[u8; 32]>,
            Option<[u8; 32]>,
        )> = g
            .weaves
            .iter()
            .filter_map(|(wid, w)| {
                if w.kind == WeaveKind::Peer {
                    Some((
                        wid.clone(),
                        w.peer_root.clone()?,
                        w.peer_dh_pub.clone()?,
                        w.peer_author_pk.clone(),
                        w.owner_root.clone(),
                        w.dm_out_secret,
                        w.dm_in_secret,
                        w.intro_rv_token,
                    ))
                } else {
                    None
                }
            })
            .collect();
        (g.peer_assoc.clone(), list)
    };

    let mut all_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
    let mut all_links: Vec<(String, String, i64)> = Vec::new();
    let mut all_auto_intros: Vec<PendingAutoIntro> = Vec::new();
    let mut updated_wids: Vec<String> = Vec::new();
    let mut contact_secret_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();

    for (
        wid,
        peer_root,
        peer_dh_pub,
        peer_author_pk,
        owner_root_opt,
        w_dm_out,
        w_dm_in,
        w_rv_tok,
    ) in peers
    {
        let (keys, eff_dm_out, eff_dm_in, eff_rv_tok) = {
            let g = node.inner.lock().unwrap();
            let k = owner_root_opt
                .as_deref()
                .and_then(|r| g.personas_keys.get(r).cloned())
                .unwrap_or_else(|| active_keys.clone());
            let c_opt = g
                .persona_contacts
                .get(&k.root_address)
                .and_then(|m| m.get(&peer_root))
                .or_else(|| g.contacts.get(&peer_root));
            (
                k,
                w_dm_out.or_else(|| c_opt.and_then(|c| c.dm_out_secret)),
                w_dm_in.or_else(|| c_opt.and_then(|c| c.dm_in_secret)),
                w_rv_tok.or_else(|| c_opt.and_then(|c| c.intro_rv_token)),
            )
        };
        if !keys.provisioned || (keys.is_anonymous && !keys.root_published) {
            continue;
        }
        let mut peer_hits = discover_dm_slots_from_beacons_async(
            node,
            &peer_assoc,
            &keys,
            &peer_root,
            &keys.root_address,
            eff_rv_tok,
            None,
        )
        .await;
        if eff_rv_tok.is_some() && peer_hits.is_empty() {
            peer_hits.extend(
                discover_dm_slots_from_beacons_async(
                    node,
                    &peer_assoc,
                    &keys,
                    &peer_root,
                    &keys.root_address,
                    None,
                    None,
                )
                .await,
            );
        }
        let own_hits = discover_dm_slots_from_beacons_async(
            node,
            &peer_assoc,
            &keys,
            &keys.root_address,
            &peer_root,
            eff_rv_tok,
            eff_dm_out,
        )
        .await;
        let own_beacon_slots: Vec<String> =
            sanitize_slot_list(own_hits.into_iter().map(|(s, _)| s));
        let all_own_slots: Vec<String> = sanitize_slot_list(
            own_beacon_slots
                .iter()
                .cloned()
                .chain(keys.known_device_slots.iter().cloned()),
        );

        let should_announce = if let Some(ref out_sec) = eff_dm_out {
            let my_out_sid = keys.derive_my_dm_out_cap(&peer_root, out_sec).stream_id;
            !node.inner.lock().unwrap().announced_dm_weaves.contains(&wid)
                || (stream_tree_size_in_store(&node.db_path, &my_out_sid) > 0
                    && !own_beacon_slots.contains(&keys.device_slot_hex))
        } else {
            true
        };
        if should_announce {
            announce_dm_slot_async(node, owner_root_opt.clone(), &peer_root, peer_dh_pub.clone())
                .await;
        }

        let peer_slots: Vec<String> =
            sanitize_slot_list(peer_hits.iter().map(|(s, _)| s.clone()));
        let discovered_in_secret: Option<[u8; 32]> =
            peer_hits.iter().rev().find_map(|(_, sec)| *sec).or(eff_dm_in);

        let mut g = node.inner.lock().unwrap();
        let owner_roles = g
            .persona_role_caps
            .get(&keys.root_address)
            .unwrap_or(&g.role_caps)
            .clone();
        let contacts_sids = keys.all_contacts_stream_ids(&owner_roles);
        let mut updated_contact_to_persist: Option<PeerContactInfo> = None;
        if let Some(c) = g
            .persona_contacts
            .entry(keys.root_address.clone())
            .or_default()
            .get_mut(&peer_root)
        {
            let mut merged = c.known_device_slots.clone();
            merged.extend(peer_slots.iter().cloned());
            let clean_merged = sanitize_slot_list(merged);
            let mut c_dirty = false;
            if clean_merged != c.known_device_slots {
                c.known_device_slots = clean_merged;
                c_dirty = true;
            }
            if discovered_in_secret.is_some() && c.dm_in_secret != discovered_in_secret {
                c.dm_in_secret = discovered_in_secret;
                c_dirty = true;
            }
            if c_dirty {
                updated_contact_to_persist = Some(c.clone());
            }
        }
        if keys.root_address == g.active_root_address {
            if let Some(c) = g.contacts.get_mut(&peer_root) {
                let mut merged = c.known_device_slots.clone();
                merged.extend(peer_slots.iter().cloned());
                c.known_device_slots = sanitize_slot_list(merged);
                if discovered_in_secret.is_some() {
                    c.dm_in_secret = discovered_in_secret;
                }
            }
        }
        if let Some(ref c_pers) = updated_contact_to_persist {
            queue_role_write(
                &keys,
                &mut g,
                "contacts",
                build_peer_contact_item(c_pers),
                &mut contact_secret_writes,
            );
        }
        let mut weave_secret_dirty = false;
        {
            let SessionInner {
                ref mut weaves,
                ref contacts,
                ref persona_contacts,
                ref mut pending_intros,
                ref mut pending_intro_dh,
                ref mut pending_intro_rv,
                ref mut pending_intro_slots,
                ref mut intro_statuses,
                ..
            } = *g;
            let owner_contacts = persona_contacts.get(&keys.root_address).unwrap_or(contacts);
            if let Some(w) = weaves.get_mut(&wid) {
                let mut added = false;
                if discovered_in_secret.is_some() && w.dm_in_secret != discovered_in_secret {
                    w.dm_in_secret = discovered_in_secret;
                    weave_secret_dirty = true;
                }
                for (slot, hit_sec_opt) in &peer_hits {
                    if let Some(in_sec) = (*hit_sec_opt).or(discovered_in_secret) {
                        let rcap = keys.derive_peer_in_cap_for_slot(
                            &peer_root,
                            &in_sec,
                            peer_author_pk.as_deref(),
                            Some(slot),
                        );
                        grant_stream_to_persona(&node.db_path, &keys.root_address, &rcap.stream_id);
                        if !w.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                            w.input_caps.push(rcap);
                            added = true;
                        }
                    }
                }
                if let Some(ref in_sec) = discovered_in_secret {
                    for slot in &peer_slots {
                        let rcap = keys.derive_peer_in_cap_for_slot(
                            &peer_root,
                            in_sec,
                            peer_author_pk.as_deref(),
                            Some(slot),
                        );
                        grant_stream_to_persona(&node.db_path, &keys.root_address, &rcap.stream_id);
                        if !w.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                            w.input_caps.push(rcap);
                            added = true;
                        }
                    }
                }
                if let Some(ref out_sec) = w.dm_out_secret.or(eff_dm_out) {
                    for slot in &all_own_slots {
                        let rcap =
                            keys.derive_my_dm_read_cap_for_slot(&peer_root, out_sec, slot);
                        grant_stream_to_persona(&node.db_path, &keys.root_address, &rcap.stream_id);
                        if !w.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                            w.input_caps.push(rcap);
                            added = true;
                        }
                    }
                }
                if added {
                    let mut ictx = HydrateIntroContext {
                        self_root: &keys.root_address,
                        self_dh_sk: &keys.dh_secret,
                        contacts_sids,
                        contacts: owner_contacts,
                        pending_intros,
                        pending_intro_dh,
                        pending_intro_rv,
                        pending_intro_slots,
                        intro_statuses,
                        pending_links: Vec::new(),
                        pending_auto_intros: Vec::new(),
                    };
                    for (c, f) in hydrate_weave_inputs_sync(&node.db_path, w, Some(&mut ictx)) {
                        all_watchers.push((wid.clone(), c, f));
                    }
                    all_links.extend(ictx.pending_links);
                    all_auto_intros.extend(ictx.pending_auto_intros);
                    updated_wids.push(wid.clone());
                }
            }
        }
        if weave_secret_dirty {
            queue_weave_persist(&keys, &mut g, &wid, &mut contact_secret_writes);
        }
    }
    if !contact_secret_writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, contact_secret_writes).await;
    }

    if !all_links.is_empty() || !all_auto_intros.is_empty() {
        let mut writes = Vec::new();
        let mut auto_added = Vec::new();
        {
            let mut g = node.inner.lock().unwrap();
            let mut by_owner_links: HashMap<String, Vec<(String, String, i64)>> = HashMap::new();
            for (c, l, ts) in all_links {
                let ok = g
                    .weaves
                    .values()
                    .find(|w| w.peer_root.as_deref() == Some(c.as_str()))
                    .and_then(|w| w.owner_root.clone())
                    .unwrap_or_else(|| active_keys.root_address.clone());
                by_owner_links.entry(ok).or_default().push((c, l, ts));
            }
            for (oroot, links) in by_owner_links {
                let okeys = g
                    .personas_keys
                    .get(&oroot)
                    .cloned()
                    .unwrap_or_else(|| active_keys.clone());
                queue_verified_links_locked(&node.db_path, &okeys, &mut g, links, &mut writes);
            }
            if !all_auto_intros.is_empty() {
                let mut by_owner_autos: HashMap<String, Vec<PendingAutoIntro>> = HashMap::new();
                for ai in all_auto_intros {
                    let ok = g
                        .weaves
                        .get(&ai.view.introducer_weave_id)
                        .and_then(|w| w.owner_root.clone())
                        .unwrap_or_else(|| active_keys.root_address.clone());
                    by_owner_autos.entry(ok).or_default().push(ai);
                }
                for (oroot, autos) in by_owner_autos {
                    let okeys = g
                        .personas_keys
                        .get(&oroot)
                        .cloned()
                        .unwrap_or_else(|| active_keys.clone());
                    let added_batch = queue_auto_intros_locked(
                        &node.db_path,
                        &okeys,
                        &mut g,
                        autos,
                        &mut writes,
                        &mut all_watchers,
                    );
                    auto_added.extend(added_batch);
                }
                for (awid, iwid, _) in &auto_added {
                    if !updated_wids.contains(awid) {
                        updated_wids.push(awid.clone());
                    }
                    if g.weaves.contains_key(iwid) && !updated_wids.contains(iwid) {
                        updated_wids.push(iwid.clone());
                    }
                }
            }
        }
        flush_pending_writes_async(&peer_assoc, writes).await;
        if !auto_added.is_empty() {
            spawn_unwatched_contact_profiles(node);
            spawn_weave_local_input_pumps(node);
            node.wake_mesh_worker();
            let weak_poll = Arc::downgrade(node);
            let auto_wids: Vec<String> = auto_added.iter().map(|(w, _, _)| w.clone()).collect();
            TOKIO_RT.spawn(async move {
                for delay_ms in [350u64, 750, 1200, 1800, 2500] {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let Some(n) = weak_poll.upgrade() else {
                        return;
                    };
                    let all_in = {
                        let g = n.inner.lock().unwrap();
                        auto_wids.iter().all(|wid| {
                            g.weaves
                                .get(wid)
                                .is_none_or(|w| w.dm_in_secret.is_some())
                        })
                    };
                    if all_in {
                        return;
                    }
                    n.wake_mesh_worker();
                }
            });
        }
    }
    if !all_watchers.is_empty() {
        spawn_weave_input_watchers(node, all_watchers);
    }
    for wid in updated_wids {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
}

async fn process_commit_scan(
    weak: &Weak<SubverseNode>,
    db_path: &Path,
    tracker: &mut SubstreamTrackerState,
    extra_touched: Vec<String>,
) {
    let mut scan = scan_commits_for_keys_and_substreams(db_path, tracker);
    for sid in extra_touched {
        scan.populated_sids.insert(sid);
    }
    let Some(node_live) = weak.upgrade() else {
        return;
    };
    let peer_assoc = node_live.inner.lock().unwrap().peer_assoc.clone();
    for (_sid, spec) in scan.follow_specs {
        let _ = kcats_p2p::stream_follow(peer_assoc.clone(), spec)
            .into_future()
            .await;
    }

    if scan.populated_sids.is_empty() {
        return;
    }

    // Expand populated streams transitively up parent_sids (bounded BFS).
    let mut affected: HashSet<String> = HashSet::new();
    let mut queue: std::collections::VecDeque<String> = scan.populated_sids.into_iter().collect();
    while let Some(sid) = queue.pop_front() {
        if !affected.insert(sid.clone()) {
            continue;
        }
        if let Some(parents) = tracker.parent_sids.get(&sid) {
            for p in parents {
                if !affected.contains(p) {
                    queue.push_back(p.clone());
                }
            }
        }
    }

    // Also check if any newly populated stream contains `KcatsModule` or `NodeType` definitions
    // so counterparty/schema weaves refresh their word suggestions immediately.
    let mut module_asserters: HashSet<String> = HashSet::new();
    let mut module_or_schema_streams: HashSet<String> = HashSet::new();
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        let store = kcats_db::lock_shared_store(&shared);
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT DISTINCT _stream_id, _asserter FROM current_nodes WHERE type IN ('KcatsModule', 'NodeType')",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))) {
                for (sid, asserter) in rows.flatten() {
                    if affected.contains(&sid) {
                        module_or_schema_streams.insert(sid);
                        if !asserter.is_empty() {
                            module_asserters.insert(asserter);
                        }
                    }
                }
            }
        };
    }

    let map_stream_hit = node_live.map_tiles.has_any_held_stream(&affected);
    let (mut affected_weaves, stack_affected, stack_depth, fg_weave) = {
        let mut g = node_live.inner.lock().unwrap();
        if !module_or_schema_streams.is_empty() {
            g.schema_registry.refresh_if_needed();
        }
        let mut wids = Vec::new();
        for (wid, w) in g.weaves.iter_mut() {
            let matches_module = w
                .peer_root
                .as_ref()
                .is_some_and(|pr| module_asserters.contains(pr))
                || w.declared_schemas
                    .iter()
                    .any(|s| module_or_schema_streams.contains(s) || affected.contains(s));
            let matches_weave = w.input_caps.iter().any(|c| affected.contains(&c.stream_id))
                || w.items
                    .iter()
                    .any(|r| item_references_any_stream(&r.item, &affected))
                || matches_module;
            if matches_weave {
                refresh_weave_preview(db_path, w, None);
                wids.push(wid.clone());
            }
        }
        let stack_hit = stack_to_vec(&g.env)
            .iter()
            .any(|it| item_references_any_stream(it, &affected));
        let depth = g.env.stack.len() as u32;
        (wids, stack_hit, depth, g.active_foreground_weave.clone())
    };
    if map_stream_hit {
        let target_wid = fg_weave.unwrap_or_else(|| "map_tiles".to_string());
        if !affected_weaves.contains(&target_wid) {
            affected_weaves.push(target_wid);
        }
    }
    let any_weave = !affected_weaves.is_empty();
    for wid in affected_weaves {
        node_live.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    if any_weave || stack_affected {
        node_live.host.on_event(NodeEvent::StackChanged { depth: stack_depth });
    }
}

/// Background commit-bus watcher that scans newly committed nodes globally for embedded substream
/// references and stream keys, reconciles inline / `stream_keyring` / blind `opaque_chunks` states,
/// auto-follows unseen substreams with cycle & depth guards, and refreshes affected weaves/stack UI.
pub(crate) fn spawn_key_indexer_watcher(node: &Arc<SubverseNode>) {
    const KEY: &str = "__key_indexer__";
    {
        let g = node.inner.lock().unwrap();
        if g.watched_system_streams.contains_key(KEY) {
            return;
        }
    }
    let weak = Arc::downgrade(node);
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        // Subscribe BEFORE initial catch-up so no commits in between can be missed.
        let mut commit_rx = kcats_db::subscribe_db_commits(&db_path);
        let mut tracker = SubstreamTrackerState::default();
        process_commit_scan(&weak, &db_path, &mut tracker, Vec::new()).await;
        loop {
            match commit_rx.recv().await {
                Ok(notice) => {
                    if weak.upgrade().is_none() {
                        return;
                    }
                    let mut touched: Vec<String> = notice.touched_streams;
                    // Coalesce rapid bursts of commits into a single scan.
                    while let Ok(more) = commit_rx.try_recv() {
                        touched.extend(more.touched_streams);
                    }
                    process_commit_scan(&weak, &db_path, &mut tracker, touched).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    if weak.upgrade().is_none() {
                        return;
                    }
                    while commit_rx.try_recv().is_ok() {}
                    process_commit_scan(&weak, &db_path, &mut tracker, Vec::new()).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(KEY) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(KEY.to_string(), ah);
    }
}

pub(crate) fn spawn_system_stream_watchers(
    node: &Arc<SubverseNode>,
    root_frontier: u64,
    vault_frontier: u64,
    settings_frontier: u64,
    contacts_frontier: u64,
    weaves_frontier: u64,
) {
    spawn_key_indexer_watcher(node);
    // Resume watching any previously accepted backup manifests
    let saved_acceptances: Vec<BackupAcceptanceRecord> = node
        .inner
        .lock()
        .unwrap()
        .backup_acceptances
        .values()
        .filter(|a| a.status == "active")
        .cloned()
        .collect();
    for acc in saved_acceptances {
        if let Some(ref mcap) = acc.manifest_stream_cap {
            if let Some(rc) = StreamReadCap::from_item(mcap) {
                let _ = register_read_cap_in_store(&node.db_path, &rc);
            }
        }
        spawn_backup_manifest_watcher(node, acc);
    }
    spawn_own_backup_manifest_refresher(node);
    let weak_node = Arc::downgrade(node);
    let (peer_assoc, anchor_keys, persona_entries) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        let entries: Vec<(NodeKeys, HashMap<String, StreamWriteCap>)> = if g.personas_order.is_empty() {
            vec![(ak.clone(), g.role_caps.clone())]
        } else {
            g.personas_order
                .iter()
                .filter_map(|r| {
                    let k = g.personas_keys.get(r)?.clone();
                    let rc = g.persona_role_caps.get(r).cloned().unwrap_or_default();
                    Some((k, rc))
                })
                .collect()
        };
        (g.peer_assoc.clone(), ak, entries)
    };
    if !anchor_keys.provisioned {
        return;
    }

    // 1. Root Public Identity Stream watcher (anchor + any additional published non-anon roots)
    for (pkeys, proles) in &persona_entries {
        if !pkeys.is_anonymous && (pkeys.persona_index == 0 || pkeys.root_published) {
            let root_sid = pkeys.root_address.clone();
            let already_root = node
                .inner
                .lock()
                .unwrap()
                .watched_system_streams
                .contains_key(&root_sid);
            if !already_root {
                let r_front = if pkeys.persona_index == 0 {
                    root_frontier
                } else {
                    read_stream_with_frontier(&node.db_path, &root_sid).1
                };
                let root_id_bytes = pkeys.root_id_bytes;
                let weak_r = Weak::clone(&weak_node);
                let pa = peer_assoc.clone();
                let rsid_key = root_sid.clone();
                let stream_id = root_sid.clone();
                let db_path = node.db_path.clone();
                let join = TOKIO_RT.spawn(async move {
                    let spec = assoc::Association::derive_iter([
                        (fit!("id"), root_sid.fit()),
                        (fit!("script-hash"), root_id_bytes.to_vec().fit()),
                        (fit!("root-id"), root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("from-seq"), Item::Int(r_front as i64)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let Ok(stream_out) = follow_and_watch_stream_nodes(
                        &db_path,
                        pa.clone(),
                        spec,
                        &stream_id,
                        r_front,
                    )
                    .await
                    else {
                        return;
                    };
                    while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                        let Some(node_live) = weak_r.upgrade() else {
                            return;
                        };
                        if let Some(e) = extract_assoc_entries(&ev_item) {
                            if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                                apply_own_profile_event(&node_live, &pa, root_id_bytes, &e).await;
                            }
                        }
                    }
                });
                let ah = join.abort_handle();
                let mut g = node.inner.lock().unwrap();
                if g.watched_system_streams.contains_key(&rsid_key) {
                    ah.abort();
                } else {
                    g.watched_system_streams.insert(rsid_key, ah);
                }
            }
        }

        // Per-persona private `"contacts"` & `"media"` watchers
        if let Some(ccap) = proles.get("contacts").cloned() {
            let cf = if pkeys.persona_index == 0 && contacts_frontier > 0 {
                contacts_frontier
            } else {
                read_stream_with_frontier(&node.db_path, &ccap.stream_id).1
            };
            spawn_role_stream_watcher(
                node,
                "contacts",
                ccap.to_read_cap(),
                cf,
                false,
                Some(pkeys.root_address.clone()),
            );
        }
        if let Some(mcap) = proles.get("media").cloned() {
            let mf = read_stream_with_frontier(&node.db_path, &mcap.stream_id).1;
            spawn_role_stream_watcher(
                node,
                "media",
                mcap.to_read_cap(),
                mf,
                false,
                Some(pkeys.root_address.clone()),
            );
        }
    }

    // 1b. Anchor per-device profile(slot) watcher
    spawn_own_profile_slot_watcher(node, &anchor_keys.base_device_slot_hex);

    // 2. Private Vault Stream watcher (own device write slot on anchor)
    {
        let v_cap = anchor_keys.vault_cap.to_read_cap();
        let v_sid_key = v_cap.stream_id.clone();
        let already_v = node
            .inner
            .lock()
            .unwrap()
            .watched_system_streams
            .contains_key(&v_sid_key);
        if !already_v {
            let weak_v = Weak::clone(&weak_node);
            let pa = peer_assoc.clone();
            let db_path = node.db_path.clone();
            let join = TOKIO_RT.spawn(async move {
                let spec = v_cap.to_watch_spec(vault_frontier, true);
                let Ok(stream_out) = follow_and_watch_stream_nodes(
                    &db_path,
                    pa.clone(),
                    spec,
                    &v_cap.stream_id,
                    vault_frontier,
                )
                .await
                else {
                    return;
                };
                while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                    let Some(node_live) = weak_v.upgrade() else {
                        return;
                    };
                    let Some(e) = extract_assoc_entries(&ev_item) else {
                        continue;
                    };
                    match e.get("type").and_then(item_as_str).as_deref() {
                        Some("VaultStream") => {
                            let (Some(role), Some(cap)) = (
                                e.get("role").and_then(item_as_str),
                                StreamWriteCap::from_item(&ev_item),
                            ) else {
                                continue;
                            };
                            let _ = register_write_cap_in_store(&node_live.db_path, &cap);
                            let (prev_sid, owner_opt) = {
                                let mut g = node_live.inner.lock().unwrap();
                                g.recorded_vault_roles.insert(role.clone());
                                let ak_root = g
                                    .personas_order
                                    .first()
                                    .cloned()
                                    .unwrap_or_else(|| g.active_root_address.clone());
                                let prev = if let Some(amap) = g.persona_role_caps.get_mut(&ak_root) {
                                    amap.insert(role.clone(), cap.clone()).map(|c| c.stream_id)
                                } else {
                                    g.role_caps.insert(role.clone(), cap.clone()).map(|c| c.stream_id)
                                };
                                if g.active_root_address == ak_root {
                                    g.role_caps.insert(role.clone(), cap.clone());
                                }
                                let owner = if is_global_vault_role(&role) {
                                    None
                                } else {
                                    Some(ak_root)
                                };
                                (prev, owner)
                            };
                            if prev_sid.as_deref() != Some(cap.stream_id.as_str()) {
                                spawn_role_stream_watcher(
                                    &node_live,
                                    &role,
                                    cap.to_read_cap(),
                                    0,
                                    false,
                                    owner_opt,
                                );
                            }
                        }
                        Some("VaultDevice") => {
                            if let Some(rec) = parse_vault_device_entry(&e) {
                                {
                                    let mut g = node_live.inner.lock().unwrap();
                                    upsert_vault_device_record(&mut g.vault_devices, rec.clone());
                                }
                                republish_hot_persona_grants_for_new_sibling_async(&node_live, &rec)
                                    .await;
                                node_live.host.on_event(NodeEvent::DevicePairChanged);
                            }
                        }
                        Some("VaultEpochRotation") => {
                            if let Some(rot) = parse_vault_epoch_rotation_entry(&e) {
                                let opened = {
                                    let g = node_live.inner.lock().unwrap();
                                    let ak = g
                                        .personas_order
                                        .first()
                                        .and_then(|r| g.personas_keys.get(r))
                                        .cloned()
                                        .unwrap_or_else(|| node_live.keys_snapshot());
                                    if rot.epoch > ak.vault_epoch {
                                        try_open_vault_epoch_rotation(
                                            &rot,
                                            &ak.base_device_slot_hex,
                                            &ak.working_dh_sk,
                                            g.pending_cold_recovery_dh_sk.as_deref(),
                                        )
                                    } else {
                                        None
                                    }
                                };
                                if let Some(new_sec) = opened {
                                    rotate_local_vault_epoch_async(
                                        &node_live,
                                        rot.epoch,
                                        new_sec,
                                        false,
                                    )
                                    .await;
                                }
                            }
                        }
                        Some("VaultCustomStream") => {
                            let (peer_live, default_owner, owner_keys_opt) = {
                                let g = node_live.inner.lock().unwrap();
                                let owner = e
                                    .get("owner_root")
                                    .and_then(item_as_str)
                                    .unwrap_or_default();
                                let ok = g.personas_keys.get(&owner).cloned();
                                (g.peer_assoc.clone(), g.active_root_address.clone(), ok)
                            };
                            if let Some(spec) = apply_vault_custom_stream_item(
                                &node_live.db_path,
                                owner_keys_opt.as_ref(),
                                &default_owner,
                                &ev_item,
                            ) {
                                let _ = kcats_p2p::stream_follow(peer_live, spec).into_future().await;
                            }
                        }
                        Some("VaultFollowedStream") => {
                            let (peer_live, default_owner) = {
                                let g = node_live.inner.lock().unwrap();
                                (g.peer_assoc.clone(), g.active_root_address.clone())
                            };
                            if let Some(spec) = apply_vault_followed_stream_item(
                                &node_live.db_path,
                                &default_owner,
                                &ev_item,
                            ) {
                                let _ = kcats_p2p::stream_follow(peer_live, spec).into_future().await;
                            }
                        }
                        _ => {}
                    }
                }
            });
            let ah = join.abort_handle();
            let mut g = node.inner.lock().unwrap();
            if g.watched_system_streams.contains_key(&v_sid_key) {
                ah.abort();
            } else {
                g.watched_system_streams.insert(v_sid_key, ah);
            }
        }
    }

    // 3. Global own-device role substream watchers (`personas`, `weaves`, `settings`) on anchor
    let anchor_roles = {
        let g = node.inner.lock().unwrap();
        g.persona_role_caps
            .get(&anchor_keys.root_address)
            .cloned()
            .unwrap_or_else(|| g.role_caps.clone())
    };
    if let Some(pcap) = anchor_roles.get("personas").cloned() {
        let pf = read_stream_with_frontier(&node.db_path, &pcap.stream_id).1;
        spawn_role_stream_watcher(node, "personas", pcap.to_read_cap(), pf, false, None);
    }
    if let Some(wcap) = anchor_roles.get("weaves").cloned() {
        spawn_role_stream_watcher(
            node,
            "weaves",
            wcap.to_read_cap(),
            weaves_frontier,
            false,
            None,
        );
    }
    if let Some(scap) = anchor_roles.get("settings").cloned() {
        spawn_role_stream_watcher(
            node,
            "settings",
            scap.to_read_cap(),
            settings_frontier,
            false,
            None,
        );
    }
    if let Some(tcap) = anchor_roles.get("tutorial").cloned() {
        let tf = read_stream_with_frontier(&node.db_path, &tcap.stream_id).1;
        grant_stream_to_persona(&node.db_path, &anchor_keys.root_address, &tcap.stream_id);
        spawn_role_stream_watcher(node, "tutorial", tcap.to_read_cap(), tf, false, None);
    }

    // 4. Strictly read-only watchers for all paired sibling device slots
    for slot in &anchor_keys.base_known_device_slots {
        if slot != &anchor_keys.base_device_slot_hex {
            attach_sibling_device_slot(node, slot);
        }
    }
}

pub(crate) fn spawn_role_stream_watcher(
    node: &Arc<SubverseNode>,
    role: &str,
    read_cap: StreamReadCap,
    from_seq: u64,
    from_sibling: bool,
    owner_root_opt: Option<String>,
) {
    let already_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&read_cap.stream_id);
    if already_watched {
        return;
    }
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let role_name = role.to_string();
    let sid_key = read_cap.stream_id.clone();
    let db_path = node.db_path.clone();

    let join = TOKIO_RT.spawn(async move {
        let spec = read_cap.to_watch_spec(from_seq, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &read_cap.stream_id,
            from_seq,
        )
        .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            match role_name.as_str() {
                "personas" => {
                    if let Some(e) = extract_assoc_entries(&ev_item) {
                        if e.get("type").and_then(item_as_str).as_deref() == Some("VaultPersona") {
                            if let Some(parsed) = parse_vault_persona_entry(&e) {
                                let (new_info, drawer_to_save) = {
                                    let mut g = node_live.inner.lock().unwrap();
                                    let res = reconcile_vault_persona_locked(
                                        &node_live.db_path,
                                        &parsed,
                                        &mut g,
                                    );
                                    (res, g.drawer_state.clone())
                                };
                                if let Some(ref dr) = drawer_to_save {
                                    let _ = save_drawer_state(&node_live.host, &node_live.db_path, dr);
                                }
                                if let Some((_rec, new_pkeys, new_proles, _)) = new_info {
                                    if let Some(ccap) = new_proles.get("contacts").cloned() {
                                        let cf = read_stream_with_frontier(&node_live.db_path, &ccap.stream_id).1;
                                        spawn_role_stream_watcher(
                                            &node_live,
                                            "contacts",
                                            ccap.to_read_cap(),
                                            cf,
                                            false,
                                            Some(new_pkeys.root_address.clone()),
                                        );
                                    }
                                    if let Some(mcap) = new_proles.get("media").cloned() {
                                        let mf = read_stream_with_frontier(&node_live.db_path, &mcap.stream_id).1;
                                        spawn_role_stream_watcher(
                                            &node_live,
                                            "media",
                                            mcap.to_read_cap(),
                                            mf,
                                            false,
                                            Some(new_pkeys.root_address.clone()),
                                        );
                                    }
                                    for bslot in &new_pkeys.base_known_device_slots {
                                        if bslot != &new_pkeys.base_device_slot_hex {
                                            let p_sib_slot = seed::derive_persona_device_slot_with_key(
                                                &new_pkeys.persona_slot_key,
                                                bslot,
                                                new_pkeys.persona_index,
                                            );
                                            for role_sub in ["contacts", "media"] {
                                                let rcap = new_pkeys.derive_role_read_cap_for_slot(role_sub, &p_sib_slot);
                                                let rf = register_read_cap_in_store(&node_live.db_path, &rcap);
                                                grant_stream_to_persona(&node_live.db_path, &new_pkeys.root_address, &rcap.stream_id);
                                                spawn_role_stream_watcher(
                                                    &node_live,
                                                    role_sub,
                                                    rcap,
                                                    rf,
                                                    true,
                                                    Some(new_pkeys.root_address.clone()),
                                                );
                                            }
                                        }
                                    }
                                }
                                node_live.host.on_event(NodeEvent::OnboardingChanged);
                            }
                        }
                    }
                }
                "weaves" => {
                    let (mut res, anchor_keys, deferred_launches) = {
                        let mut g = node_live.inner.lock().unwrap();
                        let ak = g
                            .personas_order
                            .first()
                            .and_then(|r| g.personas_keys.get(r).cloned())
                            .unwrap_or_else(|| node_live.keys_snapshot());
                        let mut deferred = Vec::new();
                        let r = apply_persisted_weave_item_deferred(
                            &node_live.db_path,
                            &ak,
                            from_sibling,
                            &mut g,
                            &ev_item,
                            &mut deferred,
                        );
                        (r, ak, deferred)
                    };
                    for pending in deferred_launches {
                        if let Ok(launched) =
                            execute_pending_custom_weave_launch_async(&node_live.db_path, pending)
                                .await
                        {
                            let mut pumps = Vec::new();
                            let wid = {
                                let mut g = node_live.inner.lock().unwrap();
                                let mut dummy_writes = Vec::new();
                                let mut dummy_touched = Vec::new();
                                commit_launched_custom_weave_locked(
                                    &anchor_keys,
                                    &mut g,
                                    launched,
                                    &mut dummy_writes,
                                    &mut pumps,
                                    &mut dummy_touched,
                                )
                            };
                            res = Some((wid, Vec::new(), pumps.into_iter().next(), Vec::new(), Vec::new()));
                        }
                    }
                    if let Some((wid, mut watchers, pump_opt, pending_links, pending_auto)) = res {
                        let mut touched = vec![wid.clone()];
                        if !pending_links.is_empty() || !pending_auto.is_empty() {
                            let mut link_writes = Vec::new();
                            let auto_added = {
                                let mut g = node_live.inner.lock().unwrap();
                                let w_keys = g
                                    .weaves
                                    .get(&wid)
                                    .and_then(|w| w.owner_root.as_deref())
                                    .and_then(|r| g.personas_keys.get(r).cloned())
                                    .unwrap_or(anchor_keys);
                                queue_verified_links_locked(
                                    &node_live.db_path,
                                    &w_keys,
                                    &mut g,
                                    pending_links,
                                    &mut link_writes,
                                );
                                let added = queue_auto_intros_locked(
                                    &node_live.db_path,
                                    &w_keys,
                                    &mut g,
                                    pending_auto,
                                    &mut link_writes,
                                    &mut watchers,
                                );
                                for (awid, iwid, _) in &added {
                                    if !touched.contains(awid) {
                                        touched.push(awid.clone());
                                    }
                                    if g.weaves.contains_key(iwid) && !touched.contains(iwid) {
                                        touched.push(iwid.clone());
                                    }
                                }
                                added
                            };
                            flush_pending_writes_async(&peer_assoc, link_writes).await;
                            if !auto_added.is_empty() {
                                spawn_unwatched_contact_profiles(&node_live);
                                node_live.wake_mesh_worker();
                            }
                        }
                        if let Some((pwid, rx)) = pump_opt {
                            spawn_weave_display_pump(Arc::downgrade(&node_live), pwid, rx);
                        }
                        spawn_weave_input_watchers(&node_live, watchers);
                        spawn_weave_local_input_pumps(&node_live);
                        for twid in touched {
                            node_live.host.on_event(NodeEvent::WeaveUpdated { weave_id: twid });
                        }
                    }
                }
                "settings" => {
                    let new_relays = {
                        let mut g = node_live.inner.lock().unwrap();
                        let inner = &mut *g;
                        apply_node_settings_item(
                            &ev_item,
                            &mut inner.shipping_address,
                            &mut inner.saved_relays,
                            &mut inner.seeded_batteries,
                        )
                    };
                    for r in new_relays {
                        let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.fit())
                            .into_future()
                            .await;
                    }
                }
                "contacts" => {
                    if let Some(e) = extract_assoc_entries(&ev_item) {
                        match e.get("type").and_then(item_as_str).as_deref() {
                            Some("PeerContact") => {
                                if let (Some(root_addr), Some(dev), Some(dh_pk)) = (
                                    e.get("root_address").and_then(item_as_str),
                                    e.get("device_name").and_then(item_as_str),
                                    e.get("dh_pubkey").and_then(extract_var_bytes),
                                ) {
                                    let auth_pk = e.get("author_pubkey").and_then(extract_var_bytes);
                                    let item_dm_out = e.get("dm_out_secret").and_then(extract_bytes_32);
                                    let item_dm_in = e.get("dm_in_secret").and_then(extract_bytes_32);
                                    let item_rv_tok = e.get("intro_rv_token").and_then(extract_bytes_32);
                                    let item_slots = match e.get("device_slots") {
                                        Some(Item::List(l)) => {
                                            sanitize_slot_list(l.iter().filter_map(item_as_str))
                                        }
                                        _ => Vec::new(),
                                    };
                                    let last_seen = e
                                        .get("last_seen_ms")
                                        .and_then(mapper::item_as_i64)
                                        .unwrap_or(0);
                                    let mut extra_watchers = Vec::new();
                                    let mut auto_writes = Vec::new();
                                    let mut added_autos = Vec::new();
                                    let peer_wid = {
                                        let mut g = node_live.inner.lock().unwrap();
                                        let owner_keys = owner_root_opt
                                            .as_deref()
                                            .and_then(|r| g.personas_keys.get(r).cloned())
                                            .unwrap_or_else(|| node_live.keys_snapshot());
                                        let pwid = peer_weave_id_for_persona(
                                            owner_keys.persona_index,
                                            &owner_keys.root_address,
                                            &root_addr,
                                        );
                                        let p_contacts = g
                                            .persona_contacts
                                            .entry(owner_keys.root_address.clone())
                                            .or_default();
                                        let prev_c = p_contacts.get(&root_addr).cloned();
                                        let mut merged_slots = prev_c
                                            .as_ref()
                                            .map(|c| c.known_device_slots.clone())
                                            .unwrap_or_default();
                                        merged_slots.extend(item_slots.iter().cloned());
                                        let merged_slots = sanitize_slot_list(merged_slots);
                                        let eff_dh = if dh_pk.is_empty() {
                                            prev_c
                                                .as_ref()
                                                .map(|c| c.dh_pubkey.clone())
                                                .unwrap_or_default()
                                        } else {
                                            dh_pk
                                        };
                                        let eff_auth = auth_pk
                                            .or_else(|| prev_c.as_ref().and_then(|c| c.author_pubkey.clone()));
                                        let eff_dm_out = item_dm_out
                                            .or_else(|| prev_c.as_ref().and_then(|c| c.dm_out_secret));
                                        let eff_dm_in = item_dm_in
                                            .or_else(|| prev_c.as_ref().and_then(|c| c.dm_in_secret));
                                        let eff_rv_tok = item_rv_tok
                                            .or_else(|| prev_c.as_ref().and_then(|c| c.intro_rv_token));
                                        let c_info = PeerContactInfo {
                                            root_address: root_addr.clone(),
                                            device_name: dev,
                                            dh_pubkey: eff_dh,
                                            author_pubkey: eff_auth.clone(),
                                            dm_out_secret: eff_dm_out,
                                            dm_in_secret: eff_dm_in,
                                            intro_rv_token: eff_rv_tok,
                                            known_device_slots: merged_slots.clone(),
                                            last_seen_ms: last_seen,
                                        };
                                        p_contacts.insert(root_addr.clone(), c_info.clone());
                                        if owner_keys.root_address == g.active_root_address {
                                            g.contacts.insert(root_addr.clone(), c_info);
                                        }
                                        let owner_roles = g
                                            .persona_role_caps
                                            .get(&owner_keys.root_address)
                                            .unwrap_or(&g.role_caps);
                                        let contacts_sids = owner_keys.all_contacts_stream_ids(owner_roles);
                                        let mut pending_auto: Vec<PendingAutoIntro> = Vec::new();
                                        {
                                            let SessionInner {
                                                ref mut weaves,
                                                ref contacts,
                                                ref persona_contacts,
                                                ref mut pending_intros,
                                                ref mut pending_intro_dh,
                                                ref mut pending_intro_rv,
                                                ref mut pending_intro_slots,
                                                ref mut intro_statuses,
                                                ..
                                            } = *g;
                                            let owner_c = persona_contacts
                                                .get(&owner_keys.root_address)
                                                .unwrap_or(contacts);
                                            if let Some(w) = weaves.get_mut(&pwid) {
                                                let mut added = false;
                                                if eff_dm_out.is_some() && w.dm_out_secret.is_none() {
                                                    w.dm_out_secret = eff_dm_out;
                                                }
                                                if eff_dm_in.is_some() && w.dm_in_secret != eff_dm_in {
                                                    w.dm_in_secret = eff_dm_in;
                                                }
                                                if eff_rv_tok.is_some() && w.intro_rv_token.is_none() {
                                                    w.intro_rv_token = eff_rv_tok;
                                                }
                                                if let Some(ref in_sec) = w.dm_in_secret {
                                                    for slot in &merged_slots {
                                                        let rcap = owner_keys.derive_peer_in_cap_for_slot(
                                                            &root_addr,
                                                            in_sec,
                                                            eff_auth.as_deref(),
                                                            Some(slot),
                                                        );
                                                        grant_stream_to_persona(
                                                            &node_live.db_path,
                                                            &owner_keys.root_address,
                                                            &rcap.stream_id,
                                                        );
                                                        if !w
                                                            .input_caps
                                                            .iter()
                                                            .any(|c| c.stream_id == rcap.stream_id)
                                                        {
                                                            w.input_caps.push(rcap);
                                                            added = true;
                                                        }
                                                    }
                                                }
                                                if added {
                                                    let mut ictx = HydrateIntroContext {
                                                        self_root: &owner_keys.root_address,
                                                        self_dh_sk: &owner_keys.dh_secret,
                                                        contacts_sids,
                                                        contacts: owner_c,
                                                        pending_intros,
                                                        pending_intro_dh,
                                                        pending_intro_rv,
                                                        pending_intro_slots,
                                                        intro_statuses,
                                                        pending_links: Vec::new(),
                                                        pending_auto_intros: Vec::new(),
                                                    };
                                                    for (c, f) in hydrate_weave_inputs_sync(
                                                        &node_live.db_path,
                                                        w,
                                                        Some(&mut ictx),
                                                    ) {
                                                        extra_watchers.push((pwid.clone(), c, f));
                                                    }
                                                    pending_auto.extend(ictx.pending_auto_intros);
                                                }
                                            }
                                        }
                                        if !pending_auto.is_empty() {
                                            added_autos = queue_auto_intros_locked(
                                                &node_live.db_path,
                                                &owner_keys,
                                                &mut g,
                                                pending_auto,
                                                &mut auto_writes,
                                                &mut extra_watchers,
                                            );
                                        }
                                        pwid
                                    };
                                    if !auto_writes.is_empty() {
                                        flush_pending_writes_async(&peer_assoc, auto_writes).await;
                                    }
                                    spawn_public_profile_watcher(&node_live, &root_addr);
                                    if !added_autos.is_empty() {
                                        spawn_unwatched_contact_profiles(&node_live);
                                        spawn_weave_local_input_pumps(&node_live);
                                        node_live.wake_mesh_worker();
                                        for (awid, _, _) in added_autos {
                                            node_live.host.on_event(NodeEvent::WeaveUpdated {
                                                weave_id: awid,
                                            });
                                        }
                                    }
                                    if !extra_watchers.is_empty() {
                                        spawn_weave_input_watchers(&node_live, extra_watchers);
                                        node_live
                                            .host
                                            .on_event(NodeEvent::WeaveUpdated { weave_id: peer_wid });
                                    }
                                }
                            }
                            Some("IntroDecision") => {
                                if let (Some(inv_id), Some(st)) = (
                                    e.get("invite_id").and_then(item_as_str),
                                    e.get("status").and_then(item_as_str),
                                ) {
                                    let mut g = node_live.inner.lock().unwrap();
                                    g.pending_intros.remove(&inv_id);
                                    g.pending_intro_dh.remove(&inv_id);
                                    g.pending_intro_rv.remove(&inv_id);
                                    g.pending_intro_slots.remove(&inv_id);
                                    g.intro_statuses.insert(inv_id, st);
                                }
                            }
                            Some("Snippet") => {
                                let (owner_rid, owner_addr) = {
                                    let g = node_live.inner.lock().unwrap();
                                    let ok = owner_root_opt
                                        .as_deref()
                                        .and_then(|r| g.personas_keys.get(r).cloned())
                                        .unwrap_or_else(|| node_live.keys_snapshot());
                                    (ok.root_id_bytes, ok.root_address)
                                };
                                if let Ok(Some((view_sid, _))) = materialize_snippet_event_async(
                                    &node_live.db_path,
                                    &read_cap.stream_id,
                                    &owner_rid,
                                    &ev_item,
                                )
                                .await
                                {
                                    grant_stream_to_persona(
                                        &node_live.db_path,
                                        &owner_addr,
                                        &view_sid,
                                    );
                                    let wids_to_notify: Vec<String> = {
                                        let g = node_live.inner.lock().unwrap();
                                        g.weaves.keys().cloned().collect()
                                    };
                                    for wid in wids_to_notify {
                                        node_live
                                            .host
                                            .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "tutorial" => {}
                _ => {}
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(sid_key, ah);
    }
}

/// Watches a trusted contact's public root + per-device `profile(slot)` streams so their
/// `SubverseIdentity`, `Person`, checked public contact endpoints, `DiffieHellmanKey` rotations,
/// and `avatar_stream` automatically sync into `subverse.db` (`_asserter = peer_root`).
pub(crate) fn spawn_public_profile_watcher(node: &Arc<SubverseNode>, peer_root: &str) {
    let clean_root = peer_root.trim();
    if clean_root.is_empty() || clean_root == node.keys_snapshot().root_address {
        return;
    }
    let Ok(peer_root_bytes) = decode_digest_32(clean_root) else {
        return;
    };

    let known_slots = {
        let g = node.inner.lock().unwrap();
        g.contacts
            .get(clean_root)
            .or_else(|| g.persona_contacts.values().find_map(|m| m.get(clean_root)))
            .map(|c| c.known_device_slots.clone())
            .unwrap_or_default()
    };
    let from_seq = read_stream_with_frontier(&node.db_path, clean_root).1;
    if from_seq > 0 {
        for slot in &known_slots {
            spawn_public_profile_slot_watcher(node, clean_root, peer_root_bytes, slot);
        }
    }

    let already_root_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_public_profiles
        .contains_key(clean_root);
    if already_root_watched {
        return;
    }

    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let root_str = clean_root.to_string();
    let root_key = clean_root.to_string();
    let db_path = node.db_path.clone();

    let join = TOKIO_RT.spawn(async move {
        // Follow & sync `root_str` FIRST so its `DelegatedKey` edge is committed in `GraphStore`
        // before verifying 1-hop delegated `profile(slot)` stream heads!
        let spec = assoc::Association::derive_iter([
            (fit!("id"), root_str.clone().fit()),
            (fit!("script-hash"), peer_root_bytes.to_vec().fit()),
            (fit!("root-id"), peer_root_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &root_str,
            from_seq,
        )
        .await
        else {
            return;
        };
        let root_sync_spec = assoc::Association::derive_iter([
            (fit!("id"), root_str.clone().fit()),
            (fit!("script-hash"), peer_root_bytes.to_vec().fit()),
            (fit!("root-id"), peer_root_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("timeout-ms"), Item::Int(4000)),
        ])
        .fit();
        sync_stream_spec_with_retry(&peer_assoc, &db_path, &root_str, root_sync_spec, true).await;

        // Now that `root_str` is synced, spawn slot watchers for `known_slots` and DHT `subverse-profile-slots-v1`.
        if let Some(nl) = weak_node.upgrade() {
            for slot in &known_slots {
                spawn_public_profile_slot_watcher(&nl, &root_str, peer_root_bytes, slot);
            }
        }
        let dht_slots = discover_public_profile_slots_async(
            &peer_assoc,
            &db_path,
            &peer_root_bytes,
            1500,
        )
        .await;
        if !dht_slots.is_empty() {
            if let Some(nl) = weak_node.upgrade() {
                {
                    let mut g = nl.inner.lock().unwrap();
                    if let Some(c) = g.contacts.get_mut(&root_str) {
                        let mut combined = c.known_device_slots.clone();
                        combined.extend(dht_slots.iter().cloned());
                        c.known_device_slots = sanitize_slot_list(combined);
                    }
                }
                for slot in &dht_slots {
                    spawn_public_profile_slot_watcher(&nl, &root_str, peer_root_bytes, slot);
                }
            }
        }
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            if let Some(e) = extract_assoc_entries(&ev_item) {
                match e.get("type").and_then(item_as_str).as_deref() {
                    Some("SubverseIdentity") => {
                        if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                            sync_capability_with_retry(
                                &peer_assoc,
                                &node_live.db_path,
                                av_sid,
                                &peer_root_bytes,
                                Some(peer_root_bytes),
                                None,
                                true,
                            )
                            .await;
                        }
                        let wids: Vec<String> = {
                            let g = node_live.inner.lock().unwrap();
                            g.weaves.keys().cloned().collect()
                        };
                        for wid in wids {
                            node_live
                                .host
                                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                        }
                    }
                    Some("DiffieHellmanKey") => {
                        if let Some(new_dh) = e.get("pubkey").and_then(extract_var_bytes) {
                            let mut g = node_live.inner.lock().unwrap();
                            if let Some(c) = g.contacts.get_mut(&root_str) {
                                c.dh_pubkey = new_dh.clone();
                            }
                            for cmap in g.persona_contacts.values_mut() {
                                if let Some(c) = cmap.get_mut(&root_str) {
                                    c.dh_pubkey = new_dh.clone();
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_public_profiles.contains_key(&root_key) {
        ah.abort();
    } else {
        g.watched_public_profiles.insert(root_key, ah);
    }
}

pub(crate) fn spawn_unwatched_contact_profiles(node: &Arc<SubverseNode>) {
    let roots: Vec<String> = {
        let g = node.inner.lock().unwrap();
        let mut set: HashSet<String> = g.contacts.keys().cloned().collect();
        for cmap in g.persona_contacts.values() {
            for root in cmap.keys() {
                set.insert(root.clone());
            }
        }
        for w in g.weaves.values() {
            if let Some(ref pr) = w.publisher_root {
                let clean = pr.trim();
                if !clean.is_empty() {
                    set.insert(clean.to_string());
                }
            }
        }
        set.into_iter().collect()
    };
    for root in roots {
        spawn_public_profile_watcher(node, &root);
    }
}

// TODO(bootstrap): Subverse intentionally avoids hardcoding a centralized default relay.
// New peers join the network via an invitation from an existing peer, and that inviter
// (and its advertised relays/peers) should serve as the bootstrap seed node. Firm up
// invitation-driven seed bootstrapping (persisting inviter seed multiaddrs/relays into
// the Kademlia bootstrap table and relay rotation) so fresh installs require zero
// manual relay configuration.
pub const DEFAULT_RELAY_MULTIADDRS: &[&str] = &[];

pub(crate) fn parse_default_relay_override(raw: Option<&str>) -> Vec<String> {
    if let Some(s) = raw {
        let parsed: Vec<String> = s
            .split(',')
            .map(|part| part.trim().to_string())
            .filter(|part| !part.is_empty())
            .collect();
        if !parsed.is_empty() {
            return parsed;
        }
    }
    DEFAULT_RELAY_MULTIADDRS
        .iter()
        .map(|addr| (*addr).to_string())
        .collect()
}

pub(crate) fn configured_default_relay_multiaddrs() -> Vec<String> {
    let env_val = std::env::var("SUBVERSE_DEFAULT_RELAYS").ok();
    parse_default_relay_override(env_val.as_deref())
}

pub(crate) async fn dial_configured_relays_async(
    peer_assoc: &Item,
    saved_relays: &[String],
    online: bool,
    use_default_relay: bool,
) {
    if online || cfg!(test) {
        for r in saved_relays {
            let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.clone().fit())
                .into_future()
                .await;
        }
        if use_default_relay && !cfg!(test) {
            for default_relay in configured_default_relay_multiaddrs() {
                if !saved_relays.iter().any(|r| r == &default_relay) {
                    let _ = kcats_p2p::peer_relay(peer_assoc.clone(), default_relay.fit())
                        .into_future()
                        .await;
                }
            }
        }
        #[cfg(all(target_os = "android", target_arch = "x86_64", not(test)))]
        {
            let _ = kcats_p2p::peer_relay(
                peer_assoc.clone(),
                "/ip4/10.0.2.2/tcp/41017".to_string().fit(),
            )
            .into_future()
            .await;
        }
    }
    #[cfg(all(any(target_os = "android", target_os = "ios"), not(test)))]
    {
        let usb_tunnel_up = tokio::task::spawn_blocking(|| {
            std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], 41017)),
                Duration::from_millis(80),
            )
            .is_ok()
        })
        .await
        .unwrap_or(false);
        if usb_tunnel_up {
            let _ = kcats_p2p::peer_relay(
                peer_assoc.clone(),
                "/ip4/127.0.0.1/tcp/41017".to_string().fit(),
            )
            .into_future()
            .await;
        }
    }
}

pub(crate) async fn run_slot_sync_async(node: &Arc<SubverseNode>) {
    sync_profile_slots_async(node).await;
    sync_device_manifest_async(node).await;
    poll_peer_dm_slots_async(node).await;
    poll_contact_profile_slots_async(node).await;
}

/// Schedules `run_slot_sync_async` on a non-blocking single-flight background task so
/// `spawn_background_mesh_worker` never stalls `NodeEvent::PeersChanged` or relay reconnects.
/// If peer count grows again while a pass is already running (e.g. relay connects first, then
/// direct/relayed peers connect 500ms later), `slot_sync_pending` queues one coalesced follow-up pass.
pub(crate) fn trigger_slot_sync_background(node: &Arc<SubverseNode>, initial_delay_ms: u64) {
    use std::sync::atomic::Ordering;
    node.slot_sync_pending.store(true, Ordering::Release);
    if node
        .slot_sync_inflight
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let weak = Arc::downgrade(node);
    TOKIO_RT.spawn(async move {
        if initial_delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(initial_delay_ms)).await;
        }
        loop {
            let Some(node_live) = weak.upgrade() else {
                return;
            };
            while node_live.slot_sync_pending.swap(false, Ordering::AcqRel) {
                run_slot_sync_async(&node_live).await;
                if node_live.slot_sync_pending.load(Ordering::Acquire) {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
            }
            node_live.slot_sync_inflight.store(false, Ordering::Release);
            if !node_live.slot_sync_pending.load(Ordering::Acquire)
                || node_live
                    .slot_sync_inflight
                    .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
                    .is_err()
            {
                break;
            }
        }
    });
}

pub(crate) fn compute_bg_worker_wait(
    prev_count: usize,
    online: bool,
    ac: bool,
    fg: bool,
    relay_backoff_secs: u64,
) -> Duration {
    if prev_count == 0 {
        if !online && !cfg!(test) {
            if cfg!(not(any(target_os = "android", target_os = "ios"))) {
                Duration::from_secs(if fg { 3 } else { 15 })
            } else {
                Duration::from_secs(if fg { 5 } else { 600 })
            }
        } else if fg {
            Duration::from_secs(relay_backoff_secs.clamp(3, 6))
        } else {
            Duration::from_secs(relay_backoff_secs.clamp(10, 300))
        }
    } else if cfg!(test) {
        Duration::from_secs(3)
    } else if cfg!(all(not(any(target_os = "android", target_os = "ios")), not(test))) {
        Duration::from_secs(60)
    } else if !ac && !fg {
        Duration::from_secs(1800)
    } else {
        Duration::from_secs(300)
    }
}

/// Event-driven background Tokio mesh task:
/// - Connects saved relays and the default IPv6 relay hub (with exponential backoff when offline/disconnected).
/// - Subscribes to `peer_subscribe_count` so peer count changes and initial slot syncs run instantaneously with zero polling.
/// - Runs periodic slot polling infrequently on AC/foreground (5m) and minimally on battery background (30m).
pub(crate) fn spawn_background_mesh_worker(weak_node: Weak<SubverseNode>) {
    TOKIO_RT.spawn(async move {
        let Some(node_init) = weak_node.upgrade() else {
            return;
        };
        let (pa_init, relays_init, online_init, use_default_relay) = {
            let g = node_init.inner.lock().unwrap();
            (
                g.peer_assoc.clone(),
                g.saved_relays.clone(),
                node_init.state_hub.latest_network().online,
                node_init.use_default_relay,
            )
        };
        let Ok(mut peer_count_rx) = kcats_p2p::peer_subscribe_count(pa_init.clone()) else {
            return;
        };
        let mut wake_rx = node_init.mesh_wake_tx.subscribe();
        drop(node_init);

        dial_configured_relays_async(&pa_init, &relays_init, online_init, use_default_relay).await;

        let mut prev_count = *peer_count_rx.borrow_and_update();
        let mut last_slot_sync: Option<Instant> = None;
        let mut recovery_window_until: Option<Instant> = None;
        let mut relay_backoff_secs: u64 = 4;
        #[cfg(all(not(any(target_os = "android", target_os = "ios")), not(test)))]
        let mut last_desktop_refresh: Option<Instant> = None;

        if prev_count > 0 {
            if let Some(node) = weak_node.upgrade() {
                let changed = {
                    let mut g = node.inner.lock().unwrap();
                    if prev_count != g.last_peer_count {
                        g.last_peer_count = prev_count;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    node.host.on_event(NodeEvent::PeersChanged {
                        count: prev_count as u32,
                    });
                }
                if node.keys_snapshot().provisioned {
                    last_slot_sync = Some(Instant::now());
                    recovery_window_until = Some(Instant::now() + Duration::from_secs(25));
                    trigger_slot_sync_background(&node, 0);
                }
            } else {
                return;
            }
        }

        let init_wait = {
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let net = node.state_hub.latest_network();
            let pow = node.state_hub.latest_power();
            let fg = node
                .app_foreground
                .load(std::sync::atomic::Ordering::Relaxed);
            compute_bg_worker_wait(
                prev_count,
                net.online,
                is_ac_power_snapshot(&pow),
                fg,
                relay_backoff_secs,
            )
        };
        let timer = tokio::time::sleep(init_wait);
        tokio::pin!(timer);

        loop {
            tokio::select! {
                res = peer_count_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let count = *peer_count_rx.borrow_and_update();
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    let changed = {
                        let mut g = node.inner.lock().unwrap();
                        if count != g.last_peer_count {
                            g.last_peer_count = count;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        node.host.on_event(NodeEvent::PeersChanged {
                            count: count as u32,
                        });
                    }
                    let dropped_to_zero = prev_count > 0 && count == 0;
                    if count > 0 || dropped_to_zero {
                        relay_backoff_secs = 4;
                    }
                    if dropped_to_zero {
                        recovery_window_until = None;
                    }
                    #[cfg(all(not(any(target_os = "android", target_os = "ios")), not(test)))]
                    if dropped_to_zero {
                        let prev_net = node.state_hub.latest_network();
                        let new_net_host = node.host.network_state();
                        let new_net_snap = to_net_snapshot(&new_net_host);
                        if new_net_snap != prev_net {
                            last_desktop_refresh = Some(Instant::now());
                            node.notify_network_changed(new_net_host);
                        } else if new_net_host.online
                            && last_desktop_refresh
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
                        {
                            last_desktop_refresh = Some(Instant::now());
                            let pa = {
                                let g = node.inner.lock().unwrap();
                                g.peer_assoc.clone()
                            };
                            TOKIO_RT.spawn(async move {
                                let _ = kcats_p2p::peer_refresh_network(pa)
                                    .into_future()
                                    .await;
                            });
                        }
                    }
                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let ac = is_ac_power_snapshot(&pow);
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);
                    let peer_inc_cooldown = if cfg!(test) {
                        Duration::from_secs(3)
                    } else if !ac && !fg {
                        Duration::from_secs(1800)
                    } else {
                        Duration::from_secs(60)
                    };
                    let recover_from_zero = prev_count == 0
                        && (cfg!(test)
                            || ac
                            || fg
                            || last_slot_sync
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(300)));
                    if recover_from_zero && count > 0 {
                        recovery_window_until = Some(Instant::now() + Duration::from_secs(25));
                    }
                    let in_recovery_growth = count > prev_count
                        && recovery_window_until.is_some_and(|until| Instant::now() <= until);
                    if count > prev_count
                        && node.keys_snapshot().provisioned
                        && (recover_from_zero
                            || in_recovery_growth
                            || last_slot_sync.is_none_or(|t| t.elapsed() >= peer_inc_cooldown))
                    {
                        last_slot_sync = Some(Instant::now());
                        let delay_ms = if prev_count == 0 { 0 } else if in_recovery_growth { 350 } else { 0 };
                        trigger_slot_sync_background(&node, delay_ms);
                    }
                    prev_count = count;

                    let next_wait = if dropped_to_zero && (net.online || cfg!(test)) {
                        Duration::from_secs(2)
                    } else {
                        compute_bg_worker_wait(
                            prev_count,
                            net.online,
                            ac,
                            fg,
                            relay_backoff_secs,
                        )
                    };
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
                res = wake_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let _ = wake_rx.borrow_and_update();
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let ac = is_ac_power_snapshot(&pow);
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);

                    if prev_count == 0 && (net.online || cfg!(test)) {
                        relay_backoff_secs = 4;
                        let (pa, relays) = {
                            let g = node.inner.lock().unwrap();
                            (g.peer_assoc.clone(), g.saved_relays.clone())
                        };
                        dial_configured_relays_async(&pa, &relays, net.online, node.use_default_relay).await;
                    } else if prev_count > 0
                        && node.keys_snapshot().provisioned
                        && (fg || ac)
                        && last_slot_sync.is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
                    {
                        last_slot_sync = Some(Instant::now());
                        trigger_slot_sync_background(&node, 0);
                    }

                    let next_wait = compute_bg_worker_wait(
                        prev_count,
                        net.online,
                        ac,
                        fg,
                        relay_backoff_secs,
                    );
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
                _ = &mut timer => {
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    #[cfg(all(not(any(target_os = "android", target_os = "ios")), not(test)))]
                    {
                        let prev_net = node.state_hub.latest_network();
                        let new_net_host = node.host.network_state();
                        let new_net_snap = to_net_snapshot(&new_net_host);
                        if new_net_snap != prev_net {
                            last_desktop_refresh = Some(Instant::now());
                            node.notify_network_changed(new_net_host);
                        } else {
                            node.state_hub
                                .update_power(to_power_snapshot(&node.host.power_state()));
                            node.reconcile_power_and_multicast();
                        }
                    }
                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let ac = is_ac_power_snapshot(&pow);
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);

                    if prev_count == 0 {
                        if net.online || cfg!(test) {
                            let (pa, relays) = {
                                let g = node.inner.lock().unwrap();
                                (g.peer_assoc.clone(), g.saved_relays.clone())
                            };
                            dial_configured_relays_async(&pa, &relays, net.online, node.use_default_relay).await;
                            relay_backoff_secs = if fg && !cfg!(test) {
                                (relay_backoff_secs.max(3) + 1).min(6)
                            } else {
                                (relay_backoff_secs * 2).min(300)
                            };
                        }
                    } else if node.keys_snapshot().provisioned {
                        let slot_interval = if cfg!(test) {
                            Duration::from_secs(3)
                        } else if !ac && !fg {
                            Duration::from_secs(1800)
                        } else {
                            Duration::from_secs(300)
                        };
                        if last_slot_sync.is_none_or(|t| t.elapsed() >= slot_interval) {
                            last_slot_sync = Some(Instant::now());
                            trigger_slot_sync_background(&node, 0);
                        }
                    }

                    let next_wait = compute_bg_worker_wait(
                        prev_count,
                        net.online,
                        ac,
                        fg,
                        relay_backoff_secs,
                    );
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
            }
        }
    });
}

