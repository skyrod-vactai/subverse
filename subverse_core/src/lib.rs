pub mod mapper;
pub mod ui_model;
pub mod vcard;

pub use ui_model::*;

use cache::cache::Cache;
use kcats::axiom;
use kcats::config::PlatformConfig;
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize::{self, Emit};
use kcats::types::container::associative as assoc;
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
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::future::IntoFuture;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

static TOKIO_RT: Lazy<Runtime> =
    Lazy::new(|| Runtime::new().expect("Failed to initialize Tokio runtime"));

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
             [definition [[[_subverse_op "checkout"]] 🔀 [items] 🔀 assign]]]]]"#;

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
    item: Item,
}

struct WeaveInstance {
    summary: WeaveSummary,
    program_source: Option<String>,
    items: Vec<WeaveRecord>,
    local_input_pipe: Option<Handoff<Item>>,
    local_input_rx: Option<flume::Receiver<Item>>,
    task_handle: Option<Item>,
    remote_peer_id: Option<String>,
    routes_via_outbox: bool,
}

struct SessionInner {
    env: Environment,
    peer_assoc: Item,
    peer_id: String,
    device_name: String,
    public_identity: PublicIdentity,
    outbox_pipe: Option<Item>,
    outbox_spec: Option<(String, Vec<u8>, Option<Vec<u8>>)>,
    local_index_pipe: Option<Item>,
    watched_remote_peers: HashSet<String>,
    last_peer_count: usize,
    weaves: HashMap<String, WeaveInstance>,
    weave_order: Vec<String>,
    handoff_labels: HashMap<usize, String>,
    jobs: BTreeMap<String, Item>,
    shipping_address: String,
    history: Vec<HistoryEntry>,
    handles: HashMap<String, Item>,
    next_handle_seq: u64,
    next_msg_seq: u64,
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
    static DB_EVAL_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));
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
            if let Ok(mut dict) =
                kcats::types::container::dictionary::Dictionary::try_derive(top)
            {
                dict.resolve();
                env.dictionary = dict;
            }
        }
    }
    env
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

