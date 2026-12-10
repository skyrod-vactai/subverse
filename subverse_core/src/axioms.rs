#[allow(unused_imports)]
use crate::*;


pub(crate) fn lookup_weave_pipe_flexible(
    weaves: &HashMap<String, WeaveInstance>,
    query: &str,
) -> Option<Handoff<Item>> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if let Some(p) = weaves
        .get(q)
        .filter(|w| w.summary.has_local_input)
        .and_then(|w| w.local_input_pipe.clone())
    {
        return Some(p);
    }
    let q_low = q.to_lowercase();
    for w in weaves.values() {
        if w.summary.has_local_input && w.summary.title.to_lowercase() == q_low {
            if let Some(ref p) = w.local_input_pipe {
                return Some(p.clone());
            }
        }
    }
    for (wid, w) in weaves.iter() {
        if w.summary.has_local_input
            && (w.summary.title.to_lowercase().contains(&q_low) || wid.to_lowercase().contains(&q_low))
        {
            if let Some(ref p) = w.local_input_pipe {
                return Some(p.clone());
            }
        }
    }
    None
}

pub(crate) fn lookup_weave_id_for_active(guard: &SessionInner, query: &str) -> Option<String> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if guard.weaves.contains_key(q) {
        return Some(q.to_string());
    }
    let q_low = q.to_lowercase();
    let active_root = guard.active_root_address.as_str();
    for (wid, w) in guard.weaves.iter() {
        if w.owner_root.as_deref() == Some(active_root) && w.summary.title.to_lowercase() == q_low {
            return Some(wid.clone());
        }
    }
    for (wid, w) in guard.weaves.iter() {
        if w.summary.title.to_lowercase() == q_low {
            return Some(wid.clone());
        }
    }
    for (wid, w) in guard.weaves.iter() {
        if w.owner_root.as_deref() == Some(active_root)
            && (w.summary.title.to_lowercase().contains(&q_low) || wid.to_lowercase().contains(&q_low))
        {
            return Some(wid.clone());
        }
    }
    lookup_weave_id_flexible(&guard.weaves, query)
}

pub(crate) fn is_weave_writable_by(w: &WeaveInstance, active_root: &str) -> bool {
    if w.kind == WeaveKind::Workspace {
        return true;
    }
    if w.kind == WeaveKind::Custom && w.output_caps.is_empty() {
        return true;
    }
    match w.owner_root.as_deref() {
        None => true,
        Some(owner) => owner == active_root,
    }
}

pub(crate) fn persona_badge_for_root(guard: &SessionInner, root: &str) -> PersonaBadgeInfo {
    if let Some(rec) = guard.persona_records.get(root) {
        let display_name = if !rec.label.trim().is_empty() {
            rec.label.clone()
        } else if rec.is_anonymous {
            format!("Anon #{}", rec.index)
        } else {
            guard
                .persona_profiles
                .get(root)
                .map(|p| p.display_name.clone())
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| guard.device_name.clone())
        };
        let glyph = if !rec.avatar_glyph.trim().is_empty() {
            rec.avatar_glyph.clone()
        } else if rec.is_anonymous {
            "🕶️".to_string()
        } else {
            "🙂".to_string()
        };
        return PersonaBadgeInfo {
            root_address: root.to_string(),
            display_name,
            avatar_glyph: glyph,
            is_anonymous: rec.is_anonymous,
        };
    }
    PersonaBadgeInfo {
        root_address: root.to_string(),
        display_name: if root.is_empty() {
            "Unprovisioned".to_string()
        } else {
            root[..8.min(root.len())].to_string()
        },
        avatar_glyph: "🙂".to_string(),
        is_anonymous: false,
    }
}

pub(crate) fn ensure_weave_writable_by_active(
    guard: &SessionInner,
    active_root: &str,
    wid: &str,
) -> Result<(), String> {
    let Some(w) = guard.weaves.get(wid) else {
        return Err(format!("Unknown weave: \"{wid}\""));
    };
    if is_weave_writable_by(w, active_root) {
        return Ok(());
    }
    let owner_root = w.owner_root.as_deref().unwrap_or_default();
    let owner_badge = persona_badge_for_root(guard, owner_root);
    let active_badge = persona_badge_for_root(guard, active_root);
    Err(format!(
        "Read-only while acting as {} {}: weave \"{}\" is owned by {} {}.",
        active_badge.avatar_glyph,
        active_badge.display_name,
        w.summary.title,
        owner_badge.avatar_glyph,
        owner_badge.display_name,
    ))
}

pub(crate) fn persona_info_for_root_locked(guard: &SessionInner, root: &str) -> Option<PersonaInfo> {
    let pkeys = guard.personas_keys.get(root)?;
    let rec = guard.persona_records.get(root)?;
    let badge = persona_badge_for_root(guard, root);
    Some(PersonaInfo {
        index: rec.index,
        root_address: pkeys.root_address.clone(),
        display_name: badge.display_name,
        avatar_glyph: badge.avatar_glyph,
        is_anonymous: rec.is_anonymous,
        is_active: guard.active_root_address == pkeys.root_address,
        root_published: rec.root_published,
    })
}

pub(crate) fn persona_info_to_item_with_guard(guard: &SessionInner, info: &PersonaInfo) -> Item {
    let cold_derived = guard
        .persona_records
        .get(&info.root_address)
        .is_some_and(|r| r.cold_derived);
    let mut linked_roots = Vec::new();
    for w in guard.weaves.values() {
        if w.owner_root.as_deref() == Some(info.root_address.as_str()) {
            for lr in &w.linked_local_roots {
                if !linked_roots.contains(lr) {
                    linked_roots.push(lr.clone());
                }
            }
        }
    }
    let linked_list: List = linked_roots.into_iter().map(|s| s.fit()).collect();
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Persona")),
        (fit!("index"), Item::Int(info.index as i64)),
        (fit!("address"), info.root_address.clone().fit()),
        (fit!("label"), info.display_name.clone().fit()),
        (fit!("display_name"), info.display_name.clone().fit()),
        (fit!("glyph"), info.avatar_glyph.clone().fit()),
        (fit!("anonymous?"), info.is_anonymous.fit()),
        (fit!("cold_derived?"), cold_derived.fit()),
        (fit!("published?"), info.root_published.fit()),
        (fit!("active?"), info.is_active.fit()),
        (fit!("linked_roots"), linked_list.fit()),
    ];
    if !info.is_anonymous {
        if let Some(prof) = guard.persona_profiles.get(&info.root_address) {
            if !prof.bio.trim().is_empty() {
                pairs.push((fit!("bio"), prof.bio.clone().fit()));
            }
        }
        if let Some(pk) = guard.personas_keys.get(&info.root_address) {
            let prof_sid = derive_profile_stream_id_for_slot(&pk.root_id_bytes, &pk.device_slot_hex);
            pairs.push((fit!("public_profile_stream"), prof_sid.fit()));
        }
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn build_weave_persona_status_locked(guard: &SessionInner, wid: &str) -> Option<WeavePersonaStatus> {
    let w = guard.weaves.get(wid)?;
    let owner_badge = w
        .owner_root
        .as_deref()
        .map(|r| persona_badge_for_root(guard, r));
    let active_badge = persona_badge_for_root(guard, &guard.active_root_address);
    let linked_personas: Vec<PersonaBadgeInfo> = w
        .linked_local_roots
        .iter()
        .map(|lr| persona_badge_for_root(guard, lr))
        .collect();
    let writable_by_active = is_weave_writable_by(w, &guard.active_root_address);
    Some(WeavePersonaStatus {
        weave_id: wid.to_string(),
        owner: owner_badge,
        linked_personas,
        active_persona: active_badge,
        writable_by_active,
    })
}

pub(crate) fn resolve_persona_root_by_query_locked(guard: &SessionInner, query: &str) -> Result<String, String> {
    let q = query.trim();
    if q.is_empty() {
        return Err("Persona identifier or label cannot be empty.".to_string());
    }
    if guard.personas_keys.contains_key(q) {
        return Ok(q.to_string());
    }
    let q_low = q.to_lowercase();
    for root in &guard.personas_order {
        if let Some(info) = persona_info_for_root_locked(guard, root) {
            if info.display_name.to_lowercase() == q_low {
                return Ok(root.clone());
            }
        }
    }
    if let Ok(idx) = q.parse::<u32>() {
        for root in &guard.personas_order {
            if guard.persona_records.get(root).is_some_and(|r| r.index == idx) {
                return Ok(root.clone());
            }
        }
    }
    let mut prefix_matches: Vec<String> = guard
        .personas_order
        .iter()
        .filter(|r| r.starts_with(q))
        .cloned()
        .collect();
    if prefix_matches.len() == 1 {
        return Ok(prefix_matches.remove(0));
    }
    if !prefix_matches.is_empty() {
        return Err(format!("Ambiguous persona prefix \"{q}\"."));
    }
    Err(format!("Unknown local persona: \"{q}\""))
}

pub(crate) fn extract_spec_list(item_opt: Option<&Item>) -> Vec<Item> {
    let Some(item) = item_opt else {
        return Vec::new();
    };
    if matches!(item, Item::Nothing) {
        return Vec::new();
    }
    if extract_assoc_entries(item).is_some() {
        return vec![item.clone()];
    }
    match item {
        Item::List(l) => l.iter().cloned().collect(),
        Item::Program(p) => List::derive((**p).clone()).iter().cloned().collect(),
        other => vec![other.clone()],
    }
}

pub(crate) fn normalize_pairlist_spec(item: Item) -> Item {
    match item {
        Item::Program(p) => List::derive((*p).clone()).fit(),
        other => other,
    }
}

pub(crate) struct ResolvedIntroParty {
    pub(crate) address: String,
    pub(crate) display_name: String,
    pub(crate) dh_pubkey: [u8; 32],
}

pub(crate) fn lookup_dh_pubkey_for_address(
    db_path: &Path,
    guard: &SessionInner,
    address: &str,
) -> Option<[u8; 32]> {
    if let Some(c) = guard.contacts.get(address) {
        return Some(c.dh_pubkey);
    }
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    let ident_id = format!("subverse_{address}");
    let props_str: String = store
        .connection()
        .query_row(
            "SELECT d.properties
             FROM current_edges e
             JOIN current_nodes d ON d.id = e.target_id AND d._stream_id = e._stream_id
             WHERE e._stream_id = ?1 AND e.source_id = ?2 AND e.relation = 'advertises_key' AND d.type = 'DiffieHellmanKey'
             ORDER BY d.row_id DESC LIMIT 1",
            [address, ident_id.as_str()],
            |r| r.get(0),
        )
        .ok()?;
    let val: serde_json::Value = serde_json::from_str(&props_str).ok()?;
    let pk_b64 = val.get("pubkey")?.as_str()?;
    decode_digest_32(pk_b64).ok()
}

pub(crate) fn resolve_intro_party_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &SessionInner,
    party_item: &Item,
) -> Result<ResolvedIntroParty, String> {
    let entries = extract_assoc_entries(party_item)
        .ok_or_else(|| "introduce expects two SubverseIdentity (or Person) associations on the stack.".to_string())?;
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default();

    if t.eq_ignore_ascii_case("Person") {
        let person_id = entries
            .get("id")
            .and_then(item_as_str)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "Person record is missing [id].".to_string())?;
        let person_name = entries
            .get("name")
            .and_then(item_as_str)
            .unwrap_or_else(|| person_id.clone());
        let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
        let contacts_refs: Vec<&str> = contacts_sids.iter().map(String::as_str).collect();
        let shared = kcats_db::open_shared_store(db_path)
            .map_err(|e| format!("failed opening store: {e:?}"))?;
        let store = shared.lock().map_err(|_| "store lock poisoned".to_string())?;

        let mut matched: Vec<(String, String)> = Vec::new();
        let mut seen_addrs: HashSet<String> = HashSet::new();
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT json_extract(si.properties, '$.address'),
                    COALESCE(json_extract(si.properties, '$.display_name'), si.name, '')
             FROM current_edges e
             JOIN current_nodes si ON (si.id = e.target_id OR si.id = e.source_id)
             WHERE (e.source_id = ?1 OR e.target_id = ?1)
               AND e.relation IN ('has_identity', 'identifies_as', 'belongs_to', 'identifies')
               AND si.type = 'SubverseIdentity'",
        ) {
            if let Ok(rows) = stmt.query_map([person_id.as_str()], |r| {
                Ok((
                    r.get::<_, Option<String>>(0)?.unwrap_or_default(),
                    r.get::<_, String>(1)?,
                ))
            }) {
                for row in rows.flatten() {
                    let (addr, dname) = row;
                    if addr.is_empty() || !seen_addrs.insert(addr.clone()) {
                        continue;
                    }
                    let trusted = addr == keys.root_address
                        || store
                            .verify_trust_path_multi(&keys.root_address, &addr, &contacts_refs, 6)
                            .map(|s| s.in_trust_path)
                            .unwrap_or(false);
                    if trusted {
                        matched.push((addr, dname));
                    }
                }
            }
        }
        drop(store);

        if matched.is_empty() {
            return Err(format!(
                "Person \"{person_name}\" has no linked trusted SubverseIdentity."
            ));
        }
        if matched.len() > 1 {
            return Err(format!(
                "Person \"{person_name}\" has {} linked SubverseIdentities — push a specific SubverseIdentity onto the stack to avoid cross-linking personas.",
                matched.len()
            ));
        }
        let (addr, dname) = matched.remove(0);
        let eff_name = if dname.trim().is_empty() {
            person_name
        } else {
            dname
        };
        let dh_pubkey = lookup_dh_pubkey_for_address(db_path, guard, &addr).ok_or_else(|| {
            format!("No X25519 encryption key known for SubverseIdentity {addr}.")
        })?;
        return Ok(ResolvedIntroParty {
            address: addr,
            display_name: eff_name,
            dh_pubkey,
        });
    }

    let address = entries
        .get("address")
        .or_else(|| entries.get("root_address"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            "introduce expects SubverseIdentity associations (with [address ...]) or unambiguously linked Person records.".to_string()
        })?;
    let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
    let contacts_refs: Vec<&str> = contacts_sids.iter().map(String::as_str).collect();
    let trusted = address == keys.root_address
        || kcats_db::open_shared_store(db_path)
            .ok()
            .and_then(|s| {
                s.lock().ok().and_then(|st| {
                    st.verify_trust_path_multi(&keys.root_address, &address, &contacts_refs, 6)
                        .ok()
                        .map(|tp| tp.in_trust_path)
                })
            })
            .unwrap_or(false)
        || guard.contacts.contains_key(&address);
    if !trusted {
        return Err(format!("Identity {address} is not in your trusted contacts."));
    }
    let display_name = entries
        .get("display_name")
        .or_else(|| entries.get("name"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| guard.contacts.get(&address).map(|c| c.device_name.clone()))
        .unwrap_or_else(|| format!("Peer {}", &address[..8.min(address.len())]));
    let dh_pubkey = entries
        .get("dh_pubkey")
        .and_then(extract_bytes_32)
        .or_else(|| lookup_dh_pubkey_for_address(db_path, guard, &address))
        .ok_or_else(|| format!("No X25519 encryption key known for SubverseIdentity {address}."))?;

    Ok(ResolvedIntroParty {
        address,
        display_name,
        dh_pubkey,
    })
}

