use crate::*;

use graph_store::{
    compute_pressure_adjusted_threshold, measure_db_bytes, GcOptions, GcReport, StorageSpaceStats,
    DEFAULT_SCHEMA_HALF_LIFE_SECS,
};
use kcats::types::container::pipe::materialize::{eval_swap_program, DEFAULT_SNIPPET_MAX_STEPS};

pub(crate) const GC_PREFS_KEY: &str = "subverse_gc_prefs_v1";
pub(crate) const DEFAULT_GC_THRESHOLD_INT: i64 = 7;
pub(crate) const DEFAULT_GC_INTERVAL_SECS: i64 = 300; // 5 minutes

/// Returns `true` when `item` carries an explicit positive `half_life` (`> 0` seconds)
/// and `sent_at_ms` is a wall-clock epoch-ms timestamp older than `threshold_half_lives * half_life`.
pub(crate) fn is_weave_item_expired_at(
    sent_at_ms: i64,
    item: &Item,
    threshold_half_lives: f64,
    now_ms: i64,
) -> bool {
    if sent_at_ms < 1_000_000_000_000 || now_ms < 1_000_000_000_000 {
        return false;
    }
    let Some(hl) = extract_weave_item_meta("", item).half_life_secs else {
        return false;
    };
    if hl <= 0 {
        return false;
    }
    let max_age_ms = (threshold_half_lives.max(0.0) * (hl as f64) * 1000.0) as i64;
    sent_at_ms.saturating_add(max_age_ms) <= now_ms
}

/// Prunes expired `half_life` records from all in-memory `WeaveInstance`s under `guard`,
/// safely stepping out of any expired focused trace scope and refreshing weave previews.
pub(crate) fn prune_expired_weave_records_locked(
    db_path: &Path,
    guard: &mut SessionInner,
    eff_threshold: f64,
    now_ms: i64,
) -> Vec<String> {
    let mut touched = Vec::new();
    for (wid, w) in guard.weaves.iter_mut() {
        let before = w.items.len();
        if before == 0 {
            continue;
        }
        let mut expired_keys: Vec<String> = Vec::new();
        w.items.retain(|rec| {
            let expired = is_weave_item_expired_at(rec.sent_at, &rec.item, eff_threshold, now_ms);
            if expired {
                let m = extract_weave_item_meta(&rec.id, &rec.item);
                expired_keys.push(rec.id.clone());
                if m.canonical_id != rec.id {
                    expired_keys.push(m.canonical_id);
                }
                if let Some(rk) = m.replace_id {
                    expired_keys.push(rk);
                }
            }
            !expired
        });
        if w.items.len() != before {
            for k in expired_keys {
                w.snippet_bases.remove(&k);
                w.snippet_logs.remove(&k);
            }
            if w.focus_id.is_some() {
                let (resolved, _, popped) =
                    resolve_outbound_focus_scope(&w.items, w.focus_id.as_deref());
                if popped {
                    w.focus_id = resolved;
                }
            }
            sync_weave_intro_note(w);
            refresh_weave_preview(db_path, w, None);
            touched.push(wid.clone());
        }
    }
    touched
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedGcPrefs {
    threshold_f64: f64,
    threshold_is_int: bool,
    interval_secs: i64,
    space_pct: Option<f64>,
    #[serde(default)]
    space_pct_is_int: bool,
}

pub(crate) struct GcController {
    pub(crate) threshold_item: Item,
    pub(crate) interval_secs: i64,
    pub(crate) space_pct_item: Item,
    pub(crate) space_pct: Option<f64>,
    pub(crate) last_stats: Option<Item>,
    pub(crate) wake_tx: tokio::sync::watch::Sender<u64>,
    pub(crate) swap_lock: Arc<tokio::sync::Mutex<()>>,
}

impl GcController {
    pub(crate) fn from_host(host: &Arc<dyn PlatformHost>) -> Self {
        let (wake_tx, _wake_rx) = tokio::sync::watch::channel(0u64);
        let mut threshold_item = Item::Int(DEFAULT_GC_THRESHOLD_INT);
        let mut interval_secs = DEFAULT_GC_INTERVAL_SECS;
        let mut space_pct_item = List::new().fit();
        let mut space_pct = None;

        if let Some(raw) = host.secure_get(GC_PREFS_KEY.to_string()) {
            if let Ok(p) = serde_json::from_slice::<PersistedGcPrefs>(&raw) {
                if p.threshold_f64.is_finite() && p.threshold_f64 > 0.0 {
                    threshold_item = if p.threshold_is_int {
                        Item::Int(p.threshold_f64 as i64)
                    } else {
                        p.threshold_f64.fit()
                    };
                }
                if p.interval_secs >= 0 {
                    interval_secs = p.interval_secs;
                }
                if let Some(pct) = p.space_pct {
                    if pct.is_finite() && pct > 0.0 && pct <= 95.0 {
                        space_pct = Some(pct);
                        space_pct_item = if p.space_pct_is_int {
                            Item::Int(pct as i64)
                        } else {
                            pct.fit()
                        };
                    }
                }
            }
        }

        Self {
            threshold_item,
            interval_secs,
            space_pct_item,
            space_pct,
            last_stats: None,
            wake_tx,
            swap_lock: Arc::new(tokio::sync::Mutex::new(())),
        }
    }

    pub(crate) fn base_threshold_f64(&self) -> f64 {
        mapper::item_as_f64(&self.threshold_item)
            .filter(|v| v.is_finite() && *v > 0.0)
            .unwrap_or(DEFAULT_GC_THRESHOLD_INT as f64)
    }

    pub(crate) fn to_prefs_bytes(&self) -> Option<Vec<u8>> {
        let (threshold_f64, threshold_is_int) = match &self.threshold_item {
            Item::Int(n) => (*n as f64, true),
            Item::Float(f) => (*f, false),
            _ => (DEFAULT_GC_THRESHOLD_INT as f64, true),
        };
        let space_pct_is_int = matches!(&self.space_pct_item, Item::Int(_));
        let prefs = PersistedGcPrefs {
            threshold_f64,
            threshold_is_int,
            interval_secs: self.interval_secs,
            space_pct: self.space_pct,
            space_pct_is_int,
        };
        serde_json::to_vec(&prefs).ok()
    }

    pub(crate) fn notify_wake(&self) {
        let next = self.wake_tx.borrow().wrapping_add(1);
        let _ = self.wake_tx.send(next);
    }
}

/// Queries `(available_free_bytes, total_filesystem_bytes)` on the volume containing `db_path`.
#[cfg(unix)]
pub(crate) fn query_filesystem_space(db_path: &Path) -> (Option<u64>, Option<u64>) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let dir = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(c_path) = CString::new(dir.as_os_str().as_bytes()) else {
        return (None, None);
    };
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    let rc = unsafe { libc::statvfs(c_path.as_ptr(), &mut stat) };
    if rc != 0 {
        return (None, None);
    }
    let block_size = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    let free = (stat.f_bavail as u64).checked_mul(block_size);
    let total = (stat.f_blocks as u64).checked_mul(block_size);
    (free, total)
}

