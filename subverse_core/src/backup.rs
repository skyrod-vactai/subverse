#[allow(unused_imports)]
use crate::*;

const DEFAULT_HALF_LIFE_SECS: i64 = graph_store::DEFAULT_SCHEMA_HALF_LIFE_SECS; // ~2 months (60d) fallback
const CORE_HALF_LIFE_SECS: i64 = 788_940_000; // 25 years (matches core schemas)
const DEFAULT_QUOTA_FREE_PCT: f64 = 5.0;
const FALLBACK_QUOTA_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB if free-disk probe unavailable

fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Clone, Debug)]
pub(crate) struct BackupTargetRecord {
    pub(crate) stream_id: String,
    pub(crate) pubkey: Vec<u8>,
    pub(crate) root_id: Option<[u8; 32]>,
    pub(crate) script_hash: Option<[u8; 32]>,
    pub(crate) encrypted: bool,
    pub(crate) tier: String, // "core" | "data"
    pub(crate) half_life: i64,
    pub(crate) estimated_bytes: u64,
    pub(crate) updated_at_ms: i64,
}

impl BackupTargetRecord {
    pub(crate) fn to_item(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("BackupTarget")),
            (fit!("id"), format!("backup_target_{}", self.stream_id).fit()),
            (fit!("stream_id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("encrypted"), Item::derive(self.encrypted)),
            (fit!("tier"), self.tier.clone().fit()),
            (fit!("half_life"), Item::Int(self.half_life)),
            (fit!("estimated_bytes"), Item::Int(self.estimated_bytes as i64)),
            (fit!("updated_at_ms"), Item::Int(self.updated_at_ms)),
        ];
        if let Some(rid) = self.root_id {
            pairs.push((fit!("root_id"), rid.to_vec().fit()));
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        }
        if let Some(sh) = self.script_hash {
            pairs.push((fit!("script_hash"), sh.to_vec().fit()));
            pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    pub(crate) fn from_item(item: &Item) -> Option<Self> {
        let e = extract_assoc_entries(item)?;
        if e.get("type").and_then(item_as_str).as_deref() != Some("BackupTarget") {
            return None;
        }
        let stream_id = e
            .get("stream_id")
            .and_then(crate::mapper::resolve_stream_id_field)?;
        let pubkey = e.get("pubkey").and_then(extract_var_bytes)?;
        let root_id = e
            .get("root_id")
            .or_else(|| e.get("root-id"))
            .and_then(extract_bytes_32);
        let script_hash = e
            .get("script_hash")
            .or_else(|| e.get("script-hash"))
            .and_then(extract_bytes_32);
        let encrypted = e.get("encrypted").map(axiom::is_truthy).unwrap_or(true);
        let tier = e
            .get("tier")
            .and_then(item_as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "data".to_string());
        let half_life = e
            .get("half_life")
            .and_then(|v| match v {
                Item::Int(i) => Some(*i),
                _ => None,
            })
            .unwrap_or(DEFAULT_HALF_LIFE_SECS);
        let estimated_bytes = e
            .get("estimated_bytes")
            .and_then(|v| match v {
                Item::Int(i) if *i >= 0 => Some(*i as u64),
                _ => None,
            })
            .unwrap_or(0);
        let updated_at_ms = e
            .get("updated_at_ms")
            .and_then(|v| match v {
                Item::Int(i) => Some(*i),
                _ => None,
            })
            .unwrap_or(0);
        Some(Self {
            stream_id,
            pubkey,
            root_id,
            script_hash,
            encrypted,
            tier,
            half_life,
            estimated_bytes,
            updated_at_ms,
        })
    }

    /// Builds a keyless `stream-follow` / `stream-sync` spec (`[share ✅]`, no decryption key!).
    pub(crate) fn to_blind_follow_spec(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("encrypted"), Item::derive(self.encrypted)),
            (fit!("share"), true.fit()),
        ];
        let is_root_stream = !self.encrypted
            && self.root_id.is_some_and(|rid| {
                self.script_hash == Some(rid)
                    && self.pubkey.as_slice() == rid.as_slice()
                    && encode_b64(&rid) == self.stream_id
            });
        if is_root_stream {
            pairs.push((fit!("kind"), fit!("root")));
        }
        if let Some(sh) = self.script_hash {
            pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        }
        if let Some(rid) = self.root_id {
            pairs.push((fit!("root-id"), rid.to_vec().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct BackupAcceptanceRecord {
    pub(crate) id: String,
    pub(crate) offer_id: Option<String>,
    pub(crate) requester_root: String,
    pub(crate) provider_root: String,
    pub(crate) manifest_stream_id: String,
    pub(crate) manifest_stream_cap: Option<Item>,
    pub(crate) device_name: Option<String>,
    pub(crate) status: String, // "active" | "paused" | "revoked"
    pub(crate) quota_bytes: Option<u64>,
    pub(crate) quota_free_pct: Option<f64>,
    pub(crate) payment_method: Option<String>,
    pub(crate) price_sats_per_gb_month: Option<i64>,
    pub(crate) currency: Option<String>,
    pub(crate) billing_period_seconds: Option<i64>,
    pub(crate) paid_until_ms: Option<i64>,
    pub(crate) invoice_id: Option<String>,
    pub(crate) accepted_at_ms: i64,
}

impl BackupAcceptanceRecord {
    pub(crate) fn to_item(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("BackupAcceptance")),
            (fit!("id"), self.id.clone().fit()),
            (fit!("requester_root"), self.requester_root.clone().fit()),
            (fit!("provider_root"), self.provider_root.clone().fit()),
            (fit!("manifest_stream_id"), self.manifest_stream_id.clone().fit()),
            (fit!("status"), self.status.clone().fit()),
            (fit!("accepted_at_ms"), Item::Int(self.accepted_at_ms)),
        ];
        if let Some(ref oid) = self.offer_id {
            pairs.push((fit!("offer_id"), oid.clone().fit()));
        }
        if let Some(ref mcap) = self.manifest_stream_cap {
            pairs.push((fit!("manifest_stream"), mcap.clone()));
        }
        if let Some(ref dn) = self.device_name {
            pairs.push((fit!("device_name"), dn.clone().fit()));
        }
        if let Some(qb) = self.quota_bytes {
            pairs.push((fit!("quota_bytes"), Item::Int(qb as i64)));
        }
        if let Some(pct) = self.quota_free_pct {
            pairs.push((fit!("quota_free_pct"), Item::Float(pct)));
        }
        if let Some(ref pm) = self.payment_method {
            pairs.push((fit!("payment_method"), pm.clone().fit()));
        }
        if let Some(p) = self.price_sats_per_gb_month {
            pairs.push((fit!("price_sats_per_gb_month"), Item::Int(p)));
        }
        if let Some(ref c) = self.currency {
            pairs.push((fit!("currency"), c.clone().fit()));
        }
        if let Some(bp) = self.billing_period_seconds {
            pairs.push((fit!("billing_period_seconds"), Item::Int(bp)));
        }
        if let Some(pu) = self.paid_until_ms {
            pairs.push((fit!("paid_until_ms"), Item::Int(pu)));
        }
        if let Some(ref inv) = self.invoice_id {
            pairs.push((fit!("invoice_id"), inv.clone().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    pub(crate) fn from_item(item: &Item) -> Option<Self> {
        let e = extract_assoc_entries(item)?;
        if e.get("type").and_then(item_as_str).as_deref() != Some("BackupAcceptance") {
            return None;
        }
        let requester_root = e.get("requester_root").and_then(item_as_str)?;
        let provider_root = e
            .get("provider_root")
            .and_then(item_as_str)
            .unwrap_or_default();
        let manifest_stream_id = e
            .get("manifest_stream_id")
            .and_then(crate::mapper::resolve_stream_id_field)?;
        let id = e
            .get("id")
            .and_then(item_as_str)
            .unwrap_or_else(|| format!("backup_accept_{requester_root}"));
        let status = e
            .get("status")
            .and_then(item_as_str)
            .unwrap_or_else(|| "active".to_string());
        let quota_bytes = e.get("quota_bytes").and_then(|v| match v {
            Item::Int(i) if *i > 0 => Some(*i as u64),
            _ => None,
        });
        let quota_free_pct = e.get("quota_free_pct").and_then(|v| match v {
            Item::Float(f) if *f > 0.0 => Some(*f),
            Item::Int(i) if *i > 0 => Some(*i as f64),
            _ => None,
        });
        let int_field = |k: &str| {
            e.get(k).and_then(|v| match v {
                Item::Int(i) => Some(*i),
                _ => None,
            })
        };
        Some(Self {
            id,
            offer_id: e.get("offer_id").and_then(item_as_str),
            requester_root,
            provider_root,
            manifest_stream_id,
            manifest_stream_cap: e.get("manifest_stream").cloned(),
            device_name: e.get("device_name").and_then(item_as_str),
            status,
            quota_bytes,
            quota_free_pct,
            payment_method: e.get("payment_method").and_then(item_as_str),
            price_sats_per_gb_month: int_field("price_sats_per_gb_month"),
            currency: e.get("currency").and_then(item_as_str),
            billing_period_seconds: int_field("billing_period_seconds"),
            paid_until_ms: int_field("paid_until_ms"),
            invoice_id: e.get("invoice_id").and_then(item_as_str),
            accepted_at_ms: int_field("accepted_at_ms").unwrap_or(0),
        })
    }
}

/// Computes decay priority score for eviction under quota pressure:
/// `2^(-age_secs / half_life_secs)`. Core/infinite targets return `f64::INFINITY`.
pub(crate) fn backup_decay_score(tier: &str, half_life_secs: i64, updated_at_ms: i64, now_ms: i64) -> f64 {
    if tier == "core" || half_life_secs <= 0 {
        return f64::INFINITY;
    }
    let age_secs = ((now_ms - updated_at_ms).max(0) as f64) / 1000.0;
    2.0_f64.powf(-(age_secs / (half_life_secs as f64)))
}

/// Queries available free disk space in bytes on the filesystem containing `db_path`.
#[cfg(unix)]
pub(crate) fn available_disk_bytes(db_path: &Path) -> Option<u64> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let c_path = CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return None;
    }
    let block_size = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    (stat.f_bavail as u64).checked_mul(block_size)
}

/// Queries available free disk space in bytes on the filesystem containing `db_path`.
#[cfg(not(unix))]
pub(crate) fn available_disk_bytes(db_path: &Path) -> Option<u64> {
    let dir = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let out = std::process::Command::new("df")
        .args(["-B1", "--output=avail"])
        .arg(dir)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    stdout
        .lines()
        .skip(1)
        .find_map(|line| line.trim().parse::<u64>().ok())
}

/// Computes the effective byte quota for an acceptance from `quota_bytes` and/or `quota_free_pct`.
pub(crate) fn effective_quota_bytes(db_path: &Path, acc: &BackupAcceptanceRecord) -> u64 {
    let pct_bytes = acc.quota_free_pct.and_then(|pct| {
        let clamped = pct.clamp(0.01, 95.0);
        available_disk_bytes(db_path).map(|avail| ((avail as f64) * (clamped / 100.0)) as u64)
    });
    match (acc.quota_bytes, pct_bytes) {
        (Some(hard), Some(pct)) => hard.min(pct),
        (Some(hard), None) => hard,
        (None, Some(pct)) => pct,
        (None, None) => FALLBACK_QUOTA_BYTES,
    }
}

/// Loads `NodeType` -> `half_life` (in seconds) from loaded schemas in `GraphStore`.
pub(crate) fn load_schema_half_lives(store: &graph_store::GraphStore) -> HashMap<String, i64> {
    let mut map = HashMap::new();
    let Ok(mut stmt) = store.connection().prepare(
        "SELECT name, CAST(json_extract(properties, '$.half_life') AS INTEGER)
         FROM current_nodes
         WHERE type = 'NodeType'
           AND json_extract(properties, '$.half_life') IS NOT NULL",
    ) else {
        return map;
    };
    if let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) {
        for (name, hl) in rows.flatten() {
            if hl > 0 {
                map.insert(name, hl);
            }
        }
    }
    map
}

/// Extracts an explicit per-node `half_life` (or `half_life_seconds`) integer override from
/// stored `nodes.properties` JSON or embedded `_kcats` EDN.
fn extract_properties_half_life(props: &str) -> Option<i64> {
    if let Ok(val) = serde_json::from_str::<serde_json::Value>(props) {
        if let Some(hl) = val
            .get("half_life")
            .or_else(|| val.get("half_life_seconds"))
            .and_then(|v| v.as_i64())
            .filter(|&v| v > 0)
        {
            return Some(hl);
        }
    }
    for pat in [
        "[half_life ",
        "[half_life_seconds ",
        "\"half_life\":",
        "\"half_life_seconds\":",
    ] {
        let mut search_from = 0;
        while let Some(pos) = props[search_from..].find(pat) {
            let after = &props[search_from + pos + pat.len()..];
            let trimmed = after.trim_start();
            let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(hl) = digits.parse::<i64>() {
                if hl > 0 {
                    return Some(hl);
                }
            }
            search_from += pos + pat.len();
        }
    }
    None
}

/// Computes the longest schema `half_life` (in seconds) across all live node types in `stream_id`,
/// honoring per-node `half_life` overrides when present, plus approximate byte size and latest timestamp.
pub(crate) fn measure_stream_for_backup(
    store: &graph_store::GraphStore,
    stream_id: &str,
    tier: &str,
    schema_half_lives: &HashMap<String, i64>,
    now_ms: i64,
) -> (i64, u64, i64) {
    let Ok(ident_id) = store.connection().query_row(
        "SELECT id FROM identities WHERE identifier = ?1 LIMIT 1",
        [stream_id],
        |r| r.get::<_, i64>(0),
    ) else {
        return (
            if tier == "core" { CORE_HALF_LIFE_SECS } else { DEFAULT_HALF_LIFE_SECS },
            0,
            now_ms,
        );
    };

    let bytes: u64 = store
        .connection()
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(properties)), 0) FROM nodes WHERE identity_id = ?1",
            [ident_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as u64;

    let max_ts: i64 = store
        .connection()
        .query_row(
            "SELECT COALESCE(MAX(timestamp), 0) FROM nodes WHERE identity_id = ?1",
            [ident_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);
    let updated_at_ms = if max_ts > 1_000_000_000_000 {
        max_ts
    } else if max_ts > 0 {
        max_ts * 1000
    } else {
        now_ms
    };

    if tier == "core" {
        return (CORE_HALF_LIFE_SECS, bytes, updated_at_ms);
    }

    let mut longest_hl: Option<i64> = None;
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT type, CASE WHEN instr(properties, 'half_life') > 0 THEN properties ELSE NULL END
         FROM current_nodes WHERE identity_id = ?1",
    ) {
        if let Ok(rows) =
            stmt.query_map([ident_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        {
            for (ty, props_opt) in rows.flatten() {
                if ty == "StreamMeta" {
                    continue;
                }
                if let Some(hl) = props_opt
                    .as_deref()
                    .and_then(extract_properties_half_life)
                    .or_else(|| schema_half_lives.get(&ty).copied())
                {
                    longest_hl = Some(longest_hl.map_or(hl, |cur| cur.max(hl)));
                }
            }
        }
    }
    (longest_hl.unwrap_or(DEFAULT_HALF_LIFE_SECS), bytes, updated_at_ms)
}

/// Measures actual stored bytes (`opaque_chunks` + `nodes`) on a backup provider for `stream_id`.
pub(crate) fn stored_bytes_for_stream(store: &graph_store::GraphStore, stream_id: &str) -> u64 {
    let Ok(ident_id) = store.connection().query_row(
        "SELECT id FROM identities WHERE identifier = ?1 LIMIT 1",
        [stream_id],
        |r| r.get::<_, i64>(0),
    ) else {
        return 0;
    };
    let opaque_bytes: i64 = store
        .connection()
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(wire_bytes)), 0) FROM opaque_chunks WHERE identity_id = ?1",
            [ident_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);
    if opaque_bytes > 0 {
        return opaque_bytes.max(0) as u64;
    }
    store
        .connection()
        .query_row(
            "SELECT COALESCE(SUM(LENGTH(properties)), 0) FROM nodes WHERE identity_id = ?1",
            [ident_id],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0)
        .max(0) as u64
}

/// Refreshes this node's encrypted `backup_manifest` stream with keyless `BackupTarget` records
/// for `root`, `vault`, role streams, weave/DM streams, `VaultCustomStream`s, and authored
/// document/media sub-streams. Never includes any decryption key in any `BackupTarget`.
pub(crate) async fn refresh_backup_manifest_async(
    node: &Arc<SubverseNode>,
) -> Result<(StreamWriteCap, usize, u64), String> {
    let (peer_assoc, anchor_keys, candidate_streams): (
        Item,
        NodeKeys,
        Vec<(String, String)>, // (stream_id, tier)
    ) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        if !ak.provisioned {
            return Err("Complete key setup before creating a backup manifest.".to_string());
        }
        let mut list: Vec<(String, String)> = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut push = |sid: String, tier: &str| {
            if !sid.is_empty() && seen.insert(sid.clone()) {
                list.push((sid, tier.to_string()));
            }
        };

        // Core bootstrap, historical Vault epochs, role streams, and ProfileSlotBeacons across all personas
        push(ak.root_address.clone(), "core");
        push(ak.vault_cap.stream_id.clone(), "core");
        for (ep, ep_sec) in ak.all_vault_epoch_secrets() {
            let vcap = ak.derive_vault_read_cap_for_slot_at_epoch(
                &ak.base_device_slot_hex,
                ep,
                &ep_sec,
            );
            push(vcap.stream_id, "core");
            for role in DEFAULT_ROLES {
                if role != "backup_manifest" {
                    let rcap = ak.derive_role_read_cap_for_slot_at_epoch(
                        role,
                        &ak.base_device_slot_hex,
                        ep,
                        &ep_sec,
                    );
                    push(rcap.stream_id, "core");
                }
            }
        }
        for k in 0..4u32 {
            push(derive_profile_beacon_stream_id(&ak.root_id_bytes, k), "core");
        }
        for (p_root, pkeys) in &g.personas_keys {
            if !pkeys.is_anonymous && (pkeys.persona_index == 0 || pkeys.root_published) {
                push(p_root.clone(), "core");
                for k in 0..4u32 {
                    push(derive_profile_beacon_stream_id(&pkeys.root_id_bytes, k), "core");
                }
            }
            for (ep, ep_sec) in pkeys.all_vault_epoch_secrets() {
                for role in ["contacts", "media"] {
                    let rcap = pkeys.derive_role_read_cap_for_slot_at_epoch(
                        role,
                        &pkeys.device_slot_hex,
                        ep,
                        &ep_sec,
                    );
                    push(rcap.stream_id, "core");
                }
            }
            if let Some(rmap) = g.persona_role_caps.get(p_root) {
                for (role, cap) in rmap {
                    if role != "backup_manifest" {
                        push(cap.stream_id.clone(), "core");
                    }
                }
            }
        }
        for (role, cap) in &g.role_caps {
            if role != "backup_manifest" {
                push(cap.stream_id.clone(), "core");
            }
        }
        // Active weave / DM streams
        for w in g.weaves.values() {
            for icap in &w.input_caps {
                push(icap.stream_id.clone(), "core");
            }
        }
        (g.peer_assoc.clone(), ak, list)
    };

    let manifest_cap = anchor_keys.derive_role_cap("backup_manifest");
    let _ = register_write_cap_in_store(&node.db_path, &manifest_cap);
    let now_ms = now_unix_ms();

    // Collect VaultCustomStream IDs + authored doc/blob sub-streams, and build keyless BackupTargets.
    let (new_items, total_targets, total_bytes) = {
        let shared = kcats_db::open_shared_store(&node.db_path)
            .map_err(|e| format!("open store failed: {e:?}"))?;
        let store = kcats_db::lock_shared_store(&shared);
        let schema_hl = load_schema_half_lives(&store);

        let mut all_streams = candidate_streams;
        let mut seen: std::collections::HashSet<String> =
            all_streams.iter().map(|(s, _)| s.clone()).collect();
        seen.insert(manifest_cap.stream_id.clone());

        // Include VaultCustomStreams from vault as core
        for v_item in kcats_db::read_stream_items_from_store(&store, &anchor_keys.vault_cap.stream_id) {
            if let Some(e) = extract_assoc_entries(&v_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultCustomStream") {
                    if let Some(sid) = e.get("stream_id").and_then(crate::mapper::resolve_stream_id_field) {
                        if seen.insert(sid.clone()) {
                            all_streams.push((sid, "core".to_string()));
                        }
                    }
                }
            }
        }

        // Include local writable Document/Blob sub-streams as data tier
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT i.identifier FROM identities i
             JOIN stream_keyring k ON k.stream_id = i.identifier
             WHERE (k.signing_secret IS NOT NULL OR k.signer_prog IS NOT NULL)
               AND i.kind IN ('stream', 'root')",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
                for sid in rows.flatten() {
                    if seen.insert(sid.clone()) {
                        all_streams.push((sid, "data".to_string()));
                    }
                }
            }
        }