async fn sync_single_stream_capability(
    peer_assoc: &Item,
    sid: String,
    pk_bytes: [u8; 32],
    key_bytes_opt: Option<[u8; 32]>,
) {
    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.fit()),
        (fit!("pubkey"), pk_bytes.to_vec().fit()),
        (fit!("timeout-ms"), Item::Int(5000)),
    ];
    if let Some(k) = key_bytes_opt {
        spec_pairs.push((fit!("key"), k.to_vec().fit()));
    }
    let spec = assoc::Association::derive_iter(spec_pairs).fit();
    let _ = kcats_p2p::stream_sync(peer_assoc.clone(), spec)
        .into_future()
        .await;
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
            entries.get("id").and_then(mapper::resolve_stream_id_field),
            entries.get("pubkey").and_then(mapper::resolve_bytes_32_field),
        ) {
            let key_opt = entries.get("key").and_then(mapper::resolve_bytes_32_field);
            sync_single_stream_capability(peer_assoc, sid.clone(), pk, key_opt).await;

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
            sync_single_stream_capability(peer_assoc, blob_sid, blob_pk, blob_key).await;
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
        sync_single_stream_capability(peer_assoc, c_sid, c_pk, c_key).await;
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
        if let Some(sid) = entries.get("id").and_then(mapper::resolve_stream_id_field) {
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

fn seed_demo_weaves(
    root_address: &str,
) -> (
    Vec<String>,
    HashMap<String, WeaveInstance>,
    HashMap<usize, String>,
) {
    let order = vec![
        "workspace".to_string(),
        "party".to_string(),
        "llm".to_string(),
        "shoes".to_string(),
    ];
    let mut map = HashMap::new();
    let mut handoff_labels = HashMap::new();
    let base_ts = now_epoch_ms();

    map.insert(
        "workspace".to_string(),
        WeaveInstance {
            summary: WeaveSummary {
                weave_id: "workspace".to_string(),
                title: "Personal Workspace".to_string(),
                avatar_glyph: "🗂️".to_string(),
                has_local_input: false,
                is_anonymous: false,
                provenance: "Private kcats REPL over local subverse.db (schemas loaded)".to_string(),
                preview: "Try: schemas, \"Image\" schema, photos, contacts, peers".to_string(),
                source_count: 1,
                output_count: 0,
                is_running: false,
            },
            program_source: None,
            items: vec![WeaveRecord {
                id: "w_0".to_string(),
                item: "REPL over subverse.db (schemas loaded). Try `schemas`, `\"Image\" schema`, `photos`, `contacts`, `peers`, or share photos/contacts from Android!"
                    .to_string()
                    .fit(),
            }],
            local_input_pipe: None,
            local_input_rx: None,
            task_handle: None,
            remote_peer_id: None,
            routes_via_outbox: false,
        },
    );

    let (party_pipe, party_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(party_pipe.id, "Saturday Party".to_string());
    map.insert(
        "party".to_string(),
        WeaveInstance {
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
            },
            program_source: Some(
                ";; Built-in group chat weave\n;; inputs: [my_stream ...peers]\n;; outputs: [my_stream]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "p_1".to_string(),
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
            remote_peer_id: None,
            routes_via_outbox: true,
        },
    );

    let llm_prog = parse_kcats_literal(
        "[[[i? Image [[evening \"Sat Night\"]]]] [i?] graph-query [[i] 🔍] 🚜 ▶️]",
    );
    let (llm_pipe, llm_rx) = Handoff::unbounded_sink();
    handoff_labels.insert(llm_pipe.id, "Local Assistant".to_string());
    map.insert(
        "llm".to_string(),
        WeaveInstance {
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
            },
            program_source: Some(
                ";; Local Assistant weave\n;; local-input -> query quotation suggestions -> display"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "l_1".to_string(),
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
                    item: make_message_item("agent_llm", "Assistant", base_ts - 85_000, llm_prog),
                },
            ],
            local_input_pipe: Some(llm_pipe),
            local_input_rx: Some(llm_rx),
            task_handle: None,
            remote_peer_id: None,
            routes_via_outbox: false,
        },
    );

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
    handoff_labels.insert(shoes_pipe.id, "Joe's Shoes".to_string());
    map.insert(
        "shoes".to_string(),
        WeaveInstance {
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
            },
            program_source: Some(
                ";; Merchant catalog weave\n;; inputs: [my_stream merchant_catalog]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: vec![
                WeaveRecord {
                    id: "s_1".to_string(),
                    item: make_message_item(
                        root_address,
                        "You",
                        base_ts - 50_000,
                        "Hi, I'm looking for men's dress shoes size 10"
                            .to_string()
                            .fit(),
                    ),
                },
                WeaveRecord {
                    id: "s_2".to_string(),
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
            remote_peer_id: None,
            routes_via_outbox: false,
        },
    );

    (order, map, handoff_labels)
}

fn load_or_generate_seed(host: &Arc<dyn PlatformHost>, key_name: &str, fallback_tag: &str) -> Vec<u8> {
    match host.secure_get(key_name.to_string()) {
        Some(existing) if existing.len() == 32 => existing,
        _ => {
            let mut rng_env = Environment::default();
            let generated = if serialize::parse_input(&mut rng_env, "32 random".to_string()).is_ok()
            {
                let out = block_on_tokio(axiom::eval(rng_env));
                match out.stack.front() {
                    Some(Item::Bytes(b)) if b.len() == 32 => b.to_vec(),
                    _ => Sha256::digest(fallback_tag.as_bytes()).to_vec(),
                }
            } else {
                Sha256::digest(fallback_tag.as_bytes()).to_vec()
            };
            let _ = host.secure_set(key_name.to_string(), generated.clone());
            generated
        }
    }
}

fn bootstrap_internal_identity(
    host: &Arc<dyn PlatformHost>,
    peer_assoc: &Item,
    clean_dev_name: &str,
) -> (PublicIdentity, Item, Option<Vec<u8>>) {
    let seed_bytes = load_or_generate_seed(
        host,
        "root_seed_v1",
        &format!("subverse-fallback-{clean_dev_name}"),
    );
    let dh_seed_bytes = load_or_generate_seed(
        host,
        "dh_seed_v1",
        &format!("subverse-dh-fallback-{clean_dev_name}"),
    );

    let mut key_env = Environment::default();
    key_env.stack.push_front(seed_bytes.clone().fit());
    let keypair_opt = if serialize::parse_input(&mut key_env, "key".to_string()).is_ok() {
        let mut out = block_on_tokio(axiom::eval(key_env));
        out.stack.pop_front()
    } else {
        None
    };

    let mut dh_env = Environment::default();
    dh_env.stack.push_front(dh_seed_bytes.fit());
    let dh_assoc = if serialize::parse_input(&mut dh_env, "dh-key".to_string()).is_ok() {
        let mut out = block_on_tokio(axiom::eval(dh_env));
        out.stack
            .pop_front()
            .unwrap_or_else(|| assoc::Association::default().fit())
    } else {
        assoc::Association::default().fit()
    };

    let dh_pub_opt: Option<Vec<u8>> = extract_assoc_entries(&dh_assoc).and_then(|e| match e.get("public") {
        Some(Item::Bytes(b)) => Some(b.to_vec()),
        _ => None,
    });

    let display_name = "Alex Mercer".to_string();
    let handle = "@alex.mercer".to_string();
    let initials = "AM".to_string();
    let bio = format!("Subverse Workbench · {clean_dev_name}");

    let mut root_address = hex::encode(&Sha256::digest(&seed_bytes)[..16]);

    if let Some(kp) = keypair_opt {
        if let Ok(Item::StreamIn(root_stream)) =
            block_on_tokio(kcats_p2p::root_create(peer_assoc.clone(), kp).into_future())
        {
            root_address = root_stream.stream_id.clone();
            if root_stream.read_items().is_empty() {
                let ident_item: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("SubverseIdentity")),
                    (fit!("id"), format!("subverse_{root_address}").fit()),
                    (fit!("name"), display_name.clone().fit()),
                    (fit!("display_name"), display_name.clone().fit()),
                    (fit!("address"), root_address.clone().fit()),
                    (fit!("status"), fit!("active")),
                    (fit!("public_profile_stream"), root_address.clone().fit()),
                ])
                .fit();
                let _ = block_on_tokio(root_stream.put(ident_item).into_future());
                if let Some(ref dh_pub) = dh_pub_opt {
                    let dh_pub_item: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("dh-key")),
                        (fit!("public"), dh_pub.clone().fit()),
                        (fit!("label"), fit!("dh-x25519")),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::root_assign(Item::StreamIn(root_stream.clone()), dh_pub_item)
                            .into_future(),
                    );
                }
            }
        }
    }

    (
        PublicIdentity {
            address: root_address,
            display_name,
            handle,
            initials,
            bio,
        },
        dh_assoc,
        dh_pub_opt,
    )
}

