#[allow(unused_imports)]
use crate::*;

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct PersonaProfilePatch {
    pub display_name: Option<String>,
    pub avatar_glyph: Option<String>,
    pub bio: Option<String>,
    pub checked_fields: Option<Vec<ProfileFieldItem>>,
    pub avatar: Option<AvatarUpload>,
    pub clear_avatar: bool,
    pub private_shipping_address: Option<String>,
}

fn ensure_default_blank_profile_rows(fields: &mut Vec<ProfileFieldItem>) {
    if !fields.iter().any(|f| f.kind == ProfileFieldKind::Phone) {
        fields.push(ProfileFieldItem {
            kind: ProfileFieldKind::Phone,
            label: "Phone".to_string(),
            value: String::new(),
            publish_public: false,
        });
    }
    if !fields.iter().any(|f| f.kind == ProfileFieldKind::Email) {
        fields.push(ProfileFieldItem {
            kind: ProfileFieldKind::Email,
            label: "Email".to_string(),
            value: String::new(),
            publish_public: false,
        });
    }
    if !fields
        .iter()
        .any(|f| f.kind == ProfileFieldKind::Organization)
    {
        fields.push(ProfileFieldItem {
            kind: ProfileFieldKind::Organization,
            label: "Organization".to_string(),
            value: String::new(),
            publish_public: false,
        });
    }
}

impl SubverseNode {
    pub(crate) fn keys_snapshot(&self) -> NodeKeys {
        self.keys.read().unwrap().clone()
    }

    pub(crate) fn reconcile_power_and_multicast(&self) {
        let net = self.state_hub.latest_network();
        let pow = self.state_hub.latest_power();
        let fg = self
            .app_foreground
            .load(std::sync::atomic::Ordering::Relaxed);
        let want_mc = should_hold_multicast_lock(&net, &pow, fg);
        let prev_mc = self
            .last_multicast_lock
            .swap(want_mc, std::sync::atomic::Ordering::AcqRel);
        if prev_mc != want_mc {
            self.host.set_multicast_lock(want_mc);
        }
        let peer_assoc = {
            let guard = self.inner.lock().unwrap();
            guard.peer_assoc.clone()
        };
        TOKIO_RT.spawn(async move {
            let _ = kcats_p2p::peer_update_power_policy(peer_assoc, fg)
                .into_future()
                .await;
        });
    }

    pub(crate) fn wake_mesh_worker(&self) {
        self.mesh_wake_tx.send_modify(|v| *v = v.wrapping_add(1));
    }
}

struct WeaveSeqPlatformHost {
    inner: Arc<dyn PlatformHost>,
    weave_seq_tx: tokio::sync::watch::Sender<u64>,
}

impl PlatformHost for WeaveSeqPlatformHost {
    fn network_state(&self) -> HostNetworkState {
        self.inner.network_state()
    }
    fn power_state(&self) -> HostPowerState {
        self.inner.power_state()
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
        if matches!(
            event,
            NodeEvent::WeaveUpdated { .. }
                | NodeEvent::PeersChanged { .. }
                | NodeEvent::QrIntroChanged
        ) {
            self.weave_seq_tx.send_modify(|s| *s = s.wrapping_add(1));
        }
        self.inner.on_event(event);
    }
}

#[cfg(target_os = "android")]
fn install_android_panic_hook() {
    use std::ffi::CString;
    use std::sync::Once;

    #[link(name = "log")]
    extern "C" {
        fn __android_log_write(
            prio: libc::c_int,
            tag: *const libc::c_char,
            text: *const libc::c_char,
        ) -> libc::c_int;
    }

    static HOOK_ONCE: Once = Once::new();
    HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            let msg = format!("Rust panic at {loc}: {payload}");
            if let (Ok(tag), Ok(c_msg)) = (CString::new("SubverseRust"), CString::new(msg)) {
                unsafe {
                    __android_log_write(6, tag.as_ptr(), c_msg.as_ptr());
                }
            }
            prev(info);
        }));
    });
}

#[cfg(any(target_os = "ios", target_os = "macos"))]
fn install_apple_panic_hook() {
    use std::sync::Once;

    static HOOK_ONCE: Once = Once::new();
    HOOK_ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".to_string());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".to_string()
            };
            eprintln!("[SubverseRust] Rust panic at {loc}: {payload}");
            prev(info);
        }));
    });
}