pub(crate) fn resolve_blob_ref_item_for_open(db_path: &Path, target: &Item) -> Result<Item, String> {
    let has_merkle = |e: &BTreeMap<String, Item>| {
        e.contains_key("merkle_root") || e.contains_key("merkle-root")
    };

    let lookup_id = match extract_assoc_entries(target) {
        Some(entries) => {
            if has_merkle(&entries) {
                return Ok(target.clone());
            }
            if let Some(blob_sub) = entries.get("blob") {
                if let Some(be) = extract_assoc_entries(blob_sub) {
                    if has_merkle(&be) {
                        return Ok(blob_sub.clone());
                    }
                }
            }
            entries
                .get("id")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        }
        None => item_as_str(target)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
    };

    let Some(target_id) = lookup_id else {
        return Err(
            "book-open expects a Blob, Book/File association with [merkle_root], or node ID string."
                .to_string(),
        );
    };

    let shared = kcats_db::open_shared_store(db_path)
        .map_err(|e| format!("failed opening GraphStore: {e:?}"))?;
    let guard = shared
        .lock()
        .map_err(|_| "GraphStore lock poisoned".to_string())?;

    if let Ok(root) = decode_digest_32(&target_id) {
        if let Ok(Some(bref)) = guard.blob_ref(&root) {
            return Ok(kcats_db::blob_ref_to_item(&bref));
        }
    }

    if let Ok(props_json) = guard.connection().query_row(
        "SELECT properties FROM current_nodes WHERE id = ?1 AND type = 'Blob' ORDER BY row_id DESC LIMIT 1",
        [target_id.as_str()],
        |r| r.get::<_, String>(0),
    ) {
        if let Some(item) = mapper::item_from_properties_json(&props_json) {
            return Ok(item);
        }
    }

    let edge_props: Option<String> = guard
        .connection()
        .query_row(
            "SELECT b.properties
             FROM current_edges e
             JOIN current_nodes b ON b.id = e.target_id
             WHERE e.source_id = ?1 AND e.relation = 'has_blob' AND b.type = 'Blob'
             ORDER BY b.row_id DESC LIMIT 1",
            [target_id.as_str()],
            |r| r.get::<_, String>(0),
        )
        .ok();
    drop(guard);

    if let Some(props_json) = edge_props {
        if let Some(item) = mapper::item_from_properties_json(&props_json) {
            return Ok(item);
        }
    }

    Err(format!("No CAS Blob found for target \"{target_id}\""))
}

