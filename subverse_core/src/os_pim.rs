//! Lazy OS PIM & Location (`Contacts`, `Calendar`, `Location`) watch hub, timed live-location
//! stream publisher, and local `view:` sink pipe actor.
//!
//! `OsPimHub` holds per-domain (`Contacts`, `Calendar`, `Location`) topics that stay completely
//! inert until the first subscriber reads `node [os contacts]` / `node [os calendar]` /
//! `node [os location]`, calls `share-location`, or enables a starter weave. First subscription
//! invokes `PlatformHost::ensure_os_domain_started(domain)` so OS permission prompts happen on
//! first demand with zero startup prompts. When all location watch pipes drop or expire, the hub
//! invokes `PlatformHost::stop_os_domain(OsDataDomain::Location)` after a short grace window so
//! mobile GPS hardware shuts down automatically.

use crate::ical::{
    native_calendar_to_snapshot_assoc, resolve_native_calendar_event_from_item_and_db,
};
use crate::mapper::{
    extract_assoc_entries, item_as_bool, item_as_f64, item_as_i64, item_as_str,
};
use crate::node_actor::{open_new_stream_with_meta, resolve_persona_keys_from_entries};
use crate::ui_model::{
    ActiveLocationShareInfo, NativeCalendarEventRecord, NativeCalendarRecord, NativeContactRecord,
    NativeLocationRecord, OsDataDomain, OsDomainSyncSummary, OsPermissionStatus,
};
use crate::vcard::{native_contacts_to_snapshot_assoc, resolve_native_contact_from_item_and_db};
use crate::{
    grant_stream_to_persona, key_item_from_str, now_epoch_ms, PlatformHost, SubverseNode, TOKIO_RT,
};
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::pipe::materialize::flatten_typed_item;
use kcats::types::container::pipe::p2p as kcats_p2p;
use kcats::types::container::List;
use kcats::types::Item;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::task::AbortHandle;

pub(crate) const VIEW_OS_CONTACTS: &str = "view:os_contacts";
pub(crate) const VIEW_OS_CALENDAR: &str = "view:os_calendar";
const MAX_OS_ENTITY_NODES: usize = 2048;
const LOCATION_WARM_FIX_MAX_AGE_MS: i64 = 60_000;
const LOCATION_STOP_GRACE_MS: u64 = 2_000;
const DEFAULT_LIVE_SHARE_MIN_INTERVAL_MS: u64 = 3_000;
const DEFAULT_LIVE_SHARE_MIN_DISTANCE_M: f64 = 5.0;

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

#[derive(Default)]
struct DomainTopicState {
    current_snapshot: Option<Item>,
    entity_count: u32,
    last_synced_ms: Option<i64>,
    subscribers: Vec<flume::Sender<Item>>,
}

struct DomainSlot {
    started: AtomicBool,
    init_lock: tokio::sync::Mutex<()>,
    state: Mutex<DomainTopicState>,
}

impl DomainSlot {
    fn new() -> Self {
        Self {
            started: AtomicBool::new(false),
            init_lock: tokio::sync::Mutex::new(()),
            state: Mutex::new(DomainTopicState::default()),
        }
    }
}

#[derive(Clone, Debug)]
struct StampedLocationFix {
    record: NativeLocationRecord,
    assoc_item: Item,
    synced_at_ms: i64,
}

#[derive(Default)]
struct LocationTopicState {
    current_fix: Option<StampedLocationFix>,
    fix_count: u32,
    last_synced_ms: Option<i64>,
    subscribers: Vec<flume::Sender<StampedLocationFix>>,
}

struct LocationSlot {
    started: AtomicBool,
    init_lock: tokio::sync::Mutex<()>,
    active_subscribers: AtomicUsize,
    stop_generation: AtomicU64,
    state: Mutex<LocationTopicState>,
}

impl LocationSlot {
    fn new() -> Self {
        Self {
            started: AtomicBool::new(false),
            init_lock: tokio::sync::Mutex::new(()),
            active_subscribers: AtomicUsize::new(0),
            stop_generation: AtomicU64::new(0),
            state: Mutex::new(LocationTopicState::default()),
        }
    }
}

struct ActiveLocationShareEntry {
    info: ActiveLocationShareInfo,
    stop_tx: tokio::sync::watch::Sender<bool>,
    abort_handle: AbortHandle,
}

#[derive(Clone, Debug)]
pub(crate) struct LocationWatchOptions {
    pub until_ms: Option<i64>,
    pub duration_ms: Option<u64>,
    pub min_interval_ms: u64,
    pub min_distance_m: f64,
    pub buffer_cap: usize,
}

impl Default for LocationWatchOptions {
    fn default() -> Self {
        Self {
            until_ms: None,
            duration_ms: None,
            min_interval_ms: 0,
            min_distance_m: 0.0,
            buffer_cap: 1,
        }
    }
}

pub(crate) struct OsPimHub {
    contacts: DomainSlot,
    calendar: DomainSlot,
    location: LocationSlot,
    active_shares: Mutex<BTreeMap<String, ActiveLocationShareEntry>>,
}

struct LocationSubscriberGuard {
    node_weak: std::sync::Weak<SubverseNode>,
}

impl Drop for LocationSubscriberGuard {
    fn drop(&mut self) {
        let Some(node) = self.node_weak.upgrade() else {
            return;
        };
        let prev = node
            .os_pim_hub
            .location
            .active_subscribers
            .fetch_sub(1, Ordering::AcqRel);
        if prev <= 1 {
            let gen = node
                .os_pim_hub
                .location
                .stop_generation
                .fetch_add(1, Ordering::AcqRel)
                .wrapping_add(1);
            let weak = self.node_weak.clone();
            TOKIO_RT.spawn(async move {
                tokio::time::sleep(Duration::from_millis(LOCATION_STOP_GRACE_MS)).await;
                let Some(node_live) = weak.upgrade() else {
                    return;
                };
                let loc_slot = &node_live.os_pim_hub.location;
                if loc_slot.active_subscribers.load(Ordering::Acquire) == 0
                    && loc_slot.stop_generation.load(Ordering::Acquire) == gen
                {
                    let _guard = loc_slot.init_lock.lock().await;
                    if loc_slot.active_subscribers.load(Ordering::Acquire) == 0
                        && loc_slot.started.swap(false, Ordering::AcqRel)
                    {
                        let host = Arc::clone(&node_live.host);
                        let _ = tokio::task::spawn_blocking(move || {
                            host.stop_os_domain(OsDataDomain::Location);
                        })
                        .await;
                    }
                }
            });
        }
    }
}

impl OsPimHub {
    pub(crate) fn new() -> Self {
        Self {
            contacts: DomainSlot::new(),
            calendar: DomainSlot::new(),
            location: LocationSlot::new(),
            active_shares: Mutex::new(BTreeMap::new()),
        }
    }

    pub(crate) fn shutdown(&self, host: &Arc<dyn PlatformHost>) {
        let entries: Vec<ActiveLocationShareEntry> = {
            let mut g = self.active_shares.lock().unwrap();
            std::mem::take(&mut *g).into_values().collect()
        };
        for entry in entries {
            let _ = entry.stop_tx.send(true);
            entry.abort_handle.abort();
        }
        if self.location.started.swap(false, Ordering::AcqRel) {
            host.stop_os_domain(OsDataDomain::Location);
        }
    }

