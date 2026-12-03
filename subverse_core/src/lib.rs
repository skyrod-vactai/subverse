pub mod mapper;
pub mod ui_model;
pub mod vcard;

pub use ui_model::*;

use cache::cache::Cache;
use graph_store::{
    decode_digest_32, derive_stream_capability, dh_keypair_from_seed, dh_shared_secret, encode_b64,
    hkdf_derive_32, signing_keypair_from_seed,
};
use kcats::axiom;
use kcats::config::PlatformConfig;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::{self, Emit};
use kcats::types::container::associative as assoc;
use kcats::types::container::dictionary::Dictionary;
use kcats::types::container::environment::Environment;
use kcats::types::container::pipe::channel::Handoff;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::pipe::p2p as kcats_p2p;
use kcats::types::container::pipe::platform::{
    NetworkSnapshot, PlatformStateHub, PowerSnapshot,
};
use kcats::types::container::List;
use kcats::types::Item;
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

uniffi::setup_scaffolding!();

static TOKIO_RT: Lazy<Runtime> =
    Lazy::new(|| Runtime::new().expect("Failed to initialize Tokio runtime"));

static DB_EVAL_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

const NOTIFY_MODULE_SRC: &str = include_str!("notify.kcats");
const NOTIFY_CURSOR_CONSUMER: &str = "subverse_notify_v1";
const NOTIFY_PREFS_KEY: &str = "notify_prefs_v1";
const NOTIFY_STEP_LIMIT: usize = 100_000;

const SUBVERSE_MODULE_TEMPLATE: &str = r#"[[local-peer [[spec [🔳 [association]]]
              [doc "Returns this SubverseNode's active libp2p peer handle."]
              [definition [__PEER_ASSOC__ association]]]]
  [new-stream [[spec [[[sized meta]] [pipe]]]
               [doc "Creates an append-only stream using ToS (title string or metadata association) as item #1."]
               [definition [[string?] 🛡️
                            [🗑️ [[type StreamMeta]] 🔀 [title] 🔀 assign]
                            [[[type] 🔍 ☯️] 🛡️ [🗑️ [type] [StreamMeta] first assign] when ▶️]
                            ⚖️ ▶️
                            [[share ✅]] 🔀 [metadata] 🔀 assign
                            local-peer 🔀 stream-open]]]]
  [new-weave [[spec [[[sized spec]] [association]]]
              [doc "Registers and launches a live Weave from a spec association ([[title ...] [inputs [...]] [outputs [...]] [local-input? ...] [program [ ... ]]])."]
              [definition [[[_subverse_op "new-weave"]] 🔀 [spec] 🔀 assign]]]]
  [weave-pipe [[spec [[[string weave-id]] [association]]]
               [doc "Pushes the interactive local-input pipe for weave-id or title onto ToS."]
               [definition [[[_subverse_op "weave-pipe"]] 🔀 [weave_id] 🔀 assign]]]]
  [photos [[spec [🔳 [list]]]
           [doc "Queries Image / Photo records from local GraphStore."]
           [definition [[[i? Image]] [i?] graph-query [[i] 🔍] 🚜 ▶️]]]]
  [images [[spec [🔳 [list]]]
           [doc "Queries Image records from local GraphStore."]
           [definition [photos]]]]
  [contacts [[spec [🔳 [list]]]
             [doc "Queries Person contacts from local GraphStore."]
             [definition [[[p? Person]] [p?] graph-query [[p] 🔍] 🚜 ▶️]]]]
  [identity [[spec [🔳 [list]]]
             [doc "Queries SubverseIdentity records from local GraphStore."]
             [definition [[[i? SubverseIdentity]] [i?] graph-query [[i] 🔍] 🚜 ▶️]]]]
  [vault [[spec [🔳 [association]]]
          [doc "Inspects this node's top-level Public Identity and Private Vault stream hierarchy."]
          [definition [[[_subverse_op "vault"]] association]]]]
  [weaves-db [[spec [🔳 [list]]]
              [doc "Queries persisted Weave records from local GraphStore."]
              [definition [[[w? Weave]] [w?] graph-query [[w] 🔍] 🚜 ▶️]]]]
  [schemas [[spec [🔳 [list]]]
            [doc "Lists loaded NodeType schemas in local GraphStore."]
            [definition [[[t? NodeType]] [[name t?.name] [description t?.description] [stream t?.stream_id]] graph-query]]]]
  [schema [[spec [[[string type-name]] [list]]]
           [doc "Inspects a NodeType schema definition by name (e.g. \"Image\" schema or \"Person\" schema)."]
           [definition [[[t? NodeType 1️⃣]] 🎒 [t?] graph-query [[t] 🔍] 🚜 ▶️]]]]
  [peers [[spec [🔳 [list]]]
          [doc "Lists currently connected libp2p PeerIds."]
          [definition [local-peer peer-peers]]]]
  [my-dh [[spec [🔳 [association]]]
          [doc "Returns this node's persistent X25519 Diffie-Hellman keypair."]
          [definition [__DH_ASSOC__ association]]]]
  [my-dh-pub [[spec [🔳 [association]]]
              [doc "Returns this node's public X25519 Diffie-Hellman key (secret stripped) for sharing."]
              [definition [my-dh [secret] unassign]]]]
  [peer-cards [[spec [🔳 [list]]]
               [doc "Fetches published PeerCard & DH public keys for connected peers from Kademlia DHT."]
               [definition [peers [["subverse-peer-card-v1:" 🔀 🔗 encode hashbytes local-peer 🔀 dht-get string read first association] [🗑️ 🔳] 🩹 ▶️] 🚜 ▶️ [📏 positive?] 🧲 ▶️]]]]
  [join-room [[spec [[[string room-id]] [association]]]
              [doc "Creates or joins a live P2P mesh group room weave (e.g. \"party\" join-room) and pushes its local-input Pipe onto ToS."]
              [definition [[[_subverse_op "join-room"]] 🔀 [room_id] 🔀 assign]]]]
  [send-to [[spec [[item [string target]] [association]]]
            [doc "Sends payload on ToS into target weave or group room on NoS (e.g. \"party\" \"Hi!\" send-to)."]
            [definition [[[_subverse_op "send-to"]] 🔀 [payload] 🔀 assign 🔀 [target] 🔀 assign]]]]
  [chat-pipe [[spec [[[string chat-id]] [association]]]
              [doc "Alias for weave-pipe: pushes the interactive local-input pipe for a chat weave onto ToS."]
              [definition [[[_subverse_op "chat-pipe"]] 🔀 [chat_id] 🔀 assign]]]]
  [bg [[spec [[item item] [association]]]
       [doc "Launches a Program (or parks an existing Task pipe) as a named background job in the workspace (e.g. \"pinger\" [ ... ] bg)."]
       [definition [[[_subverse_op "bg"]] 🔀 [arg1] 🔀 assign 🔀 [arg2] 🔀 assign]]]]
  [jobs [[spec [🔳 [association]]]
         [doc "Lists named background jobs running in this workspace and their live status."]
         [definition [[[_subverse_op "jobs"]] association]]]]
  [stop [[spec [[[string name]] [association]]]
         [doc "Halts and drops a named background job in this workspace (e.g. \"pinger\" stop)."]
         [definition [[[_subverse_op "stop"]] 🔀 [name] 🔀 assign]]]]
  [checkout [[spec [[[list items]] [association]]]
             [doc "Submits the ToS list of selected store items as an order and requests an invoice."]
             [definition [[[_subverse_op "checkout"]] 🔀 [items] 🔀 assign]]]]
  [notify-when [[spec [[program [string weave-id]] [association]]]
                [doc "Sets the kcats notification predicate quotation for a weave (e.g. \"party\" [\"pizza\" keywords] notify-when)."]
                [definition [[[_subverse_op "notify-when"]] 🔀 [predicate] 🔀 assign 🔀 [weave_id] 🔀 assign]]]]
  [reset-notify [[spec [[[string weave-id]] [association]]]
                 [doc "Resets a weave's notification policy to inherit its category default."]
                 [definition [[[_subverse_op "reset-notify"]] 🔀 [weave_id] 🔀 assign]]]]
  [notify-policy [[spec [[[string weave-id]] [association]]]
                  [doc "Pushes the effective notification predicate quotation for weave-id onto ToS."]
                  [definition [[[_subverse_op "notify-policy"]] 🔀 [weave_id] 🔀 assign]]]]
  [notify-default [[spec [[program [string category]] [association]]]
                   [doc "Sets the default notification predicate for a category (dm, group, merchant, agent, custom)."]
                   [definition [[[_subverse_op "notify-default"]] 🔀 [predicate] 🔀 assign 🔀 [category] 🔀 assign]]]]]"#;

/// Bidirectional callback interface implemented by Android (Kotlin) and iOS (Swift).
#[uniffi::export(with_foreign)]
pub trait PlatformHost: Send + Sync {
    fn network_state(&self) -> HostNetworkState;
    fn power_state(&self) -> HostPowerState;
    fn secure_get(&self, key: String) -> Option<Vec<u8>>;
    fn secure_set(&self, key: String, value: Vec<u8>) -> bool;
    fn set_multicast_lock(&self, enabled: bool);
    fn launch_payment_uri(&self, uri: String) -> bool;
    fn on_event(&self, event: NodeEvent);
}

const DEFAULT_ROLES: [&str; 4] = ["weaves", "contacts", "media", "settings"];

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

#[derive(Clone, Debug, PartialEq, Eq)]
struct StreamReadCap {
    stream_id: String,
    pubkey: [u8; 32],
    key: Option<[u8; 32]>,
    secret: Option<[u8; 32]>,
}

impl StreamReadCap {
    fn from_item(item: &Item) -> Option<Self> {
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
        let pubkey = entries.get("pubkey").and_then(extract_bytes_32)?;
        Some(Self {
            stream_id: sid,
            pubkey,
            key,
            secret,
        })
    }

    fn to_item(&self) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
        ];
        if let Some(ref k) = self.key {
            pairs.push((fit!("key"), k.to_vec().fit()));
        }
        if let Some(ref s) = self.secret {
            pairs.push((fit!("secret"), s.to_vec().fit()));
        }
        assoc::Association::derive_iter(pairs).fit()
    }

    fn to_watch_spec(&self, from_seq: u64, share: bool) -> Item {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), share.fit()),
        ];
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
struct StreamWriteCap {
    stream_id: String,
    pubkey: [u8; 32],
    key: [u8; 32],
    secret: [u8; 32],
    signing_secret: [u8; 32],
}

impl StreamWriteCap {
    fn from_item(item: &Item) -> Option<Self> {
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
        let signing_secret = entries
            .get("signing_secret")
            .and_then(extract_bytes_32)
            .or_else(|| {
                entries
                    .get("signing-key")
                    .and_then(|v| extract_assoc_entries(v))
                    .and_then(|e| e.get("secret").and_then(extract_bytes_32))
            })?;
        let (_, derived_pk) = signing_keypair_from_seed(&signing_secret);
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
        })
    }

    fn to_read_cap(&self) -> StreamReadCap {
        StreamReadCap {
            stream_id: self.stream_id.clone(),
            pubkey: self.pubkey,
            key: Some(self.key),
            secret: Some(self.secret),
        }
    }

    fn to_write_item(&self) -> Item {
        assoc::Association::derive_iter([
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("pubkey"), self.pubkey.to_vec().fit()),
            (fit!("key"), self.key.to_vec().fit()),
            (fit!("secret"), self.secret.to_vec().fit()),
            (fit!("signing_secret"), self.signing_secret.to_vec().fit()),
        ])
        .fit()
    }

    fn to_open_opts(&self) -> Item {
        let sk_assoc =
            assoc::Association::derive_iter([(fit!("secret"), self.signing_secret.to_vec().fit())])
                .fit();
        assoc::Association::derive_iter([
            (fit!("id"), self.stream_id.clone().fit()),
            (fit!("secret"), self.secret.to_vec().fit()),
            (fit!("signing-key"), sk_assoc),
            (fit!("encrypted"), true.fit()),
            (fit!("share"), true.fit()),
            (fit!("provide"), true.fit()),
        ])
        .fit()
    }
}

fn derive_write_cap_from_parts(secret: [u8; 32], signing_secret: [u8; 32]) -> StreamWriteCap {
    let (stream_id, key) = derive_stream_capability(&secret);
    let (_, pubkey) = signing_keypair_from_seed(&signing_secret);
    StreamWriteCap {
        stream_id,
        pubkey,
        key,
        secret,
        signing_secret,
    }
}

fn derive_directed_stream_secret(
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

#[derive(Clone)]
struct NodeKeys {
    root_seed: [u8; 32],
    was_fresh_seed: bool,
    root_sk: [u8; 32],
    root_pk: [u8; 32],
    root_id_bytes: [u8; 32],
    root_address: String,
    dh_secret: [u8; 32],
    dh_public: [u8; 32],
    dh_assoc: Item,
    author_sk: [u8; 32],
    author_pk: [u8; 32],
    vault_cap: StreamWriteCap,
}

impl NodeKeys {
    fn from_seed(root_seed: [u8; 32], was_fresh_seed: bool) -> Self {
        let root_sk_seed = hkdf_derive_32(&root_seed, b"subverse-root-ed25519-v1", b"keypair");
        let (root_sk, root_pk) = signing_keypair_from_seed(&root_sk_seed);

        let dh_seed = hkdf_derive_32(&root_seed, b"subverse-dh-seed-v1", b"x25519");
        let (dh_secret, dh_public) = dh_keypair_from_seed(&dh_seed);
        let dh_assoc = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("secret"), dh_secret.to_vec().fit()),
            (fit!("public"), dh_public.to_vec().fit()),
        ])
        .fit();

        let author_seed = hkdf_derive_32(&root_seed, b"subverse-author-ed25519-v1", b"signing-key");
        let (author_sk, author_pk) = signing_keypair_from_seed(&author_seed);

        let vault_secret = hkdf_derive_32(&root_seed, b"subverse-vault-v1", b"stream-secret");
        let vault_sk_seed = hkdf_derive_32(&root_seed, b"subverse-vault-v1", b"signing-key");
        let (vault_sk, _) = signing_keypair_from_seed(&vault_sk_seed);
        let vault_cap = derive_write_cap_from_parts(vault_secret, vault_sk);

        Self {
            root_seed,
            was_fresh_seed,
            root_sk,
            root_pk,
            root_id_bytes: [0u8; 32],
            root_address: String::new(),
            dh_secret,
            dh_public,
            dh_assoc,
            author_sk,
            author_pk,
            vault_cap,
        }
    }

    fn derive_role_cap(&self, role: &str) -> StreamWriteCap {
        let secret = hkdf_derive_32(&self.root_seed, b"subverse-vault-role-v1", role.as_bytes());
        derive_write_cap_from_parts(secret, self.author_sk)
    }

    fn derive_group_room_cap(&self, weave_id: &str) -> StreamWriteCap {
        let secret = hkdf_derive_32(
            &self.root_seed,
            b"subverse-group-stream-v1",
            weave_id.as_bytes(),
        );
        derive_write_cap_from_parts(secret, self.author_sk)
    }

    fn derive_peer_pair_caps(
        &self,
        peer_root: &str,
        peer_dh_pub: &[u8; 32],
        peer_author_pk: &[u8; 32],
    ) -> (StreamWriteCap, StreamReadCap) {
        let shared = dh_shared_secret(&self.dh_secret, peer_dh_pub);
        let out_sec = derive_directed_stream_secret(&shared, &self.root_address, peer_root);
        let my_out_cap = derive_write_cap_from_parts(out_sec, self.author_sk);

        let in_sec = derive_directed_stream_secret(&shared, peer_root, &self.root_address);
        let (in_sid, in_key) = derive_stream_capability(&in_sec);
        let peer_in_cap = StreamReadCap {
            stream_id: in_sid,
            pubkey: *peer_author_pk,
            key: Some(in_key),
            secret: Some(in_sec),
        };
        (my_out_cap, peer_in_cap)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeerContactInfo {
    root_address: String,
    device_name: String,
    dh_pubkey: [u8; 32],
    author_pubkey: [u8; 32],
    last_seen_ms: i64,
}

#[derive(Clone, Debug)]
struct RoomAdvertisement {
    room_id: String,
    cap: StreamReadCap,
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
    LocalDemo,
    Peer,
    Group,
    Custom,
}

impl WeaveKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::LocalDemo => "demo",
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
            _ => Self::LocalDemo,
        }
    }
}

struct WeaveInstance {
    summary: WeaveSummary,
    kind: WeaveKind,
    category: WeaveCategory,
    explicit_notify_policy: Option<String>,
    last_notify_error: Option<String>,
    room_id: Option<String>,
    peer_root: Option<String>,
    peer_dh_pub: Option<[u8; 32]>,
    peer_author_pk: Option<[u8; 32]>,
    input_caps: Vec<StreamReadCap>,
    output_caps: Vec<StreamWriteCap>,
    watched_inputs: HashMap<String, AbortHandle>,
    seen_msg_ids: HashSet<String>,
    program_item: Option<Item>,
    program_source: Option<String>,
    items: Vec<WeaveRecord>,
    local_input_pipe: Option<Handoff<Item>>,
    local_input_rx: Option<flume::Receiver<Item>>,
    task_handle: Option<Item>,
}

fn category_for_weave(weave_id: &str, kind: WeaveKind) -> WeaveCategory {
    if weave_id == "workspace" {
        return WeaveCategory::Workspace;
    }
    if weave_id == "llm" {
        return WeaveCategory::Agent;
    }
    if weave_id == "shoes" {
        return WeaveCategory::Merchant;
    }
    match kind {
        WeaveKind::Peer => WeaveCategory::Dm,
        WeaveKind::Group => WeaveCategory::Group,
        WeaveKind::Custom => WeaveCategory::Custom,
        WeaveKind::LocalDemo => WeaveCategory::Group,
    }
}

struct SessionInner {
    env: Environment,
    notify_dict: Dictionary,
    peer_assoc: Item,
    peer_id: String,
    device_name: String,
    public_identity: PublicIdentity,
    role_caps: HashMap<String, StreamWriteCap>,
    recorded_vault_roles: HashSet<String>,
    watched_system_streams: HashMap<String, AbortHandle>,
    media_index_pipe: Option<Item>,
    contacts: HashMap<String, PeerContactInfo>,
    known_peer_cards: HashMap<String, Vec<RoomAdvertisement>>,
    known_peer_card_bytes: HashMap<String, Vec<u8>>,
    peer_card_probe_times: HashMap<String, Instant>,
    last_peer_count: usize,
    weaves: HashMap<String, WeaveInstance>,
    weave_order: Vec<String>,
    handoff_labels: HashMap<usize, String>,
    watched_local_inputs: HashMap<String, AbortHandle>,
    jobs: BTreeMap<String, Item>,
    shipping_address: String,
    saved_relays: Vec<String>,
    history: Vec<HistoryEntry>,
    handles: HashMap<String, Item>,
    next_handle_seq: u64,
    next_msg_seq: u64,
    category_defaults: HashMap<WeaveCategory, String>,
    persisted_weave_policies: BTreeMap<String, String>,
    active_foreground_weave: Option<String>,
    total_notifications_emitted: u64,
    self_ref: Option<Weak<SubverseNode>>,
}

fn local_identity_list(guard: &SessionInner) -> Vec<String> {
    vec![
        guard.public_identity.address.clone(),
        guard.peer_id.clone(),
        "You".to_string(),
    ]
}

#[derive(uniffi::Object)]
pub struct SubverseNode {
    db_path: PathBuf,
    host: Arc<dyn PlatformHost>,
    state_hub: Arc<PlatformStateHub>,
    keys: NodeKeys,
    inner: Mutex<SessionInner>,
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
    let _g = DB_EVAL_LOCK.lock().unwrap();
    std::env::set_var("KCATS_DB", db_path);
    block_on_tokio(axiom::eval(env))
}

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

fn install_subverse_module(
    mut env: Environment,
    peer_assoc: &Item,
    dh_assoc: &Item,
) -> Environment {
    let module_src = SUBVERSE_MODULE_TEMPLATE
        .replace("__PEER_ASSOC__", &peer_assoc.emit())
        .replace("__DH_ASSOC__", &dh_assoc.emit());
    let mut builder = env.clone();
    let escaped = module_src.replace('\\', "\\\\").replace('"', "\\\"");
    let prog = format!(
        "dictionary \"{escaped}\" encode inscribe 🔀 🎁 [1️⃣ 🔗] 🎒 [modules] 🔀 update"
    );
    if serialize::parse_input(&mut builder, prog).is_ok() {
        let mut out = block_on_tokio(axiom::eval(builder));
        if let Some(top) = out.stack.pop_front() {
            if let Ok(mut dict) = Dictionary::try_derive(top) {
                dict.resolve();
                env.dictionary = dict;
            }
        }
    }
    env
}

/// Builds the read-only DB sandbox dictionary for notification predicates:
/// strips mutating/I/O/network/concurrency/sentinel words while retaining read-only
/// `graph-query`, `cypher`, `graph-fts`, `graph-activate`, `identity-status`, `timestamps`,
/// `photos`, `images`, `contacts`, `identity`, `weaves-db`, `schemas`, `schema`, and inscribes `notify.kcats`.
fn build_notify_dictionary(base_env: &Environment) -> Dictionary {
    let mut builder = base_env.clone();
    builder.stack = Default::default();
    builder.program = Default::default();
    let escaped = NOTIFY_MODULE_SRC
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    let revoked = "aead-seal animate attend cache cypher-write database decache \
        default-peer dht-get dht-put file-in file-out graph-edge graph-node \
        graph-stream graph-tombstone halt handoff peer-connect peer-peers \
        peer-relay peer-start peer-stop persist pipe-info platform random \
        receiver root-assign root-create root-revoke root-revoke-self sender \
        serversocket socket standard stream-chunk stream-create stream-freeze \
        stream-info stream-ingest stream-open stream-seal stream-share \
        stream-sync stream-unlock stream-watch timer vault \
        local-peer new-stream new-weave weave-pipe chat-pipe join-room \
        send-to bg jobs stop checkout notify-when reset-notify notify-policy \
        notify-default";
    let prog = format!(
        "dictionary [words] [[{revoked}] [resolve 🎁 unassign] 🪜 ▶️] update \
         \"{escaped}\" encode inscribe 🔀 🎁 [1️⃣ 🔗] 🎒 [modules] 🔀 update"
    );
    if serialize::parse_input(&mut builder, prog).is_ok() {
        let mut out = block_on_tokio(axiom::eval(builder));
        if let Some(top) = out.stack.pop_front() {
            if let Ok(mut dict) = Dictionary::try_derive(top) {
                dict.resolve();
                return dict;
            }
        }
    }
    base_env.dictionary.clone()
}

#[derive(Default, Serialize, Deserialize)]
struct NotifyPrefsV1 {
    #[serde(default)]
    category_defaults: BTreeMap<String, String>,
    #[serde(default)]
    weave_policies: BTreeMap<String, String>,
}

fn category_key(cat: WeaveCategory) -> &'static str {
    match cat {
        WeaveCategory::Workspace => "workspace",
        WeaveCategory::Dm => "dm",
        WeaveCategory::Group => "group",
        WeaveCategory::Merchant => "merchant",
        WeaveCategory::Agent => "agent",
        WeaveCategory::Custom => "custom",
    }
}

fn parse_category_key(raw: &str) -> Option<WeaveCategory> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "workspace" => Some(WeaveCategory::Workspace),
        "dm" | "peer" | "direct" => Some(WeaveCategory::Dm),
        "group" | "room" | "rooms" => Some(WeaveCategory::Group),
        "merchant" | "shop" => Some(WeaveCategory::Merchant),
        "agent" | "llm" | "assistant" => Some(WeaveCategory::Agent),
        "custom" | "weave" => Some(WeaveCategory::Custom),
        _ => None,
    }
}

fn default_predicate_for_category(cat: WeaveCategory) -> &'static str {
    match cat {
        WeaveCategory::Workspace | WeaveCategory::Custom => "[silent]",
        WeaveCategory::Dm
        | WeaveCategory::Group
        | WeaveCategory::Merchant
        | WeaveCategory::Agent => "[all]",
    }
}

fn default_category_defaults_map() -> HashMap<WeaveCategory, String> {
    let mut m = HashMap::new();
    for cat in [
        WeaveCategory::Workspace,
        WeaveCategory::Dm,
        WeaveCategory::Group,
        WeaveCategory::Merchant,
        WeaveCategory::Agent,
        WeaveCategory::Custom,
    ] {
        m.insert(cat, default_predicate_for_category(cat).to_string());
    }
    m
}

fn is_predicate_trivially_silent(pred: &str) -> bool {
    matches!(pred.trim(), "[silent]" | "[🔳]" | "[[]]")
}

fn item_to_predicate_source(item: &Item) -> String {
    match item {
        Item::Nothing => "[]".to_string(),
        Item::List(l) if l.is_empty() => "[]".to_string(),
        Item::Program(p) if List::derive((**p).clone()).is_empty() => "[]".to_string(),
        other => other.emit(),
    }
}

fn parse_notify_predicate_quotation(raw: &str) -> Result<(String, Item), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Notification predicate cannot be empty.".to_string());
    }
    let mut parsed = serialize::parse(trimmed.to_string()).map_err(|e| format!("{e:?}"))?;
    if parsed.is_empty() {
        return Err("Notification predicate cannot be empty.".to_string());
    }
    if trimmed == "[]" {
        return Ok(("[]".to_string(), List::default().fit()));
    }
    if trimmed.starts_with('[') && trimmed.ends_with(']') && parsed.len() == 1 {
        let prog_item = parsed.pop_front().unwrap_or(Item::Nothing);
        match prog_item {
            Item::Nothing => {
                return Ok((trimmed.to_string(), List::default().fit()));
            }
            Item::List(_) | Item::Program(_) => {
                return Ok((trimmed.to_string(), prog_item));
            }
            other => {
                return Ok((format!("[{trimmed}]"), List::derive_iter([other]).fit()));
            }
        }
    }
    Ok((format!("[{trimmed}]"), parsed.fit()))
}

fn effective_notify_predicate_for_weave(
    w: &WeaveInstance,
    category_defaults: &HashMap<WeaveCategory, String>,
) -> String {
    if w.category == WeaveCategory::Workspace {
        return "[silent]".to_string();
    }
    if let Some(ref explicit) = w.explicit_notify_policy {
        return explicit.clone();
    }
    category_defaults
        .get(&w.category)
        .cloned()
        .unwrap_or_else(|| default_predicate_for_category(w.category).to_string())
}

fn build_weave_summary(
    w: &WeaveInstance,
    category_defaults: &HashMap<WeaveCategory, String>,
) -> WeaveSummary {
    let mut s = w.summary.clone();
    let eff = effective_notify_predicate_for_weave(w, category_defaults);
    s.category = w.category;
    s.notify_inherited =
        w.category != WeaveCategory::Workspace && w.explicit_notify_policy.is_none();
    s.is_muted = w.category == WeaveCategory::Workspace || is_predicate_trivially_silent(&eff);
    s.notify_predicate = eff;
    s.last_notify_error = w.last_notify_error.clone();
    if let Some(Item::Task(ref t)) = w.task_handle {
        s.is_running = t.status_str() == "running";
    }
    s
}

fn sync_weave_notify_summary(
    w: &mut WeaveInstance,
    category_defaults: &HashMap<WeaveCategory, String>,
) {
    w.summary = build_weave_summary(w, category_defaults);
}

fn load_notify_prefs(
    host: &Arc<dyn PlatformHost>,
) -> (HashMap<WeaveCategory, String>, BTreeMap<String, String>) {
    let mut cat_map = default_category_defaults_map();
    let mut weave_map = BTreeMap::new();
    if let Some(raw) = host.secure_get(NOTIFY_PREFS_KEY.to_string()) {
        if let Ok(prefs) = serde_json::from_slice::<NotifyPrefsV1>(&raw) {
            for (k, v) in prefs.category_defaults {
                if let Some(cat) = parse_category_key(&k) {
                    if cat != WeaveCategory::Workspace {
                        if let Ok((canon, _)) = parse_notify_predicate_quotation(&v) {
                            cat_map.insert(cat, canon);
                        }
                    }
                }
            }
            for (wid, v) in prefs.weave_policies {
                if wid != "workspace" {
                    if let Ok((canon, _)) = parse_notify_predicate_quotation(&v) {
                        weave_map.insert(wid, canon);
                    }
                }
            }
        }
    }
    (cat_map, weave_map)
}

fn serialize_notify_prefs_bytes(guard: &SessionInner) -> Option<Vec<u8>> {
    let mut cat_out = BTreeMap::new();
    for (cat, pred) in &guard.category_defaults {
        if *cat != WeaveCategory::Workspace {
            cat_out.insert(category_key(*cat).to_string(), pred.clone());
        }
    }
    let prefs = NotifyPrefsV1 {
        category_defaults: cat_out,
        weave_policies: guard.persisted_weave_policies.clone(),
    };
    serde_json::to_vec(&prefs).ok()
}

fn extract_numeric_field(row: &BTreeMap<String, Item>, key: &str) -> Option<i64> {
    match row.get(key) {
        Some(Item::Int(n)) => Some(*n),
        Some(Item::Float(f)) => Some(f.round() as i64),
        _ => None,
    }
}

/// Resolves a numeric trust score for an incoming item's sender from local `GraphStore`.
/// Must be called only while `DB_EVAL_LOCK` is held and `KCATS_DB` is set.
fn resolve_sender_trust_locked_db(author_id: &str, author_name: &str) -> i64 {
    if author_id.trim().is_empty() && author_name.trim().is_empty() {
        return 0;
    }
    let params: Item = assoc::Association::derive_iter([
        (fit!("aid"), author_id.to_string().fit()),
        (fit!("name"), author_name.to_string().fit()),
    ])
    .fit();
    let mut best: i64 = 0;

    if let Ok(Item::List(rows)) = kcats_db::cypher(
        "MATCH (p:Person) WHERE p.name = $name OR p.id = $aid RETURN p.name AS n, p.trust AS t"
            .to_string()
            .fit(),
        params.clone(),
    ) {
        if !rows.is_empty() {
            best = best.max(1);
            for r in rows.iter() {
                if let Some(entries) = extract_assoc_entries(r) {
                    if let Some(t) = extract_numeric_field(&entries, "t") {
                        best = best.max(t);
                    }
                }
            }
        }
    }

    if let Ok(Item::List(rows)) = kcats_db::cypher(
        "MATCH (s:SubverseIdentity) WHERE s.address = $aid OR s.display_name = $name RETURN s.trust AS t"
            .to_string()
            .fit(),
        params.clone(),
    ) {
        for r in rows.iter() {
            if let Some(entries) = extract_assoc_entries(r) {
                if let Some(t) = extract_numeric_field(&entries, "t") {
                    best = best.max(t);
                }
            }
        }
    }

    if let Ok(Item::List(rows)) = kcats_db::cypher(
        "MATCH ()-[r:trusts|knows]->(x) WHERE x.name = $name OR x.address = $aid OR x.id = $aid RETURN r.trust AS t, r.weight AS w"
            .to_string()
            .fit(),
        params,
    ) {
        if !rows.is_empty() {
            best = best.max(1);
            for r in rows.iter() {
                if let Some(entries) = extract_assoc_entries(r) {
                    if let Some(t) = extract_numeric_field(&entries, "t") {
                        best = best.max(t);
                    }
                    if let Some(w) = extract_numeric_field(&entries, "w") {
                        best = best.max(w);
                    }
                }
            }
        }
    }

    best
}

fn build_mentions_list(identity: &PublicIdentity) -> Item {
    let mut seen: Vec<String> = Vec::new();
    let mut push_unique = |cand: &str| {
        let clean = cand.trim();
        if !clean.is_empty() && !seen.iter().any(|x| x.eq_ignore_ascii_case(clean)) {
            seen.push(clean.to_string());
        }
    };
    push_unique(&identity.display_name);
    if let Some(first_word) = identity.display_name.split_whitespace().next() {
        push_unique(first_word);
    }
    push_unique(&identity.handle);
    if let Some(stripped) = identity.handle.strip_prefix('@') {
        push_unique(stripped);
    }
    List::derive_iter(seen.into_iter().map(|s| -> Item { s.fit() })).fit()
}

