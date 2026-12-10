//! Multi-source fail-closed entropy mixer, BIP-39 12-word mnemonic engine,
//! and Drawer-Split key hierarchy (`master_seed` & `root_sk` wiped post-delegation).

use graph_store::hkdf_derive_32;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::{Digest, Sha256, Sha512};
use std::collections::HashSet;
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

const BIP39_ENGLISH_RAW: &str = include_str!("bip39_english.txt");

/// Minimum interactive user entropy events (keystrokes or touch points) recommended before minting.
pub const MIN_USER_ENTROPY_EVENTS: usize = 32;

type HmacSha512 = Hmac<Sha512>;

fn wordlist() -> Vec<&'static str> {
    BIP39_ENGLISH_RAW
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Validates a 32-byte hardware/OS RNG sample, failing closed on stuck, zeroed, repeating,
/// or degenerate outputs.
pub fn validate_rng_32(source_name: &str, buf: &[u8; 32]) -> Result<(), String> {
    if buf.iter().all(|&b| b == 0x00) {
        return Err(format!("{source_name} RNG returned all-zero bytes"));
    }
    if buf.iter().all(|&b| b == 0xFF) {
        return Err(format!("{source_name} RNG returned all-0xFF bytes"));
    }
    if buf[..16] == buf[16..] {
        return Err(format!("{source_name} RNG returned repeating 16-byte halves"));
    }
    let distinct: HashSet<u8> = buf.iter().copied().collect();
    if distinct.len() < 8 {
        return Err(format!(
            "{source_name} RNG failed Shannon sanity check (only {} distinct bytes in 32B)",
            distinct.len()
        ));
    }
    Ok(())
}

/// Pulls 32 fail-closed CSPRNG bytes directly from the OS kernel (`getrandom`).
pub fn os_csprng_32() -> Result<Zeroizing<[u8; 32]>, String> {
    let mut buf = Zeroizing::new([0u8; 32]);
    getrandom::getrandom(&mut *buf)
        .map_err(|e| format!("OS kernel CSPRNG (getrandom) failed: {e}"))?;
    validate_rng_32("OS kernel", &buf)?;
    Ok(buf)
}

/// Accumulates user interactive entropy (keystrokes, pointer/touch coordinates, and high-resolution
/// inter-event nanosecond deltas) in a zeroizing buffer.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct EntropyCollector {
    #[zeroize(skip)]
    started_at: Instant,
    #[zeroize(skip)]
    last_event_at: Option<Instant>,
    event_count: usize,
    transcript: Vec<u8>,
}

impl Default for EntropyCollector {
    fn default() -> Self {
        Self::new()
    }
}

impl EntropyCollector {
    pub fn new() -> Self {
        Self {
            started_at: Instant::now(),
            last_event_at: None,
            event_count: 0,
            transcript: Vec::with_capacity(1024),
        }
    }

    pub fn record_event(&mut self, payload: &[u8], host_nanos: u64) {
        let now = Instant::now();
        let elapsed_ns = now.duration_since(self.started_at).as_nanos() as u64;
        let delta_ns = self
            .last_event_at
            .map(|prev| now.duration_since(prev).as_nanos() as u64)
            .unwrap_or(elapsed_ns);
        self.last_event_at = Some(now);
        self.event_count = self.event_count.saturating_add(1);

        // Cap transcript growth at 64 KiB while Folding into SHA-256 if someone mashes forever
        if self.transcript.len() > 65_536 {
            let folded: [u8; 32] = Sha256::digest(&self.transcript).into();
            self.transcript.zeroize();
            self.transcript.clear();
            self.transcript.extend_from_slice(&folded);
        }

        self.transcript
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.transcript.extend_from_slice(payload);
        self.transcript.extend_from_slice(&delta_ns.to_le_bytes());
        self.transcript.extend_from_slice(&elapsed_ns.to_le_bytes());
        self.transcript.extend_from_slice(&host_nanos.to_le_bytes());
    }