    fn pim_slot(&self, domain: OsDataDomain) -> Option<&DomainSlot> {
        match domain {
            OsDataDomain::Contacts => Some(&self.contacts),
            OsDataDomain::Calendar => Some(&self.calendar),
            OsDataDomain::Location => None,
        }
    }

    pub(crate) fn status_summary(
        &self,
        domain: OsDataDomain,
        permission: OsPermissionStatus,
    ) -> OsDomainSyncSummary {
        match domain {
            OsDataDomain::Contacts | OsDataDomain::Calendar => {
                let g = self.pim_slot(domain).unwrap().state.lock().unwrap();
                OsDomainSyncSummary {
                    domain,
                    permission,
                    entity_count: g.entity_count,
                    last_synced_ms: g.last_synced_ms,
                }
            }
            OsDataDomain::Location => {
                let g = self.location.state.lock().unwrap();
                OsDomainSyncSummary {
                    domain,
                    permission,
                    entity_count: g.fix_count,
                    last_synced_ms: g.last_synced_ms,
                }
            }
        }
    }

    pub(crate) fn active_location_shares(&self) -> Vec<ActiveLocationShareInfo> {
        let now_ms = now_epoch_ms();
        let g = self.active_shares.lock().unwrap();
        g.values()
            .filter(|e| e.info.expires_at_ms > now_ms)
            .map(|e| e.info.clone())
            .collect()
    }

    pub(crate) fn publish_contacts(
        &self,
        permission: OsPermissionStatus,
        contacts: Vec<NativeContactRecord>,
    ) -> OsDomainSyncSummary {
        let count = contacts.len() as u32;
        let snap = native_contacts_to_snapshot_assoc(&contacts);
        self.publish_snapshot(OsDataDomain::Contacts, permission, snap, count)
    }

    pub(crate) fn publish_calendar(
        &self,
        permission: OsPermissionStatus,
        calendars: Vec<NativeCalendarRecord>,
        events: Vec<NativeCalendarEventRecord>,
    ) -> OsDomainSyncSummary {
        let count = events.len() as u32;
        let snap = native_calendar_to_snapshot_assoc(&calendars, &events);
        self.publish_snapshot(OsDataDomain::Calendar, permission, snap, count)
    }

    pub(crate) fn publish_location(
        &self,
        permission: OsPermissionStatus,
        location: NativeLocationRecord,
    ) -> OsDomainSyncSummary {
        let now_ms = now_epoch_ms();
        if !location.lat.is_finite()
            || !location.lon.is_finite()
            || !(-90.0..=90.0).contains(&location.lat)
            || !(-180.0..=180.0).contains(&location.lon)
        {
            return self.status_summary(OsDataDomain::Location, permission);
        }
        self.location.started.store(true, Ordering::Release);
        let assoc_item = native_location_to_assoc(&location, None);
        let stamped = StampedLocationFix {
            record: location,
            assoc_item,
            synced_at_ms: now_ms,
        };
        let mut g = self.location.state.lock().unwrap();
        g.fix_count = g.fix_count.saturating_add(1);
        g.last_synced_ms = Some(now_ms);
        g.current_fix = Some(stamped.clone());
        g.subscribers.retain(|tx| !tx.is_disconnected());
        for tx in &g.subscribers {
            let _ = tx.try_send(stamped.clone());
        }
        OsDomainSyncSummary {
            domain: OsDataDomain::Location,
            permission,
            entity_count: g.fix_count,
            last_synced_ms: g.last_synced_ms,
        }
    }

    fn publish_snapshot(
        &self,
        domain: OsDataDomain,
        permission: OsPermissionStatus,
        snap: Item,
        entity_count: u32,
    ) -> OsDomainSyncSummary {
        let slot = self
            .pim_slot(domain)
            .expect("publish_snapshot only valid for Contacts/Calendar");
        slot.started.store(true, Ordering::Release);
        let now_ms = now_epoch_ms();
        let mut g = slot.state.lock().unwrap();
        g.entity_count = entity_count;
        g.last_synced_ms = Some(now_ms);
        let changed = g.current_snapshot.as_ref() != Some(&snap);
        if changed {
            g.current_snapshot = Some(snap.clone());
            g.subscribers.retain(|tx| !tx.is_disconnected());
            for tx in &g.subscribers {
                let _ = tx.try_send(snap.clone());
            }
        }
        OsDomainSyncSummary {
            domain,
            permission,
            entity_count: g.entity_count,
            last_synced_ms: g.last_synced_ms,
        }
    }

    /// Subscribes `tx` to `domain`'s live snapshot feed, lazily invoking
    /// `host.ensure_os_domain_started(domain)` on the first subscription.
    ///
    /// Uses an internal latest-value coalescing task so both unbounded battery pipes and
    /// rendezvous `bounded(0)` `ask` pipes receive snapshots reliably without blocking the hub.
    pub(crate) fn subscribe_into_sender(
        node: Arc<SubverseNode>,
        domain: OsDataDomain,
        tx: flume::Sender<Item>,
    ) {
        if domain == OsDataDomain::Location {
            Self::subscribe_location_into_sender(node, Item::Nothing, tx);
            return;
        }
        TOKIO_RT.spawn(async move {
            let Some(slot) = node.os_pim_hub.pim_slot(domain) else {
                return;
            };
            let (hub_tx, hub_rx) = flume::unbounded::<Item>();
            let _init_guard = slot.init_lock.lock().await;

            // Register subscriber BEFORE invoking `ensure_os_domain_started` so synchronous host
            // implementations that call `sync_native_*` inline deliver the initial snapshot cleanly.
            let existing_snap = {
                let mut g = slot.state.lock().unwrap();
                g.subscribers.retain(|s| !s.is_disconnected());
                if !tx.is_disconnected() {
                    g.subscribers.push(hub_tx);
                }
                g.current_snapshot.clone()
            };

            let needs_start = {
                let already_started = slot.started.load(Ordering::Acquire);
                let has_snap = slot.state.lock().unwrap().current_snapshot.is_some();
                if !already_started {
                    true
                } else if !has_snap {
                    let perm = node.host.os_permission_status(domain);
                    !matches!(
                        perm,
                        OsPermissionStatus::Denied | OsPermissionStatus::Unsupported
                    )
                } else {
                    false
                }
            };

            if needs_start {
                let host = Arc::clone(&node.host);
                let started_ok =
                    tokio::task::spawn_blocking(move || host.ensure_os_domain_started(domain))
                        .await
                        .unwrap_or(false);
                if started_ok {
                    slot.started.store(true, Ordering::Release);
                }
            }
            drop(_init_guard);

            // Coalescing delivery loop into `tx` (supports `bounded(0)` `ask` pipes cleanly).
            let mut pending = existing_snap;
            if pending.is_none() {
                while let Ok(newer) = hub_rx.try_recv() {
                    pending = Some(newer);
                }
            }
            loop {
                if tx.is_disconnected() {
                    break;
                }
                if let Some(item) = pending.take() {
                    let mut latest = item;
                    while let Ok(newer) = hub_rx.try_recv() {
                        latest = newer;
                    }
                    tokio::select! {
                        biased;
                        Ok(newer) = hub_rx.recv_async() => {
                            pending = Some(newer);
                        }
                        res = tx.send_async(latest) => {
                            if res.is_err() {
                                break;
                            }
                        }
                    }
                } else {
                    tokio::select! {
                        msg = hub_rx.recv_async() => {
                            match msg {
                                Ok(next) => pending = Some(next),
                                Err(_) => break,
                            }
                        }
                        _ = tokio::time::sleep(Duration::from_secs(1)) => {
                            if tx.is_disconnected() {
                                break;
                            }
                        }
                    }
                }
            }
        });
    }