impl SubverseNode {
    pub(crate) fn init_internal(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
        mode: InitMode,
    ) -> Arc<Self> {
        let use_default_relay =
            !cfg!(test) && std::env::var_os("SUBVERSE_NO_DEFAULT_RELAY").is_none();
        Self::init_internal_with_opts(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            mode,
            Vec::new(),
            Vec::new(),
            None,
            use_default_relay,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn init_internal_with_opts(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
        mode: InitMode,
        listen_addrs: Vec<String>,
        initial_relays: Vec<String>,
        mdns_override: Option<bool>,
        use_default_relay: bool,
        relay_server: bool,
    ) -> Arc<Self> {
        #[cfg(target_os = "android")]
        install_android_panic_hook();
        #[cfg(any(target_os = "ios", target_os = "macos"))]
        install_apple_panic_hook();

        let include_workspace_weave = mode == InitMode::InteractiveWithWorkspace;
        let auto_provision = mode == InitMode::HeadlessClean;
        let (weave_seq_tx, _weave_seq_rx) = tokio::sync::watch::channel(1u64);
        let host: Arc<dyn PlatformHost> = Arc::new(WeaveSeqPlatformHost {
            inner: host,
            weave_seq_tx: weave_seq_tx.clone(),
        });

        let db_path_buf = PathBuf::from(&db_path);
        if let Some(parent) = db_path_buf.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let init_net = to_net_snapshot(&host.network_state());
        let init_pow = to_power_snapshot(&host.power_state());
        let state_hub = Arc::new(PlatformStateHub::new(init_net, init_pow));

        let cache = Cache::new(PathBuf::from(cache_path)).expect("valid kcats stdlib cache path");
        let _ = PlatformConfig::init_with_hub(db_path_buf.clone(), cache, state_hub.clone());
        kcats_db::ensure_head_verifier_registered();

        // 1. Load core `graph_node` JSON schemas idempotently into `subverse.db` at startup!
        let schema_dir = PathBuf::from(&schemas_path);
        if schema_dir.exists() {
            if let Ok(shared_store) = kcats_db::open_shared_store(&db_path_buf) {
                {
        let mut store_guard = kcats_db::lock_shared_store(&shared_store);
                    let _ = store_guard.load_schemas(&[schema_dir]);
                }
            }
        }

        // 2. Start this node's libp2p peer actor bound explicitly to `db_path`.
        // On Android, libp2p-mdns binds UDP sockets to every interface (including cellular rmnet*),
        // leaking multicast packets over the mobile radio even while on Wi-Fi and spinning
        // futures-timer/async-io in the background. Android discovers LAN/relay peers via
        // persisted peer_book, relays, DHT, and QR dial hints instead.
        let mdns_enabled = mdns_override.unwrap_or_else(|| {
            !cfg!(test)
                && !cfg!(target_os = "android")
                && std::env::var_os("SUBVERSE_NO_MDNS").is_none()
        });
        let mut peer_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("db"), db_path.clone().fit()),
            (fit!("mdns"), mdns_enabled.fit()),
        ];
        if !listen_addrs.is_empty() {
            let l_items: List = listen_addrs.into_iter().map(|s| s.fit()).collect();
            peer_pairs.push((fit!("listen"), l_items.fit()));
        }
        if relay_server {
            peer_pairs.push((fit!("relay-server"), true.fit()));
        }
        let peer_cfg = assoc::Association::derive_iter(peer_pairs).fit();
        let peer_assoc = block_on_tokio(kcats_p2p::peer_start(peer_cfg).into_future())
            .expect("failed to start libp2p peer");
        let peer_id = extract_assoc_entries(&peer_assoc)
            .and_then(|e| e.get("peer-id").and_then(item_as_str))
            .unwrap_or_default();

        let clean_dev_name = if device_name.trim().is_empty() {
            "Subverse Device".to_string()
        } else {
            device_name.trim().to_string()
        };

        // 3. Load Drawer-Split keystore state (or auto-provision in headless mode; stay Unprovisioned in interactive mode!)
        let mut drawer_opt = match load_or_migrate_drawer_state(&host, &db_path_buf) {
            Some(pair) => Some(pair),
            None if auto_provision => {
                headless_provision_drawer(&host, &db_path_buf, &clean_dev_name)
                    .ok()
                    .map(|d| (d, true))
            }
            None => None,
        };

        let mut personas_order: Vec<String> = Vec::new();
        let mut personas_keys: HashMap<String, NodeKeys> = HashMap::new();
        let mut persona_records: HashMap<String, seed::PersistedPersonaRecord> = HashMap::new();
        let mut persona_profiles: HashMap<String, PublicIdentity> = HashMap::new();
        let mut persona_role_caps: HashMap<String, HashMap<String, StreamWriteCap>> = HashMap::new();
        let mut persona_contacts: HashMap<String, HashMap<String, PeerContactInfo>> = HashMap::new();

        let mut vault_frontier = 0u64;
        let mut settings_frontier = 0u64;
        let mut contacts_frontier = 0u64;
        let mut weaves_frontier = 0u64;
        let mut root_frontier = 0u64;
        let mut recorded_vault_roles = HashSet::new();
        let mut vault_devices: HashMap<String, VaultDeviceRecord> = HashMap::new();
        let mut shipping_address = String::new();
        let mut saved_relays: Vec<String> = Vec::new();
        let mut seeded_batteries: Vec<String> = Vec::new();
        let mut backup_acceptances: HashMap<String, BackupAcceptanceRecord> = HashMap::new();
        let mut intro_statuses: HashMap<String, String> = HashMap::new();
        let mut weave_items_raw: Vec<Item> = Vec::new();
        let mut pending_persona_writes: Vec<Item> = Vec::new();
        let mut drawer_dirty = false;

        let (keys, public_identity, role_caps, contacts, media_index_pipe, onboarding_stage) =
            if let Some((ref mut drawer, was_fresh)) = drawer_opt {
                let norm = drawer.normalized_personas();
                if drawer.personas.is_empty()
                    || drawer
                        .personas
                        .first()
                        .map(|p| (&p.deleg_bundle_edn, p.hop_depth, p.child_hash))
                        != norm.first().map(|p| (&p.deleg_bundle_edn, p.hop_depth, p.child_hash))
                {
                    drawer.personas = norm;
                    drawer.sync_legacy_fields_from_active();
                    drawer_dirty = true;
                }
                let anchor_rec = drawer.personas[0].clone();

                // Register anchor keys + global roles first so `"personas"` can reconstruct all non-cold personas BEFORE weaves/contacts hydrate!
                let anchor_keys_initial =
                    NodeKeys::from_drawer_and_persona(drawer, &anchor_rec, &anchor_rec, was_fresh);
                let (anchor_roles, vf) = register_persona_role_caps_for_record(
                    &db_path_buf,
                    &anchor_keys_initial,
                    Some(&mut recorded_vault_roles),
                    Some(&mut vault_devices),
                );
                vault_frontier = vf;

                // Hydrate `"personas"` role stream from own + known sibling slots across all vault epochs.
                let mut persona_items_all: Vec<Item> = Vec::new();
                for (ep, ep_sec) in anchor_keys_initial.all_vault_epoch_secrets() {
                    let own_pcap = anchor_keys_initial.derive_role_read_cap_for_slot_at_epoch(
                        "personas",
                        &anchor_keys_initial.base_device_slot_hex,
                        ep,
                        &ep_sec,
                    );
                    let _ = register_read_cap_in_store(&db_path_buf, &own_pcap);
                    persona_items_all
                        .extend(read_stream_with_frontier(&db_path_buf, &own_pcap.stream_id).0);
                    for bslot in &anchor_keys_initial.base_known_device_slots {
                        if bslot != &anchor_keys_initial.base_device_slot_hex {
                            let rcap = anchor_keys_initial.derive_role_read_cap_for_slot_at_epoch(
                                "personas",
                                bslot,
                                ep,
                                &ep_sec,
                            );
                            let _ = register_read_cap_in_store(&db_path_buf, &rcap);
                            persona_items_all
                                .extend(read_stream_with_frontier(&db_path_buf, &rcap.stream_id).0);
                        }
                    }
                }
                for p_item in &persona_items_all {
                    let Some(e) = extract_assoc_entries(p_item) else {
                        continue;
                    };
                    if e.get("type").and_then(item_as_str).as_deref() != Some("VaultPersona") {
                        continue;
                    }
                    let Some(parsed) = parse_vault_persona_entry(&e) else {
                        continue;
                    };
                    if let Some(existing) = drawer
                        .personas
                        .iter_mut()
                        .find(|p| p.root_address == parsed.root_address)
                    {
                        if !parsed.label.trim().is_empty()
                            && !parsed.is_anonymous
                            && existing.label != parsed.label
                        {
                            existing.label = parsed.label.clone();
                            drawer_dirty = true;
                        }
                        if !parsed.avatar_glyph.trim().is_empty()
                            && existing.avatar_glyph != parsed.avatar_glyph
                        {
                            existing.avatar_glyph = parsed.avatar_glyph.clone();
                            drawer_dirty = true;
                        }
                        if parsed.root_published && !existing.root_published {
                            existing.root_published = true;
                            drawer_dirty = true;
                        }
                        if existing.cold_recovery_box.is_empty()
                            && !parsed.cold_recovery_box.is_empty()
                        {
                            existing.cold_recovery_box = parsed.cold_recovery_box.clone();
                            drawer_dirty = true;
                        }
                    } else if !parsed.cold_derived && parsed.index > 0 {
                        let eff_label = if !parsed.label.trim().is_empty() {
                            parsed.label.clone()
                        } else if parsed.is_anonymous {
                            format!("Anon #{}", parsed.index)
                        } else {
                            format!("Persona #{}", parsed.index)
                        };
                        if let Some(mut new_rec) = hydrate_isolated_persona_record(
                            &parsed,
                            &anchor_rec,
                            &drawer.device_slot_hex,
                            None,
                            eff_label,
                        ) {
                            if new_rec.root_address == parsed.root_address {
                                new_rec.root_published = parsed.root_published;
                                drawer.personas.push(new_rec);
                                drawer_dirty = true;
                            }
                        }
                    }
                }
                drawer.sync_legacy_fields_from_active();
                if drawer_dirty {
                    let _ = save_drawer_state(&host, &db_path_buf, drawer);
                }

                let anchor_rec_updated = drawer.personas[0].clone();
                let mut persist_rec_dirty = false;
                for idx in 0..drawer.personas.len() {
                    let mut rec = drawer.personas[idx].clone();
                    let mut pkeys = NodeKeys::from_drawer_and_persona(
                        drawer,
                        &anchor_rec_updated,
                        &rec,
                        was_fresh,
                    );
                    let proles = if rec.index == 0 {
                        anchor_roles.clone()
                    } else {
                        register_persona_role_caps_for_record(&db_path_buf, &pkeys, None, None).0
                    };
                    let rec_name_hint = if !rec.label.trim().is_empty() {
                        rec.label.clone()
                    } else if rec.is_anonymous {
                        format!("Anon #{}", rec.index)
                    } else {
                        clean_dev_name.clone()
                    };
                    let (pub_id, rf) = open_and_hydrate_root_identity(
                        &peer_assoc,
                        &db_path_buf,
                        &mut pkeys,
                        &rec_name_hint,
                        auto_provision || drawer.profile_completed,
                    );
                    if rec.index == 0 {
                        root_frontier = rf;
                        if !pub_id.display_name.trim().is_empty() && rec.label.trim().is_empty() {
                            rec.label = pub_id.display_name.clone();
                            persist_rec_dirty = true;
                        }
                    }
                    if pkeys.root_published && !rec.root_published {
                        rec.root_published = true;
                        persist_rec_dirty = true;
                    }
                    grant_persona_own_system_streams(&db_path_buf, &pkeys, &proles);

                    let mut p_contacts: HashMap<String, PeerContactInfo> = HashMap::new();
                    if let Some(ccap) = proles.get("contacts") {
                        let (c_items, cf) = read_stream_with_frontier(&db_path_buf, &ccap.stream_id);
                        if rec.index == 0 {
                            contacts_frontier = cf;
                        }
                        apply_contacts_role_items(&c_items, &mut p_contacts, &mut intro_statuses);
                        materialize_contacts_snippets_sync(
                            &db_path_buf,
                            &ccap.stream_id,
                            &pkeys.root_id_bytes,
                            &pkeys.root_address,
                            &c_items,
                        );
                    }
                    personas_order.push(pkeys.root_address.clone());
                    personas_keys.insert(pkeys.root_address.clone(), pkeys.clone());
                    persona_records.insert(pkeys.root_address.clone(), rec.clone());
                    persona_profiles.insert(pkeys.root_address.clone(), pub_id);
                    persona_role_caps.insert(pkeys.root_address.clone(), proles);
                    persona_contacts.insert(pkeys.root_address.clone(), p_contacts);
                    if was_fresh {
                        pending_persona_writes.push(build_vault_persona_item(&rec, 0));
                    }
                    drawer.personas[idx] = rec;
                }
                if persist_rec_dirty {
                    drawer.sync_legacy_fields_from_active();
                    let _ = save_drawer_state(&host, &db_path_buf, drawer);
                }

                let active_root = if personas_keys.contains_key(&drawer.active_root_address) {
                    drawer.active_root_address.clone()
                } else {
                    anchor_rec_updated.root_address.clone()
                };
                let active_keys = personas_keys
                    .get(&active_root)
                    .cloned()
                    .unwrap_or(anchor_keys_initial.clone());
                let active_pub_id = persona_profiles
                    .get(&active_root)
                    .cloned()
                    .unwrap_or_else(|| PublicIdentity {
                        address: active_keys.root_address.clone(),
                        display_name: clean_dev_name.clone(),
                        handle: "@subverse".to_string(),
                        initials: "🙂".to_string(),
                        bio: String::new(),
                        avatar_bytes: None,
                    });
                let active_roles = persona_role_caps
                    .get(&active_root)
                    .cloned()
                    .unwrap_or_else(|| anchor_roles.clone());
                let active_contacts = persona_contacts
                    .get(&active_root)
                    .cloned()
                    .unwrap_or_default();

                let settings_sid = anchor_roles["settings"].stream_id.clone();
                let (settings_items, sf) = read_stream_with_frontier(&db_path_buf, &settings_sid);
                settings_frontier = sf;
                for item in &settings_items {
                    let _ = apply_node_settings_item(
                        item,
                        &mut shipping_address,
                        &mut saved_relays,
                        &mut seeded_batteries,
                    );
                    if let Some(acc) = BackupAcceptanceRecord::from_item(item) {
                        backup_acceptances.insert(acc.manifest_stream_id.clone(), acc);
                    }
                }

                let media_pipe = active_roles.get("media").and_then(|mc| {
                    block_on_tokio(
                        kcats_p2p::stream_open(peer_assoc.clone(), mc.to_open_opts()).into_future(),
                    )
                    .ok()
                });

                let weaves_sid = anchor_roles["weaves"].stream_id.clone();
                let (wi, wf) = read_stream_with_frontier(&db_path_buf, &weaves_sid);
                weave_items_raw = wi;
                weaves_frontier = wf;

                let stage = if drawer.profile_completed || auto_provision {
                    OnboardingInternalStage::Ready
                } else {
                    OnboardingInternalStage::AwaitingProfile {
                        root_address: anchor_rec_updated.root_address.clone(),
                    }
                };
                (
                    active_keys,
                    active_pub_id,
                    active_roles,
                    active_contacts,
                    media_pipe,
                    stage,
                )
            } else {
                let k = NodeKeys::unprovisioned_placeholder();
                let (initials, handle) = compute_initials_and_handle(&clean_dev_name);
                let pub_id = PublicIdentity {
                    address: String::new(),
                    display_name: clean_dev_name.clone(),
                    handle,
                    initials,
                    bio: String::new(),
                    avatar_bytes: None,
                };
                (
                    k,
                    pub_id,
                    HashMap::new(),
                    HashMap::new(),
                    None,
                    OnboardingInternalStage::Unprovisioned,
                )
            };

        for r in initial_relays {
            let clean = r.trim().to_string();
            if !clean.is_empty() && !saved_relays.contains(&clean) {
                saved_relays.push(clean);
            }
        }

        // Install Subverse kcats words + SchemaModuleRegistry TypeOracle + Notification Policy & Weave Sandbox Dictionaries
        let schema_registry = Arc::new(SchemaModuleRegistry::new(db_path_buf.clone()));
        let (mut env, subverse_module_ns, subverse_repl_ns, extra_module_ns) = install_subverse_module(
            Environment::default(),
            &peer_assoc,
            &keys,
            &role_caps,
            None,
            None,
            &[],
            &[],
        );
        env.dictionary.type_oracle = Some(schema_registry.clone());
        let notify_dict = build_notify_dictionary(&env, &extra_module_ns);
        let weave_dict = build_weave_dictionary(&env, &extra_module_ns);
        let (category_defaults, persisted_weave_policies) = load_notify_prefs(&host);
        let active_root_init = keys.root_address.clone();
        let anchor_keys = personas_order
            .first()
            .and_then(|r| personas_keys.get(r).cloned())
            .unwrap_or_else(|| keys.clone());

        let mut inner = SessionInner {
            env,
            notify_dict,
            weave_dict,
            peer_assoc: peer_assoc.clone(),
            peer_id,
            device_name: clean_dev_name,
            onboarding: onboarding_stage,
            entropy_collector: seed::EntropyCollector::new(),
            qr_session: ActiveQrSession::default(),
            pair_session: ActivePairSession::default(),
            pending_intros: BTreeMap::new(),
            pending_intro_dh: HashMap::new(),
            pending_intro_rv: HashMap::new(),
            pending_intro_slots: HashMap::new(),
            pending_outgoing_link_seeds: HashMap::new(),
            pending_incoming_link_tags: HashMap::new(),
            intro_statuses,
            watched_public_profiles: HashMap::new(),
            drawer_state: drawer_opt.map(|(d, _)| d),
            pending_cold_recovery_dh_sk: None,
            dm_beacon_cursors: HashMap::new(),
            personas_order,
            personas_keys,
            persona_records,
            persona_profiles,
            persona_role_caps,
            persona_contacts,
            active_root_address: active_root_init,
            public_identity,
            role_caps,
            recorded_vault_roles,
            vault_devices,
            attached_sibling_slots: HashSet::new(),
            announced_dm_weaves: HashSet::new(),
            watched_system_streams: HashMap::new(),
            media_index_pipe,
            contacts,
            last_peer_count: 0,
            weaves: HashMap::new(),
            weave_order: Vec::new(),
            archived_weaves: HashSet::new(),
            handoff_labels: HashMap::new(),
            watched_local_inputs: HashMap::new(),
            jobs: BTreeMap::new(),
            shipping_address,
            saved_relays,
            seeded_batteries,
            backup_acceptances,
            last_emitted_backup_status: HashMap::new(),
            gc_state: GcController::from_host(&host),
            auto_seed_batteries: mode != InitMode::HeadlessClean,
            history: Vec::new(),
            handles: HashMap::new(),
            slot_drills: HashMap::new(),
            citation_misses: HashSet::new(),
            next_handle_seq: 1,
            next_msg_seq: 100,
            category_defaults,
            persisted_weave_policies,
            active_foreground_weave: None,
            total_notifications_emitted: 0,
            subverse_module_ns,
            subverse_repl_ns,
            extra_module_ns,
            extra_modules: Vec::new(),
            schema_registry,
            mru_words: Vec::new(),
            self_ref: None,
            node_cap_assoc: None,
            weave_node_cap_assoc: None,
            node_actor_aborts: Vec::new(),
            dynamic_stream_refs: HashMap::new(),
        };

        let mut pending_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
        let mut pending_display_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
        let mut pending_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        let mut pending_links: Vec<(String, String, i64)> = Vec::new();
        let mut pending_auto_intros: Vec<PendingAutoIntro> = Vec::new();

        for p_item in pending_persona_writes {
            if anchor_keys.provisioned {
                queue_role_write(&anchor_keys, &mut inner, "personas", p_item, &mut pending_writes);
            }
        }

        let is_provisioned = anchor_keys.provisioned;
        let sibling_slots_init: Vec<String> = anchor_keys
            .base_known_device_slots
            .iter()
            .filter(|s| s.as_str() != anchor_keys.base_device_slot_hex.as_str())
            .cloned()
            .collect();

        // Pre-scan `weave_items_raw` so historical superseded Custom weave versions do not
        // redundantly compile/launch and immediately halt `TaskPipe`s on every boot.
        let mut last_idx_by_wid: HashMap<String, usize> = HashMap::new();
        for (idx, w_item) in weave_items_raw.iter().enumerate() {
            if let Some(entries) = extract_assoc_entries(w_item) {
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
        let mut latest_stale_battery_by_wid: HashMap<String, bool> = HashMap::new();
        for (idx, w_item) in weave_items_raw.iter().enumerate() {
            if let Some(entries) = extract_assoc_entries(w_item) {
                let kind_str = entries
                    .get("weave_kind")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let wid_opt = entries
                    .get("id")
                    .or_else(|| entries.get("weave_id"))
                    .and_then(item_as_str)
                    .filter(|s| !s.trim().is_empty());
                if kind_str.eq_ignore_ascii_case("custom") {
                    if let Some(ref wid) = wid_opt {
                        if last_idx_by_wid.get(wid).copied().unwrap_or(idx) > idx {
                            if let Some(bid) = entries
                                .get("battery_id")
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                if !inner.seeded_batteries.contains(&bid) {
                                    inner.seeded_batteries.push(bid);
                                }
                            }
                            continue;
                        }
                    }
                }
            }
            let stale_battery = persisted_battery_program_is_stale(w_item);
            if let Some((wid, watchers, pump_opt, links, autos)) =
                apply_persisted_weave_item(&db_path_buf, &anchor_keys, false, &mut inner, w_item)
            {
                latest_stale_battery_by_wid.insert(wid, stale_battery);
                pending_watchers.extend(watchers);
                if let Some(p) = pump_opt {
                    pending_display_pumps.push(p);
                }
                pending_links.extend(links);
                pending_auto_intros.extend(autos);
            }
        }
        if anchor_keys.provisioned {
            for wid in inner.weave_order.clone() {
                if latest_stale_battery_by_wid.get(&wid).copied().unwrap_or(false)
                    && inner.weaves.contains_key(&wid)
                {
                    queue_weave_persist(&anchor_keys, &mut inner, &wid, &mut pending_writes);
                }
            }
        }
        if is_provisioned {
            // Pre-scan sibling `"settings"` and `"weaves"` battery/archive flags before seeding
            // default batteries; full sibling hydration runs once in `attach_sibling_device_slot` below.
            for slot in &sibling_slots_init {
                let clean_slot = slot.trim().to_ascii_lowercase();
                if clean_slot.is_empty() || clean_slot == anchor_keys.base_device_slot_hex {
                    continue;
                }
                for (epoch, ep_secret) in anchor_keys.all_vault_epoch_secrets() {
                    let scap = anchor_keys.derive_role_read_cap_for_slot_at_epoch(
                        "settings",
                        &clean_slot,
                        epoch,
                        &ep_secret,
                    );
                    let _ = register_read_cap_in_store(&db_path_buf, &scap);
                    let (s_items, _) = read_stream_with_frontier(&db_path_buf, &scap.stream_id);
                    for item in &s_items {
                        let _ = apply_node_settings_item(
                            item,
                            &mut inner.shipping_address,
                            &mut inner.saved_relays,
                            &mut inner.seeded_batteries,
                        );
                    }
                    let wcap = anchor_keys.derive_role_read_cap_for_slot_at_epoch(
                        "weaves",
                        &clean_slot,
                        epoch,
                        &ep_secret,
                    );
                    let _ = register_read_cap_in_store(&db_path_buf, &wcap);
                    let (w_items, _) = read_stream_with_frontier(&db_path_buf, &wcap.stream_id);
                    for item in &w_items {
                        if let Some(entries) = extract_assoc_entries(item) {
                            if let Some(bid) = entries
                                .get("battery_id")
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                if !inner.seeded_batteries.contains(&bid) {
                                    inner.seeded_batteries.push(bid);
                                }
                            }
                            if let Some(wid) = entries
                                .get("id")
                                .or_else(|| entries.get("weave_id"))
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                let st = entries
                                    .get("status")
                                    .and_then(item_as_str)
                                    .unwrap_or_default();
                                if st.eq_ignore_ascii_case("archived") {
                                    inner.archived_weaves.insert(wid);
                                } else if !st.is_empty() {
                                    inner.archived_weaves.remove(&wid);
                                }
                            }
                        }
                    }
                }
            }
        }
        if anchor_keys.provisioned && !pending_links.is_empty() {
            queue_verified_links_locked(
                &db_path_buf,
                &anchor_keys,
                &mut inner,
                pending_links,
                &mut pending_writes,
            );
        }
        if anchor_keys.provisioned && !pending_auto_intros.is_empty() {
            let _ = queue_auto_intros_locked(
                &db_path_buf,
                &anchor_keys,
                &mut inner,
                pending_auto_intros,
                &mut pending_writes,
                &mut pending_watchers,
            );
        }
        if anchor_keys.provisioned && (anchor_keys.was_fresh_seed || vault_frontier > 0) {
            maybe_queue_own_vault_device_write(&anchor_keys, &mut inner, &mut pending_writes);
        }

        if include_workspace_weave {
            ensure_workspace_weave(&mut inner);
        }
        if mode != InitMode::HeadlessClean
            && anchor_keys.provisioned
            && matches!(inner.onboarding, OnboardingInternalStage::Ready)
        {
            let mut dummy_touched = Vec::new();
            seed_default_batteries_locked(
                &db_path_buf,
                &anchor_keys,
                &mut inner,
                &mut pending_writes,
                &mut pending_display_pumps,
                &mut dummy_touched,
            );
        }
        let (mesh_wake_tx, _mesh_wake_rx) = tokio::sync::watch::channel(0u64);
        let node = Arc::new(Self {
            db_path: db_path_buf,
            host,
            state_hub,
            os_pim_hub: Arc::new(OsPimHub::new()),
            map_tiles: maps::MapTileManager::new(),
            keys: std::sync::RwLock::new(keys),
            app_foreground: std::sync::atomic::AtomicBool::new(!cfg!(any(
                target_os = "android",
                target_os = "ios"
            ))),
            last_multicast_lock: std::sync::atomic::AtomicBool::new(false),
            slot_sync_inflight: std::sync::atomic::AtomicBool::new(false),
            slot_sync_pending: std::sync::atomic::AtomicBool::new(false),
            use_default_relay,
            mesh_wake_tx,
            weave_seq_tx,
            db_relations_cache: Mutex::new(CachedDbRelations::new()),
            eval_lock: Mutex::new(()),
            inner: Mutex::new(inner),
        });
        register_node_in_registry(&node);
        let (full_node_cap, weave_node_cap, actor_aborts) = spawn_node_actor(&node);
        {
            let mut g = node.inner.lock().unwrap();
            g.self_ref = Some(Arc::downgrade(&node));
            g.node_cap_assoc = Some(full_node_cap);
            g.weave_node_cap_assoc = Some(weave_node_cap);
            g.node_actor_aborts = actor_aborts;
        }
        node.reconcile_power_and_multicast();

