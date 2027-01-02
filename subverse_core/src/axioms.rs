#[allow(unused_imports)]
use crate::*;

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
            root.chars().take(8).collect()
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
    pub(crate) dh_pubkey: Vec<u8>,
    pub(crate) bio: Option<String>,
    pub(crate) vcard: Option<String>,
}

pub(crate) fn lookup_dh_pubkey_for_address(
    db_path: &Path,
    guard: &SessionInner,
    address: &str,
) -> Option<Vec<u8>> {
    if let Some(c) = guard.contacts.get(address) {
        if !c.dh_pubkey.is_empty() {
            return Some(c.dh_pubkey.clone());
        }
    }
    for cmap in guard.persona_contacts.values() {
        if let Some(c) = cmap.get(address) {
            if !c.dh_pubkey.is_empty() {
                return Some(c.dh_pubkey.clone());
            }
        }
    }
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = kcats_db::lock_shared_store(&shared);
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
    decode_b64_or_hex(pk_b64).ok()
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
        let store = kcats_db::lock_shared_store(&shared);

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
            format!("No encryption key known for SubverseIdentity {addr}.")
        })?;
        return Ok(ResolvedIntroParty {
            address: addr,
            display_name: eff_name,
            dh_pubkey,
            bio: None,
            vcard: None,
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
                Some(kcats_db::lock_shared_store(&s)).and_then(|st| {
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
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| load_public_profile_for_address(db_path, &address).0);
    let dh_pubkey = entries
        .get("dh_pubkey")
        .and_then(extract_var_bytes)
        .or_else(|| lookup_dh_pubkey_for_address(db_path, guard, &address))
        .ok_or_else(|| format!("No encryption key known for SubverseIdentity {address}."))?;

    Ok(ResolvedIntroParty {
        address,
        display_name,
        dh_pubkey,
        bio: None,
        vcard: None,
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
    let guard = kcats_db::lock_shared_store(&shared);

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
    if cfg!(test)
        || cfg!(any(target_os = "android", target_os = "ios"))
        || std::env::var_os("SUBVERSE_NO_SPAWN").is_some()
    {
        let _ = path;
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
    let intro_rv_token = seed::os_csprng_32()?;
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
            (fit!("subject_dh_pubkey"), subject.dh_pubkey.clone().fit()),
            (fit!("intro_rv_token"), intro_rv_token.to_vec().fit()),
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
        if let Some(ref b) = subject.bio {
            if !b.trim().is_empty() {
                pairs.push((fit!("subject_bio"), b.trim().to_string().fit()));
            }
        }
        if let Some(ref vc) = subject.vcard {
            if !vc.trim().is_empty() {
                pairs.push((fit!("subject_vcard"), vc.trim().to_string().fit()));
            }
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

pub(crate) fn parse_persona_profile_spec(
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


// ---------------------------------------------------------------------------
// Async domain helpers called by `node_actor.rs`
// ---------------------------------------------------------------------------

pub(crate) async fn introduce_parties_async(
    node: Arc<SubverseNode>,
    raw_a: Item,
    raw_b: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    if !keys.provisioned {
        return Err("Complete Getting Started key setup before introducing contacts.".to_string());
    }
    let (peer_assoc, writes, watchers, touched, summary) = {
        let mut guard = node.inner.lock().unwrap();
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
        (guard.peer_assoc.clone(), writes, watchers, touched, summary)
    };
    flush_pending_writes_async(&peer_assoc, writes).await;
    spawn_weave_input_watchers(&node, watchers);
    spawn_unwatched_contact_profiles(&node);
    for wid in touched {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    Ok(summary)
}

pub(crate) async fn join_room_async(
    node: Arc<SubverseNode>,
    raw_rid: Item,
) -> Result<Item, String> {
    let (rid, extra_caps): (String, Vec<StreamReadCap>) = if let Some(s) = item_as_str(&raw_rid) {
        (s, Vec::new())
    } else if let Some(entries) = extract_assoc_entries(&raw_rid) {
        let r = entries
            .get("room")
            .or_else(|| entries.get("id"))
            .or_else(|| entries.get("name"))
            .and_then(item_as_str)
            .unwrap_or_default();
        let mut caps: Vec<StreamReadCap> = Vec::new();
        for key in ["inputs", "streams"] {
            for it in extract_spec_list(entries.get(key)) {
                if let Some(rc) = StreamReadCap::from_item(&it) {
                    if !caps.iter().any(|c| c.stream_id == rc.stream_id) {
                        caps.push(rc);
                    }
                }
            }
        }
        if let Some(rc) = entries.get("stream").and_then(StreamReadCap::from_item) {
            if !caps.iter().any(|c| c.stream_id == rc.stream_id) {
                caps.push(rc);
            }
        }
        (r, caps)
    } else {
        (String::new(), Vec::new())
    };
    if rid.trim().is_empty() {
        return Err("weaves/room expects a non-empty room name string or [[room \"...\"] [inputs [...]]] association.".to_string());
    }
    let keys = node.keys_snapshot();
    if keys.provisioned {
        let n = node.clone();
        let root = keys.root_address.clone();
        tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
            .await
            .map_err(|e| format!("task join error: {e}"))??;
    }
    let (peer_assoc, wid, pipe, changed, watchers, writes) = {
        let mut guard = node.inner.lock().unwrap();
        let mut writes = Vec::new();
        let (wid, pipe, created, mut any_cap_added, mut watchers) = ensure_group_weave_locked(
            &node.db_path,
            &keys,
            &mut guard,
            &rid,
            extra_caps.first(),
            &mut writes,
        );
        for extra in extra_caps.iter().skip(1) {
            let (_, _, _, added, more_watchers) = ensure_group_weave_locked(
                &node.db_path,
                &keys,
                &mut guard,
                &rid,
                Some(extra),
                &mut writes,
            );
            any_cap_added |= added;
            for mw in more_watchers {
                if !watchers.iter().any(|w| w.1.stream_id == mw.1.stream_id) {
                    watchers.push(mw);
                }
            }
        }
        (
            guard.peer_assoc.clone(),
            wid,
            pipe,
            created || any_cap_added,
            watchers,
            writes,
        )
    };
    flush_pending_writes_async(&peer_assoc, writes).await;
    spawn_weave_input_watchers(&node, watchers);
    spawn_weave_local_input_pumps(&node);
    if changed {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    Ok(Item::Handoff(Box::new(pipe)))
}

pub(crate) async fn set_notify_when_async(
    node: Arc<SubverseNode>,
    query: String,
    pred_item: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let raw_src = item_to_predicate_source(&pred_item);
    let (peer_assoc, writes, wid, prefs) = {
        let mut guard = node.inner.lock().unwrap();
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
        (guard.peer_assoc.clone(), writes, wid, prefs)
    };
    flush_pending_writes_async(&peer_assoc, writes).await;
    if let Some(bytes) = prefs {
        let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
    }
    node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    Ok(true.fit())
}

pub(crate) async fn reset_notify_async(
    node: Arc<SubverseNode>,
    query: String,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let (peer_assoc, writes, wid, prefs) = {
        let mut guard = node.inner.lock().unwrap();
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
        (guard.peer_assoc.clone(), writes, wid, prefs)
    };
    flush_pending_writes_async(&peer_assoc, writes).await;
    if let Some(bytes) = prefs {
        let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
    }
    node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    Ok(true.fit())
}

pub(crate) async fn new_weave_from_spec_async(
    node: Arc<SubverseNode>,
    spec_val: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let (peer_assoc, weave_dict, anchor_keys_opt) = {
        let guard = node.inner.lock().unwrap();
        (
            guard.peer_assoc.clone(),
            guard.weave_dict.clone(),
            resolve_anchor_keys(&guard, &keys),
        )
    };
    let mut new_labels: HashMap<usize, String> = HashMap::new();
    let (mut instance, display_rx) = launch_custom_weave_instance_async(
        &node.db_path,
        &peer_assoc,
        &weave_dict,
        &mut new_labels,
        &spec_val,
        keys.provisioned.then_some(keys.root_address.as_str()),
        anchor_keys_opt.as_ref(),
    )
    .await?;
    let weave_id = instance.summary.weave_id.clone();
    let launched_role_output = instance.role_output.clone();
    let keys = node.keys_snapshot();
    let mut writes = Vec::new();
    {
        let mut guard = node.inner.lock().unwrap();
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
    }
    flush_pending_writes_async(&peer_assoc, writes).await;
    spawn_weave_display_pump(Arc::downgrade(&node), weave_id.clone(), display_rx);
    spawn_weave_local_input_pumps(&node);
    node.host.on_event(NodeEvent::WeaveUpdated {
        weave_id: weave_id.clone(),
    });
    Ok(weave_id.fit())
}

pub(crate) async fn open_external_target_async(
    node: Arc<SubverseNode>,
    target: Item,
) -> Result<Item, String> {
    let blob_ref_item = resolve_blob_ref_item_for_open(&node.db_path, &target)?;
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let file_item = kcats_db::with_scoped_db_path(
        node.db_path.clone(),
        kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
    )
    .await
    .map_err(|e| format!("os/open failed: {e:?}"))?;
    let path_str = item_as_str(&file_item)
        .ok_or_else(|| "blob-file did not return a filesystem path string".to_string())?;
    spawn_os_external_viewer(&path_str);
    Ok(path_str.fit())
}

pub(crate) async fn follow_target_async(
    node: Arc<SubverseNode>,
    target: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();

    let root_target: Option<(String, [u8; 32], Option<String>, IntroPolicy, bool)> =
        if let Some(s) = item_as_str(&target) {
            let clean = s.trim().to_string();
            decode_digest_32(&clean)
                .ok()
                .map(|b| (clean, b, None, IntroPolicy::Off, false))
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
                            let intro_policy = IntroPolicy::from_str_or_bool(
                                e.get("intro_policy")
                                    .or_else(|| e.get("intro-policy"))
                                    .and_then(item_as_str)
                                    .as_deref(),
                                e.get("can_introduce")
                                    .map(axiom::is_truthy)
                                    .unwrap_or(false),
                            );
                            let open_dm = e.get("dm").map(axiom::is_truthy).unwrap_or(false)
                                || !matches!(intro_policy, IntroPolicy::Off);
                            (addr, b, label, intro_policy, open_dm)
                        })
                    })
            } else {
                None
            }
        } else {
            None
        };

    if let Some((target_root, target_root_bytes, label_hint, follow_intro_policy, open_dm)) =
        root_target
    {
        if !keys.provisioned {
            return Err("Complete key setup before following identities.".to_string());
        }
        if target_root == keys.root_address {
            return Err("Cannot follow your own Subverse root address.".to_string());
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

        let mut dht_slots: Vec<String> = Vec::new();
        for attempt in 0..4 {
            dht_slots = discover_public_profile_slots_async(
                &peer_assoc,
                &node.db_path,
                &target_root_bytes,
                600,
            )
            .await;
            if !dht_slots.is_empty() {
                break;
            }
            if attempt < 3 {
                tokio::time::sleep(Duration::from_millis(120)).await;
            }
        }

        for slot in &dht_slots {
            let prof_sid = derive_profile_stream_id_for_slot(&target_root_bytes, slot);
            let cap = StreamReadCap {
                stream_id: prof_sid.clone(),
                pubkey: target_root_bytes.to_vec(),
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
        let mut found_dh: Option<Vec<u8>> = None;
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
                } else if e.get("type").and_then(item_as_str).as_deref() == Some("DiffieHellmanKey")
                {
                    if let Some(dh) = e.get("pubkey").and_then(extract_var_bytes) {
                        found_dh = Some(dh);
                    }
                }
            }
        }
        if label.is_empty() {
            for slot in &dht_slots {
                let prof_sid = derive_profile_stream_id_for_slot(&target_root_bytes, slot);
                let (prof_items, _) = read_stream_with_frontier(&node.db_path, &prof_sid);
                for it in prof_items.iter().rev() {
                    if let Some(e) = extract_assoc_entries(it) {
                        if e.get("type").and_then(item_as_str).as_deref()
                            == Some("SubverseIdentity")
                        {
                            if let Some(dn) = e
                                .get("display_name")
                                .or_else(|| e.get("name"))
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                label = dn;
                                break;
                            }
                        }
                    }
                }
                if !label.is_empty() {
                    break;
                }
            }
        }
        if label.is_empty() {
            label = crate::UNKNOWN_PUBLIC_NAME.to_string();
        }

        let now = now_epoch_ms();
        let mut writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        let (merged_slots, dm_weave_id_opt, dm_watchers, dm_dh_pk): (
            Vec<String>,
            Option<String>,
            Vec<(String, StreamReadCap, u64)>,
            Vec<u8>,
        ) = {
            let mut guard = node.inner.lock().unwrap();
            let prev_c = guard
                .persona_contacts
                .get(&keys.root_address)
                .and_then(|m| m.get(&target_root))
                .or_else(|| guard.contacts.get(&target_root))
                .cloned();
            let dh_pk = found_dh
                .or_else(|| lookup_dh_pubkey_for_address(&node.db_path, &guard, &target_root))
                .unwrap_or_default();
            let mut slots = prev_c
                .as_ref()
                .map(|c| c.known_device_slots.clone())
                .unwrap_or_default();
            for s in &dht_slots {
                if !slots.contains(s) {
                    slots.push(s.clone());
                }
            }
            let dm_out_sec = prev_c.as_ref().and_then(|c| c.dm_out_secret).or_else(|| {
                open_dm.then(|| {
                    seed::os_csprng_32()
                        .map(|z| *z)
                        .unwrap_or_else(|_| {
                            hkdf_derive_32(
                                &keys.dh_secret,
                                b"subverse-dm-out-fallback-v2",
                                target_root.as_bytes(),
                            )
                        })
                })
            });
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
                    follow_intro_policy,
                    &label,
                    now,
                ),
                &mut writes,
            );
            let c_info = PeerContactInfo {
                root_address: target_root.clone(),
                device_name: label.clone(),
                dh_pubkey: dh_pk.clone(),
                author_pubkey: prev_c.as_ref().and_then(|c| c.author_pubkey.clone()),
                dm_out_secret: dm_out_sec,
                dm_in_secret: prev_c.as_ref().and_then(|c| c.dm_in_secret),
                intro_rv_token: prev_c.as_ref().and_then(|c| c.intro_rv_token),
                known_device_slots: slots.clone(),
                last_seen_ms: now,
            };
            guard
                .persona_contacts
                .entry(keys.root_address.clone())
                .or_default()
                .insert(target_root.clone(), c_info.clone());
            if keys.root_address == guard.active_root_address {
                guard.contacts.insert(target_root.clone(), c_info.clone());
            }
            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_peer_contact_item(&c_info),
                &mut writes,
            );
            let (dm_wid_opt, watchers) = if open_dm && !dh_pk.is_empty() {
                let (wid, _changed, p_watchers) = ensure_peer_weave_locked(
                    &node.db_path,
                    &keys,
                    &mut guard,
                    &target_root,
                    &label,
                    &dh_pk,
                    None,
                    Some("Direct Follow"),
                    &mut writes,
                );
                (Some(wid), p_watchers)
            } else {
                (None, Vec::new())
            };
            (slots, dm_wid_opt, watchers, dh_pk)
        };
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_public_profile_watcher(&node, &target_root);
        if dm_weave_id_opt.is_some() && !dm_dh_pk.is_empty() {
            announce_dm_slot_async(&node, Some(keys.root_address.clone()), &target_root, dm_dh_pk)
                .await;
            poll_peer_dm_slots_async(&node).await;
            node.wake_mesh_worker();
            let weak = Arc::downgrade(&node);
            TOKIO_RT.spawn(async move {
                for delay_ms in [400u64, 1200, 2500] {
                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                    let Some(n) = weak.upgrade() else {
                        return;
                    };
                    poll_peer_dm_slots_async(&n).await;
                }
            });
        }
        if !dm_watchers.is_empty() {
            spawn_weave_input_watchers(&node, dm_watchers);
            spawn_weave_local_input_pumps(&node);
        }
        if let Some(ref wid) = dm_weave_id_opt {
            node.host.on_event(NodeEvent::WeaveUpdated {
                weave_id: wid.clone(),
            });
        }

        let slot_items: List = merged_slots.into_iter().map(|s| s.fit()).collect();
        let mut resp_pairs = vec![
            (fit!("type"), fit!("Followed")),
            (fit!("address"), target_root.fit()),
            (fit!("slots"), slot_items.fit()),
        ];
        if let Some(wid) = dm_weave_id_opt {
            resp_pairs.push((fit!("weave_id"), wid.fit()));
        }
        return Ok(assoc::Association::derive_iter(resp_pairs).fit());
    }

    let followed_sid_opt = StreamReadCap::from_item(&target).map(|cap| {
        let _ = register_read_cap_in_store(&node.db_path, &cap);
        cap.stream_id
    });
    let norm = normalize_pairlist_spec(target);
    kcats_p2p::stream_follow(peer_assoc.clone(), norm.clone())
        .into_future()
        .await
        .map_err(|e| format!("follow stream failed: {e:?}"))?;
    if let Some(ref fsid) = followed_sid_opt {
        if kcats_db::current_scoped_persona_root().is_none() && keys.provisioned {
            grant_stream_to_persona(&node.db_path, &keys.root_address, fsid);
        }
    }
    if keys.provisioned {
        if let Some(vault_item) = build_vault_followed_stream_item(
            &node.db_path,
            &keys.vault_cap.stream_id,
            &norm,
            &keys.root_address,
        ) {
            flush_pending_writes_async(
                &peer_assoc,
                vec![(keys.vault_cap.clone(), vec![vault_item])],
            )
            .await;
        }
    }
    kcats_p2p::stream_sync(peer_assoc, norm)
        .into_future()
        .await
        .map_err(|e| format!("follow sync failed: {e:?}"))
}
