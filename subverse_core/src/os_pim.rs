//! Lazy OS PIM (Contacts & Calendar) watch hub and local `view:` sink pipe actor.
//!
//! `OsPimHub` holds per-domain (`Contacts`, `Calendar`) live snapshot topics that stay completely
//! inert until the first subscriber reads `node [os contacts]` / `node [os calendar]` or enables
//! the `battery_contacts` / `battery_calendar` starter weave. First subscription invokes
//! `PlatformHost::ensure_os_domain_started(domain)` so mobile OS permission prompts happen on
//! first demand with zero database query hooks.

use crate::ical::{
    native_calendar_to_snapshot_assoc, resolve_native_calendar_event_from_item_and_db,
};
use crate::mapper::{extract_assoc_entries, item_as_str};
use crate::ui_model::{
    NativeCalendarEventRecord, NativeCalendarRecord, NativeContactRecord, OsDataDomain,
    OsDomainSyncSummary, OsPermissionStatus,
};
use crate::vcard::{native_contacts_to_snapshot_assoc, resolve_native_contact_from_item_and_db};
use crate::{grant_stream_to_persona, now_epoch_ms, SubverseNode, TOKIO_RT};
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::pipe::materialize::flatten_typed_item;
use kcats::types::Item;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) const VIEW_OS_CONTACTS: &str = "view:os_contacts";
pub(crate) const VIEW_OS_CALENDAR: &str = "view:os_calendar";
const MAX_OS_ENTITY_NODES: usize = 2048;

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

pub(crate) struct OsPimHub {
    contacts: DomainSlot,
    calendar: DomainSlot,
}

impl OsPimHub {
    pub(crate) fn new() -> Self {
        Self {
            contacts: DomainSlot::new(),
            calendar: DomainSlot::new(),
        }
    }

    fn slot(&self, domain: OsDataDomain) -> &DomainSlot {
        match domain {
            OsDataDomain::Contacts => &self.contacts,
            OsDataDomain::Calendar => &self.calendar,
        }
    }

    pub(crate) fn status_summary(
        &self,
        domain: OsDataDomain,
        permission: OsPermissionStatus,
    ) -> OsDomainSyncSummary {
        let g = self.slot(domain).state.lock().unwrap();
        OsDomainSyncSummary {
            domain,
            permission,
            entity_count: g.entity_count,
            last_synced_ms: g.last_synced_ms,
        }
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

    fn publish_snapshot(
        &self,
        domain: OsDataDomain,
        permission: OsPermissionStatus,
        snap: Item,
        entity_count: u32,
    ) -> OsDomainSyncSummary {
        let slot = self.slot(domain);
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
    /// `host.ensure_os_domain_started(domain)` on the first subscription (or if permission is
    /// not yet `Denied`/`Unsupported` and no snapshot has arrived yet).
    ///
    /// Keeps `tx` retained in `subscribers` so weaves remain parked rather than observing EOF
    /// if permission is denied or unsupported on the current platform.
    pub(crate) fn subscribe_into_sender(node: Arc<SubverseNode>, domain: OsDataDomain, tx: flume::Sender<Item>) {
        TOKIO_RT.spawn(async move {
            let slot = node.os_pim_hub.slot(domain);
            let _init_guard = slot.init_lock.lock().await;

            // Register subscriber BEFORE invoking `ensure_os_domain_started` so synchronous host
            // implementations that call `sync_native_*` inline deliver the initial snapshot cleanly.
            let existing_snap = {
                let mut g = slot.state.lock().unwrap();
                g.subscribers.retain(|s| !s.is_disconnected());
                if !tx.is_disconnected() {
                    g.subscribers.push(tx.clone());
                }
                g.current_snapshot.clone()
            };
            if let Some(snap) = existing_snap {
                if !tx.is_disconnected() {
                    let _ = tx.try_send(snap);
                }
            }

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
                let started_ok = tokio::task::spawn_blocking(move || {
                    host.ensure_os_domain_started(domain)
                })
                .await
                .unwrap_or(false);
                if started_ok {
                    slot.started.store(true, Ordering::Release);
                }
            }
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
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
        });
    }
}

pub(crate) fn parse_os_data_domain(raw: &str) -> Option<OsDataDomain> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "contacts" | "contact" => Some(OsDataDomain::Contacts),
        "calendar" | "calendars" | "events" => Some(OsDataDomain::Calendar),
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
                    let Ok(mut store) = shared.lock() else {
                        continue;
                    };
                    if let Ok(stats) =
                        store.apply_view_entity_diffs_batch(&view_id_job, chunk, ts)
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
        (fit!("permission"), os_permission_label(s.permission).to_string().fit()),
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
