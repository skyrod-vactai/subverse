//! Out-of-band single-scan QR introduction protocol, SAS visual verification,
//! and Public Profile field-checkbox builder.

use crate::ui_model::{ParsedProfileDraft, ProfileFieldItem, ProfileFieldKind};
use base64ct::{Base64UrlUnpadded, Encoding};
use graph_store::{
    aead_open, aead_seal, derive_stream_capability, encode_b64, hkdf_derive_32, kem_decapsulate,
    kem_encapsulate, signing_keypair_from_seed,
};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

pub const QR_URI_PREFIX: &str = "subverse:intro2:";
pub const PAIR_QR_URI_PREFIX: &str = "subverse:pair2:";
pub const QR_TTL_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPairQrPayload {
    pub new_working_pk_hash: [u8; 32],
    pub new_ephem_kem_hash: [u8; 32],
    pub secret_k: [u8; 32],
    pub dial_hints: Vec<String>,
}

/// Encodes `(SHA-256(new_working_pk), SHA-256(new_ephemeral_kem_pub), secret_k, dial_hints)`
/// into a compact 97-byte + hints QR URI (`subverse:pair2:<base64url>`) for local device pairing.
pub fn encode_pair_qr_payload(
    new_working_pk: &[u8],
    new_ephemeral_kem_pub: &[u8],
    secret_k: &[u8; 32],
    dial_hints: &[String],
) -> String {
    let joined_hints = dial_hints
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join("\n");
    let hint_bytes = joined_hints.as_bytes();
    let wpk_hash: [u8; 32] = Sha256::digest(new_working_pk).into();
    let ekem_hash: [u8; 32] = Sha256::digest(new_ephemeral_kem_pub).into();

    let mut raw = Vec::with_capacity(1 + 32 + 32 + 32 + hint_bytes.len());
    raw.push(2u8);
    raw.extend_from_slice(&wpk_hash);
    raw.extend_from_slice(&ekem_hash);
    raw.extend_from_slice(secret_k);
    raw.extend_from_slice(hint_bytes);

    format!("{PAIR_QR_URI_PREFIX}{}", encode_b64(&raw))
}

/// Parses and validates a `subverse:pair2:<base64url>` device pairing QR payload.
pub fn decode_pair_qr_payload(raw_qr: &str) -> Result<DecodedPairQrPayload, String> {
    let trimmed = raw_qr.trim();
    let encoded = trimmed
        .strip_prefix(PAIR_QR_URI_PREFIX)
        .ok_or_else(|| "Not a valid Subverse device pairing QR code".to_string())?;

    let mut buf = vec![0u8; encoded.len() + 4];
    let decoded = Base64UrlUnpadded::decode(encoded, &mut buf)
        .map_err(|_| "Malformed base64url in device pairing QR code".to_string())?;

    if decoded.len() < 97 {
        return Err("Device pairing QR payload is truncated".to_string());
    }
    if decoded[0] != 2 {
        return Err(format!("Unsupported device pairing QR version {}", decoded[0]));
    }

    let mut new_working_pk_hash = [0u8; 32];
    new_working_pk_hash.copy_from_slice(&decoded[1..33]);
    let mut new_ephem_kem_hash = [0u8; 32];
    new_ephem_kem_hash.copy_from_slice(&decoded[33..65]);
    let mut secret_k = [0u8; 32];
    secret_k.copy_from_slice(&decoded[65..97]);

    let dial_hints = if decoded.len() > 97 {
        String::from_utf8_lossy(&decoded[97..])
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };

    Ok(DecodedPairQrPayload {
        new_working_pk_hash,
        new_ephem_kem_hash,
        secret_k,
        dial_hints,
    })
}