#[cfg(not(unix))]
pub(crate) fn query_filesystem_space(db_path: &Path) -> (Option<u64>, Option<u64>) {
    let dir = db_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let Ok(out) = std::process::Command::new("df")
        .args(["-B1", "--output=avail,size"])
        .arg(dir)
        .output()
    else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in stdout.lines().skip(1) {
        let mut parts = line.split_whitespace();
        let avail = parts.next().and_then(|s| s.parse::<u64>().ok());
        let total = parts.next().and_then(|s| s.parse::<u64>().ok());
        if avail.is_some() || total.is_some() {
            return (avail, total);
        }
    }
    (None, None)
}

pub(crate) fn measure_node_storage_space(db_path: &Path, blob_dir: Option<&Path>) -> StorageSpaceStats {
    let db_bytes = measure_db_bytes(db_path, blob_dir);
    let (free_disk_bytes, total_disk_bytes) = query_filesystem_space(db_path);
    StorageSpaceStats {
        db_bytes,
        free_disk_bytes,
        total_disk_bytes,
    }
}

fn collect_protected_vault_stream_ids(node: &SubverseNode) -> HashSet<String> {
    let mut protected = HashSet::new();
    let keys = node.keys_snapshot();
    if !keys.vault_cap.stream_id.is_empty() {
        protected.insert(keys.vault_cap.stream_id.clone());
    }
    for slot in &keys.base_known_device_slots {
        let sid = keys.derive_vault_read_cap_for_slot(slot).stream_id;
        if !sid.is_empty() {
            protected.insert(sid);
        }
    }
    let g = node.inner.lock().unwrap();
    for pk in g.personas_keys.values() {
        if !pk.vault_cap.stream_id.is_empty() {
            protected.insert(pk.vault_cap.stream_id.clone());
        }
    }
    for (sid, &cnt) in &g.dynamic_stream_refs {
        if cnt > 0 && !sid.is_empty() {
            protected.insert(sid.clone());
        }
    }
    protected
}