    pub fn event_count(&self) -> usize {
        self.event_count
    }

    pub fn is_ready(&self) -> bool {
        self.event_count >= MIN_USER_ENTROPY_EVENTS
    }

    pub fn reset(&mut self) {
        self.transcript.zeroize();
        self.transcript.clear();
        self.event_count = 0;
        self.last_event_at = None;
        self.started_at = Instant::now();
    }
}

/// Cryptographically mixes:
/// 1. Rust OS kernel CSPRNG (`getrandom`, 32 bytes)
/// 2. Independent `PlatformHost::os_entropy` (32 bytes, e.g. Android `SecureRandom` / Desktop RNG)
/// 3. User interactive entropy transcript + nanosecond timing jitter
/// 4. Monotonic + wall-clock + device context domain binding
///
/// Using `HKDF-SHA256`, output unpredictability is provably at least as strong as the strongest
/// independent input source, and never weakens OS CSPRNG even if user input has low entropy.
pub fn extract_bip39_entropy_128(
    host_entropy: &[u8],
    collector: &EntropyCollector,
    require_user_events: bool,
    device_context: &str,
) -> Result<Zeroizing<[u8; 16]>, String> {
    if require_user_events && !collector.is_ready() {
        return Err(format!(
            "Need at least {} random keystrokes or touch movements (collected {})",
            MIN_USER_ENTROPY_EVENTS,
            collector.event_count()
        ));
    }
    if host_entropy.len() < 32 {
        return Err(format!(
            "PlatformHost::os_entropy returned {} bytes (expected >= 32)",
            host_entropy.len()
        ));
    }

    let os_rng = os_csprng_32()?;
    let mut host_arr = Zeroizing::new([0u8; 32]);
    host_arr.copy_from_slice(&host_entropy[..32]);
    validate_rng_32("PlatformHost", &host_arr)?;

    if *os_rng == *host_arr {
        return Err(
            "RNG fault detected: OS kernel CSPRNG and PlatformHost RNG returned identical 32-byte blocks"
                .to_string(),
        );
    }

    let wall_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let mono_ns = collector.started_at.elapsed().as_nanos() as u64;

    let mut salt_hasher = Sha256::new();
    salt_hasher.update(b"subverse-entropy-salt-v1\0");
    salt_hasher.update(&(collector.event_count as u64).to_le_bytes());
    salt_hasher.update(&(collector.transcript.len() as u64).to_le_bytes());
    salt_hasher.update(&collector.transcript);
    salt_hasher.update(&wall_ns.to_le_bytes());
    salt_hasher.update(&mono_ns.to_le_bytes());
    salt_hasher.update(device_context.as_bytes());
    let mut salt = Zeroizing::new([0u8; 32]);
    salt.copy_from_slice(&salt_hasher.finalize());

    let mut ikm = Zeroizing::new([0u8; 64]);
    ikm[..32].copy_from_slice(&*os_rng);
    ikm[32..64].copy_from_slice(&*host_arr);
    if host_entropy.len() > 32 {
        let extra_digest: [u8; 32] = Sha256::digest(&host_entropy[32..]).into();
        for (dst, src) in ikm[32..64].iter_mut().zip(extra_digest.iter()) {
            *dst ^= *src;
        }
    }

    let hk = Hkdf::<Sha256>::new(Some(&*salt), &*ikm);
    let mut out = Zeroizing::new([0u8; 16]);
    hk.expand(b"subverse-bip39-entropy-v1", &mut *out)
        .map_err(|_| "HKDF expand failed".to_string())?;
    Ok(out)
}