    /// Subscribes a per-client coalescing location watch pipe (`tx`), lazily prompting for
    /// OS location permission on first subscriber (`0 -> 1`), coalescing rapid fixes so slow
    /// consumers never build up a backlog, closing `tx` (`[]` / `🔳` EOF) automatically at
    /// expiration, and stopping OS GPS updates when active subscribers return to `0`.
    pub(crate) fn subscribe_location_into_sender(
        node: Arc<SubverseNode>,
        arg: Item,
        tx: flume::Sender<Item>,
    ) {
        let opts = parse_location_watch_options(&arg);
        let now_ms = now_epoch_ms();
        if opts.duration_ms == Some(0) {
            drop(tx);
            return;
        }
        if let Some(until_ms) = opts.until_ms {
            if until_ms <= now_ms {
                // Already expired: dropping `tx` immediately signals `[]` (`🔳`) EOF to taker.
                drop(tx);
                return;
            }
        }

        node.os_pim_hub
            .location
            .active_subscribers
            .fetch_add(1, Ordering::AcqRel);
        node.os_pim_hub
            .location
            .stop_generation
            .fetch_add(1, Ordering::AcqRel);
        let sub_guard = LocationSubscriberGuard {
            node_weak: Arc::downgrade(&node),
        };

        TOKIO_RT.spawn(async move {
            let _sub_guard = sub_guard;
            let (hub_tx, hub_rx) = flume::unbounded::<StampedLocationFix>();

            let (warm_fix, started_ok) = {
                let loc_slot = &node.os_pim_hub.location;
                let _init_guard = loc_slot.init_lock.lock().await;

                let warm = {
                    let mut g = loc_slot.state.lock().unwrap();
                    g.subscribers.retain(|s| !s.is_disconnected());
                    if !tx.is_disconnected() {
                        g.subscribers.push(hub_tx);
                    }
                    let cur_ms = now_epoch_ms();
                    g.current_fix.clone().filter(|f| {
                        cur_ms.saturating_sub(f.synced_at_ms) <= LOCATION_WARM_FIX_MAX_AGE_MS
                    })
                };

                let already_started = loc_slot.started.load(Ordering::Acquire);
                let mut ok = already_started;
                if !already_started {
                    let perm = node.host.os_permission_status(OsDataDomain::Location);
                    if !matches!(perm, OsPermissionStatus::Unsupported) {
                        let host = Arc::clone(&node.host);
                        ok = tokio::task::spawn_blocking(move || {
                            host.ensure_os_domain_started(OsDataDomain::Location)
                        })
                        .await
                        .unwrap_or(false);
                        if ok {
                            loc_slot.started.store(true, Ordering::Release);
                        }
                    }
                }
                (warm, ok)
            };

            if !started_ok && warm_fix.is_none() {
                // Permission denied, unsupported, or OS location provider failed to start:
                // close pipe (`[]` / `🔳`) immediately instead of hanging forever.
                drop(tx);
                return;
            }

            // Compute deadline AFTER any blocking permission prompt so user prompt review time
            // does not consume a relative `duration_ms` window.
            let post_init_ms = now_epoch_ms();
            let deadline_opt = if let Some(until_ms) = opts.until_ms {
                if until_ms <= post_init_ms {
                    drop(tx);
                    return;
                }
                Some(
                    tokio::time::Instant::now()
                        + Duration::from_millis((until_ms - post_init_ms).max(1) as u64),
                )
            } else {
                opts.duration_ms.map(|dur_ms| {
                    tokio::time::Instant::now() + Duration::from_millis(dur_ms.max(1))
                })
            };

            let mut last_delivered: Option<NativeLocationRecord> = None;
            let mut last_delivered_ms: Option<i64> = None;
            let mut queue: VecDeque<StampedLocationFix> = VecDeque::with_capacity(opts.buffer_cap);

            if let Some(w) = warm_fix {
                queue.push_back(w);
            }
            while let Ok(newer) = hub_rx.try_recv() {
                enqueue_location_fix(
                    &mut queue,
                    newer,
                    &opts,
                    last_delivered.as_ref(),
                    last_delivered_ms,
                );
            }

            loop {
                if tx.is_disconnected() {
                    break;
                }
                if let Some(dl) = deadline_opt {
                    if tokio::time::Instant::now() >= dl {
                        break;
                    }
                }

                if let Some(front) = queue.pop_front() {
                    let send_item = front.assoc_item.clone();
                    let send_rec = front.record.clone();
                    tokio::select! {
                        biased;
                        _ = async {
                            match deadline_opt {
                                Some(dl) => tokio::time::sleep_until(dl).await,
                                None => std::future::pending::<()>().await,
                            }
                        } => {
                            break;
                        }
                        Ok(newer) = hub_rx.recv_async(), if opts.buffer_cap == 1 => {
                            // Latest-value coalescing: replace unconsumed pending fix in-place
                            // if the newer fix qualifies against `last_delivered`!
                            queue.push_front(front);
                            enqueue_location_fix(
                                &mut queue,
                                newer,
                                &opts,
                                last_delivered.as_ref(),
                                last_delivered_ms,
                            );
                        }
                        res = tx.send_async(send_item) => {
                            if res.is_err() {
                                break;
                            }
                            last_delivered_ms = Some(now_epoch_ms());
                            last_delivered = Some(send_rec);
                        }
                    }
                } else {
                    tokio::select! {
                        biased;
                        _ = async {
                            match deadline_opt {
                                Some(dl) => tokio::time::sleep_until(dl).await,
                                None => std::future::pending::<()>().await,
                            }
                        } => {
                            break;
                        }
                        msg = hub_rx.recv_async() => {
                            match msg {
                                Ok(newer) => {
                                    enqueue_location_fix(
                                        &mut queue,
                                        newer,
                                        &opts,
                                        last_delivered.as_ref(),
                                        last_delivered_ms,
                                    );
                                }
                                Err(_) => break,
                            }
                        }
                        _ = tokio::time::sleep(Duration::from_millis(500)) => {
                            if tx.is_disconnected() {
                                break;
                            }
                        }
                    }
                }
            }
            // Dropping `tx` here closes the pipe cleanly so any taker receives `[]` (`🔳` EOF).
            drop(tx);
        });
    }

