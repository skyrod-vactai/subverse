#[allow(unused_imports)]
use crate::*;

#[derive(Deserialize)]
pub(crate) struct PairOfferPayload {
    pub(crate) root_address: String,
    pub(crate) authorizer_device_name: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub(crate) struct PairGrantPersonaMeta {
    pub(crate) index: u32,
    pub(crate) is_anonymous: bool,
    pub(crate) cold_derived: bool,
    pub(crate) label: String,
    pub(crate) avatar_glyph: String,
    pub(crate) root_address: String,
    pub(crate) root_published: bool,
    #[serde(default)]
    pub(crate) root_pk: [u8; 32],
    #[serde(default)]
    pub(crate) grant_edn: String,
    #[serde(default)]
    pub(crate) persona_dh_sk: [u8; 32],
    #[serde(default)]
    pub(crate) persona_dh_pk: [u8; 32],
    #[serde(default)]
    pub(crate) persona_group_secret: [u8; 32],
    #[serde(default)]
    pub(crate) persona_slot_key: [u8; 32],
    #[serde(default)]
    pub(crate) cold_recovery_box: Vec<u8>,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub(crate) struct PairGrantPayload {
    pub(crate) grant_edn: String,
    pub(crate) root_pk: [u8; 32],
    pub(crate) vault_master_secret: [u8; 32],
    #[serde(default)]
    pub(crate) cold_recovery_dh_pk: [u8; 32],
    #[serde(default)]
    pub(crate) slot_token_key: [u8; 32],
    #[serde(default)]
    pub(crate) assigned_device_slot: String,
    #[serde(default)]
    pub(crate) assigned_slot_path: Vec<u32>,
    #[serde(default)]
    pub(crate) vault_epoch: u32,
    #[serde(default)]
    pub(crate) historical_vault_secrets: Vec<(u32, [u8; 32])>,
    #[serde(default)]
    pub(crate) persona0_group_secret: [u8; 32],
    #[serde(default)]
    pub(crate) persona0_slot_key: [u8; 32],
    pub(crate) persona_dh_sk: [u8; 32],
    pub(crate) persona_dh_pk: [u8; 32],
    pub(crate) known_device_slots: Vec<String>,
    pub(crate) saved_relays: Vec<String>,
    pub(crate) display_name: String,
    #[serde(default)]
    pub(crate) root_tree_size: u64,
    #[serde(default)]
    pub(crate) personas: Vec<PairGrantPersonaMeta>,
    #[serde(default = "default_pair_next_idx")]
    pub(crate) next_persona_index: u32,
}

pub(crate) fn default_pair_next_idx() -> u32 {
    1
}

pub(crate) fn queue_verified_links_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    links: Vec<(String, String, i64)>,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    if links.is_empty() || !keys.provisioned {
        return;
    }
    let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
    for (src_addr, dst_addr, verified_at_ms) in links {
        if !has_same_actor_edge_in_store(db_path, &contacts_sids, &src_addr, &dst_addr) {
            let src_name = guard
                .contacts
                .get(&src_addr)
                .map(|c| c.device_name.clone())
                .unwrap_or_else(|| src_addr.clone());
            let dst_name = guard
                .contacts
                .get(&dst_addr)
                .map(|c| c.device_name.clone())
                .unwrap_or_else(|| dst_addr.clone());
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_trusted_identity_node_item(&src_addr, &src_name),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_trusted_identity_node_item(&dst_addr, &dst_name),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_same_actor_edge_item(&src_addr, &dst_addr, verified_at_ms, &keys.root_address),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_same_actor_edge_item(&dst_addr, &src_addr, verified_at_ms, &keys.root_address),
                writes,
            );
        }
    }
}

