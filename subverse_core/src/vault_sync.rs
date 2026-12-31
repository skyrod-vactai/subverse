#[allow(unused_imports)]
use crate::*;


pub(crate) fn build_vault_stream_item(role: &str, cap: &StreamWriteCap) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultStream")),
        (fit!("id"), format!("vault_role_{role}").fit()),
        (fit!("name"), role.to_string().fit()),
        (fit!("role"), role.to_string().fit()),
        (fit!("stream_id"), cap.stream_id.clone().fit()),
        (fit!("pubkey"), cap.pubkey.to_vec().fit()),
        (fit!("key"), cap.key.to_vec().fit()),
        (fit!("secret"), cap.secret.to_vec().fit()),
        (fit!("signing_secret"), cap.signing_secret.to_vec().fit()),
    ];
    if let Some(ref rid) = cap.root_id {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some((_, _, ref sh)) = cap.script_auth {
        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

/// Builds a `VaultCustomStream` record for a newly created user stream (random secret/key)
/// so it survives seed-only recovery without needing to scan DHT counters.
pub(crate) fn build_vault_custom_stream_item(
    db_path: &Path,
    stream_id: &str,
    owner_root: &str,
    title_opt: Option<&str>,
) -> Option<Item> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    let info = store.stream_info(stream_id).ok()?;
    let kr = store.get_keyring(stream_id).ok()?.unwrap_or_default();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultCustomStream")),
        (fit!("id"), format!("vault_custom_{stream_id}").fit()),
        (fit!("stream_id"), stream_id.to_string().fit()),
        (fit!("owner_root"), owner_root.to_string().fit()),
        (fit!("pubkey"), info.pubkey.to_vec().fit()),
        (fit!("encrypted"), Item::derive(info.encrypted)),
    ];
    if let Some(title) = title_opt.map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push((fit!("title"), title.to_string().fit()));
    }
    if let Some(key) = kr.stream_key {
        pairs.push((fit!("key"), key.to_vec().fit()));
    }
    if let Some(secret) = kr.stream_secret {
        pairs.push((fit!("secret"), secret.to_vec().fit()));
    }
    if let Some(sk) = kr.signing_secret {
        pairs.push((fit!("signing_secret"), sk.to_vec().fit()));
    }
    if info.auth_mode == "script" {
        pairs.push((fit!("script-hash"), info.pubkey.to_vec().fit()));
    }
    if let Some(rid) = info.root_id {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    Some(assoc::Association::derive_iter(pairs).fit())
}

/// Returns `true` if `target_stream_id`'s decryption key already lives inside any non-vault
/// synced node in `nodes` (e.g., a DM message or parent stream `DocumentSummary`), so we do
/// not duplicate the key into `vault`.
pub(crate) fn stream_key_already_in_synced_nodes(
    db_path: &Path,
    vault_stream_id: &str,
    target_stream_id: &str,
) -> bool {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return false;
    };
    let Ok(store) = shared.lock() else {
        return false;
    };
    let like_pat = format!("%{target_stream_id}%");
    let Ok(mut stmt) = store.connection().prepare(
        "SELECT n.properties
         FROM nodes n
         JOIN identities i ON i.id = n.identity_id
         WHERE i.identifier <> ?1
           AND n.op = 'upsert'
           AND n.properties LIKE ?2
         LIMIT 32",
    ) else {
        return false;
    };
    let rows = match stmt.query_map([vault_stream_id, like_pat.as_str()], |r| {
        r.get::<_, String>(0)
    }) {
        Ok(r) => r,
        Err(_) => return false,
    };
    for props in rows.flatten() {
        if let Some(item) = mapper::item_from_properties_json(&props) {
            if extract_embedded_substreams(&item)
                .iter()
                .any(|sub| sub.key.is_some() && sub.stream_id == target_stream_id)
            {
                return true;
            }
        }
    }
    false
}