        if is_provisioned {
            flush_pending_writes_sync(&peer_assoc, pending_writes);

            for (wid, rx) in pending_display_pumps {
                spawn_weave_display_pump(Arc::downgrade(&node), wid, rx);
            }
            spawn_weave_input_watchers(&node, pending_watchers);
            spawn_weave_local_input_pumps(&node);

            spawn_system_stream_watchers(
                &node,
                root_frontier,
                vault_frontier,
                settings_frontier,
                contacts_frontier,
                weaves_frontier,
            );
            for slot in sibling_slots_init {
                attach_sibling_device_slot(&node, &slot);
            }
            spawn_unwatched_contact_profiles(&node);
        }

        spawn_background_mesh_worker(Arc::downgrade(&node));
        spawn_periodic_gc_worker(&node);
        node
    }

    pub(crate) fn activate_provisioned_drawer(
        &self,
        drawer_in: &seed::PersistedDrawerStateV1,
        was_fresh_seed: bool,
        publish_default_if_empty: bool,
    ) {
        let mut drawer = drawer_in.clone();
        if drawer.personas.is_empty() {
            drawer.personas = drawer.normalized_personas();
            drawer.sync_legacy_fields_from_active();
        }
        let (peer_assoc, clean_dev_name) = {
            let g = self.inner.lock().unwrap();
            (g.peer_assoc.clone(), g.device_name.clone())
        };
        let anchor_rec = drawer.personas[0].clone();
        let anchor_keys_initial =
            NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec, &anchor_rec, was_fresh_seed);

        let mut personas_order = Vec::new();
        let mut personas_keys = HashMap::new();
        let mut persona_records = HashMap::new();
        let mut persona_profiles = HashMap::new();
        let mut persona_role_caps = HashMap::new();
        let mut persona_contacts = HashMap::new();
        let mut intro_statuses = HashMap::new();
        let mut recorded_vault_roles = HashSet::new();
        let mut vault_devices = HashMap::new();

        let (anchor_roles, vault_frontier) = register_persona_role_caps_for_record(
            &self.db_path,
            &anchor_keys_initial,
            Some(&mut recorded_vault_roles),
            Some(&mut vault_devices),
        );

        let mut root_frontier = 0u64;
        let mut contacts_frontier = 0u64;
        let mut drawer_dirty = false;
        let mut persona_writes: Vec<Item> = Vec::new();

        // Sync already-synced `"personas"` items across all vault epochs before instantiating weaves/contacts.
        let pending_cold_sk: Option<[u8; 32]> = self
            .inner
            .lock()
            .unwrap()
            .pending_cold_recovery_dh_sk
            .as_ref()
            .map(|z| **z);
        let mut p_items = Vec::new();
        for (ep, ep_sec) in anchor_keys_initial.all_vault_epoch_secrets() {
            let own_pcap = anchor_keys_initial.derive_role_read_cap_for_slot_at_epoch(
                "personas",
                &anchor_keys_initial.base_device_slot_hex,
                ep,
                &ep_sec,
            );
            let _ = register_read_cap_in_store(&self.db_path, &own_pcap);
            p_items.extend(read_stream_with_frontier(&self.db_path, &own_pcap.stream_id).0);
            for bslot in &anchor_keys_initial.base_known_device_slots {
                if bslot != &anchor_keys_initial.base_device_slot_hex {
                    let rcap = anchor_keys_initial.derive_role_read_cap_for_slot_at_epoch(
                        "personas",
                        bslot,
                        ep,
                        &ep_sec,
                    );
                    let _ = register_read_cap_in_store(&self.db_path, &rcap);
                    p_items.extend(read_stream_with_frontier(&self.db_path, &rcap.stream_id).0);
                }
            }
        }
        for p_item in &p_items {
            if let Some(e) = extract_assoc_entries(p_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultPersona") {
                    if let Some(parsed) = parse_vault_persona_entry(&e) {
                        if let Some(ex) = drawer
                            .personas
                            .iter_mut()
                            .find(|p| p.root_address == parsed.root_address)
                        {
                            if !parsed.label.trim().is_empty()
                                && !parsed.is_anonymous
                                && ex.label != parsed.label
                            {
                                ex.label = parsed.label.clone();
                                drawer_dirty = true;
                            }
                            if !parsed.avatar_glyph.trim().is_empty()
                                && ex.avatar_glyph != parsed.avatar_glyph
                            {
                                ex.avatar_glyph = parsed.avatar_glyph.clone();
                                drawer_dirty = true;
                            }
                            if parsed.root_published && !ex.root_published {
                                ex.root_published = true;
                                drawer_dirty = true;
                            }
                            if ex.cold_recovery_box.is_empty()
                                && !parsed.cold_recovery_box.is_empty()
                            {
                                ex.cold_recovery_box = parsed.cold_recovery_box.clone();
                                drawer_dirty = true;
                            }
                        } else if !parsed.cold_derived && parsed.index > 0 {
                            let eff_label = if !parsed.label.trim().is_empty() {
                                parsed.label.clone()
                            } else if parsed.is_anonymous {
                                format!("Anon #{}", parsed.index)
                            } else {
                                format!("Persona #{}", parsed.index)
                            };
                            if let Some(mut nr) = hydrate_isolated_persona_record(
                                &parsed,
                                &anchor_rec,
                                &drawer.device_slot_hex,
                                pending_cold_sk.as_ref(),
                                eff_label,
                            ) {
                                if nr.root_address == parsed.root_address {
                                    nr.root_published = parsed.root_published;
                                    drawer.personas.push(nr);
                                    drawer_dirty = true;
                                }
                            }
                        }
                    }
                }
            }
        }

        let anchor_rec_now = drawer.personas[0].clone();
        for idx in 0..drawer.personas.len() {
            let mut rec = drawer.personas[idx].clone();
            let mut pkeys =
                NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec_now, &rec, was_fresh_seed);
            let proles = if rec.index == 0 {
                anchor_roles.clone()
            } else {
                register_persona_role_caps_for_record(&self.db_path, &pkeys, None, None).0
            };
            let hint = if !rec.label.trim().is_empty() {
                rec.label.clone()
            } else if rec.is_anonymous {
                format!("Anon #{}", rec.index)
            } else {
                clean_dev_name.clone()
            };
            let (pub_ident, rf) = open_and_hydrate_root_identity(
                &peer_assoc,
                &self.db_path,
                &mut pkeys,
                &hint,
                publish_default_if_empty,
            );
            if rec.index == 0 {
                root_frontier = rf;
                if !pub_ident.display_name.trim().is_empty() && rec.label.trim().is_empty() {
                    rec.label = pub_ident.display_name.clone();
                    drawer_dirty = true;
                }
            }
            if pkeys.root_published && !rec.root_published {
                rec.root_published = true;
                drawer_dirty = true;
            }
            grant_persona_own_system_streams(&self.db_path, &pkeys, &proles);

            let mut p_contacts = HashMap::new();
            if let Some(ccap) = proles.get("contacts") {
                let (c_items, cf) = read_stream_with_frontier(&self.db_path, &ccap.stream_id);
                if rec.index == 0 {
                    contacts_frontier = cf;
                }
                apply_contacts_role_items(&c_items, &mut p_contacts, &mut intro_statuses);
                materialize_contacts_snippets_sync(
                    &self.db_path,
                    &ccap.stream_id,
                    &pkeys.root_id_bytes,
                    &pkeys.root_address,
                    &c_items,
                );
            }
            personas_order.push(pkeys.root_address.clone());
            personas_keys.insert(pkeys.root_address.clone(), pkeys.clone());
            persona_records.insert(pkeys.root_address.clone(), rec.clone());
            persona_profiles.insert(pkeys.root_address.clone(), pub_ident);
            persona_role_caps.insert(pkeys.root_address.clone(), proles);
            persona_contacts.insert(pkeys.root_address.clone(), p_contacts);
            if was_fresh_seed {
                persona_writes.push(build_vault_persona_item(&rec, 0));
            }
            drawer.personas[idx] = rec;
        }
        drawer.sync_legacy_fields_from_active();
        if drawer_dirty {
            let _ = save_drawer_state(&self.host, &self.db_path, &drawer);
        }

        let active_root = if personas_keys.contains_key(&drawer.active_root_address) {
            drawer.active_root_address.clone()
        } else {
            anchor_rec_now.root_address.clone()
        };
        let new_keys = personas_keys
            .get(&active_root)
            .cloned()
            .unwrap_or(anchor_keys_initial.clone());
        let pub_ident = persona_profiles
            .get(&active_root)
            .cloned()
            .unwrap_or_else(|| PublicIdentity {
                address: new_keys.root_address.clone(),
                display_name: clean_dev_name.clone(),
                handle: "@subverse".to_string(),
                initials: "🙂".to_string(),
                bio: String::new(),
                avatar_bytes: None,
            });
        let role_caps = persona_role_caps
            .get(&active_root)
            .cloned()
            .unwrap_or_else(|| anchor_roles.clone());
        let contacts = persona_contacts
            .get(&active_root)
            .cloned()
            .unwrap_or_default();

        let media_index_pipe = role_caps.get("media").and_then(|mc| {
            block_on_tokio(
                kcats_p2p::stream_open(peer_assoc.clone(), mc.to_open_opts()).into_future(),
            )
            .ok()
        });
        let (mut new_env, new_subverse_ns, new_repl_ns, new_extra_ns, prev_extras_len) = {
            let g = self.inner.lock().unwrap();
            let (mut e, ns, rns, ens) = install_subverse_module(
                g.env.clone(),
                &peer_assoc,
                &new_keys,
                &role_caps,
                g.subverse_module_ns.as_deref(),
                g.subverse_repl_ns.as_deref(),
                &g.extra_module_ns,
                &g.extra_modules,
            );
            e.dictionary.type_oracle = Some(g.schema_registry.clone());
            (e, ns, rns, ens, g.extra_modules.len())
        };
        let _ = prev_extras_len;
        let new_notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
        let new_weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);

        let sibling_slots: Vec<String> = anchor_keys_initial
            .base_known_device_slots
            .iter()
            .filter(|s| s.as_str() != anchor_keys_initial.base_device_slot_hex.as_str())
            .cloned()
            .collect();

        let mut writes = Vec::new();
        let self_arc_opt = {
            let mut k_guard = self.keys.write().unwrap();
            *k_guard = new_keys.clone();
            drop(k_guard);

            let mut g = self.inner.lock().unwrap();
            let prev_stack = stack_to_vec(&g.env);
            new_env.dictionary.type_oracle = Some(g.schema_registry.clone());
            g.env = new_env;
            g.subverse_module_ns = new_subverse_ns;
            g.subverse_repl_ns = new_repl_ns;
            g.extra_module_ns = new_extra_ns;
            set_stack_from_vec(&mut g.env, prev_stack);
            g.notify_dict = new_notify_dict;
            g.weave_dict = new_weave_dict;
            g.drawer_state = Some(drawer);
            g.personas_order = personas_order;
            g.personas_keys = personas_keys;
            g.persona_records = persona_records;
            g.persona_profiles = persona_profiles;
            g.persona_role_caps = persona_role_caps;
            g.persona_contacts = persona_contacts;
            g.active_root_address = active_root;
            g.intro_statuses.extend(intro_statuses);
            g.recorded_vault_roles.extend(recorded_vault_roles);
            g.vault_devices.extend(vault_devices);
            g.public_identity = pub_ident;
            g.role_caps = role_caps;
            g.contacts = contacts;
            g.media_index_pipe = media_index_pipe;
            g.onboarding = if drawer_in.profile_completed {
                OnboardingInternalStage::Ready
            } else {
                OnboardingInternalStage::AwaitingProfile {
                    root_address: anchor_rec_now.root_address.clone(),
                }
            };
            for pi in persona_writes {
                queue_role_write(&anchor_keys_initial, &mut g, "personas", pi, &mut writes);
            }
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };
        if !writes.is_empty() {
            flush_pending_writes_sync(&peer_assoc, writes);
        }

        if let Some(node_arc) = self_arc_opt {
            spawn_system_stream_watchers(
                &node_arc,
                root_frontier,
                vault_frontier,
                0,
                contacts_frontier,
                0,
            );
            for slot in sibling_slots {
                attach_sibling_device_slot(&node_arc, &slot);
            }
        }
    }

    pub(crate) fn finalize_pending_seed_backup(
        &self,
        master_seed: Zeroizing<[u8; 32]>,
        depth: u32,
    ) -> EvalOutcome {
        let drawer = match provision_drawer_from_master_seed(&*master_seed, None, false) {
            Ok(dr) => dr,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        drop(master_seed);

        if let Err(msg) = save_drawer_state(&self.host, &self.db_path, &drawer) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.activate_provisioned_drawer(&drawer, true, false);
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn new_headless(cfg: HeadlessNodeConfig, host: Arc<dyn PlatformHost>) -> Arc<Self> {
        Self::init_internal_with_opts(
            cfg.cache_path,
            cfg.schemas_path,
            cfg.db_path,
            cfg.device_name,
            host,
            InitMode::HeadlessClean,
            cfg.listen_addrs,
            cfg.relays,
            Some(cfg.mdns),
            cfg.use_default_relay,
            cfg.relay_server,
        )
    }

    pub fn register_module(
        &self,
        module_src: &str,
        axioms: &[(&'static str, &'static Builtin)],
    ) -> Result<(), String> {
        let mut guard = self.inner.lock().unwrap();
        let ns = guard
            .env
            .register_module_with_axioms(module_src, axioms)
            .map_err(|e| format!("register_module failed: {e:?}"))?;
        guard.extra_module_ns.push(ns);
        guard
            .extra_modules
            .push((module_src.to_string(), axioms.to_vec()));
        Ok(())
    }

    pub fn stack_items_edn(&self) -> Vec<String> {
        let guard = self.inner.lock().unwrap();
        stack_to_vec(&guard.env)
            .into_iter()
            .map(|it| it.emit())
            .collect()
    }

    pub fn handle_is_weave(&self, handle_id: &str) -> Option<Option<String>> {
        let guard = self.inner.lock().unwrap();
        let item = guard.handles.get(handle_id)?;
        let spec = extract_assoc_entries(item)?;
        let is_weave_type = spec
            .get("type")
            .and_then(item_as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("Weave"));
        if !is_weave_type {
            return None;
        }
        let raw_prog = spec
            .get("program")
            .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))?;
        let title = spec
            .get("title")
            .or_else(|| spec.get("name"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())?;
        let wid = spec
            .get("weave_id")
            .or_else(|| spec.get("id"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("weave_{}", slugify_weave_id(&title)));
        let prog_src = Some(raw_prog.emit());
        if guard.weaves.contains_key(&wid) {
            return Some(Some(wid));
        }
        if let Some((running_id, _)) = guard
            .weaves
            .iter()
            .find(|(_, w)| w.summary.title == title && w.program_source == prog_src)
        {
            return Some(Some(running_id.clone()));
        }
        Some(None)
    }

    pub fn handle_has_blob(&self, handle_id: &str) -> bool {
        let item_opt = self.inner.lock().unwrap().handles.get(handle_id).cloned();
        let Some(item) = item_opt else {
            return false;
        };
        if let Some(e) = extract_assoc_entries(&item) {
            if e.contains_key("merkle_root") || e.contains_key("merkle-root") {
                return true;
            }
            if let Some(b) = e.get("blob").and_then(extract_assoc_entries) {
                if b.contains_key("merkle_root") || b.contains_key("merkle-root") {
                    return true;
                }
            }
        }
        resolve_blob_ref_item_for_open(&self.db_path, &item).is_ok()
    }

    pub fn run_weave_from_handle(&self, handle_id: &str) -> Result<String, String> {
        if let Some(Some(running_id)) = self.handle_is_weave(handle_id) {
            return Ok(running_id);
        }
        let keys = self.keys_snapshot();
        let (spec_item, peer_assoc, weave_dict, anchor_keys_opt) = {
            let guard = self.inner.lock().unwrap();
            let item = guard
                .handles
                .get(handle_id)
                .cloned()
                .ok_or_else(|| format!("Unknown handle \"{handle_id}\""))?;
            (
                item,
                guard.peer_assoc.clone(),
                guard.weave_dict.clone(),
                resolve_anchor_keys(&guard, &keys),
            )
        };
        let mut new_labels = HashMap::new();
        let (mut instance, display_rx) = launch_custom_weave_instance(
            &self.db_path,
            &peer_assoc,
            &weave_dict,
            &mut new_labels,
            &spec_item,
            keys.provisioned.then_some(keys.root_address.as_str()),
            anchor_keys_opt.as_ref(),
        )?;
        let keys = self.keys_snapshot();
        let weave_id = instance.summary.weave_id.clone();
        let launched_role_output = instance.role_output.clone();
        let mut writes = Vec::new();
        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            ensure_role_output_registered_locked(
                &keys,
                &mut guard,
                launched_role_output.as_deref(),
                &mut writes,
            );
            guard.handoff_labels.extend(new_labels);
            if instance.explicit_notify_policy.is_none() {
                instance.explicit_notify_policy =
                    guard.persisted_weave_policies.get(&weave_id).cloned();
            }
            sync_weave_notify_summary(&mut instance, &guard.category_defaults);
            if let Some(ah) = guard.watched_local_inputs.remove(&weave_id) {
                ah.abort();
            }
            if let Some(mut prev) = guard.weaves.insert(weave_id.clone(), instance) {
                for (_, ah) in prev.watched_inputs.drain() {
                    ah.abort();
                }
                if let Some(Item::Task(old_t)) = prev.task_handle.take() {
                    old_t.halt();
                }
            }
            if !guard.weave_order.contains(&weave_id) {
                guard.weave_order.push(weave_id.clone());
            }
            queue_weave_persist(&keys, &mut guard, &weave_id, &mut writes);
            guard.self_ref.clone()
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(weak_node) = self_weak.as_ref().and_then(Weak::upgrade) {
            spawn_weave_display_pump(Arc::downgrade(&weak_node), weave_id.clone(), display_rx);
            spawn_weave_local_input_pumps(&weak_node);
        } else if let Some(node_arc) = NODE_REGISTRY
            .read()
            .unwrap()
            .get(&canonical_db_key(&self.db_path))
            .and_then(Weak::upgrade)
        {
            spawn_weave_display_pump(Arc::downgrade(&node_arc), weave_id.clone(), display_rx);
            spawn_weave_local_input_pumps(&node_arc);
        }
        self.host.on_event(NodeEvent::WeaveUpdated {
            weave_id: weave_id.clone(),
        });
        Ok(weave_id)
    }

    pub fn open_handle_external(&self, handle_id: &str) -> Result<String, String> {
        let (target, peer_assoc) = {
            let guard = self.inner.lock().unwrap();
            let item = guard
                .handles
                .get(handle_id)
                .cloned()
                .ok_or_else(|| format!("Unknown handle \"{handle_id}\""))?;
            (item, guard.peer_assoc.clone())
        };
        let blob_ref_item = resolve_blob_ref_item_for_open(&self.db_path, &target)?;
        let file_item = block_on_tokio(kcats_db::with_scoped_db_path(
            self.db_path.clone(),
            kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
        ))
        .map_err(|e| format!("book-open failed: {e:?}"))?;
        let path_str = item_as_str(&file_item)
            .ok_or_else(|| "blob-file did not return a filesystem path string".to_string())?;
        spawn_os_external_viewer(&path_str);
        Ok(path_str)
    }

    pub(crate) fn run_weave_lifecycle_op<F>(&self, f: F) -> EvalOutcome
    where
        F: FnOnce(
            &NodeKeys,
            &mut SessionInner,
            &mut Vec<(StreamWriteCap, Vec<Item>)>,
            &mut Vec<(String, flume::Receiver<Item>)>,
            &mut Vec<(String, StreamReadCap, u64)>,
            &mut Vec<String>,
            &mut bool,
            &mut Vec<PendingCustomWeaveLaunch>,
        ) -> Result<String, String>,
    {
        let keys = self.keys_snapshot();
        let (
            mut res,
            depth,
            peer_assoc,
            self_weak,
            mut writes,
            mut display_pumps,
            new_watchers,
            mut touched_weaves,
            prefs_bytes,
            deferred_launches,
        ) = {
            let mut guard = self.inner.lock().unwrap();
            let mut writes = Vec::new();
            let mut display_pumps = Vec::new();
            let mut new_watchers = Vec::new();
            let mut touched_weaves = Vec::new();
            let mut prefs_dirty = false;
            let mut deferred_launches = Vec::new();
            let res = f(
                &keys,
                &mut guard,
                &mut writes,
                &mut display_pumps,
                &mut new_watchers,
                &mut touched_weaves,
                &mut prefs_dirty,
                &mut deferred_launches,
            );
            let prefs_bytes = if prefs_dirty {
                serialize_notify_prefs_bytes(&guard)
            } else {
                None
            };
            let depth = guard.env.stack.len() as u32;
            let peer_assoc = guard.peer_assoc.clone();
            let self_weak = guard.self_ref.clone();
            (
                res,
                depth,
                peer_assoc,
                self_weak,
                writes,
                display_pumps,
                new_watchers,
                touched_weaves,
                prefs_bytes,
                deferred_launches,
            )
        };
        if res.is_ok() && !deferred_launches.is_empty() {
            let mut launched_ok = Vec::new();
            for pending in deferred_launches {
                match execute_pending_custom_weave_launch_sync(&self.db_path, pending) {
                    Ok(l) => launched_ok.push(l),
                    Err(e) => {
                        res = Err(e);
                        break;
                    }
                }
            }
            if res.is_ok() && !launched_ok.is_empty() {
                let mut guard = self.inner.lock().unwrap();
                for l in launched_ok {
                    let _ = commit_launched_custom_weave_locked(
                        &keys,
                        &mut guard,
                        l,
                        &mut writes,
                        &mut display_pumps,
                        &mut touched_weaves,
                    );
                }
            }
        }
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(bytes) = prefs_bytes {
            let _ = self.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            for (pwid, rx) in display_pumps {
                spawn_weave_display_pump(Arc::downgrade(&node_arc), pwid, rx);
            }
            spawn_weave_input_watchers(&node_arc, new_watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_unwatched_contact_profiles(&node_arc);
        }
        for wid in touched_weaves {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        match res {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(err) => EvalOutcome {
                ok: false,
                error_message: Some(err),
                stack_depth: depth,
            },
        }
    }
}

impl Drop for SubverseNode {
    fn drop(&mut self) {
        self.os_pim_hub.shutdown(&self.host);
        let key = canonical_db_key(&self.db_path);
        if let Ok(mut reg) = NODE_REGISTRY.write() {
            if reg.get(&key).is_some_and(|w| w.strong_count() == 0) {
                reg.remove(&key);
            }
        }
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut sk) = guard.qr_session.secret_k.take() {
                sk.zeroize();
            }
            guard.pair_session.abort_and_zeroize();
            for (_sid, ah) in std::mem::take(&mut guard.watched_public_profiles) {
                ah.abort();
            }
            for (_sid, ah) in std::mem::take(&mut guard.watched_system_streams) {
                ah.abort();
            }
            for (_wid, ah) in std::mem::take(&mut guard.watched_local_inputs) {
                ah.abort();
            }
            for ah in std::mem::take(&mut guard.node_actor_aborts) {
                ah.abort();
            }
            for (_name, j_item) in std::mem::take(&mut guard.jobs) {
                if let Item::Task(t) = j_item {
                    t.halt();
                }
            }
            for w in guard.weaves.values_mut() {
                for (_sid, ah) in std::mem::take(&mut w.watched_inputs) {
                    ah.abort();
                }
                let _ = w.dyn_ctl.abort_all_tasks();
                if let Some(Item::Task(t)) = w.task_handle.take() {
                    t.halt();
                }
            }
            guard.dynamic_stream_refs.clear();
            let peer_assoc = guard.peer_assoc.clone();
            TOKIO_RT.spawn(async move {
                let _ = kcats_p2p::peer_stop(peer_assoc).into_future().await;
            });
        }
    }
}


impl SubverseNode {
    pub(crate) fn personas_internal(&self) -> Vec<PersonaInfo> {
        let guard = self.inner.lock().unwrap();
        guard
            .personas_order
            .iter()
            .filter_map(|r| persona_info_for_root_locked(&guard, r))
            .collect()
    }

    pub(crate) fn active_persona_internal(&self) -> PersonaInfo {
        let guard = self.inner.lock().unwrap();
        persona_info_for_root_locked(&guard, &guard.active_root_address).unwrap_or_else(|| PersonaInfo {
            index: 0,
            root_address: guard.active_root_address.clone(),
            display_name: if guard.public_identity.display_name.trim().is_empty() {
                "Primary".to_string()
            } else {
                guard.public_identity.display_name.clone()
            },
            avatar_glyph: "🙂".to_string(),
            is_anonymous: false,
            is_active: true,
            root_published: true,
        })
    }

    pub(crate) fn ensure_persona_root_published(&self, persona_root: &str) -> Result<(), String> {
        let (pkeys, rec, disp_name, peer_assoc) = {
            let guard = self.inner.lock().unwrap();
            let Some(pk) = guard.personas_keys.get(persona_root).cloned() else {
                return Err(format!("Unknown persona: \"{persona_root}\""));
            };
            if !pk.provisioned {
                return Ok(());
            }
            let rec = guard.persona_records.get(persona_root).cloned();
            let dn = guard
                .persona_profiles
                .get(persona_root)
                .map(|p| p.display_name.clone())
                .or_else(|| rec.as_ref().map(|r| r.label.clone()))
                .unwrap_or_default();
            (pk, rec, dn, guard.peer_assoc.clone())
        };
        let tree_sz = stream_tree_size_in_store(&self.db_path, &pkeys.root_address);
        if pkeys.root_published && rec.as_ref().is_none_or(|r| r.root_published) && tree_sz > 0 {
            return Ok(());
        }
        let bundle_item = serialize::parse(pkeys.deleg_bundle_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "Corrupt delegation bundle for persona.".to_string())?;
        let writer_root = pkeys.root_address.clone();
        let db_path_ref = &self.db_path;
        let root_create_res = block_on_tokio(kcats_p2p::with_scoped_writer_root(
            Some(writer_root),
            async move {
                let root_res = kcats_p2p::root_create(peer_assoc.clone(), bundle_item)
                    .into_future()
                    .await
                    .map_err(|e| format!("Failed opening persona root stream: {e:?}"))?;
                let Item::StreamIn(root_stream) = root_res else {
                    return Err("root_create did not return a writable stream.".to_string());
                };
                grant_stream_to_persona(db_path_ref, &pkeys.root_address, &pkeys.root_address);
                if stream_tree_size_in_store(db_path_ref, &pkeys.root_address) == 0 {
                    if !pkeys.is_anonymous {
                        let clean_dn = if disp_name.trim().is_empty() {
                            format!("Persona #{}", pkeys.persona_index)
                        } else {
                            disp_name.trim().to_string()
                        };
                        let ident_item: Item = assoc::Association::derive_iter([
                            (fit!("type"), fit!("SubverseIdentity")),
                            (fit!("id"), format!("subverse_{}", pkeys.root_address).fit()),
                            (fit!("name"), clean_dn.clone().fit()),
                            (fit!("display_name"), clean_dn.fit()),
                            (fit!("address"), pkeys.root_address.clone().fit()),
                            (fit!("status"), fit!("active")),
                            (fit!("updated_at_ms"), Item::Int(0)),
                            (
                                fit!("public_profile_stream"),
                                pkeys.root_address.clone().fit(),
                            ),
                        ])
                        .fit();
                        let _ = root_stream.put(ident_item).into_future().await;
                    }
                    // Anonymous personas publish ONLY their `dh-key` assignment (no `SubverseIdentity`,
                    // display name, or OS device name).
                    let dh_pub_item: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("kem-key")),
                        (fit!("public"), pkeys.dh_public.clone().fit()),
                        (fit!("label"), fit!("kem-ml-kem-1024-p384")),
                    ])
                    .fit();
                    kcats_p2p::root_assign(Item::StreamIn(root_stream), dh_pub_item)
                        .into_future()
                        .await
                        .map_err(|e| format!("Failed assigning dh-key to persona root: {e:?}"))?;
                }
                Ok::<(), String>(())
            },
        ));
        root_create_res?;

        let (peer_assoc_out, writes_out, drawer_snap, updated_active_keys) = {
            let mut guard = self.inner.lock().unwrap();
            let mut updated_rec_opt = None;
            if let Some(pk) = guard.personas_keys.get_mut(persona_root) {
                pk.root_published = true;
            }
            if let Some(pr) = guard.persona_records.get_mut(persona_root) {
                pr.root_published = true;
                updated_rec_opt = Some(pr.clone());
            }
            if let Some(ref mut dr) = guard.drawer_state {
                if let Some(dp) = dr.personas.iter_mut().find(|p| p.root_address == persona_root) {
                    dp.root_published = true;
                }
                dr.sync_legacy_fields_from_active();
            }
            let active_keys_if_self = if guard.active_root_address == persona_root {
                guard.personas_keys.get(persona_root).cloned()
            } else {
                None
            };
            let mut writes = Vec::new();
            let anchor_keys = guard
                .personas_order
                .first()
                .and_then(|r| guard.personas_keys.get(r).cloned());
            if let (Some(ak), Some(ur)) = (anchor_keys, updated_rec_opt) {
                queue_role_write(
                    &ak,
                    &mut guard,
                    "personas",
                    build_vault_persona_item(&ur, now_epoch_ms()),
                    &mut writes,
                );
            }
            (
                guard.peer_assoc.clone(),
                writes,
                guard.drawer_state.clone(),
                active_keys_if_self,
            )
        };
        if let Some(nk) = updated_active_keys {
            *self.keys.write().unwrap() = nk;
        }
        if let Some(ref dr) = drawer_snap {
            let _ = save_drawer_state(&self.host, &self.db_path, dr);
        }
        if !writes_out.is_empty() {
            flush_pending_writes_sync(&peer_assoc_out, writes_out);
        }
        Ok(())
    }

    pub(crate) fn switch_active_persona_internal(&self, target_query: &str) -> Result<PersonaInfo, String> {
        let (
            target_root,
            target_keys,
            target_roles,
            peer_assoc,
            base_env,
            sub_ns,
            repl_ns,
            ext_ns,
            ext_mods,
            schema_reg,
        ) = {
            let mut guard = self.inner.lock().unwrap();
            let target_root = resolve_persona_root_by_query_locked(&guard, target_query)?;
            if guard.active_root_address == target_root {
                if let Some(info) = persona_info_for_root_locked(&guard, &target_root) {
                    return Ok(info);
                }
            }
            // Save outgoing active persona contacts/profile before swapping.
            let prev_root = guard.active_root_address.clone();
            if !prev_root.is_empty() {
                let prev_contacts = guard.contacts.clone();
                let prev_profile = guard.public_identity.clone();
                guard.persona_contacts.insert(prev_root.clone(), prev_contacts);
                guard.persona_profiles.insert(prev_root, prev_profile);
            }
            let Some(tk) = guard.personas_keys.get(&target_root).cloned() else {
                return Err(format!("Missing key material for persona {target_root}."));
            };
            let tr = guard
                .persona_role_caps
                .get(&target_root)
                .cloned()
                .unwrap_or_default();
            (
                target_root,
                tk,
                tr,
                guard.peer_assoc.clone(),
                guard.env.clone(),
                guard.subverse_module_ns.clone(),
                guard.subverse_repl_ns.clone(),
                guard.extra_module_ns.clone(),
                guard.extra_modules.clone(),
                guard.schema_registry.clone(),
            )
        };

        let (mut new_env, new_subverse_ns, new_repl_ns, new_extra_ns) = install_subverse_module(
            base_env,
            &peer_assoc,
            &target_keys,
            &target_roles,
            sub_ns.as_deref(),
            repl_ns.as_deref(),
            &ext_ns,
            &ext_mods,
        );
        new_env.dictionary.type_oracle = Some(schema_reg);
        let new_notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
        let new_weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);
        let new_media_pipe = target_roles.get("media").and_then(|mc| {
            block_on_tokio(kcats_p2p::stream_open(peer_assoc.clone(), mc.to_open_opts()).into_future())
                .ok()
        });

        let (info, drawer_to_save, stack_depth) = {
            let mut k_guard = self.keys.write().unwrap();
            *k_guard = target_keys;
            drop(k_guard);

            let mut guard = self.inner.lock().unwrap();
            // Keep the Single Global Stack intact across Acting-As persona switches.
            let prev_stack = stack_to_vec(&guard.env);
            let stack_depth = prev_stack.len() as u32;
            guard.env = new_env;
            guard.subverse_module_ns = new_subverse_ns;
            guard.subverse_repl_ns = new_repl_ns;
            guard.extra_module_ns = new_extra_ns;
            set_stack_from_vec(&mut guard.env, prev_stack);
            guard.notify_dict = new_notify_dict;
            guard.weave_dict = new_weave_dict;
            guard.active_root_address = target_root.clone();
            guard.role_caps = target_roles;
            guard.media_index_pipe = new_media_pipe;
            guard.contacts = guard
                .persona_contacts
                .get(&target_root)
                .cloned()
                .unwrap_or_default();
            if let Some(prof) = guard.persona_profiles.get(&target_root).cloned() {
                guard.public_identity = prof;
            }
            if let Some(ref mut dr) = guard.drawer_state {
                dr.active_root_address = target_root.clone();
                dr.sync_legacy_fields_from_active();
            }
            let info = persona_info_for_root_locked(&guard, &target_root)
                .ok_or_else(|| "Persona disappeared during switch.".to_string())?;
            (info, guard.drawer_state.clone(), stack_depth)
        };

        if let Some(ref dr) = drawer_to_save {
            let _ = save_drawer_state(&self.host, &self.db_path, dr);
        }
        self.host.on_event(NodeEvent::StackChanged { depth: stack_depth });
        self.host.on_event(NodeEvent::OnboardingChanged);
        Ok(info)
    }

    pub fn set_active_persona(&self, root_or_label: String) -> Result<PersonaInfo, String> {
        self.switch_active_persona_internal(&root_or_label)
    }

    pub(crate) fn weave_persona_status_internal(&self, weave_id: String) -> Option<WeavePersonaStatus> {
        let guard = self.inner.lock().unwrap();
        let wid = lookup_weave_id_flexible(&guard.weaves, &weave_id)?;
        build_weave_persona_status_locked(&guard, &wid)
    }

    pub fn select_weave_and_act_as(&self, weave_id: String) -> Result<WeavePersonaStatus, String> {
        let (wid, owner_root_opt) = {
            let mut guard = self.inner.lock().unwrap();
            let wid = lookup_weave_id_flexible(&guard.weaves, &weave_id)
                .ok_or_else(|| format!("Unknown weave: \"{weave_id}\""))?;
            guard.active_foreground_weave = Some(wid.clone());
            let owner = guard.weaves.get(&wid).and_then(|w| w.owner_root.clone());
            (wid, owner)
        };
        if let Some(owner_root) = owner_root_opt {
            let cur_active = self.inner.lock().unwrap().active_root_address.clone();
            if cur_active != owner_root {
                let _ = self.switch_active_persona_internal(&owner_root);
            }
        }
        let guard = self.inner.lock().unwrap();
        build_weave_persona_status_locked(&guard, &wid)
            .ok_or_else(|| format!("Unknown weave: \"{wid}\""))
    }

    pub fn create_named_persona(
        &self,
        label: String,
        avatar_glyph: Option<String>,
    ) -> Result<PersonaInfo, String> {
        let clean_label = label.trim().to_string();
        if clean_label.is_empty() {
            return Err("Persona label cannot be empty.".to_string());
        }
        let glyph = avatar_glyph
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty())
            .unwrap_or_else(|| "🙂".to_string());

        let (rec, new_pkeys, new_roles, anchor_keys, drawer_snap, peer_assoc, writes, self_weak) = {
            let mut guard = self.inner.lock().unwrap();
            let mut drawer = guard
                .drawer_state
                .clone()
                .ok_or_else(|| "Complete identity setup before creating additional personas.".to_string())?;
            if drawer.personas.is_empty() {
                drawer.personas = drawer.normalized_personas();
            }
            let anchor_rec = drawer.personas[0].clone();
            let anchor_keys = guard
                .personas_keys
                .get(&anchor_rec.root_address)
                .cloned()
                .ok_or_else(|| "Missing anchor persona keys.".to_string())?;
            let index = drawer
                .next_persona_index
                .max(drawer.personas.iter().map(|p| p.index.saturating_add(1)).max().unwrap_or(1));
            drawer.next_persona_index = index.saturating_add(1);
            let rec = mint_isolated_persona_record(
                &drawer.cold_recovery_dh_pk,
                index,
                false,
                clean_label.clone(),
                glyph,
            )?;
            drawer.personas.push(rec.clone());
            drawer.active_root_address = rec.root_address.clone();
            drawer.sync_legacy_fields_from_active();
            guard.drawer_state = Some(drawer.clone());

            let pkeys = NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec, &rec, false);
            let (proles, _) = register_persona_role_caps_for_record(&self.db_path, &pkeys, None, None);
            let prof = default_public_identity_for_record(&rec, &clean_label);

            guard.personas_order.push(rec.root_address.clone());
            guard.personas_keys.insert(rec.root_address.clone(), pkeys.clone());
            guard.persona_records.insert(rec.root_address.clone(), rec.clone());
            guard.persona_role_caps.insert(rec.root_address.clone(), proles.clone());
            guard.persona_contacts.entry(rec.root_address.clone()).or_default();
            guard.persona_profiles.insert(rec.root_address.clone(), prof);

            let mut writes = Vec::new();
            let shared_st = kcats_db::open_shared_store(&self.db_path).ok();
            let st_guard = shared_st.as_ref().map(|s| kcats_db::lock_shared_store(s));
            let vp_item = build_vault_persona_item_for_siblings(
                &rec,
                &guard.vault_devices,
                &anchor_keys.base_device_slot_hex,
                st_guard.as_deref(),
                &anchor_keys.root_id_bytes,
                now_epoch_ms(),
            );
            drop(st_guard);
            queue_role_write(
                &anchor_keys,
                &mut guard,
                "personas",
                vp_item,
                &mut writes,
            );
            (
                rec,
                pkeys,
                proles,
                anchor_keys,
                drawer,
                guard.peer_assoc.clone(),
                writes,
                guard.self_ref.clone(),
            )
        };
        let _ = save_drawer_state(&self.host, &self.db_path, &drawer_snap);
        if !writes.is_empty() {
            flush_pending_writes_sync(&peer_assoc, writes);
        }
        let _ = anchor_keys;
        self.ensure_persona_root_published(&rec.root_address)?;
        let info = self.switch_active_persona_internal(&rec.root_address)?;
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            if let Some(ccap) = new_roles.get("contacts").cloned() {
                spawn_role_stream_watcher(
                    &node_arc,
                    "contacts",
                    ccap.to_read_cap(),
                    0,
                    false,
                    Some(new_pkeys.root_address.clone()),
                );
            }
            if let Some(mcap) = new_roles.get("media").cloned() {
                spawn_role_stream_watcher(
                    &node_arc,
                    "media",
                    mcap.to_read_cap(),
                    0,
                    false,
                    Some(new_pkeys.root_address.clone()),
                );
            }
        }
        Ok(info)
    }

    pub fn create_anonymous_persona(&self, label_hint: Option<String>) -> Result<PersonaInfo, String> {
        let (rec, new_pkeys, new_roles, drawer_snap, peer_assoc, writes, self_weak) = {
            let mut guard = self.inner.lock().unwrap();
            let mut drawer = guard
                .drawer_state
                .clone()
                .ok_or_else(|| "Complete identity setup before minting anonymous personas.".to_string())?;
            if drawer.personas.is_empty() {
                drawer.personas = drawer.normalized_personas();
            }
            let anchor_rec = drawer.personas[0].clone();
            let anchor_keys = guard
                .personas_keys
                .get(&anchor_rec.root_address)
                .cloned()
                .ok_or_else(|| "Missing anchor persona keys.".to_string())?;
            let index = drawer
                .next_persona_index
                .max(drawer.personas.iter().map(|p| p.index.saturating_add(1)).max().unwrap_or(1));
            drawer.next_persona_index = index.saturating_add(1);
            let clean_label = label_hint
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Anon #{index}"));
            let rec = mint_isolated_persona_record(
                &drawer.cold_recovery_dh_pk,
                index,
                true,
                clean_label,
                "🕶️".to_string(),
            )?;
            drawer.personas.push(rec.clone());
            drawer.active_root_address = rec.root_address.clone();
            drawer.sync_legacy_fields_from_active();
            guard.drawer_state = Some(drawer.clone());

            let pkeys = NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec, &rec, false);
            let (proles, _) = register_persona_role_caps_for_record(&self.db_path, &pkeys, None, None);
            let prof = default_public_identity_for_record(&rec, "Anonymous");

            guard.personas_order.push(rec.root_address.clone());
            guard.personas_keys.insert(rec.root_address.clone(), pkeys.clone());
            guard.persona_records.insert(rec.root_address.clone(), rec.clone());
            guard.persona_role_caps.insert(rec.root_address.clone(), proles.clone());
            guard.persona_contacts.entry(rec.root_address.clone()).or_default();
            guard.persona_profiles.insert(rec.root_address.clone(), prof);

            let mut writes = Vec::new();
            let shared_st = kcats_db::open_shared_store(&self.db_path).ok();
            let st_guard = shared_st.as_ref().map(|s| kcats_db::lock_shared_store(s));
            let vp_item = build_vault_persona_item_for_siblings(
                &rec,
                &guard.vault_devices,
                &anchor_keys.base_device_slot_hex,
                st_guard.as_deref(),
                &anchor_keys.root_id_bytes,
                now_epoch_ms(),
            );
            drop(st_guard);
            queue_role_write(
                &anchor_keys,
                &mut guard,
                "personas",
                vp_item,
                &mut writes,
            );
            (
                rec,
                pkeys,
                proles,
                drawer,
                guard.peer_assoc.clone(),
                writes,
                guard.self_ref.clone(),
            )
        };
        let _ = save_drawer_state(&self.host, &self.db_path, &drawer_snap);
        if !writes.is_empty() {
            flush_pending_writes_sync(&peer_assoc, writes);
        }
        // IMPORTANT: Anonymous personas remain strictly lazy (`root_published = false`) until
        // their first external publish, introduction, or room join!
        let info = self.switch_active_persona_internal(&rec.root_address)?;
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            if let Some(ccap) = new_roles.get("contacts").cloned() {
                spawn_role_stream_watcher(
                    &node_arc,
                    "contacts",
                    ccap.to_read_cap(),
                    0,
                    false,
                    Some(new_pkeys.root_address.clone()),
                );
            }
            if let Some(mcap) = new_roles.get("media").cloned() {
                spawn_role_stream_watcher(
                    &node_arc,
                    "media",
                    mcap.to_read_cap(),
                    0,
                    false,
                    Some(new_pkeys.root_address.clone()),
                );
            }
        }
        Ok(info)
    }

    pub fn start_fresh_anon_chat(&self, existing_peer_weave_id: String) -> Result<String, String> {
        let (peer_root, peer_title, peer_dh, peer_slots) = {
            let guard = self.inner.lock().unwrap();
            let wid = lookup_weave_id_flexible(&guard.weaves, &existing_peer_weave_id)
                .ok_or_else(|| format!("Unknown peer weave: \"{existing_peer_weave_id}\""))?;
            let w = guard.weaves.get(&wid).unwrap();
            if w.kind != WeaveKind::Peer {
                return Err("Fresh anonymous chat can only start from a 1:1 peer weave.".to_string());
            }
            let pr = w
                .peer_root
                .clone()
                .ok_or_else(|| "Peer weave is missing remote root address.".to_string())?;
            let pdh = w
                .peer_dh_pub
                .clone()
                .ok_or_else(|| "Peer weave is missing remote DH public key.".to_string())?;
            let slots = guard
                .persona_contacts
                .values()
                .find_map(|m| m.get(&pr))
                .or_else(|| guard.contacts.get(&pr))
                .map(|c| c.known_device_slots.clone())
                .unwrap_or_default();
            (pr, w.summary.title.clone(), pdh, slots)
        };

        let anon = self.create_anonymous_persona(Some(format!("Anon ↔ {peer_title}")))?;
        self.ensure_persona_root_published(&anon.root_address)?;

        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let peer_dh_for_poll = peer_dh.clone();
        let anon_root_for_poll = anon.root_address.clone();
        let (peer_assoc, new_wid, self_weak) = {
            let mut guard = self.inner.lock().unwrap();
            let anon_keys = guard
                .personas_keys
                .get(&anon.root_address)
                .cloned()
                .ok_or_else(|| "Missing newly minted anonymous keys.".to_string())?;
            let wid = commit_trusted_introduction_locked(
                &self.db_path,
                &anon_keys,
                &mut guard,
                &anon_keys.root_address,
                &peer_root,
                &peer_dh,
                &peer_slots,
                &format!("{peer_title} (Anon)"),
                "self",
                IntroPolicy::Off,
                None,
                None,
                None,
                &mut writes,
                &mut watchers,
            );
            guard.active_foreground_weave = Some(wid.clone());
            (guard.peer_assoc.clone(), wid, guard.self_ref.clone())
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_public_profile_watcher(&node_arc, &peer_root);
            node_arc.wake_mesh_worker();
            let node_poll = Arc::clone(&node_arc);
            let pr_poll = peer_root.clone();
            TOKIO_RT.spawn(async move {
                announce_dm_slot_async(
                    &node_poll,
                    Some(anon_root_for_poll),
                    &pr_poll,
                    peer_dh_for_poll,
                )
                .await;
                poll_peer_dm_slots_async(&node_poll).await;
            });
        }
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id: new_wid.clone() });
        Ok(new_wid)
    }

    pub fn link_local_persona_in_weave(
        &self,
        weave_id: String,
        target_persona: String,
    ) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        let (owner_root, target_root, target_dh_sk) = {
            let guard = self.inner.lock().unwrap();
            let Some(wid) = lookup_weave_id_flexible(&guard.weaves, &weave_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Unknown weave: \"{weave_id}\"")),
                    stack_depth: depth,
                };
            };
            if let Err(msg) = ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid) {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
            let target_root = match resolve_persona_root_by_query_locked(&guard, &target_persona) {
                Ok(r) => r,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };
            let owner_root = guard
                .weaves
                .get(&wid)
                .and_then(|w| w.owner_root.clone())
                .unwrap_or_else(|| guard.active_root_address.clone());
            if owner_root == target_root {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Cannot link a persona to itself.".to_string()),
                    stack_depth: depth,
                };
            }
            let Some(tkeys) = guard.personas_keys.get(&target_root) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Missing keys for target persona {target_root}.")),
                    stack_depth: depth,
                };
            };
            (owner_root, target_root, tkeys.dh_secret)
        };

        if let Err(msg) = self.ensure_persona_root_published(&owner_root) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }
        if let Err(msg) = self.ensure_persona_root_published(&target_root) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }
        self.send_identity_link(weave_id, target_root, target_dh_sk.to_vec())
    }

    pub(crate) fn resolve_intro_choice_keys(&self, choice: &IntroIdentityChoice) -> Result<NodeKeys, String> {
        let root = match choice {
            IntroIdentityChoice::Existing { root_address } => {
                let info = self.switch_active_persona_internal(root_address)?;
                info.root_address
            }
            IntroIdentityChoice::FreshAnonymous => {
                let info = self.create_anonymous_persona(None)?;
                info.root_address
            }
            IntroIdentityChoice::NewNamed {
                display_name,
                avatar_glyph,
            } => {
                let glyph_opt = (!avatar_glyph.trim().is_empty()).then(|| avatar_glyph.clone());
                let info = self.create_named_persona(display_name.clone(), glyph_opt)?;
                info.root_address
            }
        };
        self.ensure_persona_root_published(&root)?;
        self.inner
            .lock()
            .unwrap()
            .personas_keys
            .get(&root)
            .cloned()
            .ok_or_else(|| format!("Missing keys for persona {root}."))
    }

    pub fn start_qr_introduction_as(&self, choice: IntroIdentityChoice) -> Result<QrIntroStage, String> {
        let acting_keys = self.resolve_intro_choice_keys(&choice)?;
        Ok(self.start_qr_introduction_with_keys(&acting_keys))
    }

    pub fn submit_scanned_qr_as(
        &self,
        qr_payload: String,
        choice: IntroIdentityChoice,
    ) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        match self.resolve_intro_choice_keys(&choice) {
            Ok(acting_keys) => self.submit_scanned_qr_with_keys(qr_payload, &acting_keys),
            Err(msg) => EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            },
        }
    }

    pub(crate) fn start_qr_introduction_with_keys(&self, keys: &NodeKeys) -> QrIntroStage {
        if !keys.provisioned {
            return QrIntroStage::Failed {
                message: "Complete Getting Started key setup before introducing contacts."
                    .to_string(),
            };
        }
        let secret_k = match seed::os_csprng_32() {
            Ok(sk) => *sk,
            Err(msg) => return QrIntroStage::Failed { message: msg },
        };
        let session_id = hex::encode(&secret_k[..8]);
        let expires_at_ms = now_epoch_ms() + intro::QR_TTL_MS;

        let mesh = self.peer_mesh_status();
        let mut effective_relays = self.inner.lock().unwrap().saved_relays.clone();
        if self.use_default_relay {
            for r in crate::mesh_watchers::configured_default_relay_multiaddrs() {
                if !effective_relays.iter().any(|existing| existing == &r) {
                    effective_relays.push(r);
                }
            }
        }
        let dial_hints =
            select_qr_dial_hints(&mesh.listen_addrs, &mesh.peer_id, &effective_relays);

        let qr_payload = intro::encode_qr_payload(
            &keys.root_id_bytes,
            &keys.dh_public,
            &secret_k,
            &dial_hints,
        );
        let stage = QrIntroStage::WaitingForScan {
            session_id: session_id.clone(),
            qr_payload,
            expires_at_ms,
        };

        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut old_sk) = guard.qr_session.secret_k.take() {
                old_sk.zeroize();
            }
            guard.qr_session = ActiveQrSession {
                session_id: session_id.clone(),
                stage: stage.clone(),
                secret_k: Some(secret_k),
                peer_dh_pub: None,
                dm_out_secret: None,
                dm_in_secret: None,
                peer_address: None,
                peer_display_name: None,
                peer_device_slot: None,
                acting_root: Some(keys.root_address.clone()),
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_qr_presenter_watcher(&node_arc, session_id, secret_k);
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
        stage
    }

    pub(crate) fn submit_scanned_qr_with_keys(&self, qr_payload: String, keys: &NodeKeys) -> EvalOutcome {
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
        let decoded = match intro::decode_qr_payload(&qr_payload) {
            Ok(d) => d,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        if decoded.presenter_root_address == keys.root_address {
            return EvalOutcome {
                ok: false,
                error_message: Some("Cannot scan your own introduction QR code.".to_string()),
                stack_depth: depth,
            };
        }

        let session_id = hex::encode(&decoded.secret_k[..8]);
        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut old_sk) = guard.qr_session.secret_k.take() {
                old_sk.zeroize();
            }
            guard.qr_session = ActiveQrSession {
                session_id: session_id.clone(),
                stage: QrIntroStage::Connecting {
                    session_id: session_id.clone(),
                },
                secret_k: None,
                peer_dh_pub: None,
                dm_out_secret: None,
                dm_in_secret: None,
                peer_address: Some(decoded.presenter_root_address.clone()),
                peer_display_name: None,
                peer_device_slot: None,
                acting_root: Some(keys.root_address.clone()),
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };
        self.host.on_event(NodeEvent::QrIntroChanged);

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_qr_scanner_handshake(&node_arc, session_id, decoded);
        }

        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    fn collect_persona_profile_stream_ids(keys: &NodeKeys) -> Vec<String> {
        let mut sids = vec![keys.root_address.clone()];
        let mut seen: HashSet<String> = HashSet::from([keys.root_address.clone()]);
        for slot in keys
            .known_device_slots
            .iter()
            .map(String::as_str)
            .chain(std::iter::once(keys.device_slot_hex.as_str()))
        {
            if slot.trim().is_empty() {
                continue;
            }
            let psid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, slot);
            let vsid = format!("view:{psid}");
            if seen.insert(vsid.clone()) {
                sids.push(vsid);
            }
            if seen.insert(psid.clone()) {
                sids.push(psid);
            }
        }
        sids
    }

    fn latest_subverse_identity_entries(&self, keys: &NodeKeys) -> Option<BTreeMap<String, Item>> {
        let mut best_ts: i64 = -1;
        let mut best_entries: Option<BTreeMap<String, Item>> = None;
        for sid in Self::collect_persona_profile_stream_ids(keys) {
            let (items, _) = read_stream_with_frontier(&self.db_path, &sid);
            for item in &items {
                let Some(e) = extract_assoc_entries(item) else {
                    continue;
                };
                if e.get("type").and_then(item_as_str).as_deref() != Some("SubverseIdentity") {
                    continue;
                }
                let addr_ok = e
                    .get("address")
                    .and_then(item_as_str)
                    .is_none_or(|a| a == keys.root_address);
                if !addr_ok {
                    continue;
                }
                let ts = parse_subverse_identity_timestamp(&e);
                if ts >= best_ts {
                    best_ts = ts;
                    best_entries = Some(e);
                }
            }
        }
        best_entries
    }

    pub fn active_persona_avatar_stream_id(&self) -> Option<String> {
        let keys = self.keys_snapshot();
        if !keys.provisioned || keys.is_anonymous {
            return None;
        }
        self.latest_subverse_identity_entries(&keys)
            .and_then(|e| e.get("avatar_stream").and_then(item_as_str))
    }

    pub(crate) fn active_persona_profile_draft_internal(&self) -> ParsedProfileDraft {
        let keys = self.keys_snapshot();
        let (pub_ident, shipping) = {
            let g = self.inner.lock().unwrap();
            (g.public_identity.clone(), g.shipping_address.clone())
        };
        if !keys.provisioned || keys.is_anonymous {
            let mut fields = Vec::new();
            ensure_default_blank_profile_rows(&mut fields);
            return ParsedProfileDraft {
                display_name: String::new(),
                bio: String::new(),
                fields,
                private_shipping_address: shipping,
                save_shipping_privately: true,
            };
        }

        let latest = self.latest_subverse_identity_entries(&keys);
        let best_name = latest
            .as_ref()
            .and_then(|e| {
                e.get("display_name")
                    .or_else(|| e.get("name"))
                    .and_then(item_as_str)
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| pub_ident.display_name.clone());
        let best_bio = latest
            .as_ref()
            .map(|e| e.get("bio").and_then(item_as_str).unwrap_or_default())
            .unwrap_or_else(|| pub_ident.bio.clone());

        let mut fields: Vec<ProfileFieldItem> = if let Some(vcf) = latest
            .as_ref()
            .and_then(|e| e.get("vcard").and_then(item_as_str))
            .filter(|s| !s.trim().is_empty())
        {
            let mut parsed = intro::build_profile_draft_from_vcard(&vcf);
            for f in &mut parsed.fields {
                f.publish_public = true;
            }
            parsed.fields
        } else {
            let mut fallback = Vec::new();
            let mut seen_fields: HashSet<(u8, String)> = HashSet::new();
            if let Ok(shared) = kcats_db::open_shared_store(&self.db_path) {
                {
        let store = kcats_db::lock_shared_store(&shared);
                    let ident_id = format!("subverse_{}", keys.root_address);
                    for sid in Self::collect_persona_profile_stream_ids(&keys) {
                        let mut person_ids = Vec::new();
                        if let Ok(mut ps) = store.connection().prepare(
                            "SELECT DISTINCT e.source_id
                             FROM current_edges e
                             WHERE e._stream_id = ?1 AND e.relation = 'identifies_as' AND e.target_id = ?2",
                        ) {
                            if let Ok(rows) = ps.query_map([sid.as_str(), ident_id.as_str()], |r| r.get::<_, String>(0)) {
                                person_ids.extend(rows.flatten());
                            }
                        }
                        for pid in person_ids {
                            if let Ok(mut fs) = store.connection().prepare(
                                "SELECT e.relation, n.type,
                                        COALESCE(json_extract(n.properties, '$.e164'), ''),
                                        COALESCE(json_extract(n.properties, '$.address'), ''),
                                        n.name
                                 FROM current_edges e
                                 JOIN current_nodes n ON n.id = e.target_id AND n._stream_id = e._stream_id
                                 WHERE e._stream_id = ?1 AND e.source_id = ?2
                                 ORDER BY e._row_id ASC",
                            ) {
                                if let Ok(rows) = fs.query_map([sid.as_str(), pid.as_str()], |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                                        r.get::<_, Option<String>>(3)?.unwrap_or_default(),
                                        r.get::<_, String>(4)?,
                                    ))
                                }) {
                                    for (rel, ntype, e164, email_addr, name) in rows.flatten() {
                                        let entry = match (rel.as_str(), ntype.as_str()) {
                                            ("reachable_by", "PhoneNumber") => {
                                                let v = if e164.trim().is_empty() { name } else { e164 };
                                                Some((ProfileFieldKind::Phone, "Phone", v, 1u8))
                                            }
                                            ("reachable_by", "EmailAddress") => {
                                                let v = if email_addr.trim().is_empty() { name } else { email_addr };
                                                Some((ProfileFieldKind::Email, "Email", v, 2u8))
                                            }
                                            ("employed_by", "Organization") => {
                                                Some((ProfileFieldKind::Organization, "Organization", name, 3u8))
                                            }
                                            ("has_address", "PostalAddress") => {
                                                Some((ProfileFieldKind::Address, "Address", name, 4u8))
                                            }
                                            _ => None,
                                        };
                                        if let Some((kind, label, val, tag)) = entry {
                                            let clean_val = val.trim().to_string();
                                            if !clean_val.is_empty() && seen_fields.insert((tag, clean_val.clone())) {
                                                fallback.push(ProfileFieldItem {
                                                    kind,
                                                    label: label.to_string(),
                                                    value: clean_val,
                                                    publish_public: true,
                                                });
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            fallback
        };

        ensure_default_blank_profile_rows(&mut fields);
        ParsedProfileDraft {
            display_name: best_name,
            bio: best_bio,
            fields,
            private_shipping_address: shipping,
            save_shipping_privately: true,
        }
    }

    pub fn apply_active_persona_profile_patch(
        &self,
        patch: PersonaProfilePatch,
    ) -> Result<PublicIdentity, String> {
        let mut keys = self.keys_snapshot();
        if !keys.provisioned {
            return Err("Identity keys have not been provisioned yet.".to_string());
        }
        if keys.is_anonymous {
            return Err(
                "Anonymous personas do not publish a public profile stream; switch to or create a named persona first."
                    .to_string(),
            );
        }

        let existing_draft = self.active_persona_profile_draft();
        let existing_av_sid = self.active_persona_avatar_stream_id();
        let existing_pub = self.public_identity();

        let clean_name = match patch.display_name {
            Some(dn) => {
                let s = dn.trim().to_string();
                if s.is_empty() {
                    return Err("Display Name cannot be empty.".to_string());
                }
                s
            }
            None => {
                let candidate = if !existing_draft.display_name.trim().is_empty() {
                    existing_draft.display_name.trim().to_string()
                } else {
                    existing_pub.display_name.trim().to_string()
                };
                if candidate.is_empty() {
                    return Err("Display Name cannot be empty.".to_string());
                }
                candidate
            }
        };
        let clean_bio = patch
            .bio
            .map(|b| b.trim().to_string())
            .unwrap_or_else(|| existing_draft.bio.trim().to_string());
        let clean_glyph_opt = patch
            .avatar_glyph
            .map(|g| g.trim().to_string())
            .filter(|g| !g.is_empty());
        let public_fields: Vec<ProfileFieldItem> = patch
            .checked_fields
            .unwrap_or(existing_draft.fields)
            .into_iter()
            .filter(|f| f.publish_public && !f.value.trim().is_empty())
            .collect();

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        let bundle_item = serialize::parse(keys.deleg_bundle_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "Corrupt delegation bundle in keystore.".to_string())?;

        let root_stream = {
            let peer_cloned = peer_assoc.clone();
            let bundle_cloned = bundle_item.clone();
            match block_on_tokio(kcats_p2p::with_scoped_writer_root(
                Some(keys.root_address.clone()),
                async move { kcats_p2p::root_create(peer_cloned, bundle_cloned).into_future().await },
            )) {
                Ok(Item::StreamIn(rs)) => rs,
                other => {
                    return Err(format!("Failed opening public root stream: {other:?}"));
                }
            }
        };
        grant_stream_to_persona(&self.db_path, &keys.root_address, &keys.root_address);

        let mut avatar_sid_opt: Option<String> = None;
        let mut avatar_bytes_opt: Option<Vec<u8>> = None;
        if let Some(av) = patch.avatar.filter(|a| !a.bytes.is_empty()) {
            let sha_hex = hex::encode(Sha256::digest(&av.bytes));
            let short_sha = &sha_hex[..12];
            let blob_rec = assoc::Association::derive_iter([
                (fit!("type"), fit!("Blob")),
                (fit!("id"), format!("blob_{short_sha}").fit()),
                (fit!("sha256"), sha_hex.clone().fit()),
                (fit!("mime_type"), av.mime_type.clone().fit()),
                (fit!("byte_size"), Item::Int(av.bytes.len() as i64)),
                (fit!("data"), av.bytes.clone().fit()),
            ])
            .fit();
            let img_rec = assoc::Association::derive_iter([
                (fit!("type"), fit!("Image")),
                (fit!("id"), format!("image_{short_sha}").fit()),
                (fit!("name"), av.file_name.clone().fit()),
                (fit!("filename"), av.file_name.clone().fit()),
                (fit!("caption"), format!("{clean_name} avatar").fit()),
                (fit!("width"), Item::Int(av.width as i64)),
                (fit!("height"), Item::Int(av.height as i64)),
                (fit!("byte_size"), Item::Int(av.bytes.len() as i64)),
                (fit!("sha256"), sha_hex.fit()),
                (fit!("author"), clean_name.clone().fit()),
                (fit!("reshare?"), true.fit()),
            ])
            .fit();
            let (av_sid, _) =
                create_populated_public_script_stream(&peer_assoc, &keys, &[blob_rec, img_rec])?;
            grant_stream_to_persona(&self.db_path, &keys.root_address, &av_sid);
            avatar_sid_opt = Some(av_sid);
            avatar_bytes_opt = Some(av.bytes);
        } else if !patch.clear_avatar {
            avatar_sid_opt = existing_av_sid;
            avatar_bytes_opt = existing_pub
                .avatar_bytes
                .filter(|b| !b.is_empty())
                .or_else(|| {
                    avatar_sid_opt
                        .as_deref()
                        .and_then(|sid| resolve_avatar_bytes_from_store(&self.db_path, sid))
                });
        }

        // Write genesis identity + persona DH + initial delegation ONLY once when root_address is empty!
        if (keys.was_fresh_seed || !keys.root_published)
            && stream_tree_size_in_store(&self.db_path, &keys.root_address) == 0
        {
            let genesis_ident: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("SubverseIdentity")),
                (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
                (fit!("name"), clean_name.clone().fit()),
                (fit!("display_name"), clean_name.clone().fit()),
                (fit!("address"), keys.root_address.clone().fit()),
                (fit!("status"), fit!("active")),
                (fit!("updated_at_ms"), Item::Int(0)),
                (fit!("public_profile_stream"), keys.root_address.clone().fit()),
            ])
            .fit();
            let dh_pub_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("kem-key")),
                (fit!("public"), keys.dh_public.clone().fit()),
                (fit!("label"), fit!("kem-ml-kem-1024-p384")),
            ])
            .fit();
            let root_stream_cloned = root_stream.clone();
            let _ = block_on_tokio(kcats_p2p::with_scoped_writer_root(
                Some(keys.root_address.clone()),
                async move {
                    let _ = root_stream_cloned.put(genesis_ident).into_future().await;
                    let _ = kcats_p2p::root_assign(Item::StreamIn(root_stream_cloned), dh_pub_item)
                        .into_future()
                        .await;
                },
            ));
        }

        // Mutable profile edits go into THIS device's own unencrypted public script-signed `profile(slot)` stream
        // so editing profile offline on multiple devices NEVER forks `root_address`!
        let profile_sid =
            derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
        let lock_item = serialize::parse(keys.deleg_lock_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "missing deleg_lock_edn".to_string());
        let signer_item = serialize::parse(keys.deleg_signer_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "missing deleg_signer_edn".to_string());
        let profile_stream = match (lock_item, signer_item) {
            (Ok(l), Ok(s)) => {
                let p_opts = assoc::Association::derive_iter([
                    (fit!("id"), profile_sid.clone().fit()),
                    (fit!("encrypted"), false.fit()),
                    (fit!("share"), true.fit()),
                    (fit!("provide"), true.fit()),
                    (fit!("lock"), l),
                    (fit!("signer"), s),
                    (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
                    (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
                ])
                .fit();
                let peer_cloned = peer_assoc.clone();
                match block_on_tokio(kcats_p2p::with_scoped_writer_root(
                    Some(keys.root_address.clone()),
                    async move { kcats_p2p::stream_open(peer_cloned, p_opts).into_future().await },
                )) {
                    Ok(Item::StreamIn(ps)) => ps,
                    other => {
                        return Err(format!("Failed opening public profile stream: {other:?}"));
                    }
                }
            }
            _ => root_stream.clone(),
        };
        grant_stream_to_persona(&self.db_path, &keys.root_address, &profile_sid);

        let updated_ts = now_epoch_ms();
        let target_id = format!("subverse_{}", keys.root_address);
        let mut extra_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
            (fit!("public_profile_stream"), profile_sid.clone().fit()),
        ];
        if let Some(ref av_sid) = avatar_sid_opt {
            extra_pairs.push((fit!("avatar_stream"), av_sid.clone().fit()));
        }
        let next_ident = build_subverse_identity_entity_item(
            &keys.root_address,
            &clean_name,
            &clean_bio,
            &public_fields,
            updated_ts,
            extra_pairs,
        );
        let view_sid = format!("view:{profile_sid}");

        // Hydrate previous materialized SubverseIdentity (if any) to emit a compact delta snippet
        // instead of rebroadcasting unchanged fields.
        let prev_ident: Option<Item> = kcats_db::open_shared_store(&self.db_path)
            .ok()
            .and_then(|arc| {
                let store = kcats_db::lock_shared_store(&arc);
                let snap = store.load_view_entity_tree(&view_sid, &target_id).ok()?;
                kcats::types::container::pipe::materialize::hydrate_typed_item(&target_id, &snap)
                    .ok()
                    .flatten()
            });

        let snippet_code = match prev_ident {
            None => next_ident.emit(),
            Some(prev) => build_assoc_diff_snippet(&prev, &next_ident)
                .unwrap_or_else(|| next_ident.emit()),
        };

        let snippet_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Snippet")),
            (
                fit!("id"),
                format!("snip_{}_{}", keys.device_slot_hex, updated_ts).fit(),
            ),
            (fit!("target"), target_id.clone().fit()),
            (fit!("code"), snippet_code.fit()),
        ])
        .fit();

        let snippet_for_stream = snippet_item.clone();
        block_on_tokio(kcats_p2p::with_scoped_writer_root(
            Some(keys.root_address.clone()),
            async move {
                profile_stream
                    .put(snippet_for_stream)
                    .into_future()
                    .await
                    .map_err(|e| format!("Failed writing profile Snippet: {e:?}"))
            },
        ))?;

        // Materialize immediately into local view:{profile_sid} so local queries see the update.
        block_on_tokio(materialize_snippet_event_async(
            &self.db_path,
            &profile_sid,
            &keys.root_id_bytes,
            &snippet_item,
        ))
        .map_err(|e| format!("Failed materializing profile Snippet: {e}"))?;
        grant_stream_to_persona(&self.db_path, &keys.root_address, &view_sid);

        let self_arc = {
            let g = self.inner.lock().unwrap();
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };
        if let Some(node_arc) = self_arc {
            block_on_tokio(sync_profile_slots_async(&node_arc));
        }

        keys.root_published = true;
        {
            let mut k_guard = self.keys.write().unwrap();
            if k_guard.root_address == keys.root_address {
                k_guard.root_published = true;
            }
        }

        let mut vault_writes = Vec::new();
        let mut battery_pumps = Vec::new();
        let mut battery_wids = Vec::new();
        let mut updated_rec_opt = None;
        let (new_pub, self_arc_for_pumps, deferred_batteries) = {
            let mut guard = self.inner.lock().unwrap();
            let (initials, handle) = compute_initials_and_handle(&clean_name);
            let new_pub = PublicIdentity {
                address: keys.root_address.clone(),
                display_name: clean_name.clone(),
                handle,
                initials,
                bio: clean_bio,
                avatar_bytes: avatar_bytes_opt,
            };
            guard.public_identity = new_pub.clone();
            guard
                .persona_profiles
                .insert(keys.root_address.clone(), new_pub.clone());
            if let Some(rec) = guard.persona_records.get_mut(&keys.root_address) {
                rec.label = clean_name.clone();
                if let Some(ref g) = clean_glyph_opt {
                    rec.avatar_glyph = g.clone();
                }
                rec.root_published = true;
                updated_rec_opt = Some(rec.clone());
            }
            if let Some(pk) = guard.personas_keys.get_mut(&keys.root_address) {
                pk.root_published = true;
            }
            guard.onboarding = OnboardingInternalStage::Ready;

            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_trusted_identity_node_item(&keys.root_address, &clean_name),
                &mut vault_writes,
            );
            if let Some(ref updated_rec) = updated_rec_opt {
                queue_role_write(
                    &keys,
                    &mut guard,
                    "personas",
                    build_vault_persona_item(updated_rec, now_epoch_ms()),
                    &mut vault_writes,
                );
            }

            let had_ship_update = if let Some(ship_raw) = patch.private_shipping_address {
                guard.shipping_address = ship_raw.trim().to_string();
                true
            } else {
                false
            };
            let prev_seeded_len = guard.seeded_batteries.len();
            let mut deferred_batteries = Vec::new();
            if guard.auto_seed_batteries {
                seed_default_batteries_deferred(
                    &keys,
                    &mut guard,
                    &mut vault_writes,
                    &mut deferred_batteries,
                );
            }
            if had_ship_update && guard.seeded_batteries.len() == prev_seeded_len {
                let s_item = build_settings_item(
                    &guard.shipping_address,
                    &guard.saved_relays,
                    &guard.seeded_batteries,
                );
                queue_role_write(&keys, &mut guard, "settings", s_item, &mut vault_writes);
            }
            maybe_queue_own_vault_device_write(&keys, &mut guard, &mut vault_writes);
            if let Some(ref mut dr) = guard.drawer_state {
                dr.profile_completed = true;
                if let Some(dp) = dr
                    .personas
                    .iter_mut()
                    .find(|p| p.root_address == keys.root_address)
                {
                    dp.label = clean_name.clone();
                    if let Some(ref g) = clean_glyph_opt {
                        dp.avatar_glyph = g.clone();
                    }
                    dp.root_published = true;
                }
                dr.sync_legacy_fields_from_active();
            }
            (
                new_pub,
                guard.self_ref.as_ref().and_then(Weak::upgrade),
                deferred_batteries,
            )
        };
        if !deferred_batteries.is_empty() {
            let mut launched_ok = Vec::new();
            for pending in deferred_batteries {
                if let Ok(l) = execute_pending_custom_weave_launch_sync(&self.db_path, pending) {
                    launched_ok.push(l);
                }
            }
            if !launched_ok.is_empty() {
                let mut guard = self.inner.lock().unwrap();
                for l in launched_ok {
                    let _ = commit_launched_custom_weave_locked(
                        &keys,
                        &mut guard,
                        l,
                        &mut vault_writes,
                        &mut battery_pumps,
                        &mut battery_wids,
                    );
                }
            }
        }
        flush_pending_writes_sync(&peer_assoc, vault_writes);
        if let Some(node_arc) = self_arc_for_pumps {
            for (wid, rx) in battery_pumps {
                spawn_weave_display_pump(Arc::downgrade(&node_arc), wid, rx);
            }
        }

        if let Some((mut drawer, _)) = load_or_migrate_drawer_state(&self.host, &self.db_path) {
            drawer.profile_completed = true;
            if let Some(dp) = drawer
                .personas
                .iter_mut()
                .find(|p| p.root_address == keys.root_address)
            {
                dp.label = clean_name;
                if let Some(ref g) = clean_glyph_opt {
                    dp.avatar_glyph = g.clone();
                }
                dp.root_published = true;
            }
            drawer.sync_legacy_fields_from_active();
            let _ = save_drawer_state(&self.host, &self.db_path, &drawer);
        }

        for wid in battery_wids {
            self.host
                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        self.host.on_event(NodeEvent::OnboardingChanged);
        Ok(new_pub)
    }

}

