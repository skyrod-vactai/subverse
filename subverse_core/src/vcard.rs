//! RFC 2425 / 2426 / 6350 vCard (`.vcf`) parser & native `graph_node` ontology converter.
//!
//! Mirrors `graph_node/import_vcard.py`: decomposes each vCard into `Person`, `PhoneNumber`,
//! `CountryCode`, `AreaCode`, `EmailAddress`, `DomainName`, `Organization`, `ContactGroup`,
//! `PostalAddress`, `Street`, `City`, `StateOrProvince`, `Country`, and `PostalCode` nodes
//! plus `reachable_by`, `part_of`, `employed_by`, `member_of`, `has_address`, and `composed_of`
//! edges—all represented as first-class `kcats` `Association`s ready to seal into a stream.

use crate::mapper::{extract_assoc_entries, item_as_str};
use crate::ui_model::{
    NativeContactRecord, NativeEmailField, NativePhoneField, NativePostalAddress,
};
use kcats::derivation::*;
use kcats::fit;
use kcats::serialize;
use kcats::types::container::associative as assoc;
use kcats::types::container::pipe::db as kcats_db;
use kcats::types::container::List;
use kcats::types::Item;
use once_cell::sync::Lazy;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct ParsedContactGraph {
    /// Primary `Person` node associations (one per merged vCard contact), placed onto the stack
    /// or used as summary handles.
    pub primary_persons: Vec<Item>,
    /// Complete ordered list of `Node` and `Edge` `kcats` associations conforming to `graph_node`
    /// schemas (`contacts_and_address.json`, `people_and_family.json`, `telecom.json`, `email.json`).
    pub all_graph_events: Vec<Item>,
}

#[derive(Default, Clone)]
struct RawCard {
    full_name: String,
    first_name: String,
    last_name: String,
    emails: Vec<String>,
    tels: Vec<String>,
    adrs: Vec<Vec<String>>,
    org: String,
    categories: Vec<String>,
    notes: String,
}

pub fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in text.chars() {
        let mapped = match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'Á' | 'À' | 'Â' | 'Ã' | 'Ä' => Some('a'),
            'é' | 'è' | 'ê' | 'ë' | 'É' | 'È' | 'Ê' | 'Ë' => Some('e'),
            'í' | 'ì' | 'î' | 'ï' | 'Í' | 'Ì' | 'Î' | 'Ï' => Some('i'),
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' | 'Ó' | 'Ò' | 'Ô' | 'Õ' | 'Ö' => Some('o'),
            'ú' | 'ù' | 'û' | 'ü' | 'Ú' | 'Ù' | 'Û' | 'Ü' => Some('u'),
            'ç' | 'Ç' => Some('c'),
            'ñ' | 'Ñ' => Some('n'),
            c if c.is_ascii_alphanumeric() => Some(c.to_ascii_lowercase()),
            '_' => Some('_'),
            _ => None,
        };
        if let Some(c) = mapped {
            out.push(c);
            prev_sep = false;
        } else if !out.is_empty() && !prev_sep {
            out.push('_');
            prev_sep = true;
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "unnamed".to_string()
    } else {
        trimmed
    }
}