fn gc_report_to_item(
    report: &GcReport,
    threshold_item: &Item,
    space_pct_item: &Item,
    space: &StorageSpaceStats,
    ran_at_ms: i64,
) -> Item {
    let details_pairs: Vec<(assoc::KeyItem, Item)> = report
        .details
        .iter()
        .map(|(ty, st)| {
            let v = assoc::Association::derive_iter([
                (fit!("half_life"), Item::Int(st.half_life)),
                (fit!("nodes_expired"), Item::Int(st.nodes_expired as i64)),
                (
                    fit!("view_nodes_deleted"),
                    Item::Int(st.view_nodes_deleted as i64),
                ),
            ])
            .fit();
            (key_item_from_str(ty), v)
        })
        .collect();
    let details_assoc = assoc::Association::derive_iter(details_pairs).fit();

    let free_item = space
        .free_disk_bytes
        .map(|v| Item::Int(v.min(i64::MAX as u64) as i64))
        .unwrap_or_else(|| List::new().fit());
    let total_item = space
        .total_disk_bytes
        .map(|v| Item::Int(v.min(i64::MAX as u64) as i64))
        .unwrap_or_else(|| List::new().fit());

    assoc::Association::derive_iter([
        (fit!("type"), fit!("GcStats")),
        (fit!("ran_at_ms"), Item::Int(ran_at_ms)),
        (fit!("dry_run"), report.dry_run.fit()),
        (fit!("threshold"), threshold_item.clone()),
        (
            fit!("effective_threshold"),
            report.threshold_half_lives.fit(),
        ),
        (fit!("space_pct"), space_pct_item.clone()),
        (
            fit!("nodes_expired"),
            Item::Int(report.total_nodes_expired as i64),
        ),
        (
            fit!("edges_expired"),
            Item::Int(report.total_edges_expired as i64),
        ),
        (
            fit!("stream_nodes_superseded"),
            Item::Int(report.stream_nodes_superseded as i64),
        ),
        (
            fit!("stream_edges_superseded"),
            Item::Int(report.stream_edges_superseded as i64),
        ),
        (
            fit!("view_nodes_deleted"),
            Item::Int(report.view_nodes_deleted as i64),
        ),
        (
            fit!("view_edges_deleted"),
            Item::Int(report.view_edges_deleted as i64),
        ),
        (
            fit!("view_history_purged"),
            Item::Int(report.view_history_purged as i64),
        ),
        (
            fit!("replica_streams_evicted"),
            Item::Int(report.replica_streams_evicted as i64),
        ),
        (
            fit!("blobs_deleted"),
            Item::Int(report.blobs_deleted as i64),
        ),
        (
            fit!("blob_bytes_reclaimed"),
            Item::Int(report.blob_bytes_reclaimed.min(i64::MAX as u64) as i64),
        ),
        (
            fit!("db_bytes"),
            Item::Int(space.db_bytes.min(i64::MAX as u64) as i64),
        ),
        (fit!("free_disk_bytes"), free_item),
        (fit!("total_disk_bytes"), total_item),
        (fit!("details"), details_assoc),
    ])
    .fit()
}

#[derive(Debug, Clone, Default)]
pub(crate) struct GcNowOverrides {
    pub(crate) dry_run: bool,
    pub(crate) now_secs: Option<i64>,
    pub(crate) node_types: Option<Vec<String>>,
}