fn open_or_create_outbox_stream(
    host: &Arc<dyn PlatformHost>,
    peer_assoc: &Item,
    clean_dev_name: &str,
) -> Option<(Item, String, Vec<u8>, Option<Vec<u8>>)> {
    if let Some(saved_bytes) = host.secure_get("outbox_stream_id_v1".to_string()) {
        if let Ok(existing_sid) = String::from_utf8(saved_bytes) {
            let trimmed = existing_sid.trim().to_string();
            if !trimmed.is_empty() {
                if let Ok(pipe_item) = block_on_tokio(
                    kcats_p2p::stream_open(peer_assoc.clone(), trimmed.clone().fit()).into_future(),
                ) {
                    if let Ok(info) = kcats_p2p::stream_info(pipe_item.clone()) {
                        if let Some(entries) = extract_assoc_entries(&info) {
                            let sid = entries
                                .get("id")
                                .and_then(item_as_str)
                                .unwrap_or(trimmed);
                            let pk = match entries.get("pubkey") {
                                Some(Item::Bytes(b)) => b.to_vec(),
                                _ => Vec::new(),
                            };
                            let key = match entries.get("key") {
                                Some(Item::Bytes(b)) => Some(b.to_vec()),
                                _ => None,
                            };
                            return Some((pipe_item, sid, pk, key));
                        }
                    }
                }
            }
        }
    }

    let outbox_meta = assoc::Association::derive_iter([
        (fit!("type"), fit!("StreamMeta")),
        (fit!("title"), format!("{clean_dev_name} Outbox").fit()),
    ])
    .fit();
    let created = create_populated_stream(peer_assoc, true, &[outbox_meta]).ok()?;
    let _ = host.secure_set("outbox_stream_id_v1".to_string(), created.1.as_bytes().to_vec());
    Some(created)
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

        // 3. Create local media/contact index stream (`share = 🔳`) + persistent P2P Outbox stream (`share = ✅`)
        let local_index_pipe = create_populated_stream(&peer_assoc, false, &[])
            .ok()
            .map(|t| t.0);

        let clean_dev_name = if device_name.trim().is_empty() {
            "Subverse Device".to_string()
        } else {
            device_name.trim().to_string()
        };

        // Internal keygen & public root identity + X25519 DH key bootstrap
        let (public_identity, dh_assoc, dh_pub_opt) =
            bootstrap_internal_identity(&host, &peer_assoc, &clean_dev_name);

        let (outbox_pipe, outbox_spec) = if let Some((pipe, out_sid, out_pk, out_key_opt)) =
            open_or_create_outbox_stream(&host, &peer_assoc, &clean_dev_name)
        {
            // Publish signed PeerCard capability into DHT/peer KV so peers auto-discover our outbox stream!
            let mut card_pairs: Vec<(assoc::KeyItem, Item)> = vec![
                (fit!("type"), fit!("PeerCard")),
                (fit!("peer_id"), peer_id.clone().fit()),
                (fit!("device_name"), clean_dev_name.clone().fit()),
                (fit!("root_address"), public_identity.address.clone().fit()),
                (fit!("stream_id"), out_sid.clone().fit()),
                (fit!("pubkey"), out_pk.clone().fit()),
            ];
            if let Some(dh_pub) = dh_pub_opt {
                card_pairs.push((fit!("dh_pubkey"), dh_pub.fit()));
            }
            if let Some(ref k) = out_key_opt {
                card_pairs.push((fit!("key"), k.clone().fit()));
            }
            let card_item: Item = assoc::Association::derive_iter(card_pairs).fit();
            let card_edn = card_item.emit();
            let dht_key = peer_card_dht_key(&peer_id);
            let _ = block_on_tokio(
                kcats_p2p::dht_put(
                    peer_assoc.clone(),
                    dht_key.fit(),
                    card_edn.into_bytes().fit(),
                )
                .into_future(),
            );
            (Some(pipe), Some((out_sid, out_pk, out_key_opt)))
        } else {
            (None, None)
        };

        // 4. Install Subverse kcats words
        let env = install_subverse_module(Environment::default(), &peer_assoc, &dh_assoc);
        let (weave_order, weaves, handoff_labels, shipping_address) = if seed_demos {
            seed_demo_images_if_empty(
                &db_path_buf,
                &env,
                &peer_assoc,
                local_index_pipe.as_ref(),
            );
            let (o, w, h) = seed_demo_weaves(&public_identity.address);
            (
                o,
                w,
                h,
                "742 Evergreen Terrace, Springfield, OR 97477".to_string(),
            )
        } else {
            (Vec::new(), HashMap::new(), HashMap::new(), String::new())
        };

        let node = Arc::new(Self {
            db_path: db_path_buf,
            host,
            state_hub,
            inner: Mutex::new(SessionInner {
                env,
                peer_assoc,
                peer_id,
                device_name: clean_dev_name,
                public_identity,
                outbox_pipe,
                outbox_spec,
                local_index_pipe,
                watched_remote_peers: HashSet::new(),
                last_peer_count: 0,
                weaves,
                weave_order,
                handoff_labels,
                jobs: BTreeMap::new(),
                shipping_address,
                history: Vec::new(),
                handles: HashMap::new(),
                next_handle_seq: 1,
                next_msg_seq: 100,
                self_ref: None,
            }),
        });
        node.inner.lock().unwrap().self_ref = Some(Arc::downgrade(&node));

        spawn_background_mesh_worker(Arc::downgrade(&node));
        node
    }
}

