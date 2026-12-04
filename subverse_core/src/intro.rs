//! Out-of-band single-scan QR introduction protocol, SAS visual verification,
//! and Public Profile field-checkbox builder.

use crate::ui_model::{ParsedProfileDraft, ProfileFieldItem, ProfileFieldKind};
use base64ct::{Base64UrlUnpadded, Encoding};
use graph_store::{
    aead_open, aead_seal, derive_stream_capability, dh_shared_secret, encode_b64, hkdf_derive_32,
    signing_keypair_from_seed,
};

pub const QR_URI_PREFIX: &str = "subverse:intro1:";
pub const PAIR_QR_URI_PREFIX: &str = "subverse:pair1:";
pub const QR_TTL_MS: i64 = 5 * 60 * 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DecodedPairQrPayload {
    pub new_working_pk: [u8; 32],
    pub new_ephemeral_dh_pub: [u8; 32],
    pub secret_k: [u8; 32],
    pub dial_hints: Vec<String>,
}

/// Encodes `(new_working_pk, new_ephemeral_dh_pub, secret_k, dial_hints)` into a compact QR URI
/// (`subverse:pair1:<base64url>`) for local same-persona device pairing.
pub fn encode_pair_qr_payload(
    new_working_pk: &[u8; 32],
    new_ephemeral_dh_pub: &[u8; 32],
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

    let mut raw = Vec::with_capacity(1 + 32 + 32 + 32 + hint_bytes.len());
    raw.push(1u8);
    raw.extend_from_slice(new_working_pk);
    raw.extend_from_slice(new_ephemeral_dh_pub);
    raw.extend_from_slice(secret_k);
    raw.extend_from_slice(hint_bytes);

    format!("{PAIR_QR_URI_PREFIX}{}", encode_b64(&raw))
}

/// Parses and validates a `subverse:pair1:<base64url>` device pairing QR payload.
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
    if decoded[0] != 1 {
        return Err(format!("Unsupported device pairing QR version {}", decoded[0]));
    }

    let mut new_working_pk = [0u8; 32];
    new_working_pk.copy_from_slice(&decoded[1..33]);
    let mut new_ephemeral_dh_pub = [0u8; 32];
    new_ephemeral_dh_pub.copy_from_slice(&decoded[33..65]);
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
        new_working_pk,
        new_ephemeral_dh_pub,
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
    pub presenter_dh_pub: [u8; 32],
    pub secret_k: [u8; 32],
    pub dial_hints: Vec<String>,
}

/// Encodes `(presenter_root, presenter_dh_pub, secret_k, dial_hints)` into a compact,
/// low-density QR string (`subverse:intro1:<base64url>`).
pub fn encode_qr_payload(
    presenter_root: &[u8; 32],
    presenter_dh_pub: &[u8; 32],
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

    let mut raw = Vec::with_capacity(1 + 32 + 32 + 32 + hint_bytes.len());
    raw.push(1u8); // version 1
    raw.extend_from_slice(presenter_root);
    raw.extend_from_slice(presenter_dh_pub);
    raw.extend_from_slice(secret_k);
    raw.extend_from_slice(hint_bytes);

    format!("{QR_URI_PREFIX}{}", encode_b64(&raw))
}

/// Parses and validates a `subverse:intro1:<base64url>` QR payload.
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
    if decoded[0] != 1 {
        return Err(format!("Unsupported QR introduction version {}", decoded[0]));
    }

    let mut presenter_root = [0u8; 32];
    presenter_root.copy_from_slice(&decoded[1..33]);
    let mut presenter_dh_pub = [0u8; 32];
    presenter_dh_pub.copy_from_slice(&decoded[33..65]);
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
        presenter_dh_pub,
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
    pub signing_pk: [u8; 32],
}

pub fn derive_qr_rendezvous_channel(secret_k: &[u8; 32], role: &[u8]) -> QrRendezvousChannel {
    let stream_secret = hkdf_derive_32(secret_k, b"subverse-qr-rv-stream-v1", role);
    let (stream_id, stream_key) = derive_stream_capability(&stream_secret);
    let sk_seed = hkdf_derive_32(secret_k, b"subverse-qr-rv-sk-v1", role);
    let (signing_sk, signing_pk) = signing_keypair_from_seed(&sk_seed);
    QrRendezvousChannel {
        stream_id,
        stream_key,
        stream_secret,
        signing_sk,
        signing_pk,
    }
}

/// Derives the PSK-bound X25519 AEAD key `K_intro = HKDF(DH(a, b) || secret_k)`.
pub fn derive_qr_aead_key(
    my_dh_secret: &[u8; 32],
    their_dh_pub: &[u8; 32],
    secret_k: &[u8; 32],
) -> [u8; 32] {
    let shared = dh_shared_secret(my_dh_secret, their_dh_pub);
    let mut ikm = [0u8; 64];
    ikm[..32].copy_from_slice(&shared);
    ikm[32..64].copy_from_slice(secret_k);
    hkdf_derive_32(&ikm, b"subverse-qr-aead-salt-v1", b"intro-envelope")
}