pub(crate) fn spawn_os_external_viewer(path: &str) {
    if cfg!(test) || std::env::var_os("SUBVERSE_NO_SPAWN").is_some() {
        return;
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", path]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.spawn();
}

pub(crate) fn subverse_axiom_err(
    env: &mut Environment,
    op: &str,
    restore_bottom_to_top: Vec<Item>,
    msg: &str,
) {
    for it in restore_bottom_to_top {
        env.stack.push_front(it);
    }
    let items: [Item; 2] = [fit!("subverse"), op.to_string().fit()];
    let asked: List = List::derive_iter(items);
    env.stack.push_front(
        KcatsError::create(asked, msg, Option::<Item>::None).fit(),
    );
}

pub(crate) fn pop_tos(env: &mut Environment) -> Option<Item> {
    env.stack.pop_front()
}

pub(crate) fn axiom_vault(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "vault", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let guard = node.inner.lock().unwrap();
    let role_id = |r: &str| {
        guard
            .role_caps
            .get(r)
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| keys.derive_role_cap(r).stream_id)
    };
    let vault_assoc: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("Vault")),
        (fit!("id"), fit!("subverse_vault")),
        (fit!("name"), "Private Vault".to_string().fit()),
        (fit!("public_identity"), keys.root_address.clone().fit()),
        (fit!("vault_stream"), keys.vault_cap.stream_id.clone().fit()),
        (fit!("weaves_stream"), role_id("weaves").fit()),
        (fit!("contacts_stream"), role_id("contacts").fit()),
        (fit!("media_stream"), role_id("media").fit()),
        (fit!("settings_stream"), role_id("settings").fit()),
    ])
    .fit();
    drop(guard);
    env.stack.push_front(vault_assoc);
    StepResult::Done
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn send_brokered_introduction_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    party_a: &ResolvedIntroParty,
    party_b: &ResolvedIntroParty,
    note: Option<&str>,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    new_watchers: &mut Vec<(String, StreamReadCap, u64)>,
    touched_weaves: &mut Vec<String>,
) -> Result<(String, String), String> {
    if !keys.provisioned {
        return Err("Complete Getting Started key setup before introducing contacts.".to_string());
    }
    if party_a.address == party_b.address {
        return Err("Cannot introduce an identity to itself.".to_string());
    }
    if party_a.address == keys.root_address || party_b.address == keys.root_address {
        return Err("introduce expects two contacts other than yourself.".to_string());
    }

    let now_ms = now_epoch_ms();
    let nonce = seed::os_csprng_32()?;
    let inv_id_for_a = format!("inv_{}", hex::encode(&nonce[..8]));
    let inv_id_for_b = format!("inv_{}", hex::encode(&nonce[8..16]));
    let my_name = guard.public_identity.display_name.clone();
    let note_clean = note
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let build_invite = |inv_id: &str, subject: &ResolvedIntroParty| {
        let slots: Vec<Item> = guard
            .contacts
            .get(&subject.address)
            .map(|c| {
                c.known_device_slots
                    .iter()
                    .map(|s| s.clone().fit())
                    .collect()
            })
            .unwrap_or_default();
        let mut pairs = vec![
            (fit!("type"), fit!("IntroductionInvite")),
            (fit!("id"), inv_id.to_string().fit()),
            (fit!("introducer_address"), keys.root_address.clone().fit()),
            (fit!("introducer_name"), my_name.clone().fit()),
            (fit!("subject_address"), subject.address.clone().fit()),
            (
                fit!("subject_display_name"),
                subject.display_name.clone().fit(),
            ),
            (fit!("subject_dh_pubkey"), subject.dh_pubkey.to_vec().fit()),
            (
                fit!("public_profile_stream"),
                subject.address.clone().fit(),
            ),
            (fit!("sent_at"), Item::Int(now_ms)),
        ];
        if !slots.is_empty() {
            pairs.push((
                fit!("subject_device_slots"),
                List::derive_iter(slots).fit(),
            ));
        }
        if let Some(ref n) = note_clean {
            pairs.push((fit!("note"), n.clone().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    };

    let invite_to_a = build_invite(&inv_id_for_a, party_b);
    let invite_to_b = build_invite(&inv_id_for_b, party_a);

    let (wid_a, _, w_a) = ensure_peer_weave_locked(
        db_path,
        keys,
        guard,
        &party_a.address,
        &party_a.display_name,
        &party_a.dh_pubkey,
        None,
        None,
        writes,
    );
    new_watchers.extend(w_a);
    let (wid_b, _, w_b) = ensure_peer_weave_locked(
        db_path,
        keys,
        guard,
        &party_b.address,
        &party_b.display_name,
        &party_b.dh_pubkey,
        None,
        None,
        writes,
    );
    new_watchers.extend(w_b);

    guard
        .intro_statuses
        .insert(inv_id_for_a.clone(), "sent".to_string());
    guard
        .intro_statuses
        .insert(inv_id_for_b.clone(), "sent".to_string());

    if let Some((out_a, msg_a)) = append_outbound_item_to_weave(db_path, guard, &wid_a, invite_to_a)
    {
        writes.push((out_a, vec![msg_a]));
    }
    if let Some((out_b, msg_b)) = append_outbound_item_to_weave(db_path, guard, &wid_b, invite_to_b)
    {
        writes.push((out_b, vec![msg_b]));
    }
    if !touched_weaves.contains(&wid_a) {
        touched_weaves.push(wid_a);
    }
    if !touched_weaves.contains(&wid_b) {
        touched_weaves.push(wid_b);
    }

    Ok((inv_id_for_a, inv_id_for_b))
}

pub(crate) fn axiom_weave_pipe(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "weave-pipe", Vec::new(), "weave-pipe requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weave-pipe", vec![raw_wid], &msg);
            return StepResult::Done;
        }
    };
    let wid = item_as_str(&raw_wid).unwrap_or_default();
    let pipe_res = {
        let guard = node.inner.lock().unwrap();
        if let Some(resolved_wid) = lookup_weave_id_for_active(&guard, &wid) {
            if let Err(msg) =
                ensure_weave_writable_by_active(&guard, &guard.active_root_address, &resolved_wid)
            {
                Err(msg)
            } else {
                guard
                    .weaves
                    .get(&resolved_wid)
                    .filter(|w| w.summary.has_local_input)
                    .and_then(|w| w.local_input_pipe.clone())
                    .ok_or_else(|| format!("Unknown or read-only weave: \"{wid}\""))
            }
        } else {
            Err(format!("Unknown or read-only weave: \"{wid}\""))
        }
    };
    match pipe_res {
        Ok(pipe) => env.stack.push_front(Item::Handoff(Box::new(pipe))),
        Err(msg) => subverse_axiom_err(env, "weave-pipe", vec![raw_wid], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_jobs(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "jobs", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let guard = node.inner.lock().unwrap();
    let mut rows: Vec<Item> = Vec::new();
    for (name, j_item) in guard.jobs.iter() {
        if let Item::Task(t) = j_item {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                (fit!("type"), fit!("Job")),
                (fit!("kind"), fit!("bg")),
                (fit!("name"), name.clone().fit()),
                (fit!("task_id"), (t.id as i64).fit()),
                (fit!("status"), t.status_str().to_string().fit()),
                (fit!("label"), t.label.clone().fit()),
                (fit!("task"), Item::Task(t.clone())),
            ];
            if let Ok(g) = t.last_error.lock() {
                if let Some(err) = g.as_ref() {
                    pairs.push((fit!("error"), err.emit().fit()));
                }
            }
            rows.push(assoc::Association::derive_iter(pairs).fit());
        }
    }
    for wid in &guard.weave_order {
        let Some(w) = guard.weaves.get(wid) else {
            continue;
        };
        if let Some(Item::Task(ref t)) = w.task_handle {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                (fit!("type"), fit!("Job")),
                (fit!("kind"), fit!("weave")),
                (fit!("weave_id"), w.summary.weave_id.clone().fit()),
                (fit!("name"), w.summary.title.clone().fit()),
                (fit!("task_id"), (t.id as i64).fit()),
                (fit!("status"), t.status_str().to_string().fit()),
                (fit!("label"), t.label.clone().fit()),
                (fit!("task"), Item::Task(t.clone())),
            ];
            if let Ok(g) = t.last_error.lock() {
                if let Some(err) = g.as_ref() {
                    pairs.push((fit!("error"), err.emit().fit()));
                }
            }
            rows.push(assoc::Association::derive_iter(pairs).fit());
        }
    }
    drop(guard);
    env.stack.push_front(List::derive_iter(rows).fit());
    StepResult::Done
}

pub(crate) fn axiom_stop(env: &mut Environment) -> StepResult {
    let Some(raw_name) = pop_tos(env) else {
        subverse_axiom_err(env, "stop", Vec::new(), "stop requires a job or weave name string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "stop", vec![raw_name], &msg);
            return StepResult::Done;
        }
    };
    let name = item_as_str(&raw_name).unwrap_or_default();
    let (stopped, updated_wid) = {
        let mut guard = node.inner.lock().unwrap();
        if let Some(Item::Task(t)) = guard.jobs.remove(&name) {
            t.halt();
            drop(t);
            (true, None)
        } else if let Some(wid) = lookup_weave_id_flexible(&guard.weaves, &name) {
            let cat_defaults = guard.category_defaults.clone();
            if let Some(w) = guard.weaves.get_mut(&wid) {
                if let Some(Item::Task(ref t)) = w.task_handle {
                    let halted = t.halt();
                    sync_weave_notify_summary(w, &cat_defaults);
                    (halted, if halted { Some(wid) } else { None })
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        } else {
            (false, None)
        }
    };
    if let Some(wid) = updated_wid {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    env.stack.push_front(stopped.fit());
    StepResult::Done
}

pub(crate) fn axiom_notify_policy(env: &mut Environment) -> StepResult {
    let Some(raw_query) = pop_tos(env) else {
        subverse_axiom_err(env, "notify-policy", Vec::new(), "notify-policy requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "notify-policy", vec![raw_query], &msg);
            return StepResult::Done;
        }
    };
    let query = item_as_str(&raw_query).unwrap_or_default();
    let eff_res = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_flexible(&guard.weaves, &query)
            .ok_or_else(|| format!("Unknown weave: \"{query}\""))
            .map(|wid| {
                guard
                    .weaves
                    .get(&wid)
                    .map(|w| effective_notify_predicate_for_weave(w, &guard.category_defaults))
                    .unwrap_or_else(|| "[silent]".to_string())
            })
    };
    match eff_res.and_then(|eff| parse_notify_predicate_quotation(&eff).map(|(_, p)| p)) {
        Ok(pred_item) => env.stack.push_front(pred_item),
        Err(msg) => subverse_axiom_err(env, "notify-policy", vec![raw_query], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_notify_default(env: &mut Environment) -> StepResult {
    let (Some(pred_item), Some(raw_cat)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "notify-default", Vec::new(), "notify-default requires [program category]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "notify-default", vec![raw_cat, pred_item], &msg);
            return StepResult::Done;
        }
    };
    let cat_raw = item_as_str(&raw_cat).unwrap_or_default();
    let Some(cat) = parse_category_key(&cat_raw).filter(|c| *c != WeaveCategory::Workspace) else {
        subverse_axiom_err(
            env,
            "notify-default",
            vec![raw_cat, pred_item],
            &format!("Invalid notification category \"{cat_raw}\" (use dm, group, merchant, agent, or custom)."),
        );
        return StepResult::Done;
    };
    let raw_src = item_to_predicate_source(&pred_item);
    let canon = match parse_notify_predicate_quotation(&raw_src) {
        Ok((c, _)) => c,
        Err(msg) => {
            subverse_axiom_err(env, "notify-default", vec![raw_cat, pred_item], &msg);
            return StepResult::Done;
        }
    };
    let (touched, prefs_bytes) = {
        let mut guard = node.inner.lock().unwrap();
        guard.category_defaults.insert(cat, canon);
        let cat_defaults = guard.category_defaults.clone();
        let mut touched = Vec::new();
        for (wid, w) in guard.weaves.iter_mut() {
            if w.category == cat && w.explicit_notify_policy.is_none() {
                w.last_notify_error = None;
                sync_weave_notify_summary(w, &cat_defaults);
                touched.push(wid.clone());
            }
        }
        (touched, serialize_notify_prefs_bytes(&guard))
    };
    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
    }
    for wid in touched {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    env.stack.push_front(true.fit());
    StepResult::Done
}

pub(crate) fn axiom_respond_to(env: &mut Environment) -> StepResult {
    let (Some(payload), Some(target)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "respond-to", Vec::new(), "respond-to requires [payload target]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "respond-to", vec![target, payload], &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let res = (|| -> Result<Item, String> {
        let item_ref = build_item_ref_from_item(&target, &keys.root_address)?;
        let wire = serialize_for_conversation(payload.clone())?;
        let author_name = node.inner.lock().unwrap().public_identity.display_name.clone();
        let now_ms = now_epoch_ms();
        Ok(match extract_assoc_entries(&wire) {
            Some(pe) => {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = pe
                    .into_iter()
                    .filter(|(k, _)| k != "responds_to" && k != "reply_to")
                    .map(|(k, v)| (key_item_from_str(&k), v))
                    .collect();
                pairs.push((fit!("responds_to"), item_ref));
                assoc::Association::derive_iter(pairs).fit()
            }
            None => {
                let mut rand_id = [0u8; 8];
                let _ = getrandom::getrandom(&mut rand_id);
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("Comment")),
                    (fit!("id"), format!("resp_{}", hex::encode(rand_id)).fit()),
                    (fit!("author_id"), keys.root_address.fit()),
                    (fit!("author"), author_name.fit()),
                    (fit!("sent_at"), Item::Int(now_ms)),
                    (fit!("text"), wire),
                    (fit!("responds_to"), item_ref),
                ])
                .fit()
            }
        })
    })();
    match res {
        Ok(attached) => env.stack.push_front(attached),
        Err(msg) => subverse_axiom_err(env, "respond-to", vec![target, payload], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_cite(env: &mut Environment) -> StepResult {
    let (Some(target), Some(doc)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "cite", Vec::new(), "cite requires [target doc]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "cite", vec![doc, target], &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let res = (|| -> Result<Item, String> {
        let item_ref = build_item_ref_from_item(&target, &keys.root_address)?;
        let Some(doc_entries) = extract_assoc_entries(&doc) else {
            return Err("cite expects a Document or association on NoS.".to_string());
        };
        let mut existing: Vec<Item> = match doc_entries.get("citations") {
            Some(Item::List(l)) => l.iter().cloned().collect(),
            _ => Vec::new(),
        };
        existing.push(item_ref);
        let mut pairs: Vec<(assoc::KeyItem, Item)> = doc_entries
            .into_iter()
            .filter(|(k, _)| k != "citations")
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        pairs.push((fit!("citations"), List::derive_iter(existing).fit()));
        Ok(assoc::Association::derive_iter(pairs).fit())
    })();
    match res {
        Ok(updated) => env.stack.push_front(updated),
        Err(msg) => subverse_axiom_err(env, "cite", vec![doc, target], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_relations_query(env: &mut Environment, want_responses: bool) -> StepResult {
    let op = if want_responses { "responses" } else { "cited-by" };
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, op, Vec::new(), &format!("{op} requires a target"));
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, op, vec![target], &msg);
            return StepResult::Done;
        }
    };
    let Some(target_id) = mapper::canonical_target_id_for_item(&target) else {
        subverse_axiom_err(
            env,
            op,
            vec![target],
            "Expected an item with a canonical ID or stream_id.",
        );
        return StepResult::Done;
    };
    let list = {
        let guard = node.inner.lock().unwrap();
        let (responses, cited_by) = query_item_relations(&node.db_path, &target_id, &guard.weaves);
        if want_responses {
            responses
        } else {
            cited_by
        }
    };
    env.stack.push_front(List::derive_iter(list).fit());
    StepResult::Done
}

pub(crate) fn axiom_responses(env: &mut Environment) -> StepResult {
    axiom_relations_query(env, true)
}

pub(crate) fn axiom_cited_by(env: &mut Environment) -> StepResult {
    axiom_relations_query(env, false)
}

pub(crate) fn axiom_weave_items(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "weave-items", Vec::new(), "weave-items requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weave-items", vec![raw_wid], &msg);
            return StepResult::Done;
        }
    };
    let query = item_as_str(&raw_wid).unwrap_or_default();
    let res = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_flexible(&guard.weaves, &query)
            .ok_or_else(|| format!("Unknown weave: \"{query}\""))
            .map(|wid| {
                guard
                    .weaves
                    .get(&wid)
                    .map(|w| w.items.iter().map(|r| r.item.clone()).collect::<Vec<_>>())
                    .unwrap_or_default()
            })
    };
    match res {
        Ok(items) => env.stack.push_front(List::derive_iter(items).fit()),
        Err(msg) => subverse_axiom_err(env, "weave-items", vec![raw_wid], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_link_identity(env: &mut Environment) -> StepResult {
    let (Some(raw_dh), Some(raw_addr), Some(raw_wid)) = (pop_tos(env), pop_tos(env), pop_tos(env))
    else {
        subverse_axiom_err(
            env,
            "link-identity",
            Vec::new(),
            "link-identity requires [other_dh_secret other_address weave_id]",
        );
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "Complete Getting Started key setup before linking identities.",
            );
            return taken;
        }
        let wid_q = item_as_str(&raw_wid).unwrap_or_default();
        let other_addr = item_as_str(&raw_addr).unwrap_or_default().trim().to_string();
        let Some(other_dh_sk) = extract_bytes_32(&raw_dh) else {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "link-identity expects 32-byte other_dh_secret bytes.",
            );
            return taken;
        };
        if other_addr.is_empty() || other_addr == keys.root_address {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "link-identity expects another Subverse root address.",
            );
            return taken;
        }
        if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
            subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
            return taken;
        }
        if node.inner.lock().unwrap().personas_keys.contains_key(&other_addr) {
            if let Err(msg) = node.ensure_persona_root_published(&other_addr) {
                subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
                return taken;
            }
        }
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Item), String> {
                let wid = lookup_weave_id_for_active(&guard, &wid_q)
                    .ok_or_else(|| format!("Unknown weave: \"{wid_q}\""))?;
                ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)?;
                let (peer_root, peer_dh_pub) = {
                    let w = guard.weaves.get(&wid).unwrap();
                    if w.kind != WeaveKind::Peer {
                        return Err("link-identity requires a 1:1 peer DM weave.".to_string());
                    }
                    let (Some(pr), Some(pdh)) = (w.peer_root.clone(), w.peer_dh_pub) else {
                        return Err("Peer weave is missing peer identity/DH key.".to_string());
                    };
                    (pr, pdh)
                };
                let proof = intro::compute_dh_link_proof(
                    &other_dh_sk,
                    &peer_dh_pub,
                    &keys.root_address,
                    &other_addr,
                    &peer_root,
                );
                let link_id = format!("link_{}", hex::encode(&proof[..8]));
                let link_item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IdentityLinkProof")),
                    (fit!("id"), link_id.fit()),
                    (fit!("current_address"), keys.root_address.clone().fit()),
                    (fit!("linked_address"), other_addr.clone().fit()),
                    (fit!("peer_address"), peer_root.clone().fit()),
                    (fit!("proof"), proof.to_vec().fit()),
                    (fit!("sent_at"), Item::Int(now_epoch_ms())),
                ])
                .fit();
                let mut writes = Vec::new();
                if let Some((out_cap, msg_item)) =
                    append_outbound_item_to_weave(&node.db_path, &mut guard, &wid, link_item)
                {
                    writes.push((out_cap, vec![msg_item]));
                }
                if guard.personas_keys.contains_key(&other_addr) {
                    if let Some(w) = guard.weaves.get_mut(&wid) {
                        if !w.linked_local_roots.contains(&other_addr) {
                            w.linked_local_roots.push(other_addr.clone());
                        }
                    }
                    queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                }
                let summary = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IdentityLinkSent")),
                    (fit!("current_address"), keys.root_address.clone().fit()),
                    (fit!("linked_address"), other_addr.fit()),
                    (fit!("peer_address"), peer_root.fit()),
                ])
                .fit();
                Ok((guard.peer_assoc.clone(), writes, wid, summary))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, summary)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(summary);
            }
            Err(msg) => {
                subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
            }
        }
        taken
    }))
}