#[allow(clippy::too_many_arguments)]
fn eval_notify_predicate_sync(
    db_path: &Path,
    notify_dict: &Dictionary,
    identity: &PublicIdentity,
    weave_id: &str,
    weave_title: &str,
    category: WeaveCategory,
    is_anonymous: bool,
    predicate_src: &str,
    item: &Item,
    net: &HostNetworkState,
    power: &HostPowerState,
) -> Result<Option<(Option<String>, Option<String>, bool)>, String> {
    let (_canon, pred_item) = parse_notify_predicate_quotation(predicate_src)?;
    let item_entries = extract_assoc_entries(item);
    let author_id = item_entries
        .as_ref()
        .and_then(|e| e.get("author_id").and_then(item_as_str))
        .unwrap_or_default();
    let author_name = item_entries
        .as_ref()
        .and_then(|e| {
            e.get("author_name")
                .or_else(|| e.get("author"))
                .or_else(|| e.get("sender"))
                .and_then(item_as_str)
        })
        .unwrap_or_default();

    let _db_guard = DB_EVAL_LOCK.lock().unwrap();
    std::env::set_var("KCATS_DB", db_path);

    let sender_trust = resolve_sender_trust_locked_db(&author_id, &author_name);
    let ctx = assoc::Association::derive_iter([
        (fit!("weave_id"), weave_id.to_string().fit()),
        (fit!("title"), weave_title.to_string().fit()),
        (fit!("category"), category_key(category).to_string().fit()),
        (fit!("anonymous?"), is_anonymous.fit()),
        (fit!("mentions"), build_mentions_list(identity)),
        (fit!("my_address"), identity.address.clone().fit()),
        (fit!("sender_trust"), Item::Int(sender_trust)),
        (fit!("network"), to_net_snapshot(net).to_item()),
        (fit!("power"), to_power_snapshot(power).to_item()),
    ])
    .fit();

    let mut env = Environment {
        stack: Default::default(),
        program: Default::default(),
        dictionary: notify_dict.clone(),
    };
    env.stack.push_front(ctx);
    env.stack.push_front(item.clone());
    env.stack.push_front(pred_item);
    serialize::parse_input(&mut env, "▶️".to_string()).map_err(|e| format!("{e:?}"))?;

    let done = block_on_tokio(axiom::eval_with_limit(env, NOTIFY_STEP_LIMIT))
        .map_err(|e| format!("{e:?}"))?;

    let Some(tos) = done.stack.front() else {
        return Ok(None);
    };
    if let Item::Error(err) = tos {
        return Err(format!("{err:?}"));
    }
    if !axiom::is_truthy(tos) {
        return Ok(None);
    }
    if let Some(entries) = extract_assoc_entries(tos) {
        let is_notif = entries
            .get("type")
            .and_then(item_as_str)
            .map(|t| t.eq_ignore_ascii_case("notification"))
            .unwrap_or(false);
        if is_notif {
            let title_opt = entries
                .get("title")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());
            let body_opt = entries
                .get("body")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());
            let urgent = entries
                .get("urgent?")
                .map(mapper::item_as_bool)
                .unwrap_or(false);
            return Ok(Some((title_opt, body_opt, urgent)));
        }
    }
    Ok(Some((None, None, false)))
}

fn message_body_for_notification(db_path: &Path, item: &Item) -> String {
    if let Some(entries) = extract_assoc_entries(item) {
        let is_msg = entries
            .get("type")
            .and_then(item_as_str)
            .map(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"))
            .unwrap_or(false);
        if is_msg {
            if let Some(content) = entries.get("content") {
                return preview_summary_for_item(db_path, content);
            }
        }
    }
    preview_summary_for_item(db_path, item)
}

fn maybe_evaluate_and_emit_notification(
    node: &SubverseNode,
    weave_id: &str,
    item: &Item,
    default_body: &str,
    timestamp_ms: i64,
) {
    let snapshot = {
        let guard = node.inner.lock().unwrap();
        if guard.active_foreground_weave.as_deref() == Some(weave_id) {
            return;
        }
        let Some(w) = guard.weaves.get(weave_id) else {
            return;
        };
        if w.category == WeaveCategory::Workspace {
            return;
        }
        let entries_opt = extract_assoc_entries(item);
        let author_id = entries_opt
            .as_ref()
            .and_then(|e| e.get("author_id").and_then(item_as_str))
            .unwrap_or_default();
        if !author_id.is_empty() && local_identity_list(&guard).contains(&author_id) {
            return;
        }
        let eff = effective_notify_predicate_for_weave(w, &guard.category_defaults);
        if is_predicate_trivially_silent(&eff) {
            return;
        }
        let sender_name = entries_opt.as_ref().and_then(|e| {
            e.get("author_name")
                .or_else(|| e.get("author"))
                .or_else(|| e.get("sender"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
        });
        (
            guard.notify_dict.clone(),
            guard.public_identity.clone(),
            w.summary.title.clone(),
            w.summary.avatar_glyph.clone(),
            w.category,
            w.summary.is_anonymous,
            eff,
            sender_name,
        )
    };

    let (
        notify_dict,
        identity,
        weave_title,
        avatar_glyph,
        category,
        is_anonymous,
        effective_pred,
        sender_name,
    ) = snapshot;

    let net = node.host.network_state();
    let pow = node.host.power_state();
    let res = eval_notify_predicate_sync(
        &node.db_path,
        &notify_dict,
        &identity,
        weave_id,
        &weave_title,
        category,
        is_anonymous,
        &effective_pred,
        item,
        &net,
        &pow,
    );

    match res {
        Ok(Some((title_opt, body_opt, urgent))) => {
            {
                let mut guard = node.inner.lock().unwrap();
                if let Some(w) = guard.weaves.get_mut(weave_id) {
                    w.last_notify_error = None;
                }
                guard.total_notifications_emitted += 1;
            }
            let title = title_opt.unwrap_or_else(|| match (&sender_name, category) {
                (Some(s), WeaveCategory::Group) => format!("{s} in {weave_title}"),
                _ => weave_title.clone(),
            });
            let body = body_opt.unwrap_or_else(|| default_body.to_string());
            node.host.on_event(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: weave_id.to_string(),
                    weave_title,
                    avatar_glyph,
                    category,
                    sender_name,
                    title,
                    body,
                    urgent,
                    timestamp_ms,
                },
            });
        }
        Ok(None) => {
            let mut guard = node.inner.lock().unwrap();
            if let Some(w) = guard.weaves.get_mut(weave_id) {
                w.last_notify_error = None;
            }
        }
        Err(err_msg) => {
            let changed = {
                let mut guard = node.inner.lock().unwrap();
                if let Some(w) = guard.weaves.get_mut(weave_id) {
                    let prev = w.last_notify_error.as_deref() != Some(err_msg.as_str());
                    w.last_notify_error = Some(err_msg);
                    prev
                } else {
                    false
                }
            };
            if changed {
                node.host.on_event(NodeEvent::WeaveUpdated {
                    weave_id: weave_id.to_string(),
                });
            }
        }
    }
}

fn peer_card_dht_key(peer_id: &str) -> Vec<u8> {
    let mut h = Sha256::new();
    h.update(b"subverse-peer-card-v1:");
    h.update(peer_id.as_bytes());
    h.finalize().to_vec()
}

/// Generates a tiny valid uncompressed PNG (`w x h` RGB gradient) with zero external image crates.
fn make_gradient_png(w: u32, h: u32, r0: u8, g0: u8, b0: u8) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn adler32(bytes: &[u8]) -> u32 {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &x in bytes {
            a = (a + x as u32) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }

    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(tag);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }

    let mut raw_scanlines = Vec::with_capacity(((w * 3 + 1) * h) as usize);
    for y in 0..h {
        raw_scanlines.push(0u8); // filter = None
        for x in 0..w {
            let r = r0.saturating_add(((x * 60) / w.max(1)) as u8);
            let g = g0.saturating_add(((y * 60) / h.max(1)) as u8);
            let b = b0.saturating_add((((x + y) * 35) / (w + h).max(1)) as u8);
            raw_scanlines.push(r);
            raw_scanlines.push(g);
            raw_scanlines.push(b);
        }
    }

    // Zlib stream with uncompressed Deflate blocks (max 65535 bytes per block)
    let mut zlib = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw_scanlines.chunks(65_535).collect();
    for (i, ch) in chunks.iter().enumerate() {
        let is_last = i + 1 == chunks.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len = ch.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(ch);
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// Creates a granular encrypted stream on `peer_assoc`, puts `items` into it, and returns
/// `(stream_pipe, stream_id_str, pubkey_bytes_32, key_bytes_32_opt)`.
fn create_populated_stream(
    peer_assoc: &Item,
    share_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    let opts = assoc::Association::derive_iter([
        (fit!("share"), share_dht.fit()),
        (fit!("provide"), share_dht.fit()),
    ])
    .fit();

    let pipe_item = block_on_tokio(kcats_p2p::stream_open(peer_assoc.clone(), opts).into_future())
        .map_err(|e| format!("stream_open failed: {e:?}"))?;

    let Item::StreamIn(ref stream_in) = pipe_item else {
        return Err("expected StreamIn pipe".to_string());
    };

    for it in items {
        block_on_tokio(stream_in.put(it.clone()).into_future())
            .map_err(|e| format!("stream put failed: {e:?}"))?;
    }

    let info = kcats_p2p::stream_info(pipe_item.clone())
        .map_err(|e| format!("stream_info failed: {e:?}"))?;
    let info_entries = extract_assoc_entries(&info).ok_or("invalid stream_info")?;
    let sid = info_entries
        .get("id")
        .and_then(item_as_str)
        .ok_or("missing stream id")?;
    let pubkey = match info_entries.get("pubkey") {
        Some(Item::Bytes(b)) => b.to_vec(),
        _ => Vec::new(),
    };
    let key = match info_entries.get("key") {
        Some(Item::Bytes(b)) => Some(b.to_vec()),
        _ => None,
    };

    Ok((pipe_item, sid, pubkey, key))
}

fn build_image_and_blob_stream(
    peer_assoc: &Item,
    local_index_pipe: Option<&Item>,
    filename: &str,
    caption: &str,
    author: &str,
    evening_tag: Option<&str>,
    mime_type: &str,
    width: u32,
    height: u32,
    reshare: bool,
    image_bytes: Vec<u8>,
) -> Result<Item, String> {
    let sha_hex = hex::encode(Sha256::digest(&image_bytes));
    let short_sha = &sha_hex[..12];
    let byte_len = image_bytes.len() as i64;

    let blob_record = assoc::Association::derive_iter([
        (fit!("type"), fit!("Blob")),
        (fit!("id"), format!("blob_{short_sha}").fit()),
        (fit!("sha256"), sha_hex.clone().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("data"), image_bytes.fit()),
    ])
    .fit();

    let (_blob_pipe, blob_sid, blob_pk, blob_key_opt) =
        create_populated_stream(peer_assoc, true, &[blob_record])?;

    let fmt_str = mime_type
        .split('/')
        .nth(1)
        .unwrap_or("jpeg")
        .to_lowercase();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), "Image".to_string().fit()),
        (fit!("id"), format!("image_{short_sha}").fit()),
        (fit!("name"), filename.to_string().fit()),
        (fit!("filename"), filename.to_string().fit()),
        (fit!("caption"), caption.to_string().fit()),
        (fit!("format"), fmt_str.fit()),
        (fit!("width"), Item::Int(width as i64)),
        (fit!("height"), Item::Int(height as i64)),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("sha256"), sha_hex.fit()),
        (fit!("author"), author.to_string().fit()),
        (fit!("blob_stream_id"), blob_sid.fit()),
        (fit!("blob_pubkey"), blob_pk.fit()),
        (fit!("reshare?"), reshare.fit()),
    ];
    if let Some(ev) = evening_tag {
        pairs.push((fit!("evening"), ev.to_string().fit()));
    }
    if reshare {
        if let Some(k) = blob_key_opt {
            pairs.push((fit!("blob_key"), k.fit()));
        }
    }

    let img_item: Item = assoc::Association::derive_iter(pairs).fit();

    if let Some(Item::StreamIn(idx_pipe)) = local_index_pipe {
        let _ = block_on_tokio(idx_pipe.put(img_item.clone()).into_future());
    }

    Ok(img_item)
}

fn seed_demo_images_if_empty(
    db_path: &Path,
    base_env: &Environment,
    peer_assoc: &Item,
    local_index_pipe: Option<&Item>,
) {
    let mut check_env = base_env.clone();
    if serialize::parse_input(&mut check_env, "photos 📏".to_string()).is_ok() {
        let checked = eval_with_scoped_db(db_path, check_env);
        if let Some(Item::Int(n)) = checked.stack.front() {
            if *n > 0 {
                return;
            }
        }
    }

    let specs = [
        ("string_lights.png", "Backyard String Lights", "Alice", Some("Sat Night"), true, (40, 85, 170)),
        ("wood_pizza.png", "Wood-Fired Pizza", "Bob", Some("Sat Night"), true, (175, 75, 40)),
        ("patio_toast.png", "Patio Toast", "You", Some("Sat Night"), true, (150, 115, 35)),
        ("karaoke_duet.png", "Karaoke Duet", "Alice", Some("Sat Night"), false, (125, 50, 150)),
        ("morning_espresso.png", "Sunday Morning Espresso", "Bob", Some("Sun Morning"), true, (45, 130, 95)),
    ];

    for (fname, caption, author, evening, reshare, (r, g, b)) in specs {
        let png = make_gradient_png(48, 48, r, g, b);
        let _ = build_image_and_blob_stream(
            peer_assoc,
            local_index_pipe,
            fname,
            caption,
            author,
            evening,
            "image/png",
            48,
            48,
            reshare,
            png,
        );
    }
}

fn is_crypto_bytes_key(k: &str) -> bool {
    matches!(
        k,
        "blob_pubkey" | "blob_key" | "contact_pubkey" | "contact_key" | "pubkey" | "key"
    )
}

fn key_item_from_str(k: &str) -> assoc::KeyItem {
    assoc::KeyItem::try_derive(k).unwrap_or_else(|_| assoc::KeyItem::String(k.to_string()))
}

fn normalize_wire_item(item: Item) -> Item {
    match item {
        Item::Assoc(a) => {
            let pairs: Vec<(assoc::KeyItem, Item)> = a
                .iter()
                .map(|(k, v)| {
                    let key_str = mapper::key_to_string(k);
                    let nv = if is_crypto_bytes_key(&key_str) {
                        mapper::resolve_bytes_32_field(v)
                            .map(|b| b.to_vec().fit())
                            .unwrap_or_else(|| normalize_wire_item(v.clone()))
                    } else {
                        normalize_wire_item(v.clone())
                    };
                    (k.clone(), nv)
                })
                .collect();
            assoc::Association::derive_iter(pairs).fit()
        }
        Item::List(l) => {
            if l.is_empty() {
                return Item::List(l);
            }
            let as_list = Item::List(l.clone());
            if let Some(entries) = extract_assoc_entries(&as_list) {
                if entries.keys().any(|k| is_crypto_bytes_key(k.as_str())) {
                    let pairs: Vec<(assoc::KeyItem, Item)> = entries
                        .into_iter()
                        .map(|(k, v)| {
                            let ki = key_item_from_str(&k);
                            let nv = if is_crypto_bytes_key(&k) {
                                mapper::resolve_bytes_32_field(&v)
                                    .map(|b| b.to_vec().fit())
                                    .unwrap_or_else(|| normalize_wire_item(v))
                            } else {
                                normalize_wire_item(v)
                            };
                            (ki, nv)
                        })
                        .collect();
                    return assoc::Association::derive_iter(pairs).fit();
                }
            }
            let elems: Vec<Item> = l.iter().cloned().map(normalize_wire_item).collect();
            List::derive_iter(elems).fit()
        }
        other => other,
    }
}

/// Serializes a stack `Item` for transmission into a conversation:
/// - Rejects local/ephemeral non-stream pipes (`Watch`, `Handoff`, sockets, timers, errors).
/// - Serializes `StreamIn` / `StreamOut` as `[[type Stream] [id <32-byte Bytes>] [pubkey <32-byte Bytes>] [key <optional 32-byte Bytes>]]`
///   so remote peers can verify heads and `stream-sync` metadata (item #1) + items into their `subverse.db`.
fn serialize_for_conversation(item: Item) -> Result<Item, String> {
    if is_non_stream_pipe(&item) {
        return Err(
            "Non-stream pipes are local handles and cannot be sent into a conversation."
                .to_string(),
        );
    }
    match item {
        Item::StreamIn(ref s) => serialize_stream_capability(&item, &s.stream_id, s.id_bytes_32()),
        Item::StreamOut(ref s) => serialize_stream_capability(&item, &s.stream_id, s.id_bytes_32()),
        other => Ok(normalize_wire_item(other)),
    }
}

fn serialize_stream_capability(
    pipe_item: &Item,
    stream_id: &str,
    id_bytes_opt: Option<[u8; 32]>,
) -> Result<Item, String> {
    let id_bytes =
        id_bytes_opt.ok_or_else(|| format!("Stream '{stream_id}' does not have a 32-byte ID"))?;
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Stream")),
        (fit!("id"), id_bytes.to_vec().fit()),
    ];
    if let Ok(info) = kcats_p2p::stream_info(pipe_item.clone()) {
        if let Some(entries) = extract_assoc_entries(&info) {
            if let Some(pk) = entries.get("pubkey") {
                pairs.push((fit!("pubkey"), pk.clone()));
            }
            if let Some(k) = entries.get("key") {
                pairs.push((fit!("key"), k.clone()));
            }
        }
    }
    Ok(assoc::Association::derive_iter(pairs).fit())
}

/// Syncs a single stream capability with short bounded retry/backoff when initial DHT/relay lookup has not converged yet.
async fn sync_stream_spec_with_retry(
    peer_assoc: &Item,
    db_path: &Path,
    sid: &str,
    spec: Item,
    skip_if_nonempty: bool,
) {
    if skip_if_nonempty && read_stream_with_frontier(db_path, sid).1 > 0 {
        return;
    }
    for attempt in 0..3 {
        let res = kcats_p2p::stream_sync(peer_assoc.clone(), spec.clone())
            .into_future()
            .await;
        if res.is_ok() && read_stream_with_frontier(db_path, sid).1 > 0 {
            return;
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(150 * (attempt as u64 + 1))).await;
        }
    }
}

async fn sync_capability_with_retry(
    peer_assoc: &Item,
    db_path: &Path,
    sid: String,
    pk_bytes: [u8; 32],
    key_bytes_opt: Option<[u8; 32]>,
    skip_if_nonempty: bool,
) {
    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.clone().fit()),
        (fit!("pubkey"), pk_bytes.to_vec().fit()),
        (fit!("timeout-ms"), Item::Int(5000)),
    ];
    if let Some(k) = key_bytes_opt {
        spec_pairs.push((fit!("key"), k.to_vec().fit()));
    }
    let spec = assoc::Association::derive_iter(spec_pairs).fit();
    sync_stream_spec_with_retry(peer_assoc, db_path, &sid, spec, skip_if_nonempty).await;
}

/// Syncs any remote stream capabilities referenced inside `item` into this node's `GraphStore`!
async fn sync_referenced_streams_recursively(
    peer_assoc: &Item,
    db_path: &Path,
    item: &Item,
    depth: u8,
) {
    if depth > 5 {
        return;
    }
    if let Item::List(l) = item {
        if extract_assoc_entries(item).is_none() {
            for elem in l.iter() {
                Box::pin(sync_referenced_streams_recursively(
                    peer_assoc,
                    db_path,
                    elem,
                    depth + 1,
                ))
                .await;
            }
            return;
        }
    }

    let Some(entries) = extract_assoc_entries(item) else {
        return;
    };

    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();

    // 1. Outer `[type Stream]` capability
    if t == "stream" {
        if let (Some(sid), Some(pk)) = (
            entries
                .get("stream_id")
                .or_else(|| entries.get("id"))
                .and_then(mapper::resolve_stream_id_field),
            entries.get("pubkey").and_then(mapper::resolve_bytes_32_field),
        ) {
            let key_opt = entries.get("key").and_then(mapper::resolve_bytes_32_field);
            sync_capability_with_retry(peer_assoc, db_path, sid.clone(), pk, key_opt, false).await;

            // Recursively sync any blob_stream_id / contact_stream_id inside the newly synced stream items!
            let inner_items = if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                shared
                    .lock()
                    .map(|g| kcats_db::read_stream_items_from_store(&g, &sid))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            for inner in &inner_items {
                Box::pin(sync_referenced_streams_recursively(
                    peer_assoc,
                    db_path,
                    inner,
                    depth + 1,
                ))
                .await;
            }
        }
    }

    // 2. `Image` binary `blob_stream_id`
    if mapper::resolve_blob_bytes(db_path, &entries).is_none() {
        if let (Some(blob_sid), Some(blob_pk)) = (
            entries
                .get("blob_stream_id")
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("blob_pubkey")
                .and_then(mapper::resolve_bytes_32_field),
        ) {
            let blob_key = entries
                .get("blob_key")
                .and_then(mapper::resolve_bytes_32_field);
            sync_capability_with_retry(peer_assoc, db_path, blob_sid, blob_pk, blob_key, true)
                .await;
        }
    }

    // 3. `Person` decomposed `contact_stream_id`
    if let (Some(c_sid), Some(c_pk)) = (
        entries
            .get("contact_stream_id")
            .and_then(mapper::resolve_stream_id_field),
        entries
            .get("contact_pubkey")
            .and_then(mapper::resolve_bytes_32_field),
    ) {
        let c_key = entries
            .get("contact_key")
            .and_then(mapper::resolve_bytes_32_field);
        sync_capability_with_retry(peer_assoc, db_path, c_sid, c_pk, c_key, false).await;
    }

    // 4. Nested association / list values (e.g. `[photo [[type Image] [blob_stream_id ...]]]`)
    for (k, v) in &entries {
        if !is_crypto_bytes_key(k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
            Box::pin(sync_referenced_streams_recursively(
                peer_assoc,
                db_path,
                v,
                depth + 1,
            ))
            .await;
        }
    }
}

fn collect_unresolved_blob_streams(
    db_path: &Path,
    item: &Item,
    out: &mut Vec<String>,
    depth: u8,
) {
    if depth > 5 {
        return;
    }
    if let Item::List(l) = item {
        if extract_assoc_entries(item).is_none() {
            for elem in l.iter() {
                collect_unresolved_blob_streams(db_path, elem, out, depth + 1);
            }
            return;
        }
    }
    let Some(entries) = extract_assoc_entries(item) else {
        return;
    };
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if t == "stream" {
        if let Some(sid) = entries
            .get("stream_id")
            .or_else(|| entries.get("id"))
            .and_then(mapper::resolve_stream_id_field)
        {
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                if let Ok(guard) = shared.lock() {
                    let inner_items = kcats_db::read_stream_items_from_store(&guard, &sid);
                    drop(guard);
                    for inner in &inner_items {
                        collect_unresolved_blob_streams(db_path, inner, out, depth + 1);
                    }
                }
            }
        }
    }
    if let Some(blob_sid) = entries
        .get("blob_stream_id")
        .and_then(mapper::resolve_stream_id_field)
        .filter(|s| !s.is_empty())
    {
        if mapper::resolve_blob_bytes(db_path, &entries).is_none() && !out.contains(&blob_sid) {
            out.push(blob_sid);
        }
    }
    for (k, v) in &entries {
        if !is_crypto_bytes_key(k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
            collect_unresolved_blob_streams(db_path, v, out, depth + 1);
        }
    }
}

fn default_chat_weaver_program() -> Item {
    serialize::parse(
        "[[✅] [🗑️ 👥 [inputs] 🔍 [📤] 🚜 ▶️ [display] 🔍 🔀 [📮] 🪜 ▶️ 🗑️] ⏳ ▶️]".to_string(),
    )
    .ok()
    .and_then(|mut l| l.pop_front())
    .unwrap_or_default()
}

fn contains_ephemeral_item(item: &Item) -> bool {
    if is_non_stream_pipe(item) {
        return true;
    }
    match item {
        Item::List(l) => l.iter().any(contains_ephemeral_item),
        Item::Program(p) => List::derive((**p).clone()).iter().any(contains_ephemeral_item),
        Item::Assoc(a) => a.iter().any(|(_, v)| contains_ephemeral_item(v)),
        _ => false,
    }
}

fn register_read_cap_in_store(db_path: &Path, cap: &StreamReadCap) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    let mut promoted = 0usize;
    let frontier = {
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
        if store
            .ensure_stream_with_auth(&cap.stream_id, &cap.pubkey, "stream", true, "ed25519", None)
            .is_err()
        {
            return 0;
        }
        if cap.key.is_some() || cap.secret.is_some() {
            let _ = store.put_keyring(&cap.stream_id, None, cap.key.as_ref(), cap.secret.as_ref());
            if let Some(ref k) = cap.key {
                promoted = store.unlock_stream(&cap.stream_id, k).unwrap_or(0);
            }
        }
        store.contiguous_readable_seq(&cap.stream_id).unwrap_or(0)
    };
    if promoted > 0 {
        kcats_db::notify_local_stream(db_path, &cap.stream_id);
    }
    frontier
}

fn register_write_cap_in_store(db_path: &Path, cap: &StreamWriteCap) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    let (frontier, promoted) = {
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
        if store
            .ensure_stream_with_auth(&cap.stream_id, &cap.pubkey, "stream", true, "ed25519", None)
            .is_err()
        {
            return 0;
        }
        let _ = store.put_keyring(
            &cap.stream_id,
            Some(&cap.signing_secret),
            Some(&cap.key),
            Some(&cap.secret),
        );
        let promoted = store.unlock_stream(&cap.stream_id, &cap.key).unwrap_or(0);
        let frontier = store.contiguous_readable_seq(&cap.stream_id).unwrap_or(0);
        (frontier, promoted)
    };
    if promoted > 0 {
        kcats_db::notify_local_stream(db_path, &cap.stream_id);
    }
    frontier
}

fn read_stream_with_frontier(db_path: &Path, stream_id: &str) -> (Vec<Item>, u64) {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return (Vec::new(), 0);
    };
    let Ok(store) = shared.lock() else {
        return (Vec::new(), 0);
    };
    let frontier = store.contiguous_readable_seq(stream_id).unwrap_or(0);
    if frontier == 0 {
        return (Vec::new(), 0);
    }
    let items = kcats_db::read_stream_items_from_store(&store, stream_id);
    (items, frontier)
}

fn stream_tree_size_in_store(db_path: &Path, stream_id: &str) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    let Ok(store) = shared.lock() else {
        return 0;
    };
    store.stream_info(stream_id).map(|i| i.tree_size).unwrap_or(0)
}

async fn put_items_to_write_stream_async(
    peer_assoc: &Item,
    cap: &StreamWriteCap,
    items: &[Item],
) -> Result<(), String> {
    if items.is_empty() {
        return Ok(());
    }
    let pipe_item = kcats_p2p::stream_open(peer_assoc.clone(), cap.to_open_opts())
        .into_future()
        .await
        .map_err(|e| format!("stream_open '{}' failed: {e:?}", cap.stream_id))?;
    let Item::StreamIn(stream_in) = pipe_item else {
        return Err("expected StreamIn pipe".to_string());
    };
    for it in items {
        stream_in
            .put(it.clone())
            .into_future()
            .await
            .map_err(|e| format!("stream put '{}' failed: {e:?}", cap.stream_id))?;
    }
    Ok(())
}

async fn flush_pending_writes_async(peer_assoc: &Item, writes: Vec<(StreamWriteCap, Vec<Item>)>) {
    for (cap, items) in writes {
        if let Err(e) = put_items_to_write_stream_async(peer_assoc, &cap, &items).await {
            eprintln!("SUBVERSE STREAM WRITE ERR: {e}");
        }
    }
}

fn flush_pending_writes_sync(peer_assoc: &Item, writes: Vec<(StreamWriteCap, Vec<Item>)>) {
    if writes.is_empty() {
        return;
    }
    block_on_tokio(flush_pending_writes_async(peer_assoc, writes));
}

fn build_vault_stream_item(role: &str, cap: &StreamWriteCap) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("VaultStream")),
        (fit!("id"), format!("vault_role_{role}").fit()),
        (fit!("name"), role.to_string().fit()),
        (fit!("role"), role.to_string().fit()),
        (fit!("stream_id"), cap.stream_id.clone().fit()),
        (fit!("pubkey"), cap.pubkey.to_vec().fit()),
        (fit!("key"), cap.key.to_vec().fit()),
        (fit!("secret"), cap.secret.to_vec().fit()),
        (fit!("signing_secret"), cap.signing_secret.to_vec().fit()),
    ])
    .fit()
}

fn build_settings_item(shipping_address: &str, saved_relays: &[String]) -> Item {
    let relay_list: List = saved_relays.iter().map(|r| r.clone().fit()).collect();
    assoc::Association::derive_iter([
        (fit!("type"), fit!("NodeSettings")),
        (fit!("id"), fit!("settings_main")),
        (fit!("name"), fit!("Settings")),
        (fit!("shipping_address"), shipping_address.to_string().fit()),
        (fit!("relays"), relay_list.fit()),
    ])
    .fit()
}

fn build_peer_contact_item(c: &PeerContactInfo) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("PeerContact")),
        (fit!("id"), format!("peer_contact_{}", c.root_address).fit()),
        (fit!("name"), c.device_name.clone().fit()),
        (fit!("root_address"), c.root_address.clone().fit()),
        (fit!("device_name"), c.device_name.clone().fit()),
        (fit!("dh_pubkey"), c.dh_pubkey.to_vec().fit()),
        (fit!("author_pubkey"), c.author_pubkey.to_vec().fit()),
        (fit!("last_seen_ms"), Item::Int(c.last_seen_ms)),
    ])
    .fit()
}