        // Load already-published targets from backup_manifest to avoid redundant writes
        let mut existing: HashMap<String, (i64, u64)> = HashMap::new();
        for m_item in kcats_db::read_stream_items_from_store(&store, &manifest_cap.stream_id) {
            if let Some(rec) = BackupTargetRecord::from_item(&m_item) {
                existing.insert(rec.stream_id, (rec.half_life, rec.estimated_bytes));
            }
        }

        let mut to_publish: Vec<Item> = Vec::new();
        let mut count = 0usize;
        let mut est_total = 0u64;

        for (sid, tier) in all_streams {
            let Ok(info) = store.stream_info(&sid) else {
                continue;
            };
            if info.tree_size == 0 && info.next_seq == 0 {
                continue;
            }
            let (hl, est_bytes, updated_at_ms) =
                measure_stream_for_backup(&store, &sid, &tier, &schema_hl, now_ms);
            count += 1;
            est_total = est_total.saturating_add(est_bytes);

            if let Some(&(prev_hl, prev_bytes)) = existing.get(&sid) {
                let small_growth = prev_bytes > 0
                    && est_bytes.abs_diff(prev_bytes) < 1_048_576
                    && est_bytes < prev_bytes.saturating_mul(2);
                if prev_hl == hl && (prev_bytes == est_bytes || small_growth) {
                    continue;
                }
            }
            let script_hash_opt: Option<[u8; 32]> = if info.auth_mode == "script" {
                info.pubkey.as_slice().try_into().ok()
            } else {
                None
            };
            let target = BackupTargetRecord {
                stream_id: sid,
                pubkey: info.pubkey,
                root_id: info.root_id,
                script_hash: script_hash_opt,
                encrypted: info.encrypted,
                tier,
                half_life: hl,
                estimated_bytes: est_bytes,
                updated_at_ms,
            };
            to_publish.push(target.to_item());
        }
        (to_publish, count, est_total)
    };

    if !new_items.is_empty() {
        flush_pending_writes_async(&peer_assoc, vec![(manifest_cap.clone(), new_items)]).await;
    }
    Ok((manifest_cap, total_targets, total_bytes))
}