/// Computes a compact `kcats` `assign`/`unassign` delta snippet transforming `prev` into `next`.
/// Unchanged fields are omitted completely so only modified keys/sub-keys are transmitted.
fn is_unroutable_or_docker_addr(addr: &str) -> bool {
    if addr.starts_with("/ip4/127.")
        || addr.starts_with("/ip4/0.")
        || addr.starts_with("/ip4/169.254.")
        || addr.starts_with("/ip6/::1/")
        || addr.starts_with("/ip6/fe80:")
    {
        return true;
    }
    if let Some(rest) = addr.strip_prefix("/ip4/172.") {
        if let Some(oct_str) = rest.split('.').next() {
            if let Ok(second) = oct_str.parse::<u8>() {
                if (16..=31).contains(&second) {
                    return true;
                }
            }
        }
    }
    false
}

/// Selects up to 2 high-reachability dial hints for QR introductions:
/// 1. A `/p2p-circuit` relay address (preferring public DNS / global IPv6 / public or LAN IPv4,
///    which traverses host firewalls and NAT from both cellular and Wi-Fi) or saved relay.
/// 2. A direct non-loopback, non-Docker IPv4 listen address for instant LAN dialing
///    (falling back to a global IPv6 direct address).
pub(crate) fn select_qr_dial_hints(
    listen_addrs: &[String],
    peer_id: &str,
    saved_relays: &[String],
) -> Vec<String> {
    let normalized: Vec<String> = listen_addrs
        .iter()
        .map(|a| {
            if a.contains("/p2p-circuit") || a.contains("/p2p/") || peer_id.is_empty() {
                a.clone()
            } else {
                format!("{a}/p2p/{peer_id}")
            }
        })
        .collect();

    let mut hints: Vec<String> = Vec::new();

    // Slot 1: Best circuit relay reservation (upgrading to a configured `/dns*` relay prefix when
    // the port matches so QR codes survive temporary SLAAC IPv6 rotation, otherwise preferring
    // compressed static global IPv6 `::` addresses over temporary 8-hextet SLAAC addresses).
    let all_circuits: Vec<&String> = normalized
        .iter()
        .filter(|a| a.matches("/p2p-circuit").count() == 1)
        .collect();
    let circuit_candidates: Vec<&String> = all_circuits
        .iter()
        .copied()
        .filter(|a| !is_unroutable_or_docker_addr(a))
        .collect();

    let dns_upgraded_circuit = saved_relays.iter().find_map(|relay| {
        if !relay.starts_with("/dns") {
            return None;
        }
        let relay_base = relay.split("/p2p/").next().unwrap_or(relay.as_str());
        let tcp_seg_idx = relay_base.find("/tcp/")?;
        let port_tail = &relay_base[tcp_seg_idx..]; // e.g. "/tcp/41017"
        let needle = format!("{port_tail}/p2p/");
        let matching = circuit_candidates
            .iter()
            .copied()
            .find(|cand| cand.contains(&needle))
            .or_else(|| {
                all_circuits
                    .iter()
                    .copied()
                    .find(|cand| cand.contains(&needle))
            })?;
        let p2p_idx = matching.find(&needle)? + port_tail.len();
        Some(format!("{relay_base}{}", &matching[p2p_idx..]))
    });

    let best_circuit = dns_upgraded_circuit
        .or_else(|| {
            circuit_candidates
                .iter()
                .copied()
                .find(|a| a.starts_with("/dns"))
                .cloned()
        })
        .or_else(|| {
            circuit_candidates
                .iter()
                .copied()
                .find(|a| (a.starts_with("/ip6/2") || a.starts_with("/ip6/3")) && a.contains("::"))
                .cloned()
        })
        .or_else(|| {
            circuit_candidates
                .iter()
                .copied()
                .find(|a| a.starts_with("/ip6/2") || a.starts_with("/ip6/3"))
                .cloned()
        })
        .or_else(|| {
            circuit_candidates
                .iter()
                .copied()
                .find(|a| a.starts_with("/ip4/192.168.") || (!a.starts_with("/ip4/10.") && a.starts_with("/ip4/")))
                .cloned()
        })
        .or_else(|| {
            circuit_candidates
                .iter()
                .copied()
                .find(|a| a.starts_with("/ip4/"))
                .cloned()
        })
        .or_else(|| circuit_candidates.first().map(|s| (*s).clone()));

    if let Some(c) = best_circuit {
        hints.push(c);
    } else if let Some(loopback_circuit) = all_circuits.first().copied().filter(|_| {
        saved_relays
            .first()
            .is_some_and(|r| r.contains("/127.0.0.1/") || r.contains("/::1/"))
    }) {
        hints.push(loopback_circuit.clone());
    } else if let Some(r) = saved_relays.first() {
        hints.push(r.clone());
    }

    // Slot 2: Best direct LAN/public IPv4 listen address (avoiding IPv6-only firewall drops on direct ports)
    let direct_candidates: Vec<&String> = normalized
        .iter()
        .filter(|a| !a.contains("/p2p-circuit") && !is_unroutable_or_docker_addr(a))
        .collect();
    let best_direct = direct_candidates
        .iter()
        .copied()
        .find(|a| a.starts_with("/ip4/192.168.") || (!a.starts_with("/ip4/10.") && a.starts_with("/ip4/")))
        .or_else(|| direct_candidates.iter().copied().find(|a| a.starts_with("/ip4/")))
        .or_else(|| {
            direct_candidates
                .iter()
                .copied()
                .find(|a| a.starts_with("/ip6/2") || a.starts_with("/ip6/3"))
        })
        .or_else(|| direct_candidates.first().copied());

    if let Some(d) = best_direct {
        if !hints.contains(d) {
            hints.push(d.clone());
        }
    }

        // Fill up to 2 hints if still under 2 (never emitting invalid multi-hop `/p2p-circuit`)
    for a in &normalized {
        if hints.len() >= 2 {
            break;
        }
        if !is_unroutable_or_docker_addr(a)
            && a.matches("/p2p-circuit").count() <= 1
            && !hints.contains(a)
        {
            hints.push(a.clone());
        }
    }
    if hints.is_empty() {
        for a in normalized.into_iter().take(2) {
            hints.push(a);
        }
    }
    hints.truncate(2);
    hints
}