fn build_weave_spec_item(
    summary: &WeaveSummary,
    kind: WeaveKind,
    room_id: Option<&str>,
    peer_root: Option<&str>,
    peer_dh_pub: Option<&[u8; 32]>,
    peer_author_pk: Option<&[u8; 32]>,
    input_caps: &[StreamReadCap],
    output_caps: &[StreamWriteCap],
    program_item: Option<&Item>,
    explicit_notify_policy: Option<&str>,
) -> Item {
    let inputs_list: List = input_caps.iter().map(StreamReadCap::to_item).collect();
    let outputs_list: List = output_caps.iter().map(StreamWriteCap::to_write_item).collect();
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Weave")),
        (fit!("id"), summary.weave_id.clone().fit()),
        (fit!("name"), summary.title.clone().fit()),
        (fit!("title"), summary.title.clone().fit()),
        (fit!("icon"), summary.avatar_glyph.clone().fit()),
        (fit!("status"), fit!("active")),
        (fit!("weave_kind"), kind.as_str().to_string().fit()),
        (fit!("local-input?"), summary.has_local_input.fit()),
        (fit!("anonymous?"), summary.is_anonymous.fit()),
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
    if let Some(np) = explicit_notify_policy {
        pairs.push((fit!("notify_policy"), np.to_string().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

fn build_weave_spec_from_instance(w: &WeaveInstance) -> Item {
    build_weave_spec_item(
        &w.summary,
        w.kind,
        w.room_id.as_deref(),
        w.peer_root.as_deref(),
        w.peer_dh_pub.as_ref(),
        w.peer_author_pk.as_ref(),
        &w.input_caps,
        &w.output_caps,
        w.program_item.as_ref(),
        w.explicit_notify_policy.as_deref(),
    )
}

fn queue_role_write(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    role: &str,
    item: Item,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    let cap = guard
        .role_caps
        .entry(role.to_string())
        .or_insert_with(|| keys.derive_role_cap(role))
        .clone();
    if guard.recorded_vault_roles.insert(role.to_string()) {
        writes.push((
            keys.vault_cap.clone(),
            vec![build_vault_stream_item(role, &cap)],
        ));
    }
    writes.push((cap, vec![item]));
}

fn queue_weave_persist(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    weave_id: &str,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    let Some(w) = guard.weaves.get(weave_id) else {
        return;
    };
    if w.kind == WeaveKind::LocalDemo {
        return;
    }
    if w.kind == WeaveKind::Custom && w.program_item.as_ref().is_some_and(contains_ephemeral_item) {
        return;
    }
    let spec_item = build_weave_spec_from_instance(w);
    queue_role_write(keys, guard, "weaves", spec_item, writes);
}

fn parse_room_slug(raw_room: &str) -> (String, String, String) {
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

fn build_peer_card_item(keys: &NodeKeys, guard: &SessionInner) -> Item {
    let mut room_entries: Vec<Item> = Vec::new();
    for wid in &guard.weave_order {
        let Some(w) = guard.weaves.get(wid) else {
            continue;
        };
        if w.kind != WeaveKind::Group {
            continue;
        }
        let Some(out_cap) = w.output_caps.first() else {
            continue;
        };
        let room_id = w.room_id.clone().unwrap_or_else(|| wid.clone());
        room_entries.push(
            assoc::Association::derive_iter([
                (fit!("room_id"), room_id.fit()),
                (fit!("id"), out_cap.stream_id.clone().fit()),
                (fit!("stream_id"), out_cap.stream_id.clone().fit()),
                (fit!("pubkey"), out_cap.pubkey.to_vec().fit()),
                (fit!("key"), out_cap.key.to_vec().fit()),
            ])
            .fit(),
        );
    }

    assoc::Association::derive_iter([
        (fit!("type"), fit!("PeerCard")),
        (fit!("peer_id"), guard.peer_id.clone().fit()),
        (fit!("device_name"), guard.device_name.clone().fit()),
        (fit!("root_address"), keys.root_address.clone().fit()),
        (fit!("dh_pubkey"), keys.dh_public.to_vec().fit()),
        (fit!("author_pubkey"), keys.author_pk.to_vec().fit()),
        (fit!("rooms"), List::derive_iter(room_entries).fit()),
    ])
    .fit()
}

async fn publish_peer_card_async(peer_assoc: &Item, dht_key: Vec<u8>, card_item: Item) {
    let card_edn = card_item.emit();
    let _ = kcats_p2p::dht_put(
        peer_assoc.clone(),
        dht_key.fit(),
        card_edn.into_bytes().fit(),
    )
    .into_future()
    .await;
}

fn parse_message_from_stream_item(
    ev_item: &Item,
    stream_id: &str,
    fallback_seq: usize,
) -> Option<(String, i64, Item)> {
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

fn insert_weave_record_ordered(db_path: &Path, w: &mut WeaveInstance, rec_id: String, sent_at: i64, msg_item: Item) -> bool {
    if !w.seen_msg_ids.insert(rec_id.clone()) {
        return false;
    }
    let preview = preview_summary_for_item(db_path, &msg_item);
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
    if let Some(last) = w.items.last() {
        let last_preview = preview_summary_for_item(db_path, &last.item);
        w.preview_update(&last_preview);
    } else {
        w.preview_update(&preview);
    }
    true
}

/// Synchronously registers every input cap in `GraphStore` and hydrates all contiguous sealed messages `[0..frontier)`.
/// Returns `(cap, frontier)` pairs for any input stream not yet watched.
fn hydrate_weave_inputs_sync(db_path: &Path, w: &mut WeaveInstance) -> Vec<(StreamReadCap, u64)> {
    if w.kind == WeaveKind::Custom || w.kind == WeaveKind::LocalDemo {
        return Vec::new();
    }
    let caps = w.input_caps.clone();
    let mut to_watch = Vec::new();
    for cap in caps {
        if w.watched_inputs.contains_key(&cap.stream_id) {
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
            if let Some((msg_id, sent_at, msg_item)) =
                parse_message_from_stream_item(item, &cap.stream_id, idx)
            {
                if w.seen_msg_ids.insert(msg_id.clone()) {
                    w.items.push(WeaveRecord {
                        id: msg_id,
                        sent_at,
                        item: msg_item,
                    });
                }
            }
        }
        to_watch.push((cap, frontier));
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
        let last_preview = preview_summary_for_item(db_path, &last.item);
        w.preview_update(&last_preview);
    }
    to_watch
}

fn seed_demo_weaves(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> Vec<(String, StreamReadCap, u64)> {
    let mut to_watch = Vec::new();
    let base_ts = now_epoch_ms();

    if !guard.weaves.contains_key("workspace") {
        let mut workspace = WeaveInstance {
            summary: WeaveSummary {
                weave_id: "workspace".to_string(),
                title: "Personal Workspace".to_string(),
                avatar_glyph: "🗂️".to_string(),
                has_local_input: false,
                is_anonymous: false,
                provenance: "Private kcats REPL over local subverse.db (schemas loaded)".to_string(),
                preview: "Try: schemas, vault, photos, contacts, peers".to_string(),
                source_count: 1,
                output_count: 0,
                is_running: false,
                category: WeaveCategory::Workspace,
                notify_predicate: "[silent]".to_string(),
                notify_inherited: false,
                is_muted: true,
                last_notify_error: None,
            },
            kind: WeaveKind::LocalDemo,
            category: WeaveCategory::Workspace,
            explicit_notify_policy: Some("[silent]".to_string()),
            last_notify_error: None,
            room_id: None,
            peer_root: None,
            peer_dh_pub: None,
            peer_author_pk: None,
            input_caps: Vec::new(),
            output_caps: Vec::new(),
            watched_inputs: HashMap::new(),
            seen_msg_ids: HashSet::new(),
            program_item: None,
            program_source: None,
            items: vec![WeaveRecord {
                id: "w_0".to_string(),
                sent_at: base_ts - 200_000,
                item: "REPL over subverse.db (schemas loaded). Try `schemas`, `vault`, `photos`, `contacts`, `peers`, or share photos/contacts from Android!"
                    .to_string()
                    .fit(),
            }],
            local_input_pipe: None,
            local_input_rx: None,
            task_handle: None,
        };
        sync_weave_notify_summary(&mut workspace, &guard.category_defaults);
        guard.weaves.insert("workspace".to_string(), workspace);
        guard.weave_order.insert(0, "workspace".to_string());
    }

    if !guard.weaves.contains_key("party") {
        let my_party_cap = keys.derive_group_room_cap("party");
        let _ = register_write_cap_in_store(db_path, &my_party_cap);
        let (party_pipe, party_rx) = Handoff::unbounded_sink();
        guard.handoff_labels.insert(party_pipe.id, "Saturday Party".to_string());
        let party_policy = guard.persisted_weave_policies.get("party").cloned();
        let mut party = WeaveInstance {
            summary: WeaveSummary {
                weave_id: "party".to_string(),
                title: "Saturday Party".to_string(),
                avatar_glyph: "🎉".to_string(),
                has_local_input: true,
                is_anonymous: false,
                provenance: "Live Mesh Room · Syncs across connected Subverse peers".to_string(),
                preview: "Charlie: Anyone putting together an album stream?".to_string(),
                source_count: 1,
                output_count: 1,
                is_running: true,
                category: WeaveCategory::Group,
                notify_predicate: "[all]".to_string(),
                notify_inherited: true,
                is_muted: false,
                last_notify_error: None,
            },
            kind: WeaveKind::Group,
            category: WeaveCategory::Group,
            explicit_notify_policy: party_policy,
            last_notify_error: None,
            room_id: Some("party".to_string()),
            peer_root: None,
            peer_dh_pub: None,
            peer_author_pk: None,
            input_caps: vec![my_party_cap.to_read_cap()],
            output_caps: vec![my_party_cap],
            watched_inputs: HashMap::new(),
            seen_msg_ids: ["p_1".to_string(), "p_2".to_string()].into_iter().collect(),
            program_item: Some(default_chat_weaver_program()),
            program_source: Some(
                ";; Persistent mesh group weave\n;; inputs: [my_room_stream ...peers]\n;; outputs: [my_room_stream]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "p_1".to_string(),
                    sent_at: base_ts - 120_000,
                    item: make_message_item(
                        "demo_alice",
                        "Alice",
                        base_ts - 120_000,
                        "Such a great night! I streamed my photos earlier."
                            .to_string()
                            .fit(),
                    ),
                },
                WeaveRecord {
                    id: "p_2".to_string(),
                    sent_at: base_ts - 60_000,
                    item: make_message_item(
                        "demo_charlie",
                        "Charlie",
                        base_ts - 60_000,
                        "Anyone putting together an album stream of everyone's shots?"
                            .to_string()
                            .fit(),
                    ),
                },
            ],
            local_input_pipe: Some(party_pipe),
            local_input_rx: Some(party_rx),
            task_handle: None,
        };
        for (cap, frontier) in hydrate_weave_inputs_sync(db_path, &mut party) {
            to_watch.push(("party".to_string(), cap, frontier));
        }
        sync_weave_notify_summary(&mut party, &guard.category_defaults);
        guard.weaves.insert("party".to_string(), party);
        if !guard.weave_order.contains(&"party".to_string()) {
            let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
                1
            } else {
                0
            };
            guard.weave_order.insert(pos, "party".to_string());
        }
        queue_weave_persist(keys, guard, "party", pending_writes);
    }

    if !guard.weaves.contains_key("llm") {
        let llm_prog = parse_kcats_literal(
            "[[[i? Image [[evening \"Sat Night\"]]]] [i?] graph-query [[i] 🔍] 🚜 ▶️]",
        );
        let (llm_pipe, llm_rx) = Handoff::unbounded_sink();
        guard.handoff_labels.insert(llm_pipe.id, "Local Assistant".to_string());
        let llm_policy = guard.persisted_weave_policies.get("llm").cloned();
        let mut llm = WeaveInstance {
            summary: WeaveSummary {
                weave_id: "llm".to_string(),
                title: "Local Assistant".to_string(),
                avatar_glyph: "🤖".to_string(),
                has_local_input: true,
                is_anonymous: false,
                provenance: "Local Hub Agent · Translates English to kcats".to_string(),
                preview: "Ask me to write a query or filter quotation".to_string(),
                source_count: 1,
                output_count: 1,
                is_running: true,
                category: WeaveCategory::Agent,
                notify_predicate: "[all]".to_string(),
                notify_inherited: true,
                is_muted: false,
                last_notify_error: None,
            },
            kind: WeaveKind::LocalDemo,
            category: WeaveCategory::Agent,
            explicit_notify_policy: llm_policy,
            last_notify_error: None,
            room_id: None,
            peer_root: None,
            peer_dh_pub: None,
            peer_author_pk: None,
            input_caps: Vec::new(),
            output_caps: Vec::new(),
            watched_inputs: HashMap::new(),
            seen_msg_ids: HashSet::new(),
            program_item: None,
            program_source: Some(
                ";; Local Assistant weave\n;; local-input -> query quotation suggestions -> display"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "l_1".to_string(),
                    sent_at: base_ts - 90_000,
                    item: make_message_item(
                        "agent_llm",
                        "Assistant",
                        base_ts - 90_000,
                        "Ask for a query, tap + to push the quotation onto your stack, then tap ▶️."
                            .to_string()
                            .fit(),
                    ),
                },
                WeaveRecord {
                    id: "l_2".to_string(),
                    sent_at: base_ts - 85_000,
                    item: make_message_item("agent_llm", "Assistant", base_ts - 85_000, llm_prog),
                },
            ],
            local_input_pipe: Some(llm_pipe),
            local_input_rx: Some(llm_rx),
            task_handle: None,
        };
        sync_weave_notify_summary(&mut llm, &guard.category_defaults);
        guard.weaves.insert("llm".to_string(), llm);
        guard.weave_order.push("llm".to_string());
    }

    if !guard.weaves.contains_key("shoes") {
        let shoe_catalog = parse_kcats_literal(
            r#"[[[type Product]
                 [id "shoe_oxford_10"]
                 [name "Cap-Toe Oxford"]
                 [price 180]
                 [description "Hand-welted espresso calfskin dress oxford."]
                 [size 10]
                 [sole "Goodyear Leather"]
                 [photo [[type Image] [stream_id "img_oxford"] [title "Cap-Toe Oxford"]]]]
                [[type Product]
                 [id "shoe_wingtip_10"]
                 [name "Wingtip Derby Brogue"]
                 [price 195]
                 [description "Walnut full-grain brogue with storm welt."]
                 [size 10]
                 [sole "Dainite Studded"]
                 [photo [[type Image] [stream_id "img_wingtip"] [title "Wingtip Brogue"]]]]
                [[type Product]
                 [id "shoe_monk_10"]
                 [name "Single Monk Strap"]
                 [price 225]
                 [description "Sleek black box calf with brass buckle."]
                 [size 10]
                 [sole "Oak Bark Leather"]
                 [photo [[type Image] [stream_id "img_monk"] [title "Single Monk Strap"]]]]]"#,
        );

        let (shoes_pipe, shoes_rx) = Handoff::unbounded_sink();
        guard.handoff_labels.insert(shoes_pipe.id, "Joe's Shoes".to_string());
        let shoes_policy = guard.persisted_weave_policies.get("shoes").cloned();
        let mut shoes = WeaveInstance {
            summary: WeaveSummary {
                weave_id: "shoes".to_string(),
                title: "Joe's Shoes".to_string(),
                avatar_glyph: "👞".to_string(),
                has_local_input: true,
                is_anonymous: true,
                provenance: "Introduced by Alice Smith".to_string(),
                preview: "Men's dress shoes catalog · Size 10".to_string(),
                source_count: 2,
                output_count: 1,
                is_running: true,
                category: WeaveCategory::Merchant,
                notify_predicate: "[all]".to_string(),
                notify_inherited: true,
                is_muted: false,
                last_notify_error: None,
            },
            kind: WeaveKind::LocalDemo,
            category: WeaveCategory::Merchant,
            explicit_notify_policy: shoes_policy,
            last_notify_error: None,
            room_id: None,
            peer_root: None,
            peer_dh_pub: None,
            peer_author_pk: None,
            input_caps: Vec::new(),
            output_caps: Vec::new(),
            watched_inputs: HashMap::new(),
            seen_msg_ids: HashSet::new(),
            program_item: None,
            program_source: Some(
                ";; Merchant catalog weave\n;; inputs: [my_stream merchant_catalog]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "s_1".to_string(),
                    sent_at: base_ts - 50_000,
                    item: make_message_item(
                        &keys.root_address,
                        "You",
                        base_ts - 50_000,
                        "Hi, I'm looking for men's dress shoes size 10"
                            .to_string()
                            .fit(),
                    ),
                },
                WeaveRecord {
                    id: "s_2".to_string(),
                    sent_at: base_ts - 40_000,
                    item: make_message_item(
                        "merchant_shoes",
                        "Joe's Shoes",
                        base_ts - 40_000,
                        shoe_catalog,
                    ),
                },
            ],
            local_input_pipe: Some(shoes_pipe),
            local_input_rx: Some(shoes_rx),
            task_handle: None,
        };
        sync_weave_notify_summary(&mut shoes, &guard.category_defaults);
        guard.weaves.insert("shoes".to_string(), shoes);
        guard.weave_order.push("shoes".to_string());
    }

    to_watch
}

fn load_or_generate_root_seed(host: &Arc<dyn PlatformHost>, fallback_tag: &str) -> ([u8; 32], bool) {
    if let Some(existing) = host.secure_get("root_seed_v1".to_string()) {
        if let Ok(arr) = existing.try_into() {
            return (arr, false);
        }
    }
    let mut rng_env = Environment::default();
    let generated_vec =
        if serialize::parse_input(&mut rng_env, "32 random".to_string()).is_ok() {
            let out = block_on_tokio(axiom::eval(rng_env));
            match out.stack.front() {
                Some(Item::Bytes(b)) if b.len() == 32 => b.to_vec(),
                _ => Sha256::digest(fallback_tag.as_bytes()).to_vec(),
            }
        } else {
            Sha256::digest(fallback_tag.as_bytes()).to_vec()
        };
    let arr: [u8; 32] = generated_vec
        .try_into()
        .unwrap_or_else(|_| Sha256::digest(fallback_tag.as_bytes()).into());
    let _ = host.secure_set("root_seed_v1".to_string(), arr.to_vec());
    (arr, true)
}

fn bootstrap_internal_identity(
    host: &Arc<dyn PlatformHost>,
    peer_assoc: &Item,
    db_path: &Path,
    clean_dev_name: &str,
) -> (NodeKeys, PublicIdentity, u64) {
    let (seed_arr, was_fresh_seed) =
        load_or_generate_root_seed(host, &format!("subverse-fallback-{clean_dev_name}"));
    let mut keys = NodeKeys::from_seed(seed_arr, was_fresh_seed);

    let mut display_name = "Alex Mercer".to_string();
    let mut handle = "@alex.mercer".to_string();
    let mut initials = "AM".to_string();
    let bio = format!("Subverse Workbench · {clean_dev_name}");

    let root_kp: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("elliptic-curve-key")),
        (fit!("public"), keys.root_pk.to_vec().fit()),
        (fit!("secret"), keys.root_sk.to_vec().fit()),
    ])
    .fit();

    let mut root_frontier = 0u64;
    if let Ok(Item::StreamIn(root_stream)) =
        block_on_tokio(kcats_p2p::root_create(peer_assoc.clone(), root_kp).into_future())
    {
        keys.root_address = root_stream.stream_id.clone();
        keys.root_id_bytes = decode_digest_32(&keys.root_address).unwrap_or(keys.root_pk);
        let (existing_items, frontier) = read_stream_with_frontier(db_path, &keys.root_address);
        root_frontier = frontier;
        let tree_size = stream_tree_size_in_store(db_path, &keys.root_address);

        if tree_size > 0 {
            for item in &existing_items {
                if let Some(e) = extract_assoc_entries(item) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                        if let Some(dn) = e
                            .get("display_name")
                            .or_else(|| e.get("name"))
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            display_name = dn;
                            let init: String = display_name
                                .split_whitespace()
                                .filter_map(|w| w.chars().next())
                                .take(2)
                                .collect::<String>()
                                .to_uppercase();
                            if !init.is_empty() {
                                initials = init;
                            }
                            let slug = display_name
                                .trim()
                                .to_lowercase()
                                .replace(' ', ".");
                            handle = format!("@{slug}");
                        }
                    }
                }
            }
        } else if was_fresh_seed {
            let ident_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("SubverseIdentity")),
                (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
                (fit!("name"), display_name.clone().fit()),
                (fit!("display_name"), display_name.clone().fit()),
                (fit!("address"), keys.root_address.clone().fit()),
                (fit!("status"), fit!("active")),
                (fit!("public_profile_stream"), keys.root_address.clone().fit()),
            ])
            .fit();
            let _ = block_on_tokio(root_stream.put(ident_item).into_future());
            let dh_pub_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("dh-key")),
                (fit!("public"), keys.dh_public.to_vec().fit()),
                (fit!("label"), fit!("dh-x25519")),
            ])
            .fit();
            let _ = block_on_tokio(
                kcats_p2p::root_assign(Item::StreamIn(root_stream.clone()), dh_pub_item)
                    .into_future(),
            );
            let author_del_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("DelegatedKey")),
                (fit!("pubkey"), keys.author_pk.to_vec().fit()),
                (fit!("label"), fit!("stream-author")),
            ])
            .fit();
            let _ = block_on_tokio(
                kcats_p2p::root_assign(Item::StreamIn(root_stream), author_del_item).into_future(),
            );
            root_frontier = read_stream_with_frontier(db_path, &keys.root_address).1;
        }
    } else {
        keys.root_address = encode_b64(&keys.root_pk);
        keys.root_id_bytes = keys.root_pk;
    }

    let pub_ident = PublicIdentity {
        address: keys.root_address.clone(),
        display_name,
        handle,
        initials,
        bio,
    };
    (keys, pub_ident, root_frontier)
}

