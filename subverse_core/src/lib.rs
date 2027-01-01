pub mod audio;
pub mod ical;
pub mod intro;
pub mod mapper;
pub mod maps;
pub mod markdown_doc;
pub mod seed;
pub mod timezone;
pub mod ui_model;
pub mod vcard;
pub mod visual_hash;
pub mod word_help;

mod keys;
mod relations;
mod identity_resolution;
mod notifications;
mod blobs;
mod vault_sync;
mod weaves;
mod node_internal;
mod node_api;
mod pairing_qr;
mod weave_pumps;
mod mesh_watchers;
mod axioms;
mod node_actor;
mod backup;
mod gc;
mod os_pim;
mod schema_modules;

#[allow(unused_imports)]
use keys::*;
use relations::*;
use identity_resolution::*;
use notifications::*;
use blobs::*;
use vault_sync::*;
use weaves::*;
use pairing_qr::*;
use weave_pumps::*;
use mesh_watchers::*;
use axioms::*;
use node_actor::*;
use backup::*;
use gc::*;
use os_pim::*;
use schema_modules::*;

#[cfg(test)]
mod tests;

pub use node_internal::PersonaProfilePatch;
pub use ui_model::*;
pub use visual_hash::{visual_hash_portrait, VisualHashPortrait};

use cache::cache::Cache;
use graph_store::{
    aead_open, aead_seal, decode_b64_or_hex, decode_digest_32, derive_stream_capability,
    encode_b64, hkdf_derive_32, kem_decapsulate, kem_encapsulate, kem_keypair_from_seed,
    signing_keypair_from_seed, slh_dsa_keypair_from_seed, HYBRID_KEM_PK_LEN, ML_DSA_65_PK_LEN,
    RAW_SIG_AUTH_MODE, SLH_DSA_192S_PK_LEN,
};
use kcats::axiom::{self, Builtin};
use kcats::config::PlatformConfig;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::{self, Emit};
use kcats::types::container::associative as assoc;
use kcats::types::container::dictionary::{Dictionary, Namespace};
use kcats::types::container::environment::Environment;
use kcats::types::container::error::Error as KcatsError;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::pipe::p2p as kcats_p2p;
use kcats::types::container::pipe::platform::{
    NetworkSnapshot, PlatformStateHub, PowerSnapshot,
};
use kcats::types::container::{List, Mutey};
use kcats::types::{Item, StepResult};
use mapper::{extract_assoc_entries, is_non_stream_pipe, item_as_str, ArenaBuilder};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::IntoFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;
use tokio::task::AbortHandle;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

uniffi::setup_scaffolding!();

static TOKIO_RT: Lazy<Runtime> = Lazy::new(|| {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .max_blocking_threads(8)
            .thread_name("subverse-rt")
            .enable_all()
            .build()
            .expect("Failed to initialize mobile Tokio runtime")
    }
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        Runtime::new().expect("Failed to initialize Tokio runtime")
    }
});

static NODE_REGISTRY: Lazy<std::sync::RwLock<HashMap<PathBuf, Weak<SubverseNode>>>> =
    Lazy::new(|| std::sync::RwLock::new(HashMap::new()));

fn canonical_db_key(p: &Path) -> PathBuf {
    std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}

fn register_node_in_registry(node: &Arc<SubverseNode>) {
    let key = canonical_db_key(&node.db_path);
    NODE_REGISTRY
        .write()
        .unwrap()
        .insert(key, Arc::downgrade(node));
}

fn lookup_node_by_db_path(db_path: &Path) -> Result<Arc<SubverseNode>, String> {
    let key = canonical_db_key(db_path);
    let reg = NODE_REGISTRY.read().unwrap();
    reg.get(&key)
        .and_then(Weak::upgrade)
        .ok_or_else(|| format!("No active SubverseNode registered for db {}", db_path.display()))
}

fn lookup_current_node() -> Result<Arc<SubverseNode>, String> {
    let Some(db_path) = kcats_db::current_scoped_db_path() else {
        return Err("No scoped database path active on current task".to_string());
    };
    lookup_node_by_db_path(&db_path)
}