pub(crate) fn axiom_introduce(env: &mut Environment) -> StepResult {
    let (Some(raw_b), Some(raw_a)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "introduce", Vec::new(), "introduce requires [party-b party-a]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "introduce", vec![raw_a, raw_b], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "introduce",
                vec![raw_a, raw_b],
                "Complete Getting Started key setup before introducing contacts.",
            );
            return taken;
        }
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<
                (
                    Item,
                    Vec<(StreamWriteCap, Vec<Item>)>,
                    Vec<(String, StreamReadCap, u64)>,
                    Vec<String>,
                    Item,
                ),
                String,
            > {
                let party_a = resolve_intro_party_locked(&node.db_path, &keys, &guard, &raw_a)?;
                let party_b = resolve_intro_party_locked(&node.db_path, &keys, &guard, &raw_b)?;
                let mut writes = Vec::new();
                let mut watchers = Vec::new();
                let mut touched = Vec::new();
                send_brokered_introduction_locked(
                    &node.db_path,
                    &keys,
                    &mut guard,
                    &party_a,
                    &party_b,
                    None,
                    &mut writes,
                    &mut watchers,
                    &mut touched,
                )?;
                let summary: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IntroductionSent")),
                    (fit!("party_a"), party_a.address.fit()),
                    (fit!("party_b"), party_b.address.fit()),
                    (fit!("status"), fit!("sent")),
                ])
                .fit();
                Ok((guard.peer_assoc.clone(), writes, watchers, touched, summary))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, watchers, touched, summary)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                spawn_weave_input_watchers(&node, watchers);
                spawn_unwatched_contact_profiles(&node);
                for wid in touched {
                    node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                }
                taken.stack.push_front(summary);
            }
            Err(msg) => subverse_axiom_err(&mut taken, "introduce", vec![raw_a, raw_b], &msg),
        }
        taken
    }))
}

pub(crate) fn axiom_join_room(env: &mut Environment) -> StepResult {
    let Some(raw_rid) = pop_tos(env) else {
        subverse_axiom_err(env, "join-room", Vec::new(), "join-room requires a room name string");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "join-room", vec![raw_rid], &msg);
                return taken;
            }
        };
        let rid = item_as_str(&raw_rid).unwrap_or_default();
        if rid.trim().is_empty() {
            subverse_axiom_err(
                &mut taken,
                "join-room",
                vec![raw_rid],
                "join-room expects a non-empty room name string.",
            );
            return taken;
        }
        let keys = node.keys_snapshot();
        if keys.provisioned {
            if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
                subverse_axiom_err(&mut taken, "join-room", vec![raw_rid], &msg);
                return taken;
            }
        }
        let (peer_assoc, wid, pipe, created, watchers, writes) = {
            let mut guard = node.inner.lock().unwrap();
            let mut writes = Vec::new();
            let (wid, pipe, created, _cap_added, watchers) = ensure_group_weave_locked(
                &node.db_path,
                &keys,
                &mut guard,
                &rid,
                None,
                &mut writes,
            );
            (guard.peer_assoc.clone(), wid, pipe, created, watchers, writes)
        };
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_weave_input_watchers(&node, watchers);
        if created {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        taken.stack.push_front(Item::Handoff(Box::new(pipe)));
        taken
    }))
}

pub(crate) fn axiom_send_to(env: &mut Environment) -> StepResult {
    let (Some(payload), Some(raw_target)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "send-to", Vec::new(), "send-to requires [payload target]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        };
        let target = item_as_str(&raw_target).unwrap_or_default();
        let wire_item = match serialize_for_conversation(payload.clone()) {
            Ok(w) => w,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if keys.provisioned {
            if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        }
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let mut writes = Vec::new();
            if let Some(resolved_wid) = lookup_weave_id_for_active(&guard, &target) {
                if let Err(msg) =
                    ensure_weave_writable_by_active(&guard, &guard.active_root_address, &resolved_wid)
                {
                    Err(msg)
                } else if let Some(p) = guard
                    .weaves
                    .get(&resolved_wid)
                    .filter(|w| w.summary.has_local_input)
                    .and_then(|w| w.local_input_pipe.clone())
                {
                    Ok((guard.peer_assoc.clone(), p, None, Vec::new(), writes))
                } else {
                    Err(format!("Weave \"{target}\" does not accept local input."))
                }
            } else {
                let (wid, p, created, _cap_added, ws) = ensure_group_weave_locked(
                    &node.db_path,
                    &keys,
                    &mut guard,
                    &target,
                    None,
                    &mut writes,
                );
                Ok((
                    guard.peer_assoc.clone(),
                    p,
                    if created { Some(wid) } else { None },
                    ws,
                    writes,
                ))
            }
        };
        let (peer_assoc, pipe, created_wid, watchers, writes) = match prep {
            Ok(v) => v,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        };
        if let Some(ref tx) = pipe.sender {
            let _ = tx.send(wire_item);
        }
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_weave_input_watchers(&node, watchers);
        if let Some(wid) = created_wid {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        taken
    }))
}

pub(crate) fn axiom_notify_when(env: &mut Environment) -> StepResult {
    let (Some(pred_item), Some(raw_query)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "notify-when", Vec::new(), "notify-when requires [predicate weave_id]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "notify-when", vec![raw_query, pred_item], &msg);
                return taken;
            }
        };
        let query = item_as_str(&raw_query).unwrap_or_default();
        let keys = node.keys_snapshot();
        let raw_src = item_to_predicate_source(&pred_item);
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Option<Vec<u8>>), String> {
                let wid = lookup_weave_id_flexible(&guard.weaves, &query)
                    .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
                if guard
                    .weaves
                    .get(&wid)
                    .is_some_and(|w| w.category == WeaveCategory::Workspace)
                {
                    return Err("Personal Workspace notifications are always silent.".to_string());
                }
                let (canon, _) = parse_notify_predicate_quotation(&raw_src)?;
                let cat_defaults = guard.category_defaults.clone();
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.explicit_notify_policy = Some(canon.clone());
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &cat_defaults);
                }
                guard.persisted_weave_policies.insert(wid.clone(), canon);
                let mut writes = Vec::new();
                queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                let prefs = serialize_notify_prefs_bytes(&guard);
                Ok((guard.peer_assoc.clone(), writes, wid, prefs))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, prefs)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                if let Some(bytes) = prefs {
                    let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
                }
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(true.fit());
            }
            Err(msg) => subverse_axiom_err(&mut taken, "notify-when", vec![raw_query, pred_item], &msg),
        }
        taken
    }))
}

pub(crate) fn axiom_reset_notify(env: &mut Environment) -> StepResult {
    let Some(raw_query) = pop_tos(env) else {
        subverse_axiom_err(env, "reset-notify", Vec::new(), "reset-notify requires weave_id");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "reset-notify", vec![raw_query], &msg);
                return taken;
            }
        };
        let query = item_as_str(&raw_query).unwrap_or_default();
        let keys = node.keys_snapshot();
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Option<Vec<u8>>), String> {
                let wid = lookup_weave_id_flexible(&guard.weaves, &query)
                    .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
                if guard
                    .weaves
                    .get(&wid)
                    .is_some_and(|w| w.category == WeaveCategory::Workspace)
                {
                    return Err("Personal Workspace notifications are always silent.".to_string());
                }
                let cat_defaults = guard.category_defaults.clone();
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.explicit_notify_policy = None;
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &cat_defaults);
                }
                guard.persisted_weave_policies.remove(&wid);
                let mut writes = Vec::new();
                queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                let prefs = serialize_notify_prefs_bytes(&guard);
                Ok((guard.peer_assoc.clone(), writes, wid, prefs))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, prefs)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                if let Some(bytes) = prefs {
                    let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
                }
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(true.fit());
            }
            Err(msg) => subverse_axiom_err(&mut taken, "reset-notify", vec![raw_query], &msg),
        }
        taken
    }))
}

pub(crate) fn axiom_new_weave(env: &mut Environment) -> StepResult {
    let Some(spec_val) = pop_tos(env) else {
        subverse_axiom_err(env, "new-weave", Vec::new(), "new-weave requires a spec association");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-weave", vec![spec_val], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let (peer_assoc, weave_dict) = {
            let guard = node.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.weave_dict.clone())
        };
        let mut new_labels: HashMap<usize, String> = HashMap::new();
        let (mut instance, display_rx) = match launch_custom_weave_instance_async(
            &node.db_path,
            &peer_assoc,
            &weave_dict,
            &mut new_labels,
            &spec_val,
            keys.provisioned.then_some(keys.root_address.as_str()),
        )
        .await
        {
            Ok(res) => res,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-weave", vec![spec_val], &msg);
                return taken;
            }
        };
        let weave_id = instance.summary.weave_id.clone();
        let keys = node.keys_snapshot();
        let mut writes = Vec::new();
        {
            let mut guard = node.inner.lock().unwrap();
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
        }
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_weave_display_pump(Arc::downgrade(&node), weave_id.clone(), display_rx);
        spawn_weave_local_input_pumps(&node);
        node.host.on_event(NodeEvent::WeaveUpdated {
            weave_id: weave_id.clone(),
        });
        taken.stack.push_front(weave_id.fit());
        taken
    }))
}

pub(crate) fn axiom_bg(env: &mut Environment) -> StepResult {
    let (Some(a1), Some(a2)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "bg", Vec::new(), "bg requires a name and a Program/Task");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "bg", vec![a2, a1], &msg);
                return taken;
            }
        };
        let (name, target) = match (&a1, &a2) {
            (Item::String(s), other) => ((**s).clone(), other.clone()),
            (other, Item::String(s)) => ((**s).clone(), other.clone()),
            _ => {
                subverse_axiom_err(
                    &mut taken,
                    "bg",
                    vec![a2, a1],
                    "bg expects a job name String and a Program or Task pipe (e.g. \"pinger\" [ ... ] bg).",
                );
                return taken;
            }
        };
        let task_item = match target {
            Item::Task(t) => Item::Task(t),
            Item::Program(_) | Item::List(_) => {
                let mut launch_env = Environment {
                    stack: Default::default(),
                    program: Default::default(),
                    dictionary: taken.dictionary.clone(),
                };
                launch_env.stack.push_front(target);
                let _ = serialize::parse_input(&mut launch_env, "launch".to_string());
                launch_env = kcats_db::with_scoped_db_path(
                    node.db_path.clone(),
                    axiom::eval(launch_env),
                )
                .await;
                match launch_env.stack.pop_front() {
                    Some(Item::Task(t)) => Item::Task(t),
                    other => {
                        subverse_axiom_err(
                            &mut taken,
                            "bg",
                            vec![a2, a1],
                            &format!("Failed launching background job \"{name}\": {other:?}"),
                        );
                        return taken;
                    }
                }
            }
            _ => {
                subverse_axiom_err(
                    &mut taken,
                    "bg",
                    vec![a2, a1],
                    "bg expects a Program quotation `[ ... ]` or a running Task pipe.",
                );
                return taken;
            }
        };
        {
            let mut guard = node.inner.lock().unwrap();
            if let Some(Item::Task(old)) = guard.jobs.insert(name, task_item) {
                old.halt();
            }
        }
        taken
    }))
}