/// Encodes 16 bytes (128 bits) of entropy into a 12-word BIP-39 English mnemonic.
pub fn entropy_to_mnemonic_12(entropy: &[u8; 16]) -> Zeroizing<Vec<String>> {
    let words_table = wordlist();
    debug_assert_eq!(words_table.len(), 2048);

    let checksum_byte = Sha256::digest(entropy)[0];
    let mut bits = Zeroizing::new([false; 132]);
    for i in 0..128 {
        bits[i] = ((entropy[i / 8] >> (7 - (i % 8))) & 1) == 1;
    }
    for i in 0..4 {
        bits[128 + i] = ((checksum_byte >> (7 - i)) & 1) == 1;
    }

    let mut phrase = Vec::with_capacity(12);
    for word_idx in 0..12 {
        let mut idx: usize = 0;
        for b in 0..11 {
            idx = (idx << 1) | usize::from(bits[word_idx * 11 + b]);
        }
        phrase.push(words_table[idx].to_string());
    }
    Zeroizing::new(phrase)
}

/// Validates and decodes a 12-word BIP-39 English mnemonic back into 16 bytes of entropy,
/// verifying every word and the 4-bit SHA-256 checksum.
pub fn validate_and_decode_mnemonic_12(phrase: &str) -> Result<(Zeroizing<Vec<String>>, Zeroizing<[u8; 16]>), String> {
    let words_table = wordlist();
    let tokens: Vec<String> = phrase
        .split_whitespace()
        .map(|w| w.trim().to_ascii_lowercase())
        .filter(|w| !w.is_empty())
        .collect();

    if tokens.len() != 12 {
        return Err(format!(
            "Expected 12 recovery words, got {}",
            tokens.len()
        ));
    }

    let mut bits = Zeroizing::new([false; 132]);
    for (pos, word) in tokens.iter().enumerate() {
        let Ok(idx) = words_table.binary_search(&word.as_str()) else {
            return Err(format!(
                "Word #{} ('{}') is not in the BIP-39 English wordlist",
                pos + 1,
                word
            ));
        };
        for b in 0..11 {
            bits[pos * 11 + b] = ((idx >> (10 - b)) & 1) == 1;
        }
    }

    let mut entropy = Zeroizing::new([0u8; 16]);
    for i in 0..128 {
        if bits[i] {
            entropy[i / 8] |= 1 << (7 - (i % 8));
        }
    }

    let expected_cs = Sha256::digest(&*entropy)[0] >> 4;
    let mut actual_cs: u8 = 0;
    for i in 0..4 {
        actual_cs = (actual_cs << 1) | u8::from(bits[128 + i]);
    }

    if actual_cs != expected_cs {
        return Err(
            "BIP-39 checksum mismatch — please double-check word spelling and order".to_string(),
        );
    }

    Ok((Zeroizing::new(tokens), entropy))
}

/// Prefix autocomplete against the 2048-word BIP-39 English wordlist.
pub fn suggest_bip39_words(prefix: &str, limit: usize) -> Vec<String> {
    let clean = prefix.trim().to_ascii_lowercase();
    if clean.is_empty() || limit == 0 {
        return Vec::new();
    }
    wordlist()
        .into_iter()
        .filter(|w| w.starts_with(&clean))
        .take(limit)
        .map(str::to_string)
        .collect()
}

/// Standard RFC 2898 / BIP-39 `PBKDF2-HMAC-SHA512` (2048 iterations, 64-byte output).
pub fn mnemonic_to_bip39_seed(words: &[String], passphrase: &str) -> Zeroizing<[u8; 64]> {
    let password = Zeroizing::new(words.join(" "));
    let mut salt = Zeroizing::new(String::with_capacity(8 + passphrase.len()));
    salt.push_str("mnemonic");
    salt.push_str(passphrase);

    // dkLen = 64 bytes == single 512-bit SHA-512 block (block_index = 1)
    let mut salt_block = Zeroizing::new(Vec::with_capacity(salt.len() + 4));
    salt_block.extend_from_slice(salt.as_bytes());
    salt_block.extend_from_slice(&1u32.to_be_bytes());

    let mut mac =
        HmacSha512::new_from_slice(password.as_bytes()).expect("HMAC accepts any key length");
    mac.update(&salt_block);
    let mut u = Zeroizing::new([0u8; 64]);
    u.copy_from_slice(&mac.finalize().into_bytes());

    let mut out = Zeroizing::new(*u);
    for _ in 1..2048 {
        let mut iter_mac =
            HmacSha512::new_from_slice(password.as_bytes()).expect("HMAC accepts any key length");
        iter_mac.update(&*u);
        u.copy_from_slice(&iter_mac.finalize().into_bytes());
        for (acc, byte) in out.iter_mut().zip(u.iter()) {
            *acc ^= *byte;
        }
    }
    out
}