/// Creates a shareable `BackupOffer` association (ready to send to a peer in DM).
pub(crate) async fn create_backup_offer_async(
    node: Arc<SubverseNode>,
    arg: Item,
) -> Result<Item, String> {
    let (manifest_cap, target_count, est_bytes) = refresh_backup_manifest_async(&node).await?;
    let (anchor_root, device_name) = {
        let g = node.inner.lock().unwrap();
        let root = g
            .personas_order
            .first()
            .cloned()
            .unwrap_or_else(|| g.active_root_address.clone());
        (root, g.device_name.clone())
    };
    let manifest_stream_cap = manifest_cap.to_read_cap().to_item();
    let now_ms = now_unix_ms();
    let short_anchor: String = anchor_root.chars().take(8).collect();
    let offer_id = format!("backup_offer_{short_anchor}_{now_ms}");

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("BackupOffer")),
        (fit!("id"), offer_id.fit()),
        (fit!("requester_root"), anchor_root.fit()),
        (fit!("manifest_stream"), manifest_stream_cap),
        (fit!("device_name"), device_name.fit()),
        (fit!("target_count"), Item::Int(target_count as i64)),
        (fit!("estimated_bytes"), Item::Int(est_bytes as i64)),
        (fit!("created_at_ms"), Item::Int(now_ms)),
    ];

    let opts = extract_assoc_entries(&arg);
    let payment_method = opts
        .as_ref()
        .and_then(|e| e.get("payment_method").and_then(item_as_str))
        .unwrap_or_else(|| "gift".to_string());
    pairs.push((fit!("payment_method"), payment_method.fit()));

    if let Some(ref e) = opts {
        for k in [
            "note",
            "currency",
            "price_sats_per_gb_month",
            "billing_period_seconds",
            "min_retention_seconds",
            "deposit_sats",
        ] {
            if let Some(v) = e.get(k) {
                pairs.push((key_item_from_str(k), v.clone()));
            }
        }
    } else if let Some(note) = item_as_str(&arg).filter(|s| !s.trim().is_empty()) {
        pairs.push((fit!("note"), note.fit()));
    }

    Ok(assoc::Association::derive_iter(pairs).fit())
}