/// Runs half-life mark-and-sweep GC against `node.db_path`, honoring configured base `threshold`
/// and optional `space_pct` disk-pressure threshold scaling.
pub(crate) async fn run_node_gc_async(
    node: &Arc<SubverseNode>,
    overrides: GcNowOverrides,
) -> Result<Item, String> {
    let protected_stream_ids = collect_protected_vault_stream_ids(node);
    let (base_threshold, threshold_item, space_pct, space_pct_item) = {
        let g = node.inner.lock().unwrap();
        (
            g.gc_state.base_threshold_f64(),
            g.gc_state.threshold_item.clone(),
            g.gc_state.space_pct,
            g.gc_state.space_pct_item.clone(),
        )
    };

    let db_path = node.db_path.clone();
    let (report, space_after) = tokio::task::spawn_blocking(move || -> Result<(GcReport, StorageSpaceStats), String> {
        let shared = kcats_db::open_shared_store(&db_path).map_err(|e| format!("{e:?}"))?;
        let mut store = kcats_db::lock_shared_store(&shared);
        let blob_dir = store.blob_dir().to_path_buf();
        let space_before = measure_node_storage_space(&db_path, Some(&blob_dir));
        let eff_threshold =
            compute_pressure_adjusted_threshold(base_threshold, space_pct, &space_before);

        let opts = GcOptions {
            threshold_half_lives: eff_threshold,
            default_half_life_secs: DEFAULT_SCHEMA_HALF_LIFE_SECS,
            dry_run: overrides.dry_run,
            now_secs: overrides.now_secs,
            node_types: overrides.node_types,
            protected_stream_ids,
        };
        let rep = store
            .cleanup_expired_data(&opts)
            .map_err(|e| format!("GC cleanup failed: {e}"))?;
        let space_after = measure_node_storage_space(&db_path, Some(&blob_dir));
        Ok((rep, space_after))
    })
    .await
    .map_err(|e| format!("GC worker join error: {e}"))??;

    let ran_at_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let stats_item = gc_report_to_item(
        &report,
        &threshold_item,
        &space_pct_item,
        &space_after,
        ran_at_ms,
    );

    let eval_now_ms = overrides
        .now_secs
        .map(|s| s.saturating_mul(1000))
        .unwrap_or(ran_at_ms);
    let pruned_weaves = {
        let mut g = node.inner.lock().unwrap();
        g.gc_state.last_stats = Some(stats_item.clone());
        if !overrides.dry_run {
            prune_expired_weave_records_locked(
                &node.db_path,
                &mut g,
                report.threshold_half_lives,
                eval_now_ms,
            )
        } else {
            Vec::new()
        }
    };
    if !overrides.dry_run
        && (report.replica_streams_evicted > 0 || report.blobs_deleted > 0)
    {
        node.map_tiles.clear_tile_cache();
    }
    if !overrides.dry_run
        && (report.total_nodes_expired > 0
            || report.total_edges_expired > 0
            || report.replica_streams_evicted > 0
            || !pruned_weaves.is_empty())
    {
        node.weave_seq_tx.send_modify(|s| *s = s.wrapping_add(1));
        for wid in pruned_weaves {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
    }
    Ok(stats_item)
}

pub(crate) fn is_kcats_falsy(item: &Item) -> bool {
    match item {
        Item::List(l) => l.is_empty(),
        Item::String(s) => s.is_empty(),
        _ => false,
    }
}

pub(crate) async fn handle_gc_now(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    if is_kcats_falsy(&arg) {
        return Ok(List::new().fit());
    }
    let mut overrides = GcNowOverrides::default();
    if let Some(entries) = extract_assoc_entries(&arg) {
        if entries
            .get("dry_run")
            .or_else(|| entries.get("dry-run"))
            .is_some_and(|v| !is_kcats_falsy(v))
        {
            overrides.dry_run = true;
        }
        if let Some(ts) = entries
            .get("now_secs")
            .or_else(|| entries.get("now"))
            .and_then(mapper::item_as_i64)
        {
            overrides.now_secs = Some(ts);
        }
        if let Some(Item::List(types_list)) = entries
            .get("node_types")
            .or_else(|| entries.get("node-types"))
        {
            let mut tys = Vec::new();
            for it in types_list.iter() {
                if let Some(s) = item_as_str(it) {
                    if !s.is_empty() {
                        tys.push(s);
                    }
                }
            }
            if !tys.is_empty() {
                overrides.node_types = Some(tys);
            }
        }
    }
    run_node_gc_async(&node, overrides).await
}

pub(crate) async fn handle_gc_threshold_swap(
    node: Arc<SubverseNode>,
    prog: Item,
) -> Result<Item, String> {
    if matches!(&prog, Item::List(l) if l.is_empty()) {
        let g = node.inner.lock().unwrap();
        return Ok(g.gc_state.threshold_item.clone());
    }
    let swap_lock = node.inner.lock().unwrap().gc_state.swap_lock.clone();
    let _guard = swap_lock.lock().await;

    let old_item = node.inner.lock().unwrap().gc_state.threshold_item.clone();
    let new_item = eval_swap_program(old_item.clone(), prog, DEFAULT_SNIPPET_MAX_STEPS)
        .await
        .map_err(|e| format!("gc/threshold swap failed: {e:?}"))?;

    let valid_num = match &new_item {
        Item::Int(n) if *n > 0 => Some(Item::Int(*n)),
        Item::Float(f) if f.is_finite() && *f > 0.0 => Some(new_item.clone()),
        _ => None,
    }
    .ok_or_else(|| {
        "gc/threshold swap program must leave a positive integer or float (> 0) on ToS.".to_string()
    })?;

    let prefs_bytes = {
        let mut g = node.inner.lock().unwrap();
        g.gc_state.threshold_item = valid_num;
        g.gc_state.to_prefs_bytes()
    };
    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(GC_PREFS_KEY.to_string(), bytes);
    }
    Ok(old_item)
}