fn launch_custom_weave_instance(
    db_path: &Path,
    peer_assoc: &Item,
    base_env: &Environment,
    handoff_labels: &mut HashMap<usize, String>,
    weaves: &HashMap<String, WeaveInstance>,
    spec_item: &Item,
) -> Result<(WeaveInstance, flume::Receiver<Item>), String> {
    let Some(spec) = extract_assoc_entries(spec_item) else {
        return Err(
            "new-weave expects a spec association ([[title ...] [program [ ... ]]]).".to_string(),
        );
    };
    let Some(title) = spec
        .get("title")
        .or_else(|| spec.get("name"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
    else {
        return Err("new-weave spec requires a non-empty [title \"...\"]".to_string());
    };
    let weave_id = spec
        .get("weave_id")
        .or_else(|| spec.get("id"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| format!("weave_{}", slugify_weave_id(&title)));
    let icon = spec
        .get("icon")
        .or_else(|| spec.get("avatar_glyph"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "🧶".to_string());
    let has_local_input = spec
        .get("local-input?")
        .or_else(|| spec.get("local_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let is_anonymous = spec
        .get("anonymous?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let raw_prog = spec
        .get("program")
        .cloned()
        .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))
        .ok_or_else(|| "new-weave spec requires a [program [ ... ]] quotation".to_string())?;
    let explicit_notify = if let Some(raw_notify) = spec.get("notify") {
        let raw_src = item_to_predicate_source(raw_notify);
        let (canon, _) = parse_notify_predicate_quotation(&raw_src)?;
        Some(canon)
    } else if let Some(np_str) = spec.get("notify_policy").and_then(item_as_str) {
        parse_notify_predicate_quotation(&np_str)
            .ok()
            .map(|(c, _)| c)
    } else {
        None
    };
    let program_source = raw_prog.emit();
    let resolved_prog = resolve_embedded_weave_pipes(weaves, raw_prog.clone())?;

    let mut resolved_inputs: Vec<Item> = Vec::new();
    let mut input_caps: Vec<StreamReadCap> = Vec::new();
    for inp in extract_spec_list(spec.get("inputs")) {
        match inp {
            Item::StreamOut(ref s_out) => {
                if let Some(cap) = extract_read_cap_from_pipe(db_path, &inp, &s_out.stream_id) {
                    input_caps.push(cap);
                }
                resolved_inputs.push(inp);
            }
            Item::Handoff(_) | Item::Watch(_) | Item::Time | Item::Timer(_) => {
                resolved_inputs.push(inp);
            }
            Item::StreamIn(ref s_in) => {
                if let Some(cap) = extract_read_cap_from_pipe(db_path, &inp, &s_in.stream_id) {
                    input_caps.push(cap);
                }
                let watched = block_on_tokio(
                    kcats_p2p::stream_watch(peer_assoc.clone(), s_in.stream_id.clone().fit())
                        .into_future(),
                )
                .map_err(|e| format!("new-weave input stream-watch failed: {e:?}"))?;
                resolved_inputs.push(watched);
            }
            other => {
                if let Some(cap) = StreamReadCap::from_item(&other) {
                    let _ = register_read_cap_in_store(db_path, &cap);
                    let watch_spec = cap.to_watch_spec(0, true);
                    input_caps.push(cap);
                    let watched = block_on_tokio(
                        kcats_p2p::stream_watch(peer_assoc.clone(), watch_spec).into_future(),
                    )
                    .map_err(|e| format!("new-weave input stream-watch failed: {e:?}"))?;
                    resolved_inputs.push(watched);
                } else {
                    let norm = normalize_pairlist_spec(other);
                    if let Some(cap) = resolve_read_cap_from_spec(db_path, &norm) {
                        input_caps.push(cap);
                    }
                    let watched = block_on_tokio(
                        kcats_p2p::stream_watch(peer_assoc.clone(), norm).into_future(),
                    )
                    .map_err(|e| format!("new-weave input stream-watch failed: {e:?}"))?;
                    resolved_inputs.push(watched);
                }
            }
        }
    }

    let mut resolved_outputs: Vec<Item> = Vec::new();
    let mut output_caps: Vec<StreamWriteCap> = Vec::new();
    for outp in extract_spec_list(spec.get("outputs")) {
        match outp {
            Item::StreamIn(ref s_in) => {
                if let Some(cap) = extract_write_cap_from_store(db_path, &s_in.stream_id) {
                    output_caps.push(cap);
                }
                resolved_outputs.push(outp);
            }
            Item::Handoff(_) => {
                resolved_outputs.push(outp);
            }
            other => {
                let open_opts = if let Some(cap) = StreamWriteCap::from_item(&other) {
                    let _ = register_write_cap_in_store(db_path, &cap);
                    output_caps.push(cap.clone());
                    cap.to_open_opts()
                } else {
                    normalize_pairlist_spec(other)
                };
                let opened = block_on_tokio(
                    kcats_p2p::stream_open(peer_assoc.clone(), open_opts).into_future(),
                )
                .map_err(|e| format!("new-weave output stream-open failed: {e:?}"))?;
                if let Item::StreamIn(ref s_in) = opened {
                    if !output_caps.iter().any(|c| c.stream_id == s_in.stream_id) {
                        if let Some(cap) = extract_write_cap_from_store(db_path, &s_in.stream_id) {
                            output_caps.push(cap);
                        }
                    }
                }
                resolved_outputs.push(opened);
            }
        }
    }

    let (display_sink, display_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(display_sink.id, format!("{title} display"));

    let (ui_sink_opt, prog_src_opt) = if has_local_input {
        let (ui_sink, li_rx) = Handoff::unbounded_sink();
        let (id_alloc, _) = Handoff::unbounded_sink();
        let prog_src = Handoff {
            receiver: Some(li_rx),
            sender: None,
            bidirectional: false,
            id: id_alloc.id,
        };
        handoff_labels.insert(ui_sink.id, title.clone());
        handoff_labels.insert(prog_src.id, format!("{title} local-input"));
        (Some(ui_sink), Some(prog_src))
    } else {
        (None, None)
    };

    let source_count = resolved_inputs.len() as u32;
    let output_count = resolved_outputs.len() as u32;

    let mut ctx_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("inputs"), List::derive_iter(resolved_inputs).fit()),
        (fit!("outputs"), List::derive_iter(resolved_outputs).fit()),
        (fit!("display"), Item::Handoff(Box::new(display_sink))),
    ];
    if let Some(prog_src) = prog_src_opt {
        ctx_pairs.push((fit!("local-input"), Item::Handoff(Box::new(prog_src))));
    }
    let ctx_assoc = assoc::Association::derive_iter(ctx_pairs).fit();

    let mut launch_env = Environment {
        stack: Default::default(),
        program: Default::default(),
        dictionary: base_env.dictionary.clone(),
    };
    launch_env.stack.push_front(ctx_assoc);
    launch_env.stack.push_front(resolved_prog);
    let _ = serialize::parse_input(&mut launch_env, "future".to_string());
    launch_env = eval_with_scoped_db(db_path, launch_env);
    let task_item = match launch_env.stack.pop_front() {
        Some(Item::Task(t)) => Item::Task(t),
        other => {
            return Err(format!("Failed launching weave \"{title}\": {:?}", other));
        }
    };

    let provenance = spec
        .get("provenance")
        .and_then(item_as_str)
        .unwrap_or_else(|| {
            format!(
                "Custom Weave · {} source{}, {} output{}",
                source_count,
                if source_count == 1 { "" } else { "s" },
                output_count,
                if output_count == 1 { "" } else { "s" }
            )
        });

    let instance = WeaveInstance {
        summary: WeaveSummary {
            weave_id,
            title,
            avatar_glyph: icon,
            has_local_input,
            is_anonymous,
            provenance,
            preview: if has_local_input {
                "Interactive weave running".to_string()
            } else {
                "Live weave running".to_string()
            },
            source_count,
            output_count,
            is_running: true,
            category: WeaveCategory::Custom,
            notify_predicate: "[silent]".to_string(),
            notify_inherited: explicit_notify.is_none(),
            is_muted: explicit_notify.as_deref().is_none_or(is_predicate_trivially_silent),
            last_notify_error: None,
        },
        kind: WeaveKind::Custom,
        category: WeaveCategory::Custom,
        explicit_notify_policy: explicit_notify,
        last_notify_error: None,
        room_id: None,
        peer_root: None,
        peer_dh_pub: None,
        peer_author_pk: None,
        input_caps,
        output_caps,
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(raw_prog),
        program_source: Some(program_source),
        items: Vec::new(),
        local_input_pipe: ui_sink_opt,
        local_input_rx: None,
        task_handle: Some(task_item),
    };
    Ok((instance, display_rx))
}

fn extract_read_cap_from_pipe(db_path: &Path, pipe_item: &Item, stream_id: &str) -> Option<StreamReadCap> {
    if let Ok(info) = kcats_p2p::stream_info(pipe_item.clone()) {
        if let Some(cap) = StreamReadCap::from_item(&info) {
            return Some(cap);
        }
    }
    resolve_read_cap_from_spec(db_path, &stream_id.to_string().fit())
}

fn resolve_read_cap_from_spec(db_path: &Path, spec: &Item) -> Option<StreamReadCap> {
    if let Some(cap) = StreamReadCap::from_item(spec) {
        return Some(cap);
    }
    let sid = item_as_str(spec)?;
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    let info = store.stream_info(&sid).ok()?;
    let kr = store.get_keyring(&sid).ok().flatten().unwrap_or_default();
    Some(StreamReadCap {
        stream_id: info.stream_id,
        pubkey: info.pubkey,
        key: kr.stream_key,
        secret: kr.stream_secret,
    })
}

fn extract_write_cap_from_store(db_path: &Path, stream_id: &str) -> Option<StreamWriteCap> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    let info = store.stream_info(stream_id).ok()?;
    let kr = store.get_keyring(stream_id).ok().flatten()?;
    Some(StreamWriteCap {
        stream_id: info.stream_id,
        pubkey: info.pubkey,
        key: kr.stream_key?,
        secret: kr.stream_secret?,
        signing_secret: kr.signing_secret?,
    })
}

/// Applies a single `[type Weave]` item into `guard.weaves`, returns `(weave_id, new_input_watchers, new_display_pump_opt)`.
fn apply_persisted_weave_item(
    db_path: &Path,
    guard: &mut SessionInner,
    spec_item: &Item,
) -> Option<(String, Vec<(String, StreamReadCap, u64)>, Option<(String, flume::Receiver<Item>)>)> {
    let entries = extract_assoc_entries(spec_item)?;
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if t != "weave" {
        if entries.get("op").and_then(item_as_str).as_deref() == Some("tombstone") {
            if let Some(wid) = entries.get("id").and_then(item_as_str) {
                if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
                    ah.abort();
                }
                if let Some(mut prev) = guard.weaves.remove(&wid) {
                    for (_, ah) in prev.watched_inputs.drain() {
                        ah.abort();
                    }
                    if let Some(Item::Task(t)) = prev.task_handle.take() {
                        t.halt();
                    }
                }
                guard.weave_order.retain(|id| id != &wid);
            }
        }
        return None;
    }

    let wid = entries
        .get("id")
        .or_else(|| entries.get("weave_id"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())?;

    let status = entries
        .get("status")
        .and_then(item_as_str)
        .unwrap_or_else(|| "active".to_string());
    if status.eq_ignore_ascii_case("archived") {
        if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
            ah.abort();
        }
        if let Some(mut prev) = guard.weaves.remove(&wid) {
            for (_, ah) in prev.watched_inputs.drain() {
                ah.abort();
            }
            if let Some(Item::Task(t)) = prev.task_handle.take() {
                t.halt();
            }
        }
        guard.weave_order.retain(|id| id != &wid);
        return Some((wid, Vec::new(), None));
    }

    let kind_str = entries
        .get("weave_kind")
        .and_then(item_as_str)
        .unwrap_or_else(|| "group".to_string());
    let kind = WeaveKind::from_str(&kind_str);
    let title = entries
        .get("title")
        .or_else(|| entries.get("name"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| wid.clone());
    let icon = entries
        .get("icon")
        .or_else(|| entries.get("avatar_glyph"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| match kind {
            WeaveKind::Peer => "📱".to_string(),
            WeaveKind::Group if wid == "party" => "🎉".to_string(),
            WeaveKind::Group => "👥".to_string(),
            WeaveKind::Custom => "🧶".to_string(),
            WeaveKind::LocalDemo => "🗂️".to_string(),
        });
    let has_local_input = entries
        .get("local-input?")
        .or_else(|| entries.get("local_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or(kind != WeaveKind::Custom);
    let is_anonymous = entries
        .get("anonymous?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let provenance = entries
        .get("provenance")
        .and_then(item_as_str)
        .unwrap_or_else(|| "Subverse Stream Weave".to_string());
    let room_id = entries.get("room_id").and_then(item_as_str);
    let peer_root = entries.get("peer_root").and_then(item_as_str);
    let peer_dh_pub = entries.get("peer_dh_pub").and_then(extract_bytes_32);
    let peer_author_pk = entries.get("peer_author_pk").and_then(extract_bytes_32);

    if kind == WeaveKind::Custom {
        let incoming_prog_src = entries.get("program").map(|p| p.emit());
        if guard.weaves.get(&wid).is_some_and(|ex| {
            ex.kind == WeaveKind::Custom && ex.program_source == incoming_prog_src
        }) {
            return Some((wid, Vec::new(), None));
        }
        let base_env = guard.env.clone();
        let peer_assoc = guard.peer_assoc.clone();
        let mut labels_clone = std::mem::take(&mut guard.handoff_labels);
        let res = launch_custom_weave_instance(
            db_path,
            &peer_assoc,
            &base_env,
            &mut labels_clone,
            &guard.weaves,
            spec_item,
        );
        guard.handoff_labels = labels_clone;
        if let Ok((mut inst, display_rx)) = res {
            if inst.explicit_notify_policy.is_none() {
                inst.explicit_notify_policy = guard.persisted_weave_policies.get(&wid).cloned();
            }
            sync_weave_notify_summary(&mut inst, &guard.category_defaults);
            if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
                ah.abort();
            }
            if let Some(mut prev) = guard.weaves.insert(wid.clone(), inst) {
                for (_, ah) in prev.watched_inputs.drain() {
                    ah.abort();
                }
                if let Some(Item::Task(old_t)) = prev.task_handle.take() {
                    old_t.halt();
                }
            }
            if !guard.weave_order.contains(&wid) {
                guard.weave_order.push(wid.clone());
            }
            return Some((wid.clone(), Vec::new(), Some((wid, display_rx))));
        }
        return None;
    }

    let input_caps: Vec<StreamReadCap> = extract_spec_list(entries.get("inputs"))
        .iter()
        .filter_map(StreamReadCap::from_item)
        .collect();
    let output_caps: Vec<StreamWriteCap> = extract_spec_list(entries.get("outputs"))
        .iter()
        .filter_map(StreamWriteCap::from_item)
        .collect();
    let prog_item = entries.get("program").cloned();
    let cat = category_for_weave(&wid, kind);
    let spec_policy = entries
        .get("notify_policy")
        .and_then(item_as_str)
        .and_then(|s| parse_notify_predicate_quotation(&s).ok().map(|(c, _)| c));
    let persisted_policy = guard.persisted_weave_policies.get(&wid).cloned();
    let effective_explicit_policy = if cat == WeaveCategory::Workspace {
        Some("[silent]".to_string())
    } else {
        persisted_policy.or(spec_policy)
    };
    let cat_defaults_copy = guard.category_defaults.clone();

    if let Some(existing) = guard.weaves.get_mut(&wid) {
        existing.summary.title = title;
        existing.summary.avatar_glyph = icon;
        existing.summary.has_local_input = has_local_input;
        existing.summary.is_anonymous = is_anonymous;
        existing.summary.provenance = provenance;
        existing.category = cat;
        if let Some(p) = effective_explicit_policy {
            existing.explicit_notify_policy = Some(p);
        }
        existing.room_id = room_id;
        existing.peer_root = peer_root;
        existing.peer_dh_pub = peer_dh_pub;
        existing.peer_author_pk = peer_author_pk;
        for cap in input_caps {
            if !existing.input_caps.iter().any(|c| c.stream_id == cap.stream_id) {
                existing.input_caps.push(cap);
            }
        }
        for ocap in output_caps {
            if !existing.output_caps.iter().any(|c| c.stream_id == ocap.stream_id) {
                existing.output_caps.push(ocap);
            }
        }
        sync_weave_notify_summary(existing, &cat_defaults_copy);
        let watchers: Vec<(String, StreamReadCap, u64)> =
            hydrate_weave_inputs_sync(db_path, existing)
                .into_iter()
                .map(|(c, f)| (wid.clone(), c, f))
                .collect();
        return Some((wid, watchers, None));
    }

    let (pipe, rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(pipe.id, title.clone());
    let mut inst = WeaveInstance {
        summary: WeaveSummary {
            weave_id: wid.clone(),
            title,
            avatar_glyph: icon,
            has_local_input,
            is_anonymous,
            provenance,
            preview: match kind {
                WeaveKind::Peer => "E2EE Peer Weave ready".to_string(),
                WeaveKind::Group => "Mesh group room ready".to_string(),
                _ => "Stream weave ready".to_string(),
            },
            source_count: input_caps.len().max(1) as u32,
            output_count: output_caps.len().max(1) as u32,
            is_running: true,
            category: cat,
            notify_predicate: default_predicate_for_category(cat).to_string(),
            notify_inherited: true,
            is_muted: cat == WeaveCategory::Workspace || cat == WeaveCategory::Custom,
            last_notify_error: None,
        },
        kind,
        category: cat,
        explicit_notify_policy: effective_explicit_policy,
        last_notify_error: None,
        room_id,
        peer_root,
        peer_dh_pub,
        peer_author_pk,
        input_caps,
        output_caps,
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_source: prog_item.as_ref().map(|p| p.emit()),
        program_item: prog_item,
        items: Vec::new(),
        local_input_pipe: Some(pipe),
        local_input_rx: Some(rx),
        task_handle: None,
    };
    sync_weave_notify_summary(&mut inst, &cat_defaults_copy);
    let watchers: Vec<(String, StreamReadCap, u64)> = hydrate_weave_inputs_sync(db_path, &mut inst)
        .into_iter()
        .map(|(c, f)| (wid.clone(), c, f))
        .collect();
    guard.weaves.insert(wid.clone(), inst);
    if !guard.weave_order.contains(&wid) {
        if kind == WeaveKind::Peer || kind == WeaveKind::Group {
            let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
                1
            } else {
                0
            };
            guard.weave_order.insert(pos, wid.clone());
        } else {
            guard.weave_order.push(wid.clone());
        }
    }
    Some((wid, watchers, None))
}

impl SubverseNode {
    fn init_internal(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
        seed_demos: bool,
    ) -> Arc<Self> {
        let db_path_buf = PathBuf::from(&db_path);
        if let Some(parent) = db_path_buf.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let init_net = to_net_snapshot(&host.network_state());
        let init_pow = to_power_snapshot(&host.power_state());
        let state_hub = Arc::new(PlatformStateHub::new(init_net, init_pow));

        let cache = Cache::new(PathBuf::from(cache_path)).expect("valid kcats stdlib cache path");
        let _ = PlatformConfig::init_with_hub(db_path_buf.clone(), cache, state_hub.clone());
        host.set_multicast_lock(true);

        // 1. Load core `graph_node` JSON schemas idempotently into `subverse.db` at startup!
        let schema_dir = PathBuf::from(&schemas_path);
        if schema_dir.exists() {
            if let Ok(shared_store) = kcats_db::open_shared_store(&db_path_buf) {
                if let Ok(mut store_guard) = shared_store.lock() {
                    let _ = store_guard.load_schemas(&[schema_dir]);
                }
            }
        }

        // 2. Start this node's libp2p peer actor bound explicitly to `db_path`
        let peer_cfg = assoc::Association::derive_iter([
            (fit!("db"), db_path.clone().fit()),
            (fit!("mdns"), (!cfg!(test)).fit()),
        ])
        .fit();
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

        // 3. Root 1: Deterministic Public Identity Stream (`root_address`) + derived X25519/author/vault keys
        let (keys, public_identity, root_frontier) =
            bootstrap_internal_identity(&host, &peer_assoc, &db_path_buf, &clean_dev_name);

        // 4. Root 2: Private Vault Stream + 4 Role Substreams (`weaves`, `contacts`, `media`, `settings`)
        let vault_frontier = register_write_cap_in_store(&db_path_buf, &keys.vault_cap);
        let mut role_caps: HashMap<String, StreamWriteCap> = HashMap::new();
        for role in DEFAULT_ROLES {
            let cap = keys.derive_role_cap(role);
            let _ = register_write_cap_in_store(&db_path_buf, &cap);
            role_caps.insert(role.to_string(), cap);
        }

        let mut recorded_vault_roles = HashSet::new();
        let (vault_items, _) = read_stream_with_frontier(&db_path_buf, &keys.vault_cap.stream_id);
        for item in &vault_items {
            if let Some(entries) = extract_assoc_entries(item) {
                if entries.get("type").and_then(item_as_str).as_deref() == Some("VaultStream") {
                    if let (Some(role), Some(cap)) = (
                        entries.get("role").and_then(item_as_str),
                        StreamWriteCap::from_item(item),
                    ) {
                        let _ = register_write_cap_in_store(&db_path_buf, &cap);
                        role_caps.insert(role.clone(), cap);
                        recorded_vault_roles.insert(role);
                    }
                }
            }
        }

        // Hydrate Settings (`shipping_address`, `saved_relays`)
        let settings_sid = role_caps["settings"].stream_id.clone();
        let (settings_items, settings_frontier) =
            read_stream_with_frontier(&db_path_buf, &settings_sid);
        let mut shipping_address = String::new();
        let mut saved_relays: Vec<String> = Vec::new();
        for item in &settings_items {
            if let Some(e) = extract_assoc_entries(item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("NodeSettings") {
                    if let Some(addr) = e.get("shipping_address").and_then(item_as_str) {
                        if !addr.is_empty() {
                            shipping_address = addr;
                        }
                    }
                    if let Some(Item::List(rel_list)) = e.get("relays") {
                        for r in rel_list.iter().filter_map(item_as_str) {
                            if !r.is_empty() && !saved_relays.contains(&r) {
                                saved_relays.push(r);
                            }
                        }
                    }
                }
            }
        }
        if seed_demos && shipping_address.is_empty() {
            shipping_address = "742 Evergreen Terrace, Springfield, OR 97477".to_string();
        }

        // Hydrate Contacts
        let contacts_sid = role_caps["contacts"].stream_id.clone();
        let (contact_items, contacts_frontier) =
            read_stream_with_frontier(&db_path_buf, &contacts_sid);
        let mut contacts: HashMap<String, PeerContactInfo> = HashMap::new();
        for item in &contact_items {
            if let Some(e) = extract_assoc_entries(item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("PeerContact") {
                    if let (Some(root_addr), Some(dev), Some(dh_pk), Some(auth_pk)) = (
                        e.get("root_address").and_then(item_as_str),
                        e.get("device_name").and_then(item_as_str),
                        e.get("dh_pubkey").and_then(extract_bytes_32),
                        e.get("author_pubkey").and_then(extract_bytes_32),
                    ) {
                        let last_seen = e
                            .get("last_seen_ms")
                            .and_then(mapper::item_as_i64)
                            .unwrap_or(0);
                        contacts.insert(
                            root_addr.clone(),
                            PeerContactInfo {
                                root_address: root_addr,
                                device_name: dev,
                                dh_pubkey: dh_pk,
                                author_pubkey: auth_pk,
                                last_seen_ms: last_seen,
                            },
                        );
                    }
                }
            }
        }

        // Persistent Media Index Stream (resumes without empty write!)
        let media_index_pipe = block_on_tokio(
            kcats_p2p::stream_open(peer_assoc.clone(), role_caps["media"].to_open_opts())
                .into_future(),
        )
        .ok();

        // Install Subverse kcats words + Notification Policy Sandbox Dictionary
        let env = install_subverse_module(Environment::default(), &peer_assoc, &keys.dh_assoc);
        let notify_dict = build_notify_dictionary(&env);
        let (category_defaults, persisted_weave_policies) = load_notify_prefs(&host);

        if seed_demos {
            seed_demo_images_if_empty(&db_path_buf, &env, &peer_assoc, media_index_pipe.as_ref());
        }

        let weaves_sid = role_caps["weaves"].stream_id.clone();
        let (weave_items_raw, weaves_frontier) =
            read_stream_with_frontier(&db_path_buf, &weaves_sid);

        let mut inner = SessionInner {
            env,
            notify_dict,
            peer_assoc: peer_assoc.clone(),
            peer_id,
            device_name: clean_dev_name,
            public_identity,
            role_caps,
            recorded_vault_roles,
            watched_system_streams: HashMap::new(),
            media_index_pipe,
            contacts,
            known_peer_cards: HashMap::new(),
            known_peer_card_bytes: HashMap::new(),
            peer_card_probe_times: HashMap::new(),
            last_peer_count: 0,
            weaves: HashMap::new(),
            weave_order: Vec::new(),
            handoff_labels: HashMap::new(),
            watched_local_inputs: HashMap::new(),
            jobs: BTreeMap::new(),
            shipping_address,
            saved_relays,
            history: Vec::new(),
            handles: HashMap::new(),
            next_handle_seq: 1,
            next_msg_seq: 100,
            category_defaults,
            persisted_weave_policies,
            active_foreground_weave: None,
            total_notifications_emitted: 0,
            self_ref: None,
        };

        let mut pending_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
        let mut pending_display_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
        let mut pending_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();

        for w_item in &weave_items_raw {
            if let Some((_wid, watchers, pump_opt)) =
                apply_persisted_weave_item(&db_path_buf, &mut inner, w_item)
            {
                pending_watchers.extend(watchers);
                if let Some(p) = pump_opt {
                    pending_display_pumps.push(p);
                }
            }
        }

        if seed_demos {
            let demo_watchers =
                seed_demo_weaves(&db_path_buf, &keys, &mut inner, &mut pending_writes);
            pending_watchers.extend(demo_watchers);
        }

        let initial_card = build_peer_card_item(&keys, &inner);
        let initial_dht_key = peer_card_dht_key(&inner.peer_id);

        let node = Arc::new(Self {
            db_path: db_path_buf,
            host,
            state_hub,
            keys,
            inner: Mutex::new(inner),
        });
        node.inner.lock().unwrap().self_ref = Some(Arc::downgrade(&node));

        // Persist initial Vault/weaves writes from demo seed before releasing node
        flush_pending_writes_sync(&peer_assoc, pending_writes);
        block_on_tokio(publish_peer_card_async(
            &peer_assoc,
            initial_dht_key,
            initial_card,
        ));

        for (wid, rx) in pending_display_pumps {
            spawn_weave_display_pump(Arc::downgrade(&node), wid, rx);
        }
        spawn_weave_input_watchers(&node, pending_watchers);
        spawn_weave_local_input_pumps(&node);

        // Watch Root Identity, Private Vault, Settings, Contacts, Weaves for recovery/sync updates
        spawn_system_stream_watchers(
            &node,
            root_frontier,
            vault_frontier,
            settings_frontier,
            contacts_frontier,
            weaves_frontier,
        );

        spawn_background_mesh_worker(Arc::downgrade(&node));
        node
    }
}

impl Drop for SubverseNode {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            for (_sid, ah) in std::mem::take(&mut guard.watched_system_streams) {
                ah.abort();
            }
            for (_wid, ah) in std::mem::take(&mut guard.watched_local_inputs) {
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
                if let Some(Item::Task(t)) = w.task_handle.take() {
                    t.halt();
                }
            }
            let peer_assoc = guard.peer_assoc.clone();
            TOKIO_RT.spawn(async move {
                let _ = kcats_p2p::peer_stop(peer_assoc).into_future().await;
            });
        }
    }
}

#[uniffi::export]
impl SubverseNode {
    #[uniffi::constructor]
    pub fn new(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(cache_path, schemas_path, db_path, device_name, host, true)
    }

    #[uniffi::constructor]
    pub fn new_clean(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(cache_path, schemas_path, db_path, device_name, host, false)
    }

    pub fn public_identity(&self) -> PublicIdentity {
        self.inner.lock().unwrap().public_identity.clone()
    }

    pub fn loaded_schemas(&self) -> Vec<SchemaSummary> {
        let mut query_env = self.inner.lock().unwrap().env.clone();
        query_env.stack = Default::default();
        if serialize::parse_input(&mut query_env, "schemas".to_string()).is_err() {
            return Vec::new();
        }
        let evaluated = eval_with_scoped_db(&self.db_path, query_env);
        let mut out = Vec::new();
        if let Some(Item::List(rows)) = evaluated.stack.front() {
            for row in rows.iter() {
                if let Some(entries) = extract_assoc_entries(row) {
                    let name = entries
                        .get("name")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    if name.is_empty() {
                        continue;
                    }
                    let description = entries
                        .get("description")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    let stream_id = entries
                        .get("stream")
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    out.push(SchemaSummary {
                        name,
                        description,
                        stream_id,
                    });
                }
            }
        }
        out.sort_by(|a, b| a.name.cmp(&b.name));
        out
    }

    pub fn notify_network_changed(&self, state: HostNetworkState) {
        self.state_hub.update_network(to_net_snapshot(&state));
        self.state_hub.update_power(to_power_snapshot(&self.host.power_state()));
        let peer_assoc = {
            let guard = self.inner.lock().unwrap();
            guard.peer_assoc.clone()
        };
        TOKIO_RT.spawn(async move {
            let _ = kcats_p2p::peer_refresh_network(peer_assoc).into_future().await;
        });
        self.host.on_event(NodeEvent::NetworkChanged { state });
    }

    pub fn notify_power_changed(&self, state: HostPowerState) {
        self.state_hub.update_power(to_power_snapshot(&state));
    }

    pub fn peer_mesh_status(&self) -> PeerMeshStatus {
        let (peer_assoc, peer_id) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.peer_id.clone())
        };
        if let Ok(info) =
            block_on_tokio(kcats_p2p::peer_runtime_info(peer_assoc.clone()).into_future())
        {
            return PeerMeshStatus {
                peer_id: info.peer_id,
                listen_addrs: info.listen_addrs,
                connected_peers: info.connected_peers,
                nat_status: info.nat_status,
                relay_role: info.relay_role,
                known_peer_count: info.known_peer_count as u32,
            };
        }
        let listen_addrs = extract_assoc_entries(&peer_assoc)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => {
                    Some(l.iter().filter_map(item_as_str).collect::<Vec<String>>())
                }
                _ => None,
            })
            .unwrap_or_default();
        let connected_peers = match block_on_tokio(kcats_p2p::peer_peers(peer_assoc).into_future())
        {
            Ok(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
            _ => Vec::new(),
        };
        PeerMeshStatus {
            peer_id,
            listen_addrs,
            connected_peers,
            nat_status: "unknown".to_string(),
            relay_role: "client".to_string(),
            known_peer_count: 0,
        }
    }

    pub fn connect_relay(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let (peer_assoc, depth, needs_vault_sync) = {
            let guard = self.inner.lock().unwrap();
            let v_needed = !self.keys.was_fresh_seed
                && stream_tree_size_in_store(&self.db_path, &self.keys.vault_cap.stream_id) == 0;
            (
                guard.peer_assoc.clone(),
                guard.env.stack.len() as u32,
                v_needed,
            )
        };
        match block_on_tokio(
            kcats_p2p::peer_relay(peer_assoc.clone(), clean.clone().fit()).into_future(),
        ) {
            Ok(_) => {
                if needs_vault_sync {
                    let vcap = &self.keys.vault_cap;
                    let vault_spec = assoc::Association::derive_iter([
                        (fit!("id"), vcap.stream_id.clone().fit()),
                        (fit!("pubkey"), vcap.pubkey.to_vec().fit()),
                        (fit!("key"), vcap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), vault_spec).into_future(),
                    );
                    let (vault_items, _) =
                        read_stream_with_frontier(&self.db_path, &vcap.stream_id);
                    if !vault_items.is_empty() {
                        let mut guard = self.inner.lock().unwrap();
                        for item in &vault_items {
                            if let Some(entries) = extract_assoc_entries(item) {
                                if entries.get("type").and_then(item_as_str).as_deref()
                                    == Some("VaultStream")
                                {
                                    if let (Some(role), Some(cap)) = (
                                        entries.get("role").and_then(item_as_str),
                                        StreamWriteCap::from_item(item),
                                    ) {
                                        let _ = register_write_cap_in_store(&self.db_path, &cap);
                                        guard.role_caps.insert(role.clone(), cap);
                                        guard.recorded_vault_roles.insert(role);
                                    }
                                }
                            }
                        }
                    }
                }

                let (settings_cap, needs_seed_sync) = {
                    let guard = self.inner.lock().unwrap();
                    let scap = guard
                        .role_caps
                        .get("settings")
                        .cloned()
                        .unwrap_or_else(|| self.keys.derive_role_cap("settings"));
                    let sync_needed = !guard.saved_relays.contains(&clean)
                        && !self.keys.was_fresh_seed
                        && stream_tree_size_in_store(&self.db_path, &scap.stream_id) == 0;
                    (scap, sync_needed)
                };
                if needs_seed_sync {
                    let sync_spec = assoc::Association::derive_iter([
                        (fit!("id"), settings_cap.stream_id.clone().fit()),
                        (fit!("pubkey"), settings_cap.pubkey.to_vec().fit()),
                        (fit!("key"), settings_cap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), sync_spec).into_future(),
                    );
                }

                let (synced_items, _) =
                    read_stream_with_frontier(&self.db_path, &settings_cap.stream_id);
                let mut writes = Vec::new();
                {
                    let mut guard = self.inner.lock().unwrap();
                    for item in &synced_items {
                        if let Some(e) = extract_assoc_entries(item) {
                            if e.get("type").and_then(item_as_str).as_deref()
                                == Some("NodeSettings")
                            {
                                if let Some(addr) =
                                    e.get("shipping_address").and_then(item_as_str)
                                {
                                    if !addr.is_empty() {
                                        guard.shipping_address = addr;
                                    }
                                }
                                if let Some(Item::List(rels)) = e.get("relays") {
                                    for r in rels.iter().filter_map(item_as_str) {
                                        if !r.is_empty() && !guard.saved_relays.contains(&r) {
                                            guard.saved_relays.push(r);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !clean.is_empty() && !guard.saved_relays.contains(&clean) {
                        guard.saved_relays.push(clean.clone());
                        let settings_item =
                            build_settings_item(&guard.shipping_address, &guard.saved_relays);
                        queue_role_write(
                            &self.keys,
                            &mut guard,
                            "settings",
                            settings_item,
                            &mut writes,
                        );
                    }
                    guard.history.push(HistoryEntry {
                        action_label: format!("Connected to Relay Hub {clean}"),
                        kcats_source: format!("local-peer \"{clean}\" peer-relay"),
                    });
                }
                flush_pending_writes_sync(&peer_assoc, writes);

                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(format!("{e:?}")),
                stack_depth: depth,
            },
        }
    }

    pub fn connect_peer(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let (peer_assoc, depth) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.env.stack.len() as u32)
        };
        match block_on_tokio(kcats_p2p::peer_connect(peer_assoc, clean.clone().fit()).into_future())
        {
            Ok(_) => {
                self.inner.lock().unwrap().history.push(HistoryEntry {
                    action_label: format!("Dialed peer {clean}"),
                    kcats_source: format!("local-peer \"{clean}\" peer-connect"),
                });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(e) => EvalOutcome {
                ok: false,
                error_message: Some(format!("{e:?}")),
                stack_depth: depth,
            },
        }
    }

    /// Android Share Target (image MIME types): writes binary bytes into an encrypted `Blob` stream,
    /// creates a schema-conforming `Image` node in `subverse.db`, and pushes it solo onto `ToS`!
    pub fn ingest_shared_image(
        &self,
        filename: String,
        mime_type: String,
        width: u32,
        height: u32,
        image_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let (peer_assoc, media_pipe, dev_name, media_vault_write) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        self.keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                guard.device_name.clone(),
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, media_vault_write);

        let caption = filename
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .unwrap_or_else(|| filename.clone());

        match build_image_and_blob_stream(
            &peer_assoc,
            media_pipe.as_ref(),
            &filename,
            &caption,
            &dev_name,
            None,
            &mime_type,
            width,
            height,
            true,
            image_bytes,
        ) {
            Ok(img_item) => {
                let depth = {
                    let mut guard = self.inner.lock().unwrap();
                    guard.env.stack.push_front(img_item);
                    guard.history.push(HistoryEntry {
                        action_label: format!("Shared image '{filename}' -> Stack"),
                        kcats_source: format!(";; Shared Image ({filename})"),
                    });
                    guard.env.stack.len() as u32
                };
                self.host.on_event(NodeEvent::StackChanged { depth });
                EvalOutcome {
                    ok: true,
                    error_message: None,
                    stack_depth: depth,
                }
            }
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
        }
    }

    /// Android Share Target (`text/x-vcard`): converts `.vcf` into native `graph_node` `Person`,
    /// `PhoneNumber`, `EmailAddress`, `PostalAddress` nodes & edges in `subverse.db`, and pushes `Person` onto `ToS`!
    pub fn ingest_shared_vcard(&self, vcf_text: String) -> EvalOutcome {
        let parsed = vcard::parse_vcard_to_graph(&vcf_text);
        if parsed.primary_persons.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("No valid vCard contacts found.".to_string()),
                stack_depth: depth,
            };
        }

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();

        // Seal all decomposed nodes & edges (`Person`, `PhoneNumber`, `EmailAddress`, `PostalAddress`, edges)
        // into a verifiable contact sub-stream so both local `graph-query` and remote `stream-sync` get the full graph!
        let (contact_sid, contact_pk, contact_key_opt) =
            match create_populated_stream(&peer_assoc, true, &parsed.all_graph_events) {
                Ok((_, sid, pk, k)) => (sid, pk, k),
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        let mut enriched_persons = Vec::new();
        for p in parsed.primary_persons {
            if let Some(entries) = extract_assoc_entries(&p) {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                    .into_iter()
                    .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v)))
                    .collect();
                pairs.push((fit!("contact_stream_id"), contact_sid.clone().fit()));
                pairs.push((fit!("contact_pubkey"), contact_pk.clone().fit()));
                if let Some(ref k) = contact_key_opt {
                    pairs.push((fit!("contact_key"), k.clone().fit()));
                }
                enriched_persons.push(assoc::Association::derive_iter(pairs).fit());
            } else {
                enriched_persons.push(p);
            }
        }

        let mut contact_writes = Vec::new();
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            for ep in &enriched_persons {
                queue_role_write(
                    &self.keys,
                    &mut guard,
                    "contacts",
                    ep.clone(),
                    &mut contact_writes,
                );
            }
            let count = enriched_persons.len();
            if count == 1 {
                guard.env.stack.push_front(enriched_persons.remove(0));
            } else {
                guard
                    .env
                    .stack
                    .push_front(List::derive_iter(enriched_persons).fit());
            }
            guard.history.push(HistoryEntry {
                action_label: format!("Imported {count} vCard contact(s) -> GraphStore & Stack"),
                kcats_source: "contacts".to_string(),
            });
            guard.env.stack.len() as u32
        };
        flush_pending_writes_sync(&peer_assoc, contact_writes);
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    /// Android Share Target (`text/plain`): pushes shared text/URL onto `ToS`.
    pub fn ingest_shared_text(&self, text: String) -> EvalOutcome {
        let clean = text.trim().to_string();
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            if !clean.is_empty() {
                guard.env.stack.push_front(clean.fit());
                guard.history.push(HistoryEntry {
                    action_label: "Shared text -> Stack".to_string(),
                    kcats_source: ";; Shared text".to_string(),
                });
            }
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn weaves(&self) -> Vec<WeaveSummary> {
        let guard = self.inner.lock().unwrap();
        guard
            .weave_order
            .iter()
            .filter_map(|id| {
                guard
                    .weaves
                    .get(id)
                    .map(|w| build_weave_summary(w, &guard.category_defaults))
            })
            .collect()
    }

    pub fn set_active_foreground_weave(&self, weave_id: Option<String>) {
        let mut guard = self.inner.lock().unwrap();
        guard.active_foreground_weave = weave_id.filter(|s| !s.trim().is_empty());
    }

    pub fn set_weave_notify_policy(
        &self,
        weave_id: String,
        predicate: Option<String>,
    ) -> EvalOutcome {
        let parsed_opt = match predicate {
            Some(ref raw) => match parse_notify_predicate_quotation(raw) {
                Ok((canon, _)) => Some(canon),
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            },
            None => None,
        };

        let (peer_assoc, w_writes, prefs_bytes, depth, err_opt) = {
            let mut guard = self.inner.lock().unwrap();
            let depth = guard.env.stack.len() as u32;
            let cat_defaults = guard.category_defaults.clone();
            let mut writes = Vec::new();
            let peer_assoc = guard.peer_assoc.clone();
            enum PolicyUpdate {
                NotFound,
                WorkspaceFixed,
                Updated,
            }
            let status = match guard.weaves.get_mut(&weave_id) {
                None => PolicyUpdate::NotFound,
                Some(w) if w.category == WeaveCategory::Workspace => PolicyUpdate::WorkspaceFixed,
                Some(w) => {
                    w.explicit_notify_policy = parsed_opt.clone();
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &cat_defaults);
                    PolicyUpdate::Updated
                }
            };
            match status {
                PolicyUpdate::NotFound => (
                    peer_assoc,
                    writes,
                    None,
                    depth,
                    Some(format!("Unknown weave \"{weave_id}\"")),
                ),
                PolicyUpdate::WorkspaceFixed => (
                    peer_assoc,
                    writes,
                    None,
                    depth,
                    Some("Personal Workspace notifications are always silent.".to_string()),
                ),
                PolicyUpdate::Updated => {
                    let action_src = if let Some(ref canon) = parsed_opt {
                        guard
                            .persisted_weave_policies
                            .insert(weave_id.clone(), canon.clone());
                        format!("\"{weave_id}\" {canon} notify-when")
                    } else {
                        guard.persisted_weave_policies.remove(&weave_id);
                        format!("\"{weave_id}\" reset-notify")
                    };
                    guard.history.push(HistoryEntry {
                        action_label: if parsed_opt.is_some() {
                            format!("Updated notification policy for {weave_id}")
                        } else {
                            format!("Reset notification policy for {weave_id}")
                        },
                        kcats_source: action_src,
                    });
                    queue_weave_persist(&self.keys, &mut guard, &weave_id, &mut writes);
                    (
                        peer_assoc,
                        writes,
                        serialize_notify_prefs_bytes(&guard),
                        depth,
                        None,
                    )
                }
            }
        };

        if let Some(msg) = err_opt {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }
        flush_pending_writes_sync(&peer_assoc, w_writes);
        if let Some(bytes) = prefs_bytes {
            let _ = self.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }
        self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn category_notify_default(&self, category: WeaveCategory) -> String {
        let guard = self.inner.lock().unwrap();
        guard
            .category_defaults
            .get(&category)
            .cloned()
            .unwrap_or_else(|| default_predicate_for_category(category).to_string())
    }

    pub fn set_category_notify_default(
        &self,
        category: WeaveCategory,
        predicate: String,
    ) -> EvalOutcome {
        if category == WeaveCategory::Workspace {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Personal Workspace notifications are always silent.".to_string()),
                stack_depth: depth,
            };
        }
        let canon = match parse_notify_predicate_quotation(&predicate) {
            Ok((c, _)) => c,
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let (prefs_bytes, touched_weaves, depth) = {
            let mut guard = self.inner.lock().unwrap();
            guard.category_defaults.insert(category, canon.clone());
            let defaults_copy = guard.category_defaults.clone();
            let mut touched = Vec::new();
            for (wid, w) in guard.weaves.iter_mut() {
                if w.category == category && w.explicit_notify_policy.is_none() {
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &defaults_copy);
                    touched.push(wid.clone());
                }
            }
            guard.history.push(HistoryEntry {
                action_label: format!("Set {} notification default", category_key(category)),
                kcats_source: format!("\"{}\" {canon} notify-default", category_key(category)),
            });
            let depth = guard.env.stack.len() as u32;
            (serialize_notify_prefs_bytes(&guard), touched, depth)
        };

        if let Some(bytes) = prefs_bytes {
            let _ = self.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }
        for wid in touched_weaves {
            self.host
                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn test_weave_notify_policy(
        &self,
        weave_id: String,
        predicate: String,
    ) -> NotifyTestReport {
        let canonical = match parse_notify_predicate_quotation(&predicate) {
            Ok((c, _)) => c,
            Err(msg) => {
                return NotifyTestReport {
                    valid: false,
                    canonical_predicate: predicate,
                    matched_count: 0,
                    total_tested: 0,
                    error_message: Some(msg),
                };
            }
        };

        let (notify_dict, identity, title, category, is_anon, sample_items) = {
            let guard = self.inner.lock().unwrap();
            let local_ids = local_identity_list(&guard);
            let Some(w) = guard.weaves.get(&weave_id) else {
                return NotifyTestReport {
                    valid: false,
                    canonical_predicate: canonical,
                    matched_count: 0,
                    total_tested: 0,
                    error_message: Some(format!("Unknown weave \"{weave_id}\"")),
                };
            };
            let mut non_own: Vec<Item> = w
                .items
                .iter()
                .filter(|rec| {
                    let aid = extract_assoc_entries(&rec.item)
                        .and_then(|e| e.get("author_id").and_then(item_as_str))
                        .unwrap_or_default();
                    aid.is_empty() || !local_ids.contains(&aid)
                })
                .map(|rec| rec.item.clone())
                .collect();
            if non_own.len() > 20 {
                non_own = non_own.split_off(non_own.len() - 20);
            }
            (
                guard.notify_dict.clone(),
                guard.public_identity.clone(),
                w.summary.title.clone(),
                w.category,
                w.summary.is_anonymous,
                non_own,
            )
        };

        let net = self.host.network_state();
        let pow = self.host.power_state();
        let total_tested = sample_items.len() as u32;
        let mut matched_count = 0u32;

        for item in &sample_items {
            match eval_notify_predicate_sync(
                &self.db_path,
                &notify_dict,
                &identity,
                &weave_id,
                &title,
                category,
                is_anon,
                &canonical,
                item,
                &net,
                &pow,
            ) {
                Ok(Some(_)) => matched_count += 1,
                Ok(None) => {}
                Err(err_msg) => {
                    return NotifyTestReport {
                        valid: false,
                        canonical_predicate: canonical,
                        matched_count,
                        total_tested,
                        error_message: Some(err_msg),
                    };
                }
            }
        }

        NotifyTestReport {
            valid: true,
            canonical_predicate: canonical,
            matched_count,
            total_tested,
            error_message: None,
        }
    }

    pub fn sync_once_for_background(&self, wait_ms: u64) -> u32 {
        let before = {
            let mut guard = self.inner.lock().unwrap();
            guard.peer_card_probe_times.clear();
            guard.total_notifications_emitted
        };
        let clamped_ms = wait_ms.clamp(250, 15_000);
        block_on_tokio(tokio::time::sleep(Duration::from_millis(clamped_ms)));
        let after = self.inner.lock().unwrap().total_notifications_emitted;
        after.saturating_sub(before) as u32
    }

    pub fn set_persona_anonymous(&self, weave_id: String, anonymous: bool) {
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut w_writes = Vec::new();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                w.summary.is_anonymous = anonymous;
                queue_weave_persist(&self.keys, &mut guard, &weave_id, &mut w_writes);
            }
            (guard.peer_assoc.clone(), w_writes)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
    }

    pub fn shipping_address(&self) -> String {
        self.inner.lock().unwrap().shipping_address.clone()
    }

    pub fn set_shipping_address(&self, address: String) {
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            guard.shipping_address = address;
            let mut w = Vec::new();
            let item = build_settings_item(&guard.shipping_address, &guard.saved_relays);
            queue_role_write(&self.keys, &mut guard, "settings", item, &mut w);
            (guard.peer_assoc.clone(), w)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
    }

    pub fn weave_items(&self, weave_id: String) -> Vec<WeaveItem> {
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let items = guard
            .weaves
            .get(&weave_id)
            .map(|w| w.items.clone())
            .unwrap_or_default();

        let db_path = &self.db_path;
        items
            .into_iter()
            .map(|rec| {
                let SessionInner {
                    ref mut handles,
                    ref mut next_handle_seq,
                    ref handoff_labels,
                    ..
                } = *guard;
                let mut builder = ArenaBuilder {
                    db_path,
                    nodes: Vec::new(),
                    handle_registry: handles,
                    next_handle_seq,
                    stack_items: &stack_snapshot,
                    handoff_labels,
                    local_identities: &local_ids,
                };
                let tree = builder.build_tree(&rec.item, true);
                WeaveItem {
                    id: rec.id,
                    content: tree,
                }
            })
            .collect()
    }

    /// Returns the horizontal Stack Strip ordered ToS-first (`index = 0` on the left).
    pub fn stack_strip(&self) -> Vec<StackPill> {
        let guard = self.inner.lock().unwrap();
        stack_to_vec(&guard.env)
            .iter()
            .enumerate()
            .map(|(idx, item)| {
                mapper::summarize_stack_item(&self.db_path, idx as u32, item, &guard.handoff_labels)
            })
            .collect()
    }

    /// Projects stack slot `index` into a semantic `UiTree` for the expandable Stack Detail Canvas.
    pub fn inspect_slot(&self, index: u32) -> Option<UiTree> {
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let target = stack_snapshot.get(index as usize)?.clone();
        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ..
        } = *guard;
        let mut builder = ArenaBuilder {
            db_path: &self.db_path,
            nodes: Vec::new(),
            handle_registry: handles,
            next_handle_seq,
            stack_items: &stack_snapshot,
            handoff_labels,
            local_identities: &local_ids,
        };
        Some(builder.build_tree(&target, true))
    }

    pub fn suggested_words(&self, weave_id: String) -> Vec<SuggestedWord> {
        let guard = self.inner.lock().unwrap();
        mapper::suggest_words_from_specs(&guard.env, &weave_id)
    }

    pub fn command_history(&self) -> Vec<HistoryEntry> {
        self.inner.lock().unwrap().history.clone()
    }

    pub fn inspect_weave_program(&self, weave_id: String) -> Option<String> {
        self.inner
            .lock()
            .unwrap()
            .weaves
            .get(&weave_id)
            .and_then(|w| w.program_source.clone())
    }

    pub fn eval_kcats(&self, weave_id: String, code: String) -> EvalOutcome {
        let trimmed = code.trim();
        if trimmed.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            };
        }

        let mut updated_weaves: Vec<String> = Vec::new();
        let mut stream_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        let mut new_input_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
        let mut new_display_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
        let mut card_update: Option<(Item, Vec<u8>, Item)> = None;
        let mut notify_prefs_to_save: Option<Vec<u8>> = None;
        let self_weak: Option<Weak<SubverseNode>>;

        let outcome = {
            let mut guard = self.inner.lock().unwrap();
            self_weak = guard.self_ref.clone();
            let peer_assoc = guard.peer_assoc.clone();
            let mut env_val = std::mem::take(&mut guard.env);
            let program_with_handler = format!("{trimmed} handle");

            match serialize::parse_input(&mut env_val, program_with_handler) {
                Ok(_) => {
                    env_val = eval_with_scoped_db(&self.db_path, env_val);
                    guard.env = env_val;
                    guard.history.push(HistoryEntry {
                        action_label: "Eval".to_string(),
                        kcats_source: trimmed.to_string(),
                    });

                    // Process workspace job/pipe/room/weave/vault/notify sentinels cleanly
                    match process_workspace_sentinels(&self.db_path, &self.keys, &mut guard) {
                        Ok(s_res) => {
                            updated_weaves.extend(s_res.touched_weaves);
                            new_display_pumps.extend(s_res.display_pumps);
                            new_input_watchers.extend(s_res.new_watchers);
                            stream_writes.extend(s_res.writes);
                            notify_prefs_to_save = s_res.prefs_bytes;
                            if s_res.card_changed {
                                card_update = Some((
                                    peer_assoc.clone(),
                                    peer_card_dht_key(&guard.peer_id),
                                    build_peer_card_item(&self.keys, &guard),
                                ));
                            }
                        }
                        Err(job_err) => {
                            let depth = guard.env.stack.len() as u32;
                            return EvalOutcome {
                                ok: false,
                                error_message: Some(job_err),
                                stack_depth: depth,
                            };
                        }
                    }

                    // Drain any items sent into weave local-input Handoff pipes via `📮`!
                    let (touched, msg_writes) = drain_weave_receivers(&self.db_path, &mut guard);
                    for cid in touched {
                        if !updated_weaves.contains(&cid) {
                            updated_weaves.push(cid);
                        }
                    }
                    stream_writes.extend(msg_writes);

                    if let Some(checkout_err_or_weave) =
                        process_checkout_sentinel(&mut guard, &weave_id)
                    {
                        match checkout_err_or_weave {
                            Ok(wid) => {
                                if !updated_weaves.contains(&wid) {
                                    updated_weaves.push(wid);
                                }
                            }
                            Err(msg) => {
                                let depth = guard.env.stack.len() as u32;
                                return EvalOutcome {
                                    ok: false,
                                    error_message: Some(msg),
                                    stack_depth: depth,
                                };
                            }
                        }
                    }

                    let err_msg = match guard.env.stack.front() {
                        Some(Item::Error(e)) => Some(format!("{e:?}")),
                        _ => None,
                    };
                    let depth = guard.env.stack.len() as u32;
                    EvalOutcome {
                        ok: err_msg.is_none(),
                        error_message: err_msg,
                        stack_depth: depth,
                    }
                }
                Err(e) => {
                    let depth = env_val.stack.len() as u32;
                    guard.env = env_val;
                    EvalOutcome {
                        ok: false,
                        error_message: Some(format!("{e:?}")),
                        stack_depth: depth,
                    }
                }
            }
        };

        let peer_assoc_out = self.inner.lock().unwrap().peer_assoc.clone();
        flush_pending_writes_sync(&peer_assoc_out, stream_writes);

        if let Some(bytes) = notify_prefs_to_save {
            let _ = self.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
        }

        if let Some((pa, dkey, citem)) = card_update {
            block_on_tokio(publish_peer_card_async(&pa, dkey, citem));
        }

        if let Some(weak_node) = self_weak.and_then(|w| w.upgrade()) {
            for (wid, rx) in new_display_pumps {
                spawn_weave_display_pump(Arc::downgrade(&weak_node), wid, rx);
            }
            spawn_weave_input_watchers(&weak_node, new_input_watchers);
            spawn_weave_local_input_pumps(&weak_node);
        }

        self.host.on_event(NodeEvent::StackChanged {
            depth: outcome.stack_depth,
        });
        for wid in updated_weaves {
            self.host
                .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        outcome
    }

    pub fn send_to_weave(&self, weave_id: String, text: String) {
        let clean = text.trim();
        if clean.is_empty() {
            return;
        }
        let wire_item: Item = clean.to_string().fit();
        enum Delivery {
            DirectToCustomWeave(flume::Sender<Item>, Item),
            StreamPublish(Item, StreamWriteCap, Item),
            LocalOnly,
            Rejected,
        }
        let delivery = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let Some(w) = guard.weaves.get(&weave_id) else {
                return;
            };
            if !w.summary.has_local_input {
                Delivery::Rejected
            } else if w.kind == WeaveKind::Custom {
                if let Some(tx) = w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()) {
                    Delivery::DirectToCustomWeave(tx, wire_item)
                } else {
                    Delivery::Rejected
                }
            } else if let Some((out_cap, msg_item)) =
                append_outbound_item_to_weave(&self.db_path, &mut guard, &weave_id, wire_item)
            {
                Delivery::StreamPublish(peer_assoc, out_cap, msg_item)
            } else {
                Delivery::LocalOnly
            }
        };

        match delivery {
            Delivery::Rejected => {}
            Delivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            Delivery::StreamPublish(peer_assoc, out_cap, msg_item) => {
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, vec![msg_item])]);
            }
            Delivery::LocalOnly => {
                self.host
                    .on_event(NodeEvent::WeaveUpdated { weave_id });
            }
        }
    }

    /// Sends stack slot `slot_idx` into `weave_id` (used when dragging a stack pill into a weave).
    /// Rejects read-only weaves and non-stream pipes; serializes `StreamIn`/`StreamOut` capabilities for P2P sync!
    pub fn send_stack_slot_to_weave(&self, slot_idx: u32, weave_id: String) -> EvalOutcome {
        enum SlotDelivery {
            None,
            DirectToCustomWeave(flume::Sender<Item>, Item),
            StreamPublish(Item, StreamWriteCap, Item),
            LocalOnly,
        }

        let mut delivery = SlotDelivery::None;
        let (depth, ok, error_message) = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let accepts_input = guard
                .weaves
                .get(&weave_id)
                .map(|w| w.summary.has_local_input)
                .unwrap_or(false);
            if !accepts_input {
                (
                    guard.env.stack.len() as u32,
                    false,
                    Some("This weave does not accept local input.".to_string()),
                )
            } else {
                let idx = slot_idx as usize;
                let mut vec = stack_to_vec(&guard.env);
                if idx >= vec.len() {
                    (
                        vec.len() as u32,
                        false,
                        Some("Invalid stack slot.".to_string()),
                    )
                } else {
                    match serialize_for_conversation(vec[idx].clone()) {
                        Ok(wire_item) => {
                            vec.remove(idx);
                            set_stack_from_vec(&mut guard.env, vec);
                            let custom_tx = guard
                                .weaves
                                .get(&weave_id)
                                .filter(|w| w.kind == WeaveKind::Custom)
                                .and_then(|w| {
                                    w.local_input_pipe.as_ref().and_then(|p| p.sender.clone())
                                });
                            if let Some(tx) = custom_tx {
                                delivery = SlotDelivery::DirectToCustomWeave(tx, wire_item);
                            } else if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                &self.db_path,
                                &mut guard,
                                &weave_id,
                                wire_item,
                            ) {
                                delivery = SlotDelivery::StreamPublish(peer_assoc, out_cap, msg_item);
                            } else {
                                delivery = SlotDelivery::LocalOnly;
                            }
                            guard.history.push(HistoryEntry {
                                action_label: format!("Sent stack item #{slot_idx} to {weave_id}"),
                                kcats_source: format!("\"{weave_id}\" weave-pipe 🔀 📮 •🗑️"),
                            });
                            (guard.env.stack.len() as u32, true, None)
                        }
                        Err(msg) => (vec.len() as u32, false, Some(msg)),
                    }
                }
            }
        };

        match delivery {
            SlotDelivery::None => {}
            SlotDelivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            SlotDelivery::StreamPublish(peer_assoc, out_cap, msg_item) => {
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, vec![msg_item])]);
            }
            SlotDelivery::LocalOnly => {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
            }
        }

        if ok {
            self.host.on_event(NodeEvent::StackChanged { depth });
        }
        EvalOutcome {
            ok,
            error_message,
            stack_depth: depth,
        }
    }

    pub fn push_weave_pipe(&self, weave_id: String) {
        let mut guard = self.inner.lock().unwrap();
        let Some(pipe) = guard
            .weaves
            .get(&weave_id)
            .filter(|w| w.summary.has_local_input)
            .and_then(|w| w.local_input_pipe.clone())
        else {
            return;
        };

        guard.env.stack.push_front(Item::Handoff(Box::new(pipe)));
        guard.history.push(HistoryEntry {
            action_label: format!("Pushed {weave_id} local-input Pipe"),
            kcats_source: format!("\"{weave_id}\" weave-pipe"),
        });
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    /// Pure `kcats` manual selection: tapping `+` on an item pushes that single `Item` solo onto `ToS`.
    pub fn tap_item_handle(&self, handle: String) {
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            let Some(item) = guard.handles.get(&handle).cloned() else {
                return;
            };
            guard.env.stack.push_front(item);
            guard.history.push(HistoryEntry {
                action_label: "Pushed item onto ToS".to_string(),
                kcats_source: handle,
            });
            guard.env.stack.len() as u32
        };
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn drop_slot(&self, index: u32) {
        let mut guard = self.inner.lock().unwrap();
        let idx = index as usize;
        let mut vec = stack_to_vec(&guard.env);
        if idx < vec.len() {
            vec.remove(idx);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: format!("Dropped slot #{index}"),
                kcats_source: if idx == 0 {
                    "🗑️".to_string()
                } else {
                    "•🗑️".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn reorder_stack(&self, from_idx: u32, to_idx: u32) {
        let mut guard = self.inner.lock().unwrap();
        let f = from_idx as usize;
        let t = to_idx as usize;
        let mut vec = stack_to_vec(&guard.env);
        if f < vec.len() && t <= vec.len() && f != t {
            let item = vec.remove(f);
            let insert_at = t.min(vec.len());
            vec.insert(insert_at, item);
            set_stack_from_vec(&mut guard.env, vec);
            guard.history.push(HistoryEntry {
                action_label: "Reordered stack".to_string(),
                kcats_source: if (f == 0 && t == 1) || (f == 1 && t == 0) {
                    "🔀".to_string()
                } else {
                    ";; stack reorder".to_string()
                },
            });
        }
        let depth = guard.env.stack.len() as u32;
        drop(guard);
        self.host.on_event(NodeEvent::StackChanged { depth });
    }

    pub fn put_into(&self, value_idx: u32, container_idx: u32) {
        let ready = {
            let mut guard = self.inner.lock().unwrap();
            let v_i = value_idx as usize;
            let c_i = container_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            if v_i >= vec.len() || c_i >= vec.len() || v_i == c_i {
                false
            } else {
                let val = vec[v_i].clone();
                let container = vec[c_i].clone();
                if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && is_non_stream_pipe(&val)
                {
                    false
                } else {
                    if v_i > c_i {
                        vec.remove(v_i);
                        vec.remove(c_i);
                    } else {
                        vec.remove(c_i);
                        vec.remove(v_i);
                    }
                    vec.insert(0, container);
                    vec.insert(0, val);
                    set_stack_from_vec(&mut guard.env, vec);
                    true
                }
            }
        };

        if ready {
            let _ = self.eval_kcats("workspace".to_string(), "📮".to_string());
        }
    }

    pub fn pay_invoice(&self, weave_id: String, invoice_id: String) -> bool {
        let mut bolt11_uri = String::new();
        {
            let mut guard = self.inner.lock().unwrap();
            guard.next_msg_seq += 1;
            let rcpt_id = format!("m_{}", guard.next_msg_seq);
            let addr = guard.shipping_address.clone();

            let Some(weave) = guard.weaves.get_mut(&weave_id) else {
                return false;
            };
            for rec in weave.items.iter_mut() {
                if let Some((updated_item, uri)) = mark_invoice_paid_if_matching(&rec.item, &invoice_id) {
                    rec.item = updated_item;
                    if !uri.is_empty() {
                        bolt11_uri = uri;
                    }
                } else if let Some(msg_entries) = extract_assoc_entries(&rec.item) {
                    let is_msg = msg_entries
                        .get("type")
                        .and_then(item_as_str)
                        .map(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"))
                        .unwrap_or(false);
                    if is_msg {
                        if let Some(inner) = msg_entries.get("content") {
                            if let Some((updated_inner, uri)) =
                                mark_invoice_paid_if_matching(inner, &invoice_id)
                            {
                                let mut rebuilt: Vec<(assoc::KeyItem, Item)> = msg_entries
                                    .iter()
                                    .filter(|(k, _)| k.as_str() != "content")
                                    .filter_map(|(k, v)| {
                                        assoc::KeyItem::try_derive(k.as_str())
                                            .ok()
                                            .map(|ki| (ki, v.clone()))
                                    })
                                    .collect();
                                rebuilt.push((fit!("content"), updated_inner));
                                rec.item = assoc::Association::derive_iter(rebuilt).fit();
                                if !uri.is_empty() {
                                    bolt11_uri = uri;
                                }
                            }
                        }
                    }
                }
            }
            let rcpt_ts = now_epoch_ms();
            weave.items.push(WeaveRecord {
                id: rcpt_id,
                sent_at: rcpt_ts,
                item: make_message_item(
                    "merchant_shoes",
                    "Joe's Shoes",
                    rcpt_ts,
                    format!("Payment confirmed! Order #{invoice_id} shipping to {addr}.").fit(),
                ),
            });
            guard.history.push(HistoryEntry {
                action_label: format!("Paid invoice {invoice_id}"),
                kcats_source: format!("\"{invoice_id}\" pay"),
            });
        }

        if !bolt11_uri.is_empty() {
            let _ = self.host.launch_payment_uri(bolt11_uri);
        }
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id });
        true
    }
}

fn mark_invoice_paid_if_matching(item: &Item, invoice_id: &str) -> Option<(Item, String)> {
    let entries = extract_assoc_entries(item)?;
    let is_inv = entries
        .get("type")
        .and_then(item_as_str)
        .map(|t| t.eq_ignore_ascii_case("invoice"))
        .unwrap_or(false);
    let id_matches = entries.get("id").and_then(item_as_str).as_deref() == Some(invoice_id);
    if !is_inv || !id_matches {
        return None;
    }
    let b11 = entries
        .get("bolt11")
        .and_then(item_as_str)
        .unwrap_or_default();
    let uri = if b11.is_empty() {
        String::new()
    } else {
        format!("lightning:{b11}")
    };
    let mut updated: Vec<(assoc::KeyItem, Item)> = entries
        .iter()
        .filter(|(k, _)| k.as_str() != "paid?")
        .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v.clone())))
        .collect();
    updated.push((fit!("paid?"), true.fit()));
    Some((assoc::Association::derive_iter(updated).fit(), uri))
}

