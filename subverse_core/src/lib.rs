pub mod audio;
pub mod intro;
pub mod mapper;
pub mod markdown_doc;
pub mod seed;
pub mod ui_model;
pub mod vcard;
pub mod word_help;

pub use ui_model::*;

use cache::cache::Cache;
use graph_store::{
    decode_digest_32, derive_stream_capability, dh_keypair_from_seed, dh_shared_secret, encode_b64,
    hkdf_derive_32, signing_keypair_from_seed,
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
    #[cfg(target_os = "android")]
    {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .max_blocking_threads(4)
            .thread_name("subverse-rt")
            .enable_all()
            .build()
            .expect("Failed to initialize Android Tokio runtime")
    }
    #[cfg(not(target_os = "android"))]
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

fn lookup_current_node() -> Result<Arc<SubverseNode>, String> {
    let Some(db_path) = kcats_db::current_scoped_db_path() else {
        return Err("No scoped database path active on current task".to_string());
    };
    let key = canonical_db_key(&db_path);
    let reg = NODE_REGISTRY.read().unwrap();
    reg.get(&key)
        .and_then(Weak::upgrade)
        .ok_or_else(|| format!("No active SubverseNode registered for db {}", db_path.display()))
}

const NOTIFY_MODULE_SRC: &str = include_str!("notify.kcats");
const NOTIFY_CURSOR_CONSUMER: &str = "subverse_notify_v1";
const NOTIFY_PREFS_KEY: &str = "notify_prefs_v1";
const NOTIFY_STEP_LIMIT: usize = 100_000;

const SUBVERSE_MODULE_TEMPLATE: &str = include_str!("subverse.kcats");
const DEFAULT_CHAT_WEAVER_SRC: &str = include_str!("chat_weaver.kcats");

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
    script_hash: Option<[u8; 32]>,
    root_id: Option<[u8; 32]>,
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

    fn to_item(&self) -> Item {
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

    fn to_watch_spec(&self, from_seq: u64, share: bool) -> Item {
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
struct StreamWriteCap {
    stream_id: String,
    pubkey: [u8; 32],
    key: [u8; 32],
    secret: [u8; 32],
    signing_secret: [u8; 32],
    root_id: Option<[u8; 32]>,
    script_auth: Option<(String, String, [u8; 32])>,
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

    fn to_read_cap(&self) -> StreamReadCap {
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

    fn to_write_item(&self) -> Item {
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

    fn to_open_opts(&self) -> Item {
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

fn derive_write_cap_from_parts(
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

fn derive_script_write_cap(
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

fn derive_directed_device_stream_secret(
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

fn derive_profile_stream_id_for_slot(root_id_bytes: &[u8; 32], slot_hex: &str) -> String {
    let secret = hkdf_derive_32(root_id_bytes, b"subverse-profile-stream-v1", slot_hex.as_bytes());
    derive_stream_capability(&secret).0
}

fn derive_device_slot_from_pubkey(pk: &[u8; 32]) -> String {
    hex::encode(&Sha256::digest(pk)[..16])
}

fn device_manifest_dht_keys(vault_master_secret: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let dht_key = hkdf_derive_32(
        vault_master_secret,
        b"subverse-device-manifest-key-v1",
        b"manifest",
    );
    let aead_key = hkdf_derive_32(
        vault_master_secret,
        b"subverse-device-manifest-aead-v1",
        b"manifest",
    );
    (dht_key, aead_key)
}

fn profile_slots_dht_key(root_id_bytes: &[u8; 32]) -> [u8; 32] {
    hkdf_derive_32(root_id_bytes, b"subverse-profile-slots-v1", b"slots")
}

fn dm_slots_dht_keys(
    shared_dh: &[u8; 32],
    sender_root: &str,
    recipient_root: &str,
) -> ([u8; 32], [u8; 32]) {
    let info = format!("{sender_root}->{recipient_root}");
    let dht_key = hkdf_derive_32(shared_dh, b"subverse-dm-slots-key-v1", info.as_bytes());
    let aead_key = hkdf_derive_32(shared_dh, b"subverse-dm-slots-aead-v1", info.as_bytes());
    (dht_key, aead_key)
}

/// Builds a 1-hop `delegate-chain` bundle (`root_kp working_kp delegate-chain`) using `kcats` stdlib
/// `crypto.kcats`, returning `(bundle_edn, lock_edn, signer_edn, root_id_bytes, child_hash_bytes)` with `root_sk` stripped!
fn build_kcats_delegated_bundle(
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
fn build_kcats_chain_grant(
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
fn complete_kcats_chain_grant(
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

fn build_lock_preimage_map_from_bundle_edn(bundle_edn: &str) -> Vec<([u8; 32], String)> {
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

/// Provisions a fresh `PersistedDrawerStateV1` from `master_seed`, immediately dropping
/// `root_sk` once the `delegate-chain` bundle is signed!
fn provision_drawer_from_master_seed(
    master_seed: &[u8; 32],
    device_slot_hex: Option<String>,
    profile_completed: bool,
) -> Result<seed::PersistedDrawerStateV1, String> {
    let hierarchy = seed::derive_master_hierarchy(master_seed);
    let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*hierarchy.root_sk_seed);
    let root_sk = Zeroizing::new(raw_root_sk);

    let slot_hex = match device_slot_hex {
        Some(s) if !s.is_empty() => s,
        _ => {
            let slot_rng = seed::os_csprng_32()?;
            hex::encode(&slot_rng[..16])
        }
    };

    let (working_sk_seed, working_dh_seed) =
        seed::derive_device_working_seeds(&*hierarchy.persona_drawer_secret, &slot_hex);
    let (raw_w_sk, working_pk) = signing_keypair_from_seed(&*working_sk_seed);
    let working_sk = Zeroizing::new(raw_w_sk);
    let (raw_dh_sk, working_dh_pk) = dh_keypair_from_seed(&*working_dh_seed);
    let working_dh_sk = Zeroizing::new(raw_dh_sk);

    let persona_dh_seed = seed::derive_persona_dh_seed(&*hierarchy.persona_drawer_secret);
    let (raw_pdh_sk, persona_dh_pk) = dh_keypair_from_seed(&*persona_dh_seed);
    let persona_dh_sk = Zeroizing::new(raw_pdh_sk);

    let (deleg_bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash) =
        build_kcats_delegated_bundle(&root_pk, &*root_sk, &working_pk, &*working_sk)?;
    drop(root_sk);

    Ok(seed::PersistedDrawerStateV1 {
        root_address: encode_b64(&root_id_bytes),
        root_id_bytes,
        root_pk,
        deleg_bundle_edn,
        working_sk: *working_sk,
        working_pk,
        working_dh_sk: *working_dh_sk,
        working_dh_pk,
        vault_master_secret: *hierarchy.vault_master_secret,
        persona_drawer_secret: *hierarchy.persona_drawer_secret,
        known_device_slots: vec![slot_hex.clone()],
        device_slot_hex: slot_hex,
        profile_completed,
        hop_depth: 1,
        persona_dh_sk: *persona_dh_sk,
        persona_dh_pk,
        child_hash,
    })
}

#[derive(Clone)]
struct NodeKeys {
    provisioned: bool,
    was_fresh_seed: bool,
    root_pk: [u8; 32],
    root_id_bytes: [u8; 32],
    root_address: String,
    deleg_bundle_edn: String,
    deleg_lock_edn: String,
    deleg_signer_edn: String,
    hop_depth: u32,
    supports_chain_delegation: bool,
    child_hash: [u8; 32],
    dh_secret: [u8; 32],
    dh_public: [u8; 32],
    dh_assoc: Item,
    author_sk: [u8; 32],
    author_pk: [u8; 32],
    vault_master_secret: [u8; 32],
    persona_drawer_secret: [u8; 32],
    device_slot_hex: String,
    known_device_slots: Vec<String>,
    vault_cap: StreamWriteCap,
}

impl NodeKeys {
    fn unprovisioned_placeholder() -> Self {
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
            vault_master_secret: [0u8; 32],
            persona_drawer_secret: [0u8; 32],
            device_slot_hex: String::new(),
            known_device_slots: Vec::new(),
            vault_cap: dummy_cap,
        }
    }

    fn from_drawer(drawer: &seed::PersistedDrawerStateV1, was_fresh_seed: bool) -> Self {
        let (dh_secret, dh_public) = if drawer.persona_dh_sk != [0u8; 32]
            && drawer.persona_dh_pk != [0u8; 32]
        {
            (drawer.persona_dh_sk, drawer.persona_dh_pk)
        } else {
            let p_seed = seed::derive_persona_dh_seed(&drawer.persona_drawer_secret);
            dh_keypair_from_seed(&*p_seed)
        };
        let dh_assoc = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("secret"), dh_secret.to_vec().fit()),
            (fit!("public"), dh_public.to_vec().fit()),
        ])
        .fit();

        let (deleg_lock_edn, deleg_signer_edn, parsed_ch, parsed_hop, supports_chain_delegation) =
            serialize::parse(drawer.deleg_bundle_edn.clone())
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
                .unwrap_or((String::new(), String::new(), None, None, false));
        let child_hash = if drawer.child_hash != [0u8; 32] {
            drawer.child_hash
        } else {
            parsed_ch.unwrap_or([0u8; 32])
        };
        let hop_depth = if drawer.hop_depth > 0 {
            drawer.hop_depth
        } else {
            parsed_hop.unwrap_or(1) as u32
        };

        let mut known_device_slots = drawer.known_device_slots.clone();
        if !drawer.device_slot_hex.is_empty() && !known_device_slots.contains(&drawer.device_slot_hex) {
            known_device_slots.push(drawer.device_slot_hex.clone());
        }

        let vault_secret = hkdf_derive_32(
            &drawer.vault_master_secret,
            b"subverse-vault-v2",
            format!("slot/{}", drawer.device_slot_hex).as_bytes(),
        );
        let vault_cap = if !deleg_lock_edn.is_empty() && !deleg_signer_edn.is_empty() {
            derive_script_write_cap(
                vault_secret,
                deleg_lock_edn.clone(),
                deleg_signer_edn.clone(),
                drawer.root_id_bytes,
            )
        } else {
            let vault_sk_seed = hkdf_derive_32(
                &drawer.vault_master_secret,
                b"subverse-vault-v2",
                format!("signing-key/slot/{}", drawer.device_slot_hex).as_bytes(),
            );
            let (vault_sk, _) = signing_keypair_from_seed(&vault_sk_seed);
            derive_write_cap_from_parts(vault_secret, vault_sk, Some(drawer.root_id_bytes))
        };

        Self {
            provisioned: true,
            was_fresh_seed,
            root_pk: drawer.root_pk,
            root_id_bytes: drawer.root_id_bytes,
            root_address: drawer.root_address.clone(),
            deleg_bundle_edn: drawer.deleg_bundle_edn.clone(),
            deleg_lock_edn,
            deleg_signer_edn,
            hop_depth,
            supports_chain_delegation,
            child_hash,
            dh_secret,
            dh_public,
            dh_assoc,
            author_sk: drawer.working_sk,
            author_pk: drawer.working_pk,
            vault_master_secret: drawer.vault_master_secret,
            persona_drawer_secret: drawer.persona_drawer_secret,
            device_slot_hex: drawer.device_slot_hex.clone(),
            known_device_slots,
            vault_cap,
        }
    }

    fn derive_vault_read_cap_for_slot(&self, slot_hex: &str) -> StreamReadCap {
        let secret = hkdf_derive_32(
            &self.vault_master_secret,
            b"subverse-vault-v2",
            format!("slot/{slot_hex}").as_bytes(),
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

    fn derive_role_cap(&self, role: &str) -> StreamWriteCap {
        let info = format!("{role}/slot/{}", self.device_slot_hex);
        let secret = hkdf_derive_32(&self.vault_master_secret, b"subverse-vault-role-v2", info.as_bytes());
        if self.provisioned && !self.deleg_lock_edn.is_empty() && !self.deleg_signer_edn.is_empty()
        {
            derive_script_write_cap(
                secret,
                self.deleg_lock_edn.clone(),
                self.deleg_signer_edn.clone(),
                self.root_id_bytes,
            )
        } else {
            let sk_seed = hkdf_derive_32(
                &self.vault_master_secret,
                b"subverse-vault-role-sk-v2",
                info.as_bytes(),
            );
            let (role_sk, _) = signing_keypair_from_seed(&sk_seed);
            let rid = if self.provisioned {
                Some(self.root_id_bytes)
            } else {
                None
            };
            derive_write_cap_from_parts(secret, role_sk, rid)
        }
    }

    fn derive_role_read_cap_for_slot(&self, role: &str, slot_hex: &str) -> StreamReadCap {
        let info = format!("{role}/slot/{slot_hex}");
        let secret = hkdf_derive_32(&self.vault_master_secret, b"subverse-vault-role-v2", info.as_bytes());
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

    fn derive_group_room_cap(&self, weave_id: &str) -> StreamWriteCap {
        let info = format!("{weave_id}/slot/{}", self.device_slot_hex);
        let secret = hkdf_derive_32(
            &self.persona_drawer_secret,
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

    fn derive_group_read_cap_for_slot(&self, weave_id: &str, slot_hex: &str) -> StreamReadCap {
        let info = format!("{weave_id}/slot/{slot_hex}");
        let secret = hkdf_derive_32(
            &self.persona_drawer_secret,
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

    fn derive_my_dm_out_cap(&self, peer_root: &str, peer_dh_pub: &[u8; 32]) -> StreamWriteCap {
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

    fn derive_my_dm_read_cap_for_slot(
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

    fn derive_peer_in_cap_for_slot(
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

    fn all_contacts_stream_ids(&self, role_caps: &HashMap<String, StreamWriteCap>) -> Vec<String> {
        let mut sids = Vec::new();
        let own = role_caps
            .get("contacts")
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| self.derive_role_cap("contacts").stream_id);
        sids.push(own);
        for slot in &self.known_device_slots {
            let sid = self.derive_role_read_cap_for_slot("contacts", slot).stream_id;
            if !sids.contains(&sid) {
                sids.push(sid);
            }
        }
        sids
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct PeerContactInfo {
    root_address: String,
    device_name: String,
    dh_pubkey: [u8; 32],
    author_pubkey: Option<[u8; 32]>,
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
    citation_prefix: Option<String>,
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
    peer_dh_pub: Option<[u8; 32]>,
    peer_address: Option<String>,
    peer_display_name: Option<String>,
    peer_device_slot: Option<String>,
    watcher_abort: Option<AbortHandle>,
}

impl Default for ActiveQrSession {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            stage: QrIntroStage::Idle,
            secret_k: None,
            peer_dh_pub: None,
            peer_address: None,
            peer_display_name: None,
            peer_device_slot: None,
            watcher_abort: None,
        }
    }
}

struct ActivePairSession {
    session_id: String,
    stage: PairDeviceStage,
    secret_k: Option<[u8; 32]>,
    ephemeral_dh_sk: Option<[u8; 32]>,
    new_working_sk: Option<[u8; 32]>,
    new_working_pk: Option<[u8; 32]>,
    new_device_slot: Option<String>,
    peer_ephemeral_dh_pub: Option<[u8; 32]>,
    watcher_abort: Option<AbortHandle>,
}

impl Default for ActivePairSession {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            stage: PairDeviceStage::Idle,
            secret_k: None,
            ephemeral_dh_sk: None,
            new_working_sk: None,
            new_working_pk: None,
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
        if let Some(mut s) = self.new_working_sk.take() {
            s.zeroize();
        }
        self.new_working_pk = None;
        self.new_device_slot = None;
        self.peer_ephemeral_dh_pub = None;
    }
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
    pending_intro_dh: HashMap<String, [u8; 32]>,
    pending_intro_slots: HashMap<String, Vec<String>>,
    intro_statuses: HashMap<String, String>,
    watched_public_profiles: HashMap<String, AbortHandle>,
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
    handoff_labels: HashMap<usize, String>,
    watched_local_inputs: HashMap<String, AbortHandle>,
    jobs: BTreeMap<String, Item>,
    shipping_address: String,
    saved_relays: Vec<String>,
    history: Vec<HistoryEntry>,
    handles: HashMap<String, Item>,
    citation_misses: HashSet<String>,
    next_handle_seq: u64,
    next_msg_seq: u64,
    category_defaults: HashMap<WeaveCategory, String>,
    persisted_weave_policies: BTreeMap<String, String>,
    active_foreground_weave: Option<String>,
    total_notifications_emitted: u64,
    subverse_module_ns: Option<Vec<u8>>,
    extra_module_ns: Vec<Namespace>,
    extra_modules: Vec<(String, Vec<(&'static str, &'static Builtin)>)>,
    mru_words: Vec<String>,
    self_ref: Option<Weak<SubverseNode>>,
}

fn local_identity_list(guard: &SessionInner) -> Vec<String> {
    vec![
        guard.public_identity.address.clone(),
        guard.peer_id.clone(),
        "You".to_string(),
    ]
}

/// Loads authoritative `address -> display_name` from local `GraphStore` `SubverseIdentity` nodes,
/// preferring the latest `updated_at_ms` (and self-asserted rows on timestamp ties).
/// Must NOT be called while holding `self.inner`.
fn load_subverse_identity_names(db_path: &Path) -> HashMap<String, String> {
    let mut best: HashMap<String, (bool, i64, String)> = HashMap::new();
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return HashMap::new();
    };
    let Ok(store) = shared.lock() else {
        return HashMap::new();
    };
    let Ok(res) = store.execute_cypher(
        "MATCH (s:SubverseIdentity) RETURN s.address AS addr, s.display_name AS dn, s.name AS n, s.updated_at_ms AS ts, s._asserter AS asserter",
        &HashMap::new(),
    ) else {
        return HashMap::new();
    };
    for row in &res.rows {
        let Some(addr) = row.get("addr").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) else {
            continue;
        };
        let name = row
            .get("dn")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or_else(|| {
                row.get("n")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
            });
        let Some(clean_name) = name else {
            continue;
        };
        let ts = row
            .get("ts")
            .and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)))
            .unwrap_or(0);
        let self_asserted = row.get("asserter").and_then(|v| v.as_str()) == Some(addr);
        let replace = match best.get(addr) {
            None => true,
            Some(&(prev_sa, prev_ts, _)) => (self_asserted, ts) >= (prev_sa, prev_ts),
        };
        if replace {
            best.insert(addr.to_string(), (self_asserted, ts, clean_name.to_string()));
        }
    }
    best.into_iter().map(|(k, (_, _, v))| (k, v)).collect()
}

/// Loads live `(response_count, cited_by_count)` per target entity ID from `GraphStore` `current_edges`.
/// Must NOT be called while holding `self.inner`.
fn load_relation_counts(db_path: &Path) -> HashMap<String, (u32, u32)> {
    let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return counts;
    };
    let Ok(store) = shared.lock() else {
        return counts;
    };
    let Ok(mut stmt) = store.connection().prepare(
        "SELECT relation, target_id, COUNT(DISTINCT source_id) \
         FROM current_edges \
         WHERE relation IN ('responds_to', 'replies_to', 'cites') \
         GROUP BY relation, target_id",
    ) else {
        return counts;
    };
    if let Ok(rows) = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, u32>(2)?,
        ))
    }) {
        for r in rows.flatten() {
            let entry = counts.entry(r.1).or_insert((0, 0));
            if r.0 == "cites" {
                entry.1 = entry.1.saturating_add(r.2);
            } else {
                entry.0 = entry.0.saturating_add(r.2);
            }
        }
    }
    counts
}

/// Builds a canonical `ItemRef` association targeting `target_item` (`responds_to`).
fn build_item_ref_from_item(target_item: &Item, default_author_id: &str) -> Result<Item, String> {
    let entries = extract_assoc_entries(target_item)
        .ok_or_else(|| "Target item must be an association with an identity.".to_string())?;
    let target_id = mapper::canonical_target_id_for_entries(&entries)
        .ok_or_else(|| "Target item does not have a canonical ID.".to_string())?;

    let mut inner_entries = entries.clone();
    let mut outer_author = entries
        .get("author_id")
        .or_else(|| entries.get("author"))
        .and_then(item_as_str);
    let t_outer = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if matches!(t_outer.as_str(), "message" | "chatmessage") {
        if let Some(c) = entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .or_else(|| entries.get("text"))
        {
            if let Some(ce) = extract_assoc_entries(c) {
                if ce.contains_key("id") || ce.contains_key("doc_id") || ce.contains_key("audio_id") {
                    inner_entries = ce;
                }
            }
        }
    }

    let target_type = inner_entries
        .get("type")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Item".to_string());
    let stream_id = inner_entries
        .get("doc_stream_id")
        .or_else(|| inner_entries.get("blob_stream_id"))
        .or_else(|| inner_entries.get("stream_id"))
        .and_then(mapper::resolve_stream_id_field);
    let author_id = inner_entries
        .get("author_id")
        .or_else(|| inner_entries.get("author"))
        .and_then(item_as_str)
        .or(outer_author.take())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_author_id.to_string());
    let title = inner_entries
        .get("title")
        .or_else(|| inner_entries.get("caption"))
        .or_else(|| inner_entries.get("name"))
        .or_else(|| inner_entries.get("summary"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            entries
                .get("content")
                .or_else(|| entries.get("text"))
                .and_then(item_as_str)
                .map(|s| s.chars().take(72).collect())
        })
        .unwrap_or_else(|| format!("{target_type} {target_id}"));
    let excerpt: String = title.chars().take(72).collect();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("ItemRef")),
        (fit!("target_id"), target_id.fit()),
        (fit!("target_type"), target_type.fit()),
        (fit!("author_id"), author_id.fit()),
        (fit!("title"), title.fit()),
        (fit!("excerpt"), excerpt.fit()),
    ];
    if let Some(sid) = stream_id {
        pairs.push((fit!("stream_id"), sid.fit()));
    }
    Ok(assoc::Association::derive_iter(pairs).fit())
}

/// Extracts `responds_to` and `cites` edge associations from any domain or `Message` item so they
/// travel inside the sender's Merkle stream into `current_edges`.
fn extract_relation_edges_from_item(item: &Item) -> Vec<Item> {
    let mut out = Vec::new();
    let Some(entries) = extract_assoc_entries(item) else {
        return out;
    };
    let Some(canon_src) = mapper::canonical_target_id_for_entries(&entries) else {
        return out;
    };
    let outer_id = entries.get("id").and_then(item_as_str).unwrap_or_else(|| canon_src.clone());

    let mut push_edge = |src_id: &str, rel: &str, dst_id: &str| {
        if src_id.is_empty() || dst_id.is_empty() || src_id == dst_id {
            return;
        }
        let eid = format!("{rel}:{src_id}:{dst_id}");
        let edge_item = assoc::Association::derive_iter([
            (fit!("edge_id"), eid.fit()),
            (fit!("source"), src_id.to_string().fit()),
            (fit!("relation"), rel.to_string().fit()),
            (fit!("target"), dst_id.to_string().fit()),
        ])
        .fit();
        out.push(edge_item);
    };

    if let Some(r_item) = entries.get("responds_to").or_else(|| entries.get("reply_to")) {
        if let Some(re) = extract_assoc_entries(r_item) {
            if let Some(tid) = re
                .get("target_id")
                .or_else(|| re.get("id"))
                .and_then(item_as_str)
            {
                push_edge(&outer_id, "responds_to", &tid);
            }
        }
    }

    let collect_citations = |e: &BTreeMap<String, Item>, src: &str, push: &mut dyn FnMut(&str, &str, &str)| {
        if let Some(Item::List(cites)) = e.get("citations") {
            for c in cites.iter() {
                if let Some(tid) = item_as_str(c).or_else(|| {
                    extract_assoc_entries(c).and_then(|ce| {
                        ce.get("target_id")
                            .or_else(|| ce.get("id"))
                            .and_then(item_as_str)
                    })
                }) {
                    push(src, "cites", &tid);
                }
            }
        }
    };
    collect_citations(&entries, &canon_src, &mut push_edge);

    if let Some(inner) = entries.get("content").or_else(|| entries.get("payload")) {
        if let Some(ie) = extract_assoc_entries(inner) {
            if entries.get("responds_to").or_else(|| entries.get("reply_to")).is_none() {
                if let Some(r_item) = ie.get("responds_to").or_else(|| ie.get("reply_to")) {
                    if let Some(re) = extract_assoc_entries(r_item) {
                        if let Some(tid) = re
                            .get("target_id")
                            .or_else(|| re.get("id"))
                            .and_then(item_as_str)
                        {
                            push_edge(&outer_id, "responds_to", &tid);
                        }
                    }
                }
            }
            collect_citations(&ie, &canon_src, &mut push_edge);
        }
    }
    out
}

fn with_relation_edges(msg_item: Item) -> Vec<Item> {
    let edges = extract_relation_edges_from_item(&msg_item);
    let mut items = Vec::with_capacity(1 + edges.len());
    items.push(msg_item);
    items.extend(edges);
    items
}

/// Queries `current_edges` (plus loaded weave items as fallback) for all items responding to
/// (`responds_to`/`replies_to`) or citing (`cites`) `target_id`.
fn query_item_relations(
    db_path: &Path,
    target_id: &str,
    fallback_weaves: &HashMap<String, WeaveInstance>,
) -> (Vec<Item>, Vec<Item>) {
    let mut response_ids: Vec<String> = Vec::new();
    let mut cite_ids: Vec<String> = Vec::new();

    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        if let Ok(store) = shared.lock() {
            if let Ok(mut stmt) = store.connection().prepare(
                "SELECT relation, source_id FROM current_edges \
                 WHERE target_id = ?1 AND relation IN ('responds_to', 'replies_to', 'cites') \
                 ORDER BY timestamp ASC, id ASC",
            ) {
                if let Ok(rows) = stmt.query_map([target_id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                }) {
                    for (rel, src) in rows.flatten() {
                        if rel == "cites" {
                            if !cite_ids.contains(&src) {
                                cite_ids.push(src);
                            }
                        } else if !response_ids.contains(&src) {
                            response_ids.push(src);
                        }
                    }
                }
            }
        }
    }

    let resolve_source = |src_id: &str| -> Option<Item> {
        if let Some(found) = mapper::lookup_item_in_store(db_path, src_id) {
            return Some(found);
        }
        for w in fallback_weaves.values() {
            for rec in &w.items {
                if rec.id == src_id
                    || mapper::canonical_target_id_for_item(&rec.item).as_deref() == Some(src_id)
                {
                    return Some(rec.item.clone());
                }
            }
        }
        None
    };

    let responses: Vec<Item> = response_ids
        .iter()
        .filter_map(|sid| resolve_source(sid))
        .collect();
    let cited_by: Vec<Item> = cite_ids
        .iter()
        .filter_map(|sid| resolve_source(sid))
        .collect();
    (responses, cited_by)
}

/// Builds the authoritative local `author_id -> display_name` map:
/// synced `SubverseIdentity` profiles -> `"anon"` -> local contacts (petname) -> own persona.
fn build_known_author_names(
    mut names: HashMap<String, String>,
    guard: &SessionInner,
) -> HashMap<String, String> {
    names.insert("anon".to_string(), "Anonymous".to_string());
    for (root_addr, c) in &guard.contacts {
        if !c.device_name.trim().is_empty() {
            names.insert(root_addr.clone(), c.device_name.clone());
        }
    }
    if !guard.public_identity.address.is_empty()
        && !guard.public_identity.display_name.trim().is_empty()
    {
        names.insert(
            guard.public_identity.address.clone(),
            guard.public_identity.display_name.clone(),
        );
    }
    names
}

fn resolve_author_name_from_map(
    author_names: &HashMap<String, String>,
    author_id: &str,
    wire_fallback: Option<&str>,
) -> Option<String> {
    if author_id == "anon" {
        return Some("Anonymous".to_string());
    }
    if let Some(resolved) = author_names
        .get(author_id)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return Some(resolved.to_string());
    }
    wire_fallback
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

fn is_ac_power_snapshot(pow: &PowerSnapshot) -> bool {
    !pow.saver && (pow.charging || pow.level.is_none() || pow.source == "ac")
}

fn should_hold_multicast_lock_for(
    net: &NetworkSnapshot,
    pow: &PowerSnapshot,
    app_foreground: bool,
    allow_multicast: bool,
) -> bool {
    allow_multicast
        && net.online
        && !net.metered
        && !net.saver
        && !pow.saver
        && net.kind.as_deref() == Some("wifi")
        && (is_ac_power_snapshot(pow) || app_foreground)
}

fn should_hold_multicast_lock(
    net: &NetworkSnapshot,
    pow: &PowerSnapshot,
    app_foreground: bool,
) -> bool {
    should_hold_multicast_lock_for(net, pow, app_foreground, !cfg!(test))
}

#[derive(uniffi::Object)]
pub struct SubverseNode {
    db_path: PathBuf,
    host: Arc<dyn PlatformHost>,
    state_hub: Arc<PlatformStateHub>,
    keys: std::sync::RwLock<NodeKeys>,
    app_foreground: std::sync::atomic::AtomicBool,
    last_multicast_lock: std::sync::atomic::AtomicBool,
    use_default_relay: bool,
    mesh_wake_tx: tokio::sync::watch::Sender<u64>,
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
}

impl SubverseNode {
    fn keys_snapshot(&self) -> NodeKeys {
        self.keys.read().unwrap().clone()
    }

    fn reconcile_power_and_multicast(&self) {
        let net = self.state_hub.latest_network();
        let pow = self.state_hub.latest_power();
        let fg = self
            .app_foreground
            .load(std::sync::atomic::Ordering::Relaxed);
        let want_mc = should_hold_multicast_lock(&net, &pow, fg);
        let prev_mc = self
            .last_multicast_lock
            .swap(want_mc, std::sync::atomic::Ordering::AcqRel);
        if prev_mc != want_mc {
            self.host.set_multicast_lock(want_mc);
        }
        let peer_assoc = {
            let guard = self.inner.lock().unwrap();
            guard.peer_assoc.clone()
        };
        TOKIO_RT.spawn(async move {
            let _ = kcats_p2p::peer_update_power_policy(peer_assoc, fg)
                .into_future()
                .await;
        });
    }

    fn wake_mesh_worker(&self) {
        self.mesh_wake_tx.send_modify(|v| *v = v.wrapping_add(1));
    }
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

fn install_subverse_module(
    mut env: Environment,
    peer_assoc: &Item,
    keys: &NodeKeys,
    role_caps: &HashMap<String, StreamWriteCap>,
    prev_subverse_ns: Option<&[u8]>,
    prev_extra_ns: &[Namespace],
    extra_modules: &[(String, Vec<(&'static str, &'static Builtin)>)],
) -> (Environment, Option<Vec<u8>>, Vec<Namespace>) {
    let mut contacts_sids: Vec<String> = Vec::new();
    for sid in keys.all_contacts_stream_ids(role_caps) {
        contacts_sids.push(format!("\"{sid}\""));
    }
    let contacts_sids_edn = format!("[{}]", contacts_sids.join(" "));

    let mut own_streams: Vec<String> = Vec::new();
    let mut seen_own: HashSet<String> = HashSet::new();
    let mut push_own = |sid: String| {
        if !sid.is_empty() && seen_own.insert(sid.clone()) {
            own_streams.push(format!("\"{sid}\""));
        }
    };
    push_own(keys.vault_cap.stream_id.clone());
    for slot in &keys.known_device_slots {
        push_own(keys.derive_vault_read_cap_for_slot(slot).stream_id);
        for r in DEFAULT_ROLES {
            if r == "contacts" {
                continue;
            }
            push_own(keys.derive_role_read_cap_for_slot(r, slot).stream_id);
        }
    }
    for r in DEFAULT_ROLES {
        if r == "contacts" {
            continue;
        }
        let sid = role_caps
            .get(r)
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| keys.derive_role_cap(r).stream_id);
        push_own(sid);
    }
    let own_streams_edn = format!("[{}]", own_streams.join(" "));
    let module_src = SUBVERSE_MODULE_TEMPLATE
        .replace("__PEER_ASSOC__", &peer_assoc.emit())
        .replace("__DH_ASSOC__", &keys.dh_assoc.emit())
        .replace("__SELF_ROOT__", &keys.root_address)
        .replace("__CONTACTS_SIDS__", &contacts_sids_edn)
        .replace("__OWN_STREAMS__", &own_streams_edn);

    if let Some(old_ns) = prev_subverse_ns {
        env.dictionary.modules.retain(|m| m.as_slice() != old_ns);
        let words_mut = env.dictionary.words.mutate();
        words_mut.retain(|w, _| w.namespace.as_ref().is_none_or(|n| n.as_slice() != old_ns));
    }
    for old_extra in prev_extra_ns {
        env.dictionary.modules.retain(|m| m != old_extra);
        let words_mut = env.dictionary.words.mutate();
        words_mut.retain(|w, _| w.namespace.as_ref() != Some(old_extra));
    }

    let subverse_ns = env
        .register_module_with_axioms(&module_src, &SUBVERSE_AXIOMS)
        .ok()
        .map(|ns| (*ns).clone());

    let mut new_extra_ns = Vec::with_capacity(extra_modules.len());
    for (src, axioms) in extra_modules {
        if let Ok(ens) = env.register_module_with_axioms(src, axioms) {
            new_extra_ns.push(ens);
        }
    }
    (env, subverse_ns, new_extra_ns)
}

const NOTIFY_REVOKED_WORDS: &[&str] = &[
    "aead-open",
    "aead-seal",
    "animate",
    "attend",
    "bg",
    "blob-file",
    "blob-get",
    "blob-info",
    "blob-put",
    "blob-share",
    "blob-slice",
    "blob-sync",
    "book-open",
    "cache",
    "cite",
    "cited-by",
    "cursor-get",
    "cursor-set",
    "cypher-write",
    "decache",
    "default-peer",
    "dht-get",
    "dht-put",
    "ensure-stream",
    "file-in",
    "file-out",
    "follow",
    "graph-edge",
    "graph-frontier",
    "graph-node",
    "graph-stream",
    "graph-tombstone",
    "graph-watch",
    "halt",
    "handoff",
    "introduce",
    "jobs",
    "join-room",
    "link-identity",
    "local-peer",
    "new-stream",
    "new-weave",
    "notify-default",
    "notify-policy",
    "notify-when",
    "open-book",
    "open-external",
    "peer-connect",
    "peer-peers",
    "peer-relay",
    "peer-start",
    "peer-stop",
    "pipe-info",
    "platform",
    "public-stream",
    "random",
    "receiver",
    "reset-notify",
    "respond-to",
    "responses",
    "root-assign",
    "root-create",
    "root-revoke",
    "root-revoke-self",
    "send-to",
    "sender",
    "serversocket",
    "socket",
    "standard",
    "stop",
    "stream-cap",
    "stream-chunk",
    "stream-create",
    "stream-follow",
    "stream-freeze",
    "stream-info",
    "stream-ingest",
    "stream-open",
    "stream-seal",
    "stream-share",
    "stream-sync",
    "stream-unfollow",
    "stream-unlock",
    "timer",
    "vault",
    "view-stream",
    "weave-items",
    "weave-pipe",
];

const WEAVE_REVOKED_WORDS: &[&str] = &[
    // Filesystem, stdio, sockets, OS spawn
    "file-in",
    "file-out",
    "standard",
    "socket",
    "serversocket",
    "platform",
    "book-open",
    "open-book",
    "open-external",
    // Secrets, identity keys & vault access
    "my-dh",
    "vault",
    "root-create",
    "root-assign",
    "root-revoke",
    "root-revoke-self",
    "aead-seal",
    "aead-open",
    "cache",
    "decache",
    // Raw DHT & peer transport control
    "dht-put",
    "dht-get",
    "default-peer",
    "peer-start",
    "peer-stop",
    "peer-connect",
    "peer-relay",
    // Direct GraphStore, stream & blob writes
    "cypher-write",
    "graph-node",
    "graph-edge",
    "graph-tombstone",
    "graph-stream",
    "stream-open",
    "stream-create",
    "stream-seal",
    "stream-freeze",
    "stream-ingest",
    "stream-chunk",
    "stream-share",
    "stream-unfollow",
    "stream-unlock",
    "new-stream",
    "ensure-stream",
    "public-stream",
    "blob-put",
    "blob-share",
    "blob-file",
    // Workspace & trust mutations
    "new-weave",
    "view-stream",
    "weave-pipe",
    "weave-items",
    "join-room",
    "send-to",
    "introduce",
    "link-identity",
    "follow",
    "bg",
    "jobs",
    "stop",
    "notify-when",
    "reset-notify",
    "notify-policy",
    "notify-default",
];

/// Builds the read-only DB sandbox dictionary for notification predicates:
/// strips mutating/I/O/network/concurrency/sentinel words while retaining read-only
/// `graph-query`, `cypher`, `graph-fts`, `graph-activate`, `identity-status`, `timestamps`,
/// `trusted`, `photos`, `images`, `contacts`, `identity`, `weaves-db`, `schemas`, `schema`, and registers `notify.kcats`.
fn build_notify_dictionary(base_env: &Environment, extra_module_ns: &[Namespace]) -> Dictionary {
    let mut dict = base_env.dictionary.clone();
    strip_words_from_dict(&mut dict, NOTIFY_REVOKED_WORDS, extra_module_ns);
    let _ = dict.register_module_with_axioms(NOTIFY_MODULE_SRC, &[]);
    dict
}

/// Builds the capability-restricted sandbox dictionary for custom & republished Weaves:
/// permits read queries, live `GraphWatch`, `stream-sync`/`stream-follow` on shard/stream handles,
/// `blob-slice`/`blob-get`/`blob-sync`/`blob-info`, `pipe-info`/`stream-info`/`stream-cap`, and
/// `local-peer`; revokes filesystem, stdio, sockets, OS-spawn, secrets, raw DHT/peer control,
/// DB/stream/blob writes, workspace mutations, and host-extension modules.
fn build_weave_dictionary(base_env: &Environment, extra_module_ns: &[Namespace]) -> Dictionary {
    let mut dict = base_env.dictionary.clone();
    strip_words_from_dict(&mut dict, WEAVE_REVOKED_WORDS, extra_module_ns);
    dict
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
/// Must be called inside `kcats_db::with_scoped_db_path(...)`.
fn resolve_sender_trust_scoped_db(author_id: &str, author_name: &str) -> i64 {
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
    resolved_author_name: Option<&str>,
    net: &HostNetworkState,
    power: &HostPowerState,
) -> Result<Option<(Option<String>, Option<String>, bool)>, String> {
    let (_canon, pred_item) = parse_notify_predicate_quotation(predicate_src)?;
    let item_entries = extract_assoc_entries(item);
    let author_id = item_entries
        .as_ref()
        .and_then(|e| e.get("author_id").and_then(item_as_str))
        .unwrap_or_default();
    let author_name = resolved_author_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            item_entries.as_ref().and_then(|e| {
                e.get("author_name")
                    .or_else(|| e.get("author"))
                    .or_else(|| e.get("sender"))
                    .and_then(item_as_str)
            })
        })
        .unwrap_or_default();
    let eval_item = if !author_name.is_empty() {
        match assoc::Associative::try_derive(item.clone()) {
            Ok(a) => a
                .insert(fit!("author_name"), author_name.clone().fit())
                .0
                .fit(),
            Err(_) => item.clone(),
        }
    } else {
        item.clone()
    };

    let net_snap = to_net_snapshot(net).to_item();
    let pow_snap = to_power_snapshot(power).to_item();
    let mentions = build_mentions_list(identity);
    let my_address = identity.address.clone();
    let weave_id_owned = weave_id.to_string();
    let weave_title_owned = weave_title.to_string();
    let cat_key = category_key(category).to_string();
    let dict_clone = notify_dict.clone();

    let done = block_on_tokio(kcats_db::with_scoped_db_path(
        db_path.to_path_buf(),
        async move {
            let sender_trust = resolve_sender_trust_scoped_db(&author_id, &author_name);
            let ctx = assoc::Association::derive_iter([
                (fit!("weave_id"), weave_id_owned.fit()),
                (fit!("title"), weave_title_owned.fit()),
                (fit!("category"), cat_key.fit()),
                (fit!("anonymous?"), is_anonymous.fit()),
                (fit!("mentions"), mentions),
                (fit!("my_address"), my_address.fit()),
                (fit!("sender_trust"), Item::Int(sender_trust)),
                (fit!("network"), net_snap),
                (fit!("power"), pow_snap),
            ])
            .fit();

            let mut env = Environment {
                stack: Default::default(),
                program: Default::default(),
                dictionary: dict_clone,
            };
            env.stack.push_front(ctx);
            env.stack.push_front(eval_item);
            env.stack.push_front(pred_item);
            if let Err(e) = serialize::parse_input(&mut env, "▶️".to_string()) {
                return Err(format!("{e:?}"));
            }
            axiom::eval_with_limit(env, NOTIFY_STEP_LIMIT)
                .await
                .map_err(|e| format!("{e:?}"))
        },
    ))?;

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
    let db_names = load_subverse_identity_names(&node.db_path);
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
        let wire_sender = entries_opt.as_ref().and_then(|e| {
            e.get("author_name")
                .or_else(|| e.get("author"))
                .or_else(|| e.get("sender"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
        });
        let author_names = build_known_author_names(db_names, &guard);
        let sender_name =
            resolve_author_name_from_map(&author_names, &author_id, wire_sender.as_deref());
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
        sender_name.as_deref(),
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

/// Creates a public (unencrypted) stream signed by this node's `delegate-auth` lock script,
/// seals `items` into it, and returns `(stream_id, script_hash_bytes)`.
fn create_populated_public_script_stream(
    peer_assoc: &Item,
    keys: &NodeKeys,
    items: &[Item],
) -> Result<(String, [u8; 32]), String> {
    let secret = *seed::os_csprng_32()?;
    let (stream_id, _) = derive_stream_capability(&secret);
    let lock_item = serialize::parse(keys.deleg_lock_edn.clone())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "missing deleg_lock_edn".to_string())?;
    let signer_item = serialize::parse(keys.deleg_signer_edn.clone())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "missing deleg_signer_edn".to_string())?;
    let opts = assoc::Association::derive_iter([
        (fit!("id"), stream_id.clone().fit()),
        (fit!("encrypted"), false.fit()),
        (fit!("share"), true.fit()),
        (fit!("provide"), true.fit()),
        (fit!("lock"), lock_item),
        (fit!("signer"), signer_item),
        (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
        (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
    ])
    .fit();
    let pipe_item = block_on_tokio(kcats_p2p::stream_open(peer_assoc.clone(), opts).into_future())
        .map_err(|e| format!("public stream_open failed: {e:?}"))?;
    let Item::StreamIn(ref stream_in) = pipe_item else {
        return Err("expected StreamIn pipe".to_string());
    };
    for it in items {
        block_on_tokio(stream_in.put(it.clone()).into_future())
            .map_err(|e| format!("public stream put failed: {e:?}"))?;
    }
    Ok((stream_id, keys.root_id_bytes))
}

/// Generates a tiny valid uncompressed PNG (`w x h` RGB gradient) with zero external image crates.
#[cfg(test)]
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
fn create_populated_substream(
    peer_assoc: &Item,
    share_p2p: bool,
    provide_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    let opts = assoc::Association::derive_iter([
        (fit!("share"), share_p2p.fit()),
        (fit!("provide"), provide_dht.fit()),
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

/// Creates a granular encrypted stream on `peer_assoc` (with DHT provider enabled when `share_dht` is true).
fn create_populated_stream(
    peer_assoc: &Item,
    share_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    create_populated_substream(peer_assoc, share_dht, share_dht, items)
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
        create_populated_substream(peer_assoc, true, false, &[blob_record])?;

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

#[allow(clippy::too_many_arguments)]
fn build_audio_and_blob_stream(
    peer_assoc: &Item,
    local_index_pipe: Option<&Item>,
    title: &str,
    author: &str,
    author_id: &str,
    mime_type: &str,
    duration_ms: u64,
    waveform: &[u8],
    reshare: bool,
    audio_bytes: Vec<u8>,
) -> Result<Item, String> {
    let sha_hex = hex::encode(Sha256::digest(&audio_bytes));
    let short_sha = &sha_hex[..12];
    let byte_len = audio_bytes.len() as i64;

    let blob_record = assoc::Association::derive_iter([
        (fit!("type"), fit!("Blob")),
        (fit!("id"), format!("blob_{short_sha}").fit()),
        (fit!("sha256"), sha_hex.clone().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("data"), audio_bytes.fit()),
    ])
    .fit();

    let (_blob_pipe, blob_sid, blob_pk, blob_key_opt) =
        create_populated_substream(peer_assoc, true, false, &[blob_record])?;

    let wf_items: Vec<Item> = waveform
        .iter()
        .map(|&v| Item::Int(v as i64))
        .collect();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Audio")),
        (fit!("id"), format!("audio_{short_sha}").fit()),
        (fit!("title"), title.to_string().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("duration_ms"), Item::Int(duration_ms as i64)),
        (fit!("duration_secs"), Item::Int((duration_ms / 1000) as i64)),
        (fit!("waveform"), List::derive_iter(wf_items).fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("sha256"), sha_hex.fit()),
        (fit!("author"), author.to_string().fit()),
        (fit!("author_id"), author_id.to_string().fit()),
        (fit!("blob_stream_id"), blob_sid.fit()),
        (fit!("blob_pubkey"), blob_pk.fit()),
        (fit!("reshare?"), reshare.fit()),
    ];
    if reshare {
        if let Some(k) = blob_key_opt {
            pairs.push((fit!("blob_key"), k.fit()));
        }
    }

    let audio_item: Item = assoc::Association::derive_iter(pairs).fit();

    if let Some(Item::StreamIn(idx_pipe)) = local_index_pipe {
        let _ = block_on_tokio(idx_pipe.put(audio_item.clone()).into_future());
    }

    Ok(audio_item)
}

fn strip_private_keys_if_no_reshare(item: &Item) -> Item {
    let Some(entries) = extract_assoc_entries(item) else {
        return item.clone();
    };
    let allow = entries.get("reshare?").map(mapper::item_as_bool).unwrap_or(true);
    if allow {
        return normalize_wire_item(item.clone());
    }
    let pairs: Vec<(assoc::KeyItem, Item)> = entries
        .into_iter()
        .filter(|(k, _)| !matches!(k.as_str(), "blob_key" | "doc_key" | "contact_key" | "key"))
        .map(|(k, v)| {
            let clean_val = if k == "blob" {
                if let Some(blob_entries) = extract_assoc_entries(&v) {
                    let blob_pairs: Vec<(assoc::KeyItem, Item)> = blob_entries
                        .into_iter()
                        .filter(|(bk, _)| !matches!(bk.as_str(), "blob_key" | "key"))
                        .map(|(bk, bv)| (key_item_from_str(&bk), bv))
                        .collect();
                    assoc::Association::derive_iter(blob_pairs).fit()
                } else {
                    v
                }
            } else {
                v
            };
            (key_item_from_str(&k), clean_val)
        })
        .collect();
    normalize_wire_item(assoc::Association::derive_iter(pairs).fit())
}

pub(crate) fn sanitize_attachment_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut cleaned = String::with_capacity(base.len());
    for ch in base.chars() {
        let is_bidi = matches!(
            ch,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        );
        let is_unsafe = matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*');
        if ch.is_control() || is_bidi || is_unsafe {
            continue;
        }
        cleaned.push(ch);
    }
    let trimmed = cleaned.trim_start_matches(['.', ' ']).trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "attachment.bin".to_string();
    }
    if trimmed.chars().count() <= 180 {
        return trimmed.to_string();
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.') {
        if !ext.is_empty() && ext.chars().count() <= 16 {
            let max_stem = 180usize.saturating_sub(ext.chars().count() + 1).max(1);
            let s: String = stem.chars().take(max_stem).collect();
            return format!("{s}.{ext}");
        }
    }
    trimmed.chars().take(180).collect()
}

pub(crate) fn extract_extension_lower(filename: &str) -> String {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return String::new();
    };
    if stem.is_empty() || ext.is_empty() || ext.len() > 16 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return String::new();
    }
    ext.to_ascii_lowercase()
}

pub(crate) fn infer_mime_type_from_filename(filename: &str, provided: &str) -> String {
    let prov = provided.trim();
    if !prov.is_empty() && !prov.eq_ignore_ascii_case("application/octet-stream") {
        return prov.to_string();
    }
    match extract_extension_lower(filename).as_str() {
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "pdf" => "application/pdf",
        "odt" => "application/vnd.oasis.opendocument.text",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "doc" => "application/msword",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "7z" => "application/x-7z-compressed",
        "epub" => "application/epub+zip",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "blend" => "application/x-blender",
        _ => "application/octet-stream",
    }
    .to_string()
}

fn is_markdown_file_candidate(filename: &str, bytes: &[u8]) -> Option<String> {
    if !filename.to_ascii_lowercase().ends_with(".md") || bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(str::to_string)
}

fn derive_markdown_title(filename: &str, md_text: &str) -> String {
    for line in md_text.lines() {
        let trimmed = line.trim();
        if let Some(after) = trimmed.strip_prefix('#') {
            let heading = after.trim_start_matches('#').trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
    }
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Markdown Document");
    stem.to_string()
}

pub(crate) fn check_open_safety(filename: &str, mime_type: &str) -> Option<String> {
    let ext = extract_extension_lower(filename);
    let dangerous_ext = matches!(
        ext.as_str(),
        "exe"
            | "msi"
            | "bat"
            | "cmd"
            | "com"
            | "scr"
            | "ps1"
            | "psm1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "mjs"
            | "cjs"
            | "wsf"
            | "wsh"
            | "sh"
            | "bash"
            | "zsh"
            | "ksh"
            | "csh"
            | "fish"
            | "run"
            | "appimage"
            | "desktop"
            | "apk"
            | "xapk"
            | "apkm"
            | "dex"
            | "jar"
            | "dmg"
            | "pkg"
            | "command"
            | "elf"
            | "so"
            | "dll"
            | "dylib"
            | "deb"
            | "rpm"
            | "hta"
            | "lnk"
            | "reg"
            | "pif"
    );
    let lower_mime = mime_type
        .split(';')
        .next()
        .unwrap_or(mime_type)
        .trim()
        .to_ascii_lowercase();
    let dangerous_mime = matches!(
        lower_mime.as_str(),
        "application/x-executable"
            | "application/x-sharedlib"
            | "application/x-pie-executable"
            | "application/x-msdownload"
            | "application/x-msdos-program"
            | "application/vnd.microsoft.portable-executable"
            | "application/x-msi"
            | "application/x-sh"
            | "application/x-shellscript"
            | "text/x-shellscript"
            | "application/x-bat"
            | "application/x-desktop"
            | "application/vnd.android.package-archive"
            | "application/java-archive"
            | "application/x-apple-diskimage"
            | "application/x-debian-package"
            | "application/x-rpm"
            | "text/javascript"
            | "application/javascript"
    );
    if dangerous_ext || dangerous_mime {
        let label = if ext.is_empty() {
            lower_mime
        } else {
            format!(".{ext}")
        };
        Some(format!(
            "Direct Open is blocked for executable/script file '{filename}' ({label}). Use Save Copy to export it safely."
        ))
    } else {
        None
    }
}

pub(crate) fn is_open_blocked(filename: &str, mime_type: &str) -> bool {
    check_open_safety(filename, mime_type).is_some()
}

fn set_strict_read_only(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms)
    }
}

fn is_crypto_bytes_key(k: &str) -> bool {
    matches!(
        k,
        "blob_pubkey"
            | "blob_key"
            | "doc_pubkey"
            | "doc_key"
            | "contact_pubkey"
            | "contact_key"
            | "pubkey"
            | "key"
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
            if let Some(sh) = entries.get("script-hash") {
                pairs.push((fit!("script-hash"), sh.clone()));
            }
            if let Some(rid) = entries.get("root-id") {
                pairs.push((fit!("root-id"), rid.clone()));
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

#[allow(clippy::too_many_arguments)]
async fn sync_capability_with_retry_opts(
    peer_assoc: &Item,
    db_path: &Path,
    sid: String,
    pk_bytes: [u8; 32],
    script_hash_opt: Option<[u8; 32]>,
    key_bytes_opt: Option<[u8; 32]>,
    unencrypted_explicit: bool,
    skip_if_nonempty: bool,
) {
    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.clone().fit()),
        (fit!("pubkey"), pk_bytes.to_vec().fit()),
        (fit!("timeout-ms"), Item::Int(5000)),
    ];
    if let Some(sh) = script_hash_opt {
        spec_pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        spec_pairs.push((fit!("root-id"), sh.to_vec().fit()));
    }
    if let Some(k) = key_bytes_opt {
        spec_pairs.push((fit!("key"), k.to_vec().fit()));
    } else if script_hash_opt.is_some() || unencrypted_explicit {
        spec_pairs.push((fit!("encrypted"), false.fit()));
    }
    let spec = assoc::Association::derive_iter(spec_pairs).fit();
    sync_stream_spec_with_retry(peer_assoc, db_path, &sid, spec, skip_if_nonempty).await;
}

async fn sync_capability_with_retry(
    peer_assoc: &Item,
    db_path: &Path,
    sid: String,
    pk_bytes: [u8; 32],
    script_hash_opt: Option<[u8; 32]>,
    key_bytes_opt: Option<[u8; 32]>,
    skip_if_nonempty: bool,
) {
    sync_capability_with_retry_opts(
        peer_assoc,
        db_path,
        sid,
        pk_bytes,
        script_hash_opt,
        key_bytes_opt,
        false,
        skip_if_nonempty,
    )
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
        let sh_opt = entries
            .get("script-hash")
            .or_else(|| entries.get("root-id"))
            .and_then(mapper::resolve_bytes_32_field);
        if let (Some(sid), Some(pk)) = (
            entries
                .get("stream_id")
                .or_else(|| entries.get("id"))
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("pubkey")
                .and_then(mapper::resolve_bytes_32_field)
                .or(sh_opt),
        ) {
            let key_opt = entries.get("key").and_then(mapper::resolve_bytes_32_field);
            let unencrypted_explicit = entries
                .get("encrypted")
                .is_some_and(|v| !mapper::item_as_bool(v));
            sync_capability_with_retry_opts(
                peer_assoc,
                db_path,
                sid.clone(),
                pk,
                sh_opt,
                key_opt,
                unencrypted_explicit,
                false,
            )
            .await;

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
            sync_capability_with_retry(peer_assoc, db_path, blob_sid, blob_pk, None, blob_key, true)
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
        sync_capability_with_retry(peer_assoc, db_path, c_sid, c_pk, None, c_key, false).await;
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
    serialize::parse(DEFAULT_CHAT_WEAVER_SRC.trim().to_string())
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
    kcats_db::ensure_head_verifier_registered();
    let mut promoted = 0usize;
    let frontier = {
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
        let auth_mode = if cap.script_hash.is_some() {
            "script"
        } else {
            "ed25519"
        };
        let encrypted = cap.key.is_some() || cap.secret.is_some();
        if store
            .ensure_stream_with_auth(
                &cap.stream_id,
                &cap.pubkey,
                "stream",
                encrypted,
                auth_mode,
                cap.root_id.as_ref(),
            )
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
    kcats_db::ensure_head_verifier_registered();
    let (frontier, promoted) = {
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
        if let Some((ref lock_edn, ref signer_edn, ref rid)) = cap.script_auth {
            if store
                .ensure_stream_with_auth(
                    &cap.stream_id,
                    &cap.pubkey,
                    "stream",
                    true,
                    "script",
                    Some(rid),
                )
                .is_err()
            {
                return 0;
            }
            let _ = store.put_keyring(&cap.stream_id, None, Some(&cap.key), Some(&cap.secret));
            let _ = store.put_script_keyring(
                &cap.stream_id,
                Some(lock_edn.as_str()),
                Some(signer_edn.as_str()),
            );
        } else {
            if store
                .ensure_stream_with_auth(
                    &cap.stream_id,
                    &cap.pubkey,
                    "stream",
                    true,
                    "ed25519",
                    cap.root_id.as_ref(),
                )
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
        }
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

fn build_vault_device_item(
    slot: &str,
    child_hash_b64: &str,
    device_name: &str,
    hop_depth: u32,
    updated_at_ms: i64,
) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("VaultDevice")),
        (fit!("device_slot"), slot.to_string().fit()),
        (fit!("child_hash"), child_hash_b64.to_string().fit()),
        (fit!("device_name"), device_name.to_string().fit()),
        (fit!("hop_depth"), Item::Int(hop_depth as i64)),
        (fit!("updated_at_ms"), Item::Int(updated_at_ms)),
    ])
    .fit()
}

fn parse_vault_device_entry(e: &BTreeMap<String, Item>) -> Option<VaultDeviceRecord> {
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
    Some(VaultDeviceRecord {
        device_slot_hex: slot,
        child_hash_b64: ch,
        device_name,
        hop_depth,
        updated_at_ms,
    })
}

fn upsert_vault_device_record(
    map: &mut HashMap<String, VaultDeviceRecord>,
    rec: VaultDeviceRecord,
) {
    let replace = match map.get(&rec.device_slot_hex) {
        None => true,
        Some(prev) => rec.updated_at_ms >= prev.updated_at_ms,
    };
    if replace {
        map.insert(rec.device_slot_hex.clone(), rec);
    }
}

fn maybe_queue_own_vault_device_write(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    if !keys.provisioned || keys.device_slot_hex.is_empty() || keys.child_hash == [0u8; 32] {
        return;
    }
    let ch_b64 = encode_b64(&keys.child_hash);
    let hop = keys.hop_depth.max(1);
    let dev_name = guard.device_name.clone();
    let unchanged = guard.vault_devices.get(&keys.device_slot_hex).is_some_and(|r| {
        r.child_hash_b64 == ch_b64 && r.hop_depth == hop && r.device_name == dev_name
    });
    if unchanged {
        return;
    }
    let ts = now_epoch_ms();
    let rec = VaultDeviceRecord {
        device_slot_hex: keys.device_slot_hex.clone(),
        child_hash_b64: ch_b64.clone(),
        device_name: dev_name.clone(),
        hop_depth: hop,
        updated_at_ms: ts,
    };
    upsert_vault_device_record(&mut guard.vault_devices, rec);
    writes.push((
        keys.vault_cap.clone(),
        vec![build_vault_device_item(
            &keys.device_slot_hex,
            &ch_b64,
            &dev_name,
            hop,
            ts,
        )],
    ));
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
        (fit!("dh_pubkey"), c.dh_pubkey.to_vec().fit()),
        (fit!("device_slots"), slots_list.fit()),
        (fit!("last_seen_ms"), Item::Int(c.last_seen_ms)),
    ];
    if let Some(ref apk) = c.author_pubkey {
        pairs.push((fit!("author_pubkey"), apk.to_vec().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

fn build_intro_decision_item(invite_id: &str, status: &str) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("IntroDecision")),
        (fit!("id"), format!("intro_dec_{invite_id}").fit()),
        (fit!("name"), invite_id.to_string().fit()),
        (fit!("invite_id"), invite_id.to_string().fit()),
        (fit!("status"), status.to_string().fit()),
    ])
    .fit()
}

fn build_trusted_identity_node_item(address: &str, display_name: &str) -> Item {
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

fn build_same_actor_edge_item(
    source_address: &str,
    target_address: &str,
    verified_at_ms: i64,
    peer_address: &str,
) -> Item {
    assoc::Association::derive_iter([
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
    ])
    .fit()
}

fn build_introduced_edge_item(
    introducer_address: &str,
    subject_address: &str,
    method: &str,
    can_introduce: bool,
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
        (fit!("can_introduce"), can_introduce.fit()),
        (fit!("local_name"), local_name.to_string().fit()),
        (fit!("introduced_at"), Item::Int(introduced_at_ms)),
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
    citation_prefix: Option<&str>,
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
    if let Some(cp) = citation_prefix {
        pairs.push((fit!("citation-prefix"), cp.to_string().fit()));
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
        w.citation_prefix.as_deref(),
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
    if w.kind == WeaveKind::Workspace {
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

enum IntroGateOutcome {
    NotIntro,
    OwnSentIntro { invite_id: String },
    DropSilently,
    Accept {
        view: PendingIntroView,
        subject_dh: [u8; 32],
        subject_slots: Vec<String>,
    },
}

/// Cryptographically verifies an incoming `IntroductionInvite` inside a `Message`:
/// 1. Stream owner (`cap.root_id` / `identities.asserter`) MUST equal `introducer_address`.
/// 2. `introducer_address` MUST NOT be revoked (`is_identity_revoked`).
/// 3. `(self_root)-[:introduced*1..6]->(introducer_address)` across `contacts_sids` MUST have
///    `in_trust_path == true` AND `can_introduce == true`!
/// Anything failing these checks returns `DropSilently` (zero UI, zero notifications, zero DB mutation).
fn evaluate_incoming_intro_invite(
    db_path: &Path,
    self_root: &str,
    contacts_sids: &[String],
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
    let introducer_name = inv_entries
        .get("introducer_name")
        .and_then(item_as_str)
        .unwrap_or_else(|| "Contact".to_string());
    let subject_address = inv_entries
        .get("subject_address")
        .and_then(item_as_str)
        .unwrap_or_default();
    let subject_display_name = inv_entries
        .get("subject_display_name")
        .and_then(item_as_str)
        .unwrap_or_else(|| "Subverse User".to_string());
    let Some(subject_dh) = inv_entries
        .get("subject_dh_pubkey")
        .and_then(extract_bytes_32)
    else {
        return IntroGateOutcome::DropSilently;
    };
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
    if decode_digest_32(&subject_address).is_err() {
        return IntroGateOutcome::DropSilently;
    }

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

    IntroGateOutcome::Accept {
        view: PendingIntroView {
            invite_id,
            introducer_address,
            introducer_name,
            subject_address,
            subject_display_name,
            sent_at_ms,
            status: "pending".to_string(),
        },
        subject_dh,
        subject_slots,
    }
}

enum IdentityLinkOutcome {
    NotLink,
    DropSilently,
    Accept {
        current_address: String,
        linked_address: String,
        verified_at_ms: i64,
    },
}

fn evaluate_incoming_identity_link(
    db_path: &Path,
    self_root: &str,
    self_dh_sk: &[u8; 32],
    contacts: &HashMap<String, PeerContactInfo>,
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
    let is_link = link_entries
        .get("type")
        .and_then(item_as_str)
        .map(|t| t.eq_ignore_ascii_case("identitylinkproof"))
        .unwrap_or(false);
    if !is_link {
        return IdentityLinkOutcome::NotLink;
    }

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
    if current_address.is_empty()
        || linked_address.is_empty()
        || current_address == linked_address
        || peer_address != self_root
    {
        return IdentityLinkOutcome::DropSilently;
    }

    let Ok(cur_bytes) = decode_digest_32(&current_address) else {
        return IdentityLinkOutcome::DropSilently;
    };
    let Ok(linked_bytes) = decode_digest_32(&linked_address) else {
        return IdentityLinkOutcome::DropSilently;
    };

    let stream_owner_addr = cap.root_id.map(|r| encode_b64(&r)).or_else(|| {
        kcats_db::open_shared_store(db_path)
            .ok()
            .and_then(|s| s.lock().ok().and_then(|g| g.stream_info(&cap.stream_id).ok()))
            .and_then(|info| info.root_id.map(|r| encode_b64(&r)))
    });
    if stream_owner_addr.as_deref() != Some(current_address.as_str()) {
        return IdentityLinkOutcome::DropSilently;
    }

    if current_address == self_root {
        // Our own outbound link message in our own sent stream: allow displaying it cleanly without self-verification loop.
        return IdentityLinkOutcome::NotLink;
    }

    let Some(linked_dh_pk) = contacts.get(&linked_address).map(|c| c.dh_pubkey).or_else(|| {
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
        decode_digest_32(pk_b64).ok()
    }) else {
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

    if !intro::verify_dh_link_proof(
        self_dh_sk,
        &linked_dh_pk,
        &current_address,
        &linked_address,
        self_root,
        &proof,
    ) {
        return IdentityLinkOutcome::DropSilently;
    }

    IdentityLinkOutcome::Accept {
        current_address,
        linked_address,
        verified_at_ms: sent_at_ms,
    }
}

fn has_same_actor_edge_in_store(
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

struct HydrateIntroContext<'a> {
    self_root: &'a str,
    self_dh_sk: &'a [u8; 32],
    contacts_sids: Vec<String>,
    contacts: &'a HashMap<String, PeerContactInfo>,
    pending_intros: &'a mut BTreeMap<String, PendingIntroView>,
    pending_intro_dh: &'a mut HashMap<String, [u8; 32]>,
    pending_intro_slots: &'a mut HashMap<String, Vec<String>>,
    intro_statuses: &'a mut HashMap<String, String>,
    pending_links: Vec<(String, String, i64)>,
}

/// Synchronously registers every input cap in `GraphStore` and hydrates all contiguous sealed messages `[0..frontier)`.
/// Returns `(cap, frontier)` pairs for any input stream not yet watched.
fn hydrate_weave_inputs_sync(
    db_path: &Path,
    w: &mut WeaveInstance,
    mut intro_ctx: Option<&mut HydrateIntroContext<'_>>,
) -> Vec<(StreamReadCap, u64)> {
    if w.kind == WeaveKind::Custom || w.kind == WeaveKind::Workspace {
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
                if let Some(ref mut ctx) = intro_ctx {
                    match evaluate_incoming_intro_invite(
                        db_path,
                        ctx.self_root,
                        &ctx.contacts_sids,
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
                        IntroGateOutcome::Accept {
                            mut view,
                            subject_dh,
                            subject_slots,
                        } => {
                            let existing_status =
                                ctx.intro_statuses.get(&view.invite_id).cloned();
                            if existing_status.as_deref() == Some("ignored") {
                                w.seen_msg_ids.insert(msg_id);
                                continue;
                            }
                            if let Some(st) = existing_status {
                                view.status = st;
                            } else {
                                ctx.intro_statuses
                                    .insert(view.invite_id.clone(), "pending".to_string());
                                ctx.pending_intro_dh
                                    .insert(view.invite_id.clone(), subject_dh);
                                if !subject_slots.is_empty() {
                                    ctx.pending_intro_slots
                                        .insert(view.invite_id.clone(), subject_slots);
                                }
                                ctx.pending_intros.insert(view.invite_id.clone(), view);
                            }
                        }
                    }
                    match evaluate_incoming_identity_link(
                        db_path,
                        ctx.self_root,
                        ctx.self_dh_sk,
                        ctx.contacts,
                        &cap,
                        &msg_item,
                        sent_at,
                    ) {
                        IdentityLinkOutcome::NotLink => {}
                        IdentityLinkOutcome::DropSilently => {
                            w.seen_msg_ids.insert(msg_id);
                            continue;
                        }
                        IdentityLinkOutcome::Accept {
                            current_address,
                            linked_address,
                            verified_at_ms,
                        } => {
                            ctx.pending_links
                                .push((current_address, linked_address, verified_at_ms));
                        }
                    }
                }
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

fn ensure_workspace_weave(guard: &mut SessionInner) {
    if guard.weaves.contains_key("workspace") {
        return;
    }
    let base_ts = now_epoch_ms();
    let mut workspace = WeaveInstance {
        summary: WeaveSummary {
            weave_id: "workspace".to_string(),
            title: "Personal Workspace".to_string(),
            avatar_glyph: "🗂️".to_string(),
            has_local_input: false,
            is_anonymous: false,
            provenance: "Private kcats REPL over local subverse.db (schemas loaded)".to_string(),
            preview: "Try: schemas, vault, photos, contacts, identity, peers".to_string(),
            source_count: 1,
            output_count: 0,
            is_running: false,
            category: WeaveCategory::Workspace,
            notify_predicate: "[silent]".to_string(),
            notify_inherited: false,
            is_muted: true,
            last_notify_error: None,
        },
        kind: WeaveKind::Workspace,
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
            item: "REPL over subverse.db (schemas loaded). Try `schemas`, `vault`, `photos`, `contacts`, `identity`, `peers`, or introduce contacts via QR!"
                .to_string()
                .fit(),
        }],
        local_input_pipe: None,
        local_input_rx: None,
        task_handle: None,
        citation_prefix: None,
    };
    sync_weave_notify_summary(&mut workspace, &guard.category_defaults);
    guard.weaves.insert("workspace".to_string(), workspace);
    guard.weave_order.insert(0, "workspace".to_string());
}

const DRAWER_STATE_KEY: &str = "drawer_bundle_v1";

#[derive(Clone, Copy, PartialEq, Eq)]
enum InitMode {
    InteractiveWithWorkspace,
    InteractiveIde,
    HeadlessClean,
}

fn save_drawer_state(host: &Arc<dyn PlatformHost>, drawer: &seed::PersistedDrawerStateV1) -> Result<(), String> {
    let bytes = serde_json::to_vec(drawer)
        .map_err(|e| format!("failed serializing drawer state: {e}"))?;
    if !host.secure_set(DRAWER_STATE_KEY.to_string(), bytes) {
        return Err("PlatformHost::secure_set rejected drawer_bundle_v1".to_string());
    }
    Ok(())
}

fn load_or_migrate_drawer_state(
    host: &Arc<dyn PlatformHost>,
) -> Option<(seed::PersistedDrawerStateV1, bool)> {
    if let Some(raw) = host.secure_get(DRAWER_STATE_KEY.to_string()) {
        if let Ok(drawer) = serde_json::from_slice::<seed::PersistedDrawerStateV1>(&raw) {
            if !drawer.root_address.is_empty() && !drawer.deleg_bundle_edn.is_empty() {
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

fn headless_provision_drawer(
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

fn compute_initials_and_handle(display_name: &str) -> (String, String) {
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

fn resolve_avatar_bytes_from_store(db_path: &Path, avatar_sid: &str) -> Option<Vec<u8>> {
    if avatar_sid.trim().is_empty() {
        return None;
    }
    let mut m = BTreeMap::new();
    m.insert("blob_stream_id".to_string(), avatar_sid.to_string().fit());
    mapper::resolve_blob_bytes(db_path, &m)
}

fn parse_subverse_identity_timestamp(entries: &BTreeMap<String, Item>) -> i64 {
    entries
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0)
}

fn open_and_hydrate_root_identity(
    peer_assoc: &Item,
    db_path: &Path,
    keys: &mut NodeKeys,
    clean_dev_name: &str,
    publish_default_if_empty: bool,
) -> (PublicIdentity, u64) {
    let mut display_name = if publish_default_if_empty {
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
            let (existing_items, frontier) =
                read_stream_with_frontier(db_path, &keys.root_address);
            root_frontier = frontier;
            let tree_size = stream_tree_size_in_store(db_path, &keys.root_address);

            if tree_size > 0 {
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
                                if let Some(b) = e.get("bio").and_then(item_as_str) {
                                    bio = b;
                                }
                                if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                                    if let Some(bytes) =
                                        resolve_avatar_bytes_from_store(db_path, &av_sid)
                                    {
                                        avatar_bytes = Some(bytes);
                                    }
                                }
                            }
                        }
                    }
                }
            } else if publish_default_if_empty && keys.was_fresh_seed {
                let ident_item: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("SubverseIdentity")),
                    (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
                    (fit!("name"), display_name.clone().fit()),
                    (fit!("display_name"), display_name.clone().fit()),
                    (fit!("address"), keys.root_address.clone().fit()),
                    (fit!("status"), fit!("active")),
                    (fit!("updated_at_ms"), Item::Int(0)),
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
                    kcats_p2p::root_assign(Item::StreamIn(root_stream), dh_pub_item)
                        .into_future(),
                );
                root_frontier = read_stream_with_frontier(db_path, &keys.root_address).1;
            }
        }
    }

    // Hydrate newer mutable profiles from known per-device public profile streams (LWW by updated_at_ms)
    for slot in &keys.known_device_slots {
        let prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, slot);
        let (prof_items, _) = read_stream_with_frontier(db_path, &prof_sid);
        for item in &prof_items {
            if let Some(e) = extract_assoc_entries(item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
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
                        if let Some(b) = e.get("bio").and_then(item_as_str) {
                            bio = b;
                        }
                        if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                            if let Some(bytes) = resolve_avatar_bytes_from_store(db_path, &av_sid) {
                                avatar_bytes = Some(bytes);
                            }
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
    let (initials, handle) = compute_initials_and_handle(&effective_name);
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

fn build_stream_nodes_constraints(stream_id: &str, from_seq: u64) -> Result<Item, String> {
    let sid_escaped = serde_json::to_string(stream_id)
        .unwrap_or_else(|_| format!("\"{}\"", stream_id.replace('"', "")));
    let src = if from_seq > 0 {
        format!("[[n? [[_stream_id {sid_escaped}] [_seq [{from_seq} >=]]]]]")
    } else {
        format!("[[n? [[_stream_id {sid_escaped}]]]]")
    };
    let mut list = serialize::parse(src)
        .map_err(|e| format!("parse stream constraints failed: {e:?}"))?;
    list.pop_front()
        .ok_or_else(|| "empty stream constraints".to_string())
}

fn watch_stream_nodes_at(
    db_path: &Path,
    stream_id: &str,
    from_seq: u64,
    unwrap_single: bool,
) -> Result<Arc<kcats_db::GraphWatchOut>, String> {
    let constraints = build_stream_nodes_constraints(stream_id, from_seq)?;
    let ret_src = if unwrap_single {
        "[n?]"
    } else {
        "[[item n?] [seq n?._seq]]"
    };
    let mut ret_list = serialize::parse(ret_src.to_string())
        .map_err(|e| format!("parse stream returns failed: {e:?}"))?;
    let returns = ret_list
        .pop_front()
        .ok_or_else(|| "empty stream returns".to_string())?;
    kcats_db::graph_watch_at(db_path, constraints, returns, unwrap_single)
        .map_err(|e| format!("graph_watch_at({stream_id}) failed: {e:?}"))
}

async fn follow_and_watch_stream_nodes(
    db_path: &Path,
    peer_assoc: Item,
    spec: Item,
    stream_id: &str,
    from_seq: u64,
) -> Result<Arc<kcats_db::GraphWatchOut>, String> {
    kcats_p2p::stream_follow(peer_assoc, spec)
        .into_future()
        .await
        .map_err(|e| format!("stream_follow({stream_id}) failed: {e:?}"))?;
    watch_stream_nodes_at(db_path, stream_id, from_seq, true)
}

fn launch_custom_weave_instance(
    db_path: &Path,
    peer_assoc: &Item,
    weave_dict: &Dictionary,
    handoff_labels: &mut HashMap<usize, String>,
    spec_item: &Item,
) -> Result<(WeaveInstance, flume::Receiver<Item>), String> {
    block_on_tokio(launch_custom_weave_instance_async(
        db_path,
        peer_assoc,
        weave_dict,
        handoff_labels,
        spec_item,
    ))
}

async fn launch_custom_weave_instance_async(
    db_path: &Path,
    peer_assoc: &Item,
    weave_dict: &Dictionary,
    handoff_labels: &mut HashMap<usize, String>,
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
    let citation_prefix = spec
        .get("citation-prefix")
        .or_else(|| spec.get("citation_prefix"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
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
    let resolved_prog = raw_prog.clone();

    let mut resolved_inputs: Vec<Item> = Vec::new();
    let mut input_caps: Vec<StreamReadCap> = Vec::new();
    for inp in extract_spec_list(spec.get("inputs")) {
        match inp {
            Item::Handoff(_)
            | Item::Watch(_)
            | Item::Time
            | Item::Timer(_)
            | Item::GraphWatch(_) => {
                resolved_inputs.push(inp);
            }
            Item::StreamIn(ref s_in) => {
                if let Some(cap) = extract_read_cap_from_pipe(db_path, &inp, &s_in.stream_id) {
                    input_caps.push(cap);
                }
                let watched = follow_and_watch_stream_nodes(
                    db_path,
                    peer_assoc.clone(),
                    s_in.stream_id.clone().fit(),
                    &s_in.stream_id,
                    0,
                )
                .await
                .map_err(|e| format!("new-weave input follow/watch failed: {e}"))?;
                resolved_inputs.push(Item::GraphWatch(watched));
            }
            other => {
                if let Some(cap) = StreamReadCap::from_item(&other) {
                    let sid = cap.stream_id.clone();
                    let _ = register_read_cap_in_store(db_path, &cap);
                    let watch_spec = cap.to_watch_spec(0, true);
                    input_caps.push(cap);
                    let watched = follow_and_watch_stream_nodes(
                        db_path,
                        peer_assoc.clone(),
                        watch_spec,
                        &sid,
                        0,
                    )
                    .await
                    .map_err(|e| format!("new-weave input follow/watch failed: {e}"))?;
                    resolved_inputs.push(Item::GraphWatch(watched));
                } else {
                    let norm = normalize_pairlist_spec(other);
                    if let Some(cap) = resolve_read_cap_from_spec(db_path, &norm) {
                        input_caps.push(cap);
                    }
                    kcats_p2p::stream_follow(peer_assoc.clone(), norm.clone())
                        .into_future()
                        .await
                        .map_err(|e| format!("new-weave input stream-follow failed: {e:?}"))?;
                    let constraints =
                        kcats::types::container::pipe::structural_query::stream_clauses(norm)
                            .map_err(|e| format!("new-weave input stream-clauses failed: {e:?}"))?;
                    let returns = serialize::parse("[n?]".to_string())
                        .ok()
                        .and_then(|mut l| l.pop_front())
                        .ok_or_else(|| "failed parsing [n?]".to_string())?;
                    let watched = kcats_db::graph_watch_at(db_path, constraints, returns, true)
                        .map_err(|e| format!("new-weave input graph-watch failed: {e:?}"))?;
                    resolved_inputs.push(Item::GraphWatch(watched));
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
                let opened = kcats_p2p::stream_open(peer_assoc.clone(), open_opts)
                    .into_future()
                    .await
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
        dictionary: weave_dict.clone(),
    };
    launch_env.stack.push_front(ctx_assoc);
    launch_env.stack.push_front(resolved_prog);
    let _ = serialize::parse_input(&mut launch_env, "future".to_string());
    launch_env =
        kcats_db::with_scoped_db_path(db_path.to_path_buf(), axiom::eval(launch_env)).await;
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
        citation_prefix,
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
    let sh = if info.auth_mode == "script" {
        Some(info.pubkey)
    } else {
        None
    };
    let root_id = info.root_id.or(sh);
    Some(StreamReadCap {
        stream_id: info.stream_id,
        pubkey: info.pubkey,
        script_hash: sh,
        root_id,
        key: kr.stream_key,
        secret: kr.stream_secret,
    })
}

fn extract_write_cap_from_store(db_path: &Path, stream_id: &str) -> Option<StreamWriteCap> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    let info = store.stream_info(stream_id).ok()?;
    let kr = store.get_keyring(stream_id).ok().flatten()?;
    let root_id = info.root_id;
    if info.auth_mode == "script" {
        let lock_edn = kr.auth_script?;
        let signer_edn = kr.signer_prog?;
        let rid = root_id.unwrap_or(info.pubkey);
        Some(StreamWriteCap {
            stream_id: info.stream_id,
            pubkey: info.pubkey,
            key: kr.stream_key?,
            secret: kr.stream_secret?,
            signing_secret: [0u8; 32],
            root_id: Some(rid),
            script_auth: Some((lock_edn, signer_edn, rid)),
        })
    } else {
        Some(StreamWriteCap {
            stream_id: info.stream_id,
            pubkey: info.pubkey,
            key: kr.stream_key?,
            secret: kr.stream_secret?,
            signing_secret: kr.signing_secret?,
            root_id,
            script_auth: None,
        })
    }
}

/// Applies a single `[type Weave]` item into `guard.weaves`, returns `(weave_id, new_input_watchers, new_display_pump_opt, verified_links)`.
/// Enforces the single-writer anti-fork invariant: NEVER adopts a sibling device's `outputs` as local
/// writable outputs; converts incoming outputs into read-only `input_caps` and computes THIS device's own
/// `device_slot_hex`-scoped `output_cap`.
#[allow(clippy::type_complexity)]
fn apply_persisted_weave_item(
    db_path: &Path,
    keys: &NodeKeys,
    from_sibling: bool,
    guard: &mut SessionInner,
    spec_item: &Item,
) -> Option<(
    String,
    Vec<(String, StreamReadCap, u64)>,
    Option<(String, flume::Receiver<Item>)>,
    Vec<(String, String, i64)>,
)> {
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
        return Some((wid, Vec::new(), None, Vec::new()));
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
            WeaveKind::Workspace => "🗂️".to_string(),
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
        if from_sibling {
            // Never launch or take over writing to a sibling's custom weave outputs.
            return None;
        }
        let incoming_prog_src = entries.get("program").map(|p| p.emit());
        if guard.weaves.get(&wid).is_some_and(|ex| {
            ex.kind == WeaveKind::Custom && ex.program_source == incoming_prog_src
        }) {
            return Some((wid, Vec::new(), None, Vec::new()));
        }
        let weave_dict = guard.weave_dict.clone();
        let peer_assoc = guard.peer_assoc.clone();
        let mut new_labels: HashMap<usize, String> = HashMap::new();
        let res = launch_custom_weave_instance(
            db_path,
            &peer_assoc,
            &weave_dict,
            &mut new_labels,
            spec_item,
        );
        if let Ok((mut inst, display_rx)) = res {
            guard.handoff_labels.extend(new_labels);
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
            return Some((wid.clone(), Vec::new(), Some((wid, display_rx)), Vec::new()));
        }
        return None;
    }

    let mut input_caps: Vec<StreamReadCap> = extract_spec_list(entries.get("inputs"))
        .iter()
        .filter_map(StreamReadCap::from_item)
        .collect();
    // Anti-fork: convert every incoming `outputs` cap into a read-only input cap so sibling devices are watched cleanly.
    for raw_out in extract_spec_list(entries.get("outputs")) {
        if let Some(rcap) = StreamReadCap::from_item(&raw_out) {
            if !input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                input_caps.push(rcap);
            }
        }
    }
    let output_caps: Vec<StreamWriteCap> = match kind {
        WeaveKind::Peer => {
            if let (Some(ref pr), Some(ref pdh)) = (&peer_root, &peer_dh_pub) {
                for slot in &keys.known_device_slots {
                    let sread = keys.derive_my_dm_read_cap_for_slot(pr, pdh, slot);
                    if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
                        input_caps.push(sread);
                    }
                }
                let my_out = keys.derive_my_dm_out_cap(pr, pdh);
                let my_read = my_out.to_read_cap();
                if !input_caps.iter().any(|c| c.stream_id == my_read.stream_id) {
                    input_caps.push(my_read);
                }
                vec![my_out]
            } else {
                Vec::new()
            }
        }
        WeaveKind::Group => {
            let rkey = room_id.as_deref().unwrap_or(&wid);
            for slot in &keys.known_device_slots {
                let sread = keys.derive_group_read_cap_for_slot(rkey, slot);
                if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
                    input_caps.push(sread);
                }
            }
            let my_out = keys.derive_group_room_cap(rkey);
            let my_read = my_out.to_read_cap();
            if !input_caps.iter().any(|c| c.stream_id == my_read.stream_id) {
                input_caps.push(my_read);
            }
            vec![my_out]
        }
        _ => {
            if from_sibling {
                Vec::new()
            } else {
                extract_spec_list(entries.get("outputs"))
                    .iter()
                    .filter_map(StreamWriteCap::from_item)
                    .collect()
            }
        }
    };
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
    let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);

    if guard.weaves.contains_key(&wid) {
        let SessionInner {
            ref mut weaves,
            ref mut pending_intros,
            ref mut pending_intro_dh,
            ref mut pending_intro_slots,
            ref mut intro_statuses,
            ref contacts,
            ..
        } = *guard;
        let existing = weaves.get_mut(&wid).unwrap();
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
        if !from_sibling {
            for ocap in output_caps {
                if !existing.output_caps.iter().any(|c| c.stream_id == ocap.stream_id) {
                    existing.output_caps.push(ocap);
                }
            }
        } else if existing.output_caps.is_empty() && !output_caps.is_empty() {
            existing.output_caps = output_caps;
        }
        sync_weave_notify_summary(existing, &cat_defaults_copy);
        let mut ictx = HydrateIntroContext {
            self_root: &keys.root_address,
            self_dh_sk: &keys.dh_secret,
            contacts_sids,
            contacts,
            pending_intros,
            pending_intro_dh,
            pending_intro_slots,
            intro_statuses,
            pending_links: Vec::new(),
        };
        let watchers: Vec<(String, StreamReadCap, u64)> =
            hydrate_weave_inputs_sync(db_path, existing, Some(&mut ictx))
                .into_iter()
                .map(|(c, f)| (wid.clone(), c, f))
                .collect();
        return Some((wid, watchers, None, ictx.pending_links));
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
        citation_prefix: None,
    };
    sync_weave_notify_summary(&mut inst, &cat_defaults_copy);
    let (watchers, links): (Vec<(String, StreamReadCap, u64)>, Vec<(String, String, i64)>) = {
        let mut ictx = HydrateIntroContext {
            self_root: &keys.root_address,
            self_dh_sk: &keys.dh_secret,
            contacts_sids,
            contacts: &guard.contacts,
            pending_intros: &mut guard.pending_intros,
            pending_intro_dh: &mut guard.pending_intro_dh,
            pending_intro_slots: &mut guard.pending_intro_slots,
            intro_statuses: &mut guard.intro_statuses,
            pending_links: Vec::new(),
        };
        let w = hydrate_weave_inputs_sync(db_path, &mut inst, Some(&mut ictx))
            .into_iter()
            .map(|(c, f)| (wid.clone(), c, f))
            .collect();
        (w, ictx.pending_links)
    };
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
    Some((wid, watchers, None, links))
}

impl SubverseNode {
    fn init_internal(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
        mode: InitMode,
    ) -> Arc<Self> {
        let use_default_relay =
            !cfg!(test) && std::env::var_os("SUBVERSE_NO_DEFAULT_RELAY").is_none();
        Self::init_internal_with_opts(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            mode,
            Vec::new(),
            Vec::new(),
            None,
            use_default_relay,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn init_internal_with_opts(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
        mode: InitMode,
        listen_addrs: Vec<String>,
        initial_relays: Vec<String>,
        mdns_override: Option<bool>,
        use_default_relay: bool,
    ) -> Arc<Self> {
        let include_workspace_weave = mode == InitMode::InteractiveWithWorkspace;
        let auto_provision = mode == InitMode::HeadlessClean;

        let db_path_buf = PathBuf::from(&db_path);
        if let Some(parent) = db_path_buf.parent() {
            let _ = std::fs::create_dir_all(parent);
        }

        let init_net = to_net_snapshot(&host.network_state());
        let init_pow = to_power_snapshot(&host.power_state());
        let state_hub = Arc::new(PlatformStateHub::new(init_net, init_pow));

        let cache = Cache::new(PathBuf::from(cache_path)).expect("valid kcats stdlib cache path");
        let _ = PlatformConfig::init_with_hub(db_path_buf.clone(), cache, state_hub.clone());
        kcats_db::ensure_head_verifier_registered();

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
        let mdns_enabled = mdns_override
            .unwrap_or_else(|| !cfg!(test) && std::env::var_os("SUBVERSE_NO_MDNS").is_none());
        let mut peer_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("db"), db_path.clone().fit()),
            (fit!("mdns"), mdns_enabled.fit()),
        ];
        if !listen_addrs.is_empty() {
            let l_items: List = listen_addrs.into_iter().map(|s| s.fit()).collect();
            peer_pairs.push((fit!("listen"), l_items.fit()));
        }
        let peer_cfg = assoc::Association::derive_iter(peer_pairs).fit();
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

        // 3. Load Drawer-Split keystore state (or auto-provision in headless mode; stay Unprovisioned in interactive mode!)
        let drawer_opt = match load_or_migrate_drawer_state(&host) {
            Some(pair) => Some(pair),
            None if auto_provision => headless_provision_drawer(&host, &clean_dev_name)
                .ok()
                .map(|d| (d, true)),
            None => None,
        };

        let (keys, public_identity, root_frontier, onboarding_stage) =
            if let Some((drawer, was_fresh)) = drawer_opt {
                let mut k = NodeKeys::from_drawer(&drawer, was_fresh);
                let (pub_id, rf) = open_and_hydrate_root_identity(
                    &peer_assoc,
                    &db_path_buf,
                    &mut k,
                    &clean_dev_name,
                    auto_provision || drawer.profile_completed,
                );
                let stage = if drawer.profile_completed || auto_provision {
                    OnboardingInternalStage::Ready
                } else {
                    OnboardingInternalStage::AwaitingProfile {
                        root_address: k.root_address.clone(),
                    }
                };
                (k, pub_id, rf, stage)
            } else {
                let k = NodeKeys::unprovisioned_placeholder();
                let (initials, handle) = compute_initials_and_handle(&clean_dev_name);
                let pub_id = PublicIdentity {
                    address: String::new(),
                    display_name: clean_dev_name.clone(),
                    handle,
                    initials,
                    bio: String::new(),
                    avatar_bytes: None,
                };
                (k, pub_id, 0, OnboardingInternalStage::Unprovisioned)
            };

        // 4. Private Vault Stream + 4 Role Substreams (`weaves`, `contacts`, `media`, `settings`) when provisioned
        let mut vault_frontier = 0u64;
        let mut settings_frontier = 0u64;
        let mut contacts_frontier = 0u64;
        let mut weaves_frontier = 0u64;
        let mut role_caps: HashMap<String, StreamWriteCap> = HashMap::new();
        let mut recorded_vault_roles = HashSet::new();
        let mut vault_devices: HashMap<String, VaultDeviceRecord> = HashMap::new();
        let mut shipping_address = String::new();
        let mut saved_relays: Vec<String> = Vec::new();
        let mut contacts: HashMap<String, PeerContactInfo> = HashMap::new();
        let mut intro_statuses: HashMap<String, String> = HashMap::new();
        let mut media_index_pipe: Option<Item> = None;
        let mut weave_items_raw: Vec<Item> = Vec::new();

        if keys.provisioned {
            vault_frontier = register_write_cap_in_store(&db_path_buf, &keys.vault_cap);
            for role in DEFAULT_ROLES {
                let cap = keys.derive_role_cap(role);
                let _ = register_write_cap_in_store(&db_path_buf, &cap);
                role_caps.insert(role.to_string(), cap);
            }

            let (vault_items, _) =
                read_stream_with_frontier(&db_path_buf, &keys.vault_cap.stream_id);
            for item in &vault_items {
                if let Some(entries) = extract_assoc_entries(item) {
                    match entries.get("type").and_then(item_as_str).as_deref() {
                        Some("VaultStream") => {
                            if let Some(role) = entries.get("role").and_then(item_as_str) {
                                let expected_sid = keys.derive_role_cap(&role).stream_id;
                                let item_sid = entries
                                    .get("stream_id")
                                    .and_then(item_as_str)
                                    .unwrap_or_default();
                                if item_sid == expected_sid {
                                    recorded_vault_roles.insert(role);
                                } else if let Some(cap) = StreamWriteCap::from_item(item) {
                                    let _ = register_write_cap_in_store(&db_path_buf, &cap);
                                    role_caps.insert(role.clone(), cap);
                                    recorded_vault_roles.insert(role);
                                }
                            }
                        }
                        Some("VaultDevice") => {
                            if let Some(rec) = parse_vault_device_entry(&entries) {
                                upsert_vault_device_record(&mut vault_devices, rec);
                            }
                        }
                        _ => {}
                    }
                }
            }

            let settings_sid = role_caps["settings"].stream_id.clone();
            let (settings_items, sf) = read_stream_with_frontier(&db_path_buf, &settings_sid);
            settings_frontier = sf;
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

            let contacts_sid = role_caps["contacts"].stream_id.clone();
            let (contact_items, cf) = read_stream_with_frontier(&db_path_buf, &contacts_sid);
            contacts_frontier = cf;
            for item in &contact_items {
                if let Some(e) = extract_assoc_entries(item) {
                    match e.get("type").and_then(item_as_str).as_deref() {
                        Some("PeerContact") => {
                            if let (Some(root_addr), Some(dev), Some(dh_pk)) = (
                                e.get("root_address").and_then(item_as_str),
                                e.get("device_name").and_then(item_as_str),
                                e.get("dh_pubkey").and_then(extract_bytes_32),
                            ) {
                                let auth_pk = e.get("author_pubkey").and_then(extract_bytes_32);
                                let last_seen = e
                                    .get("last_seen_ms")
                                    .and_then(mapper::item_as_i64)
                                    .unwrap_or(0);
                                let mut slots: Vec<String> = match e.get("device_slots") {
                                    Some(Item::List(l)) => l
                                        .iter()
                                        .filter_map(item_as_str)
                                        .filter(|s| !s.is_empty())
                                        .collect(),
                                    _ => Vec::new(),
                                };
                                if let Some(prev) = contacts.get(&root_addr) {
                                    for ps in &prev.known_device_slots {
                                        if !slots.contains(ps) {
                                            slots.push(ps.clone());
                                        }
                                    }
                                }
                                contacts.insert(
                                    root_addr.clone(),
                                    PeerContactInfo {
                                        root_address: root_addr,
                                        device_name: dev,
                                        dh_pubkey: dh_pk,
                                        author_pubkey: auth_pk,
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

            media_index_pipe = block_on_tokio(
                kcats_p2p::stream_open(peer_assoc.clone(), role_caps["media"].to_open_opts())
                    .into_future(),
            )
            .ok();

            let weaves_sid = role_caps["weaves"].stream_id.clone();
            let (wi, wf) = read_stream_with_frontier(&db_path_buf, &weaves_sid);
            weave_items_raw = wi;
            weaves_frontier = wf;
        }

        for r in initial_relays {
            let clean = r.trim().to_string();
            if !clean.is_empty() && !saved_relays.contains(&clean) {
                saved_relays.push(clean);
            }
        }

        // Install Subverse kcats words + Notification Policy & Weave Sandbox Dictionaries
        let (env, subverse_module_ns, extra_module_ns) = install_subverse_module(
            Environment::default(),
            &peer_assoc,
            &keys,
            &role_caps,
            None,
            &[],
            &[],
        );
        let notify_dict = build_notify_dictionary(&env, &extra_module_ns);
        let weave_dict = build_weave_dictionary(&env, &extra_module_ns);
        let (category_defaults, persisted_weave_policies) = load_notify_prefs(&host);

        let mut inner = SessionInner {
            env,
            notify_dict,
            weave_dict,
            peer_assoc: peer_assoc.clone(),
            peer_id,
            device_name: clean_dev_name,
            onboarding: onboarding_stage,
            entropy_collector: seed::EntropyCollector::new(),
            qr_session: ActiveQrSession::default(),
            pair_session: ActivePairSession::default(),
            pending_intros: BTreeMap::new(),
            pending_intro_dh: HashMap::new(),
            pending_intro_slots: HashMap::new(),
            intro_statuses,
            watched_public_profiles: HashMap::new(),
            public_identity,
            role_caps,
            recorded_vault_roles,
            vault_devices,
            attached_sibling_slots: HashSet::new(),
            announced_dm_weaves: HashSet::new(),
            watched_system_streams: HashMap::new(),
            media_index_pipe,
            contacts,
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
            citation_misses: HashSet::new(),
            next_handle_seq: 1,
            next_msg_seq: 100,
            category_defaults,
            persisted_weave_policies,
            active_foreground_weave: None,
            total_notifications_emitted: 0,
            subverse_module_ns,
            extra_module_ns,
            extra_modules: Vec::new(),
            mru_words: Vec::new(),
            self_ref: None,
        };

        let mut pending_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
        let mut pending_display_pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
        let mut pending_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
        let mut pending_links: Vec<(String, String, i64)> = Vec::new();

        for w_item in &weave_items_raw {
            if let Some((_wid, watchers, pump_opt, links)) =
                apply_persisted_weave_item(&db_path_buf, &keys, false, &mut inner, w_item)
            {
                pending_watchers.extend(watchers);
                if let Some(p) = pump_opt {
                    pending_display_pumps.push(p);
                }
                pending_links.extend(links);
            }
        }
        let is_provisioned = keys.provisioned;
        let sibling_slots_init: Vec<String> = keys
            .known_device_slots
            .iter()
            .filter(|s| s.as_str() != keys.device_slot_hex.as_str())
            .cloned()
            .collect();
        if is_provisioned {
            for slot in &sibling_slots_init {
                let _ = hydrate_sibling_role_streams_sync(
                    &db_path_buf,
                    &keys,
                    slot,
                    &mut inner,
                    &mut pending_watchers,
                    &mut pending_display_pumps,
                    &mut pending_links,
                );
            }
        }
        if keys.provisioned && !pending_links.is_empty() {
            queue_verified_links_locked(&db_path_buf, &keys, &mut inner, pending_links, &mut pending_writes);
        }
        if keys.provisioned && (keys.was_fresh_seed || vault_frontier > 0) {
            maybe_queue_own_vault_device_write(&keys, &mut inner, &mut pending_writes);
        }

        if include_workspace_weave {
            ensure_workspace_weave(&mut inner);
        }

        let initial_contact_roots: Vec<String> = inner.contacts.keys().cloned().collect();
        let (mesh_wake_tx, _mesh_wake_rx) = tokio::sync::watch::channel(0u64);
        let node = Arc::new(Self {
            db_path: db_path_buf,
            host,
            state_hub,
            keys: std::sync::RwLock::new(keys),
            app_foreground: std::sync::atomic::AtomicBool::new(!cfg!(target_os = "android")),
            last_multicast_lock: std::sync::atomic::AtomicBool::new(false),
            use_default_relay,
            mesh_wake_tx,
            eval_lock: Mutex::new(()),
            inner: Mutex::new(inner),
        });
        register_node_in_registry(&node);
        node.inner.lock().unwrap().self_ref = Some(Arc::downgrade(&node));
        node.reconcile_power_and_multicast();

        if is_provisioned {
            flush_pending_writes_sync(&peer_assoc, pending_writes);

            for (wid, rx) in pending_display_pumps {
                spawn_weave_display_pump(Arc::downgrade(&node), wid, rx);
            }
            spawn_weave_input_watchers(&node, pending_watchers);
            spawn_weave_local_input_pumps(&node);

            spawn_system_stream_watchers(
                &node,
                root_frontier,
                vault_frontier,
                settings_frontier,
                contacts_frontier,
                weaves_frontier,
            );
            for slot in sibling_slots_init {
                attach_sibling_device_slot(&node, &slot);
            }
            for c_root in initial_contact_roots {
                spawn_public_profile_watcher(&node, &c_root);
            }
        }

        spawn_background_mesh_worker(Arc::downgrade(&node));
        node
    }

    fn activate_provisioned_drawer(
        &self,
        drawer: &seed::PersistedDrawerStateV1,
        was_fresh_seed: bool,
        publish_default_if_empty: bool,
    ) {
        let (peer_assoc, clean_dev_name) = {
            let g = self.inner.lock().unwrap();
            (g.peer_assoc.clone(), g.device_name.clone())
        };
        let mut new_keys = NodeKeys::from_drawer(drawer, was_fresh_seed);
        let (pub_ident, root_frontier) = open_and_hydrate_root_identity(
            &peer_assoc,
            &self.db_path,
            &mut new_keys,
            &clean_dev_name,
            publish_default_if_empty,
        );
        let vault_frontier = register_write_cap_in_store(&self.db_path, &new_keys.vault_cap);
        let mut role_caps: HashMap<String, StreamWriteCap> = HashMap::new();
        for role in DEFAULT_ROLES {
            let cap = new_keys.derive_role_cap(role);
            let _ = register_write_cap_in_store(&self.db_path, &cap);
            role_caps.insert(role.to_string(), cap);
        }
        let media_index_pipe = block_on_tokio(
            kcats_p2p::stream_open(peer_assoc.clone(), role_caps["media"].to_open_opts())
                .into_future(),
        )
        .ok();
        let (new_env, new_subverse_ns, new_extra_ns, prev_extras_len) = {
            let g = self.inner.lock().unwrap();
            let (e, ns, ens) = install_subverse_module(
                g.env.clone(),
                &peer_assoc,
                &new_keys,
                &role_caps,
                g.subverse_module_ns.as_deref(),
                &g.extra_module_ns,
                &g.extra_modules,
            );
            (e, ns, ens, g.extra_modules.len())
        };
        let _ = prev_extras_len;
        let new_notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
        let new_weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);

        let self_arc_opt = {
            let mut k_guard = self.keys.write().unwrap();
            *k_guard = new_keys.clone();
            drop(k_guard);

            let mut g = self.inner.lock().unwrap();
            let prev_stack = stack_to_vec(&g.env);
            g.env = new_env;
            g.subverse_module_ns = new_subverse_ns;
            g.extra_module_ns = new_extra_ns;
            set_stack_from_vec(&mut g.env, prev_stack);
            g.notify_dict = new_notify_dict;
            g.weave_dict = new_weave_dict;
            g.public_identity = pub_ident;
            g.role_caps = role_caps;
            g.media_index_pipe = media_index_pipe;
            g.onboarding = if drawer.profile_completed {
                OnboardingInternalStage::Ready
            } else {
                OnboardingInternalStage::AwaitingProfile {
                    root_address: new_keys.root_address.clone(),
                }
            };
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };

        let sibling_slots: Vec<String> = new_keys
            .known_device_slots
            .iter()
            .filter(|s| s.as_str() != new_keys.device_slot_hex.as_str())
            .cloned()
            .collect();
        if let Some(node_arc) = self_arc_opt {
            spawn_system_stream_watchers(&node_arc, root_frontier, vault_frontier, 0, 0, 0);
            for slot in sibling_slots {
                attach_sibling_device_slot(&node_arc, &slot);
            }
        }
    }

    fn finalize_pending_seed_backup(
        &self,
        master_seed: Zeroizing<[u8; 32]>,
        depth: u32,
    ) -> EvalOutcome {
        let drawer = match provision_drawer_from_master_seed(&*master_seed, None, false) {
            Ok(dr) => dr,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        drop(master_seed);

        if let Err(msg) = save_drawer_state(&self.host, &drawer) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.activate_provisioned_drawer(&drawer, true, false);
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn new_headless(cfg: HeadlessNodeConfig, host: Arc<dyn PlatformHost>) -> Arc<Self> {
        Self::init_internal_with_opts(
            cfg.cache_path,
            cfg.schemas_path,
            cfg.db_path,
            cfg.device_name,
            host,
            InitMode::HeadlessClean,
            cfg.listen_addrs,
            cfg.relays,
            Some(cfg.mdns),
            cfg.use_default_relay,
        )
    }

    pub fn register_module(
        &self,
        module_src: &str,
        axioms: &[(&'static str, &'static Builtin)],
    ) -> Result<(), String> {
        let mut guard = self.inner.lock().unwrap();
        let ns = guard
            .env
            .register_module_with_axioms(module_src, axioms)
            .map_err(|e| format!("register_module failed: {e:?}"))?;
        guard.extra_module_ns.push(ns);
        guard
            .extra_modules
            .push((module_src.to_string(), axioms.to_vec()));
        Ok(())
    }

    pub fn stack_items_edn(&self) -> Vec<String> {
        let guard = self.inner.lock().unwrap();
        stack_to_vec(&guard.env)
            .into_iter()
            .map(|it| it.emit())
            .collect()
    }

    pub fn handle_is_weave(&self, handle_id: &str) -> Option<Option<String>> {
        let guard = self.inner.lock().unwrap();
        let item = guard.handles.get(handle_id)?;
        let spec = extract_assoc_entries(item)?;
        let is_weave_type = spec
            .get("type")
            .and_then(item_as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("Weave"));
        if !is_weave_type {
            return None;
        }
        let raw_prog = spec
            .get("program")
            .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))?;
        let title = spec
            .get("title")
            .or_else(|| spec.get("name"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())?;
        let wid = spec
            .get("weave_id")
            .or_else(|| spec.get("id"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| format!("weave_{}", slugify_weave_id(&title)));
        let prog_src = Some(raw_prog.emit());
        if guard.weaves.contains_key(&wid) {
            return Some(Some(wid));
        }
        if let Some((running_id, _)) = guard
            .weaves
            .iter()
            .find(|(_, w)| w.summary.title == title && w.program_source == prog_src)
        {
            return Some(Some(running_id.clone()));
        }
        Some(None)
    }

    pub fn handle_has_blob(&self, handle_id: &str) -> bool {
        let item_opt = self.inner.lock().unwrap().handles.get(handle_id).cloned();
        let Some(item) = item_opt else {
            return false;
        };
        if let Some(e) = extract_assoc_entries(&item) {
            if e.contains_key("merkle_root") || e.contains_key("merkle-root") {
                return true;
            }
            if let Some(b) = e.get("blob").and_then(extract_assoc_entries) {
                if b.contains_key("merkle_root") || b.contains_key("merkle-root") {
                    return true;
                }
            }
        }
        resolve_blob_ref_item_for_open(&self.db_path, &item).is_ok()
    }

    pub fn run_weave_from_handle(&self, handle_id: &str) -> Result<String, String> {
        if let Some(Some(running_id)) = self.handle_is_weave(handle_id) {
            return Ok(running_id);
        }
        let (spec_item, peer_assoc, weave_dict) = {
            let guard = self.inner.lock().unwrap();
            let item = guard
                .handles
                .get(handle_id)
                .cloned()
                .ok_or_else(|| format!("Unknown handle \"{handle_id}\""))?;
            (item, guard.peer_assoc.clone(), guard.weave_dict.clone())
        };
        let mut new_labels = HashMap::new();
        let (mut instance, display_rx) = launch_custom_weave_instance(
            &self.db_path,
            &peer_assoc,
            &weave_dict,
            &mut new_labels,
            &spec_item,
        )?;
        let keys = self.keys_snapshot();
        let weave_id = instance.summary.weave_id.clone();
        let mut writes = Vec::new();
        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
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
            guard.self_ref.clone()
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(weak_node) = self_weak.as_ref().and_then(Weak::upgrade) {
            spawn_weave_display_pump(Arc::downgrade(&weak_node), weave_id.clone(), display_rx);
            spawn_weave_local_input_pumps(&weak_node);
        } else if let Some(node_arc) = NODE_REGISTRY
            .read()
            .unwrap()
            .get(&canonical_db_key(&self.db_path))
            .and_then(Weak::upgrade)
        {
            spawn_weave_display_pump(Arc::downgrade(&node_arc), weave_id.clone(), display_rx);
            spawn_weave_local_input_pumps(&node_arc);
        }
        self.host.on_event(NodeEvent::WeaveUpdated {
            weave_id: weave_id.clone(),
        });
        Ok(weave_id)
    }

    pub fn open_handle_external(&self, handle_id: &str) -> Result<String, String> {
        let (target, peer_assoc) = {
            let guard = self.inner.lock().unwrap();
            let item = guard
                .handles
                .get(handle_id)
                .cloned()
                .ok_or_else(|| format!("Unknown handle \"{handle_id}\""))?;
            (item, guard.peer_assoc.clone())
        };
        let blob_ref_item = resolve_blob_ref_item_for_open(&self.db_path, &target)?;
        let file_item = block_on_tokio(kcats_db::with_scoped_db_path(
            self.db_path.clone(),
            kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
        ))
        .map_err(|e| format!("book-open failed: {e:?}"))?;
        let path_str = item_as_str(&file_item)
            .ok_or_else(|| "blob-file did not return a filesystem path string".to_string())?;
        spawn_os_external_viewer(&path_str);
        Ok(path_str)
    }
}

impl Drop for SubverseNode {
    fn drop(&mut self) {
        let key = canonical_db_key(&self.db_path);
        if let Ok(mut reg) = NODE_REGISTRY.write() {
            if reg.get(&key).is_some_and(|w| w.strong_count() == 0) {
                reg.remove(&key);
            }
        }
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut sk) = guard.qr_session.secret_k.take() {
                sk.zeroize();
            }
            guard.pair_session.abort_and_zeroize();
            for (_sid, ah) in std::mem::take(&mut guard.watched_public_profiles) {
                ah.abort();
            }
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
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::InteractiveWithWorkspace,
        )
    }

    #[uniffi::constructor]
    pub fn new_unprovisioned(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::InteractiveIde,
        )
    }

    #[uniffi::constructor]
    pub fn new_clean(
        cache_path: String,
        schemas_path: String,
        db_path: String,
        device_name: String,
        host: Arc<dyn PlatformHost>,
    ) -> Arc<Self> {
        Self::init_internal(
            cache_path,
            schemas_path,
            db_path,
            device_name,
            host,
            InitMode::HeadlessClean,
        )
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

    pub fn set_app_foreground(&self, foreground: bool) {
        let prev = self
            .app_foreground
            .swap(foreground, std::sync::atomic::Ordering::AcqRel);
        if prev != foreground {
            self.reconcile_power_and_multicast();
            self.wake_mesh_worker();
        }
    }

    pub fn notify_network_changed(&self, state: HostNetworkState) {
        let prev_online = self.state_hub.latest_network().online;
        self.state_hub.update_network(to_net_snapshot(&state));
        self.state_hub
            .update_power(to_power_snapshot(&self.host.power_state()));
        self.reconcile_power_and_multicast();
        self.wake_mesh_worker();
        if state.online || prev_online {
            let peer_assoc = {
                let guard = self.inner.lock().unwrap();
                guard.peer_assoc.clone()
            };
            TOKIO_RT.spawn(async move {
                let _ = kcats_p2p::peer_refresh_network(peer_assoc)
                    .into_future()
                    .await;
            });
        }
        self.host.on_event(NodeEvent::NetworkChanged { state });
    }

    pub fn notify_power_changed(&self, state: HostPowerState) {
        self.state_hub.update_power(to_power_snapshot(&state));
        self.reconcile_power_and_multicast();
        self.wake_mesh_worker();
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
        let keys = self.keys_snapshot();
        let (peer_assoc, depth, needs_vault_sync, needs_root_sync) = {
            let guard = self.inner.lock().unwrap();
            let v_needed = keys.provisioned
                && !keys.was_fresh_seed
                && stream_tree_size_in_store(&self.db_path, &keys.vault_cap.stream_id) == 0;
            let r_needed = keys.provisioned
                && !keys.was_fresh_seed
                && stream_tree_size_in_store(&self.db_path, &keys.root_address) == 0;
            (
                guard.peer_assoc.clone(),
                guard.env.stack.len() as u32,
                v_needed,
                r_needed,
            )
        };
        match block_on_tokio(
            kcats_p2p::peer_relay(peer_assoc.clone(), clean.clone().fit()).into_future(),
        ) {
            Ok(_) => {
                if needs_root_sync {
                    let r_spec = assoc::Association::derive_iter([
                        (fit!("id"), keys.root_address.clone().fit()),
                        (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
                        (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), r_spec).into_future(),
                    );
                }
                if needs_vault_sync {
                    let vcap = &keys.vault_cap;
                    let mut v_pairs = vec![
                        (fit!("id"), vcap.stream_id.clone().fit()),
                        (fit!("pubkey"), vcap.pubkey.to_vec().fit()),
                        (fit!("key"), vcap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ];
                    if let Some((_, _, rid)) = vcap.script_auth {
                        v_pairs.push((fit!("script-hash"), rid.to_vec().fit()));
                        v_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    } else if let Some(rid) = vcap.root_id {
                        v_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let vault_spec = assoc::Association::derive_iter(v_pairs).fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), vault_spec).into_future(),
                    );
                    let (vault_items, _) =
                        read_stream_with_frontier(&self.db_path, &vcap.stream_id);
                    if !vault_items.is_empty() {
                        let mut guard = self.inner.lock().unwrap();
                        for item in &vault_items {
                            if let Some(entries) = extract_assoc_entries(item) {
                                match entries.get("type").and_then(item_as_str).as_deref() {
                                    Some("VaultStream") => {
                                        if let Some(role) = entries.get("role").and_then(item_as_str) {
                                            let expected_sid = keys.derive_role_cap(&role).stream_id;
                                            let item_sid = entries
                                                .get("stream_id")
                                                .and_then(item_as_str)
                                                .unwrap_or_default();
                                            if item_sid == expected_sid {
                                                guard.recorded_vault_roles.insert(role);
                                            } else if let Some(cap) = StreamWriteCap::from_item(item) {
                                                let _ =
                                                    register_write_cap_in_store(&self.db_path, &cap);
                                                guard.role_caps.insert(role.clone(), cap);
                                                guard.recorded_vault_roles.insert(role);
                                            }
                                        }
                                    }
                                    Some("VaultDevice") => {
                                        if let Some(rec) = parse_vault_device_entry(&entries) {
                                            upsert_vault_device_record(&mut guard.vault_devices, rec);
                                        }
                                    }
                                    _ => {}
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
                        .unwrap_or_else(|| keys.derive_role_cap("settings"));
                    let sync_needed = keys.provisioned
                        && !guard.saved_relays.contains(&clean)
                        && !keys.was_fresh_seed
                        && stream_tree_size_in_store(&self.db_path, &scap.stream_id) == 0;
                    (scap, sync_needed)
                };
                if needs_seed_sync {
                    let mut s_pairs = vec![
                        (fit!("id"), settings_cap.stream_id.clone().fit()),
                        (fit!("pubkey"), settings_cap.pubkey.to_vec().fit()),
                        (fit!("key"), settings_cap.key.to_vec().fit()),
                        (fit!("timeout-ms"), Item::Int(2000)),
                        (fit!("min-tree-size"), Item::Int(1)),
                        (fit!("share"), true.fit()),
                    ];
                    if let Some((_, _, rid)) = settings_cap.script_auth {
                        s_pairs.push((fit!("script-hash"), rid.to_vec().fit()));
                        s_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    } else if let Some(rid) = settings_cap.root_id {
                        s_pairs.push((fit!("root-id"), rid.to_vec().fit()));
                    }
                    let sync_spec = assoc::Association::derive_iter(s_pairs).fit();
                    let _ = block_on_tokio(
                        kcats_p2p::stream_sync(peer_assoc.clone(), sync_spec).into_future(),
                    );
                }

                let (synced_items, _) =
                    read_stream_with_frontier(&self.db_path, &settings_cap.stream_id);
                let mut writes = Vec::new();
                let self_arc_opt = {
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
                        if keys.provisioned {
                            let settings_item =
                                build_settings_item(&guard.shipping_address, &guard.saved_relays);
                            queue_role_write(
                                &keys,
                                &mut guard,
                                "settings",
                                settings_item,
                                &mut writes,
                            );
                        }
                    }
                    guard.announced_dm_weaves.clear();
                    guard.history.push(HistoryEntry {
                        action_label: format!("Connected to Relay Hub {clean}"),
                        kcats_source: format!("local-peer \"{clean}\" peer-relay"),
                    });
                    guard.self_ref.as_ref().and_then(Weak::upgrade)
                };
                flush_pending_writes_sync(&peer_assoc, writes);
                if keys.provisioned {
                    if let Some(node_arc) = self_arc_opt {
                        block_on_tokio(async move {
                            sync_device_manifest_async(&node_arc).await;
                            sync_profile_slots_async(&node_arc).await;
                            poll_peer_dm_slots_async(&node_arc).await;
                            poll_contact_profile_slots_async(&node_arc).await;
                        });
                    }
                }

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
        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_label, media_vault_write) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !keys.root_address.is_empty() {
                keys.root_address.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_label,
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
            &author_label,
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

        let keys = self.keys_snapshot();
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
            if keys.provisioned {
                for ep in &enriched_persons {
                    queue_role_write(
                        &keys,
                        &mut guard,
                        "contacts",
                        ep.clone(),
                        &mut contact_writes,
                    );
                }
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

    /// Ingests an arbitrary MIME attachment onto `ToS` (`Stack`):
    /// - Strictly UTF-8 `.md` (without NUL bytes) is imported as a Subverse `Document`.
    /// - Everything else is stored as an encrypted CAS `Blob` + `File` association pushed onto `ToS`.
    pub fn ingest_file_attachment(
        &self,
        filename: String,
        mime_type: String,
        file_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let safe_name = sanitize_attachment_filename(&filename);
        if let Some(md_text) = is_markdown_file_candidate(&safe_name, &file_bytes) {
            let title = derive_markdown_title(&safe_name, &md_text);
            return self.create_document_to_stack(title, String::new(), md_text);
        }

        let resolved_mime = infer_mime_type_from_filename(&safe_name, &mime_type);
        let ext = extract_extension_lower(&safe_name);

        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_id, author_label, media_vault_write) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_id,
                author_label,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, media_vault_write);

        let blob_ref = match kcats_db::open_shared_store(&self.db_path) {
            Ok(shared) => {
                let put_res = {
                    let store = shared.lock().unwrap();
                    store.put_blob_bytes(
                        &file_bytes,
                        graph_store::BlobPutOpts {
                            chunk_size: graph_store::DEFAULT_BLOB_CHUNK_SIZE,
                            encrypted: true,
                            key: None,
                            mime_type: resolved_mime.clone(),
                            filename: safe_name.clone(),
                        },
                    )
                };
                match put_res {
                    Ok(br) => br,
                    Err(e) => {
                        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                        return EvalOutcome {
                            ok: false,
                            error_message: Some(format!("Failed storing attachment blob: {e}")),
                            stack_depth: depth,
                        };
                    }
                }
            }
            Err(e) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Failed opening GraphStore: {e:?}")),
                    stack_depth: depth,
                };
            }
        };

        let _ = block_on_tokio(kcats_db::with_scoped_db_path(
            self.db_path.clone(),
            kcats_p2p::blob_share(peer_assoc, kcats_db::blob_ref_to_item(&blob_ref)).into_future(),
        ));

        let sha_bytes: [u8; 32] = blob_ref
            .sha256
            .unwrap_or_else(|| Sha256::digest(&file_bytes).into());
        let sha_hex = hex::encode(sha_bytes);
        let short_sha = &sha_hex[..12];
        let merkle_b64 = encode_b64(&blob_ref.merkle_root);
        let modified_at = now_epoch_ms();

        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("File")),
            (fit!("id"), format!("file_{short_sha}").fit()),
            (fit!("name"), safe_name.clone().fit()),
            (fit!("filename"), safe_name.clone().fit()),
            (fit!("extension"), ext.fit()),
            (fit!("mime_type"), resolved_mime.fit()),
            (fit!("byte_size"), Item::Int(blob_ref.byte_size as i64)),
            (fit!("sha256"), sha_hex.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("modified_at"), Item::Int(modified_at)),
            (fit!("merkle_root"), merkle_b64.fit()),
            (fit!("chunk_size"), Item::Int(blob_ref.chunk_size as i64)),
            (fit!("chunk_count"), Item::Int(blob_ref.chunk_count as i64)),
            (fit!("encrypted"), true.fit()),
            (fit!("reshare?"), true.fit()),
        ];
        if let Some(k) = blob_ref.key {
            pairs.push((fit!("key"), k.to_vec().fit()));
        }

        let file_item: Item = assoc::Association::derive_iter(pairs).fit();
        if let Some(Item::StreamIn(idx_pipe)) = media_pipe {
            let _ = block_on_tokio(idx_pipe.put(file_item.clone()).into_future());
        }

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            guard.env.stack.push_front(file_item);
            guard.history.push(HistoryEntry {
                action_label: format!("Attached file '{safe_name}' -> Stack"),
                kcats_source: format!(";; File ({safe_name})"),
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

    /// Syncs (if needed), verifies, decrypts, and exports a read-only friendly-named file for a
    /// `File` / `Blob` attachment handle or ID. Enforces executable/script safety blocking when
    /// `for_open == true`.
    pub fn export_file_attachment(&self, item_handle: String, for_open: bool) -> ExportedFileResult {
        let (target_opt, peer_assoc) = {
            let guard = self.inner.lock().unwrap();
            (
                guard.handles.get(&item_handle).cloned(),
                guard.peer_assoc.clone(),
            )
        };
        let Some(raw_target) =
            target_opt.or_else(|| mapper::lookup_item_in_store(&self.db_path, &item_handle))
        else {
            return ExportedFileResult {
                ok: false,
                path: None,
                filename: "attachment.bin".to_string(),
                mime_type: "application/octet-stream".to_string(),
                byte_size: 0,
                open_blocked: false,
                open_block_reason: None,
                error_message: Some(format!("Unknown file handle '{item_handle}'.")),
            };
        };

        let target = {
            if let Some(e) = extract_assoc_entries(&raw_target) {
                let is_msg = e
                    .get("type")
                    .and_then(item_as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"));
                if is_msg {
                    e.get("content")
                        .or_else(|| e.get("payload"))
                        .cloned()
                        .unwrap_or_else(|| raw_target.clone())
                } else {
                    raw_target.clone()
                }
            } else {
                raw_target.clone()
            }
        };

        let entries = extract_assoc_entries(&target).unwrap_or_default();
        let nested_blob = entries.get("blob").and_then(extract_assoc_entries);

        let raw_name = entries
            .get("filename")
            .or_else(|| entries.get("name"))
            .or_else(|| entries.get("title"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("filename").or_else(|| be.get("name"))))
            .and_then(item_as_str)
            .unwrap_or_else(|| "attachment.bin".to_string());
        let safe_name = sanitize_attachment_filename(&raw_name);

        let raw_mime = entries
            .get("mime_type")
            .or_else(|| entries.get("mime-type"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("mime_type").or_else(|| be.get("mime-type"))))
            .and_then(item_as_str)
            .unwrap_or_default();
        let mime_type = infer_mime_type_from_filename(&safe_name, &raw_mime);
        let expected_size = entries
            .get("byte_size")
            .or_else(|| entries.get("size_bytes"))
            .or_else(|| nested_blob.as_ref().and_then(|be| be.get("byte_size").or_else(|| be.get("size_bytes"))))
            .and_then(mapper::item_as_i64)
            .map(|n| n.max(0) as u64)
            .unwrap_or(0);

        let block_reason = check_open_safety(&safe_name, &mime_type);
        if for_open {
            if let Some(ref reason) = block_reason {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: expected_size,
                    open_blocked: true,
                    open_block_reason: Some(reason.clone()),
                    error_message: Some(reason.clone()),
                };
            }
        }

        let blob_dir = match kcats_db::open_shared_store(&self.db_path) {
            Ok(shared) => shared.lock().unwrap().blob_dir().to_path_buf(),
            Err(e) => {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: expected_size,
                    open_blocked: block_reason.is_some(),
                    open_block_reason: block_reason,
                    error_message: Some(format!("Failed opening GraphStore: {e:?}")),
                };
            }
        };

        if let Ok(blob_ref_item) = resolve_blob_ref_item_for_open(&self.db_path, &target) {
            let file_res = block_on_tokio(kcats_db::with_scoped_db_path(
                self.db_path.clone(),
                kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
            ));
            match file_res {
                Ok(file_item) => {
                    let Some(src_str) = item_as_str(&file_item) else {
                        return ExportedFileResult {
                            ok: false,
                            path: None,
                            filename: safe_name,
                            mime_type,
                            byte_size: expected_size,
                            open_blocked: block_reason.is_some(),
                            open_block_reason: block_reason,
                            error_message: Some("blob-file returned no export path".to_string()),
                        };
                    };
                    let src_path = PathBuf::from(&src_str);
                    let src_meta_len = std::fs::metadata(&src_path).map(|m| m.len()).unwrap_or(expected_size);
                    let short_key = src_path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .map(|s| s.chars().take(16).collect::<String>())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "cas".to_string());
                    let friendly_dir = blob_dir.join("friendly_exports").join(short_key);
                    if let Err(e) = std::fs::create_dir_all(&friendly_dir) {
                        return ExportedFileResult {
                            ok: false,
                            path: None,
                            filename: safe_name,
                            mime_type,
                            byte_size: src_meta_len,
                            open_blocked: block_reason.is_some(),
                            open_block_reason: block_reason,
                            error_message: Some(format!("Failed creating export directory: {e}")),
                        };
                    }
                    let dst_path = friendly_dir.join(&safe_name);
                    let already_ok = std::fs::metadata(&dst_path)
                        .map(|m| m.is_file() && m.len() == src_meta_len)
                        .unwrap_or(false);
                    if !already_ok {
                        if dst_path.exists() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                let _ = std::fs::set_permissions(
                                    &dst_path,
                                    std::fs::Permissions::from_mode(0o644),
                                );
                            }
                            #[cfg(not(unix))]
                            if let Ok(mut p) = std::fs::metadata(&dst_path).map(|m| m.permissions()) {
                                p.set_readonly(false);
                                let _ = std::fs::set_permissions(&dst_path, p);
                            }
                            let _ = std::fs::remove_file(&dst_path);
                        }
                        if std::fs::hard_link(&src_path, &dst_path).is_err() {
                            if let Err(e) = std::fs::copy(&src_path, &dst_path) {
                                return ExportedFileResult {
                                    ok: false,
                                    path: None,
                                    filename: safe_name,
                                    mime_type,
                                    byte_size: src_meta_len,
                                    open_blocked: block_reason.is_some(),
                                    open_block_reason: block_reason,
                                    error_message: Some(format!("Failed exporting file: {e}")),
                                };
                            }
                        }
                    }
                    let _ = set_strict_read_only(&dst_path);
                    let final_len = std::fs::metadata(&dst_path).map(|m| m.len()).unwrap_or(src_meta_len);
                    return ExportedFileResult {
                        ok: true,
                        path: Some(dst_path.to_string_lossy().to_string()),
                        filename: safe_name,
                        mime_type,
                        byte_size: final_len,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: None,
                    };
                }
                Err(e) => {
                    return ExportedFileResult {
                        ok: false,
                        path: None,
                        filename: safe_name,
                        mime_type,
                        byte_size: expected_size,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: Some(format!("File sync/export failed: {e:?}")),
                    };
                }
            }
        }

        // Legacy fallback for inline/substream blobs without a CAS merkle_root
        if let Some(bytes) = mapper::resolve_blob_bytes(&self.db_path, &entries) {
            let sha_hex = hex::encode(Sha256::digest(&bytes));
            let legacy_dir = blob_dir
                .join("friendly_exports")
                .join(format!("legacy_{}", &sha_hex[..12]));
            if let Err(e) = std::fs::create_dir_all(&legacy_dir) {
                return ExportedFileResult {
                    ok: false,
                    path: None,
                    filename: safe_name,
                    mime_type,
                    byte_size: bytes.len() as u64,
                    open_blocked: block_reason.is_some(),
                    open_block_reason: block_reason,
                    error_message: Some(format!("Failed creating legacy export dir: {e}")),
                };
            }
            let dst_path = legacy_dir.join(&safe_name);
            let already_ok = std::fs::metadata(&dst_path)
                .map(|m| m.is_file() && m.len() == bytes.len() as u64)
                .unwrap_or(false);
            if !already_ok {
                if dst_path.exists() {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = std::fs::set_permissions(
                            &dst_path,
                            std::fs::Permissions::from_mode(0o644),
                        );
                    }
                    #[cfg(not(unix))]
                    if let Ok(mut p) = std::fs::metadata(&dst_path).map(|m| m.permissions()) {
                        p.set_readonly(false);
                        let _ = std::fs::set_permissions(&dst_path, p);
                    }
                    let _ = std::fs::remove_file(&dst_path);
                }
                if let Err(e) = std::fs::write(&dst_path, &bytes) {
                    return ExportedFileResult {
                        ok: false,
                        path: None,
                        filename: safe_name,
                        mime_type,
                        byte_size: bytes.len() as u64,
                        open_blocked: block_reason.is_some(),
                        open_block_reason: block_reason,
                        error_message: Some(format!("Failed writing exported file: {e}")),
                    };
                }
            }
            let _ = set_strict_read_only(&dst_path);
            return ExportedFileResult {
                ok: true,
                path: Some(dst_path.to_string_lossy().to_string()),
                filename: safe_name,
                mime_type,
                byte_size: bytes.len() as u64,
                open_blocked: block_reason.is_some(),
                open_block_reason: block_reason,
                error_message: None,
            };
        }

        ExportedFileResult {
            ok: false,
            path: None,
            filename: safe_name,
            mime_type,
            byte_size: expected_size,
            open_blocked: block_reason.is_some(),
            open_block_reason: block_reason,
            error_message: Some("File payload is not synced locally yet or decryption key is withheld.".to_string()),
        }
    }

    /// Desktop/Mobile rich viewer: creates a Markdown `Document` sealed inside a per-document sub-stream
    /// (`share: true, provide: false`) + indexes its `cites` edges in `GraphStore`, and pushes the lightweight
    /// `Document` capability association onto `ToS`.
    pub fn create_document_to_stack(
        &self,
        title: String,
        summary: String,
        markdown_body: String,
    ) -> EvalOutcome {
        let clean_title = title.trim().to_string();
        if clean_title.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Document title cannot be empty.".to_string()),
                stack_depth: depth,
            };
        }
        let body = markdown_body.trim_end().to_string();
        let (media_refs, citation_refs) = markdown_doc::extract_subverse_refs_from_markdown(&body);
        let auto_summary = if summary.trim().is_empty() {
            markdown_doc::summarize_markdown_excerpt(&body, 180)
        } else {
            summary.trim().to_string()
        };
        let read_mins = markdown_doc::estimate_reading_time_mins(&body) as i64;
        let published_at_ms = now_epoch_ms();

        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_id, author_label, attachments, citations, hero_image, vault_writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };

            let stack_vec = stack_to_vec(&guard.env);
            let resolve_ref = |target_ref: &str| -> Option<Item> {
                let matches = |it: &Item| -> bool {
                    let Some(e) = extract_assoc_entries(it) else {
                        return false;
                    };
                    let id_ok = e
                        .get("id")
                        .or_else(|| e.get("doc_id"))
                        .or_else(|| e.get("audio_id"))
                        .and_then(item_as_str)
                        .is_some_and(|s| s == target_ref);
                    let sid_ok = e
                        .get("blob_stream_id")
                        .or_else(|| e.get("doc_stream_id"))
                        .or_else(|| e.get("stream_id"))
                        .and_then(mapper::resolve_stream_id_field)
                        .is_some_and(|s| s == target_ref);
                    id_ok || sid_ok
                };
                if let Some(found) = stack_vec.iter().find(|it| matches(it)) {
                    return Some(strip_private_keys_if_no_reshare(found));
                }
                if let Some(found) = guard.handles.values().find(|it| matches(it)) {
                    return Some(strip_private_keys_if_no_reshare(found));
                }
                mapper::lookup_item_in_store(&self.db_path, target_ref)
                    .map(|it| strip_private_keys_if_no_reshare(&it))
            };

            let mut attachments = Vec::new();
            let mut hero_image = None;
            for r in &media_refs {
                if let Some(item) = resolve_ref(r) {
                    if hero_image.is_none()
                        && extract_assoc_entries(&item)
                            .and_then(|e| e.get("type").and_then(item_as_str))
                            .is_some_and(|t| {
                                t.eq_ignore_ascii_case("image") || t.eq_ignore_ascii_case("photo")
                            })
                    {
                        hero_image = Some(item.clone());
                    }
                    attachments.push(item);
                }
            }

            let mut citations: Vec<Item> = Vec::new();
            for c in &citation_refs {
                if let Some(item) = resolve_ref(c) {
                    if let Ok(ref_item) = build_item_ref_from_item(&item, &author_id) {
                        citations.push(ref_item);
                    } else {
                        citations.push(c.clone().fit());
                    }
                } else {
                    let fallback_ref = assoc::Association::derive_iter([
                        (fit!("type"), fit!("ItemRef")),
                        (fit!("target_id"), c.clone().fit()),
                        (fit!("title"), c.clone().fit()),
                    ])
                    .fit();
                    citations.push(fallback_ref);
                }
            }

            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_id,
                author_label,
                attachments,
                citations,
                hero_image,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, vault_writes);

        let doc_hash = hex::encode(Sha256::digest(
            format!("{author_id}:{published_at_ms}:{clean_title}:{body}").as_bytes(),
        ));
        let doc_id = format!("doc_{}", &doc_hash[..16]);

        let stream_meta = assoc::Association::derive_iter([
            (fit!("type"), fit!("StreamMeta")),
            (fit!("kind"), fit!("document")),
            (fit!("id"), doc_id.clone().fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("author_id"), author_id.clone().fit()),
        ])
        .fit();

        let mut inner_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("Document")),
            (fit!("id"), doc_id.clone().fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("summary"), auto_summary.clone().fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("body"), body.fit()),
            (fit!("author_id"), author_id.clone().fit()),
            (fit!("author"), author_label.clone().fit()),
            (fit!("published_at"), Item::Int(published_at_ms)),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("attachments"), List::derive_iter(attachments.clone()).fit()),
            (fit!("citations"), List::derive_iter(citations.clone()).fit()),
        ];
        if let Some(ref hero) = hero_image {
            inner_pairs.push((fit!("hero_image"), hero.clone()));
        }
        let inner_doc = assoc::Association::derive_iter(inner_pairs).fit();

        let mut cites_edges: Vec<Item> = Vec::with_capacity(citation_refs.len());
        for c in &citation_refs {
            if c.is_empty() || c == &doc_id {
                continue;
            }
            cites_edges.push(
                assoc::Association::derive_iter([
                    (fit!("edge_id"), format!("cites:{doc_id}:{c}").fit()),
                    (fit!("source"), doc_id.clone().fit()),
                    (fit!("relation"), fit!("cites")),
                    (fit!("target"), c.clone().fit()),
                ])
                .fit(),
            );
        }

        let mut substream_events = Vec::with_capacity(2 + cites_edges.len());
        substream_events.push(stream_meta);
        substream_events.push(inner_doc);
        substream_events.extend(cites_edges.clone());

        let (_doc_pipe, doc_sid, doc_pk, doc_key_opt) =
            match create_populated_substream(&peer_assoc, true, false, &substream_events) {
                Ok(ok) => ok,
                Err(msg) => {
                    let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        let mut outer_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("DocumentSummary")),
            (fit!("id"), doc_id.fit()),
            (fit!("title"), clean_title.clone().fit()),
            (fit!("summary"), auto_summary.fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("author_id"), author_id.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("published_at"), Item::Int(published_at_ms)),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("doc_stream_id"), doc_sid.fit()),
            (fit!("doc_pubkey"), doc_pk.fit()),
            (fit!("reshare?"), true.fit()),
            (fit!("citations"), List::derive_iter(citations).fit()),
        ];
        if let Some(k) = doc_key_opt {
            outer_pairs.push((fit!("doc_key"), k.fit()));
        }
        if let Some(hero) = hero_image {
            outer_pairs.push((fit!("hero_image"), hero));
        }
        let outer_doc: Item = assoc::Association::derive_iter(outer_pairs).fit();

        if let Some(Item::StreamIn(idx_pipe)) = media_pipe {
            let _ = block_on_tokio(async {
                let _ = idx_pipe.put(outer_doc.clone()).into_future().await;
                for edge in &cites_edges {
                    let _ = idx_pipe.put(edge.clone()).into_future().await;
                }
            });
        }

        let depth = {
            let mut guard = self.inner.lock().unwrap();
            guard.env.stack.push_front(outer_doc);
            guard.history.push(HistoryEntry {
                action_label: format!("Created Document '{clean_title}' -> Stack"),
                kcats_source: format!(";; Document \"{clean_title}\""),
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

    /// Lazily syncs a per-document sub-stream (and its embedded media sub-streams) into local `GraphStore`
    /// when a user opens a remote `Document` card.
    pub fn ensure_document_synced(&self, doc_handle_or_stream_id: String) -> bool {
        let base_key = doc_handle_or_stream_id
            .split('#')
            .next()
            .unwrap_or(&doc_handle_or_stream_id)
            .trim()
            .to_string();
        let (peer_assoc, raw_opt, citation_req) = {
            let mut guard = self.inner.lock().unwrap();
            let raw = guard
                .handles
                .get(&doc_handle_or_stream_id)
                .cloned()
                .or_else(|| {
                    (base_key != doc_handle_or_stream_id)
                        .then(|| guard.handles.get(&base_key).cloned())
                        .flatten()
                });
            let cit = if raw.is_none() {
                guard
                    .weaves
                    .values()
                    .find_map(|w| {
                        if w.kind != WeaveKind::Custom || !w.summary.has_local_input {
                            return None;
                        }
                        let pfx = w.citation_prefix.as_deref()?;
                        let head = base_key.get(..pfx.len())?;
                        if !head.eq_ignore_ascii_case(pfx) {
                            return None;
                        }
                        let tx = w.local_input_pipe.as_ref()?.sender.clone()?;
                        let req_key = format!("{pfx}{}", &base_key[pfx.len()..]);
                        Some((tx, req_key))
                    })
            } else {
                None
            };
            if let Some((_, ref req_key)) = cit {
                guard.citation_misses.remove(req_key);
                guard.citation_misses.remove(&base_key);
            }
            (guard.peer_assoc.clone(), raw, cit)
        };
        let mut target_item = raw_opt
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &doc_handle_or_stream_id))
            .or_else(|| {
                (base_key != doc_handle_or_stream_id)
                    .then(|| mapper::lookup_item_in_store(&self.db_path, &base_key))
                    .flatten()
            });
        if target_item.is_none() {
            if let Some((tx, req_key)) = citation_req {
                let _ = tx.send(req_key.clone().fit());
                target_item = block_on_tokio(async {
                    let deadline = tokio::time::Instant::now() + Duration::from_millis(5000);
                    loop {
                        {
                            let mut guard = self.inner.lock().unwrap();
                            if let Some(found) = guard
                                .handles
                                .get(&req_key)
                                .cloned()
                                .or_else(|| guard.handles.get(&base_key).cloned())
                            {
                                if req_key != base_key {
                                    guard.handles.insert(base_key.clone(), found.clone());
                                }
                                break Some(found);
                            }
                            if guard.citation_misses.remove(&req_key)
                                || guard.citation_misses.remove(&base_key)
                            {
                                break None;
                            }
                        }
                        if tokio::time::Instant::now() >= deadline {
                            break None;
                        }
                        tokio::time::sleep(Duration::from_millis(25)).await;
                    }
                });
            }
        }
        let Some(item) = target_item else {
            return false;
        };
        let Some(entries) = extract_assoc_entries(&item) else {
            return false;
        };
        let Some(doc_sid) = entries
            .get("doc_stream_id")
            .or_else(|| entries.get("stream_id"))
            .and_then(mapper::resolve_stream_id_field)
        else {
            return true;
        };
        let Some(doc_pk) = entries
            .get("doc_pubkey")
            .or_else(|| entries.get("pubkey"))
            .and_then(mapper::resolve_bytes_32_field)
        else {
            return read_stream_with_frontier(&self.db_path, &doc_sid).1 > 0;
        };
        let doc_key = entries
            .get("doc_key")
            .or_else(|| entries.get("key"))
            .and_then(mapper::resolve_bytes_32_field);

        let db_path = self.db_path.clone();
        block_on_tokio(async move {
            sync_capability_with_retry(&peer_assoc, &db_path, doc_sid.clone(), doc_pk, None, doc_key, true)
                .await;
            let items = if let Ok(shared) = kcats_db::open_shared_store(&db_path) {
                shared
                    .lock()
                    .map(|g| kcats_db::read_stream_items_from_store(&g, &doc_sid))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            for sub in items {
                sync_referenced_streams_recursively(&peer_assoc, &db_path, &sub, 0).await;
            }
            read_stream_with_frontier(&db_path, &doc_sid).1 > 0
        })
    }

    /// Encodes captured mono `i16` PCM audio into pure-Rust FLAC (`16 kHz mono`) and ingests it
    /// as an encrypted `Audio` sub-stream straight onto `ToS`.
    pub fn ingest_voice_note_pcm(
        &self,
        title: String,
        sample_rate: u32,
        samples_i16: Vec<i16>,
    ) -> EvalOutcome {
        let clean_title = if title.trim().is_empty() {
            "Voice Note".to_string()
        } else {
            title.trim().to_string()
        };
        match audio::encode_mono_i16_to_flac(&samples_i16, sample_rate) {
            Ok((flac_bytes, waveform, duration_ms)) => self.ingest_audio_blob(
                clean_title,
                "audio/flac".to_string(),
                duration_ms,
                waveform,
                flac_bytes,
            ),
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

    /// Seals encoded audio bytes into a granular `Blob` sub-stream (`share: true, provide: false`)
    /// and pushes the compact `Audio` capability association onto `ToS`.
    pub fn ingest_audio_blob(
        &self,
        title: String,
        mime_type: String,
        duration_ms: u64,
        waveform: Vec<u8>,
        audio_bytes: Vec<u8>,
    ) -> EvalOutcome {
        let clean_title = if title.trim().is_empty() {
            "Voice Note".to_string()
        } else {
            title.trim().to_string()
        };
        let keys = self.keys_snapshot();
        let (peer_assoc, media_pipe, author_label, author_id, vault_writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut vault_writes = Vec::new();
            if keys.provisioned && !guard.recorded_vault_roles.contains("media") {
                if let Some(mcap) = guard.role_caps.get("media").cloned() {
                    guard.recorded_vault_roles.insert("media".to_string());
                    vault_writes.push((
                        keys.vault_cap.clone(),
                        vec![build_vault_stream_item("media", &mcap)],
                    ));
                }
            }
            let author_id = keys.root_address.clone();
            let author_label = if !guard.public_identity.display_name.trim().is_empty()
                && guard.public_identity.display_name != guard.device_name
            {
                guard.public_identity.display_name.clone()
            } else if !author_id.is_empty() {
                author_id.clone()
            } else {
                guard.public_identity.display_name.clone()
            };
            (
                guard.peer_assoc.clone(),
                guard.media_index_pipe.clone(),
                author_label,
                author_id,
                vault_writes,
            )
        };
        flush_pending_writes_sync(&peer_assoc, vault_writes);

        match build_audio_and_blob_stream(
            &peer_assoc,
            media_pipe.as_ref(),
            &clean_title,
            &author_label,
            &author_id,
            &mime_type,
            duration_ms,
            &waveform,
            true,
            audio_bytes,
        ) {
            Ok(audio_item) => {
                let depth = {
                    let mut guard = self.inner.lock().unwrap();
                    guard.env.stack.push_front(audio_item);
                    guard.history.push(HistoryEntry {
                        action_label: format!("Recorded Voice Note '{clean_title}' -> Stack"),
                        kcats_source: format!(";; Voice Note ({clean_title})"),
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

    /// Reads raw decrypted audio bytes on demand from local `GraphStore` (syncing missing `blob_stream_id`
    /// if a capability key is available).
    pub fn read_audio_bytes(&self, item_handle: String) -> Option<Vec<u8>> {
        let (peer_assoc, raw_opt) = {
            let guard = self.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.handles.get(&item_handle).cloned())
        };
        let target = raw_opt
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &item_handle))?;
        let entries = extract_assoc_entries(&target)?;
        if let Some(bytes) = mapper::resolve_blob_bytes(&self.db_path, &entries) {
            return Some(bytes);
        }
        if let (Some(blob_sid), Some(blob_pk)) = (
            entries
                .get("blob_stream_id")
                .or_else(|| entries.get("stream_id"))
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("blob_pubkey")
                .and_then(mapper::resolve_bytes_32_field),
        ) {
            let blob_key = entries
                .get("blob_key")
                .and_then(mapper::resolve_bytes_32_field);
            let db_path = self.db_path.clone();
            block_on_tokio(sync_capability_with_retry(
                &peer_assoc,
                &db_path,
                blob_sid,
                blob_pk,
                None,
                blob_key,
                true,
            ));
            return mapper::resolve_blob_bytes(&self.db_path, &entries);
        }
        None
    }

    /// Computes ranked destination choices when responding (`responds_to`) to an item card or stack slot.
    pub fn response_targets_for_handle(
        &self,
        item_handle: String,
        active_weave_id: Option<String>,
    ) -> Vec<ResponseTargetOption> {
        let db_names = load_subverse_identity_names(&self.db_path);
        let guard = self.inner.lock().unwrap();
        let keys = self.keys_snapshot();
        let author_names = build_known_author_names(db_names, &guard);
        let mut opts: Vec<ResponseTargetOption> = Vec::new();
        let mut seen: HashSet<(String, String)> = HashSet::new();
        let mut push_opt = |kind: &str, target_id: String, label: String| {
            if seen.insert((kind.to_string(), target_id.clone())) {
                opts.push(ResponseTargetOption {
                    kind: kind.to_string(),
                    target_id,
                    label,
                });
            }
        };

        // 1. Active writable weave (not workspace)
        if let Some(ref wid) = active_weave_id {
            if wid != "workspace" {
                if let Some(w) = guard.weaves.get(wid) {
                    if w.summary.has_local_input {
                        push_opt("weave", wid.clone(), format!("Current Weave · {}", w.summary.title));
                    }
                }
            }
        }

        // Inspect target item to find optional attached `discussion_room` and `author_id`
        let target_entries = guard
            .handles
            .get(&item_handle)
            .and_then(extract_assoc_entries)
            .or_else(|| {
                mapper::lookup_item_in_store(&self.db_path, &item_handle)
                    .and_then(|it| extract_assoc_entries(&it))
            });

        if let Some(ref te) = target_entries {
            if let Some(sid) = te
                .get("doc_stream_id")
                .or_else(|| te.get("stream_id"))
                .and_then(mapper::resolve_stream_id_field)
            {
                if let Some(room) = kcats_db::open_shared_store(&self.db_path)
                    .ok()
                    .and_then(|s| {
                        s.lock()
                            .ok()
                            .and_then(|g| kcats_db::read_first_stream_item(&g, &sid))
                    })
                    .and_then(|meta| extract_assoc_entries(&meta))
                    .and_then(|me| me.get("discussion_room").and_then(item_as_str))
                    .filter(|s| !s.trim().is_empty())
                {
                    push_opt("room", room.clone(), format!("Discussion Room · #{room}"));
                }
            }

            if let Some(author_id) = te
                .get("author_id")
                .or_else(|| te.get("author"))
                .and_then(item_as_str)
                .filter(|s| !s.is_empty() && s != "anon" && *s != keys.root_address)
            {
                if guard.contacts.contains_key(&author_id)
                    || guard
                        .weaves
                        .values()
                        .any(|w| w.peer_root.as_deref() == Some(author_id.as_str()))
                {
                    let name = author_names
                        .get(&author_id)
                        .cloned()
                        .unwrap_or_else(|| author_id[..author_id.len().min(12)].to_string());
                    push_opt("dm", author_id, format!("DM Author · {name}"));
                }
            }
        }

        // 4. Writable StreamIn pipes currently on the Stack
        for (idx, it) in stack_to_vec(&guard.env).iter().enumerate() {
            if let Item::StreamIn(_) = it {
                let pill = mapper::summarize_stack_item(&self.db_path, idx as u32, it, &guard.handoff_labels);
                push_opt(
                    "stack_stream",
                    idx.to_string(),
                    format!("Stack #{} · Stream ({})", idx, pill.summary),
                );
            }
        }

        // 5. Other writable weaves
        for wid in &guard.weave_order {
            if wid == "workspace" {
                continue;
            }
            if let Some(w) = guard.weaves.get(wid) {
                if w.summary.has_local_input {
                    push_opt("weave", wid.clone(), format!("Weave · {}", w.summary.title));
                }
            }
        }

        // 6. Push to Personal Stack (ToS)
        push_opt("stack", "workspace".to_string(), "Push onto Stack (ToS)".to_string());
        opts
    }

    /// Publishes a text or stack-slot (`Audio`/`Document`/etc.) response carrying `responds_to`
    /// to the chosen destination (`weave`, `room`, `dm`, `stack_stream`, or `stack`).
    pub fn send_response(
        &self,
        target_handle: String,
        dest_kind: String,
        dest_id: String,
        text: String,
        stack_slot: Option<u32>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        enum RespDelivery {
            None,
            DirectToCustomWeave(flume::Sender<Item>, Item),
            StreamWrite(Item, StreamWriteCap, Vec<Item>),
            PutToStreamPipe(Item, Vec<Item>),
            LocalOnly(String),
        }

        let mut delivery = RespDelivery::None;
        let (ok, error_message, depth, touched_wid) = {
            let mut guard = self.inner.lock().unwrap();
            let peer_assoc = guard.peer_assoc.clone();
            let target_item_opt = guard
                .handles
                .get(&target_handle)
                .cloned()
                .or_else(|| mapper::lookup_item_in_store(&self.db_path, &target_handle));
            let Some(target_item) = target_item_opt else {
                let d = guard.env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Target item is no longer available.".to_string()),
                    stack_depth: d,
                };
            };
            let item_ref = match build_item_ref_from_item(&target_item, &keys.root_address) {
                Ok(r) => r,
                Err(e) => {
                    let d = guard.env.stack.len() as u32;
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(e),
                        stack_depth: d,
                    };
                }
            };

            let for_weave = matches!(dest_kind.as_str(), "weave" | "room" | "dm");
            let author_id = keys.root_address.clone();
            let author_label = guard.public_identity.display_name.clone();
            let now_ms = now_epoch_ms();

            let payload_res: Result<(Item, Option<usize>), String> = if let Some(slot) = stack_slot {
                let idx = slot as usize;
                let vec = stack_to_vec(&guard.env);
                if idx >= vec.len() {
                    Err("Selected response stack slot is invalid.".to_string())
                } else {
                    let raw = vec[idx].clone();
                    match serialize_for_conversation(raw) {
                        Err(e) => Err(e),
                        Ok(wire) if !axiom::is_truthy(&wire) => {
                            Err("Empty stack value cannot be sent as a response.".to_string())
                        }
                        Ok(wire) => {
                            let with_ref = match extract_assoc_entries(&wire) {
                                Some(entries) => {
                                    let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
                                        .into_iter()
                                        .filter(|(k, _)| k != "responds_to" && k != "reply_to")
                                        .map(|(k, v)| (key_item_from_str(&k), v))
                                        .collect();
                                    pairs.push((fit!("responds_to"), item_ref.clone()));
                                    assoc::Association::derive_iter(pairs).fit()
                                }
                                None => {
                                    let mut rand_id = [0u8; 8];
                                    let _ = getrandom::getrandom(&mut rand_id);
                                    let cid = format!("resp_{}", hex::encode(rand_id));
                                    assoc::Association::derive_iter([
                                        (fit!("type"), fit!("Comment")),
                                        (fit!("id"), cid.fit()),
                                        (fit!("author_id"), author_id.clone().fit()),
                                        (fit!("author"), author_label.clone().fit()),
                                        (fit!("sent_at"), Item::Int(now_ms)),
                                        (fit!("content"), wire),
                                        (fit!("responds_to"), item_ref.clone()),
                                    ])
                                    .fit()
                                }
                            };
                            Ok((with_ref, Some(idx)))
                        }
                    }
                }
            } else {
                let clean = text.trim().to_string();
                if clean.is_empty() {
                    Err("Enter a response message or attach a stack item.".to_string())
                } else if for_weave {
                    Ok((
                        assoc::Association::derive_iter([
                            (fit!("type"), fit!("ReplyText")),
                            (fit!("text"), clean.fit()),
                            (fit!("responds_to"), item_ref.clone()),
                        ])
                        .fit(),
                        None,
                    ))
                } else {
                    let mut rand_id = [0u8; 8];
                    let _ = getrandom::getrandom(&mut rand_id);
                    let cid = format!("resp_{}", hex::encode(rand_id));
                    Ok((
                        assoc::Association::derive_iter([
                            (fit!("type"), fit!("Comment")),
                            (fit!("id"), cid.fit()),
                            (fit!("author_id"), author_id.clone().fit()),
                            (fit!("author"), author_label.clone().fit()),
                            (fit!("sent_at"), Item::Int(now_ms)),
                            (fit!("text"), clean.fit()),
                            (fit!("responds_to"), item_ref.clone()),
                        ])
                        .fit(),
                        None,
                    ))
                }
            };

            match payload_res {
                Err(e) => (false, Some(e), guard.env.stack.len() as u32, None),
                Ok((resp_item, consumed_slot)) => {
                    let remove_slot_if_any = |g: &mut SessionInner| {
                        if let Some(idx) = consumed_slot {
                            let mut v = stack_to_vec(&g.env);
                            if idx < v.len() {
                                v.remove(idx);
                                set_stack_from_vec(&mut g.env, v);
                            }
                        }
                    };
                    match dest_kind.as_str() {
                        "stack" => {
                            remove_slot_if_any(&mut guard);
                            guard.env.stack.push_front(resp_item);
                            guard.history.push(HistoryEntry {
                                action_label: "Prepared response onto Stack".to_string(),
                                kcats_source: "respond-to".to_string(),
                            });
                            (true, None, guard.env.stack.len() as u32, None)
                        }
                        "stack_stream" => {
                            let s_slot = dest_id.parse::<usize>().ok();
                            let vec = stack_to_vec(&guard.env);
                            if let Some(stream_pipe @ Item::StreamIn(_)) =
                                s_slot.and_then(|i| vec.get(i).cloned())
                            {
                                let edges = extract_relation_edges_from_item(&resp_item);
                                let mut to_put = vec![resp_item];
                                to_put.extend(edges);
                                remove_slot_if_any(&mut guard);
                                delivery = RespDelivery::PutToStreamPipe(stream_pipe, to_put);
                                (true, None, guard.env.stack.len() as u32, None)
                            } else {
                                (
                                    false,
                                    Some("Target stream pipe is no longer in that stack slot.".to_string()),
                                    guard.env.stack.len() as u32,
                                    None,
                                )
                            }
                        }
                        "room" => {
                            let mut writes = Vec::new();
                            let (wid, _pipe, _created, _added, _w) = ensure_group_weave_locked(
                                &self.db_path,
                                &keys,
                                &mut guard,
                                &dest_id,
                                None,
                                &mut writes,
                            );
                            remove_slot_if_any(&mut guard);
                            if let Some((out_cap, msg_item)) =
                                append_outbound_item_to_weave(&self.db_path, &mut guard, &wid, resp_item)
                            {
                                let items = with_relation_edges(msg_item);
                                delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                            } else {
                                delivery = RespDelivery::LocalOnly(wid.clone());
                            }
                            (true, None, guard.env.stack.len() as u32, Some(wid))
                        }
                        "dm" => {
                            let target_wid = guard
                                .weaves
                                .values()
                                .find(|w| {
                                    w.kind == WeaveKind::Peer
                                        && (w.summary.weave_id == dest_id
                                            || w.peer_root.as_deref() == Some(dest_id.as_str()))
                                })
                                .map(|w| w.summary.weave_id.clone());
                            if let Some(wid) = target_wid {
                                remove_slot_if_any(&mut guard);
                                if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                    &self.db_path,
                                    &mut guard,
                                    &wid,
                                    resp_item,
                                ) {
                                    let items = with_relation_edges(msg_item);
                                    delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                                } else {
                                    delivery = RespDelivery::LocalOnly(wid.clone());
                                }
                                (true, None, guard.env.stack.len() as u32, Some(wid))
                            } else {
                                (
                                    false,
                                    Some("No 1:1 DM weave open with this author yet.".to_string()),
                                    guard.env.stack.len() as u32,
                                    None,
                                )
                            }
                        }
                        _ => {
                            let wid = dest_id.clone();
                            let custom_tx = guard
                                .weaves
                                .get(&wid)
                                .filter(|w| w.kind == WeaveKind::Custom && w.summary.has_local_input)
                                .and_then(|w| w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()));
                            let writable = guard
                                .weaves
                                .get(&wid)
                                .is_some_and(|w| w.summary.has_local_input);
                            if !writable {
                                (
                                    false,
                                    Some("Selected weave does not accept local input.".to_string()),
                                    guard.env.stack.len() as u32,
                                    None,
                                )
                            } else if let Some(tx) = custom_tx {
                                remove_slot_if_any(&mut guard);
                                delivery = RespDelivery::DirectToCustomWeave(tx, resp_item);
                                (true, None, guard.env.stack.len() as u32, Some(wid))
                            } else {
                                remove_slot_if_any(&mut guard);
                                if let Some((out_cap, msg_item)) = append_outbound_item_to_weave(
                                    &self.db_path,
                                    &mut guard,
                                    &wid,
                                    resp_item,
                                ) {
                                    let items = with_relation_edges(msg_item);
                                    delivery = RespDelivery::StreamWrite(peer_assoc, out_cap, items);
                                } else {
                                    delivery = RespDelivery::LocalOnly(wid.clone());
                                }
                                (true, None, guard.env.stack.len() as u32, Some(wid))
                            }
                        }
                    }
                }
            }
        };

        match delivery {
            RespDelivery::None => {}
            RespDelivery::DirectToCustomWeave(tx, item) => {
                let _ = tx.send(item);
            }
            RespDelivery::StreamWrite(peer_assoc, out_cap, items) => {
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, items)]);
            }
            RespDelivery::PutToStreamPipe(Item::StreamIn(pipe), items) => {
                block_on_tokio(async move {
                    for it in items {
                        let _ = pipe.put(it).into_future().await;
                    }
                });
            }
            RespDelivery::PutToStreamPipe(_, _) => {}
            RespDelivery::LocalOnly(wid) => {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }
        }

        if ok {
            self.host.on_event(NodeEvent::StackChanged { depth });
            if let Some(wid) = touched_wid {
                self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
            }
        }
        EvalOutcome {
            ok,
            error_message,
            stack_depth: depth,
        }
    }

    /// Loads all trusted `responds_to` responses and `cites` backlinks for `target_id`.
    pub fn inspect_item_relations(&self, target_id: String) -> ItemRelationsView {
        let db_names = load_subverse_identity_names(&self.db_path);
        let rel_counts = load_relation_counts(&self.db_path);
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names(db_names, &guard);

        let target_title = mapper::lookup_item_in_store(&self.db_path, &target_id)
            .and_then(|it| extract_assoc_entries(&it))
            .and_then(|e| {
                e.get("title")
                    .or_else(|| e.get("caption"))
                    .or_else(|| e.get("name"))
                    .or_else(|| e.get("summary"))
                    .and_then(item_as_str)
            })
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| target_id.clone());

        let (resp_items, cite_items) =
            query_item_relations(&self.db_path, &target_id, &guard.weaves);

        let db_path = &self.db_path;
        let map_vec = |items: Vec<Item>, prefix: &str, g: &mut SessionInner| -> Vec<WeaveItem> {
            items
                .into_iter()
                .enumerate()
                .map(|(idx, it)| {
                    let SessionInner {
                        ref mut handles,
                        ref mut next_handle_seq,
                        ref handoff_labels,
                        ref intro_statuses,
                        ref subverse_module_ns,
                        ..
                    } = *g;
                    let mut builder = ArenaBuilder {
                        db_path,
                        nodes: Vec::new(),
                        handle_registry: handles,
                        next_handle_seq,
                        stack_items: &stack_snapshot,
                        handoff_labels,
                        local_identities: &local_ids,
                        author_names: &author_names,
                        intro_statuses,
                        relation_counts: &rel_counts,
                        shallow_drilldown: false,
                        is_tos_slot: false,
                        subverse_ns: subverse_module_ns.as_deref(),
                    };
                    let rid = mapper::canonical_target_id_for_item(&it)
                        .unwrap_or_else(|| format!("{prefix}_{idx}"));
                    WeaveItem {
                        id: rid,
                        content: builder.build_tree(&it, true),
                    }
                })
                .collect()
        };

        let responses = map_vec(resp_items, "resp", &mut guard);
        let cited_by = map_vec(cite_items, "cite", &mut guard);

        ItemRelationsView {
            target_id,
            target_title,
            responses,
            cited_by,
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

        let keys = self.keys_snapshot();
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
                    if keys.provisioned {
                        queue_weave_persist(&keys, &mut guard, &weave_id, &mut writes);
                    }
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

        let db_names = load_subverse_identity_names(&self.db_path);
        let (notify_dict, identity, title, category, is_anon, sample_items, author_names) = {
            let guard = self.inner.lock().unwrap();
            let local_ids = local_identity_list(&guard);
            let author_names = build_known_author_names(db_names, &guard);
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
                author_names,
            )
        };

        let net = self.host.network_state();
        let pow = self.host.power_state();
        let total_tested = sample_items.len() as u32;
        let mut matched_count = 0u32;

        for item in &sample_items {
            let e_opt = extract_assoc_entries(item);
            let aid = e_opt
                .as_ref()
                .and_then(|e| e.get("author_id").and_then(item_as_str))
                .unwrap_or_default();
            let wire_fb = e_opt.as_ref().and_then(|e| {
                e.get("author_name")
                    .or_else(|| e.get("author"))
                    .or_else(|| e.get("sender"))
                    .and_then(item_as_str)
            });
            let resolved = resolve_author_name_from_map(&author_names, &aid, wire_fb.as_deref());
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
                resolved.as_deref(),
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
        let before = self.inner.lock().unwrap().total_notifications_emitted;
        self.wake_mesh_worker();
        let clamped_ms = wait_ms.clamp(250, 15_000);
        block_on_tokio(tokio::time::sleep(Duration::from_millis(clamped_ms)));
        let after = self.inner.lock().unwrap().total_notifications_emitted;
        after.saturating_sub(before) as u32
    }

    pub fn set_persona_anonymous(&self, weave_id: String, anonymous: bool) {
        let keys = self.keys_snapshot();
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            let mut w_writes = Vec::new();
            if let Some(w) = guard.weaves.get_mut(&weave_id) {
                w.summary.is_anonymous = anonymous;
                if keys.provisioned {
                    queue_weave_persist(&keys, &mut guard, &weave_id, &mut w_writes);
                }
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
        let keys = self.keys_snapshot();
        let (peer_assoc, writes) = {
            let mut guard = self.inner.lock().unwrap();
            guard.shipping_address = address;
            let mut w = Vec::new();
            if keys.provisioned {
                let item = build_settings_item(&guard.shipping_address, &guard.saved_relays);
                queue_role_write(&keys, &mut guard, "settings", item, &mut w);
            }
            (guard.peer_assoc.clone(), w)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
    }

    pub fn weave_items(&self, weave_id: String) -> Vec<WeaveItem> {
        let db_names = load_subverse_identity_names(&self.db_path);
        let rel_counts = load_relation_counts(&self.db_path);
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names(db_names, &guard);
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
                    ref intro_statuses,
                    ref subverse_module_ns,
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
                    author_names: &author_names,
                    intro_statuses,
                    relation_counts: &rel_counts,
                    shallow_drilldown: false,
                    is_tos_slot: false,
                    subverse_ns: subverse_module_ns.as_deref(),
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
        let db_names = load_subverse_identity_names(&self.db_path);
        let rel_counts = load_relation_counts(&self.db_path);
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names(db_names, &guard);
        let target = stack_snapshot.get(index as usize)?.clone();
        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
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
            author_names: &author_names,
            intro_statuses,
            relation_counts: &rel_counts,
            shallow_drilldown: true,
            is_tos_slot: index == 0,
            subverse_ns: subverse_module_ns.as_deref(),
        };
        Some(builder.build_tree(&target, true))
    }

    /// Inspects any handle (`h_...`) or canonical `GraphStore` id (`doc_...`, `aud_...`, `msg_...`),
    /// unwrapping `Message.content` when pointing at an embedded `Document` or matching inner item id.
    pub fn inspect_item_by_handle_or_id(&self, handle_or_id: String) -> Option<UiTree> {
        let db_names = load_subverse_identity_names(&self.db_path);
        let rel_counts = load_relation_counts(&self.db_path);
        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names(db_names, &guard);

        let base_key = handle_or_id.split('#').next().unwrap_or(&handle_or_id);
        let raw = guard
            .handles
            .get(&handle_or_id)
            .cloned()
            .or_else(|| {
                (base_key != handle_or_id)
                    .then(|| guard.handles.get(base_key).cloned())
                    .flatten()
            })
            .or_else(|| mapper::lookup_item_in_store(&self.db_path, &handle_or_id))
            .or_else(|| {
                (base_key != handle_or_id)
                    .then(|| mapper::lookup_item_in_store(&self.db_path, base_key))
                    .flatten()
            })?;

        let target = if let Some(entries) = extract_assoc_entries(&raw) {
            let outer_type = entries
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default()
                .to_lowercase();
            let outer_id = entries.get("id").and_then(item_as_str).unwrap_or_default();
            if matches!(outer_type.as_str(), "message" | "chatmessage") {
                if let Some(content) = entries
                    .get("content")
                    .or_else(|| entries.get("payload"))
                    .or_else(|| entries.get("text"))
                {
                    if let Some(inner_entries) = extract_assoc_entries(content) {
                        let inner_type = inner_entries
                            .get("type")
                            .and_then(item_as_str)
                            .unwrap_or_default()
                            .to_lowercase();
                        let inner_matches =
                            mapper::canonical_target_id_for_entries(&inner_entries)
                                .is_some_and(|cid| cid == handle_or_id);
                        if matches!(
                            inner_type.as_str(),
                            "document" | "documentsummary" | "article" | "blogpost"
                        ) || (inner_matches && outer_id != handle_or_id)
                        {
                            content.clone()
                        } else {
                            raw
                        }
                    } else {
                        raw
                    }
                } else {
                    raw
                }
            } else {
                raw
            }
        } else {
            raw
        };

        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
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
            author_names: &author_names,
            intro_statuses,
            relation_counts: &rel_counts,
            shallow_drilldown: false,
            is_tos_slot: false,
            subverse_ns: subverse_module_ns.as_deref(),
        };
        Some(builder.build_tree(&target, true))
    }

    /// Formats a Stack slot as a Markdown `![caption](subverse:<id>)` embed or
    /// `[title](subverse:<id>)` citation snippet for the Markdown Document Composer.
    pub fn stack_slot_markdown_snippet(&self, index: u32) -> Option<String> {
        let guard = self.inner.lock().unwrap();
        let stack_vec = stack_to_vec(&guard.env);
        let item = stack_vec.get(index as usize)?;
        let entries = extract_assoc_entries(item)?;
        let id = mapper::canonical_target_id_for_entries(&entries)
            .or_else(|| {
                entries
                    .get("doc_stream_id")
                    .or_else(|| entries.get("blob_stream_id"))
                    .or_else(|| entries.get("stream_id"))
                    .and_then(mapper::resolve_stream_id_field)
            })
            .filter(|s| !s.trim().is_empty())?;
        let type_name = entries
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_else(|| "Item".to_string());
        let raw_label = entries
            .get("title")
            .or_else(|| entries.get("caption"))
            .or_else(|| entries.get("alt"))
            .or_else(|| entries.get("name"))
            .or_else(|| entries.get("file_name"))
            .or_else(|| entries.get("summary"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| type_name.clone());
        let clean_label: String = raw_label
            .chars()
            .filter(|&c| c != '[' && c != ']' && c != '\n' && c != '\r')
            .collect();
        let label = if clean_label.trim().is_empty() {
            "item"
        } else {
            clean_label.trim()
        };
        let lower = type_name.to_lowercase();
        if matches!(lower.as_str(), "image" | "photo" | "audio" | "voicenote" | "voice") {
            Some(format!("![{label}](subverse:{id})"))
        } else {
            Some(format!("[{label}](subverse:{id})"))
        }
    }

    /// Renders a transient Markdown document draft (`UiTree`) for the composer's live split preview,
    /// resolving any referenced `subverse:<id>` media/citations from the current Stack or GraphStore.
    pub fn preview_markdown_draft(
        &self,
        title: String,
        summary: String,
        markdown_body: String,
    ) -> UiTree {
        let db_names = load_subverse_identity_names(&self.db_path);
        let rel_counts = load_relation_counts(&self.db_path);
        let keys = self.keys_snapshot();
        let (media_refs, citation_refs) =
            markdown_doc::extract_subverse_refs_from_markdown(&markdown_body);

        let mut guard = self.inner.lock().unwrap();
        let stack_snapshot = stack_to_vec(&guard.env);
        let local_ids = local_identity_list(&guard);
        let author_names = build_known_author_names(db_names, &guard);
        let author_id = keys.root_address.clone();
        let author_label = if !guard.public_identity.display_name.trim().is_empty()
            && guard.public_identity.display_name != guard.device_name
        {
            guard.public_identity.display_name.clone()
        } else if !author_id.is_empty() {
            author_id.clone()
        } else {
            "You".to_string()
        };

        let resolve_ref = |target_ref: &str| -> Option<Item> {
            let matches = |it: &Item| -> bool {
                let Some(e) = extract_assoc_entries(it) else {
                    return false;
                };
                let id_ok = e
                    .get("id")
                    .or_else(|| e.get("doc_id"))
                    .or_else(|| e.get("audio_id"))
                    .and_then(item_as_str)
                    .is_some_and(|s| s == target_ref);
                let sid_ok = e
                    .get("blob_stream_id")
                    .or_else(|| e.get("doc_stream_id"))
                    .or_else(|| e.get("stream_id"))
                    .and_then(mapper::resolve_stream_id_field)
                    .is_some_and(|s| s == target_ref);
                id_ok || sid_ok
            };
            stack_snapshot
                .iter()
                .find(|it| matches(it))
                .cloned()
                .or_else(|| guard.handles.values().find(|it| matches(it)).cloned())
                .or_else(|| mapper::lookup_item_in_store(&self.db_path, target_ref))
        };

        let mut attachments = Vec::new();
        let mut hero_image = None;
        for r in &media_refs {
            if let Some(it) = resolve_ref(r) {
                if hero_image.is_none()
                    && extract_assoc_entries(&it)
                        .and_then(|e| e.get("type").and_then(item_as_str))
                        .is_some_and(|t| {
                            t.eq_ignore_ascii_case("image") || t.eq_ignore_ascii_case("photo")
                        })
                {
                    hero_image = Some(it.clone());
                }
                attachments.push(it);
            }
        }
        let mut citations = Vec::new();
        for c in &citation_refs {
            if let Some(it) = resolve_ref(c) {
                if let Ok(ref_item) = build_item_ref_from_item(&it, &author_id) {
                    citations.push(ref_item);
                }
            }
        }

        let clean_title = if title.trim().is_empty() {
            "Untitled Document".to_string()
        } else {
            title.trim().to_string()
        };
        let auto_summary = if summary.trim().is_empty() {
            markdown_doc::summarize_markdown_excerpt(&markdown_body, 180)
        } else {
            summary.trim().to_string()
        };
        let read_mins = markdown_doc::estimate_reading_time_mins(&markdown_body) as i64;
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("Document")),
            (fit!("id"), fit!("draft_preview")),
            (fit!("title"), clean_title.fit()),
            (fit!("summary"), auto_summary.fit()),
            (fit!("format"), fit!("markdown")),
            (fit!("body"), markdown_body.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("author"), author_label.fit()),
            (fit!("published_at"), Item::Int(now_epoch_ms())),
            (fit!("reading_time_mins"), Item::Int(read_mins)),
            (fit!("attachments"), List::derive_iter(attachments).fit()),
            (fit!("citations"), List::derive_iter(citations).fit()),
        ];
        if let Some(hero) = hero_image {
            pairs.push((fit!("hero_image"), hero));
        }
        let draft_item: Item = assoc::Association::derive_iter(pairs).fit();

        let SessionInner {
            ref mut handles,
            ref mut next_handle_seq,
            ref handoff_labels,
            ref intro_statuses,
            ref subverse_module_ns,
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
            author_names: &author_names,
            intro_statuses,
            relation_counts: &rel_counts,
            shallow_drilldown: false,
            is_tos_slot: false,
            subverse_ns: subverse_module_ns.as_deref(),
        };
        builder.build_tree(&draft_item, false)
    }

    pub fn suggested_words(&self, weave_id: String) -> Vec<SuggestedWord> {
        let guard = self.inner.lock().unwrap();
        word_help::suggest_words_for_draft(
            &guard.env,
            &weave_id,
            "",
            guard.subverse_module_ns.as_deref(),
            &guard.mru_words,
        )
        .words
    }

    pub fn suggest_words_for_draft(
        &self,
        weave_id: String,
        draft_before_cursor: String,
    ) -> WordSuggestionsResult {
        let guard = self.inner.lock().unwrap();
        word_help::suggest_words_for_draft(
            &guard.env,
            &weave_id,
            &draft_before_cursor,
            guard.subverse_module_ns.as_deref(),
            &guard.mru_words,
        )
    }

    pub fn complete_kcats_token(
        &self,
        weave_id: String,
        prefix: String,
        draft_before_cursor: String,
    ) -> Vec<WordCompletion> {
        let guard = self.inner.lock().unwrap();
        word_help::complete_token(
            &guard.env,
            &prefix,
            &draft_before_cursor,
            &weave_id,
            guard.subverse_module_ns.as_deref(),
            &guard.mru_words,
        )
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
        let _ = &weave_id;
        let trimmed = code.trim();
        if trimmed.is_empty() {
            let depth = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            };
        }

        let _eval_guard = self.eval_lock.lock().unwrap();
        let mut env_val = {
            let guard = self.inner.lock().unwrap();
            guard.env.clone()
        };
        let program_with_handler = format!("{trimmed} handle");
        let parse_res = serialize::parse_input(&mut env_val, program_with_handler);

        let (outcome, peer_assoc_out, msg_writes, updated_weaves) = match parse_res {
            Ok(_) => {
                env_val = eval_with_scoped_db(&self.db_path, env_val);

                // Unwrap top-of-stack Subverse axiom errors cleanly while preserving restored inputs
                let mut unwrapped_subverse_err: Option<String> = None;
                if let Some(Item::Error(err)) = env_val.stack.front().cloned() {
                    let is_subverse = err
                        .data
                        .get(&fit!("asked"))
                        .and_then(|v| match v {
                            Item::List(l) => l.front().and_then(item_as_str),
                            _ => None,
                        })
                        .is_some_and(|s| s == "subverse");
                    if is_subverse {
                        let reason = err
                            .data
                            .get(&fit!("reason"))
                            .and_then(item_as_str)
                            .unwrap_or_else(|| format!("{err:?}"));
                        env_val.stack.pop_front();
                        unwrapped_subverse_err = Some(reason);
                    }
                }

                let mut guard = self.inner.lock().unwrap();
                guard.env = env_val;
                if unwrapped_subverse_err.is_none()
                    && !matches!(guard.env.stack.front(), Some(Item::Error(_)))
                {
                    for canonical in word_help::extract_recognized_words(&guard.env, trimmed) {
                        if let Some(pos) = guard.mru_words.iter().position(|x| x == &canonical) {
                            guard.mru_words.remove(pos);
                        }
                        guard.mru_words.insert(0, canonical);
                    }
                    guard.mru_words.truncate(32);
                }
                guard.history.push(HistoryEntry {
                    action_label: "Eval".to_string(),
                    kcats_source: trimmed.to_string(),
                });

                if let Some(job_err) = unwrapped_subverse_err {
                    let depth = guard.env.stack.len() as u32;
                    let peer_assoc = guard.peer_assoc.clone();
                    (
                        EvalOutcome {
                            ok: false,
                            error_message: Some(job_err),
                            stack_depth: depth,
                        },
                        peer_assoc,
                        Vec::new(),
                        Vec::new(),
                    )
                } else {
                    // Drain any items sent into weave local-input Handoff pipes via `📮`!
                    let (touched, writes) = drain_weave_receivers(&self.db_path, &mut guard);
                    let err_msg = match guard.env.stack.front() {
                        Some(Item::Error(e)) => Some(format!("{e:?}")),
                        _ => None,
                    };
                    let depth = guard.env.stack.len() as u32;
                    let peer_assoc = guard.peer_assoc.clone();
                    (
                        EvalOutcome {
                            ok: err_msg.is_none(),
                            error_message: err_msg,
                            stack_depth: depth,
                        },
                        peer_assoc,
                        writes,
                        touched,
                    )
                }
            }
            Err(e) => {
                let depth = env_val.stack.len() as u32;
                let mut guard = self.inner.lock().unwrap();
                guard.env = env_val;
                let peer_assoc = guard.peer_assoc.clone();
                (
                    EvalOutcome {
                        ok: false,
                        error_message: Some(format!("{e:?}")),
                        stack_depth: depth,
                    },
                    peer_assoc,
                    Vec::new(),
                    Vec::new(),
                )
            }
        };

        flush_pending_writes_sync(&peer_assoc_out, msg_writes);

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
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, with_relation_edges(msg_item))]);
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
                flush_pending_writes_sync(&peer_assoc, vec![(out_cap, with_relation_edges(msg_item))]);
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

    pub fn put_into(&self, value_idx: u32, container_idx: u32) -> EvalOutcome {
        let (prep_outcome, pre_stack_opt) = {
            let mut guard = self.inner.lock().unwrap();
            let v_i = value_idx as usize;
            let c_i = container_idx as usize;
            let mut vec = stack_to_vec(&guard.env);
            let depth = vec.len() as u32;
            if v_i >= vec.len() || c_i >= vec.len() || v_i == c_i {
                (Err("Invalid stack slot.".to_string()), None)
            } else {
                let val = vec[v_i].clone();
                let container = vec[c_i].clone();
                if !mapper::is_put_target(&container) {
                    (
                        Err(
                            "Target stack item is not a writable stream, pipe, or receptacle."
                                .to_string(),
                        ),
                        None,
                    )
                } else if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && is_non_stream_pipe(&val)
                {
                    (
                        Err("Local pipes cannot be put into a stream or channel pipe.".to_string()),
                        None,
                    )
                } else if matches!(container, Item::StreamIn(_) | Item::Handoff(_))
                    && !axiom::is_truthy(&val)
                {
                    (
                        Err(
                            "Empty value (🔳 / \"\") cannot be appended by drag-and-drop (use 📮 in REPL to close a pipe)."
                                .to_string(),
                        ),
                        None,
                    )
                } else {
                    let val_res = if matches!(container, Item::StreamIn(_))
                        && matches!(val, Item::StreamIn(_))
                    {
                        serialize_for_conversation(val)
                    } else {
                        Ok(val)
                    };
                    match val_res {
                        Ok(val_to_put) => {
                            let pre_stack = guard.env.stack.clone();
                            if v_i > c_i {
                                vec.remove(v_i);
                                vec.remove(c_i);
                            } else {
                                vec.remove(c_i);
                                vec.remove(v_i);
                            }
                            vec.insert(0, container);
                            vec.insert(0, val_to_put);
                            set_stack_from_vec(&mut guard.env, vec);
                            (Ok(depth), Some(pre_stack))
                        }
                        Err(msg) => (Err(msg), None),
                    }
                }
            }
        };

        match prep_outcome {
            Err(msg) => {
                let depth = self.inner.lock().unwrap().env.stack.len() as u32;
                EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                }
            }
            Ok(_) => {
                let pending_edges = {
                    let guard = self.inner.lock().unwrap();
                    let stack_vec = stack_to_vec(&guard.env);
                    match (stack_vec.first(), stack_vec.get(1)) {
                        (Some(v), Some(Item::StreamIn(_))) => extract_relation_edges_from_item(v),
                        _ => Vec::new(),
                    }
                };
                let outcome = self.eval_kcats("workspace".to_string(), "📮".to_string());
                if !outcome.ok {
                    if let Some(pre_stack) = pre_stack_opt {
                        let depth = {
                            let mut guard = self.inner.lock().unwrap();
                            guard.env.stack = pre_stack;
                            guard.env.stack.len() as u32
                        };
                        self.host.on_event(NodeEvent::StackChanged { depth });
                        return EvalOutcome {
                            ok: false,
                            error_message: outcome.error_message,
                            stack_depth: depth,
                        };
                    }
                } else if !pending_edges.is_empty() {
                    let target_pipe = self.inner.lock().unwrap().env.stack.front().cloned();
                    if let Some(Item::StreamIn(pipe)) = target_pipe {
                        block_on_tokio(async move {
                            for edge in pending_edges {
                                let _ = pipe.put(edge).into_future().await;
                            }
                        });
                    }
                }
                outcome
            }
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
            let sender_id = weave.summary.weave_id.clone();
            let sender_name = weave.summary.title.clone();
            let rcpt_ts = now_epoch_ms();
            weave.items.push(WeaveRecord {
                id: rcpt_id,
                sent_at: rcpt_ts,
                item: make_message_item(
                    &sender_id,
                    &sender_name,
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

    pub fn onboarding_status(&self) -> OnboardingStatus {
        let guard = self.inner.lock().unwrap();
        build_onboarding_status_snapshot(&guard)
    }

    pub fn record_user_entropy(&self, event_bytes: Vec<u8>, timestamp_nanos: u64) -> OnboardingStatus {
        let mut guard = self.inner.lock().unwrap();
        guard
            .entropy_collector
            .record_event(&event_bytes, timestamp_nanos);
        build_onboarding_status_snapshot(&guard)
    }

    pub fn suggest_mnemonic_words(&self, prefix: String, limit: u32) -> Vec<String> {
        seed::suggest_bip39_words(&prefix, limit as usize)
    }

    pub fn generate_onboarding_seed(&self) -> EvalOutcome {
        let host_ent = self.host.os_entropy(32);
        let depth = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let ent128 = match seed::extract_bip39_entropy_128(
                &host_ent,
                &guard.entropy_collector,
                true,
                &guard.device_name,
            ) {
                Ok(e) => e,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            };
            let quiz_rng = match seed::os_csprng_32() {
                Ok(r) => r,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
            };
            let idx_a = (quiz_rng[0] as u32) % 12;
            let mut idx_b = (quiz_rng[1] as u32) % 11;
            if idx_b >= idx_a {
                idx_b += 1;
            }
            let (quiz_index_a, quiz_index_b) = if idx_a < idx_b {
                (idx_a, idx_b)
            } else {
                (idx_b, idx_a)
            };

            let words = seed::entropy_to_mnemonic_12(&*ent128);
            let bip39_seed = seed::mnemonic_to_bip39_seed(&words, "");
            let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
            guard.onboarding = OnboardingInternalStage::AwaitingBackup(Box::new(
                EphemeralOnboardingSeed {
                    words: (*words).clone(),
                    master_seed: *master_seed,
                    quiz_index_a,
                    quiz_index_b,
                },
            ));
            guard.entropy_collector.reset();
            d
        };
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn confirm_seed_backup(&self, word_a: String, word_b: String) -> EvalOutcome {
        let (master_seed, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let OnboardingInternalStage::AwaitingBackup(ref eph) = guard.onboarding else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No pending seed backup to confirm.".to_string()),
                    stack_depth: d,
                };
            };
            let exp_a = &eph.words[eph.quiz_index_a as usize];
            let exp_b = &eph.words[eph.quiz_index_b as usize];
            if !word_a.trim().eq_ignore_ascii_case(exp_a)
                || !word_b.trim().eq_ignore_ascii_case(exp_b)
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!(
                        "Word #{} or Word #{} didn't match — go back to view your 12 words, or confirm below if you accept starting over.",
                        eph.quiz_index_a + 1,
                        eph.quiz_index_b + 1
                    )),
                    stack_depth: d,
                };
            }
            let ms = Zeroizing::new(eph.master_seed);
            // Immediately zeroize and drop EphemeralOnboardingSeed (`words` + `master_seed`)
            guard.onboarding = OnboardingInternalStage::Unprovisioned;
            (ms, d)
        };

        self.finalize_pending_seed_backup(master_seed, depth)
    }

    pub fn skip_seed_backup_accepting_risk(&self) -> EvalOutcome {
        let (master_seed, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let OnboardingInternalStage::AwaitingBackup(ref eph) = guard.onboarding else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No pending seed backup to skip.".to_string()),
                    stack_depth: d,
                };
            };
            let ms = Zeroizing::new(eph.master_seed);
            // Immediately zeroize and drop EphemeralOnboardingSeed (`words` + `master_seed`)
            guard.onboarding = OnboardingInternalStage::Unprovisioned;
            (ms, d)
        };

        self.finalize_pending_seed_backup(master_seed, depth)
    }

    pub fn restore_from_mnemonic(&self, phrase: String, passphrase: String) -> EvalOutcome {
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        let (words, _ent) = match seed::validate_and_decode_mnemonic_12(&phrase) {
            Ok(pair) => pair,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        // Restoring an existing 12-word phrase marks `profile_completed = true` and `publish_default_if_empty = false`
        // so the restored device never writes a competing genesis chunk that could fork an existing `root` stream
        // before connecting to a relay!
        let drawer = match provision_drawer_from_master_seed(&*master_seed, None, true) {
            Ok(dr) => dr,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        drop(master_seed);

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        let r_spec = assoc::Association::derive_iter([
            (fit!("id"), drawer.root_address.clone().fit()),
            (fit!("root-id"), drawer.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), drawer.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(1500)),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc, r_spec).into_future());

        if let Err(msg) = save_drawer_state(&self.host, &drawer) {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.activate_provisioned_drawer(&drawer, false, false);
        {
            let k_now = self.keys_snapshot();
            let mut rec_writes = Vec::new();
            let pa = {
                let mut g = self.inner.lock().unwrap();
                maybe_queue_own_vault_device_write(&k_now, &mut g, &mut rec_writes);
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&pa, rec_writes);
        }
        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn parse_vcard_for_profile(&self, vcf_text: String) -> ParsedProfileDraft {
        intro::build_profile_draft_from_vcard(&vcf_text)
    }

    pub fn complete_profile_setup(
        &self,
        display_name: String,
        bio: String,
        checked_fields: Vec<ProfileFieldItem>,
        avatar: Option<AvatarUpload>,
        private_shipping_address: Option<String>,
    ) -> EvalOutcome {
        let clean_name = display_name.trim().to_string();
        let clean_bio = bio.trim().to_string();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if clean_name.is_empty() {
            return EvalOutcome {
                ok: false,
                error_message: Some("Display Name cannot be empty.".to_string()),
                stack_depth: depth,
            };
        }
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity keys have not been provisioned yet.".to_string()),
                stack_depth: depth,
            };
        }
        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        let Some(bundle_item) = serialize::parse(keys.deleg_bundle_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
        else {
            return EvalOutcome {
                ok: false,
                error_message: Some("Corrupt delegation bundle in keystore.".to_string()),
                stack_depth: depth,
            };
        };

        let root_stream = match block_on_tokio(
            kcats_p2p::root_create(peer_assoc.clone(), bundle_item.clone()).into_future(),
        ) {
            Ok(Item::StreamIn(rs)) => rs,
            other => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Failed opening public root stream: {other:?}")),
                    stack_depth: depth,
                };
            }
        };

        let mut avatar_sid_opt: Option<String> = None;
        let mut avatar_bytes_opt: Option<Vec<u8>> = None;
        if let Some(av) = avatar.filter(|a| !a.bytes.is_empty()) {
            let sha_hex = hex::encode(Sha256::digest(&av.bytes));
            let short_sha = &sha_hex[..12];
            let blob_rec = assoc::Association::derive_iter([
                (fit!("type"), fit!("Blob")),
                (fit!("id"), format!("blob_{short_sha}").fit()),
                (fit!("sha256"), sha_hex.clone().fit()),
                (fit!("mime_type"), av.mime_type.clone().fit()),
                (fit!("byte_size"), Item::Int(av.bytes.len() as i64)),
                (fit!("data"), av.bytes.clone().fit()),
            ])
            .fit();
            let img_rec = assoc::Association::derive_iter([
                (fit!("type"), fit!("Image")),
                (fit!("id"), format!("image_{short_sha}").fit()),
                (fit!("name"), av.file_name.clone().fit()),
                (fit!("filename"), av.file_name.clone().fit()),
                (fit!("caption"), format!("{clean_name} avatar").fit()),
                (fit!("width"), Item::Int(av.width as i64)),
                (fit!("height"), Item::Int(av.height as i64)),
                (fit!("byte_size"), Item::Int(av.bytes.len() as i64)),
                (fit!("sha256"), sha_hex.fit()),
                (fit!("author"), clean_name.clone().fit()),
                (fit!("reshare?"), true.fit()),
            ])
            .fit();
            match create_populated_public_script_stream(&peer_assoc, &keys, &[blob_rec, img_rec]) {
                Ok((av_sid, _)) => {
                    avatar_sid_opt = Some(av_sid);
                    avatar_bytes_opt = Some(av.bytes);
                }
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            }
        }

        // Write genesis identity + persona DH + initial delegation ONLY once when root_address is empty!
        if keys.was_fresh_seed && stream_tree_size_in_store(&self.db_path, &keys.root_address) == 0 {
            let genesis_ident: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("SubverseIdentity")),
                (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
                (fit!("name"), clean_name.clone().fit()),
                (fit!("display_name"), clean_name.clone().fit()),
                (fit!("address"), keys.root_address.clone().fit()),
                (fit!("status"), fit!("active")),
                (fit!("updated_at_ms"), Item::Int(0)),
                (fit!("public_profile_stream"), keys.root_address.clone().fit()),
            ])
            .fit();
            let _ = block_on_tokio(root_stream.put(genesis_ident).into_future());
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
        }

        // Mutable profile edits go into THIS device's own unencrypted public script-signed `profile(slot)` stream
        // so editing profile offline on multiple devices NEVER forks `root_address`!
        let profile_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
        let lock_item = serialize::parse(keys.deleg_lock_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "missing deleg_lock_edn".to_string());
        let signer_item = serialize::parse(keys.deleg_signer_edn.clone())
            .ok()
            .and_then(|mut l| l.pop_front())
            .ok_or_else(|| "missing deleg_signer_edn".to_string());
        let profile_stream = match (lock_item, signer_item) {
            (Ok(l), Ok(s)) => {
                let p_opts = assoc::Association::derive_iter([
                    (fit!("id"), profile_sid.clone().fit()),
                    (fit!("encrypted"), false.fit()),
                    (fit!("share"), true.fit()),
                    (fit!("provide"), true.fit()),
                    (fit!("lock"), l),
                    (fit!("signer"), s),
                    (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
                    (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
                ])
                .fit();
                match block_on_tokio(kcats_p2p::stream_open(peer_assoc.clone(), p_opts).into_future()) {
                    Ok(Item::StreamIn(ps)) => ps,
                    other => {
                        return EvalOutcome {
                            ok: false,
                            error_message: Some(format!("Failed opening public profile stream: {other:?}")),
                            stack_depth: depth,
                        };
                    }
                }
            }
            _ => root_stream.clone(),
        };

        let updated_ts = now_epoch_ms();
        let mut ident_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("SubverseIdentity")),
            (fit!("id"), format!("subverse_{}", keys.root_address).fit()),
            (fit!("name"), clean_name.clone().fit()),
            (fit!("display_name"), clean_name.clone().fit()),
            (fit!("address"), keys.root_address.clone().fit()),
            (fit!("status"), fit!("active")),
            (fit!("updated_at_ms"), Item::Int(updated_ts)),
            (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
            (fit!("public_profile_stream"), profile_sid.fit()),
        ];
        if !clean_bio.is_empty() {
            ident_pairs.push((fit!("bio"), clean_bio.clone().fit()));
        }
        if let Some(ref av_sid) = avatar_sid_opt {
            ident_pairs.push((fit!("avatar_stream"), av_sid.clone().fit()));
        }
        let ident_item = assoc::Association::derive_iter(ident_pairs).fit();
        if let Err(e) = block_on_tokio(profile_stream.put(ident_item).into_future()) {
            return EvalOutcome {
                ok: false,
                error_message: Some(format!("Failed writing SubverseIdentity: {e:?}")),
                stack_depth: depth,
            };
        }

        let vcf_text = intro::checked_fields_to_vcard(&clean_name, &clean_bio, &checked_fields);
        let parsed_vcf = vcard::parse_vcard_to_graph(&vcf_text);
        for ev in &parsed_vcf.all_graph_events {
            let _ = block_on_tokio(profile_stream.put(ev.clone()).into_future());
        }
        if let Some(first_person) = parsed_vcf.primary_persons.first() {
            if let Some(pe) = extract_assoc_entries(first_person) {
                if let Some(pid) = pe.get("id").and_then(item_as_str) {
                    let link_edge = assoc::Association::derive_iter([
                        (fit!("source_id"), pid.fit()),
                        (fit!("relation"), fit!("identifies_as")),
                        (
                            fit!("target_id"),
                            format!("subverse_{}", keys.root_address).fit(),
                        ),
                    ])
                    .fit();
                    let _ = block_on_tokio(profile_stream.put(link_edge).into_future());
                }
            }
        }
        let self_arc = {
            let g = self.inner.lock().unwrap();
            g.self_ref.as_ref().and_then(Weak::upgrade)
        };
        if let Some(node_arc) = self_arc {
            block_on_tokio(sync_profile_slots_async(&node_arc));
        }

        let mut vault_writes = Vec::new();
        {
            let mut guard = self.inner.lock().unwrap();
            let (initials, handle) = compute_initials_and_handle(&clean_name);
            guard.public_identity = PublicIdentity {
                address: keys.root_address.clone(),
                display_name: clean_name.clone(),
                handle,
                initials,
                bio: clean_bio,
                avatar_bytes: avatar_bytes_opt.or_else(|| guard.public_identity.avatar_bytes.take()),
            };
            guard.onboarding = OnboardingInternalStage::Ready;

            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_trusted_identity_node_item(&keys.root_address, &clean_name),
                &mut vault_writes,
            );

            if let Some(ship) = private_shipping_address
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                guard.shipping_address = ship;
                let s_item = build_settings_item(&guard.shipping_address, &guard.saved_relays);
                queue_role_write(&keys, &mut guard, "settings", s_item, &mut vault_writes);
            }
            maybe_queue_own_vault_device_write(&keys, &mut guard, &mut vault_writes);
        }
        flush_pending_writes_sync(&peer_assoc, vault_writes);

        if let Some((mut drawer, _)) = load_or_migrate_drawer_state(&self.host) {
            drawer.profile_completed = true;
            let _ = save_drawer_state(&self.host, &drawer);
        }

        self.host.on_event(NodeEvent::OnboardingChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn qr_intro_status(&self) -> QrIntroStage {
        self.inner.lock().unwrap().qr_session.stage.clone()
    }

    pub fn cancel_qr_introduction(&self) {
        {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut sk) = guard.qr_session.secret_k.take() {
                sk.zeroize();
            }
            guard.qr_session = ActiveQrSession::default();
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
    }

    pub fn start_qr_introduction(&self) -> QrIntroStage {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return QrIntroStage::Failed {
                message: "Complete Getting Started key setup before introducing contacts."
                    .to_string(),
            };
        }
        let secret_k = match seed::os_csprng_32() {
            Ok(sk) => *sk,
            Err(msg) => return QrIntroStage::Failed { message: msg },
        };
        let session_id = hex::encode(&secret_k[..8]);
        let expires_at_ms = now_epoch_ms() + intro::QR_TTL_MS;

        let mesh = self.peer_mesh_status();
        let mut dial_hints: Vec<String> = Vec::new();
        {
            let g = self.inner.lock().unwrap();
            if let Some(r) = g.saved_relays.first() {
                dial_hints.push(r.clone());
            }
        }
        for addr in &mesh.listen_addrs {
            if dial_hints.len() >= 2 {
                break;
            }
            if addr.contains("/p2p-circuit") {
                dial_hints.push(addr.clone());
            } else if !mesh.peer_id.is_empty() && !addr.contains("/p2p/") {
                dial_hints.push(format!("{addr}/p2p/{}", mesh.peer_id));
            } else {
                dial_hints.push(addr.clone());
            }
        }

        let qr_payload = intro::encode_qr_payload(
            &keys.root_id_bytes,
            &keys.dh_public,
            &secret_k,
            &dial_hints,
        );
        let stage = QrIntroStage::WaitingForScan {
            session_id: session_id.clone(),
            qr_payload,
            expires_at_ms,
        };

        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut old_sk) = guard.qr_session.secret_k.take() {
                old_sk.zeroize();
            }
            guard.qr_session = ActiveQrSession {
                session_id: session_id.clone(),
                stage: stage.clone(),
                secret_k: Some(secret_k),
                peer_dh_pub: None,
                peer_address: None,
                peer_display_name: None,
                peer_device_slot: None,
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_qr_presenter_watcher(&node_arc, session_id, secret_k);
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
        stage
    }

    pub fn submit_scanned_qr(&self, qr_payload: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Complete Getting Started key setup before scanning an introduction QR."
                        .to_string(),
                ),
                stack_depth: depth,
            };
        }
        let decoded = match intro::decode_qr_payload(&qr_payload) {
            Ok(d) => d,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        if decoded.presenter_root_address == keys.root_address {
            return EvalOutcome {
                ok: false,
                error_message: Some("Cannot scan your own introduction QR code.".to_string()),
                stack_depth: depth,
            };
        }

        let session_id = hex::encode(&decoded.secret_k[..8]);
        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            if let Some(ah) = guard.qr_session.watcher_abort.take() {
                ah.abort();
            }
            if let Some(mut old_sk) = guard.qr_session.secret_k.take() {
                old_sk.zeroize();
            }
            guard.qr_session = ActiveQrSession {
                session_id: session_id.clone(),
                stage: QrIntroStage::Connecting {
                    session_id: session_id.clone(),
                },
                secret_k: None,
                peer_dh_pub: Some(decoded.presenter_dh_pub),
                peer_address: Some(decoded.presenter_root_address.clone()),
                peer_display_name: None,
                peer_device_slot: None,
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };
        self.host.on_event(NodeEvent::QrIntroChanged);

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_qr_scanner_handshake(&node_arc, session_id, decoded);
        }

        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn confirm_qr_introduction(
        &self,
        session_id: String,
        local_name: String,
        can_introduce: bool,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let (peer_assoc, peer_addr, weave_id, self_weak, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            if guard.qr_session.session_id != session_id
                || !matches!(guard.qr_session.stage, QrIntroStage::Confirming { .. })
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No matching QR introduction awaiting confirmation.".to_string()),
                    stack_depth: d,
                };
            }
            let Some(peer_addr) = guard.qr_session.peer_address.clone() else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing peer address in QR session.".to_string()),
                    stack_depth: d,
                };
            };
            let Some(peer_dh) = guard.qr_session.peer_dh_pub else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing peer DH key in QR session.".to_string()),
                    stack_depth: d,
                };
            };
            let eff_name = if local_name.trim().is_empty() {
                guard
                    .qr_session
                    .peer_display_name
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| format!("Peer {}", &peer_addr[..8.min(peer_addr.len())]))
            } else {
                local_name.trim().to_string()
            };

            let peer_slot = guard.qr_session.peer_device_slot.clone();
            let peer_slots: Vec<String> = peer_slot.into_iter().collect();

            let wid = commit_trusted_introduction_locked(
                &self.db_path,
                &keys,
                &mut guard,
                &keys.root_address,
                &peer_addr,
                &peer_dh,
                &peer_slots,
                &eff_name,
                "qr",
                can_introduce,
                &mut writes,
                &mut watchers,
            );

            guard.qr_session.stage = QrIntroStage::Completed {
                peer_address: peer_addr.clone(),
                weave_id: wid.clone(),
            };
            (
                guard.peer_assoc.clone(),
                peer_addr,
                wid,
                guard.self_ref.clone(),
                d,
            )
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_public_profile_watcher(&node_arc, &peer_addr);
        }
        self.host.on_event(NodeEvent::QrIntroChanged);
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn pending_introductions(&self) -> Vec<PendingIntroView> {
        self.inner
            .lock()
            .unwrap()
            .pending_intros
            .values()
            .cloned()
            .collect()
    }

    pub fn accept_introduction(
        &self,
        invite_id: String,
        local_name: String,
        can_introduce: bool,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let mut watchers = Vec::new();
        let (peer_assoc, subject_addr, new_wid, introducer_wid_opt, self_weak, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let Some(view) = guard.pending_intros.remove(&invite_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Introduction invite not found or already handled.".to_string()),
                    stack_depth: d,
                };
            };
            let Some(subject_dh) = guard.pending_intro_dh.remove(&invite_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Missing subject encryption key for introduction.".to_string()),
                    stack_depth: d,
                };
            };
            let subject_slots = guard
                .pending_intro_slots
                .remove(&invite_id)
                .unwrap_or_default();
            guard
                .intro_statuses
                .insert(invite_id.clone(), "accepted".to_string());
            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_intro_decision_item(&invite_id, "accepted"),
                &mut writes,
            );

            let eff_name = if local_name.trim().is_empty() {
                view.subject_display_name.clone()
            } else {
                local_name.trim().to_string()
            };

            let wid = commit_trusted_introduction_locked(
                &self.db_path,
                &keys,
                &mut guard,
                &view.introducer_address,
                &view.subject_address,
                &subject_dh,
                &subject_slots,
                &eff_name,
                "online",
                can_introduce,
                &mut writes,
                &mut watchers,
            );
            let intro_wid = format!(
                "peer:{}",
                &view.introducer_address[..16.min(view.introducer_address.len())]
            );
            let intro_wid_opt = guard.weaves.contains_key(&intro_wid).then_some(intro_wid);
            (
                guard.peer_assoc.clone(),
                view.subject_address,
                wid,
                intro_wid_opt,
                guard.self_ref.clone(),
                d,
            )
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_weave_input_watchers(&node_arc, watchers);
            spawn_weave_local_input_pumps(&node_arc);
            spawn_public_profile_watcher(&node_arc, &subject_addr);
        }
        if let Some(iwid) = introducer_wid_opt {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: iwid });
        }
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id: new_wid });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn ignore_introduction(&self, invite_id: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let mut writes = Vec::new();
        let (peer_assoc, touched_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let view_opt = guard.pending_intros.remove(&invite_id);
            guard.pending_intro_dh.remove(&invite_id);
            guard
                .intro_statuses
                .insert(invite_id.clone(), "ignored".to_string());
            if keys.provisioned {
                queue_role_write(
                    &keys,
                    &mut guard,
                    "contacts",
                    build_intro_decision_item(&invite_id, "ignored"),
                    &mut writes,
                );
            }
            let twid = view_opt.and_then(|v| {
                let wid = format!(
                    "peer:{}",
                    &v.introducer_address[..16.min(v.introducer_address.len())]
                );
                if let Some(w) = guard.weaves.get_mut(&wid) {
                    w.items.retain(|rec| {
                        extract_assoc_entries(&rec.item)
                            .and_then(|me| me.get("content").cloned())
                            .and_then(|c| extract_assoc_entries(&c))
                            .and_then(|ie| ie.get("id").or_else(|| ie.get("invite_id")).and_then(item_as_str))
                            .as_deref()
                            != Some(invite_id.as_str())
                    });
                    Some(wid)
                } else {
                    None
                }
            });
            (guard.peer_assoc.clone(), twid, d)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(wid) = touched_wid {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn contact_provenance(&self, peer_address: String) -> Option<ContactProvenance> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return None;
        }
        let guard = self.inner.lock().unwrap();
        let resolved_addr = guard
            .weaves
            .get(&peer_address)
            .and_then(|w| w.peer_root.clone())
            .unwrap_or(peer_address);
        let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
        if contacts_sids.is_empty() {
            return None;
        }
        let contact_info = guard.contacts.get(&resolved_addr).cloned();
        drop(guard);

        let shared = kcats_db::open_shared_store(&self.db_path).ok()?;
        let store = shared.lock().ok()?;
        let contacts_refs: Vec<&str> = contacts_sids.iter().map(String::as_str).collect();
        let status = store
            .verify_trust_path_multi(&keys.root_address, &resolved_addr, &contacts_refs, 6)
            .ok()?;
        if !status.in_trust_path {
            return None;
        }

        let target_node_id = format!("subverse_{resolved_addr}");
        let mut method = "qr".to_string();
        let mut direct_can_introduce = status.can_introduce;
        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT _stream_id, properties FROM current_edges WHERE target_id = ?1 AND relation = 'introduced' ORDER BY timestamp DESC, id DESC",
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
                        }
                    }
                }
            }
        }

        let display_name = contact_info
            .as_ref()
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| resolved_addr.clone());
        let local_name = status.local_name.unwrap_or_else(|| display_name.clone());
        let introduced_by_address = status.introduced_by.clone();
        let introduced_by_name = introduced_by_address.as_ref().map(|addr| {
            if addr == &keys.root_address {
                "You (in person)".to_string()
            } else {
                self.inner
                    .lock()
                    .unwrap()
                    .contacts
                    .get(addr)
                    .map(|c| c.device_name.clone())
                    .unwrap_or_else(|| format!("Peer {}", &addr[..8.min(addr.len())]))
            }
        });

        Some(ContactProvenance {
            address: resolved_addr,
            display_name,
            local_name,
            method,
            introduced_by_address,
            introduced_by_name,
            hop_depth: status.hop_depth.unwrap_or(1) as u32,
            can_introduce: direct_can_introduce,
        })
    }

    pub fn update_contact_trust(
        &self,
        peer_address: String,
        local_name: String,
        can_introduce: bool,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let Some(prov) = self.contact_provenance(peer_address) else {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Contact not found in trust graph.".to_string()),
                stack_depth: d,
            };
        };
        let target_addr = prov.address.clone();
        let introducer_addr = prov
            .introduced_by_address
            .unwrap_or_else(|| keys.root_address.clone());
        let eff_name = if local_name.trim().is_empty() {
            prov.local_name
        } else {
            local_name.trim().to_string()
        };

        let mut writes = Vec::new();
        let (peer_assoc, touched_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let edge_item = build_introduced_edge_item(
                &introducer_addr,
                &target_addr,
                &prov.method,
                can_introduce,
                &eff_name,
                now_epoch_ms(),
            );
            queue_role_write(&keys, &mut guard, "contacts", edge_item, &mut writes);

            if let Some(c) = guard.contacts.get_mut(&target_addr) {
                c.device_name = eff_name.clone();
                let c_item = build_peer_contact_item(c);
                queue_role_write(&keys, &mut guard, "contacts", c_item, &mut writes);
            }

            let wid = format!("peer:{}", &target_addr[..16.min(target_addr.len())]);
            let twid = if let Some(w) = guard.weaves.get_mut(&wid) {
                w.summary.title = eff_name;
                queue_weave_persist(&keys, &mut guard, &wid, &mut writes);
                Some(wid)
            } else {
                None
            };
            (guard.peer_assoc.clone(), twid, d)
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        if let Some(wid) = touched_wid {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn device_pair_status(&self) -> PairDeviceStage {
        self.inner.lock().unwrap().pair_session.stage.clone()
    }

    pub fn cancel_device_pairing(&self) {
        {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession::default();
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
    }

    pub fn device_delegation_info(&self) -> DeviceDelegationInfo {
        let keys = self.keys_snapshot();
        let vault_len = self.inner.lock().unwrap().vault_devices.len();
        DeviceDelegationInfo {
            root_address: keys.root_address,
            device_slot_hex: keys.device_slot_hex,
            child_hash_b64: encode_b64(&keys.child_hash),
            hop_depth: keys.hop_depth,
            known_device_count: keys.known_device_slots.len().max(vault_len) as u32,
            can_upgrade_to_direct: keys.provisioned
                && (keys.hop_depth > 1 || !keys.supports_chain_delegation),
            supports_chain_delegation: keys.supports_chain_delegation,
        }
    }

    pub fn known_devices(&self) -> Vec<VaultDeviceInfo> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return Vec::new();
        }
        let mut records: HashMap<String, VaultDeviceRecord> = {
            let guard = self.inner.lock().unwrap();
            let mut m = guard.vault_devices.clone();
            if !keys.device_slot_hex.is_empty() && !m.contains_key(&keys.device_slot_hex) {
                m.insert(
                    keys.device_slot_hex.clone(),
                    VaultDeviceRecord {
                        device_slot_hex: keys.device_slot_hex.clone(),
                        child_hash_b64: encode_b64(&keys.child_hash),
                        device_name: guard.device_name.clone(),
                        hop_depth: keys.hop_depth.max(1),
                        updated_at_ms: 0,
                    },
                );
            }
            m
        };
        for slot in &keys.known_device_slots {
            if !slot.is_empty() && !records.contains_key(slot) {
                records.insert(
                    slot.clone(),
                    VaultDeviceRecord {
                        device_slot_hex: slot.clone(),
                        child_hash_b64: String::new(),
                        device_name: format!("Device {}", &slot[..8.min(slot.len())]),
                        hop_depth: 1,
                        updated_at_ms: 0,
                    },
                );
            }
        }
        let shared = kcats_db::open_shared_store(&self.db_path).ok();
        let store_guard = shared.as_ref().and_then(|s| s.lock().ok());
        let mut out: Vec<VaultDeviceInfo> = records
            .into_values()
            .map(|r| {
                let is_revoked = store_guard
                    .as_ref()
                    .and_then(|st| {
                        decode_digest_32(&r.child_hash_b64)
                            .ok()
                            .and_then(|ch| st.is_key_revoked(&keys.root_id_bytes, &ch).ok())
                    })
                    .unwrap_or(false);
                VaultDeviceInfo {
                    is_current_device: r.device_slot_hex == keys.device_slot_hex,
                    device_slot_hex: r.device_slot_hex,
                    child_hash_b64: r.child_hash_b64,
                    device_name: r.device_name,
                    hop_depth: r.hop_depth,
                    is_revoked,
                    updated_at_ms: r.updated_at_ms,
                }
            })
            .collect();
        out.sort_by(|a, b| {
            b.is_current_device
                .cmp(&a.is_current_device)
                .then_with(|| b.updated_at_ms.cmp(&a.updated_at_ms))
                .then_with(|| a.device_slot_hex.cmp(&b.device_slot_hex))
        });
        out
    }

    pub fn start_pair_new_device(&self) -> PairDeviceStage {
        let keys = self.keys_snapshot();
        if keys.provisioned {
            return PairDeviceStage::Failed {
                message: "This device already has an active Subverse identity.".to_string(),
            };
        }
        let secret_k = match seed::os_csprng_32() {
            Ok(sk) => *sk,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let ephem_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let wk_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => return PairDeviceStage::Failed { message: msg },
        };
        let (ephem_dh_sk, ephem_dh_pk) = dh_keypair_from_seed(&*ephem_seed);
        let (new_working_sk, new_working_pk) = signing_keypair_from_seed(&*wk_seed);
        let new_device_slot = derive_device_slot_from_pubkey(&new_working_pk);

        let session_id = hex::encode(&secret_k[..8]);
        let expires_at_ms = now_epoch_ms() + intro::QR_TTL_MS;
        let mesh = self.peer_mesh_status();
        let mut dial_hints: Vec<String> = Vec::new();
        {
            let g = self.inner.lock().unwrap();
            if let Some(r) = g.saved_relays.first() {
                dial_hints.push(r.clone());
            }
        }
        for addr in &mesh.listen_addrs {
            if dial_hints.len() >= 2 {
                break;
            }
            if addr.contains("/p2p-circuit") {
                dial_hints.push(addr.clone());
            } else if !mesh.peer_id.is_empty() && !addr.contains("/p2p/") {
                dial_hints.push(format!("{addr}/p2p/{}", mesh.peer_id));
            } else {
                dial_hints.push(addr.clone());
            }
        }

        let qr_payload =
            intro::encode_pair_qr_payload(&new_working_pk, &ephem_dh_pk, &secret_k, &dial_hints);
        let stage = PairDeviceStage::WaitingForExistingDevice {
            session_id: session_id.clone(),
            qr_payload,
            expires_at_ms,
        };

        let self_weak = {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession {
                session_id: session_id.clone(),
                stage: stage.clone(),
                secret_k: Some(secret_k),
                ephemeral_dh_sk: Some(ephem_dh_sk),
                new_working_sk: Some(new_working_sk),
                new_working_pk: Some(new_working_pk),
                new_device_slot: Some(new_device_slot),
                peer_ephemeral_dh_pub: None,
                watcher_abort: None,
            };
            guard.self_ref.clone()
        };

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            spawn_pair_new_device_watcher(&node_arc, session_id, secret_k);
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
        stage
    }

    pub fn submit_scanned_pair_qr(&self, qr_payload: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Set up your identity on this device before authorizing another device."
                        .to_string(),
                ),
                stack_depth: depth,
            };
        }
        let decoded = match intro::decode_pair_qr_payload(&qr_payload) {
            Ok(d) => d,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let ephem_seed = match seed::os_csprng_32() {
            Ok(s) => s,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let (ephem_dh_sk, ephem_dh_pk) = dh_keypair_from_seed(&*ephem_seed);
        let session_id = hex::encode(&decoded.secret_k[..8]);
        let (sas_emoji, sas_code) = intro::derive_pair_sas(
            &decoded.secret_k,
            &keys.root_id_bytes,
            &decoded.new_working_pk,
        );
        let stage = PairDeviceStage::Confirming {
            session_id: session_id.clone(),
            peer_device_name: "New Device".to_string(),
            sas_emoji,
            sas_code,
            is_authorizer: true,
        };

        let (peer_assoc, auth_name, saved_relays) = {
            let mut guard = self.inner.lock().unwrap();
            guard.pair_session.abort_and_zeroize();
            guard.pair_session = ActivePairSession {
                session_id,
                stage,
                secret_k: Some(decoded.secret_k),
                ephemeral_dh_sk: Some(ephem_dh_sk),
                new_working_sk: None,
                new_working_pk: Some(decoded.new_working_pk),
                new_device_slot: Some(derive_device_slot_from_pubkey(&decoded.new_working_pk)),
                peer_ephemeral_dh_pub: Some(decoded.new_ephemeral_dh_pub),
                watcher_abort: None,
            };
            (
                guard.peer_assoc.clone(),
                guard.device_name.clone(),
                guard.saved_relays.clone(),
            )
        };

        let offer_pt = serde_json::json!({
            "root_address": keys.root_address,
            "authorizer_device_name": auth_name,
            "authorizer_slot": keys.device_slot_hex,
            "saved_relays": saved_relays,
        })
        .to_string();
        let ct = match intro::seal_qr_envelope(
            &ephem_dh_sk,
            &decoded.new_ephemeral_dh_pub,
            &decoded.secret_k,
            b"pair-offer-v1",
            offer_pt.as_bytes(),
        ) {
            Ok(c) => c,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let db_path = self.db_path.clone();
        let hints = decoded.dial_hints;
        let rv_auth =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"pair-auth-to-new");
        let write_res = block_on_tokio(async move {
            for hint in &hints {
                if hint.contains("/p2p-circuit") || hint.contains("/p2p/") {
                    let _ = kcats_p2p::peer_connect(peer_assoc.clone(), hint.clone().fit())
                        .into_future()
                        .await;
                } else {
                    let _ = kcats_p2p::peer_relay(peer_assoc.clone(), hint.clone().fit())
                        .into_future()
                        .await;
                }
            }
            let cap =
                derive_write_cap_from_parts(rv_auth.stream_secret, rv_auth.signing_sk, None);
            let _ = register_write_cap_in_store(&db_path, &cap);
            let offer_item = assoc::Association::derive_iter([
                (fit!("type"), fit!("PairOffer")),
                (fit!("authorizer_ephem_dh"), ephem_dh_pk.to_vec().fit()),
                (fit!("ciphertext"), ct.fit()),
            ])
            .fit();
            put_items_to_write_stream_async(&peer_assoc, &cap, &[offer_item]).await
        });

        if let Err(msg) = write_res {
            self.inner.lock().unwrap().pair_session.stage = PairDeviceStage::Failed {
                message: msg.clone(),
            };
            self.host.on_event(NodeEvent::DevicePairChanged);
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn confirm_device_pairing(&self, session_id: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: d,
            };
        }
        let (peer_assoc, ephem_sk, peer_ephem_dh, secret_k, new_working_pk, new_slot, saved_relays, disp_name, self_weak, depth) = {
            let guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            if guard.pair_session.session_id != session_id
                || !matches!(
                    guard.pair_session.stage,
                    PairDeviceStage::Confirming { is_authorizer: true, .. }
                )
            {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("No matching device pairing awaiting approval.".to_string()),
                    stack_depth: d,
                };
            }
            let (Some(esk), Some(pepk), Some(sk), Some(nwpk), Some(nslot)) = (
                guard.pair_session.ephemeral_dh_sk,
                guard.pair_session.peer_ephemeral_dh_pub,
                guard.pair_session.secret_k,
                guard.pair_session.new_working_pk,
                guard.pair_session.new_device_slot.clone(),
            ) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some("Incomplete pairing session state.".to_string()),
                    stack_depth: d,
                };
            };
            (
                guard.peer_assoc.clone(),
                esk,
                pepk,
                sk,
                nwpk,
                nslot,
                guard.saved_relays.clone(),
                guard.public_identity.display_name.clone(),
                guard.self_ref.clone(),
                d,
            )
        };

        let (grant_edn, _child_hash, grant_hop_depth) =
            match build_kcats_chain_grant(&keys.deleg_bundle_edn, &new_working_pk) {
                Ok(v) => v,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };

        // Best-effort sync of latest root head (e.g. prior delegations/revocations) before assigning child.
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), keys.root_address.clone().fit()),
            (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(400)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());
        let root_tree_size = stream_tree_size_in_store(&self.db_path, &keys.root_address).max(1);

        let mut merged_slots = keys.known_device_slots.clone();
        if !merged_slots.contains(&new_slot) {
            merged_slots.push(new_slot.clone());
        }

        let payload = PairGrantPayload {
            grant_edn,
            root_pk: keys.root_pk,
            vault_master_secret: keys.vault_master_secret,
            persona_drawer_secret: keys.persona_drawer_secret,
            persona_dh_sk: keys.dh_secret,
            persona_dh_pk: keys.dh_public,
            known_device_slots: merged_slots.clone(),
            saved_relays,
            display_name: disp_name,
            root_tree_size,
        };
        let payload_json = match serde_json::to_vec(&payload) {
            Ok(b) => b,
            Err(e) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Failed serializing pair grant: {e}")),
                    stack_depth: depth,
                };
            }
        };
        let ct = match intro::seal_qr_envelope(
            &ephem_sk,
            &peer_ephem_dh,
            &secret_k,
            b"pair-grant-v1",
            &payload_json,
        ) {
            Ok(c) => c,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };

        let rv_auth = intro::derive_qr_rendezvous_channel(&secret_k, b"pair-auth-to-new");
        let grant_cap =
            derive_write_cap_from_parts(rv_auth.stream_secret, rv_auth.signing_sk, None);
        let _ = register_write_cap_in_store(&self.db_path, &grant_cap);
        let grant_msg = assoc::Association::derive_iter([
            (fit!("type"), fit!("PairGrant")),
            (fit!("ciphertext"), ct.fit()),
        ])
        .fit();
        if let Err(msg) =
            block_on_tokio(put_items_to_write_stream_async(&peer_assoc, &grant_cap, &[grant_msg]))
        {
            return EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            };
        }

        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&self.host) {
            dr.known_device_slots = merged_slots.clone();
            let _ = save_drawer_state(&self.host, &dr);
        }
        {
            let mut kw = self.keys.write().unwrap();
            kw.known_device_slots = merged_slots;
        }
        let own_vault_writes = {
            let mut guard = self.inner.lock().unwrap();
            let mut vw = Vec::new();
            maybe_queue_own_vault_device_write(&self.keys_snapshot(), &mut guard, &mut vw);
            guard.pair_session.abort_and_zeroize();
            guard.pair_session.stage = PairDeviceStage::Completed {
                root_address: keys.root_address.clone(),
                hop_depth: grant_hop_depth,
            };
            vw
        };
        flush_pending_writes_sync(&peer_assoc, own_vault_writes);

        if let Some(node_arc) = self_weak.and_then(|w| w.upgrade()) {
            attach_sibling_device_slot(&node_arc, &new_slot);
            block_on_tokio(sync_device_manifest_async(&node_arc));
        }
        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn upgrade_delegation_with_mnemonic(&self, phrase: String, passphrase: String) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: depth,
            };
        }
        let (words, _ent) = match seed::validate_and_decode_mnemonic_12(&phrase) {
            Ok(p) => p,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*hierarchy.root_sk_seed);
        let root_sk = Zeroizing::new(raw_root_sk);

        let (new_bundle_edn, new_lock_edn, new_signer_edn, derived_root_id, derived_child_hash) =
            match build_kcats_delegated_bundle(&root_pk, &*root_sk, &keys.author_pk, &keys.author_sk)
            {
                Ok(v) => v,
                Err(msg) => {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: depth,
                    };
                }
            };
        if derived_root_id != keys.root_id_bytes || root_pk != keys.root_pk {
            return EvalOutcome {
                ok: false,
                error_message: Some(
                    "Recovery phrase does not match this Subverse identity.".to_string(),
                ),
                stack_depth: depth,
            };
        }
        if keys.child_hash != [0u8; 32] {
            let expected_matches = if keys.supports_chain_delegation {
                derived_child_hash == keys.child_hash
            } else {
                let derived_inner_hash = serialize::parse(new_bundle_edn.clone())
                    .ok()
                    .and_then(|mut l| l.pop_front())
                    .and_then(|it| extract_assoc_entries(&it))
                    .and_then(|e| e.get("child-inner-hash").and_then(extract_bytes_32));
                derived_child_hash == keys.child_hash
                    || derived_inner_hash == Some(keys.child_hash)
            };
            if !expected_matches {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(
                        "Upgraded child key hash mismatch for this device key.".to_string(),
                    ),
                    stack_depth: depth,
                };
            }
        }

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        // Best-effort sync of latest root head (e.g. to pull prior revocations) before publishing 1-hop delegation
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), keys.root_address.clone().fit()),
            (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(600)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());
        drop(root_sk);
        drop(master_seed);

        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&self.host) {
            dr.deleg_bundle_edn = new_bundle_edn.clone();
            dr.hop_depth = 1;
            dr.child_hash = derived_child_hash;
            if let Err(msg) = save_drawer_state(&self.host, &dr) {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        }

        // Upgrade in-place keystore & stream_keyring for ALL local writable script-authenticated streams!
        let mut sids_to_update: Vec<String> = vec![
            keys.vault_cap.stream_id.clone(),
            derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex),
        ];
        {
            let mut kw = self.keys.write().unwrap();
            kw.deleg_bundle_edn = new_bundle_edn;
            kw.deleg_lock_edn = new_lock_edn.clone();
            kw.deleg_signer_edn = new_signer_edn.clone();
            kw.hop_depth = 1;
            kw.supports_chain_delegation = true;
            kw.child_hash = derived_child_hash;
            if let Some((_, _, rid)) = kw.vault_cap.script_auth {
                kw.vault_cap.script_auth =
                    Some((new_lock_edn.clone(), new_signer_edn.clone(), rid));
            }
        }
        let mut upgraded_vault_writes = Vec::new();
        {
            let keys_after = self.keys_snapshot();
            let mut guard = self.inner.lock().unwrap();
            for cap in guard.role_caps.values_mut() {
                sids_to_update.push(cap.stream_id.clone());
                if let Some((_, _, rid)) = cap.script_auth {
                    cap.script_auth = Some((new_lock_edn.clone(), new_signer_edn.clone(), rid));
                }
            }
            for w in guard.weaves.values_mut() {
                for ocap in &mut w.output_caps {
                    sids_to_update.push(ocap.stream_id.clone());
                    if let Some((_, _, rid)) = ocap.script_auth {
                        ocap.script_auth = Some((new_lock_edn.clone(), new_signer_edn.clone(), rid));
                    }
                }
            }
            if let Some(mcap) = guard.role_caps.get("media").cloned() {
                guard.media_index_pipe = block_on_tokio(
                    kcats_p2p::stream_open(peer_assoc.clone(), mcap.to_open_opts()).into_future(),
                )
                .ok();
            }
            maybe_queue_own_vault_device_write(&keys_after, &mut guard, &mut upgraded_vault_writes);
        }
        flush_pending_writes_sync(&peer_assoc, upgraded_vault_writes);
        if let Ok(shared) = kcats_db::open_shared_store(&self.db_path) {
            if let Ok(store) = shared.lock() {
                for (h, l_edn) in build_lock_preimage_map_from_bundle_edn(
                    &self.keys_snapshot().deleg_bundle_edn,
                ) {
                    let _ = store.put_lock_script(&h, &l_edn);
                }
                for sid in &sids_to_update {
                    if store.stream_info(sid).is_ok() {
                        let _ = store.put_script_keyring(
                            sid,
                            Some(new_lock_edn.as_str()),
                            Some(new_signer_edn.as_str()),
                        );
                    }
                }
            }
        }

        self.host.on_event(NodeEvent::DevicePairChanged);
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn revoke_device_with_mnemonic(
        &self,
        phrase: String,
        passphrase: String,
        target_child_hash_b64: String,
        reason: Option<String>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let depth = self.inner.lock().unwrap().env.stack.len() as u32;
        if !keys.provisioned {
            return EvalOutcome {
                ok: false,
                error_message: Some("Identity is not provisioned.".to_string()),
                stack_depth: depth,
            };
        }
        let Ok(target_hash) = decode_digest_32(target_child_hash_b64.trim()) else {
            return EvalOutcome {
                ok: false,
                error_message: Some("Invalid 32-byte target child hash.".to_string()),
                stack_depth: depth,
            };
        };
        let (words, _ent) = match seed::validate_and_decode_mnemonic_12(&phrase) {
            Ok(p) => p,
            Err(msg) => {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(msg),
                    stack_depth: depth,
                };
            }
        };
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, &passphrase);
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (raw_root_sk, root_pk) = signing_keypair_from_seed(&*hierarchy.root_sk_seed);
        let root_sk = Zeroizing::new(raw_root_sk);

        if root_pk != keys.root_pk {
            return EvalOutcome {
                ok: false,
                error_message: Some("Recovery phrase does not match this Subverse root.".to_string()),
                stack_depth: depth,
            };
        }

        let peer_assoc = self.inner.lock().unwrap().peer_assoc.clone();
        // Best-effort sync of latest root head before appending a revocation so we never fork root_address.
        let cur_root_ts = stream_tree_size_in_store(&self.db_path, &keys.root_address);
        let r_sync = assoc::Association::derive_iter([
            (fit!("id"), keys.root_address.clone().fit()),
            (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("timeout-ms"), Item::Int(600)),
            (fit!("min-tree-size"), Item::Int((cur_root_ts + 1) as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_assoc.clone(), r_sync).into_future());

        let root_kp: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("elliptic-curve-key")),
            (fit!("public"), root_pk.to_vec().fit()),
            (fit!("secret"), root_sk.to_vec().fit()),
        ])
        .fit();
        let mut target_pairs = vec![
            (fit!("child-hash"), target_hash.to_vec().fit()),
        ];
        if let Some(r) = reason.filter(|s| !s.trim().is_empty()) {
            target_pairs.push((fit!("reason"), r.fit()));
        }
        let target_item = assoc::Association::derive_iter(target_pairs).fit();
        let revoke_res = block_on_tokio(async move {
            let rs = kcats_p2p::root_create(peer_assoc, root_kp)
                .into_future()
                .await
                .map_err(|e| format!("root-create failed: {e:?}"))?;
            kcats_p2p::root_revoke(rs, target_item, Item::Nothing)
                .into_future()
                .await
                .map_err(|e| format!("root-revoke failed: {e:?}"))
        });
        drop(root_sk);
        drop(master_seed);

        match revoke_res {
            Ok(_) => EvalOutcome {
                ok: true,
                error_message: None,
                stack_depth: depth,
            },
            Err(msg) => EvalOutcome {
                ok: false,
                error_message: Some(msg),
                stack_depth: depth,
            },
        }
    }

    pub fn send_identity_link(
        &self,
        weave_id: String,
        other_root_address: String,
        other_dh_secret: Vec<u8>,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        let other_clean = other_root_address.trim().to_string();
        let other_dh_arr: [u8; 32] = match other_dh_secret.as_slice().try_into() {
            Ok(a) => a,
            Err(_) => {
                let d = self.inner.lock().unwrap().env.stack.len() as u32;
                return EvalOutcome {
                    ok: false,
                    error_message: Some("other_dh_secret must be 32 bytes.".to_string()),
                    stack_depth: d,
                };
            }
        };
        let mut writes = Vec::new();
        let (peer_assoc, resolved_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let Some(wid) = lookup_weave_id_flexible(&guard.weaves, &weave_id) else {
                return EvalOutcome {
                    ok: false,
                    error_message: Some(format!("Unknown weave: \"{weave_id}\"")),
                    stack_depth: d,
                };
            };
            let (peer_root, peer_dh_pub) = {
                let w = guard.weaves.get(&wid).unwrap();
                if w.kind != WeaveKind::Peer {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some("Identity links can only be sent in a 1:1 peer DM weave.".to_string()),
                        stack_depth: d,
                    };
                }
                let (Some(pr), Some(pdh)) = (w.peer_root.clone(), w.peer_dh_pub) else {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some("Peer weave is missing peer identity/DH key.".to_string()),
                        stack_depth: d,
                    };
                };
                (pr, pdh)
            };

            let proof = intro::compute_dh_link_proof(
                &other_dh_arr,
                &peer_dh_pub,
                &keys.root_address,
                &other_clean,
                &peer_root,
            );
            let link_id = format!("link_{}", hex::encode(&proof[..8]));
            let link_item: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("IdentityLinkProof")),
                (fit!("id"), link_id.fit()),
                (fit!("current_address"), keys.root_address.clone().fit()),
                (fit!("linked_address"), other_clean.fit()),
                (fit!("peer_address"), peer_root.fit()),
                (fit!("proof"), proof.to_vec().fit()),
                (fit!("sent_at"), Item::Int(now_epoch_ms())),
            ])
            .fit();
            if let Some((out_cap, msg_item)) =
                append_outbound_item_to_weave(&self.db_path, &mut guard, &wid, link_item)
            {
                writes.push((out_cap, vec![msg_item]));
            }
            (guard.peer_assoc.clone(), wid, d)
        };
        flush_pending_writes_sync(&peer_assoc, writes);
        self.host
            .on_event(NodeEvent::WeaveUpdated { weave_id: resolved_wid });
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }

    pub fn linked_identities(&self) -> Vec<LinkedIdentityView> {
        let keys = self.keys_snapshot();
        if !keys.provisioned {
            return Vec::new();
        }
        let contacts_sids = {
            let guard = self.inner.lock().unwrap();
            keys.all_contacts_stream_ids(&guard.role_caps)
        };
        if contacts_sids.is_empty() {
            return Vec::new();
        }
        let Ok(shared) = kcats_db::open_shared_store(&self.db_path) else {
            return Vec::new();
        };
        let Ok(store) = shared.lock() else {
            return Vec::new();
        };
        let Ok(mut stmt) = store.connection().prepare(
            "SELECT e._stream_id, e.source_id, e.target_id, COALESCE(json_extract(e.properties, '$.verified_at_ms'), e.timestamp * 1000)
             FROM current_edges e
             WHERE e.relation = 'same_actor_as'
             ORDER BY e.timestamp DESC",
        ) else {
            return Vec::new();
        };
        let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3).unwrap_or(0),
            ))
        }) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut seen = HashSet::new();
        for (sid, src, dst, ts) in rows.flatten() {
            if !contacts_sids.contains(&sid) {
                continue;
            }
            let s_addr = src.strip_prefix("subverse_").unwrap_or(&src).to_string();
            let t_addr = dst.strip_prefix("subverse_").unwrap_or(&dst).to_string();
            if seen.insert((s_addr.clone(), t_addr.clone())) {
                out.push(LinkedIdentityView {
                    source_address: s_addr,
                    target_address: t_addr,
                    verified_at_ms: ts,
                });
            }
        }
        out
    }
}

#[derive(Deserialize)]
struct PairOfferPayload {
    root_address: String,
    authorizer_device_name: String,
}

#[derive(Serialize, Deserialize, Zeroize, ZeroizeOnDrop)]
struct PairGrantPayload {
    grant_edn: String,
    root_pk: [u8; 32],
    vault_master_secret: [u8; 32],
    persona_drawer_secret: [u8; 32],
    persona_dh_sk: [u8; 32],
    persona_dh_pk: [u8; 32],
    known_device_slots: Vec<String>,
    saved_relays: Vec<String>,
    display_name: String,
    #[serde(default)]
    root_tree_size: u64,
}

fn queue_verified_links_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    links: Vec<(String, String, i64)>,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    if links.is_empty() || !keys.provisioned {
        return;
    }
    let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
    for (src_addr, dst_addr, verified_at_ms) in links {
        if !has_same_actor_edge_in_store(db_path, &contacts_sids, &src_addr, &dst_addr) {
            let src_name = guard
                .contacts
                .get(&src_addr)
                .map(|c| c.device_name.clone())
                .unwrap_or_else(|| src_addr.clone());
            let dst_name = guard
                .contacts
                .get(&dst_addr)
                .map(|c| c.device_name.clone())
                .unwrap_or_else(|| dst_addr.clone());
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_trusted_identity_node_item(&src_addr, &src_name),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_trusted_identity_node_item(&dst_addr, &dst_name),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_same_actor_edge_item(&src_addr, &dst_addr, verified_at_ms, &keys.root_address),
                writes,
            );
            queue_role_write(
                keys,
                guard,
                "contacts",
                build_same_actor_edge_item(&dst_addr, &src_addr, verified_at_ms, &keys.root_address),
                writes,
            );
        }
    }
}

fn spawn_pair_new_device_watcher(
    node: &Arc<SubverseNode>,
    session_id: String,
    secret_k: [u8; 32],
) {
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let session_check = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        let rv_auth = intro::derive_qr_rendezvous_channel(&secret_k, b"pair-auth-to-new");
        let auth_cap = StreamReadCap {
            stream_id: rv_auth.stream_id.clone(),
            pubkey: rv_auth.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_auth.stream_key),
            secret: Some(rv_auth.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &auth_cap);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            auth_cap.to_watch_spec(0, true),
            &auth_cap.stream_id,
            0,
        )
        .await
        else {
            return;
        };

        let mut peer_ephem_dh: Option<[u8; 32]> = None;
        let mut expected_root_address: Option<String> = None;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(intro::QR_TTL_MS as u64);

        while let Some(ev_item) =
            recv_rendezvous_with_resync(&stream_out.receiver, &peer_assoc, &auth_cap, deadline).await
        {
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            let msg_type = entries.get("type").and_then(item_as_str).unwrap_or_default();
            match msg_type.as_str() {
                "PairOffer" => {
                    let Some(auth_ephem_dh) =
                        entries.get("authorizer_ephem_dh").and_then(extract_bytes_32)
                    else {
                        continue;
                    };
                    let Some(ct) = entries
                        .get("ciphertext")
                        .and_then(mapper::resolve_bytes_field)
                    else {
                        continue;
                    };
                    let Some((ephem_sk, new_wpk)) = weak_node.upgrade().and_then(|nl| {
                        let g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id == session_id {
                            Some((
                                g.pair_session.ephemeral_dh_sk?,
                                g.pair_session.new_working_pk?,
                            ))
                        } else {
                            None
                        }
                    }) else {
                        return;
                    };
                    let Ok(pt) = intro::open_qr_envelope(
                        &ephem_sk,
                        &auth_ephem_dh,
                        &secret_k,
                        b"pair-offer-v1",
                        &ct,
                    ) else {
                        continue;
                    };
                    let Ok(offer) = serde_json::from_slice::<PairOfferPayload>(&pt) else {
                        continue;
                    };
                    let Ok(root_id_bytes) = decode_digest_32(&offer.root_address) else {
                        continue;
                    };
                    peer_ephem_dh = Some(auth_ephem_dh);
                    expected_root_address = Some(offer.root_address.clone());
                    let (sas_emoji, sas_code) =
                        intro::derive_pair_sas(&secret_k, &root_id_bytes, &new_wpk);
                    if let Some(nl) = weak_node.upgrade() {
                        let mut g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id == session_id {
                            g.pair_session.peer_ephemeral_dh_pub = Some(auth_ephem_dh);
                            g.pair_session.stage = PairDeviceStage::Confirming {
                                session_id: session_id.clone(),
                                peer_device_name: offer.authorizer_device_name,
                                sas_emoji,
                                sas_code,
                                is_authorizer: false,
                            };
                        }
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                    }
                }
                "PairGrant" => {
                    let Some(auth_ephem_dh) = peer_ephem_dh else {
                        continue;
                    };
                    let Some(ct) = entries
                        .get("ciphertext")
                        .and_then(mapper::resolve_bytes_field)
                    else {
                        continue;
                    };
                    let Some(nl) = weak_node.upgrade() else {
                        return;
                    };
                    let (ephem_sk, new_wpk, new_wsk, new_slot) = {
                        let g = nl.inner.lock().unwrap();
                        if g.pair_session.session_id != session_id {
                            return;
                        }
                        let (Some(esk), Some(wpk), Some(wsk), Some(slot)) = (
                            g.pair_session.ephemeral_dh_sk,
                            g.pair_session.new_working_pk,
                            g.pair_session.new_working_sk,
                            g.pair_session.new_device_slot.clone(),
                        ) else {
                            return;
                        };
                        (esk, wpk, wsk, slot)
                    };
                    let Ok(pt) = intro::open_qr_envelope(
                        &ephem_sk,
                        &auth_ephem_dh,
                        &secret_k,
                        b"pair-grant-v1",
                        &ct,
                    ) else {
                        continue;
                    };
                    let Ok(payload) = serde_json::from_slice::<PairGrantPayload>(&pt) else {
                        continue;
                    };
                    if payload.grant_edn.contains("secret") {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.stage = PairDeviceStage::Failed {
                            message: "Rejected unsafe grant containing parent secrets.".to_string(),
                        };
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                        return;
                    }
                    let (bundle_edn, _lock_edn, _signer_edn, root_id_bytes, child_hash, hop_depth) =
                        match complete_kcats_chain_grant(&payload.grant_edn, &new_wpk, &new_wsk) {
                            Ok(v) => v,
                            Err(msg) => {
                                let mut g = nl.inner.lock().unwrap();
                                g.pair_session.stage = PairDeviceStage::Failed { message: msg };
                                drop(g);
                                nl.host.on_event(NodeEvent::DevicePairChanged);
                                return;
                            }
                        };
                    let root_address = encode_b64(&root_id_bytes);
                    if let Some(ref exp) = expected_root_address {
                        if exp != &root_address {
                            continue;
                        }
                    }

                    let (_w_sk_unused, w_dh_seed) = seed::derive_device_working_seeds(
                        &payload.persona_drawer_secret,
                        &new_slot,
                    );
                    let (working_dh_sk, working_dh_pk) = dh_keypair_from_seed(&*w_dh_seed);
                    let mut known_slots = payload.known_device_slots.clone();
                    if !known_slots.contains(&new_slot) {
                        known_slots.push(new_slot.clone());
                    }

                    let drawer = seed::PersistedDrawerStateV1 {
                        root_address: root_address.clone(),
                        root_id_bytes,
                        root_pk: payload.root_pk,
                        deleg_bundle_edn: bundle_edn,
                        working_sk: new_wsk,
                        working_pk: new_wpk,
                        working_dh_sk,
                        working_dh_pk,
                        vault_master_secret: payload.vault_master_secret,
                        persona_drawer_secret: payload.persona_drawer_secret,
                        device_slot_hex: new_slot.clone(),
                        profile_completed: true,
                        hop_depth,
                        persona_dh_sk: payload.persona_dh_sk,
                        persona_dh_pk: payload.persona_dh_pk,
                        known_device_slots: known_slots,
                        child_hash,
                    };
                    if let Err(msg) = save_drawer_state(&nl.host, &drawer) {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.stage = PairDeviceStage::Failed { message: msg };
                        drop(g);
                        nl.host.on_event(NodeEvent::DevicePairChanged);
                        return;
                    }

                    for r in &payload.saved_relays {
                        let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.clone().fit())
                            .into_future()
                            .await;
                    }
                    let r_sync = assoc::Association::derive_iter([
                        (fit!("id"), root_address.clone().fit()),
                        (fit!("root-id"), root_id_bytes.to_vec().fit()),
                        (fit!("script-hash"), root_id_bytes.to_vec().fit()),
                        (fit!("kind"), fit!("root")),
                        (fit!("encrypted"), false.fit()),
                        (fit!("timeout-ms"), Item::Int(1200)),
                        (fit!("min-tree-size"), Item::Int(payload.root_tree_size.max(1) as i64)),
                        (fit!("share"), true.fit()),
                    ])
                    .fit();
                    let _ = kcats_p2p::stream_sync(peer_assoc.clone(), r_sync)
                        .into_future()
                        .await;

                    {
                        let mut g = nl.inner.lock().unwrap();
                        for r in &payload.saved_relays {
                            if !r.is_empty() && !g.saved_relays.contains(r) {
                                g.saved_relays.push(r.clone());
                            }
                        }
                    }

                    nl.activate_provisioned_drawer(&drawer, false, false);
                    let fallback_dn = payload.display_name.trim().to_string();
                    let paired_writes = {
                        let k_now = nl.keys_snapshot();
                        let mut g = nl.inner.lock().unwrap();
                        if !fallback_dn.is_empty()
                            && (g.public_identity.display_name.trim().is_empty()
                                || g.public_identity.display_name == g.device_name)
                        {
                            let (initials, handle) = compute_initials_and_handle(&fallback_dn);
                            g.public_identity.display_name = fallback_dn;
                            g.public_identity.initials = initials;
                            g.public_identity.handle = handle;
                        }
                        let mut vw = Vec::new();
                        maybe_queue_own_vault_device_write(&k_now, &mut g, &mut vw);
                        vw
                    };
                    flush_pending_writes_async(&peer_assoc, paired_writes).await;
                    sync_device_manifest_async(&nl).await;
                    poll_contact_profile_slots_async(&nl).await;
                    {
                        let mut g = nl.inner.lock().unwrap();
                        g.pair_session.abort_and_zeroize();
                        g.pair_session.stage = PairDeviceStage::Completed {
                            root_address,
                            hop_depth,
                        };
                    }
                    nl.host.on_event(NodeEvent::OnboardingChanged);
                    nl.host.on_event(NodeEvent::DevicePairChanged);
                    nl.wake_mesh_worker();
                    return;
                }
                _ => {}
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.pair_session.session_id == session_check {
        g.pair_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
    }
}

fn build_onboarding_status_snapshot(guard: &SessionInner) -> OnboardingStatus {
    let stage = match &guard.onboarding {
        OnboardingInternalStage::Unprovisioned => OnboardingStage::Unprovisioned,
        OnboardingInternalStage::AwaitingBackup(eph) => OnboardingStage::AwaitingBackup {
            words: eph.words.clone(),
            quiz_index_a: eph.quiz_index_a,
            quiz_index_b: eph.quiz_index_b,
        },
        OnboardingInternalStage::AwaitingProfile { root_address } => {
            OnboardingStage::AwaitingProfile {
                root_address: root_address.clone(),
            }
        }
        OnboardingInternalStage::Ready => OnboardingStage::Ready,
    };
    OnboardingStatus {
        stage,
        entropy_events: guard.entropy_collector.event_count() as u32,
        entropy_target: seed::MIN_USER_ENTROPY_EVENTS as u32,
        entropy_ready: guard.entropy_collector.is_ready(),
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_trusted_introduction_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    introducer_address: &str,
    subject_address: &str,
    subject_dh_pub: &[u8; 32],
    subject_slots: &[String],
    local_name: &str,
    method: &str,
    can_introduce: bool,
    writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    watchers: &mut Vec<(String, StreamReadCap, u64)>,
) -> String {
    let now = now_epoch_ms();
    let self_name = guard.public_identity.display_name.clone();
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_trusted_identity_node_item(&keys.root_address, &self_name),
        writes,
    );
    if introducer_address != keys.root_address {
        let intro_name = guard
            .contacts
            .get(introducer_address)
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| "Introducer".to_string());
        queue_role_write(
            keys,
            guard,
            "contacts",
            build_trusted_identity_node_item(introducer_address, &intro_name),
            writes,
        );
    }
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_trusted_identity_node_item(subject_address, local_name),
        writes,
    );
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_introduced_edge_item(
            introducer_address,
            subject_address,
            method,
            can_introduce,
            local_name,
            now,
        ),
        writes,
    );

    let mut merged_slots = guard
        .contacts
        .get(subject_address)
        .map(|c| c.known_device_slots.clone())
        .unwrap_or_default();
    for s in subject_slots {
        if !s.is_empty() && !merged_slots.contains(s) {
            merged_slots.push(s.clone());
        }
    }
    let c_info = PeerContactInfo {
        root_address: subject_address.to_string(),
        device_name: local_name.to_string(),
        dh_pubkey: *subject_dh_pub,
        author_pubkey: None,
        known_device_slots: merged_slots,
        last_seen_ms: now,
    };
    guard
        .contacts
        .insert(subject_address.to_string(), c_info.clone());
    queue_role_write(
        keys,
        guard,
        "contacts",
        build_peer_contact_item(&c_info),
        writes,
    );

    let provenance_label = if introducer_address == keys.root_address {
        "Introduced in person (QR)".to_string()
    } else {
        let by_name = guard
            .contacts
            .get(introducer_address)
            .map(|c| c.device_name.clone())
            .unwrap_or_else(|| {
                format!(
                    "Peer {}",
                    &introducer_address[..8.min(introducer_address.len())]
                )
            });
        format!("Introduced by {by_name}")
    };

    let (wid, _changed, p_watchers) = ensure_peer_weave_locked(
        db_path,
        keys,
        guard,
        subject_address,
        local_name,
        subject_dh_pub,
        None,
        Some(&provenance_label),
        writes,
    );
    watchers.extend(p_watchers);
    wid
}

/// Receives the next item from a rendezvous watch channel before `deadline`,
/// periodically invoking `kcats_p2p::stream_sync` so passive peers discover providers
/// that came online after the initial `stream-follow`.
async fn recv_rendezvous_with_resync(
    rx: &flume::Receiver<Item>,
    peer_assoc: &Item,
    cap: &StreamReadCap,
    deadline: tokio::time::Instant,
) -> Option<Item> {
    while tokio::time::Instant::now() < deadline {
        let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
        let slice = remain.min(Duration::from_millis(450));
        match tokio::time::timeout(slice, rx.recv_async()).await {
            Ok(Ok(ev_item)) => return Some(ev_item),
            Ok(Err(_)) => return None,
            Err(_elapsed) => {
                if tokio::time::Instant::now() >= deadline {
                    return rx.try_recv().ok();
                }
                let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
                    (fit!("id"), cap.stream_id.clone().fit()),
                    (fit!("pubkey"), cap.pubkey.to_vec().fit()),
                    (
                        fit!("encrypted"),
                        (cap.key.is_some() || cap.secret.is_some()).fit(),
                    ),
                    (fit!("share"), true.fit()),
                    (fit!("timeout-ms"), Item::Int(600)),
                ];
                if let Some(ref k) = cap.key {
                    pairs.push((fit!("key"), k.to_vec().fit()));
                }
                if let Some(ref s) = cap.secret {
                    pairs.push((fit!("secret"), s.to_vec().fit()));
                }
                let sync_spec: Item = assoc::Association::derive_iter(pairs).fit();
                let _ = kcats_p2p::stream_sync(peer_assoc.clone(), sync_spec)
                    .into_future()
                    .await;
            }
        }
    }
    rx.try_recv().ok()
}

fn spawn_qr_presenter_watcher(
    node: &Arc<SubverseNode>,
    session_id: String,
    secret_k: [u8; 32],
) {
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let keys = node.keys_snapshot();
    let my_display_name = node.inner.lock().unwrap().public_identity.display_name.clone();
    let session_id_check = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        let rv_claim = intro::derive_qr_rendezvous_channel(&secret_k, b"scanner-to-presenter");
        let claim_cap = StreamReadCap {
            stream_id: rv_claim.stream_id.clone(),
            pubkey: rv_claim.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_claim.stream_key),
            secret: Some(rv_claim.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &claim_cap);
        let spec = claim_cap.to_watch_spec(0, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &claim_cap.stream_id,
            0,
        )
        .await
        else {
            return;
        };

        let deadline =
            tokio::time::Instant::now() + Duration::from_millis(intro::QR_TTL_MS as u64);
        while let Some(ev_item) =
            recv_rendezvous_with_resync(&stream_out.receiver, &peer_assoc, &claim_cap, deadline)
                .await
        {
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            if entries.get("type").and_then(item_as_str).as_deref() != Some("QrClaim") {
                continue;
            }
            let Some(scanner_dh) = entries.get("scanner_dh").and_then(extract_bytes_32) else {
                continue;
            };
            let Some(ciphertext) = entries
                .get("ciphertext")
                .and_then(mapper::resolve_bytes_field)
            else {
                continue;
            };
            let Ok(pt_bytes) = intro::open_qr_envelope(
                &keys.dh_secret,
                &scanner_dh,
                &secret_k,
                b"qr-claim-v1",
                &ciphertext,
            ) else {
                continue;
            };
            let Ok(pt_str) = String::from_utf8(pt_bytes) else {
                continue;
            };
            let Some(pt_item) = serialize::parse(pt_str).ok().and_then(|mut l| l.pop_front()) else {
                continue;
            };
            let Some(pt_entries) = extract_assoc_entries(&pt_item) else {
                continue;
            };
            let Some(scanner_root_addr) = pt_entries
                .get("scanner_root")
                .and_then(item_as_str)
                .filter(|s| !s.is_empty() && *s != keys.root_address)
            else {
                continue;
            };
            let Ok(scanner_root_bytes) = decode_digest_32(&scanner_root_addr) else {
                continue;
            };
            let Some(sig_bytes) = pt_entries.get("sig").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let scanner_name = pt_entries
                .get("display_name")
                .and_then(item_as_str)
                .unwrap_or_else(|| "Subverse Contact".to_string());
            let scanner_slot = pt_entries
                .get("device_slot")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());

            let challenge = intro::build_qr_challenge_bytes(
                &secret_k,
                &keys.root_id_bytes,
                &scanner_root_bytes,
                &scanner_dh,
            );
            kcats_db::ensure_head_verifier_registered();
            let Some(verifier) = graph_store::default_head_verifier() else {
                continue;
            };
            if verifier
                .verify_script_head(&scanner_root_bytes, &challenge, &sig_bytes)
                .is_err()
            {
                continue;
            }

            let Some(node_live) = weak_node.upgrade() else {
                return;
            };

            // Send AEAD-sealed QrAck back to scanner
            let ack_challenge = intro::build_qr_challenge_bytes(
                &secret_k,
                &scanner_root_bytes,
                &keys.root_id_bytes,
                &keys.dh_public,
            );
            if let Ok(my_sig) = kcats_db::run_script_signer(
                &keys.deleg_lock_edn,
                &keys.deleg_signer_edn,
                &ack_challenge,
            ) {
                let ack_pt_item: Item = assoc::Association::derive_iter([
                    (fit!("presenter_root"), keys.root_address.clone().fit()),
                    (fit!("display_name"), my_display_name.clone().fit()),
                    (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
                    (fit!("sig"), my_sig.fit()),
                ])
                .fit();
                let ack_pt = ack_pt_item.emit();
                if let Ok(ack_ct) = intro::seal_qr_envelope(
                    &keys.dh_secret,
                    &scanner_dh,
                    &secret_k,
                    b"qr-ack-v1",
                    ack_pt.as_bytes(),
                ) {
                    let rv_ack =
                        intro::derive_qr_rendezvous_channel(&secret_k, b"presenter-to-scanner");
                    let ack_cap =
                        derive_write_cap_from_parts(rv_ack.stream_secret, rv_ack.signing_sk, None);
                    let _ = register_write_cap_in_store(&db_path, &ack_cap);
                    let ack_item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("QrAck")),
                        (fit!("ciphertext"), ack_ct.fit()),
                    ])
                    .fit();
                    let _ =
                        put_items_to_write_stream_async(&peer_assoc, &ack_cap, &[ack_item]).await;
                }
            }

            let (sas_emoji, sas_code) =
                intro::derive_qr_sas(&secret_k, &keys.root_id_bytes, &scanner_root_bytes);

            let transitioned = {
                let mut g = node_live.inner.lock().unwrap();
                if g.qr_session.session_id == session_id
                    && matches!(g.qr_session.stage, QrIntroStage::WaitingForScan { .. })
                {
                    if let Some(mut sk) = g.qr_session.secret_k.take() {
                        sk.zeroize();
                    }
                    g.qr_session.peer_dh_pub = Some(scanner_dh);
                    g.qr_session.peer_address = Some(scanner_root_addr.clone());
                    g.qr_session.peer_display_name = Some(scanner_name.clone());
                    g.qr_session.peer_device_slot = scanner_slot;
                    g.qr_session.stage = QrIntroStage::Confirming {
                        session_id: session_id.clone(),
                        peer_address: scanner_root_addr,
                        peer_display_name: scanner_name,
                        peer_avatar_bytes: None,
                        sas_emoji,
                        sas_code,
                    };
                    true
                } else {
                    false
                }
            };
            if transitioned {
                node_live.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.qr_session.session_id == session_id_check {
        g.qr_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
    }
}

fn spawn_qr_scanner_handshake(
    node: &Arc<SubverseNode>,
    session_id: String,
    decoded: intro::DecodedQrPayload,
) {
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let keys = node.keys_snapshot();
    let my_display_name = node.inner.lock().unwrap().public_identity.display_name.clone();
    let session_id_check2 = session_id.clone();

    let join = TOKIO_RT.spawn(async move {
        for hint in &decoded.dial_hints {
            if hint.contains("/p2p-circuit") || hint.contains("/p2p/") {
                let _ = kcats_p2p::peer_connect(peer_assoc.clone(), hint.clone().fit())
                    .into_future()
                    .await;
            } else {
                let _ = kcats_p2p::peer_relay(peer_assoc.clone(), hint.clone().fit())
                    .into_future()
                    .await;
            }
        }

        let challenge = intro::build_qr_challenge_bytes(
            &decoded.secret_k,
            &decoded.presenter_root,
            &keys.root_id_bytes,
            &keys.dh_public,
        );
        let my_sig = match kcats_db::run_script_signer(
            &keys.deleg_lock_edn,
            &keys.deleg_signer_edn,
            &challenge,
        ) {
            Ok(s) => s,
            Err(e) => {
                if let Some(nl) = weak_node.upgrade() {
                    let mut g = nl.inner.lock().unwrap();
                    if g.qr_session.session_id == session_id {
                        g.qr_session.stage = QrIntroStage::Failed {
                            message: format!("Signing QR claim failed: {e}"),
                        };
                    }
                    drop(g);
                    nl.host.on_event(NodeEvent::QrIntroChanged);
                }
                return;
            }
        };

        let claim_pt_item: Item = assoc::Association::derive_iter([
            (fit!("scanner_root"), keys.root_address.clone().fit()),
            (fit!("display_name"), my_display_name.fit()),
            (fit!("device_slot"), keys.device_slot_hex.clone().fit()),
            (fit!("sig"), my_sig.fit()),
        ])
        .fit();
        let claim_pt = claim_pt_item.emit();

        let claim_ct = match intro::seal_qr_envelope(
            &keys.dh_secret,
            &decoded.presenter_dh_pub,
            &decoded.secret_k,
            b"qr-claim-v1",
            claim_pt.as_bytes(),
        ) {
            Ok(ct) => ct,
            Err(msg) => {
                if let Some(nl) = weak_node.upgrade() {
                    nl.inner.lock().unwrap().qr_session.stage = QrIntroStage::Failed { message: msg };
                    nl.host.on_event(NodeEvent::QrIntroChanged);
                }
                return;
            }
        };

        // Start watching presenter->scanner ack stream BEFORE publishing claim so zero race is possible
        let rv_ack =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"presenter-to-scanner");
        let ack_read_cap = StreamReadCap {
            stream_id: rv_ack.stream_id.clone(),
            pubkey: rv_ack.signing_pk,
            script_hash: None,
            root_id: None,
            key: Some(rv_ack.stream_key),
            secret: Some(rv_ack.stream_secret),
        };
        let _ = register_read_cap_in_store(&db_path, &ack_read_cap);
        let ack_watch_res = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            ack_read_cap.to_watch_spec(0, true),
            &ack_read_cap.stream_id,
            0,
        )
        .await;

        let rv_claim =
            intro::derive_qr_rendezvous_channel(&decoded.secret_k, b"scanner-to-presenter");
        let claim_write_cap =
            derive_write_cap_from_parts(rv_claim.stream_secret, rv_claim.signing_sk, None);
        let _ = register_write_cap_in_store(&db_path, &claim_write_cap);
        let claim_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("QrClaim")),
            (fit!("scanner_dh"), keys.dh_public.to_vec().fit()),
            (fit!("ciphertext"), claim_ct.fit()),
        ])
        .fit();
        if let Err(msg) =
            put_items_to_write_stream_async(&peer_assoc, &claim_write_cap, &[claim_item]).await
        {
            if let Some(nl) = weak_node.upgrade() {
                nl.inner.lock().unwrap().qr_session.stage = QrIntroStage::Failed { message: msg };
                nl.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }

        let Ok(ack_out) = ack_watch_res else {
            return;
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
        while let Some(ev_item) =
            recv_rendezvous_with_resync(&ack_out.receiver, &peer_assoc, &ack_read_cap, deadline)
                .await
        {
            let Some(entries) = extract_assoc_entries(&ev_item) else {
                continue;
            };
            if entries.get("type").and_then(item_as_str).as_deref() != Some("QrAck") {
                continue;
            };
            let Some(ct) = entries.get("ciphertext").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let Ok(pt_bytes) = intro::open_qr_envelope(
                &keys.dh_secret,
                &decoded.presenter_dh_pub,
                &decoded.secret_k,
                b"qr-ack-v1",
                &ct,
            ) else {
                continue;
            };
            let Ok(pt_str) = String::from_utf8(pt_bytes) else {
                continue;
            };
            let Some(pt_item) = serialize::parse(pt_str).ok().and_then(|mut l| l.pop_front()) else {
                continue;
            };
            let Some(pt_entries) = extract_assoc_entries(&pt_item) else {
                continue;
            };
            let presenter_name = pt_entries
                .get("display_name")
                .and_then(item_as_str)
                .unwrap_or_else(|| "Subverse Contact".to_string());
            let presenter_slot = pt_entries
                .get("device_slot")
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty());
            let Some(sig_bytes) = pt_entries.get("sig").and_then(mapper::resolve_bytes_field) else {
                continue;
            };
            let expected_ack_challenge = intro::build_qr_challenge_bytes(
                &decoded.secret_k,
                &keys.root_id_bytes,
                &decoded.presenter_root,
                &decoded.presenter_dh_pub,
            );
            kcats_db::ensure_head_verifier_registered();
            let Some(verifier) = graph_store::default_head_verifier() else {
                continue;
            };
            if verifier
                .verify_script_head(&decoded.presenter_root, &expected_ack_challenge, &sig_bytes)
                .is_err()
            {
                continue;
            }

            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            let (sas_emoji, sas_code) = intro::derive_qr_sas(
                &decoded.secret_k,
                &keys.root_id_bytes,
                &decoded.presenter_root,
            );
            let transitioned = {
                let mut g = node_live.inner.lock().unwrap();
                if g.qr_session.session_id == session_id {
                    g.qr_session.peer_display_name = Some(presenter_name.clone());
                    g.qr_session.peer_device_slot = presenter_slot;
                    g.qr_session.stage = QrIntroStage::Confirming {
                        session_id: session_id.clone(),
                        peer_address: decoded.presenter_root_address.clone(),
                        peer_display_name: presenter_name,
                        peer_avatar_bytes: None,
                        sas_emoji,
                        sas_code,
                    };
                    true
                } else {
                    false
                }
            };
            if transitioned {
                node_live.host.on_event(NodeEvent::QrIntroChanged);
            }
            return;
        }

        if let Some(nl) = weak_node.upgrade() {
            let mut g = nl.inner.lock().unwrap();
            if g.qr_session.session_id == session_id
                && matches!(g.qr_session.stage, QrIntroStage::Connecting { .. })
            {
                g.qr_session.stage = QrIntroStage::Failed {
                    message: "Timed out waiting for peer confirmation over relay/LAN.".to_string(),
                };
                drop(g);
                nl.host.on_event(NodeEvent::QrIntroChanged);
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.qr_session.session_id == session_id_check2 {
        g.qr_session.watcher_abort = Some(ah);
    } else {
        ah.abort();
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
                    let (title, _, _, _) =
                        mapper::inspect_stream_contents(db_path, &sid, None, None);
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
                } else if raw_t.eq_ignore_ascii_case("document")
                    || raw_t.eq_ignore_ascii_case("documentsummary")
                    || raw_t.eq_ignore_ascii_case("article")
                    || raw_t.eq_ignore_ascii_case("blogpost")
                {
                    let label = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Document".to_string());
                    format!("📄 {label}")
                } else if raw_t.eq_ignore_ascii_case("audio")
                    || raw_t.eq_ignore_ascii_case("voice")
                    || raw_t.eq_ignore_ascii_case("voicenote")
                {
                    let label = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "Voice Note".to_string());
                    format!("🎙️ {label}")
                } else if raw_t.eq_ignore_ascii_case("message")
                    || raw_t.eq_ignore_ascii_case("chatmessage")
                {
                    entries
                        .get("content")
                        .or_else(|| entries.get("payload"))
                        .or_else(|| entries.get("text"))
                        .map(|c| preview_summary_for_item(db_path, c))
                        .unwrap_or_default()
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
    let sent_at_ms = now_epoch_ms();
    let preview_str = preview_summary_for_item(db_path, &item);

    let (is_anon, out_cap_opt, peer_announce) = {
        let Some(weave) = guard.weaves.get_mut(weave_id) else {
            return None;
        };
        weave.preview_update(&preview_str);
        let ann = if weave.kind == WeaveKind::Peer {
            weave.peer_root.clone().zip(weave.peer_dh_pub)
        } else {
            None
        };
        (
            weave.summary.is_anonymous,
            weave.output_caps.first().cloned(),
            ann,
        )
    };
    if let Some((peer_root, peer_dh_pub)) = peer_announce {
        if guard.announced_dm_weaves.insert(weave_id.to_string()) {
            if let Some(weak) = guard.self_ref.clone() {
                TOKIO_RT.spawn(async move {
                    if let Some(node_arc) = weak.upgrade() {
                        announce_dm_slot_async(&node_arc, &peer_root, peer_dh_pub).await;
                    }
                });
            }
        }
    }

    let author_id = if is_anon {
        "anon".to_string()
    } else {
        guard.public_identity.address.clone()
    };

    // Unpack optional `[type ReplyText]` wrapper and hoist `[responds_to ...]` onto Message envelope
    let (content_item, responds_to_opt) = if let Some(ie) = extract_assoc_entries(&item) {
        let itype = ie.get("type").and_then(item_as_str).unwrap_or_default();
        let rto = ie.get("responds_to").or_else(|| ie.get("reply_to")).cloned();
        if itype.eq_ignore_ascii_case("replytext") {
            let txt = ie.get("text").cloned().unwrap_or_else(|| item.clone());
            (txt, rto)
        } else {
            (item, rto)
        }
    } else {
        (item, None)
    };

    if let Some(out_cap) = out_cap_opt {
        let mut rand_id = [0u8; 16];
        if getrandom::getrandom(&mut rand_id).is_err() {
            let fb = Sha256::digest(
                format!("{}:{}:{}", out_cap.stream_id, sent_at_ms, seq_num).as_bytes(),
            );
            rand_id.copy_from_slice(&fb[..16]);
        }
        let msg_id = format!("msg_{}", hex::encode(rand_id));
        let mut msg_pairs = vec![
            (fit!("type"), fit!("Message")),
            (fit!("id"), msg_id.fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("sent_at"), Item::Int(sent_at_ms)),
            (fit!("content"), content_item),
        ];
        if let Some(rto) = responds_to_opt {
            msg_pairs.push((fit!("responds_to"), rto));
        }
        let msg_item: Item = assoc::Association::derive_iter(msg_pairs).fit();
        return Some((out_cap, msg_item));
    }

    // Local-only weaves without a backing output stream
    let mut local_msg = make_message_item(&author_id, "You", sent_at_ms, content_item);
    if let Some(rto) = responds_to_opt {
        if let Some(me) = extract_assoc_entries(&local_msg) {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = me
                .into_iter()
                .map(|(k, v)| (key_item_from_str(&k), v))
                .collect();
            pairs.push((fit!("responds_to"), rto));
            local_msg = assoc::Association::derive_iter(pairs).fit();
        }
    }
    if let Some(weave) = guard.weaves.get_mut(weave_id) {
        weave.items.push(WeaveRecord {
            id: format!("m_{seq_num}"),
            sent_at: sent_at_ms,
            item: local_msg,
        });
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
            stream_writes.push((out_cap, with_relation_edges(msg_item)));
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
            if kcats_p2p::stream_follow(peer_assoc.clone(), spec)
                .into_future()
                .await
                .is_err()
            {
                return;
            }
            let Ok(stream_out) = watch_stream_nodes_at(&db_path, &sid_task, from_seq, false)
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
            while let Ok(row_item) = stream_out.receiver.recv_async().await {
                let Some(row_entries) = extract_assoc_entries(&row_item) else {
                    continue;
                };
                let Some(ev_item) = row_entries.get("item").cloned() else {
                    continue;
                };
                let cur_seq_u64 = match row_entries.get("seq") {
                    Some(Item::Int(n)) if *n >= 0 => *n as u64,
                    _ => local_seq,
                };
                let seq_idx = cur_seq_u64 as usize;
                local_seq = cur_seq_u64.saturating_add(1);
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

                // Gate incoming IntroductionInvite messages against authenticated stream owner & trust path!
                let (self_root, self_dh_sk, contacts_sids, contacts_snap) = {
                    let k = node_live.keys_snapshot();
                    let g = node_live.inner.lock().unwrap();
                    let csids = k.all_contacts_stream_ids(&g.role_caps);
                    (k.root_address, k.dh_secret, csids, g.contacts.clone())
                };
                match evaluate_incoming_intro_invite(
                    &node_live.db_path,
                    &self_root,
                    &contacts_sids,
                    &cap,
                    &msg_item,
                    sent_at,
                ) {
                    IntroGateOutcome::NotIntro => {}
                    IntroGateOutcome::DropSilently => {
                        let mut g = node_live.inner.lock().unwrap();
                        if let Some(w) = g.weaves.get_mut(&wid_task) {
                            w.seen_msg_ids.insert(msg_id);
                        }
                        continue;
                    }
                    IntroGateOutcome::OwnSentIntro { invite_id } => {
                        let mut g = node_live.inner.lock().unwrap();
                        g.intro_statuses
                            .entry(invite_id)
                            .or_insert_with(|| "sent".to_string());
                    }
                    IntroGateOutcome::Accept {
                        mut view,
                        subject_dh,
                        subject_slots,
                    } => {
                        let mut drop_ignored = false;
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            let existing_st = g.intro_statuses.get(&view.invite_id).cloned();
                            if existing_st.as_deref() == Some("ignored") {
                                if let Some(w) = g.weaves.get_mut(&wid_task) {
                                    w.seen_msg_ids.insert(msg_id.clone());
                                }
                                drop_ignored = true;
                            } else if let Some(st) = existing_st {
                                view.status = st;
                            } else {
                                g.intro_statuses
                                    .insert(view.invite_id.clone(), "pending".to_string());
                                g.pending_intro_dh
                                    .insert(view.invite_id.clone(), subject_dh);
                                if !subject_slots.is_empty() {
                                    g.pending_intro_slots
                                        .insert(view.invite_id.clone(), subject_slots);
                                }
                                g.pending_intros.insert(view.invite_id.clone(), view);
                            }
                        }
                        if drop_ignored {
                            continue;
                        }
                    }
                }

                // If this message carries a deniable cross-persona IdentityLinkProof and we haven't
                // synced the linked root stream yet, best-effort sync its public root stream first!
                if let Some(linked_addr) = extract_assoc_entries(&msg_item)
                    .and_then(|me| me.get("content").cloned())
                    .and_then(|c| extract_assoc_entries(&c))
                    .filter(|ce| {
                        ce.get("type")
                            .and_then(item_as_str)
                            .map(|t| t.eq_ignore_ascii_case("identitylinkproof"))
                            .unwrap_or(false)
                    })
                    .and_then(|ce| ce.get("linked_address").and_then(item_as_str))
                {
                    if !contacts_snap.contains_key(&linked_addr)
                        && stream_tree_size_in_store(&node_live.db_path, &linked_addr) == 0
                    {
                        if let Ok(lbytes) = decode_digest_32(&linked_addr) {
                            let r_spec = assoc::Association::derive_iter([
                                (fit!("id"), linked_addr.fit()),
                                (fit!("root-id"), lbytes.to_vec().fit()),
                                (fit!("script-hash"), lbytes.to_vec().fit()),
                                (fit!("kind"), fit!("root")),
                                (fit!("encrypted"), false.fit()),
                                (fit!("timeout-ms"), Item::Int(1000)),
                                (fit!("min-tree-size"), Item::Int(1)),
                                (fit!("share"), true.fit()),
                            ])
                            .fit();
                            let _ = kcats_p2p::stream_sync(peer_assoc.clone(), r_spec)
                                .into_future()
                                .await;
                        }
                    }
                }

                match evaluate_incoming_identity_link(
                    &node_live.db_path,
                    &self_root,
                    &self_dh_sk,
                    &contacts_snap,
                    &cap,
                    &msg_item,
                    sent_at,
                ) {
                    IdentityLinkOutcome::NotLink => {}
                    IdentityLinkOutcome::DropSilently => {
                        let mut g = node_live.inner.lock().unwrap();
                        if let Some(w) = g.weaves.get_mut(&wid_task) {
                            w.seen_msg_ids.insert(msg_id);
                        }
                        continue;
                    }
                    IdentityLinkOutcome::Accept {
                        current_address,
                        linked_address,
                        verified_at_ms,
                    } => {
                        let keys_now = node_live.keys_snapshot();
                        let mut link_writes = Vec::new();
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            queue_verified_links_locked(
                                &node_live.db_path,
                                &keys_now,
                                &mut g,
                                vec![(current_address, linked_address, verified_at_ms)],
                                &mut link_writes,
                            );
                        }
                        flush_pending_writes_async(&peer_assoc, link_writes).await;
                    }
                }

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
                let msg_author_id = extract_assoc_entries(&msg_item)
                    .and_then(|e| e.get("author_id").and_then(item_as_str))
                    .unwrap_or_default();
                let notif_body = message_body_for_notification(&node_live.db_path, &msg_item);
                let msg_for_notify = msg_item.clone();
                let (inserted, watch_sender_root) = {
                    let mut g = node_live.inner.lock().unwrap();
                    let need_profile = !msg_author_id.is_empty()
                        && msg_author_id != "anon"
                        && !local_identity_list(&g).contains(&msg_author_id)
                        && decode_digest_32(&msg_author_id).is_ok()
                        && !g.watched_public_profiles.contains_key(&msg_author_id);
                    let ins = if let Some(w) = g.weaves.get_mut(&wid_task) {
                        insert_weave_record_ordered(&node_live.db_path, w, msg_id, sent_at, msg_item)
                    } else {
                        false
                    };
                    (ins, if need_profile { Some(msg_author_id) } else { None })
                };
                if let Some(sender_root) = watch_sender_root {
                    spawn_public_profile_watcher(&node_live, &sender_root);
                }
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
                    flush_pending_writes_async(&peer_assoc, vec![(out_cap, with_relation_edges(msg_item))]).await;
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

async fn dht_get_bytes_async(peer_assoc: &Item, key: &[u8; 32]) -> Option<Vec<u8>> {
    match kcats_p2p::dht_get(peer_assoc.clone(), key.to_vec().fit())
        .into_future()
        .await
    {
        Ok(Item::Bytes(b)) => Some(b.to_vec()),
        _ => None,
    }
}

async fn dht_put_bytes_async(peer_assoc: &Item, key: &[u8; 32], val: &[u8]) {
    let _ = kcats_p2p::dht_put(peer_assoc.clone(), key.to_vec().fit(), val.to_vec().fit())
        .into_future()
        .await;
}

#[derive(Serialize, Deserialize, Default)]
struct DhtSlotListV1 {
    #[serde(default)]
    slots: Vec<String>,
}

fn sanitize_slot_list(slots: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut set = std::collections::BTreeSet::new();
    for s in slots {
        let clean = s.trim().to_ascii_lowercase();
        if !clean.is_empty() && clean.len() <= 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
            set.insert(clean);
        }
    }
    set.into_iter().collect()
}

fn spawn_own_profile_slot_watcher(node: &Arc<SubverseNode>, slot_hex: &str) {
    let keys = node.keys_snapshot();
    if !keys.provisioned || slot_hex.trim().is_empty() {
        return;
    }
    let prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, slot_hex);
    let already_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&prof_sid);
    if already_watched {
        return;
    }
    let cap = StreamReadCap {
        stream_id: prof_sid.clone(),
        pubkey: keys.root_id_bytes,
        script_hash: Some(keys.root_id_bytes),
        root_id: Some(keys.root_id_bytes),
        key: None,
        secret: None,
    };
    let from_seq = register_read_cap_in_store(&node.db_path, &cap);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let root_id_bytes = keys.root_id_bytes;
    let sid_key = prof_sid.clone();
    let stream_id = prof_sid.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = assoc::Association::derive_iter([
            (fit!("id"), prof_sid.clone().fit()),
            (fit!("pubkey"), root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), root_id_bytes.to_vec().fit()),
            (fit!("root-id"), root_id_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) =
            follow_and_watch_stream_nodes(&db_path, peer_assoc.clone(), spec, &stream_id, from_seq)
                .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            if let Some(e) = extract_assoc_entries(&ev_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                    apply_own_profile_event(&node_live, &peer_assoc, root_id_bytes, &e).await;
                }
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

async fn apply_own_profile_event(
    node_live: &Arc<SubverseNode>,
    pa: &Item,
    root_id_bytes: [u8; 32],
    e: &BTreeMap<String, Item>,
) {
    let av_sid_opt = e.get("avatar_stream").and_then(item_as_str);
    if let Some(ref av_sid) = av_sid_opt {
        sync_capability_with_retry(
            pa,
            &node_live.db_path,
            av_sid.clone(),
            root_id_bytes,
            Some(root_id_bytes),
            None,
            true,
        )
        .await;
    }
    let av_bytes = av_sid_opt
        .as_deref()
        .and_then(|s| resolve_avatar_bytes_from_store(&node_live.db_path, s));
    let ts = parse_subverse_identity_timestamp(e);
    let mut onboarding_promoted = false;
    {
        let mut g = node_live.inner.lock().unwrap();
        let is_genesis_shadow = ts == 0
            && !g.public_identity.display_name.is_empty()
            && !matches!(g.onboarding, OnboardingInternalStage::AwaitingProfile { .. });
        if !is_genesis_shadow {
            if let Some(dn) = e
                .get("display_name")
                .or_else(|| e.get("name"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
            {
                let (initials, handle) = compute_initials_and_handle(&dn);
                g.public_identity.display_name = dn;
                g.public_identity.initials = initials;
                g.public_identity.handle = handle;
            }
            if let Some(b) = e.get("bio").and_then(item_as_str) {
                g.public_identity.bio = b;
            }
            if av_bytes.is_some() {
                g.public_identity.avatar_bytes = av_bytes;
            }
        }
        if matches!(g.onboarding, OnboardingInternalStage::AwaitingProfile { .. }) {
            g.onboarding = OnboardingInternalStage::Ready;
            onboarding_promoted = true;
        }
    }
    if onboarding_promoted {
        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&node_live.host) {
            dr.profile_completed = true;
            let _ = save_drawer_state(&node_live.host, &dr);
        }
        node_live.host.on_event(NodeEvent::OnboardingChanged);
    }
}

fn spawn_sibling_vault_watcher(node: &Arc<SubverseNode>, v_cap: StreamReadCap, from_seq: u64) {
    let v_sid_key = v_cap.stream_id.clone();
    if node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&v_sid_key)
    {
        return;
    }
    let weak_v = Arc::downgrade(node);
    let pa = node.inner.lock().unwrap().peer_assoc.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = v_cap.to_watch_spec(from_seq, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            pa.clone(),
            spec,
            &v_cap.stream_id,
            from_seq,
        )
        .await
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
            match e.get("type").and_then(item_as_str).as_deref() {
                Some("VaultStream") => {
                    let (Some(role), Some(cap)) = (
                        e.get("role").and_then(item_as_str),
                        StreamReadCap::from_item(&ev_item),
                    ) else {
                        continue;
                    };
                    let f = register_read_cap_in_store(&node_live.db_path, &cap);
                    spawn_role_stream_watcher(&node_live, &role, cap, f, true);
                }
                Some("VaultDevice") => {
                    if let Some(rec) = parse_vault_device_entry(&e) {
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            upsert_vault_device_record(&mut g.vault_devices, rec);
                        }
                        node_live.host.on_event(NodeEvent::DevicePairChanged);
                    }
                }
                _ => {}
            }
        }
    });
    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_system_streams.contains_key(&v_sid_key) {
        ah.abort();
    } else {
        g.watched_system_streams.insert(v_sid_key, ah);
    }
}

/// Synchronously registers and hydrates any already-persisted role streams
/// (`settings`, `contacts`, `weaves`) for `sibling_slot` in read-only mode.
#[allow(clippy::too_many_arguments)]
fn hydrate_sibling_role_streams_sync(
    db_path: &Path,
    keys: &NodeKeys,
    sibling_slot: &str,
    guard: &mut SessionInner,
    watchers_out: &mut Vec<(String, StreamReadCap, u64)>,
    display_pumps_out: &mut Vec<(String, flume::Receiver<Item>)>,
    links_out: &mut Vec<(String, String, i64)>,
) -> Vec<(String, StreamReadCap, u64)> {
    let mut role_caps_frontiers = Vec::with_capacity(DEFAULT_ROLES.len());
    for role in DEFAULT_ROLES {
        let rcap = keys.derive_role_read_cap_for_slot(role, sibling_slot);
        let rf = register_read_cap_in_store(db_path, &rcap);
        let (items, _) = read_stream_with_frontier(db_path, &rcap.stream_id);
        match role {
            "settings" => {
                for item in &items {
                    if let Some(e) = extract_assoc_entries(item) {
                        if e.get("type").and_then(item_as_str).as_deref() == Some("NodeSettings") {
                            if let Some(addr) = e.get("shipping_address").and_then(item_as_str) {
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
            }
            "contacts" => {
                for item in &items {
                    if let Some(e) = extract_assoc_entries(item) {
                        match e.get("type").and_then(item_as_str).as_deref() {
                            Some("PeerContact") => {
                                if let (Some(root_addr), Some(dev), Some(dh_pk)) = (
                                    e.get("root_address").and_then(item_as_str),
                                    e.get("device_name").and_then(item_as_str),
                                    e.get("dh_pubkey").and_then(extract_bytes_32),
                                ) {
                                    let auth_pk = e.get("author_pubkey").and_then(extract_bytes_32);
                                    let item_slots = match e.get("device_slots") {
                                        Some(Item::List(l)) => {
                                            sanitize_slot_list(l.iter().filter_map(item_as_str))
                                        }
                                        _ => Vec::new(),
                                    };
                                    let last_seen = e
                                        .get("last_seen_ms")
                                        .and_then(mapper::item_as_i64)
                                        .unwrap_or(0);
                                    let mut merged_slots = guard
                                        .contacts
                                        .get(&root_addr)
                                        .map(|c| c.known_device_slots.clone())
                                        .unwrap_or_default();
                                    merged_slots.extend(item_slots);
                                    let merged_slots = sanitize_slot_list(merged_slots);
                                    guard.contacts.insert(
                                        root_addr.clone(),
                                        PeerContactInfo {
                                            root_address: root_addr,
                                            device_name: dev,
                                            dh_pubkey: dh_pk,
                                            author_pubkey: auth_pk,
                                            known_device_slots: merged_slots,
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
                                    guard.intro_statuses.insert(inv_id, st);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            "weaves" => {
                for item in &items {
                    if let Some((_wid, ws, p_opt, links)) =
                        apply_persisted_weave_item(db_path, keys, true, guard, item)
                    {
                        watchers_out.extend(ws);
                        if let Some(p) = p_opt {
                            display_pumps_out.push(p);
                        }
                        links_out.extend(links);
                    }
                }
            }
            _ => {}
        }
        role_caps_frontiers.push((role.to_string(), rcap, rf));
    }
    role_caps_frontiers
}

/// Mounts a paired sibling device's Vault, role streams, profile stream, and weave outputs
/// **strictly read-only** so offline history & updates converge without ever sharing write keys.
fn attach_sibling_device_slot(node: &Arc<SubverseNode>, sibling_slot: &str) {
    let clean_slot = sibling_slot.trim().to_ascii_lowercase();
    if clean_slot.is_empty() {
        return;
    }
    {
        let mut kw = node.keys.write().unwrap();
        if !kw.provisioned || clean_slot == kw.device_slot_hex {
            return;
        }
        if !kw.known_device_slots.contains(&clean_slot) {
            kw.known_device_slots.push(clean_slot.clone());
        }
    }
    let keys = node.keys_snapshot();
    {
        let mut g = node.inner.lock().unwrap();
        if !g.attached_sibling_slots.insert(clean_slot.clone()) {
            return;
        }
    }

    let v_cap = keys.derive_vault_read_cap_for_slot(&clean_slot);
    let _ = register_read_cap_in_store(&node.db_path, &v_cap);
    let (v_items, vf) = read_stream_with_frontier(&node.db_path, &v_cap.stream_id);
    spawn_sibling_vault_watcher(node, v_cap, vf);

    let (role_caps_frontiers, watchers_to_spawn, pump_list, updated_wids, pending_links, contact_roots, peer_assoc) = {
        let mut guard = node.inner.lock().unwrap();
        for v_item in &v_items {
            if let Some(e) = extract_assoc_entries(v_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("VaultDevice") {
                    if let Some(rec) = parse_vault_device_entry(&e) {
                        upsert_vault_device_record(&mut guard.vault_devices, rec);
                    }
                }
            }
        }
        let mut new_watchers = Vec::new();
        let mut pump_list = Vec::new();
        let mut all_links = Vec::new();
        let role_caps_frontiers = hydrate_sibling_role_streams_sync(
            &node.db_path,
            &keys,
            &clean_slot,
            &mut guard,
            &mut new_watchers,
            &mut pump_list,
            &mut all_links,
        );
        let contact_roots: Vec<String> = guard.contacts.keys().cloned().collect();
        let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);
        let SessionInner {
            ref mut weaves,
            ref contacts,
            ref mut pending_intros,
            ref mut pending_intro_dh,
            ref mut pending_intro_slots,
            ref mut intro_statuses,
            ref role_caps,
            ref peer_assoc,
            ref mut env,
            ref mut notify_dict,
            ref mut weave_dict,
            ref mut subverse_module_ns,
            ref mut extra_module_ns,
            ref extra_modules,
            ..
        } = *guard;

        let (new_env, new_subverse_ns, new_extra_ns) = install_subverse_module(
            env.clone(),
            peer_assoc,
            &keys,
            role_caps,
            subverse_module_ns.as_deref(),
            extra_module_ns,
            extra_modules,
        );
        *notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
        *weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);
        *env = new_env;
        *subverse_module_ns = new_subverse_ns;
        *extra_module_ns = new_extra_ns;

        let mut touched_wids = Vec::new();
        for (wid, weave) in weaves.iter_mut() {
            let mut added_cap = false;
            match weave.kind {
                WeaveKind::Peer => {
                    if let (Some(pr), Some(pdh)) = (weave.peer_root.clone(), weave.peer_dh_pub) {
                        let rcap = keys.derive_my_dm_read_cap_for_slot(&pr, &pdh, &clean_slot);
                        if !weave.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                            weave.input_caps.push(rcap);
                            added_cap = true;
                        }
                    }
                }
                WeaveKind::Group => {
                    let rkey = weave.room_id.as_deref().unwrap_or(wid);
                    let rcap = keys.derive_group_read_cap_for_slot(rkey, &clean_slot);
                    if !weave.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                        weave.input_caps.push(rcap);
                        added_cap = true;
                    }
                }
                _ => {}
            }
            if added_cap {
                let mut ictx = HydrateIntroContext {
                    self_root: &keys.root_address,
                    self_dh_sk: &keys.dh_secret,
                    contacts_sids: contacts_sids.clone(),
                    contacts,
                    pending_intros,
                    pending_intro_dh,
                    pending_intro_slots,
                    intro_statuses,
                    pending_links: Vec::new(),
                };
                for (c, f) in hydrate_weave_inputs_sync(&node.db_path, weave, Some(&mut ictx)) {
                    new_watchers.push((wid.clone(), c, f));
                }
                all_links.extend(ictx.pending_links);
                touched_wids.push(wid.clone());
            }
        }
        (
            role_caps_frontiers,
            new_watchers,
            pump_list,
            touched_wids,
            all_links,
            contact_roots,
            peer_assoc.clone(),
        )
    };

    for (role, rcap, rf) in role_caps_frontiers {
        spawn_role_stream_watcher(node, &role, rcap, rf, true);
    }
    spawn_own_profile_slot_watcher(node, &clean_slot);
    for c_root in contact_roots {
        spawn_public_profile_watcher(node, &c_root);
    }
    for (pwid, rx) in pump_list {
        spawn_weave_display_pump(Arc::downgrade(node), pwid, rx);
    }
    if !pending_links.is_empty() {
        let mut writes = Vec::new();
        {
            let mut guard = node.inner.lock().unwrap();
            queue_verified_links_locked(&node.db_path, &keys, &mut guard, pending_links, &mut writes);
        }
        flush_pending_writes_sync(&peer_assoc, writes);
    }
    if !watchers_to_spawn.is_empty() {
        spawn_weave_input_watchers(node, watchers_to_spawn);
        spawn_weave_local_input_pumps(node);
    }
    for wid in updated_wids {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
}

async fn sync_device_manifest_async(node: &Arc<SubverseNode>) {
    let keys = node.keys_snapshot();
    if !keys.provisioned {
        return;
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let (dht_key, aead_key) = device_manifest_dht_keys(&keys.vault_master_secret);
    let aad = b"subverse-device-manifest-v1";

    let mut remote_slots: Vec<String> = Vec::new();
    let had_remote = if let Some(ct) = dht_get_bytes_async(&peer_assoc, &dht_key).await {
        if let Ok(pt) = graph_store::aead_open(&aead_key, &[], aad, &ct) {
            if let Ok(parsed) = serde_json::from_slice::<DhtSlotListV1>(&pt) {
                remote_slots = sanitize_slot_list(parsed.slots);
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };

    let mut local_plus = keys.known_device_slots.clone();
    if !keys.device_slot_hex.is_empty() {
        local_plus.push(keys.device_slot_hex.clone());
    }
    local_plus.extend(remote_slots.iter().cloned());
    let merged = sanitize_slot_list(local_plus);

    if !had_remote || merged != remote_slots {
        if let Ok(pt) = serde_json::to_vec(&DhtSlotListV1 {
            slots: merged.clone(),
        }) {
            if let Ok(ct) = graph_store::aead_seal(&aead_key, &[], aad, &pt) {
                dht_put_bytes_async(&peer_assoc, &dht_key, &ct).await;
            }
        }
    }

    let prev_sorted = sanitize_slot_list(keys.known_device_slots.clone());
    if merged != prev_sorted {
        {
            let mut kw = node.keys.write().unwrap();
            kw.known_device_slots = merged.clone();
        }
        if let Some((mut dr, _)) = load_or_migrate_drawer_state(&node.host) {
            dr.known_device_slots = merged.clone();
            let _ = save_drawer_state(&node.host, &dr);
        }
    }

    for slot in &merged {
        if slot != &keys.device_slot_hex {
            attach_sibling_device_slot(node, slot);
        }
    }
}

async fn sync_profile_slots_async(node: &Arc<SubverseNode>) {
    let keys = node.keys_snapshot();
    if !keys.provisioned || keys.device_slot_hex.is_empty() {
        return;
    }
    let my_prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
    if stream_tree_size_in_store(&node.db_path, &my_prof_sid) == 0 {
        return;
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let dht_key = profile_slots_dht_key(&keys.root_id_bytes);
    let remote_slots = dht_get_bytes_async(&peer_assoc, &dht_key)
        .await
        .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
        .map(|p| sanitize_slot_list(p.slots))
        .unwrap_or_default();

    let mut combined = remote_slots.clone();
    combined.push(keys.device_slot_hex.clone());
    let merged = sanitize_slot_list(combined);

    if merged != remote_slots {
        if let Ok(raw) = serde_json::to_vec(&DhtSlotListV1 { slots: merged }) {
            dht_put_bytes_async(&peer_assoc, &dht_key, &raw).await;
        }
    }
}

fn spawn_public_profile_slot_watcher(
    node: &Arc<SubverseNode>,
    peer_root: &str,
    peer_root_bytes: [u8; 32],
    slot_hex: &str,
) {
    let clean_slot = slot_hex.trim().to_ascii_lowercase();
    if clean_slot.is_empty() {
        return;
    }
    let prof_sid = derive_profile_stream_id_for_slot(&peer_root_bytes, &clean_slot);
    if node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&prof_sid)
    {
        return;
    }
    let cap = StreamReadCap {
        stream_id: prof_sid.clone(),
        pubkey: peer_root_bytes,
        script_hash: Some(peer_root_bytes),
        root_id: Some(peer_root_bytes),
        key: None,
        secret: None,
    };
    let from_seq = register_read_cap_in_store(&node.db_path, &cap);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let _peer_root_owned = peer_root.to_string();
    let sid_key = prof_sid.clone();
    let stream_id = prof_sid.clone();
    let db_path = node.db_path.clone();
    let join = TOKIO_RT.spawn(async move {
        let spec = assoc::Association::derive_iter([
            (fit!("id"), prof_sid.fit()),
            (fit!("pubkey"), peer_root_bytes.to_vec().fit()),
            (fit!("script-hash"), peer_root_bytes.to_vec().fit()),
            (fit!("root-id"), peer_root_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) =
            follow_and_watch_stream_nodes(&db_path, peer_assoc.clone(), spec, &stream_id, from_seq)
                .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            if let Some(e) = extract_assoc_entries(&ev_item) {
                if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                    if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                        sync_capability_with_retry(
                            &peer_assoc,
                            &node_live.db_path,
                            av_sid,
                            peer_root_bytes,
                            Some(peer_root_bytes),
                            None,
                            true,
                        )
                        .await;
                    }
                }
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

async fn poll_contact_profile_slots_async(node: &Arc<SubverseNode>) {
    let (peer_assoc, contacts_list) = {
        let g = node.inner.lock().unwrap();
        (
            g.peer_assoc.clone(),
            g.contacts
                .iter()
                .map(|(r, c)| (r.clone(), c.known_device_slots.clone()))
                .collect::<Vec<_>>(),
        )
    };
    for (root_addr, existing_slots) in contacts_list {
        let Ok(root_bytes) = decode_digest_32(&root_addr) else {
            continue;
        };
        let dht_key = profile_slots_dht_key(&root_bytes);
        let remote_slots = dht_get_bytes_async(&peer_assoc, &dht_key)
            .await
            .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
            .map(|p| sanitize_slot_list(p.slots))
            .unwrap_or_default();
        let mut combined = existing_slots.clone();
        combined.extend(remote_slots);
        let merged = sanitize_slot_list(combined);
        if merged != existing_slots {
            let mut g = node.inner.lock().unwrap();
            if let Some(c) = g.contacts.get_mut(&root_addr) {
                c.known_device_slots = merged.clone();
            }
        }
        for slot in &merged {
            spawn_public_profile_slot_watcher(node, &root_addr, root_bytes, slot);
        }
    }
}

async fn announce_dm_slot_async(node: &Arc<SubverseNode>, peer_root: &str, peer_dh_pub: [u8; 32]) {
    let keys = node.keys_snapshot();
    if !keys.provisioned || keys.device_slot_hex.is_empty() {
        return;
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let shared = dh_shared_secret(&keys.dh_secret, &peer_dh_pub);
    let (dht_key, aead_key) = dm_slots_dht_keys(&shared, &keys.root_address, peer_root);
    let aad = format!("subverse-dm-slots-v1:{}->{peer_root}", keys.root_address);

    let remote_slots = match dht_get_bytes_async(&peer_assoc, &dht_key).await {
        Some(ct) => graph_store::aead_open(&aead_key, &[], aad.as_bytes(), &ct)
            .ok()
            .and_then(|pt| serde_json::from_slice::<DhtSlotListV1>(&pt).ok())
            .map(|p| sanitize_slot_list(p.slots))
            .unwrap_or_default(),
        None => Vec::new(),
    };
    let mut combined = remote_slots.clone();
    combined.push(keys.device_slot_hex.clone());
    let merged = sanitize_slot_list(combined);
    if !merged.is_empty() && merged != remote_slots {
        if let Ok(pt) = serde_json::to_vec(&DhtSlotListV1 { slots: merged }) {
            if let Ok(ct) = graph_store::aead_seal(&aead_key, &[], aad.as_bytes(), &pt) {
                dht_put_bytes_async(&peer_assoc, &dht_key, &ct).await;
            }
        }
    }
}

async fn poll_peer_dm_slots_async(node: &Arc<SubverseNode>) {
    let keys = node.keys_snapshot();
    if !keys.provisioned {
        return;
    }
    let (peer_assoc, peers) = {
        let g = node.inner.lock().unwrap();
        let list: Vec<(String, String, [u8; 32], Option<[u8; 32]>)> = g
            .weaves
            .iter()
            .filter_map(|(wid, w)| {
                if w.kind == WeaveKind::Peer {
                    Some((
                        wid.clone(),
                        w.peer_root.clone()?,
                        w.peer_dh_pub?,
                        w.peer_author_pk,
                    ))
                } else {
                    None
                }
            })
            .collect();
        (g.peer_assoc.clone(), list)
    };

    let mut all_watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
    let mut all_links: Vec<(String, String, i64)> = Vec::new();
    let mut updated_wids: Vec<String> = Vec::new();

    for (wid, peer_root, peer_dh_pub, peer_author_pk) in peers {
        let shared = dh_shared_secret(&keys.dh_secret, &peer_dh_pub);
        let (in_dht_key, in_aead_key) = dm_slots_dht_keys(&shared, &peer_root, &keys.root_address);
        let in_aad = format!("subverse-dm-slots-v1:{peer_root}->{}", keys.root_address);
        let peer_slots = match dht_get_bytes_async(&peer_assoc, &in_dht_key).await {
            Some(ct) => graph_store::aead_open(&in_aead_key, &[], in_aad.as_bytes(), &ct)
                .ok()
                .and_then(|pt| serde_json::from_slice::<DhtSlotListV1>(&pt).ok())
                .map(|p| sanitize_slot_list(p.slots))
                .unwrap_or_default(),
            None => Vec::new(),
        };

        let (out_dht_key, out_aead_key) = dm_slots_dht_keys(&shared, &keys.root_address, &peer_root);
        let out_aad = format!("subverse-dm-slots-v1:{}->{peer_root}", keys.root_address);
        let own_remote_slots = match dht_get_bytes_async(&peer_assoc, &out_dht_key).await {
            Some(ct) => graph_store::aead_open(&out_aead_key, &[], out_aad.as_bytes(), &ct)
                .ok()
                .and_then(|pt| serde_json::from_slice::<DhtSlotListV1>(&pt).ok())
                .map(|p| sanitize_slot_list(p.slots))
                .unwrap_or_default(),
            None => Vec::new(),
        };

        let my_out_sid = keys.derive_my_dm_out_cap(&peer_root, &peer_dh_pub).stream_id;
        let should_announce = stream_tree_size_in_store(&node.db_path, &my_out_sid) > 0
            && (!own_remote_slots.contains(&keys.device_slot_hex)
                || !node.inner.lock().unwrap().announced_dm_weaves.contains(&wid));
        if should_announce {
            node.inner.lock().unwrap().announced_dm_weaves.insert(wid.clone());
            announce_dm_slot_async(node, &peer_root, peer_dh_pub).await;
        }

        let mut g = node.inner.lock().unwrap();
        let contacts_sids = keys.all_contacts_stream_ids(&g.role_caps);
        if let Some(c) = g.contacts.get_mut(&peer_root) {
            let mut merged = c.known_device_slots.clone();
            merged.extend(peer_slots.iter().cloned());
            c.known_device_slots = sanitize_slot_list(merged);
        }
        let SessionInner {
            ref mut weaves,
            ref contacts,
            ref mut pending_intros,
            ref mut pending_intro_dh,
            ref mut pending_intro_slots,
            ref mut intro_statuses,
            ..
        } = *g;
        if let Some(w) = weaves.get_mut(&wid) {
            let mut added = false;
            for slot in &peer_slots {
                let rcap = keys.derive_peer_in_cap_for_slot(
                    &peer_root,
                    &peer_dh_pub,
                    peer_author_pk.as_ref(),
                    Some(slot),
                );
                if !w.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                    w.input_caps.push(rcap);
                    added = true;
                }
            }
            for slot in &own_remote_slots {
                let rcap = keys.derive_my_dm_read_cap_for_slot(&peer_root, &peer_dh_pub, slot);
                if !w.input_caps.iter().any(|c| c.stream_id == rcap.stream_id) {
                    w.input_caps.push(rcap);
                    added = true;
                }
            }
            if added {
                let mut ictx = HydrateIntroContext {
                    self_root: &keys.root_address,
                    self_dh_sk: &keys.dh_secret,
                    contacts_sids,
                    contacts,
                    pending_intros,
                    pending_intro_dh,
                    pending_intro_slots,
                    intro_statuses,
                    pending_links: Vec::new(),
                };
                for (c, f) in hydrate_weave_inputs_sync(&node.db_path, w, Some(&mut ictx)) {
                    all_watchers.push((wid.clone(), c, f));
                }
                all_links.extend(ictx.pending_links);
                updated_wids.push(wid);
            }
        }
    }

    if !all_links.is_empty() {
        let mut writes = Vec::new();
        {
            let mut g = node.inner.lock().unwrap();
            queue_verified_links_locked(&node.db_path, &keys, &mut g, all_links, &mut writes);
        }
        flush_pending_writes_async(&peer_assoc, writes).await;
    }
    if !all_watchers.is_empty() {
        spawn_weave_input_watchers(node, all_watchers);
    }
    for wid in updated_wids {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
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
    let keys = node.keys_snapshot();
    if !keys.provisioned {
        return;
    }
    let weak_node = Arc::downgrade(node);
    let (peer_assoc, role_caps) = {
        let g = node.inner.lock().unwrap();
        (g.peer_assoc.clone(), g.role_caps.clone())
    };

    // 1. Root Public Identity Stream watcher (genesis + delegations + revocations)
    {
        let root_sid = keys.root_address.clone();
        let root_id_bytes = keys.root_id_bytes;
        let weak_r = Weak::clone(&weak_node);
        let pa = peer_assoc.clone();
        let rsid_key = root_sid.clone();
        let stream_id = root_sid.clone();
        let db_path = node.db_path.clone();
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
            let Ok(stream_out) = follow_and_watch_stream_nodes(
                &db_path,
                pa.clone(),
                spec,
                &stream_id,
                root_frontier,
            )
            .await
            else {
                return;
            };
            while let Ok(ev_item) = stream_out.receiver.recv_async().await {
                let Some(node_live) = weak_r.upgrade() else {
                    return;
                };
                if let Some(e) = extract_assoc_entries(&ev_item) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("SubverseIdentity") {
                        apply_own_profile_event(&node_live, &pa, root_id_bytes, &e).await;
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

    // 1b. Own per-device profile(slot) watcher
    spawn_own_profile_slot_watcher(node, &keys.device_slot_hex);

    // 2. Private Vault Stream watcher (own device write slot)
    {
        let v_cap = keys.vault_cap.to_read_cap();
        let v_sid_key = v_cap.stream_id.clone();
        let weak_v = Weak::clone(&weak_node);
        let pa = peer_assoc.clone();
        let db_path = node.db_path.clone();
        let join = TOKIO_RT.spawn(async move {
            let spec = v_cap.to_watch_spec(vault_frontier, true);
            let Ok(stream_out) = follow_and_watch_stream_nodes(
                &db_path,
                pa.clone(),
                spec,
                &v_cap.stream_id,
                vault_frontier,
            )
            .await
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
                match e.get("type").and_then(item_as_str).as_deref() {
                    Some("VaultStream") => {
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
                            g.role_caps.insert(role.clone(), cap.clone()).map(|c| c.stream_id)
                        };
                        if prev_sid.as_deref() != Some(cap.stream_id.as_str()) {
                            spawn_role_stream_watcher(&node_live, &role, cap.to_read_cap(), 0, false);
                        }
                    }
                    Some("VaultDevice") => {
                        if let Some(rec) = parse_vault_device_entry(&e) {
                            {
                                let mut g = node_live.inner.lock().unwrap();
                                upsert_vault_device_record(&mut g.vault_devices, rec);
                            }
                            node_live.host.on_event(NodeEvent::DevicePairChanged);
                        }
                    }
                    _ => {}
                }
            }
        });
        node.inner
            .lock()
            .unwrap()
            .watched_system_streams
            .insert(v_sid_key, join.abort_handle());
    }

    // 3. Own device role substream watchers
    if let Some(wcap) = role_caps.get("weaves").cloned() {
        spawn_role_stream_watcher(node, "weaves", wcap.to_read_cap(), weaves_frontier, false);
    }
    if let Some(scap) = role_caps.get("settings").cloned() {
        spawn_role_stream_watcher(node, "settings", scap.to_read_cap(), settings_frontier, false);
    }
    if let Some(ccap) = role_caps.get("contacts").cloned() {
        spawn_role_stream_watcher(node, "contacts", ccap.to_read_cap(), contacts_frontier, false);
    }
    if let Some(mcap) = role_caps.get("media").cloned() {
        let mf = read_stream_with_frontier(&node.db_path, &mcap.stream_id).1;
        spawn_role_stream_watcher(node, "media", mcap.to_read_cap(), mf, false);
    }

    // 4. Strictly read-only watchers for all paired sibling device slots
    for slot in &keys.known_device_slots {
        if slot != &keys.device_slot_hex {
            attach_sibling_device_slot(node, slot);
        }
    }
}

fn spawn_role_stream_watcher(
    node: &Arc<SubverseNode>,
    role: &str,
    read_cap: StreamReadCap,
    from_seq: u64,
    from_sibling: bool,
) {
    let already_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_system_streams
        .contains_key(&read_cap.stream_id);
    if already_watched {
        return;
    }
    let weak_node = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let role_name = role.to_string();
    let sid_key = read_cap.stream_id.clone();
    let db_path = node.db_path.clone();

    let join = TOKIO_RT.spawn(async move {
        let spec = read_cap.to_watch_spec(from_seq, true);
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &read_cap.stream_id,
            from_seq,
        )
        .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            let keys = node_live.keys_snapshot();
            match role_name.as_str() {
                "weaves" => {
                    let res = {
                        let mut g = node_live.inner.lock().unwrap();
                        apply_persisted_weave_item(
                            &node_live.db_path,
                            &keys,
                            from_sibling,
                            &mut g,
                            &ev_item,
                        )
                    };
                    if let Some((wid, watchers, pump_opt, pending_links)) = res {
                        if !pending_links.is_empty() {
                            let mut link_writes = Vec::new();
                            {
                                let mut g = node_live.inner.lock().unwrap();
                                queue_verified_links_locked(
                                    &node_live.db_path,
                                    &keys,
                                    &mut g,
                                    pending_links,
                                    &mut link_writes,
                                );
                            }
                            flush_pending_writes_async(&peer_assoc, link_writes).await;
                        }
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
                        match e.get("type").and_then(item_as_str).as_deref() {
                            Some("PeerContact") => {
                                if let (Some(root_addr), Some(dev), Some(dh_pk)) = (
                                    e.get("root_address").and_then(item_as_str),
                                    e.get("device_name").and_then(item_as_str),
                                    e.get("dh_pubkey").and_then(extract_bytes_32),
                                ) {
                                    let auth_pk = e.get("author_pubkey").and_then(extract_bytes_32);
                                    let item_slots = match e.get("device_slots") {
                                        Some(Item::List(l)) => {
                                            sanitize_slot_list(l.iter().filter_map(item_as_str))
                                        }
                                        _ => Vec::new(),
                                    };
                                    let last_seen = e
                                        .get("last_seen_ms")
                                        .and_then(mapper::item_as_i64)
                                        .unwrap_or(0);
                                    let mut extra_watchers = Vec::new();
                                    let peer_wid = format!(
                                        "peer:{}",
                                        &root_addr[..16.min(root_addr.len())]
                                    );
                                    {
                                        let mut g = node_live.inner.lock().unwrap();
                                        let mut merged_slots = g
                                            .contacts
                                            .get(&root_addr)
                                            .map(|c| c.known_device_slots.clone())
                                            .unwrap_or_default();
                                        merged_slots.extend(item_slots.iter().cloned());
                                        let merged_slots = sanitize_slot_list(merged_slots);
                                        g.contacts.insert(
                                            root_addr.clone(),
                                            PeerContactInfo {
                                                root_address: root_addr.clone(),
                                                device_name: dev,
                                                dh_pubkey: dh_pk,
                                                author_pubkey: auth_pk,
                                                known_device_slots: merged_slots.clone(),
                                                last_seen_ms: last_seen,
                                            },
                                        );
                                        let contacts_sids = keys.all_contacts_stream_ids(&g.role_caps);
                                        let SessionInner {
                                            ref mut weaves,
                                            ref contacts,
                                            ref mut pending_intros,
                                            ref mut pending_intro_dh,
                                            ref mut pending_intro_slots,
                                            ref mut intro_statuses,
                                            ..
                                        } = *g;
                                        if let Some(w) = weaves.get_mut(&peer_wid) {
                                            let mut added = false;
                                            for slot in &merged_slots {
                                                let rcap = keys.derive_peer_in_cap_for_slot(
                                                    &root_addr,
                                                    &dh_pk,
                                                    auth_pk.as_ref(),
                                                    Some(slot),
                                                );
                                                if !w
                                                    .input_caps
                                                    .iter()
                                                    .any(|c| c.stream_id == rcap.stream_id)
                                                {
                                                    w.input_caps.push(rcap);
                                                    added = true;
                                                }
                                            }
                                            if added {
                                                let mut ictx = HydrateIntroContext {
                                                    self_root: &keys.root_address,
                                                    self_dh_sk: &keys.dh_secret,
                                                    contacts_sids,
                                                    contacts,
                                                    pending_intros,
                                                    pending_intro_dh,
                                                    pending_intro_slots,
                                                    intro_statuses,
                                                    pending_links: Vec::new(),
                                                };
                                                for (c, f) in hydrate_weave_inputs_sync(
                                                    &node_live.db_path,
                                                    w,
                                                    Some(&mut ictx),
                                                ) {
                                                    extra_watchers.push((peer_wid.clone(), c, f));
                                                }
                                            }
                                        }
                                    }
                                    spawn_public_profile_watcher(&node_live, &root_addr);
                                    if !extra_watchers.is_empty() {
                                        spawn_weave_input_watchers(&node_live, extra_watchers);
                                        node_live
                                            .host
                                            .on_event(NodeEvent::WeaveUpdated { weave_id: peer_wid });
                                    }
                                }
                            }
                            Some("IntroDecision") => {
                                if let (Some(inv_id), Some(st)) = (
                                    e.get("invite_id").and_then(item_as_str),
                                    e.get("status").and_then(item_as_str),
                                ) {
                                    let mut g = node_live.inner.lock().unwrap();
                                    g.pending_intros.remove(&inv_id);
                                    g.pending_intro_dh.remove(&inv_id);
                                    g.pending_intro_slots.remove(&inv_id);
                                    g.intro_statuses.insert(inv_id, st);
                                }
                            }
                            _ => {}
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

/// Watches a trusted contact's public root + per-device `profile(slot)` streams so their
/// `SubverseIdentity`, `Person`, checked public contact endpoints, `DiffieHellmanKey` rotations,
/// and `avatar_stream` automatically sync into `subverse.db` (`_asserter = peer_root`).
fn spawn_public_profile_watcher(node: &Arc<SubverseNode>, peer_root: &str) {
    let clean_root = peer_root.trim();
    if clean_root.is_empty() || clean_root == node.keys_snapshot().root_address {
        return;
    }
    let Ok(peer_root_bytes) = decode_digest_32(clean_root) else {
        return;
    };

    let known_slots = {
        let g = node.inner.lock().unwrap();
        g.contacts
            .get(clean_root)
            .map(|c| c.known_device_slots.clone())
            .unwrap_or_default()
    };
    for slot in &known_slots {
        spawn_public_profile_slot_watcher(node, clean_root, peer_root_bytes, slot);
    }

    let already_root_watched = node
        .inner
        .lock()
        .unwrap()
        .watched_public_profiles
        .contains_key(clean_root);
    if already_root_watched {
        return;
    }

    let from_seq = read_stream_with_frontier(&node.db_path, clean_root).1;
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let weak_node = Arc::downgrade(node);
    let root_str = clean_root.to_string();
    let root_key = clean_root.to_string();
    let db_path = node.db_path.clone();

    let join = TOKIO_RT.spawn(async move {
        // Also check DHT `subverse-profile-slots-v1` immediately so contact device profile edits sync ASAP.
        let dht_slots = dht_get_bytes_async(&peer_assoc, &profile_slots_dht_key(&peer_root_bytes))
            .await
            .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
            .map(|p| sanitize_slot_list(p.slots))
            .unwrap_or_default();
        if !dht_slots.is_empty() {
            if let Some(nl) = weak_node.upgrade() {
                {
                    let mut g = nl.inner.lock().unwrap();
                    if let Some(c) = g.contacts.get_mut(&root_str) {
                        let mut combined = c.known_device_slots.clone();
                        combined.extend(dht_slots.iter().cloned());
                        c.known_device_slots = sanitize_slot_list(combined);
                    }
                }
                for slot in &dht_slots {
                    spawn_public_profile_slot_watcher(&nl, &root_str, peer_root_bytes, slot);
                }
            }
        }

        let spec = assoc::Association::derive_iter([
            (fit!("id"), root_str.clone().fit()),
            (fit!("script-hash"), peer_root_bytes.to_vec().fit()),
            (fit!("root-id"), peer_root_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("from-seq"), Item::Int(from_seq as i64)),
            (fit!("share"), true.fit()),
        ])
        .fit();
        let Ok(stream_out) = follow_and_watch_stream_nodes(
            &db_path,
            peer_assoc.clone(),
            spec,
            &root_str,
            from_seq,
        )
        .await
        else {
            return;
        };
        while let Ok(ev_item) = stream_out.receiver.recv_async().await {
            let Some(node_live) = weak_node.upgrade() else {
                return;
            };
            if let Some(e) = extract_assoc_entries(&ev_item) {
                match e.get("type").and_then(item_as_str).as_deref() {
                    Some("SubverseIdentity") => {
                        if let Some(av_sid) = e.get("avatar_stream").and_then(item_as_str) {
                            sync_capability_with_retry(
                                &peer_assoc,
                                &node_live.db_path,
                                av_sid,
                                peer_root_bytes,
                                Some(peer_root_bytes),
                                None,
                                true,
                            )
                            .await;
                        }
                    }
                    Some("DiffieHellmanKey") => {
                        if let Some(new_dh) = e.get("pubkey").and_then(extract_bytes_32) {
                            let mut g = node_live.inner.lock().unwrap();
                            if let Some(c) = g.contacts.get_mut(&root_str) {
                                c.dh_pubkey = new_dh;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    let ah = join.abort_handle();
    let mut g = node.inner.lock().unwrap();
    if g.watched_public_profiles.contains_key(&root_key) {
        ah.abort();
    } else {
        g.watched_public_profiles.insert(root_key, ah);
    }
}

pub const DEFAULT_RELAY_MULTIADDR: &str = "/dns6/home.jweiss.com/tcp/41017";

async fn dial_configured_relays_async(
    peer_assoc: &Item,
    saved_relays: &[String],
    online: bool,
    use_default_relay: bool,
) {
    if online || cfg!(test) {
        for r in saved_relays {
            let _ = kcats_p2p::peer_relay(peer_assoc.clone(), r.clone().fit())
                .into_future()
                .await;
        }
        if use_default_relay
            && !cfg!(test)
            && !saved_relays.iter().any(|r| r == DEFAULT_RELAY_MULTIADDR)
        {
            let _ = kcats_p2p::peer_relay(
                peer_assoc.clone(),
                DEFAULT_RELAY_MULTIADDR.to_string().fit(),
            )
            .into_future()
            .await;
        }
        #[cfg(all(target_os = "android", target_arch = "x86_64", not(test)))]
        {
            let _ = kcats_p2p::peer_relay(
                peer_assoc.clone(),
                "/ip4/10.0.2.2/tcp/41017".to_string().fit(),
            )
            .into_future()
            .await;
        }
    }
    #[cfg(all(target_os = "android", not(test)))]
    {
        let usb_tunnel_up = tokio::task::spawn_blocking(|| {
            std::net::TcpStream::connect_timeout(
                &std::net::SocketAddr::from(([127, 0, 0, 1], 41017)),
                Duration::from_millis(80),
            )
            .is_ok()
        })
        .await
        .unwrap_or(false);
        if usb_tunnel_up {
            let _ = kcats_p2p::peer_relay(
                peer_assoc.clone(),
                "/ip4/127.0.0.1/tcp/41017".to_string().fit(),
            )
            .into_future()
            .await;
        }
    }
}

async fn run_slot_sync_async(node: &Arc<SubverseNode>) {
    sync_profile_slots_async(node).await;
    sync_device_manifest_async(node).await;
    poll_peer_dm_slots_async(node).await;
    poll_contact_profile_slots_async(node).await;
}

fn compute_bg_worker_wait(
    prev_count: usize,
    online: bool,
    ac: bool,
    fg: bool,
    relay_backoff_secs: u64,
) -> Duration {
    if prev_count == 0 {
        if !online && !cfg!(test) {
            Duration::from_secs(3600)
        } else {
            Duration::from_secs(relay_backoff_secs.clamp(10, 300))
        }
    } else if cfg!(test) {
        Duration::from_secs(3)
    } else if cfg!(all(not(target_os = "android"), not(test))) {
        Duration::from_secs(60)
    } else if !ac && !fg {
        Duration::from_secs(1800)
    } else {
        Duration::from_secs(300)
    }
}

/// Event-driven background Tokio mesh task:
/// - Connects saved relays and the default IPv6 relay hub (with exponential backoff when offline/disconnected).
/// - Subscribes to `peer_subscribe_count` so peer count changes and initial slot syncs run instantaneously with zero polling.
/// - Runs periodic slot polling infrequently on AC/foreground (5m) and minimally on battery background (30m).
fn spawn_background_mesh_worker(weak_node: Weak<SubverseNode>) {
    TOKIO_RT.spawn(async move {
        let Some(node_init) = weak_node.upgrade() else {
            return;
        };
        let (pa_init, relays_init, online_init, use_default_relay) = {
            let g = node_init.inner.lock().unwrap();
            (
                g.peer_assoc.clone(),
                g.saved_relays.clone(),
                node_init.state_hub.latest_network().online,
                node_init.use_default_relay,
            )
        };
        let Ok(mut peer_count_rx) = kcats_p2p::peer_subscribe_count(pa_init.clone()) else {
            return;
        };
        let mut wake_rx = node_init.mesh_wake_tx.subscribe();
        drop(node_init);

        dial_configured_relays_async(&pa_init, &relays_init, online_init, use_default_relay).await;

        let mut prev_count = *peer_count_rx.borrow_and_update();
        let mut last_slot_sync: Option<Instant> = None;
        let mut relay_backoff_secs: u64 = 10;
        #[cfg(all(not(target_os = "android"), not(test)))]
        let mut last_desktop_refresh: Option<Instant> = None;

        if prev_count > 0 {
            if let Some(node) = weak_node.upgrade() {
                let changed = {
                    let mut g = node.inner.lock().unwrap();
                    if prev_count != g.last_peer_count {
                        g.last_peer_count = prev_count;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    node.host.on_event(NodeEvent::PeersChanged {
                        count: prev_count as u32,
                    });
                }
                if node.keys_snapshot().provisioned {
                    last_slot_sync = Some(Instant::now());
                    run_slot_sync_async(&node).await;
                }
            } else {
                return;
            }
        }

        let init_wait = {
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let net = node.state_hub.latest_network();
            let pow = node.state_hub.latest_power();
            let fg = node
                .app_foreground
                .load(std::sync::atomic::Ordering::Relaxed);
            compute_bg_worker_wait(
                prev_count,
                net.online,
                is_ac_power_snapshot(&pow),
                fg,
                relay_backoff_secs,
            )
        };
        let timer = tokio::time::sleep(init_wait);
        tokio::pin!(timer);

        loop {
            tokio::select! {
                res = peer_count_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let count = *peer_count_rx.borrow_and_update();
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    let changed = {
                        let mut g = node.inner.lock().unwrap();
                        if count != g.last_peer_count {
                            g.last_peer_count = count;
                            true
                        } else {
                            false
                        }
                    };
                    if changed {
                        node.host.on_event(NodeEvent::PeersChanged {
                            count: count as u32,
                        });
                    }
                    let dropped_to_zero = prev_count > 0 && count == 0;
                    if count > 0 || dropped_to_zero {
                        relay_backoff_secs = 10;
                    }
                    #[cfg(all(not(target_os = "android"), not(test)))]
                    if dropped_to_zero {
                        let prev_net = node.state_hub.latest_network();
                        let new_net_host = node.host.network_state();
                        let new_net_snap = to_net_snapshot(&new_net_host);
                        if new_net_snap != prev_net {
                            last_desktop_refresh = Some(Instant::now());
                            node.notify_network_changed(new_net_host);
                        } else if new_net_host.online
                            && last_desktop_refresh
                                .is_none_or(|t| t.elapsed() >= Duration::from_secs(15))
                        {
                            last_desktop_refresh = Some(Instant::now());
                            let pa = {
                                let g = node.inner.lock().unwrap();
                                g.peer_assoc.clone()
                            };
                            TOKIO_RT.spawn(async move {
                                let _ = kcats_p2p::peer_refresh_network(pa)
                                    .into_future()
                                    .await;
                            });
                        }
                    }
                    if count > prev_count
                        && node.keys_snapshot().provisioned
                        && (prev_count == 0
                            || last_slot_sync.is_none_or(|t| t.elapsed() >= Duration::from_secs(3)))
                    {
                        last_slot_sync = Some(Instant::now());
                        run_slot_sync_async(&node).await;
                    }
                    prev_count = count;

                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);
                    let next_wait = if dropped_to_zero && (net.online || cfg!(test)) {
                        Duration::from_secs(2)
                    } else {
                        compute_bg_worker_wait(
                            prev_count,
                            net.online,
                            is_ac_power_snapshot(&pow),
                            fg,
                            relay_backoff_secs,
                        )
                    };
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
                res = wake_rx.changed() => {
                    if res.is_err() {
                        return;
                    }
                    let _ = wake_rx.borrow_and_update();
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let ac = is_ac_power_snapshot(&pow);
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);

                    if prev_count == 0 && (net.online || cfg!(test)) {
                        relay_backoff_secs = 10;
                        let (pa, relays) = {
                            let g = node.inner.lock().unwrap();
                            (g.peer_assoc.clone(), g.saved_relays.clone())
                        };
                        dial_configured_relays_async(&pa, &relays, net.online, node.use_default_relay).await;
                    } else if prev_count > 0
                        && node.keys_snapshot().provisioned
                        && (fg || ac)
                        && last_slot_sync.is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
                    {
                        last_slot_sync = Some(Instant::now());
                        run_slot_sync_async(&node).await;
                    }

                    let next_wait = compute_bg_worker_wait(
                        prev_count,
                        net.online,
                        ac,
                        fg,
                        relay_backoff_secs,
                    );
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
                _ = &mut timer => {
                    let Some(node) = weak_node.upgrade() else {
                        return;
                    };
                    #[cfg(all(not(target_os = "android"), not(test)))]
                    {
                        let prev_net = node.state_hub.latest_network();
                        let new_net_host = node.host.network_state();
                        let new_net_snap = to_net_snapshot(&new_net_host);
                        if new_net_snap != prev_net {
                            last_desktop_refresh = Some(Instant::now());
                            node.notify_network_changed(new_net_host);
                        } else {
                            node.state_hub
                                .update_power(to_power_snapshot(&node.host.power_state()));
                            node.reconcile_power_and_multicast();
                        }
                    }
                    let net = node.state_hub.latest_network();
                    let pow = node.state_hub.latest_power();
                    let ac = is_ac_power_snapshot(&pow);
                    let fg = node
                        .app_foreground
                        .load(std::sync::atomic::Ordering::Relaxed);

                    if prev_count == 0 {
                        if net.online || cfg!(test) {
                            let (pa, relays) = {
                                let g = node.inner.lock().unwrap();
                                (g.peer_assoc.clone(), g.saved_relays.clone())
                            };
                            dial_configured_relays_async(&pa, &relays, net.online, node.use_default_relay).await;
                            relay_backoff_secs = (relay_backoff_secs * 2).min(300);
                        }
                    } else if node.keys_snapshot().provisioned {
                        let slot_interval = if cfg!(test) {
                            Duration::from_secs(3)
                        } else if !ac && !fg {
                            Duration::from_secs(1800)
                        } else {
                            Duration::from_secs(300)
                        };
                        if last_slot_sync.is_none_or(|t| t.elapsed() >= slot_interval) {
                            last_slot_sync = Some(Instant::now());
                            run_slot_sync_async(&node).await;
                        }
                    }

                    let next_wait = compute_bg_worker_wait(
                        prev_count,
                        net.online,
                        ac,
                        fg,
                        relay_backoff_secs,
                    );
                    timer.as_mut().reset(tokio::time::Instant::now() + next_wait);
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn ensure_peer_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    remote_root_addr: &str,
    remote_name: &str,
    remote_dh_pk: &[u8; 32],
    remote_author_pk: Option<&[u8; 32]>,
    explicit_provenance: Option<&str>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> (String, bool, Vec<(String, StreamReadCap, u64)>) {
    let weave_id = format!("peer:{}", &remote_root_addr[..16.min(remote_root_addr.len())]);
    let display_name = remote_name.to_string();
    let provenance = explicit_provenance
        .map(str::to_string)
        .unwrap_or_else(|| {
            format!(
                "E2EE P2P Peer · {}",
                &remote_root_addr[..12.min(remote_root_addr.len())]
            )
        });
    let my_out_cap = keys.derive_my_dm_out_cap(remote_root_addr, remote_dh_pk);
    let legacy_peer_in_cap =
        keys.derive_peer_in_cap_for_slot(remote_root_addr, remote_dh_pk, remote_author_pk, None);
    let my_own_reads: Vec<StreamReadCap> = keys
        .known_device_slots
        .iter()
        .map(|slot| keys.derive_my_dm_read_cap_for_slot(remote_root_addr, remote_dh_pk, slot))
        .collect();
    let mut peer_in_caps: Vec<StreamReadCap> = vec![legacy_peer_in_cap];
    if let Some(c) = guard.contacts.get(remote_root_addr) {
        for slot in &c.known_device_slots {
            let cap = keys.derive_peer_in_cap_for_slot(
                remote_root_addr,
                remote_dh_pk,
                remote_author_pk,
                Some(slot),
            );
            if !peer_in_caps.iter().any(|x| x.stream_id == cap.stream_id) {
                peer_in_caps.push(cap);
            }
        }
    }
    let contacts_sids = keys.all_contacts_stream_ids(&guard.role_caps);

    if guard.weaves.contains_key(&weave_id) {
        let changed = {
            let SessionInner {
                ref mut weaves,
                ref mut handoff_labels,
                ..
            } = *guard;
            let existing = weaves.get_mut(&weave_id).unwrap();
            let mut ch = false;
            if existing.summary.title != display_name {
                existing.summary.title = display_name.clone();
                ch = true;
            }
            if explicit_provenance.is_some() && existing.summary.provenance != provenance {
                existing.summary.provenance = provenance.clone();
                ch = true;
            }
            if existing.peer_dh_pub.as_ref() != Some(remote_dh_pk)
                || existing.peer_author_pk.as_ref() != remote_author_pk
            {
                existing.peer_dh_pub = Some(*remote_dh_pk);
                existing.peer_author_pk = remote_author_pk.copied();
                ch = true;
            }
            let my_read = my_out_cap.to_read_cap();
            if !existing
                .input_caps
                .iter()
                .any(|c| c.stream_id == my_read.stream_id)
            {
                existing.input_caps.push(my_read);
                ch = true;
            }
            for sr in &my_own_reads {
                if !existing
                    .input_caps
                    .iter()
                    .any(|c| c.stream_id == sr.stream_id)
                {
                    existing.input_caps.push(sr.clone());
                    ch = true;
                }
            }
            for pic in &peer_in_caps {
                if !existing
                    .input_caps
                    .iter()
                    .any(|c| c.stream_id == pic.stream_id)
                {
                    existing.input_caps.push(pic.clone());
                    ch = true;
                }
            }
            if existing
                .output_caps
                .first()
                .is_none_or(|o| o.stream_id != my_out_cap.stream_id)
            {
                existing.output_caps = vec![my_out_cap];
                ch = true;
            }
            if let Some(ref pipe) = existing.local_input_pipe {
                handoff_labels.insert(pipe.id, display_name);
            }
            ch
        };
        let (watchers, pending_links): (Vec<(String, StreamReadCap, u64)>, Vec<(String, String, i64)>) = {
            let SessionInner {
                ref mut weaves,
                ref contacts,
                ref mut pending_intros,
                ref mut pending_intro_dh,
                ref mut pending_intro_slots,
                ref mut intro_statuses,
                ..
            } = *guard;
            let existing = weaves.get_mut(&weave_id).unwrap();
            let needs_hydrate = changed
                || existing
                    .input_caps
                    .iter()
                    .any(|c| !existing.watched_inputs.contains_key(&c.stream_id));
            if needs_hydrate {
                let mut ictx = HydrateIntroContext {
                    self_root: &keys.root_address,
                    self_dh_sk: &keys.dh_secret,
                    contacts_sids,
                    contacts,
                    pending_intros,
                    pending_intro_dh,
                    pending_intro_slots,
                    intro_statuses,
                    pending_links: Vec::new(),
                };
                let ws = hydrate_weave_inputs_sync(db_path, existing, Some(&mut ictx))
                    .into_iter()
                    .map(|(c, f)| (weave_id.clone(), c, f))
                    .collect();
                (ws, ictx.pending_links)
            } else {
                (Vec::new(), Vec::new())
            }
        };
        queue_verified_links_locked(db_path, keys, guard, pending_links, pending_writes);
        if changed {
            queue_weave_persist(keys, guard, &weave_id, pending_writes);
        }
        return (weave_id, changed, watchers);
    }

    let _ = register_write_cap_in_store(db_path, &my_out_cap);
    let mut input_caps = vec![my_out_cap.to_read_cap()];
    for sr in my_own_reads {
        if !input_caps.iter().any(|c| c.stream_id == sr.stream_id) {
            input_caps.push(sr);
        }
    }
    for pic in peer_in_caps {
        let _ = register_read_cap_in_store(db_path, &pic);
        if !input_caps.iter().any(|c| c.stream_id == pic.stream_id) {
            input_caps.push(pic);
        }
    }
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
            source_count: input_caps.len() as u32,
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
        peer_author_pk: remote_author_pk.copied(),
        input_caps,
        output_caps: vec![my_out_cap],
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(default_chat_weaver_program()),
        program_source: Some(
            ";; E2EE 1:1 Peer weave\n;; inputs: [my_out_stream ...slots peer_in_streams]\n;; outputs: [my_out_stream]\n;; local-input: enabled"
                .to_string(),
        ),
        items: Vec::new(),
        local_input_pipe: Some(dm_pipe),
        local_input_rx: Some(dm_rx),
        task_handle: None,
        citation_prefix: None,
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let (watchers, pending_links): (Vec<(String, StreamReadCap, u64)>, Vec<(String, String, i64)>) = {
        let SessionInner {
            ref contacts,
            ref mut pending_intros,
            ref mut pending_intro_dh,
            ref mut pending_intro_slots,
            ref mut intro_statuses,
            ..
        } = *guard;
        let mut ictx = HydrateIntroContext {
            self_root: &keys.root_address,
            self_dh_sk: &keys.dh_secret,
            contacts_sids,
            contacts,
            pending_intros,
            pending_intro_dh,
            pending_intro_slots,
            intro_statuses,
            pending_links: Vec::new(),
        };
        let ws = hydrate_weave_inputs_sync(db_path, &mut inst, Some(&mut ictx))
            .into_iter()
            .map(|(c, f)| (weave_id.clone(), c, f))
            .collect();
        (ws, ictx.pending_links)
    };
    guard.weaves.insert(weave_id.clone(), inst);
    if !guard.weave_order.contains(&weave_id) {
        let pos = if guard.weave_order.first().map(String::as_str) == Some("workspace") {
            1
        } else {
            0
        };
        guard.weave_order.insert(pos, weave_id.clone());
    }
    queue_verified_links_locked(db_path, keys, guard, pending_links, pending_writes);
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
        for slot in &keys.known_device_slots {
            let sread = keys.derive_group_read_cap_for_slot(&weave_id, slot);
            if !existing
                .input_caps
                .iter()
                .any(|c| c.stream_id == sread.stream_id)
            {
                existing.input_caps.push(sread);
                cap_added = true;
            }
        }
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
            hydrate_weave_inputs_sync(db_path, existing, None)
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
    for slot in &keys.known_device_slots {
        let sread = keys.derive_group_read_cap_for_slot(&weave_id, slot);
        if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
            input_caps.push(sread);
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
            provenance: "Live Mesh Group Room · Explicit capability group weave".to_string(),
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
        citation_prefix: None,
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let watchers: Vec<(String, StreamReadCap, u64)> =
        hydrate_weave_inputs_sync(db_path, &mut inst, None)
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
            if let Some(entries) = extract_assoc_entries(&item) {
                if entries
                    .get("type")
                    .and_then(item_as_str)
                    .is_some_and(|t| t.eq_ignore_ascii_case("CitationNotFound"))
                {
                    let mut g = node.inner.lock().unwrap();
                    if !g.weaves.contains_key(&weave_id) {
                        return;
                    }
                    if let Some(req_id) = entries
                        .get("requested_id")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        g.citation_misses.insert(req_id);
                    }
                    continue;
                }
            }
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
                if let Some(entries) = extract_assoc_entries(&item) {
                    for key_field in ["id", "requested_id"] {
                        if let Some(key_val) = entries
                            .get(key_field)
                            .and_then(item_as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                        {
                            g.handles.insert(key_val, item.clone());
                        }
                    }
                }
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

struct ResolvedIntroParty {
    address: String,
    display_name: String,
    dh_pubkey: [u8; 32],
}

fn lookup_dh_pubkey_for_address(
    db_path: &Path,
    guard: &SessionInner,
    address: &str,
) -> Option<[u8; 32]> {
    if let Some(c) = guard.contacts.get(address) {
        return Some(c.dh_pubkey);
    }
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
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
    decode_digest_32(pk_b64).ok()
}

fn resolve_intro_party_locked(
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
        let store = shared.lock().map_err(|_| "store lock poisoned".to_string())?;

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
            format!("No X25519 encryption key known for SubverseIdentity {addr}.")
        })?;
        return Ok(ResolvedIntroParty {
            address: addr,
            display_name: eff_name,
            dh_pubkey,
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
                s.lock().ok().and_then(|st| {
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
        .filter(|s| !s.trim().is_empty())
        .or_else(|| guard.contacts.get(&address).map(|c| c.device_name.clone()))
        .unwrap_or_else(|| format!("Peer {}", &address[..8.min(address.len())]));
    let dh_pubkey = entries
        .get("dh_pubkey")
        .and_then(extract_bytes_32)
        .or_else(|| lookup_dh_pubkey_for_address(db_path, guard, &address))
        .ok_or_else(|| format!("No X25519 encryption key known for SubverseIdentity {address}."))?;

    Ok(ResolvedIntroParty {
        address,
        display_name,
        dh_pubkey,
    })
}

fn resolve_blob_ref_item_for_open(db_path: &Path, target: &Item) -> Result<Item, String> {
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
    let guard = shared
        .lock()
        .map_err(|_| "GraphStore lock poisoned".to_string())?;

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

fn spawn_os_external_viewer(path: &str) {
    if cfg!(test) || std::env::var_os("SUBVERSE_NO_SPAWN").is_some() {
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

fn subverse_axiom_err(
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

fn pop_tos(env: &mut Environment) -> Option<Item> {
    env.stack.pop_front()
}

fn axiom_vault(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "vault", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let guard = node.inner.lock().unwrap();
    let role_id = |r: &str| {
        guard
            .role_caps
            .get(r)
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| keys.derive_role_cap(r).stream_id)
    };
    let vault_assoc: Item = assoc::Association::derive_iter([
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
    drop(guard);
    env.stack.push_front(vault_assoc);
    StepResult::Done
}

fn axiom_weave_pipe(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "weave-pipe", Vec::new(), "weave-pipe requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weave-pipe", vec![raw_wid], &msg);
            return StepResult::Done;
        }
    };
    let wid = item_as_str(&raw_wid).unwrap_or_default();
    let pipe_opt = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_pipe_flexible(&guard.weaves, &wid)
    };
    match pipe_opt {
        Some(pipe) => env.stack.push_front(Item::Handoff(Box::new(pipe))),
        None => subverse_axiom_err(
            env,
            "weave-pipe",
            vec![raw_wid],
            &format!("Unknown or read-only weave: \"{wid}\""),
        ),
    }
    StepResult::Done
}

fn axiom_jobs(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "jobs", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let guard = node.inner.lock().unwrap();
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
    drop(guard);
    env.stack.push_front(List::derive_iter(rows).fit());
    StepResult::Done
}

fn axiom_stop(env: &mut Environment) -> StepResult {
    let Some(raw_name) = pop_tos(env) else {
        subverse_axiom_err(env, "stop", Vec::new(), "stop requires a job name string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "stop", vec![raw_name], &msg);
            return StepResult::Done;
        }
    };
    let name = item_as_str(&raw_name).unwrap_or_default();
    let stopped = {
        let mut guard = node.inner.lock().unwrap();
        if let Some(Item::Task(t)) = guard.jobs.remove(&name) {
            t.halt();
            drop(t);
            true
        } else {
            false
        }
    };
    env.stack.push_front(stopped.fit());
    StepResult::Done
}

fn axiom_notify_policy(env: &mut Environment) -> StepResult {
    let Some(raw_query) = pop_tos(env) else {
        subverse_axiom_err(env, "notify-policy", Vec::new(), "notify-policy requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "notify-policy", vec![raw_query], &msg);
            return StepResult::Done;
        }
    };
    let query = item_as_str(&raw_query).unwrap_or_default();
    let eff_res = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_flexible(&guard.weaves, &query)
            .ok_or_else(|| format!("Unknown weave: \"{query}\""))
            .map(|wid| {
                guard
                    .weaves
                    .get(&wid)
                    .map(|w| effective_notify_predicate_for_weave(w, &guard.category_defaults))
                    .unwrap_or_else(|| "[silent]".to_string())
            })
    };
    match eff_res.and_then(|eff| parse_notify_predicate_quotation(&eff).map(|(_, p)| p)) {
        Ok(pred_item) => env.stack.push_front(pred_item),
        Err(msg) => subverse_axiom_err(env, "notify-policy", vec![raw_query], &msg),
    }
    StepResult::Done
}

fn axiom_notify_default(env: &mut Environment) -> StepResult {
    let (Some(pred_item), Some(raw_cat)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "notify-default", Vec::new(), "notify-default requires [program category]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "notify-default", vec![raw_cat, pred_item], &msg);
            return StepResult::Done;
        }
    };
    let cat_raw = item_as_str(&raw_cat).unwrap_or_default();
    let Some(cat) = parse_category_key(&cat_raw).filter(|c| *c != WeaveCategory::Workspace) else {
        subverse_axiom_err(
            env,
            "notify-default",
            vec![raw_cat, pred_item],
            &format!("Invalid notification category \"{cat_raw}\" (use dm, group, merchant, agent, or custom)."),
        );
        return StepResult::Done;
    };
    let raw_src = item_to_predicate_source(&pred_item);
    let canon = match parse_notify_predicate_quotation(&raw_src) {
        Ok((c, _)) => c,
        Err(msg) => {
            subverse_axiom_err(env, "notify-default", vec![raw_cat, pred_item], &msg);
            return StepResult::Done;
        }
    };
    let (touched, prefs_bytes) = {
        let mut guard = node.inner.lock().unwrap();
        guard.category_defaults.insert(cat, canon);
        let cat_defaults = guard.category_defaults.clone();
        let mut touched = Vec::new();
        for (wid, w) in guard.weaves.iter_mut() {
            if w.category == cat && w.explicit_notify_policy.is_none() {
                w.last_notify_error = None;
                sync_weave_notify_summary(w, &cat_defaults);
                touched.push(wid.clone());
            }
        }
        (touched, serialize_notify_prefs_bytes(&guard))
    };
    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
    }
    for wid in touched {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    env.stack.push_front(true.fit());
    StepResult::Done
}

fn axiom_respond_to(env: &mut Environment) -> StepResult {
    let (Some(payload), Some(target)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "respond-to", Vec::new(), "respond-to requires [payload target]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "respond-to", vec![target, payload], &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let res = (|| -> Result<Item, String> {
        let item_ref = build_item_ref_from_item(&target, &keys.root_address)?;
        let wire = serialize_for_conversation(payload.clone())?;
        let author_name = node.inner.lock().unwrap().public_identity.display_name.clone();
        let now_ms = now_epoch_ms();
        Ok(match extract_assoc_entries(&wire) {
            Some(pe) => {
                let mut pairs: Vec<(assoc::KeyItem, Item)> = pe
                    .into_iter()
                    .filter(|(k, _)| k != "responds_to" && k != "reply_to")
                    .map(|(k, v)| (key_item_from_str(&k), v))
                    .collect();
                pairs.push((fit!("responds_to"), item_ref));
                assoc::Association::derive_iter(pairs).fit()
            }
            None => {
                let mut rand_id = [0u8; 8];
                let _ = getrandom::getrandom(&mut rand_id);
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("Comment")),
                    (fit!("id"), format!("resp_{}", hex::encode(rand_id)).fit()),
                    (fit!("author_id"), keys.root_address.fit()),
                    (fit!("author"), author_name.fit()),
                    (fit!("sent_at"), Item::Int(now_ms)),
                    (fit!("text"), wire),
                    (fit!("responds_to"), item_ref),
                ])
                .fit()
            }
        })
    })();
    match res {
        Ok(attached) => env.stack.push_front(attached),
        Err(msg) => subverse_axiom_err(env, "respond-to", vec![target, payload], &msg),
    }
    StepResult::Done
}

fn axiom_cite(env: &mut Environment) -> StepResult {
    let (Some(target), Some(doc)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "cite", Vec::new(), "cite requires [target doc]");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "cite", vec![doc, target], &msg);
            return StepResult::Done;
        }
    };
    let keys = node.keys_snapshot();
    let res = (|| -> Result<Item, String> {
        let item_ref = build_item_ref_from_item(&target, &keys.root_address)?;
        let Some(doc_entries) = extract_assoc_entries(&doc) else {
            return Err("cite expects a Document or association on NoS.".to_string());
        };
        let mut existing: Vec<Item> = match doc_entries.get("citations") {
            Some(Item::List(l)) => l.iter().cloned().collect(),
            _ => Vec::new(),
        };
        existing.push(item_ref);
        let mut pairs: Vec<(assoc::KeyItem, Item)> = doc_entries
            .into_iter()
            .filter(|(k, _)| k != "citations")
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        pairs.push((fit!("citations"), List::derive_iter(existing).fit()));
        Ok(assoc::Association::derive_iter(pairs).fit())
    })();
    match res {
        Ok(updated) => env.stack.push_front(updated),
        Err(msg) => subverse_axiom_err(env, "cite", vec![doc, target], &msg),
    }
    StepResult::Done
}

fn axiom_relations_query(env: &mut Environment, want_responses: bool) -> StepResult {
    let op = if want_responses { "responses" } else { "cited-by" };
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, op, Vec::new(), &format!("{op} requires a target"));
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, op, vec![target], &msg);
            return StepResult::Done;
        }
    };
    let Some(target_id) = mapper::canonical_target_id_for_item(&target) else {
        subverse_axiom_err(
            env,
            op,
            vec![target],
            "Expected an item with a canonical ID or stream_id.",
        );
        return StepResult::Done;
    };
    let list = {
        let guard = node.inner.lock().unwrap();
        let (responses, cited_by) = query_item_relations(&node.db_path, &target_id, &guard.weaves);
        if want_responses {
            responses
        } else {
            cited_by
        }
    };
    env.stack.push_front(List::derive_iter(list).fit());
    StepResult::Done
}

fn axiom_responses(env: &mut Environment) -> StepResult {
    axiom_relations_query(env, true)
}

fn axiom_cited_by(env: &mut Environment) -> StepResult {
    axiom_relations_query(env, false)
}

fn axiom_weave_items(env: &mut Environment) -> StepResult {
    let Some(raw_wid) = pop_tos(env) else {
        subverse_axiom_err(env, "weave-items", Vec::new(), "weave-items requires a weave_id string");
        return StepResult::Done;
    };
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "weave-items", vec![raw_wid], &msg);
            return StepResult::Done;
        }
    };
    let query = item_as_str(&raw_wid).unwrap_or_default();
    let res = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_flexible(&guard.weaves, &query)
            .ok_or_else(|| format!("Unknown weave: \"{query}\""))
            .map(|wid| {
                guard
                    .weaves
                    .get(&wid)
                    .map(|w| w.items.iter().map(|r| r.item.clone()).collect::<Vec<_>>())
                    .unwrap_or_default()
            })
    };
    match res {
        Ok(items) => env.stack.push_front(List::derive_iter(items).fit()),
        Err(msg) => subverse_axiom_err(env, "weave-items", vec![raw_wid], &msg),
    }
    StepResult::Done
}

fn axiom_link_identity(env: &mut Environment) -> StepResult {
    let (Some(raw_dh), Some(raw_addr), Some(raw_wid)) = (pop_tos(env), pop_tos(env), pop_tos(env))
    else {
        subverse_axiom_err(
            env,
            "link-identity",
            Vec::new(),
            "link-identity requires [other_dh_secret other_address weave_id]",
        );
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "Complete Getting Started key setup before linking identities.",
            );
            return taken;
        }
        let wid_q = item_as_str(&raw_wid).unwrap_or_default();
        let other_addr = item_as_str(&raw_addr).unwrap_or_default().trim().to_string();
        let Some(other_dh_sk) = extract_bytes_32(&raw_dh) else {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "link-identity expects 32-byte other_dh_secret bytes.",
            );
            return taken;
        };
        if other_addr.is_empty() || other_addr == keys.root_address {
            subverse_axiom_err(
                &mut taken,
                "link-identity",
                vec![raw_wid, raw_addr, raw_dh],
                "link-identity expects another Subverse root address.",
            );
            return taken;
        }
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Item), String> {
                let wid = lookup_weave_id_flexible(&guard.weaves, &wid_q)
                    .ok_or_else(|| format!("Unknown weave: \"{wid_q}\""))?;
                let (peer_root, peer_dh_pub) = {
                    let w = guard.weaves.get(&wid).unwrap();
                    if w.kind != WeaveKind::Peer {
                        return Err("link-identity requires a 1:1 peer DM weave.".to_string());
                    }
                    let (Some(pr), Some(pdh)) = (w.peer_root.clone(), w.peer_dh_pub) else {
                        return Err("Peer weave is missing peer identity/DH key.".to_string());
                    };
                    (pr, pdh)
                };
                let proof = intro::compute_dh_link_proof(
                    &other_dh_sk,
                    &peer_dh_pub,
                    &keys.root_address,
                    &other_addr,
                    &peer_root,
                );
                let link_id = format!("link_{}", hex::encode(&proof[..8]));
                let link_item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IdentityLinkProof")),
                    (fit!("id"), link_id.fit()),
                    (fit!("current_address"), keys.root_address.clone().fit()),
                    (fit!("linked_address"), other_addr.clone().fit()),
                    (fit!("peer_address"), peer_root.clone().fit()),
                    (fit!("proof"), proof.to_vec().fit()),
                    (fit!("sent_at"), Item::Int(now_epoch_ms())),
                ])
                .fit();
                let mut writes = Vec::new();
                if let Some((out_cap, msg_item)) =
                    append_outbound_item_to_weave(&node.db_path, &mut guard, &wid, link_item)
                {
                    writes.push((out_cap, vec![msg_item]));
                }
                let summary = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IdentityLinkSent")),
                    (fit!("current_address"), keys.root_address.clone().fit()),
                    (fit!("linked_address"), other_addr.fit()),
                    (fit!("peer_address"), peer_root.fit()),
                ])
                .fit();
                Ok((guard.peer_assoc.clone(), writes, wid, summary))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, summary)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(summary);
            }
            Err(msg) => {
                subverse_axiom_err(&mut taken, "link-identity", vec![raw_wid, raw_addr, raw_dh], &msg);
            }
        }
        taken
    }))
}

fn axiom_introduce(env: &mut Environment) -> StepResult {
    let (Some(raw_b), Some(raw_a)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "introduce", Vec::new(), "introduce requires [party-b party-a]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "introduce", vec![raw_a, raw_b], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "introduce",
                vec![raw_a, raw_b],
                "Complete Getting Started key setup before introducing contacts.",
            );
            return taken;
        }
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<
                (
                    Item,
                    Vec<(StreamWriteCap, Vec<Item>)>,
                    Vec<(String, StreamReadCap, u64)>,
                    Vec<String>,
                    Item,
                ),
                String,
            > {
                let party_a = resolve_intro_party_locked(&node.db_path, &keys, &guard, &raw_a)?;
                let party_b = resolve_intro_party_locked(&node.db_path, &keys, &guard, &raw_b)?;
                if party_a.address == party_b.address {
                    return Err("Cannot introduce an identity to itself.".to_string());
                }
                if party_a.address == keys.root_address || party_b.address == keys.root_address {
                    return Err("introduce expects two contacts other than yourself.".to_string());
                }
                let now_ms = now_epoch_ms();
                let nonce = seed::os_csprng_32()?;
                let inv_id_for_a = format!("inv_{}", hex::encode(&nonce[..8]));
                let inv_id_for_b = format!("inv_{}", hex::encode(&nonce[8..16]));
                let my_name = guard.public_identity.display_name.clone();
                let slots_for = |addr: &str| -> Vec<Item> {
                    guard
                        .contacts
                        .get(addr)
                        .map(|c| {
                            c.known_device_slots
                                .iter()
                                .map(|s| s.clone().fit())
                                .collect()
                        })
                        .unwrap_or_default()
                };
                let slots_a = slots_for(&party_a.address);
                let slots_b = slots_for(&party_b.address);
                let build_invite = |inv_id: String, subj: &ResolvedIntroParty, slots: Vec<Item>| {
                    let mut pairs = vec![
                        (fit!("type"), fit!("IntroductionInvite")),
                        (fit!("id"), inv_id.fit()),
                        (fit!("introducer_address"), keys.root_address.clone().fit()),
                        (fit!("introducer_name"), my_name.clone().fit()),
                        (fit!("subject_address"), subj.address.clone().fit()),
                        (fit!("subject_display_name"), subj.display_name.clone().fit()),
                        (fit!("subject_dh_pubkey"), subj.dh_pubkey.to_vec().fit()),
                        (fit!("public_profile_stream"), subj.address.clone().fit()),
                        (fit!("sent_at"), Item::Int(now_ms)),
                    ];
                    if !slots.is_empty() {
                        pairs.push((
                            fit!("subject_device_slots"),
                            List::derive_iter(slots).fit(),
                        ));
                    }
                    assoc::Association::derive_iter(pairs).fit()
                };
                let invite_to_a = build_invite(inv_id_for_a.clone(), &party_b, slots_b);
                let invite_to_b = build_invite(inv_id_for_b.clone(), &party_a, slots_a);

                let mut writes = Vec::new();
                let mut watchers = Vec::new();
                let (wid_a, _, w_a) = ensure_peer_weave_locked(
                    &node.db_path,
                    &keys,
                    &mut guard,
                    &party_a.address,
                    &party_a.display_name,
                    &party_a.dh_pubkey,
                    None,
                    None,
                    &mut writes,
                );
                watchers.extend(w_a);
                let (wid_b, _, w_b) = ensure_peer_weave_locked(
                    &node.db_path,
                    &keys,
                    &mut guard,
                    &party_b.address,
                    &party_b.display_name,
                    &party_b.dh_pubkey,
                    None,
                    None,
                    &mut writes,
                );
                watchers.extend(w_b);
                guard.intro_statuses.insert(inv_id_for_a, "sent".to_string());
                guard.intro_statuses.insert(inv_id_for_b, "sent".to_string());
                if let Some((out_a, msg_a)) =
                    append_outbound_item_to_weave(&node.db_path, &mut guard, &wid_a, invite_to_a)
                {
                    writes.push((out_a, vec![msg_a]));
                }
                if let Some((out_b, msg_b)) =
                    append_outbound_item_to_weave(&node.db_path, &mut guard, &wid_b, invite_to_b)
                {
                    writes.push((out_b, vec![msg_b]));
                }
                let mut touched = vec![wid_a];
                if !touched.contains(&wid_b) {
                    touched.push(wid_b);
                }
                let summary: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("IntroductionSent")),
                    (fit!("party_a"), party_a.address.fit()),
                    (fit!("party_b"), party_b.address.fit()),
                    (fit!("status"), fit!("sent")),
                ])
                .fit();
                Ok((guard.peer_assoc.clone(), writes, watchers, touched, summary))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, watchers, touched, summary)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                spawn_weave_input_watchers(&node, watchers);
                for wid in touched {
                    node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                }
                taken.stack.push_front(summary);
            }
            Err(msg) => subverse_axiom_err(&mut taken, "introduce", vec![raw_a, raw_b], &msg),
        }
        taken
    }))
}

fn axiom_join_room(env: &mut Environment) -> StepResult {
    let Some(raw_rid) = pop_tos(env) else {
        subverse_axiom_err(env, "join-room", Vec::new(), "join-room requires a room name string");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "join-room", vec![raw_rid], &msg);
                return taken;
            }
        };
        let rid = item_as_str(&raw_rid).unwrap_or_default();
        if rid.trim().is_empty() {
            subverse_axiom_err(
                &mut taken,
                "join-room",
                vec![raw_rid],
                "join-room expects a non-empty room name string.",
            );
            return taken;
        }
        let keys = node.keys_snapshot();
        let (peer_assoc, wid, pipe, created, watchers, writes) = {
            let mut guard = node.inner.lock().unwrap();
            let mut writes = Vec::new();
            let (wid, pipe, created, _cap_added, watchers) = ensure_group_weave_locked(
                &node.db_path,
                &keys,
                &mut guard,
                &rid,
                None,
                &mut writes,
            );
            (guard.peer_assoc.clone(), wid, pipe, created, watchers, writes)
        };
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_weave_input_watchers(&node, watchers);
        if created {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        taken.stack.push_front(Item::Handoff(Box::new(pipe)));
        taken
    }))
}

fn axiom_send_to(env: &mut Environment) -> StepResult {
    let (Some(payload), Some(raw_target)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "send-to", Vec::new(), "send-to requires [payload target]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        };
        let target = item_as_str(&raw_target).unwrap_or_default();
        let wire_item = match serialize_for_conversation(payload.clone()) {
            Ok(w) => w,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "send-to", vec![raw_target, payload], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let (peer_assoc, pipe, created_wid, watchers, writes) = {
            let mut guard = node.inner.lock().unwrap();
            let mut writes = Vec::new();
            let (pipe, created_wid, watchers) =
                if let Some(p) = lookup_weave_pipe_flexible(&guard.weaves, &target) {
                    (p, None, Vec::new())
                } else {
                    let (wid, p, created, _cap_added, ws) = ensure_group_weave_locked(
                        &node.db_path,
                        &keys,
                        &mut guard,
                        &target,
                        None,
                        &mut writes,
                    );
                    (p, if created { Some(wid) } else { None }, ws)
                };
            (guard.peer_assoc.clone(), pipe, created_wid, watchers, writes)
        };
        if let Some(ref tx) = pipe.sender {
            let _ = tx.send(wire_item);
        }
        flush_pending_writes_async(&peer_assoc, writes).await;
        spawn_weave_input_watchers(&node, watchers);
        if let Some(wid) = created_wid {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        taken
    }))
}

fn axiom_notify_when(env: &mut Environment) -> StepResult {
    let (Some(pred_item), Some(raw_query)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "notify-when", Vec::new(), "notify-when requires [predicate weave_id]");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "notify-when", vec![raw_query, pred_item], &msg);
                return taken;
            }
        };
        let query = item_as_str(&raw_query).unwrap_or_default();
        let keys = node.keys_snapshot();
        let raw_src = item_to_predicate_source(&pred_item);
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Option<Vec<u8>>), String> {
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
                Ok((guard.peer_assoc.clone(), writes, wid, prefs))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, prefs)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                if let Some(bytes) = prefs {
                    let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
                }
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(true.fit());
            }
            Err(msg) => subverse_axiom_err(&mut taken, "notify-when", vec![raw_query, pred_item], &msg),
        }
        taken
    }))
}

fn axiom_reset_notify(env: &mut Environment) -> StepResult {
    let Some(raw_query) = pop_tos(env) else {
        subverse_axiom_err(env, "reset-notify", Vec::new(), "reset-notify requires weave_id");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "reset-notify", vec![raw_query], &msg);
                return taken;
            }
        };
        let query = item_as_str(&raw_query).unwrap_or_default();
        let keys = node.keys_snapshot();
        let prep = {
            let mut guard = node.inner.lock().unwrap();
            let res = (|| -> Result<(Item, Vec<(StreamWriteCap, Vec<Item>)>, String, Option<Vec<u8>>), String> {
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
                Ok((guard.peer_assoc.clone(), writes, wid, prefs))
            })();
            drop(guard);
            res
        };
        match prep {
            Ok((peer_assoc, writes, wid, prefs)) => {
                flush_pending_writes_async(&peer_assoc, writes).await;
                if let Some(bytes) = prefs {
                    let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
                }
                node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
                taken.stack.push_front(true.fit());
            }
            Err(msg) => subverse_axiom_err(&mut taken, "reset-notify", vec![raw_query], &msg),
        }
        taken
    }))
}

fn axiom_new_weave(env: &mut Environment) -> StepResult {
    let Some(spec_val) = pop_tos(env) else {
        subverse_axiom_err(env, "new-weave", Vec::new(), "new-weave requires a spec association");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-weave", vec![spec_val], &msg);
                return taken;
            }
        };
        let (peer_assoc, weave_dict) = {
            let guard = node.inner.lock().unwrap();
            (guard.peer_assoc.clone(), guard.weave_dict.clone())
        };
        let mut new_labels: HashMap<usize, String> = HashMap::new();
        let (mut instance, display_rx) = match launch_custom_weave_instance_async(
            &node.db_path,
            &peer_assoc,
            &weave_dict,
            &mut new_labels,
            &spec_val,
        )
        .await
        {
            Ok(res) => res,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "new-weave", vec![spec_val], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let weave_id = instance.summary.weave_id.clone();
        let mut writes = Vec::new();
        {
            let mut guard = node.inner.lock().unwrap();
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
        taken.stack.push_front(weave_id.fit());
        taken
    }))
}

fn axiom_bg(env: &mut Environment) -> StepResult {
    let (Some(a1), Some(a2)) = (pop_tos(env), pop_tos(env)) else {
        subverse_axiom_err(env, "bg", Vec::new(), "bg requires a name and a Program/Task");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "bg", vec![a2, a1], &msg);
                return taken;
            }
        };
        let (name, target) = match (&a1, &a2) {
            (Item::String(s), other) => ((**s).clone(), other.clone()),
            (other, Item::String(s)) => ((**s).clone(), other.clone()),
            _ => {
                subverse_axiom_err(
                    &mut taken,
                    "bg",
                    vec![a2, a1],
                    "bg expects a job name String and a Program or Task pipe (e.g. \"pinger\" [ ... ] bg).",
                );
                return taken;
            }
        };
        let task_item = match target {
            Item::Task(t) => Item::Task(t),
            Item::Program(_) | Item::List(_) => {
                let mut launch_env = Environment {
                    stack: Default::default(),
                    program: Default::default(),
                    dictionary: taken.dictionary.clone(),
                };
                launch_env.stack.push_front(target);
                let _ = serialize::parse_input(&mut launch_env, "launch".to_string());
                launch_env = kcats_db::with_scoped_db_path(
                    node.db_path.clone(),
                    axiom::eval(launch_env),
                )
                .await;
                match launch_env.stack.pop_front() {
                    Some(Item::Task(t)) => Item::Task(t),
                    other => {
                        subverse_axiom_err(
                            &mut taken,
                            "bg",
                            vec![a2, a1],
                            &format!("Failed launching background job \"{name}\": {other:?}"),
                        );
                        return taken;
                    }
                }
            }
            _ => {
                subverse_axiom_err(
                    &mut taken,
                    "bg",
                    vec![a2, a1],
                    "bg expects a Program quotation `[ ... ]` or a running Task pipe.",
                );
                return taken;
            }
        };
        {
            let mut guard = node.inner.lock().unwrap();
            if let Some(Item::Task(old)) = guard.jobs.insert(name, task_item) {
                old.halt();
            }
        }
        taken
    }))
}

fn axiom_book_open(env: &mut Environment) -> StepResult {
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, "book-open", Vec::new(), "book-open requires a target");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "book-open", vec![target], &msg);
                return taken;
            }
        };
        let blob_ref_item = match resolve_blob_ref_item_for_open(&node.db_path, &target) {
            Ok(it) => it,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "book-open", vec![target], &msg);
                return taken;
            }
        };
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let file_item = match kcats_db::with_scoped_db_path(
            node.db_path.clone(),
            kcats_p2p::blob_file(peer_assoc, blob_ref_item).into_future(),
        )
        .await
        {
            Ok(it) => it,
            Err(e) => {
                subverse_axiom_err(
                    &mut taken,
                    "book-open",
                    vec![target],
                    &format!("book-open failed: {e:?}"),
                );
                return taken;
            }
        };
        let Some(path_str) = item_as_str(&file_item) else {
            subverse_axiom_err(
                &mut taken,
                "book-open",
                vec![target],
                "blob-file did not return a filesystem path string",
            );
            return taken;
        };
        spawn_os_external_viewer(&path_str);
        taken.stack.push_front(path_str.fit());
        taken
    }))
}

fn axiom_ensure_stream(env: &mut Environment) -> StepResult {
    let Some(spec) = pop_tos(env) else {
        subverse_axiom_err(env, "ensure-stream", Vec::new(), "ensure-stream requires a key or spec association");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "ensure-stream", vec![spec], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned {
            subverse_axiom_err(
                &mut taken,
                "ensure-stream",
                vec![spec],
                "Complete key setup before calling ensure-stream.",
            );
            return taken;
        }
        let open_opts_res = (|| -> Result<Item, String> {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = Vec::new();
            let mut has_secret = false;
            let mut has_lock = false;
            let mut has_signer = false;
            let mut has_share = false;
            let mut has_meta = false;
            let mut title_opt: Option<String> = None;
            let key_opt: Option<String>;

            if let Some(s) = item_as_str(&spec) {
                let clean = s.trim().to_string();
                if clean.is_empty() {
                    return Err("ensure-stream expects a non-empty stream key string.".to_string());
                }
                key_opt = Some(clean.clone());
                title_opt = Some(clean);
            } else if let Some(entries) = extract_assoc_entries(&spec) {
                key_opt = entries
                    .get("key")
                    .or_else(|| entries.get("role"))
                    .or_else(|| entries.get("id"))
                    .and_then(item_as_str)
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                for (k, v) in &entries {
                    match k.as_str() {
                        "key" | "role" | "id" => {}
                        "title" => {
                            title_opt = item_as_str(v).filter(|s| !s.trim().is_empty());
                        }
                        "secret" => {
                            has_secret = true;
                            pairs.push((fit!("secret"), v.clone()));
                        }
                        "lock" => {
                            has_lock = true;
                            pairs.push((fit!("lock"), v.clone()));
                        }
                        "signer" => {
                            has_signer = true;
                            pairs.push((fit!("signer"), v.clone()));
                        }
                        "share" => {
                            has_share = true;
                            pairs.push((fit!("share"), v.clone()));
                        }
                        "metadata" => {
                            has_meta = true;
                            if *v != Item::Nothing {
                                pairs.push((fit!("metadata"), v.clone()));
                            }
                        }
                        _ => {
                            pairs.push((key_item_from_str(k), v.clone()));
                        }
                    }
                }
            } else {
                return Err("ensure-stream expects a string key or spec association.".to_string());
            }

            if !has_secret {
                let key_str = key_opt.as_deref().ok_or_else(|| {
                    "ensure-stream spec association requires [key \"...\"] or [secret ...]".to_string()
                })?;
                let sec = hkdf_derive_32(
                    &keys.vault_master_secret,
                    b"subverse-ensure-stream-v1",
                    key_str.as_bytes(),
                );
                pairs.push((fit!("secret"), sec.to_vec().fit()));
            }
            if !has_lock && !has_signer && !keys.deleg_lock_edn.is_empty() && !keys.deleg_signer_edn.is_empty() {
                if let (Some(l), Some(s)) = (
                    serialize::parse(keys.deleg_lock_edn.clone())
                        .ok()
                        .and_then(|mut x| x.pop_front()),
                    serialize::parse(keys.deleg_signer_edn.clone())
                        .ok()
                        .and_then(|mut x| x.pop_front()),
                ) {
                    pairs.push((fit!("lock"), l));
                    pairs.push((fit!("signer"), s));
                    pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
                    pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
                }
            }
            if !has_share {
                pairs.push((fit!("share"), true.fit()));
            }
            if !has_meta {
                if let Some(title) = title_opt.or(key_opt) {
                    let meta: Item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("StreamMeta")),
                        (fit!("title"), title.fit()),
                    ])
                    .fit();
                    pairs.push((fit!("metadata"), meta));
                }
            }
            Ok(assoc::Association::derive_iter(pairs).fit())
        })();

        let open_opts = match open_opts_res {
            Ok(o) => o,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "ensure-stream", vec![spec], &msg);
                return taken;
            }
        };
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        match kcats_p2p::stream_open(peer_assoc, open_opts).into_future().await {
            Ok(stream_in) => taken.stack.push_front(stream_in),
            Err(e) => subverse_axiom_err(
                &mut taken,
                "ensure-stream",
                vec![spec],
                &format!("ensure-stream failed: {e:?}"),
            ),
        }
        taken
    }))
}

fn axiom_public_stream(env: &mut Environment) -> StepResult {
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "public-stream", Vec::new(), &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        if !keys.provisioned || keys.device_slot_hex.is_empty() {
            subverse_axiom_err(
                &mut taken,
                "public-stream",
                Vec::new(),
                "Complete key setup before opening public-stream.",
            );
            return taken;
        }
        let prof_sid =
            derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let meta: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("StreamMeta")),
            (fit!("title"), "Public Profile".to_string().fit()),
        ])
        .fit();
        let mut p_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), prof_sid.fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("provide"), true.fit()),
            (fit!("skip-unchanged"), true.fit()),
            (fit!("metadata"), meta),
        ];
        if !keys.deleg_lock_edn.is_empty() && !keys.deleg_signer_edn.is_empty() {
            if let (Some(l), Some(s)) = (
                serialize::parse(keys.deleg_lock_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
                serialize::parse(keys.deleg_signer_edn.clone())
                    .ok()
                    .and_then(|mut x| x.pop_front()),
            ) {
                p_pairs.push((fit!("lock"), l));
                p_pairs.push((fit!("signer"), s));
                p_pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
                p_pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
            }
        } else {
            let prof_sec = hkdf_derive_32(
                &keys.root_id_bytes,
                b"subverse-profile-stream-v1",
                keys.device_slot_hex.as_bytes(),
            );
            p_pairs.push((fit!("secret"), prof_sec.to_vec().fit()));
        }
        let p_opts: Item = assoc::Association::derive_iter(p_pairs).fit();
        let opened = match kcats_p2p::stream_open(peer_assoc, p_opts).into_future().await {
            Ok(it) => it,
            Err(e) => {
                subverse_axiom_err(
                    &mut taken,
                    "public-stream",
                    Vec::new(),
                    &format!("public-stream failed: {e:?}"),
                );
                return taken;
            }
        };
        spawn_own_profile_slot_watcher(&node, &keys.device_slot_hex);
        sync_profile_slots_async(&node).await;
        taken.stack.push_front(opened);
        taken
    }))
}

fn axiom_follow(env: &mut Environment) -> StepResult {
    let Some(target) = pop_tos(env) else {
        subverse_axiom_err(env, "follow", Vec::new(), "follow requires a root address or stream capability");
        return StepResult::Done;
    };
    let mut taken = std::mem::take(env);
    StepResult::Async(Box::pin(async move {
        let node = match lookup_current_node() {
            Ok(n) => n,
            Err(msg) => {
                subverse_axiom_err(&mut taken, "follow", vec![target], &msg);
                return taken;
            }
        };
        let keys = node.keys_snapshot();
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();

        let root_target: Option<(String, [u8; 32], Option<String>)> = if let Some(s) = item_as_str(&target) {
            let clean = s.trim().to_string();
            decode_digest_32(&clean).ok().map(|b| (clean, b, None))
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
                            (addr, b, label)
                        })
                    })
            } else {
                None
            }
        } else {
            None
        };

        if let Some((target_root, target_root_bytes, label_hint)) = root_target {
            if !keys.provisioned {
                subverse_axiom_err(
                    &mut taken,
                    "follow",
                    vec![target],
                    "Complete key setup before following identities.",
                );
                return taken;
            }
            if target_root == keys.root_address {
                subverse_axiom_err(
                    &mut taken,
                    "follow",
                    vec![target],
                    "Cannot follow your own Subverse root address.",
                );
                return taken;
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

            let dht_key = profile_slots_dht_key(&target_root_bytes);
            let mut dht_slots: Vec<String> = Vec::new();
            for attempt in 0..8 {
                dht_slots = dht_get_bytes_async(&peer_assoc, &dht_key)
                    .await
                    .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
                    .map(|p| sanitize_slot_list(p.slots))
                    .unwrap_or_default();
                if !dht_slots.is_empty() {
                    break;
                }
                if attempt < 7 {
                    tokio::time::sleep(Duration::from_millis(120)).await;
                }
            }

            for slot in &dht_slots {
                let prof_sid = derive_profile_stream_id_for_slot(&target_root_bytes, slot);
                let cap = StreamReadCap {
                    stream_id: prof_sid.clone(),
                    pubkey: target_root_bytes,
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
                spawn_public_profile_slot_watcher(&node, &target_root, target_root_bytes, slot);
            }

            let mut label = label_hint.unwrap_or_default();
            let mut found_dh: Option<[u8; 32]> = None;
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
                    } else if e.get("type").and_then(item_as_str).as_deref()
                        == Some("DiffieHellmanKey")
                    {
                        if let Some(dh) = e.get("pubkey").and_then(extract_bytes_32) {
                            found_dh = Some(dh);
                        }
                    }
                }
            }
            if label.is_empty() {
                label = format!("Peer {}", &target_root[..8.min(target_root.len())]);
            }

            let now = now_epoch_ms();
            let mut writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
            let merged_slots: Vec<String> = {
                let mut guard = node.inner.lock().unwrap();
                let dh_pk = found_dh
                    .or_else(|| lookup_dh_pubkey_for_address(&node.db_path, &guard, &target_root))
                    .unwrap_or([0u8; 32]);
                let mut slots = guard
                    .contacts
                    .get(&target_root)
                    .map(|c| c.known_device_slots.clone())
                    .unwrap_or_default();
                for s in &dht_slots {
                    if !slots.contains(s) {
                        slots.push(s.clone());
                    }
                }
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
                        false,
                        &label,
                        now,
                    ),
                    &mut writes,
                );
                let c_info = PeerContactInfo {
                    root_address: target_root.clone(),
                    device_name: label,
                    dh_pubkey: dh_pk,
                    author_pubkey: None,
                    known_device_slots: slots.clone(),
                    last_seen_ms: now,
                };
                guard.contacts.insert(target_root.clone(), c_info);

                let (new_env, new_sub_ns, new_extra_ns) = install_subverse_module(
                    guard.env.clone(),
                    &guard.peer_assoc,
                    &keys,
                    &guard.role_caps,
                    guard.subverse_module_ns.as_deref(),
                    &guard.extra_module_ns,
                    &guard.extra_modules,
                );
                guard.notify_dict = build_notify_dictionary(&new_env, &new_extra_ns);
                guard.weave_dict = build_weave_dictionary(&new_env, &new_extra_ns);
                guard.env.dictionary = new_env.dictionary.clone();
                guard.subverse_module_ns = new_sub_ns;
                guard.extra_module_ns = new_extra_ns;
                taken.dictionary = new_env.dictionary;
                slots
            };
            flush_pending_writes_async(&peer_assoc, writes).await;
            spawn_public_profile_watcher(&node, &target_root);

            let slot_items: List = merged_slots.into_iter().map(|s| s.fit()).collect();
            let out: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("Followed")),
                (fit!("address"), target_root.fit()),
                (fit!("slots"), slot_items.fit()),
            ])
            .fit();
            taken.stack.push_front(out);
            return taken;
        }

        if let Some(cap) = StreamReadCap::from_item(&target) {
            let _ = register_read_cap_in_store(&node.db_path, &cap);
        }
        let norm = normalize_pairlist_spec(target.clone());
        if let Err(e) = kcats_p2p::stream_follow(peer_assoc.clone(), norm.clone())
            .into_future()
            .await
        {
            subverse_axiom_err(
                &mut taken,
                "follow",
                vec![target],
                &format!("follow stream failed: {e:?}"),
            );
            return taken;
        }
        match kcats_p2p::stream_sync(peer_assoc, norm).into_future().await {
            Ok(info) => taken.stack.push_front(info),
            Err(e) => subverse_axiom_err(
                &mut taken,
                "follow",
                vec![target],
                &format!("follow sync failed: {e:?}"),
            ),
        }
        taken
    }))
}

static AXIOM_VAULT: Builtin = Builtin { f: &axiom_vault, name: "vault" };
static AXIOM_LINK_IDENTITY: Builtin = Builtin { f: &axiom_link_identity, name: "link-identity" };
static AXIOM_INTRODUCE: Builtin = Builtin { f: &axiom_introduce, name: "introduce" };
static AXIOM_WEAVE_PIPE: Builtin = Builtin { f: &axiom_weave_pipe, name: "weave-pipe" };
static AXIOM_JOIN_ROOM: Builtin = Builtin { f: &axiom_join_room, name: "join-room" };
static AXIOM_SEND_TO: Builtin = Builtin { f: &axiom_send_to, name: "send-to" };
static AXIOM_NEW_WEAVE: Builtin = Builtin { f: &axiom_new_weave, name: "new-weave" };
static AXIOM_BG: Builtin = Builtin { f: &axiom_bg, name: "bg" };
static AXIOM_JOBS: Builtin = Builtin { f: &axiom_jobs, name: "jobs" };
static AXIOM_STOP: Builtin = Builtin { f: &axiom_stop, name: "stop" };
static AXIOM_NOTIFY_WHEN: Builtin = Builtin { f: &axiom_notify_when, name: "notify-when" };
static AXIOM_RESET_NOTIFY: Builtin = Builtin { f: &axiom_reset_notify, name: "reset-notify" };
static AXIOM_NOTIFY_POLICY: Builtin = Builtin { f: &axiom_notify_policy, name: "notify-policy" };
static AXIOM_NOTIFY_DEFAULT: Builtin = Builtin { f: &axiom_notify_default, name: "notify-default" };
static AXIOM_RESPOND_TO: Builtin = Builtin { f: &axiom_respond_to, name: "respond-to" };
static AXIOM_CITE: Builtin = Builtin { f: &axiom_cite, name: "cite" };
static AXIOM_RESPONSES: Builtin = Builtin { f: &axiom_responses, name: "responses" };
static AXIOM_CITED_BY: Builtin = Builtin { f: &axiom_cited_by, name: "cited-by" };
static AXIOM_BOOK_OPEN: Builtin = Builtin { f: &axiom_book_open, name: "book-open" };
static AXIOM_ENSURE_STREAM: Builtin = Builtin { f: &axiom_ensure_stream, name: "ensure-stream" };
static AXIOM_PUBLIC_STREAM: Builtin = Builtin { f: &axiom_public_stream, name: "public-stream" };
static AXIOM_FOLLOW: Builtin = Builtin { f: &axiom_follow, name: "follow" };
static AXIOM_WEAVE_ITEMS: Builtin = Builtin { f: &axiom_weave_items, name: "weave-items" };

static SUBVERSE_AXIOMS: &[(&'static str, &'static Builtin)] = &[
    ("vault", &AXIOM_VAULT),
    ("link-identity", &AXIOM_LINK_IDENTITY),
    ("introduce", &AXIOM_INTRODUCE),
    ("weave-pipe", &AXIOM_WEAVE_PIPE),
    ("join-room", &AXIOM_JOIN_ROOM),
    ("send-to", &AXIOM_SEND_TO),
    ("new-weave", &AXIOM_NEW_WEAVE),
    ("bg", &AXIOM_BG),
    ("jobs", &AXIOM_JOBS),
    ("stop", &AXIOM_STOP),
    ("notify-when", &AXIOM_NOTIFY_WHEN),
    ("reset-notify", &AXIOM_RESET_NOTIFY),
    ("notify-policy", &AXIOM_NOTIFY_POLICY),
    ("notify-default", &AXIOM_NOTIFY_DEFAULT),
    ("respond-to", &AXIOM_RESPOND_TO),
    ("cite", &AXIOM_CITE),
    ("responses", &AXIOM_RESPONSES),
    ("cited-by", &AXIOM_CITED_BY),
    ("book-open", &AXIOM_BOOK_OPEN),
    ("ensure-stream", &AXIOM_ENSURE_STREAM),
    ("public-stream", &AXIOM_PUBLIC_STREAM),
    ("follow", &AXIOM_FOLLOW),
    ("weave-items", &AXIOM_WEAVE_ITEMS),
];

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
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            let mut out = Vec::with_capacity(num_bytes as usize);
            while out.len() < num_bytes as usize {
                let blk = seed::os_csprng_32().expect("test os_entropy");
                let take = (num_bytes as usize - out.len()).min(32);
                out.extend_from_slice(&blk[..take]);
            }
            out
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

    fn introduce_via_qr(
        scanner: &Arc<SubverseNode>,
        presenter: &Arc<SubverseNode>,
        name_for_presenter: &str,
        name_for_scanner: &str,
        can_introduce: bool,
    ) {
        let QrIntroStage::WaitingForScan { qr_payload, .. } = presenter.start_qr_introduction()
        else {
            panic!("expected presenter WaitingForScan stage");
        };
        let sub = scanner.submit_scanned_qr(qr_payload);
        assert!(sub.ok, "submit_scanned_qr failed: {:?}", sub.error_message);

        let mut scanner_sess = None;
        let mut presenter_sess = None;
        for _ in 0..50 {
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = scanner.qr_intro_status()
            {
                scanner_sess = Some((session_id, sas_emoji, sas_code));
            }
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = presenter.qr_intro_status()
            {
                presenter_sess = Some((session_id, sas_emoji, sas_code));
            }
            if scanner_sess.is_some() && presenter_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (s_id, s_em, s_code) = scanner_sess.unwrap_or_else(|| {
            panic!(
                "scanner never reached Confirming; stage={:?}",
                scanner.qr_intro_status()
            )
        });
        let (p_id, p_em, p_code) = presenter_sess.unwrap_or_else(|| {
            panic!(
                "presenter never reached Confirming; stage={:?}",
                presenter.qr_intro_status()
            )
        });
        assert_eq!(s_em, p_em, "SAS emojis must match symmetrically");
        assert_eq!(s_code, p_code, "SAS 4-digit codes must match symmetrically");

        assert!(
            scanner
                .confirm_qr_introduction(s_id, name_for_presenter.to_string(), can_introduce)
                .ok
        );
        assert!(
            presenter
                .confirm_qr_introduction(p_id, name_for_scanner.to_string(), can_introduce)
                .ok
        );
    }

    fn link_group_room_pair(
        node_a: &Arc<SubverseNode>,
        node_b: &Arc<SubverseNode>,
        raw_room: &str,
    ) {
        let (weave_id, _, _) = parse_room_slug(raw_room);
        let cap_a = node_a.keys_snapshot().derive_group_room_cap(&weave_id).to_read_cap();
        let cap_b = node_b.keys_snapshot().derive_group_room_cap(&weave_id).to_read_cap();

        for (target, peer_cap) in [(node_a, &cap_b), (node_b, &cap_a)] {
            let keys = target.keys_snapshot();
            let mut writes = Vec::new();
            let (peer_assoc, watchers) = {
                let mut g = target.inner.lock().unwrap();
                let (_, _, _, _, w) = ensure_group_weave_locked(
                    &target.db_path,
                    &keys,
                    &mut g,
                    &weave_id,
                    Some(peer_cap),
                    &mut writes,
                );
                (g.peer_assoc.clone(), w)
            };
            flush_pending_writes_sync(&peer_assoc, writes);
            spawn_weave_input_watchers(target, watchers);
            spawn_weave_local_input_pumps(target);
        }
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
        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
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

        // Connect both nodes to the Relay Hub and introduce via single-scan QR!
        assert!(node_a.connect_relay(plain_hub_addr.clone()).ok);
        assert!(node_b.connect_relay(plain_hub_addr).ok);
        introduce_via_qr(&node_a, &node_b, "Android Emulator", "Pixel Phone", true);
        link_group_room_pair(&node_a, &node_b, "party");

        assert!(
            node_b
                .weaves()
                .iter()
                .any(|w| w.title == "Pixel Phone"),
            "Node B should have Pixel Phone weave after QR introduction!"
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
            if !b_party.is_empty() {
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

        let node = SubverseNode::new_clean(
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
        assert!(node.eval_kcats("workspace".to_string(), r#""party" join-room"#.to_string()).ok);
        node.drop_slot(0);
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
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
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
        assert_eq!(ident1.display_name, "Fedora Workstation");

        let id_query = node1.eval_kcats("workspace".to_string(), "identity 📏".to_string());
        assert!(id_query.ok);
        assert_eq!(
            node1.stack_strip()[0].summary,
            "1",
            "expected 1 SubverseIdentity node in GraphStore"
        );
        node1.drop_slot(0);

        // 5. Re-initializing with the same persisted Drawer-Split keystore yields the exact same Subverse address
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
        let phone = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Pixel Phone".to_string(),
            Arc::new(MockHost),
        );
        let emu = SubverseNode::new_clean(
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

        introduce_via_qr(&laptop, &phone, "Pixel Phone", "Fedora Laptop", true);
        introduce_via_qr(&laptop, &emu, "Android Emulator", "Fedora Laptop", true);
        link_group_room_pair(&laptop, &phone, "party");
        link_group_room_pair(&laptop, &emu, "party");

        let phone_dh_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (
                fit!("public"),
                phone.keys_snapshot().dh_public.to_vec().fit(),
            ),
        ])
        .fit();
        let phone_dh_lit = phone_dh_item.emit();
        let laptop_dh_item: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (
                fit!("public"),
                laptop.keys_snapshot().dh_public.to_vec().fit(),
            ),
        ])
        .fit();
        let laptop_dh_lit = laptop_dh_item.emit();

        // 1. Real X25519 DH key exchange in pure kcats between Laptop and Pixel Phone!
        let seal_res = laptop.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
                my-dh {phone_dh_lit} association dh-shared
                "subverse-dm-v1" encode "key" encode hkdf
                🔳 🔳 "Top secret from Laptop" encode aead-seal
                "Pixel Phone" 🔀 send-to
                "#
            ),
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
            format!(
                r#"
                my-dh {laptop_dh_lit} association dh-shared
                "subverse-dm-v1" encode "key" encode hkdf
                🔀 [🔳 🔳] 🪄 aead-open string
                "#
            ),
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
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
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

    #[test]
    fn new_weave_invalid_spec_preserves_inputs_and_allows_retry() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_new_weave_invalid_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Spec Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Missing [program ...]: fails, preserves original spec on ToS (no `_subverse_op` leak)
        let missing_prog = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "My Blog"]] association new-weave"#.to_string(),
        );
        assert!(!missing_prog.ok);
        assert!(missing_prog.error_message.is_some());
        assert_eq!(missing_prog.stack_depth, 1);
        let top_tree = node.inspect_slot(0).expect("original spec preserved on ToS");
        let top_node = &top_tree.nodes[top_tree.root as usize];
        assert!(matches!(
            &top_node.kind,
            UiKind::KeyValueCard {
                subtitle: Some(t),
                rows,
                ..
            } if t == "My Blog"
                && rows.iter().any(|r| r.key == "title")
                && !rows.iter().any(|r| r.key == "_subverse_op")
        ));

        // 2. Retrying immediately using the preserved spec on ToS succeeds cleanly
        let retry_ok = node.eval_kcats(
            "workspace".to_string(),
            "[program] [[🗑️]] assign new-weave".to_string(),
        );
        assert!(retry_ok.ok, "retry failed: {:?}", retry_ok.error_message);
        node.drop_slot(0);

        // 3. Empty [title ""]: fails and leaves spec intact
        let empty_title = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title ""] [program [🗑️]]] association new-weave"#.to_string(),
        );
        assert!(!empty_title.ok);
        assert_eq!(empty_title.stack_depth, 1);
        assert_eq!(node.stack_strip()[0].type_name, "Assoc");
        node.drop_slot(0);

        // 4. Non-assoc sized value ("oops"): fails and preserves "oops" on ToS
        let non_assoc = node.eval_kcats("workspace".to_string(), r#""oops" new-weave"#.to_string());
        assert!(!non_assoc.ok);
        assert_eq!(non_assoc.stack_depth, 1);
        assert_eq!(node.stack_strip()[0].type_name, "Text");
        assert_eq!(node.stack_strip()[0].summary, "\"oops\"");
        node.drop_slot(0);

        // 5. Invalid [inputs ["nonexistent"]] fails and preserves spec intact (including pair-list form)
        let bad_inputs = node.eval_kcats(
            "workspace".to_string(),
            r#"[[title "Bad In"] [inputs ["nonexistent_stream"]] [program [🗑️]]] new-weave"#.to_string(),
        );
        assert!(!bad_inputs.ok);
        assert_eq!(bad_inputs.stack_depth, 1);
        assert_eq!(node.stack_strip()[0].type_name, "Assoc");
        node.drop_slot(0);

        // 6. Another sentinel (`weave-pipe`) also preserves its input on error and leaves REPL healthy
        let bad_wp = node.eval_kcats(
            "workspace".to_string(),
            r#""no_such_weave" weave-pipe"#.to_string(),
        );
        assert!(!bad_wp.ok);
        assert_eq!(bad_wp.stack_depth, 1);
        assert_eq!(node.stack_strip()[0].summary, "\"no_such_weave\"");
        node.drop_slot(0);

        let follow_up = node.eval_kcats("workspace".to_string(), "1 2 +".to_string());
        assert!(follow_up.ok);
        assert_eq!(node.stack_strip()[0].summary, "3");
    }

    #[test]
    fn view_stream_creates_live_output_weave_and_skips_stream_meta() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_view_stream_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Blog Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Create a blog stream and confirm `view-stream` is suggested as a primary word
        let mk_res = node.eval_kcats("workspace".to_string(), r#""My Blog" new-stream"#.to_string());
        assert!(mk_res.ok, "new-stream failed: {:?}", mk_res.error_message);
        let sug = node.suggest_words_for_draft("workspace".to_string(), String::new());
        assert!(
            sug.words.iter().any(|w| w.word == "view-stream" && w.is_primary),
            "expected view-stream in primary suggestions for StreamIn"
        );

        // 2. Call `👥 view-stream` -> creates output weave titled "My Blog" and keeps StreamIn at #1
        let vw_res = node.eval_kcats("workspace".to_string(), "👥 view-stream".to_string());
        assert!(vw_res.ok, "view-stream failed: {:?}", vw_res.error_message);
        let weave_id = match node.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
            Some(UiKind::Text { value, .. }) => value,
            other => panic!("expected weave_id string on ToS, got {other:?}"),
        };
        node.drop_slot(0);
        assert_eq!(node.stack_strip().len(), 1);
        assert_eq!(node.stack_strip()[0].type_name, "Stream");

        let summary = node
            .weaves()
            .into_iter()
            .find(|w| w.weave_id == weave_id)
            .expect("My Blog view weave registered");
        assert_eq!(summary.title, "My Blog");
        assert_eq!(summary.avatar_glyph, "🌊");
        assert!(!summary.has_local_input);
        assert_eq!(summary.source_count, 1);

        // Wait briefly and confirm StreamMeta item #1 is NOT emitted into the display list
        std::thread::sleep(Duration::from_millis(180));
        assert!(
            node.weave_items(weave_id.clone()).is_empty(),
            "StreamMeta header should be filtered out by view-stream"
        );

        // 3. Drop a BlogPost at #0 into StreamIn at #1 via `put_into(0, 1)`
        let push_post = node.eval_kcats(
            "workspace".to_string(),
            r#"[[type BlogPost] [title "First Post"] [body "Hello world"]] association"#.to_string(),
        );
        assert!(push_post.ok);
        let put1 = node.put_into(0, 1);
        assert!(put1.ok, "put_into(0, 1) failed: {:?}", put1.error_message);
        assert_eq!(node.stack_strip().len(), 1);
        assert_eq!(node.stack_strip()[0].type_name, "Stream");

        let mut got_one = false;
        for _ in 0..30 {
            if !node.weave_items(weave_id.clone()).is_empty() {
                got_one = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(got_one, "expected First Post to appear in view-stream weave");

        // 4. Reject non-stream local pipe and empty `🔳` in `put_into` without closing the stream!
        assert!(node.eval_kcats("workspace".to_string(), "timestamps".to_string()).ok);
        let bad_pipe = node.put_into(0, 1);
        assert!(!bad_pipe.ok);
        assert!(bad_pipe.error_message.is_some());
        assert_eq!(node.stack_strip().len(), 2);
        node.drop_slot(0);

        assert!(node.eval_kcats("workspace".to_string(), "🔳".to_string()).ok);
        let bad_empty = node.put_into(0, 1);
        assert!(!bad_empty.ok);
        assert!(bad_empty.error_message.is_some());
        assert_eq!(node.stack_strip().len(), 2);
        node.drop_slot(0);

        // 5. Drop a second post from #1 into StreamIn at #0 via `put_into(1, 0)` (proves stream stayed open!)
        assert!(node.eval_kcats("workspace".to_string(), r#""Second Post" 🔀"#.to_string()).ok);
        let put2 = node.put_into(1, 0);
        assert!(put2.ok, "put_into(1, 0) failed: {:?}", put2.error_message);
        let mut got_two = false;
        for _ in 0..30 {
            if node.weave_items(weave_id.clone()).len() >= 2 {
                got_two = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(got_two, "expected both posts in view-stream weave");

        // 6. Calling `view-stream` on a non-pipe fails spec check and leaves `42` intact on stack
        node.drop_slot(0);
        let non_pipe = node.eval_kcats("workspace".to_string(), "42 view-stream".to_string());
        assert!(!non_pipe.ok);
        assert!(node.stack_strip().iter().any(|p| p.type_name == "Number" && p.summary == "42"));

        // 7. Completion offers `stream-watch` bridge for serialized `Stream` capability associations
        node.drop_slot(0);
        node.drop_slot(0);
        assert!(node.eval_kcats("workspace".to_string(), r#"[[type Stream] [id "abc"]] association"#.to_string()).ok);
        let comps = node.complete_kcats_token(
            "workspace".to_string(),
            "view".to_string(),
            String::new(),
        );
        let view_comp = comps
            .iter()
            .find(|c| c.word == "view-stream")
            .expect("view-stream completion present");
        assert!(
            view_comp
                .bridges
                .iter()
                .any(|b| b.code.contains("graph-watch")),
            "expected graph-watch bridge on Stream capability, got {:?}",
            view_comp.bridges
        );
    }

    #[test]
    fn put_into_supports_generic_kcats_receptacles_and_preserves_stack_on_error() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_put_receptacles_{unique_ns}.db"));

        let node = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Put Tester".to_string(),
            Arc::new(MockHost),
        );

        // 1. Char onto String (`"fo" \o` -> `put_into(0, 1)` -> `"foo"`)
        assert!(node.eval_kcats("workspace".to_string(), r#""fo" \o"#.to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "String should be a receptacle target");
        assert!(!strip[0].is_container, "Char should not be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put Char into String failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "\"foo\"");

        // 2. Unsupported type onto String (`42` -> `"foo"`): kcats raises error and stack is restored
        assert!(node.eval_kcats("workspace".to_string(), "42".to_string()).ok);
        let err_res = node.put_into(0, 1);
        assert!(!err_res.ok);
        assert!(err_res.error_message.is_some());
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip[0].summary, "42");
        assert_eq!(strip[1].summary, "\"foo\"");

        // 3. Pair `[b 2]` onto Association (`[[a 1]] association` -> 2 fields)
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ 🗑️ [[a 1]] association [b 2]".to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "Assoc should be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put [k v] into Assoc failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "2 fields");

        // 4. Unsupported type (`42`) onto Association: kcats raises error and stack is restored
        assert!(node.eval_kcats("workspace".to_string(), "42".to_string()).ok);
        let err_res = node.put_into(0, 1);
        assert!(!err_res.ok);
        assert!(err_res.error_message.is_some());
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 2);
        assert_eq!(strip[0].summary, "42");
        assert_eq!(strip[1].summary, "2 fields");

        // 5. Byte integer onto Bytes (`"ab" encode 99` -> `3 B`)
        assert!(node.eval_kcats("workspace".to_string(), r#"🗑️ 🗑️ "ab" encode 99"#.to_string()).ok);
        let strip = node.stack_strip();
        assert!(strip[1].is_container, "Bytes should be a receptacle target");
        let res = node.put_into(0, 1);
        assert!(res.ok, "put byte Int into Bytes failed: {:?}", res.error_message);
        let strip = node.stack_strip();
        assert_eq!(strip.len(), 1);
        assert_eq!(strip[0].summary, "3 B");

        // 6. Serialized Stream capability association must NOT be treated as a writable receptacle
        assert!(node.eval_kcats(
            "workspace".to_string(),
            r#"🗑️ [[type Stream] [id "abc"]] association [k v]"#.to_string(),
        ).ok);
        let strip = node.stack_strip();
        assert!(!strip[1].is_container, "serialized Stream capability assoc must not be drop target");
        assert!(strip[1].is_append_only);
        let res = node.put_into(0, 1);
        assert!(!res.ok);
        assert_eq!(node.stack_strip().len(), 2);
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
        fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
            MockHost.os_entropy(num_bytes)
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

        introduce_via_qr(&node_a, &node_b, "Phone B", "Laptop A", true);
        assert!(node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid));
        assert!(node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid));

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

        // Join shared room `"room:trio"`, link stream caps across peers, and exchange a room message
        let jr_a = node_a.eval_kcats("workspace".to_string(), r#""room:trio" join-room"#.to_string());
        let jr_b = node_b.eval_kcats("workspace".to_string(), r#""room:trio" join-room"#.to_string());
        assert!(jr_a.ok && jr_b.ok);
        node_a.drop_slot(0);
        node_b.drop_slot(0);
        link_group_room_pair(&node_a, &node_b, "room:trio");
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
            UiKind::Text { value, .. } if value == &node_a2.keys_snapshot().vault_cap.stream_id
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

        introduce_via_qr(&node_a, &node_b, "Phone B", "Laptop A", true);
        assert!(node_a.weaves().iter().any(|w| w.weave_id == a_peer_wid));
        assert!(node_b.weaves().iter().any(|w| w.weave_id == b_peer_wid));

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
        let a_keys = node_a.keys_snapshot();
        let expected_root_ts = stream_tree_size_in_store(&db_a, &a_keys.root_address).max(1);
        let root_sync_spec = assoc::Association::derive_iter([
            (fit!("id"), a_keys.root_address.clone().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(expected_root_ts as i64)),
            (fit!("timeout-ms"), Item::Int(2500)),
        ])
        .fit();
        block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), root_sync_spec).into_future())
            .expect("hub should sync public root stream");

        let mut blind_caps: Vec<(String, [u8; 32], Option<[u8; 32]>, u64)> = Vec::new();
        let v_ts = stream_tree_size_in_store(&db_a, &a_keys.vault_cap.stream_id).max(1);
        blind_caps.push((
            a_keys.vault_cap.stream_id.clone(),
            a_keys.vault_cap.pubkey,
            a_keys.vault_cap.script_auth.as_ref().map(|(_, _, r)| *r),
            v_ts,
        ));
        {
            let g = node_a.inner.lock().unwrap();
            for role in ["settings", "weaves", "contacts"] {
                if let Some(cap) = g.role_caps.get(role) {
                    let ts = stream_tree_size_in_store(&db_a, &cap.stream_id);
                    if ts > 0 {
                        blind_caps.push((
                            cap.stream_id.clone(),
                            cap.pubkey,
                            cap.script_auth.as_ref().map(|(_, _, r)| *r),
                            ts,
                        ));
                    }
                }
            }
            for wid in [&a_peer_wid, &"party".to_string()] {
                if let Some(w) = g.weaves.get(wid) {
                    for icap in &w.input_caps {
                        let ts = stream_tree_size_in_store(&db_a, &icap.stream_id);
                        if ts > 0 {
                            blind_caps.push((
                                icap.stream_id.clone(),
                                icap.pubkey,
                                icap.script_hash,
                                ts,
                            ));
                        }
                    }
                }
            }
        }
        for (sid, pk, sh_opt, min_ts) in &blind_caps {
            let mut pairs = vec![
                (fit!("id"), sid.clone().fit()),
                (fit!("pubkey"), pk.to_vec().fit()),
                (fit!("encrypted"), true.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(*min_ts as i64)),
                (fit!("timeout-ms"), Item::Int(2500)),
            ];
            if let Some(sh) = sh_opt {
                pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                pairs.push((fit!("root-id"), sh.to_vec().fit()));
            }
            let spec = assoc::Association::derive_iter(pairs).fit();
            block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), spec).into_future())
                .expect("hub should sync blind encrypted stream chunks");
        }

        // Verify hub_peer holds ONLY opaque encrypted chunks and ZERO readable plaintext!
        assert_eq!(
            read_stream_with_frontier(&hub_db, &a_keys.vault_cap.stream_id).1,
            0,
            "blind hub relay must not be able to decrypt Private Vault entries"
        );
        assert!(
            stream_tree_size_in_store(&hub_db, &a_keys.vault_cap.stream_id) >= 1,
            "blind hub relay must hold sealed Private Vault chunks"
        );
        let root_sid_expected = a_keys.root_address.clone();

        // Drop BOTH node_a and node_b so hub_peer is the ONLY online peer!
        drop(node_a);
        drop(node_b);
        std::thread::sleep(Duration::from_millis(150));

        // Recover onto a brand-new empty SQLite DB using ONLY the keystore drawer_bundle_v1!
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
                && root_sz == expected_root_ts
            {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            recovered_ok,
            "seed-only recovery failed: shipping={:?} weaves={:?} p2p={} party={} root_sz={} expected={}",
            node_a_recovered.shipping_address(),
            node_a_recovered.weaves(),
            node_a_recovered.weave_items(a_peer_wid.clone()).len(),
            node_a_recovered.weave_items("party".to_string()).len(),
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
            expected_root_ts,
        );

        let id_count_res = node_a_recovered.eval_kcats("workspace".to_string(), "identity 📏".to_string());
        assert!(id_count_res.ok, "identity query failed: {:?}", id_count_res.error_message);
        assert_eq!(node_a_recovered.stack_strip()[0].summary, "1");
        node_a_recovered.drop_slot(0);
        assert_eq!(
            stream_tree_size_in_store(&db_a_wiped, &root_sid_expected),
            expected_root_ts,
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

        introduce_via_qr(&node_a, &node_b, "Photo Viewer", "Photo Sender", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Viewer")
            .expect("Node A should have Photo Viewer DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Photo Sender")
            .expect("Node B should have Photo Sender DM weave")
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

        introduce_via_qr(&node_a, &node_b, "Buyer Peer", "Shop Peer", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Buyer Peer")
            .expect("Node A should have Buyer Peer DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Shop Peer")
            .expect("Node B should have Shop Peer DM weave")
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
            fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
                MockHost.os_entropy(num_bytes)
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

        introduce_via_qr(&sender_node, &recv_node, "Alex Phone", "Alice Phone", true);
        assert!(recv_node.weaves().iter().any(|w| w.title == "Alice Phone"));
        assert!(sender_node.eval_kcats("workspace".to_string(), r#""party" join-room"#.to_string()).ok);
        sender_node.drop_slot(0);
        assert!(recv_node.eval_kcats("workspace".to_string(), r#""party" join-room"#.to_string()).ok);
        recv_node.drop_slot(0);
        link_group_room_pair(&sender_node, &recv_node, "party");
        let _ = recv_host.take_notifications();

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

        let sender_addr = sender_node.public_identity().address;
        let add_trust = recv_node.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"
            "TrustBook" new-stream stream-info [id] 🔍
            [[type Person] [id "{sender_addr}"] [name "Alice"] [trust 5]] graph-node 🗑️
            "#
            ),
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

    #[test]
    fn stranger_peers_on_shared_relay_never_auto_add_contacts_or_dm_weaves() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_stranger_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_stranger_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_stranger_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Stranger A".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Stranger B".to_string(),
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

        for _ in 0..25 {
            if !node_a.peer_mesh_status().connected_peers.is_empty()
                && !node_b.peer_mesh_status().connected_peers.is_empty()
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_millis(600));

        assert!(
            node_a.weaves().is_empty(),
            "unintroduced mesh peers must NEVER auto-open DM weaves; got {:?}",
            node_a.weaves()
        );
        assert!(
            node_b.weaves().is_empty(),
            "unintroduced mesh peers must NEVER auto-open DM weaves; got {:?}",
            node_b.weaves()
        );
        assert!(node_a.inner.lock().unwrap().contacts.is_empty());
        assert!(node_b.inner.lock().unwrap().contacts.is_empty());

        // Peers != Identities: Node B CAN still fetch an authenticated stream chunk from the untrusted mesh!
        let peer_a = node_a.inner.lock().unwrap().peer_assoc.clone();
        let (_p, pub_sid, pub_pk, key_opt) = create_populated_stream(
            &peer_a,
            true,
            &[assoc::Association::derive_iter([
                (fit!("type"), fit!("Reading")),
                (fit!("id"), fit!("read_anon_mesh")),
                (
                    fit!("name"),
                    "Authenticated Over Untrusted Peer".to_string().fit(),
                ),
            ])
            .fit()],
        )
        .expect("create authenticated stream on Stranger A");

        let peer_b = node_b.inner.lock().unwrap().peer_assoc.clone();
        let mut sync_pairs = vec![
            (fit!("id"), pub_sid.clone().fit()),
            (fit!("pubkey"), pub_pk.fit()),
            (fit!("encrypted"), key_opt.is_some().fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(3000)),
        ];
        if let Some(k) = key_opt {
            sync_pairs.push((fit!("key"), k.fit()));
        }
        let sync_res = block_on_tokio(
            kcats_p2p::stream_sync(peer_b, assoc::Association::derive_iter(sync_pairs).fit())
                .into_future(),
        );
        assert!(
            sync_res.is_ok(),
            "anonymous untrusted libp2p peers must still serve authenticated stream chunks: {sync_res:?}"
        );
        assert_eq!(stream_tree_size_in_store(&db_b, &pub_sid), 1);

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn interactive_onboarding_12_word_backup_drawer_split_wipe_profile_and_restore() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let db_1 = std::env::temp_dir().join(format!("subverse_onb_1_{unique_ns}.db"));
        let db_2 = std::env::temp_dir().join(format!("subverse_onb_2_{unique_ns}.db"));
        let ks_1 = Arc::new(Mutex::new(HashMap::new()));
        let ks_2 = Arc::new(Mutex::new(HashMap::new()));

        // 1. Fresh unprovisioned node starts in Unprovisioned stage with clean slate
        let node1 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_1.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_1),
            }),
        );
        let st0 = node1.onboarding_status();
        assert_eq!(st0.stage, OnboardingStage::Unprovisioned);
        assert_eq!(st0.entropy_events, 0);
        assert!(st0.entropy_target >= 32);
        assert!(node1.weaves().is_empty(), "fresh install must start with clean slate");

        // Fail-closed: cannot generate seed before minimum interactive user entropy events
        let premature = node1.generate_onboarding_seed();
        assert!(
            !premature.ok,
            "generate_onboarding_seed must fail closed before interactive entropy threshold"
        );

        // Feed interactive keystrokes/swirls + jitter
        for i in 0..st0.entropy_target {
            let sample = format!("keystroke-{i}-jitter").into_bytes();
            let prog = node1.record_user_entropy(sample, 100_000 + (i as u64) * 7_919);
            assert_eq!(prog.entropy_events, i + 1);
        }

        let gen = node1.generate_onboarding_seed();
        assert!(gen.ok, "generate_onboarding_seed failed: {:?}", gen.error_message);
        let (words, qa, qb) = match node1.onboarding_status().stage {
            OnboardingStage::AwaitingBackup {
                words,
                quiz_index_a,
                quiz_index_b,
            } => (words, quiz_index_a as usize, quiz_index_b as usize),
            other => panic!("expected AwaitingBackup stage, got {other:?}"),
        };
        assert_eq!(words.len(), 12);
        let phrase = words.join(" ");

        // Verify BIP-39 prefix autocomplete helper
        let sugg = node1.suggest_mnemonic_words("ab".to_string(), 8);
        assert!(sugg.contains(&"abandon".to_string()));

        // Wrong quiz words must be rejected without wiping the pending backup state
        let wrong_quiz = node1.confirm_seed_backup("wrong".to_string(), "words".to_string());
        assert!(!wrong_quiz.ok);
        assert!(matches!(
            node1.onboarding_status().stage,
            OnboardingStage::AwaitingBackup { .. }
        ));

        // Compute the true master_seed & root_sk from the 12 words ONLY in test memory so we can prove
        // that `confirm_seed_backup` NEVER writes either secret into `drawer_bundle_v1`!
        let _ = seed::validate_and_decode_mnemonic_12(&phrase).expect("valid 12 words");
        let b39_seed = seed::mnemonic_to_bip39_seed(&words, "");
        let test_master = seed::master_seed_from_bip39(&*b39_seed);
        let test_hier = seed::derive_master_hierarchy(&*test_master);
        let (test_root_sk, _) = signing_keypair_from_seed(&*test_hier.root_sk_seed);

        // Pass the 2-word verification quiz -> triggers Drawer-Split provisioning & root wipe!
        let ok_quiz = node1.confirm_seed_backup(words[qa].clone(), words[qb].clone());
        assert!(ok_quiz.ok, "confirm_seed_backup failed: {:?}", ok_quiz.error_message);

        let root_addr_1 = match node1.onboarding_status().stage {
            OnboardingStage::AwaitingProfile { root_address } => root_address,
            other => panic!("expected AwaitingProfile stage, got {other:?}"),
        };
        assert!(!root_addr_1.is_empty());

        // Inspect persisted keystore JSON: ZERO master_seed / root_sk bytes!
        let drawer_raw = ks_1
            .lock()
            .unwrap()
            .get("drawer_bundle_v1")
            .cloned()
            .expect("drawer_bundle_v1 must be persisted");
        let drawer_json = String::from_utf8(drawer_raw).expect("utf8 drawer json");
        assert!(
            !drawer_json.contains(&hex::encode(&*test_master)),
            "drawer_bundle_v1 MUST NOT contain master_seed hex"
        );
        assert!(
            !drawer_json.contains(&encode_b64(&*test_master)),
            "drawer_bundle_v1 MUST NOT contain master_seed base64"
        );
        assert!(
            !drawer_json.contains(&hex::encode(test_root_sk)),
            "drawer_bundle_v1 MUST NOT contain root_sk hex"
        );
        assert!(
            !drawer_json.contains(&encode_b64(&test_root_sk)),
            "drawer_bundle_v1 MUST NOT contain root_sk base64"
        );
        assert!(
            drawer_json.contains("authenticate") && drawer_json.contains("del-proof"),
            "drawer_bundle_v1 must carry 2-level kcats delegate-auth lock; got {drawer_json}"
        );
        assert!(
            !ks_1.lock().unwrap().contains_key("root_seed_v1"),
            "legacy root_seed_v1 must never be written"
        );

        // Parse vCard for profile setup -> verify privacy-by-default checkboxes!
        let vcard = "BEGIN:VCARD\nVERSION:3.0\nFN:Alice Baker\nTEL:+1-555-0199\nEMAIL:alice@example.org\nORG:Wonderland Labs\nADR:;;742 Evergreen Terrace;Springfield;;97477;USA\nEND:VCARD";
        let draft = node1.parse_vcard_for_profile(vcard.to_string());
        assert_eq!(draft.display_name, "Alice Baker");
        assert!(
            draft
                .fields
                .iter()
                .all(|f| !f.publish_public),
            "Phone, Email, Organization, and Address MUST all default to publish_public == false"
        );
        assert!(
            draft
                .fields
                .iter()
                .any(|f| f.kind == ProfileFieldKind::Phone)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Email)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Organization)
                && draft
                    .fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Address)
        );
        assert!(draft.save_shipping_privately);
        assert!(draft
            .private_shipping_address
            .contains("742 Evergreen Terrace"));

        // Complete profile setup with avatar PNG and private Vault shipping address
        let avatar_png = make_gradient_png(24, 24, 180, 60, 120);
        let prof_res = node1.complete_profile_setup(
            draft.display_name,
            draft.bio,
            draft.fields,
            Some(AvatarUpload {
                file_name: "avatar.png".to_string(),
                mime_type: "image/png".to_string(),
                width: 24,
                height: 24,
                bytes: avatar_png.clone(),
            }),
            Some(draft.private_shipping_address.clone()),
        );
        assert!(prof_res.ok, "complete_profile_setup failed: {:?}", prof_res.error_message);
        assert_eq!(node1.onboarding_status().stage, OnboardingStage::Ready);
        assert_eq!(node1.public_identity().display_name, "Alice Baker");
        assert_eq!(
            node1.public_identity().avatar_bytes.as_deref(),
            Some(avatar_png.as_slice())
        );
        assert!(node1.shipping_address().contains("742 Evergreen Terrace"));

        // Verify unchecked Phone & Email were NEVER written to the public root stream!
        let (pub_items, _) = read_stream_with_frontier(&db_1, &root_addr_1);
        for it in &pub_items {
            let emitted = it.emit();
            assert!(
                !emitted.contains("555-0199") && !emitted.contains("alice@example.org"),
                "unchecked contact fields must never leak to public root stream: {emitted}"
            );
        }

        // 2. Restore the same 12-word phrase onto a brand-new second device!
        let node2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_2.to_string_lossy().to_string(),
            "Alice Tablet".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_2),
            }),
        );
        let rest_res = node2.restore_from_mnemonic(phrase, String::new());
        assert!(rest_res.ok, "restore_from_mnemonic failed: {:?}", rest_res.error_message);
        assert_eq!(node2.onboarding_status().stage, OnboardingStage::Ready);
        assert_eq!(
            node2.public_identity().address,
            root_addr_1,
            "restoring 12-word mnemonic on a second device MUST derive the exact same root_address (hash(hash(R) delegated-by))"
        );
        assert_ne!(
            node2.keys_snapshot().author_pk,
            node1.keys_snapshot().author_pk,
            "second device MUST generate its own independent hot working_pk"
        );
    }

    #[test]
    fn test_skip_seed_backup_accepting_risk_still_wipes_root_and_provisions_drawer() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let db_path = std::env::temp_dir().join(format!("subverse_skip_onb_{unique_ns}.db"));
        let ks = Arc::new(Mutex::new(HashMap::new()));

        let node = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            "Skip Test Device".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks),
            }),
        );

        let st0 = node.onboarding_status();
        for i in 0..st0.entropy_target {
            let sample = format!("skip-entropy-{i}").into_bytes();
            let _ = node.record_user_entropy(sample, 200_000 + (i as u64) * 3_571);
        }

        let gen = node.generate_onboarding_seed();
        assert!(gen.ok, "generate_onboarding_seed failed: {:?}", gen.error_message);
        let words = match node.onboarding_status().stage {
            OnboardingStage::AwaitingBackup { words, .. } => words,
            other => panic!("expected AwaitingBackup stage, got {other:?}"),
        };
        assert_eq!(words.len(), 12);

        // Wrong verification must reject while remaining in AwaitingBackup
        let wrong = node.confirm_seed_backup("wrong".to_string(), "words".to_string());
        assert!(!wrong.ok);
        assert!(matches!(
            node.onboarding_status().stage,
            OnboardingStage::AwaitingBackup { .. }
        ));

        let b39_seed = seed::mnemonic_to_bip39_seed(&words, "");
        let test_master = seed::master_seed_from_bip39(&*b39_seed);
        let test_hier = seed::derive_master_hierarchy(&*test_master);
        let (test_root_sk, _) = signing_keypair_from_seed(&*test_hier.root_sk_seed);

        // Skipping backup after accepting lost-key risk still provisions Drawer-Split and wipes root!
        let skipped = node.skip_seed_backup_accepting_risk();
        assert!(
            skipped.ok,
            "skip_seed_backup_accepting_risk failed: {:?}",
            skipped.error_message
        );
        let root_addr = match node.onboarding_status().stage {
            OnboardingStage::AwaitingProfile { root_address } => root_address,
            other => panic!("expected AwaitingProfile stage, got {other:?}"),
        };
        assert!(!root_addr.is_empty());

        let drawer_raw = ks
            .lock()
            .unwrap()
            .get("drawer_bundle_v1")
            .cloned()
            .expect("drawer_bundle_v1 must be persisted");
        let drawer_json = String::from_utf8(drawer_raw).expect("utf8 drawer json");
        assert!(!drawer_json.contains(&hex::encode(&*test_master)));
        assert!(!drawer_json.contains(&encode_b64(&*test_master)));
        assert!(!drawer_json.contains(&hex::encode(test_root_sk)));
        assert!(!drawer_json.contains(&encode_b64(&test_root_sk)));
        assert!(drawer_json.contains("authenticate") && drawer_json.contains("del-proof"));
        assert!(!ks.lock().unwrap().contains_key("root_seed_v1"));

        // Calling skip again after transition must fail cleanly
        let second_skip = node.skip_seed_backup_accepting_risk();
        assert!(!second_skip.ok);

        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn single_scan_qr_introduction_mutual_sas_and_replay_rejection() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_qr_hub_{unique_ns}.db"));
        let db_alice = std::env::temp_dir().join(format!("subverse_qr_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_qr_bob_{unique_ns}.db"));
        let db_eve = std::env::temp_dir().join(format!("subverse_qr_eve_{unique_ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(MockHost),
        );
        let eve = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_eve.to_string_lossy().to_string(),
            "Eve".to_string(),
            Arc::new(MockHost),
        );

        // Publish a Person node on Bob AND on Eve so we can test `trusted` vs raw `graph-query`!
        assert!(bob
            .complete_profile_setup(
                "Bob Builder".to_string(),
                "Carpenter".to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok);
        assert!(eve
            .complete_profile_setup(
                "Eve Attacker".to_string(),
                "Uninvited".to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok);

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

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(eve.connect_relay(hub_addr).ok);

        // Bob presents QR; Alice scans it
        let QrIntroStage::WaitingForScan { qr_payload, .. } = bob.start_qr_introduction() else {
            panic!("expected WaitingForScan");
        };
        assert!(alice.submit_scanned_qr(qr_payload.clone()).ok);

        let mut alice_sess = None;
        let mut bob_sess = None;
        for _ in 0..45 {
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = alice.qr_intro_status()
            {
                alice_sess = Some((session_id, sas_emoji, sas_code));
            }
            if let QrIntroStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                ..
            } = bob.qr_intro_status()
            {
                bob_sess = Some((session_id, sas_emoji, sas_code));
            }
            if alice_sess.is_some() && bob_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (a_sid, a_em, a_code) = alice_sess.expect("Alice Confirming");
        let (b_sid, b_em, b_code) = bob_sess.expect("Bob Confirming");
        assert_eq!(a_em, b_em);
        assert_eq!(a_code, b_code);

        // Single-use burn check: Eve tries to scan the SAME QR payload after Alice claimed it -> MUST never reach Confirming or hijack Bob!
        let _ = eve.submit_scanned_qr(qr_payload);
        std::thread::sleep(Duration::from_millis(700));
        assert!(
            !matches!(eve.qr_intro_status(), QrIntroStage::Confirming { .. }),
            "replayed single-use QR secret_k must never complete handshake for second scanner; got {:?}",
            eve.qr_intro_status()
        );
        assert!(
            matches!(
                bob.qr_intro_status(),
                QrIntroStage::Confirming { ref peer_address, .. }
                    if peer_address == &alice.public_identity().address
            ),
            "presenter session must remain bound to first verified scanner (Alice)"
        );

        // Alice confirms with can_introduce = true; Bob confirms with can_introduce = false
        assert!(alice.confirm_qr_introduction(a_sid, "Bob Builder".to_string(), true).ok);
        assert!(bob.confirm_qr_introduction(b_sid, "Alice".to_string(), false).ok);

        let bob_wid_on_alice = format!(
            "peer:{}",
            &bob.public_identity().address[..16.min(bob.public_identity().address.len())]
        );
        let alice_wid_on_bob = format!(
            "peer:{}",
            &alice.public_identity().address[..16.min(alice.public_identity().address.len())]
        );

        let prov_a = alice
            .contact_provenance(bob_wid_on_alice.clone())
            .expect("Alice provenance for Bob");
        assert_eq!(prov_a.method, "qr");
        assert!(prov_a.can_introduce);
        assert_eq!(
            prov_a.introduced_by_name.as_deref(),
            Some("You (in person)")
        );

        let prov_b = bob
            .contact_provenance(alice_wid_on_bob.clone())
            .expect("Bob provenance for Alice");
        assert_eq!(prov_b.method, "qr");
        assert!(!prov_b.can_introduce);

        // Toggle `can_introduce` live via `update_contact_trust`
        assert!(
            bob.update_contact_trust(alice_wid_on_bob.clone(), String::new(), true)
                .ok
        );
        assert!(bob
            .contact_provenance(alice_wid_on_bob)
            .unwrap()
            .can_introduce);

        // Even if Alice's node syncs Eve's public root stream chunks as an untrusted mesh provider,
        // `trusted` MUST exclude Eve's self-asserted Person while returning Bob's Person!
        let eve_keys = eve.keys_snapshot();
        let eve_sync = assoc::Association::derive_iter([
            (fit!("id"), eve_keys.root_address.clone().fit()),
            (fit!("root-id"), eve_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), eve_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("min-tree-size"), Item::Int(3)),
            (fit!("timeout-ms"), Item::Int(2500)),
        ])
        .fit();
        let peer_alice = alice.inner.lock().unwrap().peer_assoc.clone();
        let _ = block_on_tokio(kcats_p2p::stream_sync(peer_alice, eve_sync).into_future());

        // Wait for Bob's public profile stream to sync into Alice's DB
        let mut trusted_has_bob = false;
        for _ in 0..35 {
            let tr = alice.eval_kcats(
                "workspace".to_string(),
                "trusted [[p? Person]] 🔗 [p?] graph-query".to_string(),
            );
            assert!(tr.ok, "trusted graph-query failed: {:?}", tr.error_message);
            let emitted = {
                let r = alice.eval_kcats("workspace".to_string(), "emit".to_string());
                assert!(r.ok);
                let val = match alice.inspect_slot(0).map(|t| t.nodes[t.root as usize].kind.clone()) {
                    Some(UiKind::Text { value, .. }) => value,
                    _ => String::new(),
                };
                alice.drop_slot(0);
                val
            };
            assert!(
                !emitted.contains("Eve Attacker"),
                "`trusted` query MUST NEVER return unintroduced Eve Attacker; got {emitted}"
            );
            if emitted.contains("Bob Builder") {
                trusted_has_bob = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(trusted_has_bob, "`trusted` query on Alice should include introduced Bob Builder");

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn online_introduce_can_introduce_gate_persona_ambiguity_and_unilateral_accept() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_oi_hub_{unique_ns}.db"));
        let db_alice = std::env::temp_dir().join(format!("subverse_oi_alice_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_oi_bob_{unique_ns}.db"));
        let db_carol = std::env::temp_dir().join(format!("subverse_oi_carol_{unique_ns}.db"));

        let alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_alice.to_string_lossy().to_string(),
            "Alice".to_string(),
            Arc::new(MockHost),
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(MockHost),
        );
        let carol = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_carol.to_string_lossy().to_string(),
            "Carol".to_string(),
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

        assert!(alice.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(carol.connect_relay(hub_addr).ok);

        // Alice <-> Bob with Alice initially setting `can_introduce = false` on Bob!
        let QrIntroStage::WaitingForScan { qr_payload: qr_b, .. } = bob.start_qr_introduction()
        else {
            panic!("expected bob QR");
        };
        assert!(alice.submit_scanned_qr(qr_b).ok);
        let mut a_s = None;
        let mut b_s = None;
        for _ in 0..45 {
            if let QrIntroStage::Confirming { session_id, .. } = alice.qr_intro_status() {
                a_s = Some(session_id);
            }
            if let QrIntroStage::Confirming { session_id, .. } = bob.qr_intro_status() {
                b_s = Some(session_id);
            }
            if a_s.is_some() && b_s.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(alice
            .confirm_qr_introduction(a_s.unwrap(), "Bob".to_string(), false)
            .ok);
        assert!(bob
            .confirm_qr_introduction(b_s.unwrap(), "Alice".to_string(), true)
            .ok);

        // Bob <-> Carol with `can_introduce = true`
        introduce_via_qr(&carol, &bob, "Bob", "Carol", true);

        let alice_addr = alice.public_identity().address;
        let bob_addr = bob.public_identity().address;
        let carol_addr = carol.public_identity().address;
        let bob_wid_on_alice = format!("peer:{}", &bob_addr[..16.min(bob_addr.len())]);
        let carol_wid_on_alice = format!("peer:{}", &carol_addr[..16.min(carol_addr.len())]);
        let alice_wid_on_carol = format!("peer:{}", &alice_addr[..16.min(alice_addr.len())]);

        // 1. Persona ambiguity guard: Person linked to 2 SubverseIdentities MUST fail `introduce` explicitly!
        {
            let b_keys = bob.keys_snapshot();
            let mut writes = Vec::new();
            let peer_assoc = {
                let mut g = bob.inner.lock().unwrap();
                let p_node: Item = assoc::Association::derive_iter([
                    (fit!("type"), fit!("Person")),
                    (fit!("id"), "person_dual".to_string().fit()),
                    (fit!("name"), "Dual Persona".to_string().fit()),
                ])
                .fit();
                let e1: Item = assoc::Association::derive_iter([
                    (fit!("source_id"), "person_dual".to_string().fit()),
                    (fit!("relation"), fit!("has_identity")),
                    (fit!("target_id"), format!("subverse_{alice_addr}").fit()),
                    (fit!("edge_id"), "edge_dual_1".to_string().fit()),
                ])
                .fit();
                let e2: Item = assoc::Association::derive_iter([
                    (fit!("source_id"), "person_dual".to_string().fit()),
                    (fit!("relation"), fit!("has_identity")),
                    (fit!("target_id"), format!("subverse_{carol_addr}").fit()),
                    (fit!("edge_id"), "edge_dual_2".to_string().fit()),
                ])
                .fit();
                for it in [p_node, e1, e2] {
                    queue_role_write(&b_keys, &mut g, "contacts", it, &mut writes);
                }
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&peer_assoc, writes);
        }
        let ambig_call = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"[[type Person] [id "person_dual"] [name "Dual Persona"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association introduce"#
            ),
        );
        assert!(
            !ambig_call.ok
                && ambig_call
                    .error_message
                    .as_deref()
                    .unwrap_or("")
                    .contains("linked SubverseIdentities"),
            "Person with >= 2 SubverseIdentities must fail `introduce` to prevent cross-persona linking; got {:?}",
            ambig_call.error_message
        );
        while !bob.stack_strip().is_empty() {
            bob.drop_slot(0);
        }

        // 2. Gate check: Bob calls `introduce` while Alice has `can_introduce == false` for Bob -> Alice silently drops!
        let intro_blocked = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"[[type SubverseIdentity] [address "{alice_addr}"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association introduce"#
            ),
        );
        assert!(intro_blocked.ok, "bob introduce failed: {:?}", intro_blocked.error_message);
        bob.drop_slot(0);

        // Wait until Carol receives her invite (since Carol set can_introduce=true on Bob), then verify Alice dropped hers!
        for _ in 0..35 {
            if !carol.pending_introductions().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            !carol.pending_introductions().is_empty(),
            "Carol (can_introduce=true) should receive Bob's invite"
        );
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            alice.pending_introductions().is_empty(),
            "Alice (can_introduce=false on Bob) MUST silently drop Bob's IntroductionInvite"
        );
        assert!(
            alice.weave_items(bob_wid_on_alice.clone()).is_empty(),
            "silently dropped invite must produce zero weave timeline clutter"
        );

        // Carol ignores her first invite
        let c_inv_1 = carol.pending_introductions()[0].invite_id.clone();
        assert!(carol.ignore_introduction(c_inv_1).ok);
        assert!(carol.pending_introductions().is_empty());

        // 3. Alice enables `can_introduce = true` for Bob -> Bob's next `introduce` delivers `UiKind::IntroInvite`!
        assert!(
            alice
                .update_contact_trust(bob_wid_on_alice.clone(), String::new(), true)
                .ok
        );
        let intro_ok = bob.eval_kcats(
            "workspace".to_string(),
            format!(
                r#"[[type SubverseIdentity] [address "{alice_addr}"]] association [[type SubverseIdentity] [address "{carol_addr}"]] association introduce"#
            ),
        );
        assert!(intro_ok.ok);
        bob.drop_slot(0);

        let mut alice_inv = None;
        for _ in 0..40 {
            if let Some(p) = alice.pending_introductions().into_iter().next() {
                alice_inv = Some(p);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let inv = alice_inv.expect("Alice should now receive PendingIntroView from Bob");
        assert_eq!(inv.introducer_address, bob_addr);
        assert_eq!(inv.subject_address, carol_addr);

        // Verify interactive UiKind::IntroInvite card rendered in Bob's DM timeline on Alice
        let mut saw_intro_card = false;
        for _ in 0..30 {
            let bob_items = alice.weave_items(bob_wid_on_alice.clone());
            if bob_items.iter().any(|wi| {
                wi.content.nodes.iter().any(|n| {
                    matches!(
                        &n.kind,
                        UiKind::IntroInvite { subject_address, status, .. }
                            if subject_address == &carol_addr && status == "pending"
                    )
                })
            }) {
                saw_intro_card = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        assert!(
            saw_intro_card,
            "expected UiKind::IntroInvite card in introducer's DM weave"
        );

        // Unilateral silent acceptance: Alice accepts (with default `can_introduce = false`), Carol ignores!
        assert!(
            alice
                .accept_introduction(inv.invite_id, "Carol C".to_string(), false)
                .ok
        );
        if let Some(cp) = carol.pending_introductions().into_iter().next() {
            let _ = carol.ignore_introduction(cp.invite_id);
        }

        assert!(
            alice.weaves().iter().any(|w| w.weave_id == carol_wid_on_alice),
            "Alice accepting online intro should open E2EE DM weave to Carol"
        );
        let carol_prov = alice
            .contact_provenance(carol_wid_on_alice)
            .expect("Alice provenance for Carol");
        assert_eq!(carol_prov.method, "online");
        assert_eq!(
            carol_prov.introduced_by_address.as_deref(),
            Some(bob_addr.as_str())
        );
        assert!(!carol_prov.can_introduce, "online intro can_introduce defaults to false");
        assert_eq!(carol_prov.introduced_by_name.as_deref(), Some("Bob"));

        assert!(
            !carol.weaves().iter().any(|w| w.weave_id == alice_wid_on_carol),
            "unilateral acceptance must NOT force a DM weave or back-ping onto Carol"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn subverse_module_passes_kcats_idiom_linter() {
        let lint_path = PathBuf::from("/home/v/workspace/kcats/corpus/lint.kcats");
        if !lint_path.exists() {
            return;
        }
        let lint_src = std::fs::read_to_string(&lint_path).expect("read lint.kcats");
        let rendered = SUBVERSE_MODULE_TEMPLATE
            .replace("__PEER_ASSOC__", "[]")
            .replace("__SELF_ROOT__", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
            .replace("__CONTACTS_SIDS__", "[\"contacts_dummy\"]")
            .replace("__OWN_STREAMS__", "[\"own_dummy\"]")
            .replace("__DH_ASSOC__", "[]");

        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let _ = PlatformConfig::init(
            PathBuf::from("/tmp/lint_dummy.db"),
            Cache::new(cache_dir).expect("cache"),
        );

        for (name, src) in [
            ("subverse.kcats", rendered.as_str()),
            ("notify.kcats", NOTIFY_MODULE_SRC),
            ("chat_weaver.kcats", DEFAULT_CHAT_WEAVER_SRC.trim()),
        ] {
            let mut env = Environment::default();
            env.stack.push_front(src.to_string().fit());
            serialize::parse_input(&mut env, "read".to_string()).expect("parse module read");
            let mut env = block_on_tokio(axiom::eval(env));
            env.stack.push_front(lint_src.clone().fit());
            serialize::parse_input(&mut env, "read ▶️".to_string()).expect("parse lint eval");
            let mut done = block_on_tokio(axiom::eval(env));
            let top = done.stack.pop_front().expect("linter output on stack");
            assert_eq!(
                top,
                false.fit(),
                "{name} failed corpus/lint.kcats idiom linter: {}",
                top.emit()
            );
        }
    }

    fn provision_via_onboarding(
        cache_dir: &Path,
        schemas_dir: &Path,
        db_path: &Path,
        ks: Arc<Mutex<HashMap<String, Vec<u8>>>>,
        dev_name: &str,
        display_name: &str,
        bio: &str,
    ) -> (Arc<SubverseNode>, String) {
        let node = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            dev_name.to_string(),
            Arc::new(SharedKeystoreHost { store: ks }),
        );
        let st = node.onboarding_status();
        for i in 0..st.entropy_target {
            let _ = node.record_user_entropy(
                format!("test-entropy-{dev_name}-{i}").into_bytes(),
                100_000 + (i as u64) * 4_999,
            );
        }
        assert!(node.generate_onboarding_seed().ok);
        let (words, qa, qb) = match node.onboarding_status().stage {
            OnboardingStage::AwaitingBackup {
                words,
                quiz_index_a,
                quiz_index_b,
            } => (words, quiz_index_a as usize, quiz_index_b as usize),
            other => panic!("expected AwaitingBackup, got {other:?}"),
        };
        let phrase = words.join(" ");
        assert!(node.confirm_seed_backup(words[qa].clone(), words[qb].clone()).ok);
        assert!(
            node.complete_profile_setup(
                display_name.to_string(),
                bio.to_string(),
                Vec::new(),
                None,
                None,
            )
            .ok
        );
        assert_eq!(node.onboarding_status().stage, OnboardingStage::Ready);
        (node, phrase)
    }

    #[test]
    fn qr_device_pairing_2hop_delegation_offline_dual_write_and_lazy_dm_sync() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_pair_hub_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_pair_phone_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_pair_laptop_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_pair_bob_{unique_ns}.db"));

        let ks_phone = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (phone, _phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Alice Phone",
            "Alice",
            "Phone bio",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );
        let laptop = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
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

        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr.clone()).ok);

        introduce_via_qr(&phone, &bob, "Bob", "Alice", true);
        let alice_root = phone.public_identity().address;
        let bob_root = bob.public_identity().address;
        let bob_wid = format!("peer:{}", &bob_root[..16.min(bob_root.len())]);
        let alice_wid = format!("peer:{}", &alice_root[..16.min(alice_root.len())]);

        phone.send_to_weave(bob_wid.clone(), "From Phone before pairing".to_string());
        let mut bob_got_initial = false;
        for _ in 0..40 {
            if bob.weave_items(alice_wid.clone()).len() == 1 {
                bob_got_initial = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_got_initial, "Bob should receive initial DM from Phone");

        // Local QR Pairing (2-hop delegation Root -> Phone -> Laptop, zero cold seed!)
        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            laptop.start_pair_new_device()
        else {
            panic!("expected laptop WaitingForExistingDevice");
        };
        let scan_res = phone.submit_scanned_pair_qr(qr_payload);
        assert!(scan_res.ok, "submit_scanned_pair_qr failed: {:?}", scan_res.error_message);

        let mut laptop_sas = None;
        let mut phone_sess = None;
        for _ in 0..50 {
            if let PairDeviceStage::Confirming {
                sas_emoji,
                sas_code,
                is_authorizer: false,
                ..
            } = laptop.device_pair_status()
            {
                laptop_sas = Some((sas_emoji, sas_code));
            }
            if let PairDeviceStage::Confirming {
                session_id,
                sas_emoji,
                sas_code,
                is_authorizer: true,
                ..
            } = phone.device_pair_status()
            {
                phone_sess = Some((session_id, sas_emoji, sas_code));
            }
            if laptop_sas.is_some() && phone_sess.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let (l_em, l_code) = laptop_sas.expect("Laptop Confirming");
        let (p_sid, p_em, p_code) = phone_sess.expect("Phone Confirming");
        assert_eq!((l_em, l_code), (p_em, p_code), "Pairing SAS must match symmetrically");

        let conf = phone.confirm_device_pairing(p_sid);
        assert!(conf.ok, "confirm_device_pairing failed: {:?}", conf.error_message);

        let mut laptop_paired = false;
        for _ in 0..60 {
            let st = laptop.device_pair_status();
            let onb = laptop.onboarding_status().stage;
            if matches!(st, PairDeviceStage::Completed { hop_depth: 2, .. })
                && onb == OnboardingStage::Ready
                && laptop.weave_items(bob_wid.clone()).len() == 1
            {
                laptop_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            laptop_paired,
            "Laptop failed to complete 2-hop pairing & hydrate Phone's weaves; pair={:?} onb={:?} weaves={:?}",
            laptop.device_pair_status(),
            laptop.onboarding_status().stage,
            laptop.weaves()
        );
        assert_eq!(laptop.public_identity().address, alice_root);
        let l_info = laptop.device_delegation_info();
        assert_eq!(l_info.hop_depth, 2);
        assert!(l_info.can_upgrade_to_direct);
        let p_keys = phone.keys_snapshot();
        let l_keys = laptop.keys_snapshot();
        assert_ne!(l_keys.device_slot_hex, p_keys.device_slot_hex);

        // Verify Phone's hot working_sk NEVER entered Laptop's keystore
        let laptop_drawer_json = String::from_utf8(
            ks_laptop
                .lock()
                .unwrap()
                .get("drawer_bundle_v1")
                .cloned()
                .expect("laptop keystore"),
        )
        .unwrap();
        assert!(!laptop_drawer_json.contains(&hex::encode(p_keys.author_sk)));
        assert!(!laptop_drawer_json.contains(&encode_b64(&p_keys.author_sk)));

        // Restart Phone, Laptop, and Bob completely offline to prove concurrent offline dual-write
        // writes onto distinct device-scoped streams (`dm_out(phone_slot)` vs `dm_out(laptop_slot)`),
        // then reconnect and verify Bob lazily discovers Laptop's DM slot in 1 weave!
        drop(phone);
        drop(laptop);
        drop(bob);
        std::thread::sleep(Duration::from_millis(200));

        let phone2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Alice Phone".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_phone),
            }),
        );
        let laptop2 = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
        );
        let bob2 = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );

        let p_dm_sid = phone2.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        let l_dm_sid = laptop2.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        assert_ne!(p_dm_sid, l_dm_sid, "Phone & Laptop must use distinct per-device DM streams");

        // Concurrent offline writes on BOTH devices!
        phone2.send_to_weave(bob_wid.clone(), "Offline from Phone".to_string());
        laptop2.send_to_weave(bob_wid.clone(), "Offline from Laptop".to_string());

        // Reconnect all 3 nodes to Hub; Bob must lazily discover Laptop's DM slot and see all 3!
        assert!(phone2.connect_relay(hub_addr.clone()).ok);
        assert!(laptop2.connect_relay(hub_addr.clone()).ok);
        assert!(bob2.connect_relay(hub_addr).ok);

        let mut converged = false;
        for _ in 0..70 {
            let b_cnt = bob2.weave_items(alice_wid.clone()).len();
            let p_cnt = phone2.weave_items(bob_wid.clone()).len();
            let l_cnt = laptop2.weave_items(bob_wid.clone()).len();
            if b_cnt == 3 && p_cnt == 3 && l_cnt == 3 {
                converged = true;
                break;
            }
            if b_cnt < 3 || p_cnt < 3 || l_cnt < 3 {
                block_on_tokio(async {
                    poll_peer_dm_slots_async(&bob2).await;
                    poll_peer_dm_slots_async(&phone2).await;
                    poll_peer_dm_slots_async(&laptop2).await;
                });
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            converged,
            "Expected all 3 nodes to converge to 3 DMs across 2 sending devices: bob={} phone={} laptop={}",
            bob2.weave_items(alice_wid.clone()).len(),
            phone2.weave_items(bob_wid.clone()).len(),
            laptop2.weave_items(bob_wid.clone()).len()
        );

        // Verify wire messages never leak device names (`author_name` omitted on wire, random 128-bit `msg_id`)
        // and peers see identical resolved sender identity ("Alice") regardless of which device sent!
        for sid in [&p_dm_sid, &l_dm_sid] {
            let (raw_msgs, _) = read_stream_with_frontier(&db_bob, sid);
            for raw in &raw_msgs {
                if let Some(e) = extract_assoc_entries(raw) {
                    if e.get("type").and_then(item_as_str).as_deref() == Some("Message") {
                        assert!(
                            !e.contains_key("author_name"),
                            "Wire Message must omit author_name/device_name; got {e:?}"
                        );
                        let mid = e.get("id").and_then(item_as_str).unwrap_or_default();
                        assert!(
                            mid.starts_with("msg_")
                                && mid.len() == 36
                                && mid[4..].bytes().all(|b| b.is_ascii_hexdigit()),
                            "Wire msg_id must be random 128-bit hex (no stream prefix/seq/ts); got {mid:?}"
                        );
                    }
                }
                let emitted = raw.emit();
                assert!(!emitted.contains("Alice Phone") && !emitted.contains("Alice Laptop"));
            }
        }
        // Revocation-only public root stream: ZERO DelegatedKey nodes exist on Alice's public root stream!
        for store_path in [&db_bob, &db_phone] {
            let root_nodes = kcats_db::open_shared_store(store_path)
                .unwrap()
                .lock()
                .unwrap()
                .list_live_nodes(&alice_root)
                .unwrap();
            assert!(
                root_nodes.iter().all(|n| n.node_type != "DelegatedKey"),
                "Public root stream must not publish DelegatedKey allow-lists; found {:?}",
                root_nodes
                    .iter()
                    .filter(|n| n.node_type == "DelegatedKey")
                    .collect::<Vec<_>>()
            );
        }
        // Private Vault device inventory is synced across Alice's own devices!
        let mut vault_synced = false;
        for _ in 0..40 {
            let pd = phone2.known_devices();
            let ld = laptop2.known_devices();
            if pd.len() == 2
                && ld.len() == 2
                && pd.iter().any(|d| d.device_name == "Alice Phone")
                && pd.iter().any(|d| d.device_name == "Alice Laptop")
                && ld.iter().any(|d| d.device_name == "Alice Phone")
                && ld.iter().any(|d| d.device_name == "Alice Laptop")
            {
                vault_synced = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            vault_synced,
            "Phone and Laptop must share private VaultDevice records; phone={:?} laptop={:?}",
            phone2.known_devices(),
            laptop2.known_devices()
        );
        // Minimal public profile slots: only Phone edited its profile, so Laptop's slot is NOT in subverse-profile-slots-v1
        let pub_prof_slots = block_on_tokio(dht_get_bytes_async(
            &hub_peer,
            &profile_slots_dht_key(&p_keys.root_id_bytes),
        ))
        .and_then(|b| serde_json::from_slice::<DhtSlotListV1>(&b).ok())
        .map(|v| v.slots)
        .unwrap_or_default();
        assert!(pub_prof_slots.contains(&p_keys.device_slot_hex));
        assert!(
            !pub_prof_slots.contains(&l_keys.device_slot_hex),
            "Device that never edited profile must not leak into subverse-profile-slots-v1: {pub_prof_slots:?}"
        );
        for w_item in bob2.weave_items(alice_wid) {
            match &w_item.content.nodes[w_item.content.root as usize].kind {
                UiKind::Message {
                    is_own,
                    author_name,
                    ..
                } => {
                    assert!(!*is_own);
                    assert_eq!(
                        author_name, "Alice",
                        "Bob must see unified 'Alice' author regardless of Phone vs Laptop"
                    );
                }
                other => panic!("expected UiKind::Message on Bob's weave, got {other:?}"),
            }
        }
        for peer_node in [&phone2, &laptop2] {
            for w_item in peer_node.weave_items(bob_wid.clone()) {
                match &w_item.content.nodes[w_item.content.root as usize].kind {
                    UiKind::Message { is_own, .. } => {
                        assert!(*is_own, "own message sent from any device must render is_own=true");
                    }
                    other => panic!("expected UiKind::Message on own weave, got {other:?}"),
                }
            }
            let summary = peer_node
                .weaves()
                .into_iter()
                .find(|w| w.weave_id == bob_wid)
                .expect("Bob weave summary");
            assert!(
                !summary.preview.contains("Alice Phone")
                    && !summary.preview.contains("Alice Laptop")
            );
        }

        // Retroactive fix check: even a legacy wire message stamped with "Google Pixel 10 Pro XL"
        // resolves to authoritative contact/profile name "Alice" via author_id!
        let legacy_leaked_msg = make_message_item(
            &alice_root,
            "Google Pixel 10 Pro XL",
            now_epoch_ms(),
            "old msg".to_string().fit(),
        );
        let db_names = load_subverse_identity_names(&db_bob);
        let resolved_tree = {
            let mut bg = bob2.inner.lock().unwrap();
            let local_ids = local_identity_list(&bg);
            let author_names = build_known_author_names(db_names, &bg);
            let SessionInner {
                ref mut handles,
                ref mut next_handle_seq,
                ref handoff_labels,
                ref intro_statuses,
                ..
            } = *bg;
            let mut builder = ArenaBuilder {
                db_path: &db_bob,
                nodes: Vec::new(),
                handle_registry: handles,
                next_handle_seq,
                stack_items: &[],
                handoff_labels,
                local_identities: &local_ids,
                author_names: &author_names,
                intro_statuses,
                relation_counts: &HashMap::new(),
                shallow_drilldown: false,
                is_tos_slot: false,
                subverse_ns: None,
            };
            builder.build_tree(&legacy_leaked_msg, false)
        };
        match &resolved_tree.nodes[resolved_tree.root as usize].kind {
            UiKind::Message {
                is_own,
                author_name,
                ..
            } => {
                assert!(!*is_own);
                assert_eq!(author_name, "Alice");
            }
            other => panic!("expected UiKind::Message, got {other:?}"),
        }

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn stolen_phone_revocation_and_1hop_mnemonic_upgrade_preserves_laptop_streams() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_rev_hub_{unique_ns}.db"));
        let db_phone = std::env::temp_dir().join(format!("subverse_rev_phone_{unique_ns}.db"));
        let db_laptop = std::env::temp_dir().join(format!("subverse_rev_laptop_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_rev_bob_{unique_ns}.db"));

        let ks_phone = Arc::new(Mutex::new(HashMap::new()));
        let ks_laptop = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (phone, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Alice Phone",
            "Alice",
            "",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
        );
        let laptop = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_laptop.to_string_lossy().to_string(),
            "Alice Laptop".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_laptop),
            }),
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

        assert!(phone.connect_relay(hub_addr.clone()).ok);
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        assert!(laptop.connect_relay(hub_addr).ok);
        introduce_via_qr(&phone, &bob, "Bob", "Alice", true);

        let alice_root = phone.public_identity().address;
        let bob_root = bob.public_identity().address;
        let bob_wid = format!("peer:{}", &bob_root[..16.min(bob_root.len())]);
        let alice_wid = format!("peer:{}", &alice_root[..16.min(alice_root.len())]);

        let PairDeviceStage::WaitingForExistingDevice { qr_payload, .. } =
            laptop.start_pair_new_device()
        else {
            panic!("expected WaitingForExistingDevice");
        };
        assert!(phone.submit_scanned_pair_qr(qr_payload).ok);
        let mut p_sid = None;
        for _ in 0..100 {
            if let PairDeviceStage::Confirming {
                session_id,
                is_authorizer: true,
                ..
            } = phone.device_pair_status()
            {
                p_sid = Some(session_id);
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(phone.confirm_device_pairing(p_sid.expect("phone Confirming")).ok);

        let mut laptop_paired = false;
        for _ in 0..120 {
            if matches!(
                laptop.device_pair_status(),
                PairDeviceStage::Completed { .. }
            ) && laptop.weaves().iter().any(|w| w.weave_id == bob_wid)
            {
                laptop_paired = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        assert!(
            laptop_paired,
            "Laptop failed to complete pairing & hydrate Bob weave; status={:?}, weaves={:?}",
            laptop.device_pair_status(),
            laptop.weaves()
        );

        let phone_info = phone.device_delegation_info();
        let laptop_keys_before = laptop.keys_snapshot();
        let laptop_dm_sid_before = laptop.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();

        // Laptop sends msg 1 on its 2-hop stream; verify Bob receives it.
        laptop.send_to_weave(bob_wid.clone(), "Laptop msg 1".to_string());
        let mut bob_got_1 = false;
        for _ in 0..100 {
            if bob.weave_items(alice_wid.clone()).len() == 1 {
                bob_got_1 = true;
                break;
            }
            block_on_tokio(poll_peer_dm_slots_async(&bob));
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_got_1, "Bob must receive Laptop msg 1 before upgrade/revocation");

        // Upgrade Laptop in-place from 2-hop -> 1-hop direct root delegation using mnemonic!
        let upg = laptop.upgrade_delegation_with_mnemonic(phrase.clone(), String::new());
        assert!(upg.ok, "upgrade_delegation_with_mnemonic failed: {:?}", upg.error_message);
        let l_info_after = laptop.device_delegation_info();
        assert_eq!(l_info_after.hop_depth, 1);
        assert!(!l_info_after.can_upgrade_to_direct);
        let laptop_keys_after = laptop.keys_snapshot();
        assert_eq!(laptop_keys_after.device_slot_hex, laptop_keys_before.device_slot_hex);
        assert_eq!(laptop_keys_after.child_hash, laptop_keys_before.child_hash);
        let laptop_dm_sid_after = laptop.inner.lock().unwrap().weaves[&bob_wid].output_caps[0]
            .stream_id
            .clone();
        assert_eq!(laptop_dm_sid_after, laptop_dm_sid_before);

        // Revoke stolen Phone using mnemonic!
        let rev = laptop.revoke_device_with_mnemonic(
            phrase,
            String::new(),
            phone_info.child_hash_b64,
            Some("stolen".to_string()),
        );
        assert!(rev.ok, "revoke_device_with_mnemonic failed: {:?}", rev.error_message);

        // Wait until Bob syncs the root revocation
        let alice_root_bytes = laptop_keys_after.root_id_bytes;
        let phone_child_hash = phone.keys_snapshot().child_hash;
        let mut bob_saw_revocation = false;
        for _ in 0..100 {
            let is_rev = kcats_db::open_shared_store(&db_bob)
                .ok()
                .and_then(|s| {
                    s.lock().ok().and_then(|st| {
                        let p = st.is_key_revoked(&alice_root_bytes, &phone_child_hash).ok()?;
                        let l = st
                            .is_key_revoked(&alice_root_bytes, &laptop_keys_after.child_hash)
                            .ok()?;
                        Some(p && !l)
                    })
                })
                .unwrap_or(false);
            if is_rev {
                bob_saw_revocation = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(bob_saw_revocation, "Bob must observe Phone revoked and Laptop active");

        // Stolen Phone tries to append a rogue DM, while upgraded Laptop appends msg 2 on its SAME stream!
        phone.send_to_weave(bob_wid.clone(), "Rogue stolen phone msg".to_string());
        laptop.send_to_weave(bob_wid, "Laptop msg 2 post-revocation".to_string());

        let mut bob_got_2 = false;
        for _ in 0..100 {
            let texts: Vec<String> = bob
                .weave_items(alice_wid.clone())
                .into_iter()
                .map(|it| format!("{:?}", it.content))
                .collect();
            assert!(
                !texts.iter().any(|t| t.contains("Rogue stolen phone msg")),
                "Revoked Phone's new chunks MUST be rejected by Bob; got {texts:?}"
            );
            if texts.iter().any(|t| t.contains("Laptop msg 2 post-revocation")) {
                bob_got_2 = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            bob_got_2,
            "Upgraded 1-hop Laptop's msg 2 on existing stream MUST still be accepted after Phone revocation"
        );

        // Verify ZERO DelegatedKey nodes were ever published onto Alice's public root stream!
        let bob_root_nodes = kcats_db::open_shared_store(&db_bob)
            .unwrap()
            .lock()
            .unwrap()
            .list_live_nodes(&alice_root)
            .unwrap();
        assert!(
            bob_root_nodes.iter().all(|n| n.node_type != "DelegatedKey"),
            "Public root stream must remain revocation-only (no DelegatedKey nodes)"
        );

        // Verify private Vault device list on Laptop shows Phone revoked and Laptop active!
        let l_devs = laptop.known_devices();
        assert!(
            l_devs
                .iter()
                .any(|d| d.child_hash_b64 == encode_b64(&phone_child_hash) && d.is_revoked),
            "Laptop's Vault device list must show stolen Phone as revoked; got {l_devs:?}"
        );
        assert!(
            l_devs
                .iter()
                .any(|d| d.is_current_device && !d.is_revoked && d.hop_depth == 1),
            "Laptop's Vault device list must show Laptop active at hop_depth=1; got {l_devs:?}"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn true_seed_only_disaster_recovery_mints_new_slot_and_restores_without_forking() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_dr_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_dr_a_{unique_ns}.db"));
        let db_b_rec = std::env::temp_dir().join(format!("subverse_dr_b_rec_{unique_ns}.db"));
        let db_bob = std::env::temp_dir().join(format!("subverse_dr_bob_{unique_ns}.db"));

        let ks_a = Arc::new(Mutex::new(HashMap::new()));
        let ks_rec = Arc::new(Mutex::new(HashMap::new()));
        let ks_bob = Arc::new(Mutex::new(HashMap::new()));

        let (node_a, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_a,
            Arc::clone(&ks_a),
            "Original Phone A",
            "Alice Disaster",
            "Recovered bio",
        );
        let bob = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_bob.to_string_lossy().to_string(),
            "Bob".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_bob),
            }),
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
        assert!(bob.connect_relay(hub_addr.clone()).ok);
        node_a.set_shipping_address("77 Disaster Recovery Rd".to_string());
        introduce_via_qr(&node_a, &bob, "Bob", "Alice Disaster", true);

        let a_root = node_a.public_identity().address;
        let b_root = bob.public_identity().address;
        let peer_wid = format!("peer:{}", &b_root[..16.min(b_root.len())]);
        let a_keys = node_a.keys_snapshot();
        let slot_a = a_keys.device_slot_hex.clone();

        node_a.send_to_weave(peer_wid.clone(), "DM before total wipe".to_string());
        assert!(node_a.eval_kcats("workspace".to_string(), r#""party" join-room"#.to_string()).ok);
        node_a.drop_slot(0);
        node_a.send_to_weave("party".to_string(), "Party before total wipe".to_string());

        // Push manifest & profile slots and mirror blind encrypted Vault/role/weave/profile chunks to Hub!
        block_on_tokio(async {
            sync_device_manifest_async(&node_a).await;
            sync_profile_slots_async(&node_a).await;
        });

        let root_sync = assoc::Association::derive_iter([
            (fit!("id"), a_root.clone().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), root_sync).into_future());

        let prof_sid_a = derive_profile_stream_id_for_slot(&a_keys.root_id_bytes, &slot_a);
        let prof_ts = stream_tree_size_in_store(&db_a, &prof_sid_a).max(1);
        let prof_sync = assoc::Association::derive_iter([
            (fit!("id"), prof_sid_a.fit()),
            (fit!("pubkey"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("root-id"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), a_keys.root_id_bytes.to_vec().fit()),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(prof_ts as i64)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), prof_sync).into_future());

        let mut blind_caps: Vec<(String, [u8; 32], Option<[u8; 32]>, u64)> = Vec::new();
        blind_caps.push((
            a_keys.vault_cap.stream_id.clone(),
            a_keys.vault_cap.pubkey,
            a_keys.vault_cap.script_auth.as_ref().map(|(_, _, r)| *r),
            stream_tree_size_in_store(&db_a, &a_keys.vault_cap.stream_id).max(1),
        ));
        {
            let g = node_a.inner.lock().unwrap();
            for role in ["settings", "weaves", "contacts"] {
                if let Some(cap) = g.role_caps.get(role) {
                    let ts = stream_tree_size_in_store(&db_a, &cap.stream_id);
                    if ts > 0 {
                        blind_caps.push((
                            cap.stream_id.clone(),
                            cap.pubkey,
                            cap.script_auth.as_ref().map(|(_, _, r)| *r),
                            ts,
                        ));
                    }
                }
            }
            for wid in [&peer_wid, &"party".to_string()] {
                if let Some(w) = g.weaves.get(wid) {
                    for icap in &w.input_caps {
                        let ts = stream_tree_size_in_store(&db_a, &icap.stream_id);
                        if ts > 0 {
                            blind_caps.push((
                                icap.stream_id.clone(),
                                icap.pubkey,
                                icap.script_hash,
                                ts,
                            ));
                        }
                    }
                }
            }
        }
        for (sid, pk, sh_opt, min_ts) in &blind_caps {
            let mut pairs = vec![
                (fit!("id"), sid.clone().fit()),
                (fit!("pubkey"), pk.to_vec().fit()),
                (fit!("encrypted"), true.fit()),
                (fit!("share"), true.fit()),
                (fit!("min-tree-size"), Item::Int(*min_ts as i64)),
                (fit!("timeout-ms"), Item::Int(2500)),
            ];
            if let Some(sh) = sh_opt {
                pairs.push((fit!("script-hash"), sh.to_vec().fit()));
                pairs.push((fit!("root-id"), sh.to_vec().fit()));
            }
            let _ = block_on_tokio(
                kcats_p2p::stream_sync(hub_peer.clone(), assoc::Association::derive_iter(pairs).fit())
                    .into_future(),
            );
        }

        // Destroy original device A + Bob completely so ONLY Hub + 12 words remain!
        drop(node_a);
        drop(bob);
        std::thread::sleep(Duration::from_millis(180));

        // Fresh empty device B restores with ONLY the 12-word phrase and connects to Hub!
        let recovered = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b_rec.to_string_lossy().to_string(),
            "Fresh Device B".to_string(),
            Arc::new(SharedKeystoreHost {
                store: Arc::clone(&ks_rec),
            }),
        );
        let rest = recovered.restore_from_mnemonic(phrase, String::new());
        assert!(rest.ok, "restore_from_mnemonic failed: {:?}", rest.error_message);
        assert_eq!(recovered.public_identity().address, a_root);
        let slot_rec = recovered.keys_snapshot().device_slot_hex;
        assert_ne!(
            slot_rec, slot_a,
            "True seed-only disaster recovery MUST mint a fresh device slot to prevent stream forks"
        );

        assert!(recovered.connect_relay(hub_addr).ok);

        let mut recovered_ok = false;
        for _ in 0..55 {
            let d_info = recovered.keys_snapshot();
            let weaves = recovered.weaves();
            let has_dm = weaves.iter().any(|w| w.weave_id == peer_wid);
            let has_party = weaves.iter().any(|w| w.weave_id == "party");
            let dm_cnt = recovered.weave_items(peer_wid.clone()).len();
            let party_cnt = recovered.weave_items("party".to_string()).len();
            let name = recovered.public_identity().display_name;
            if d_info.known_device_slots.contains(&slot_a)
                && d_info.known_device_slots.contains(&slot_rec)
                && recovered.shipping_address() == "77 Disaster Recovery Rd"
                && has_dm
                && has_party
                && dm_cnt == 1
                && party_cnt == 1
                && name == "Alice Disaster"
            {
                recovered_ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(140));
        }
        assert!(
            recovered_ok,
            "Seed-only recovery failed to discover old slot & hydrate history: slots={:?} name={:?} shipping={:?} weaves={:?} dm={} party={}",
            recovered.keys_snapshot().known_device_slots,
            recovered.public_identity().display_name,
            recovered.shipping_address(),
            recovered.weaves(),
            recovered.weave_items(peer_wid.clone()).len(),
            recovered.weave_items("party".to_string()).len(),
        );

        // Appending on recovered device B uses its OWN fresh slot without forking A's party stream!
        let rec_party_out = recovered.inner.lock().unwrap().weaves["party"].output_caps[0]
            .stream_id
            .clone();
        recovered.send_to_weave("party".to_string(), "New msg from B after wipe".to_string());
        let mut party_appended = false;
        for _ in 0..35 {
            if recovered.weave_items("party".to_string()).len() == 2 {
                party_appended = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            party_appended,
            "Recovered device B should append new party msg onto its own fresh slot stream (got {})",
            recovered.weave_items("party".to_string()).len()
        );
        assert!(
            recovered.inner.lock().unwrap().weaves["party"]
                .input_caps
                .iter()
                .any(|c| c.stream_id != rec_party_out),
            "Party weave should keep old device A's stream read-only while writing to fresh device B stream"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn deniable_cross_persona_identity_link_verifies_persists_edge_and_rejects_forgery() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let _ = PlatformConfig::init(
            PathBuf::from("/tmp/subverse_link_kcats_dummy.db"),
            Cache::new(cache_dir.clone()).expect("cache"),
        );

        // 1. Verify Rust `compute_dh_link_proof` matches `kcats` stdlib `dh-link-proof` / `dh-link-verify` byte-for-byte!
        let (a_sk_demo, a_pk_demo) = dh_keypair_from_seed(b"alice-main-cross-demo");
        let (j_sk_demo, j_pk_demo) = dh_keypair_from_seed(b"joe-shop-cross-demo");
        let rust_tag =
            intro::compute_dh_link_proof(&a_sk_demo, &j_pk_demo, "anon-id", "main-id", "joe-id");
        let a_kp_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("public"), a_pk_demo.to_vec().fit()),
            (fit!("secret"), a_sk_demo.to_vec().fit()),
        ])
        .fit();
        let j_pub_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("public"), j_pk_demo.to_vec().fit()),
        ])
        .fit();
        let mut env = Environment::default();
        env.stack.push_front(a_kp_item);
        env.stack.push_front(j_pub_item);
        env.stack.push_front("main-id".to_string().fit());
        env.stack.push_front("anon-id".to_string().fit());
        env.stack.push_front("joe-id".to_string().fit());
        serialize::parse_input(&mut env, "dh-link-proof".to_string()).expect("parse dh-link-proof");
        let mut out_env = block_on_tokio(axiom::eval(env));
        let kcats_tag = match out_env.stack.pop_front() {
            Some(Item::Bytes(b)) => b.to_vec(),
            other => panic!("expected Bytes from dh-link-proof, got {other:?}"),
        };
        assert_eq!(kcats_tag.as_slice(), &rust_tag, "Rust and kcats dh-link-proof MUST match byte-for-byte");

        let a_pub_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("public"), a_pk_demo.to_vec().fit()),
        ])
        .fit();
        let j_kp_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("dh-key")),
            (fit!("public"), j_pk_demo.to_vec().fit()),
            (fit!("secret"), j_sk_demo.to_vec().fit()),
        ])
        .fit();
        let mut venv = Environment::default();
        venv.stack.push_front(j_kp_item);
        venv.stack.push_front(a_pub_item);
        venv.stack.push_front("main-id".to_string().fit());
        venv.stack.push_front("anon-id".to_string().fit());
        venv.stack.push_front("joe-id".to_string().fit());
        venv.stack.push_front(rust_tag.to_vec().fit());
        serialize::parse_input(&mut venv, "dh-link-verify".to_string()).expect("parse dh-link-verify");
        let mut vdone = block_on_tokio(axiom::eval(venv));
        assert_eq!(vdone.stack.pop_front(), Some(true.fit()));

        // 2. Live Subverse P2P nodes: AliceMain, AnonAlice, Joe, Eve
        let hub_db = std::env::temp_dir().join(format!("subverse_lnk_hub_{unique_ns}.db"));
        let db_main = std::env::temp_dir().join(format!("subverse_lnk_main_{unique_ns}.db"));
        let db_anon = std::env::temp_dir().join(format!("subverse_lnk_anon_{unique_ns}.db"));
        let db_joe = std::env::temp_dir().join(format!("subverse_lnk_joe_{unique_ns}.db"));
        let db_eve = std::env::temp_dir().join(format!("subverse_lnk_eve_{unique_ns}.db"));

        let alice_main = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_main.to_string_lossy().to_string(),
            "Alice Main".to_string(),
            Arc::new(MockHost),
        );
        let anon_alice = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_anon.to_string_lossy().to_string(),
            "Anon Shopper".to_string(),
            Arc::new(MockHost),
        );
        let joe = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_joe.to_string_lossy().to_string(),
            "Joe".to_string(),
            Arc::new(MockHost),
        );
        let eve = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_eve.to_string_lossy().to_string(),
            "Eve".to_string(),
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

        assert!(alice_main.connect_relay(hub_addr.clone()).ok);
        assert!(anon_alice.connect_relay(hub_addr.clone()).ok);
        assert!(joe.connect_relay(hub_addr.clone()).ok);
        assert!(eve.connect_relay(hub_addr).ok);

        // Mirror AliceMain's public root stream onto Hub so Joe can look up AliceMain's DH key on demand!
        let main_keys = alice_main.keys_snapshot();
        let main_root_sync = assoc::Association::derive_iter([
            (fit!("id"), main_keys.root_address.clone().fit()),
            (fit!("root-id"), main_keys.root_id_bytes.to_vec().fit()),
            (fit!("script-hash"), main_keys.root_id_bytes.to_vec().fit()),
            (fit!("kind"), fit!("root")),
            (fit!("encrypted"), false.fit()),
            (fit!("share"), true.fit()),
            (fit!("min-tree-size"), Item::Int(1)),
            (fit!("timeout-ms"), Item::Int(2000)),
        ])
        .fit();
        let _ = block_on_tokio(kcats_p2p::stream_sync(hub_peer.clone(), main_root_sync).into_future());

        // AnonAlice <-> Joe and Eve <-> Joe introduce via QR
        introduce_via_qr(&anon_alice, &joe, "Joe", "Anon Shopper", true);
        introduce_via_qr(&eve, &joe, "Joe", "Eve", true);

        let anon_root = anon_alice.public_identity().address;
        let joe_root = joe.public_identity().address;
        let eve_root = eve.public_identity().address;
        let joe_wid_on_anon = format!("peer:{}", &joe_root[..16.min(joe_root.len())]);
        let joe_wid_on_eve = format!("peer:{}", &joe_root[..16.min(joe_root.len())]);

        // AnonAlice sends valid deniable cross-persona link to Joe
        let res = anon_alice.send_identity_link(
            joe_wid_on_anon,
            main_keys.root_address.clone(),
            main_keys.dh_secret.to_vec(),
        );
        assert!(res.ok, "send_identity_link failed: {:?}", res.error_message);

        let mut link_verified = false;
        for _ in 0..50 {
            let links = joe.linked_identities();
            if links
                .iter()
                .any(|l| l.source_address == anon_root && l.target_address == main_keys.root_address)
                && links
                    .iter()
                    .any(|l| l.source_address == main_keys.root_address && l.target_address == anon_root)
            {
                link_verified = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        assert!(
            link_verified,
            "Joe must verify & persist bidirectional :same_actor_as edges; got {:?}",
            joe.linked_identities()
        );

        let qres = joe.eval_kcats("workspace".to_string(), "linked-identities 📏".to_string());
        assert!(qres.ok, "linked-identities query failed: {:?}", qres.error_message);
        let q_len = joe.stack_strip()[0].summary.parse::<usize>().unwrap_or(0);
        assert!(q_len >= 2, "expected >= 2 bidirectional linked-identities rows, got {q_len}");
        joe.drop_slot(0);

        // Deniability property: Joe can compute the identical proof using Joe's own secret + AliceMain's public DH key,
        // so third parties have zero cryptographic certainty Joe didn't fabricate it!
        let joe_keys = joe.keys_snapshot();
        let intercepted_proof = intro::compute_dh_link_proof(
            &main_keys.dh_secret,
            &joe_keys.dh_public,
            &anon_root,
            &main_keys.root_address,
            &joe_root,
        );
        let joe_forgeable = intro::compute_dh_link_proof(
            &joe_keys.dh_secret,
            &main_keys.dh_public,
            &anon_root,
            &main_keys.root_address,
            &joe_root,
        );
        assert_eq!(joe_forgeable, intercepted_proof);

        // Replay / stream-ownership / target-scoping rejection:
        // 1. Eve replays the exact `intercepted_proof` claiming `current_address = anon_root` in Eve's stream
        // 2. Eve replays `intercepted_proof` claiming `current_address = eve_root` -> wrong proof/stream
        {
            let eve_keys = eve.keys_snapshot();
            let mut writes = Vec::new();
            let eve_pa = {
                let mut g = eve.inner.lock().unwrap();
                for (cid, proof_vec) in [
                    (anon_root.clone(), intercepted_proof.to_vec()),
                    (eve_root.clone(), intercepted_proof.to_vec()),
                ] {
                    let link_item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("IdentityLinkProof")),
                        (fit!("id"), format!("forged_{cid}").fit()),
                        (fit!("current_address"), cid.fit()),
                        (fit!("linked_address"), main_keys.root_address.clone().fit()),
                        (fit!("peer_address"), joe_root.clone().fit()),
                        (fit!("proof"), proof_vec.fit()),
                        (fit!("sent_at"), Item::Int(now_epoch_ms())),
                    ])
                    .fit();
                    if let Some((out_cap, msg)) =
                        append_outbound_item_to_weave(&db_eve, &mut g, &joe_wid_on_eve, link_item)
                    {
                        writes.push((out_cap, vec![msg]));
                    }
                }
                let _ = &eve_keys;
                g.peer_assoc.clone()
            };
            flush_pending_writes_sync(&eve_pa, writes);
        }

        std::thread::sleep(Duration::from_millis(800));
        let final_links = joe.linked_identities();
        assert!(
            !final_links.iter().any(|l| l.source_address == eve_root || l.target_address == eve_root),
            "Forged/replayed IdentityLinkProof from Eve MUST NEVER be accepted into Joe's Trust Graph; got {final_links:?}"
        );

        let _ = block_on_tokio(kcats_p2p::peer_stop(hub_peer).into_future());
    }

    #[test]
    fn legacy_delegate_auth_upgrade_then_pair_2hop() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_phone = std::env::temp_dir().join(format!("subverse_leg_{unique_ns}.db"));
        let ks_phone = Arc::new(Mutex::new(HashMap::new()));

        let (phone, phrase) = provision_via_onboarding(
            &cache_dir,
            &schemas_dir,
            &db_phone,
            Arc::clone(&ks_phone),
            "Legacy Phone",
            "Alice Legacy",
            "Bio",
        );
        let original_root = phone.public_identity().address;
        let orig_keys = phone.keys_snapshot();
        assert!(orig_keys.supports_chain_delegation);
        drop(phone);

        // Synthesize a legacy `delegate-auth` bundle for the exact same root + working keypairs
        let (words, _) = seed::validate_and_decode_mnemonic_12(&phrase).unwrap();
        let bip39_seed = seed::mnemonic_to_bip39_seed(&words, "");
        let master_seed = seed::master_seed_from_bip39(&*bip39_seed);
        let hierarchy = seed::derive_master_hierarchy(&*master_seed);
        let (root_sk, root_pk) = signing_keypair_from_seed(&*hierarchy.root_sk_seed);
        let root_kp: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("elliptic-curve-key")),
            (fit!("public"), root_pk.to_vec().fit()),
            (fit!("secret"), root_sk.to_vec().fit()),
        ])
        .fit();
        let child_kp: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("elliptic-curve-key")),
            (fit!("public"), orig_keys.author_pk.to_vec().fit()),
            (fit!("secret"), orig_keys.author_sk.to_vec().fit()),
        ])
        .fit();
        let mut lenv = Environment::default();
        lenv.stack.push_front(root_kp);
        lenv.stack.push_front(child_kp);
        serialize::parse_input(&mut lenv, "delegate-auth".to_string()).unwrap();
        let mut ldone = block_on_tokio(axiom::eval(lenv));
        let leg_bundle = ldone.stack.pop_front().unwrap();
        let leg_entries = extract_assoc_entries(&leg_bundle).unwrap();
        let leg_child_hash = extract_bytes_32(leg_entries.get("child-hash").unwrap()).unwrap();
        assert!(!leg_entries.contains_key("wrap-proof"));

        let host = Arc::new(SharedKeystoreHost {
            store: Arc::clone(&ks_phone),
        });
        let host_dyn: Arc<dyn PlatformHost> = host.clone();
        let (mut dr, _) = load_or_migrate_drawer_state(&host_dyn).unwrap();
        dr.deleg_bundle_edn = leg_bundle.emit();
        dr.child_hash = leg_child_hash;
        dr.hop_depth = 1;
        save_drawer_state(&host_dyn, &dr).unwrap();

        let legacy_phone = SubverseNode::new_unprovisioned(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_phone.to_string_lossy().to_string(),
            "Legacy Phone".to_string(),
            host,
        );
        let info_before = legacy_phone.device_delegation_info();
        assert_eq!(info_before.root_address, original_root);
        assert_eq!(info_before.hop_depth, 1);
        assert!(!info_before.supports_chain_delegation);
        assert!(info_before.can_upgrade_to_direct);

        let (laptop_sk, laptop_pk) = signing_keypair_from_seed(&[0x42u8; 32]);
        let pre_upg = build_kcats_chain_grant(&legacy_phone.keys_snapshot().deleg_bundle_edn, &laptop_pk);
        assert!(
            matches!(pre_upg, Err(ref m) if m.contains("legacy 1-hop key")),
            "Legacy delegate-auth must fail with actionable message, got: {pre_upg:?}"
        );

        let upg = legacy_phone.upgrade_delegation_with_mnemonic(phrase, String::new());
        assert!(upg.ok, "Legacy upgrade failed: {:?}", upg.error_message);
        let info_after = legacy_phone.device_delegation_info();
        assert_eq!(info_after.root_address, original_root);
        assert_eq!(info_after.hop_depth, 1);
        assert!(info_after.supports_chain_delegation);
        assert!(!info_after.can_upgrade_to_direct);

        let (grant_edn, _ch, grant_hop) =
            build_kcats_chain_grant(&legacy_phone.keys_snapshot().deleg_bundle_edn, &laptop_pk)
                .expect("Upgraded device must issue 2-hop grant");
        assert_eq!(grant_hop, 2);
        let (_, _, _, laptop_root_id, _, completed_hop) =
            complete_kcats_chain_grant(&grant_edn, &laptop_pk, &laptop_sk)
                .expect("Laptop must complete 2-hop grant");
        assert_eq!(completed_hop, 2);
        assert_eq!(laptop_root_id, legacy_phone.keys_snapshot().root_id_bytes);
    }

    #[test]
    fn should_hold_multicast_lock_respects_wifi_ac_and_foreground() {
        let wifi = NetworkSnapshot {
            online: true,
            metered: false,
            saver: false,
            kind: Some("wifi".to_string()),
        };
        let cellular = NetworkSnapshot {
            online: true,
            metered: false,
            saver: false,
            kind: Some("cellular".to_string()),
        };
        let offline = NetworkSnapshot {
            online: false,
            metered: false,
            saver: false,
            kind: None,
        };
        let ac = PowerSnapshot {
            source: "ac".to_string(),
            level: Some(80),
            charging: true,
            saver: false,
        };
        let bat = PowerSnapshot {
            source: "battery".to_string(),
            level: Some(80),
            charging: false,
            saver: false,
        };
        let bat_saver = PowerSnapshot {
            source: "battery".to_string(),
            level: Some(15),
            charging: false,
            saver: true,
        };

        assert!(!should_hold_multicast_lock(&wifi, &ac, true));
        assert!(is_ac_power_snapshot(&ac));
        assert!(!is_ac_power_snapshot(&bat));
        assert!(!is_ac_power_snapshot(&bat_saver));

        assert!(should_hold_multicast_lock_for(&wifi, &ac, false, true));
        assert!(should_hold_multicast_lock_for(&wifi, &bat, true, true));
        assert!(!should_hold_multicast_lock_for(&wifi, &bat, false, true));
        assert!(!should_hold_multicast_lock_for(&cellular, &ac, true, true));
        assert!(!should_hold_multicast_lock_for(&wifi, &bat_saver, true, true));
        assert!(!should_hold_multicast_lock_for(&offline, &ac, true, true));
    }

    fn boot_ide_test_node(label: &str) -> Arc<SubverseNode> {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db = std::env::temp_dir().join(format!("subverse_{label}_{unique_ns}.db"));
        SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db.to_string_lossy().to_string(),
            format!("IDE {label}"),
            Arc::new(MockHost),
        )
    }

    #[test]
    fn word_suggestions_empty_stack_dict_words_program_detection_and_no_english_chip_labels() {
        let node = boot_ide_test_node("suggestions");

        // 1. Empty stack: `dictionary` ranks near top, modules populated, NO English labels on chips
        let empty_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        assert!(!empty_res.words.is_empty());
        assert!(!empty_res.modules.is_empty());
        for sw in &empty_res.words {
            assert_eq!(
                sw.label, sw.word,
                "SuggestedWord label must equal canonical word (no English names), got {:?} != {:?}",
                sw.label, sw.word
            );
        }
        let dict_pos = empty_res
            .words
            .iter()
            .position(|w| w.word == "dictionary")
            .expect("empty stack must suggest `dictionary`");
        assert_eq!(
            dict_pos, 0,
            "expected `dictionary` to rank #1 on empty stack, got index {dict_pos}: {:?}",
            empty_res.words.iter().take(6).map(|w| &w.word).collect::<Vec<_>>()
        );

        // 2. Dictionary on stack suggests association/sized ops (0-arity producers excluded);
        //    [lingo] + Dictionary boosts `🔍`; [🔍] + Words boosts `🔍`; [🗑️ ✅] + Words boosts `🧲`.
        assert!(node.eval_kcats("workspace".to_string(), "dictionary".to_string()).ok);
        let dict_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let top_dict_words: Vec<&str> = dict_res.words.iter().take(12).map(|w| w.word.as_str()).collect();
        assert!(
            top_dict_words.contains(&"empty") || top_dict_words.contains(&"value") || top_dict_words.contains(&"📏"),
            "Dictionary on stack should surface association/sized ops, got top: {top_dict_words:?}"
        );
        assert!(
            !dict_res.words.iter().any(|w| w.word == "lingo" || w.word == "photos"),
            "0-arity producers must be excluded when stack is non-empty"
        );
        let dict_lookup_res =
            node.suggest_words_for_draft("workspace".to_string(), r#"["lingo"] "#.to_string());
        let top_dict_lookup: Vec<&str> = dict_lookup_res
            .words
            .iter()
            .take(8)
            .map(|w| w.word.as_str())
            .collect();
        assert!(
            top_dict_lookup.contains(&"🔍"),
            "Key-list + Dictionary on stack should rank `🔍` near top, got: {top_dict_lookup:?}"
        );

        // Words at #1 + key list (`[🔍]`) at #0 ranks `🔍` near top; predicate (`[🗑️ ✅]`) at #0 + Words at #1 ranks `🧲`
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ lingo".to_string()).ok);
        let words_res = node.suggest_words_for_draft("workspace".to_string(), "[🔍] ".to_string());
        let top_words_words: Vec<&str> = words_res.words.iter().take(8).map(|w| w.word.as_str()).collect();
        assert!(
            top_words_words.contains(&"🔍"),
            "Key-list + Words on stack should rank `🔍` near top, got top: {top_words_words:?}"
        );
        let filter_res = node.suggest_words_for_draft("workspace".to_string(), "[🗑️ ✅] ".to_string());
        let top_filter_words: Vec<&str> = filter_res.words.iter().take(10).map(|w| w.word.as_str()).collect();
        assert!(
            top_filter_words.contains(&"🧲"),
            "Predicate + Words on stack should rank `🧲` near top, got top: {top_filter_words:?}"
        );

        // 3. `looks_like_program`: data list `[1 2 3]` & assoc pair-list do NOT match `[program]` (`🛡️`); `[1 +]` DOES
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 2 3]".to_string()).ok);
        let data_list_score_shield = {
            let res = node.suggest_words_for_draft("workspace".to_string(), String::new());
            res.words.iter().find(|w| w.word == "🛡️").map(|w| w.score)
        };
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 +]".to_string()).ok);
        let prog_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let prog_score_shield = prog_res.words.iter().find(|w| w.word == "🛡️").map(|w| w.score);
        assert!(
            data_list_score_shield.is_none() && prog_score_shield.unwrap_or(0) >= 40,
            "data list `[1 2 3]` should not surface `[program]` op `🛡️` while `[1 +]` scores high ({prog_score_shield:?} vs {data_list_score_shield:?})"
        );
        assert!(prog_res.words.iter().any(|w| w.word == "▶️"));
        {
            let guard = node.inner.lock().unwrap();
            let prog_list = parse_kcats_literal("[1 +]");
            let data_list = parse_kcats_literal("[1 2 3]");
            let assoc_pair_list = parse_kcats_literal("[[a 1] [b 2]]");
            assert!(word_help::looks_like_program(&prog_list, &guard.env));
            assert!(!word_help::looks_like_program(&data_list, &guard.env));
            assert!(!word_help::looks_like_program(&assoc_pair_list, &guard.env));
        }

        // 4. Draft projection: clear stack, test `"hello" ` and `dictionary lingo `
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        let str_draft = node.suggest_words_for_draft("workspace".to_string(), "\"hello\" ".to_string());
        assert_eq!(
            str_draft.draft_projected_types.first().map(String::as_str),
            Some("string")
        );
        let dict_lingo_draft =
            node.suggest_words_for_draft("workspace".to_string(), "dictionary lingo ".to_string());
        assert_eq!(
            dict_lingo_draft.draft_projected_types.first().map(String::as_str),
            Some("association")
        );
    }

    #[test]
    fn inline_completion_aliases_bridges_and_mru_boost() {
        let node = boot_ide_test_node("completion_mru");

        // 5. Canonical vs English alias match
        let map_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "map".to_string(),
            "[1 2] ".to_string(),
        );
        let tractor = map_hits
            .iter()
            .find(|c| c.word == "🚜")
            .expect("`map` should complete to `🚜` via [names]");
        assert_eq!(tractor.matched_alias.as_deref(), Some("map"));

        let dict_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "dict".to_string(),
            String::new(),
        );
        let dict_comp = dict_hits
            .iter()
            .find(|c| c.word == "dictionary")
            .expect("`dict` should complete to `dictionary`");
        assert_eq!(dict_comp.matched_alias, None);

        // 6A. Mismatch bridges: no bridges when fitting, shuffle bridge when reversed
        // Push `[1 2] 42` -> ToS=42 (int), #1=[1 2] (list). `📮` (put) expects [item receptacle].
        // Wait: on `[1 2] 42` ToS is item and #1 is receptacle -> fits! Reversed `42 [1 2]` -> needs `🔀 📮`!
        let put_fits = node.complete_kcats_token(
            "workspace".to_string(),
            "put".to_string(),
            "[1 2] 42 ".to_string(),
        );
        let put_fit_entry = put_fits.iter().find(|c| c.word == "📮").unwrap();
        assert!(put_fit_entry.fits_stack);
        assert!(put_fit_entry.bridges.is_empty());

        let put_rev = node.complete_kcats_token(
            "workspace".to_string(),
            "put".to_string(),
            "42 [1 2] ".to_string(),
        );
        let put_rev_entry = put_rev.iter().find(|c| c.word == "📮").unwrap();
        assert!(!put_rev_entry.fits_stack);
        assert!(
            put_rev_entry.bridges.iter().any(|b| b.code.contains("🔀")),
            "expected swap bridge for `📮` on `42 [1 2]`, got: {:?}",
            put_rev_entry.bridges
        );

        // 6B. 1-hop pure coercion bridge: `10 "42" ` + `+` -> `number +`
        let add_coerce = node.complete_kcats_token(
            "workspace".to_string(),
            "+".to_string(),
            "10 \"42\" ".to_string(),
        );
        let add_entry = add_coerce.iter().find(|c| c.word == "+").unwrap();
        assert!(!add_entry.fits_stack);
        assert!(
            add_entry.bridges.iter().any(|b| b.code == "number +"),
            "expected `number +` coercion bridge for `10 \"42\"`, got: {:?}",
            add_entry.bridges
        );

        // 7. MRU boost: run `🔀` via eval_kcats, verify it sits at index 0 of `mru_words` and gains score
        assert!(node.eval_kcats("workspace".to_string(), "1 2".to_string()).ok);
        let before_swap = node
            .suggest_words_for_draft("workspace".to_string(), String::new())
            .words
            .into_iter()
            .find(|w| w.word == "🔀")
            .unwrap()
            .score;
        assert!(node.eval_kcats("workspace".to_string(), "🔀".to_string()).ok);
        {
            let guard = node.inner.lock().unwrap();
            assert_eq!(guard.mru_words.first().map(String::as_str), Some("🔀"));
        }
        let after_swap = node
            .suggest_words_for_draft("workspace".to_string(), String::new())
            .words
            .into_iter()
            .find(|w| w.word == "🔀")
            .unwrap()
            .score;
        assert!(
            after_swap > before_swap,
            "expected MRU boost for `🔀` ({before_swap} -> {after_swap})"
        );
    }

    #[test]
    fn shallow_object_inspector_and_drilldown_kcats_eval() {
        let node = boot_ide_test_node("inspector");

        // Bytes & Set inspection
        assert!(node.eval_kcats("workspace".to_string(), "\"abc\" encode".to_string()).ok);
        let bytes_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            bytes_tree.nodes[bytes_tree.root as usize].kind,
            UiKind::BytesView { byte_len: 3, .. }
        ));
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ [1 2 3] set".to_string()).ok);
        let set_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            set_tree.nodes[set_tree.root as usize].kind,
            UiKind::CollectionView { is_set: true, .. }
        ));

        // Dictionary on ToS -> KeyValueCard with DrilldownRef for `lingo`, runnable via eval_kcats
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ dictionary".to_string()).ok);
        let dict_tree = node.inspect_slot(0).unwrap();
        let lingo_drill_expr = match &dict_tree.nodes[dict_tree.root as usize].kind {
            UiKind::KeyValueCard { type_label, rows, .. } => {
                assert_eq!(type_label, "Dictionary");
                let lingo_row = rows.iter().find(|r| r.key == "lingo").unwrap();
                match &dict_tree.nodes[lingo_row.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    other => panic!("expected DrilldownRef for lingo, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard for Dictionary, got {other:?}"),
        };
        let depth_before = node.stack_strip().len();
        let drill_dict_res = node.eval_kcats("workspace".to_string(), lingo_drill_expr);
        assert!(drill_dict_res.ok, "dict drilldown failed: {:?}", drill_dict_res.error_message);
        assert_eq!(node.stack_strip().len(), depth_before + 1);
        assert_eq!(node.stack_strip()[0].type_name, "Words");
        assert_eq!(node.stack_strip()[1].type_name, "Dict");

        // Non-ToS slot (slot 1 is Dictionary) collapses nested nodes with `drill_kcats: None`
        let slot1_dict = node.inspect_slot(1).unwrap();
        match &slot1_dict.nodes[slot1_dict.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let lingo_row = rows.iter().find(|r| r.key == "lingo").unwrap();
                match &slot1_dict.nodes[lingo_row.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => {
                        assert_eq!(*drill_kcats, None, "non-ToS drilldown must not emit kcats expr");
                    }
                    other => panic!("expected DrilldownRef, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard, got {other:?}"),
        }

        // Words on ToS -> KeyValueCard("Words"), drilling a word pushes DictEntry above Words
        let words_tree = node.inspect_slot(0).unwrap();
        let word_drill_expr = match &words_tree.nodes[words_tree.root as usize].kind {
            UiKind::KeyValueCard { type_label, rows, .. } => {
                assert_eq!(type_label, "Words");
                let r = rows.iter().find(|r| r.key == "🔍").unwrap();
                match &words_tree.nodes[r.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    other => panic!("expected DrilldownRef for word entry, got {other:?}"),
                }
            }
            other => panic!("expected KeyValueCard for Words, got {other:?}"),
        };
        let drill_word_res = node.eval_kcats("workspace".to_string(), word_drill_expr);
        assert!(drill_word_res.ok, "words drilldown failed: {:?}", drill_word_res.error_message);
        let entry_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &entry_tree.nodes[entry_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, .. } if type_label == "DictEntry"
        ));

        // Assoc with Word key `a` and String key `"b"` -> both drillable cleanly via generated kcats
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ 🗑️ 🗑️ [[a [1 2]] ["b" [3 4]]] association"#.to_string()
            )
            .ok
        );
        let assoc_tree = node.inspect_slot(0).unwrap();
        let (a_expr, b_expr) = match &assoc_tree.nodes[assoc_tree.root as usize].kind {
            UiKind::KeyValueCard { rows, .. } => {
                let ra = rows.iter().find(|r| r.key == "a").unwrap();
                let rb = rows.iter().find(|r| r.key == "b").unwrap();
                let ea = match &assoc_tree.nodes[ra.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    o => panic!("expected DrilldownRef for `a`, got {o:?}"),
                };
                let eb = match &assoc_tree.nodes[rb.value_node as usize].kind {
                    UiKind::DrilldownRef { drill_kcats, .. } => drill_kcats.clone().unwrap(),
                    o => panic!("expected DrilldownRef for `b`, got {o:?}"),
                };
                (ea, eb)
            }
            other => panic!("expected KeyValueCard for Assoc, got {other:?}"),
        };
        assert_eq!(b_expr, r#"[["b"] 🔍] 🛡️ ▶️"#);
        assert!(node.eval_kcats("workspace".to_string(), a_expr).ok);
        assert!(node.eval_kcats("workspace".to_string(), "🗑️".to_string()).ok);
        assert!(node.eval_kcats("workspace".to_string(), b_expr).ok);
        assert!(node.eval_kcats("workspace".to_string(), "[[0] 🔍] 🛡️ ▶️".to_string()).ok);

        // Environment & Error inspection
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ 🗑️ environment".to_string()).ok);
        let env_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &env_tree.nodes[env_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, .. } if type_label == "Environment"
        ));
        let err_out = node.eval_kcats("workspace".to_string(), "🗑️ 1 \"a\" +".to_string());
        assert!(!err_out.ok);
        let err_tree = node.inspect_slot(0).unwrap();
        assert!(matches!(
            &err_tree.nodes[err_tree.root as usize].kind,
            UiKind::KeyValueCard { type_label, is_error: true, .. } if type_label == "Error"
        ));
    }

    #[test]
    fn word_suggestions_peers_and_string_ranking_is_clean_and_accurate() {
        let node = boot_ide_test_node("peers_str_ranking");

        // 1. `peers` on stack: `[program]` ops like `🛡️`/`🚜` must NOT match data lists; 0-arity producers excluded;
        //    exact `[list]` words rank above `[ordered]` above `[sized]` above `[item]`.
        assert!(node.eval_kcats("workspace".to_string(), "peers".to_string()).ok);
        let peers_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let peer_words: Vec<&str> = peers_res.words.iter().map(|w| w.word.as_str()).collect();
        assert!(!peer_words.contains(&"🛡️"), "must not suggest 🛡️ for `peers` list");
        assert!(!peer_words.contains(&"🚜"), "must not suggest 🚜 for `peers` list");
        assert!(!peer_words.contains(&"photos"), "must not suggest 0-arity `photos` when stack non-empty");
        assert!(!peer_words.contains(&"my-dh"), "must not suggest 0-arity `my-dh` when stack non-empty");
        let list_pos = peer_words.iter().position(|w| *w == "flatten").unwrap();
        let ordered_pos = peer_words.iter().position(|w| *w == "first").unwrap();
        let sized_pos = peer_words.iter().position(|w| *w == "📏").unwrap();
        let item_pos = peer_words.iter().position(|w| *w == "👥").unwrap();
        assert!(
            list_pos < ordered_pos && ordered_pos < sized_pos && sized_pos < item_pos,
            "expected exact list ({list_pos}) < ordered ({ordered_pos}) < sized ({sized_pos}) < item ({item_pos}); top={:?}",
            &peer_words[..peer_words.len().min(16)]
        );

        // Also test a non-empty evaluated peer list shape `[[[address "peer1"]] association]` (`🎁` wrapped)
        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                r#"🗑️ [[address "peer1"]] association 🎁"#.to_string()
            )
            .ok
        );
        let list_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let list_words: Vec<&str> = list_res.words.iter().map(|w| w.word.as_str()).collect();
        assert!(!list_words.contains(&"🛡️"));
        assert!(!list_words.contains(&"photos"));

        // 2. `"hello"` on stack: `new-stream` is NOT #1; exact `[string]` > `[ordered]` > `[sized]` > `[item]` > `[item -- boolean]`;
        //    0-arity producers are excluded.
        assert!(node.eval_kcats("workspace".to_string(), "🗑️ \"hello\"".to_string()).ok);
        let str_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let str_words: Vec<&str> = str_res.words.iter().map(|w| w.word.as_str()).collect();
        assert_ne!(str_words.first().copied(), Some("new-stream"));
        assert!(!str_words.contains(&"my-dh"));
        assert!(!str_words.contains(&"photos"));
        assert!(!str_words.contains(&"🛡️"));
        let read_pos = str_words.iter().position(|w| *w == "read").unwrap();
        let first_pos = str_words.iter().position(|w| *w == "first").unwrap();
        let new_stream_pos = str_words.iter().position(|w| *w == "new-stream").unwrap();
        let item_pos = str_words.iter().position(|w| *w == "encode").unwrap();
        let pred_pos = str_words.iter().position(|w| *w == "string?").unwrap();
        assert!(
            read_pos < first_pos && first_pos < new_stream_pos && new_stream_pos < item_pos && item_pos < pred_pos,
            "expected [string] `read`@{read_pos} < [ordered] `first`@{first_pos} < [sized] `new-stream`@{new_stream_pos} < [item] `encode`@{item_pos} < [pred] `string?`@{pred_pos}"
        );

        // 3. `format_spec_summary` does not include `#0:` or `#1:`
        let sw_hits = node.complete_kcats_token(
            "workspace".to_string(),
            "swap".to_string(),
            "1 2 ".to_string(),
        );
        let swap_comp = sw_hits.iter().find(|c| c.word == "🔀").unwrap();
        assert!(
            !swap_comp.spec_summary.contains("#0:") && !swap_comp.spec_summary.contains("#1:"),
            "spec_summary should not show #0:/#1:, got: {}",
            swap_comp.spec_summary
        );

        // 4. `complete_kcats_token` still finds 0-arity producers & debug words when typed explicitly
        let disas = node.complete_kcats_token(
            "workspace".to_string(),
            "disas".to_string(),
            String::new(),
        );
        assert!(disas.iter().any(|c| c.word == "disassemble"));
        let photos_comp = node.complete_kcats_token(
            "workspace".to_string(),
            "photos".to_string(),
            "\"hello\" ".to_string(),
        );
        assert!(photos_comp.iter().any(|c| c.word == "photos"));
    }

    #[test]
    fn document_substream_markdown_embeds_citations_and_privacy_rules() {
        let node = boot_ide_test_node("doc_substream");

        // 1. Ingest a synthetic PNG image onto ToS and capture its canonical ID + markdown snippet
        let png = make_gradient_png(16, 16, 40, 140, 220);
        let img_out = node.ingest_shared_image(
            "hero.png".to_string(),
            "image/png".to_string(),
            16,
            16,
            png,
        );
        assert!(img_out.ok, "ingest_shared_image failed: {:?}", img_out.error_message);
        let img_tree = node.inspect_slot(0).expect("image tree on ToS");
        let img_id = img_tree.nodes[img_tree.root as usize]
            .item_id
            .clone()
            .expect("image item_id");
        let img_snip = node
            .stack_slot_markdown_snippet(0)
            .expect("markdown snippet for Image");
        assert!(img_snip.starts_with("![") && img_snip.contains(&format!("subverse:{img_id}")));

        // 2. Create Document 1 ("Part 1") -> ToS
        let d1 = node.create_document_to_stack(
            "Part 1".to_string(),
            "Foundational notes".to_string(),
            "# Part 1\n\nFoundational concepts in Subverse.".to_string(),
        );
        assert!(d1.ok, "Part 1 create failed: {:?}", d1.error_message);
        let doc1_tree = node.inspect_slot(0).expect("Part 1 on ToS");
        let doc1_id = match &doc1_tree.nodes[doc1_tree.root as usize].kind {
            UiKind::Document { doc_id, .. } => doc_id.clone(),
            other => panic!("expected Document, got {other:?}"),
        };

        // 3. Create Document 2 ("Part 2") embedding hero image, citing Part 1, external copy link & blocked remote image
        let md_body = format!(
            "# Part 2\n\n![Hero](subverse:{img_id})\n\nSee [Part 1](subverse:{doc1_id}) and [Example](https://example.com/post).\n\n![Pixel](https://evil.example/pixel.png)"
        );
        let d2 = node.create_document_to_stack("Part 2".to_string(), String::new(), md_body);
        assert!(d2.ok, "Part 2 create failed: {:?}", d2.error_message);
        let doc2_tree = node.inspect_slot(0).expect("Part 2 on ToS");
        let (doc2_blocks, doc2_hero, doc2_loaded) =
            match &doc2_tree.nodes[doc2_tree.root as usize].kind {
                UiKind::Document {
                    blocks,
                    hero_media_node,
                    body_loaded,
                    ..
                } => (blocks, *hero_media_node, *body_loaded),
                other => panic!("expected Document for Part 2, got {other:?}"),
            };
        assert!(doc2_loaded, "local created document sub-stream must load immediately");
        assert!(doc2_hero.is_some(), "embedded hero image must resolve hero_media_node");
        assert!(
            doc2_blocks.iter().any(|b| matches!(
                b,
                MdBlock::EmbeddedMedia { ref_id, media_node: Some(_), .. } if ref_id == &img_id
            )),
            "expected resolved EmbeddedMedia block in Part 2: {doc2_blocks:?}"
        );
        assert!(
            doc2_blocks.iter().any(|b| matches!(
                b,
                MdBlock::ExternalImageBlocked { url, .. } if url == "https://evil.example/pixel.png"
            )),
            "expected remote image blocked notice in Part 2: {doc2_blocks:?}"
        );

        let all_links: Vec<&MdLink> = doc2_blocks
            .iter()
            .filter_map(|b| match b {
                MdBlock::Heading { spans, .. }
                | MdBlock::Paragraph { spans }
                | MdBlock::Quote { lines: spans }
                | MdBlock::ListItem { spans, .. } => Some(spans),
                _ => None,
            })
            .flat_map(|spans| spans.iter())
            .filter_map(|s| s.link.as_ref())
            .collect();
        assert!(
            all_links.iter().any(|l| matches!(
                l,
                MdLink::SubverseCitation { target_id, .. } if target_id == &doc1_id
            )),
            "expected SubverseCitation link to Part 1, got {all_links:?}"
        );
        assert!(
            all_links.iter().any(|l| matches!(
                l,
                MdLink::ExternalCopyOnly { url } if url == "https://example.com/post"
            )),
            "expected copy-only external link, got {all_links:?}"
        );

        // 4. Put Part 2 into a Blog stream & run view-stream: cites backlink indexes & raw edges are filtered out!
        let st_out = node.eval_kcats(
            "workspace".to_string(),
            "\"My Blog\" new-stream 👥 view-stream".to_string(),
        );
        assert!(st_out.ok, "new-stream/view-stream failed: {:?}", st_out.error_message);
        node.drop_slot(0);
        // Stack: ToS #0 = Blog StreamIn, #1 = Part 2, #2 = Part 1, #3 = hero.png. Move Part 2 (#1) to #0 and put into Blog (#1).
        node.reorder_stack(1, 0);
        let put_out = node.put_into(0, 1);
        assert!(put_out.ok, "put Part 2 into blog stream failed: {:?}", put_out.error_message);

        // Verify GraphStore recorded the `cites` edge cleanly and backlinks show on Part 1
        let doc1_reloaded = node
            .inspect_item_by_handle_or_id(doc1_id.clone())
            .expect("Part 1 reloaded");
        assert_eq!(doc1_reloaded.nodes[doc1_reloaded.root as usize].cited_by_count, 1);
        let doc1_rels = node.inspect_item_relations(doc1_id);
        assert_eq!(doc1_rels.cited_by.len(), 1);

        let blog_wid = node
            .weaves()
            .into_iter()
            .find(|w| w.title == "My Blog")
            .expect("My Blog weave")
            .weave_id;
        let mut blog_items = Vec::new();
        for _ in 0..30 {
            blog_items = node.weave_items(blog_wid.clone());
            if !blog_items.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        assert_eq!(
            blog_items.len(),
            1,
            "view-stream must emit only the Document (skipping StreamMeta and raw `cites` edge), got {} items",
            blog_items.len()
        );
        assert!(matches!(
            blog_items[0].content.nodes[blog_items[0].content.root as usize].kind,
            UiKind::Document { .. }
        ));
    }

    #[test]
    fn voice_note_flac_encode_ingest_to_stack_and_responds_to_threading() {
        let node = boot_ide_test_node("voice_responds");

        // 1. Create a blog stream and target Document
        assert!(
            node.create_document_to_stack(
                "Target Essay".to_string(),
                "Discussion starter".to_string(),
                "# Target Essay\n\nPlease leave voice responses below.".to_string(),
            )
            .ok
        );
        let doc_tree = node.inspect_slot(0).expect("Target Essay tree");
        let target_doc_id = match &doc_tree.nodes[doc_tree.root as usize].kind {
            UiKind::Document { doc_id, .. } => doc_id.clone(),
            other => panic!("expected Document, got {other:?}"),
        };
        let target_handle = doc_tree.nodes[doc_tree.root as usize]
            .item_handle
            .clone()
            .expect("target doc handle");

        assert!(
            node.eval_kcats(
                "workspace".to_string(),
                "\"Voice Blog\" new-stream 👥 view-stream".to_string()
            )
            .ok
        );
        node.drop_slot(0);
        // Move Target Essay (#1) -> #0 and put into Voice Blog (#1), leaving Blog StreamIn at #0
        node.reorder_stack(1, 0);
        assert!(node.put_into(0, 1).ok);

        // 2. Synthesize 0.5s 16 kHz mono 440 Hz sine PCM -> ingest_voice_note_pcm straight to ToS
        let pcm: Vec<i16> = (0..8_000)
            .map(|i| {
                ((i as f32 * 440.0 * std::f32::consts::TAU / 16_000.0).sin() * 12_000.0) as i16
            })
            .collect();
        let rec_out = node.ingest_voice_note_pcm("Morning Note".to_string(), 16_000, pcm);
        assert!(rec_out.ok, "ingest_voice_note_pcm failed: {:?}", rec_out.error_message);

        // Slot 0 = Audio, Slot 1 = Voice Blog StreamIn
        let audio_tree = node.inspect_slot(0).expect("Audio on ToS");
        let audio_root = &audio_tree.nodes[audio_tree.root as usize];
        let audio_handle = audio_root.item_handle.clone().expect("audio item_handle");
        match &audio_root.kind {
            UiKind::Audio {
                duration_ms,
                waveform,
                blob_ready,
                ..
            } => {
                assert!(*blob_ready, "local voice note blob must be immediately ready");
                assert_eq!(*duration_ms, 500);
                assert_eq!(waveform.len(), 48, "expected 48 waveform bars");
            }
            other => panic!("expected UiKind::Audio, got {other:?}"),
        }
        let raw_flac = node
            .read_audio_bytes(audio_handle)
            .expect("read_audio_bytes must decode local FLAC stream");
        assert_eq!(&raw_flac[..4], b"fLaC", "voice note must be pure-Rust FLAC encoded");

        // 3. Respond to Target Essay using ToS (#0 Audio) routed to the Blog StreamIn pipe at stack #1
        let targets = node.response_targets_for_handle(target_handle.clone(), None);
        assert!(
            targets.iter().any(|t| t.kind == "stack_stream" && t.target_id == "1"),
            "expected stack #1 StreamIn option in targets: {targets:?}"
        );
        let resp_out = node.send_response(
            target_handle,
            "stack_stream".to_string(),
            "1".to_string(),
            String::new(),
            Some(0),
        );
        assert!(resp_out.ok, "send_response failed: {:?}", resp_out.error_message);

        // 4. Verify responds_to edge & relation counts on Target Essay
        let reloaded = node
            .inspect_item_by_handle_or_id(target_doc_id.clone())
            .expect("reloaded target document");
        assert_eq!(reloaded.nodes[reloaded.root as usize].response_count, 1);

        let rels = node.inspect_item_relations(target_doc_id);
        assert_eq!(rels.responses.len(), 1);
        let resp_root = &rels.responses[0].content.nodes[rels.responses[0].content.root as usize];
        assert!(resp_root.responds_to.is_some(), "response must carry responds_to parent ref");
        assert!(
            matches!(resp_root.kind, UiKind::Audio { blob_ready: true, .. }),
            "expected playable UiKind::Audio in responses, got {:?}",
            resp_root.kind
        );

        let blog_wid = node
            .weaves()
            .into_iter()
            .find(|w| w.title == "Voice Blog")
            .expect("Voice Blog weave")
            .weave_id;
        let mut blog_items = Vec::new();
        for _ in 0..30 {
            blog_items = node.weave_items(blog_wid.clone());
            if blog_items.len() >= 2 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(60));
        }
        assert_eq!(
            blog_items.len(),
            2,
            "expected Document + Audio response in Voice Blog weave, got {} items",
            blog_items.len()
        );
    }

    #[test]
    fn subscribed_blogs_graph_watch_weave_receives_shared_stream_documents_live() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_blogs_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_blogs_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_blogs_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Blog Author".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Blog Reader".to_string(),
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

        introduce_via_qr(&node_a, &node_b, "Blog Reader", "Blog Author", true);
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Blog Reader")
            .expect("Node A should have Blog Reader DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Blog Author")
            .expect("Node B should have Blog Author DM weave")
            .weave_id;

        // 1. Bob launches a graph-watch weave over DocumentSummary nodes BEFORE following Alice's blog stream!
        let gw_res = node_b.eval_kcats(
            "workspace".to_string(),
            "[[d? DocumentSummary]] [[doc d?]] graph-watch view-stream".to_string(),
        );
        assert!(gw_res.ok, "Bob graph-watch view-stream failed: {:?}", gw_res.error_message);
        node_b.drop_slot(0);
        let b_weaves = node_b.weaves();
        let bob_blogs_wid = b_weaves
            .iter()
            .find(|w| w.title.starts_with("MATCH (d:DocumentSummary"))
            .unwrap_or_else(|| {
                let titles: Vec<_> = b_weaves.iter().map(|w| (&w.title, &w.weave_id)).collect();
                panic!("Bob should have graph-watch Subscribed Blogs weave; got weaves={titles:?}");
            })
            .weave_id
            .clone();

        // 2. Alice creates her blog stream, publishes post #1, and shares the stream capability in DM to Bob.
        assert!(
            node_a
                .eval_kcats("workspace".to_string(), "\"Alice Blog\" new-stream".to_string())
                .ok
        );
        assert!(
            node_a
                .create_document_to_stack(
                    "Hello Subverse".to_string(),
                    "First post".to_string(),
                    "# Welcome\n\nLive via graph-watch.".to_string(),
                )
                .ok
        );
        assert!(node_a.put_into(0, 1).ok);
        assert!(node_a.eval_kcats("workspace".to_string(), "👥".to_string()).ok);
        assert!(node_a.send_stack_slot_to_weave(0, dm_b_on_a).ok);

        // 3. Bob receives the shared Stream capability in DM, taps it onto stack, and follows it via `stream-follow`.
        let mut cap_handle: Option<String> = None;
        for _ in 0..40 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            if let Some(last) = items.last() {
                let t = &last.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    if let Some(ref h) = t.nodes[*content_node as usize].item_handle {
                        cap_handle = Some(h.clone());
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        let stream_cap_handle = cap_handle.expect("Bob must receive shared Stream capability in DM");
        node_b.tap_item_handle(stream_cap_handle);
        let follow_res = node_b.eval_kcats(
            "workspace".to_string(),
            "local-peer 🔀 stream-follow 🗑️".to_string(),
        );
        assert!(follow_res.ok, "Bob stream-follow failed: {:?}", follow_res.error_message);

        // 4. Bob's graph-watch weave displays "Hello Subverse" live as soon as the stream syncs!
        let mut first_title: Option<String> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(bob_blogs_wid.clone());
            if let Some(item) = items.first() {
                if let UiKind::Document { ref title, .. } = item.content.nodes[item.content.root as usize].kind {
                    first_title = Some(title.clone());
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        if first_title.is_none() {
            let b_items = node_b.weave_items(bob_blogs_wid.clone());
            let q_res = node_b.eval_kcats("workspace".to_string(), "[[d? DocumentSummary]] [[doc d?]] graph-query".to_string());
            let b_stack = node_b.stack_strip();
            panic!(
                "Expected Hello Subverse in weave {}; items={:?}; q_res={:?}; b_stack={:?}",
                bob_blogs_wid,
                b_items.len(),
                q_res,
                b_stack
            );
        }
        assert_eq!(first_title.as_deref(), Some("Hello Subverse"));

        // 5. Alice publishes post #2 into the same stream; Bob's weave receives it live without restart.
        assert!(
            node_a
                .create_document_to_stack(
                    "Live Follow-Up".to_string(),
                    "Second post".to_string(),
                    "# Post 2\n\nPushed live.".to_string(),
                )
                .ok
        );
        assert!(node_a.put_into(0, 1).ok);

        let mut second_doc_meta: Option<(String, String, Option<String>)> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(bob_blogs_wid.clone());
            if items.len() >= 2 {
                let root_node = &items[1].content.nodes[items[1].content.root as usize];
                if let UiKind::Document {
                    ref title,
                    ref doc_id,
                    ..
                } = root_node.kind
                {
                    second_doc_meta =
                        Some((title.clone(), doc_id.clone(), root_node.item_handle.clone()));
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(150));
        }
        let (second_title, post2_doc_id, post2_handle_opt) =
            second_doc_meta.expect("expected Live Follow-Up post in Bob weave");
        assert_eq!(second_title, "Live Follow-Up");

        // 6. Clicking Read (`ensure_document_synced`) syncs Post #2's full `Document` substream
        // WITHOUT duplicating a 3rd card into Bob's `DocumentSummary` graph-watch weave,
        // and `inspect_item_by_handle_or_id` still returns the hydrated `Document`!
        let post2_handle = post2_handle_opt.expect("post #2 must carry item_handle");
        assert!(
            node_b.ensure_document_synced(post2_handle),
            "ensure_document_synced must sync Post #2 substream"
        );
        std::thread::sleep(Duration::from_millis(250));
        let post_read_items = node_b.weave_items(bob_blogs_wid.clone());
        assert_eq!(
            post_read_items.len(),
            2,
            "syncing Post #2 body must not duplicate card in DocumentSummary weave (got {} items)",
            post_read_items.len()
        );
        let inspected = node_b
            .inspect_item_by_handle_or_id(post2_doc_id)
            .expect("inspect_item_by_handle_or_id must find Post #2");
        match &inspected.nodes[inspected.root as usize].kind {
            UiKind::Document {
                body_loaded,
                stream_id,
                raw_markdown,
                ..
            } => {
                assert!(*body_loaded, "Post #2 body must be hydrated after Read");
                assert!(
                    stream_id.is_some(),
                    "lookup_item_in_store must keep DocumentSummary doc_stream_id"
                );
                assert!(
                    raw_markdown.contains("Pushed live."),
                    "expected hydrated Post #2 markdown, got {raw_markdown:?}"
                );
            }
            other => panic!("expected UiKind::Document on inspect, got {other:?}"),
        }

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn stream_view_limits_preview_and_advances_from_cursor() {
        let node = boot_ide_test_node("stream_view_cursor_limit");

        let mk = node.eval_kcats("workspace".to_string(), "\"Busy Feed\" new-stream".to_string());
        assert!(mk.ok, "new-stream failed: {:?}", mk.error_message);
        for i in 1..=8 {
            let put = node.eval_kcats(
                "workspace".to_string(),
                format!("[[type Note] [title \"Post {i}\"]] association 📮"),
            );
            assert!(put.ok, "append Post {i} failed: {:?}", put.error_message);
        }

        let inspect_titles = || -> (String, u64, Vec<String>, u32) {
            let tree = node.inspect_slot(0).expect("StreamView on slot 0");
            match &tree.nodes[tree.root as usize].kind {
                UiKind::StreamView {
                    stream_id,
                    total_bytes,
                    substreams,
                    truncated_count,
                    ..
                } => (
                    stream_id.clone(),
                    *total_bytes,
                    substreams.iter().map(|s| s.title.clone()).collect(),
                    *truncated_count,
                ),
                other => panic!("expected UiKind::StreamView, got {other:?}"),
            }
        };

        // 1. Without cursor, shows latest 5 posts (`Post 4..Post 8`) and `truncated_count == 3`.
        let (sid, bytes_no_cursor, titles_no_cursor, trunc_no_cursor) = inspect_titles();
        assert!(bytes_no_cursor > 0);
        assert_eq!(trunc_no_cursor, 3);
        assert_eq!(
            titles_no_cursor,
            vec!["Post 4", "Post 5", "Post 6", "Post 7", "Post 8"]
        );

        // 2. With cursor at `seq = 3` (`StreamMeta` at 0, `Post 1` at 1, `Post 2` at 2),
        // shows the next 5 items starting from the cursor (`Post 3..Post 7`).
        {
            let shared = kcats_db::open_shared_store(&node.db_path).expect("open store");
            let guard = shared.lock().unwrap();
            guard.set_cursor("reader", &sid, 3).expect("set cursor 3");
        }
        let (_, _, titles_at_3, trunc_at_3) = inspect_titles();
        assert_eq!(trunc_at_3, 3);
        assert_eq!(
            titles_at_3,
            vec!["Post 3", "Post 4", "Post 5", "Post 6", "Post 7"]
        );

        // 3. Once cursor catches up to the frontier (`seq = 9`), falls back cleanly to latest 5.
        {
            let shared = kcats_db::open_shared_store(&node.db_path).expect("open store");
            let guard = shared.lock().unwrap();
            guard.set_cursor("reader", &sid, 9).expect("set cursor 9");
        }
        let (_, _, titles_at_end, trunc_at_end) = inspect_titles();
        assert_eq!(trunc_at_end, 3);
        assert_eq!(
            titles_at_end,
            vec!["Post 4", "Post 5", "Post 6", "Post 7", "Post 8"]
        );
    }

    #[test]
    fn cas_blob_store_resolve_blob_bytes_and_word_help() {
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let db_path = std::env::temp_dir().join(format!("subverse_cas_blob_{unique_ns}.db"));

        let payload = b"EPUB test payload across CAS BlobStore".to_vec();
        let shared = kcats_db::open_shared_store(&db_path).expect("open shared store");
        let blob_ref = {
            let mut store = shared.lock().unwrap();
            let blob_ref = store
                .put_blob_bytes(
                    &payload,
                    graph_store::BlobPutOpts {
                        chunk_size: 262_144,
                        encrypted: false,
                        key: None,
                        mime_type: "application/epub+zip".to_string(),
                        filename: "test.epub".to_string(),
                    },
                )
                .expect("put_blob_bytes");

            let merkle_b64 = encode_b64(&blob_ref.merkle_root);
            let blob_node_id = format!("blob:{merkle_b64}");
            let sid = "test_cas_stream";
            let (_, pk) = signing_keypair_from_seed(&[9u8; 32]);
            store
                .ensure_stream_with_auth(sid, &pk, "data", false, "ed25519", None)
                .unwrap();
            store
                .append_node_upsert(
                    sid,
                    &blob_node_id,
                    "Blob",
                    "test.epub",
                    &serde_json::json!({
                        "merkle_root": merkle_b64,
                        "byte_size": blob_ref.byte_size,
                        "chunk_size": blob_ref.chunk_size,
                        "chunk_count": blob_ref.chunk_count,
                        "encrypted": false,
                        "mime_type": "application/epub+zip",
                        "filename": "test.epub",
                    }),
                    1000,
                )
                .unwrap();
            store
                .append_node_upsert(
                    sid,
                    "pg:ebook:99999",
                    "Book",
                    "Sample Book",
                    &serde_json::json!({ "title": "Sample Book" }),
                    1001,
                )
                .unwrap();
            store
                .append_edge_upsert(
                    sid,
                    Some("e_has_blob_99999"),
                    "pg:ebook:99999",
                    "has_blob",
                    &blob_node_id,
                    &serde_json::json!({}),
                    1002,
                )
                .unwrap();
            blob_ref
        };
        drop(shared);

        // 1. Resolve directly from [merkle_root ...] association
        let mut direct_entries = BTreeMap::new();
        direct_entries.insert(
            "merkle_root".to_string(),
            encode_b64(&blob_ref.merkle_root).fit(),
        );
        assert_eq!(
            mapper::resolve_blob_bytes(&db_path, &direct_entries).as_deref(),
            Some(payload.as_slice())
        );

        // 2. Resolve via (:Book)-[:has_blob]->(:Blob) edge
        let mut book_entries = BTreeMap::new();
        book_entries.insert("id".to_string(), "pg:ebook:99999".to_string().fit());
        assert_eq!(
            mapper::resolve_blob_bytes(&db_path, &book_entries).as_deref(),
            Some(payload.as_slice())
        );

        // 3. word_help classifies `blob-*` under P2P & Streams
        let pipe_ns = kcats::stdlib_hashes::get_module_names()
            .into_iter()
            .find(|&(_, stem)| stem == "pipes-builtins")
            .map(|(ns, _)| ns)
            .expect("pipes-builtins module hash");
        assert_eq!(
            word_help::module_display_name(pipe_ns, Some("blob-slice"), None),
            "P2P & Streams"
        );

        let _ = std::fs::remove_file(&db_path);
        let _ = std::fs::remove_dir_all(db_path.with_extension("blobs"));
    }

    #[test]
    fn file_attachment_markdown_routing_is_strict() {
        let node = boot_ide_test_node("file_md_routing");

        // 1. Valid UTF-8 .md without NUL bytes -> imports as Document
        let md_bytes = b"# Budget Plan\n\nQuarterly notes.\n".to_vec();
        let md_out = node.ingest_file_attachment(
            "budget_notes.md".to_string(),
            String::new(),
            md_bytes,
        );
        assert!(md_out.ok, "valid .md ingest failed: {:?}", md_out.error_message);
        let md_tree = node.inspect_slot(0).expect("Document on ToS");
        assert!(
            matches!(
                md_tree.nodes[md_tree.root as usize].kind,
                UiKind::Document { ref title, .. } if title == "Budget Plan"
            ),
            "valid UTF-8 .md must import as UiKind::Document, got {:?}",
            md_tree.nodes[md_tree.root as usize].kind
        );

        // 2. Binary .md containing NUL byte -> MUST NOT be guessed as Document; stays FileAttachment
        let bin_md = vec![b'#', b' ', 0u8, b'X', 0xFF];
        let bin_out = node.ingest_file_attachment(
            "corrupt.md".to_string(),
            "text/markdown".to_string(),
            bin_md,
        );
        assert!(bin_out.ok, "binary .md ingest failed: {:?}", bin_out.error_message);
        let bin_tree = node.inspect_slot(0).expect("File on ToS");
        assert!(
            matches!(
                bin_tree.nodes[bin_tree.root as usize].kind,
                UiKind::FileAttachment { ref filename, .. } if filename == "corrupt.md"
            ),
            "binary .md must remain UiKind::FileAttachment, got {:?}",
            bin_tree.nodes[bin_tree.root as usize].kind
        );

        // 3. .txt containing Markdown syntax (# Heading) -> stays FileAttachment (strict .md extension rule)
        let txt_md = b"# Not Markdown\n\nJust plain text.\n".to_vec();
        let txt_out = node.ingest_file_attachment(
            "readme.txt".to_string(),
            "text/plain".to_string(),
            txt_md,
        );
        assert!(txt_out.ok, ".txt ingest failed: {:?}", txt_out.error_message);
        let txt_tree = node.inspect_slot(0).expect("File on ToS");
        assert!(
            matches!(
                txt_tree.nodes[txt_tree.root as usize].kind,
                UiKind::FileAttachment { ref filename, ref mime_type, .. }
                    if filename == "readme.txt" && mime_type == "text/plain"
            ),
            ".txt must NOT be guessed as Markdown, got {:?}",
            txt_tree.nodes[txt_tree.root as usize].kind
        );
    }

    #[test]
    fn file_attachment_cas_ingest_export_and_open_blocking() {
        let node = boot_ide_test_node("file_cas_open_block");

        // 1. Filename sanitization & .ods spreadsheet ingest/export
        let ods_bytes = b"PK\x03\x04fake-opendocument-spreadsheet-content".to_vec();
        let out = node.ingest_file_attachment(
            "../../\u{202E}Q1_budget.ods".to_string(),
            String::new(),
            ods_bytes.clone(),
        );
        assert!(out.ok, "ingest .ods failed: {:?}", out.error_message);
        let tree = node.inspect_slot(0).expect("inspect .ods");
        let root = &tree.nodes[tree.root as usize];
        let handle = root.item_handle.clone().expect("FileAttachment handle");
        match &root.kind {
            UiKind::FileAttachment {
                filename,
                mime_type,
                extension,
                byte_size,
                blob_ready,
                has_key,
                open_blocked,
                ..
            } => {
                assert_eq!(filename, "Q1_budget.ods");
                assert_eq!(
                    mime_type,
                    "application/vnd.oasis.opendocument.spreadsheet"
                );
                assert_eq!(extension, "ods");
                assert_eq!(*byte_size, ods_bytes.len() as u64);
                assert!(*blob_ready);
                assert!(*has_key);
                assert!(!*open_blocked);
            }
            other => panic!("expected UiKind::FileAttachment, got {other:?}"),
        }

        let exported = node.export_file_attachment(handle, true);
        assert!(exported.ok, "export_file_attachment failed: {:?}", exported.error_message);
        assert!(!exported.open_blocked);
        let exp_path = PathBuf::from(exported.path.expect("exported path"));
        assert_eq!(
            exp_path.file_name().and_then(|s| s.to_str()),
            Some("Q1_budget.ods")
        );
        assert_eq!(std::fs::read(&exp_path).unwrap(), ods_bytes);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&exp_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode & 0o111, 0, "exported file must be non-executable");
            assert_eq!(mode & 0o222, 0, "exported file must be read-only");
        }

        // 2. Executables / scripts / launchers blocked for for_open=true, allowed for for_open=false (Save Copy)
        for (fname, mime, payload) in [
            ("installer.apk", "application/vnd.android.package-archive", b"PK\x03\x04apk".as_slice()),
            ("run.sh", "text/x-shellscript", b"#!/bin/sh\necho hi\n".as_slice()),
            ("evil.desktop", "application/x-desktop", b"[Desktop Entry]\nExec=id\n".as_slice()),
        ] {
            let inj = node.ingest_file_attachment(
                fname.to_string(),
                mime.to_string(),
                payload.to_vec(),
            );
            assert!(inj.ok, "ingest {fname} failed: {:?}", inj.error_message);
            let t = node.inspect_slot(0).unwrap();
            let h = t.nodes[t.root as usize].item_handle.clone().unwrap();
            assert!(
                matches!(t.nodes[t.root as usize].kind, UiKind::FileAttachment { open_blocked: true, .. }),
                "{fname} must flag open_blocked=true"
            );

            let open_res = node.export_file_attachment(h.clone(), true);
            assert!(!open_res.ok, "{fname} must be blocked for_open=true");
            assert!(open_res.open_blocked);
            assert!(open_res.path.is_none());

            let save_res = node.export_file_attachment(h, false);
            assert!(save_res.ok, "{fname} Save Copy (for_open=false) must succeed: {:?}", save_res.error_message);
            let saved = PathBuf::from(save_res.path.unwrap());
            assert_eq!(std::fs::read(&saved).unwrap(), payload);
        }

        // 3. strip_private_keys_if_no_reshare strips top-level AND nested blob keys when reshare?: false
        let nested_item = assoc::Association::derive_iter([
            (fit!("type"), fit!("File")),
            (fit!("reshare?"), false.fit()),
            (fit!("key"), vec![7u8; 32].fit()),
            (
                fit!("blob"),
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("Blob")),
                    (fit!("merkle_root"), encode_b64(&[3u8; 32]).fit()),
                    (fit!("key"), vec![9u8; 32].fit()),
                    (fit!("blob_key"), vec![8u8; 32].fit()),
                ])
                .fit(),
            ),
        ])
        .fit();
        let stripped = strip_private_keys_if_no_reshare(&nested_item);
        let stripped_entries = extract_assoc_entries(&stripped).unwrap();
        assert!(!stripped_entries.contains_key("key"));
        let nested_clean = extract_assoc_entries(stripped_entries.get("blob").unwrap()).unwrap();
        assert!(!nested_clean.contains_key("key"));
        assert!(!nested_clean.contains_key("blob_key"));
    }

    #[test]
    fn file_attachment_p2p_sync_encrypted_ods() {
        let cache_dir = directories::ProjectDirs::from("org", "skyrod", "kcats")
            .unwrap()
            .data_dir()
            .join("cache");
        let schemas_dir = PathBuf::from("/home/jweiss/workspace/graph_node/schemas");
        let unique_ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();

        let hub_db = std::env::temp_dir().join(format!("subverse_file_hub_{unique_ns}.db"));
        let db_a = std::env::temp_dir().join(format!("subverse_file_a_{unique_ns}.db"));
        let db_b = std::env::temp_dir().join(format!("subverse_file_b_{unique_ns}.db"));

        let node_a = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_a.to_string_lossy().to_string(),
            "Spreadsheet Author".to_string(),
            Arc::new(MockHost),
        );
        let node_b = SubverseNode::new_clean(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_b.to_string_lossy().to_string(),
            "Spreadsheet Reader".to_string(),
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

        introduce_via_qr(
            &node_a,
            &node_b,
            "Spreadsheet Reader",
            "Spreadsheet Author",
            true,
        );
        let dm_b_on_a = node_a
            .weaves()
            .into_iter()
            .find(|w| w.title == "Spreadsheet Reader")
            .expect("Node A DM weave")
            .weave_id;
        let dm_a_on_b = node_b
            .weaves()
            .into_iter()
            .find(|w| w.title == "Spreadsheet Author")
            .expect("Node B DM weave")
            .weave_id;

        // Multi-chunk-ish deterministic payload (> 262 KiB) to verify multi-chunk encrypted CAS swarming
        let mut ods_payload = b"PK\x03\x04OPENDOCUMENT_SPREADSHEET_HEADER".to_vec();
        while ods_payload.len() < 300_000 {
            let idx = (ods_payload.len() % 251) as u8;
            ods_payload.push(idx ^ 0x5A);
        }

        let inj = node_a.ingest_file_attachment(
            "budget.ods".to_string(),
            String::new(),
            ods_payload.clone(),
        );
        assert!(inj.ok, "Node A ingest_file_attachment failed: {:?}", inj.error_message);
        let send_out = node_a.send_stack_slot_to_weave(0, dm_b_on_a);
        assert!(send_out.ok, "Node A send_stack_slot_to_weave failed: {:?}", send_out.error_message);

        // Node B polls DM until UiKind::FileAttachment appears
        let mut received_handle: Option<String> = None;
        for _ in 0..50 {
            let items = node_b.weave_items(dm_a_on_b.clone());
            for it in &items {
                let t = &it.content;
                if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                    let inner = &t.nodes[*content_node as usize];
                    if let UiKind::FileAttachment {
                        ref filename,
                        has_key,
                        ..
                    } = inner.kind
                    {
                        if filename == "budget.ods" && has_key {
                            received_handle = inner.item_handle.clone();
                            break;
                        }
                    }
                }
            }
            if received_handle.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(120));
        }
        let remote_handle = received_handle.expect("Node B must receive FileAttachment in DM");

        // Push to Stack on Node B and export over P2P CAS
        node_b.tap_item_handle(remote_handle);
        let stack_tree = node_b.inspect_slot(0).expect("Node B inspect_slot");
        let stack_handle = stack_tree.nodes[stack_tree.root as usize]
            .item_handle
            .clone()
            .expect("Node B stack handle");

        let export_res = node_b.export_file_attachment(stack_handle, true);
        assert!(
            export_res.ok,
            "Node B export_file_attachment failed: {:?}",
            export_res.error_message
        );
        let exported_path = PathBuf::from(export_res.path.expect("exported path"));
        assert_eq!(
            exported_path.file_name().and_then(|s| s.to_str()),
            Some("budget.ods")
        );
        assert_eq!(
            std::fs::read(&exported_path).expect("read exported budget.ods"),
            ods_payload
        );

        let after_tree = node_b.inspect_slot(0).expect("Node B re-inspect");
        assert!(
            matches!(
                after_tree.nodes[after_tree.root as usize].kind,
                UiKind::FileAttachment { blob_ready: true, has_key: true, .. }
            ),
            "after P2P export, blob_ready must be true, got {:?}",
            after_tree.nodes[after_tree.root as usize].kind
        );

        let _ = TOKIO_RT.block_on(kcats_p2p::peer_stop(hub_peer).into_future());
        for p in [&hub_db, &db_a, &db_b] {
            let _ = std::fs::remove_file(p);
            let _ = std::fs::remove_dir_all(p.with_extension("blobs"));
        }
    }
}