pub(crate) fn axiom_book_open(env: &mut Environment) -> StepResult {
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, "book-open", Vec::new(), "book-open requires a target");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "book-open", vec![target], &msg);
                return taken;
            }
        };
        let blob_ref_item = match resolve_blob_ref_item_for_open(&node.db_path, &target) {
            Ok(it) => it,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "book-open", vec![target], &msg);
                return taken;
            }
        };
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let file_item = match kcats_db::with_scoped_db_path(
            node.db_path.clone(),
            kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
        )
        .await
        {
            Ok(it) => it,
            Err(e) => {
                subverse_axiom_err(
                    &mut taken,
                    "book-open",
                    vec![target],
                    &format!("book-open failed: {e:?}"),
                );
                return taken;
            }
        };
        let Some(path_str) = item_as_str(&file_item) else {
            subverse_axiom_err(
                &mut taken,
                "book-open",
                vec![target],
                "blob-file did not return a filesystem path string",
            );
            return taken;
        };
        spawn_os_external_viewer(&path_str);
        taken.stack.push_front(path_str.fit());
        taken
    }))
}

pub(crate) fn axiom_ensure_stream(env: &mut Environment) -> StepResult {
    let Some(spec) = pop_tos(env) else {
        subverse_axiom_err(env, "ensure-stream", Vec::new(), "ensure-stream requires a key or spec association");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "ensure-stream", vec![spec], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "ensure-stream",
                vec![spec],
                "Complete key setup before calling ensure-stream.",
            );
            return taken;
        }
        if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
            subverse_axiom_err(&mut taken, "ensure-stream", vec![spec], &msg);
            return taken;
        }
        let open_opts_res = (|| -> Result<Item, String> {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = Vec::new();
            let mut has_secret = false;
            let mut has_lock = false;
            let mut has_signer = false;
            let mut has_share = false;
            let mut has_meta = false;
            let mut title_opt: Option<String> = None;
            let key_opt: Option<String>;

            if let Some(s) = item_as_str(&spec) {
                let clean = s.trim().to_string();
                if clean.is_empty() {
                    return Err("ensure-stream expects a non-empty stream key string.".to_string());
                }
                key_opt = Some(clean.clone());
                title_opt = Some(clean);
            } else if let Some(entries) = extract_assoc_entries(&spec) {
                key_opt = entries
                    .get("key")
                    .or_else(|| entries.get("role"))
                    .or_else(|| entries.get("id"))
                    .and_then(item_as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                for (k, v) in &entries {
                    match k.as_str() {
                        "key" | "role" | "id" => {}
                        "title" => {
                            title_opt = item_as_str(v).filter(|s| !s.trim().is_empty());
                        }
                        "secret" => {
                            has_secret = true;
                            pairs.push((fit!("secret"), v.clone()));
                        }
                        "lock" => {
                            has_lock = true;
                            pairs.push((fit!("lock"), v.clone()));
                        }
                        "signer" => {
                            has_signer = true;
                            pairs.push((fit!("signer"), v.clone()));
                        }
                        "share" => {
                            has_share = true;
                            pairs.push((fit!("share"), v.clone()));
                        }
                        "metadata" => {
                            has_meta = true;
                            if *v != Item::Nothing {
                                pairs.push((fit!("metadata"), v.clone()));
                            }
                        }
                        _ => {
                            pairs.push((key_item_from_str(k), v.clone()));
                        }
                    }
                }
            } else {
                return Err("ensure-stream expects a string key or spec association.".to_string());
            }

            if !has_secret {
                let key_str = key_opt.as_deref().ok_or_else(|| {
                    "ensure-stream spec association requires [key \"...\"] or [secret ...]".to_string()
                })?;
                let namespaced_key = if keys.persona_index == 0 {
                    key_str.to_string()
                } else {
                    format!("persona/{}/{key_str}", keys.persona_index)
                };
                let sec = hkdf_derive_32(
                    &keys.vault_master_secret,
                    b"subverse-ensure-stream-v1",
                    namespaced_key.as_bytes(),
                );
                pairs.push((fit!("secret"), sec.to_vec().fit()));
            }
            if !has_lock && !has_signer && !keys.deleg_lock_edn.is_empty() && !keys.deleg_signer_edn.is_empty() {
                if let (Some(l), Some(s)) = (
                    serialize::parse(keys.deleg_lock_edn.clone())
                        .ok()
                        .and_then(|mut x| x.pop_front()),
                    serialize::parse(keys.deleg_signer_edn.clone())
                        .ok()
                        .and_then(|mut x| x.pop_front()),
                ) {
                    pairs.push((fit!("lock"), l));
                    pairs.push((fit!("signer"), s));
                    pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
                    pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
                }
            }
            if !has_share {
                pairs.push((fit!("share"), true.fit()));
            }
            if !has_meta {
                if let Some(title) = title_opt.or(key_opt) {
                    let meta: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("StreamMeta")),
                        (fit!("title"), title.fit()),
                    ])
                    .fit();
                    pairs.push((fit!("metadata"), meta));
                }
            }
            Ok(assoc::Association::derive_iter(pairs).fit())
        })();

        let open_opts = match open_opts_res {
            Ok(o) => o,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "ensure-stream", vec![spec], &msg);
                return taken;
            }
        };
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        match kcats_p2p::with_scoped_writer_root(
            Some(keys.root_address.clone()),
            kcats_p2p::stream_open(peer_assoc, open_opts).into_future(),
        )
        .await
        {
            Ok(stream_in) => {
                if let Item::StreamIn(ref s_in) = stream_in {
                    grant_stream_to_persona(&node.db_path, &keys.root_address, &s_in.stream_id);
                }
                taken.stack.push_front(stream_in);
            }
            Err(e) => subverse_axiom_err(
                &mut taken,
                "ensure-stream",
                vec![spec],
                &format!("ensure-stream failed: {e:?}"),
            ),
        }
        taken
    }))
}

pub(crate) fn axiom_public_stream(env: &mut Environment) -> StepResult {
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "public-stream", Vec::new(), &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned || keys.device_slot_hex.is_empty() {
            subverse_axiom_err(
                &mut taken,
                "public-stream",
                Vec::new(),
                "Complete key setup before opening public-stream.",
            );
            return taken;
        }
        if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
            subverse_axiom_err(&mut taken, "public-stream", Vec::new(), &msg);
            return taken;
        }
        let prof_sid =
            derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let meta: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("StreamMeta")),
            (fit!("title"), "Public Profile".to_string().fit()),
        ])
        .fit();
        let mut p_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), prof_sid.clone().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("provide"), true.fit()),
            (fit!("skip-unchanged"), true.fit()),
            (fit!("metadata"), meta),
        ];
        if !keys.deleg_lock_edn.is_empty() && !keys.deleg_signer_edn.is_empty() {
            if let (Some(l), Some(s)) = (
                serialize::parse(keys.deleg_lock_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
                serialize::parse(keys.deleg_signer_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
            ) {
                p_pairs.push((fit!("lock"), l));
                p_pairs.push((fit!("signer"), s));
                p_pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
                p_pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
            }
        } else {
            let prof_sec = hkdf_derive_32(
                &keys.root_id_bytes,
                b"subverse-profile-stream-v1",
                keys.device_slot_hex.as_bytes(),
            );
            p_pairs.push((fit!("secret"), prof_sec.to_vec().fit()));
        }
        let p_opts: Item = assoc::Association::derive_iter(p_pairs).fit();
        let opened = match kcats_p2p::with_scoped_writer_root(
            Some(keys.root_address.clone()),
            kcats_p2p::stream_open(peer_assoc, p_opts).into_future(),
        )
        .await
        {
            Ok(it) => {
                grant_stream_to_persona(&node.db_path, &keys.root_address, &prof_sid);
                it
            }
            Err(e) => {
                subverse_axiom_err(
                    &mut taken,
                    "public-stream",
                    Vec::new(),
                    &format!("public-stream failed: {e:?}"),
                );
                return taken;
            }
        };
        spawn_own_profile_slot_watcher(&node, &keys.device_slot_hex);
        sync_profile_slots_async(&node).await;
        taken.stack.push_front(opened);
        taken
    }))
}