const SAS_EMOJIS: [&str; 32] = [
    "🦊", "🐙", "🦉", "🐢", "🐝", "🐬", "🦋", "🍄", "🌻", "🌲", "⚡", "🔥", "🌙", "🌈", "⚓", "🧭",
    "🔮", "🎸", "🚀", "🏔️", "🌊", "🍎", "🍒", "🥑", "🥨", "☕", "🔑", "🛡️", "💎", "🎲", "🎯", "🪁",
];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedQrPayload {
    pub presenter_root: [u8; 32],
    pub presenter_root_address: String,
    pub presenter_kem_hash: [u8; 32],
    pub secret_k: [u8; 32],
    pub dial_hints: Vec<String>,
}

/// Encodes `(presenter_root, SHA-256(presenter_kem_pub), secret_k, dial_hints)` into a compact,
/// low-density QR string (`subverse:intro2:<base64url>`).
pub fn encode_qr_payload(
    presenter_root: &[u8; 32],
    presenter_kem_pub: &[u8],
    secret_k: &[u8; 32],
    dial_hints: &[String],
) -> String {
    let joined_hints = dial_hints
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join("\n");
    let hint_bytes = joined_hints.as_bytes();
    let kem_hash: [u8; 32] = Sha256::digest(presenter_kem_pub).into();

    let mut raw = Vec::with_capacity(1 + 32 + 32 + 32 + hint_bytes.len());
    raw.push(2u8); // version 2
    raw.extend_from_slice(presenter_root);
    raw.extend_from_slice(&kem_hash);
    raw.extend_from_slice(secret_k);
    raw.extend_from_slice(hint_bytes);

    format!("{QR_URI_PREFIX}{}", encode_b64(&raw))
}

/// Parses and validates a `subverse:intro2:<base64url>` QR payload.
pub fn decode_qr_payload(raw_qr: &str) -> Result<DecodedQrPayload, String> {
    let trimmed = raw_qr.trim();
    let encoded = trimmed
        .strip_prefix(QR_URI_PREFIX)
        .ok_or_else(|| "Not a valid Subverse introduction QR code".to_string())?;

    let mut buf = vec![0u8; encoded.len() + 4];
    let decoded = Base64UrlUnpadded::decode(encoded, &mut buf)
        .map_err(|_| "Malformed base64url in introduction QR code".to_string())?;

    if decoded.len() < 97 {
        return Err("Introduction QR payload is truncated".to_string());
    }
    if decoded[0] != 2 {
        return Err(format!("Unsupported QR introduction version {}", decoded[0]));
    }

    let mut presenter_root = [0u8; 32];
    presenter_root.copy_from_slice(&decoded[1..33]);
    let mut presenter_kem_hash = [0u8; 32];
    presenter_kem_hash.copy_from_slice(&decoded[33..65]);
    let mut secret_k = [0u8; 32];
    secret_k.copy_from_slice(&decoded[65..97]);

    let dial_hints = if decoded.len() > 97 {
        String::from_utf8_lossy(&decoded[97..])
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect()
    } else {
        Vec::new()
    };

    Ok(DecodedQrPayload {
        presenter_root_address: encode_b64(&presenter_root),
        presenter_root,
        presenter_kem_hash,
        secret_k,
        dial_hints,
    })
}

/// Derives the one-time rendezvous stream `(stream_id, stream_key, stream_sk, stream_pk)`
/// from `secret_k` for the scanner -> presenter claim channel, and the reverse ack channel.
pub struct QrRendezvousChannel {
    pub stream_id: String,
    pub stream_key: [u8; 32],
    pub stream_secret: [u8; 32],
    pub signing_sk: [u8; 32],
    pub signing_pk: Vec<u8>,
}

pub fn derive_qr_rendezvous_channel(secret_k: &[u8; 32], role: &[u8]) -> QrRendezvousChannel {
    let stream_secret = hkdf_derive_32(secret_k, b"subverse-qr-rv-stream-v2", role);
    let (stream_id, stream_key) = derive_stream_capability(&stream_secret);
    let sk_seed = hkdf_derive_32(secret_k, b"subverse-qr-rv-sk-v2", role);
    let (signing_sk, signing_pk) = signing_keypair_from_seed(&sk_seed);
    QrRendezvousChannel {
        stream_id,
        stream_key,
        stream_secret,
        signing_sk,
        signing_pk,
    }
}