/// Derives the 32-byte Subverse `master_seed` from a 64-byte BIP-39 seed.
pub fn master_seed_from_bip39(bip39_seed: &[u8; 64]) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(hkdf_derive_32(
        bip39_seed,
        b"subverse-master-seed-v1",
        b"root",
    ))
}

/// Derives the cold primary root Ed25519 signing seed (`persona/0`), `vault_master_secret`,
/// and `persona_drawer_secret` from `master_seed`.
pub struct EphemeralMasterSecrets {
    pub root_sk_seed: Zeroizing<[u8; 32]>,
    pub vault_master_secret: Zeroizing<[u8; 32]>,
    pub persona_drawer_secret: Zeroizing<[u8; 32]>,
}

pub fn derive_master_hierarchy(master_seed: &[u8; 32]) -> EphemeralMasterSecrets {
    let root_sk_seed = Zeroizing::new(hkdf_derive_32(
        master_seed,
        b"subverse-root-ed25519-v1",
        b"persona/0",
    ));
    let vault_master_secret = Zeroizing::new(hkdf_derive_32(
        master_seed,
        b"subverse-vault-v1",
        b"master",
    ));
    let persona_drawer_secret = Zeroizing::new(hkdf_derive_32(
        master_seed,
        b"subverse-drawer-v1",
        b"personas",
    ));
    EphemeralMasterSecrets {
        root_sk_seed,
        vault_master_secret,
        persona_drawer_secret,
    }
}

/// Derives per-device hot working signing & X25519 encryption seeds from `persona_drawer_secret`
/// and `device_slot_hex` (without needing `master_seed` or `root_sk`!).
pub fn derive_device_working_seeds(
    persona_drawer_secret: &[u8; 32],
    device_slot_hex: &str,
) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let info = format!("persona/0/device/{device_slot_hex}");
    let working_sk_seed = Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-working-ed25519-v1",
        info.as_bytes(),
    ));
    let working_dh_seed = Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-working-x25519-v1",
        info.as_bytes(),
    ));
    (working_sk_seed, working_dh_seed)
}

/// Derives the shared persona-level X25519 encryption seed from `persona_drawer_secret`
/// so all paired devices of a persona can read the single inbound DM stream per counterparty.
pub fn derive_persona_dh_seed(persona_drawer_secret: &[u8; 32]) -> Zeroizing<[u8; 32]> {
    derive_persona_dh_seed_for_index(persona_drawer_secret, 0)
}

/// Derives the cold root Ed25519 signing seed for persona `index` from `master_seed`
/// (`index == 0` matches [`derive_master_hierarchy`]).
pub fn derive_cold_persona_root_seed(
    master_seed: &[u8; 32],
    index: u32,
) -> Zeroizing<[u8; 32]> {
    let info = format!("persona/{index}");
    Zeroizing::new(hkdf_derive_32(
        master_seed,
        b"subverse-root-ed25519-v1",
        info.as_bytes(),
    ))
}

/// Derives an on-device drawer persona root Ed25519 signing seed (`index >= 1`) from
/// `persona_drawer_secret`, enabling unlimited named & anonymous breadth without touching `master_seed`.
pub fn derive_drawer_persona_root_seed(
    persona_drawer_secret: &[u8; 32],
    index: u32,
) -> Zeroizing<[u8; 32]> {
    let info = format!("persona/{index}");
    Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-persona-root-ed25519-v2",
        info.as_bytes(),
    ))
}