pub(crate) fn spawn_pair_new_device_watcher(
    node: &Arc<SubverseNode>,
    session_id: String,
    secret_k: [u8; 32],
) {
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let session_check = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        let rv_auth = intro::derive_qr_rendezvous_channel(&secret_k, b"pair-auth-to-new");
        let auth_cap = StreamReadCap {
            stream_id: rv_auth.stream_id.clone(),
            pubkey: rv_auth.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_auth.stream_key),
            secret: Some(rv_auth.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &auth_cap);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            auth_cap.to_watch_spec(0, true),
            &auth_cap.stream_id,
            0,
        )
        .await
        else {
            return;
        };

        let mut peer_ephem_dh: Option<[u8; 32]> = None;
        let mut expected_root_address: Option<String> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(intro::QR_TTL_MS as u64);

        while let Some(ev_item) =
            recv_rendezvous_with_resync(&stream_out.receiver, &peer_assoc, &auth_cap, deadline).await
        {
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            let msg_type = entries.get("type").and_then(item_as_str).unwrap_or_default();
            match msg_type.as_str() {
                "PairOffer" => {
                    let Some(auth_ephem_dh) =
                        entries.get("authorizer_ephem_dh").and_then(extract_bytes_32)
                    else {
                        continue;
                    };
                    let Some(ct) = entries
                        .get("ciphertext")
                        .and_then(mapper::resolve_bytes_field)
                    else {
                        continue;
                    };
                    let Some((ephem_sk, new_wpk)) = weak_node.upgrade().and_then(|nl| {
                        let g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id == session_id {
                            Some((
                                g.pair_session.ephemeral_dh_sk?,
                                g.pair_session.new_working_pk?,
                            ))
                        } else {
                            None
                        }
                    }) else {
                        return;
                    };
                    let Ok(pt) = intro::open_qr_envelope(
                        &ephem_sk,
                        &auth_ephem_dh,
                        &secret_k,
                        b"pair-offer-v1",
                        &ct,
                    ) else {
                        continue;
                    };
                    let Ok(offer) = serde_json::from_slice::<PairOfferPayload>(&pt) else {
                        continue;
                    };
                    let Ok(root_id_bytes) = decode_digest_32(&offer.root_address) else {
                        continue;
                    };
                    peer_ephem_dh = Some(auth_ephem_dh);
                    expected_root_address = Some(offer.root_address.clone());
                    let (sas_emoji, sas_code) =
                        intro::derive_pair_sas(&secret_k, &root_id_bytes, &new_wpk);
                    if let Some(nl) = weak_node.upgrade() {
                        let mut g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id == session_id {
                            g.pair_session.peer_ephemeral_dh_pub = Some(auth_ephem_dh);
                            g.pair_session.stage = PairDeviceStage::Confirming {
                                session_id: session_id.clone(),
                                peer_device_name: offer.authorizer_device_name,
                                sas_emoji,
                                sas_code,
                                is_authorizer: false,
                            };
                        }
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                    }
                }
                "PairGrant" => {
                    let Some(auth_ephem_dh) = peer_ephem_dh else {
                        continue;
                    };
                    let Some(ct) = entries
                        .get("ciphertext")
                        .and_then(mapper::resolve_bytes_field)
                    else {
                        continue;
                    };
                    let Some(nl) = weak_node.upgrade() else {
                        return;
                    };
                    let (ephem_sk, new_wpk, new_wsk, new_wdh_sk_opt, new_wdh_pk_opt, new_slot) = {
                        let g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id != session_id {
                            return;
                        }
                        let (Some(esk), Some(wpk), Some(wsk), Some(slot)) = (
                            g.pair_session.ephemeral_dh_sk,
                            g.pair_session.new_working_pk,
                            g.pair_session.new_working_sk,
                            g.pair_session.new_device_slot.clone(),
                        ) else {
                            return;
                        };
                        (
                            esk,
                            wpk,
                            wsk,
                            g.pair_session.new_working_dh_sk,
                            g.pair_session.new_working_dh_pk,
                            slot,
                        )
                    };
                    let Ok(pt) = intro::open_qr_envelope(
                        &ephem_sk,
                        &auth_ephem_dh,
                        &secret_k,
                        b"pair-grant-v1",
                        &ct,
                    ) else {
                        continue;
                    };
                    let Ok(payload) = serde_json::from_slice::<PairGrantPayload>(&pt) else {
                        continue;
                    };
                    if payload.grant_edn.contains("secret") {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.stage = PairDeviceStage::Failed {
                            message: "Rejected unsafe grant containing parent secrets.".to_string(),
                        };
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                        return;
                    }
                    let (bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash, hop_depth) =
                        match complete_kcats_chain_grant(&payload.grant_edn, &new_wpk, &new_wsk) {
                            Ok(v) => v,
                            Err(msg) => {
                                let mut g = nl.inner.lock().unwrap();
                                g.pair_session.stage = PairDeviceStage::Failed { message: msg };
                                drop(g);
                                nl.host.on_event(NodeEvent::DevicePairChanged);
                                return;
                            }
                        };
                    let root_address = encode_b64(&root_id_bytes);
                    if let Some(ref exp) = expected_root_address {
                        if exp != &root_address {
                            continue;
                        }
                    }

                    let (working_dh_sk, working_dh_pk) = match (new_wdh_sk_opt, new_wdh_pk_opt) {
                        (Some(sk), Some(pk)) if pk != [0u8; 32] => (sk, pk),
                        _ => {
                            let Ok(rng_seed) = seed::os_csprng_32() else {
                                return;
                            };
                            dh_keypair_from_seed(&*rng_seed)
                        }
                    };
                    let assigned_slot = if !payload.assigned_device_slot.trim().is_empty() {
                        payload.assigned_device_slot.trim().to_ascii_lowercase()
                    } else {
                        new_slot
                    };
                    let mut known_slots = payload.known_device_slots.clone();
                    if !known_slots.contains(&assigned_slot) {
                        known_slots.push(assigned_slot.clone());
                    }

                    let anchor_meta = payload.personas.iter().find(|p| p.index == 0);
                    let mut paired_personas = vec![seed::PersistedPersonaRecord {
                        index: 0,
                        is_anonymous: false,
                        cold_derived: anchor_meta.is_none_or(|m| m.cold_derived),
                        label: anchor_meta.map(|m| m.label.clone()).unwrap_or_default(),
                        avatar_glyph: anchor_meta
                            .map(|m| m.avatar_glyph.clone())
                            .filter(|g| !g.trim().is_empty())
                            .unwrap_or_else(|| "🙂".to_string()),
                        root_published: true,
                        root_address: root_address.clone(),
                        root_id_bytes,
                        root_pk: payload.root_pk,
                        deleg_bundle_edn: bundle_edn.clone(),
                        working_sk: new_wsk,
                        working_pk: new_wpk,
                        working_dh_sk,
                        working_dh_pk,
                        persona_dh_sk: payload.persona_dh_sk,
                        persona_dh_pk: payload.persona_dh_pk,
                        persona_group_secret: payload.persona0_group_secret,
                        persona_slot_key: payload.persona0_slot_key,
                        cold_recovery_box: Vec::new(),
                        hop_depth,
                        child_hash,
                    }];
                    for pm in &payload.personas {
                        if pm.index == 0 || pm.grant_edn.is_empty() {
                            continue;
                        }
                        if pm.grant_edn.contains("secret") {
                            continue;
                        }
                        if let Ok((p_bundle, _p_lock, _p_signer, p_rid, p_ch, p_hop)) =
                            complete_kcats_chain_grant(&pm.grant_edn, &new_wpk, &new_wsk)
                        {
                            let p_addr = encode_b64(&p_rid);
                            if p_addr == pm.root_address {
                                paired_personas.push(seed::PersistedPersonaRecord {
                                    index: pm.index,
                                    is_anonymous: pm.is_anonymous,
                                    cold_derived: pm.cold_derived,
                                    label: pm.label.clone(),
                                    avatar_glyph: pm.avatar_glyph.clone(),
                                    root_published: pm.root_published,
                                    root_address: p_addr,
                                    root_id_bytes: p_rid,
                                    root_pk: pm.root_pk,
                                    deleg_bundle_edn: p_bundle,
                                    working_sk: new_wsk,
                                    working_pk: new_wpk,
                                    working_dh_sk,
                                    working_dh_pk,
                                    persona_dh_sk: pm.persona_dh_sk,
                                    persona_dh_pk: pm.persona_dh_pk,
                                    persona_group_secret: pm.persona_group_secret,
                                    persona_slot_key: pm.persona_slot_key,
                                    cold_recovery_box: pm.cold_recovery_box.clone(),
                                    hop_depth: p_hop,
                                    child_hash: p_ch,
                                });
                            }
                        }
                    }

                    let slot_token_key = if payload.slot_token_key != [0u8; 32] {
                        payload.slot_token_key
                    } else {
                        hkdf_derive_32(
                            &payload.vault_master_secret,
                            b"subverse-slot-token-v1",
                            b"base",
                        )
                    };
                    let mut drawer = seed::PersistedDrawerStateV1 {
                        root_address: root_address.clone(),
                        root_id_bytes,
                        root_pk: payload.root_pk,
                        deleg_bundle_edn: bundle_edn,
                        working_sk: new_wsk,
                        working_pk: new_wpk,
                        working_dh_sk,
                        working_dh_pk,
                        vault_master_secret: payload.vault_master_secret,
                        cold_recovery_dh_pk: payload.cold_recovery_dh_pk,
                        slot_token_key,
                        slot_path: payload.assigned_slot_path.clone(),
                        pair_child_counter: 0,
                        vault_epoch: payload.vault_epoch,
                        historical_vault_secrets: payload.historical_vault_secrets.clone(),
                        device_slot_hex: assigned_slot,
                        profile_completed: true,
                        hop_depth,
                        persona_dh_sk: payload.persona_dh_sk,
                        persona_dh_pk: payload.persona_dh_pk,
                        known_device_slots: known_slots,
                        child_hash,
                        personas: paired_personas,
                        next_persona_index: payload.next_persona_index,
                        active_root_address: root_address.clone(),
                    };
                    drawer.sync_legacy_fields_from_active();
                    if let Err(msg) = save_drawer_state(&nl.host, &drawer) {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.stage = PairDeviceStage::Failed { message: msg };
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                        return;
                    }

                    for r in &payload.saved_relays {
                        let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.clone().fit())
                            .into_future()
                            .await;
                    }
                    let r_sync = assoc::Association::derive_iter([
                        (fit!("id"), root_address.clone().fit()),
                        (fit!("root-id"), root_id_bytes.to_vec().fit()),
                        (fit!("script-hash"), root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("timeout-ms"), Item::Int(1200)),
                        (fit!("min-tree-size"), Item::Int(payload.root_tree_size.max(1) as i64)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = kcats_p2p::stream_sync(peer_assoc.clone(), r_sync)
                        .into_future()
                        .await;

                    {
                        let mut g = nl.inner.lock().unwrap();
                        for r in &payload.saved_relays {
                            if !r.is_empty() && !g.saved_relays.contains(r) {
                                g.saved_relays.push(r.clone());
                            }
                        }
                    }

                    nl.activate_provisioned_drawer(&drawer, false, false);
                    let fallback_dn = payload.display_name.trim().to_string();
                    let paired_writes = {
                        let k_now = nl.keys_snapshot();
                        let mut g = nl.inner.lock().unwrap();
                        if !fallback_dn.is_empty()
                            && (g.public_identity.display_name.trim().is_empty()
                                || g.public_identity.display_name == g.device_name)
                        {
                            let (initials, handle) = compute_initials_and_handle(&fallback_dn);
                            g.public_identity.display_name = fallback_dn;
                            g.public_identity.initials = initials;
                            g.public_identity.handle = handle;
                        }
                        let mut vw = Vec::new();
                        maybe_queue_own_vault_device_write(&k_now, &mut g, &mut vw);
                        vw
                    };
                    flush_pending_writes_async(&peer_assoc, paired_writes).await;
                    sync_device_manifest_async(&nl).await;
                    poll_contact_profile_slots_async(&nl).await;
                    {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.abort_and_zeroize();
                        g.pair_session.stage = PairDeviceStage::Completed {
                            root_address,
                            hop_depth,
                        };
                    }
                    nl.host.on_event(NodeEvent::OnboardingChanged);
                    nl.host.on_event(NodeEvent::DevicePairChanged);
                    nl.wake_mesh_worker();
                    return;
                }
                _ => {}
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.pair_session.session_id == session_check {
        g.pair_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
    }
}

pub(crate) fn build_onboarding_status_snapshot(guard: &SessionInner) -> OnboardingStatus {
    let stage = match &guard.onboarding {
        OnboardingInternalStage::Unprovisioned => OnboardingStage::Unprovisioned,
        OnboardingInternalStage::AwaitingBackup(eph) => OnboardingStage::AwaitingBackup {
            words: eph.words.clone(),
            quiz_index_a: eph.quiz_index_a,
            quiz_index_b: eph.quiz_index_b,
        },
        OnboardingInternalStage::AwaitingProfile { root_address } => {
            OnboardingStage::AwaitingProfile {
                root_address: root_address.clone(),
            }
        }
        OnboardingInternalStage::Ready => OnboardingStage::Ready,
    };
    OnboardingStatus {
        stage,
        entropy_events: guard.entropy_collector.event_count() as u32,
        entropy_target: seed::MIN_USER_ENTROPY_EVENTS as u32,
        entropy_ready: guard.entropy_collector.is_ready(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn lookup_contact_provenance_in_store(
    store: &graph_store::store::GraphStore,
    keys: &NodeKeys,
    contacts: &HashMap<String, PeerContactInfo>,
    contacts_sids: &[String],
    resolved_addr: &str,
) -> Option<ContactProvenance> {
    let contacts_refs: Vec<&str> = contacts_sids.iter().map(String::as_str).collect();
    let status = store
        .verify_trust_path_multi(&keys.root_address, resolved_addr, &contacts_refs, 6)
        .ok()?;
    if !status.in_trust_path {
        return None;
    }

    let introduced_by_address = status.introduced_by.clone();
    let is_self_introduced = introduced_by_address.as_deref() == Some(keys.root_address.as_str());
    let (raw_method, intro_policy) =
        lookup_direct_intro_policy(store, resolved_addr, contacts_sids, status.can_introduce);
    let method = normalize_intro_method(&raw_method, is_self_introduced).to_string();

    let contact_info = contacts.get(resolved_addr);
    let display_name = contact_info
        .map(|c| c.device_name.clone())
        .unwrap_or_else(|| resolved_addr.to_string());
    let local_name = status.local_name.unwrap_or_else(|| display_name.clone());
    let weave_id = peer_weave_id_for_persona(keys.persona_index, &keys.root_address, resolved_addr);
    let introduced_by_name = introduced_by_address.as_ref().map(|addr| {
        if addr == &keys.root_address {
            "Self-introduced".to_string()
        } else {
            contacts
                .get(addr)
                .map(|c| c.device_name.clone())
                .unwrap_or_else(|| format!("Peer {}", &addr[..8.min(addr.len())]))
        }
    });

    Some(ContactProvenance {
        address: resolved_addr.to_string(),
        weave_id,
        display_name,
        local_name,
        method,
        is_self_introduced,
        introduced_by_address,
        introduced_by_name,
        hop_depth: status.hop_depth.unwrap_or(1) as u32,
        intro_policy,
        can_introduce: intro_policy.allows_introductions(),
    })
}

pub(crate) fn commit_trusted_introduction_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    introducer_address: &str,
    subject_address: &str,
    subject_dh_pub: &[u8; 32],
    subject_slots: &[String],
    local_name: &str,
    method: &str,
    intro_policy: IntroPolicy,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    watchers: &mut Vec<(String, StreamReadCap, u64)>,
) -> String {
    let now = now_epoch_ms();
    let self_name = if keys.is_anonymous {
        "Anonymous".to_string()
    } else {
        guard
            .persona_profiles
            .get(&keys.root_address)
            .map(|p| p.display_name.clone())
            .unwrap_or_else(|| guard.public_identity.display_name.clone())
    };
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_trusted_identity_node_item(&keys.root_address, &self_name),
        writes,
    );
    if introducer_address != keys.root_address {
        let intro_name = guard
            .persona_contacts
            .get(&keys.root_address)
            .and_then(|m| m.get(introducer_address))
            .or_else(|| guard.contacts.get(introducer_address))
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| "Introducer".to_string());
        queue_role_write(
            keys,
            guard,
            "contacts",
            build_trusted_identity_node_item(introducer_address, &intro_name),
            writes,
        );
    }
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_trusted_identity_node_item(subject_address, local_name),
        writes,
    );
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_introduced_edge_item(
            introducer_address,
            subject_address,
            method,
            intro_policy,
            local_name,
            now,
        ),
        writes,
    );

    let mut merged_slots = guard
        .persona_contacts
        .get(&keys.root_address)
        .and_then(|m| m.get(subject_address))
        .or_else(|| {
            if keys.root_address == guard.active_root_address {
                guard.contacts.get(subject_address)
            } else {
                None
            }
        })
        .map(|c| c.known_device_slots.clone())
        .unwrap_or_default();
    for s in subject_slots {
        if !s.is_empty() && !merged_slots.contains(s) {
            merged_slots.push(s.clone());
        }
    }
    let merged_slots = sanitize_slot_list(merged_slots);
    let c_info = PeerContactInfo {
        root_address: subject_address.to_string(),
        device_name: local_name.to_string(),
        dh_pubkey: *subject_dh_pub,
        author_pubkey: None,
        known_device_slots: merged_slots,
        last_seen_ms: now,
    };
    guard
        .persona_contacts
        .entry(keys.root_address.clone())
        .or_default()
        .insert(subject_address.to_string(), c_info.clone());
    if keys.root_address == guard.active_root_address {
        guard
            .contacts
            .insert(subject_address.to_string(), c_info.clone());
    }
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_peer_contact_item(&c_info),
        writes,
    );

    let stale_invite_ids: Vec<String> = guard
        .pending_intros
        .iter()
        .filter(|(_, v)| v.subject_address == subject_address)
        .map(|(k, _)| k.clone())
        .collect();
    for stale_id in stale_invite_ids {
        guard.pending_intros.remove(&stale_id);
        guard.pending_intro_dh.remove(&stale_id);
        guard.pending_intro_slots.remove(&stale_id);
        guard
            .intro_statuses
            .insert(stale_id.clone(), "already_contact".to_string());
        queue_role_write(
            keys,
            guard,
            "contacts",
            build_intro_decision_item(&stale_id, "already_contact"),
            writes,
        );
    }

    let provenance_label = if introducer_address == keys.root_address {
        "Self-introduced".to_string()
    } else {
        let by_name = guard
            .persona_contacts
            .get(&keys.root_address)
            .and_then(|m| m.get(introducer_address))
            .or_else(|| guard.contacts.get(introducer_address))
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| {
                format!(
                    "Peer {}",
                    &introducer_address[..8.min(introducer_address.len())]
                )
            });
        format!("Introduced by {by_name}")
    };

    let (wid, _changed, p_watchers) = ensure_peer_weave_locked(
        db_path,
        keys,
        guard,
        subject_address,
        local_name,
        subject_dh_pub,
        None,
        Some(&provenance_label),
        writes,
    );
    watchers.extend(p_watchers);
    wid
}