/// Accepts a `BackupOffer`, persists `BackupAcceptance` with the provider's quota,
/// follows the requester's Backup Manifest, and runs quota-enforced blind pinning.
pub(crate) async fn accept_backup_offer_async(
    node: Arc<SubverseNode>,
    arg: Item,
) -> Result<Item, String> {
    let top_entries = extract_assoc_entries(&arg)
        .ok_or_else(|| "backup/accept expects a BackupOffer association (or [[offer ...] [quota_mb ...]]).".to_string())?;

    let offer_item = top_entries
        .get("offer")
        .cloned()
        .unwrap_or_else(|| arg.clone());
    let offer_entries = extract_assoc_entries(&offer_item)
        .ok_or_else(|| "backup/accept: missing BackupOffer association.".to_string())?;

    let manifest_cap_item = offer_entries
        .get("manifest_stream")
        .cloned()
        .ok_or_else(|| "backup/accept: BackupOffer missing [manifest_stream ...].".to_string())?;
    let manifest_read_cap = StreamReadCap::from_item(&manifest_cap_item)
        .ok_or_else(|| "backup/accept: invalid manifest_stream capability.".to_string())?;
    let requester_root = offer_entries
        .get("requester_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| "backup/accept: BackupOffer missing [requester_root ...].".to_string())?;

    let quota_bytes = top_entries
        .get("quota_bytes")
        .and_then(|v| match v {
            Item::Int(i) if *i > 0 => Some(*i as u64),
            _ => None,
        })
        .or_else(|| {
            top_entries.get("quota_mb").and_then(|v| match v {
                Item::Int(i) if *i > 0 => Some((*i as u64) * 1024 * 1024),
                Item::Float(f) if *f > 0.0 => Some((*f * 1024.0 * 1024.0) as u64),
                _ => None,
            })
        });
    let quota_free_pct = top_entries.get("quota_free_pct").and_then(|v| match v {
        Item::Float(f) if *f > 0.0 => Some(*f),
        Item::Int(i) if *i > 0 => Some(*i as f64),
        _ => None,
    });
    let final_pct = if quota_bytes.is_none() && quota_free_pct.is_none() {
        Some(DEFAULT_QUOTA_FREE_PCT)
    } else {
        quota_free_pct
    };

    let (peer_assoc, provider_root, settings_cap_opt) = {
        let g = node.inner.lock().unwrap();
        let ak = g
            .personas_order
            .first()
            .and_then(|r| g.personas_keys.get(r).cloned())
            .unwrap_or_else(|| node.keys_snapshot());
        let scap = ak.provisioned.then(|| {
            g.role_caps
                .get("settings")
                .cloned()
                .unwrap_or_else(|| ak.derive_role_cap("settings"))
        });
        (g.peer_assoc.clone(), ak.root_address.clone(), scap)
    };

    let status = top_entries
        .get("status")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "active".to_string());
    let acceptance = BackupAcceptanceRecord {
        id: format!("backup_accept_{}", manifest_read_cap.stream_id),
        offer_id: offer_entries
            .get("offer_id")
            .or_else(|| offer_entries.get("id"))
            .and_then(item_as_str),
        requester_root: requester_root.clone(),
        provider_root: provider_root.clone(),
        manifest_stream_id: manifest_read_cap.stream_id.clone(),
        manifest_stream_cap: Some(manifest_cap_item.clone()),
        device_name: offer_entries
            .get("device_name")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty()),
        status,
        quota_bytes,
        quota_free_pct: final_pct,
        payment_method: offer_entries.get("payment_method").and_then(item_as_str),
        price_sats_per_gb_month: offer_entries.get("price_sats_per_gb_month").and_then(|v| match v {
            Item::Int(i) => Some(*i),
            _ => None,
        }),
        currency: offer_entries.get("currency").and_then(item_as_str),
        billing_period_seconds: offer_entries.get("billing_period_seconds").and_then(|v| match v {
            Item::Int(i) => Some(*i),
            _ => None,
        }),
        paid_until_ms: None,
        invoice_id: None,
        accepted_at_ms: now_unix_ms(),
    };

    // Persist acceptance in local state & settings stream (keyed by manifest_stream_id so
    // multiple paired devices under the same requester_root don't overwrite each other!)
    {
        let mut g = node.inner.lock().unwrap();
        g.backup_acceptances
            .insert(manifest_read_cap.stream_id.clone(), acceptance.clone());
    }
    if let Some(scap) = settings_cap_opt {
        flush_pending_writes_async(&peer_assoc, vec![(scap, vec![acceptance.to_item()])]).await;
    }

    // Register, follow, and sync the requester's Backup Manifest stream
    let _ = register_read_cap_in_store(&node.db_path, &manifest_read_cap);
    let mut m_spec = normalize_pairlist_spec(manifest_cap_item);
    if let Some(mut e) = extract_assoc_entries(&m_spec) {
        e.insert("share".to_string(), true.fit());
        e.insert("timeout-ms".to_string(), Item::Int(2500));
        let pairs: Vec<(assoc::KeyItem, Item)> = e
            .into_iter()
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        m_spec = assoc::Association::derive_iter(pairs).fit();
    }
    let _ = kcats_p2p::stream_follow(peer_assoc.clone(), m_spec.clone())
        .into_future()
        .await;
    let _ = kcats_p2p::stream_sync(peer_assoc, m_spec).into_future().await;

    // Reconcile targets immediately and spawn live watcher for future manifest & 5s status updates
    let status_item = reconcile_backup_acceptance_async(&node, &acceptance, true, true).await;
    spawn_backup_manifest_watcher(&node, acceptance);
    Ok(status_item)
}