/// Builds a `VaultFollowedStream` record capturing follow-intent for seed recovery.
/// Omits `key` when the key already lives in a synced stream (e.g., a DM) to avoid key
/// duplication; includes `key` only when received out-of-band.
pub(crate) fn build_vault_followed_stream_item(
    db_path: &Path,
    vault_stream_id: &str,
    target: &Item,
    owner_root: &str,
) -> Option<Item> {
    let entries = extract_assoc_entries(target)?;
    let sid = entries
        .get("stream_id")
        .or_else(|| entries.get("stream-id"))
        .or_else(|| entries.get("id"))
        .and_then(crate::mapper::resolve_stream_id_field)?;
    let share = entries
        .get("share")
        .map(axiom::is_truthy)
        .unwrap_or(false);
    let encrypted = entries
        .get("encrypted")
        .map(axiom::is_truthy)
        .unwrap_or(true);

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultFollowedStream")),
        (fit!("id"), format!("vault_follow_{sid}").fit()),
        (fit!("stream_id"), sid.clone().fit()),
        (fit!("owner_root"), owner_root.to_string().fit()),
        (fit!("encrypted"), Item::derive(encrypted)),
        (fit!("share"), Item::derive(share)),
    ];
    if let Some(pk) = entries.get("pubkey").and_then(extract_var_bytes) {
        pairs.push((fit!("pubkey"), pk.fit()));
    }
    if let Some(rid) = entries.get("root-id").and_then(extract_bytes_32) {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some(sh) = entries.get("script-hash").and_then(extract_bytes_32) {
        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(key) = entries.get("key").and_then(extract_bytes_32) {
        if !stream_key_already_in_synced_nodes(db_path, vault_stream_id, &sid) {
            pairs.push((fit!("key"), key.to_vec().fit()));
        }
    }
    Some(assoc::Association::derive_iter(pairs).fit())
}

/// Restores a `VaultCustomStream` record into local `GraphStore` (`identities`, `stream_keyring`,
/// delegated script keyring if `owner_keys` matches, and `persona_streams`), returning a `Stream`
/// follow spec so the recovering node can sync its events from peers.
pub(crate) fn apply_vault_custom_stream_item(
    db_path: &Path,
    owner_keys_opt: Option<&NodeKeys>,
    default_owner_root: &str,
    item: &Item,
) -> Option<Item> {
    let entries = extract_assoc_entries(item)?;
    let sid = entries
        .get("stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)?;
    let pubkey = entries.get("pubkey").and_then(extract_var_bytes)?;
    let owner_root = entries
        .get("owner_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_owner_root.to_string());
    let key_opt = entries.get("key").and_then(extract_bytes_32);
    let secret_opt = entries.get("secret").and_then(extract_bytes_32);
    let signing_secret_opt = entries.get("signing_secret").and_then(extract_bytes_32);
    let root_id_opt = entries.get("root-id").and_then(extract_bytes_32);
    let script_hash_opt = entries.get("script-hash").and_then(extract_bytes_32);
    let encrypted = entries
        .get("encrypted")
        .map(axiom::is_truthy)
        .unwrap_or(key_opt.is_some() || secret_opt.is_some());

    let shared = kcats_db::open_shared_store(db_path).ok()?;
    kcats_db::ensure_head_verifier_registered();
    let mut promoted = 0usize;
    {
        let mut store = shared.lock().ok()?;
        let auth_mode = if script_hash_opt.is_some() {
            "script"
        } else {
            RAW_SIG_AUTH_MODE
        };
        let _ = store.ensure_stream_with_auth(
            &sid,
            &pubkey,
            "stream",
            encrypted,
            auth_mode,
            root_id_opt.as_ref(),
        );
        let _ = store.put_keyring(
            &sid,
            signing_secret_opt.as_ref(),
            key_opt.as_ref(),
            secret_opt.as_ref(),
        );
        if script_hash_opt.is_some() {
            if let Some(pkeys) = owner_keys_opt {
                if !pkeys.deleg_lock_edn.is_empty() && !pkeys.deleg_signer_edn.is_empty() {
                    let _ = store.put_script_keyring(
                        &sid,
                        Some(pkeys.deleg_lock_edn.as_str()),
                        Some(pkeys.deleg_signer_edn.as_str()),
                    );
                }
            }
        }
        if let Some(ref k) = key_opt {
            promoted = store.unlock_stream(&sid, k).unwrap_or(0);
        }
        if !owner_root.is_empty() {
            let _ = store.grant_persona_stream(&owner_root, &sid);
        }
    }
    if promoted > 0 {
        kcats_db::notify_local_stream(db_path, &sid);
    }

    let mut spec: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.fit()),
        (fit!("pubkey"), pubkey.fit()),
        (fit!("encrypted"), Item::derive(encrypted)),
        (fit!("share"), true.fit()),
    ];
    if let Some(sh) = script_hash_opt {
        spec.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(rid) = root_id_opt {
        spec.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some(k) = key_opt {
        spec.push((fit!("key"), k.to_vec().fit()));
    }
    Some(assoc::Association::derive_iter(spec).fit())
}

/// Restores a `VaultFollowedStream` record into local `GraphStore` and returns a `Stream`
/// follow spec so the recovering node resumes P2P syncing (blind into `opaque_chunks` if
/// keyless, to be auto-unlocked when the DM/parent stream replays).
pub(crate) fn apply_vault_followed_stream_item(
    db_path: &Path,
    default_owner_root: &str,
    item: &Item,
) -> Option<Item> {
    let entries = extract_assoc_entries(item)?;
    let sid = entries
        .get("stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)?;
    let owner_root = entries
        .get("owner_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_owner_root.to_string());
    let pubkey_opt = entries.get("pubkey").and_then(extract_var_bytes);
    let root_id_opt = entries.get("root-id").and_then(extract_bytes_32);
    let script_hash_opt = entries.get("script-hash").and_then(extract_bytes_32);
    let key_opt = entries.get("key").and_then(extract_bytes_32);
    let encrypted = entries
        .get("encrypted")
        .map(axiom::is_truthy)
        .unwrap_or(true);
    let share = entries
        .get("share")
        .map(axiom::is_truthy)
        .unwrap_or(false);

    if let Some(pk) = pubkey_opt.clone().or_else(|| script_hash_opt.map(|s| s.to_vec())) {
        let cap = StreamReadCap {
            stream_id: sid.clone(),
            pubkey: pk,
            key: key_opt,
            secret: None,
            root_id: root_id_opt,
            script_hash: script_hash_opt,
        };
        let _ = register_read_cap_in_store(db_path, &cap);
    }
    if !owner_root.is_empty() {
        grant_stream_to_persona(db_path, &owner_root, &sid);
    }

    let mut spec: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.fit()),
        (fit!("encrypted"), Item::derive(encrypted)),
        (fit!("share"), Item::derive(share)),
    ];
    if let Some(pk) = pubkey_opt {
        spec.push((fit!("pubkey"), pk.fit()));
    }
    if let Some(sh) = script_hash_opt {
        spec.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(rid) = root_id_opt {
        spec.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some(k) = key_opt {
        spec.push((fit!("key"), k.to_vec().fit()));
    }
    Some(assoc::Association::derive_iter(spec).fit())
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_vault_device_item(
    slot: &str,
    child_hash_b64: &str,
    device_name: &str,
    hop_depth: u32,
    updated_at_ms: i64,
    slot_path: &[u32],
    working_pk: Option<&[u8]>,
    working_dh_pk: Option<&[u8]>,
) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultDevice")),
        (fit!("device_slot"), slot.to_string().fit()),
        (fit!("child_hash"), child_hash_b64.to_string().fit()),
        (fit!("device_name"), device_name.to_string().fit()),
        (fit!("hop_depth"), Item::Int(hop_depth as i64)),
        (fit!("updated_at_ms"), Item::Int(updated_at_ms)),
    ];
    if !slot_path.is_empty() {
        pairs.push((fit!("slot_path"), seed::format_slot_path(slot_path).fit()));
    }
    if let Some(wpk) = working_pk {
        pairs.push((fit!("working_pk"), wpk.to_vec().fit()));
    }
    if let Some(wdh) = working_dh_pk {
        pairs.push((fit!("working_dh_pk"), wdh.to_vec().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn parse_vault_device_entry(e: &BTreeMap<String, Item>) -> Option<VaultDeviceRecord> {
    let slot = e
        .get("device_slot")
        .and_then(item_as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())?;
    let ch = e
        .get("child_hash")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let device_name = e
        .get("device_name")
        .and_then(item_as_str)
        .unwrap_or_default();
    let hop_depth = e
        .get("hop_depth")
        .and_then(mapper::item_as_i64)
        .unwrap_or(1)
        .max(1) as u32;
    let updated_at_ms = e
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0);
    let slot_path = e
        .get("slot_path")
        .and_then(item_as_str)
        .and_then(|s| seed::parse_slot_path(&s))
        .unwrap_or_default();
    let working_pk = e.get("working_pk").and_then(extract_var_bytes);
    let working_dh_pk = e.get("working_dh_pk").and_then(extract_var_bytes);
    Some(VaultDeviceRecord {
        device_slot_hex: slot,
        child_hash_b64: ch,
        device_name,
        hop_depth,
        updated_at_ms,
        slot_path,
        working_pk,
        working_dh_pk,
    })
}

pub(crate) fn upsert_vault_device_record(
    map: &mut HashMap<String, VaultDeviceRecord>,
    mut rec: VaultDeviceRecord,
) {
    let replace = match map.get(&rec.device_slot_hex) {
        None => true,
        Some(prev) => {
            if rec.slot_path.is_empty() {
                rec.slot_path = prev.slot_path.clone();
            }
            if rec.working_pk.is_none() {
                rec.working_pk = prev.working_pk.clone();
            }
            if rec.working_dh_pk.is_none() {
                rec.working_dh_pk = prev.working_dh_pk.clone();
            }
            rec.updated_at_ms >= prev.updated_at_ms
        }
    };
    if replace {
        map.insert(rec.device_slot_hex.clone(), rec);
    }
}

pub(crate) fn maybe_queue_own_vault_device_write(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    let anchor_keys = guard
        .personas_order
        .first()
        .and_then(|r| guard.personas_keys.get(r))
        .unwrap_or(keys);
    if !anchor_keys.provisioned
        || anchor_keys.base_device_slot_hex.is_empty()
        || anchor_keys.child_hash == [0u8; 32]
    {
        return;
    }
    let slot = anchor_keys.base_device_slot_hex.clone();
    let ch_b64 = encode_b64(&anchor_keys.child_hash);
    let hop = anchor_keys.hop_depth.max(1);
    let dev_name = guard.device_name.clone();
    let slot_path = anchor_keys.slot_path.clone();
    let working_pk = (!anchor_keys.author_pk.is_empty()).then(|| anchor_keys.author_pk.clone());
    let working_dh_pk =
        (!anchor_keys.working_dh_pk.is_empty()).then(|| anchor_keys.working_dh_pk.clone());
    let unchanged = guard.vault_devices.get(&slot).is_some_and(|r| {
        r.child_hash_b64 == ch_b64
            && r.hop_depth == hop
            && r.device_name == dev_name
            && r.working_pk == working_pk
            && r.working_dh_pk == working_dh_pk
            && (slot_path.is_empty() || r.slot_path == slot_path)
    });
    if unchanged {
        return;
    }
    let ts = now_epoch_ms();
    let item = build_vault_device_item(
        &slot,
        &ch_b64,
        &dev_name,
        hop,
        ts,
        &slot_path,
        working_pk.as_deref(),
        working_dh_pk.as_deref(),
    );
    let rec = VaultDeviceRecord {
        device_slot_hex: slot.clone(),
        child_hash_b64: ch_b64,
        device_name: dev_name,
        hop_depth: hop,
        updated_at_ms: ts,
        slot_path,
        working_pk,
        working_dh_pk,
    };
    upsert_vault_device_record(&mut guard.vault_devices, rec);
    writes.push((anchor_keys.vault_cap.clone(), vec![item]));
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
pub(crate) struct PersonaDeviceGrantBox {
    pub(crate) grant_edn: String,
    #[serde(with = "crate::seed::serde_b64_bytes")]
    pub(crate) root_pk: Vec<u8>,
    pub(crate) persona_dh_sk: [u8; 32],
    #[serde(with = "crate::seed::serde_b64_bytes")]
    pub(crate) persona_dh_pk: Vec<u8>,
    pub(crate) persona_group_secret: [u8; 32],
    pub(crate) persona_slot_key: [u8; 32],
    pub(crate) cold_recovery_box: Vec<u8>,
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct ParsedVaultPersona {
    pub(crate) index: u32,
    pub(crate) is_anonymous: bool,
    pub(crate) cold_derived: bool,
    pub(crate) label: String,
    pub(crate) avatar_glyph: String,
    pub(crate) root_address: String,
    pub(crate) root_published: bool,
    pub(crate) updated_at_ms: i64,
    pub(crate) cold_recovery_box: Vec<u8>,
    pub(crate) device_grants: BTreeMap<String, Vec<u8>>,
}

pub(crate) fn encode_slot_bytes_map(map: &BTreeMap<String, Vec<u8>>) -> Item {
    let items: List = map
        .iter()
        .map(|(slot, bytes)| {
            [slot.clone().fit(), bytes.clone().fit()]
                .into_iter()
                .collect::<List>()
                .fit()
        })
        .collect();
    items.fit()
}

pub(crate) fn parse_slot_bytes_map(item: &Item) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let Item::List(entries) = item else {
        return out;
    };
    for entry in entries.iter() {
        if let Item::List(pair) = entry {
            if pair.len() >= 2 {
                if let (Some(slot), Some(bytes)) = (
                    item_as_str(&pair[0]),
                    mapper::resolve_bytes_field(&pair[1]),
                ) {
                    let clean = slot.trim().to_ascii_lowercase();
                    if !clean.is_empty() && !bytes.is_empty() {
                        out.insert(clean, bytes);
                    }
                }
            }
        }
    }
    out
}

pub(crate) fn build_vault_persona_item_with_grants(
    rec: &seed::PersistedPersonaRecord,
    device_grants: &BTreeMap<String, Vec<u8>>,
    updated_at_ms: i64,
) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultPersona")),
        (fit!("index"), Item::Int(rec.index as i64)),
        (fit!("anonymous?"), rec.is_anonymous.fit()),
        (fit!("cold_derived?"), rec.cold_derived.fit()),
        (fit!("label"), rec.label.clone().fit()),
        (fit!("avatar"), rec.avatar_glyph.clone().fit()),
        (fit!("root_address"), rec.root_address.clone().fit()),
        (fit!("root_published?"), rec.root_published.fit()),
        (fit!("updated_at_ms"), Item::Int(updated_at_ms)),
    ];
    if !rec.cold_recovery_box.is_empty() {
        pairs.push((
            fit!("cold_recovery_box"),
            rec.cold_recovery_box.clone().fit(),
        ));
    }
    if !device_grants.is_empty() {
        pairs.push((fit!("device_grants"), encode_slot_bytes_map(device_grants)));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn build_vault_persona_item(rec: &seed::PersistedPersonaRecord, updated_at_ms: i64) -> Item {
    build_vault_persona_item_with_grants(rec, &BTreeMap::new(), updated_at_ms)
}

pub(crate) fn build_vault_persona_item_for_siblings(
    rec: &seed::PersistedPersonaRecord,
    vault_devices: &HashMap<String, VaultDeviceRecord>,
    self_slot: &str,
    store_opt: Option<&graph_store::store::GraphStore>,
    anchor_root_bytes: &[u8; 32],
    updated_at_ms: i64,
) -> Item {
    let mut grants: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    if rec.index > 0 && !rec.cold_derived && !rec.deleg_bundle_edn.is_empty() {
        for (slot, dev) in vault_devices {
            if slot == self_slot {
                continue;
            }
            let (Some(ref wpk), Some(ref wdh_pk)) = (&dev.working_pk, &dev.working_dh_pk) else {
                continue;
            };
            let is_revoked = store_opt
                .and_then(|st| {
                    decode_digest_32(&dev.child_hash_b64)
                        .ok()
                        .and_then(|ch| st.is_key_revoked(anchor_root_bytes, &ch).ok())
                })
                .unwrap_or(false);
            if is_revoked {
                continue;
            }
            if let Ok((grant_edn, _, _)) = build_kcats_chain_grant(&rec.deleg_bundle_edn, wpk) {
                let gbox = PersonaDeviceGrantBox {
                    grant_edn,
                    root_pk: rec.root_pk.clone(),
                    persona_dh_sk: rec.persona_dh_sk,
                    persona_dh_pk: rec.persona_dh_pk.clone(),
                    persona_group_secret: rec.persona_group_secret,
                    persona_slot_key: rec.persona_slot_key,
                    cold_recovery_box: rec.cold_recovery_box.clone(),
                };
                if let Ok(raw_json) = serde_json::to_vec(&gbox) {
                    let raw_z = Zeroizing::new(raw_json);
                    if let Ok(sealed) = seed::seal_for_kem_pubkey(
                        wdh_pk,
                        format!("subverse-persona-grant-v2:{}:{slot}", rec.index).as_bytes(),
                        &raw_z,
                    ) {
                        grants.insert(slot.clone(), sealed);
                    }
                }
            }
        }
    }
    build_vault_persona_item_with_grants(rec, &grants, updated_at_ms)
}

pub(crate) fn parse_vault_persona_entry(e: &BTreeMap<String, Item>) -> Option<ParsedVaultPersona> {
    let index = e
        .get("index")
        .and_then(mapper::item_as_i64)
        .filter(|i| *i >= 0)? as u32;
    let is_anonymous = e
        .get("anonymous?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let cold_derived = e
        .get("cold_derived?")
        .map(mapper::item_as_bool)
        .unwrap_or(index == 0);
    let label = e.get("label").and_then(item_as_str).unwrap_or_default();
    let avatar_glyph = e
        .get("avatar")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            if is_anonymous {
                "🕶️".to_string()
            } else {
                "🙂".to_string()
            }
        });
    let root_address = e
        .get("root_address")
        .and_then(item_as_str)
        .unwrap_or_default();
    let root_published = e
        .get("root_published?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let updated_at_ms = e
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0);
    let cold_recovery_box = e
        .get("cold_recovery_box")
        .and_then(mapper::resolve_bytes_field)
        .unwrap_or_default();
    let device_grants = e
        .get("device_grants")
        .map(parse_slot_bytes_map)
        .unwrap_or_default();
    Some(ParsedVaultPersona {
        index,
        is_anonymous,
        cold_derived,
        label,
        avatar_glyph,
        root_address,
        root_published,
        updated_at_ms,
        cold_recovery_box,
        device_grants,
    })
}

#[allow(dead_code)]
#[derive(Clone, Debug)]
pub(crate) struct ParsedVaultEpochRotation {
    pub(crate) epoch: u32,
    pub(crate) revoked_child_hash: String,
    pub(crate) cold_box: Vec<u8>,
    pub(crate) device_boxes: BTreeMap<String, Vec<u8>>,
    pub(crate) updated_at_ms: i64,
}

pub(crate) fn build_vault_epoch_rotation_item(
    epoch: u32,
    revoked_child_hash: &str,
    new_vault_secret: &[u8; 32],
    cold_recovery_dh_pk: &[u8],
    vault_devices: &HashMap<String, VaultDeviceRecord>,
    store_opt: Option<&graph_store::store::GraphStore>,
    anchor_root_bytes: &[u8; 32],
    updated_at_ms: i64,
) -> Result<Item, String> {
    let cold_box = if !cold_recovery_dh_pk.is_empty() && cold_recovery_dh_pk.iter().any(|&b| b != 0)
    {
        seed::seal_for_kem_pubkey(
            cold_recovery_dh_pk,
            format!("subverse-vault-epoch-cold-v2:{epoch}").as_bytes(),
            new_vault_secret,
        )?
    } else {
        Vec::new()
    };
    let mut device_boxes: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    for (slot, dev) in vault_devices {
        if dev.child_hash_b64 == revoked_child_hash {
            continue;
        }
        let Some(ref wdh_pk) = dev.working_dh_pk else {
            continue;
        };
        let is_revoked = store_opt
            .and_then(|st| {
                decode_digest_32(&dev.child_hash_b64)
                    .ok()
                    .and_then(|ch| st.is_key_revoked(anchor_root_bytes, &ch).ok())
            })
            .unwrap_or(false);
        if is_revoked {
            continue;
        }
        if let Ok(sealed) = seed::seal_for_kem_pubkey(
            wdh_pk,
            format!("subverse-vault-epoch-dev-v2:{epoch}:{slot}").as_bytes(),
            new_vault_secret,
        ) {
            device_boxes.insert(slot.clone(), sealed);
        }
    }
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("VaultEpochRotation")),
        (fit!("epoch"), Item::Int(epoch as i64)),
        (fit!("revoked_child_hash"), revoked_child_hash.to_string().fit()),
        (fit!("updated_at_ms"), Item::Int(updated_at_ms)),
    ];
    if !cold_box.is_empty() {
        pairs.push((fit!("cold_box"), cold_box.fit()));
    }
    if !device_boxes.is_empty() {
        pairs.push((fit!("device_boxes"), encode_slot_bytes_map(&device_boxes)));
    }
    Ok(assoc::Association::derive_iter(pairs).fit())
}

pub(crate) fn parse_vault_epoch_rotation_entry(
    e: &BTreeMap<String, Item>,
) -> Option<ParsedVaultEpochRotation> {
    if e.get("type").and_then(item_as_str).as_deref() != Some("VaultEpochRotation") {
        return None;
    }
    let epoch = e
        .get("epoch")
        .and_then(mapper::item_as_i64)
        .filter(|i| *i > 0)? as u32;
    let revoked_child_hash = e
        .get("revoked_child_hash")
        .and_then(item_as_str)
        .unwrap_or_default();
    let cold_box = e
        .get("cold_box")
        .and_then(mapper::resolve_bytes_field)
        .unwrap_or_default();
    let device_boxes = e
        .get("device_boxes")
        .map(parse_slot_bytes_map)
        .unwrap_or_default();
    let updated_at_ms = e
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0);
    Some(ParsedVaultEpochRotation {
        epoch,
        revoked_child_hash,
        cold_box,
        device_boxes,
        updated_at_ms,
    })
}

pub(crate) fn try_open_vault_epoch_rotation(
    rot: &ParsedVaultEpochRotation,
    my_base_slot: &str,
    my_working_dh_sk: &[u8; 32],
    cold_recovery_dh_sk: Option<&[u8; 32]>,
) -> Option<[u8; 32]> {
    if let Some(sealed) = rot.device_boxes.get(my_base_slot) {
        if let Ok(pt) = seed::open_with_kem_secret(
            my_working_dh_sk,
            format!("subverse-vault-epoch-dev-v2:{}:{my_base_slot}", rot.epoch).as_bytes(),
            sealed,
        ) {
            if let Ok(arr) = pt.as_slice().try_into() {
                return Some(arr);
            }
        }
    }
    if let Some(cold_sk) = cold_recovery_dh_sk {
        if !rot.cold_box.is_empty() {
            if let Ok(pt) = seed::open_with_kem_secret(
                cold_sk,
                format!("subverse-vault-epoch-cold-v2:{}", rot.epoch).as_bytes(),
                &rot.cold_box,
            ) {
                if let Ok(arr) = pt.as_slice().try_into() {
                    return Some(arr);
                }
            }
        }
    }
    None
}

pub(crate) fn grant_persona_own_system_streams(
    db_path: &Path,
    pkeys: &NodeKeys,
    proles: &HashMap<String, StreamWriteCap>,
) {
    if !pkeys.provisioned || pkeys.root_address.is_empty() {
        return;
    }
    if pkeys.root_published {
        grant_stream_to_persona(db_path, &pkeys.root_address, &pkeys.root_address);
    }
    for slot in &pkeys.known_device_slots {
        let prof_sid = derive_profile_stream_id_for_slot(&pkeys.root_id_bytes, slot);
        grant_stream_to_persona(db_path, &pkeys.root_address, &prof_sid);
    }
    // Grant ONLY persona-scoped private streams (`contacts`, `media`). Global registry roles
    // (`personas`, `weaves`, `settings`, `vault_cap`) are NEVER granted to `persona_streams`!
    for role in ["contacts", "media"] {
        if let Some(cap) = proles.get(role) {
            grant_stream_to_persona(db_path, &pkeys.root_address, &cap.stream_id);
        }
        for slot in &pkeys.known_device_slots {
            let rcap = pkeys.derive_role_read_cap_for_slot(role, slot);
            grant_stream_to_persona(db_path, &pkeys.root_address, &rcap.stream_id);
        }
    }
    // Local OS PIM views are strictly scoped to primary persona 0 only.
    if pkeys.persona_index == 0 {
        if let Ok(shared) = kcats_db::open_shared_store(db_path) {
            if let Ok(store) = shared.lock() {
                for vid in [VIEW_OS_CONTACTS, VIEW_OS_CALENDAR] {
                    if store.stream_info(vid).is_ok() {
                        let _ = store.grant_persona_stream(&pkeys.root_address, vid);
                    }
                }
            }
        }
    }
}

pub(crate) fn profile_field_kind_to_str(kind: ProfileFieldKind) -> &'static str {
    match kind {
        ProfileFieldKind::Phone => "phone",
        ProfileFieldKind::Email => "email",
        ProfileFieldKind::Organization => "organization",
        ProfileFieldKind::Address => "address",
    }
}

pub(crate) fn profile_field_kind_from_str(raw: &str) -> ProfileFieldKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "phone" | "tel" => ProfileFieldKind::Phone,
        "email" => ProfileFieldKind::Email,
        "organization" | "org" => ProfileFieldKind::Organization,
        "address" | "adr" => ProfileFieldKind::Address,
        _ => ProfileFieldKind::Email,
    }
}

pub(crate) fn build_local_profile_overlay_item(
    owner_root: &str,
    rec: &LocalProfileOverlayRecord,
) -> Item {
    let fields_list: Vec<Item> = rec
        .fields
        .iter()
        .filter(|f| !f.value.trim().is_empty())
        .map(|f| {
            assoc::Association::derive_iter([
                (fit!("kind"), profile_field_kind_to_str(f.kind).to_string().fit()),
                (fit!("label"), f.label.trim().to_string().fit()),
                (fit!("value"), f.value.trim().to_string().fit()),
            ])
            .fit()
        })
        .collect();
    assoc::Association::derive_iter([
        (fit!("type"), fit!("LocalProfileOverlay")),
        (
            fit!("id"),
            format!("overlay:{}:{}", owner_root, rec.subject_address).fit(),
        ),
        (fit!("owner_root"), owner_root.to_string().fit()),
        (fit!("subject_address"), rec.subject_address.clone().fit()),
        (fit!("display_name"), rec.display_name.trim().to_string().fit()),
        (fit!("bio"), rec.bio.trim().to_string().fit()),
        (fit!("fields"), List::derive_iter(fields_list).fit()),
        (fit!("updated_at_ms"), Item::Int(rec.updated_at_ms)),
    ])
    .fit()
}

pub(crate) fn parse_local_profile_overlay_item(item: &Item) -> Option<LocalProfileOverlayRecord> {
    let e = extract_assoc_entries(item)?;
    if e.get("type").and_then(item_as_str).as_deref() != Some("LocalProfileOverlay") {
        return None;
    }
    let subject_address = e
        .get("subject_address")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())?;
    let display_name = e
        .get("display_name")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let bio = e
        .get("bio")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let updated_at_ms = e
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0);
    let mut fields = Vec::new();
    if let Some(Item::List(l)) = e.get("fields") {
        for fi in l.iter() {
            let Some(fe) = extract_assoc_entries(fi) else {
                continue;
            };
            let kind = fe
                .get("kind")
                .and_then(item_as_str)
                .map(|s| profile_field_kind_from_str(&s))
                .unwrap_or(ProfileFieldKind::Email);
            let label = fe
                .get("label")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| match kind {
                    ProfileFieldKind::Phone => "Phone".to_string(),
                    ProfileFieldKind::Email => "Email".to_string(),
                    ProfileFieldKind::Organization => "Organization".to_string(),
                    ProfileFieldKind::Address => "Address".to_string(),
                });
            let value = fe
                .get("value")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .unwrap_or_default();
            if !value.is_empty() {
                fields.push(ProfileFieldItem {
                    kind,
                    label,
                    value,
                    publish_public: false,
                });
            }
        }
    }
    Some(LocalProfileOverlayRecord {
        subject_address,
        display_name,
        bio,
        fields,
        updated_at_ms,
    })
}