fn decode_quoted_printable(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'=' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn unescape_vcard_value(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('n') | Some('N') => out.push('\n'),
                Some(',') => out.push(','),
                Some(';') => out.push(';'),
                Some('\\') => out.push('\\'),
                Some(other) => {
                    out.push('\\');
                    out.push(other);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn unfold_vcard(raw: &str) -> String {
    // 1. Remove soft quoted-printable line breaks `=\r?\n`
    let normalized = raw.replace("\r\n", "\n");
    let mut qp_unfolded = String::with_capacity(normalized.len());
    let mut lines_iter = normalized.split('\n').peekable();
    while let Some(line) = lines_iter.next() {
        if let Some(stripped) = line.strip_suffix('=') {
            if lines_iter.peek().is_some() {
                qp_unfolded.push_str(stripped);
                continue;
            }
        }
        qp_unfolded.push_str(line);
        qp_unfolded.push('\n');
    }

    // 2. Unfold RFC 2425/6350 continuation lines starting with space or tab
    let mut out = String::with_capacity(qp_unfolded.len());
    for line in qp_unfolded.lines() {
        if let Some(rest) = line.strip_prefix(' ').or_else(|| line.strip_prefix('\t')) {
            if out.ends_with('\n') {
                out.pop();
            }
            out.push_str(rest);
            out.push('\n');
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

struct ParsedPhone {
    country_code: Option<String>,
    area_code: Option<String>,
    line_number: String,
    e164: String,
}

fn parse_phone_number(raw_phone: &str) -> ParsedPhone {
    let cleaned: String = raw_phone
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == '+')
        .collect();
    let mut country_code: Option<String> = None;
    let mut area_code: Option<String> = None;
    let mut line_number = raw_phone.trim().to_string();

    if cleaned.starts_with("+1") && cleaned.len() == 12 {
        country_code = Some("+1".to_string());
        area_code = Some(cleaned[2..5].to_string());
        line_number = format!("{}-{}", &cleaned[5..8], &cleaned[8..]);
    } else if cleaned.len() == 10 && cleaned.chars().all(|c| c.is_ascii_digit()) {
        country_code = Some("+1".to_string());
        area_code = Some(cleaned[0..3].to_string());
        line_number = format!("{}-{}", &cleaned[3..6], &cleaned[6..]);
    } else if cleaned.starts_with("+55") && (cleaned.len() == 13 || cleaned.len() == 14) {
        country_code = Some("+55".to_string());
        area_code = Some(cleaned[3..5].to_string());
        let split_at = cleaned.len() - 4;
        line_number = format!("{}-{}", &cleaned[5..split_at], &cleaned[split_at..]);
    } else if (cleaned.len() == 10 || cleaned.len() == 11) && cleaned.starts_with("41") {
        country_code = Some("+55".to_string());
        area_code = Some("41".to_string());
        let split_at = cleaned.len() - 4;
        line_number = format!("{}-{}", &cleaned[2..split_at], &cleaned[split_at..]);
    }

    let e164 = match (&country_code, &area_code) {
        (Some(cc), Some(ac)) => format!("{cc}{ac}{}", line_number.replace('-', "")),
        _ => {
            if !cleaned.is_empty() {
                cleaned
            } else {
                raw_phone.trim().to_string()
            }
        }
    };

    ParsedPhone {
        country_code,
        area_code,
        line_number,
        e164,
    }
}

fn make_assoc<I>(pairs: I) -> Item
where
    I: IntoIterator<Item = (&'static str, Item)>,
{
    let items: Vec<(assoc::KeyItem, Item)> = pairs
        .into_iter()
        .filter_map(|(k, v)| assoc::KeyItem::try_derive(k).ok().map(|ki| (ki, v)))
        .collect();
    assoc::Association::derive_iter(items).fit()
}

fn make_edge(source_id: &str, relation: &str, target_id: &str) -> Item {
    make_assoc([
        ("source_id", source_id.to_string().fit()),
        ("relation", relation.to_string().fit()),
        ("target_id", target_id.to_string().fit()),
    ])
}

pub fn parse_vcard_to_graph(raw_vcf: &str) -> ParsedContactGraph {
    let unfolded = unfold_vcard(raw_vcf);
    let mut cards: Vec<RawCard> = Vec::new();
    let mut current: Option<RawCard> = None;

    for raw_line in unfolded.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            current = Some(RawCard::default());
            continue;
        }
        if line.eq_ignore_ascii_case("END:VCARD") {
            if let Some(mut card) = current.take() {
                if card.full_name.is_empty() {
                    if !card.first_name.is_empty() || !card.last_name.is_empty() {
                        card.full_name =
                            format!("{} {}", card.first_name, card.last_name).trim().to_string();
                    } else if let Some(em) = card.emails.first() {
                        card.full_name = em.split('@').next().unwrap_or("Contact").to_string();
                    }
                }
                if (!card.full_name.is_empty() || !card.emails.is_empty() || !card.tels.is_empty())
                    && card.first_name.is_empty()
                    && !card.full_name.is_empty()
                {
                    let mut parts = card.full_name.splitn(2, char::is_whitespace);
                    card.first_name = parts.next().unwrap_or("").to_string();
                    if let Some(rest) = parts.next() {
                        card.last_name = rest.trim().to_string();
                    }
                }
                if !card.full_name.is_empty() || !card.emails.is_empty() || !card.tels.is_empty() {
                    cards.push(card);
                }
            }
            continue;
        }

        let Some(ref mut card) = current else {
            continue;
        };
        let Some((header_raw, val_raw)) = line.split_once(':') else {
            continue;
        };
        let header = match header_raw.split_once('.') {
            Some((prefix, rest))
                if prefix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') =>
            {
                rest
            }
            _ => header_raw,
        };
        let header_upper = header.to_ascii_uppercase();
        let prop_name = header_upper.split(';').next().unwrap_or("");

        let decoded = if header_upper.contains("ENCODING=QUOTED-PRINTABLE") {
            decode_quoted_printable(val_raw.trim())
        } else {
            val_raw.trim().to_string()
        };

        match prop_name {
            "FN" => {
                card.full_name = unescape_vcard_value(&decoded).trim().to_string();
            }
            "N" => {
                let parts: Vec<String> = decoded
                    .split(';')
                    .map(|p| unescape_vcard_value(p).trim().to_string())
                    .collect();
                if let Some(last) = parts.first() {
                    if !last.is_empty() {
                        card.last_name = last.clone();
                    }
                }
                if let Some(first) = parts.get(1) {
                    if !first.is_empty() {
                        card.first_name = first.clone();
                    }
                }
            }
            "EMAIL" => {
                let em = unescape_vcard_value(&decoded).trim().to_lowercase();
                if em.contains('@') && !card.emails.contains(&em) {
                    card.emails.push(em);
                }
            }
            "TEL" => {
                let tel = unescape_vcard_value(&decoded).trim().to_string();
                if !tel.is_empty() && !card.tels.contains(&tel) {
                    card.tels.push(tel);
                }
            }
            "ADR" => {
                let parts: Vec<String> = decoded
                    .split(';')
                    .map(|p| unescape_vcard_value(p).trim().to_string())
                    .collect();
                if parts.iter().any(|p| !p.is_empty()) {
                    card.adrs.push(parts);
                }
            }
            "ORG" => {
                let org = decoded
                    .split(';')
                    .next()
                    .map(unescape_vcard_value)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if !org.is_empty() {
                    card.org = org;
                }
            }
            "CATEGORIES" | "X-GROUP" => {
                for cat in decoded.split(',') {
                    let c = unescape_vcard_value(cat).trim().to_string();
                    if !c.is_empty() && !card.categories.contains(&c) {
                        card.categories.push(c);
                    }
                }
            }
            "NOTE" => {
                card.notes = unescape_vcard_value(&decoded).trim().to_string();
            }
            _ => {}
        }
    }

    let mut primary_persons = Vec::new();
    let mut all_events = Vec::new();
    let mut seen_nodes: HashSet<String> = HashSet::new();
    let mut seen_edges: HashSet<(String, String, String)> = HashSet::new();

    for card in cards {
        let full_name = if card.full_name.is_empty() {
            "Unknown Contact".to_string()
        } else {
            card.full_name.clone()
        };
        let person_slug = slugify(&full_name);
        let person_id = format!("person_{person_slug}");
        let first_name = if card.first_name.is_empty() {
            full_name.clone()
        } else {
            card.first_name.clone()
        };

        let mut person_fields: Vec<(&'static str, Item)> = vec![
            ("type", fit!("Person")),
            ("id", person_id.clone().fit()),
            ("name", full_name.clone().fit()),
            ("first_name", first_name.fit()),
        ];
        if !card.last_name.is_empty() {
            person_fields.push(("last_name", card.last_name.clone().fit()));
        }
        if let Some(first_tel) = card.tels.first() {
            let pp = parse_phone_number(first_tel);
            person_fields.push(("phone", pp.e164.fit()));
        }
        if let Some(first_em) = card.emails.first() {
            person_fields.push(("email", first_em.clone().fit()));
        }
        if !card.org.is_empty() {
            person_fields.push(("organization", card.org.clone().fit()));
        }
        if !card.notes.is_empty() {
            person_fields.push(("description", card.notes.clone().fit()));
        }

        let person_node = make_assoc(person_fields);
        primary_persons.push(person_node.clone());
        if seen_nodes.insert(person_id.clone()) {
            all_events.push(person_node);
        }

        // 1. Phone numbers, CountryCode, AreaCode
        for (idx, raw_tel) in card.tels.iter().enumerate() {
            let parsed = parse_phone_number(raw_tel);
            let phone_id = format!("phone_{person_slug}_{}", idx + 1);
            if seen_nodes.insert(phone_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("PhoneNumber")),
                    ("id", phone_id.clone().fit()),
                    ("name", parsed.line_number.clone().fit()),
                    ("line_number", parsed.line_number.clone().fit()),
                    ("e164", parsed.e164.clone().fit()),
                ]));
            }
            if seen_edges.insert((
                person_id.clone(),
                "reachable_by".to_string(),
                phone_id.clone(),
            )) {
                all_events.push(make_edge(&person_id, "reachable_by", &phone_id));
            }

            if let Some(ref cc) = parsed.country_code {
                let cc_id = format!("cc_{}", slugify(cc));
                if seen_nodes.insert(cc_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("CountryCode")),
                        ("id", cc_id.clone().fit()),
                        ("name", cc.clone().fit()),
                        ("code", cc.clone().fit()),
                    ]));
                }
                if seen_edges.insert((phone_id.clone(), "part_of".to_string(), cc_id.clone())) {
                    all_events.push(make_edge(&phone_id, "part_of", &cc_id));
                }
            }

            if let Some(ref ac) = parsed.area_code {
                let area_id = format!("area_{}", slugify(ac));
                if seen_nodes.insert(area_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("AreaCode")),
                        ("id", area_id.clone().fit()),
                        ("name", ac.clone().fit()),
                        ("code", ac.clone().fit()),
                    ]));
                }
                if seen_edges.insert((phone_id.clone(), "part_of".to_string(), area_id.clone())) {
                    all_events.push(make_edge(&phone_id, "part_of", &area_id));
                }
            }
        }

        // 2. EmailAddress & DomainName
        for em in &card.emails {
            let Some((local_part, domain_part)) = em.split_once('@') else {
                continue;
            };
            let email_id = format!("email_{}", slugify(em));
            if seen_nodes.insert(email_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("EmailAddress")),
                    ("id", email_id.clone().fit()),
                    ("name", em.clone().fit()),
                    ("address", em.clone().fit()),
                    ("local_part", local_part.to_string().fit()),
                    ("display_name", full_name.clone().fit()),
                ]));
            }
            if seen_edges.insert((
                person_id.clone(),
                "reachable_by".to_string(),
                email_id.clone(),
            )) {
                all_events.push(make_edge(&person_id, "reachable_by", &email_id));
            }

            let domain_id = format!("domain_{}", slugify(domain_part));
            if seen_nodes.insert(domain_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("DomainName")),
                    ("id", domain_id.clone().fit()),
                    ("name", domain_part.to_string().fit()),
                    (
                        "is_subdomain",
                        (domain_part.matches('.').count() > 1).fit(),
                    ),
                ]));
            }
            if seen_edges.insert((email_id.clone(), "part_of".to_string(), domain_id.clone())) {
                all_events.push(make_edge(&email_id, "part_of", &domain_id));
            }
        }

        // 3. Organization
        if !card.org.is_empty() {
            let org_id = format!("org_{}", slugify(&card.org));
            if seen_nodes.insert(org_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("Organization")),
                    ("id", org_id.clone().fit()),
                    ("name", card.org.clone().fit()),
                ]));
            }
            if seen_edges.insert((person_id.clone(), "employed_by".to_string(), org_id.clone())) {
                all_events.push(make_edge(&person_id, "employed_by", &org_id));
            }
        }

        // 4. ContactGroup
        for cat in &card.categories {
            let group_id = format!("group_{}", slugify(cat));
            if seen_nodes.insert(group_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("ContactGroup")),
                    ("id", group_id.clone().fit()),
                    ("name", cat.clone().fit()),
                ]));
            }
            if seen_edges.insert((person_id.clone(), "member_of".to_string(), group_id.clone())) {
                all_events.push(make_edge(&person_id, "member_of", &group_id));
            }
        }

        // 5. Decomposed PostalAddress
        for (a_idx, adr) in card.adrs.iter().enumerate() {
            let pobox = adr.first().map(String::as_str).unwrap_or("");
            let ext = adr.get(1).map(String::as_str).unwrap_or("");
            let street = adr.get(2).map(String::as_str).unwrap_or("");
            let city = adr.get(3).map(String::as_str).unwrap_or("");
            let state = adr.get(4).map(String::as_str).unwrap_or("");
            let postal_code = adr.get(5).map(String::as_str).unwrap_or("");
            let country = adr.get(6).map(String::as_str).unwrap_or("");

            if street.is_empty() && city.is_empty() {
                continue;
            }
            let street_line = if !street.is_empty() {
                street
            } else if !ext.is_empty() {
                ext
            } else if !pobox.is_empty() {
                pobox
            } else {
                "Address"
            };

            let addr_id = format!("addr_{person_slug}_{}", a_idx + 1);
            let addr_name = if !city.is_empty() {
                format!("{street_line}, {city}")
            } else {
                street_line.to_string()
            };
            if seen_nodes.insert(addr_id.clone()) {
                all_events.push(make_assoc([
                    ("type", fit!("PostalAddress")),
                    ("id", addr_id.clone().fit()),
                    ("name", addr_name.fit()),
                    ("street_line1", street_line.to_string().fit()),
                    (
                        "street_line2",
                        if !street.is_empty() { ext } else { "" }.to_string().fit(),
                    ),
                    ("address_type", "home".to_string().fit()),
                ]));
            }
            if seen_edges.insert((person_id.clone(), "has_address".to_string(), addr_id.clone())) {
                all_events.push(make_edge(&person_id, "has_address", &addr_id));
            }

            if !street_line.is_empty() {
                let street_id = format!("street_{}", slugify(street_line));
                if seen_nodes.insert(street_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("Street")),
                        ("id", street_id.clone().fit()),
                        ("name", street_line.to_string().fit()),
                    ]));
                }
                if seen_edges.insert((
                    addr_id.clone(),
                    "composed_of".to_string(),
                    street_id.clone(),
                )) {
                    all_events.push(make_edge(&addr_id, "composed_of", &street_id));
                }
            }

            if !city.is_empty() {
                let city_id = format!("city_{}", slugify(city));
                if seen_nodes.insert(city_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("City")),
                        ("id", city_id.clone().fit()),
                        ("name", city.to_string().fit()),
                    ]));
                }
                if seen_edges.insert((addr_id.clone(), "composed_of".to_string(), city_id.clone()))
                {
                    all_events.push(make_edge(&addr_id, "composed_of", &city_id));
                }

                if !state.is_empty() {
                    let state_id = format!("state_{}", slugify(state));
                    if seen_nodes.insert(state_id.clone()) {
                        all_events.push(make_assoc([
                            ("type", fit!("StateOrProvince")),
                            ("id", state_id.clone().fit()),
                            ("name", state.to_string().fit()),
                            ("code", state.to_string().fit()),
                        ]));
                    }
                    if seen_edges.insert((city_id.clone(), "part_of".to_string(), state_id.clone()))
                    {
                        all_events.push(make_edge(&city_id, "part_of", &state_id));
                    }

                    let country_name = if !country.is_empty() {
                        country
                    } else if state.len() == 2 {
                        "United States"
                    } else {
                        ""
                    };
                    if !country_name.is_empty() {
                        let country_id = format!("country_{}", slugify(country_name));
                        if seen_nodes.insert(country_id.clone()) {
                            all_events.push(make_assoc([
                                ("type", fit!("Country")),
                                ("id", country_id.clone().fit()),
                                ("name", country_name.to_string().fit()),
                            ]));
                        }
                        if seen_edges.insert((
                            state_id.clone(),
                            "part_of".to_string(),
                            country_id.clone(),
                        )) {
                            all_events.push(make_edge(&state_id, "part_of", &country_id));
                        }
                    }
                }
            }

            if !postal_code.is_empty() {
                let pc_id = format!("postal_code_{}", slugify(postal_code));
                if seen_nodes.insert(pc_id.clone()) {
                    all_events.push(make_assoc([
                        ("type", fit!("PostalCode")),
                        ("id", pc_id.clone().fit()),
                        ("name", postal_code.to_string().fit()),
                        ("code", postal_code.to_string().fit()),
                    ]));
                }
                if seen_edges.insert((addr_id.clone(), "composed_of".to_string(), pc_id.clone())) {
                    all_events.push(make_edge(&addr_id, "composed_of", &pc_id));
                }
            }
        }
    }

    ParsedContactGraph {
        primary_persons,
        all_graph_events: all_events,
    }
}

