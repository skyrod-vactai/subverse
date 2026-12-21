#[allow(unused_imports)]
use crate::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamReadCap {
    pub(crate) stream_id: String,
    pub(crate) pubkey: [u8; 32],
    pub(crate) script_hash: Option<[u8; 32]>,
    pub(crate) root_id: Option<[u8; 32]>,
    pub(crate) key: Option<[u8; 32]>,
    pub(crate) secret: Option<[u8; 32]>,
}

impl StreamReadCap {
    pub(crate) fn from_item(item: &Item) -> Option<Self> {
        let entries = extract_assoc_entries(item)?;
        let sid = entries
            .get("stream_id")
            .or_else(|| entries.get("id"))
            .and_then(mapper::resolve_stream_id_field)
            .filter(|s| !s.is_empty())?;
        let secret = entries.get("secret").and_then(extract_bytes_32);
        let key = entries
            .get("key")
            .and_then(extract_bytes_32)
            .or_else(|| secret.map(|sec| derive_stream_capability(&sec).1));
        let script_hash = entries.get("script-hash").and_then(extract_bytes_32);
        let root_id = entries
            .get("root-id")
            .and_then(extract_bytes_32)
            .or(script_hash);
        let pubkey = entries
            .get("pubkey")
            .and_then(extract_bytes_32)
            .or(script_hash)?;
        Some(Self {
            stream_id: sid,
            pubkey,
            script_hash,
            root_id,
            key,
            secret,
        })
    }