pub(crate) fn build_assoc_diff_snippet(prev: &Item, next: &Item) -> Option<String> {
    let prev_map = extract_assoc_entries(prev)?;
    let next_map = extract_assoc_entries(next)?;
    let mut ops: Vec<String> = Vec::new();

    for (k, next_v) in &next_map {
        match prev_map.get(k) {
            Some(prev_v) if prev_v.emit() == next_v.emit() => {}
            Some(prev_v) => {
                // If both are nested keyed maps (e.g. `has_email`, `has_phone`), diff one level deeper!
                if let (Some(p_sub), Some(n_sub)) =
                    (extract_assoc_entries(prev_v), extract_assoc_entries(next_v))
                {
                    if !p_sub.contains_key("type") && !n_sub.contains_key("type") {
                        for (sk, n_sv) in &n_sub {
                            if p_sub.get(sk).map(|v| v.emit()) != Some(n_sv.emit()) {
                                ops.push(format!("[{k} {sk}] {} assign", n_sv.emit()));
                            }
                        }
                        for sk in p_sub.keys() {
                            if !n_sub.contains_key(sk) {
                                ops.push(format!("[{k} {sk}] unassign"));
                            }
                        }
                        continue;
                    }
                }
                ops.push(format!("[{k}] {} assign", next_v.emit()));
            }
            None => {
                ops.push(format!("[{k}] {} assign", next_v.emit()));
            }
        }
    }

    for k in prev_map.keys() {
        if !next_map.contains_key(k) {
            ops.push(format!("[{k}] unassign"));
        }
    }

    if ops.is_empty() {
        None
    } else {
        Some(ops.join(" "))
    }
}