pub(crate) fn apply_overlay_role_items(
    items: &[Item],
    overlays: &mut HashMap<String, LocalProfileOverlayRecord>,
) {
    for item in items {
        let Some(rec) = parse_local_profile_overlay_item(item) else {
            continue;
        };
        let replace = overlays
            .get(&rec.subject_address)
            .is_none_or(|prev| rec.updated_at_ms >= prev.updated_at_ms);
        if replace {
            if rec.is_empty() {
                overlays.remove(&rec.subject_address);
            } else {
                overlays.insert(rec.subject_address.clone(), rec);
            }
        }
    }
}

pub(crate) fn apply_contacts_role_items(
    items: &[Item],
    contacts: &mut HashMap<String, PeerContactInfo>,
    intro_statuses: &mut HashMap<String, String>,
) {
    for item in items {
        let Some(e) = extract_assoc_entries(item) else {
            continue;
        };
        match e.get("type").and_then(item_as_str).as_deref() {
            Some("PeerContact") => {
                if let (Some(root_addr), Some(dev), Some(dh_pk)) = (
                    e.get("root_address").and_then(item_as_str),
                    e.get("device_name").and_then(item_as_str),
                    e.get("dh_pubkey").and_then(extract_var_bytes),
                ) {
                    let auth_pk = e.get("author_pubkey").and_then(extract_var_bytes);
                    let mut dm_out = e.get("dm_out_secret").and_then(extract_bytes_32);
                    let mut dm_in = e.get("dm_in_secret").and_then(extract_bytes_32);
                    let mut rv_tok = e.get("intro_rv_token").and_then(extract_bytes_32);
                    let last_seen = e
                        .get("last_seen_ms")
                        .and_then(mapper::item_as_i64)
                        .unwrap_or(0);
                    let mut slots: Vec<String> = match e.get("device_slots") {
                        Some(Item::List(l)) => {
                            sanitize_slot_list(l.iter().filter_map(item_as_str))
                        }
                        _ => Vec::new(),
                    };
                    let mut merged_dh = dh_pk;
                    let mut merged_auth = auth_pk;
                    if let Some(prev) = contacts.get(&root_addr) {
                        for ps in &prev.known_device_slots {
                            if !slots.contains(ps) {
                                slots.push(ps.clone());
                            }
                        }
                        if merged_dh.is_empty() {
                            merged_dh = prev.dh_pubkey.clone();
                        }
                        if merged_auth.is_none() {
                            merged_auth = prev.author_pubkey.clone();
                        }
                        if dm_out.is_none() {
                            dm_out = prev.dm_out_secret;
                        }
                        if dm_in.is_none() {
                            dm_in = prev.dm_in_secret;
                        }
                        if rv_tok.is_none() {
                            rv_tok = prev.intro_rv_token;
                        }
                    }
                    let slots = sanitize_slot_list(slots);
                    contacts.insert(
                        root_addr.clone(),
                        PeerContactInfo {
                            root_address: root_addr,
                            device_name: dev,
                            dh_pubkey: merged_dh,
                            author_pubkey: merged_auth,
                            dm_out_secret: dm_out,
                            dm_in_secret: dm_in,
                            intro_rv_token: rv_tok,
                            known_device_slots: slots,
                            last_seen_ms: last_seen,
                        },
                    );
                }
            }
            Some("IntroDecision") => {
                if let (Some(inv_id), Some(st)) = (
                    e.get("invite_id").and_then(item_as_str),
                    e.get("status").and_then(item_as_str),
                ) {
                    intro_statuses.insert(inv_id, st);
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn register_persona_role_caps_for_record(
    db_path: &Path,
    pkeys: &NodeKeys,
    mut recorded_vault_roles_out: Option<&mut HashSet<String>>,
    mut vault_devices_out: Option<&mut HashMap<String, VaultDeviceRecord>>,
) -> (HashMap<String, StreamWriteCap>, u64) {
    let mut role_caps: HashMap<String, StreamWriteCap> = HashMap::new();
    let mut vault_frontier = 0u64;
    if !pkeys.provisioned {
        return (role_caps, vault_frontier);
    }
    if pkeys.persona_index == 0 {
        vault_frontier = register_write_cap_in_store(db_path, &pkeys.vault_cap);
        for role in DEFAULT_ROLES {
            let cap = pkeys.derive_role_cap(role);
            let _ = register_write_cap_in_store(db_path, &cap);
            role_caps.insert(role.to_string(), cap);
        }
        let mut vault_items = Vec::new();
        for (ep, ep_sec) in pkeys.all_vault_epoch_secrets() {
            let v_rcap = pkeys.derive_vault_read_cap_for_slot_at_epoch(
                &pkeys.base_device_slot_hex,
                ep,
                &ep_sec,
            );
            let _ = register_read_cap_in_store(db_path, &v_rcap);
            vault_items.extend(read_stream_with_frontier(db_path, &v_rcap.stream_id).0);
        }
        for item in &vault_items {
            if let Some(entries) = extract_assoc_entries(item) {
                match entries.get("type").and_then(item_as_str).as_deref() {
                    Some("VaultStream") => {
                        if let Some(role) = entries.get("role").and_then(item_as_str) {
                            let expected_sid = pkeys.derive_role_cap(&role).stream_id;
                            let item_sid = entries
                                .get("stream_id")
                                .and_then(item_as_str)
                                .unwrap_or_default();
                            if item_sid == expected_sid {
                                if let Some(ref mut rec) = recorded_vault_roles_out {
                                    rec.insert(role);
                                }
                            } else if let Some(cap) = StreamWriteCap::from_item(item) {
                                let _ = register_write_cap_in_store(db_path, &cap);
                                role_caps.insert(role.clone(), cap);
                                if let Some(ref mut rec) = recorded_vault_roles_out {
                                    rec.insert(role);
                                }
                            }
                        }
                    }
                    Some("VaultDevice") => {
                        if let Some(ref mut devs) = vault_devices_out {
                            if let Some(rec) = parse_vault_device_entry(&entries) {
                                upsert_vault_device_record(devs, rec);
                            }
                        }
                    }
                    Some("VaultCustomStream") => {
                        let owner_match = entries
                            .get("owner_root")
                            .and_then(item_as_str)
                            .is_none_or(|o| o.is_empty() || o == pkeys.root_address);
                        let owner_keys_opt = owner_match.then_some(pkeys);
                        let _ = apply_vault_custom_stream_item(
                            db_path,
                            owner_keys_opt,
                            &pkeys.root_address,
                            item,
                        );
                    }
                    Some("VaultFollowedStream") => {
                        let _ = apply_vault_followed_stream_item(
                            db_path,
                            &pkeys.root_address,
                            item,
                        );
                    }
                    _ => {}
                }
            }
        }
    } else {
        for role in ["contacts", "media"] {
            let cap = pkeys.derive_role_cap(role);
            let _ = register_write_cap_in_store(db_path, &cap);
            role_caps.insert(role.to_string(), cap);
        }
        // Re-attach this secondary persona's fresh delegated script keyring to any
        // `VaultCustomStream`s it owns (in case `vault` replayed before `personas` hydrated).
        let mut vault_items = Vec::new();
        for (ep, ep_sec) in pkeys.all_vault_epoch_secrets() {
            let v_rcap = pkeys.derive_vault_read_cap_for_slot_at_epoch(
                &pkeys.base_device_slot_hex,
                ep,
                &ep_sec,
            );
            let _ = register_read_cap_in_store(db_path, &v_rcap);
            vault_items.extend(read_stream_with_frontier(db_path, &v_rcap.stream_id).0);
        }
        for item in &vault_items {
            if let Some(entries) = extract_assoc_entries(item) {
                if entries.get("type").and_then(item_as_str).as_deref() == Some("VaultCustomStream")
                    && entries
                        .get("owner_root")
                        .and_then(item_as_str)
                        .as_deref()
                        == Some(pkeys.root_address.as_str())
                {
                    let _ = apply_vault_custom_stream_item(
                        db_path,
                        Some(pkeys),
                        &pkeys.root_address,
                        item,
                    );
                }
            }
        }
    }
    grant_persona_own_system_streams(db_path, pkeys, &role_caps);
    (role_caps, vault_frontier)
}

pub(crate) fn default_public_identity_for_record(
    rec: &seed::PersistedPersonaRecord,
    fallback_dev_name: &str,
) -> PublicIdentity {
    let eff_name = if !rec.label.trim().is_empty() {
        rec.label.trim().to_string()
    } else if rec.is_anonymous {
        format!("Anon #{}", rec.index)
    } else {
        fallback_dev_name.to_string()
    };
    let (initials, handle) = if rec.is_anonymous {
        ("🕶️".to_string(), "@anon".to_string())
    } else {
        compute_initials_and_handle(&eff_name)
    };
    PublicIdentity {
        address: rec.root_address.clone(),
        display_name: eff_name,
        handle,
        initials,
        bio: String::new(),
        avatar_bytes: None,
    }
}

pub(crate) fn reconcile_vault_persona_locked(
    db_path: &Path,
    parsed: &ParsedVaultPersona,
    guard: &mut SessionInner,
) -> Option<(seed::PersistedPersonaRecord, NodeKeys, HashMap<String, StreamWriteCap>, bool)> {
    let mut drawer = guard.drawer_state.clone()?;
    let anchor_rec = drawer.normalized_personas().into_iter().next()?;
    if let Some(existing_rec) = guard.persona_records.get_mut(&parsed.root_address) {
        let mut drawer_dirty = false;
        if !parsed.label.trim().is_empty()
            && !parsed.is_anonymous
            && existing_rec.label != parsed.label
        {
            existing_rec.label = parsed.label.clone();
            drawer_dirty = true;
            if let Some(prof) = guard.persona_profiles.get_mut(&parsed.root_address) {
                let (initials, handle) = compute_initials_and_handle(&parsed.label);
                prof.display_name = parsed.label.clone();
                prof.initials = initials;
                prof.handle = handle;
                if guard.active_root_address == parsed.root_address {
                    guard.public_identity = prof.clone();
                }
            }
        }
        if !parsed.avatar_glyph.trim().is_empty()
            && existing_rec.avatar_glyph != parsed.avatar_glyph
        {
            existing_rec.avatar_glyph = parsed.avatar_glyph.clone();
            drawer_dirty = true;
        }
        if parsed.root_published && !existing_rec.root_published {
            existing_rec.root_published = true;
            drawer_dirty = true;
            if let Some(pk) = guard.personas_keys.get_mut(&parsed.root_address) {
                pk.root_published = true;
            }
            grant_stream_to_persona(db_path, &parsed.root_address, &parsed.root_address);
        }
        if !parsed.cold_recovery_box.is_empty() && existing_rec.cold_recovery_box.is_empty() {
            existing_rec.cold_recovery_box = parsed.cold_recovery_box.clone();
            drawer_dirty = true;
        }
        if drawer_dirty {
            if let Some(dp) = drawer
                .personas
                .iter_mut()
                .find(|p| p.root_address == parsed.root_address)
            {
                dp.label = existing_rec.label.clone();
                dp.avatar_glyph = existing_rec.avatar_glyph.clone();
                dp.root_published = existing_rec.root_published;
                if dp.cold_recovery_box.is_empty() && !existing_rec.cold_recovery_box.is_empty() {
                    dp.cold_recovery_box = existing_rec.cold_recovery_box.clone();
                }
            }
            guard.drawer_state = Some(drawer);
        }
        return None;
    }

    if parsed.cold_derived || parsed.index == 0 {
        return None;
    }
    let eff_label = if !parsed.label.trim().is_empty() {
        parsed.label.clone()
    } else if parsed.is_anonymous {
        format!("Anon #{}", parsed.index)
    } else {
        format!("Persona #{}", parsed.index)
    };
    let mut rec = hydrate_isolated_persona_record(
        parsed,
        &anchor_rec,
        &drawer.device_slot_hex,
        guard.pending_cold_recovery_dh_sk.as_deref(),
        eff_label,
    )?;
    if rec.root_address != parsed.root_address {
        return None;
    }
    rec.root_published = parsed.root_published;
    if drawer.personas.is_empty() {
        drawer.personas = drawer.normalized_personas();
    }
    if !drawer.personas.iter().any(|p| p.root_address == rec.root_address) {
        drawer.personas.push(rec.clone());
    }
    if drawer.next_persona_index <= rec.index {
        drawer.next_persona_index = rec.index.saturating_add(1);
    }
    drawer.sync_legacy_fields_from_active();
    guard.drawer_state = Some(drawer.clone());

    let pkeys = NodeKeys::from_drawer_and_persona(&drawer, &anchor_rec, &rec, false);
    let (proles, _) = register_persona_role_caps_for_record(db_path, &pkeys, None, None);
    let mut p_contacts = HashMap::new();
    let mut p_overlays = HashMap::new();
    for (ep, ep_sec) in pkeys.all_vault_epoch_secrets() {
        let own_ccap = pkeys.derive_role_read_cap_for_slot_at_epoch(
            "contacts",
            &pkeys.device_slot_hex,
            ep,
            &ep_sec,
        );
        let _ = register_read_cap_in_store(db_path, &own_ccap);
        let (c_items, _) = read_stream_with_frontier(db_path, &own_ccap.stream_id);
        apply_contacts_role_items(&c_items, &mut p_contacts, &mut guard.intro_statuses);
        apply_overlay_role_items(&c_items, &mut p_overlays);
        for slot in &pkeys.known_device_slots {
            let rcap = pkeys.derive_role_read_cap_for_slot_at_epoch("contacts", slot, ep, &ep_sec);
            let _ = register_read_cap_in_store(db_path, &rcap);
            let (c_items, _) = read_stream_with_frontier(db_path, &rcap.stream_id);
            apply_contacts_role_items(&c_items, &mut p_contacts, &mut guard.intro_statuses);
            apply_overlay_role_items(&c_items, &mut p_overlays);
        }
    }
    let prof = default_public_identity_for_record(&rec, &guard.device_name);

    if !guard.personas_order.contains(&rec.root_address) {
        guard.personas_order.push(rec.root_address.clone());
    }
    guard.personas_keys.insert(rec.root_address.clone(), pkeys.clone());
    guard.persona_records.insert(rec.root_address.clone(), rec.clone());
    guard.persona_role_caps.insert(rec.root_address.clone(), proles.clone());
    guard.persona_contacts.insert(rec.root_address.clone(), p_contacts);
    guard.persona_overlays.insert(rec.root_address.clone(), p_overlays);
    guard.persona_profiles.insert(rec.root_address.clone(), prof);
    Some((rec, pkeys, proles, true))
}

pub(crate) fn hydrate_isolated_persona_record(
    parsed: &ParsedVaultPersona,
    anchor_rec: &seed::PersistedPersonaRecord,
    my_base_slot: &str,
    cold_recovery_dh_sk: Option<&[u8; 32]>,
    eff_label: String,
) -> Option<seed::PersistedPersonaRecord> {
    if let Some(sealed) = parsed.device_grants.get(my_base_slot) {
        let ctx = format!("subverse-persona-grant-v2:{}:{my_base_slot}", parsed.index);
        if let Ok(pt) =
            seed::open_with_kem_secret(&anchor_rec.working_dh_sk, ctx.as_bytes(), sealed)
        {
            if let Ok(gbox) = serde_json::from_slice::<PersonaDeviceGrantBox>(&pt) {
                if let Ok((bundle_edn, _, _, root_id_bytes, child_hash, hop_depth)) =
                    complete_kcats_chain_grant(
                        &gbox.grant_edn,
                        &anchor_rec.working_pk,
                        &anchor_rec.working_sk,
                    )
                {
                    let root_address = encode_b64(&root_id_bytes);
                    if root_address == parsed.root_address {
                        let cold_box = if !gbox.cold_recovery_box.is_empty() {
                            gbox.cold_recovery_box.clone()
                        } else {
                            parsed.cold_recovery_box.clone()
                        };
                        return Some(seed::PersistedPersonaRecord {
                            index: parsed.index,
                            is_anonymous: parsed.is_anonymous,
                            cold_derived: false,
                            label: eff_label.clone(),
                            avatar_glyph: parsed.avatar_glyph.clone(),
                            root_published: parsed.root_published,
                            root_address,
                            root_id_bytes,
                            root_pk: gbox.root_pk.clone(),
                            deleg_bundle_edn: bundle_edn,
                            working_sk: anchor_rec.working_sk,
                            working_pk: anchor_rec.working_pk.clone(),
                            working_dh_sk: anchor_rec.working_dh_sk,
                            working_dh_pk: anchor_rec.working_dh_pk.clone(),
                            persona_dh_sk: gbox.persona_dh_sk,
                            persona_dh_pk: gbox.persona_dh_pk.clone(),
                            persona_group_secret: gbox.persona_group_secret,
                            persona_slot_key: gbox.persona_slot_key,
                            cold_recovery_box: cold_box,
                            hop_depth,
                            child_hash,
                        });
                    }
                }
            }
        }
    }
    if let Some(cold_sk) = cold_recovery_dh_sk {
        if !parsed.cold_recovery_box.is_empty() {
            if let Ok(rec) = recover_isolated_persona_from_cold_box(
                cold_sk,
                parsed.index,
                parsed.is_anonymous,
                eff_label,
                parsed.avatar_glyph.clone(),
                &parsed.cold_recovery_box,
            ) {
                if rec.root_address == parsed.root_address {
                    return Some(rec);
                }
            }
        }
    }
    None
}

pub(crate) fn build_settings_item(
    shipping_address: &str,
    saved_relays: &[String],
    seeded_batteries: &[String],
) -> Item {
    let relay_list: List = saved_relays.iter().map(|r| r.clone().fit()).collect();
    let seeded_list: List = seeded_batteries.iter().map(|b| b.clone().fit()).collect();
    assoc::Association::derive_iter([
        (fit!("type"), fit!("NodeSettings")),
        (fit!("id"), fit!("settings_main")),
        (fit!("name"), fit!("Settings")),
        (fit!("shipping_address"), shipping_address.to_string().fit()),
        (fit!("relays"), relay_list.fit()),
        (fit!("seeded_batteries"), seeded_list.fit()),
    ])
    .fit()
}

/// Applies a `NodeSettings` item into `(shipping_address, saved_relays, seeded_batteries)`,
/// returning any newly added relay addresses.
pub(crate) fn apply_node_settings_item(
    item: &Item,
    shipping_address: &mut String,
    saved_relays: &mut Vec<String>,
    seeded_batteries: &mut Vec<String>,
) -> Vec<String> {
    let mut new_relays = Vec::new();
    let Some(e) = extract_assoc_entries(item) else {
        return new_relays;
    };
    if e.get("type").and_then(item_as_str).as_deref() != Some("NodeSettings") {
        return new_relays;
    }
    if let Some(addr) = e.get("shipping_address").and_then(item_as_str) {
        if !addr.is_empty() {
            *shipping_address = addr;
        }
    }
    if let Some(Item::List(rels)) = e.get("relays") {
        for r in rels.iter().filter_map(item_as_str) {
            if !r.is_empty() && !saved_relays.contains(&r) {
                saved_relays.push(r.clone());
                new_relays.push(r);
            }
        }
    }
    if let Some(Item::List(seeded)) = e.get("seeded_batteries") {
        for b in seeded.iter().filter_map(item_as_str) {
            if !b.is_empty() && !seeded_batteries.contains(&b) {
                seeded_batteries.push(b);
            }
        }
    }
    new_relays
}

pub(crate) fn build_peer_contact_item(c: &PeerContactInfo) -> Item {
    let slots_list: List = c
        .known_device_slots
        .iter()
        .map(|s| s.clone().fit())
        .collect();
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("PeerContact")),
        (fit!("id"), format!("peer_contact_{}", c.root_address).fit()),
        (fit!("name"), c.device_name.clone().fit()),
        (fit!("root_address"), c.root_address.clone().fit()),
        (fit!("device_name"), c.device_name.clone().fit()),
        (fit!("dh_pubkey"), c.dh_pubkey.clone().fit()),
        (fit!("device_slots"), slots_list.fit()),
        (fit!("last_seen_ms"), Item::Int(c.last_seen_ms)),
    ];
    if let Some(ref apk) = c.author_pubkey {
        pairs.push((fit!("author_pubkey"), apk.clone().fit()));
    }
    if let Some(ref out_sec) = c.dm_out_secret {
        pairs.push((fit!("dm_out_secret"), out_sec.to_vec().fit()));
    }
    if let Some(ref in_sec) = c.dm_in_secret {
        pairs.push((fit!("dm_in_secret"), in_sec.to_vec().fit()));
    }
    if let Some(ref rv_tok) = c.intro_rv_token {
        pairs.push((fit!("intro_rv_token"), rv_tok.to_vec().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn build_intro_decision_item(invite_id: &str, status: &str) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("IntroDecision")),
        (fit!("id"), format!("intro_dec_{invite_id}").fit()),
        (fit!("name"), invite_id.to_string().fit()),
        (fit!("invite_id"), invite_id.to_string().fit()),
        (fit!("status"), status.to_string().fit()),
    ])
    .fit()
}

pub(crate) fn build_trusted_identity_node_item(address: &str, display_name: &str) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("SubverseIdentity")),
        (fit!("id"), format!("subverse_{address}").fit()),
        (fit!("name"), display_name.to_string().fit()),
        (fit!("display_name"), display_name.to_string().fit()),
        (fit!("address"), address.to_string().fit()),
        (fit!("status"), fit!("active")),
        (fit!("public_profile_stream"), address.to_string().fit()),
    ])
    .fit()
}