    pub(crate) fn to_item(&self) -> Item {
        let encrypted = self.key.is_some() || self.secret.is_some();
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("encrypted"), encrypted.fit()),
        ];
        if let Some(ref sh) = self.script_hash {
            pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        }
        if let Some(ref rid) = self.root_id {
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        }
        if let Some(ref k) = self.key {
            pairs.push((fit!("key"), k.to_vec().fit()));
        }
        if let Some(ref s) = self.secret {
            pairs.push((fit!("secret"), s.to_vec().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    pub(crate) fn to_watch_spec(&self, from_seq: u64, share: bool) -> Item {
        let encrypted = self.key.is_some() || self.secret.is_some();
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("encrypted"), encrypted.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), share.fit()),
        ];
        if let Some(ref sh) = self.script_hash {
            pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        }
        if let Some(ref rid) = self.root_id {
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        }
        if let Some(ref k) = self.key {
            pairs.push((fit!("key"), k.to_vec().fit()));
        }
        if let Some(ref s) = self.secret {
            pairs.push((fit!("secret"), s.to_vec().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct StreamWriteCap {
    pub(crate) stream_id: String,
    pub(crate) pubkey: [u8; 32],
    pub(crate) key: [u8; 32],
    pub(crate) secret: [u8; 32],
    pub(crate) signing_secret: [u8; 32],
    pub(crate) root_id: Option<[u8; 32]>,
    pub(crate) script_auth: Option<(String, String, [u8; 32])>,
}

impl StreamWriteCap {
    pub(crate) fn from_item(item: &Item) -> Option<Self> {
        let entries = extract_assoc_entries(item)?;
        let secret = entries.get("secret").and_then(extract_bytes_32)?;
        let (derived_id, derived_key) = derive_stream_capability(&secret);
        let stream_id = entries
            .get("stream_id")
            .or_else(|| entries.get("id"))
            .and_then(mapper::resolve_stream_id_field)
            .filter(|s| !s.is_empty())
            .unwrap_or(derived_id);
        let key = entries
            .get("key")
            .and_then(extract_bytes_32)
            .unwrap_or(derived_key);
        let root_id = entries
            .get("root-id")
            .or_else(|| entries.get("script-hash"))
            .and_then(extract_bytes_32);
        let lock_edn = entries.get("lock_edn").and_then(item_as_str);
        let signer_edn = entries.get("signer_edn").and_then(item_as_str);
        let script_auth = match (lock_edn, signer_edn, root_id) {
            (Some(l), Some(s), Some(rid)) if !l.is_empty() && !s.is_empty() => Some((l, s, rid)),
            _ => None,
        };
        let signing_secret = entries
            .get("signing_secret")
            .and_then(extract_bytes_32)
            .or_else(|| {
                entries
                    .get("signing-key")
                    .and_then(|v| extract_assoc_entries(v))
                    .and_then(|e| e.get("secret").and_then(extract_bytes_32))
            })
            .unwrap_or([0u8; 32]);
        if script_auth.is_none() && signing_secret == [0u8; 32] {
            return None;
        }
        let derived_pk = if let Some((_, _, rid)) = script_auth {
            rid
        } else {
            signing_keypair_from_seed(&signing_secret).1
        };
        let pubkey = entries
            .get("pubkey")
            .and_then(extract_bytes_32)
            .unwrap_or(derived_pk);
        Some(Self {
            stream_id,
            pubkey,
            key,
            secret,
            signing_secret,
            root_id,
            script_auth,
        })
    }

    pub(crate) fn to_read_cap(&self) -> StreamReadCap {
        let sh = self.script_auth.as_ref().map(|(_, _, rid)| *rid);
        StreamReadCap {
            stream_id: self.stream_id.clone(),
            pubkey: self.pubkey,
            script_hash: sh,
            root_id: self.root_id.or(sh),
            key: Some(self.key),
            secret: Some(self.secret),
        }
    }

    pub(crate) fn to_write_item(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("key"), self.key.to_vec().fit()),
            (fit!("secret"), self.secret.to_vec().fit()),
            (fit!("signing_secret"), self.signing_secret.to_vec().fit()),
        ];
        if let Some(ref rid) = self.root_id {
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        }
        if let Some((ref l_edn, ref s_edn, ref rid)) = self.script_auth {
            pairs.push((fit!("script-hash"), rid.to_vec().fit()));
            pairs.push((fit!("lock_edn"), l_edn.clone().fit()));
            pairs.push((fit!("signer_edn"), s_edn.clone().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    pub(crate) fn to_open_opts(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("secret"), self.secret.to_vec().fit()),
            (fit!("encrypted"), true.fit()),
            (fit!("share"), true.fit()),
            (fit!("provide"), true.fit()),
        ];
        if let Some((ref l_edn, ref s_edn, ref rid)) = self.script_auth {
            let lock_item = serialize::parse(l_edn.clone())
                .ok()
                .and_then(|mut l| l.pop_front())
                .unwrap_or_else(|| l_edn.clone().fit());
            let signer_item = serialize::parse(s_edn.clone())
                .ok()
                .and_then(|mut l| l.pop_front())
                .unwrap_or_else(|| s_edn.clone().fit());
            pairs.push((fit!("lock"), lock_item));
            pairs.push((fit!("signer"), signer_item));
            pairs.push((fit!("script-hash"), rid.to_vec().fit()));
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        } else {
            let sk_assoc = assoc::Association::derive_iter([(
                fit!("secret"),
                self.signing_secret.to_vec().fit(),
            )])
            .fit();
            pairs.push((fit!("signing-key"), sk_assoc));
            if let Some(ref rid) = self.root_id {
                pairs.push((fit!("root-id"), rid.to_vec().fit()));
            }
        }
        assoc::Association::derive_iter(pairs).fit()
    }
}

pub(crate) fn derive_write_cap_from_parts(
    secret: [u8; 32],
    signing_secret: [u8; 32],
    root_id: Option<[u8; 32]>,
) -> StreamWriteCap {
    let (stream_id, key) = derive_stream_capability(&secret);
    let (_, pubkey) = signing_keypair_from_seed(&signing_secret);
    StreamWriteCap {
        stream_id,
        pubkey,
        key,
        secret,
        signing_secret,
        root_id,
        script_auth: None,
    }
}

pub(crate) fn derive_script_write_cap(
    secret: [u8; 32],
    lock_edn: String,
    signer_edn: String,
    root_id: [u8; 32],
) -> StreamWriteCap {
    let (stream_id, key) = derive_stream_capability(&secret);
    StreamWriteCap {
        stream_id,
        pubkey: root_id,
        key,
        secret,
        signing_secret: [0u8; 32],
        root_id: Some(root_id),
        script_auth: Some((lock_edn, signer_edn, root_id)),
    }
}

pub(crate) fn derive_directed_stream_secret(
    dh_shared: &[u8; 32],
    sender_root: &str,
    recipient_root: &str,
) -> [u8; 32] {
    let mut info = Vec::with_capacity(sender_root.len() + recipient_root.len() + 16);
    info.extend_from_slice(b"pair-v1:");
    info.extend_from_slice(&(sender_root.len() as u32).to_be_bytes());
    info.extend_from_slice(sender_root.as_bytes());
    info.extend_from_slice(&(recipient_root.len() as u32).to_be_bytes());
    info.extend_from_slice(recipient_root.as_bytes());
    hkdf_derive_32(dh_shared, b"subverse-rendezvous-secret-v1", &info)
}

pub(crate) fn derive_directed_device_stream_secret(
    dh_shared: &[u8; 32],
    sender_root: &str,
    recipient_root: &str,
    sender_slot_hex: &str,
) -> [u8; 32] {
    let mut info = Vec::with_capacity(sender_root.len() + recipient_root.len() + sender_slot_hex.len() + 24);
    info.extend_from_slice(b"pair-dev-v1:");
    info.extend_from_slice(&(sender_root.len() as u32).to_be_bytes());
    info.extend_from_slice(sender_root.as_bytes());
    info.extend_from_slice(&(recipient_root.len() as u32).to_be_bytes());
    info.extend_from_slice(recipient_root.as_bytes());
    info.extend_from_slice(&(sender_slot_hex.len() as u32).to_be_bytes());
    info.extend_from_slice(sender_slot_hex.as_bytes());
    hkdf_derive_32(dh_shared, b"subverse-dm-device-v1", &info)
}

pub(crate) fn derive_profile_stream_id_for_slot(root_id_bytes: &[u8; 32], slot_hex: &str) -> String {
    let secret = hkdf_derive_32(root_id_bytes, b"subverse-profile-stream-v1", slot_hex.as_bytes());
    derive_stream_capability(&secret).0
}

pub(crate) fn derive_device_slot_from_pubkey(pk: &[u8; 32]) -> String {
    hex::encode(&Sha256::digest(pk)[..16])
}

pub(crate) fn derive_profile_beacon_stream_id(root_id_bytes: &[u8; 32], beacon_idx: u32) -> String {
    let secret = hkdf_derive_32(
        root_id_bytes,
        b"subverse-profile-beacon-v1",
        &beacon_idx.to_be_bytes(),
    );
    derive_stream_capability(&secret).0
}

pub(crate) fn derive_dm_beacon_secret(
    shared_dh: &[u8; 32],
    sender_root: &str,
    recipient_root: &str,
    beacon_idx: u32,
) -> [u8; 32] {
    let mut info = Vec::with_capacity(sender_root.len() + recipient_root.len() + 28);
    info.extend_from_slice(b"dm-beacon-v1:");
    info.extend_from_slice(&(sender_root.len() as u32).to_be_bytes());
    info.extend_from_slice(sender_root.as_bytes());
    info.extend_from_slice(&(recipient_root.len() as u32).to_be_bytes());
    info.extend_from_slice(recipient_root.as_bytes());
    info.extend_from_slice(&beacon_idx.to_be_bytes());
    hkdf_derive_32(shared_dh, b"subverse-dm-beacon-v1", &info)
}

pub(crate) fn vault_info_for_epoch(epoch: u32, slot_hex: &str) -> String {
    if epoch == 0 {
        format!("slot/{slot_hex}")
    } else {
        format!("epoch/{epoch}/slot/{slot_hex}")
    }
}

pub(crate) fn role_info_for_epoch(
    epoch: u32,
    persona_index: u32,
    is_global: bool,
    role: &str,
    slot_hex: &str,
) -> String {
    let base = if is_global || persona_index == 0 {
        format!("{role}/slot/{slot_hex}")
    } else {
        format!("persona/{persona_index}/{role}/slot/{slot_hex}")
    };
    if epoch == 0 {
        base
    } else {
        format!("epoch/{epoch}/{base}")
    }
}

/// Builds a 1-hop `delegate-chain` bundle (`root_kp working_kp delegate-chain`) using `kcats` stdlib
/// `crypto.kcats`, returning `(bundle_edn, lock_edn, signer_edn, root_id_bytes, child_hash_bytes)` with `root_sk` stripped!
pub(crate) fn build_kcats_delegated_bundle(
    root_pk: &[u8; 32],
    root_sk: &[u8; 32],
    working_pk: &[u8; 32],
    working_sk: &[u8; 32],
) -> Result<(String, String, String, [u8; 32], [u8; 32]), String> {
    let root_kp: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("elliptic-curve-key")),
        (fit!("public"), root_pk.to_vec().fit()),
        (fit!("secret"), root_sk.to_vec().fit()),
    ])
    .fit();
    let child_kp: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("elliptic-curve-key")),
        (fit!("public"), working_pk.to_vec().fit()),
        (fit!("secret"), working_sk.to_vec().fit()),
    ])
    .fit();

    let mut env = Environment::default();
    env.stack.push_front(root_kp);
    env.stack.push_front(child_kp);
    serialize::parse_input(&mut env, "delegate-chain".to_string())
        .map_err(|e| format!("failed parsing delegate-chain invocation: {e:?}"))?;
    let mut done = block_on_tokio(axiom::eval(env));
    let bundle = done
        .stack
        .pop_front()
        .ok_or_else(|| "delegate-chain returned empty stack".to_string())?;
    let entries = extract_assoc_entries(&bundle)
        .ok_or_else(|| "delegate-chain did not return an association".to_string())?;
    let lock_item = entries
        .get("lock")
        .ok_or_else(|| "delegate-chain missing [lock]".to_string())?;
    let signer_item = entries
        .get("signer")
        .ok_or_else(|| "delegate-chain missing [signer]".to_string())?;
    let sh = entries
        .get("script-hash")
        .and_then(extract_bytes_32)
        .ok_or_else(|| "delegate-chain missing 32-byte [script-hash]".to_string())?;
    let ch = entries
        .get("child-hash")
        .and_then(extract_bytes_32)
        .ok_or_else(|| "delegate-chain missing 32-byte [child-hash]".to_string())?;
    Ok((bundle.emit(), lock_item.emit(), signer_item.emit(), sh, ch))
}