pub(crate) fn axiom_follow(env: &mut Environment) -> StepResult {
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, "follow", Vec::new(), "follow requires a root address or stream capability");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "follow", vec![target], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();

        let root_target: Option<(String, [u8; 32], Option<String>)> = if let Some(s) = item_as_str(&target) {
            let clean = s.trim().to_string();
            decode_digest_32(&clean).ok().map(|b| (clean, b, None))
        } else if let Some(e) = extract_assoc_entries(&target) {
            let is_stream_cap = e.contains_key("pubkey") && e.contains_key("id");
            if !is_stream_cap {
                e.get("address")
                    .or_else(|| e.get("root_address"))
                    .and_then(item_as_str)
                    .map(|s| s.trim().to_string())
                    .and_then(|addr| {
                        decode_digest_32(&addr).ok().map(|b| {
                            let label = e
                                .get("display_name")
                                .or_else(|| e.get("name"))
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty());
                            (addr, b, label)
                        })
                    })
            } else {
                None
            }
        } else {
            None
        };

        if let Some((target_root, target_root_bytes, label_hint)) = root_target {
            if !keys.provisioned {
                subverse_axiom_err(
                    &mut taken,
                    "follow",
                    vec![target],
                    "Complete key setup before following identities.",
                );
                return taken;
            }
            if target_root == keys.root_address {
                subverse_axiom_err(
                    &mut taken,
                    "follow",
                    vec![target],
                    "Cannot follow your own Subverse root address.",
                );
                return taken;
            }

            let root_spec: Item = assoc::Association::derive_iter([
                (fit!("id"), target_root.clone().fit()),
                (fit!("script-hash"), target_root_bytes.to_vec().fit()),
                (fit!("root-id"), target_root_bytes.to_vec().fit()),
                (fit!("kind"), fit!("root")),
                (fit!("encrypted"), false.fit()),
                (fit!("share"), true.fit()),
                (fit!("timeout-ms"), Item::Int(4000)),
            ])
            .fit();
            let _ = kcats_p2p::stream_follow(peer_assoc.clone(), root_spec.clone())
                .into_future()
                .await;
            sync_stream_spec_with_retry(&peer_assoc, &node.db_path, &target_root, root_spec, false)
                .await;
            if kcats_db::current_scoped_persona_root().is_none() {
                grant_stream_to_persona(&node.db_path, &keys.root_address, &target_root);
            }

            let dht_key = profile_slots_dht_key(&target_root_bytes);
            let mut dht_slots: Vec<String> = Vec::new();
            for attempt in 0..8 {
                dht_slots = dht_get_bytes_async(&peer_assoc, &dht_key)
                    .await
                    .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
                    .map(|p| sanitize_slot_list(p.slots))
                    .unwrap_or_default();
                if !dht_slots.is_empty() {
                    break;
                }
                if attempt < 7 {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }

            for slot in &dht_slots {
                let prof_sid = derive_profile_stream_id_for_slot(&target_root_bytes, slot);
                let cap = StreamReadCap {
                    stream_id: prof_sid.clone(),
                    pubkey: target_root_bytes,
                    script_hash: Some(target_root_bytes),
                    root_id: Some(target_root_bytes),
                    key: None,
                    secret: None,
                };
                let _ = register_read_cap_in_store(&node.db_path, &cap);
                let prof_spec: Item = assoc::Association::derive_iter([
                    (fit!("id"), prof_sid.clone().fit()),
                    (fit!("pubkey"), target_root_bytes.to_vec().fit()),
                    (fit!("script-hash"), target_root_bytes.to_vec().fit()),
                    (fit!("root-id"), target_root_bytes.to_vec().fit()),
                    (fit!("encrypted"), false.fit()),
                    (fit!("share"), true.fit()),
                    (fit!("timeout-ms"), Item::Int(4000)),
                ])
                .fit();
                let _ = kcats_p2p::stream_follow(peer_assoc.clone(), prof_spec.clone())
                    .into_future()
                    .await;
                sync_stream_spec_with_retry(&peer_assoc, &node.db_path, &prof_sid, prof_spec, false)
                    .await;
                if kcats_db::current_scoped_persona_root().is_none() {
                    grant_stream_to_persona(&node.db_path, &keys.root_address, &prof_sid);
                }
                spawn_public_profile_slot_watcher(&node, &target_root, target_root_bytes, slot);
            }

            let mut label = label_hint.unwrap_or_default();
            let mut found_dh: Option<[u8; 32]> = None;
            let (root_items, _) = read_stream_with_frontier(&node.db_path, &target_root);
            for it in &root_items {
                if let Some(e) = extract_assoc_entries(it) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity")
                        && label.is_empty()
                    {
                        if let Some(dn) = e
                            .get("display_name")
                            .or_else(|| e.get("name"))
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            label = dn;
                        }
                    } else if e.get("type").and_then(item_as_str).as_deref()
                        == Some("DiffieHellmanKey")
                    {
                        if let Some(dh) = e.get("pubkey").and_then(extract_bytes_32) {
                            found_dh = Some(dh);
                        }
                    }
                }
            }
            if label.is_empty() {
                label = format!("Peer {}", &target_root[..8.min(target_root.len())]);
            }

            let now = now_epoch_ms();
            let mut writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
            let merged_slots: Vec<String> = {
                let mut guard = node.inner.lock().unwrap();
                let dh_pk = found_dh
                    .or_else(|| lookup_dh_pubkey_for_address(&node.db_path, &guard, &target_root))
                    .unwrap_or([0u8; 32]);
                let mut slots = guard
                    .contacts
                    .get(&target_root)
                    .map(|c| c.known_device_slots.clone())
                    .unwrap_or_default();
                for s in &dht_slots {
                    if !slots.contains(s) {
                        slots.push(s.clone());
                    }
                }
                let self_name = guard.public_identity.display_name.clone();
                queue_role_write(
                    &keys,
                    &mut guard,
                    "contacts",
                    build_trusted_identity_node_item(&keys.root_address, &self_name),
                    &mut writes,
                );
                queue_role_write(
                    &keys,
                    &mut guard,
                    "contacts",
                    build_trusted_identity_node_item(&target_root, &label),
                    &mut writes,
                );
                queue_role_write(
                    &keys,
                    &mut guard,
                    "contacts",
                    build_introduced_edge_item(
                        &keys.root_address,
                        &target_root,
                        "follow",
                        IntroPolicy::Off,
                        &label,
                        now,
                    ),
                    &mut writes,
                );
                let c_info = PeerContactInfo {
                    root_address: target_root.clone(),
                    device_name: label,
                    dh_pubkey: dh_pk,
                    author_pubkey: None,
                    known_device_slots: slots.clone(),
                    last_seen_ms: now,
                };
                guard
                    .persona_contacts
                    .entry(keys.root_address.clone())
                    .or_default()
                    .insert(target_root.clone(), c_info.clone());
                if keys.root_address == guard.active_root_address {
                    guard.contacts.insert(target_root.clone(), c_info);
                }

                let (new_env, new_sub_ns, new_extra_ns) = install_subverse_module(
                    guard.env.clone(),
                    &guard.peer_assoc,
                    &keys,
                    &guard.role_caps,
                    guard.subverse_module_ns.as_deref(),
                    &guard.extra_module_ns,
                    &guard.extra_modules,
                );
                guard.notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
                guard.weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);
                guard.env.dictionary = new_env.dictionary.clone();
                guard.subverse_module_ns = new_sub_ns;
                guard.extra_module_ns = new_extra_ns;
                taken.dictionary = new_env.dictionary;
                slots
            };
            flush_pending_writes_async(&peer_assoc, writes).await;
            spawn_public_profile_watcher(&node, &target_root);

            let slot_items: List = merged_slots.into_iter().map(|s| s.fit()).collect();
            let out: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("Followed")),
                (fit!("address"), target_root.fit()),
                (fit!("slots"), slot_items.fit()),
            ])
            .fit();
            taken.stack.push_front(out);
            return taken;
        }

        let followed_sid_opt = StreamReadCap::from_item(&target).map(|cap| {
            let _ = register_read_cap_in_store(&node.db_path, &cap);
            cap.stream_id
        });
        let norm = normalize_pairlist_spec(target.clone());
        if let Err(e) = kcats_p2p::stream_follow(peer_assoc.clone(), norm.clone())
            .into_future()
            .await
        {
            subverse_axiom_err(
                &mut taken,
                "follow",
                vec![target],
                &format!("follow stream failed: {e:?}"),
            );
            return taken;
        }
        if let Some(ref fsid) = followed_sid_opt {
            if kcats_db::current_scoped_persona_root().is_none() && keys.provisioned {
                grant_stream_to_persona(&node.db_path, &keys.root_address, fsid);
            }
        }
        match kcats_p2p::stream_sync(peer_assoc, norm).into_future().await {
            Ok(info) => taken.stack.push_front(info),
            Err(e) => subverse_axiom_err(
                &mut taken,
                "follow",
                vec![target],
                &format!("follow sync failed: {e:?}"),
            ),
        }
        taken
    }))
}

pub(crate) fn axiom_weave_task(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "weave-task", Vec::new(), "weave-task requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weave-task", vec![raw_wid], &msg);
            return StepResult::Done;
        }
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    let res = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_flexible(&guard.weaves, &wid_q)
            .map(|wid| {
                guard
                    .weaves
                    .get(&wid)
                    .and_then(|w| w.task_handle.clone())
                    .unwrap_or(Item::Nothing)
            })
    };
    match res {
        Some(task_item) => env.stack.push_front(task_item),
        None => subverse_axiom_err(
            env,
            "weave-task",
            vec![raw_wid],
            &format!("Unknown weave: \"{wid_q}\""),
        ),
    }
    StepResult::Done
}

pub(crate) fn axiom_weaves(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weaves", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let guard = node.inner.lock().unwrap();
    let mut rows: Vec<Item> = Vec::new();
    for wid in &guard.weave_order {
        let Some(w) = guard.weaves.get(wid) else {
            continue;
        };
        let running = if w.is_paused || w.kind == WeaveKind::Workspace {
            false
        } else if let Some(Item::Task(ref t)) = w.task_handle {
            t.status_str() == "running"
        } else {
            true
        };
        let status_str = if w.is_paused {
            "paused"
        } else if running {
            "active"
        } else {
            "stopped"
        };
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("WeaveInfo")),
            (fit!("weave_id"), w.summary.weave_id.clone().fit()),
            (fit!("title"), w.summary.title.clone().fit()),
            (fit!("icon"), w.summary.avatar_glyph.clone().fit()),
            (fit!("status"), status_str.to_string().fit()),
            (fit!("running?"), running.fit()),
            (fit!("paused?"), w.is_paused.fit()),
            (fit!("hidden?"), w.is_hidden.fit()),
            (fit!("local-input?"), w.summary.has_local_input.fit()),
        ];
        if let Some(ref bid) = w.battery_id {
            pairs.push((fit!("battery_id"), bid.clone().fit()));
        }
        if let Some(Item::Task(ref t)) = w.task_handle {
            pairs.push((fit!("task"), Item::Task(t.clone())));
        }
        rows.push(assoc::Association::derive_iter(pairs).fit());
    }
    drop(guard);
    env.stack.push_front(List::derive_iter(rows).fit());
    StepResult::Done
}

pub(crate) fn axiom_batteries(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "batteries", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let guard = node.inner.lock().unwrap();
    let rows: Vec<Item> = build_starter_weaves_list(&guard)
        .into_iter()
        .map(|b| {
            assoc::Association::derive_iter([
                (fit!("type"), fit!("StarterWeave")),
                (fit!("battery_id"), b.battery_id.fit()),
                (fit!("weave_id"), b.weave_id.fit()),
                (fit!("title"), b.title.fit()),
                (fit!("icon"), b.icon.fit()),
                (fit!("description"), b.description.fit()),
                (fit!("default_enabled"), b.default_enabled.fit()),
                (fit!("installed"), b.installed.fit()),
                (fit!("enabled"), b.installed.fit()),
                (fit!("program_source"), b.program_source.fit()),
            ])
            .fit()
        })
        .collect();
    drop(guard);
    env.stack.push_front(List::derive_iter(rows).fit());
    StepResult::Done
}

pub(crate) fn run_weave_lifecycle_axiom<F>(
    env: &mut Environment,
    op_name: &'static str,
    raw_arg: Item,
    f: F,
) -> StepResult
where
    F: FnOnce(
            &Path,
            &NodeKeys,
            &mut SessionInner,
            &mut Vec<(StreamWriteCap, Vec<Item>)>,
            &mut Vec<(String, flume::Receiver<Item>)>,
            &mut Vec<(String, StreamReadCap, u64)>,
            &mut Vec<String>,
            &mut bool,
        ) -> Result<Item, String>
        + Send
        + 'static,
{
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, op_name, vec![raw_arg], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let (res, peer_assoc, writes, display_pumps, new_watchers, touched_weaves, prefs_bytes) = {
            let mut guard = node.inner.lock().unwrap();
            let mut writes = Vec::new();
            let mut display_pumps = Vec::new();
            let mut new_watchers = Vec::new();
            let mut touched_weaves = Vec::new();
            let mut prefs_dirty = false;
            let res = f(
                &node.db_path,
                &keys,
                &mut guard,
                &mut writes,
                &mut display_pumps,
                &mut new_watchers,
                &mut touched_weaves,
                &mut prefs_dirty,
            );
            let prefs_bytes = if prefs_dirty {
                serialize_notify_prefs_bytes(&guard)
            } else {
                None
            };
            (
                res,
                guard.peer_assoc.clone(),
                writes,
                display_pumps,
                new_watchers,
                touched_weaves,
                prefs_bytes,
            )
        };
        flush_pending_writes_async(&peer_assoc, writes).await;
        if let Some(bytes) = prefs_bytes {
            let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }
        for (pwid, rx) in display_pumps {
            spawn_weave_display_pump(Arc::downgrade(&node), pwid, rx);
        }
        spawn_weave_input_watchers(&node, new_watchers);
        spawn_weave_local_input_pumps(&node);
        spawn_unwatched_contact_profiles(&node);
        for wid in touched_weaves {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        match res {
            Ok(item) => taken.stack.push_front(item),
            Err(msg) => subverse_axiom_err(&mut taken, op_name, vec![raw_arg], &msg),
        }
        taken
    }))
}

pub(crate) fn axiom_pause_weave(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "pause-weave", Vec::new(), "pause-weave requires a weave_id string");
        return StepResult::Done;
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "pause-weave", raw_wid, move |_, keys, guard, writes, _, _, touched, _| {
        pause_weave_locked(keys, guard, &wid_q, writes, touched).map(|_| true.fit())
    })
}

pub(crate) fn axiom_resume_weave(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "resume-weave", Vec::new(), "resume-weave requires a weave_id string");
        return StepResult::Done;
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "resume-weave", raw_wid, move |db_path, keys, guard, writes, pumps, watchers, touched, _| {
        resume_weave_locked(db_path, keys, guard, &wid_q, writes, pumps, watchers, touched)
            .map(|_| true.fit())
    })
}

pub(crate) fn axiom_hide_weave(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "hide-weave", Vec::new(), "hide-weave requires a weave_id string");
        return StepResult::Done;
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "hide-weave", raw_wid, move |_, keys, guard, writes, _, _, touched, _| {
        set_weave_hidden_locked(keys, guard, &wid_q, true, writes, touched).map(|_| true.fit())
    })
}

pub(crate) fn axiom_show_weave(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "show-weave", Vec::new(), "show-weave requires a weave_id string");
        return StepResult::Done;
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "show-weave", raw_wid, move |_, keys, guard, writes, _, _, touched, _| {
        set_weave_hidden_locked(keys, guard, &wid_q, false, writes, touched).map(|_| true.fit())
    })
}

pub(crate) fn axiom_delete_weave(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "delete-weave", Vec::new(), "delete-weave requires a weave_id string");
        return StepResult::Done;
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "delete-weave", raw_wid, move |_, keys, guard, writes, _, _, touched, prefs_dirty| {
        delete_weave_locked(keys, guard, &wid_q, writes, touched, prefs_dirty).map(|_| true.fit())
    })
}

pub(crate) fn axiom_enable_battery(env: &mut Environment) -> StepResult {
    let Some(raw_bid) = pop_tos(env) else {
        subverse_axiom_err(env, "enable-battery", Vec::new(), "enable-battery requires a battery_id string");
        return StepResult::Done;
    };
    let bid_q = item_as_str(&raw_bid).unwrap_or_default();
    run_weave_lifecycle_axiom(env, "enable-battery", raw_bid, move |db_path, keys, guard, writes, pumps, _, touched, _| {
        enable_battery_weave_locked(db_path, keys, guard, &bid_q, writes, pumps, touched)
            .map(|wid| wid.fit())
    })
}