/// Derives the PSK + KEM AEAD key `HKDF(kem_ss || secret_k)`.
pub fn derive_qr_kem_psk_key(
    kem_ss: &[u8; 32],
    secret_k: &[u8; 32],
    domain: &[u8],
) -> [u8; 32] {
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(kem_ss);
    ikm[32..64].copy_from_slice(secret_k);
    let out = hkdf_derive_32(&ikm, b"subverse-qr-kem-psk-v2", domain);
    ikm.zeroize();
    out
}

/// Derives the mutual-KEM + optical-PSK pair master `HKDF(ss_s2p || ss_p2s || secret_k)`.
pub fn derive_qr_mutual_pair_master(
    ss_s2p: &[u8; 32],
    ss_p2s: &[u8; 32],
    secret_k: &[u8; 32],
) -> [u8; 32] {
    let mut ikm = [0u8; 96];
    ikm[..32].copy_from_slice(ss_s2p);
    ikm[32..64].copy_from_slice(ss_p2s);
    ikm[64..96].copy_from_slice(secret_k);
    let out = hkdf_derive_32(&ikm, b"subverse-qr-pair-master-v2", b"mutual-kem-psk");
    ikm.zeroize();
    out
}

/// Canonical domain-separated challenge bytes signed by the signer's `delegate-chain` lock script.
/// Binds `secret_k`, `presenter_root`, `scanner_root`, and `SHA-256(signer_kem_pub)` together.
pub fn build_qr_challenge_bytes(
    secret_k: &[u8; 32],
    presenter_root: &[u8; 32],
    scanner_root: &[u8; 32],
    signer_kem_pub: &[u8],
) -> Vec<u8> {
    let kem_hash: [u8; 32] = Sha256::digest(signer_kem_pub).into();
    let mut out = Vec::with_capacity(28 + 32 * 4);
    out.extend_from_slice(b"subverse-qr-challenge-v2:");
    out.extend_from_slice(secret_k);
    out.extend_from_slice(presenter_root);
    out.extend_from_slice(scanner_root);
    out.extend_from_slice(&kem_hash);
    out
}

/// Derives a symmetric 2-emoji + 4-digit Short Authentication String (SAS) from
/// `(secret_or_master, root_a, root_b)` (order-independent so both Alice and Bob see identical badges).
pub fn derive_qr_sas(
    secret_or_master: &[u8; 32],
    root_a: &[u8; 32],
    root_b: &[u8; 32],
) -> (String, String) {
    let (first, second) = if root_a <= root_b {
        (root_a, root_b)
    } else {
        (root_b, root_a)
    };
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(first);
    info.extend_from_slice(second);
    let digest = hkdf_derive_32(secret_or_master, b"subverse-qr-sas-v2", &info);
    let e1 = SAS_EMOJIS[(digest[0] as usize) % SAS_EMOJIS.len()];
    let e2 = SAS_EMOJIS[(digest[1] as usize) % SAS_EMOJIS.len()];
    let code_num = u16::from_be_bytes([digest[2], digest[3]]) % 10_000;
    (format!("{e1} {e2}"), format!("{code_num:04}"))
}