/// Reconciles all keyless `BackupTarget`s in `acceptance.manifest_stream_id`:
/// pins `core` first, then `data` ordered by half-life decay score (`2^(-age/half_life)`),
/// enforces `effective_quota_bytes`, and evicts lowest-scoring non-`core` targets if over quota.
///
/// When `sync_network` is false (periodic 5-second status check), skips libp2p follow/sync RPCs
/// and only inspects local SQLite chunk/byte counts. Emits a `BackupStatus` DM only when
/// `force_emit` is true or the status fingerprint actually changed since the last emission.
pub(crate) async fn reconcile_backup_acceptance_async(
    node: &Arc<SubverseNode>,
    acceptance: &BackupAcceptanceRecord,
    sync_network: bool,
    force_emit: bool,
) -> Item {
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let quota = effective_quota_bytes(&node.db_path, acceptance);
    let now_ms = now_unix_ms();

    let mut targets_map: HashMap<String, BackupTargetRecord> = HashMap::new();
    let (m_items, _) = read_stream_with_frontier(&node.db_path, &acceptance.manifest_stream_id);
    for it in &m_items {
        if let Some(rec) = BackupTargetRecord::from_item(it) {
            targets_map.insert(rec.stream_id.clone(), rec);
        }
    }

    let mut targets: Vec<BackupTargetRecord> = targets_map.into_values().collect();
    // Sort: `core` first, then highest decay score (warmest / longest half-life) first.
    targets.sort_by(|a, b| {
        let sa = backup_decay_score(&a.tier, a.half_life, a.updated_at_ms, now_ms);
        let sb = backup_decay_score(&b.tier, b.half_life, b.updated_at_ms, now_ms);
        sb.partial_cmp(&sa)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.stream_id.cmp(&b.stream_id))
    });

    let mut pinned: Vec<BackupTargetRecord> = Vec::new();
    let mut evicted_count = 0usize;
    let mut running_est = 0u64;

    if acceptance.status == "active" {
        for t in &targets {
            let allow = t.tier == "core" || running_est.saturating_add(t.estimated_bytes) <= quota;
            if !allow {
                continue;
            }
            if sync_network {
                let spec = t.to_blind_follow_spec();
                let _ = kcats_p2p::stream_follow(peer_assoc.clone(), spec.clone())
                    .into_future()
                    .await;
                let _ = kcats_p2p::stream_sync(peer_assoc.clone(), spec)
                    .into_future()
                    .await;
            }
            running_est = running_est.saturating_add(t.estimated_bytes);
            pinned.push(t.clone());
        }
    }

    // Measure actual stored bytes and evict lowest-scoring non-core targets if over quota!
    let mut stored_total: u64 = 0;
    let mut per_stream_bytes: Vec<(BackupTargetRecord, u64)> = Vec::new();
    if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
        {
        let store = kcats_db::lock_shared_store(&shared);
            for t in &targets {
                let b = stored_bytes_for_stream(&store, &t.stream_id);
                if b > 0 {
                    stored_total = stored_total.saturating_add(b);
                    per_stream_bytes.push((t.clone(), b));
                }
            }
        }
    }

    // Evict lowest-scoring non-core streams first until under quota (or none left to evict)
    if stored_total > quota {
        // `per_stream_bytes` is already sorted highest-score first, so pop from the back!
        for (t, b) in per_stream_bytes.into_iter().rev() {
            if stored_total <= quota {
                break;
            }
            if t.tier == "core" {
                continue;
            }
            let _ = kcats_p2p::stream_unfollow(peer_assoc.clone(), t.stream_id.clone().fit())
                .into_future()
                .await;
            if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
                {
        let store = kcats_db::lock_shared_store(&shared);
                    if let Ok(ident_id) = store.connection().query_row(
                        "SELECT id FROM identities WHERE identifier = ?1 LIMIT 1",
                        [&t.stream_id],
                        |r| r.get::<_, i64>(0),
                    ) {
                        let _ = store.connection().execute(
                            "DELETE FROM opaque_chunks WHERE identity_id = ?1",
                            [ident_id],
                        );
                    }
                }
            }
            stored_total = stored_total.saturating_sub(b);
            evicted_count += 1;
            pinned.retain(|p| p.stream_id != t.stream_id);
        }
    }

    // Identify all streams belonging to the DM weave we use to send BackupStatus to this
    // requester so emitting BackupStatus itself never changes the fingerprint (feedback loop).
    let status_dm_stream_ids: std::collections::HashSet<String> = {
        let g = node.inner.lock().unwrap();
        let active_root = g.active_root_address.clone();
        let mut set = std::collections::HashSet::new();
        if let Some(w) = find_peer_weave_id(&g.weaves, &acceptance.requester_root, &active_root)
            .and_then(|wid| g.weaves.get(&wid))
        {
            for c in &w.output_caps {
                set.insert(c.stream_id.clone());
            }
            for c in &w.input_caps {
                set.insert(c.stream_id.clone());
            }
        }
        set
    };

    // Build per-stream head heights (`stream_heads`) for requester health diffing
    let mut stream_heads_list = List::new();
    let mut head_fp_parts: Vec<String> = Vec::with_capacity(pinned.len());
    let mut fp_stored_total: u64 = 0;
    if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
        {
        let store = kcats_db::lock_shared_store(&shared);
            for t in &pinned {
                let ts = store
                    .stream_info(&t.stream_id)
                    .map(|i| i.tree_size)
                    .unwrap_or(0);
                let sb = stored_bytes_for_stream(&store, &t.stream_id);
                let is_self_status_stream = status_dm_stream_ids.contains(&t.stream_id)
                    || t.stream_id == acceptance.manifest_stream_id;
                if !is_self_status_stream {
                    fp_stored_total = fp_stored_total.saturating_add(sb);
                    head_fp_parts.push(format!("{}:{}:{}", t.stream_id, ts, sb));
                }
                stream_heads_list.push_back(
                    assoc::Association::derive_iter([
                        (fit!("stream_id"), t.stream_id.clone().fit()),
                        (fit!("tree_size"), Item::Int(ts as i64)),
                        (fit!("stored_bytes"), Item::Int(sb as i64)),
                    ])
                    .fit(),
                );
            }
        }
    }
    head_fp_parts.sort();
    // Deliberately exclude `quota` (free-disk-space statvfs jitter) and the status DM stream
    // itself so neither disk fluctuation nor status emission can trigger a feedback loop.
    let status_fingerprint = format!(
        "p={}|s={}|e={}|h={}",
        pinned.len(),
        fp_stored_total,
        evicted_count,
        head_fp_parts.join(",")
    );

    let status_id = format!("backup_status_{}", acceptance.manifest_stream_id);
    let mut status_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("BackupStatus")),
        (fit!("id"), status_id.clone().fit()),
        (fit!("replace"), true.fit()),
        (fit!("replace_key"), status_id.fit()),
        (fit!("notify"), false.fit()),
        (
            fit!("manifest_stream_id"),
            acceptance.manifest_stream_id.clone().fit(),
        ),
        (fit!("requester_root"), acceptance.requester_root.clone().fit()),
        (fit!("provider_root"), acceptance.provider_root.clone().fit()),
        (fit!("pinned_streams"), Item::Int(pinned.len() as i64)),
        (fit!("stored_bytes"), Item::Int(stored_total as i64)),
        (fit!("quota_bytes"), Item::Int(quota as i64)),
        (fit!("evicted_streams"), Item::Int(evicted_count as i64)),
        (fit!("stream_heads"), stream_heads_list.fit()),
        (fit!("updated_at_ms"), Item::Int(now_ms)),
    ];
    if let Some(ref dn) = acceptance.device_name {
        status_pairs.push((fit!("device_name"), dn.clone().fit()));
    }
    let status_item: Item = assoc::Association::derive_iter(status_pairs).fit();

    // Send BackupStatus back to the requester in our DM weave ONLY if changed (or force_emit)
    let dm_write_opt = {
        let mut g = node.inner.lock().unwrap();
        let unchanged = !force_emit
            && g.last_emitted_backup_status
                .get(&acceptance.manifest_stream_id)
                .is_some_and(|prev| prev == &status_fingerprint);
        if unchanged {
            None
        } else {
            let active_root = g.active_root_address.clone();
            let write = find_peer_weave_id(&g.weaves, &acceptance.requester_root, &active_root)
                .and_then(|wid| {
                    append_outbound_item_to_weave(&node.db_path, &mut g, &wid, status_item.clone())
                });
            if write.is_some() {
                g.last_emitted_backup_status
                    .insert(acceptance.manifest_stream_id.clone(), status_fingerprint);
            }
            write
        }
    };
    if let Some((out_cap, msg_item)) = dm_write_opt {
        flush_pending_writes_async(&peer_assoc, vec![(out_cap, vec![msg_item])]).await;
    }

    status_item
}