/// Builds the canonical `SubverseIdentity` entity tree (`has_email` -> `EmailAddress`,
/// `has_phone` -> `PhoneNumber`, `works_at` -> `Organization`, `lives_at` -> `PostalAddress`),
/// shared by both public profile publishing (`view:{profile_sid}`, `_asserter == subject_address`)
/// and private contact assertions (`view:{contacts_sid}`, `_asserter == our_persona_root`).
pub(crate) fn build_subverse_identity_entity_item(
    subject_address: &str,
    display_name: &str,
    bio: &str,
    fields: &[ProfileFieldItem],
    updated_ts: i64,
    extra_pairs: Vec<(assoc::KeyItem, Item)>,
) -> Item {
    let clean_name = display_name.trim();
    let clean_bio = bio.trim();
    let vcf_fields: Vec<ProfileFieldItem> = fields
        .iter()
        .filter(|f| !f.value.trim().is_empty())
        .map(|f| {
            let mut c = f.clone();
            c.publish_public = true;
            c
        })
        .collect();
    let vcf_text = intro::checked_fields_to_vcard(clean_name, clean_bio, &vcf_fields);
    let mut ident_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), "SubverseIdentity".to_string().fit()),
        (fit!("name"), clean_name.to_string().fit()),
        (fit!("display_name"), clean_name.to_string().fit()),
        (fit!("address"), subject_address.trim().to_string().fit()),
        (fit!("status"), "active".to_string().fit()),
        (fit!("updated_at_ms"), Item::Int(updated_ts)),
        (fit!("vcard"), vcf_text.fit()),
    ];
    if !clean_bio.is_empty() {
        ident_pairs.push((fit!("bio"), clean_bio.to_string().fit()));
    }
    ident_pairs.extend(extra_pairs);

    let slug_key = |raw: &str, fallback: &str| -> String {
        let mut s = String::new();
        let mut prev_us = false;
        for ch in raw.chars() {
            if ch.is_ascii_alphanumeric() {
                s.push(ch.to_ascii_lowercase());
                prev_us = false;
            } else if !prev_us && !s.is_empty() {
                s.push('_');
                prev_us = true;
            }
        }
        let trimmed = s.trim_matches('_').to_string();
        if trimmed.is_empty() {
            fallback.to_string()
        } else {
            trimmed
        }
    };
    let mut email_entries: BTreeMap<String, Item> = BTreeMap::new();
    let mut phone_entries: BTreeMap<String, Item> = BTreeMap::new();
    let mut org_entries: BTreeMap<String, Item> = BTreeMap::new();
    let mut addr_entries: BTreeMap<String, Item> = BTreeMap::new();
    for (idx, f) in fields.iter().enumerate() {
        let val = f.value.trim();
        if val.is_empty() {
            continue;
        }
        let clean_lbl = {
            let l = f.label.trim();
            if l.is_empty() {
                match f.kind {
                    ProfileFieldKind::Phone => "Phone",
                    ProfileFieldKind::Email => "Email",
                    ProfileFieldKind::Organization => "Organization",
                    ProfileFieldKind::Address => "Address",
                }
            } else {
                l
            }
        };
        let base_k = slug_key(clean_lbl, "primary");
        let unique_key = |map: &BTreeMap<String, Item>| -> String {
            if !map.contains_key(&base_k) {
                base_k.clone()
            } else {
                format!("{base_k}_{idx}")
            }
        };
        match f.kind {
            ProfileFieldKind::Email => {
                let k = unique_key(&email_entries);
                let node = assoc::Association::derive_iter([
                    (fit!("type"), "EmailAddress".to_string().fit()),
                    (fit!("address"), val.to_string().fit()),
                    (fit!("label"), clean_lbl.to_string().fit()),
                ])
                .fit();
                email_entries.insert(k, node);
            }
            ProfileFieldKind::Phone => {
                let k = unique_key(&phone_entries);
                let node = assoc::Association::derive_iter([
                    (fit!("type"), "PhoneNumber".to_string().fit()),
                    (fit!("number"), val.to_string().fit()),
                    (fit!("label"), clean_lbl.to_string().fit()),
                ])
                .fit();
                phone_entries.insert(k, node);
            }
            ProfileFieldKind::Organization => {
                let k = unique_key(&org_entries);
                let node = assoc::Association::derive_iter([
                    (fit!("type"), "Organization".to_string().fit()),
                    (fit!("name"), val.to_string().fit()),
                    (fit!("label"), clean_lbl.to_string().fit()),
                ])
                .fit();
                org_entries.insert(k, node);
            }
            ProfileFieldKind::Address => {
                let k = unique_key(&addr_entries);
                let node = assoc::Association::derive_iter([
                    (fit!("type"), "PostalAddress".to_string().fit()),
                    (fit!("street_line1"), val.to_string().fit()),
                    (fit!("label"), clean_lbl.to_string().fit()),
                ])
                .fit();
                addr_entries.insert(k, node);
            }
        }
    }
    let insert_typed_map = |pairs: &mut Vec<(assoc::KeyItem, Item)>,
                            rel: &str,
                            map: BTreeMap<String, Item>| {
        if !map.is_empty() {
            let a = assoc::Association::derive_iter(map.into_iter().map(|(k, v)| {
                let ki = assoc::KeyItem::try_derive(k.as_str())
                    .unwrap_or_else(|_| assoc::KeyItem::String(k));
                (ki, v)
            }))
            .fit();
            let rel_key = assoc::KeyItem::try_derive(rel)
                .unwrap_or_else(|_| assoc::KeyItem::String(rel.to_string()));
            pairs.push((rel_key, a));
        }
    };
    insert_typed_map(&mut ident_pairs, "has_email", email_entries);
    insert_typed_map(&mut ident_pairs, "has_phone", phone_entries);
    insert_typed_map(&mut ident_pairs, "works_at", org_entries);
    insert_typed_map(&mut ident_pairs, "lives_at", addr_entries);

    assoc::Association::derive_iter(ident_pairs).fit()
}