pub(crate) fn build_same_actor_edge_item(
    source_address: &str,
    target_address: &str,
    verified_at_ms: i64,
    peer_address: &str,
) -> Item {
    build_same_actor_edge_item_ext(
        source_address,
        target_address,
        verified_at_ms,
        peer_address,
        None,
        None,
        None,
        false,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_same_actor_edge_item_ext(
    source_address: &str,
    target_address: &str,
    verified_at_ms: i64,
    peer_address: &str,
    role: Option<&str>,
    label: Option<&str>,
    primary: Option<&str>,
    revoked: bool,
) -> Item {
    let mut pairs = vec![
        (
            fit!("edge_id"),
            format!("same_{source_address}_{target_address}").fit(),
        ),
        (
            fit!("source_id"),
            format!("subverse_{source_address}").fit(),
        ),
        (fit!("relation"), fit!("same_actor_as")),
        (
            fit!("target_id"),
            format!("subverse_{target_address}").fit(),
        ),
        (fit!("verified_at_ms"), Item::Int(verified_at_ms)),
        (fit!("peer_address"), peer_address.to_string().fit()),
    ];
    if let Some(r) = role.map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push((fit!("role"), r.to_string().fit()));
    }
    if let Some(l) = label.map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push((fit!("label"), l.to_string().fit()));
    }
    if let Some(p) = primary.map(str::trim).filter(|s| !s.is_empty()) {
        pairs.push((fit!("primary"), p.to_string().fit()));
    }
    if revoked {
        pairs.push((fit!("revoked"), true.fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn normalize_intro_method(raw: &str, is_self: bool) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "self" | "qr" | "direct" => "self",
        "brokered" | "online" | "third_party" => "brokered",
        _ => {
            if is_self {
                "self"
            } else {
                "brokered"
            }
        }
    }
}

pub(crate) fn lookup_direct_intro_policy(
    store: &graph_store::store::GraphStore,
    target_address: &str,
    contacts_sids: &[String],
    fallback_can_introduce: bool,
) -> (String, IntroPolicy) {
    let target_node_id = format!("subverse_{target_address}");
    let mut method = String::new();
    let mut direct_can_introduce = fallback_can_introduce;
    let mut policy_opt: Option<String> = None;
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT _stream_id, properties FROM current_edges WHERE target_id = ?1 AND relation = 'introduced' ORDER BY timestamp DESC, _stream_id DESC, id DESC",
    ) {
        if let Ok(rows) = stmt.query_map([target_node_id.as_str()], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        }) {
            if let Some((_, props_str)) =
                rows.flatten().find(|(sid, _)| contacts_sids.contains(sid))
            {
                if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&props_str) {
                    if let Some(m) = map.get("method").and_then(|v| v.as_str()) {
                        method = m.to_string();
                    }
                    if let Some(ci) = map.get("can_introduce").and_then(|v| v.as_bool()) {
                        direct_can_introduce = ci;
                    } else if let Some(n) = map.get("can_introduce").and_then(|v| v.as_i64()) {
                        direct_can_introduce = n != 0;
                    }
                    if let Some(ip) = map.get("intro_policy").and_then(|v| v.as_str()) {
                        policy_opt = Some(ip.to_string());
                    }
                }
            }
        }
    }
    let policy = IntroPolicy::from_str_or_bool(policy_opt.as_deref(), direct_can_introduce);
    (method, policy)
}