fn preview_summary_for_item(db_path: &Path, item: &Item) -> String {
    match item {
        Item::String(s) => (**s).clone(),
        other => {
            if let Some(entries) = extract_assoc_entries(other) {
                let raw_t = entries
                    .get("type")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                if raw_t.eq_ignore_ascii_case("stream") {
                    let sid = entries
                        .get("id")
                        .and_then(mapper::resolve_stream_id_field)
                        .unwrap_or_default();
                    let (title, _, _) = mapper::inspect_stream_contents(db_path, &sid, None, None);
                    format!("Shared stream: {title}")
                } else if raw_t.eq_ignore_ascii_case("image") || raw_t.eq_ignore_ascii_case("photo")
                {
                    let label = entries
                        .get("caption")
                        .or_else(|| entries.get("title"))
                        .or_else(|| entries.get("filename"))
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Image".to_string());
                    format!("🖼️ {label}")
                } else if raw_t.eq_ignore_ascii_case("message")
                    || raw_t.eq_ignore_ascii_case("chatmessage")
                {
                    let author = entries
                        .get("author_name")
                        .or_else(|| entries.get("author"))
                        .or_else(|| entries.get("sender"))
                        .and_then(item_as_str)
                        .unwrap_or_default();
                    let inner = entries
                        .get("content")
                        .or_else(|| entries.get("payload"))
                        .or_else(|| entries.get("text"))
                        .map(|c| preview_summary_for_item(db_path, c))
                        .unwrap_or_default();
                    if author.is_empty() {
                        inner
                    } else {
                        format!("{author}: {inner}")
                    }
                } else {
                    other.emit()
                }
            } else {
                other.emit()
            }
        }
    }
}

fn append_outbound_item_to_weave(
    db_path: &Path,
    guard: &mut SessionInner,
    weave_id: &str,
    item: Item,
) -> Option<(StreamWriteCap, Item)> {
    guard.next_msg_seq += 1;
    let seq_num = guard.next_msg_seq;
    guard.next_msg_seq += 1;
    let reply_seq = guard.next_msg_seq;
    let sent_at_ms = now_epoch_ms();
    let preview_str = preview_summary_for_item(db_path, &item);

    let (is_anon, out_cap_opt) = {
        let Some(weave) = guard.weaves.get_mut(weave_id) else {
            return None;
        };
        weave.preview_update(&preview_str);
        (weave.summary.is_anonymous, weave.output_caps.first().cloned())
    };

    let author_id = if is_anon {
        "anon".to_string()
    } else {
        guard.public_identity.address.clone()
    };
    let sender_name = if is_anon {
        "Anonymous".to_string()
    } else {
        guard.device_name.clone()
    };

    if let Some(out_cap) = out_cap_opt {
        let short_sid = &out_cap.stream_id[..8.min(out_cap.stream_id.len())];
        let msg_id = format!("msg_{short_sid}_{sent_at_ms}_{seq_num}");
        let msg_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("Message")),
            (fit!("id"), msg_id.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("author_name"), sender_name.fit()),
            (fit!("sent_at"), Item::Int(sent_at_ms)),
            (fit!("content"), item),
        ])
        .fit();
        return Some((out_cap, msg_item));
    }

    // Local-only demo weaves (e.g. `llm`, `shoes`) have no backing stream
    if let Some(weave) = guard.weaves.get_mut(weave_id) {
        weave.items.push(WeaveRecord {
            id: format!("m_{seq_num}"),
            sent_at: sent_at_ms,
            item: make_message_item(&author_id, "You", sent_at_ms, item),
        });

        if weave_id == "llm" {
            let q = parse_kcats_literal(
                "[[[i? Image [[evening \"Sat Night\"]]]] [i?] graph-query [[i] 🔍] 🚜 ▶️]",
            );
            let r_ts = now_epoch_ms();
            weave.items.push(WeaveRecord {
                id: format!("m_{reply_seq}"),
                sent_at: r_ts,
                item: make_message_item("agent_llm", "Assistant", r_ts, q),
            });
        }
    }
    None
}

fn drain_weave_receivers(
    db_path: &Path,
    guard: &mut SessionInner,
) -> (Vec<String>, Vec<(StreamWriteCap, Vec<Item>)>) {
    let mut pending: Vec<(String, Item)> = Vec::new();
    for (wid, weave) in guard.weaves.iter() {
        if let Some(ref rx) = weave.local_input_rx {
            while let Ok(raw_item) = rx.try_recv() {
                if let Ok(wire_item) = serialize_for_conversation(raw_item) {
                    pending.push((wid.clone(), wire_item));
                }
            }
        }
    }
    let mut touched = Vec::new();
    let mut stream_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
    for (wid, wire_item) in pending {
        if let Some((out_cap, msg_item)) =
            append_outbound_item_to_weave(db_path, guard, &wid, wire_item)
        {
            stream_writes.push((out_cap, vec![msg_item]));
        } else if !touched.contains(&wid) {
            touched.push(wid);
        }
    }
    (touched, stream_writes)
}

fn spawn_weave_input_watchers(
    node: &Arc<SubverseNode>,
    watchers: Vec<(String, StreamReadCap, u64)>,
) {
    let weak_node = Arc::downgrade(node);
    for (wid, cap, from_seq) in watchers {
        let should_spawn = {
            let g = node.inner.lock().unwrap();
            g.weaves
                .get(&wid)
                .is_some_and(|w| !w.watched_inputs.contains_key(&cap.stream_id))
        };
        if !should_spawn {
            continue;
        }
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let db_path = node.db_path.clone();
        let weak_w = Weak::clone(&weak_node);
        let wid_task = wid.clone();
        let cap_sid = cap.stream_id.clone();
        let sid_task = cap.stream_id.clone();

        let join = TOKIO_RT.spawn(async move {
            let _ = register_read_cap_in_store(&db_path, &cap);
            let spec = cap.to_watch_spec(from_seq, true);
            let Ok(Item::StreamOut(stream_out)) =
                kcats_p2p::stream_watch(peer_assoc.clone(), spec)
                    .into_future()
                    .await
            else {
                return;
            };

            let mut notified_cursor: u64 = kcats_db::open_shared_store(&db_path)
                .ok()
                .and_then(|s| {
                    s.lock()
                        .ok()
                        .and_then(|g| g.get_cursor(NOTIFY_CURSOR_CONSUMER, &sid_task).ok())
                })
                .unwrap_or(0);
            let mut local_seq = from_seq;
            while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                let seq_idx = local_seq as usize;
                let cur_seq_u64 = local_seq;
                local_seq = local_seq.saturating_add(1);
                let Some(node_live) = weak_w.upgrade() else {
                    return;
                };
                let is_unseen = cur_seq_u64 >= notified_cursor;
                if local_seq > notified_cursor {
                    notified_cursor = local_seq;
                    if let Ok(shared) = kcats_db::open_shared_store(&db_path) {
                        if let Ok(store_guard) = shared.lock() {
                            let _ = store_guard.set_cursor(
                                NOTIFY_CURSOR_CONSUMER,
                                &sid_task,
                                notified_cursor,
                            );
                        }
                    }
                }
                let Some((msg_id, sent_at, msg_item)) =
                    parse_message_from_stream_item(&ev_item, &sid_task, seq_idx)
                else {
                    continue;
                };
                let mut unresolved_blobs = Vec::new();
                if let Some(entries) = extract_assoc_entries(&msg_item) {
                    if let Some(content) = entries.get("content") {
                        sync_referenced_streams_recursively(
                            &peer_assoc,
                            &node_live.db_path,
                            content,
                            0,
                        )
                        .await;
                        collect_unresolved_blob_streams(
                            &node_live.db_path,
                            content,
                            &mut unresolved_blobs,
                            0,
                        );
                    }
                }
                let notif_body = message_body_for_notification(&node_live.db_path, &msg_item);
                let msg_for_notify = msg_item.clone();
                let inserted = {
                    let mut g = node_live.inner.lock().unwrap();
                    if let Some(w) = g.weaves.get_mut(&wid_task) {
                        insert_weave_record_ordered(&node_live.db_path, w, msg_id, sent_at, msg_item)
                    } else {
                        false
                    }
                };
                if inserted {
                    node_live.host.on_event(NodeEvent::WeaveUpdated {
                        weave_id: wid_task.clone(),
                    });
                    if is_unseen {
                        let node_eval = Arc::clone(&node_live);
                        let wid_eval = wid_task.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            maybe_evaluate_and_emit_notification(
                                &node_eval,
                                &wid_eval,
                                &msg_for_notify,
                                &notif_body,
                                sent_at,
                            );
                        })
                        .await;
                    }
                    for blob_sid in unresolved_blobs {
                        let weak_late = Weak::clone(&weak_w);
                        let db_late = node_live.db_path.clone();
                        let wid_late = wid_task.clone();
                        TOKIO_RT.spawn(async move {
                            let mut rx = kcats_db::subscribe_local_stream(&db_late, &blob_sid);
                            let deadline =
                                tokio::time::Instant::now() + Duration::from_secs(60);
                            loop {
                                let has_items = kcats_db::open_shared_store(&db_late)
                                    .ok()
                                    .and_then(|s| {
                                        s.lock().ok().map(|g| {
                                            !kcats_db::read_stream_items_from_store(&g, &blob_sid)
                                                .is_empty()
                                        })
                                    })
                                    .unwrap_or(false);
                                if has_items {
                                    if let Some(node_ref) = weak_late.upgrade() {
                                        let depth =
                                            node_ref.inner.lock().unwrap().env.stack.len() as u32;
                                        node_ref.host.on_event(NodeEvent::WeaveUpdated {
                                            weave_id: wid_late,
                                        });
                                        node_ref
                                            .host
                                            .on_event(NodeEvent::StackChanged { depth });
                                    }
                                    break;
                                }
                                let now = tokio::time::Instant::now();
                                if now >= deadline {
                                    break;
                                }
                                let wait = (deadline - now).min(Duration::from_secs(2));
                                let _ = tokio::time::timeout(wait, rx.changed()).await;
                            }
                        });
                    }
                }
            }
        });

        let ah = join.abort_handle();
        let mut g = node.inner.lock().unwrap();
        if let Some(w) = g.weaves.get_mut(&wid) {
            if w.watched_inputs.contains_key(&cap_sid) {
                ah.abort();
            } else {
                w.watched_inputs.insert(cap_sid, ah);
            }
        } else {
            ah.abort();
        }
    }
}

fn spawn_weave_local_input_pumps(node: &Arc<SubverseNode>) {
    let weak_node = Arc::downgrade(node);
    let to_spawn: Vec<(String, flume::Receiver<Item>)> = {
        let g = node.inner.lock().unwrap();
        g.weaves
            .iter()
            .filter_map(|(wid, w)| {
                if g.watched_local_inputs.contains_key(wid) {
                    None
                } else {
                    w.local_input_rx.as_ref().map(|rx| (wid.clone(), rx.clone()))
                }
            })
            .collect()
    };
    for (wid, rx) in to_spawn {
        let weak_w = Weak::clone(&weak_node);
        let wid_task = wid.clone();
        let join = TOKIO_RT.spawn(async move {
            while let Ok(raw_item) = rx.recv_async().await {
                let Ok(wire_item) = serialize_for_conversation(raw_item) else {
                    continue;
                };
                let Some(node_live) = weak_w.upgrade() else {
                    return;
                };
                let (peer_assoc, outbound) = {
                    let mut g = node_live.inner.lock().unwrap();
                    let out = append_outbound_item_to_weave(
                        &node_live.db_path,
                        &mut g,
                        &wid_task,
                        wire_item,
                    );
                    (g.peer_assoc.clone(), out)
                };
                if let Some((out_cap, msg_item)) = outbound {
                    flush_pending_writes_async(&peer_assoc, vec![(out_cap, vec![msg_item])]).await;
                } else {
                    node_live.host.on_event(NodeEvent::WeaveUpdated {
                        weave_id: wid_task.clone(),
                    });
                }
            }
        });
        let ah = join.abort_handle();
        let mut g = node.inner.lock().unwrap();
        if !g.weaves.contains_key(&wid) || g.watched_local_inputs.contains_key(&wid) {
            ah.abort();
        } else {
            g.watched_local_inputs.insert(wid, ah);
        }
    }
}

fn spawn_system_stream_watchers(
    node: &Arc<SubverseNode>,
    root_frontier: u64,
    vault_frontier: u64,
    settings_frontier: u64,
    contacts_frontier: u64,
    weaves_frontier: u64,
) {
    let weak_node = Arc::downgrade(node);
    let (peer_assoc, role_caps) = {
        let g = node.inner.lock().unwrap();
        (g.peer_assoc.clone(), g.role_caps.clone())
    };

    // 1. Root Public Identity Stream watcher (supports recovery onto wiped DB without forking)
    {
        let root_sid = node.keys.root_address.clone();
        let root_id_bytes = node.keys.root_id_bytes;
        let weak_r = Weak::clone(&weak_node);
        let pa = peer_assoc.clone();
        let rsid_key = root_sid.clone();
        let join = TOKIO_RT.spawn(async move {
            let spec = assoc::Association::derive_iter([
                (fit!("id"), root_sid.fit()),
                (fit!("script-hash"), root_id_bytes.to_vec().fit()),
                (fit!("root-id"), root_id_bytes.to_vec().fit()),
                (fit!("kind"), fit!("root")),
                (fit!("encrypted"), false.fit()),
                (fit!("from-seq"), Item::Int(root_frontier as i64)),
                (fit!("share"), true.fit()),
            ])
            .fit();
            let Ok(Item::StreamOut(stream_out)) =
                kcats_p2p::stream_watch(pa, spec).into_future().await
            else {
                return;
            };
            while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                let Some(node_live) = weak_r.upgrade() else {
                    return;
                };
                if let Some(e) = extract_assoc_entries(&ev_item) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                        if let Some(dn) = e
                            .get("display_name")
                            .or_else(|| e.get("name"))
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            g.public_identity.display_name = dn.clone();
                            let slug = dn.trim().to_lowercase().replace(' ', ".");
                            g.public_identity.handle = format!("@{slug}");
                        }
                    }
                }
            }
        });
        node.inner
            .lock()
            .unwrap()
            .watched_system_streams
            .insert(rsid_key, join.abort_handle());
    }

    // 2. Private Vault Stream watcher
    {
        let v_cap = node.keys.vault_cap.to_read_cap();
        let v_sid_key = v_cap.stream_id.clone();
        let weak_v = Weak::clone(&weak_node);
        let pa = peer_assoc.clone();
        let join = TOKIO_RT.spawn(async move {
            let spec = v_cap.to_watch_spec(vault_frontier, true);
            let Ok(Item::StreamOut(stream_out)) =
                kcats_p2p::stream_watch(pa.clone(), spec).into_future().await
            else {
                return;
            };
            while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                let Some(node_live) = weak_v.upgrade() else {
                    return;
                };
                let Some(e) = extract_assoc_entries(&ev_item) else {
                    continue;
                };
                if e.get("type").and_then(item_as_str).as_deref() != Some("VaultStream") {
                    continue;
                }
                let (Some(role), Some(cap)) = (
                    e.get("role").and_then(item_as_str),
                    StreamWriteCap::from_item(&ev_item),
                ) else {
                    continue;
                };
                let _ = register_write_cap_in_store(&node_live.db_path, &cap);
                let prev_sid = {
                    let mut g = node_live.inner.lock().unwrap();
                    g.recorded_vault_roles.insert(role.clone());
                    let old = g.role_caps.insert(role.clone(), cap.clone()).map(|c| c.stream_id);
                    old
                };
                if prev_sid.as_deref() != Some(cap.stream_id.as_str()) {
                    spawn_role_stream_watcher(&node_live, &role, cap, 0);
                }
            }
        });
        node.inner
            .lock()
            .unwrap()
            .watched_system_streams
            .insert(v_sid_key, join.abort_handle());
    }

    // 3. Default role substream watchers
    if let Some(wcap) = role_caps.get("weaves").cloned() {
        spawn_role_stream_watcher(node, "weaves", wcap, weaves_frontier);
    }
    if let Some(scap) = role_caps.get("settings").cloned() {
        spawn_role_stream_watcher(node, "settings", scap, settings_frontier);
    }
    if let Some(ccap) = role_caps.get("contacts").cloned() {
        spawn_role_stream_watcher(node, "contacts", ccap, contacts_frontier);
    }
    if let Some(mcap) = role_caps.get("media").cloned() {
        let mf = read_stream_with_frontier(&node.db_path, &mcap.stream_id).1;
        spawn_role_stream_watcher(node, "media", mcap, mf);
    }
}