/// Builds a secretless N-hop `delegate-chain-grant` for `child_pk` from an existing
/// `parent_bundle_edn`, never embedding parent or child secrets.
pub(crate) fn build_kcats_chain_grant(
    parent_bundle_edn: &str,
    child_pk: &[u8; 32],
) -> Result<(String, [u8; 32], u32), String> {
    let raw_parent = serialize::parse(parent_bundle_edn.to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "Corrupt parent delegation bundle".to_string())?;
    let parent_item: Item = assoc::Associative::try_derive(raw_parent)
        .map_err(|e| format!("Corrupt parent delegation bundle association: {e:?}"))?
        .fit();
    let parent_entries = extract_assoc_entries(&parent_item)
        .ok_or_else(|| "Corrupt parent delegation bundle association".to_string())?;
    if !parent_entries.contains_key("wrap-proof") {
        return Err(
            "This device uses a legacy 1-hop key that cannot delegate to other devices yet. Open your Profile menu and tap Upgrade with your 12-word recovery phrase once (your address and data stay the same), then try linking again."
                .to_string(),
        );
    }
    let child_pub: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("elliptic-curve-key")),
        (fit!("public"), child_pk.to_vec().fit()),
    ])
    .fit();

    let mut env = Environment::default();
    env.stack.push_front(parent_item);
    env.stack.push_front(child_pub);
    serialize::parse_input(&mut env, "delegate-chain-grant".to_string())
        .map_err(|e| format!("failed parsing delegate-chain-grant invocation: {e:?}"))?;
    let mut done = block_on_tokio(axiom::eval(env));
    let grant = done
        .stack
        .pop_front()
        .ok_or_else(|| "delegate-chain-grant returned empty stack".to_string())?;
    let grant_edn = grant.emit();
    if grant_edn.contains("secret") {
        return Err("Security violation: delegate-chain-grant contained secret key".to_string());
    }
    let entries = extract_assoc_entries(&grant).ok_or_else(|| {
        let snippet: String = grant_edn.chars().take(120).collect();
        format!("delegate-chain-grant did not return an association (got: {snippet})")
    })?;
    let ch = entries
        .get("child-hash")
        .and_then(extract_bytes_32)
        .ok_or_else(|| "delegate-chain-grant missing [child-hash]".to_string())?;
    let hop_depth = entries
        .get("hop-depth")
        .and_then(mapper::item_as_i64)
        .unwrap_or(2) as u32;
    Ok((grant_edn, ch, hop_depth))
}

/// Completes a `delegate-chain-grant` locally on the new device with `(child_pk, child_sk)`.
/// Fails closed if `child_pk` does not match `child-inner-hash` in the grant.
pub(crate) fn complete_kcats_chain_grant(
    grant_edn: &str,
    child_pk: &[u8; 32],
    child_sk: &[u8; 32],
) -> Result<(String, String, String, [u8; 32], [u8; 32], u32), String> {
    let raw_grant = serialize::parse(grant_edn.to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "Malformed delegation grant EDN".to_string())?;
    let grant_item: Item = assoc::Associative::try_derive(raw_grant)
        .map_err(|e| format!("Malformed delegation grant association: {e:?}"))?
        .fit();
    let child_kp: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("elliptic-curve-key")),
        (fit!("public"), child_pk.to_vec().fit()),
        (fit!("secret"), child_sk.to_vec().fit()),
    ])
    .fit();

    let mut env = Environment::default();
    env.stack.push_front(grant_item);
    env.stack.push_front(child_kp);
    serialize::parse_input(&mut env, "complete-chain-grant".to_string())
        .map_err(|e| format!("failed parsing complete-chain-grant: {e:?}"))?;
    let mut done = block_on_tokio(axiom::eval(env));
    let bundle = done
        .stack
        .pop_front()
        .ok_or_else(|| "complete-chain-grant returned empty stack".to_string())?;
    let entries = extract_assoc_entries(&bundle).ok_or_else(|| {
        "complete-chain-grant rejected grant (device key mismatch)".to_string()
    })?;
    let lock_item = entries
        .get("lock")
        .ok_or_else(|| "completed bundle missing [lock]".to_string())?;
    let signer_item = entries
        .get("signer")
        .ok_or_else(|| "completed bundle missing [signer]".to_string())?;
    let sh = entries
        .get("script-hash")
        .and_then(extract_bytes_32)
        .ok_or_else(|| "completed bundle missing [script-hash]".to_string())?;
    let ch = entries
        .get("child-hash")
        .and_then(extract_bytes_32)
        .ok_or_else(|| "completed bundle missing [child-hash]".to_string())?;
    let hop_depth = entries
        .get("hop-depth")
        .and_then(mapper::item_as_i64)
        .unwrap_or(2) as u32;
    Ok((
        bundle.emit(),
        lock_item.emit(),
        signer_item.emit(),
        sh,
        ch,
        hop_depth,
    ))
}

pub(crate) fn build_lock_preimage_map_from_bundle_edn(bundle_edn: &str) -> Vec<([u8; 32], String)> {
    let mut out = Vec::new();
    let Some(bundle) = serialize::parse(bundle_edn.to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
    else {
        return out;
    };
    let Some(entries) = extract_assoc_entries(&bundle) else {
        return out;
    };
    for (hk, lk) in [
        ("script-hash", "lock"),
        ("inner-root-hash", "inner-root-lock"),
        ("child-hash", "child-lock"),
        ("child-inner-hash", "child-inner-lock"),
    ] {
        if let (Some(h), Some(l)) = (entries.get(hk).and_then(extract_bytes_32), entries.get(lk)) {
            out.push((h, l.emit()));
        }
    }
    out
}

/// Provisions a fresh `PersistedDrawerStateV1` from `master_seed`, generating non-derivable
/// per-device random working keys and immediately dropping `root_sk` and `cold_recovery_dh_sk`
/// once the `delegate-chain` bundle is signed.
pub(crate) fn provision_drawer_from_master_seed(
    master_seed: &[u8; 32],
    slot_path_override: Option<Vec<u32>>,
    profile_completed: bool,
) -> Result<seed::PersistedDrawerStateV1, String> {
    let hierarchy = seed::derive_master_hierarchy(master_seed);
    let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*hierarchy.root_sk_seed);
    let root_sk = Zeroizing::new(raw_root_sk);

    let (raw_cold_dh_sk, cold_recovery_dh_pk) =
        dh_keypair_from_seed(&*hierarchy.cold_recovery_dh_seed);
    drop(Zeroizing::new(raw_cold_dh_sk));

    let slot_path = slot_path_override
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| vec![0]);
    let slot_hex = seed::derive_slot_hex_for_path(&*hierarchy.slot_token_key, &slot_path);

    let w_sk_rng = seed::os_csprng_32()?;
    let (raw_w_sk, working_pk) = signing_keypair_from_seed(&*w_sk_rng);
    let working_sk = Zeroizing::new(raw_w_sk);
    let w_dh_rng = seed::os_csprng_32()?;
    let (raw_dh_sk, working_dh_pk) = dh_keypair_from_seed(&*w_dh_rng);
    let working_dh_sk = Zeroizing::new(raw_dh_sk);

    let (raw_pdh_sk, persona_dh_pk) = dh_keypair_from_seed(&*hierarchy.persona0_dh_seed);
    let persona_dh_sk = Zeroizing::new(raw_pdh_sk);

    let (deleg_bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash) =
        build_kcats_delegated_bundle(&root_pk, &*root_sk, &working_pk, &*working_sk)?;
    drop(root_sk);

    let root_address = encode_b64(&root_id_bytes);
    let p0 = seed::PersistedPersonaRecord {
        index: 0,
        is_anonymous: false,
        cold_derived: true,
        label: String::new(),
        avatar_glyph: "🙂".to_string(),
        root_published: true,
        root_address: root_address.clone(),
        root_id_bytes,
        root_pk,
        deleg_bundle_edn: deleg_bundle_edn.clone(),
        working_sk: *working_sk,
        working_pk,
        working_dh_sk: *working_dh_sk,
        working_dh_pk,
        persona_dh_sk: *persona_dh_sk,
        persona_dh_pk,
        persona_group_secret: *hierarchy.persona0_group_secret,
        persona_slot_key: *hierarchy.persona0_slot_key,
        cold_recovery_box: Vec::new(),
        hop_depth: 1,
        child_hash,
    };

    Ok(seed::PersistedDrawerStateV1 {
        root_address: root_address.clone(),
        root_id_bytes,
        root_pk,
        deleg_bundle_edn,
        working_sk: *working_sk,
        working_pk,
        working_dh_sk: *working_dh_sk,
        working_dh_pk,
        vault_master_secret: *hierarchy.vault_master_secret,
        cold_recovery_dh_pk,
        slot_token_key: *hierarchy.slot_token_key,
        slot_path,
        pair_child_counter: 0,
        vault_epoch: 0,
        historical_vault_secrets: Vec::new(),
        known_device_slots: vec![slot_hex.clone()],
        device_slot_hex: slot_hex,
        profile_completed,
        hop_depth: 1,
        persona_dh_sk: *persona_dh_sk,
        persona_dh_pk,
        child_hash,
        personas: vec![p0],
        next_persona_index: 1,
        active_root_address: root_address,
    })
}