/// Derives a symmetric 2-emoji + 4-digit SAS for local device pairing from
/// `(secret_k, root_id, new_working_pk_or_hash)` so both devices verify zero MITM substitution.
pub fn derive_pair_sas(
    secret_k: &[u8; 32],
    root_id: &[u8; 32],
    new_working_pk_or_hash: &[u8],
) -> (String, String) {
    let wpk_hash: [u8; 32] = if new_working_pk_or_hash.len() == 32 {
        new_working_pk_or_hash.try_into().unwrap()
    } else {
        Sha256::digest(new_working_pk_or_hash).into()
    };
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(root_id);
    info.extend_from_slice(&wpk_hash);
    let digest = hkdf_derive_32(secret_k, b"subverse-pair-sas-v2", &info);
    let e1 = SAS_EMOJIS[(digest[0] as usize) % SAS_EMOJIS.len()];
    let e2 = SAS_EMOJIS[(digest[1] as usize) % SAS_EMOJIS.len()];
    let code_num = u16::from_be_bytes([digest[2], digest[3]]) % 10_000;
    (format!("{e1} {e2}"), format!("{code_num:04}"))
}

/// Generates a designated-verifier, deniable Hybrid KEM challenge `(kem_ciphertext, expected_proof_tag)`
/// matching `kcats` stdlib `kem-link-challenge` byte-for-byte.
pub fn build_kem_link_challenge(
    target_kem_pk: &[u8],
    current_id: &str,
    other_id: &str,
    peer_id: &str,
) -> Result<(Vec<u8>, [u8; 32]), String> {
    let ctx = format!("subverse-id-link-v2:{current_id}|{other_id}|{peer_id}");
    let (ct, mut ss) =
        kem_encapsulate(target_kem_pk, ctx.as_bytes()).map_err(|e| e.to_string())?;
    let tag = hkdf_derive_32(&ss, b"subverse-kem-link-salt-v2", ctx.as_bytes());
    ss.zeroize();
    Ok((ct, tag))
}

/// Decapsulates a `kem-link-challenge` ciphertext and computes the 32-byte deniable proof tag
/// matching `kcats` stdlib `kem-link-respond` byte-for-byte.
pub fn respond_kem_link_challenge(
    my_kem_seed: &[u8; 32],
    kem_ciphertext: &[u8],
    current_id: &str,
    other_id: &str,
    peer_id: &str,
) -> Result<[u8; 32], String> {
    let ctx = format!("subverse-id-link-v2:{current_id}|{other_id}|{peer_id}");
    let mut ss =
        kem_decapsulate(my_kem_seed, kem_ciphertext, ctx.as_bytes()).map_err(|e| e.to_string())?;
    let tag = hkdf_derive_32(&ss, b"subverse-kem-link-salt-v2", ctx.as_bytes());
    ss.zeroize();
    Ok(tag)
}