    /// Subscribes `tx` for `db_path`, deferring registration briefly if called during
    /// `SubverseNode::init_internal` boot hydration before `NODE_REGISTRY` contains the node.
    pub(crate) fn subscribe_into_sender_by_db_path(
        db_path: PathBuf,
        domain: OsDataDomain,
        tx: flume::Sender<Item>,
    ) {
        let key = crate::canonical_db_key(&db_path);
        if let Some(node_arc) = crate::NODE_REGISTRY
            .read()
            .unwrap()
            .get(&key)
            .and_then(std::sync::Weak::upgrade)
        {
            Self::subscribe_into_sender(node_arc, domain, tx);
            return;
        }
        TOKIO_RT.spawn(async move {
            for _ in 0..600 {
                if tx.is_disconnected() {
                    return;
                }
                if let Some(node_arc) = crate::NODE_REGISTRY
                    .read()
                    .unwrap()
                    .get(&key)
                    .and_then(std::sync::Weak::upgrade)
                {
                    Self::subscribe_into_sender(node_arc, domain, tx);
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        });
    }
}

fn location_changed_meaningfully(prev: &NativeLocationRecord, next: &NativeLocationRecord) -> bool {
    if (prev.lat - next.lat).abs() > 1e-7 || (prev.lon - next.lon).abs() > 1e-7 {
        return true;
    }
    let opt_diff = |a: Option<f64>, b: Option<f64>, eps: f64| -> bool {
        match (a, b) {
            (Some(x), Some(y)) => (x - y).abs() > eps,
            (None, None) => false,
            _ => true,
        }
    };
    opt_diff(prev.altitude_m, next.altitude_m, 0.5)
        || opt_diff(prev.accuracy_m, next.accuracy_m, 1.0)
        || opt_diff(prev.speed_mps, next.speed_mps, 0.2)
        || opt_diff(prev.heading_deg, next.heading_deg, 1.0)
        || prev.floor != next.floor
}

fn enqueue_location_fix(
    queue: &mut VecDeque<StampedLocationFix>,
    newer: StampedLocationFix,
    opts: &LocationWatchOptions,
    last_delivered: Option<&NativeLocationRecord>,
    last_delivered_ms: Option<i64>,
) {
    let reference_rec = if opts.buffer_cap > 1 {
        queue.back().map(|f| &f.record).or(last_delivered)
    } else {
        last_delivered
    };
    if let Some(prev) = reference_rec {
        if !location_changed_meaningfully(prev, &newer.record) {
            return;
        }
        if opts.min_distance_m > 0.0 {
            let dist = haversine_meters(prev.lat, prev.lon, newer.record.lat, newer.record.lon);
            let accuracy_jump = match (prev.accuracy_m, newer.record.accuracy_m) {
                (Some(old_acc), Some(new_acc)) => {
                    old_acc - new_acc >= 10.0 && new_acc <= old_acc * 0.75
                }
                _ => false,
            };
            if dist < opts.min_distance_m && !accuracy_jump {
                return;
            }
        }
    }
    if opts.min_interval_ms > 0 {
        let ref_ms = if opts.buffer_cap > 1 {
            queue.back().map(|f| f.synced_at_ms).or(last_delivered_ms)
        } else {
            last_delivered_ms
        };
        if let Some(prev_ms) = ref_ms {
            if newer.synced_at_ms.saturating_sub(prev_ms) < opts.min_interval_ms as i64 {
                return;
            }
        }
    }

    if opts.buffer_cap <= 1 {
        queue.clear();
        queue.push_back(newer);
    } else {
        if queue.len() >= opts.buffer_cap {
            queue.pop_front();
        }
        queue.push_back(newer);
    }
}

pub(crate) fn haversine_meters(lat1_deg: f64, lon1_deg: f64, lat2_deg: f64, lon2_deg: f64) -> f64 {
    const EARTH_RADIUS_M: f64 = 6_371_008.8;
    let dlat = (lat2_deg - lat1_deg).to_radians();
    let dlon = (lon2_deg - lon1_deg).to_radians();
    let lat1 = lat1_deg.to_radians();
    let lat2 = lat2_deg.to_radians();
    let a = (dlat * 0.5).sin().powi(2) + lat1.cos() * lat2.cos() * (dlon * 0.5).sin().powi(2);
    2.0 * EARTH_RADIUS_M * a.clamp(0.0, 1.0).sqrt().asin()
}

pub(crate) fn parse_human_duration_ms(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if matches!(s.as_str(), "snapshot" | "now" | "once" | "0") {
        return Some(0);
    }
    let (num_str, mult_ms): (&str, f64) = if let Some(v) = s.strip_suffix("ms") {
        (v, 1.0)
    } else if let Some(v) = s
        .strip_suffix("hours")
        .or_else(|| s.strip_suffix("hour"))
        .or_else(|| s.strip_suffix("hrs"))
        .or_else(|| s.strip_suffix("hr"))
        .or_else(|| s.strip_suffix('h'))
    {
        (v, 3_600_000.0)
    } else if let Some(v) = s
        .strip_suffix("minutes")
        .or_else(|| s.strip_suffix("minute"))
        .or_else(|| s.strip_suffix("mins"))
        .or_else(|| s.strip_suffix("min"))
        .or_else(|| s.strip_suffix('m'))
    {
        (v, 60_000.0)
    } else if let Some(v) = s
        .strip_suffix("seconds")
        .or_else(|| s.strip_suffix("second"))
        .or_else(|| s.strip_suffix("secs"))
        .or_else(|| s.strip_suffix("sec"))
        .or_else(|| s.strip_suffix('s'))
    {
        (v, 1_000.0)
    } else if let Some(v) = s
        .strip_suffix("days")
        .or_else(|| s.strip_suffix("day"))
        .or_else(|| s.strip_suffix('d'))
    {
        (v, 86_400_000.0)
    } else {
        (s.as_str(), 1.0)
    };
    let val = num_str.trim().parse::<f64>().ok()?;
    if !val.is_finite() || val < 0.0 {
        return None;
    }
    Some((val * mult_ms).round() as i64)
}

fn extract_until_ms_from_entries(entries: &BTreeMap<String, Item>, now_ms: i64) -> Option<i64> {
    if let Some(u) = entries
        .get("until_ms")
        .or_else(|| entries.get("until-ms"))
        .or_else(|| entries.get("expires_at_ms"))
        .or_else(|| entries.get("expires-at-ms"))
        .and_then(item_as_i64)
    {
        return Some(u);
    }
    if let Some(d_ms) = entries
        .get("duration_ms")
        .or_else(|| entries.get("duration-ms"))
        .and_then(item_as_i64)
    {
        return Some(now_ms.saturating_add(d_ms.max(0)));
    }
    if let Some(d_s) = entries
        .get("duration_secs")
        .or_else(|| entries.get("duration-secs"))
        .or_else(|| entries.get("seconds"))
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some(now_ms.saturating_add((d_s * 1_000.0).round() as i64));
    }
    if let Some(d_m) = entries
        .get("duration_mins")
        .or_else(|| entries.get("duration-mins"))
        .or_else(|| entries.get("minutes"))
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some(now_ms.saturating_add((d_m * 60_000.0).round() as i64));
    }
    if let Some(d_h) = entries
        .get("hours")
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some(now_ms.saturating_add((d_h * 3_600_000.0).round() as i64));
    }
    if let Some(dur_item) = entries.get("duration") {
        if let Some(ms) = item_as_i64(dur_item) {
            return Some(now_ms.saturating_add(ms.max(0)));
        }
        if let Some(s) = item_as_str(dur_item).and_then(|raw| parse_human_duration_ms(&raw)) {
            return Some(now_ms.saturating_add(s.max(0)));
        }
    }
    None
}