/// Derives persona identity material from a 32-byte `persona_seed` and mints fresh random
/// per-device working keys + a 1-hop delegation bundle.
fn persona_record_from_seed(
    persona_seed: &[u8; 32],
    cold_recovery_box: Vec<u8>,
    index: u32,
    is_anonymous: bool,
    label: String,
    avatar_glyph: String,
) -> Result<seed::PersistedPersonaRecord, String> {
    let p_root_seed = Zeroizing::new(hkdf_derive_32(
        persona_seed,
        b"subverse-hot-persona-root-v2",
        b"ed25519",
    ));
    let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*p_root_seed);
    let root_sk = Zeroizing::new(raw_root_sk);

    let p_dh_seed = Zeroizing::new(hkdf_derive_32(
        persona_seed,
        b"subverse-hot-persona-dh-v2",
        b"x25519",
    ));
    let (raw_pdh_sk, persona_dh_pk) = dh_keypair_from_seed(&*p_dh_seed);
    let persona_dh_sk = Zeroizing::new(raw_pdh_sk);

    let persona_group_secret =
        hkdf_derive_32(persona_seed, b"subverse-hot-persona-group-v2", b"group");
    let persona_slot_key =
        hkdf_derive_32(persona_seed, b"subverse-hot-persona-slot-v2", b"slot");

    let w_sk_rng = seed::os_csprng_32()?;
    let (raw_w_sk, working_pk) = signing_keypair_from_seed(&*w_sk_rng);
    let working_sk = Zeroizing::new(raw_w_sk);
    let w_dh_rng = seed::os_csprng_32()?;
    let (raw_dh_sk, working_dh_pk) = dh_keypair_from_seed(&*w_dh_rng);
    let working_dh_sk = Zeroizing::new(raw_dh_sk);

    let (deleg_bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash) =
        build_kcats_delegated_bundle(&root_pk, &*root_sk, &working_pk, &*working_sk)?;
    drop(root_sk);

    Ok(seed::PersistedPersonaRecord {
        index,
        is_anonymous,
        cold_derived: false,
        label,
        avatar_glyph,
        root_published: false,
        root_address: encode_b64(&root_id_bytes),
        root_id_bytes,
        root_pk,
        deleg_bundle_edn,
        working_sk: *working_sk,
        working_pk,
        working_dh_sk: *working_dh_sk,
        working_dh_pk,
        persona_dh_sk: *persona_dh_sk,
        persona_dh_pk,
        persona_group_secret,
        persona_slot_key,
        cold_recovery_box,
        hop_depth: 1,
        child_hash,
    })
}

/// Mints a hot isolated persona (`cold_derived = false`) at `index >= 1` using fresh OS entropy
/// and sealing its seed strictly to `cold_recovery_dh_pk` for mnemonic disaster recovery.
pub(crate) fn mint_isolated_persona_record(
    cold_recovery_dh_pk: &[u8; 32],
    index: u32,
    is_anonymous: bool,
    label: String,
    avatar_glyph: String,
) -> Result<seed::PersistedPersonaRecord, String> {
    let persona_seed = seed::os_csprng_32()?;
    let cold_recovery_box = if *cold_recovery_dh_pk != [0u8; 32] {
        seed::seal_for_x25519_pubkey(
            cold_recovery_dh_pk,
            format!("subverse-cold-persona-v1:{index}").as_bytes(),
            &*persona_seed,
        )?
    } else {
        Vec::new()
    };
    persona_record_from_seed(
        &*persona_seed,
        cold_recovery_box,
        index,
        is_anonymous,
        label,
        avatar_glyph,
    )
}

/// Recovers an isolated hot persona from its `cold_recovery_box` using `cold_recovery_dh_sk`,
/// minting fresh random per-device working keys on the recovering device.
pub(crate) fn recover_isolated_persona_from_cold_box(
    cold_recovery_dh_sk: &[u8; 32],
    index: u32,
    is_anonymous: bool,
    label: String,
    avatar_glyph: String,
    cold_recovery_box: &[u8],
) -> Result<seed::PersistedPersonaRecord, String> {
    let opened = seed::open_with_x25519_secret(
        cold_recovery_dh_sk,
        format!("subverse-cold-persona-v1:{index}").as_bytes(),
        cold_recovery_box,
    )?;
    let arr: [u8; 32] = opened
        .as_slice()
        .try_into()
        .map_err(|_| "cold_recovery_box did not contain a 32-byte persona seed".to_string())?;
    let persona_seed = Zeroizing::new(arr);
    persona_record_from_seed(
        &*persona_seed,
        cold_recovery_box.to_vec(),
        index,
        is_anonymous,
        label,
        avatar_glyph,
    )
}

pub(crate) fn reconstruct_cold_persona_record(
    master_seed: &[u8; 32],
    index: u32,
    is_anonymous: bool,
    label: String,
    avatar_glyph: String,
) -> Result<seed::PersistedPersonaRecord, String> {
    let root_sk_seed = seed::derive_cold_persona_root_seed(master_seed, index);
    let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*root_sk_seed);
    let root_sk = Zeroizing::new(raw_root_sk);

    let (persona_dh_seed, persona_group_secret, persona_slot_key) =
        seed::derive_cold_persona_aux_secrets(master_seed, index);
    let (raw_pdh_sk, persona_dh_pk) = dh_keypair_from_seed(&*persona_dh_seed);
    let persona_dh_sk = Zeroizing::new(raw_pdh_sk);

    let w_sk_rng = seed::os_csprng_32()?;
    let (raw_w_sk, working_pk) = signing_keypair_from_seed(&*w_sk_rng);
    let working_sk = Zeroizing::new(raw_w_sk);
    let w_dh_rng = seed::os_csprng_32()?;
    let (raw_dh_sk, working_dh_pk) = dh_keypair_from_seed(&*w_dh_rng);
    let working_dh_sk = Zeroizing::new(raw_dh_sk);

    let (deleg_bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash) =
        build_kcats_delegated_bundle(&root_pk, &*root_sk, &working_pk, &*working_sk)?;
    drop(root_sk);

    Ok(seed::PersistedPersonaRecord {
        index,
        is_anonymous,
        cold_derived: true,
        label,
        avatar_glyph,
        root_published: true,
        root_address: encode_b64(&root_id_bytes),
        root_id_bytes,
        root_pk,
        deleg_bundle_edn,
        working_sk: *working_sk,
        working_pk,
        working_dh_sk: *working_dh_sk,
        working_dh_pk,
        persona_dh_sk: *persona_dh_sk,
        persona_dh_pk,
        persona_group_secret: *persona_group_secret,
        persona_slot_key: *persona_slot_key,
        cold_recovery_box: Vec::new(),
        hop_depth: 1,
        child_hash,
    })
}

/// Derives the root Ed25519 `(secret, public)` keypair for a hot persona from its `cold_recovery_box`
/// (used transiently during `revoke_device_with_mnemonic` to propagate revocations).
pub(crate) fn derive_hot_persona_root_keypair_from_cold_box(
    cold_recovery_dh_sk: &[u8; 32],
    index: u32,
    cold_recovery_box: &[u8],
) -> Result<(Zeroizing<[u8; 32]>, [u8; 32]), String> {
    let opened = seed::open_with_x25519_secret(
        cold_recovery_dh_sk,
        format!("subverse-cold-persona-v1:{index}").as_bytes(),
        cold_recovery_box,
    )?;
    let arr: [u8; 32] = opened
        .as_slice()
        .try_into()
        .map_err(|_| "cold_recovery_box did not contain a 32-byte persona seed".to_string())?;
    let persona_seed = Zeroizing::new(arr);
    let p_root_seed = Zeroizing::new(hkdf_derive_32(
        &*persona_seed,
        b"subverse-hot-persona-root-v2",
        b"ed25519",
    ));
    let (raw_sk, pk) = signing_keypair_from_seed(&*p_root_seed);
    Ok((Zeroizing::new(raw_sk), pk))
}