impl Drop for SubverseNode {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            for (_name, j_item) in std::mem::take(&mut guard.jobs) {
                if let Item::Task(t) = j_item {
                    t.halt();
                }
            }
            for w in guard.weaves.values_mut() {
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
        }
    }

    pub fn connect_relay(&self, multiaddr: String) -> EvalOutcome {
        let clean = multiaddr.trim().to_string();
        let (peer_assoc, depth) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.env.stack.len() as u32)
        };
        match block_on_tokio(kcats_p2p::peer_relay(peer_assoc, clean.clone().fit()).into_future())
        {
            Ok(_) => {
                self.inner.lock().unwrap().history.push(HistoryEntry {
                    action_label: format!("Connected to Relay Hub {clean}"),
                    kcats_source: format!("local-peer \"{clean}\" peer-relay"),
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
        let (peer_assoc, local_idx, dev_name) = {
            let guard = self.inner.lock().unwrap();
            (
                guard.peer_assoc.clone(),
                guard.local_index_pipe.clone(),
                guard.device_name.clone(),
            )
        };
        let caption = filename
            .rsplit_once('.')
            .map(|(stem, _)| stem.to_string())
            .unwrap_or_else(|| filename.clone());

        match build_image_and_blob_stream(
            &peer_assoc,
            local_idx.as_ref(),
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

        let depth = {
            let mut guard = self.inner.lock().unwrap();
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
                guard.weaves.get(id).map(|w| {
                    let mut s = w.summary.clone();
                    if let Some(Item::Task(ref t)) = w.task_handle {
                        s.is_running = t.status_str() == "running";
                    }
                    s
                })
            })
            .collect()
    }

    pub fn set_persona_anonymous(&self, weave_id: String, anonymous: bool) {
        {
            let mut guard = self.inner.lock().unwrap();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                w.summary.is_anonymous = anonymous;
            }
        }
        self.host.on_event(NodeEvent::WeaveUpdated { weave_id });
    }

    pub fn shipping_address(&self) -> String {
        self.inner.lock().unwrap().shipping_address.clone()
    }

    pub fn set_shipping_address(&self, address: String) {
        let mut guard = self.inner.lock().unwrap();
        guard.shipping_address = address;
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
        let mut p2p_publishes: Vec<(Item, String, String, String, i64, Item)> = Vec::new();
        let mut new_display_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
        let self_weak: Option<Weak<SubverseNode>>;

        let outcome = {
            let mut guard = self.inner.lock().unwrap();
            self_weak = guard.self_ref.clone();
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

                    // Process workspace job/pipe/room/weave sentinels cleanly
                    match process_workspace_sentinels(&self.db_path, &mut guard) {
                        Ok((sentinel_weaves, pumps)) => {
                            updated_weaves.extend(sentinel_weaves);
                            new_display_pumps.extend(pumps);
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
                    let (touched, out_pubs) = drain_weave_receivers(&self.db_path, &mut guard);
                    for cid in touched {
                        if !updated_weaves.contains(&cid) {
                            updated_weaves.push(cid);
                        }
                    }
                    p2p_publishes.extend(out_pubs);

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

        if let Some(weak_node) = self_weak {
            for (wid, rx) in new_display_pumps {
                spawn_weave_display_pump(Weak::clone(&weak_node), wid, rx);
            }
        }

        for (out_pipe, room_tag, author_id, sender_name, sent_at_ms, wire_item) in p2p_publishes {
            publish_to_outbox_stream(
                &out_pipe,
                &room_tag,
                &author_id,
                &sender_name,
                sent_at_ms,
                &wire_item,
            );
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
            OutboxPublish((Item, String, String, String, i64, Item)),
            LocalOnly,
            Rejected,
        }
        let delivery = {
            let mut guard = self.inner.lock().unwrap();
            let Some(w) = guard.weaves.get(&weave_id) else {
                return;
            };
            if !w.summary.has_local_input {
                Delivery::Rejected
            } else if w.local_input_rx.is_none() {
                // Custom `new-weave`: deliver directly into the running weave task's `local-input` pipe
                if let Some(tx) = w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()) {
                    Delivery::DirectToCustomWeave(tx, wire_item)
                } else {
                    Delivery::Rejected
                }
            } else if let Some(pub_tuple) =
                append_outbound_item_to_weave(&self.db_path, &mut guard, &weave_id, wire_item)
            {
                Delivery::OutboxPublish(pub_tuple)
            } else {
                Delivery::LocalOnly
            }
        };

        match delivery {
            Delivery::Rejected => {}
            Delivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            Delivery::OutboxPublish((
                out_pipe,
                room_tag,
                author_id,
                sender_name,
                sent_at_ms,
                item,
            )) => {
                publish_to_outbox_stream(
                    &out_pipe,
                    &room_tag,
                    &author_id,
                    &sender_name,
                    sent_at_ms,
                    &item,
                );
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
            OutboxPublish((Item, String, String, String, i64, Item)),
            LocalOnly,
        }

        let mut delivery = SlotDelivery::None;
        let (depth, ok, error_message) = {
            let mut guard = self.inner.lock().unwrap();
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
                                .filter(|w| w.local_input_rx.is_none())
                                .and_then(|w| {
                                    w.local_input_pipe.as_ref().and_then(|p| p.sender.clone())
                                });
                            if let Some(tx) = custom_tx {
                                delivery = SlotDelivery::DirectToCustomWeave(tx, wire_item);
                            } else if let Some(pub_tuple) = append_outbound_item_to_weave(
                                &self.db_path,
                                &mut guard,
                                &weave_id,
                                wire_item,
                            ) {
                                delivery = SlotDelivery::OutboxPublish(pub_tuple);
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
            SlotDelivery::OutboxPublish((
                out_pipe,
                room_tag,
                author_id,
                sender_name,
                sent_at_ms,
                item,
            )) => {
                publish_to_outbox_stream(
                    &out_pipe,
                    &room_tag,
                    &author_id,
                    &sender_name,
                    sent_at_ms,
                    &item,
                );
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
            weave.items.push(WeaveRecord {
                id: rcpt_id,
                item: make_message_item(
                    "merchant_shoes",
                    "Joe's Shoes",
                    now_epoch_ms(),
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

async fn publish_to_outbox_stream_async(
    out_pipe: &Item,
    room_tag: &str,
    author_id: &str,
    sender_name: &str,
    sent_at_ms: i64,
    payload: &Item,
) {
    let Item::StreamIn(ref stream_in) = out_pipe else {
        return;
    };
    let envelope: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("ChatEnvelope")),
        (fit!("room"), room_tag.to_string().fit()),
        (fit!("author_id"), author_id.to_string().fit()),
        (fit!("author_name"), sender_name.to_string().fit()),
        (fit!("sender"), sender_name.to_string().fit()),
        (fit!("sent_at"), Item::Int(sent_at_ms)),
        (fit!("payload"), payload.clone()),
    ])
    .fit();
    let _ = stream_in.put(envelope).into_future().await;
}

fn publish_to_outbox_stream(
    out_pipe: &Item,
    room_tag: &str,
    author_id: &str,
    sender_name: &str,
    sent_at_ms: i64,
    payload: &Item,
) {
    block_on_tokio(publish_to_outbox_stream_async(
        out_pipe,
        room_tag,
        author_id,
        sender_name,
        sent_at_ms,
        payload,
    ));
}

fn append_outbound_item_to_weave(
    db_path: &Path,
    guard: &mut SessionInner,
    weave_id: &str,
    item: Item,
) -> Option<(Item, String, String, String, i64, Item)> {
    guard.next_msg_seq += 1;
    let msg_id = format!("m_{}", guard.next_msg_seq);
    guard.next_msg_seq += 1;
    let reply_id = format!("m_{}", guard.next_msg_seq);
    let sent_at_ms = now_epoch_ms();
    let author_id = guard.public_identity.address.clone();
    let sender_name = guard.device_name.clone();
    let preview_str = preview_summary_for_item(db_path, &item);

    let mut remote_room_tag: Option<String> = None;
    let mut routes_outbox = false;

    if let Some(weave) = guard.weaves.get_mut(weave_id) {
        weave.preview_update(&preview_str);
        routes_outbox = weave.routes_via_outbox;
        if weave_id == "party" || weave_id.starts_with("room:") {
            remote_room_tag = Some(weave_id.to_string());
        } else if let Some(ref rpid) = weave.remote_peer_id {
            remote_room_tag = Some(format!("dm:{rpid}"));
        }

        // For outbox-routed weaves, `my_stream`'s `stream_watch` task appends the message
        // (zero double-feeding, unified replay-from-0 path!). Only push locally if no outbox pipe.
        if !routes_outbox || guard.outbox_pipe.is_none() {
            weave.items.push(WeaveRecord {
                id: msg_id,
                item: make_message_item(&author_id, "You", sent_at_ms, item.clone()),
            });

            if weave_id == "llm" {
                let q = parse_kcats_literal(
                    "[[[i? Image [[evening \"Sat Night\"]]]] [i?] graph-query [[i] 🔍] 🚜 ▶️]",
                );
                weave.items.push(WeaveRecord {
                    id: reply_id,
                    item: make_message_item("agent_llm", "Assistant", now_epoch_ms(), q),
                });
            }
        }
    }

    if routes_outbox {
        if let (Some(out_pipe), Some(tag)) = (guard.outbox_pipe.clone(), remote_room_tag) {
            return Some((out_pipe, tag, author_id, sender_name, sent_at_ms, item));
        }
    }
    None
}

fn drain_weave_receivers(
    db_path: &Path,
    guard: &mut SessionInner,
) -> (Vec<String>, Vec<(Item, String, String, String, i64, Item)>) {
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
    let mut out_pubs = Vec::new();
    for (wid, wire_item) in pending {
        if let Some(p) = append_outbound_item_to_weave(db_path, guard, &wid, wire_item) {
            out_pubs.push(p);
        } else if !touched.contains(&wid) {
            // Non-outbox weave already pushed to `weave.items` directly
            touched.push(wid);
        }
    }
    (touched, out_pubs)
}

/// Background Tokio mesh task:
/// - Subscribes to our own persistent Outbox stream (`my_stream`) from seq 0 (startup replay + live watch).
/// - Auto-connects to standard host relay candidates (`10.0.2.2:41017` on Android Emulator, `127.0.0.1:41017` via USB `adb reverse`).
/// - Discovers connected peers' `PeerCard` capabilities via `dht-get`.
/// - Spawns `stream-watch` tasks on remote peers' Outbox streams, recursively running `stream-sync`
///   for any shared streams, binary `Image` blobs, and decomposed `Person` contact graphs!
fn spawn_background_mesh_worker(weak_node: Weak<SubverseNode>) {
    TOKIO_RT.spawn(async move {
        // 1. Self-subscribe to `my_stream` (outbox) from seq 0 so startup replay + live writes flow through one path!
        if let Some(node_init) = weak_node.upgrade() {
            let (peer_assoc, my_root_addr, my_dev_name, outbox_spec_opt) = {
                let g = node_init.inner.lock().unwrap();
                (
                    g.peer_assoc.clone(),
                    g.public_identity.address.clone(),
                    g.device_name.clone(),
                    g.outbox_spec.clone(),
                )
            };
            if let Some((my_sid, my_pk, my_key_opt)) = outbox_spec_opt {
                let weak_self = Weak::clone(&weak_node);
                TOKIO_RT.spawn(async move {
                    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
                        (fit!("id"), my_sid.fit()),
                        (fit!("pubkey"), my_pk.fit()),
                        (fit!("share"), false.fit()),
                    ];
                    if let Some(k) = my_key_opt {
                        spec_pairs.push((fit!("key"), k.fit()));
                    }
                    let spec = assoc::Association::derive_iter(spec_pairs).fit();
                    let Ok(Item::StreamOut(stream_out)) =
                        kcats_p2p::stream_watch(peer_assoc, spec).into_future().await
                    else {
                        return;
                    };

                    while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                        let Some(node_live) = weak_self.upgrade() else {
                            return;
                        };
                        let Some(env_entries) = extract_assoc_entries(&ev_item) else {
                            continue;
                        };
                        if env_entries.get("type").and_then(item_as_str).as_deref()
                            != Some("ChatEnvelope")
                        {
                            continue;
                        }
                        let Some(room_tag) = env_entries.get("room").and_then(item_as_str) else {
                            continue;
                        };
                        let Some(payload) = env_entries.get("payload").cloned() else {
                            continue;
                        };
                        let author_id = env_entries
                            .get("author_id")
                            .and_then(item_as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| my_root_addr.clone());
                        let author_name = env_entries
                            .get("author_name")
                            .or_else(|| env_entries.get("sender"))
                            .and_then(item_as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| my_dev_name.clone());
                        let sent_at = env_entries
                            .get("sent_at")
                            .and_then(mapper::item_as_i64)
                            .unwrap_or_else(now_epoch_ms);

                        let msg_item =
                            make_message_item(&author_id, &author_name, sent_at, payload);
                        let preview = preview_summary_for_item(&node_live.db_path, &msg_item);

                        let target_weave_id = {
                            let mut g = node_live.inner.lock().unwrap();
                            let wid = if room_tag == "party" || room_tag.starts_with("room:") {
                                ensure_group_weave(&mut g, &room_tag).0
                            } else if let Some(rpid) = room_tag.strip_prefix("dm:") {
                                ensure_dm_weave(&mut g, rpid, None)
                            } else {
                                continue;
                            };

                            g.next_msg_seq += 1;
                            let mid = format!("self_{}", g.next_msg_seq);
                            if let Some(w) = g.weaves.get_mut(&wid) {
                                w.preview_update(&preview);
                                w.items.push(WeaveRecord {
                                    id: mid,
                                    item: msg_item,
                                });
                            }
                            wid
                        };
                        node_live.host.on_event(NodeEvent::WeaveUpdated {
                            weave_id: target_weave_id,
                        });
                    }
                });
            }
        }

        let mut tick_idx: u64 = 0;
        loop {
            let Some(node) = weak_node.upgrade() else {
                return;
            };

            let (peer_assoc, my_peer_id) = {
                let g = node.inner.lock().unwrap();
                (g.peer_assoc.clone(), g.peer_id.clone())
            };

            // Periodically attempt standard host relay hub ports on Android (non-blocking if offline)
            #[cfg(target_os = "android")]
            if tick_idx % 5 == 0 {
                for cand in ["/ip4/127.0.0.1/tcp/41017", "/ip4/10.0.2.2/tcp/41017"] {
                    let _ = kcats_p2p::peer_relay(peer_assoc.clone(), cand.to_string().fit())
                        .into_future()
                        .await;
                }
            }
            let _ = tick_idx;
            tick_idx = tick_idx.wrapping_add(1);

            let connected: Vec<String> =
                match kcats_p2p::peer_peers(peer_assoc.clone()).into_future().await {
                    Ok(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
                    _ => Vec::new(),
                };

            let mut to_discover: Vec<String> = Vec::new();
            let mut count_changed: Option<u32> = None;
            let (async_touched_weaves, async_p2p_pubs) = {
                let mut g = node.inner.lock().unwrap();
                let drained = drain_weave_receivers(&node.db_path, &mut g);
                if connected.len() != g.last_peer_count {
                    g.last_peer_count = connected.len();
                    count_changed = Some(connected.len() as u32);
                }
                for pid in &connected {
                    if pid != &my_peer_id && !g.watched_remote_peers.contains(pid) {
                        to_discover.push(pid.clone());
                    }
                }
                drained
            };
            for (out_pipe, room_tag, author_id, sender_name, sent_at_ms, wire_item) in
                async_p2p_pubs
            {
                publish_to_outbox_stream_async(
                    &out_pipe,
                    &room_tag,
                    &author_id,
                    &sender_name,
                    sent_at_ms,
                    &wire_item,
                )
                .await;
            }
            for wid in async_touched_weaves {
                node.host
                    .on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }

            if let Some(c) = count_changed {
                node.host.on_event(NodeEvent::PeersChanged { count: c });
            }

            for remote_pid in to_discover {
                let key = peer_card_dht_key(&remote_pid);
                let Ok(Ok(Item::Bytes(card_bytes))) = tokio::time::timeout(
                    Duration::from_millis(600),
                    kcats_p2p::dht_get(peer_assoc.clone(), key.fit()).into_future(),
                )
                .await
                else {
                    continue;
                };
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
                let Some(remote_sid) = entries.get("stream_id").and_then(item_as_str) else {
                    continue;
                };
                let Some(remote_pk) = entries.get("pubkey").cloned() else {
                    continue;
                };
                let remote_key_opt = entries.get("key").cloned();
                let remote_root_addr = entries
                    .get("root_address")
                    .and_then(item_as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| remote_pid.clone());
                let remote_name = entries
                    .get("device_name")
                    .and_then(item_as_str)
                    .unwrap_or_else(|| format!("Peer {}", &remote_pid[..8.min(remote_pid.len())]));

                let room_id = {
                    let mut g = node.inner.lock().unwrap();
                    if !g.watched_remote_peers.insert(remote_pid.clone()) {
                        continue;
                    }
                    ensure_dm_weave(&mut g, &remote_pid, Some(&remote_name))
                };
                node.host
                    .on_event(NodeEvent::WeaveUpdated {
                        weave_id: room_id.clone(),
                    });

                // Spawn live `stream-watch` task on this remote peer's Outbox stream!
                let weak_for_watcher = Weak::clone(&weak_node);
                let peer_assoc_watcher = peer_assoc.clone();
                let my_pid_watcher = my_peer_id.clone();
                TOKIO_RT.spawn(async move {
                    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
                        (fit!("id"), remote_sid.fit()),
                        (fit!("pubkey"), remote_pk),
                    ];
                    if let Some(k) = remote_key_opt {
                        spec_pairs.push((fit!("key"), k));
                    }
                    let spec = assoc::Association::derive_iter(spec_pairs).fit();
                    let Ok(Item::StreamOut(stream_out)) =
                        kcats_p2p::stream_watch(peer_assoc_watcher.clone(), spec)
                            .into_future()
                            .await
                    else {
                        return;
                    };

                    while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                        let Some(node_live) = weak_for_watcher.upgrade() else {
                            return;
                        };
                        let Some(env_entries) = extract_assoc_entries(&ev_item) else {
                            continue;
                        };
                        if env_entries.get("type").and_then(item_as_str).as_deref()
                            != Some("ChatEnvelope")
                        {
                            continue;
                        }
                        let Some(room_tag) = env_entries.get("room").and_then(item_as_str) else {
                            continue;
                        };
                        let sender = env_entries
                            .get("author_name")
                            .or_else(|| env_entries.get("sender"))
                            .and_then(item_as_str)
                            .unwrap_or_else(|| remote_name.clone());
                        let author_id = env_entries
                            .get("author_id")
                            .and_then(item_as_str)
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| remote_root_addr.clone());
                        let sent_at = env_entries
                            .get("sent_at")
                            .and_then(mapper::item_as_i64)
                            .unwrap_or_else(now_epoch_ms);
                        let Some(payload) = env_entries.get("payload").cloned() else {
                            continue;
                        };

                        let target_weave_id = if room_tag == "party" || room_tag.starts_with("room:") {
                            room_tag.clone()
                        } else if room_tag == format!("dm:{my_pid_watcher}") {
                            room_id.clone()
                        } else {
                            continue;
                        };

                        // Sync any referenced streams, binary image blobs, and decomposed contact graphs into our `subverse.db`!
                        sync_referenced_streams_recursively(
                            &peer_assoc_watcher,
                            &node_live.db_path,
                            &payload,
                            0,
                        )
                        .await;

                        let mut unresolved_blobs = Vec::new();
                        collect_unresolved_blob_streams(
                            &node_live.db_path,
                            &payload,
                            &mut unresolved_blobs,
                            0,
                        );

                        {
                            let mut g = node_live.inner.lock().unwrap();
                            if (target_weave_id == "party" || target_weave_id.starts_with("room:"))
                                && !g.weaves.contains_key(&target_weave_id)
                            {
                                let _ = ensure_group_weave(&mut g, &target_weave_id);
                            }
                            g.next_msg_seq += 1;
                            let mid = format!("p2p_{}", g.next_msg_seq);
                            let msg_item = make_message_item(&author_id, &sender, sent_at, payload);
                            let preview = preview_summary_for_item(&node_live.db_path, &msg_item);
                            if let Some(w) = g.weaves.get_mut(&target_weave_id) {
                                w.preview_update(&preview);
                                w.items.push(WeaveRecord {
                                    id: mid,
                                    item: msg_item,
                                });
                            }
                        }
                        node_live.host.on_event(NodeEvent::WeaveUpdated {
                            weave_id: target_weave_id.clone(),
                        });

                        for blob_sid in unresolved_blobs {
                            let weak_late = Weak::clone(&weak_for_watcher);
                            let db_late = node_live.db_path.clone();
                            let wid_late = target_weave_id.clone();
                            TOKIO_RT.spawn(async move {
                                let mut rx = kcats_db::subscribe_local_stream(&db_late, &blob_sid);
                                let deadline =
                                    tokio::time::Instant::now() + Duration::from_secs(60);
                                loop {
                                    let has_items = kcats_db::open_shared_store(&db_late)
                                        .ok()
                                        .and_then(|s| {
                                            s.lock().ok().map(|g| {
                                                !kcats_db::read_stream_items_from_store(
                                                    &g, &blob_sid,
                                                )
                                                .is_empty()
                                            })
                                        })
                                        .unwrap_or(false);
                                    if has_items {
                                        if let Some(node_ref) = weak_late.upgrade() {
                                            let depth =
                                                node_ref.inner.lock().unwrap().env.stack.len()
                                                    as u32;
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
                });
            }

            tokio::time::sleep(Duration::from_millis(600)).await;
        }
    });
}

fn ensure_dm_weave(
    guard: &mut SessionInner,
    remote_pid: &str,
    remote_name_opt: Option<&str>,
) -> String {
    let weave_id = format!("peer:{}", &remote_pid[..12.min(remote_pid.len())]);
    let display_name = remote_name_opt
        .map(str::to_string)
        .unwrap_or_else(|| format!("Peer {}", &remote_pid[..8.min(remote_pid.len())]));

    if let Some(existing) = guard.weaves.get_mut(&weave_id) {
        if remote_name_opt.is_some() {
            existing.summary.title = display_name.clone();
            existing.summary.provenance = format!("Live P2P Peer · {remote_pid}");
            if let Some(ref pipe) = existing.local_input_pipe {
                guard.handoff_labels.insert(pipe.id, display_name);
            }
        }
        return weave_id;
    }

    let (dm_pipe, dm_rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(dm_pipe.id, display_name.clone());
    guard.weaves.insert(
        weave_id.clone(),
        WeaveInstance {
            summary: WeaveSummary {
                weave_id: weave_id.clone(),
                title: display_name,
                avatar_glyph: "📱".to_string(),
                has_local_input: true,
                is_anonymous: false,
                provenance: format!("Live P2P Peer · {remote_pid}"),
                preview: "Connected via Subverse P2P".to_string(),
                source_count: 2,
                output_count: 1,
                is_running: true,
            },
            program_source: Some(
                ";; 1:1 Peer DM weave\n;; inputs: [my_stream peer_stream]\n;; outputs: [my_stream]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: Vec::new(),
            local_input_pipe: Some(dm_pipe),
            local_input_rx: Some(dm_rx),
            task_handle: None,
            remote_peer_id: Some(remote_pid.to_string()),
            routes_via_outbox: true,
        },
    );
    if !guard.weave_order.contains(&weave_id) {
        let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
            1
        } else {
            0
        };
        guard.weave_order.insert(pos, weave_id.clone());
    }
    weave_id
}

fn ensure_group_weave(guard: &mut SessionInner, raw_room: &str) -> (String, Handoff<Item>, bool) {
    let trimmed = raw_room.trim();
    let (weave_id, title, glyph) =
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
        };

    if let Some(existing) = guard.weaves.get(&weave_id) {
        if let Some(ref p) = existing.local_input_pipe {
            return (weave_id, p.clone(), false);
        }
    }

    let (pipe, rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(pipe.id, title.clone());
    guard.weaves.insert(
        weave_id.clone(),
        WeaveInstance {
            summary: WeaveSummary {
                weave_id: weave_id.clone(),
                title,
                avatar_glyph: glyph,
                has_local_input: true,
                is_anonymous: false,
                provenance: "Live Mesh Group Room · Syncs across connected Subverse peers"
                    .to_string(),
                preview: "Mesh group room ready".to_string(),
                source_count: 1,
                output_count: 1,
                is_running: true,
            },
            program_source: Some(
                ";; Built-in group chat weave\n;; inputs: [my_stream ...peers]\n;; outputs: [my_stream]\n;; local-input: enabled"
                    .to_string(),
            ),
            items: Vec::new(),
            local_input_pipe: Some(pipe.clone()),
            local_input_rx: Some(rx),
            task_handle: None,
            remote_peer_id: None,
            routes_via_outbox: true,
        },
    );
    if !guard.weave_order.contains(&weave_id) {
        let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
            1
        } else {
            0
        };
        guard.weave_order.insert(pos, weave_id.clone());
    }
    (weave_id, pipe, true)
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
        while let Ok(item) = display_rx.recv_async().await {
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let preview_str = preview_summary_for_item(&node.db_path, &item);
            {
                let mut g = node.inner.lock().unwrap();
                g.next_msg_seq += 1;
                let rec_id = format!("wv_{}", g.next_msg_seq);
                if let Some(w) = g.weaves.get_mut(&weave_id) {
                    w.preview_update(&preview_str);
                    w.items.push(WeaveRecord { id: rec_id, item });
                } else {
                    return;
                }
            }
            node.host.on_event(NodeEvent::WeaveUpdated {
                weave_id: weave_id.clone(),
            });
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

fn process_workspace_sentinels(
    db_path: &Path,
    guard: &mut SessionInner,
) -> Result<(Vec<String>, Vec<(String, flume::Receiver<Item>)>), String> {
    // Process stack items in chronological execution order (bottom-of-stack -> ToS)
    // so compound one-liners like `... "bot" bg jobs` run `bg` before `jobs`!
    let current = stack_to_vec(&guard.env);
    let has_sentinel = current.iter().any(|it| {
        extract_assoc_entries(it)
            .and_then(|e| e.get("_subverse_op").and_then(item_as_str))
            .map(|op| {
                matches!(
                    op.as_str(),
                    "chat-pipe"
                        | "weave-pipe"
                        | "join-room"
                        | "send-to"
                        | "new-weave"
                        | "bg"
                        | "jobs"
                        | "stop"
                )
            })
            .unwrap_or(false)
    });
    if !has_sentinel {
        return Ok((Vec::new(), Vec::new()));
    }

    let mut touched_weaves: Vec<String> = Vec::new();
    let mut spawn_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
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
                let (wid, pipe, created) = ensure_group_weave(guard, &rid);
                if created && !touched_weaves.contains(&wid) {
                    touched_weaves.push(wid);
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
                    let (wid, p, created) = ensure_group_weave(guard, &target);
                    if created && !touched_weaves.contains(&wid) {
                        touched_weaves.push(wid);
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
                let Some(spec) = extract_assoc_entries(&spec_val) else {
                    return Err(
                        "new-weave expects a spec association ([[title ...] [program [ ... ]]])."
                            .to_string(),
                    );
                };
                let Some(title) = spec
                    .get("title")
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
                let raw_prog = spec
                    .get("program")
                    .cloned()
                    .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))
                    .ok_or_else(|| {
                        "new-weave spec requires a [program [ ... ]] quotation".to_string()
                    })?;
                let program_source = raw_prog.emit();
                let resolved_prog = resolve_embedded_weave_pipes(&guard.weaves, raw_prog)?;

                // Resolve inputs -> StreamOuts / readable pipes
                let mut resolved_inputs: Vec<Item> = Vec::new();
                for inp in extract_spec_list(spec.get("inputs")) {
                    match inp {
                        Item::StreamOut(_)
                        | Item::Handoff(_)
                        | Item::Watch(_)
                        | Item::Time
                        | Item::Timer(_) => resolved_inputs.push(inp),
                        Item::StreamIn(ref s_in) => {
                            let watched = block_on_tokio(
                                kcats_p2p::stream_watch(
                                    guard.peer_assoc.clone(),
                                    s_in.stream_id.clone().fit(),
                                )
                                .into_future(),
                            )
                            .map_err(|e| format!("new-weave input stream-watch failed: {e:?}"))?;
                            resolved_inputs.push(watched);
                        }
                        other => {
                            let norm = normalize_pairlist_spec(other);
                            let watched = block_on_tokio(
                                kcats_p2p::stream_watch(guard.peer_assoc.clone(), norm)
                                    .into_future(),
                            )
                            .map_err(|e| format!("new-weave input stream-watch failed: {e:?}"))?;
                            resolved_inputs.push(watched);
                        }
                    }
                }

                // Resolve outputs -> StreamIns / writable pipes
                let mut resolved_outputs: Vec<Item> = Vec::new();
                for outp in extract_spec_list(spec.get("outputs")) {
                    match outp {
                        Item::StreamIn(_) | Item::Handoff(_) => resolved_outputs.push(outp),
                        other => {
                            let norm = normalize_pairlist_spec(other);
                            let opened = block_on_tokio(
                                kcats_p2p::stream_open(guard.peer_assoc.clone(), norm)
                                    .into_future(),
                            )
                            .map_err(|e| format!("new-weave output stream-open failed: {e:?}"))?;
                            resolved_outputs.push(opened);
                        }
                    }
                }

                let (display_sink, display_rx) = Handoff::unbounded_sink();
                guard
                    .handoff_labels
                    .insert(display_sink.id, format!("{title} display"));

                let (ui_sink_opt, prog_src_opt) = if has_local_input {
                    let (ui_sink, li_rx) = Handoff::unbounded_sink();
                    let (id_alloc, _) = Handoff::unbounded_sink();
                    let prog_src = Handoff {
                        receiver: Some(li_rx),
                        sender: None,
                        bidirectional: false,
                        id: id_alloc.id,
                    };
                    guard.handoff_labels.insert(ui_sink.id, title.clone());
                    guard
                        .handoff_labels
                        .insert(prog_src.id, format!("{title} local-input"));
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
                    dictionary: guard.env.dictionary.clone(),
                };
                launch_env.stack.push_front(ctx_assoc);
                launch_env.stack.push_front(resolved_prog);
                let _ = serialize::parse_input(&mut launch_env, "future".to_string());
                launch_env = eval_with_scoped_db(db_path, launch_env);
                let task_item = match launch_env.stack.pop_front() {
                    Some(Item::Task(t)) => Item::Task(t),
                    other => {
                        return Err(format!(
                            "Failed launching weave \"{title}\": {:?}",
                            other
                        ));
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
                        weave_id: weave_id.clone(),
                        title,
                        avatar_glyph: icon,
                        has_local_input,
                        is_anonymous: false,
                        provenance,
                        preview: if has_local_input {
                            "Interactive weave running".to_string()
                        } else {
                            "Live weave running".to_string()
                        },
                        source_count,
                        output_count,
                        is_running: true,
                    },
                    program_source: Some(program_source),
                    items: Vec::new(),
                    local_input_pipe: ui_sink_opt,
                    local_input_rx: None,
                    task_handle: Some(task_item),
                    remote_peer_id: None,
                    routes_via_outbox: false,
                };
                if let Some(mut prev) = guard.weaves.insert(weave_id.clone(), instance) {
                    if let Some(Item::Task(old_t)) = prev.task_handle.take() {
                        old_t.halt();
                    }
                }
                if !guard.weave_order.contains(&weave_id) {
                    guard.weave_order.push(weave_id.clone());
                }
                if !touched_weaves.contains(&weave_id) {
                    touched_weaves.push(weave_id.clone());
                }
                spawn_pumps.push((weave_id.clone(), display_rx));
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
            _ => new_stack_oldest_first.push(item),
        }
    }

    new_stack_oldest_first.reverse();
    set_stack_from_vec(&mut guard.env, new_stack_oldest_first);
    Ok((touched_weaves, spawn_pumps))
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
            item: make_message_item(
                &author_id,
                "You",
                ts,
                format!("Order: {summary} · Ship to {addr}").fit(),
            ),
        });
        weave.items.push(WeaveRecord {
            id: inv_msg_id,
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
            if b_party.len() >= 3 {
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
            "Node B should receive 'Phone Share Stream' inside UiKind::Message with decrypted binary PNG preview bytes!"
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
            if has_phone && has_emu && phone_sees_lap {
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
    fn chat_weave_self_subscribes_and_replays_from_outbox_on_restart() {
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
        assert!(replayed, "node2 should replay chat weave items from my_stream on startup");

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

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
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

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }
}