pub(crate) fn weave_tag_namespace(wid: &str) -> Namespace {
    let digest = Sha256::digest(format!("subverse-weave-ns-v1:{wid}").as_bytes());
    kcats::types::container::dictionary::bytes_to_ns(digest.to_vec())
}

const NOTIFY_MODULE_SRC: &str = include_str!("notify.kcats");
const NOTIFY_CURSOR_CONSUMER: &str = "subverse_notify_v1";
const NOTIFY_PREFS_KEY: &str = "notify_prefs_v1";
const NOTIFY_STEP_LIMIT: usize = 100_000;

/// Returns `true` if `dir` contains every active `kcats` stdlib/core module hash blob.
pub fn has_complete_kcats_stdlib_cache(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    use base64ct::{Base64UrlUnpadded, Encoding};
    kcats::stdlib_hashes::get_module_names().keys().all(|hash| {
        let mut buf = [0u8; 64];
        Base64UrlUnpadded::encode(hash, &mut buf)
            .ok()
            .is_some_and(|name| dir.join(name).is_file())
    })
}

/// Picks the first candidate directory containing all compiled `kcats` stdlib blobs,
/// falling back to the first existing directory if none is complete.
pub fn resolve_preferred_kcats_cache_dir(candidates: &[PathBuf]) -> Option<PathBuf> {
    if let Some(complete) = candidates.iter().find(|p| has_complete_kcats_stdlib_cache(p)) {
        return Some(complete.clone());
    }
    candidates.iter().find(|p| p.exists()).cloned()
}

const SUBVERSE_MODULE_SRC: &str = include_str!("subverse.kcats");
const SUBVERSE_REPL_MODULE_SRC: &str = include_str!("subverse_repl.kcats");
const DEFAULT_CHAT_WEAVER_SRC: &str = include_str!("chat_weaver.kcats");
const BATTERIES_SRC: &str = include_str!("batteries.kcats");
pub(crate) const UNKNOWN_PUBLIC_NAME: &str = "No public name";

pub(crate) const DEFAULT_TUTORIAL_PUBLISHER_ROOT: &str =
    "IujUYEIV79ObinRtN6sAWoR6MkOQvdnps-fAskk1fYk";

#[derive(Clone)]
struct BatteryTemplate {
    battery_id: String,
    weave_id: String,
    title: String,
    icon: String,
    default_enabled: bool,
    description: String,
    note: Option<String>,
    has_local_input: bool,
    wrap_local_input: bool,
    role_output: Option<String>,
    os_input: Option<String>,
    view_output: Option<String>,
    publisher_root: Option<String>,
    stream_key: Option<String>,
    inline_module: Option<Item>,
    citation_prefix: Option<String>,
    program_item: Item,
    program_source: String,
}