fn extract_relative_duration_ms_from_entries(entries: &BTreeMap<String, Item>) -> Option<u64> {
    if let Some(d_ms) = entries
        .get("duration_ms")
        .or_else(|| entries.get("duration-ms"))
        .and_then(item_as_i64)
    {
        return Some(d_ms.max(0) as u64);
    }
    if let Some(d_s) = entries
        .get("duration_secs")
        .or_else(|| entries.get("duration-secs"))
        .or_else(|| entries.get("seconds"))
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some((d_s * 1_000.0).round() as u64);
    }
    if let Some(d_m) = entries
        .get("duration_mins")
        .or_else(|| entries.get("duration-mins"))
        .or_else(|| entries.get("minutes"))
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some((d_m * 60_000.0).round() as u64);
    }
    if let Some(d_h) = entries
        .get("hours")
        .and_then(item_as_f64)
        .filter(|v| v.is_finite() && *v >= 0.0)
    {
        return Some((d_h * 3_600_000.0).round() as u64);
    }
    if let Some(dur_item) = entries.get("duration") {
        if let Some(ms) = item_as_i64(dur_item) {
            return Some(ms.max(0) as u64);
        }
        if let Some(s) = item_as_str(dur_item).and_then(|raw| parse_human_duration_ms(&raw)) {
            return Some(s.max(0) as u64);
        }
    }
    None
}

pub(crate) fn parse_location_watch_options(arg: &Item) -> LocationWatchOptions {
    let mut opts = LocationWatchOptions::default();
    if let Some(ms) = item_as_i64(arg) {
        if ms >= 0 {
            opts.duration_ms = Some(ms as u64);
        }
        return opts;
    }
    if let Some(raw_s) = item_as_str(arg) {
        if let Some(ms) = parse_human_duration_ms(&raw_s) {
            opts.duration_ms = Some(ms.max(0) as u64);
        }
        return opts;
    }
    let Some(entries) = extract_assoc_entries(arg) else {
        return opts;
    };
    if let Some(u) = entries
        .get("until_ms")
        .or_else(|| entries.get("until-ms"))
        .or_else(|| entries.get("expires_at_ms"))
        .or_else(|| entries.get("expires-at-ms"))
        .and_then(item_as_i64)
    {
        opts.until_ms = Some(u);
    } else {
        opts.duration_ms = extract_relative_duration_ms_from_entries(&entries);
    }
    if let Some(iv) = entries
        .get("min_interval_ms")
        .or_else(|| entries.get("min-interval-ms"))
        .or_else(|| entries.get("interval_ms"))
        .or_else(|| entries.get("interval-ms"))
        .and_then(item_as_i64)
    {
        opts.min_interval_ms = iv.max(0) as u64;
    }
    if let Some(dist) = entries
        .get("min_distance_m")
        .or_else(|| entries.get("min-distance-m"))
        .or_else(|| entries.get("distance_m"))
        .and_then(item_as_f64)
        .filter(|d| d.is_finite() && *d >= 0.0)
    {
        opts.min_distance_m = dist;
    }
    if let Some(buf) = entries
        .get("buffer")
        .or_else(|| entries.get("buffer_cap"))
        .or_else(|| entries.get("buffer-cap"))
        .and_then(item_as_i64)
    {
        opts.buffer_cap = (buf.clamp(1, 256)) as usize;
    }
    opts
}

/// Converts a `NativeLocationRecord` into a normalized `[type Location]` `kcats` association,
/// keeping every platform-specific telemetry field under distinct keys so zero sensor data is lost.
pub(crate) fn native_location_to_assoc(
    loc: &NativeLocationRecord,
    id_override: Option<&str>,
) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = Vec::with_capacity(24);
    let mut used_keys: HashSet<String> = HashSet::new();

    fn insert_kv(
        used_keys: &mut HashSet<String>,
        pairs: &mut Vec<(assoc::KeyItem, Item)>,
        k: &str,
        v: Item,
    ) {
        used_keys.insert(k.to_string());
        pairs.push((key_item_from_str(k), v));
    }
    fn insert_opt_f64(
        used_keys: &mut HashSet<String>,
        pairs: &mut Vec<(assoc::KeyItem, Item)>,
        k: &str,
        opt: Option<f64>,
        non_negative_only: bool,
    ) {
        if let Some(v) = opt.filter(|f| f.is_finite() && (!non_negative_only || *f >= 0.0)) {
            used_keys.insert(k.to_string());
            pairs.push((key_item_from_str(k), v.fit()));
        }
    }

    insert_kv(&mut used_keys, &mut pairs, "type", fit!("Location"));
    if let Some(id) = id_override.filter(|s| !s.trim().is_empty()) {
        insert_kv(&mut used_keys, &mut pairs, "id", id.to_string().fit());
    }
    insert_kv(&mut used_keys, &mut pairs, "lat", loc.lat.fit());
    insert_kv(&mut used_keys, &mut pairs, "lon", loc.lon.fit());
    let ts_ms = if loc.timestamp_ms > 0 {
        loc.timestamp_ms
    } else {
        now_epoch_ms()
    };
    insert_kv(&mut used_keys, &mut pairs, "timestamp_ms", Item::Int(ts_ms));

    insert_opt_f64(&mut used_keys, &mut pairs, "accuracy_m", loc.accuracy_m, true);
    insert_opt_f64(&mut used_keys, &mut pairs, "altitude_m", loc.altitude_m, false);
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "vertical_accuracy_m",
        loc.vertical_accuracy_m,
        true,
    );
    insert_opt_f64(&mut used_keys, &mut pairs, "speed_mps", loc.speed_mps, true);
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "speed_accuracy_mps",
        loc.speed_accuracy_mps,
        true,
    );
    insert_opt_f64(&mut used_keys, &mut pairs, "heading_deg", loc.heading_deg, true);
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "heading_accuracy_deg",
        loc.heading_accuracy_deg,
        true,
    );

    if let Some(fl) = loc.floor {
        insert_kv(&mut used_keys, &mut pairs, "floor", Item::Int(fl as i64));
    }
    if let Some(prov) = loc.provider.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        insert_kv(&mut used_keys, &mut pairs, "provider", prov.to_string().fit());
    }
    if let Some(mock) = loc.is_mock {
        insert_kv(&mut used_keys, &mut pairs, "is_mock?", mock.fit());
    }

    // Android extended GNSS / monotonic clock fields
    insert_opt_f64(&mut used_keys, &mut pairs, "msl_altitude_m", loc.msl_altitude_m, false);
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "msl_altitude_accuracy_m",
        loc.msl_altitude_accuracy_m,
        true,
    );
    if let Some(ert) = loc.elapsed_realtime_ns.filter(|&n| n >= 0) {
        insert_kv(&mut used_keys, &mut pairs, "elapsed_realtime_ns", Item::Int(ert));
    }
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "elapsed_realtime_uncertainty_ns",
        loc.elapsed_realtime_uncertainty_ns,
        true,
    );
    if let Some(sats) = loc.satellites.filter(|&s| s >= 0) {
        insert_kv(&mut used_keys, &mut pairs, "satellites", Item::Int(sats as i64));
    }
    if let Some(net_ty) = loc
        .network_location_type
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        insert_kv(
            &mut used_keys,
            &mut pairs,
            "network_location_type",
            net_ty.to_string().fit(),
        );
    }

    // Apple CoreLocation extended fields
    insert_opt_f64(
        &mut used_keys,
        &mut pairs,
        "ellipsoidal_altitude_m",
        loc.ellipsoidal_altitude_m,
        false,
    );
    if let Some(acc) = loc.is_produced_by_accessory {
        insert_kv(&mut used_keys, &mut pairs, "is_produced_by_accessory?", acc.fit());
    }

    // Linux XDG Portal / GeoClue2 extended fields
    if let Some(desc) = loc
        .description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        insert_kv(&mut used_keys, &mut pairs, "description", desc.to_string().fit());
    }

    // Preserve any additional vendor/platform extra attributes without clobbering core fields.
    for extra in &loc.extras {
        let raw_k = extra.key.trim();
        if raw_k.is_empty() {
            continue;
        }
        let val_opt = if let Some(b) = extra.bool_val {
            Some(b.fit())
        } else if let Some(i) = extra.int_val {
            Some(Item::Int(i))
        } else if let Some(f) = extra.float_val.filter(|x| x.is_finite()) {
            Some(f.fit())
        } else {
            extra
                .string_val
                .as_ref()
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string().fit())
        };
        let Some(val) = val_opt else {
            continue;
        };
        let k_final = if used_keys.contains(raw_k) {
            format!("extra_{raw_k}")
        } else {
            raw_k.to_string()
        };
        used_keys.insert(k_final.clone());
        pairs.push((key_item_from_str(&k_final), val));
    }

    assoc::Association::derive_iter(pairs).fit()
}