pub fn constant_time_eq_tag(a: &[u8; 32], b: &[u8; 32]) -> bool {
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

pub fn seal_qr_keyed_envelope(
    key: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    aead_seal(key, &[], aad, plaintext).map_err(|e| e.to_string())
}

pub fn open_qr_keyed_envelope(
    key: &[u8; 32],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    aead_open(key, &[], aad, ciphertext).map_err(|e| e.to_string())
}

/// Parses a vCard string ("My Contact" on Android or `.vcf` on Desktop) into privacy-safe
/// candidate fields for the Getting Started Public Profile step:
/// - `display_name` populated
/// - `Phone`, `Email`, `Organization`, `Address` default to `publish_public = false`
/// - First postal address also pre-fills `private_shipping_address` with `save_shipping_privately = true`
pub fn build_profile_draft_from_vcard(vcf_raw: &str) -> ParsedProfileDraft {
    let unfolded = vcf_raw.replace("\r\n", "\n");
    let mut full_name = String::new();
    let mut first_name = String::new();
    let mut last_name = String::new();
    let mut bio = String::new();
    let mut fields: Vec<ProfileFieldItem> = Vec::new();
    let mut first_shipping = String::new();

    for raw_line in unfolded.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.eq_ignore_ascii_case("BEGIN:VCARD")
            || line.eq_ignore_ascii_case("END:VCARD")
        {
            continue;
        }
        let Some((hdr, val_raw)) = line.split_once(':') else {
            continue;
        };
        let prop = hdr
            .split_once('.')
            .map(|(_, r)| r)
            .unwrap_or(hdr)
            .split(';')
            .next()
            .unwrap_or("")
            .to_ascii_uppercase();
        let val = val_raw
            .trim()
            .replace("\\n", "\n")
            .replace("\\,", ",")
            .replace("\\;", ";");
        if val.is_empty() {
            continue;
        }

        match prop.as_str() {
            "FN" if full_name.is_empty() => {
                full_name = val;
            }
            "N" => {
                let parts: Vec<&str> = val_raw.split(';').map(str::trim).collect();
                if let Some(l) = parts.first().filter(|s| !s.is_empty()) {
                    last_name = (*l).to_string();
                }
                if let Some(f) = parts.get(1).filter(|s| !s.is_empty()) {
                    first_name = (*f).to_string();
                }
            }
            "TEL" => {
                if !fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Phone && f.value == val)
                {
                    fields.push(ProfileFieldItem {
                        kind: ProfileFieldKind::Phone,
                        label: "Phone".to_string(),
                        value: val,
                        publish_public: false,
                    });
                }
            }
            "EMAIL" => {
                let clean = val.to_ascii_lowercase();
                if !fields
                    .iter()
                    .any(|f| f.kind == ProfileFieldKind::Email && f.value == clean)
                {
                    fields.push(ProfileFieldItem {
                        kind: ProfileFieldKind::Email,
                        label: "Email".to_string(),
                        value: clean,
                        publish_public: false,
                    });
                }
            }
            "ORG" => {
                let clean = val.split(';').next().unwrap_or("").trim().to_string();
                if !clean.is_empty()
                    && !fields
                        .iter()
                        .any(|f| f.kind == ProfileFieldKind::Organization && f.value == clean)
                {
                    fields.push(ProfileFieldItem {
                        kind: ProfileFieldKind::Organization,
                        label: "Organization".to_string(),
                        value: clean,
                        publish_public: false,
                    });
                }
            }
            "ADR" => {
                let parts: Vec<String> = val_raw
                    .split(';')
                    .map(|p| p.trim().replace("\\,", ","))
                    .collect();
                let formatted = [
                    parts.get(2).cloned().unwrap_or_default(),
                    parts.get(3).cloned().unwrap_or_default(),
                    parts.get(4).cloned().unwrap_or_default(),
                    parts.get(5).cloned().unwrap_or_default(),
                    parts.get(6).cloned().unwrap_or_default(),
                ]
                .into_iter()
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ");
                if !formatted.is_empty() {
                    if first_shipping.is_empty() {
                        first_shipping = formatted.clone();
                    }
                    fields.push(ProfileFieldItem {
                        kind: ProfileFieldKind::Address,
                        label: "Address".to_string(),
                        value: formatted,
                        publish_public: false,
                    });
                }
            }
            "NOTE" if bio.is_empty() => {
                bio = val;
            }
            _ => {}
        }
    }

    if full_name.is_empty() && (!first_name.is_empty() || !last_name.is_empty()) {
        full_name = format!("{first_name} {last_name}").trim().to_string();
    }

    let has_shipping = !first_shipping.is_empty();
    ParsedProfileDraft {
        display_name: full_name,
        bio,
        fields,
        private_shipping_address: first_shipping,
        save_shipping_privately: has_shipping,
    }
}