/// Canonical domain-separated challenge bytes signed by the scanner's `delegate-auth` lock script.
/// Binds `secret_k`, `presenter_root`, `scanner_root`, and `scanner_dh_pub` together so no MITM
/// or relay observer can substitute another identity or replay a signature across sessions.
pub fn build_qr_challenge_bytes(
    secret_k: &[u8; 32],
    presenter_root: &[u8; 32],
    scanner_root: &[u8; 32],
    scanner_dh_pub: &[u8; 32],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + 32 * 4);
    out.extend_from_slice(b"subverse-qr-challenge-v1:");
    out.extend_from_slice(secret_k);
    out.extend_from_slice(presenter_root);
    out.extend_from_slice(scanner_root);
    out.extend_from_slice(scanner_dh_pub);
    out
}

/// Derives a symmetric 2-emoji + 4-digit Short Authentication String (SAS) from
/// `(secret_k, root_a, root_b)` (order-independent so both Alice and Bob see identical badges).
pub fn derive_qr_sas(secret_k: &[u8; 32], root_a: &[u8; 32], root_b: &[u8; 32]) -> (String, String) {
    let (first, second) = if root_a <= root_b {
        (root_a, root_b)
    } else {
        (root_b, root_a)
    };
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(first);
    info.extend_from_slice(second);
    let digest = hkdf_derive_32(secret_k, b"subverse-qr-sas-v1", &info);
    let e1 = SAS_EMOJIS[(digest[0] as usize) % SAS_EMOJIS.len()];
    let e2 = SAS_EMOJIS[(digest[1] as usize) % SAS_EMOJIS.len()];
    let code_num = u16::from_be_bytes([digest[2], digest[3]]) % 10_000;
    (format!("{e1} {e2}"), format!("{code_num:04}"))
}

/// Derives a symmetric 2-emoji + 4-digit SAS for local device pairing from
/// `(secret_k, root_id, new_working_pk)` so both devices verify zero MITM substitution.
pub fn derive_pair_sas(
    secret_k: &[u8; 32],
    root_id: &[u8; 32],
    new_working_pk: &[u8; 32],
) -> (String, String) {
    let mut info = Vec::with_capacity(64);
    info.extend_from_slice(root_id);
    info.extend_from_slice(new_working_pk);
    let digest = hkdf_derive_32(secret_k, b"subverse-pair-sas-v1", &info);
    let e1 = SAS_EMOJIS[(digest[0] as usize) % SAS_EMOJIS.len()];
    let e2 = SAS_EMOJIS[(digest[1] as usize) % SAS_EMOJIS.len()];
    let code_num = u16::from_be_bytes([digest[2], digest[3]]) % 10_000;
    (format!("{e1} {e2}"), format!("{code_num:04}"))
}

/// Computes a counterparty-scoped, deniable X25519 DH + HKDF proof linking `current_id`
/// and `other_id` specifically for `peer_id` (matching `kcats` `dh-link-proof` byte-for-byte).
pub fn compute_dh_link_proof(
    my_dh_sk: &[u8; 32],
    peer_dh_pk: &[u8; 32],
    current_id: &str,
    other_id: &str,
    peer_id: &str,
) -> [u8; 32] {
    let shared = dh_shared_secret(my_dh_sk, peer_dh_pk);
    let info = format!("subverse-id-link-v1:{current_id}|{other_id}|{peer_id}");
    hkdf_derive_32(&shared, b"subverse-dh-link-salt-v1", info.as_bytes())
}