/// Derives per-device hot working signing & X25519 encryption seeds for persona `index`
/// (`index == 0` matches [`derive_device_working_seeds`]).
pub fn derive_persona_working_seeds_for_index(
    persona_drawer_secret: &[u8; 32],
    index: u32,
    persona_slot_hex: &str,
) -> (Zeroizing<[u8; 32]>, Zeroizing<[u8; 32]>) {
    let info = format!("persona/{index}/device/{persona_slot_hex}");
    let working_sk_seed = Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-working-ed25519-v1",
        info.as_bytes(),
    ));
    let working_dh_seed = Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-working-x25519-v1",
        info.as_bytes(),
    ));
    (working_sk_seed, working_dh_seed)
}

/// Derives the shared persona-level X25519 encryption seed for persona `index`
/// (`index == 0` matches [`derive_persona_dh_seed`]).
pub fn derive_persona_dh_seed_for_index(
    persona_drawer_secret: &[u8; 32],
    index: u32,
) -> Zeroizing<[u8; 32]> {
    let info = format!("persona/{index}");
    Zeroizing::new(hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-persona-dh-v1",
        info.as_bytes(),
    ))
}

/// Derives an unlinkable per-persona device slot from `base_device_slot_hex`.
/// Index `0` keeps `base_device_slot_hex` verbatim for compatibility with `persona/0` recovery.
pub fn derive_persona_device_slot(
    persona_drawer_secret: &[u8; 32],
    base_device_slot_hex: &str,
    index: u32,
) -> String {
    if index == 0 || base_device_slot_hex.is_empty() {
        return base_device_slot_hex.to_string();
    }
    let info = format!("persona/{index}/slot/{base_device_slot_hex}");
    let digest = hkdf_derive_32(
        persona_drawer_secret,
        b"subverse-persona-slot-v1",
        info.as_bytes(),
    );
    hex::encode(&digest[..8])
}

fn default_hop_depth() -> u32 {
    1
}

/// Per-persona persisted keystore record (hot working keys + 1- or 2-hop delegation bundle).
#[derive(Clone, serde::Serialize, serde::Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PersistedPersonaRecord {
    pub index: u32,
    pub is_anonymous: bool,
    #[serde(default)]
    pub cold_derived: bool,
    pub label: String,
    pub avatar_glyph: String,
    #[serde(default)]
    pub root_published: bool,
    pub root_address: String,
    pub root_id_bytes: [u8; 32],
    pub root_pk: [u8; 32],
    pub deleg_bundle_edn: String,
    pub working_sk: [u8; 32],
    pub working_pk: [u8; 32],
    pub working_dh_sk: [u8; 32],
    pub working_dh_pk: [u8; 32],
    pub persona_dh_sk: [u8; 32],
    pub persona_dh_pk: [u8; 32],
    #[serde(default = "default_hop_depth")]
    pub hop_depth: u32,
    #[serde(default)]
    pub child_hash: [u8; 32],
}

/// On-device persisted keystore record after Drawer-Split wipe (`master_seed` and `root_sk` omitted!).
#[derive(Clone, serde::Serialize, serde::Deserialize, Zeroize, ZeroizeOnDrop)]
pub struct PersistedDrawerStateV1 {
    pub root_address: String,
    pub root_id_bytes: [u8; 32],
    pub root_pk: [u8; 32],
    pub deleg_bundle_edn: String,
    pub working_sk: [u8; 32],
    pub working_pk: [u8; 32],
    pub working_dh_sk: [u8; 32],
    pub working_dh_pk: [u8; 32],
    pub vault_master_secret: [u8; 32],
    pub persona_drawer_secret: [u8; 32],
    pub device_slot_hex: String,
    pub profile_completed: bool,
    #[serde(default = "default_hop_depth")]
    pub hop_depth: u32,
    #[serde(default)]
    pub persona_dh_sk: [u8; 32],
    #[serde(default)]
    pub persona_dh_pk: [u8; 32],
    #[serde(default)]
    pub known_device_slots: Vec<String>,
    #[serde(default)]
    pub child_hash: [u8; 32],
    #[serde(default)]
    pub personas: Vec<PersistedPersonaRecord>,
    #[serde(default)]
    pub next_persona_index: u32,
    #[serde(default)]
    pub active_root_address: String,
}