/// Spawns a background watcher on an accepted requester's Backup Manifest stream so new
/// `BackupTarget`s are automatically pinned with `[share ✅]` under quota, and checks every
/// 5 seconds for newly arrived chunks so changed `BackupStatus` totals are pushed automatically.
pub(crate) fn spawn_backup_manifest_watcher(
    node: &Arc<SubverseNode>,
    acceptance: BackupAcceptanceRecord,
) {
    let watch_key = format!("__backup_manifest__:{}", acceptance.manifest_stream_id);
    {
        let g = node.inner.lock().unwrap();
        if g.watched_system_streams.contains_key(&watch_key) {
            return;
        }
    }
    let weak = Arc::downgrade(node);
    let db_path = node.db_path.clone();
    let manifest_sid = acceptance.manifest_stream_id.clone();
    let join = TOKIO_RT.spawn(async move {
        let mut rx = kcats_db::subscribe_local_stream(&db_path, &manifest_sid);
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(5));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        // Consume the immediate first tick so startup doesn't double-fire right after boot reconcile
        ticker.tick().await;
        let mut last_bg_reconcile = std::time::Instant::now();
        loop {
            let sync_network = tokio::select! {
                res = rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    true
                }
                _ = ticker.tick() => {
                    false
                }
            };
            let Some(node_live) = weak.upgrade() else {
                return;
            };
            if !sync_network && !cfg!(test) {
                let pow = node_live.state_hub.latest_power();
                let fg = node_live
                    .app_foreground
                    .load(std::sync::atomic::Ordering::Relaxed);
                if !is_ac_power_snapshot(&pow)
                    && !fg
                    && last_bg_reconcile.elapsed() < std::time::Duration::from_secs(600)
                {
                    continue;
                }
                last_bg_reconcile = std::time::Instant::now();
            }
            let latest_acc = {
                let g = node_live.inner.lock().unwrap();
                g.backup_acceptances
                    .get(&manifest_sid)
                    .cloned()
                    .unwrap_or_else(|| acceptance.clone())
            };
            if latest_acc.status != "active" {
                continue;
            }
            let _ = reconcile_backup_acceptance_async(&node_live, &latest_acc, sync_network, false)
                .await;
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&watch_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(watch_key, ah);
    }
}