#[derive(Clone)]
pub(crate) struct NodeKeys {
    pub(crate) provisioned: bool,
    pub(crate) was_fresh_seed: bool,
    pub(crate) persona_index: u32,
    pub(crate) is_anonymous: bool,
    pub(crate) root_published: bool,
    pub(crate) root_pk: [u8; 32],
    pub(crate) root_id_bytes: [u8; 32],
    pub(crate) root_address: String,
    pub(crate) deleg_bundle_edn: String,
    pub(crate) deleg_lock_edn: String,
    pub(crate) deleg_signer_edn: String,
    pub(crate) hop_depth: u32,
    pub(crate) supports_chain_delegation: bool,
    pub(crate) child_hash: [u8; 32],
    pub(crate) dh_secret: [u8; 32],
    pub(crate) dh_public: [u8; 32],
    pub(crate) dh_assoc: Item,
    pub(crate) author_sk: [u8; 32],
    pub(crate) author_pk: [u8; 32],
    pub(crate) working_dh_sk: [u8; 32],
    pub(crate) working_dh_pk: [u8; 32],
    pub(crate) vault_master_secret: [u8; 32],
    pub(crate) cold_recovery_dh_pk: [u8; 32],
    pub(crate) slot_token_key: [u8; 32],
    pub(crate) slot_path: Vec<u32>,
    pub(crate) vault_epoch: u32,
    pub(crate) historical_vault_secrets: Vec<(u32, [u8; 32])>,
    pub(crate) persona_group_secret: [u8; 32],
    pub(crate) persona_slot_key: [u8; 32],
    pub(crate) base_device_slot_hex: String,
    pub(crate) base_known_device_slots: Vec<String>,
    pub(crate) vault_root_id_bytes: [u8; 32],
    pub(crate) vault_deleg_lock_edn: String,
    pub(crate) vault_deleg_signer_edn: String,
    pub(crate) device_slot_hex: String,
    pub(crate) known_device_slots: Vec<String>,
    pub(crate) vault_cap: StreamWriteCap,
}