static REF_WORD_ITEM: Lazy<Item> = Lazy::new(|| {
    serialize::parse("ref".to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
        .unwrap_or_else(|| fit!("ref"))
});

/// Builds a `[ref "<target_id>"]` reference item recognized by `kcats::types::container::pipe::materialize`.
pub(crate) fn make_ref_item(target_id: &str) -> Item {
    List::derive_iter([REF_WORD_ITEM.clone(), target_id.to_string().fit()]).fit()
}

fn sha256_hex_6(input: &str) -> String {
    let digest = Sha256::digest(input.as_bytes());
    let mut out = String::with_capacity(6);
    for b in &digest[..3] {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn escape_vcard_value(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace(';', "\\;")
        .replace(',', "\\,")
        .replace("\r\n", "\\n")
        .replace('\n', "\\n")
        .replace('\r', "\\n")
}

/// Converts a `NativeContactRecord` into RFC 6350 / 3.0 vCard text.
pub fn native_contact_to_vcard(contact: &NativeContactRecord) -> String {
    let full = if contact.full_name.trim().is_empty() {
        format!("{} {}", contact.first_name.trim(), contact.last_name.trim())
            .trim()
            .to_string()
    } else {
        contact.full_name.trim().to_string()
    };
    let (first, last) = if contact.first_name.is_empty() && contact.last_name.is_empty() {
        let mut parts = full.splitn(2, char::is_whitespace);
        (
            parts.next().unwrap_or("").to_string(),
            parts.next().unwrap_or("").trim().to_string(),
        )
    } else {
        (contact.first_name.trim().to_string(), contact.last_name.trim().to_string())
    };
    let mut lines = vec![
        "BEGIN:VCARD".to_string(),
        "VERSION:3.0".to_string(),
        format!("FN:{}", escape_vcard_value(if full.is_empty() { "Contact" } else { &full })),
        format!("N:{};{};;;", escape_vcard_value(&last), escape_vcard_value(&first)),
    ];
    for p in &contact.phones {
        if p.number.trim().is_empty() {
            continue;
        }
        let lbl = p.label.trim().to_ascii_uppercase();
        if lbl.is_empty() {
            lines.push(format!("TEL:{}", p.number.trim()));
        } else {
            lines.push(format!("TEL;TYPE={}:{}", escape_vcard_value(&lbl), p.number.trim()));
        }
    }
    for e in &contact.emails {
        if e.address.trim().is_empty() {
            continue;
        }
        let lbl = e.label.trim().to_ascii_uppercase();
        if lbl.is_empty() {
            lines.push(format!("EMAIL:{}", e.address.trim()));
        } else {
            lines.push(format!("EMAIL;TYPE={}:{}", escape_vcard_value(&lbl), e.address.trim()));
        }
    }
    if !contact.organization.trim().is_empty() {
        lines.push(format!("ORG:{}", escape_vcard_value(contact.organization.trim())));
    }
    for a in &contact.addresses {
        if a.street.trim().is_empty()
            && a.city.trim().is_empty()
            && a.region.trim().is_empty()
            && a.postal_code.trim().is_empty()
            && a.country.trim().is_empty()
        {
            continue;
        }
        let lbl = a.label.trim().to_ascii_uppercase();
        let adr_val = format!(
            ";;{};{};{};{};{}",
            escape_vcard_value(a.street.trim()),
            escape_vcard_value(a.city.trim()),
            escape_vcard_value(a.region.trim()),
            escape_vcard_value(a.postal_code.trim()),
            escape_vcard_value(a.country.trim()),
        );
        if lbl.is_empty() {
            lines.push(format!("ADR:{adr_val}"));
        } else {
            lines.push(format!("ADR;TYPE={}:{adr_val}", escape_vcard_value(&lbl)));
        }
    }
    if !contact.groups.is_empty() {
        let cats: Vec<String> = contact
            .groups
            .iter()
            .filter(|g| !g.trim().is_empty())
            .map(|g| escape_vcard_value(g.trim()))
            .collect();
        if !cats.is_empty() {
            lines.push(format!("CATEGORIES:{}", cats.join(",")));
        }
    }
    if !contact.notes.trim().is_empty() {
        lines.push(format!("NOTE:{}", escape_vcard_value(contact.notes.trim())));
    }
    lines.push("END:VCARD".to_string());
    lines.join("\r\n") + "\r\n"
}

/// Parses RFC 2425 / 2426 / 6350 vCard text into structured `NativeContactRecord`s.
pub fn vcard_to_native_contacts(raw_vcf: &str) -> Vec<NativeContactRecord> {
    let unfolded = unfold_vcard(raw_vcf);
    let mut out = Vec::new();
    let mut current: Option<NativeContactRecord> = None;
    let mut idx = 0usize;

    for raw_line in unfolded.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        if line.eq_ignore_ascii_case("BEGIN:VCARD") {
            idx += 1;
            current = Some(NativeContactRecord {
                source_id: format!("vcf_{idx}"),
                full_name: String::new(),
                first_name: String::new(),
                last_name: String::new(),
                organization: String::new(),
                notes: String::new(),
                groups: Vec::new(),
                phones: Vec::new(),
                emails: Vec::new(),
                addresses: Vec::new(),
            });
            continue;
        }
        if line.eq_ignore_ascii_case("END:VCARD") {
            if let Some(mut rec) = current.take() {
                if rec.full_name.is_empty() {
                    if !rec.first_name.is_empty() || !rec.last_name.is_empty() {
                        rec.full_name = format!("{} {}", rec.first_name, rec.last_name)
                            .trim()
                            .to_string();
                    } else if let Some(em) = rec.emails.first() {
                        rec.full_name = em.address.split('@').next().unwrap_or("Contact").to_string();
                    }
                }
                if !rec.full_name.is_empty() || !rec.emails.is_empty() || !rec.phones.is_empty() {
                    out.push(rec);
                }
            }
            continue;
        }
        let Some(ref mut rec) = current else {
            continue;
        };
        let Some((header_raw, val_raw)) = line.split_once(':') else {
            continue;
        };
        let header = match header_raw.split_once('.') {
            Some((prefix, rest))
                if prefix
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') =>
            {
                rest
            }
            _ => header_raw,
        };
        let header_upper = header.to_ascii_uppercase();
        let prop_name = header_upper.split(';').next().unwrap_or("");
        let decoded = if header_upper.contains("ENCODING=QUOTED-PRINTABLE") {
            decode_quoted_printable(val_raw.trim())
        } else {
            val_raw.trim().to_string()
        };
        let extract_type_param = || -> String {
            for seg in header.split(';').skip(1) {
                if let Some((k, v)) = seg.split_once('=') {
                    if k.trim().eq_ignore_ascii_case("TYPE") {
                        return v.trim().trim_matches('"').to_lowercase();
                    }
                }
            }
            String::new()
        };
        match prop_name {
            "UID" => {
                let u = unescape_vcard_value(&decoded).trim().to_string();
                if !u.is_empty() {
                    rec.source_id = u;
                }
            }
            "FN" => rec.full_name = unescape_vcard_value(&decoded).trim().to_string(),
            "N" => {
                let parts: Vec<String> = decoded
                    .split(';')
                    .map(|p| unescape_vcard_value(p).trim().to_string())
                    .collect();
                if let Some(last) = parts.first().filter(|s| !s.is_empty()) {
                    rec.last_name = last.clone();
                }
                if let Some(first) = parts.get(1).filter(|s| !s.is_empty()) {
                    rec.first_name = first.clone();
                }
            }
            "TEL" => {
                let num = unescape_vcard_value(&decoded).trim().to_string();
                if !num.is_empty() {
                    rec.phones.push(NativePhoneField {
                        label: extract_type_param(),
                        number: num,
                    });
                }
            }
            "EMAIL" => {
                let em = unescape_vcard_value(&decoded).trim().to_lowercase();
                if em.contains('@') {
                    rec.emails.push(NativeEmailField {
                        label: extract_type_param(),
                        address: em,
                    });
                }
            }
            "ORG" => {
                let org = decoded
                    .split(';')
                    .next()
                    .map(unescape_vcard_value)
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if !org.is_empty() {
                    rec.organization = org;
                }
            }
            "ADR" => {
                let parts: Vec<String> = decoded
                    .split(';')
                    .map(|p| unescape_vcard_value(p).trim().to_string())
                    .collect();
                if parts.iter().any(|p| !p.is_empty()) {
                    rec.addresses.push(NativePostalAddress {
                        label: extract_type_param(),
                        street: parts.get(2).cloned().unwrap_or_default(),
                        city: parts.get(3).cloned().unwrap_or_default(),
                        region: parts.get(4).cloned().unwrap_or_default(),
                        postal_code: parts.get(5).cloned().unwrap_or_default(),
                        country: parts.get(6).cloned().unwrap_or_default(),
                    });
                }
            }
            "CATEGORIES" | "X-GROUP" => {
                for cat in decoded.split(',') {
                    let c = unescape_vcard_value(cat).trim().to_string();
                    if !c.is_empty() && !rec.groups.contains(&c) {
                        rec.groups.push(c);
                    }
                }
            }
            "NOTE" => rec.notes = unescape_vcard_value(&decoded).trim().to_string(),
            _ => {}
        }
    }
    out
}

/// Converts structured native OS contacts into a typed-entity snapshot association
/// mapping `entity_id -> typed_tree` suitable for `diff-assoc` and `apply_view_entity_diff`.
pub fn native_contacts_to_snapshot_assoc(contacts: &[NativeContactRecord]) -> Item {
    let mut entries: BTreeMap<String, Item> = BTreeMap::new();
    let mut base_slug_counts: HashMap<String, HashSet<String>> = HashMap::new();

    for c in contacts {
        let full_name = if !c.full_name.trim().is_empty() {
            c.full_name.trim().to_string()
        } else if !c.first_name.trim().is_empty() || !c.last_name.trim().is_empty() {
            format!("{} {}", c.first_name.trim(), c.last_name.trim())
                .trim()
                .to_string()
        } else if let Some(em) = c.emails.first() {
            em.address.split('@').next().unwrap_or("Contact").to_string()
        } else {
            "Unnamed Contact".to_string()
        };
        let slug = slugify(&full_name);
        let src_key = if c.source_id.trim().is_empty() {
            full_name.clone()
        } else {
            c.source_id.trim().to_string()
        };
        base_slug_counts.entry(slug).or_default().insert(src_key);
    }

    for c in contacts {
        let full_name = if !c.full_name.trim().is_empty() {
            c.full_name.trim().to_string()
        } else if !c.first_name.trim().is_empty() || !c.last_name.trim().is_empty() {
            format!("{} {}", c.first_name.trim(), c.last_name.trim())
                .trim()
                .to_string()
        } else if let Some(em) = c.emails.first() {
            em.address.split('@').next().unwrap_or("Contact").to_string()
        } else {
            "Unnamed Contact".to_string()
        };
        let base_slug = slugify(&full_name);
        let collides = base_slug_counts
            .get(&base_slug)
            .is_some_and(|s| s.len() > 1);
        let person_key = if collides && !c.source_id.trim().is_empty() {
            format!("{base_slug}_{}", sha256_hex_6(c.source_id.trim()))
        } else {
            base_slug
        };
        let person_id = format!("person_{person_key}");

        let (first_name, last_name) = if !c.first_name.trim().is_empty() || !c.last_name.trim().is_empty() {
            (c.first_name.trim().to_string(), c.last_name.trim().to_string())
        } else {
            let mut parts = full_name.splitn(2, char::is_whitespace);
            (
                parts.next().unwrap_or(&full_name).to_string(),
                parts.next().unwrap_or("").trim().to_string(),
            )
        };

        let mut person_pairs: Vec<(&'static str, Item)> = vec![
            ("type", fit!("Person")),
            ("id", person_id.clone().fit()),
            ("name", full_name.clone().fit()),
            ("first_name", first_name.fit()),
        ];
        if !last_name.is_empty() {
            person_pairs.push(("last_name", last_name.fit()));
        }
        if !c.source_id.trim().is_empty() {
            person_pairs.push(("source_id", c.source_id.trim().to_string().fit()));
        }
        if let Some(first_tel) = c.phones.iter().find(|p| !p.number.trim().is_empty()) {
            let parsed = parse_phone_number(&first_tel.number);
            person_pairs.push(("phone", parsed.e164.fit()));
        }
        if let Some(first_em) = c.emails.iter().find(|e| e.address.contains('@')) {
            person_pairs.push(("email", first_em.address.trim().to_lowercase().fit()));
        }
        if !c.organization.trim().is_empty() {
            person_pairs.push(("organization", c.organization.trim().to_string().fit()));
        }
        if !c.notes.trim().is_empty() {
            person_pairs.push(("description", c.notes.trim().to_string().fit()));
        }

        // Phones (owned) + Emails (shared top-level nodes linked via [ref])
        let mut reachable_refs_and_nodes: Vec<Item> = Vec::new();
        for (p_idx, pf) in c.phones.iter().enumerate() {
            if pf.number.trim().is_empty() {
                continue;
            }
            let parsed = parse_phone_number(&pf.number);
            let phone_id = format!("phone_{person_key}_{}", p_idx + 1);
            let mut ph_pairs: Vec<(&'static str, Item)> = vec![
                ("type", fit!("PhoneNumber")),
                ("id", phone_id.fit()),
                ("name", parsed.line_number.clone().fit()),
                ("line_number", parsed.line_number.fit()),
                ("e164", parsed.e164.fit()),
            ];
            if !pf.label.trim().is_empty() {
                ph_pairs.push(("label", pf.label.trim().to_string().fit()));
            }
            let mut ph_parts: Vec<Item> = Vec::new();
            if let Some(ref cc) = parsed.country_code {
                let cc_id = format!("cc_{}", slugify(cc));
                entries.entry(cc_id.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("CountryCode")),
                        ("id", cc_id.clone().fit()),
                        ("name", cc.clone().fit()),
                        ("code", cc.clone().fit()),
                    ])
                });
                ph_parts.push(make_ref_item(&cc_id));
            }
            if let Some(ref ac) = parsed.area_code {
                let area_id = format!("area_{}", slugify(ac));
                entries.entry(area_id.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("AreaCode")),
                        ("id", area_id.clone().fit()),
                        ("name", ac.clone().fit()),
                        ("code", ac.clone().fit()),
                    ])
                });
                ph_parts.push(make_ref_item(&area_id));
            }
            if !ph_parts.is_empty() {
                ph_pairs.push(("part_of", List::derive_iter(ph_parts).fit()));
            }
            reachable_refs_and_nodes.push(make_assoc(ph_pairs));
        }

        let mut seen_emails = HashSet::new();
        for ef in &c.emails {
            let em = ef.address.trim().to_lowercase();
            let Some((local_part, domain_part)) = em.split_once('@') else {
                continue;
            };
            if !seen_emails.insert(em.clone()) {
                continue;
            }
            let email_id = format!("email_{}", slugify(&em));
            let domain_id = format!("domain_{}", slugify(domain_part));
            let domain_node = make_assoc([
                ("type", fit!("DomainName")),
                ("id", domain_id.fit()),
                ("name", domain_part.to_string().fit()),
                ("is_subdomain", (domain_part.matches('.').count() > 1).fit()),
            ]);
            entries.entry(email_id.clone()).or_insert_with(|| {
                make_assoc([
                    ("type", fit!("EmailAddress")),
                    ("id", email_id.clone().fit()),
                    ("name", em.clone().fit()),
                    ("address", em.clone().fit()),
                    ("local_part", local_part.to_string().fit()),
                    ("display_name", full_name.clone().fit()),
                    ("part_of", domain_node),
                ])
            });
            reachable_refs_and_nodes.push(make_ref_item(&email_id));
        }
        if !reachable_refs_and_nodes.is_empty() {
            person_pairs.push((
                "reachable_by",
                List::derive_iter(reachable_refs_and_nodes).fit(),
            ));
        }

        // Organization (shared top-level node linked via [ref])
        if !c.organization.trim().is_empty() {
            let org_name = c.organization.trim();
            let org_id = format!("org_{}", slugify(org_name));
            entries.entry(org_id.clone()).or_insert_with(|| {
                make_assoc([
                    ("type", fit!("Organization")),
                    ("id", org_id.clone().fit()),
                    ("name", org_name.to_string().fit()),
                ])
            });
            person_pairs.push(("employed_by", make_ref_item(&org_id)));
        }

        // Groups (shared top-level nodes linked via [ref])
        let mut group_refs: Vec<Item> = Vec::new();
        let mut seen_groups = HashSet::new();
        for g in &c.groups {
            let gn = g.trim();
            if gn.is_empty() || !seen_groups.insert(gn.to_lowercase()) {
                continue;
            }
            let group_id = format!("group_{}", slugify(gn));
            entries.entry(group_id.clone()).or_insert_with(|| {
                make_assoc([
                    ("type", fit!("ContactGroup")),
                    ("id", group_id.clone().fit()),
                    ("name", gn.to_string().fit()),
                ])
            });
            group_refs.push(make_ref_item(&group_id));
        }
        if !group_refs.is_empty() {
            person_pairs.push(("member_of", List::derive_iter(group_refs).fit()));
        }

        // Postal addresses (owned container; Street/City/State/Country/PostalCode shared via [ref])
        let mut addr_nodes: Vec<Item> = Vec::new();
        for (a_idx, adr) in c.addresses.iter().enumerate() {
            let street = adr.street.trim();
            let city = adr.city.trim();
            let state = adr.region.trim();
            let postal_code = adr.postal_code.trim();
            let country = adr.country.trim();
            if street.is_empty() && city.is_empty() {
                continue;
            }
            let addr_id = format!("addr_{person_key}_{}", a_idx + 1);
            let addr_name = if !street.is_empty() && !city.is_empty() {
                format!("{street}, {city}")
            } else if !street.is_empty() {
                street.to_string()
            } else {
                city.to_string()
            };
            let addr_type = if adr.label.trim().is_empty() {
                "home".to_string()
            } else {
                adr.label.trim().to_lowercase()
            };
            let mut addr_pairs: Vec<(&'static str, Item)> = vec![
                ("type", fit!("PostalAddress")),
                ("id", addr_id.fit()),
                ("name", addr_name.fit()),
                ("street_line1", street.to_string().fit()),
                ("address_type", addr_type.fit()),
            ];
            let mut composed_refs: Vec<Item> = Vec::new();
            if !street.is_empty() {
                let street_id = format!("street_{}", slugify(street));
                entries.entry(street_id.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("Street")),
                        ("id", street_id.clone().fit()),
                        ("name", street.to_string().fit()),
                    ])
                });
                composed_refs.push(make_ref_item(&street_id));
            }
            let country_name = if !country.is_empty() {
                country
            } else if state.len() == 2 {
                "United States"
            } else {
                ""
            };
            let country_id_opt = if !country_name.is_empty() {
                let cid = format!("country_{}", slugify(country_name));
                entries.entry(cid.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("Country")),
                        ("id", cid.clone().fit()),
                        ("name", country_name.to_string().fit()),
                    ])
                });
                Some(cid)
            } else {
                None
            };
            let state_id_opt = if !state.is_empty() {
                let sid = format!("state_{}", slugify(state));
                entries.entry(sid.clone()).or_insert_with(|| {
                    let mut sp = vec![
                        ("type", fit!("StateOrProvince")),
                        ("id", sid.clone().fit()),
                        ("name", state.to_string().fit()),
                        ("code", state.to_string().fit()),
                    ];
                    if let Some(ref cid) = country_id_opt {
                        sp.push(("part_of", make_ref_item(cid)));
                    }
                    make_assoc(sp)
                });
                Some(sid)
            } else {
                None
            };
            if !city.is_empty() {
                let city_id = format!("city_{}", slugify(city));
                entries.entry(city_id.clone()).or_insert_with(|| {
                    let mut cp = vec![
                        ("type", fit!("City")),
                        ("id", city_id.clone().fit()),
                        ("name", city.to_string().fit()),
                    ];
                    if let Some(ref sid) = state_id_opt {
                        cp.push(("part_of", make_ref_item(sid)));
                    }
                    make_assoc(cp)
                });
                composed_refs.push(make_ref_item(&city_id));
            }
            if !postal_code.is_empty() {
                let pc_id = format!("postal_code_{}", slugify(postal_code));
                entries.entry(pc_id.clone()).or_insert_with(|| {
                    make_assoc([
                        ("type", fit!("PostalCode")),
                        ("id", pc_id.clone().fit()),
                        ("name", postal_code.to_string().fit()),
                        ("code", postal_code.to_string().fit()),
                    ])
                });
                composed_refs.push(make_ref_item(&pc_id));
            }
            if !composed_refs.is_empty() {
                addr_pairs.push(("composed_of", List::derive_iter(composed_refs).fit()));
            }
            if !country_name.is_empty() && country_name.len() == 2 {
                addr_pairs.push(("country_code", country_name.to_ascii_uppercase().fit()));
            }
            addr_nodes.push(make_assoc(addr_pairs));
        }
        if !addr_nodes.is_empty() {
            person_pairs.push(("has_address", List::derive_iter(addr_nodes).fit()));
        }

        entries.insert(person_id, make_assoc(person_pairs));
    }

    assoc::Association::derive_iter(
        entries
            .into_iter()
            .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v))),
    )
    .fit()
}