/// Receives the next item from a rendezvous watch channel before `deadline`,
/// periodically invoking `kcats_p2p::stream_sync` so passive peers discover providers
/// that came online after the initial `stream-follow`.
pub(crate) async fn recv_rendezvous_with_resync(
    rx: &flume::Receiver<Item>,
    peer_assoc: &Item,
    cap: &StreamReadCap,
    deadline: tokio::time::Instant,
) -> Option<Item> {
    recv_rendezvous_with_resync_slice(
        rx,
        peer_assoc,
        cap,
        deadline,
        Duration::from_secs(3),
    )
    .await
}

pub(crate) async fn recv_rendezvous_with_resync_slice(
    rx: &flume::Receiver<Item>,
    peer_assoc: &Item,
    cap: &StreamReadCap,
    deadline: tokio::time::Instant,
    poll_interval: Duration,
) -> Option<Item> {
    while tokio::time::Instant::now() < deadline {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        let slice = remain.min(poll_interval);
        match tokio::time::timeout(slice, rx.recv_async()).await {
            Ok(Ok(ev_item)) => return Some(ev_item),
            Ok(Err(_)) => return None,
            Err(_elapsed) => {
                if tokio::time::Instant::now() >= deadline {
                    return rx.try_recv().ok();
                }
                let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                    (fit!("id"), cap.stream_id.clone().fit()),
                    (fit!("pubkey"), cap.pubkey.to_vec().fit()),
                    (
                        fit!("encrypted"),
                        (cap.key.is_some() || cap.secret.is_some()).fit(),
                    ),
                    (fit!("share"), true.fit()),
                    (fit!("timeout-ms"), Item::Int(600)),
                ];
                if let Some(ref k) = cap.key {
                    pairs.push((fit!("key"), k.to_vec().fit()));
                }
                if let Some(ref s) = cap.secret {
                    pairs.push((fit!("secret"), s.to_vec().fit()));
                }
                let sync_spec: Item = assoc::Association::derive_iter(pairs).fit();
                let _ = kcats_p2p::stream_sync(peer_assoc.clone(), sync_spec)
                    .into_future()
                    .await;
            }
        }
    }
    rx.try_recv().ok()
}