fn enrich_location_item_for_stream(raw_fix: &Item, seq: u32, started_at_ms: i64) -> Item {
    let Some(mut entries) = extract_assoc_entries(raw_fix) else {
        return raw_fix.clone();
    };
    let ts_ms = entries
        .get("timestamp_ms")
        .and_then(item_as_i64)
        .unwrap_or_else(now_epoch_ms);
    entries.insert("type".to_string(), fit!("Location"));
    entries.insert("id".to_string(), format!("loc_{seq}_{ts_ms}").fit());
    entries.insert("seq".to_string(), Item::Int(seq as i64));
    entries.insert("part_of".to_string(), "stream_meta".to_string().fit());
    entries.insert("share_started_at_ms".to_string(), Item::Int(started_at_ms));
    assoc::Association::derive_iter(
        entries
            .into_iter()
            .map(|(k, v)| (key_item_from_str(&k), v)),
    )
    .fit()
}

fn build_location_stream_meta(
    title: &str,
    author_id: &str,
    author_name: &str,
    started_at_ms: i64,
    expires_at_ms: i64,
    ended_at_ms: Option<i64>,
    is_snapshot: bool,
) -> Item {
    let kind = if is_snapshot {
        "location_snapshot"
    } else {
        "live_location"
    };
    let status = if is_snapshot {
        "snapshot"
    } else if ended_at_ms.is_some() {
        "ended"
    } else {
        "live"
    };
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("StreamMeta")),
        (fit!("id"), "stream_meta".to_string().fit()),
        (fit!("kind"), kind.to_string().fit()),
        (fit!("title"), title.to_string().fit()),
        (fit!("author_id"), author_id.to_string().fit()),
        (fit!("author_name"), author_name.to_string().fit()),
        (fit!("started_at_ms"), Item::Int(started_at_ms)),
        (fit!("expires_at_ms"), Item::Int(expires_at_ms)),
        (fit!("status"), status.to_string().fit()),
    ];
    if let Some(end_ms) = ended_at_ms {
        pairs.push((fit!("ended_at_ms"), Item::Int(end_ms)));
    }
    assoc::Association::derive_iter(pairs).fit()
}