impl SubverseNode {
    /// Writes (or tombstones when all fields are empty) our local `SubverseIdentity` contact
    /// assertion (`target = "subverse_<subject_address>"`) into the persona's `"contacts"` role
    /// stream and materializes it into `view:{contacts_sid}` (`_asserter == keys.root_address`).
    pub(crate) fn write_contact_identity_assertion_sync(
        &self,
        keys: &NodeKeys,
        subject_address: &str,
        display_name: &str,
        bio: &str,
        fields: &[ProfileFieldItem],
    ) -> Result<(), String> {
        let clean_subj = subject_address.trim();
        if clean_subj.is_empty() {
            return Err("Target identity address cannot be empty.".to_string());
        }
        let (peer_assoc, contacts_cap) = {
            let mut guard = self.inner.lock().unwrap();
            let cap = guard
                .persona_role_caps
                .entry(keys.root_address.clone())
                .or_default()
                .entry("contacts".to_string())
                .or_insert_with(|| keys.derive_role_cap("contacts"))
                .clone();
            if keys.root_address == guard.active_root_address {
                guard.role_caps.entry("contacts".to_string()).or_insert_with(|| cap.clone());
            }
            (guard.peer_assoc.clone(), cap)
        };
        let contacts_sid = contacts_cap.stream_id.clone();
        let view_sid = format!("view:{contacts_sid}");
        let target_id = format!("subverse_{clean_subj}");
        let updated_ts = now_epoch_ms();
        let is_empty = display_name.trim().is_empty()
            && bio.trim().is_empty()
            && fields.iter().all(|f| f.value.trim().is_empty());

        let snippet_item: Item = if is_empty {
            assoc::Association::derive_iter([
                (fit!("type"), fit!("Snippet")),
                (
                    fit!("id"),
                    format!("snip_contact_{}_{}", keys.device_slot_hex, updated_ts).fit(),
                ),
                (fit!("op"), fit!("tombstone")),
                (fit!("target"), target_id.fit()),
            ])
            .fit()
        } else {
            let next_ident = build_subverse_identity_entity_item(
                clean_subj,
                display_name,
                bio,
                fields,
                updated_ts,
                Vec::new(),
            );
            let prev_ident: Option<Item> = kcats_db::open_shared_store(&self.db_path)
                .ok()
                .and_then(|arc| {
                    let store = kcats_db::lock_shared_store(&arc);
                    let snap = store.load_view_entity_tree(&view_sid, &target_id).ok()?;
                    kcats::types::container::pipe::materialize::hydrate_typed_item(&target_id, &snap)
                        .ok()
                        .flatten()
                });
            let snippet_code = match prev_ident {
                None => next_ident.emit(),
                Some(prev) => build_assoc_diff_snippet(&prev, &next_ident)
                    .unwrap_or_else(|| next_ident.emit()),
            };
            assoc::Association::derive_iter([
                (fit!("type"), fit!("Snippet")),
                (
                    fit!("id"),
                    format!("snip_contact_{}_{}", keys.device_slot_hex, updated_ts).fit(),
                ),
                (fit!("target"), target_id.fit()),
                (fit!("code"), snippet_code.fit()),
            ])
            .fit()
        };

        let open_opts = contacts_cap.to_open_opts();
        let snippet_for_stream = snippet_item.clone();
        let writer_root = keys.root_address.clone();
        block_on_tokio(kcats_p2p::with_scoped_writer_root(
            Some(writer_root),
            async move {
                match kcats_p2p::stream_open(peer_assoc, open_opts)
                    .into_future()
                    .await
                {
                    Ok(Item::StreamIn(s)) => s
                        .put(snippet_for_stream)
                        .into_future()
                        .await
                        .map(|_| ())
                        .map_err(|e| format!("Failed writing contact Snippet: {e:?}")),
                    other => Err(format!("Failed opening contacts stream: {other:?}")),
                }
            },
        ))?;

        block_on_tokio(materialize_snippet_event_async(
            &self.db_path,
            &contacts_sid,
            &keys.root_id_bytes,
            &snippet_item,
        ))?;
        grant_stream_to_persona(&self.db_path, &keys.root_address, &view_sid);
        Ok(())
    }
}