pub(crate) fn queue_auto_intros_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    pending_autos: Vec<PendingAutoIntro>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    watchers_out: &mut Vec<(String, StreamReadCap, u64)>,
) -> Vec<(String, String, String)> {
    let mut added = Vec::new();
    for entry in pending_autos {
        let PendingAutoIntro {
            view,
            subject_dh,
            subject_slots,
        } = entry;
        let existing_st = guard.intro_statuses.get(&view.invite_id).cloned();
        if existing_st.as_deref().is_some_and(|st| {
            matches!(st, "ignored" | "accepted" | "auto_accepted" | "already_contact")
        }) {
            continue;
        }
        guard.pending_intros.remove(&view.invite_id);
        guard.pending_intro_dh.remove(&view.invite_id);
        guard.pending_intro_slots.remove(&view.invite_id);

        if guard
            .persona_contacts
            .get(&keys.root_address)
            .unwrap_or(&guard.contacts)
            .contains_key(&view.subject_address)
        {
            guard
                .intro_statuses
                .insert(view.invite_id.clone(), "already_contact".to_string());
            if keys.provisioned {
                queue_role_write(
                    keys,
                    guard,
                    "contacts",
                    build_intro_decision_item(&view.invite_id, "already_contact"),
                    pending_writes,
                );
            }
            continue;
        }

        guard
            .intro_statuses
            .insert(view.invite_id.clone(), "auto_accepted".to_string());
        if keys.provisioned {
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_intro_decision_item(&view.invite_id, "auto_accepted"),
                pending_writes,
            );
        }
        let eff_name = if view.subject_display_name.trim().is_empty() {
            format!(
                "Peer {}",
                &view.subject_address[..8.min(view.subject_address.len())]
            )
        } else {
            view.subject_display_name.clone()
        };
        let new_wid = commit_trusted_introduction_locked(
            db_path,
            keys,
            guard,
            &view.introducer_address,
            &view.subject_address,
            &subject_dh,
            &subject_slots,
            &eff_name,
            "brokered",
            IntroPolicy::Off,
            pending_writes,
            watchers_out,
        );
        added.push((new_wid, view.introducer_weave_id, view.subject_address));
    }
    added
}