/// Starts a one-shot (`duration_ms == 0`) or timed live location sharing stream (`duration_ms > 0`).
///
/// - Lazily prompts for OS location permission on first fix.
/// - Creates an encrypted, signed, DHT-shared P2P stream seeded with `StreamMeta` + Fix #1 so any
///   friend receiving the stream renders an interactive `Map` centered on Fix #1 immediately.
/// - Streams subsequent fixes in the background until `expires_at_ms` (or `stop-location`), then
///   atomically seals `[status "ended"]` + `[]` (`Item::Nothing`) to close the stream and stops GPS.
pub(crate) async fn start_live_location_share_async(
    node: Arc<SubverseNode>,
    arg: Item,
) -> Result<(Item, ActiveLocationShareInfo), String> {
    let entries_opt = extract_assoc_entries(&arg);
    let keys = resolve_persona_keys_from_entries(&node, entries_opt.as_ref(), "os/share-location")?;
    if !keys.provisioned {
        return Err("Complete key setup before sharing location.".to_string());
    }
    {
        let n = node.clone();
        let root = keys.root_address.clone();
        tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
            .await
            .map_err(|e| format!("task join error: {e}"))??;
    }

    let now_ms = now_epoch_ms();
    let is_explicit_snapshot = matches!(&arg, Item::Nothing)
        || matches!(&arg, Item::List(l) if l.is_empty())
        || item_as_i64(&arg) == Some(0)
        || entries_opt
            .as_ref()
            .and_then(|e| e.get("snapshot?").or_else(|| e.get("snapshot")))
            .is_some_and(item_as_bool);

    let duration_ms: i64 = if is_explicit_snapshot {
        0
    } else if let Some(ms) = item_as_i64(&arg) {
        if ms < 0 {
            return Err("share-location duration must be >= 0.".to_string());
        }
        ms
    } else if let Some(s) = item_as_str(&arg) {
        parse_human_duration_ms(&s).ok_or_else(|| {
            format!(
                "Unrecognized share-location duration \"{s}\" (try \"15m\", \"1h\", \"8h\", \"30s\", or integer ms)."
            )
        })?
    } else if let Some(ref e) = entries_opt {
        if let Some(until) = extract_until_ms_from_entries(e, now_ms) {
            (until - now_ms).max(0)
        } else {
            // Default to 15 minutes when an options assoc omits explicit duration
            15 * 60_000
        }
    } else {
        return Err(
            "share-location expects a duration (ms integer, \"15m\"/\"1h\" string, 0/🔳 for snapshot, or options association)."
                .to_string(),
        );
    };

    let min_interval_ms = entries_opt
        .as_ref()
        .and_then(|e| {
            e.get("min_interval_ms")
                .or_else(|| e.get("min-interval-ms"))
                .or_else(|| e.get("interval_ms"))
                .and_then(item_as_i64)
        })
        .map(|n| n.max(0) as u64)
        .unwrap_or(DEFAULT_LIVE_SHARE_MIN_INTERVAL_MS);

    let min_distance_m = entries_opt
        .as_ref()
        .and_then(|e| {
            e.get("min_distance_m")
                .or_else(|| e.get("min-distance-m"))
                .or_else(|| e.get("distance_m"))
                .and_then(item_as_f64)
        })
        .filter(|d| d.is_finite() && *d >= 0.0)
        .unwrap_or(DEFAULT_LIVE_SHARE_MIN_DISTANCE_M);

    let (peer_assoc, author_name) = {
        let g = node.inner.lock().unwrap();
        let disp: String = if g.active_root_address == keys.root_address
            && !g.public_identity.display_name.trim().is_empty()
        {
            g.public_identity.display_name.trim().to_string()
        } else {
            g.persona_profiles
                .get(&keys.root_address)
                .map(|p| p.display_name.trim().to_string())
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    g.persona_records
                        .get(&keys.root_address)
                        .map(|r| r.label.trim().to_string())
                        .filter(|s| !s.is_empty())
                })
                .unwrap_or_else(|| "Peer".to_string())
        };
        (g.peer_assoc.clone(), disp)
    };

    // Subscribe to the OS location hub. Wait for Fix #1 before opening the stream so denied
    // permissions fail cleanly without creating empty dead streams.
    let is_snapshot = duration_ms == 0;
    let watch_arg = if is_snapshot {
        Item::Nothing
    } else {
        assoc::Association::derive_iter([
            (
                fit!("until_ms"),
                Item::Int(now_epoch_ms().saturating_add(duration_ms).saturating_add(45_000)),
            ),
            (fit!("min_interval_ms"), Item::Int(min_interval_ms as i64)),
            (fit!("min_distance_m"), min_distance_m.fit()),
        ])
        .fit()
    };
    let (loc_tx, loc_rx) = flume::bounded::<Item>(1);
    OsPimHub::subscribe_location_into_sender(node.clone(), watch_arg, loc_tx);

    let first_fix = match tokio::time::timeout(Duration::from_secs(45), loc_rx.recv_async()).await {
        Ok(Ok(item)) => item,
        Ok(Err(_)) => {
            return Err("Location permission was denied or location services are unavailable.".to_string());
        }
        Err(_) => {
            return Err("Timed out waiting for an initial location fix from the system.".to_string());
        }
    };

    // Recompute exact `started_at_ms` & `expires_at_ms` from the moment Fix #1 is acquired so
    // time spent answering the OS permission dialog doesn't eat into the user's requested share window!
    let started_at_ms = now_epoch_ms();
    let expires_at_ms = started_at_ms.saturating_add(duration_ms);
    let custom_title = entries_opt
        .as_ref()
        .and_then(|e| e.get("title").and_then(item_as_str))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let title = custom_title.unwrap_or_else(|| {
        if is_snapshot {
            format!("{author_name} · Location")
        } else {
            format!("{author_name} · Live Location")
        }
    });

    let meta_assoc = build_location_stream_meta(
        &title,
        &keys.root_address,
        &author_name,
        started_at_ms,
        expires_at_ms,
        is_snapshot.then_some(started_at_ms),
        is_snapshot,
    );
    let stream_item = open_new_stream_with_meta(&node, &keys, peer_assoc, meta_assoc).await?;
    let Item::StreamIn(ref s_in_arc) = stream_item else {
        return Err("Failed opening writable StreamIn for location share.".to_string());
    };
    let stream_id = s_in_arc.stream_id.clone();
    let first_point = enrich_location_item_for_stream(&first_fix, 1, started_at_ms);

    if is_snapshot {
        drop(loc_rx);
        let s_put = Arc::clone(s_in_arc);
        let writer_root = keys.root_address.clone();
        kcats_p2p::with_scoped_writer_root(
            Some(writer_root),
            s_put.put_batch(&[first_point, Item::Nothing]),
        )
        .await
        .map_err(|e| format!("Failed writing snapshot location stream: {e:?}"))?;

        let info = ActiveLocationShareInfo {
            stream_id,
            title,
            started_at_ms,
            expires_at_ms,
            point_count: 1,
        };
        return Ok((stream_item, info));
    }

    // Write Fix #1 right away so the stream already contains the starting pin.
    {
        let s_put = Arc::clone(s_in_arc);
        let writer_root = keys.root_address.clone();
        kcats_p2p::with_scoped_writer_root(Some(writer_root), s_put.put_batch(&[first_point]))
            .await
            .map_err(|e| format!("Failed writing initial live location fix: {e:?}"))?;
    }

    let info = ActiveLocationShareInfo {
        stream_id: stream_id.clone(),
        title: title.clone(),
        started_at_ms,
        expires_at_ms,
        point_count: 1,
    };
    let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);

    // Replace the initial pre-grant watch subscription with one bounded strictly to `expires_at_ms`
    // so the underlying watch pipe itself closes with `[]` (`🔳`) at the exact deadline!
    drop(loc_rx);
    let timed_watch_arg = assoc::Association::derive_iter([
        (fit!("until_ms"), Item::Int(expires_at_ms)),
        (fit!("min_interval_ms"), Item::Int(min_interval_ms as i64)),
        (fit!("min_distance_m"), min_distance_m.fit()),
    ])
    .fit();
    let (timed_tx, timed_rx) = flume::bounded::<Item>(1);
    OsPimHub::subscribe_location_into_sender(node.clone(), timed_watch_arg, timed_tx);

    let node_weak = Arc::downgrade(&node);
    let s_bg = Arc::clone(s_in_arc);
    let sid_bg = stream_id.clone();
    let title_bg = title.clone();
    let owner_root = keys.root_address.clone();
    let author_name_bg = author_name.clone();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(duration_ms.max(1) as u64);

    let join = TOKIO_RT.spawn(async move {
        let mut seq: u32 = 1;
        loop {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => {
                    break;
                }
                changed = stop_rx.changed() => {
                    if changed.is_err() || *stop_rx.borrow() {
                        break;
                    }
                }
                msg = timed_rx.recv_async() => {
                    match msg {
                        Ok(fix_item) => {
                            seq = seq.saturating_add(1);
                            let point = enrich_location_item_for_stream(&fix_item, seq, started_at_ms);
                            let s_step = Arc::clone(&s_bg);
                            let wr = owner_root.clone();
                            if kcats_p2p::with_scoped_writer_root(
                                Some(wr),
                                s_step.put_batch(&[point]),
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                            if let Some(n_live) = node_weak.upgrade() {
                                if let Some(entry) = n_live
                                    .os_pim_hub
                                    .active_shares
                                    .lock()
                                    .unwrap()
                                    .get_mut(&sid_bg)
                                {
                                    entry.info.point_count = seq;
                                }
                            }
                        }
                        Err(_) => {
                            // Timed location watch pipe reached expiration (`[]` / `🔳` EOF)!
                            break;
                        }
                    }
                }
            }
        }

        // Drop timed watch pipe so GPS can spin down immediately if no other watchers remain.
        drop(timed_rx);

        // Seal final `[status "ended"]` StreamMeta + `[]` (`Item::Nothing`) to close `StreamIn`!
        let ended_ms = now_epoch_ms();
        let ended_meta = build_location_stream_meta(
            &title_bg,
            &owner_root,
            &author_name_bg,
            started_at_ms,
            expires_at_ms,
            Some(ended_ms),
            false,
        );
        let _ = kcats_p2p::with_scoped_writer_root(
            Some(owner_root.clone()),
            s_bg.put_batch(&[ended_meta, Item::Nothing]),
        )
        .await;

        if let Some(n_live) = node_weak.upgrade() {
            n_live
                .os_pim_hub
                .active_shares
                .lock()
                .unwrap()
                .remove(&sid_bg);
            let depth = n_live.inner.lock().unwrap().env.stack.len() as u32;
            n_live.host.on_event(crate::NodeEvent::StackChanged { depth });
        }
    });

    node.os_pim_hub.active_shares.lock().unwrap().insert(
        stream_id,
        ActiveLocationShareEntry {
            info: info.clone(),
            stop_tx,
            abort_handle: join.abort_handle(),
        },
    );

    Ok((stream_item, info))
}