fn spawn_role_stream_watcher(
    node: &Arc<SubverseNode>,
    role: &str,
    cap: StreamWriteCap,
    from_seq: u64,
) {
    let already_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&cap.stream_id);
    if already_watched {
        return;
    }
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let role_name = role.to_string();
    let read_cap = cap.to_read_cap();
    let sid_key = cap.stream_id.clone();

    let join = TOKIO_RT.spawn(async move {
        let spec = read_cap.to_watch_spec(from_seq, true);
        let Ok(Item::StreamOut(stream_out)) =
            kcats_p2p::stream_watch(peer_assoc.clone(), spec).into_future().await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            match role_name.as_str() {
                "weaves" => {
                    let res = {
                        let mut g = node_live.inner.lock().unwrap();
                        apply_persisted_weave_item(&node_live.db_path, &mut g, &ev_item)
                    };
                    if let Some((wid, watchers, pump_opt)) = res {
                        if let Some((pwid, rx)) = pump_opt {
                            spawn_weave_display_pump(Arc::downgrade(&node_live), pwid, rx);
                        }
                        spawn_weave_input_watchers(&node_live, watchers);
                        spawn_weave_local_input_pumps(&node_live);
                        node_live.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                    }
                }
                "settings" => {
                    if let Some(e) = extract_assoc_entries(&ev_item) {
                        if e.get("type").and_then(item_as_str).as_deref() == Some("NodeSettings") {
                            let mut new_relays = Vec::new();
                            {
                                let mut g = node_live.inner.lock().unwrap();
                                if let Some(addr) = e.get("shipping_address").and_then(item_as_str)
                                {
                                    if !addr.is_empty() {
                                        g.shipping_address = addr;
                                    }
                                }
                                if let Some(Item::List(rels)) = e.get("relays") {
                                    for r in rels.iter().filter_map(item_as_str) {
                                        if !r.is_empty() && !g.saved_relays.contains(&r) {
                                            g.saved_relays.push(r.clone());
                                            new_relays.push(r);
                                        }
                                    }
                                }
                            }
                            for r in new_relays {
                                let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.fit())
                                    .into_future()
                                    .await;
                            }
                        }
                    }
                }
                "contacts" => {
                    if let Some(e) = extract_assoc_entries(&ev_item) {
                        if e.get("type").and_then(item_as_str).as_deref() == Some("PeerContact") {
                            if let (Some(root_addr), Some(dev), Some(dh_pk), Some(auth_pk)) = (
                                e.get("root_address").and_then(item_as_str),
                                e.get("device_name").and_then(item_as_str),
                                e.get("dh_pubkey").and_then(extract_bytes_32),
                                e.get("author_pubkey").and_then(extract_bytes_32),
                            ) {
                                let last_seen = e
                                    .get("last_seen_ms")
                                    .and_then(mapper::item_as_i64)
                                    .unwrap_or(0);
                                let mut g = node_live.inner.lock().unwrap();
                                g.contacts.insert(
                                    root_addr.clone(),
                                    PeerContactInfo {
                                        root_address: root_addr,
                                        device_name: dev,
                                        dh_pubkey: dh_pk,
                                        author_pubkey: auth_pk,
                                        last_seen_ms: last_seen,
                                    },
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(sid_key, ah);
    }
}

pub const DEFAULT_RELAY_MULTIADDR: &str = "/dns6/home.jweiss.com/tcp/41017";

/// Background Tokio mesh task:
/// - Reconnects saved relays from the Vault `settings` stream and the default IPv6 relay hub.
/// - Discovers connected peers' `PeerCard` capabilities (`root_address`, `dh_pubkey`, `author_pubkey`, `rooms`).
/// - Establishes persistent X25519 DH rendezvous 1:1 peer weaves and multi-party group room weaves.
fn spawn_background_mesh_worker(weak_node: Weak<SubverseNode>) {
    TOKIO_RT.spawn(async move {
        // Attempt reconnecting saved relays (and default relay outside tests) on startup cleanly in background
        if let Some(node_init) = weak_node.upgrade() {
            let (pa, relays) = {
                let g = node_init.inner.lock().unwrap();
                (g.peer_assoc.clone(), g.saved_relays.clone())
            };
            for r in &relays {
                let _ = kcats_p2p::peer_relay(pa.clone(), r.clone().fit()).into_future().await;
            }
            #[cfg(not(test))]
            if !relays.iter().any(|r| r == DEFAULT_RELAY_MULTIADDR) {
                let _ = kcats_p2p::peer_relay(pa.clone(), DEFAULT_RELAY_MULTIADDR.to_string().fit())
                    .into_future()
                    .await;
            }
        }

        let mut fast_ticks_remaining: u8 = 8;
        let mut last_relay_dial: Option<Instant> = None;
        let mut last_platform_poll: Option<Instant> = None;
        loop {
            let Some(node) = weak_node.upgrade() else {
                return;
            };

            // Periodically refresh OS network + power snapshots (handles laptop AC plug/unplug & desktop net changes)
            if last_platform_poll
                .is_none_or(|t| Instant::now().duration_since(t) >= Duration::from_secs(15))
            {
                last_platform_poll = Some(Instant::now());
                node.state_hub
                    .update_network(to_net_snapshot(&node.host.network_state()));
                node.state_hub
                    .update_power(to_power_snapshot(&node.host.power_state()));
            }

            let (peer_assoc, my_peer_id, saved_relays) = {
                let g = node.inner.lock().unwrap();
                (g.peer_assoc.clone(), g.peer_id.clone(), g.saved_relays.clone())
            };

            let connected: Vec<String> =
                match kcats_p2p::peer_peers(peer_assoc.clone()).into_future().await {
                    Ok(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
                    _ => Vec::new(),
                };

            // Re-dial saved relays and default relay hub only when disconnected, with 10s backoff
            if connected.is_empty()
                && last_relay_dial
                    .is_none_or(|t| Instant::now().duration_since(t) >= Duration::from_secs(10))
            {
                last_relay_dial = Some(Instant::now());
                for r in &saved_relays {
                    let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.clone().fit())
                        .into_future()
                        .await;
                }
                #[cfg(not(test))]
                if !saved_relays.iter().any(|r| r == DEFAULT_RELAY_MULTIADDR) {
                    let _ = kcats_p2p::peer_relay(
                        peer_assoc.clone(),
                        DEFAULT_RELAY_MULTIADDR.to_string().fit(),
                    )
                    .into_future()
                    .await;
                }
                #[cfg(all(target_os = "android", not(test)))]
                for cand in ["/ip4/127.0.0.1/tcp/41017", "/ip4/10.0.2.2/tcp/41017"] {
                    let _ = kcats_p2p::peer_relay(peer_assoc.clone(), cand.to_string().fit())
                        .into_future()
                        .await;
                }
            }

            let mut to_probe: Vec<String> = Vec::new();
            let mut count_changed: Option<u32> = None;
            let mut should_republish_on_connect = false;
            {
                let mut g = node.inner.lock().unwrap();
                if connected.len() != g.last_peer_count {
                    if connected.len() > g.last_peer_count {
                        should_republish_on_connect = true;
                    }
                    g.last_peer_count = connected.len();
                    count_changed = Some(connected.len() as u32);
                    fast_ticks_remaining = 8;
                }
                g.known_peer_cards.retain(|pid, _| connected.contains(pid));
                g.known_peer_card_bytes.retain(|pid, _| connected.contains(pid));
                g.peer_card_probe_times.retain(|pid, _| connected.contains(pid));
                let now_inst = Instant::now();
                for pid in &connected {
                    if pid == &my_peer_id {
                        continue;
                    }
                    let ready = match g.peer_card_probe_times.get(pid) {
                        None => true,
                        Some(last) => {
                            let backoff = if g.known_peer_cards.contains_key(pid) {
                                Duration::from_millis(1000)
                            } else {
                                Duration::from_millis(350)
                            };
                            now_inst.duration_since(*last) >= backoff
                        }
                    };
                    if ready {
                        g.peer_card_probe_times.insert(pid.clone(), now_inst);
                        to_probe.push(pid.clone());
                    }
                }
            }

            if should_republish_on_connect {
                let (dkey, citem) = {
                    let g = node.inner.lock().unwrap();
                    (
                        peer_card_dht_key(&g.peer_id),
                        build_peer_card_item(&node.keys, &g),
                    )
                };
                publish_peer_card_async(&peer_assoc, dkey, citem).await;
            }

            if let Some(c) = count_changed {
                node.host.on_event(NodeEvent::PeersChanged { count: c });
            }

            // Probe PeerCards concurrently
            let probe_handles: Vec<_> = to_probe
                .into_iter()
                .map(|remote_pid| {
                    let pa = peer_assoc.clone();
                    TOKIO_RT.spawn(async move {
                        let key = peer_card_dht_key(&remote_pid);
                        let res = tokio::time::timeout(
                            Duration::from_millis(750),
                            kcats_p2p::dht_get(pa, key.fit()).into_future(),
                        )
                        .await;
                        (remote_pid, res)
                    })
                })
                .collect();
            let mut probed_results = Vec::with_capacity(probe_handles.len());
            for h in probe_handles {
                if let Ok(r) = h.await {
                    probed_results.push(r);
                }
            }

            let mut discovered_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
            let mut discovered_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
            let mut updated_weaves: Vec<String> = Vec::new();
            let mut card_needs_republish = false;

            {
                let mut g = node.inner.lock().unwrap();
                for (remote_pid, res) in probed_results {
                    let Ok(Ok(Item::Bytes(card_bytes))) = res else {
                        continue;
                    };
                    if g.known_peer_card_bytes
                        .get(&remote_pid)
                        .is_some_and(|prev| prev.as_slice() == card_bytes.as_slice())
                    {
                        continue;
                    }
                    let Ok(card_str) = String::from_utf8(card_bytes.to_vec()) else {
                        continue;
                    };
                    let Ok(mut parsed) = serialize::parse(card_str) else {
                        continue;
                    };
                    let Some(card_item) = parsed.pop_front() else {
                        continue;
                    };
                    let Some(entries) = extract_assoc_entries(&card_item) else {
                        continue;
                    };
                    let Some(remote_root_addr) = entries
                        .get("root_address")
                        .and_then(item_as_str)
                        .filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    if remote_root_addr == node.keys.root_address {
                        continue;
                    }
                    let Some(dh_pk) = entries.get("dh_pubkey").and_then(extract_bytes_32) else {
                        continue;
                    };
                    let Some(author_pk) = entries
                        .get("author_pubkey")
                        .or_else(|| entries.get("pubkey"))
                        .and_then(extract_bytes_32)
                    else {
                        continue;
                    };
                    let remote_name = entries
                        .get("device_name")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| {
                            format!("Peer {}", &remote_root_addr[..8.min(remote_root_addr.len())])
                        });

                    let mut rooms: Vec<RoomAdvertisement> = Vec::new();
                    for r_item in extract_spec_list(entries.get("rooms")) {
                        if let Some(re) = extract_assoc_entries(&r_item) {
                            if let (Some(rid), Some(rcap)) = (
                                re.get("room_id").and_then(item_as_str),
                                StreamReadCap::from_item(&r_item),
                            ) {
                                rooms.push(RoomAdvertisement { room_id: rid, cap: rcap });
                            }
                        }
                    }
                    g.known_peer_cards.insert(remote_pid.clone(), rooms.clone());
                    g.known_peer_card_bytes
                        .insert(remote_pid.clone(), card_bytes.to_vec());

                    let contact_changed = match g.contacts.get(&remote_root_addr) {
                        Some(prev) => {
                            prev.device_name != remote_name
                                || prev.dh_pubkey != dh_pk
                                || prev.author_pubkey != author_pk
                        }
                        None => true,
                    };
                    let c_info = PeerContactInfo {
                        root_address: remote_root_addr.clone(),
                        device_name: remote_name.clone(),
                        dh_pubkey: dh_pk,
                        author_pubkey: author_pk,
                        last_seen_ms: now_epoch_ms(),
                    };
                    g.contacts.insert(remote_root_addr.clone(), c_info.clone());
                    if contact_changed {
                        queue_role_write(
                            &node.keys,
                            &mut g,
                            "contacts",
                            build_peer_contact_item(&c_info),
                            &mut discovered_writes,
                        );
                    }

                    let (peer_wid, peer_changed, p_watchers) = ensure_peer_weave_locked(
                        &node.db_path,
                        &node.keys,
                        &mut g,
                        &remote_root_addr,
                        &remote_name,
                        &dh_pk,
                        &author_pk,
                        &mut discovered_writes,
                    );
                    discovered_watchers.extend(p_watchers);
                    if peer_changed && !updated_weaves.contains(&peer_wid) {
                        updated_weaves.push(peer_wid);
                    }

                    for radv in rooms {
                        let (rwid, _pipe, created, cap_added, r_watchers) =
                            ensure_group_weave_locked(
                                &node.db_path,
                                &node.keys,
                                &mut g,
                                &radv.room_id,
                                Some(&radv.cap),
                                &mut discovered_writes,
                            );
                        discovered_watchers.extend(r_watchers);
                        if created {
                            card_needs_republish = true;
                        }
                        if (created || cap_added) && !updated_weaves.contains(&rwid) {
                            updated_weaves.push(rwid);
                        }
                    }
                }
            }

            let card_snapshot = if card_needs_republish {
                let g = node.inner.lock().unwrap();
                Some((
                    peer_card_dht_key(&g.peer_id),
                    build_peer_card_item(&node.keys, &g),
                ))
            } else {
                None
            };

            flush_pending_writes_async(&peer_assoc, discovered_writes).await;
            if let Some((dkey, citem)) = card_snapshot {
                publish_peer_card_async(&peer_assoc, dkey, citem).await;
            }
            spawn_weave_input_watchers(&node, discovered_watchers);
            spawn_weave_local_input_pumps(&node);
            for wid in updated_weaves {
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }

            let sleep_dur = if fast_ticks_remaining > 0 {
                fast_ticks_remaining -= 1;
                Duration::from_millis(250)
            } else {
                Duration::from_millis(1000)
            };
            tokio::time::sleep(sleep_dur).await;
        }
    });
}

fn ensure_peer_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    remote_root_addr: &str,
    remote_name: &str,
    remote_dh_pk: &[u8; 32],
    remote_author_pk: &[u8; 32],
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> (String, bool, Vec<(String, StreamReadCap, u64)>) {
    let weave_id = format!("peer:{}", &remote_root_addr[..16.min(remote_root_addr.len())]);
    let display_name = remote_name.to_string();
    let provenance = format!(
        "E2EE P2P Peer · {}",
        &remote_root_addr[..12.min(remote_root_addr.len())]
    );
    let (my_out_cap, peer_in_cap) =
        keys.derive_peer_pair_caps(remote_root_addr, remote_dh_pk, remote_author_pk);

    if let Some(existing) = guard.weaves.get_mut(&weave_id) {
        let mut changed = false;
        if existing.summary.title != display_name {
            existing.summary.title = display_name.clone();
            changed = true;
        }
        if existing.summary.provenance != provenance {
            existing.summary.provenance = provenance.clone();
            changed = true;
        }
        if existing.peer_dh_pub.as_ref() != Some(remote_dh_pk)
            || existing.peer_author_pk.as_ref() != Some(remote_author_pk)
        {
            existing.peer_dh_pub = Some(*remote_dh_pk);
            existing.peer_author_pk = Some(*remote_author_pk);
            changed = true;
        }
        let my_read = my_out_cap.to_read_cap();
        if !existing
            .input_caps
            .iter()
            .any(|c| c.stream_id == my_read.stream_id)
        {
            existing.input_caps.push(my_read);
            changed = true;
        }
        if !existing
            .input_caps
            .iter()
            .any(|c| c.stream_id == peer_in_cap.stream_id)
        {
            existing.input_caps.push(peer_in_cap);
            changed = true;
        }
        if existing
            .output_caps
            .first()
            .is_none_or(|o| o.stream_id != my_out_cap.stream_id)
        {
            existing.output_caps = vec![my_out_cap];
            changed = true;
        }
        if let Some(ref pipe) = existing.local_input_pipe {
            guard.handoff_labels.insert(pipe.id, display_name);
        }
        let needs_hydrate = changed
            || existing
                .input_caps
                .iter()
                .any(|c| !existing.watched_inputs.contains_key(&c.stream_id));
        let watchers: Vec<(String, StreamReadCap, u64)> = if needs_hydrate {
            hydrate_weave_inputs_sync(db_path, existing)
                .into_iter()
                .map(|(c, f)| (weave_id.clone(), c, f))
                .collect()
        } else {
            Vec::new()
        };
        if changed {
            queue_weave_persist(keys, guard, &weave_id, pending_writes);
        }
        return (weave_id, changed, watchers);
    }

    let _ = register_write_cap_in_store(db_path, &my_out_cap);
    let _ = register_read_cap_in_store(db_path, &peer_in_cap);
    let (dm_pipe, dm_rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(dm_pipe.id, display_name.clone());
    let explicit_policy = guard.persisted_weave_policies.get(&weave_id).cloned();

    let mut inst = WeaveInstance {
        summary: WeaveSummary {
            weave_id: weave_id.clone(),
            title: display_name,
            avatar_glyph: "📱".to_string(),
            has_local_input: true,
            is_anonymous: false,
            provenance,
            preview: "Connected via Subverse P2P".to_string(),
            source_count: 2,
            output_count: 1,
            is_running: true,
            category: WeaveCategory::Dm,
            notify_predicate: "[all]".to_string(),
            notify_inherited: true,
            is_muted: false,
            last_notify_error: None,
        },
        kind: WeaveKind::Peer,
        category: WeaveCategory::Dm,
        explicit_notify_policy: explicit_policy,
        last_notify_error: None,
        room_id: None,
        peer_root: Some(remote_root_addr.to_string()),
        peer_dh_pub: Some(*remote_dh_pk),
        peer_author_pk: Some(*remote_author_pk),
        input_caps: vec![my_out_cap.to_read_cap(), peer_in_cap],
        output_caps: vec![my_out_cap],
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(default_chat_weaver_program()),
        program_source: Some(
            ";; E2EE 1:1 Peer weave\n;; inputs: [my_out_stream peer_in_stream]\n;; outputs: [my_out_stream]\n;; local-input: enabled"
                .to_string(),
        ),
        items: Vec::new(),
        local_input_pipe: Some(dm_pipe),
        local_input_rx: Some(dm_rx),
        task_handle: None,
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let watchers: Vec<(String, StreamReadCap, u64)> = hydrate_weave_inputs_sync(db_path, &mut inst)
        .into_iter()
        .map(|(c, f)| (weave_id.clone(), c, f))
        .collect();
    guard.weaves.insert(weave_id.clone(), inst);
    if !guard.weave_order.contains(&weave_id) {
        let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
            1
        } else {
            0
        };
        guard.weave_order.insert(pos, weave_id.clone());
    }
    queue_weave_persist(keys, guard, &weave_id, pending_writes);
    (weave_id, true, watchers)
}

fn ensure_group_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    raw_room: &str,
    peer_room_cap: Option<&StreamReadCap>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> (String, Handoff<Item>, bool, bool, Vec<(String, StreamReadCap, u64)>) {
    let (weave_id, title, glyph) = parse_room_slug(raw_room);

    if let Some(existing) = guard.weaves.get_mut(&weave_id) {
        let mut cap_added = false;
        if let Some(rcap) = peer_room_cap {
            if !existing
                .input_caps
                .iter()
                .any(|c| c.stream_id == rcap.stream_id)
            {
                existing.input_caps.push(rcap.clone());
                cap_added = true;
            }
        }
        let needs_hydrate = cap_added
            || existing
                .input_caps
                .iter()
                .any(|c| !existing.watched_inputs.contains_key(&c.stream_id));
        let watchers: Vec<(String, StreamReadCap, u64)> = if needs_hydrate {
            hydrate_weave_inputs_sync(db_path, existing)
                .into_iter()
                .map(|(c, f)| (weave_id.clone(), c, f))
                .collect()
        } else {
            Vec::new()
        };
        let pipe = existing
            .local_input_pipe
            .clone()
            .unwrap_or_else(|| Handoff::unbounded_sink().0);
        if cap_added {
            queue_weave_persist(keys, guard, &weave_id, pending_writes);
        }
        return (weave_id, pipe, false, cap_added, watchers);
    }

    let my_room_cap = keys.derive_group_room_cap(&weave_id);
    let _ = register_write_cap_in_store(db_path, &my_room_cap);
    let mut input_caps = vec![my_room_cap.to_read_cap()];

    // Collect any already-known peers advertising this room + explicit peer cap if given
    for rooms in guard.known_peer_cards.values() {
        for radv in rooms {
            if radv.room_id == weave_id
                && !input_caps
                    .iter()
                    .any(|c| c.stream_id == radv.cap.stream_id)
            {
                input_caps.push(radv.cap.clone());
            }
        }
    }
    if let Some(rcap) = peer_room_cap {
        if !input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
            input_caps.push(rcap.clone());
        }
    }

    let (pipe, rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(pipe.id, title.clone());
    let explicit_policy = guard.persisted_weave_policies.get(&weave_id).cloned();
    let mut inst = WeaveInstance {
        summary: WeaveSummary {
            weave_id: weave_id.clone(),
            title,
            avatar_glyph: glyph,
            has_local_input: true,
            is_anonymous: false,
            provenance: "Live Mesh Group Room · Syncs across connected Subverse peers".to_string(),
            preview: "Mesh group room ready".to_string(),
            source_count: input_caps.len() as u32,
            output_count: 1,
            is_running: true,
            category: WeaveCategory::Group,
            notify_predicate: "[all]".to_string(),
            notify_inherited: true,
            is_muted: false,
            last_notify_error: None,
        },
        kind: WeaveKind::Group,
        category: WeaveCategory::Group,
        explicit_notify_policy: explicit_policy,
        last_notify_error: None,
        room_id: Some(weave_id.clone()),
        peer_root: None,
        peer_dh_pub: None,
        peer_author_pk: None,
        input_caps,
        output_caps: vec![my_room_cap],
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(default_chat_weaver_program()),
        program_source: Some(
            ";; Persistent mesh group weave\n;; inputs: [my_room_stream ...peers]\n;; outputs: [my_room_stream]\n;; local-input: enabled"
                .to_string(),
        ),
        items: Vec::new(),
        local_input_pipe: Some(pipe.clone()),
        local_input_rx: Some(rx),
        task_handle: None,
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let watchers: Vec<(String, StreamReadCap, u64)> = hydrate_weave_inputs_sync(db_path, &mut inst)
        .into_iter()
        .map(|(c, f)| (weave_id.clone(), c, f))
        .collect();
    guard.weaves.insert(weave_id.clone(), inst);
    if !guard.weave_order.contains(&weave_id) {
        let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
            1
        } else {
            0
        };
        guard.weave_order.insert(pos, weave_id.clone());
    }
    queue_weave_persist(keys, guard, &weave_id, pending_writes);
    (weave_id, pipe, true, false, watchers)
}

fn lookup_weave_id_flexible(
    weaves: &HashMap<String, WeaveInstance>,
    query: &str,
) -> Option<String> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    if weaves.contains_key(q) {
        return Some(q.to_string());
    }
    let q_low = q.to_lowercase();
    for (wid, w) in weaves.iter() {
        if w.summary.title.to_lowercase() == q_low {
            return Some(wid.clone());
        }
    }
    for (wid, w) in weaves.iter() {
        if w.summary.title.to_lowercase().contains(&q_low) || wid.to_lowercase().contains(&q_low) {
            return Some(wid.clone());
        }
    }
    None
}

fn lookup_weave_pipe_flexible(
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

fn resolve_embedded_weave_pipes(
    weaves: &HashMap<String, WeaveInstance>,
    item: Item,
) -> Result<Item, String> {
    if let Some(entries) = extract_assoc_entries(&item) {
        match entries.get("_subverse_op").and_then(item_as_str).as_deref() {
            Some("chat-pipe") => {
                let cid = entries
                    .get("chat_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let Some(pipe) = lookup_weave_pipe_flexible(weaves, &cid) else {
                    return Err(format!("Unknown or read-only weave: \"{cid}\""));
                };
                return Ok(Item::Handoff(Box::new(pipe)));
            }
            Some("weave-pipe") => {
                let wid = entries
                    .get("weave_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let Some(pipe) = lookup_weave_pipe_flexible(weaves, &wid) else {
                    return Err(format!("Unknown or read-only weave: \"{wid}\""));
                };
                return Ok(Item::Handoff(Box::new(pipe)));
            }
            _ => {}
        }
    }
    match item {
        Item::List(l) => {
            let mut out = Vec::with_capacity(l.len());
            for elem in l.iter() {
                out.push(resolve_embedded_weave_pipes(weaves, elem.clone())?);
            }
            Ok(List::derive_iter(out).fit())
        }
        Item::Program(p) => {
            let l = List::derive((*p).clone());
            let mut out = Vec::with_capacity(l.len());
            for elem in l.iter() {
                out.push(resolve_embedded_weave_pipes(weaves, elem.clone())?);
            }
            Ok(List::derive_iter(out).fit())
        }
        other => Ok(other),
    }
}

fn spawn_weave_display_pump(
    weak_node: Weak<SubverseNode>,
    weave_id: String,
    display_rx: flume::Receiver<Item>,
) {
    TOKIO_RT.spawn(async move {
        let display_cursor_key = format!("weave_display:{weave_id}");
        let mut notified_display_seq: Option<u64> = None;
        let mut display_seq: u64 = 0;

        while let Ok(item) = display_rx.recv_async().await {
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let cur_seq = display_seq;
            display_seq = display_seq.saturating_add(1);
            let preview_str = preview_summary_for_item(&node.db_path, &item);
            let notif_body = message_body_for_notification(&node.db_path, &item);
            let item_for_notify = item.clone();
            let sent_at = extract_assoc_entries(&item)
                .and_then(|e| e.get("sent_at").and_then(mapper::item_as_i64))
                .unwrap_or_else(now_epoch_ms);
            let has_stream_inputs = {
                let mut g = node.inner.lock().unwrap();
                g.next_msg_seq += 1;
                let rec_id = format!("wv_{}", g.next_msg_seq);
                if let Some(w) = g.weaves.get_mut(&weave_id) {
                    let has_streams = !w.input_caps.is_empty();
                    w.preview_update(&preview_str);
                    w.items.push(WeaveRecord {
                        id: rec_id,
                        sent_at,
                        item,
                    });
                    has_streams
                } else {
                    return;
                }
            };
            node.host.on_event(NodeEvent::WeaveUpdated {
                weave_id: weave_id.clone(),
            });

            let should_notify = if has_stream_inputs {
                let prev = *notified_display_seq.get_or_insert_with(|| {
                    kcats_db::open_shared_store(&node.db_path)
                        .ok()
                        .and_then(|s| {
                            s.lock()
                                .ok()
                                .and_then(|g| g.get_cursor(NOTIFY_CURSOR_CONSUMER, &display_cursor_key).ok())
                        })
                        .unwrap_or(0)
                });
                if cur_seq >= prev {
                    notified_display_seq = Some(display_seq);
                    if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
                        if let Ok(sg) = shared.lock() {
                            let _ = sg.set_cursor(
                                NOTIFY_CURSOR_CONSUMER,
                                &display_cursor_key,
                                display_seq,
                            );
                        }
                    }
                    true
                } else {
                    false
                }
            } else {
                true
            };

            if should_notify {
                let node_eval = Arc::clone(&node);
                let wid_eval = weave_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    maybe_evaluate_and_emit_notification(
                        &node_eval,
                        &wid_eval,
                        &item_for_notify,
                        &notif_body,
                        sent_at,
                    );
                })
                .await;
            }
        }
    });
}

fn extract_spec_list(item_opt: Option<&Item>) -> Vec<Item> {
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

fn normalize_pairlist_spec(item: Item) -> Item {
    match item {
        Item::Program(p) => List::derive((*p).clone()).fit(),
        other => other,
    }
}

struct SentinelResult {
    touched_weaves: Vec<String>,
    display_pumps: Vec<(String, flume::Receiver<Item>)>,
    new_watchers: Vec<(String, StreamReadCap, u64)>,
    writes: Vec<(StreamWriteCap, Vec<Item>)>,
    prefs_bytes: Option<Vec<u8>>,
    card_changed: bool,
}

fn process_workspace_sentinels(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
) -> Result<SentinelResult, String> {
    let mut res = SentinelResult {
        touched_weaves: Vec::new(),
        display_pumps: Vec::new(),
        new_watchers: Vec::new(),
        writes: Vec::new(),
        prefs_bytes: None,
        card_changed: false,
    };
    let mut prefs_dirty = false;

    // Process stack items in chronological execution order (bottom-of-stack -> ToS)
    // so compound one-liners like `... "bot" bg jobs` run `bg` before `jobs`!
    let current = stack_to_vec(&guard.env);
    let has_sentinel = current.iter().any(|it| {
        extract_assoc_entries(it)
            .and_then(|e| e.get("_subverse_op").and_then(item_as_str))
            .map(|op| {
                matches!(
                    op.as_str(),
                    "vault"
                        | "chat-pipe"
                        | "weave-pipe"
                        | "join-room"
                        | "send-to"
                        | "new-weave"
                        | "bg"
                        | "jobs"
                        | "stop"
                        | "notify-when"
                        | "reset-notify"
                        | "notify-policy"
                        | "notify-default"
                )
            })
            .unwrap_or(false)
    });
    if !has_sentinel {
        return Ok(res);
    }

    let mut new_stack_oldest_first: Vec<Item> = Vec::with_capacity(current.len());
    for item in current.into_iter().rev() {
        let op_opt = extract_assoc_entries(&item).and_then(|entries| {
            let op = entries.get("_subverse_op").and_then(item_as_str)?;
            Some((op, entries))
        });

        let Some((op, entries)) = op_opt else {
            new_stack_oldest_first.push(item);
            continue;
        };

        match op.as_str() {
            "vault" => {
                let role_id = |r: &str| {
                    guard
                        .role_caps
                        .get(r)
                        .map(|c| c.stream_id.clone())
                        .unwrap_or_else(|| keys.derive_role_cap(r).stream_id)
                };
                let vault_assoc = assoc::Association::derive_iter([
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
                new_stack_oldest_first.push(vault_assoc);
            }
            "chat-pipe" => {
                let cid = entries
                    .get("chat_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let Some(pipe) = lookup_weave_pipe_flexible(&guard.weaves, &cid) else {
                    return Err(format!("Unknown or read-only weave: \"{cid}\""));
                };
                new_stack_oldest_first.push(Item::Handoff(Box::new(pipe)));
            }
            "weave-pipe" => {
                let wid = entries
                    .get("weave_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let Some(pipe) = lookup_weave_pipe_flexible(&guard.weaves, &wid) else {
                    return Err(format!("Unknown or read-only weave: \"{wid}\""));
                };
                new_stack_oldest_first.push(Item::Handoff(Box::new(pipe)));
            }
            "join-room" => {
                let rid = entries
                    .get("room_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                if rid.trim().is_empty() {
                    return Err("join-room expects a non-empty room name string.".to_string());
                }
                let (wid, pipe, created, _cap_added, watchers) = ensure_group_weave_locked(
                    db_path,
                    keys,
                    guard,
                    &rid,
                    None,
                    &mut res.writes,
                );
                res.new_watchers.extend(watchers);
                if created {
                    res.card_changed = true;
                    if !res.touched_weaves.contains(&wid) {
                        res.touched_weaves.push(wid);
                    }
                }
                new_stack_oldest_first.push(Item::Handoff(Box::new(pipe)));
            }
            "send-to" => {
                let target = entries
                    .get("target")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let payload = entries.get("payload").cloned().unwrap_or(Item::Nothing);
                let pipe = if let Some(p) = lookup_weave_pipe_flexible(&guard.weaves, &target) {
                    p
                } else {
                    let (wid, p, created, _cap_added, watchers) = ensure_group_weave_locked(
                        db_path,
                        keys,
                        guard,
                        &target,
                        None,
                        &mut res.writes,
                    );
                    res.new_watchers.extend(watchers);
                    if created {
                        res.card_changed = true;
                        if !res.touched_weaves.contains(&wid) {
                            res.touched_weaves.push(wid);
                        }
                    }
                    p
                };
                let wire_item = serialize_for_conversation(payload)?;
                if let Some(ref tx) = pipe.sender {
                    let _ = tx.send(wire_item);
                }
            }
            "new-weave" => {
                let spec_val = entries.get("spec").cloned().unwrap_or(Item::Nothing);
                let peer_assoc = guard.peer_assoc.clone();
                let base_env = guard.env.clone();
                let mut labels_tmp = std::mem::take(&mut guard.handoff_labels);
                let launched = launch_custom_weave_instance(
                    db_path,
                    &peer_assoc,
                    &base_env,
                    &mut labels_tmp,
                    &guard.weaves,
                    &spec_val,
                );
                guard.handoff_labels = labels_tmp;
                let (mut instance, display_rx) = launched?;
                let weave_id = instance.summary.weave_id.clone();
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
                if !res.touched_weaves.contains(&weave_id) {
                    res.touched_weaves.push(weave_id.clone());
                }
                queue_weave_persist(keys, guard, &weave_id, &mut res.writes);
                res.display_pumps.push((weave_id.clone(), display_rx));
                new_stack_oldest_first.push(weave_id.fit());
            }
            "bg" => {
                let a1 = entries.get("arg1").cloned().unwrap_or(Item::Nothing);
                let a2 = entries.get("arg2").cloned().unwrap_or(Item::Nothing);
                let (name, raw_target) = match (&a1, &a2) {
                    (Item::String(s), other) => ((**s).clone(), other.clone()),
                    (other, Item::String(s)) => ((**s).clone(), other.clone()),
                    _ => {
                        return Err(
                            "bg expects a job name String and a Program or Task pipe (e.g. \"pinger\" [ ... ] bg)."
                                .to_string(),
                        );
                    }
                };
                let target = resolve_embedded_weave_pipes(&guard.weaves, raw_target)?;
                let task_item = match target {
                    Item::Task(t) => Item::Task(t),
                    Item::Program(_) | Item::List(_) => {
                        let mut launch_env = Environment {
                            stack: Default::default(),
                            program: Default::default(),
                            dictionary: guard.env.dictionary.clone(),
                        };
                        launch_env.stack.push_front(target);
                        let _ = serialize::parse_input(&mut launch_env, "launch".to_string());
                        launch_env = eval_with_scoped_db(db_path, launch_env);
                        match launch_env.stack.pop_front() {
                            Some(Item::Task(t)) => Item::Task(t),
                            other => {
                                return Err(format!(
                                    "Failed launching background job \"{name}\": {:?}",
                                    other
                                ));
                            }
                        }
                    }
                    _ => {
                        return Err(
                            "bg expects a Program quotation `[ ... ]` or a running Task pipe."
                                .to_string(),
                        );
                    }
                };
                if let Some(Item::Task(old)) = guard.jobs.insert(name, task_item) {
                    old.halt();
                }
            }
            "jobs" => {
                let mut rows: Vec<Item> = Vec::new();
                for (name, j_item) in guard.jobs.iter() {
                    if let Item::Task(t) = j_item {
                        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                            (fit!("type"), fit!("Job")),
                            (fit!("name"), name.clone().fit()),
                            (fit!("task_id"), (t.id as i64).fit()),
                            (fit!("status"), t.status_str().to_string().fit()),
                            (fit!("label"), t.label.clone().fit()),
                        ];
                        if let Ok(g) = t.last_error.lock() {
                            if let Some(err) = g.as_ref() {
                                pairs.push((fit!("error"), err.emit().fit()));
                            }
                        }
                        rows.push(assoc::Association::derive_iter(pairs).fit());
                    }
                }
                new_stack_oldest_first.push(List::derive_iter(rows).fit());
            }
            "stop" => {
                let name = entries
                    .get("name")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let stopped = if let Some(Item::Task(t)) = guard.jobs.remove(&name) {
                    t.halt();
                    std::mem::drop(t);
                    true
                } else {
                    false
                };
                new_stack_oldest_first.push(stopped.fit());
            }
            "notify-when" => {
                let query = entries
                    .get("weave_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let wid = lookup_weave_id_flexible(&guard.weaves, &query)
                    .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
                if guard
                    .weaves
                    .get(&wid)
                    .is_some_and(|w| w.category == WeaveCategory::Workspace)
                {
                    return Err("Personal Workspace notifications are always silent.".to_string());
                }
                let pred_item = entries.get("predicate").cloned().unwrap_or(Item::Nothing);
                let raw_src = item_to_predicate_source(&pred_item);
                let (canon, _) = parse_notify_predicate_quotation(&raw_src)?;
                let cat_defaults = guard.category_defaults.clone();
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.explicit_notify_policy = Some(canon.clone());
                    w.last_notify_error = None;
                    sync_weave_notify_summary(w, &cat_defaults);
                }
                guard.persisted_weave_policies.insert(wid.clone(), canon);
                queue_weave_persist(keys, guard, &wid, &mut res.writes);
                prefs_dirty = true;
                if !res.touched_weaves.contains(&wid) {
                    res.touched_weaves.push(wid);
                }
                new_stack_oldest_first.push(true.fit());
            }
            "reset-notify" => {
                let query = entries
                    .get("weave_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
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
                queue_weave_persist(keys, guard, &wid, &mut res.writes);
                prefs_dirty = true;
                if !res.touched_weaves.contains(&wid) {
                    res.touched_weaves.push(wid);
                }
                new_stack_oldest_first.push(true.fit());
            }
            "notify-policy" => {
                let query = entries
                    .get("weave_id")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let wid = lookup_weave_id_flexible(&guard.weaves, &query)
                    .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
                let eff = guard
                    .weaves
                    .get(&wid)
                    .map(|w| effective_notify_predicate_for_weave(w, &guard.category_defaults))
                    .unwrap_or_else(|| "[silent]".to_string());
                let (_, pred_item) = parse_notify_predicate_quotation(&eff)?;
                new_stack_oldest_first.push(pred_item);
            }
            "notify-default" => {
                let cat_raw = entries
                    .get("category")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let cat = parse_category_key(&cat_raw)
                    .filter(|c| *c != WeaveCategory::Workspace)
                    .ok_or_else(|| {
                        format!(
                            "Invalid notification category \"{cat_raw}\" (use dm, group, merchant, agent, or custom)."
                        )
                    })?;
                let pred_item = entries.get("predicate").cloned().unwrap_or(Item::Nothing);
                let raw_src = item_to_predicate_source(&pred_item);
                let (canon, _) = parse_notify_predicate_quotation(&raw_src)?;
                guard.category_defaults.insert(cat, canon);
                let cat_defaults = guard.category_defaults.clone();
                for (wid, w) in guard.weaves.iter_mut() {
                    if w.category == cat && w.explicit_notify_policy.is_none() {
                        w.last_notify_error = None;
                        sync_weave_notify_summary(w, &cat_defaults);
                        if !res.touched_weaves.contains(wid) {
                            res.touched_weaves.push(wid.clone());
                        }
                    }
                }
                prefs_dirty = true;
                new_stack_oldest_first.push(true.fit());
            }
            _ => new_stack_oldest_first.push(item),
        }
    }

    new_stack_oldest_first.reverse();
    set_stack_from_vec(&mut guard.env, new_stack_oldest_first);
    if prefs_dirty {
        res.prefs_bytes = serialize_notify_prefs_bytes(guard);
    }
    Ok(res)
}

fn process_checkout_sentinel(
    guard: &mut SessionInner,
    active_weave_id: &str,
) -> Option<Result<String, String>> {
    let tos = guard.env.stack.front()?.clone();
    let entries = extract_assoc_entries(&tos)?;
    if entries.get("_subverse_op").and_then(item_as_str).as_deref() != Some("checkout") {
        return None;
    }

    guard.env.stack.pop_front();
    let items_val = entries.get("items")?.clone();

    let Item::List(list) = items_val else {
        guard.env.stack.push_front(items_val);
        return Some(Err(
            "checkout expects a list of products on ToS (use 🔳 and 📮 to build a list)."
                .to_string(),
        ));
    };

    if extract_assoc_entries(&Item::List(list.clone())).is_some() {
        guard.env.stack.push_front(Item::List(list));
        return Some(Err(
            "checkout expects a list of products on ToS, not a single association."
                .to_string(),
        ));
    }

    let mut chosen_names = Vec::new();
    let mut total_usd: i64 = 0;

    for elem in list.iter() {
        if let Some(e) = extract_assoc_entries(elem) {
            let is_prod = e
                .get("type")
                .and_then(item_as_str)
                .map(|t| t.eq_ignore_ascii_case("product"))
                .unwrap_or(false);
            if is_prod {
                let name = e
                    .get("name")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| "Item".to_string());
                let price = e.get("price").and_then(mapper::item_as_i64).unwrap_or(180);
                chosen_names.push(format!("{name} (${price})"));
                total_usd += price;
            }
        }
    }

    if chosen_names.is_empty() {
        guard.env.stack.push_front(Item::List(list));
        return Some(Err(
            "ToS list contains no store Product items to check out.".to_string(),
        ));
    }

    let target_weave = if guard.weaves.contains_key(active_weave_id) && active_weave_id != "workspace" {
        active_weave_id.to_string()
    } else {
        "shoes".to_string()
    };

    let addr = guard.shipping_address.clone();
    let summary = chosen_names.join(" + ");
    guard.next_msg_seq += 1;
    let ord_msg_id = format!("m_{}", guard.next_msg_seq);
    guard.next_msg_seq += 1;
    let inv_msg_id = format!("m_{}", guard.next_msg_seq);
    let inv_id = format!("inv_{}", guard.next_msg_seq);
    let ts = now_epoch_ms();
    let author_id = guard.public_identity.address.clone();

    let inv_item: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("Invoice")),
        (fit!("id"), inv_id.fit()),
        (fit!("amount_usd"), Item::Int(total_usd)),
        (fit!("sats"), Item::Int(total_usd * 1020)),
        (
            fit!("bolt11"),
            format!("lnbc{}0n1psubverse", total_usd * 1020).fit(),
        ),
        (fit!("memo"), summary.clone().fit()),
        (fit!("shipping"), addr.clone().fit()),
        (fit!("paid?"), false.fit()),
    ])
    .fit();

    if let Some(weave) = guard.weaves.get_mut(&target_weave) {
        weave.preview_update(&format!("Invoice: ${total_usd}.00"));
        weave.items.push(WeaveRecord {
            id: ord_msg_id,
            sent_at: ts,
            item: make_message_item(
                &author_id,
                "You",
                ts,
                format!("Order: {summary} · Ship to {addr}").fit(),
            ),
        });
        weave.items.push(WeaveRecord {
            id: inv_msg_id,
            sent_at: ts + 1,
            item: make_message_item("merchant_shoes", "Joe's Shoes", ts + 1, inv_item),
        });
    }

    Some(Ok(target_weave))
}

impl WeaveInstance {
    fn preview_update(&mut self, text: &str) {
        self.summary.preview = text.chars().take(52).collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct MockHost;
    impl PlatformHost for MockHost {
        fn network_state(&self) -> HostNetworkState {
            HostNetworkState {
                online: true,
                metered: false,
                saver: false,
                kind: Some("wifi".to_string()),
            }
        }
        fn power_state(&self) -> HostPowerState {
            HostPowerState {
                source: "battery".to_string(),
                level: Some(84),
                charging: true,
                saver: false,
            }
        }
        fn secure_get(&self, _key: String) -> Option<Vec<u8>> {
            None
        }
        fn secure_set(&self, _key: String, _value: Vec<u8>) -> bool {
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    #[test]
    fn two_nodes_sync_schemas_shared_photo_blob_and_vcard_over_relay() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_phone_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_emu_{unique_ns}.db"));

        // 1. Create Phone Node A & Emulator Node B first (which initializes PlatformConfig stdlib cache!)
        let node_a = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Android Emulator".to_string(),
            Arc::new(MockHost),
        );

        // 2. Spin up a Relay + DHT Hub on ephemeral localhost port
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        // Strip `/p2p/...` to prove plain IP:PORT `peer-relay` works without copying PeerId!
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        // Verify core `graph_node` schemas loaded into `subverse.db` and are inspectable from REPL!
        let sch_res = node_a.eval_kcats("workspace".to_string(), "\"Image\" schema".to_string());
        assert!(sch_res.ok, "schema query failed: {:?}", sch_res.error_message);
        assert_eq!(node_a.stack_strip()[0].type_name, "List");
        assert_eq!(node_a.stack_strip()[0].summary, "1 item");
        node_a.drop_slot(0);

        // Connect both nodes to the Relay Hub
        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr).ok);

        // Wait briefly for relay circuit discovery + PeerCard exchange
        for _ in 0..25 {
            if node_b
                .weaves()
                .iter()
                .any(|w| w.title == "Pixel Phone")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            node_b
                .weaves()
                .iter()
                .any(|w| w.title == "Pixel Phone"),
            "Node B should auto-discover Pixel Phone via Relay Hub!"
        );

        // 3. Share a real binary photo + a real vCard onto Phone Node A's Stack!
        let test_png = make_gradient_png(32, 32, 200, 90, 40);
        let expected_len = test_png.len();
        let img_out = node_a.ingest_shared_image(
            "beach_party.png".to_string(),
            "image/png".to_string(),
            32,
            32,
            test_png,
        );
        assert!(img_out.ok);

        let sample_vcf = "\
BEGIN:VCARD\r\n\
VERSION:3.0\r\n\
FN:Maria Silva\r\n\
N:Silva;Maria;;;\r\n\
TEL;TYPE=CELL:+55 41 99988-7766\r\n\
EMAIL:maria.silva@example.org\r\n\
ORG:Curitiba Design Studio\r\n\
ADR;TYPE=HOME:;;Rua XV de Novembro 100;Curitiba;PR;80020-310;Brazil\r\n\
END:VCARD\r\n";
        let vcf_out = node_a.ingest_shared_vcard(sample_vcf.to_string());
        assert!(vcf_out.ok);
        assert_eq!(node_a.stack_strip().len(), 2);

        // Seal both the shared Contact and shared Photo into a new stream on Phone Node A:
        // Stack currently has `[Image Person]` (`Person` at 0, `Image` at 1)
        let weave_res = node_a.eval_kcats(
            "workspace".to_string(),
            "\"Phone Share Stream\" new-stream 🔀 📮 🔀 📮".to_string(),
        );
        assert!(weave_res.ok, "weave failed: {:?}", weave_res.error_message);
        assert_eq!(node_a.stack_strip().len(), 1);
        assert_eq!(node_a.stack_strip()[0].summary, "Phone Share Stream");

        // Drag that stream from Phone Node A's stack into "party"!
        let send_res = node_a.send_stack_slot_to_weave(0, "party".to_string());
        assert!(send_res.ok);

        // 4. Wait for Emulator Node B to receive the Message in "party" and auto `stream-sync`
        // BOTH the outer stream, the binary `Blob` stream, AND the decomposed `Person` contact graph!
        let mut synced_ok = false;
        for _ in 0..30 {
            let b_party = node_b.weave_items("party".to_string());
            if !b_party.is_empty() && b_party.len() >= 3 {
                let last_tree = &b_party.last().unwrap().content;
                if let UiKind::Message {
                    is_own: false,
                    content_node,
                    ..
                } = &last_tree.nodes[last_tree.root as usize].kind
                {
                    if let UiKind::StreamView {
                        title, substreams, ..
                    } = &last_tree.nodes[*content_node as usize].kind
                    {
                        if title == "Phone Share Stream"
                            && substreams.len() == 2
                            && substreams
                                .iter()
                                .any(|s| s.preview_bytes.as_ref().map(Vec::len) == Some(expected_len))
                        {
                            synced_ok = true;
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            synced_ok,
            "Node B should receive 'Phone Share Stream' inside UiKind::Message with decrypted binary PNG preview bytes"
        );

        // 5. Verify on Emulator Node B's REPL that BOTH the synced `Image` AND the decomposed
        // `Person -> reachable_by -> PhoneNumber` graph are live in `node_b.db`!
        let q_contact = node_b.eval_kcats(
            "workspace".to_string(),
            "[[p? Person \"Maria Silva\"] [p? reachable_by ph?] [ph? PhoneNumber]] [[phone ph?.e164]] graph-query first [phone] 🔍".to_string(),
        );
        assert!(q_contact.ok, "contact graph-query on B failed: {:?}", q_contact.error_message);
        assert_eq!(node_b.stack_strip()[0].summary, "\"+5541999887766\"");

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn task_pipe_ui_drop_slot_cancellation_and_workspace_jobs() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_tasks_{unique_ns}.db"));

        let node = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Task Test Node".to_string(),
            Arc::new(MockHost),
        );

        // 1. Pushing a Program onto ToS surfaces both `▶️` and `launch` in suggested_words!
        let _ = node.eval_kcats(
            "workspace".to_string(),
            "[5000 sleep \"done\"]".to_string(),
        );
        let words = node.suggested_words("workspace".to_string());
        assert!(words.iter().any(|w| w.word == "▶️"));
        assert!(words.iter().any(|w| w.word == "launch"));

        // 2. Launching a producer onto the stack + inspecting slot + calling drop_slot(0)
        //    proves UI inspection does NOT leak an Arc and drop_slot halts the task!
        node.drop_slot(0);
        let setup = node.eval_kcats(
            "workspace".to_string(),
            r#"
            handoff 👥 receiver 🔀 sender
            [🗑️ 15 sleep 1️⃣ "tick" 📮 🗑️] 🎒
            [0 200 1 range 1️⃣ 🪜 ▶️] 🎒
            launch
            "#
            .to_string(),
        );
        assert!(setup.ok, "setup failed: {:?}", setup.error_message);
        assert_eq!(node.stack_strip()[0].type_name, "Task");
        assert!(node.stack_strip()[0].summary.contains("⚙️"));
        assert!(node
            .suggested_words("workspace".to_string())
            .iter()
            .any(|w| w.word == "halt"));

        // Inspect slot 0 (must NOT clone TaskPipe into handle_registry!)
        let tree = node.inspect_slot(0).expect("inspect task slot");
        if let UiKind::PipeView { label, .. } = &tree.nodes[tree.root as usize].kind {
            assert!(label.contains("(running)"));
        } else {
            panic!("expected PipeView for Task slot");
        }

        // Drop slot 0 via UI action -> RAII Drop must abort the producer and drop sender!
        node.drop_slot(0);
        let after_drop = node.eval_kcats(
            "workspace".to_string(),
            "30 sleep pipe-info [senders] 🔍".to_string(),
        );
        assert!(after_drop.ok);
        assert_eq!(
            node.stack_strip()[0].summary,
            "0",
            "expected senders == 0 after UI drop_slot(0) dropped TaskPipe!"
        );
        node.drop_slot(0);

        // 3. Workspace named background job (`bg`, `jobs`, `stop`) publishing live to `"party"`!
        let initial_party_len = node.weave_items("party".to_string()).len();
        let bg_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            "party" weave-pipe
            [🗑️ 20 sleep 1️⃣ "🔔 Hello from background actor!" 📮 🗑️] 🎒
            [0 3 1 range 1️⃣ 🪜 ▶️ 2000 sleep] 🎒
            "party-bot" bg
            jobs
            "#
            .to_string(),
        );
        assert!(bg_res.ok, "bg failed: {:?}", bg_res.error_message);
        assert_eq!(node.stack_strip()[0].summary, "1 item");
        node.drop_slot(0);

        // Wait for background worker to drain weave receivers & self-sub into "party" items!
        let mut delivered = false;
        for _ in 0..25 {
            if node.weave_items("party".to_string()).len() > initial_party_len {
                delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            delivered,
            "expected background job 'party-bot' to publish live messages into 'party'!"
        );

        let stop_res = node.eval_kcats("workspace".to_string(), "\"party-bot\" stop".to_string());
        assert!(stop_res.ok);
        assert_eq!(node.stack_strip()[0].summary, "true");
    }

    #[test]
    fn clean_desktop_node_has_empty_weaves_loaded_schemas_and_persistent_identity() {
        struct MemKeystoreHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
        }
        impl PlatformHost for MemKeystoreHost {
            fn network_state(&self) -> HostNetworkState {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wired".to_string()),
                }
            }
            fn power_state(&self) -> HostPowerState {
                HostPowerState {
                    source: "ac".to_string(),
                    level: None,
                    charging: true,
                    saver: false,
                }
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn on_event(&self, _event: NodeEvent) {}
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_clean_1 = std::env::temp_dir().join(format!("subverse_clean_1_{unique_ns}.db"));
        let db_clean_2 = std::env::temp_dir().join(format!("subverse_clean_2_{unique_ns}.db"));

        let shared_host = Arc::new(MemKeystoreHost {
            store: Mutex::new(HashMap::new()),
        });

        let node1 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_clean_1.to_string_lossy().to_string(),
            "Fedora Workstation".to_string(),
            shared_host.clone(),
        );

        // 1. Weaves start completely empty (no demo weaves)
        assert!(
            node1.weaves().is_empty(),
            "clean node weaves should start empty"
        );

        // 2. No demo photos seeded
        let photos_res = node1.eval_kcats("workspace".to_string(), "photos 📏".to_string());
        assert!(photos_res.ok);
        assert_eq!(node1.stack_strip()[0].summary, "0");
        node1.drop_slot(0);

        // 3. Core graph_node JSON schemas are loaded and inspectable
        let schemas = node1.loaded_schemas();
        assert!(
            schemas.iter().any(|s| s.name == "SubverseIdentity"),
            "expected SubverseIdentity schema loaded"
        );
        assert!(
            schemas.iter().any(|s| s.name == "Person"),
            "expected Person schema loaded"
        );

        // 4. Internal keygen created a root identity stream & SubverseIdentity graph node
        let ident1 = node1.public_identity();
        assert!(!ident1.address.is_empty());
        assert_eq!(ident1.display_name, "Alex Mercer");

        let id_query = node1.eval_kcats("workspace".to_string(), "identity 📏".to_string());
        assert!(id_query.ok);
        assert_eq!(
            node1.stack_strip()[0].summary,
            "1",
            "expected 1 SubverseIdentity node in GraphStore"
        );
        node1.drop_slot(0);

        // 5. Re-initializing with the same persisted keystore seed yields the exact same Subverse address
        let node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_clean_2.to_string_lossy().to_string(),
            "Fedora Workstation".to_string(),
            shared_host,
        );
        assert_eq!(node1.public_identity().address, node2.public_identity().address);
    }

    #[test]
    fn three_way_dh_key_exchange_and_group_chat_across_laptop_phone_emulator() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_3hub_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_3lap_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_3phn_{unique_ns}.db"));
        let db_emu = std::env::temp_dir().join(format!("subverse_3emu_{unique_ns}.db"));

        let laptop = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Fedora Laptop".to_string(),
            Arc::new(MockHost),
        );
        let phone = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let emu = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_emu.to_string_lossy().to_string(),
            "Android Emulator".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(laptop.connect_relay(hub_addr.clone()).ok);
        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(emu.connect_relay(hub_addr).ok);

        for _ in 0..35 {
            let lap_weaves = laptop.weaves();
            let has_phone = lap_weaves.iter().any(|w| w.title == "Pixel Phone");
            let has_emu = lap_weaves.iter().any(|w| w.title == "Android Emulator");
            let phone_sees_lap = phone
                .weaves()
                .iter()
                .any(|w| w.title == "Fedora Laptop");
            let emu_sees_lap = emu
                .weaves()
                .iter()
                .any(|w| w.title == "Fedora Laptop");
            if has_phone && has_emu && phone_sees_lap && emu_sees_lap {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert!(
            laptop
                .weaves()
                .iter()
                .any(|w| w.title == "Pixel Phone"),
            "Laptop should discover Pixel Phone"
        );

        // 1. Real X25519 DH key exchange in pure kcats between Laptop and Pixel Phone via `peer-cards`!
        let seal_res = laptop.eval_kcats(
            "workspace".to_string(),
            r#"
            peer-cards [[device_name] 🔍 "Pixel Phone" =] 🧲 ▶️ first [dh_pubkey] 🔍
            my-dh 🔀 dh-shared "subverse-dm-v1" "key" hkdf
            🔳 🔳 "Top secret from Laptop" aead-seal
            "Pixel Phone" 🔀 send-to
            "#
            .to_string(),
        );
        assert!(seal_res.ok, "DH seal failed: {:?}", seal_res.error_message);

        // Wait for Pixel Phone to receive the sealed ciphertext in its Fedora Laptop DM, then decrypt in kcats!
        let mut phone_dm_id = String::new();
        for _ in 0..45 {
            if let Some(w) = phone
                .weaves()
                .iter()
                .find(|w| w.title == "Fedora Laptop")
            {
                if !phone.weave_items(w.weave_id.clone()).is_empty() {
                    phone_dm_id = w.weave_id.clone();
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(!phone_dm_id.is_empty(), "Phone should receive DM from Laptop");

        // Push the received ciphertext onto Phone's stack and open with Phone's `my-dh` + Laptop's `dh_pubkey`!
        let msg_tree = &phone.weave_items(phone_dm_id)[0].content;
        let content_node = match &msg_tree.nodes[msg_tree.root as usize].kind {
            UiKind::Message { content_node, .. } => *content_node as usize,
            other => panic!("expected UiKind::Message, got {other:?}"),
        };
        let handle = msg_tree.nodes[content_node]
            .item_handle
            .clone()
            .expect("ciphertext item handle");
        phone.tap_item_handle(handle);
        let open_res = phone.eval_kcats(
            "workspace".to_string(),
            r#"
            peer-cards [[device_name] 🔍 "Fedora Laptop" =] 🧲 ▶️ first [dh_pubkey] 🔍
            my-dh 🔀 dh-shared "subverse-dm-v1" "key" hkdf
            🔀 [🔳 🔳] 🪄 aead-open string
            "#
            .to_string(),
        );
        assert!(open_res.ok, "DH open failed: {:?}", open_res.error_message);
        let inspected = phone.inspect_slot(0).expect("decrypted string on ToS");
        assert!(
            matches!(
                &inspected.nodes[inspected.root as usize].kind,
                UiKind::Text { value, .. } if value == "Top secret from Laptop"
            ),
            "expected decrypted 'Top secret from Laptop'"
        );

        // 2. 3-way Group Chat across Laptop + Phone + Emulator (`"party" "Hello all 3!" send-to`)!
        let grp_res = laptop.eval_kcats(
            "workspace".to_string(),
            r#""party" "Hello Phone and Emulator!" send-to"#.to_string(),
        );
        assert!(grp_res.ok, "group send-to failed: {:?}", grp_res.error_message);

        let message_text_eq = |tree: &UiTree, expected: &str| -> bool {
            if let UiKind::Message { content_node, .. } = &tree.nodes[tree.root as usize].kind {
                matches!(
                    &tree.nodes[*content_node as usize].kind,
                    UiKind::Text { value, .. } if value == expected
                )
            } else {
                false
            }
        };

        let mut both_got_group = false;
        for _ in 0..45 {
            let ph_got = phone
                .weave_items("party".to_string())
                .iter()
                .any(|m| message_text_eq(&m.content, "Hello Phone and Emulator!"));
            let em_got = emu
                .weave_items("party".to_string())
                .iter()
                .any(|m| message_text_eq(&m.content, "Hello Phone and Emulator!"));
            if ph_got && em_got {
                both_got_group = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            both_got_group,
            "Both Phone and Emulator should receive Laptop's 3-way group message in 'party'!"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn chat_weave_self_subscribes_and_replays_from_stream_on_restart() {
        struct MemKeystoreHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
        }
        impl PlatformHost for MemKeystoreHost {
            fn network_state(&self) -> HostNetworkState {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wifi".to_string()),
                }
            }
            fn power_state(&self) -> HostPowerState {
                HostPowerState {
                    source: "ac".to_string(),
                    level: None,
                    charging: true,
                    saver: false,
                }
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn on_event(&self, _event: NodeEvent) {}
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_replay_{unique_ns}.db"));

        let shared_host = Arc::new(MemKeystoreHost {
            store: Mutex::new(HashMap::new()),
        });

        let node1 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Replay Node".to_string(),
            shared_host.clone(),
        );

        let send_res = node1.eval_kcats(
            "workspace".to_string(),
            r#""party" "Hello replay" send-to"#.to_string(),
        );
        assert!(send_res.ok, "send-to failed: {:?}", send_res.error_message);

        let mut received = false;
        for _ in 0..30 {
            if !node1.weave_items("party".to_string()).is_empty() {
                received = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(received, "my_stream watcher should surface outbound message");

        // Ensure zero double-feeding
        std::thread::sleep(Duration::from_millis(150));
        let items1 = node1.weave_items("party".to_string());
        assert_eq!(items1.len(), 1, "outbound message must not be double-fed");
        let t1 = &items1[0].content;
        match &t1.nodes[t1.root as usize].kind {
            UiKind::Message {
                is_own,
                content_node,
                sent_at_display,
                ..
            } => {
                assert!(*is_own, "self-subscribed message must have is_own = true");
                assert!(!sent_at_display.is_empty());
                assert!(matches!(
                    &t1.nodes[*content_node as usize].kind,
                    UiKind::Text { value, .. } if value == "Hello replay"
                ));
            }
            other => panic!("expected UiKind::Message, got {other:?}"),
        }

        drop(node1);
        std::thread::sleep(Duration::from_millis(150));

        // Restart node against the same SQLite DB & keystore -> my_stream replays from seq 0 automatically!
        let node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Replay Node".to_string(),
            shared_host,
        );

        let mut replayed = false;
        for _ in 0..30 {
            if !node2.weave_items("party".to_string()).is_empty() {
                replayed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(
            replayed,
            "node2 should replay chat weave items from its persisted group stream on startup"
        );

        let items2 = node2.weave_items("party".to_string());
        assert_eq!(items2.len(), 1);
        let t2 = &items2[0].content;
        if let UiKind::Message {
            is_own,
            content_node,
            ..
        } = &t2.nodes[t2.root as usize].kind
        {
            assert!(*is_own);
            assert!(matches!(
                &t2.nodes[*content_node as usize].kind,
                UiKind::Text { value, .. } if value == "Hello replay"
            ));
        } else {
            panic!("expected replayed UiKind::Message");
        }
    }

    #[test]
    fn custom_new_weave_streams_derived_items_and_optional_local_input() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_custom_weave_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Weave Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Read-only custom weave (`has_local_input == false`) reading a stream and emitting AssociationCards
        let ro_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            "Sensor" new-stream
            [[type Reading] [name "Room Temp"] [temp 22]] association 📮
            [[title "Temp Feed"]
             [inputs [1️⃣]]
             [program [👥 [inputs] 🔍 first 📤 🗑️ 📤 •🗑️ 🔀 [display] 🔍 🔀 📮 🗑️]]] 🎒
            new-weave
            "#
            .to_string(),
        );
        assert!(ro_res.ok, "read-only new-weave failed: {:?}", ro_res.error_message);
        let ro_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected weave_id string on ToS, got {other:?}"),
        };
        node.drop_slot(0);

        let ro_summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == ro_id)
            .expect("Temp Feed registered");
        assert!(!ro_summary.has_local_input);
        assert_eq!(ro_summary.source_count, 1);
        assert_eq!(ro_summary.output_count, 0);
        assert!(node.inspect_weave_program(ro_id.clone()).is_some());

        let mut ro_delivered = false;
        for _ in 0..30 {
            if !node.weave_items(ro_id.clone()).is_empty() {
                ro_delivered = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(ro_delivered, "read-only weave should emit derived Reading card to display");
        let ro_items = node.weave_items(ro_id.clone());
        let ro_root = &ro_items[0].content.nodes[ro_items[0].content.root as usize];
        assert!(matches!(
            &ro_root.kind,
            UiKind::AssociationCard {
                type_label: Some(t),
                title: Some(title),
                ..
            } if t == "Reading" && title == "Room Temp"
        ));

        // Sending text into a read-only weave is ignored / rejected
        node.send_to_weave(ro_id.clone(), "should be ignored".to_string());
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(node.weave_items(ro_id).len(), 1);

        // 2. Interactive custom weave (`[local-input? ✅]`) transforming `local-input` into `display`
        let int_res = node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Shout Box"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ "!" 🔗 •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            new-weave
            "#
            .to_string(),
        );
        assert!(int_res.ok, "interactive new-weave failed: {:?}", int_res.error_message);
        let shout_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected shout weave_id on ToS, got {other:?}"),
        };
        node.drop_slot(0);

        let shout_summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == shout_id)
            .expect("Shout Box registered");
        assert!(shout_summary.has_local_input);

        node.send_to_weave(shout_id.clone(), "Hello".to_string());
        let mut shouted = false;
        for _ in 0..30 {
            if !node.weave_items(shout_id.clone()).is_empty() {
                shouted = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(shouted, "Shout Box weave should transform local-input into display");
        let shout_items = node.weave_items(shout_id);
        let s_root = &shout_items[0].content.nodes[shout_items[0].content.root as usize];
        assert!(matches!(
            &s_root.kind,
            UiKind::Text { value, .. } if value == "Hello!"
        ));
    }

    struct SharedKeystoreHost {
        store: Arc<Mutex<HashMap<String, Vec<u8>>>>,
    }

    impl PlatformHost for SharedKeystoreHost {
        fn network_state(&self) -> HostNetworkState {
            HostNetworkState {
                online: true,
                metered: false,
                saver: false,
                kind: Some("wifi".to_string()),
            }
        }
        fn power_state(&self) -> HostPowerState {
            HostPowerState {
                source: "ac".to_string(),
                level: None,
                charging: true,
                saver: false,
            }
        }
        fn secure_get(&self, key: String) -> Option<Vec<u8>> {
            self.store.lock().unwrap().get(&key).cloned()
        }
        fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
            self.store.lock().unwrap().insert(key, value);
            true
        }
        fn set_multicast_lock(&self, _enabled: bool) {}
        fn launch_payment_uri(&self, _uri: String) -> bool {
            true
        }
        fn on_event(&self, _event: NodeEvent) {}
    }

    #[test]
    fn weaves_persist_across_offline_restart_and_reconnect_with_new_peer_ids() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_pw_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_pw_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_pw_b_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        let a_root = node_a.public_identity().address;
        let b_root = node_b.public_identity().address;
        let peer_id_a_1 = node_a.peer_mesh_status().peer_id;
        let peer_id_b_1 = node_b.peer_mesh_status().peer_id;
        let a_peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let b_peer_wid = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr.clone()).ok);

        // Wait for X25519 DH 1:1 peer weaves on both nodes
        let mut pairwise_ready = false;
        for _ in 0..40 {
            let a_has = node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid);
            let b_has = node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid);
            if a_has && b_has {
                pairwise_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(pairwise_ready, "expected automatic 1:1 peer weaves on both nodes");

        node_a.send_to_weave(a_peer_wid.clone(), "Hello 1:1 before restart".to_string());
        let mut msg1_on_b = false;
        for _ in 0..40 {
            if !node_b.weave_items(b_peer_wid.clone()).is_empty() {
                msg1_on_b = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(msg1_on_b, "node_b should receive initial 1:1 message");

        // Join shared room `"room:trio"` and exchange a room message
        let jr_a = node_a.eval_kcats("workspace".to_string(), r#""room:trio" join-room"#.to_string());
        let jr_b = node_b.eval_kcats("workspace".to_string(), r#""room:trio" join-room"#.to_string());
        assert!(jr_a.ok && jr_b.ok);
        node_a.drop_slot(0);
        node_b.drop_slot(0);
        let mut room_ready = false;
        for _ in 0..40 {
            node_b.send_to_weave("room:trio".to_string(), "Trio hello".to_string());
            std::thread::sleep(Duration::from_millis(150));
            if !node_a.weave_items("room:trio".to_string()).is_empty() {
                room_ready = true;
                break;
            }
        }
        assert!(room_ready, "node_a should receive message in persisted group room:trio");

        // Ingest one photo and create a custom weave "Temp Feed" on node_a
        let png = make_gradient_png(16, 16, 10, 80, 160);
        let img_res = node_a.ingest_shared_image(
            "persist_sample.png".to_string(),
            "image/png".to_string(),
            16,
            16,
            png,
        );
        assert!(img_res.ok);
        node_a.drop_slot(0);

        let cw_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Temp Feed"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            new-weave
            "#
            .to_string(),
        );
        assert!(cw_res.ok, "custom new-weave failed: {:?}", cw_res.error_message);
        let temp_wid = match node_a.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected temp weave_id on ToS, got {other:?}"),
        };
        node_a.drop_slot(0);

        // Allow async custom weave / media / vault flushes to land in sqlite before restart
        std::thread::sleep(Duration::from_millis(200));

        // Shut down BOTH nodes cleanly so node_a2 starts completely offline from node_b
        drop(node_a);
        drop(node_b);
        std::thread::sleep(Duration::from_millis(150));

        let node_a2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );

        assert_ne!(
            node_a2.peer_mesh_status().peer_id,
            peer_id_a_1,
            "libp2p PeerId must rotate across restarts"
        );
        assert_eq!(
            node_a2.public_identity().address,
            a_root,
            "persistent root identity address must remain identical"
        );

        // Immediately offline at startup: persisted weaves, messages, photos, and vault are present!
        let a2_weaves = node_a2.weaves();
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == a_peer_wid),
            "offline restart must hydrate 1:1 peer weave; got {a2_weaves:?}"
        );
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == "room:trio"),
            "offline restart must hydrate room:trio weave; got {a2_weaves:?}"
        );
        assert!(
            a2_weaves.iter().any(|w| w.weave_id == temp_wid),
            "offline restart must hydrate custom Temp Feed weave; got {a2_weaves:?}"
        );

        let a2_p2p_items = node_a2.weave_items(a_peer_wid.clone());
        assert!(
            a2_p2p_items.iter().any(|wi| matches!(
                &wi.content.nodes[wi.content.root as usize].kind,
                UiKind::Message { content_node, .. }
                    if matches!(&wi.content.nodes[*content_node as usize].kind, UiKind::Text { value, .. } if value == "Hello 1:1 before restart")
            )),
            "persisted 1:1 message must replay offline on startup"
        );
        assert!(
            !node_a2.weave_items("room:trio".to_string()).is_empty(),
            "persisted room:trio messages must replay offline on startup"
        );

        let pcount_res = node_a2.eval_kcats("workspace".to_string(), "photos 📏".to_string());
        assert!(pcount_res.ok, "photos count eval failed: {:?}", pcount_res.error_message);
        assert_eq!(node_a2.stack_strip()[0].summary, "1");
        node_a2.drop_slot(0);

        let vault_res = node_a2.eval_kcats("workspace".to_string(), "vault".to_string());
        assert!(vault_res.ok, "vault eval failed: {:?}", vault_res.error_message);
        let vlookup_res = node_a2.eval_kcats(
            "workspace".to_string(),
            "👥 [vault_stream] 🔍 🔀 [weaves_stream] 🔍".to_string(),
        );
        assert!(vlookup_res.ok, "vault lookup failed: {:?}", vlookup_res.error_message);
        assert_eq!(node_a2.stack_strip().len(), 2);
        let vs_tree = node_a2.inspect_slot(1).expect("vault_stream string at slot 1");
        assert!(matches!(
            &vs_tree.nodes[vs_tree.root as usize].kind,
            UiKind::Text { value, .. } if value == &node_a2.keys.vault_cap.stream_id
        ));
        node_a2.drop_slot(0);
        node_a2.drop_slot(0);

        // Now start node_b2 WITHOUT calling connect_relay on either node: saved relay auto-reconnects!
        let node_b2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );
        assert_ne!(
            node_b2.peer_mesh_status().peer_id,
            peer_id_b_1,
            "node_b2 libp2p PeerId must also rotate across restarts"
        );

        let mut auto_reconnected = false;
        for _ in 0..40 {
            if !node_a2.peer_mesh_status().connected_peers.is_empty()
                && !node_b2.peer_mesh_status().connected_peers.is_empty()
            {
                auto_reconnected = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(auto_reconnected, "saved relays should auto-reconnect after restart");

        node_b2.send_to_weave(
            b_peer_wid.clone(),
            "After reconnect with new PeerId".to_string(),
        );
        let mut delivered_after = false;
        for _ in 0..45 {
            let items = node_a2.weave_items(a_peer_wid.clone());
            if items.len() == 2
                && items.iter().any(|wi| matches!(
                    &wi.content.nodes[wi.content.root as usize].kind,
                    UiKind::Message { content_node, .. }
                        if matches!(&wi.content.nodes[*content_node as usize].kind, UiKind::Text { value, .. } if value == "After reconnect with new PeerId")
                ))
            {
                delivered_after = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            delivered_after,
            "new message after restart must arrive in the SAME peer:<root> weave; got {:?}",
            node_a2.weave_items(a_peer_wid.clone())
        );
        assert_eq!(
            node_a2
                .weaves()
                .iter()
                .filter(|w| w.weave_id == a_peer_wid)
                .count(),
            1,
            "must not create duplicate 1:1 peer weave when PeerId rotates"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn seed_only_vault_recovery_restores_weaves_and_messages_onto_wiped_db() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_seed_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_seed_a_{unique_ns}.db"));
        let db_a_wiped = std::env::temp_dir().join(format!("subverse_seed_a_wiped_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_seed_b_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_b = Arc::new(Mutex::new(HashMap::new()));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Phone B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_b),
            }),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr");
        let plain_hub_addr = hub_addr.split("/p2p/").next().unwrap().to_string();

        let a_root = node_a.public_identity().address;
        let b_root = node_b.public_identity().address;
        let a_peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let b_peer_wid = format!("peer:{}", &a_root[..16.min(a_root.len())]);

        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr.clone()).ok);
        node_a.set_shipping_address("42 Recovery Way".to_string());

        let mut pairwise_ready = false;
        for _ in 0..40 {
            if node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid)
                && node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid)
            {
                pairwise_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(pairwise_ready);

        node_a.send_to_weave(a_peer_wid.clone(), "Secret 1:1 history".to_string());
        node_b.send_to_weave(b_peer_wid.clone(), "Reply 1:1 history".to_string());
        let jr_a = node_a.eval_kcats("workspace".to_string(), r#""party" join-room"#.to_string());
        assert!(jr_a.ok);
        node_a.drop_slot(0);
        node_a.send_to_weave("party".to_string(), "Party seed recovery".to_string());

        let mut msgs_ready = false;
        for _ in 0..40 {
            let a_p2p = node_a.weave_items(a_peer_wid.clone());
            let b_p2p = node_b.weave_items(b_peer_wid.clone());
            let a_party = node_a.weave_items("party".to_string());
            if a_p2p.len() == 2 && b_p2p.len() == 2 && a_party.len() == 1 {
                msgs_ready = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(msgs_ready, "expected both 1:1 messages and party message sealed before backup");

        // Mirror node_a's public root and blind opaque ciphertext of vault, role streams, and weave streams onto hub_peer!
        let root_sync_spec = assoc::Association::derive_iter([
            (fit!("id"), node_a.keys.root_address.clone().fit()),
            (fit!("root-id"), node_a.keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), node_a.keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(3)),
            (fit!("timeout-ms"), Item::Int(2500)),
        ])
        .fit();
        block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), root_sync_spec).into_future())
            .expect("hub should sync public root stream");

        let mut blind_caps: Vec<(String, [u8; 32], u64)> = Vec::new();
        let v_ts = stream_tree_size_in_store(&db_a, &node_a.keys.vault_cap.stream_id).max(1);
        blind_caps.push((
            node_a.keys.vault_cap.stream_id.clone(),
            node_a.keys.vault_cap.pubkey,
            v_ts,
        ));
        {
            let g = node_a.inner.lock().unwrap();
            for role in ["settings", "weaves", "contacts"] {
                if let Some(cap) = g.role_caps.get(role) {
                    let ts = stream_tree_size_in_store(&db_a, &cap.stream_id);
                    if ts > 0 {
                        blind_caps.push((cap.stream_id.clone(), cap.pubkey, ts));
                    }
                }
            }
            for wid in [&a_peer_wid, &"party".to_string()] {
                if let Some(w) = g.weaves.get(wid) {
                    for icap in &w.input_caps {
                        let ts = stream_tree_size_in_store(&db_a, &icap.stream_id);
                        if ts > 0 {
                            blind_caps.push((icap.stream_id.clone(), icap.pubkey, ts));
                        }
                    }
                }
            }
        }
        for (sid, pk, min_ts) in &blind_caps {
            let spec = assoc::Association::derive_iter([
                (fit!("id"), sid.clone().fit()),
                (fit!("pubkey"), pk.to_vec().fit()),
                (fit!("encrypted"), true.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(*min_ts as i64)),
                (fit!("timeout-ms"), Item::Int(2500)),
            ])
            .fit();
            block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), spec).into_future())
                .expect("hub should sync blind encrypted stream chunks");
        }

        // Verify hub_peer holds ONLY opaque encrypted chunks and ZERO readable plaintext!
        assert_eq!(
            read_stream_with_frontier(&hub_db, &node_a.keys.vault_cap.stream_id).1,
            0,
            "blind hub relay must not be able to decrypt Private Vault entries"
        );
        assert!(
            stream_tree_size_in_store(&hub_db, &node_a.keys.vault_cap.stream_id) >= 1,
            "blind hub relay must hold sealed Private Vault chunks"
        );
        let root_sid_expected = node_a.keys.root_address.clone();

        // Drop BOTH node_a and node_b so hub_peer is the ONLY online peer!
        drop(node_a);
        drop(node_b);
        std::thread::sleep(Duration::from_millis(150));

        // Recover onto a brand-new empty SQLite DB using ONLY the keystore root_seed_v1!
        let node_a_recovered = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a_wiped.to_string_lossy().to_string(),
            "Laptop A".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_a),
            }),
        );
        assert_eq!(node_a_recovered.public_identity().address, root_sid_expected);
        assert!(node_a_recovered.connect_relay(plain_hub_addr).ok);

        let mut recovered_ok = false;
        for _ in 0..45 {
            let weaves = node_a_recovered.weaves();
            let has_p2p = weaves.iter().any(|w| w.weave_id == a_peer_wid);
            let has_party = weaves.iter().any(|w| w.weave_id == "party");
            let p2p_items = node_a_recovered.weave_items(a_peer_wid.clone());
            let party_items = node_a_recovered.weave_items("party".to_string());
            let root_sz = stream_tree_size_in_store(&db_a_wiped, &root_sid_expected);
            if node_a_recovered.shipping_address() == "42 Recovery Way"
                && has_p2p
                && has_party
                && p2p_items.len() == 2
                && party_items.len() == 1
                && root_sz == 3
            {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            recovered_ok,
            "seed-only recovery failed: shipping={:?} weaves={:?} p2p={} party={} root_sz={}",
            node_a_recovered.shipping_address(),
            node_a_recovered.weaves(),
            node_a_recovered.weave_items(a_peer_wid.clone()).len(),
            node_a_recovered.weave_items("party".to_string()).len(),
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
        );

        let id_count_res = node_a_recovered.eval_kcats("workspace".to_string(), "identity 📏".to_string());
        assert!(id_count_res.ok, "identity query failed: {:?}", id_count_res.error_message);
        assert_eq!(node_a_recovered.stack_strip()[0].summary, "1");
        node_a_recovered.drop_slot(0);
        assert_eq!(
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
            3,
            "root stream must recover cleanly without forking"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn query_photos_then_send_to_dm_weave_syncs_blob_bytes_across_peers() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_img_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_img_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_img_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Photo Sender".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Photo Viewer".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        for _ in 0..35 {
            let a_sees_b = node_a.weaves().iter().any(|w| w.title == "Photo Viewer");
            let b_sees_a = node_b.weaves().iter().any(|w| w.title == "Photo Sender");
            if a_sees_b && b_sees_a {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Viewer")
            .expect("Node A should discover Photo Viewer")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Sender")
            .expect("Node B should discover Photo Sender")
            .weave_id;

        let png_bytes = make_gradient_png(48, 48, 30, 140, 210);
        let ing = node_a.ingest_shared_image(
            "photo.png".to_string(),
            "image/png".to_string(),
            48,
            48,
            png_bytes.clone(),
        );
        assert!(ing.ok, "ingest_shared_image failed: {:?}", ing.error_message);

        // Query via `photos` (`graph-query`), which converts JSON byte arrays into `Item::List` of ints!
        let q_res = node_a.eval_kcats("workspace".to_string(), "🗑️ photos first".to_string());
        assert!(q_res.ok, "photos query failed: {:?}", q_res.error_message);
        assert_eq!(node_a.stack_strip()[0].type_name, "Image");

        let send_res = node_a.send_stack_slot_to_weave(0, dm_b_on_a);
        assert!(send_res.ok, "send_stack_slot_to_weave failed: {:?}", send_res.error_message);

        let mut synced_bytes: Option<Vec<u8>> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let UiKind::Image { preview_bytes: Some(ref b), .. } =
                        &t.nodes[*content_node as usize].kind
                    {
                        synced_bytes = Some(b.clone());
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(
            synced_bytes.as_deref(),
            Some(png_bytes.as_slice()),
            "Node B should sync Blob stream and render decrypted PNG bytes even when sent from graph-query!"
        );

        let b_summary = node_b
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == dm_a_on_b)
            .expect("DM weave summary on B");
        assert!(
            b_summary.preview.contains("🖼️"),
            "Expected friendly image preview in weave summary, got: {:?}",
            b_summary.preview
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn nested_product_photo_syncs_blob_and_fallback_resolves_by_sha256() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_prod_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_prod_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_prod_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Shop Peer".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Buyer Peer".to_string(),
            Arc::new(MockHost),
        );

        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = TOKIO_RT
            .block_on(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(node_a.connect_relay(hub_addr.clone()).ok);
        assert!(node_b.connect_relay(hub_addr).ok);

        for _ in 0..35 {
            let a_sees_b = node_a.weaves().iter().any(|w| w.title == "Buyer Peer");
            let b_sees_a = node_b.weaves().iter().any(|w| w.title == "Shop Peer");
            if a_sees_b && b_sees_a {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Buyer Peer")
            .expect("Node A should discover Buyer Peer")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Shop Peer")
            .expect("Node B should discover Shop Peer")
            .weave_id;

        let png_bytes = make_gradient_png(36, 36, 210, 80, 45);
        assert!(node_a
            .ingest_shared_image(
                "mug.png".to_string(),
                "image/png".to_string(),
                36,
                36,
                png_bytes.clone(),
            )
            .ok);

        // Verify content-addressed sha256 Blob fallback when blob_stream_id has no chunks
        let sha_hex = hex::encode(Sha256::digest(&png_bytes));
        let mut fallback_entries = BTreeMap::new();
        fallback_entries.insert(
            "blob_stream_id".to_string(),
            "missing_blob_stream_id".to_string().fit(),
        );
        fallback_entries.insert("sha256".to_string(), sha_hex.fit());
        assert_eq!(
            mapper::resolve_blob_bytes(&db_a, &fallback_entries).as_deref(),
            Some(png_bytes.as_slice()),
            "resolve_blob_bytes should fall back to content-addressed Blob node by sha256"
        );

        let wrap_res = node_a.eval_kcats(
            "workspace".to_string(),
            r#"🗑️ photos first [[type Product] [id "prod_mug"] [name "Ceramic Mug"] [price 24]] association 🔀 [photo] 🔀 assign"#
                .to_string(),
        );
        assert!(wrap_res.ok, "wrap product failed: {:?}", wrap_res.error_message);
        assert!(node_a.send_stack_slot_to_weave(0, dm_b_on_a).ok);

        let mut card_media_bytes: Option<Vec<u8>> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let UiKind::AssociationCard {
                        media_node: Some(m_idx),
                        ..
                    } = &t.nodes[*content_node as usize].kind
                    {
                        if let UiKind::Image {
                            preview_bytes: Some(ref b),
                            ..
                        } = &t.nodes[*m_idx as usize].kind
                        {
                            card_media_bytes = Some(b.clone());
                            break;
                        }
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(
            card_media_bytes.as_deref(),
            Some(png_bytes.as_slice()),
            "Nested [photo] inside Product AssociationCard should sync Blob stream and populate media_node preview_bytes!"
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn notification_module_predicates_watermarks_and_custom_weaves() {
        struct RecordingHost {
            store: Mutex<HashMap<String, Vec<u8>>>,
            notifications: Mutex<Vec<NotificationPayload>>,
        }
        impl RecordingHost {
            fn new() -> Self {
                Self {
                    store: Mutex::new(HashMap::new()),
                    notifications: Mutex::new(Vec::new()),
                }
            }
            fn take_notifications(&self) -> Vec<NotificationPayload> {
                std::mem::take(&mut *self.notifications.lock().unwrap())
            }
        }
        impl PlatformHost for RecordingHost {
            fn network_state(&self) -> HostNetworkState {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wifi".to_string()),
                }
            }
            fn power_state(&self) -> HostPowerState {
                HostPowerState {
                    source: "battery".to_string(),
                    level: Some(85),
                    charging: false,
                    saver: false,
                }
            }
            fn secure_get(&self, key: String) -> Option<Vec<u8>> {
                self.store.lock().unwrap().get(&key).cloned()
            }
            fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
                self.store.lock().unwrap().insert(key, value);
                true
            }
            fn set_multicast_lock(&self, _enabled: bool) {}
            fn launch_payment_uri(&self, _uri: String) -> bool {
                true
            }
            fn on_event(&self, event: NodeEvent) {
                if let NodeEvent::Notify { notification } = event {
                    self.notifications.lock().unwrap().push(notification);
                }
            }
        }

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_nhub_{unique_ns}.db"));
        let db_sender = std::env::temp_dir().join(format!("subverse_nsender_{unique_ns}.db"));
        let db_recv = std::env::temp_dir().join(format!("subverse_nrecv_{unique_ns}.db"));

        let sender_host = Arc::new(RecordingHost::new());
        let recv_host = Arc::new(RecordingHost::new());

        let sender_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_sender.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            sender_host,
        );
        let recv_node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_recv.to_string_lossy().to_string(),
            "Alex Phone".to_string(),
            recv_host.clone(),
        );

        // 1. Custom `new-weave` defaults to `[silent]` when `[notify ...]` is omitted
        let silent_weave_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "Silent Feed"]
             [local-input? ✅]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            new-weave
            "#
            .to_string(),
        );
        assert!(
            silent_weave_res.ok,
            "silent custom weave failed: {:?}",
            silent_weave_res.error_message
        );
        recv_node.drop_slot(0);
        let silent_summary = recv_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "Silent Feed")
            .unwrap();
        assert_eq!(silent_summary.category, WeaveCategory::Custom);
        assert!(silent_summary.is_muted);
        assert!(silent_summary.notify_inherited);
        assert_eq!(silent_summary.notify_predicate, "[silent]");

        recv_node.send_to_weave("weave_silent_feed".to_string(), "Quiet ping".to_string());
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(recv_node.weave_items("weave_silent_feed".to_string()).len(), 1);
        assert!(
            recv_host.take_notifications().is_empty(),
            "custom weave without [notify ...] must default to silent"
        );

        // 2. Custom `new-weave` with `[notify ...]` predicate + Notification association override
        let alert_weave_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            "Ticks" new-stream
            [[btc_usd 95000]] association 📮
            [[btc_usd 105000]] association 📮
            [[title "BTC Watcher"]
             [inputs [1️⃣]]
             [notify [[btc_usd] 🔍 100000 >= [🗑️ [[type Notification] [title "BTC Alert"] [body "Crossed $100k!"] [urgent? ✅]]] [🔳] ↔️]]
             [program [👥 [inputs] 🔍 first 📤 🗑️ 🗑️
                       [✅] [🗑️ 👥 [inputs] 🔍 first 📤 •🗑️ over [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]] 🎒
            new-weave
            "#
            .to_string(),
        );
        assert!(
            alert_weave_res.ok,
            "BTC Watcher new-weave failed: {:?}",
            alert_weave_res.error_message
        );
        recv_node.drop_slot(0);

        let mut btc_notifs = Vec::new();
        for _ in 0..30 {
            btc_notifs.extend(recv_host.take_notifications());
            if !btc_notifs.is_empty() && recv_node.weave_items("weave_btc_watcher".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert_eq!(btc_notifs.len(), 1, "only >= 100000 tick should notify");
        assert_eq!(btc_notifs[0].title, "BTC Alert");
        assert_eq!(btc_notifs[0].body, "Crossed $100k!");
        assert!(btc_notifs[0].urgent);

        // 3. Raw empty list `[]` (`all`) passed to `new-weave` `[notify []]` notifies on items
        let raw_all_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            [[title "All Box"]
             [local-input? ✅]
             [notify []]
             [program [[✅] [🗑️ 👥 [local-input] 🔍 📤 •🗑️ •👥 🔀 [display] 🔍 🔀 📮 🗑️] ⏳ ▶️]]]
            new-weave
            "#
            .to_string(),
        );
        assert!(raw_all_res.ok, "All Box failed: {:?}", raw_all_res.error_message);
        recv_node.drop_slot(0);
        let all_box_summary = recv_node
            .weaves()
            .into_iter()
            .find(|w| w.title == "All Box")
            .unwrap();
        assert!(!all_box_summary.is_muted);
        assert_eq!(all_box_summary.notify_predicate, "[]");

        recv_node.send_to_weave("weave_all_box".to_string(), "Ping All".to_string());
        let mut all_box_notifs = Vec::new();
        for _ in 0..25 {
            all_box_notifs.extend(recv_host.take_notifications());
            if !all_box_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert_eq!(all_box_notifs.len(), 1);
        assert_eq!(all_box_notifs[0].body, "Ping All");

        // 4. Live P2P chat over Relay Hub: default [all] notifies, foreground suppresses
        let hub_cfg = parse_kcats_literal(&format!(
            r#"[[listen ["/ip4/127.0.0.1/tcp/0"]] [relay-server ✅] [mdns 🔳] [db "{}"]]"#,
            hub_db.display()
        ));
        let hub_peer = block_on_tokio(kcats_p2p::peer_start(hub_cfg).into_future())
            .expect("hub peer-start");
        let hub_addr = extract_assoc_entries(&hub_peer)
            .and_then(|e| match e.get("addrs") {
                Some(Item::List(l)) => l.front().and_then(item_as_str),
                _ => None,
            })
            .expect("hub listen addr")
            .split("/p2p/")
            .next()
            .unwrap()
            .to_string();

        assert!(sender_node.connect_relay(hub_addr.clone()).ok);
        assert!(recv_node.connect_relay(hub_addr.clone()).ok);

        for _ in 0..35 {
            if recv_node
                .weaves()
                .iter()
                .any(|w| w.title == "Alice Phone")
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(recv_node.weaves().iter().any(|w| w.title == "Alice Phone"));

        let send1 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#""party" "Hey Alex, want pizza?" send-to"#.to_string(),
        );
        assert!(send1.ok);

        let mut p2p_notifs = Vec::new();
        for _ in 0..60 {
            p2p_notifs.extend(recv_host.take_notifications());
            if !p2p_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(p2p_notifs.len(), 1, "group message should notify by default");
        assert_eq!(p2p_notifs[0].weave_id, "party");
        assert_eq!(p2p_notifs[0].body, "Hey Alex, want pizza?");

        // Suppress notifications while viewing `party` in foreground
        recv_node.set_active_foreground_weave(Some("party".to_string()));
        let send2 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#""party" "Quiet while open" send-to"#.to_string(),
        );
        assert!(send2.ok);
        for _ in 0..35 {
            if recv_node.weave_items("party".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert_eq!(recv_node.weave_items("party".to_string()).len(), 2);
        std::thread::sleep(Duration::from_millis(120));
        assert!(
            recv_host.take_notifications().is_empty(),
            "foreground weave must suppress notifications"
        );
        recv_node.set_active_foreground_weave(None);

        // 5. REPL words (`notify-when`, `notify-policy`, `reset-notify`), `min-trust`, and sandbox safety
        let nw_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#""party" [["pizza" "urgent"] keywords] notify-when"#.to_string(),
        );
        assert!(nw_res.ok, "notify-when failed: {:?}", nw_res.error_message);
        recv_node.drop_slot(0);

        let pol_res = recv_node.eval_kcats(
            "workspace".to_string(),
            r#""party" notify-policy"#.to_string(),
        );
        assert!(pol_res.ok);
        assert!(recv_node.eval_kcats("workspace".to_string(), "emit".to_string()).ok);
        let pol_tree = recv_node.inspect_slot(0).expect("emitted policy on ToS");
        assert!(
            matches!(
                &pol_tree.nodes[pol_tree.root as usize].kind,
                UiKind::Text { value, .. } if value.contains("keywords")
            ),
            "expected emitted notify-policy to contain 'keywords'"
        );
        recv_node.drop_slot(0);

        let kw_report = recv_node.test_weave_notify_policy(
            "party".to_string(),
            r#"[["pizza"] keywords]"#.to_string(),
        );
        assert!(kw_report.valid);
        assert_eq!(kw_report.matched_count, 1);
        assert_eq!(kw_report.total_tested, 2);

        let mention_report =
            recv_node.test_weave_notify_policy("party".to_string(), "[mentions]".to_string());
        assert!(mention_report.valid);
        assert_eq!(mention_report.matched_count, 1);

        // Trust predicate: 0 for unknown sender -> after adding Person trust 5, `1 min-trust` & `5 min-trust` match!
        let trust_before =
            recv_node.test_weave_notify_policy("party".to_string(), "[1 min-trust]".to_string());
        assert!(trust_before.valid);
        assert_eq!(trust_before.matched_count, 0);

        let add_trust = recv_node.eval_kcats(
            "workspace".to_string(),
            r#"
            "TrustBook" new-stream stream-info [id] 🔍
            [[type Person] [name "Alice Phone"] [trust 5]] graph-node 🗑️
            "#
            .to_string(),
        );
        assert!(add_trust.ok, "adding Person trust failed: {:?}", add_trust.error_message);

        let trust_5 =
            recv_node.test_weave_notify_policy("party".to_string(), "[5 min-trust]".to_string());
        assert!(trust_5.valid);
        assert_eq!(trust_5.matched_count, 2);
        let trust_10 =
            recv_node.test_weave_notify_policy("party".to_string(), "[10 min-trust]".to_string());
        assert!(trust_10.valid);
        assert_eq!(trust_10.matched_count, 0);

        // Sandbox safety: file I/O rejected & infinite loop bounded
        let io_blocked = recv_node.test_weave_notify_policy(
            "party".to_string(),
            r#"["/etc/passwd" file-out slurp]"#.to_string(),
        );
        assert!(!io_blocked.valid);
        assert!(io_blocked
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("word is not defined"));

        let loop_blocked = recv_node.test_weave_notify_policy(
            "party".to_string(),
            "[✅ [🗑️ ✅] 🌀 ▶️]".to_string(),
        );
        assert!(!loop_blocked.valid);
        assert!(loop_blocked
            .error_message
            .as_deref()
            .unwrap_or("")
            .contains("step budget"));

        // Persist `[mentions]` for `party` before restarting `recv_node`
        assert!(recv_node.set_weave_notify_policy("party".to_string(), Some("[mentions]".to_string())).ok);
        drop(recv_node);
        std::thread::sleep(Duration::from_millis(200));
        let _ = recv_host.take_notifications();

        // 6. Restart on same SQLite DB & keystore: replays messages into `weave_items` with ZERO duplicate notifications!
        let recv_node2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_recv.to_string_lossy().to_string(),
            "Alex Phone".to_string(),
            recv_host.clone(),
        );
        assert!(recv_node2.connect_relay(hub_addr).ok);

        for _ in 0..45 {
            if recv_node2.weave_items("party".to_string()).len() >= 2 {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert_eq!(recv_node2.weave_items("party".to_string()).len(), 2);
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            recv_host.take_notifications().is_empty(),
            "replayed items past subverse_notify_v1 cursor must emit 0 duplicate notifications"
        );
        let party_after = recv_node2
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == "party")
            .unwrap();
        assert_eq!(party_after.notify_predicate, "[mentions]");
        assert!(!party_after.notify_inherited);

        // New message matching `[mentions]` fires 1 notification after restart
        let send3 = sender_node.eval_kcats(
            "workspace".to_string(),
            r#""party" "Hey Alex, dinner ready!" send-to"#.to_string(),
        );
        assert!(send3.ok);
        let mut post_restart_notifs = Vec::new();
        for _ in 0..60 {
            post_restart_notifs.extend(recv_host.take_notifications());
            if !post_restart_notifs.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert_eq!(post_restart_notifs.len(), 1);
        assert_eq!(post_restart_notifs[0].body, "Hey Alex, dinner ready!");

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }
}