/// Synthesizes a valid RFC 6350 vCard from the user's checked public profile fields
/// so `vcard::parse_vcard_to_graph` decomposes them into canonical `Person`, `PhoneNumber`,
/// `EmailAddress`, `Organization`, and `PostalAddress` graph nodes & edges!
pub fn checked_fields_to_vcard(display_name: &str, bio: &str, fields: &[ProfileFieldItem]) -> String {
    let mut lines = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".to_string(),
        format!("FN:{}", display_name.trim()),
    ];
    let mut parts = display_name.trim().splitn(2, char::is_whitespace);
    let first = parts.next().unwrap_or("");
    let last = parts.next().unwrap_or("");
    lines.push(format!("N:{last};{first};;;"));

    if !bio.trim().is_empty() {
        lines.push(format!("NOTE:{}", bio.trim().replace('\n', "\\n")));
    }

    for f in fields {
        if !f.publish_public || f.value.trim().is_empty() {
            continue;
        }
        let v = f.value.trim();
        match f.kind {
            ProfileFieldKind::Phone => lines.push(format!("TEL:{v}")),
            ProfileFieldKind::Email => lines.push(format!("EMAIL:{v}")),
            ProfileFieldKind::Organization => lines.push(format!("ORG:{v}")),
            ProfileFieldKind::Address => {
                let segs: Vec<&str> = v.split(',').map(str::trim).collect();
                let street = segs.first().copied().unwrap_or(v);
                let city = segs.get(1).copied().unwrap_or("");
                let state = segs.get(2).copied().unwrap_or("");
                let zip = segs.get(3).copied().unwrap_or("");
                let country = segs.get(4).copied().unwrap_or("");
                lines.push(format!("ADR:;;{street};{city};{state};{zip};{country}"));
            }
        }
    }
    lines.push("END:VCARD".to_string());
    lines.join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph_store::kem_keypair_from_seed;

    #[test]
    fn qr_payload_round_trip_and_psk_kem_aead() {
        let bob_root = [0x11u8; 32];
        let (bob_kem_sk, bob_kem_pk) = kem_keypair_from_seed(b"bob-kem");
        let (alice_kem_sk, alice_kem_pk) = kem_keypair_from_seed(b"alice-kem");
        let secret_k = [0x42u8; 32];
        let hints = vec!["/ip4/192.168.1.25/tcp/40123/p2p/12D3KooWTest".to_string()];

        let qr = encode_qr_payload(&bob_root, &bob_kem_pk, &secret_k, &hints);
        assert!(qr.starts_with(QR_URI_PREFIX));
        let dec = decode_qr_payload(&qr).unwrap();
        assert_eq!(dec.presenter_root, bob_root);
        let exp_hash: [u8; 32] = Sha256::digest(&bob_kem_pk).into();
        assert_eq!(dec.presenter_kem_hash, exp_hash);
        assert_eq!(dec.secret_k, secret_k);
        assert_eq!(dec.dial_hints, hints);

        // Mutual KEM + PSK envelope round-trip
        let (ct_s2p, ss_s2p) = kem_encapsulate(&bob_kem_pk, b"subverse-qr-intro2-s2p").unwrap();
        let bob_ss_s2p = kem_decapsulate(&bob_kem_sk, &ct_s2p, b"subverse-qr-intro2-s2p").unwrap();
        assert_eq!(ss_s2p, bob_ss_s2p);

        let (ct_p2s, ss_p2s) = kem_encapsulate(&alice_kem_pk, b"subverse-qr-intro2-p2s").unwrap();
        let alice_ss_p2s =
            kem_decapsulate(&alice_kem_sk, &ct_p2s, b"subverse-qr-intro2-p2s").unwrap();
        assert_eq!(ss_p2s, alice_ss_p2s);

        let master_a = derive_qr_mutual_pair_master(&ss_s2p, &alice_ss_p2s, &secret_k);
        let master_b = derive_qr_mutual_pair_master(&bob_ss_s2p, &ss_p2s, &secret_k);
        assert_eq!(master_a, master_b);

        let alice_root = [0x22u8; 32];
        assert_eq!(
            derive_qr_sas(&master_a, &alice_root, &bob_root),
            derive_qr_sas(&master_b, &bob_root, &alice_root)
        );

        let pt = b"signed-intro-claim";
        let aad = b"qr-v2";
        let k_claim = derive_qr_kem_psk_key(&ss_s2p, &secret_k, b"qr-claim-v2");
        let ct = seal_qr_keyed_envelope(&k_claim, aad, pt).unwrap();
        let opened = open_qr_keyed_envelope(&k_claim, aad, &ct).unwrap();
        assert_eq!(opened, pt);

        let wrong_k = derive_qr_kem_psk_key(&ss_s2p, &[0x43u8; 32], b"qr-claim-v2");
        assert!(open_qr_keyed_envelope(&wrong_k, aad, &ct).is_err());
    }

    #[test]
    fn vcard_draft_defaults_sensitive_fields_unchecked_for_public() {
        let sample = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Jane Doe\r\nTEL:+1-555-234-5678\r\nEMAIL:jane@example.com\r\nADR:;;123 Maple St;Boulder;CO;80302;USA\r\nEND:VCARD";
        let draft = build_profile_draft_from_vcard(sample);
        assert_eq!(draft.display_name, "Jane Doe");
        assert_eq!(draft.fields.len(), 3);
        assert!(draft.fields.iter().all(|f| !f.publish_public));
        assert!(draft.save_shipping_privately);
        assert!(draft.private_shipping_address.contains("123 Maple St"));
    }

    #[test]
    fn pair_qr_and_deniable_kem_link_challenge_match_security_invariants() {
        let (_, new_wpk) = signing_keypair_from_seed(b"new-device-wk");
        let (_, new_epk) = kem_keypair_from_seed(b"new-device-ephem-kem");
        let secret_k = [0x99u8; 32];
        let hints = vec!["/ip4/192.168.1.9/tcp/40123/p2p/12D3KooWPair".to_string()];

        let uri = encode_pair_qr_payload(&new_wpk, &new_epk, &secret_k, &hints);
        assert!(uri.starts_with(PAIR_QR_URI_PREFIX));
        let dec = decode_pair_qr_payload(&uri).unwrap();
        let exp_wpk_h: [u8; 32] = Sha256::digest(&new_wpk).into();
        let exp_ekem_h: [u8; 32] = Sha256::digest(&new_epk).into();
        assert_eq!(dec.new_working_pk_hash, exp_wpk_h);
        assert_eq!(dec.new_ephem_kem_hash, exp_ekem_h);
        assert_eq!(dec.secret_k, secret_k);
        assert_eq!(dec.dial_hints, hints);

        let root_id = [0x77u8; 32];
        let (e1, c1) = derive_pair_sas(&secret_k, &root_id, &new_wpk);
        let (e2, c2) = derive_pair_sas(&secret_k, &root_id, &dec.new_working_pk_hash);
        assert_eq!((e1, c1), (e2, c2));

        let (alice_kem_sk, alice_kem_pk) = kem_keypair_from_seed(b"alice-main-kem");
        let (eve_kem_sk, _eve_kem_pk) = kem_keypair_from_seed(b"eve-kem");

        // Designated-verifier deniability: Joe creates `(ct, expected_tag)` using ONLY Alice's public KEM key!
        let (ct, expected_tag) =
            build_kem_link_challenge(&alice_kem_pk, "anon-42", "alice-root", "joe-root").unwrap();
        let alice_tag = respond_kem_link_challenge(
            &alice_kem_sk,
            &ct,
            "anon-42",
            "alice-root",
            "joe-root",
        )
        .unwrap();
        assert!(constant_time_eq_tag(&alice_tag, &expected_tag));

        // Wrong peer context rejected
        let wrong_peer_tag = respond_kem_link_challenge(
            &alice_kem_sk,
            &ct,
            "anon-42",
            "alice-root",
            "eve-root",
        )
        .unwrap();
        assert!(!constant_time_eq_tag(&wrong_peer_tag, &expected_tag));

        // Eve cannot forge Alice's response
        let eve_tag =
            respond_kem_link_challenge(&eve_kem_sk, &ct, "anon-42", "alice-root", "joe-root")
                .unwrap();
        assert!(!constant_time_eq_tag(&eve_tag, &expected_tag));
    }
}