pub(crate) async fn stop_location_share_async(
    node: Arc<SubverseNode>,
    target: Option<String>,
) -> usize {
    let target_clean = target
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"));

    let senders: Vec<tokio::sync::watch::Sender<bool>> = {
        let g = node.os_pim_hub.active_shares.lock().unwrap();
        match target_clean {
            Some(ref sid) => g.get(sid).map(|e| vec![e.stop_tx.clone()]).unwrap_or_default(),
            None => g.values().map(|e| e.stop_tx.clone()).collect(),
        }
    };
    let stopped_count = senders.len();
    for tx in senders {
        let _ = tx.send(true);
    }
    // Give the background finalizer a brief moment to seal `[status "ended"]` + `[]`
    if stopped_count > 0 {
        for _ in 0..30 {
            let remaining = {
                let g = node.os_pim_hub.active_shares.lock().unwrap();
                match target_clean {
                    Some(ref sid) => usize::from(g.contains_key(sid)),
                    None => g.len(),
                }
            };
            if remaining == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    stopped_count
}

pub(crate) fn active_share_info_to_item(info: &ActiveLocationShareInfo) -> Item {
    let rem_ms = (info.expires_at_ms - now_epoch_ms()).max(0);
    assoc::Association::derive_iter([
        (fit!("type"), fit!("LocationShare")),
        (fit!("stream_id"), info.stream_id.clone().fit()),
        (fit!("title"), info.title.clone().fit()),
        (fit!("started_at_ms"), Item::Int(info.started_at_ms)),
        (fit!("expires_at_ms"), Item::Int(info.expires_at_ms)),
        (fit!("remaining_ms"), Item::Int(rem_ms)),
        (fit!("point_count"), Item::Int(info.point_count as i64)),
    ])
    .fit()
}

pub(crate) fn active_shares_list_item(shares: &[ActiveLocationShareInfo]) -> Item {
    List::derive_iter(shares.iter().map(active_share_info_to_item)).fit()
}

pub(crate) fn parse_os_data_domain(raw: &str) -> Option<OsDataDomain> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "contacts" | "contact" => Some(OsDataDomain::Contacts),
        "calendar" | "calendars" | "events" => Some(OsDataDomain::Calendar),
        "location" | "gps" | "geolocation" => Some(OsDataDomain::Location),
        _ => None,
    }
}

pub(crate) fn os_permission_label(status: OsPermissionStatus) -> &'static str {
    match status {
        OsPermissionStatus::NotDetermined => "not_determined",
        OsPermissionStatus::Granted => "granted",
        OsPermissionStatus::Denied => "denied",
        OsPermissionStatus::Unsupported => "unsupported",
    }
}

/// Ensures local-only `view_id` exists in `GraphStore` (granted only to primary persona `0`),
/// and spawns an async sink actor accepting `[upsert entity_id typed_tree]` and
/// `[tombstone entity_id]` diff commands in micro-batches.
pub(crate) fn spawn_view_sink_pipe(
    db_path: PathBuf,
    primary_persona_root: Option<String>,
    view_id: String,
    handoff_labels: &mut HashMap<usize, String>,
) -> Result<Item, String> {
    {
        let shared = kcats_db::open_shared_store(&db_path)
            .map_err(|e| format!("failed opening DB for view '{view_id}': {e:?}"))?;
        let store = kcats_db::lock_shared_store(&shared);
        store
            .ensure_view_stream(&view_id, None, &[0u8; 32])
            .map_err(|e| format!("failed ensuring view '{view_id}': {e}"))?;
    }
    if let Some(ref root) = primary_persona_root {
        grant_stream_to_persona(&db_path, root, &view_id);
    }

    let (sink_handoff, rx) = Handoff::unbounded_sink();
    handoff_labels.insert(sink_handoff.id, format!("{view_id} sink"));
    let db_path_bg = db_path;
    let view_id_bg = view_id;

    TOKIO_RT.spawn(async move {
        while let Ok(first) = rx.recv_async().await {
            let mut batch = vec![first];
            while let Ok(next) = rx.try_recv() {
                batch.push(next);
            }
            let db_path_job = db_path_bg.clone();
            let view_id_job = view_id_bg.clone();
            let total_writes = tokio::task::spawn_blocking(move || {
                // Flatten all typed items BEFORE acquiring the SQLite store lock.
                let mut prepared: Vec<(
                    String,
                    Vec<graph_store::DesiredNode>,
                    Vec<graph_store::DesiredEdge>,
                )> = Vec::with_capacity(batch.len());
                for cmd in batch {
                    let Item::List(parts) = cmd else {
                        continue;
                    };
                    if parts.len() < 2 {
                        continue;
                    }
                    let op_name = item_as_str(&parts[0]).unwrap_or_default();
                    let Some(target_id) = item_as_str(&parts[1]).filter(|s| !s.is_empty()) else {
                        continue;
                    };
                    match op_name.as_str() {
                        "upsert" if parts.len() >= 3 => {
                            let Ok((nodes, edges)) =
                                flatten_typed_item(&target_id, &parts[2], MAX_OS_ENTITY_NODES)
                            else {
                                continue;
                            };
                            prepared.push((target_id, nodes, edges));
                        }
                        "tombstone" => {
                            prepared.push((target_id, Vec::new(), Vec::new()));
                        }
                        _ => {}
                    }
                }
                if prepared.is_empty() {
                    return 0usize;
                }
                let ts = now_unix_secs();
                let mut writes = 0usize;
                for chunk in prepared.chunks(512) {
                    let Ok(shared) = kcats_db::open_shared_store(&db_path_job) else {
                        continue;
                    };
                    let mut store = kcats_db::lock_shared_store(&shared);
                    if let Ok(stats) = store.apply_view_entity_diffs_batch(&view_id_job, chunk, ts)
                    {
                        writes += stats.total_writes();
                    }
                }
                writes
            })
            .await
            .unwrap_or(0);
            if total_writes > 0 {
                kcats_db::notify_local_stream(&db_path_bg, &view_id_bg);
            }
        }
    });

    Ok(Item::Handoff(Box::new(sink_handoff)))
}

pub(crate) fn item_pim_kind(item: &Item) -> Option<&'static str> {
    let outer = extract_assoc_entries(item)?;
    let entries = if outer
        .get("type")
        .and_then(item_as_str)
        .is_some_and(|t| t.eq_ignore_ascii_case("message"))
    {
        outer.get("content").and_then(extract_assoc_entries)?
    } else {
        outer
    };
    let ty = entries.get("type").and_then(item_as_str)?;
    if ty.eq_ignore_ascii_case("Person") {
        Some("contact")
    } else if ty.eq_ignore_ascii_case("CalendarEvent") {
        Some("calendar_event")
    } else {
        None
    }
}

pub(crate) fn os_summary_to_item(s: &OsDomainSyncSummary) -> Item {
    let last_ms = match s.last_synced_ms {
        Some(ms) => Item::Int(ms),
        None => Item::Nothing,
    };
    assoc::Association::derive_iter([
        (
            fit!("permission"),
            os_permission_label(s.permission).to_string().fit(),
        ),
        (fit!("count"), Item::Int(s.entity_count as i64)),
        (fit!("last_synced_ms"), last_ms),
    ])
    .fit()
}

impl SubverseNode {
    pub(crate) fn present_item_in_native_app(&self, item: &Item) -> Result<String, String> {
        let active_root = {
            let g = self.inner.lock().unwrap();
            (!g.active_root_address.is_empty()).then(|| g.active_root_address.clone())
        };
        if let Some((contact, _)) =
            resolve_native_contact_from_item_and_db(&self.db_path, active_root.as_deref(), item)
        {
            if self.host.present_native_add_contact(contact) {
                return Ok("contact".to_string());
            }
            return Err("Native Contacts UI could not be opened on this platform.".to_string());
        }
        if let Some((event, _)) = resolve_native_calendar_event_from_item_and_db(
            &self.db_path,
            active_root.as_deref(),
            item,
        ) {
            if self.host.present_native_add_calendar_event(event) {
                return Ok("calendar_event".to_string());
            }
            return Err("Native Calendar UI could not be opened on this platform.".to_string());
        }
        Err("Item is not a Person contact or CalendarEvent.".to_string())
    }
}