static BATTERY_TEMPLATES: Lazy<Vec<BatteryTemplate>> = Lazy::new(|| {
    let mut out = Vec::new();
    let Ok(mut parsed) = serialize::parse(BATTERIES_SRC.to_string()) else {
        return out;
    };
    let Some(Item::List(items)) = parsed.pop_front() else {
        return out;
    };
    for raw in items.iter() {
        let Some(entries) = extract_assoc_entries(raw) else {
            continue;
        };
        let Some(battery_id) = entries
            .get("id")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let Some(title) = entries
            .get("title")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
        else {
            continue;
        };
        let weave_id = entries
            .get("weave_id")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("battery_{battery_id}"));
        let icon = entries
            .get("icon")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "🧶".to_string());
        let default_enabled = entries
            .get("default?")
            .map(mapper::item_as_bool)
            .unwrap_or(false);
        let description = entries
            .get("description")
            .and_then(item_as_str)
            .unwrap_or_default();
        let note = entries
            .get("note")
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let has_local_input = entries
            .get("local-input?")
            .or_else(|| entries.get("local_input?"))
            .map(mapper::item_as_bool)
            .unwrap_or(false);
        let wrap_local_input = entries
            .get("wrap-input?")
            .or_else(|| entries.get("wrap_input?"))
            .map(mapper::item_as_bool)
            .unwrap_or(false);
        let role_output = entries
            .get("role-output")
            .or_else(|| entries.get("role_output"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let os_input = entries
            .get("os-input")
            .or_else(|| entries.get("os_input"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let view_output = entries
            .get("view-output")
            .or_else(|| entries.get("view_output"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let publisher_root = entries
            .get("publisher-root")
            .or_else(|| entries.get("publisher_root"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let stream_key = entries
            .get("stream-key")
            .or_else(|| entries.get("stream_key"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let inline_module = entries.get("module").cloned();
        let citation_prefix = entries
            .get("citation-prefix")
            .or_else(|| entries.get("citation_prefix"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let Some(program_item) = entries
            .get("program")
            .cloned()
            .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))
        else {
            continue;
        };
        let program_source = program_item.emit();
        out.push(BatteryTemplate {
            battery_id,
            weave_id,
            title,
            icon,
            default_enabled,
            description,
            note,
            has_local_input,
            wrap_local_input,
            role_output,
            os_input,
            view_output,
            publisher_root,
            stream_key,
            inline_module,
            citation_prefix,
            program_item,
            program_source,
        });
    }
    out
});

fn load_battery_templates() -> &'static [BatteryTemplate] {
    BATTERY_TEMPLATES.as_slice()
}

/// Bidirectional callback interface implemented by Android (Kotlin) and iOS (Swift).
#[uniffi::export(with_foreign)]
pub trait PlatformHost: Send + Sync {
    fn network_state(&self) -> HostNetworkState;
    fn power_state(&self) -> HostPowerState;
    fn os_entropy(&self, num_bytes: u32) -> Vec<u8>;
    fn secure_get(&self, key: String) -> Option<Vec<u8>>;
    fn secure_set(&self, key: String, value: Vec<u8>) -> bool;
    fn set_multicast_lock(&self, enabled: bool);
    fn launch_payment_uri(&self, uri: String) -> bool;
    fn os_permission_status(&self, domain: OsDataDomain) -> OsPermissionStatus;
    fn ensure_os_domain_started(&self, domain: OsDataDomain) -> bool;
    fn stop_os_domain(&self, domain: OsDataDomain);
    fn present_native_add_contact(&self, contact: NativeContactRecord) -> bool;
    fn present_native_add_calendar_event(&self, event: NativeCalendarEventRecord) -> bool;
    fn on_event(&self, event: NodeEvent);
}

const DEFAULT_ROLES: [&str; 6] = ["personas", "weaves", "contacts", "media", "settings", "tutorial"];

fn is_global_vault_role(role: &str) -> bool {
    matches!(
        role,
        "weaves" | "settings" | "personas" | "tutorial" | "backup_manifest"
    )
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonaBadgeInfo {
    pub root_address: String,
    pub display_name: String,
    pub avatar_glyph: String,
    pub is_anonymous: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonaInfo {
    pub index: u32,
    pub root_address: String,
    pub display_name: String,
    pub avatar_glyph: String,
    pub is_anonymous: bool,
    pub is_active: bool,
    pub root_published: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum IntroIdentityChoice {
    Existing { root_address: String },
    FreshAnonymous,
    NewNamed { display_name: String, avatar_glyph: String },
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct WeavePersonaStatus {
    pub weave_id: String,
    pub owner: Option<PersonaBadgeInfo>,
    pub linked_personas: Vec<PersonaBadgeInfo>,
    pub active_persona: PersonaBadgeInfo,
    pub writable_by_active: bool,
}

fn peer_weave_id_for_persona(persona_index: u32, my_root: &str, peer_root: &str) -> String {
    let p_prefix = &peer_root[..16.min(peer_root.len())];
    if persona_index == 0 {
        format!("peer:{p_prefix}")
    } else {
        let m_prefix = &my_root[..8.min(my_root.len())];
        format!("peer:{p_prefix}:as:{m_prefix}")
    }
}

fn peer_prefix_from_weave_id(wid: &str) -> Option<&str> {
    wid.strip_prefix("peer:")
        .map(|rest| rest.split(":as:").next().unwrap_or(rest))
}

fn find_peer_weave_id(
    weaves: &HashMap<String, WeaveInstance>,
    peer_root: &str,
    owner_root: &str,
) -> Option<String> {
    weaves
        .iter()
        .find(|(_, w)| {
            w.kind == WeaveKind::Peer
                && w.peer_root.as_deref() == Some(peer_root)
                && w.owner_root.as_deref() == Some(owner_root)
        })
        .map(|(wid, _)| wid.clone())
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn make_message_item(author_id: &str, author_name: &str, sent_at_ms: i64, content: Item) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("Message")),
        (fit!("author_id"), author_id.to_string().fit()),
        (fit!("author_name"), author_name.to_string().fit()),
        (fit!("sent_at"), Item::Int(sent_at_ms)),
        (fit!("content"), content),
    ])
    .fit()
}

fn extract_bytes_32(item: &Item) -> Option<[u8; 32]> {
    match item {
        Item::Bytes(b) => b.as_slice().try_into().ok(),
        Item::String(s) => decode_digest_32(s.as_str()).ok(),
        Item::List(l) if l.len() == 32 => {
            let mut out = [0u8; 32];
            for (idx, elem) in l.iter().enumerate() {
                if let Item::Int(v) = elem {
                    if (0..=255).contains(v) {
                        out[idx] = *v as u8;
                        continue;
                    }
                }
                return None;
            }
            Some(out)
        }
        _ => None,
    }
}

fn extract_var_bytes(item: &Item) -> Option<Vec<u8>> {
    match item {
        Item::Bytes(b) if !b.is_empty() => Some((**b).clone()),
        Item::String(s) => decode_b64_or_hex(s.as_str()).ok().filter(|v| !v.is_empty()),
        Item::List(l) if !l.is_empty() => {
            let mut out = Vec::with_capacity(l.len());
            for elem in l.iter() {
                if let Item::Int(v) = elem {
                    if (0..=255).contains(v) {
                        out.push(*v as u8);
                        continue;
                    }
                }
                return None;
            }
            Some(out)
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeerContactInfo {
    root_address: String,
    device_name: String,
    dh_pubkey: Vec<u8>,
    author_pubkey: Option<Vec<u8>>,
    dm_out_secret: Option<[u8; 32]>,
    dm_in_secret: Option<[u8; 32]>,
    intro_rv_token: Option<[u8; 32]>,
    known_device_slots: Vec<String>,
    last_seen_ms: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VaultDeviceRecord {
    device_slot_hex: String,
    child_hash_b64: String,
    device_name: String,
    hop_depth: u32,
    updated_at_ms: i64,
    slot_path: Vec<u32>,
    working_pk: Option<Vec<u8>>,
    working_dh_pk: Option<Vec<u8>>,
}

fn slugify_weave_id(title: &str) -> String {
    let mut slug = String::new();
    let mut last_dash = false;
    for ch in title.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !slug.is_empty() {
            slug.push('_');
            last_dash = true;
        }
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() {
        "custom".to_string()
    } else {
        slug
    }
}

#[derive(Clone)]
struct WeaveRecord {
    id: String,
    sent_at: i64,
    item: Item,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WeaveKind {
    Workspace,
    Peer,
    Group,
    Custom,
}

impl WeaveKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Peer => "peer",
            Self::Group => "group",
            Self::Custom => "custom",
        }
    }

    fn from_str(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "peer" => Self::Peer,
            "group" => Self::Group,
            "custom" => Self::Custom,
            "workspace" | "demo" | _ => Self::Workspace,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoggedWeaveSnippet {
    pub(crate) sent_at: i64,
    pub(crate) order_key: String,
    pub(crate) op: Option<String>,
    pub(crate) code: String,
}

#[derive(Default)]
pub(crate) struct WeaveDynamicState {
    pub(crate) tag_ns: Option<Namespace>,
    pub(crate) effective_grant_owner: Option<String>,
    pub(crate) dynamic_inputs: HashMap<String, (StreamReadCap, AbortHandle)>,
    pub(crate) dynamic_events_tx: Option<flume::Sender<Item>>,
    pub(crate) internal_control_assoc: Option<Item>,
    pub(crate) external_control_assoc: Option<Item>,
    pub(crate) control_aborts: Vec<AbortHandle>,
}

impl WeaveDynamicState {
    pub(crate) fn abort_all_tasks(&mut self) -> Vec<String> {
        let mut released = Vec::with_capacity(self.dynamic_inputs.len());
        for (sid, (_cap, ah)) in self.dynamic_inputs.drain() {
            ah.abort();
            released.push(sid);
        }
        for ah in self.control_aborts.drain(..) {
            ah.abort();
        }
        self.dynamic_events_tx = None;
        self.internal_control_assoc = None;
        self.external_control_assoc = None;
        released
    }
}

struct WeaveInstance {
    summary: WeaveSummary,
    kind: WeaveKind,
    category: WeaveCategory,
    owner_root: Option<String>,
    linked_local_roots: Vec<String>,
    is_paused: bool,
    is_hidden: bool,
    battery_id: Option<String>,
    explicit_notify_policy: Option<String>,
    last_notify_error: Option<String>,
    room_id: Option<String>,
    peer_root: Option<String>,
    publisher_root: Option<String>,
    peer_dh_pub: Option<Vec<u8>>,
    peer_author_pk: Option<Vec<u8>>,
    dm_out_secret: Option<[u8; 32]>,
    dm_in_secret: Option<[u8; 32]>,
    intro_rv_token: Option<[u8; 32]>,
    input_caps: Vec<StreamReadCap>,
    output_caps: Vec<StreamWriteCap>,
    watched_inputs: HashMap<String, AbortHandle>,
    seen_msg_ids: HashSet<String>,
    program_item: Option<Item>,
    program_source: Option<String>,
    inline_module: Option<Item>,
    declared_schemas: Vec<String>,
    intro_note: Option<String>,
    items: Vec<WeaveRecord>,
    local_input_pipe: Option<Handoff<Item>>,
    local_input_rx: Option<flume::Receiver<Item>>,
    wrap_local_input: bool,
    role_output: Option<String>,
    task_handle: Option<Item>,
    citation_prefix: Option<String>,
    focus_id: Option<String>,
    scope_modes: HashMap<String, CollectionMode>,
    snippet_bases: HashMap<String, (i64, Item)>,
    snippet_logs: HashMap<String, Vec<LoggedWeaveSnippet>>,
    dyn_ctl: WeaveDynamicState,
}

fn category_for_weave(weave_id: &str, kind: WeaveKind) -> WeaveCategory {
    if weave_id == "workspace" {
        return WeaveCategory::Workspace;
    }
    match kind {
        WeaveKind::Peer => WeaveCategory::Dm,
        WeaveKind::Group => WeaveCategory::Group,
        WeaveKind::Custom => WeaveCategory::Custom,
        WeaveKind::Workspace => WeaveCategory::Workspace,
    }
}

#[derive(Zeroize, ZeroizeOnDrop)]
struct EphemeralOnboardingSeed {
    words: Vec<String>,
    master_seed: [u8; 32],
    quiz_index_a: u32,
    quiz_index_b: u32,
}

enum OnboardingInternalStage {
    Unprovisioned,
    AwaitingBackup(Box<EphemeralOnboardingSeed>),
    AwaitingProfile { root_address: String },
    Ready,
}

struct ActiveQrSession {
    session_id: String,
    stage: QrIntroStage,
    secret_k: Option<[u8; 32]>,
    peer_dh_pub: Option<Vec<u8>>,
    dm_out_secret: Option<[u8; 32]>,
    dm_in_secret: Option<[u8; 32]>,
    peer_address: Option<String>,
    peer_display_name: Option<String>,
    peer_device_slot: Option<String>,
    acting_root: Option<String>,
    watcher_abort: Option<AbortHandle>,
}

impl Default for ActiveQrSession {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            stage: QrIntroStage::Idle,
            secret_k: None,
            peer_dh_pub: None,
            dm_out_secret: None,
            dm_in_secret: None,
            peer_address: None,
            peer_display_name: None,
            peer_device_slot: None,
            acting_root: None,
            watcher_abort: None,
        }
    }
}

struct ActivePairSession {
    session_id: String,
    stage: PairDeviceStage,
    secret_k: Option<[u8; 32]>,
    ephemeral_dh_sk: Option<[u8; 32]>,
    pair_shared_key: Option<[u8; 32]>,
    new_working_sk: Option<[u8; 32]>,
    new_working_pk: Option<Vec<u8>>,
    new_working_dh_sk: Option<[u8; 32]>,
    new_working_dh_pk: Option<Vec<u8>>,
    new_device_slot: Option<String>,
    peer_ephemeral_dh_pub: Option<Vec<u8>>,
    watcher_abort: Option<AbortHandle>,
}

impl Default for ActivePairSession {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            stage: PairDeviceStage::Idle,
            secret_k: None,
            ephemeral_dh_sk: None,
            pair_shared_key: None,
            new_working_sk: None,
            new_working_pk: None,
            new_working_dh_sk: None,
            new_working_dh_pk: None,
            new_device_slot: None,
            peer_ephemeral_dh_pub: None,
            watcher_abort: None,
        }
    }
}

impl ActivePairSession {
    fn abort_and_zeroize(&mut self) {
        if let Some(ah) = self.watcher_abort.take() {
            ah.abort();
        }
        if let Some(mut s) = self.secret_k.take() {
            s.zeroize();
        }
        if let Some(mut s) = self.ephemeral_dh_sk.take() {
            s.zeroize();
        }
        if let Some(mut s) = self.pair_shared_key.take() {
            s.zeroize();
        }
        if let Some(mut s) = self.new_working_sk.take() {
            s.zeroize();
        }
        if let Some(mut s) = self.new_working_dh_sk.take() {
            s.zeroize();
        }
        self.new_working_pk = None;
        self.new_working_dh_pk = None;
        self.new_device_slot = None;
        self.peer_ephemeral_dh_pub = None;
    }
}

#[derive(Debug, Clone, Default)]
pub(crate) struct LoadedIdentityNames {
    pub(crate) public_names: HashMap<String, String>,
    pub(crate) contact_view_names: HashMap<String, HashMap<String, (i64, String)>>,
}

struct SessionInner {
    env: Environment,
    notify_dict: Dictionary,
    weave_dict: Dictionary,
    peer_assoc: Item,
    peer_id: String,
    device_name: String,
    onboarding: OnboardingInternalStage,
    entropy_collector: seed::EntropyCollector,
    qr_session: ActiveQrSession,
    pair_session: ActivePairSession,
    pending_intros: BTreeMap<String, PendingIntroView>,
    pending_intro_dh: HashMap<String, Vec<u8>>,
    pending_intro_rv: HashMap<String, [u8; 32]>,
    pending_intro_slots: HashMap<String, Vec<String>>,
    pending_outgoing_link_seeds: HashMap<(String, String), Zeroizing<[u8; 32]>>,
    pending_incoming_link_tags: HashMap<String, (String, String, [u8; 32])>,
    intro_statuses: HashMap<String, String>,
    watched_public_profiles: HashMap<String, AbortHandle>,
    drawer_state: Option<seed::PersistedDrawerStateV1>,
    /// Transient in-memory Hybrid KEM seed derived from `master_seed` during `restore_from_mnemonic`;
    /// never persisted to disk, dropped on shutdown, used to open `cold_recovery_box` / `VaultEpochRotation.cold_box`.
    pending_cold_recovery_dh_sk: Option<Zeroizing<[u8; 32]>>,
    /// Tracks next unseen DM beacon index per `"sender->recipient"` key and `"anon-knock"` cursor.
    dm_beacon_cursors: HashMap<String, u32>,
    personas_order: Vec<String>,
    personas_keys: HashMap<String, NodeKeys>,
    persona_records: HashMap<String, seed::PersistedPersonaRecord>,
    persona_profiles: HashMap<String, PublicIdentity>,
    persona_role_caps: HashMap<String, HashMap<String, StreamWriteCap>>,
    persona_contacts: HashMap<String, HashMap<String, PeerContactInfo>>,
    active_root_address: String,
    public_identity: PublicIdentity,
    role_caps: HashMap<String, StreamWriteCap>,
    recorded_vault_roles: HashSet<String>,
    vault_devices: HashMap<String, VaultDeviceRecord>,
    attached_sibling_slots: HashSet<String>,
    announced_dm_weaves: HashSet<String>,
    watched_system_streams: HashMap<String, AbortHandle>,
    media_index_pipe: Option<Item>,
    contacts: HashMap<String, PeerContactInfo>,
    last_peer_count: usize,
    weaves: HashMap<String, WeaveInstance>,
    weave_order: Vec<String>,
    archived_weaves: HashSet<String>,
    handoff_labels: HashMap<usize, String>,
    watched_local_inputs: HashMap<String, AbortHandle>,
    jobs: BTreeMap<String, Item>,
    shipping_address: String,
    saved_relays: Vec<String>,
    seeded_batteries: Vec<String>,
    backup_acceptances: HashMap<String, BackupAcceptanceRecord>,
    last_emitted_backup_status: HashMap<String, String>,
    gc_state: GcController,
    auto_seed_batteries: bool,
    history: Vec<HistoryEntry>,
    handles: HashMap<String, Item>,
    /// Ephemeral slot-based drilldown handles `(slot_index, drill_kcats)` — stores no `Item`/`Arc`
    /// clones so RAII pipes (`Task`, `Handoff`, etc.) are never kept alive by UI inspection.
    slot_drills: HashMap<String, (usize, String)>,
    citation_misses: HashSet<String>,
    next_handle_seq: u64,
    next_msg_seq: u64,
    category_defaults: HashMap<WeaveCategory, String>,
    persisted_weave_policies: BTreeMap<String, String>,
    active_foreground_weave: Option<String>,
    total_notifications_emitted: u64,
    subverse_module_ns: Option<Vec<u8>>,
    subverse_repl_ns: Option<Vec<u8>>,
    extra_module_ns: Vec<Namespace>,
    extra_modules: Vec<(String, Vec<(&'static str, &'static Builtin)>)>,
    schema_registry: Arc<SchemaModuleRegistry>,
    mru_words: Vec<String>,
    self_ref: Option<Weak<SubverseNode>>,
    node_cap_assoc: Option<Item>,
    weave_node_cap_assoc: Option<Item>,
    node_actor_aborts: Vec<AbortHandle>,
    dynamic_stream_refs: HashMap<String, usize>,
}

fn local_identity_list(guard: &SessionInner) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for addr in &guard.personas_order {
        if !addr.is_empty() && !out.contains(addr) {
            out.push(addr.clone());
        }
    }
    if !guard.public_identity.address.is_empty() && !out.contains(&guard.public_identity.address) {
        out.push(guard.public_identity.address.clone());
    }
    if !guard.peer_id.is_empty() && !out.contains(&guard.peer_id) {
        out.push(guard.peer_id.clone());
    }
    out.push("You".to_string());
    out
}

pub(crate) struct CachedDbRelations {
    pub(crate) identity_commit_seq: i64,
    pub(crate) identity_names: Arc<LoadedIdentityNames>,
    pub(crate) relations_commit_seq: i64,
    pub(crate) relations_fb_edge_count: usize,
    pub(crate) relation_counts: Arc<HashMap<String, (u32, u32)>>,
    pub(crate) schemas_commit_seq: i64,
    pub(crate) loaded_schemas: Option<Arc<Vec<SchemaSummary>>>,
    pub(crate) identity_links_commit_seq: i64,
    pub(crate) identity_link_graph: Arc<RawIdentityLinkGraph>,
}

impl CachedDbRelations {
    pub(crate) fn new() -> Self {
        Self {
            identity_commit_seq: -1,
            identity_names: Arc::new(LoadedIdentityNames::default()),
            relations_commit_seq: -1,
            relations_fb_edge_count: 0,
            relation_counts: Arc::new(HashMap::new()),
            schemas_commit_seq: -1,
            loaded_schemas: None,
            identity_links_commit_seq: -1,
            identity_link_graph: Arc::new(RawIdentityLinkGraph::default()),
        }
    }
}

#[derive(uniffi::Object)]
pub struct SubverseNode {
    db_path: PathBuf,
    host: Arc<dyn PlatformHost>,
    state_hub: Arc<PlatformStateHub>,
    pub(crate) os_pim_hub: Arc<OsPimHub>,
    pub(crate) map_tiles: maps::MapTileManager,
    keys: std::sync::RwLock<NodeKeys>,
    app_foreground: std::sync::atomic::AtomicBool,
    last_multicast_lock: std::sync::atomic::AtomicBool,
    pub(crate) slot_sync_inflight: std::sync::atomic::AtomicBool,
    pub(crate) slot_sync_pending: std::sync::atomic::AtomicBool,
    use_default_relay: bool,
    mesh_wake_tx: tokio::sync::watch::Sender<u64>,
    pub(crate) weave_seq_tx: tokio::sync::watch::Sender<u64>,
    pub(crate) db_relations_cache: Mutex<CachedDbRelations>,
    eval_lock: Mutex<()>,
    inner: Mutex<SessionInner>,
}

pub struct HeadlessNodeConfig {
    pub cache_path: String,
    pub schemas_path: String,
    pub db_path: String,
    pub device_name: String,
    pub listen_addrs: Vec<String>,
    pub relays: Vec<String>,
    pub mdns: bool,
    pub use_default_relay: bool,
    pub relay_server: bool,
}

fn stack_to_vec(env: &Environment) -> Vec<Item> {
    env.stack.to_list().iter().cloned().collect()
}

fn set_stack_from_vec(env: &mut Environment, items: Vec<Item>) {
    env.stack = Default::default();
    for it in items.into_iter().rev() {
        env.stack.push_front(it);
    }
}

fn to_net_snapshot(s: &HostNetworkState) -> NetworkSnapshot {
    NetworkSnapshot {
        online: s.online,
        metered: s.metered,
        saver: s.saver,
        kind: s.kind.clone(),
    }
}

fn to_power_snapshot(s: &HostPowerState) -> PowerSnapshot {
    PowerSnapshot {
        source: s.source.clone(),
        level: s.level,
        charging: s.charging,
        saver: s.saver,
    }
}

fn block_on_tokio<F>(fut: F) -> F::Output
where
    F: std::future::Future + Send,
    F::Output: Send,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        std::thread::scope(|s| s.spawn(|| TOKIO_RT.block_on(fut)).join().unwrap())
    } else {
        TOKIO_RT.block_on(fut)
    }
}

fn eval_with_scoped_db(db_path: &Path, env: Environment) -> Environment {
    block_on_tokio(kcats_db::with_scoped_db_path(
        db_path.to_path_buf(),
        axiom::eval(env),
    ))
}

fn eval_with_scoped_db_and_writer(
    db_path: &Path,
    writer_root: Option<String>,
    env: Environment,
) -> Environment {
    block_on_tokio(kcats_db::with_scoped_db_path(
        db_path.to_path_buf(),
        kcats_p2p::with_scoped_writer_root(writer_root, axiom::eval(env)),
    ))
}

#[cfg(test)]
fn parse_kcats_literal(code: &str) -> Item {
    let mut tmp = Environment::default();
    if serialize::parse_input(&mut tmp, code.to_string()).is_ok() {
        let out = block_on_tokio(axiom::eval(tmp));
        if let Some(top) = out.stack.front() {
            return top.clone();
        }
    }
    code.to_string().fit()
}

fn strip_words_from_dict(dict: &mut Dictionary, revoked: &[&str], extra_ns: &[Namespace]) {
    if !extra_ns.is_empty() {
        dict.modules.retain(|m| !extra_ns.contains(m));
    }
    let revoked_set: HashSet<&str> = revoked.iter().copied().collect();
    {
        let words_mut = dict.words.mutate();
        let to_remove: Vec<_> = words_mut
            .keys()
            .filter(|w| {
                revoked_set.contains(w.data.as_str())
                    || w.namespace
                        .as_ref()
                        .is_some_and(|n| extra_ns.contains(n))
            })
            .cloned()
            .collect();
        for k in to_remove {
            words_mut.remove(&k);
        }
    }
    dict.resolve();
    dict.resolve();
}