impl PersistedDrawerStateV1 {
    /// Returns all persisted personas cleanly, synthesizing index `0` from top-level fields
    /// if `personas` was omitted in a legacy `drawer_bundle_v1` record.
    pub fn normalized_personas(&self) -> Vec<PersistedPersonaRecord> {
        if !self.personas.is_empty() {
            let mut list = self.personas.clone();
            if !self.deleg_bundle_edn.is_empty() {
                if let Some(p0) = list.iter_mut().find(|p| p.index == 0) {
                    p0.deleg_bundle_edn = self.deleg_bundle_edn.clone();
                    p0.hop_depth = if self.hop_depth > 0 { self.hop_depth } else { 1 };
                    p0.child_hash = self.child_hash;
                    if self.working_pk != [0u8; 32] {
                        p0.working_sk = self.working_sk;
                        p0.working_pk = self.working_pk;
                    }
                    if self.working_dh_pk != [0u8; 32] {
                        p0.working_dh_sk = self.working_dh_sk;
                        p0.working_dh_pk = self.working_dh_pk;
                    }
                }
            }
            return list;
        }
        vec![PersistedPersonaRecord {
            index: 0,
            is_anonymous: false,
            cold_derived: true,
            label: String::new(),
            avatar_glyph: "🙂".to_string(),
            root_published: true,
            root_address: self.root_address.clone(),
            root_id_bytes: self.root_id_bytes,
            root_pk: self.root_pk,
            deleg_bundle_edn: self.deleg_bundle_edn.clone(),
            working_sk: self.working_sk,
            working_pk: self.working_pk,
            working_dh_sk: self.working_dh_sk,
            working_dh_pk: self.working_dh_pk,
            persona_dh_sk: self.persona_dh_sk,
            persona_dh_pk: self.persona_dh_pk,
            hop_depth: if self.hop_depth > 0 { self.hop_depth } else { 1 },
            child_hash: self.child_hash,
        }]
    }