#[cfg(test)]
mod qr_dial_hint_tests {
    use super::select_qr_dial_hints;

    #[test]
    fn prefers_dns_relay_circuit_and_lan_ipv4_over_ipv6_direct_and_docker() {
        let peer_id = "12D3KooWTestPeerAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
        let relay_id = "12D3KooWTestRelayBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";
        let hop_id = "12D3KooWTestHopCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCC";
        let listen = vec![
            format!("/ip6/2001:db8:1:1::100/tcp/41021/p2p/{peer_id}"),
            format!("/ip6/2001:db8:1:1:1234:5678:9abc:def0/tcp/41021/p2p/{peer_id}"),
            format!("/ip4/127.0.0.1/tcp/41021/p2p/{peer_id}"),
            format!("/ip4/172.17.0.1/tcp/41021/p2p/{peer_id}"),
            format!("/ip6/fe80::1/tcp/41021/p2p/{peer_id}"),
            format!("/ip4/192.168.1.22/tcp/41021"),
            // Invalid 2-hop relay-over-relay address advertised by a relayed volunteer relay must be ignored:
            format!("/ip6/2001:db8:1:1::100/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{hop_id}/p2p-circuit/p2p/{peer_id}"),
            format!("/ip6/2001:db8:1:1:1234:5678:9abc:def0/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
            format!("/ip6/2001:db8:1:1::100/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
            format!("/ip4/172.18.0.1/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
            format!("/ip4/192.168.1.22/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
        ];
        let saved_relays = vec!["/dns6/relay.example.org/tcp/41017".to_string()];

        let hints = select_qr_dial_hints(&listen, peer_id, &saved_relays);
        assert_eq!(
            hints,
            vec![
                format!("/dns6/relay.example.org/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
                format!("/ip4/192.168.1.22/tcp/41021/p2p/{peer_id}"),
            ]
        );

        let hints_no_dns = select_qr_dial_hints(&listen, peer_id, &[]);
        assert_eq!(
            hints_no_dns,
            vec![
                format!("/ip6/2001:db8:1:1::100/tcp/41017/p2p/{relay_id}/p2p-circuit/p2p/{peer_id}"),
                format!("/ip4/192.168.1.22/tcp/41021/p2p/{peer_id}"),
            ]
        );
    }

    #[test]
    fn falls_back_to_loopback_for_local_ephemeral_tests() {
        let peer_id = "12D3KooWTestLocalPeer";
        let listen = vec!["/ip4/127.0.0.1/tcp/45555".to_string()];
        let hints = select_qr_dial_hints(&listen, peer_id, &[]);
        assert_eq!(
            hints,
            vec![format!("/ip4/127.0.0.1/tcp/45555/p2p/{peer_id}")]
        );
    }

    #[test]
    fn default_relay_multiaddrs_empty_by_default_and_honor_override() {
        let defaults = crate::mesh_watchers::parse_default_relay_override(None);
        assert!(defaults.is_empty());
        let overridden = crate::mesh_watchers::parse_default_relay_override(Some(
            " /dns4/relay.example.com/tcp/41017 , /dns6/relay.example.com/tcp/41017 ",
        ));
        assert_eq!(
            overridden,
            vec![
                "/dns4/relay.example.com/tcp/41017".to_string(),
                "/dns6/relay.example.com/tcp/41017".to_string(),
            ]
        );
    }
}