/// Reconstructs a `NativeContactRecord` and full decomposed `Person` graph events from an
/// inline `Person` item, attached `vcard`, `contact_stream_id`, or `GraphStore` 1-hop neighbors.
pub fn resolve_native_contact_from_item_and_db(
    db_path: &Path,
    persona_root: Option<&str>,
    item: &Item,
) -> Option<(NativeContactRecord, Vec<Item>)> {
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
    if !ty.eq_ignore_ascii_case("Person") {
        return None;
    }

    let mut rec = if let Some(vcf_raw) = entries.get("vcard").and_then(item_as_str) {
        vcard_to_native_contacts(&vcf_raw).into_iter().next()
    } else {
        None
    }
    .unwrap_or(NativeContactRecord {
        source_id: String::new(),
        full_name: String::new(),
        first_name: String::new(),
        last_name: String::new(),
        organization: String::new(),
        notes: String::new(),
        groups: Vec::new(),
        phones: Vec::new(),
        emails: Vec::new(),
        addresses: Vec::new(),
    });

    if rec.source_id.is_empty() {
        if let Some(s) = entries.get("source_id").or_else(|| entries.get("id")).and_then(item_as_str) {
            rec.source_id = s;
        }
    }
    if rec.full_name.is_empty() {
        if let Some(n) = entries.get("name").and_then(item_as_str) {
            rec.full_name = n;
        }
    }
    if rec.first_name.is_empty() {
        if let Some(f) = entries.get("first_name").and_then(item_as_str) {
            rec.first_name = f;
        }
    }
    if rec.last_name.is_empty() {
        if let Some(l) = entries.get("last_name").and_then(item_as_str) {
            rec.last_name = l;
        }
    }
    if rec.organization.is_empty() {
        if let Some(o) = entries.get("organization").and_then(item_as_str) {
            rec.organization = o;
        }
    }
    if rec.notes.is_empty() {
        if let Some(d) = entries.get("description").and_then(item_as_str) {
            rec.notes = d;
        }
    }
    if rec.phones.is_empty() {
        if let Some(p) = entries.get("phone").and_then(item_as_str) {
            if !p.trim().is_empty() {
                rec.phones.push(NativePhoneField {
                    label: "mobile".to_string(),
                    number: p.trim().to_string(),
                });
            }
        }
    }
    if rec.emails.is_empty() {
        if let Some(e) = entries.get("email").and_then(item_as_str) {
            if e.contains('@') {
                rec.emails.push(NativeEmailField {
                    label: "home".to_string(),
                    address: e.trim().to_lowercase(),
                });
            }
        }
    }

    let person_node_id = entries.get("id").and_then(item_as_str).unwrap_or_default();
    let contact_stream_id = entries.get("contact_stream_id").and_then(item_as_str);

    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        {
        let store = kcats_db::lock_shared_store(&shared);
            let conn = store.connection();
            let stream_allowed = |sid: &str| -> bool {
                match persona_root.map(str::trim).filter(|s| !s.is_empty()) {
                    None => true,
                    Some(p) => store.persona_has_stream(p, sid).unwrap_or(false),
                }
            };

            let mut target_id = person_node_id.clone();
            if let Some(ref csid) = contact_stream_id {
                if stream_allowed(csid) {
                    if let Ok(mut stmt) = conn.prepare(
                        "SELECT id, name, properties FROM current_nodes WHERE _stream_id = ?1 AND type = 'Person' LIMIT 1",
                    ) {
                        if let Ok((id, name, props_raw)) = stmt.query_row([csid], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                            ))
                        }) {
                            target_id = id;
                            if rec.full_name.is_empty() {
                                rec.full_name = name;
                            }
                            if let Ok(props) = serde_json::from_str::<serde_json::Value>(&props_raw) {
                                if rec.first_name.is_empty() {
                                    rec.first_name = props
                                        .get("first_name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                }
                                if rec.last_name.is_empty() {
                                    rec.last_name = props
                                        .get("last_name")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                }
                                if rec.organization.is_empty() {
                                    rec.organization = props
                                        .get("organization")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                }
                                if rec.notes.is_empty() {
                                    rec.notes = props
                                        .get("description")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string();
                                }
                            }
                        }
                    }
                }
            }

            if !target_id.is_empty() {
                let mut edge_rows: Vec<(String, String, String, String, String, String)> =
                    Vec::new();
                if let Some(ref csid) = contact_stream_id {
                    if stream_allowed(csid) {
                        if let Ok(mut stmt) = conn.prepare(
                            "SELECT e.relation, n.id, n.type, n.name, n.properties, e._stream_id
                             FROM current_edges e
                             JOIN current_nodes n ON n.id = e.target_id AND n._stream_id = e._stream_id
                             WHERE e._stream_id = ?1 AND e.source_id = ?2",
                        ) {
                            if let Ok(rows) =
                                stmt.query_map([csid.as_str(), target_id.as_str()], |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, String>(2)?,
                                        r.get::<_, String>(3)?,
                                        r.get::<_, String>(4)?,
                                        r.get::<_, String>(5)?,
                                    ))
                                })
                            {
                                edge_rows.extend(rows.flatten());
                            }
                        }
                    }
                }
                if edge_rows.is_empty() {
                    if let Ok(mut stmt) = conn.prepare(
                        "SELECT e.relation, n.id, n.type, n.name, n.properties, e._stream_id
                         FROM current_edges e
                         JOIN current_nodes n ON n.id = e.target_id
                         WHERE e.source_id = ?1",
                    ) {
                        if let Ok(rows) = stmt.query_map([target_id.as_str()], |r| {
                            Ok((
                                r.get::<_, String>(0)?,
                                r.get::<_, String>(1)?,
                                r.get::<_, String>(2)?,
                                r.get::<_, String>(3)?,
                                r.get::<_, String>(4)?,
                                r.get::<_, String>(5)?,
                            ))
                        }) {
                            for row in rows.flatten() {
                                if stream_allowed(&row.5) {
                                    edge_rows.push(row);
                                }
                            }
                        }
                    }
                }

                let mut seen_phones: HashSet<String> = rec
                    .phones
                    .iter()
                    .map(|p| parse_phone_number(&p.number).e164)
                    .collect();
                let mut seen_emails: HashSet<String> =
                    rec.emails.iter().map(|e| e.address.to_lowercase()).collect();
                let mut seen_addrs: HashSet<String> = rec
                    .addresses
                    .iter()
                    .map(|a| format!("{}|{}", a.street.to_lowercase(), a.city.to_lowercase()))
                    .collect();

                for (rel, nid, nty, nname, nprops_raw, sid) in edge_rows {
                    let props: serde_json::Value =
                        serde_json::from_str(&nprops_raw).unwrap_or(serde_json::Value::Null);
                    match (rel.as_str(), nty.as_str()) {
                        ("reachable_by", "PhoneNumber") => {
                            let num = props
                                .get("e164")
                                .or_else(|| props.get("line_number"))
                                .and_then(|v| v.as_str())
                                .unwrap_or(&nname)
                                .trim()
                                .to_string();
                            let key = parse_phone_number(&num).e164;
                            if !num.is_empty() && seen_phones.insert(key) {
                                rec.phones.push(NativePhoneField {
                                    label: props
                                        .get("label")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    number: num,
                                });
                            }
                        }
                        ("reachable_by", "EmailAddress") => {
                            let em = props
                                .get("address")
                                .and_then(|v| v.as_str())
                                .unwrap_or(&nname)
                                .trim()
                                .to_lowercase();
                            if em.contains('@') && seen_emails.insert(em.clone()) {
                                rec.emails.push(NativeEmailField {
                                    label: props
                                        .get("label")
                                        .and_then(|v| v.as_str())
                                        .unwrap_or("")
                                        .to_string(),
                                    address: em,
                                });
                            }
                        }
                        ("employed_by", "Organization") if rec.organization.is_empty() => {
                            rec.organization = nname;
                        }
                        ("member_of", "ContactGroup") => {
                            if !nname.trim().is_empty()
                                && !rec.groups.iter().any(|g| g.eq_ignore_ascii_case(&nname))
                            {
                                rec.groups.push(nname);
                            }
                        }
                        ("has_address", "PostalAddress") => {
                            let mut street = props
                                .get("street_line1")
                                .and_then(|v| v.as_str())
                                .unwrap_or("")
                                .to_string();
                            let mut city = String::new();
                            let mut region = String::new();
                            let mut postal_code = String::new();
                            let mut country = String::new();
                            let label = props
                                .get("address_type")
                                .and_then(|v| v.as_str())
                                .unwrap_or("home")
                                .to_string();

                            // Follow composed_of -> Street / City / PostalCode and City -> StateOrProvince -> Country
                            if let Ok(mut stmt) = conn.prepare(
                                "SELECT n.id, n.type, n.name, n.properties
                                 FROM current_edges e
                                 JOIN current_nodes n ON n.id = e.target_id
                                 WHERE e.source_id = ?1 AND e.relation = 'composed_of' AND e._stream_id = ?2",
                            ) {
                                if let Ok(crows) = stmt.query_map([nid.as_str(), sid.as_str()], |r| {
                                    Ok((
                                        r.get::<_, String>(0)?,
                                        r.get::<_, String>(1)?,
                                        r.get::<_, String>(2)?,
                                        r.get::<_, String>(3)?,
                                    ))
                                }) {
                                    for (cid, cty, cname, cprops_raw) in crows.flatten() {
                                        let cprops: serde_json::Value =
                                            serde_json::from_str(&cprops_raw)
                                                .unwrap_or(serde_json::Value::Null);
                                        match cty.as_str() {
                                            "Street" if street.is_empty() => street = cname,
                                            "PostalCode" => {
                                                postal_code = cprops
                                                    .get("code")
                                                    .and_then(|v| v.as_str())
                                                    .unwrap_or(&cname)
                                                    .to_string();
                                            }
                                            "City" => {
                                                city = cname;
                                                if let Ok(mut sstmt) = conn.prepare(
                                                    "SELECT n.id, n.name, n.properties
                                                     FROM current_edges e
                                                     JOIN current_nodes n ON n.id = e.target_id
                                                     WHERE e.source_id = ?1 AND e.relation = 'part_of' AND n.type = 'StateOrProvince'
                                                     LIMIT 1",
                                                ) {
                                                    if let Ok((st_id, st_name, _)) =
                                                        sstmt.query_row([cid.as_str()], |r| {
                                                            Ok((
                                                                r.get::<_, String>(0)?,
                                                                r.get::<_, String>(1)?,
                                                                r.get::<_, String>(2)?,
                                                            ))
                                                        })
                                                    {
                                                        region = st_name;
                                                        if let Ok(mut cstmt) = conn.prepare(
                                                            "SELECT n.name
                                                             FROM current_edges e
                                                             JOIN current_nodes n ON n.id = e.target_id
                                                             WHERE e.source_id = ?1 AND e.relation = 'part_of' AND n.type = 'Country'
                                                             LIMIT 1",
                                                        ) {
                                                            if let Ok(co_name) = cstmt.query_row(
                                                                [st_id.as_str()],
                                                                |r| r.get::<_, String>(0),
                                                            ) {
                                                                country = co_name;
                                                            }
                                                        }
                                                    }
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            let akey = format!("{}|{}", street.to_lowercase(), city.to_lowercase());
                            if (!street.is_empty() || !city.is_empty()) && seen_addrs.insert(akey) {
                                rec.addresses.push(NativePostalAddress {
                                    label,
                                    street,
                                    city,
                                    region,
                                    postal_code,
                                    country,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if rec.full_name.trim().is_empty() {
        rec.full_name = format!("{} {}", rec.first_name.trim(), rec.last_name.trim())
            .trim()
            .to_string();
    }
    if rec.full_name.trim().is_empty() {
        rec.full_name = "Contact".to_string();
    }
    let vcf_text = native_contact_to_vcard(&rec);
    let parsed = parse_vcard_to_graph(&vcf_text);
    Some((rec, parsed.all_graph_events))
}