pub(crate) async fn handle_gc_interval_swap(
    node: Arc<SubverseNode>,
    prog: Item,
) -> Result<Item, String> {
    if matches!(&prog, Item::List(l) if l.is_empty()) {
        let g = node.inner.lock().unwrap();
        return Ok(Item::Int(g.gc_state.interval_secs));
    }
    let swap_lock = node.inner.lock().unwrap().gc_state.swap_lock.clone();
    let _guard = swap_lock.lock().await;

    let old_secs = node.inner.lock().unwrap().gc_state.interval_secs;
    let old_item = Item::Int(old_secs);
    let new_item = eval_swap_program(old_item.clone(), prog, DEFAULT_SNIPPET_MAX_STEPS)
        .await
        .map_err(|e| format!("gc/interval swap failed: {e:?}"))?;

    let new_secs = match &new_item {
        Item::List(l) if l.is_empty() => 0,
        Item::Int(n) if *n >= 0 => *n,
        _ => {
            return Err(
                "gc/interval swap program must leave a non-negative integer seconds (0 or 🔳 pauses periodic runs) on ToS."
                    .to_string(),
            );
        }
    };

    let prefs_bytes = {
        let mut g = node.inner.lock().unwrap();
        g.gc_state.interval_secs = new_secs;
        g.gc_state.notify_wake();
        g.gc_state.to_prefs_bytes()
    };
    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(GC_PREFS_KEY.to_string(), bytes);
    }
    Ok(old_item)
}

pub(crate) async fn handle_gc_space_pct_swap(
    node: Arc<SubverseNode>,
    prog: Item,
) -> Result<Item, String> {
    if matches!(&prog, Item::List(l) if l.is_empty()) {
        let g = node.inner.lock().unwrap();
        return Ok(g.gc_state.space_pct_item.clone());
    }
    let swap_lock = node.inner.lock().unwrap().gc_state.swap_lock.clone();
    let _guard = swap_lock.lock().await;

    let old_item = node.inner.lock().unwrap().gc_state.space_pct_item.clone();
    let new_item = eval_swap_program(old_item.clone(), prog, DEFAULT_SNIPPET_MAX_STEPS)
        .await
        .map_err(|e| format!("gc/space-pct swap failed: {e:?}"))?;

    let (next_pct, next_item) = match &new_item {
        Item::List(l) if l.is_empty() => (None, List::new().fit()),
        Item::Int(n) if *n > 0 && *n <= 95 => (Some(*n as f64), Item::Int(*n)),
        Item::Float(f) if f.is_finite() && *f > 0.0 && *f <= 95.0 => {
            (Some(*f), new_item.clone())
        }
        _ => {
            return Err(
                "gc/space-pct swap program must leave 🔳 (constant mode) or a percentage in (0, 95] on ToS."
                    .to_string(),
            );
        }
    };

    let prefs_bytes = {
        let mut g = node.inner.lock().unwrap();
        g.gc_state.space_pct = next_pct;
        g.gc_state.space_pct_item = next_item;
        g.gc_state.to_prefs_bytes()
    };
    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(GC_PREFS_KEY.to_string(), bytes);
    }
    Ok(old_item)
}

/// Spawns the periodic background half-life garbage collection job for `node`.
/// Dynamically adapts when `node [gc interval] 🔍` is swapped (`0` pauses periodic ticks).
pub(crate) fn spawn_periodic_gc_worker(node: &Arc<SubverseNode>) {
    let watch_key = "__periodic_halflife_gc__".to_string();
    let mut wake_rx = {
        let g = node.inner.lock().unwrap();
        if g.watched_system_streams.contains_key(&watch_key) {
            return;
        }
        g.gc_state.wake_tx.subscribe()
    };
    let weak = Arc::downgrade(node);
    let join = TOKIO_RT.spawn(async move {
        loop {
            let Some(node_live) = weak.upgrade() else {
                return;
            };
            let interval_secs = node_live.inner.lock().unwrap().gc_state.interval_secs;
            drop(node_live);

            if interval_secs <= 0 {
                if wake_rx.changed().await.is_err() {
                    return;
                }
                continue;
            }

            let wait_dur = Duration::from_secs(interval_secs as u64);
            let fired = tokio::select! {
                _ = tokio::time::sleep(wait_dur) => true,
                res = wake_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    false
                }
            };
            if !fired {
                continue;
            }
            let Some(node_run) = weak.upgrade() else {
                return;
            };
            let _ = run_node_gc_async(&node_run, GcNowOverrides::default()).await;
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