pub(crate) fn axiom_new_stream(env: &mut Environment) -> StepResult {
    let Some(raw_meta) = pop_tos(env) else {
        subverse_axiom_err(env, "new-stream", Vec::new(), "new-stream requires a title string or metadata association");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-stream", vec![raw_meta], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if keys.provisioned {
            if let Err(msg) = node.ensure_persona_root_published(&keys.root_address) {
                subverse_axiom_err(&mut taken, "new-stream", vec![raw_meta], &msg);
                return taken;
            }
        }
        let meta_res = if let Some(title) = item_as_str(&raw_meta) {
            Ok(assoc::Association::derive_iter([
                (fit!("type"), fit!("StreamMeta")),
                (fit!("title"), title.fit()),
            ])
            .fit())
        } else if let Some(entries) = extract_assoc_entries(&raw_meta) {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                .iter()
                .map(|(k, v)| (key_item_from_str(k), v.clone()))
                .collect();
            if !entries.contains_key("type") {
                pairs.insert(0, (fit!("type"), fit!("StreamMeta")));
            }
            Ok(assoc::Association::derive_iter(pairs).fit())
        } else {
            Err("new-stream expects a title string or metadata association.".to_string())
        };
        let meta_assoc = match meta_res {
            Ok(m) => m,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-stream", vec![raw_meta], &msg);
                return taken;
            }
        };
        let mut opts_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("share"), true.fit()),
            (fit!("metadata"), meta_assoc),
        ];
        if keys.provisioned && !keys.deleg_lock_edn.is_empty() && !keys.deleg_signer_edn.is_empty() {
            if let (Some(l), Some(s)) = (
                serialize::parse(keys.deleg_lock_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
                serialize::parse(keys.deleg_signer_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
            ) {
                opts_pairs.push((fit!("lock"), l));
                opts_pairs.push((fit!("signer"), s));
                opts_pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
                opts_pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
            }
        }
        let open_opts = assoc::Association::derive_iter(opts_pairs).fit();
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let writer_scope = keys.provisioned.then(|| keys.root_address.clone());
        match kcats_p2p::with_scoped_writer_root(
            writer_scope,
            kcats_p2p::stream_open(peer_assoc, open_opts).into_future(),
        )
        .await
        {
            Ok(stream_in) => {
                if keys.provisioned {
                    if let Item::StreamIn(ref s_in) = stream_in {
                        grant_stream_to_persona(&node.db_path, &keys.root_address, &s_in.stream_id);
                    }
                }
                taken.stack.push_front(stream_in);
            }
            Err(e) => subverse_axiom_err(
                &mut taken,
                "new-stream",
                vec![raw_meta],
                &format!("new-stream failed: {e:?}"),
            ),
        }
        taken
    }))
}

pub(crate) fn axiom_my_identities(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "my-identities", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let personas = node.personas();
    let list: List = {
        let guard = node.inner.lock().unwrap();
        personas
            .iter()
            .map(|info| persona_info_to_item_with_guard(&guard, info))
            .collect()
    };
    env.stack.push_front(Item::List(Box::new(list)));
    StepResult::Done
}

fn extract_string_or_list(item: &Item) -> Result<Vec<String>, String> {
    match item {
        Item::String(s) => {
            let t = s.trim().to_string();
            Ok(if t.is_empty() { Vec::new() } else { vec![t] })
        }
        Item::List(list) => {
            let mut out = Vec::new();
            for el in list.iter() {
                let s = item_as_str(el).ok_or_else(|| {
                    "Expected string values in profile contact field list.".to_string()
                })?;
                let t = s.trim().to_string();
                if !t.is_empty() {
                    out.push(t);
                }
            }
            Ok(out)
        }
        other => item_as_str(other)
            .map(|s| {
                let t = s.trim().to_string();
                if t.is_empty() { Vec::new() } else { vec![t] }
            })
            .ok_or_else(|| "Expected a string or list of strings for profile field.".to_string()),
    }
}

fn parse_profile_field_kind(raw: &str) -> Result<(ProfileFieldKind, &'static str), String> {
    match raw.trim().to_lowercase().as_str() {
        "phone" | "tel" | "phonenumber" | "phone_number" => Ok((ProfileFieldKind::Phone, "Phone")),
        "email" | "emailaddress" | "email_address" => Ok((ProfileFieldKind::Email, "Email")),
        "org" | "organization" | "company" => {
            Ok((ProfileFieldKind::Organization, "Organization"))
        }
        "address" | "postal_address" | "postaladdress" | "adr" => {
            Ok((ProfileFieldKind::Address, "Address"))
        }
        other => Err(format!(
            "Unsupported profile field kind \"{other}\" (expected phone, email, org, or address)."
        )),
    }
}