/// Periodically refreshes this node's own `backup_manifest` stream (every 15s) once at least
/// one backup target has been published, so newly created photos, voice notes, documents, and
/// custom streams are automatically picked up by backup providers without running `backup-sync`.
pub(crate) fn spawn_own_backup_manifest_refresher(node: &Arc<SubverseNode>) {
    let watch_key = "__own_backup_manifest_refresher__".to_string();
    {
        let g = node.inner.lock().unwrap();
        if g.watched_system_streams.contains_key(&watch_key) {
            return;
        }
    }
    let weak = Arc::downgrade(node);
    let join = TOKIO_RT.spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(3)).await;
        let mut ticker = tokio::time::interval(std::time::Duration::from_secs(15));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut last_bg_refresh: Option<std::time::Instant> = None;
        loop {
            ticker.tick().await;
            let Some(node_live) = weak.upgrade() else {
                return;
            };
            if !cfg!(test) {
                let pow = node_live.state_hub.latest_power();
                let fg = node_live
                    .app_foreground
                    .load(std::sync::atomic::Ordering::Relaxed);
                if !is_ac_power_snapshot(&pow)
                    && !fg
                    && last_bg_refresh
                        .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(600))
                {
                    continue;
                }
                last_bg_refresh = Some(std::time::Instant::now());
            }
            let has_existing_manifest = {
                let g = node_live.inner.lock().unwrap();
                let ak = g
                    .personas_order
                    .first()
                    .and_then(|r| g.personas_keys.get(r).cloned())
                    .unwrap_or_else(|| node_live.keys_snapshot());
                if !ak.provisioned {
                    false
                } else {
                    let m_sid = ak.derive_role_cap("backup_manifest").stream_id;
                    kcats_db::open_shared_store(&node_live.db_path)
                        .ok()
                        .and_then(|s| Some(kcats_db::lock_shared_store(&s)).map(|st| st.stream_info(&m_sid).ok()))
                        .flatten()
                        .is_some_and(|info| info.tree_size > 0 || info.next_seq > 0)
                }
            };
            if has_existing_manifest {
                let _ = refresh_backup_manifest_async(&node_live).await;
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&watch_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(watch_key, ah);
    }
}

/// Returns a list of `BackupStatus` associations for all active backup acceptances.
pub(crate) async fn backup_status_async(node: Arc<SubverseNode>) -> Result<Item, String> {
    let acceptances: Vec<BackupAcceptanceRecord> = {
        let g = node.inner.lock().unwrap();
        g.backup_acceptances.values().cloned().collect()
    };
    let mut list = List::new();
    for acc in acceptances {
        let st = reconcile_backup_acceptance_async(&node, &acc, true, false).await;
        list.push_back(st);
    }
    Ok(list.fit())
}