pub(crate) fn spawn_qr_presenter_watcher(
    node: &Arc<SubverseNode>,
    session_id: String,
    secret_k: [u8; 32],
) {
    let weak_node = Arc::downgrade(node);
    let db_path = node.db_path.clone();
    let (peer_assoc, keys, my_display_name, is_headless) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .qr_session
            .acting_root
            .as_deref()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        let wire_name = if ak.is_anonymous {
            "Anonymous".to_string()
        } else {
            g.persona_profiles
                .get(&ak.root_address)
                .map(|p| p.display_name.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| g.public_identity.display_name.clone())
        };
        (g.peer_assoc.clone(), ak, wire_name, !g.auto_seed_batteries)
    };
    let session_id_check = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        let rv_claim = intro::derive_qr_rendezvous_channel(&secret_k, b"scanner-to-presenter");
        let claim_cap = StreamReadCap {
            stream_id: rv_claim.stream_id.clone(),
            pubkey: rv_claim.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_claim.stream_key),
            secret: Some(rv_claim.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &claim_cap);
        let spec = claim_cap.to_watch_spec(0, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &claim_cap.stream_id,
            0,
        )
        .await
        else {
            return;
        };

        let ttl_dur = if is_headless {
            // Headless daemons expose a standing QR invite with zero background polling:
            // scanners dial the presenter and push `QrClaim` directly via `PushHead`.
            Duration::from_secs(365 * 24 * 3600)
        } else {
            Duration::from_millis(intro::QR_TTL_MS as u64)
        };
        let deadline = tokio::time::Instant::now() + ttl_dur;
        loop {
            let next_ev = if is_headless {
                match tokio::time::timeout_at(deadline, stream_out.receiver.recv_async()).await {
                    Ok(Ok(ev)) => Some(ev),
                    _ => None,
                }
            } else {
                recv_rendezvous_with_resync_slice(
                    &stream_out.receiver,
                    &peer_assoc,
                    &claim_cap,
                    deadline,
                    Duration::from_secs(3),
                )
                .await
            };
            let Some(ev_item) = next_ev else {
                break;
            };
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            if entries.get("type").and_then(item_as_str).as_deref() != Some("QrClaim") {
                continue;
            }
            let Some(scanner_dh) = entries.get("scanner_dh").and_then(extract_bytes_32) else {
                continue;
            };
            let Some(ciphertext) = entries
                .get("ciphertext")
                .and_then(mapper::resolve_bytes_field)
            else {
                continue;
            };
            let Ok(pt_bytes) = intro::open_qr_envelope(
                &keys.dh_secret,
                &scanner_dh,
                &secret_k,
                b"qr-claim-v1",
                &ciphertext,
            ) else {
                continue;
            };
            let Ok(pt_str) = String::from_utf8(pt_bytes) else {
                continue;
            };
            let Some(pt_item) = serialize::parse(pt_str).ok().and_then(|mut l| l.pop_front()) else {
                continue;
            };
            let Some(pt_entries) = extract_assoc_entries(&pt_item) else {
                continue;
            };
            let Some(scanner_root_addr) = pt_entries
                .get("scanner_root")
                .and_then(item_as_str)
                .filter(|s| !s.is_empty() && *s != keys.root_address)
            else {
                continue;
            };
            let Ok(scanner_root_bytes) = decode_digest_32(&scanner_root_addr) else {
                continue;
            };
            let Some(sig_bytes) = pt_entries.get("sig").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let scanner_name = pt_entries
                .get("display_name")
                .and_then(item_as_str)
                .unwrap_or_else(|| "Subverse Contact".to_string());
            let scanner_slot = pt_entries
                .get("device_slot")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());

            let challenge = intro::build_qr_challenge_bytes(
                &secret_k,
                &keys.root_id_bytes,
                &scanner_root_bytes,
                &scanner_dh,
            );
            kcats_db::ensure_head_verifier_registered();
            let Some(verifier) = graph_store::default_head_verifier() else {
                continue;
            };
            if verifier
                .verify_script_head(&scanner_root_bytes, &challenge, &sig_bytes)
                .is_err()
            {
                continue;
            }

            let Some(node_live) = weak_node.upgrade() else {
                return;
            };

            // Send AEAD-sealed QrAck back to scanner
            let ack_challenge = intro::build_qr_challenge_bytes(
                &secret_k,
                &scanner_root_bytes,
                &keys.root_id_bytes,
                &keys.dh_public,
            );
            if let Ok(my_sig) = kcats_db::run_script_signer(
                &keys.deleg_lock_edn,
                &keys.deleg_signer_edn,
                &ack_challenge,
            ) {
                let ack_pt_item: Item = assoc::Association::derive_iter([
                    (fit!("presenter_root"), keys.root_address.clone().fit()),
                    (fit!("display_name"), my_display_name.clone().fit()),
                    (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
                    (fit!("sig"), my_sig.fit()),
                ])
                .fit();
                let ack_pt = ack_pt_item.emit();
                if let Ok(ack_ct) = intro::seal_qr_envelope(
                    &keys.dh_secret,
                    &scanner_dh,
                    &secret_k,
                    b"qr-ack-v1",
                    ack_pt.as_bytes(),
                ) {
                    let rv_ack =
                        intro::derive_qr_rendezvous_channel(&secret_k, b"presenter-to-scanner");
                    let ack_cap =
                        derive_write_cap_from_parts(rv_ack.stream_secret, rv_ack.signing_sk, None);
                    let _ = register_write_cap_in_store(&db_path, &ack_cap);
                    let ack_item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("QrAck")),
                        (fit!("ciphertext"), ack_ct.fit()),
                    ])
                    .fit();
                    let _ =
                        put_items_to_write_stream_async(&peer_assoc, &ack_cap, &[ack_item]).await;
                }
            }

            let (sas_emoji, sas_code) =
                intro::derive_qr_sas(&secret_k, &keys.root_id_bytes, &scanner_root_bytes);

            let transitioned = {
                let mut g = node_live.inner.lock().unwrap();
                if g.qr_session.session_id == session_id
                    && matches!(g.qr_session.stage, QrIntroStage::WaitingForScan { .. })
                {
                    if let Some(mut sk) = g.qr_session.secret_k.take() {
                        sk.zeroize();
                    }
                    g.qr_session.peer_dh_pub = Some(scanner_dh);
                    g.qr_session.peer_address = Some(scanner_root_addr.clone());
                    g.qr_session.peer_display_name = Some(scanner_name.clone());
                    g.qr_session.peer_device_slot = scanner_slot;
                    g.qr_session.stage = QrIntroStage::Confirming {
                        session_id: session_id.clone(),
                        peer_address: scanner_root_addr,
                        peer_display_name: scanner_name,
                        peer_avatar_bytes: None,
                        sas_emoji,
                        sas_code,
                    };
                    true
                } else {
                    false
                }
            };
            if transitioned {
                node_live.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }
        // GUI modal TTL expired before scan: mark expired instead of leaving UI stuck in WaitingForScan
        if let Some(node_live) = weak_node.upgrade() {
            let expired = {
                let mut g = node_live.inner.lock().unwrap();
                if g.qr_session.session_id == session_id
                    && matches!(g.qr_session.stage, QrIntroStage::WaitingForScan { .. })
                {
                    if let Some(mut sk) = g.qr_session.secret_k.take() {
                        sk.zeroize();
                    }
                    g.qr_session.stage = QrIntroStage::Failed {
                        message: "QR invitation expired. Tap Retry to generate a fresh QR code."
                            .to_string(),
                    };
                    true
                } else {
                    false
                }
            };
            if expired {
                node_live.host.on_event(NodeEvent::QrIntroChanged);
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.qr_session.session_id == session_id_check {
        g.qr_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
    }
}

pub(crate) fn spawn_qr_scanner_handshake(
    node: &Arc<SubverseNode>,
    session_id: String,
    decoded: intro::DecodedQrPayload,
) {
    let weak_node = Arc::downgrade(node);
    let db_path = node.db_path.clone();
    let (peer_assoc, keys, my_display_name) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .qr_session
            .acting_root
            .as_deref()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        let wire_name = if ak.is_anonymous {
            "Anonymous".to_string()
        } else {
            g.persona_profiles
                .get(&ak.root_address)
                .map(|p| p.display_name.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| g.public_identity.display_name.clone())
        };
        (g.peer_assoc.clone(), ak, wire_name)
    };
    let session_id_check2 = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        for hint in &decoded.dial_hints {
            if hint.contains("/p2p-circuit") || hint.contains("/p2p/") {
                let _ = tokio::time::timeout(
                    Duration::from_secs(4),
                    kcats_p2p::peer_connect(peer_assoc.clone(), hint.clone().fit()).into_future(),
                )
                .await;
            } else {
                let _ = tokio::time::timeout(
                    Duration::from_secs(4),
                    kcats_p2p::peer_relay(peer_assoc.clone(), hint.clone().fit()).into_future(),
                )
                .await;
            }
        }

        let challenge = intro::build_qr_challenge_bytes(
            &decoded.secret_k,
            &decoded.presenter_root,
            &keys.root_id_bytes,
            &keys.dh_public,
        );
        let my_sig = match kcats_db::run_script_signer(
            &keys.deleg_lock_edn,
            &keys.deleg_signer_edn,
            &challenge,
        ) {
            Ok(s) => s,
            Err(e) => {
                if let Some(nl) = weak_node.upgrade() {
                    let mut g = nl.inner.lock().unwrap();
                    if g.qr_session.session_id == session_id {
                        g.qr_session.stage = QrIntroStage::Failed {
                            message: format!("Signing QR claim failed: {e}"),
                        };
                    }
                    drop(g);
                    nl.host.on_event(NodeEvent::QrIntroChanged);
                }
                return;
            }
        };

        let claim_pt_item: Item = assoc::Association::derive_iter([
            (fit!("scanner_root"), keys.root_address.clone().fit()),
            (fit!("display_name"), my_display_name.fit()),
            (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
            (fit!("sig"), my_sig.fit()),
        ])
        .fit();
        let claim_pt = claim_pt_item.emit();

        let claim_ct = match intro::seal_qr_envelope(
            &keys.dh_secret,
            &decoded.presenter_dh_pub,
            &decoded.secret_k,
            b"qr-claim-v1",
            claim_pt.as_bytes(),
        ) {
            Ok(ct) => ct,
            Err(msg) => {
                if let Some(nl) = weak_node.upgrade() {
                    nl.inner.lock().unwrap().qr_session.stage = QrIntroStage::Failed { message: msg };
                    nl.host.on_event(NodeEvent::QrIntroChanged);
                }
                return;
            }
        };

        // Start watching presenter->scanner ack stream BEFORE publishing claim so zero race is possible
        let rv_ack =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"presenter-to-scanner");
        let ack_read_cap = StreamReadCap {
            stream_id: rv_ack.stream_id.clone(),
            pubkey: rv_ack.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_ack.stream_key),
            secret: Some(rv_ack.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &ack_read_cap);
        let ack_watch_res = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            ack_read_cap.to_watch_spec(0, true),
            &ack_read_cap.stream_id,
            0,
        )
        .await;

        let rv_claim =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"scanner-to-presenter");
        let claim_write_cap =
            derive_write_cap_from_parts(rv_claim.stream_secret, rv_claim.signing_sk, None);
        let _ = register_write_cap_in_store(&db_path, &claim_write_cap);
        let claim_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("QrClaim")),
            (fit!("scanner_dh"), keys.dh_public.to_vec().fit()),
            (fit!("ciphertext"), claim_ct.fit()),
        ])
        .fit();
        if let Err(msg) =
            put_items_to_write_stream_async(&peer_assoc, &claim_write_cap, &[claim_item]).await
        {
            if let Some(nl) = weak_node.upgrade() {
                nl.inner.lock().unwrap().qr_session.stage = QrIntroStage::Failed { message: msg };
                nl.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }
        kcats_p2p::peer_push_head_to_dial_hints(
            &peer_assoc,
            &decoded.dial_hints,
            &claim_write_cap.stream_id,
        );

        let Ok(ack_out) = ack_watch_res else {
            return;
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while let Some(ev_item) =
            recv_rendezvous_with_resync(&ack_out.receiver, &peer_assoc, &ack_read_cap, deadline)
                .await
        {
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            if entries.get("type").and_then(item_as_str).as_deref() != Some("QrAck") {
                continue;
            };
            let Some(ct) = entries.get("ciphertext").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let Ok(pt_bytes) = intro::open_qr_envelope(
                &keys.dh_secret,
                &decoded.presenter_dh_pub,
                &decoded.secret_k,
                b"qr-ack-v1",
                &ct,
            ) else {
                continue;
            };
            let Ok(pt_str) = String::from_utf8(pt_bytes) else {
                continue;
            };
            let Some(pt_item) = serialize::parse(pt_str).ok().and_then(|mut l| l.pop_front()) else {
                continue;
            };
            let Some(pt_entries) = extract_assoc_entries(&pt_item) else {
                continue;
            };
            let presenter_name = pt_entries
                .get("display_name")
                .and_then(item_as_str)
                .unwrap_or_else(|| "Subverse Contact".to_string());
            let presenter_slot = pt_entries
                .get("device_slot")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());
            let Some(sig_bytes) = pt_entries.get("sig").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let expected_ack_challenge = intro::build_qr_challenge_bytes(
                &decoded.secret_k,
                &keys.root_id_bytes,
                &decoded.presenter_root,
                &decoded.presenter_dh_pub,
            );
            kcats_db::ensure_head_verifier_registered();
            let Some(verifier) = graph_store::default_head_verifier() else {
                continue;
            };
            if verifier
                .verify_script_head(&decoded.presenter_root, &expected_ack_challenge, &sig_bytes)
                .is_err()
            {
                continue;
            }

            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            let (sas_emoji, sas_code) = intro::derive_qr_sas(
                &decoded.secret_k,
                &keys.root_id_bytes,
                &decoded.presenter_root,
            );
            let transitioned = {
                let mut g = node_live.inner.lock().unwrap();
                if g.qr_session.session_id == session_id {
                    g.qr_session.peer_display_name = Some(presenter_name.clone());
                    g.qr_session.peer_device_slot = presenter_slot;
                    g.qr_session.stage = QrIntroStage::Confirming {
                        session_id: session_id.clone(),
                        peer_address: decoded.presenter_root_address.clone(),
                        peer_display_name: presenter_name,
                        peer_avatar_bytes: None,
                        sas_emoji,
                        sas_code,
                    };
                    true
                } else {
                    false
                }
            };
            if transitioned {
                node_live.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }

        if let Some(nl) = weak_node.upgrade() {
            let mut g = nl.inner.lock().unwrap();
            if g.qr_session.session_id == session_id
                && matches!(g.qr_session.stage, QrIntroStage::Connecting { .. })
            {
                g.qr_session.stage = QrIntroStage::Failed {
                    message: "Timed out waiting for peer confirmation over relay/LAN.".to_string(),
                };
                drop(g);
                nl.host.on_event(NodeEvent::QrIntroChanged);
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.qr_session.session_id == session_id_check2 {
        g.qr_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
    }
}