pub(crate) fn build_introduced_edge_item(
    introducer_address: &str,
    subject_address: &str,
    method: &str,
    intro_policy: IntroPolicy,
    local_name: &str,
    introduced_at_ms: i64,
) -> Item {
    assoc::Association::derive_iter([
        (
            fit!("edge_id"),
            format!("intro_{introducer_address}_{subject_address}").fit(),
        ),
        (
            fit!("source_id"),
            format!("subverse_{introducer_address}").fit(),
        ),
        (fit!("relation"), fit!("introduced")),
        (
            fit!("target_id"),
            format!("subverse_{subject_address}").fit(),
        ),
        (fit!("method"), method.to_string().fit()),
        (
            fit!("can_introduce"),
            intro_policy.allows_introductions().fit(),
        ),
        (
            fit!("intro_policy"),
            intro_policy.as_str().to_string().fit(),
        ),
        (fit!("local_name"), local_name.to_string().fit()),
        (fit!("introduced_at"), Item::Int(introduced_at_ms)),
    ])
    .fit()
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_weave_spec_item(
    summary: &WeaveSummary,
    kind: WeaveKind,
    owner_root: Option<&str>,
    linked_local_roots: &[String],
    is_paused: bool,
    is_hidden: bool,
    battery_id: Option<&str>,
    room_id: Option<&str>,
    peer_root: Option<&str>,
    peer_dh_pub: Option<&[u8]>,
    peer_author_pk: Option<&[u8]>,
    dm_out_secret: Option<&[u8; 32]>,
    dm_in_secret: Option<&[u8; 32]>,
    intro_rv_token: Option<&[u8; 32]>,
    input_caps: &[StreamReadCap],
    output_caps: &[StreamWriteCap],
    program_item: Option<&Item>,
    explicit_notify_policy: Option<&str>,
    citation_prefix: Option<&str>,
    inline_module: Option<&Item>,
    declared_schemas: &[String],
    wrap_local_input: bool,
    role_output: Option<&str>,
    intro_note: Option<&str>,
) -> Item {
    let inputs_list: List = input_caps.iter().map(StreamReadCap::to_item).collect();
    let outputs_list: List = output_caps.iter().map(StreamWriteCap::to_write_item).collect();
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Weave")),
        (fit!("id"), summary.weave_id.clone().fit()),
        (fit!("name"), summary.title.clone().fit()),
        (fit!("title"), summary.title.clone().fit()),
        (fit!("icon"), summary.avatar_glyph.clone().fit()),
        (fit!("status"), if is_paused { fit!("paused") } else { fit!("active") }),
        (fit!("weave_kind"), kind.as_str().to_string().fit()),
        (fit!("local-input?"), summary.has_local_input.fit()),
        (fit!("anonymous?"), summary.is_anonymous.fit()),
        (fit!("hidden?"), is_hidden.fit()),
        (fit!("provenance"), summary.provenance.clone().fit()),
        (fit!("inputs"), inputs_list.fit()),
        (fit!("outputs"), outputs_list.fit()),
        (
            fit!("program"),
            program_item
                .cloned()
                .unwrap_or_else(default_chat_weaver_program),
        ),
    ];
    if let Some(oroot) = owner_root.filter(|s| !s.trim().is_empty()) {
        pairs.push((fit!("owner_root"), oroot.to_string().fit()));
    }
    if !linked_local_roots.is_empty() {
        let linked_list: List = linked_local_roots.iter().map(|s| s.clone().fit()).collect();
        pairs.push((fit!("linked_roots"), linked_list.fit()));
    }
    if let Some(bid) = battery_id {
        pairs.push((fit!("battery_id"), bid.to_string().fit()));
    }
    if let Some(rid) = room_id {
        pairs.push((fit!("room_id"), rid.to_string().fit()));
    }
    if let Some(pr) = peer_root {
        pairs.push((fit!("peer_root"), pr.to_string().fit()));
    }
    if let Some(dh) = peer_dh_pub {
        pairs.push((fit!("peer_dh_pub"), dh.to_vec().fit()));
    }
    if let Some(pk) = peer_author_pk {
        pairs.push((fit!("peer_author_pk"), pk.to_vec().fit()));
    }
    if let Some(out_s) = dm_out_secret {
        pairs.push((fit!("dm_out_secret"), out_s.to_vec().fit()));
    }
    if let Some(in_s) = dm_in_secret {
        pairs.push((fit!("dm_in_secret"), in_s.to_vec().fit()));
    }
    if let Some(rv_t) = intro_rv_token {
        pairs.push((fit!("intro_rv_token"), rv_t.to_vec().fit()));
    }
    if let Some(np) = explicit_notify_policy {
        pairs.push((fit!("notify_policy"), np.to_string().fit()));
    }
    if let Some(cp) = citation_prefix {
        pairs.push((fit!("citation-prefix"), cp.to_string().fit()));
    }
    if let Some(im) = inline_module {
        pairs.push((fit!("module"), im.clone()));
    }
    if !declared_schemas.is_empty() {
        let s_list: List = declared_schemas.iter().map(|s| s.clone().fit()).collect();
        pairs.push((fit!("schemas"), s_list.fit()));
    }
    if wrap_local_input {
        pairs.push((fit!("wrap-input?"), true.fit()));
    }
    if let Some(ro) = role_output.filter(|s| !s.trim().is_empty()) {
        pairs.push((fit!("role-output"), ro.to_string().fit()));
    }
    if let Some(n) = intro_note.filter(|s| !s.trim().is_empty()) {
        pairs.push((fit!("note"), n.to_string().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn build_weave_spec_from_instance(w: &WeaveInstance) -> Item {
    build_weave_spec_item(
        &w.summary,
        w.kind,
        w.owner_root.as_deref(),
        &w.linked_local_roots,
        w.is_paused,
        w.is_hidden,
        w.battery_id.as_deref(),
        w.room_id.as_deref(),
        w.peer_root.as_deref(),
        w.peer_dh_pub.as_deref(),
        w.peer_author_pk.as_deref(),
        w.dm_out_secret.as_ref(),
        w.dm_in_secret.as_ref(),
        w.intro_rv_token.as_ref(),
        &w.input_caps,
        &w.output_caps,
        w.program_item.as_ref(),
        w.explicit_notify_policy.as_deref(),
        w.citation_prefix.as_deref(),
        w.inline_module.as_ref(),
        &w.declared_schemas,
        w.wrap_local_input,
        w.role_output.as_deref(),
        w.intro_note.as_deref(),
    )
}

pub(crate) fn build_archived_weave_item(w: &WeaveInstance) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Weave")),
        (fit!("id"), w.summary.weave_id.clone().fit()),
        (fit!("name"), w.summary.title.clone().fit()),
        (fit!("title"), w.summary.title.clone().fit()),
        (fit!("status"), fit!("archived")),
        (fit!("weave_kind"), w.kind.as_str().to_string().fit()),
    ];
    if let Some(ref bid) = w.battery_id {
        pairs.push((fit!("battery_id"), bid.clone().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn queue_role_write(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    role: &str,
    item: Item,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    if is_global_vault_role(role) {
        let anchor_keys = guard
            .personas_order
            .first()
            .and_then(|r| guard.personas_keys.get(r))
            .cloned()
            .unwrap_or_else(|| keys.clone());
        let cap = guard
            .persona_role_caps
            .entry(anchor_keys.root_address.clone())
            .or_default()
            .entry(role.to_string())
            .or_insert_with(|| anchor_keys.derive_role_cap(role))
            .clone();
        if guard.active_root_address == anchor_keys.root_address {
            guard.role_caps.insert(role.to_string(), cap.clone());
        }
        if guard.recorded_vault_roles.insert(role.to_string()) {
            writes.push((
                anchor_keys.vault_cap.clone(),
                vec![build_vault_stream_item(role, &cap)],
            ));
        }
        writes.push((cap, vec![item]));
    } else {
        let p_caps = guard
            .persona_role_caps
            .entry(keys.root_address.clone())
            .or_default();
        let cap = p_caps
            .entry(role.to_string())
            .or_insert_with(|| keys.derive_role_cap(role))
            .clone();
        if guard.active_root_address == keys.root_address {
            guard.role_caps.insert(role.to_string(), cap.clone());
        }
        if keys.persona_index == 0 && guard.recorded_vault_roles.insert(role.to_string()) {
            writes.push((
                keys.vault_cap.clone(),
                vec![build_vault_stream_item(role, &cap)],
            ));
        }
        writes.push((cap, vec![item]));
    }
}

pub(crate) fn queue_weave_persist(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    weave_id: &str,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    let Some(w) = guard.weaves.get(weave_id) else {
        return;
    };
    if w.kind == WeaveKind::Workspace {
        return;
    }
    if w.kind == WeaveKind::Custom && w.program_item.as_ref().is_some_and(contains_ephemeral_item) {
        return;
    }
    let spec_item = build_weave_spec_from_instance(w);
    queue_role_write(keys, guard, "weaves", spec_item, writes);
}

pub(crate) fn parse_room_slug(raw_room: &str) -> (String, String, String) {
    let trimmed = raw_room.trim();
    if trimmed.eq_ignore_ascii_case("party") || trimmed.eq_ignore_ascii_case("saturday party") {
        (
            "party".to_string(),
            "Saturday Party".to_string(),
            "🎉".to_string(),
        )
    } else {
        let slug = trimmed.strip_prefix("room:").unwrap_or(trimmed);
        (
            format!("room:{slug}"),
            format!("#{slug}"),
            "👥".to_string(),
        )
    }
}

pub(crate) enum IntroGateOutcome {
    NotIntro,
    OwnSentIntro { invite_id: String },
    DropSilently,
    Ask {
        view: PendingIntroView,
        subject_dh: Vec<u8>,
        subject_slots: Vec<String>,
        intro_rv_token: Option<[u8; 32]>,
    },
    AutoAccept {
        view: PendingIntroView,
        subject_dh: Vec<u8>,
        subject_slots: Vec<String>,
        intro_rv_token: Option<[u8; 32]>,
    },
}

/// Cryptographically verifies an incoming `IntroductionInvite` inside a `Message`:
/// 1. Stream owner (`cap.root_id` / `identities.asserter`) MUST equal `introducer_address`.
/// 2. Neither `introducer_address` nor `subject_address` is revoked (`dead_identity_reason`).
/// 3. `(self_root)-[:introduced*1..6]->(introducer_address)` across `contacts_sids` MUST have
///    `in_trust_path == true` AND `can_introduce == true`, and `intro_policy` (`Off` / `Ask` / `Auto`)
///    governs whether the invite is silently dropped, queued for manual confirmation, or auto-accepted.
pub(crate) fn evaluate_incoming_intro_invite(
    db_path: &Path,
    self_root: &str,
    contacts_sids: &[String],
    contacts: &HashMap<String, PeerContactInfo>,
    cap: &StreamReadCap,
    msg_item: &Item,
    sent_at_ms: i64,
) -> IntroGateOutcome {
    let Some(msg_entries) = extract_assoc_entries(msg_item) else {
        return IntroGateOutcome::NotIntro;
    };
    let Some(content) = msg_entries.get("content") else {
        return IntroGateOutcome::NotIntro;
    };
    let Some(inv_entries) = extract_assoc_entries(content) else {
        return IntroGateOutcome::NotIntro;
    };
    let is_intro = inv_entries
        .get("type")
        .and_then(item_as_str)
        .map(|t| {
            t.eq_ignore_ascii_case("introductioninvite") || t.eq_ignore_ascii_case("introinvite")
        })
        .unwrap_or(false);
    if !is_intro {
        return IntroGateOutcome::NotIntro;
    }

    let invite_id = inv_entries
        .get("id")
        .or_else(|| inv_entries.get("invite_id"))
        .and_then(item_as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_default();
    let introducer_address = inv_entries
        .get("introducer_address")
        .and_then(item_as_str)
        .unwrap_or_default();
    let wire_introducer_name = inv_entries
        .get("introducer_name")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Contact".to_string());
    let introducer_name = contacts
        .get(&introducer_address)
        .map(|c| c.device_name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(wire_introducer_name);
    let subject_address = inv_entries
        .get("subject_address")
        .and_then(item_as_str)
        .unwrap_or_default();
    let subject_display_name = inv_entries
        .get("subject_display_name")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Subverse User".to_string());
    let note = inv_entries
        .get("note")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(subject_dh) = inv_entries
        .get("subject_dh_pubkey")
        .and_then(extract_var_bytes)
        .filter(|b| !b.is_empty())
    else {
        return IntroGateOutcome::DropSilently;
    };
    let intro_rv_token = inv_entries
        .get("intro_rv_token")
        .and_then(extract_bytes_32);
    let subject_slots: Vec<String> = match inv_entries.get("subject_device_slots") {
        Some(Item::List(l)) => l
            .iter()
            .filter_map(item_as_str)
            .filter(|s| !s.is_empty())
            .collect(),
        _ => Vec::new(),
    };

    if invite_id.is_empty()
        || introducer_address.is_empty()
        || subject_address.is_empty()
        || subject_address == self_root
    {
        return IntroGateOutcome::DropSilently;
    }

    let Ok(introducer_bytes) = decode_digest_32(&introducer_address) else {
        return IntroGateOutcome::DropSilently;
    };
    let Ok(subject_bytes) = decode_digest_32(&subject_address) else {
        return IntroGateOutcome::DropSilently;
    };

    let stream_owner_addr = cap.root_id.map(|r| encode_b64(&r)).or_else(|| {
        kcats_db::open_shared_store(db_path)
            .ok()
            .and_then(|s| s.lock().ok().and_then(|g| g.stream_info(&cap.stream_id).ok()))
            .and_then(|info| info.root_id.map(|r| encode_b64(&r)))
    });
    if stream_owner_addr.as_deref() != Some(introducer_address.as_str()) {
        return IntroGateOutcome::DropSilently;
    }

    if introducer_address == self_root {
        return IntroGateOutcome::OwnSentIntro { invite_id };
    }

    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return IntroGateOutcome::DropSilently;
    };
    let Ok(store) = shared.lock() else {
        return IntroGateOutcome::DropSilently;
    };
    if store
        .dead_identity_reason(&introducer_bytes)
        .ok()
        .flatten()
        .is_some()
        || store
            .dead_identity_reason(&subject_bytes)
            .ok()
            .flatten()
            .is_some()
    {
        return IntroGateOutcome::DropSilently;
    }
    let contacts_refs: Vec<&str> = contacts_sids.iter().map(String::as_str).collect();
    let Ok(path_status) =
        store.verify_trust_path_multi(self_root, &introducer_address, &contacts_refs, 6)
    else {
        return IntroGateOutcome::DropSilently;
    };
    if !path_status.in_trust_path || !path_status.can_introduce {
        return IntroGateOutcome::DropSilently;
    }

    let (_, intro_policy) = lookup_direct_intro_policy(
        &store,
        &introducer_address,
        contacts_sids,
        path_status.can_introduce,
    );
    if !intro_policy.allows_introductions() {
        return IntroGateOutcome::DropSilently;
    }

    let introducer_weave_id = format!(
        "peer:{}",
        &introducer_address[..16.min(introducer_address.len())]
    );
    let view = PendingIntroView {
        invite_id,
        introducer_address,
        introducer_weave_id,
        introducer_name,
        subject_address,
        subject_display_name,
        note,
        sent_at_ms,
        status: "pending".to_string(),
    };

    match intro_policy {
        IntroPolicy::Off => IntroGateOutcome::DropSilently,
        IntroPolicy::Ask => IntroGateOutcome::Ask {
            view,
            subject_dh,
            subject_slots,
            intro_rv_token,
        },
        IntroPolicy::Auto => IntroGateOutcome::AutoAccept {
            view,
            subject_dh,
            subject_slots,
            intro_rv_token,
        },
    }
}

pub(crate) enum IdentityLinkOutcome {
    NotLink,
    DropSilently,
    IncomingIntent {
        challenge_id: String,
        current_address: String,
        linked_address: String,
        linked_kem_pk: Vec<u8>,
    },
    IncomingChallenge {
        challenge_id: String,
        challenger_address: String,
        linked_address: String,
        kem_ciphertext: Vec<u8>,
    },
    Accept {
        challenge_id: String,
        current_address: String,
        linked_address: String,
        verified_at_ms: i64,
    },
}

pub(crate) fn evaluate_incoming_identity_link(
    db_path: &Path,
    self_root: &str,
    contacts: &HashMap<String, PeerContactInfo>,
    pending_incoming_tags: &HashMap<String, (String, String, [u8; 32])>,
    cap: &StreamReadCap,
    msg_item: &Item,
    sent_at_ms: i64,
) -> IdentityLinkOutcome {
    let Some(msg_entries) = extract_assoc_entries(msg_item) else {
        return IdentityLinkOutcome::NotLink;
    };
    let Some(content) = msg_entries.get("content") else {
        return IdentityLinkOutcome::NotLink;
    };
    let Some(link_entries) = extract_assoc_entries(content) else {
        return IdentityLinkOutcome::NotLink;
    };
    let Some(link_type) = link_entries.get("type").and_then(item_as_str) else {
        return IdentityLinkOutcome::NotLink;
    };
    let ltype_low = link_type.to_ascii_lowercase();
    if !matches!(
        ltype_low.as_str(),
        "identitylinkintent" | "identitylinkchallenge" | "identitylinkproof"
    ) {
        return IdentityLinkOutcome::NotLink;
    }

    let stream_owner_addr = cap.root_id.map(|r| encode_b64(&r)).or_else(|| {
        kcats_db::open_shared_store(db_path)
            .ok()
            .and_then(|s| s.lock().ok().and_then(|g| g.stream_info(&cap.stream_id).ok()))
            .and_then(|info| info.root_id.map(|r| encode_b64(&r)))
    });

    match ltype_low.as_str() {
        "identitylinkintent" => {
            let challenge_id = link_entries
                .get("id")
                .or_else(|| link_entries.get("challenge_id"))
                .and_then(item_as_str)
                .unwrap_or_default();
            let current_address = link_entries
                .get("current_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let linked_address = link_entries
                .get("linked_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let peer_address = link_entries
                .get("peer_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            if current_address == self_root {
                return IdentityLinkOutcome::DropSilently;
            }
            if challenge_id.is_empty()
                || current_address.is_empty()
                || linked_address.is_empty()
                || current_address == linked_address
                || peer_address != self_root
                || stream_owner_addr.as_deref() != Some(current_address.as_str())
            {
                return IdentityLinkOutcome::DropSilently;
            }
            let Ok(cur_bytes) = decode_digest_32(&current_address) else {
                return IdentityLinkOutcome::DropSilently;
            };
            let Ok(linked_bytes) = decode_digest_32(&linked_address) else {
                return IdentityLinkOutcome::DropSilently;
            };
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                if let Ok(store) = shared.lock() {
                    if store
                        .dead_identity_reason(&cur_bytes)
                        .ok()
                        .flatten()
                        .is_some()
                        || store
                            .dead_identity_reason(&linked_bytes)
                            .ok()
                            .flatten()
                            .is_some()
                    {
                        return IdentityLinkOutcome::DropSilently;
                    }
                }
            }
            let Some(linked_kem_pk) = contacts
                .get(&linked_address)
                .map(|c| c.dh_pubkey.clone())
                .filter(|pk| !pk.is_empty())
                .or_else(|| {
                    let shared = kcats_db::open_shared_store(db_path).ok()?;
                    let store = shared.lock().ok()?;
                    let ident_id = format!("subverse_{linked_address}");
                    let props_str: String = store
                        .connection()
                        .query_row(
                            "SELECT d.properties
                             FROM current_edges e
                             JOIN current_nodes d ON d.id = e.target_id AND d._stream_id = e._stream_id
                             WHERE e._stream_id = ?1 AND e.source_id = ?2 AND e.relation = 'advertises_key' AND d.type = 'DiffieHellmanKey'
                             ORDER BY d.row_id DESC LIMIT 1",
                            [linked_address.as_str(), ident_id.as_str()],
                            |r| r.get(0),
                        )
                        .ok()?;
                    let val: serde_json::Value = serde_json::from_str(&props_str).ok()?;
                    let pk_b64 = val.get("pubkey")?.as_str()?;
                    decode_b64_or_hex(pk_b64).ok()
                })
            else {
                return IdentityLinkOutcome::DropSilently;
            };
            IdentityLinkOutcome::IncomingIntent {
                challenge_id,
                current_address,
                linked_address,
                linked_kem_pk,
            }
        }
        "identitylinkchallenge" => {
            let challenge_id = link_entries
                .get("id")
                .or_else(|| link_entries.get("challenge_id"))
                .and_then(item_as_str)
                .unwrap_or_default();
            let challenger_address = link_entries
                .get("current_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let linked_address = link_entries
                .get("linked_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let peer_address = link_entries
                .get("peer_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let Some(kem_ciphertext) = link_entries
                .get("kem_ciphertext")
                .and_then(mapper::resolve_bytes_field)
            else {
                return IdentityLinkOutcome::DropSilently;
            };
            if challenger_address == self_root {
                return IdentityLinkOutcome::DropSilently;
            }
            if challenge_id.is_empty()
                || challenger_address.is_empty()
                || linked_address.is_empty()
                || peer_address != self_root
                || stream_owner_addr.as_deref() != Some(challenger_address.as_str())
            {
                return IdentityLinkOutcome::DropSilently;
            }
            IdentityLinkOutcome::IncomingChallenge {
                challenge_id,
                challenger_address,
                linked_address,
                kem_ciphertext,
            }
        }
        "identitylinkproof" => {
            let challenge_id = link_entries
                .get("challenge_id")
                .or_else(|| link_entries.get("id"))
                .and_then(item_as_str)
                .unwrap_or_default();
            let current_address = link_entries
                .get("current_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let linked_address = link_entries
                .get("linked_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let peer_address = link_entries
                .get("peer_address")
                .and_then(item_as_str)
                .unwrap_or_default();
            let Some(proof) = link_entries.get("proof").and_then(extract_bytes_32) else {
                return IdentityLinkOutcome::DropSilently;
            };
            if current_address == self_root {
                return IdentityLinkOutcome::DropSilently;
            }
            if challenge_id.is_empty()
                || current_address.is_empty()
                || linked_address.is_empty()
                || current_address == linked_address
                || peer_address != self_root
                || stream_owner_addr.as_deref() != Some(current_address.as_str())
            {
                return IdentityLinkOutcome::DropSilently;
            }
            let Some((exp_cur, exp_linked, exp_tag)) = pending_incoming_tags.get(&challenge_id)
            else {
                return IdentityLinkOutcome::DropSilently;
            };
            if exp_cur != &current_address
                || exp_linked != &linked_address
                || !intro::constant_time_eq_tag(&proof, exp_tag)
            {
                return IdentityLinkOutcome::DropSilently;
            }
            let Ok(cur_bytes) = decode_digest_32(&current_address) else {
                return IdentityLinkOutcome::DropSilently;
            };
            let Ok(linked_bytes) = decode_digest_32(&linked_address) else {
                return IdentityLinkOutcome::DropSilently;
            };
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                if let Ok(store) = shared.lock() {
                    if store
                        .dead_identity_reason(&cur_bytes)
                        .ok()
                        .flatten()
                        .is_some()
                        || store
                            .dead_identity_reason(&linked_bytes)
                            .ok()
                            .flatten()
                            .is_some()
                    {
                        return IdentityLinkOutcome::DropSilently;
                    }
                }
            }
            IdentityLinkOutcome::Accept {
                challenge_id,
                current_address,
                linked_address,
                verified_at_ms: sent_at_ms,
            }
        }
        _ => IdentityLinkOutcome::NotLink,
    }
}

pub(crate) fn has_same_actor_edge_in_store(
    db_path: &Path,
    contacts_sids: &[String],
    source_address: &str,
    target_address: &str,
) -> bool {
    if contacts_sids.is_empty() {
        return false;
    }
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return false;
    };
    let Ok(store) = shared.lock() else {
        return false;
    };
    let src_id = format!("subverse_{source_address}");
    let dst_id = format!("subverse_{target_address}");
    let Ok(mut stmt) = store.connection().prepare(
        "SELECT _stream_id FROM current_edges WHERE relation = 'same_actor_as' AND source_id = ?1 AND target_id = ?2",
    ) else {
        return false;
    };
    let Ok(rows) = stmt.query_map([src_id.as_str(), dst_id.as_str()], |r| r.get::<_, String>(0)) else {
        return false;
    };
    let found = rows.flatten().any(|sid| contacts_sids.contains(&sid));
    found
}

/// Extracts `[type "Snippet"]` either at top level or wrapped inside a `Message`'s `content`/`payload`.
/// Returns `(target_id, op_opt, code, sent_at_ms, notify_explicit)`.
pub(crate) fn extract_snippet_from_stream_item(
    ev_item: &Item,
) -> Option<(String, Option<String>, String, i64, bool)> {
    let entries = extract_assoc_entries(ev_item)?;
    let outer_type = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    let outer_sent = entries
        .get("sent_at")
        .and_then(mapper::item_as_i64)
        .unwrap_or_else(now_epoch_ms);
    let outer_notify = entries.get("notify").is_some_and(axiom::is_truthy);

    let snip_entries = if outer_type == "snippet" {
        entries
    } else if matches!(outer_type.as_str(), "message" | "chatmessage") {
        let inner = entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .and_then(extract_assoc_entries)?;
        let inner_type = inner
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();
        if inner_type != "snippet" {
            return None;
        }
        inner
    } else {
        return None;
    };

    let target_id = snip_entries
        .get("target")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "root".to_string());
    let op = snip_entries
        .get("op")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let code = snip_entries
        .get("code")
        .and_then(item_as_str)
        .unwrap_or_default();
    let sent_at = snip_entries
        .get("sent_at")
        .and_then(mapper::item_as_i64)
        .unwrap_or(outer_sent);
    let notify = outer_notify || snip_entries.get("notify").is_some_and(axiom::is_truthy);
    Some((target_id, op, code, sent_at, notify))
}

/// Unwraps a top-level or `Message`-wrapped `Snippet` into a raw `[type "Snippet"]` association.
pub(crate) fn unwrap_snippet_item(ev_item: &Item) -> Option<Item> {
    let entries = extract_assoc_entries(ev_item)?;
    let outer_type = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if outer_type == "snippet" {
        return Some(ev_item.clone());
    }
    if matches!(outer_type.as_str(), "message" | "chatmessage") {
        let inner = entries.get("content").or_else(|| entries.get("payload"))?;
        let ie = extract_assoc_entries(inner)?;
        if ie
            .get("type")
            .and_then(item_as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("snippet"))
        {
            return Some(inner.clone());
        }
    }
    None
}

pub(crate) fn extract_weave_stream_grant(ev_item: &Item) -> Option<StreamReadCap> {
    let entries = extract_assoc_entries(ev_item)?;
    let t = entries.get("type").and_then(item_as_str)?;
    if !t.eq_ignore_ascii_case("weavestreamgrant") {
        return None;
    }
    entries.get("stream").and_then(StreamReadCap::from_item)
}

pub(crate) fn parse_message_from_stream_item(
    ev_item: &Item,
    stream_id: &str,
    fallback_seq: usize,
) -> Option<(String, i64, Item)> {
    if extract_snippet_from_stream_item(ev_item).is_some() {
        return None;
    }
    let entries = extract_assoc_entries(ev_item)?;
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if t != "message" && t != "chatmessage" {
        return None;
    }
    let msg_id = entries
        .get("id")
        .and_then(item_as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("{stream_id}:{fallback_seq}"));
    let sent_at = entries
        .get("sent_at")
        .and_then(mapper::item_as_i64)
        .unwrap_or_else(now_epoch_ms);
    Some((msg_id, sent_at, ev_item.clone()))
}

fn update_weave_preview_from_last(db_path: &Path, w: &mut WeaveInstance, fallback_item: Option<&Item>) {
    if let Some(last) = w.items.last() {
        let last_preview = preview_summary_for_weave_record(db_path, w, &last.item);
        w.preview_update(&last_preview);
    } else if let Some(fb) = fallback_item {
        let p = preview_summary_for_weave_record(db_path, w, fb);
        w.preview_update(&p);
    }
}

/// Inserts or in-place replaces a weave record (`[replace ✅]` / `[replace_key "..."]`).
/// Returns `(changed, was_replacement)`.
pub(crate) fn insert_or_replace_weave_record(
    db_path: &Path,
    w: &mut WeaveInstance,
    rec_id: String,
    sent_at: i64,
    msg_item: Item,
    stream_dedup_key: Option<String>,
) -> (bool, bool) {
    if let Some(sk) = stream_dedup_key {
        if !w.seen_msg_ids.insert(sk) {
            return (false, false);
        }
    }
    let meta = extract_weave_item_meta(&rec_id, &msg_item);
    if let Some(ref rk) = meta.replace_id {
        let prev_base_ts = w.snippet_bases.get(rk).map(|(ts, _)| *ts);
        if let Some(idx) = w
            .items
            .iter()
            .rposition(|r| r.id == *rk || extract_weave_item_meta(&r.id, &r.item).matches_id(rk))
        {
            let has_only_snippet_placeholder =
                prev_base_ts.is_none() && w.snippet_logs.contains_key(rk);
            let effective_prev_base_ts = prev_base_ts
                .or_else(|| (!has_only_snippet_placeholder).then_some(w.items[idx].sent_at));
            if effective_prev_base_ts.is_some_and(|bts| sent_at < bts) {
                return (false, true);
            }
            w.snippet_bases
                .insert(rk.clone(), (sent_at, msg_item.clone()));
            if let Some(log) = w.snippet_logs.get_mut(rk) {
                log.retain(|s| s.sent_at > sent_at);
            }
            if w.items[idx].item == msg_item {
                w.items[idx].sent_at = w.items[idx].sent_at.max(sent_at);
                return (false, true);
            }
            w.items[idx].sent_at = w.items[idx].sent_at.max(sent_at);
            w.items[idx].item = msg_item;
            update_weave_preview_from_last(db_path, w, None);
            return (true, true);
        }
        w.snippet_bases
            .insert(rk.clone(), (sent_at, msg_item.clone()));
        if let Some(log) = w.snippet_logs.get_mut(rk) {
            log.retain(|s| s.sent_at > sent_at);
        }
        let rec = WeaveRecord {
            id: rk.clone(),
            sent_at,
            item: msg_item,
        };
        if w.items.last().is_none_or(|last| sent_at >= last.sent_at) {
            w.items.push(rec);
        } else {
            let pos = w.items.partition_point(|existing| existing.sent_at <= sent_at);
            w.items.insert(pos, rec);
        }
        update_weave_preview_from_last(db_path, w, None);
        return (true, false);
    }

    if !w.seen_msg_ids.insert(rec_id.clone()) {
        return (false, false);
    }
    let preview = preview_summary_for_weave_record(db_path, w, &msg_item);
    let rec = WeaveRecord {
        id: rec_id,
        sent_at,
        item: msg_item,
    };
    if w.items.last().is_none_or(|last| sent_at >= last.sent_at) {
        w.items.push(rec);
    } else {
        let pos = w.items.partition_point(|existing| existing.sent_at <= sent_at);
        w.items.insert(pos, rec);
    }
    sync_weave_intro_note(w);
    if let Some(last) = w.items.last() {
        let last_preview = preview_summary_for_weave_record(db_path, w, &last.item);
        w.preview_update(&last_preview);
    } else {
        w.preview_update(&preview);
    }
    (true, false)
}

pub(crate) fn unwrap_snippet_base_entity(
    rec_item: &Item,
) -> (Option<Item>, Option<BTreeMap<String, Item>>, String) {
    if let Some(entries) = extract_assoc_entries(rec_item) {
        let t = entries
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_lowercase();
        if matches!(t.as_str(), "message" | "chatmessage") {
            for ckey in ["content", "payload"] {
                if let Some(inner) = entries.get(ckey) {
                    if extract_assoc_entries(inner).is_some() {
                        return (Some(inner.clone()), Some(entries), ckey.to_string());
                    }
                }
            }
        }
    }
    (Some(rec_item.clone()), None, String::new())
}

pub(crate) fn prepare_snippet_target_in_weave(
    w: &WeaveInstance,
    target_id: &str,
) -> (Option<usize>, Option<Item>, Option<BTreeMap<String, Item>>, String) {
    let Some(idx) = w.items.iter().rposition(|r| {
        r.id == target_id || extract_weave_item_meta(&r.id, &r.item).matches_id(target_id)
    }) else {
        return (None, None, None, String::new());
    };
    let (entity, outer_env, content_key) = unwrap_snippet_base_entity(&w.items[idx].item);
    (Some(idx), entity, outer_env, content_key)
}

pub(crate) fn commit_snippet_result_in_weave(
    db_path: &Path,
    w: &mut WeaveInstance,
    target_id: &str,
    idx_opt: Option<usize>,
    outer_env_opt: Option<BTreeMap<String, Item>>,
    content_key: &str,
    next_opt: Option<Item>,
    sent_at: i64,
) -> bool {
    let Some(next_entity) = next_opt else {
        if let Some(ref fid) = w.focus_id {
            if fid == target_id
                || w.items.iter().any(|r| {
                    let m = extract_weave_item_meta(&r.id, &r.item);
                    m.matches_id(target_id) && m.matches_id(fid)
                })
            {
                let mut parent_for_focus = w
                    .items
                    .iter()
                    .find(|r| r.id == *fid || extract_weave_item_meta(&r.id, &r.item).matches_id(fid))
                    .and_then(|r| extract_weave_item_meta(&r.id, &r.item).parent_id);
                w.focus_id = parent_for_focus.take();
            }
        }
        let before = w.items.len();
        w.items.retain(|r| {
            r.id != target_id && !extract_weave_item_meta(&r.id, &r.item).matches_id(target_id)
        });
        let removed = w.items.len() != before;
        if removed {
            sync_weave_intro_note(w);
            update_weave_preview_from_last(db_path, w, None);
        }
        return removed;
    };

    let final_item = if let Some(mut env_map) = outer_env_opt {
        env_map.insert(content_key.to_string(), next_entity);
        let prev_ts = env_map
            .get("sent_at")
            .and_then(mapper::item_as_i64)
            .unwrap_or(0);
        if sent_at > prev_ts {
            env_map.insert("sent_at".to_string(), Item::Int(sent_at));
        }
        let pairs: Vec<(assoc::KeyItem, Item)> = env_map
            .into_iter()
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        assoc::Association::derive_iter(pairs).fit()
    } else {
        next_entity
    };

    if let Some(idx) = idx_opt.filter(|&i| i < w.items.len()) {
        if w.items[idx].item == final_item {
            return false;
        }
        w.items[idx].item = final_item;
        w.items[idx].sent_at = w.items[idx].sent_at.max(sent_at);
        update_weave_preview_from_last(db_path, w, None);
        return true;
    }

    if let Some(idx) = w.items.iter().rposition(|r| {
        r.id == target_id || extract_weave_item_meta(&r.id, &r.item).matches_id(target_id)
    }) {
        if w.items[idx].item == final_item {
            return false;
        }
        w.items[idx].item = final_item;
        w.items[idx].sent_at = w.items[idx].sent_at.max(sent_at);
        update_weave_preview_from_last(db_path, w, None);
        return true;
    }

    let rec = WeaveRecord {
        id: target_id.to_string(),
        sent_at,
        item: final_item,
    };
    if w.items.last().is_none_or(|last| sent_at >= last.sent_at) {
        w.items.push(rec);
    } else {
        let pos = w.items.partition_point(|existing| existing.sent_at <= sent_at);
        w.items.insert(pos, rec);
    }
    sync_weave_intro_note(w);
    update_weave_preview_from_last(db_path, w, None);
    true
}

pub(crate) fn apply_snippet_to_weave_items_sync(
    db_path: &Path,
    w: &mut WeaveInstance,
    target_id: &str,
    op: Option<&str>,
    code: &str,
    sent_at: i64,
) -> bool {
    if op.is_some_and(|o| o.eq_ignore_ascii_case("tombstone") || o.eq_ignore_ascii_case("delete")) {
        return commit_snippet_result_in_weave(db_path, w, target_id, None, None, "", None, sent_at);
    }
    let (idx_opt, current, outer_env_opt, content_key) =
        prepare_snippet_target_in_weave(w, target_id);
    let next_opt = match block_on_tokio(
        kcats::types::container::pipe::materialize::eval_snippet_on_entity(
            current,
            code,
            kcats::types::container::pipe::materialize::DEFAULT_SNIPPET_MAX_STEPS,
        ),
    ) {
        Ok(v) => v,
        Err(_) => return false,
    };
    commit_snippet_result_in_weave(
        db_path,
        w,
        target_id,
        idx_opt,
        outer_env_opt,
        &content_key,
        next_opt,
        sent_at,
    )
}

pub(crate) struct PendingAutoIntro {
    pub(crate) view: PendingIntroView,
    pub(crate) subject_dh: Vec<u8>,
    pub(crate) subject_slots: Vec<String>,
    pub(crate) intro_rv_token: Option<[u8; 32]>,
}

pub(crate) struct HydrateIntroContext<'a> {
    pub(crate) self_root: &'a str,
    #[allow(dead_code)]
    pub(crate) self_dh_sk: &'a [u8; 32],
    pub(crate) contacts_sids: Vec<String>,
    pub(crate) contacts: &'a HashMap<String, PeerContactInfo>,
    pub(crate) pending_intros: &'a mut BTreeMap<String, PendingIntroView>,
    pub(crate) pending_intro_dh: &'a mut HashMap<String, Vec<u8>>,
    pub(crate) pending_intro_rv: &'a mut HashMap<String, [u8; 32]>,
    pub(crate) pending_intro_slots: &'a mut HashMap<String, Vec<String>>,
    pub(crate) intro_statuses: &'a mut HashMap<String, String>,
    pub(crate) pending_links: Vec<(String, String, i64)>,
    pub(crate) pending_auto_intros: Vec<PendingAutoIntro>,
}

/// Synchronously registers every input cap in `GraphStore` and hydrates all contiguous sealed messages `[0..frontier)`.
/// Returns `(cap, frontier)` pairs for any input stream not yet watched.
pub(crate) fn hydrate_weave_inputs_sync(
    db_path: &Path,
    w: &mut WeaveInstance,
    mut intro_ctx: Option<&mut HydrateIntroContext<'_>>,
) -> Vec<(StreamReadCap, u64)> {
    if w.kind == WeaveKind::Custom || w.kind == WeaveKind::Workspace {
        return Vec::new();
    }
    let mut to_watch = Vec::new();
    enum HydrateOp {
        Message {
            stream_id: String,
            seq: usize,
            msg_id: String,
            item: Item,
        },
        Snippet {
            stream_id: String,
            seq: usize,
            target_id: String,
            op: Option<String>,
            code: String,
        },
    }
    let mut pending_ops: Vec<(i64, usize, usize, HydrateOp)> = Vec::new();
    let mut cap_idx = 0usize;
    while cap_idx < w.input_caps.len() {
        let cap = w.input_caps[cap_idx].clone();
        if w.watched_inputs.contains_key(&cap.stream_id) {
            cap_idx += 1;
            continue;
        }
        let _ = register_read_cap_in_store(db_path, &cap);
        let (items, frontier) = read_stream_with_frontier(db_path, &cap.stream_id);
        if frontier > 0 {
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                if let Ok(store_guard) = shared.lock() {
                    let cur = store_guard
                        .get_cursor(NOTIFY_CURSOR_CONSUMER, &cap.stream_id)
                        .unwrap_or(0);
                    if frontier > cur {
                        let _ = store_guard.set_cursor(
                            NOTIFY_CURSOR_CONSUMER,
                            &cap.stream_id,
                            frontier,
                        );
                    }
                }
            }
        }
        for (idx, item) in items.iter().enumerate() {
            if let Some(gcap) = extract_weave_stream_grant(item) {
                if (w.kind == WeaveKind::Peer || w.kind == WeaveKind::Group)
                    && w.input_caps.len() < 16
                    && !w.input_caps.iter().any(|c| c.stream_id == gcap.stream_id)
                {
                    let _ = register_read_cap_in_store(db_path, &gcap);
                    if let Some(ref own) = w.owner_root {
                        grant_stream_to_persona(db_path, own, &gcap.stream_id);
                    }
                    w.input_caps.push(gcap);
                }
                continue;
            }
            if let Some((target_id, op, code, sent_at, _)) = extract_snippet_from_stream_item(item) {
                pending_ops.push((
                    sent_at,
                    cap_idx,
                    idx,
                    HydrateOp::Snippet {
                        stream_id: cap.stream_id.clone(),
                        seq: idx,
                        target_id,
                        op,
                        code,
                    },
                ));
                continue;
            }
            if let Some((msg_id, sent_at, msg_item)) =
                parse_message_from_stream_item(item, &cap.stream_id, idx)
            {
                if let Some(ref mut ctx) = intro_ctx {
                    match evaluate_incoming_intro_invite(
                        db_path,
                        ctx.self_root,
                        &ctx.contacts_sids,
                        ctx.contacts,
                        &cap,
                        &msg_item,
                        sent_at,
                    ) {
                        IntroGateOutcome::NotIntro => {}
                        IntroGateOutcome::DropSilently => {
                            w.seen_msg_ids.insert(msg_id);
                            continue;
                        }
                        IntroGateOutcome::OwnSentIntro { invite_id } => {
                            ctx.intro_statuses
                                .entry(invite_id)
                                .or_insert_with(|| "sent".to_string());
                        }
                        IntroGateOutcome::Ask {
                            mut view,
                            subject_dh,
                            subject_slots,
                            intro_rv_token,
                        } => {
                            if w.summary.weave_id.contains(":as:") {
                                view.introducer_weave_id = peer_weave_id_for_persona(
                                    1,
                                    ctx.self_root,
                                    &view.introducer_address,
                                );
                            }
                            let existing_status =
                                ctx.intro_statuses.get(&view.invite_id).cloned();
                            if existing_status.as_deref() == Some("ignored") {
                                w.seen_msg_ids.insert(msg_id);
                                continue;
                            }
                            if let Some(st) = existing_status {
                                view.status = st;
                            } else if ctx.contacts.contains_key(&view.subject_address) {
                                ctx.intro_statuses
                                    .insert(view.invite_id.clone(), "already_contact".to_string());
                            } else {
                                ctx.intro_statuses
                                    .insert(view.invite_id.clone(), "pending".to_string());
                                ctx.pending_intro_dh
                                    .insert(view.invite_id.clone(), subject_dh);
                                if let Some(rv) = intro_rv_token {
                                    ctx.pending_intro_rv.insert(view.invite_id.clone(), rv);
                                }
                                if !subject_slots.is_empty() {
                                    ctx.pending_intro_slots
                                        .insert(view.invite_id.clone(), subject_slots);
                                }
                                ctx.pending_intros.insert(view.invite_id.clone(), view);
                            }
                        }
                        IntroGateOutcome::AutoAccept {
                            mut view,
                            subject_dh,
                            subject_slots,
                            intro_rv_token,
                        } => {
                            if w.summary.weave_id.contains(":as:") {
                                view.introducer_weave_id = peer_weave_id_for_persona(
                                    1,
                                    ctx.self_root,
                                    &view.introducer_address,
                                );
                            }
                            let existing_status =
                                ctx.intro_statuses.get(&view.invite_id).cloned();
                            if existing_status.as_deref() == Some("ignored") {
                                w.seen_msg_ids.insert(msg_id);
                                continue;
                            }
                            if existing_status.is_none() {
                                if ctx.contacts.contains_key(&view.subject_address) {
                                    ctx.intro_statuses.insert(
                                        view.invite_id.clone(),
                                        "already_contact".to_string(),
                                    );
                                } else {
                                    ctx.pending_auto_intros.push(PendingAutoIntro {
                                        view,
                                        subject_dh,
                                        subject_slots,
                                        intro_rv_token,
                                    });
                                }
                            }
                        }
                    }
                    let empty_tags = HashMap::new();
                    match evaluate_incoming_identity_link(
                        db_path,
                        ctx.self_root,
                        ctx.contacts,
                        &empty_tags,
                        &cap,
                        &msg_item,
                        sent_at,
                    ) {
                        IdentityLinkOutcome::NotLink => {}
                        IdentityLinkOutcome::DropSilently
                        | IdentityLinkOutcome::IncomingIntent { .. }
                        | IdentityLinkOutcome::IncomingChallenge { .. } => {
                            w.seen_msg_ids.insert(msg_id);
                            continue;
                        }
                        IdentityLinkOutcome::Accept {
                            current_address,
                            linked_address,
                            verified_at_ms,
                            ..
                        } => {
                            w.seen_msg_ids.insert(msg_id);
                            ctx.pending_links
                                .push((current_address, linked_address, verified_at_ms));
                            continue;
                        }
                    }
                }
                pending_ops.push((
                    sent_at,
                    cap_idx,
                    idx,
                    HydrateOp::Message {
                        stream_id: cap.stream_id.clone(),
                        seq: idx,
                        msg_id,
                        item: msg_item,
                    },
                ));
            }
        }
        to_watch.push((cap, frontier));
        cap_idx += 1;
    }
    pending_ops.sort_by_key(|(ts, cidx, sidx, _)| (*ts, *cidx, *sidx));
    for (sent_at, _, _, op) in pending_ops {
        match op {
            HydrateOp::Message {
                stream_id,
                seq,
                msg_id,
                item,
            } => {
                let sk = format!("seq:{stream_id}:{seq}");
                let _ = insert_or_replace_weave_record(db_path, w, msg_id, sent_at, item, Some(sk));
            }
            HydrateOp::Snippet {
                stream_id,
                seq,
                target_id,
                op,
                code,
            } => {
                let sk = format!("seq:{stream_id}:{seq}");
                if w.seen_msg_ids.insert(sk) {
                    let _ = apply_snippet_to_weave_items_sync(
                        db_path,
                        w,
                        &target_id,
                        op.as_deref(),
                        &code,
                        sent_at,
                    );
                }
            }
        }
    }
    w.summary.source_count = w.input_caps.len().max(1) as u32;
    w.summary.output_count = w.output_caps.len() as u32;
    if to_watch.is_empty() {
        return Vec::new();
    }
    for out_cap in &w.output_caps {
        let _ = register_write_cap_in_store(db_path, out_cap);
    }
    w.items.sort_by_key(|r| r.sent_at);
    if let Some(last) = w.items.last() {
        let last_preview = preview_summary_for_weave_record(db_path, w, &last.item);
        w.preview_update(&last_preview);
    }
    to_watch
}