/// Compares this node's local `backup_manifest` streams against the latest `BackupStatus`
/// report(s) received from backup providers, reporting synced vs. ahead streams, missing
/// chunks, and estimated missing bytes.
pub(crate) async fn backup_health_async(node: Arc<SubverseNode>) -> Result<Item, String> {
    let (manifest_cap, _, _) = refresh_backup_manifest_async(&node).await?;
    let shared = kcats_db::open_shared_store(&node.db_path)
        .map_err(|e| format!("open store failed: {e:?}"))?;
    let store = kcats_db::lock_shared_store(&shared);

    // 1. Local manifest targets + current local tree_size / bytes
    let mut local_targets: HashMap<String, (u64, u64, String)> = HashMap::new();
    for m_item in kcats_db::read_stream_items_from_store(&store, &manifest_cap.stream_id) {
        if let Some(rec) = BackupTargetRecord::from_item(&m_item) {
            let ts = store
                .stream_info(&rec.stream_id)
                .map(|i| i.tree_size)
                .unwrap_or(0);
            let lb = stored_bytes_for_stream(&store, &rec.stream_id).max(rec.estimated_bytes);
            local_targets.insert(rec.stream_id, (ts, lb, rec.tier));
        }
    }

    // 2. Find latest BackupStatus per provider_root from ingested nodes (direct or DM content)
    let mut latest_by_provider: HashMap<String, (i64, Item)> = HashMap::new();
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT properties FROM nodes
         WHERE op = 'upsert' AND properties LIKE '%BackupStatus%'
         ORDER BY rowid DESC LIMIT 64",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) {
            for props in rows.flatten() {
                let Some(item) = mapper::item_from_properties_json(&props) else {
                    continue;
                };
                let candidate = extract_assoc_entries(&item).and_then(|e| {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("BackupStatus") {
                        Some(item.clone())
                    } else {
                        e.get("content").cloned().filter(|c| {
                            extract_assoc_entries(c)
                                .and_then(|ce| ce.get("type").and_then(item_as_str))
                                .as_deref()
                                == Some("BackupStatus")
                        })
                    }
                });
                if let Some(st_item) = candidate {
                    if let Some(se) = extract_assoc_entries(&st_item) {
                        // Match this device's own manifest_stream_id when present on BackupStatus
                        // so a sibling device's status doesn't clobber this device's health view.
                        if let Some(st_manifest) = se
                            .get("manifest_stream_id")
                            .and_then(crate::mapper::resolve_stream_id_field)
                        {
                            if st_manifest != manifest_cap.stream_id {
                                continue;
                            }
                        }
                        let prov = se
                            .get("provider_root")
                            .and_then(item_as_str)
                            .unwrap_or_default();
                        let ts = se
                            .get("updated_at_ms")
                            .and_then(|v| match v {
                                Item::Int(i) => Some(*i),
                                _ => None,
                            })
                            .unwrap_or(0);
                        if !prov.is_empty() {
                            latest_by_provider
                                .entry(prov)
                                .and_modify(|cur| {
                                    if ts > cur.0 {
                                        *cur = (ts, st_item.clone());
                                    }
                                })
                                .or_insert((ts, st_item));
                        }
                    }
                }
            }
        }
    }

    let mut reports = List::new();
    for (provider_root, (updated_at_ms, st_item)) in latest_by_provider {
        let Some(se) = extract_assoc_entries(&st_item) else {
            continue;
        };
        let mut remote_heads: HashMap<String, (u64, u64)> = HashMap::new();
        if let Some(Item::List(hl)) = se.get("stream_heads") {
            for h in hl.iter() {
                if let Some(he) = extract_assoc_entries(h) {
                    if let Some(sid) = he
                        .get("stream_id")
                        .and_then(crate::mapper::resolve_stream_id_field)
                    {
                        let ts = he
                            .get("tree_size")
                            .and_then(|v| match v {
                                Item::Int(i) if *i >= 0 => Some(*i as u64),
                                _ => None,
                            })
                            .unwrap_or(0);
                        let sb = he
                            .get("stored_bytes")
                            .and_then(|v| match v {
                                Item::Int(i) if *i >= 0 => Some(*i as u64),
                                _ => None,
                            })
                            .unwrap_or(0);
                        remote_heads.insert(sid, (ts, sb));
                    }
                }
            }
        }

        let mut synced_streams = 0i64;
        let mut ahead_streams = 0i64;
        let mut total_chunks = 0u64;
        let mut backed_up_chunks = 0u64;
        let mut missing_chunks = 0u64;
        let mut total_bytes = 0u64;
        let mut backed_up_bytes = 0u64;
        let mut missing_bytes = 0u64;
        let mut ahead_list = List::new();

        for (sid, (local_ts, local_bytes, tier)) in &local_targets {
            let (remote_ts, _remote_bytes) = remote_heads.get(sid).copied().unwrap_or((0, 0));
            let covered_ts = remote_ts.min(*local_ts);
            total_chunks = total_chunks.saturating_add(*local_ts);
            backed_up_chunks = backed_up_chunks.saturating_add(covered_ts);
            total_bytes = total_bytes.saturating_add(*local_bytes);
            let stream_backed_bytes = if *local_ts == 0 {
                *local_bytes
            } else {
                ((*local_bytes as u128) * (covered_ts as u128) / (*local_ts as u128)) as u64
            };
            backed_up_bytes = backed_up_bytes.saturating_add(stream_backed_bytes);
            if *local_ts > remote_ts {
                ahead_streams += 1;
                let diff_chunks = local_ts.saturating_sub(remote_ts);
                let diff_bytes = local_bytes.saturating_sub(stream_backed_bytes);
                missing_chunks = missing_chunks.saturating_add(diff_chunks);
                missing_bytes = missing_bytes.saturating_add(diff_bytes);
                ahead_list.push_back(
                    assoc::Association::derive_iter([
                        (fit!("stream_id"), sid.clone().fit()),
                        (fit!("tier"), tier.clone().fit()),
                        (fit!("local_tree_size"), Item::Int(*local_ts as i64)),
                        (fit!("backup_tree_size"), Item::Int(remote_ts as i64)),
                        (fit!("missing_bytes"), Item::Int(diff_bytes as i64)),
                    ])
                    .fit(),
                );
            } else {
                synced_streams += 1;
            }
        }

        let total_streams = synced_streams + ahead_streams;
        let progress = if total_bytes == 0 {
            if total_chunks == 0 {
                1.0
            } else {
                (backed_up_chunks as f64) / (total_chunks as f64)
            }
        } else {
            ((backed_up_bytes as f64) / (total_bytes as f64)).clamp(0.0, 1.0)
        };

        let stored_bytes = se.get("stored_bytes").cloned().unwrap_or(Item::Int(0));
        let quota_bytes = se.get("quota_bytes").cloned().unwrap_or(Item::Int(0));
        let evicted_streams = se.get("evicted_streams").cloned().unwrap_or(Item::Int(0));
        reports.push_back(
            assoc::Association::derive_iter([
                (fit!("type"), fit!("BackupHealth")),
                (fit!("provider_root"), provider_root.fit()),
                (fit!("manifest_stream_id"), manifest_cap.stream_id.clone().fit()),
                (fit!("progress"), Item::Float(progress)),
                (fit!("total_bytes"), Item::Int(total_bytes as i64)),
                (fit!("backed_up_bytes"), Item::Int(backed_up_bytes as i64)),
                (fit!("missing_bytes"), Item::Int(missing_bytes as i64)),
                (fit!("total_streams"), Item::Int(total_streams)),
                (fit!("synced_streams"), Item::Int(synced_streams)),
                (fit!("ahead_streams"), Item::Int(ahead_streams)),
                (fit!("total_chunks"), Item::Int(total_chunks as i64)),
                (fit!("backed_up_chunks"), Item::Int(backed_up_chunks as i64)),
                (fit!("missing_chunks"), Item::Int(missing_chunks as i64)),
                (fit!("stored_bytes"), stored_bytes),
                (fit!("quota_bytes"), quota_bytes),
                (fit!("evicted_streams"), evicted_streams),
                (fit!("updated_at_ms"), Item::Int(updated_at_ms)),
                (fit!("ahead"), ahead_list.fit()),
            ])
            .fit(),
        );
    }

    Ok(reports.fit())
}