    /// Ensures `next_persona_index`, `active_root_address`, and top-level legacy fields stay consistent.
    pub fn sync_legacy_fields_from_active(&mut self) {
        if self.personas.is_empty() {
            return;
        }
        let max_next = self
            .personas
            .iter()
            .map(|p| p.index.saturating_add(1))
            .max()
            .unwrap_or(1);
        if self.next_persona_index < max_next {
            self.next_persona_index = max_next;
        }
        if self.active_root_address.is_empty()
            || !self
                .personas
                .iter()
                .any(|p| p.root_address == self.active_root_address)
        {
            self.active_root_address = self.personas[0].root_address.clone();
        }
        if let Some(anchor) = self
            .personas
            .iter()
            .find(|p| p.index == 0)
            .or_else(|| self.personas.first())
            .cloned()
        {
            self.root_address = anchor.root_address.clone();
            self.root_id_bytes = anchor.root_id_bytes;
            self.root_pk = anchor.root_pk;
            self.deleg_bundle_edn = anchor.deleg_bundle_edn.clone();
            self.working_sk = anchor.working_sk;
            self.working_pk = anchor.working_pk;
            self.working_dh_sk = anchor.working_dh_sk;
            self.working_dh_pk = anchor.working_dh_pk;
            self.persona_dh_sk = anchor.persona_dh_sk;
            self.persona_dh_pk = anchor.persona_dh_pk;
            self.hop_depth = anchor.hop_depth;
            self.child_hash = anchor.child_hash;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bip39_english_wordlist_matches_canonical_sha256() {
        let digest = hex::encode(Sha256::digest(BIP39_ENGLISH_RAW.as_bytes()));
        assert_eq!(
            digest,
            "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda"
        );
        assert_eq!(wordlist().len(), 2048);
    }

    #[test]
    fn bip39_official_trezor_test_vectors() {
        // Vector 1: all-zero 128-bit entropy
        let z16 = [0u8; 16];
        let words1 = entropy_to_mnemonic_12(&z16);
        assert_eq!(
            words1.join(" "),
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        );
        let (parsed1, dec1) = validate_and_decode_mnemonic_12(&words1.join(" ")).unwrap();
        assert_eq!(*dec1, z16);
        let seed1 = mnemonic_to_bip39_seed(&parsed1, "TREZOR");
        assert_eq!(
            hex::encode(*seed1),
            "c55257c360c07c72029aebc1b53c05ed0362ada38ead3e3e9efa3708e53495531f09a6987599d18264c1e1c92f2cf141630c7a3c4ab7c81b2f001698e7463b04"
        );

        // Vector 2: 7f7f...7f (128-bit)
        let h16 = [0x7fu8; 16];
        let words2 = entropy_to_mnemonic_12(&h16);
        assert_eq!(
            words2.join(" "),
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        );
        let (parsed2, dec2) = validate_and_decode_mnemonic_12(&words2.join(" ")).unwrap();
        assert_eq!(*dec2, h16);
        let seed2 = mnemonic_to_bip39_seed(&parsed2, "TREZOR");
        assert_eq!(
            hex::encode(*seed2),
            "2e8905819b8723fe2c1d161860e5ee1830318dbf49a83bd451cfb8440c28bd6fa457fe1296106559a3c80937a1c1069be3a3a5bd381ee6260e8d9739fce1f607"
        );

        // Checksum tamper detection: swapping last word "about" -> "abandon" must fail!
        let bad = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon";
        assert!(validate_and_decode_mnemonic_12(bad).is_err());
    }

    #[test]
    fn entropy_mixer_fails_closed_on_bad_rng_or_insufficient_events() {
        let mut collector = EntropyCollector::new();
        let mut good_host = [0u8; 32];
        for (i, b) in good_host.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(37).wrapping_add(13);
        }

        // Rejects when user events < MIN_USER_ENTROPY_EVENTS if required
        assert!(extract_bip39_entropy_128(&good_host, &collector, true, "test").is_err());

        for i in 0..MIN_USER_ENTROPY_EVENTS {
            collector.record_event(&[b'a' + (i % 26) as u8], (i as u64) * 17_389);
        }
        assert!(collector.is_ready());

        // Rejects all-zero host RNG
        assert!(extract_bip39_entropy_128(&[0u8; 32], &collector, true, "test").is_err());
        // Rejects repeating halves
        let mut rep = [0u8; 32];
        for i in 0..16 {
            rep[i] = i as u8;
            rep[16 + i] = i as u8;
        }
        assert!(extract_bip39_entropy_128(&rep, &collector, true, "test").is_err());
        // Rejects short host RNG
        assert!(extract_bip39_entropy_128(&good_host[..16], &collector, true, "test").is_err());

        // Succeeds with healthy OS + Host + User entropy and produces valid 12-word mnemonic
        let ent1 = extract_bip39_entropy_128(&good_host, &collector, true, "test").unwrap();
        let ent2 = extract_bip39_entropy_128(&good_host, &collector, true, "test").unwrap();
        assert_ne!(*ent1, *ent2);
        let words = entropy_to_mnemonic_12(&ent1);
        assert_eq!(words.len(), 12);
        validate_and_decode_mnemonic_12(&words.join(" ")).unwrap();
    }
}