impl NodeKeys {
    pub(crate) fn unprovisioned_placeholder() -> Self {
        let dh_assoc = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("secret"), vec![0u8; 32].fit()),
            (fit!("public"), vec![0u8; 32].fit()),
        ])
        .fit();
        let dummy_cap = derive_write_cap_from_parts([0x55u8; 32], [0x66u8; 32], None);
        Self {
            provisioned: false,
            was_fresh_seed: true,
            persona_index: 0,
            is_anonymous: false,
            root_published: false,
            root_pk: [0u8; 32],
            root_id_bytes: [0u8; 32],
            root_address: String::new(),
            deleg_bundle_edn: String::new(),
            deleg_lock_edn: String::new(),
            deleg_signer_edn: String::new(),
            hop_depth: 0,
            supports_chain_delegation: false,
            child_hash: [0u8; 32],
            dh_secret: [0u8; 32],
            dh_public: [0u8; 32],
            dh_assoc,
            author_sk: [0u8; 32],
            author_pk: [0u8; 32],
            working_dh_sk: [0u8; 32],
            working_dh_pk: [0u8; 32],
            vault_master_secret: [0u8; 32],
            cold_recovery_dh_pk: [0u8; 32],
            slot_token_key: [0u8; 32],
            slot_path: Vec::new(),
            vault_epoch: 0,
            historical_vault_secrets: Vec::new(),
            persona_group_secret: [0u8; 32],
            persona_slot_key: [0u8; 32],
            base_device_slot_hex: String::new(),
            base_known_device_slots: Vec::new(),
            vault_root_id_bytes: [0u8; 32],
            vault_deleg_lock_edn: String::new(),
            vault_deleg_signer_edn: String::new(),
            device_slot_hex: String::new(),
            known_device_slots: Vec::new(),
            vault_cap: dummy_cap,
        }
    }

    pub(crate) fn from_drawer(drawer: &seed::PersistedDrawerStateV1, was_fresh_seed: bool) -> Self {
        let list = drawer.normalized_personas();
        let anchor = list.first().expect("normalized_personas is non-empty");
        let target = if !drawer.active_root_address.is_empty() {
            list.iter()
                .find(|p| p.root_address == drawer.active_root_address)
                .unwrap_or(anchor)
        } else {
            anchor
        };
        Self::from_drawer_and_persona(drawer, anchor, target, was_fresh_seed)
    }

    pub(crate) fn from_drawer_and_persona(
        drawer: &seed::PersistedDrawerStateV1,
        anchor: &seed::PersistedPersonaRecord,
        persona: &seed::PersistedPersonaRecord,
        was_fresh_seed: bool,
    ) -> Self {
        let (dh_secret, dh_public) = (persona.persona_dh_sk, persona.persona_dh_pk);
        let dh_assoc = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("secret"), dh_secret.to_vec().fit()),
            (fit!("public"), dh_public.to_vec().fit()),
        ])
        .fit();

        let parse_bundle = |edn: &str| {
            serialize::parse(edn.to_string())
                .ok()
                .and_then(|mut l| l.pop_front())
                .and_then(|it| extract_assoc_entries(&it))
                .map(|e| {
                    (
                        e.get("lock").map(|v| v.emit()).unwrap_or_default(),
                        e.get("signer").map(|v| v.emit()).unwrap_or_default(),
                        e.get("child-hash").and_then(extract_bytes_32),
                        e.get("hop-depth").and_then(mapper::item_as_i64),
                        e.contains_key("wrap-proof"),
                    )
                })
                .unwrap_or((String::new(), String::new(), None, None, false))
        };

        let (deleg_lock_edn, deleg_signer_edn, parsed_ch, parsed_hop, supports_chain_delegation) =
            parse_bundle(&persona.deleg_bundle_edn);
        let child_hash = if persona.child_hash != [0u8; 32] {
            persona.child_hash
        } else {
            parsed_ch.unwrap_or([0u8; 32])
        };
        let hop_depth = if persona.hop_depth > 0 {
            persona.hop_depth
        } else {
            parsed_hop.unwrap_or(1) as u32
        };

        let (vault_deleg_lock_edn, vault_deleg_signer_edn, _, _, _) =
            parse_bundle(&anchor.deleg_bundle_edn);
        let vault_root_id_bytes = anchor.root_id_bytes;

        let slot_token_key = if drawer.slot_token_key != [0u8; 32] {
            drawer.slot_token_key
        } else {
            hkdf_derive_32(&drawer.vault_master_secret, b"subverse-slot-token-v1", b"base")
        };

        let mut base_known_device_slots = drawer.known_device_slots.clone();
        if !drawer.device_slot_hex.is_empty()
            && !base_known_device_slots.contains(&drawer.device_slot_hex)
        {
            base_known_device_slots.push(drawer.device_slot_hex.clone());
        }

        let persona_slot_key = if persona.persona_slot_key != [0u8; 32] {
            persona.persona_slot_key
        } else {
            hkdf_derive_32(&drawer.vault_master_secret, b"subverse-legacy-p0-fallback-v1", b"slot")
        };
        let persona_group_secret = if persona.persona_group_secret != [0u8; 32] {
            persona.persona_group_secret
        } else {
            hkdf_derive_32(&drawer.vault_master_secret, b"subverse-legacy-p0-fallback-v1", b"group")
        };

        let persona_slot_hex = seed::derive_persona_device_slot_with_key(
            &persona_slot_key,
            &drawer.device_slot_hex,
            persona.index,
        );
        let mut known_device_slots: Vec<String> = Vec::new();
        for base_slot in &base_known_device_slots {
            let p_slot = seed::derive_persona_device_slot_with_key(
                &persona_slot_key,
                base_slot,
                persona.index,
            );
            if !p_slot.is_empty() && !known_device_slots.contains(&p_slot) {
                known_device_slots.push(p_slot);
            }
        }
        if !persona_slot_hex.is_empty() && !known_device_slots.contains(&persona_slot_hex) {
            known_device_slots.push(persona_slot_hex.clone());
        }

        let vault_info = vault_info_for_epoch(drawer.vault_epoch, &drawer.device_slot_hex);
        let vault_secret = hkdf_derive_32(
            &drawer.vault_master_secret,
            b"subverse-vault-v2",
            vault_info.as_bytes(),
        );
        let vault_cap = if !vault_deleg_lock_edn.is_empty() && !vault_deleg_signer_edn.is_empty() {
            derive_script_write_cap(
                vault_secret,
                vault_deleg_lock_edn.clone(),
                vault_deleg_signer_edn.clone(),
                vault_root_id_bytes,
            )
        } else {
            let vault_sk_seed = hkdf_derive_32(
                &drawer.vault_master_secret,
                b"subverse-vault-v2",
                format!("signing-key/{vault_info}").as_bytes(),
            );
            let (vault_sk, _) = signing_keypair_from_seed(&vault_sk_seed);
            derive_write_cap_from_parts(vault_secret, vault_sk, Some(vault_root_id_bytes))
        };

        Self {
            provisioned: true,
            was_fresh_seed,
            persona_index: persona.index,
            is_anonymous: persona.is_anonymous,
            root_published: persona.root_published,
            root_pk: persona.root_pk,
            root_id_bytes: persona.root_id_bytes,
            root_address: persona.root_address.clone(),
            deleg_bundle_edn: persona.deleg_bundle_edn.clone(),
            deleg_lock_edn,
            deleg_signer_edn,
            hop_depth,
            supports_chain_delegation,
            child_hash,
            dh_secret,
            dh_public,
            dh_assoc,
            author_sk: persona.working_sk,
            author_pk: persona.working_pk,
            working_dh_sk: persona.working_dh_sk,
            working_dh_pk: persona.working_dh_pk,
            vault_master_secret: drawer.vault_master_secret,
            cold_recovery_dh_pk: drawer.cold_recovery_dh_pk,
            slot_token_key,
            slot_path: drawer.slot_path.clone(),
            vault_epoch: drawer.vault_epoch,
            historical_vault_secrets: drawer.historical_vault_secrets.clone(),
            persona_group_secret,
            persona_slot_key,
            base_device_slot_hex: drawer.device_slot_hex.clone(),
            base_known_device_slots,
            vault_root_id_bytes,
            vault_deleg_lock_edn,
            vault_deleg_signer_edn,
            device_slot_hex: persona_slot_hex,
            known_device_slots,
            vault_cap,
        }
    }

    pub(crate) fn all_vault_epoch_secrets(&self) -> Vec<(u32, [u8; 32])> {
        let mut by_epoch: BTreeMap<u32, [u8; 32]> = BTreeMap::new();
        for &(ep, sec) in &self.historical_vault_secrets {
            if ep < self.vault_epoch {
                by_epoch.insert(ep, sec);
            }
        }
        by_epoch.insert(self.vault_epoch, self.vault_master_secret);
        by_epoch.into_iter().collect()
    }

    pub(crate) fn derive_vault_read_cap_for_slot_at_epoch(
        &self,
        slot_hex: &str,
        epoch: u32,
        vault_secret_key: &[u8; 32],
    ) -> StreamReadCap {
        let info = vault_info_for_epoch(epoch, slot_hex);
        let secret = hkdf_derive_32(vault_secret_key, b"subverse-vault-v2", info.as_bytes());
        let (stream_id, key) = derive_stream_capability(&secret);
        StreamReadCap {
            stream_id,
            pubkey: self.vault_root_id_bytes,
            script_hash: Some(self.vault_root_id_bytes),
            root_id: Some(self.vault_root_id_bytes),
            key: Some(key),
            secret: Some(secret),
        }
    }

    pub(crate) fn derive_vault_read_cap_for_slot(&self, slot_hex: &str) -> StreamReadCap {
        self.derive_vault_read_cap_for_slot_at_epoch(
            slot_hex,
            self.vault_epoch,
            &self.vault_master_secret,
        )
    }

    pub(crate) fn derive_role_cap_at_epoch(
        &self,
        role: &str,
        epoch: u32,
        vault_secret_key: &[u8; 32],
    ) -> StreamWriteCap {
        let is_global = is_global_vault_role(role);
        let slot = if is_global {
            &self.base_device_slot_hex
        } else {
            &self.device_slot_hex
        };
        let info = role_info_for_epoch(epoch, self.persona_index, is_global, role, slot);
        let secret = hkdf_derive_32(vault_secret_key, b"subverse-vault-role-v2", info.as_bytes());
        let (lock_edn, signer_edn, rid_bytes) = if is_global {
            (
                &self.vault_deleg_lock_edn,
                &self.vault_deleg_signer_edn,
                self.vault_root_id_bytes,
            )
        } else {
            (
                &self.deleg_lock_edn,
                &self.deleg_signer_edn,
                self.root_id_bytes,
            )
        };
        if self.provisioned && !lock_edn.is_empty() && !signer_edn.is_empty() {
            derive_script_write_cap(secret, lock_edn.clone(), signer_edn.clone(), rid_bytes)
        } else {
            let sk_seed = hkdf_derive_32(
                vault_secret_key,
                b"subverse-vault-role-sk-v2",
                info.as_bytes(),
            );
            let (role_sk, _) = signing_keypair_from_seed(&sk_seed);
            let rid = if self.provisioned {
                Some(rid_bytes)
            } else {
                None
            };
            derive_write_cap_from_parts(secret, role_sk, rid)
        }
    }

    pub(crate) fn derive_role_cap(&self, role: &str) -> StreamWriteCap {
        self.derive_role_cap_at_epoch(role, self.vault_epoch, &self.vault_master_secret)
    }

    pub(crate) fn derive_role_read_cap_for_slot_at_epoch(
        &self,
        role: &str,
        slot_hex: &str,
        epoch: u32,
        vault_secret_key: &[u8; 32],
    ) -> StreamReadCap {
        let is_global = is_global_vault_role(role);
        let info = role_info_for_epoch(epoch, self.persona_index, is_global, role, slot_hex);
        let secret = hkdf_derive_32(vault_secret_key, b"subverse-vault-role-v2", info.as_bytes());
        let (stream_id, key) = derive_stream_capability(&secret);
        let rid_bytes = if is_global {
            self.vault_root_id_bytes
        } else {
            self.root_id_bytes
        };
        StreamReadCap {
            stream_id,
            pubkey: rid_bytes,
            script_hash: Some(rid_bytes),
            root_id: Some(rid_bytes),
            key: Some(key),
            secret: Some(secret),
        }
    }

    pub(crate) fn derive_role_read_cap_for_slot(&self, role: &str, slot_hex: &str) -> StreamReadCap {
        self.derive_role_read_cap_for_slot_at_epoch(
            role,
            slot_hex,
            self.vault_epoch,
            &self.vault_master_secret,
        )
    }

    pub(crate) fn derive_group_room_cap(&self, weave_id: &str) -> StreamWriteCap {
        let info = format!("{weave_id}/slot/{}", self.device_slot_hex);
        let secret = hkdf_derive_32(
            &self.persona_group_secret,
            b"subverse-group-stream-v2",
            info.as_bytes(),
        );
        if self.provisioned && !self.deleg_lock_edn.is_empty() && !self.deleg_signer_edn.is_empty()
        {
            derive_script_write_cap(
                secret,
                self.deleg_lock_edn.clone(),
                self.deleg_signer_edn.clone(),
                self.root_id_bytes,
            )
        } else {
            derive_write_cap_from_parts(secret, self.author_sk, None)
        }
    }

    pub(crate) fn derive_group_read_cap_for_slot(&self, weave_id: &str, slot_hex: &str) -> StreamReadCap {
        let info = format!("{weave_id}/slot/{slot_hex}");
        let secret = hkdf_derive_32(
            &self.persona_group_secret,
            b"subverse-group-stream-v2",
            info.as_bytes(),
        );
        let (stream_id, key) = derive_stream_capability(&secret);
        StreamReadCap {
            stream_id,
            pubkey: self.root_id_bytes,
            script_hash: Some(self.root_id_bytes),
            root_id: Some(self.root_id_bytes),
            key: Some(key),
            secret: Some(secret),
        }
    }

    pub(crate) fn derive_dm_beacon_write_cap(
        &self,
        peer_root: &str,
        peer_dh_pub: &[u8; 32],
        beacon_idx: u32,
    ) -> StreamWriteCap {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let secret = derive_dm_beacon_secret(&shared, &self.root_address, peer_root, beacon_idx);
        if !self.deleg_lock_edn.is_empty() && !self.deleg_signer_edn.is_empty() {
            derive_script_write_cap(
                secret,
                self.deleg_lock_edn.clone(),
                self.deleg_signer_edn.clone(),
                self.root_id_bytes,
            )
        } else {
            derive_write_cap_from_parts(secret, self.author_sk, Some(self.root_id_bytes))
        }
    }

    pub(crate) fn derive_dm_beacon_read_cap_pair(
        &self,
        sender_root: &str,
        recipient_root: &str,
        peer_dh_pub: &[u8; 32],
        sender_author_pk: Option<&[u8; 32]>,
        beacon_idx: u32,
    ) -> StreamReadCap {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let secret = derive_dm_beacon_secret(&shared, sender_root, recipient_root, beacon_idx);
        let (sid, key) = derive_stream_capability(&secret);
        let sender_root_bytes = decode_digest_32(sender_root).ok();
        let (pubkey, script_hash, root_id) = if let Some(sr) = sender_root_bytes {
            (sr, Some(sr), Some(sr))
        } else {
            let pk = sender_author_pk.copied().unwrap_or([0u8; 32]);
            (pk, None, None)
        };
        StreamReadCap {
            stream_id: sid,
            pubkey,
            script_hash,
            root_id,
            key: Some(key),
            secret: Some(secret),
        }
    }

    pub(crate) fn derive_my_dm_out_cap(&self, peer_root: &str, peer_dh_pub: &[u8; 32]) -> StreamWriteCap {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let out_sec = derive_directed_device_stream_secret(
            &shared,
            &self.root_address,
            peer_root,
            &self.device_slot_hex,
        );
        if !self.deleg_lock_edn.is_empty() && !self.deleg_signer_edn.is_empty() {
            derive_script_write_cap(
                out_sec,
                self.deleg_lock_edn.clone(),
                self.deleg_signer_edn.clone(),
                self.root_id_bytes,
            )
        } else {
            derive_write_cap_from_parts(out_sec, self.author_sk, Some(self.root_id_bytes))
        }
    }

    pub(crate) fn derive_my_dm_read_cap_for_slot(
        &self,
        peer_root: &str,
        peer_dh_pub: &[u8; 32],
        my_slot: &str,
    ) -> StreamReadCap {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let sec = derive_directed_device_stream_secret(&shared, &self.root_address, peer_root, my_slot);
        let (sid, key) = derive_stream_capability(&sec);
        StreamReadCap {
            stream_id: sid,
            pubkey: self.root_id_bytes,
            script_hash: Some(self.root_id_bytes),
            root_id: Some(self.root_id_bytes),
            key: Some(key),
            secret: Some(sec),
        }
    }

    pub(crate) fn derive_peer_in_cap_for_slot(
        &self,
        peer_root: &str,
        peer_dh_pub: &[u8; 32],
        peer_author_pk: Option<&[u8; 32]>,
        peer_slot: Option<&str>,
    ) -> StreamReadCap {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let in_sec = if let Some(slot) = peer_slot.filter(|s| !s.is_empty()) {
            derive_directed_device_stream_secret(&shared, peer_root, &self.root_address, slot)
        } else {
            derive_directed_stream_secret(&shared, peer_root, &self.root_address)
        };
        let (in_sid, in_key) = derive_stream_capability(&in_sec);
        let peer_root_bytes = decode_digest_32(peer_root).ok();
        let (pubkey, script_hash, root_id) = if let Some(pr) = peer_root_bytes {
            (pr, Some(pr), Some(pr))
        } else {
            let pk = peer_author_pk.copied().unwrap_or([0u8; 32]);
            (pk, None, None)
        };
        StreamReadCap {
            stream_id: in_sid,
            pubkey,
            script_hash,
            root_id,
            key: Some(in_key),
            secret: Some(in_sec),
        }
    }

    pub(crate) fn all_contacts_stream_ids(&self, role_caps: &HashMap<String, StreamWriteCap>) -> Vec<String> {
        let mut sids = Vec::new();
        let own = role_caps
            .get("contacts")
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| self.derive_role_cap("contacts").stream_id);
        sids.push(own);
        for (epoch, ep_secret) in self.all_vault_epoch_secrets() {
            for slot in &self.known_device_slots {
                let sid = self
                    .derive_role_read_cap_for_slot_at_epoch("contacts", slot, epoch, &ep_secret)
                    .stream_id;
                if !sids.contains(&sid) {
                    sids.push(sid);
                }
            }
        }
        sids
    }
}