fn parse_persona_profile_spec(
    node: &SubverseNode,
    spec: &Item,
    is_new_identity: bool,
) -> Result<(Option<String>, Option<String>, PersonaProfilePatch, bool), String> {
    if let Some(raw_str) = item_as_str(spec) {
        let trimmed = raw_str.trim();
        if trimmed.is_empty() {
            return Err("Profile label / vCard string cannot be empty.".to_string());
        }
        if trimmed.to_ascii_uppercase().contains("BEGIN:VCARD") {
            let mut draft = intro::build_profile_draft_from_vcard(trimmed);
            for f in &mut draft.fields {
                f.publish_public = true;
            }
            let name_opt = (!draft.display_name.trim().is_empty())
                .then(|| draft.display_name.trim().to_string());
            if is_new_identity && name_opt.is_none() {
                return Err("vCard for new-identity must include FN or N display name.".to_string());
            }
            let bio_opt = (!draft.bio.trim().is_empty()).then(|| draft.bio.trim().to_string());
            let ship_opt = (!draft.private_shipping_address.trim().is_empty())
                .then(|| draft.private_shipping_address.trim().to_string());
            let patch = PersonaProfilePatch {
                display_name: name_opt.clone(),
                avatar_glyph: None,
                bio: bio_opt,
                checked_fields: Some(draft.fields),
                avatar: None,
                clear_avatar: false,
                private_shipping_address: ship_opt,
            };
            return Ok((name_opt, None, patch, true));
        }
        let name = trimmed.to_string();
        let patch = PersonaProfilePatch {
            display_name: Some(name.clone()),
            ..Default::default()
        };
        return Ok((Some(name), None, patch, false));
    }

    let Some(e) = extract_assoc_entries(spec) else {
        return Err(
            "Expected a label string, vCard string, or [[name ...] [icon ...] [bio ...] [email ...] [phone ...] [org ...] [address ...]] association."
                .to_string(),
        );
    };

    let mut name_opt = e
        .get("name")
        .or_else(|| e.get("display_name"))
        .or_else(|| e.get("label"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let glyph_opt = e
        .get("icon")
        .or_else(|| e.get("avatar"))
        .or_else(|| e.get("glyph"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let mut bio_opt = e
        .get("bio")
        .or_else(|| e.get("note"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string());
    let clear_avatar = e
        .get("clear_avatar")
        .or_else(|| e.get("clear_avatar?"))
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let mut ship_opt = e
        .get("shipping_address")
        .or_else(|| e.get("private_shipping_address"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string());

    let vcard_str = e
        .get("vcard")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let has_vcard = vcard_str.is_some();
    let fields_item = e.get("fields");
    let email_item = e.get("email").or_else(|| e.get("emails"));
    let phone_item = e.get("phone").or_else(|| e.get("phones")).or_else(|| e.get("tel"));
    let org_item = e.get("org").or_else(|| e.get("organization"));
    let addr_item = e.get("address").or_else(|| e.get("postal_address"));
    let replace_flag = e
        .get("replace")
        .or_else(|| e.get("replace?"))
        .or_else(|| e.get("clear_fields"))
        .or_else(|| e.get("clear_fields?"))
        .map(mapper::item_as_bool)
        .unwrap_or(false);

    let checked_fields = if has_vcard
        || fields_item.is_some()
        || email_item.is_some()
        || phone_item.is_some()
        || org_item.is_some()
        || addr_item.is_some()
        || replace_flag
    {
        let mut base_fields: Vec<ProfileFieldItem> =
            if is_new_identity || replace_flag || has_vcard || fields_item.is_some() {
                Vec::new()
            } else {
                node.active_persona_profile_draft()
                    .fields
                    .into_iter()
                    .filter(|f| f.publish_public && !f.value.trim().is_empty())
                    .collect()
            };

        if let Some(ref vcf) = vcard_str {
            let draft = intro::build_profile_draft_from_vcard(vcf);
            if name_opt.is_none() && !draft.display_name.trim().is_empty() {
                name_opt = Some(draft.display_name.trim().to_string());
            }
            if bio_opt.is_none() && !draft.bio.trim().is_empty() {
                bio_opt = Some(draft.bio.trim().to_string());
            }
            if ship_opt.is_none() && !draft.private_shipping_address.trim().is_empty() {
                ship_opt = Some(draft.private_shipping_address.trim().to_string());
            }
            for mut f in draft.fields {
                f.publish_public = true;
                base_fields.push(f);
            }
        }

        if let Some(f_item) = fields_item {
            let Item::List(flist) = f_item else {
                return Err("[fields] must be a list of [[kind ...] [value ...]] associations.".to_string());
            };
            for elem in flist.iter() {
                let fe = extract_assoc_entries(elem).ok_or_else(|| {
                    "Each [fields] entry must be an association with [kind ...] and [value ...].".to_string()
                })?;
                let raw_kind = fe
                    .get("kind")
                    .or_else(|| fe.get("type"))
                    .and_then(item_as_str)
                    .ok_or_else(|| "Profile field entry is missing [kind].".to_string())?;
                let (kind, lbl) = parse_profile_field_kind(&raw_kind)?;
                let val = fe
                    .get("value")
                    .and_then(item_as_str)
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let pub_flag = fe
                    .get("public")
                    .or_else(|| fe.get("public?"))
                    .map(mapper::item_as_bool)
                    .unwrap_or(true);
                if !val.is_empty() {
                    base_fields.push(ProfileFieldItem {
                        kind,
                        label: lbl.to_string(),
                        value: val,
                        publish_public: pub_flag,
                    });
                }
            }
        }

        let overrides = [
            (email_item, ProfileFieldKind::Email, "Email"),
            (phone_item, ProfileFieldKind::Phone, "Phone"),
            (org_item, ProfileFieldKind::Organization, "Organization"),
            (addr_item, ProfileFieldKind::Address, "Address"),
        ];
        for (item_opt, kind, lbl) in overrides {
            let Some(item) = item_opt else {
                continue;
            };
            base_fields.retain(|f| f.kind != kind);
            for val in extract_string_or_list(item)? {
                base_fields.push(ProfileFieldItem {
                    kind,
                    label: lbl.to_string(),
                    value: val,
                    publish_public: true,
                });
            }
        }
        Some(base_fields)
    } else {
        None
    };

    let has_profile_details =
        bio_opt.is_some() || checked_fields.is_some() || ship_opt.is_some() || clear_avatar;
    let patch = PersonaProfilePatch {
        display_name: name_opt.clone(),
        avatar_glyph: glyph_opt.clone(),
        bio: bio_opt,
        checked_fields,
        avatar: None,
        clear_avatar,
        private_shipping_address: ship_opt,
    };
    Ok((name_opt, glyph_opt, patch, has_profile_details))
}

pub(crate) fn axiom_new_identity(env: &mut Environment) -> StepResult {
    let Some(spec) = pop_tos(env) else {
        subverse_axiom_err(env, "new-identity", Vec::new(), "new-identity requires a label string, vCard, or spec association");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "new-identity", vec![spec], &msg);
            return StepResult::Done;
        }
    };
    let (name_opt, glyph_opt, mut patch, has_profile_details) =
        match parse_persona_profile_spec(&node, &spec, true) {
            Ok(parsed) => parsed,
            Err(msg) => {
                subverse_axiom_err(env, "new-identity", vec![spec], &msg);
                return StepResult::Done;
            }
        };
    let label = match name_opt {
        Some(l) if !l.trim().is_empty() => l,
        _ => {
            subverse_axiom_err(env, "new-identity", vec![spec], "Persona label cannot be empty.");
            return StepResult::Done;
        }
    };
    patch.display_name = Some(label.clone());
    match node.create_named_persona(label, glyph_opt) {
        Ok(mut info) => {
            if has_profile_details {
                if let Err(msg) = node.apply_active_persona_profile_patch(patch) {
                    subverse_axiom_err(env, "new-identity", vec![spec], &msg);
                    return StepResult::Done;
                }
                info = node.active_persona();
            }
            let (new_dict, item) = {
                let guard = node.inner.lock().unwrap();
                (
                    guard.env.dictionary.clone(),
                    persona_info_to_item_with_guard(&guard, &info),
                )
            };
            env.dictionary = new_dict;
            env.stack.push_front(item);
        }
        Err(msg) => subverse_axiom_err(env, "new-identity", vec![spec], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_set_profile(env: &mut Environment) -> StepResult {
    let Some(spec) = pop_tos(env) else {
        subverse_axiom_err(
            env,
            "set-profile",
            Vec::new(),
            "set-profile requires a vCard, display name string, or profile association on ToS",
        );
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "set-profile", vec![spec], &msg);
            return StepResult::Done;
        }
    };
    let (_, _, patch, _) = match parse_persona_profile_spec(&node, &spec, false) {
        Ok(parsed) => parsed,
        Err(msg) => {
            subverse_axiom_err(env, "set-profile", vec![spec], &msg);
            return StepResult::Done;
        }
    };
    match node.apply_active_persona_profile_patch(patch) {
        Ok(_) => {
            let info = node.active_persona();
            let item = {
                let guard = node.inner.lock().unwrap();
                persona_info_to_item_with_guard(&guard, &info)
            };
            env.stack.push_front(item);
        }
        Err(msg) => subverse_axiom_err(env, "set-profile", vec![spec], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_new_anon(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "new-anon", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    match node.create_anonymous_persona(None) {
        Ok(info) => {
            let (new_dict, item) = {
                let guard = node.inner.lock().unwrap();
                (
                    guard.env.dictionary.clone(),
                    persona_info_to_item_with_guard(&guard, &info),
                )
            };
            env.dictionary = new_dict;
            env.stack.push_front(item);
        }
        Err(msg) => subverse_axiom_err(env, "new-anon", Vec::new(), &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_act_as(env: &mut Environment) -> StepResult {
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, "act-as", Vec::new(), "act-as requires a persona address or label string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "act-as", vec![target], &msg);
            return StepResult::Done;
        }
    };
    let q = item_as_str(&target).unwrap_or_default();
    match node.switch_active_persona_internal(&q) {
        Ok(info) => {
            let (new_dict, item) = {
                let guard = node.inner.lock().unwrap();
                (
                    guard.env.dictionary.clone(),
                    persona_info_to_item_with_guard(&guard, &info),
                )
            };
            env.dictionary = new_dict;
            env.stack.push_front(item);
        }
        Err(msg) => subverse_axiom_err(env, "act-as", vec![target], &msg),
    }
    StepResult::Done
}

pub(crate) fn axiom_unmask_as(env: &mut Environment) -> StepResult {
    let (Some(raw_target), Some(raw_wid)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "unmask-as", Vec::new(), "unmask-as requires [target-persona weave-id]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "unmask-as", vec![raw_wid, raw_target], &msg);
            return StepResult::Done;
        }
    };
    let wid_q = item_as_str(&raw_wid).unwrap_or_default();
    let target_q = item_as_str(&raw_target).unwrap_or_default();
    let outcome = node.link_local_persona_in_weave(wid_q.clone(), target_q.clone());
    if !outcome.ok {
        let msg = outcome
            .error_message
            .unwrap_or_else(|| "unmask-as failed".to_string());
        subverse_axiom_err(env, "unmask-as", vec![raw_wid, raw_target], &msg);
        return StepResult::Done;
    }
    let (owner_root, linked_root) = {
        let g = node.inner.lock().unwrap();
        let resolved_w = lookup_weave_id_for_active(&g, &wid_q).unwrap_or(wid_q);
        let owner = g
            .weaves
            .get(&resolved_w)
            .and_then(|w| w.owner_root.clone())
            .unwrap_or_else(|| g.active_root_address.clone());
        let linked = resolve_persona_root_by_query_locked(&g, &target_q).unwrap_or(target_q);
        (owner, linked)
    };
    let summary = assoc::Association::derive_iter([
        (fit!("type"), fit!("IdentityLinkSent")),
        (fit!("ok"), true.fit()),
        (fit!("current_address"), owner_root.fit()),
        (fit!("linked_address"), linked_root.fit()),
    ])
    .fit();
    env.stack.push_front(summary);
    StepResult::Done
}

pub(crate) static AXIOM_VAULT: Builtin = Builtin { f: &axiom_vault, name: "vault" };
pub(crate) static AXIOM_LINK_IDENTITY: Builtin = Builtin { f: &axiom_link_identity, name: "link-identity" };
pub(crate) static AXIOM_INTRODUCE: Builtin = Builtin { f: &axiom_introduce, name: "introduce" };
pub(crate) static AXIOM_WEAVE_PIPE: Builtin = Builtin { f: &axiom_weave_pipe, name: "weave-pipe" };
pub(crate) static AXIOM_WEAVE_TASK: Builtin = Builtin { f: &axiom_weave_task, name: "weave-task" };
pub(crate) static AXIOM_WEAVES: Builtin = Builtin { f: &axiom_weaves, name: "weaves" };
pub(crate) static AXIOM_PAUSE_WEAVE: Builtin = Builtin { f: &axiom_pause_weave, name: "pause-weave" };
pub(crate) static AXIOM_RESUME_WEAVE: Builtin = Builtin { f: &axiom_resume_weave, name: "resume-weave" };
pub(crate) static AXIOM_HIDE_WEAVE: Builtin = Builtin { f: &axiom_hide_weave, name: "hide-weave" };
pub(crate) static AXIOM_SHOW_WEAVE: Builtin = Builtin { f: &axiom_show_weave, name: "show-weave" };
pub(crate) static AXIOM_DELETE_WEAVE: Builtin = Builtin { f: &axiom_delete_weave, name: "delete-weave" };
pub(crate) static AXIOM_BATTERIES: Builtin = Builtin { f: &axiom_batteries, name: "batteries" };
pub(crate) static AXIOM_ENABLE_BATTERY: Builtin = Builtin { f: &axiom_enable_battery, name: "enable-battery" };
pub(crate) static AXIOM_JOIN_ROOM: Builtin = Builtin { f: &axiom_join_room, name: "join-room" };
pub(crate) static AXIOM_SEND_TO: Builtin = Builtin { f: &axiom_send_to, name: "send-to" };
pub(crate) static AXIOM_NEW_WEAVE: Builtin = Builtin { f: &axiom_new_weave, name: "new-weave" };
pub(crate) static AXIOM_BG: Builtin = Builtin { f: &axiom_bg, name: "bg" };
pub(crate) static AXIOM_JOBS: Builtin = Builtin { f: &axiom_jobs, name: "jobs" };
pub(crate) static AXIOM_STOP: Builtin = Builtin { f: &axiom_stop, name: "stop" };
pub(crate) static AXIOM_NOTIFY_WHEN: Builtin = Builtin { f: &axiom_notify_when, name: "notify-when" };
pub(crate) static AXIOM_RESET_NOTIFY: Builtin = Builtin { f: &axiom_reset_notify, name: "reset-notify" };
pub(crate) static AXIOM_NOTIFY_POLICY: Builtin = Builtin { f: &axiom_notify_policy, name: "notify-policy" };
pub(crate) static AXIOM_NOTIFY_DEFAULT: Builtin = Builtin { f: &axiom_notify_default, name: "notify-default" };
pub(crate) static AXIOM_RESPOND_TO: Builtin = Builtin { f: &axiom_respond_to, name: "respond-to" };
pub(crate) static AXIOM_CITE: Builtin = Builtin { f: &axiom_cite, name: "cite" };
pub(crate) static AXIOM_RESPONSES: Builtin = Builtin { f: &axiom_responses, name: "responses" };
pub(crate) static AXIOM_CITED_BY: Builtin = Builtin { f: &axiom_cited_by, name: "cited-by" };
pub(crate) static AXIOM_BOOK_OPEN: Builtin = Builtin { f: &axiom_book_open, name: "book-open" };
pub(crate) static AXIOM_ENSURE_STREAM: Builtin = Builtin { f: &axiom_ensure_stream, name: "ensure-stream" };
pub(crate) static AXIOM_PUBLIC_STREAM: Builtin = Builtin { f: &axiom_public_stream, name: "public-stream" };
pub(crate) static AXIOM_FOLLOW: Builtin = Builtin { f: &axiom_follow, name: "follow" };
pub(crate) static AXIOM_WEAVE_ITEMS: Builtin = Builtin { f: &axiom_weave_items, name: "weave-items" };
pub(crate) static AXIOM_NEW_STREAM: Builtin = Builtin { f: &axiom_new_stream, name: "new-stream" };
pub(crate) static AXIOM_MY_IDENTITIES: Builtin = Builtin { f: &axiom_my_identities, name: "my-identities" };
pub(crate) static AXIOM_NEW_IDENTITY: Builtin = Builtin { f: &axiom_new_identity, name: "new-identity" };
pub(crate) static AXIOM_SET_PROFILE: Builtin = Builtin { f: &axiom_set_profile, name: "set-profile" };
pub(crate) static AXIOM_NEW_ANON: Builtin = Builtin { f: &axiom_new_anon, name: "new-anon" };
pub(crate) static AXIOM_ACT_AS: Builtin = Builtin { f: &axiom_act_as, name: "act-as" };
pub(crate) static AXIOM_UNMASK_AS: Builtin = Builtin { f: &axiom_unmask_as, name: "unmask-as" };

pub(crate) static SUBVERSE_AXIOMS: &[(&'static str, &'static Builtin)] = &[
    ("vault", &AXIOM_VAULT),
    ("link-identity", &AXIOM_LINK_IDENTITY),
    ("introduce", &AXIOM_INTRODUCE),
    ("weave-pipe", &AXIOM_WEAVE_PIPE),
    ("weave-task", &AXIOM_WEAVE_TASK),
    ("weaves", &AXIOM_WEAVES),
    ("pause-weave", &AXIOM_PAUSE_WEAVE),
    ("resume-weave", &AXIOM_RESUME_WEAVE),
    ("hide-weave", &AXIOM_HIDE_WEAVE),
    ("show-weave", &AXIOM_SHOW_WEAVE),
    ("delete-weave", &AXIOM_DELETE_WEAVE),
    ("batteries", &AXIOM_BATTERIES),
    ("enable-battery", &AXIOM_ENABLE_BATTERY),
    ("join-room", &AXIOM_JOIN_ROOM),
    ("send-to", &AXIOM_SEND_TO),
    ("new-weave", &AXIOM_NEW_WEAVE),
    ("bg", &AXIOM_BG),
    ("jobs", &AXIOM_JOBS),
    ("stop", &AXIOM_STOP),
    ("notify-when", &AXIOM_NOTIFY_WHEN),
    ("reset-notify", &AXIOM_RESET_NOTIFY),
    ("notify-policy", &AXIOM_NOTIFY_POLICY),
    ("notify-default", &AXIOM_NOTIFY_DEFAULT),
    ("respond-to", &AXIOM_RESPOND_TO),
    ("cite", &AXIOM_CITE),
    ("responses", &AXIOM_RESPONSES),
    ("cited-by", &AXIOM_CITED_BY),
    ("book-open", &AXIOM_BOOK_OPEN),
    ("ensure-stream", &AXIOM_ENSURE_STREAM),
    ("public-stream", &AXIOM_PUBLIC_STREAM),
    ("follow", &AXIOM_FOLLOW),
    ("weave-items", &AXIOM_WEAVE_ITEMS),
    ("new-stream", &AXIOM_NEW_STREAM),
    ("my-identities", &AXIOM_MY_IDENTITIES),
    ("new-identity", &AXIOM_NEW_IDENTITY),
    ("set-profile", &AXIOM_SET_PROFILE),
    ("new-anon", &AXIOM_NEW_ANON),
    ("act-as", &AXIOM_ACT_AS),
    ("unmask-as", &AXIOM_UNMASK_AS),
];