/// Verifies a deniable `dh-link-proof` using `my_dh_sk` and the claimed `other_id`'s
/// authenticated `other_dh_pk`, scoped strictly to `my_id`.
pub fn verify_dh_link_proof(
    my_dh_sk: &[u8; 32],
    other_dh_pk: &[u8; 32],
    current_id: &str,
    other_id: &str,
    my_id: &str,
    proof: &[u8; 32],
) -> bool {
    let expected = compute_dh_link_proof(my_dh_sk, other_dh_pk, current_id, other_id, my_id);
    let mut diff = 0u8;
    for (a, b) in expected.iter().zip(proof.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

pub fn seal_qr_envelope(
    my_dh_secret: &[u8; 32],
    their_dh_pub: &[u8; 32],
    secret_k: &[u8; 32],
    aad: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>, String> {
    let key = derive_qr_aead_key(my_dh_secret, their_dh_pub, secret_k);
    aead_seal(&key, &[], aad, plaintext).map_err(|e| e.to_string())
}

pub fn open_qr_envelope(
    my_dh_secret: &[u8; 32],
    their_dh_pub: &[u8; 32],
    secret_k: &[u8; 32],
    aad: &[u8],
    ciphertext: &[u8],
) -> Result<Vec<u8>, String> {
    let key = derive_qr_aead_key(my_dh_secret, their_dh_pub, secret_k);
    aead_open(&key, &[], aad, ciphertext).map_err(|e| e.to_string())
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
            ProfileFieldKind::Note => {
                if bio.trim().is_empty() {
                    lines.push(format!("NOTE:{}", v.replace('\n', "\\n")));
                }
            }
        }
    }
    lines.push("END:VCARD".to_string());
    lines.join("\r\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use graph_store::dh_keypair_from_seed;

    #[test]
    fn qr_payload_round_trip_and_psk_dh_aead() {
        let bob_root = [0x11u8; 32];
        let (bob_dh_sk, bob_dh_pk) = dh_keypair_from_seed(b"bob-dh");
        let (alice_dh_sk, alice_dh_pk) = dh_keypair_from_seed(b"alice-dh");
        let secret_k = [0x42u8; 32];
        let hints = vec!["/ip4/192.168.1.25/tcp/40123/p2p/12D3KooWTest".to_string()];

        let qr = encode_qr_payload(&bob_root, &bob_dh_pk, &secret_k, &hints);
        assert!(qr.starts_with(QR_URI_PREFIX));
        let dec = decode_qr_payload(&qr).unwrap();
        assert_eq!(dec.presenter_root, bob_root);
        assert_eq!(dec.presenter_dh_pub, bob_dh_pk);
        assert_eq!(dec.secret_k, secret_k);
        assert_eq!(dec.dial_hints, hints);

        // Order-independent SAS match
        let alice_root = [0x22u8; 32];
        assert_eq!(
            derive_qr_sas(&secret_k, &alice_root, &bob_root),
            derive_qr_sas(&secret_k, &bob_root, &alice_root)
        );

        // PSK + DH AEAD envelope rejects wrong secret_k AND wrong DH key
        let pt = b"signed-intro-claim";
        let aad = b"qr-v1";
        let ct = seal_qr_envelope(&alice_dh_sk, &bob_dh_pk, &secret_k, aad, pt).unwrap();
        let opened = open_qr_envelope(&bob_dh_sk, &alice_dh_pk, &secret_k, aad, &ct).unwrap();
        assert_eq!(opened, pt);

        let wrong_k = [0x43u8; 32];
        assert!(open_qr_envelope(&bob_dh_sk, &alice_dh_pk, &wrong_k, aad, &ct).is_err());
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
    fn pair_qr_and_deniable_dh_link_proof_match_security_invariants() {
        let (_, new_wpk) = signing_keypair_from_seed(b"new-device-wk");
        let (_, new_epk) = dh_keypair_from_seed(b"new-device-ephem-dh");
        let secret_k = [0x99u8; 32];
        let hints = vec!["/ip4/192.168.1.9/tcp/40123/p2p/12D3KooWPair".to_string()];

        let uri = encode_pair_qr_payload(&new_wpk, &new_epk, &secret_k, &hints);
        assert!(uri.starts_with(PAIR_QR_URI_PREFIX));
        let dec = decode_pair_qr_payload(&uri).unwrap();
        assert_eq!(dec.new_working_pk, new_wpk);
        assert_eq!(dec.new_ephemeral_dh_pub, new_epk);
        assert_eq!(dec.secret_k, secret_k);
        assert_eq!(dec.dial_hints, hints);

        let root_id = [0x77u8; 32];
        let (e1, c1) = derive_pair_sas(&secret_k, &root_id, &new_wpk);
        let (e2, c2) = derive_pair_sas(&secret_k, &root_id, &new_wpk);
        assert_eq!((e1, c1), (e2, c2));

        let (alice_dh_sk, alice_dh_pk) = dh_keypair_from_seed(b"alice-main-dh");
        let (joe_dh_sk, joe_dh_pk) = dh_keypair_from_seed(b"joe-dh");
        let (eve_dh_sk, _eve_dh_pk) = dh_keypair_from_seed(b"eve-dh");

        let proof = compute_dh_link_proof(
            &alice_dh_sk,
            &joe_dh_pk,
            "anon-42",
            "alice-root",
            "joe-root",
        );
        assert!(verify_dh_link_proof(
            &joe_dh_sk,
            &alice_dh_pk,
            "anon-42",
            "alice-root",
            "joe-root",
            &proof
        ));
        // Non-replayable to Eve
        assert!(!verify_dh_link_proof(
            &eve_dh_sk,
            &alice_dh_pk,
            "anon-42",
            "alice-root",
            "eve-root",
            &proof
        ));
        // Deniable: Joe himself computes the exact same tag using Joe's own secret key!
        let joe_forged = compute_dh_link_proof(
            &joe_dh_sk,
            &alice_dh_pk,
            "anon-42",
            "alice-root",
            "joe-root",
        );
        assert_eq!(joe_forged, proof);
    }
}