pub(crate) const DRAWER_STATE_KEY: &str = "drawer_bundle_v1";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InitMode {
    InteractiveWithWorkspace,
    InteractiveIde,
    HeadlessClean,
}

pub(crate) fn save_drawer_state(host: &Arc<dyn PlatformHost>, drawer: &seed::PersistedDrawerStateV1) -> Result<(), String> {
    let bytes = serde_json::to_vec(drawer)
        .map_err(|e| format!("failed serializing drawer state: {e}"))?;
    if !host.secure_set(DRAWER_STATE_KEY.to_string(), bytes) {
        return Err("PlatformHost::secure_set rejected drawer_bundle_v1".to_string());
    }
    Ok(())
}

pub(crate) fn load_or_migrate_drawer_state(
    host: &Arc<dyn PlatformHost>,
) -> Option<(seed::PersistedDrawerStateV1, bool)> {
    if let Some(raw) = host.secure_get(DRAWER_STATE_KEY.to_string()) {
        if let Ok(mut drawer) = serde_json::from_slice::<seed::PersistedDrawerStateV1>(&raw) {
            if !drawer.root_address.is_empty() && !drawer.deleg_bundle_edn.is_empty() {
                if drawer.slot_token_key == [0u8; 32] {
                    drawer.slot_token_key = hkdf_derive_32(
                        &drawer.vault_master_secret,
                        b"subverse-slot-token-v1",
                        b"base",
                    );
                }
                return Some((drawer, false));
            }
        }
    }
    if let Some(legacy_vec) = host.secure_get("root_seed_v1".to_string()) {
        if legacy_vec.len() == 32 {
            let mut legacy_arr = Zeroizing::new([0u8; 32]);
            legacy_arr.copy_from_slice(&legacy_vec);
            if let Ok(drawer) = provision_drawer_from_master_seed(&*legacy_arr, None, true) {
                let _ = save_drawer_state(host, &drawer);
                // Permanently wipe legacy raw seed from device storage
                let _ = host.secure_set("root_seed_v1".to_string(), Vec::new());
                return Some((drawer, false));
            }
        }
    }
    None
}

pub(crate) fn headless_provision_drawer(
    host: &Arc<dyn PlatformHost>,
    clean_dev_name: &str,
) -> Result<seed::PersistedDrawerStateV1, String> {
    let host_ent = host.os_entropy(32);
    let collector = seed::EntropyCollector::new();
    let ent128 = seed::extract_bip39_entropy_128(&host_ent, &collector, false, clean_dev_name)?;
    let words = seed::entropy_to_mnemonic_12(&*ent128);
    let bip39_seed = seed::mnemonic_to_bip39_seed(&words, "");
    let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
    let drawer = provision_drawer_from_master_seed(&*master_seed, None, true)?;
    save_drawer_state(host, &drawer)?;
    Ok(drawer)
}

pub(crate) fn compute_initials_and_handle(display_name: &str) -> (String, String) {
    let init: String = display_name
        .split_whitespace()
        .filter_map(|w| w.chars().next())
        .take(2)
        .collect::<String>()
        .to_uppercase();
    let initials = if init.is_empty() {
        "SV".to_string()
    } else {
        init
    };
    let slug: String = display_name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '.'
            }
        })
        .collect::<String>()
        .trim_matches('.')
        .to_string();
    let handle = if slug.is_empty() {
        "@subverse".to_string()
    } else {
        format!("@{slug}")
    };
    (initials, handle)
}

pub(crate) fn resolve_avatar_bytes_from_store(db_path: &Path, avatar_sid: &str) -> Option<Vec<u8>> {
    if avatar_sid.trim().is_empty() {
        return None;
    }
    let mut m = BTreeMap::new();
    m.insert("blob_stream_id".to_string(), avatar_sid.to_string().fit());
    mapper::resolve_blob_bytes(db_path, &m)
}

pub(crate) fn parse_subverse_identity_timestamp(entries: &BTreeMap<String, Item>) -> i64 {
    entries
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0)
}

pub(crate) fn open_and_hydrate_root_identity(
    peer_assoc: &Item,
    db_path: &Path,
    keys: &mut NodeKeys,
    clean_dev_name: &str,
    publish_default_if_empty: bool,
) -> (PublicIdentity, u64) {
    if keys.is_anonymous && !keys.root_published {
        let anon_name = if clean_dev_name.trim().is_empty() {
            format!("Anon #{}", keys.persona_index)
        } else {
            clean_dev_name.trim().to_string()
        };
        let pub_ident = PublicIdentity {
            address: keys.root_address.clone(),
            display_name: anon_name,
            handle: "@anon".to_string(),
            initials: "🕶️".to_string(),
            bio: String::new(),
            avatar_bytes: None,
        };
        return (pub_ident, 0);
    }

    let mut display_name = if keys.is_anonymous {
        if clean_dev_name.trim().is_empty() {
            format!("Anon #{}", keys.persona_index)
        } else {
            clean_dev_name.trim().to_string()
        }
    } else if publish_default_if_empty {
        clean_dev_name.to_string()
    } else {
        String::new()
    };
    let mut bio = String::new();
    let mut avatar_bytes: Option<Vec<u8>> = None;
    let mut best_ts: i64 = -1;

    let deleg_item = serialize::parse(keys.deleg_bundle_edn.clone())
        .ok()
        .and_then(|mut l| l.pop_front());

    let mut root_frontier = 0u64;
    if let Some(bundle_item) = deleg_item {
        if let Ok(Item::StreamIn(root_stream)) =
            block_on_tokio(kcats_p2p::root_create(peer_assoc.clone(), bundle_item.clone()).into_future())
        {
            keys.root_address = root_stream.stream_id.clone();
            keys.root_id_bytes =
                decode_digest_32(&keys.root_address).unwrap_or(keys.root_id_bytes);
            grant_stream_to_persona(db_path, &keys.root_address, &keys.root_address);
            let (existing_items, frontier) =
                read_stream_with_frontier(db_path, &keys.root_address);
            root_frontier = frontier;
            let tree_size = stream_tree_size_in_store(db_path, &keys.root_address);

            if tree_size > 0 {
                if !keys.is_anonymous {
                    for item in &existing_items {
                        if let Some(e) = extract_assoc_entries(item) {
                            if e.get("type").and_then(item_as_str).as_deref()
                                == Some("SubverseIdentity")
                            {
                                let ts = parse_subverse_identity_timestamp(&e);
                                if ts >= best_ts {
                                    best_ts = ts;
                                    if let Some(dn) = e
                                        .get("display_name")
                                        .or_else(|| e.get("name"))
                                        .and_then(item_as_str)
                                        .filter(|s| !s.trim().is_empty())
                                    {
                                        display_name = dn;
                                    }
                                    bio = e.get("bio").and_then(item_as_str).unwrap_or_default();
                                    avatar_bytes = e
                                        .get("avatar_stream")
                                        .and_then(item_as_str)
                                        .and_then(|av_sid| {
                                            resolve_avatar_bytes_from_store(db_path, &av_sid)
                                        });
                                }
                            }
                        }
                    }
                }
            } else if publish_default_if_empty && (keys.was_fresh_seed || !keys.root_published) {
                if !keys.is_anonymous {
                    let ident_item: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("SubverseIdentity")),
                        (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
                        (fit!("name"), display_name.clone().fit()),
                        (fit!("display_name"), display_name.clone().fit()),
                        (fit!("address"), keys.root_address.clone().fit()),
                        (fit!("status"), fit!("active")),
                        (fit!("updated_at_ms"), Item::Int(0)),
                        (
                            fit!("public_profile_stream"),
                            keys.root_address.clone().fit(),
                        ),
                    ])
                    .fit();
                    let _ = block_on_tokio(root_stream.put(ident_item).into_future());
                }
                let dh_pub_item: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("dh-key")),
                    (fit!("public"), keys.dh_public.to_vec().fit()),
                    (fit!("label"), fit!("dh-x25519")),
                ])
                .fit();
                let _ = block_on_tokio(
                    kcats_p2p::root_assign(Item::StreamIn(root_stream), dh_pub_item)
                        .into_future(),
                );
                keys.root_published = true;
                root_frontier = read_stream_with_frontier(db_path, &keys.root_address).1;
            }
        }
    }

    // Hydrate newer mutable profiles from known per-device public profile streams (LWW by updated_at_ms)
    if !keys.is_anonymous {
        for slot in &keys.known_device_slots {
            let prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, slot);
            grant_stream_to_persona(db_path, &keys.root_address, &prof_sid);
            let (prof_items, _) = read_stream_with_frontier(db_path, &prof_sid);
            for item in &prof_items {
                if let Some(e) = extract_assoc_entries(item) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity")
                    {
                        let ts = parse_subverse_identity_timestamp(&e);
                        if ts >= best_ts {
                            best_ts = ts;
                            if let Some(dn) = e
                                .get("display_name")
                                .or_else(|| e.get("name"))
                                .and_then(item_as_str)
                                .filter(|s| !s.trim().is_empty())
                            {
                                display_name = dn;
                            }
                            bio = e.get("bio").and_then(item_as_str).unwrap_or_default();
                            avatar_bytes = e
                                .get("avatar_stream")
                                .and_then(item_as_str)
                                .and_then(|av_sid| resolve_avatar_bytes_from_store(db_path, &av_sid));
                        }
                    }
                }
            }
        }
    }

    let effective_name = if display_name.trim().is_empty() {
        clean_dev_name.to_string()
    } else {
        display_name
    };
    let (initials, handle) = if keys.is_anonymous {
        ("🕶️".to_string(), "@anon".to_string())
    } else {
        compute_initials_and_handle(&effective_name)
    };
    let pub_ident = PublicIdentity {
        address: keys.root_address.clone(),
        display_name: effective_name,
        handle,
        initials,
        bio,
        avatar_bytes,
    };
    (pub_ident, root_frontier)
}
