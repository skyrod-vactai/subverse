//! RFC 2425 / 2426 / 6350 vCard (`.vcf`) parser & native `graph_node` ontology converter.
//!
//! Mirrors `graph_node/import_vcard.py`: decomposes each vCard into `Person`, `PhoneNumber`,
//! `CountryCode`, `AreaCode`, `EmailAddress`, `DomainName`, `Organization`, `ContactGroup`,
//! `PostalAddress`, `Street`, `City`, `StateOrProvince`, `Country`, and `PostalCode` nodes
//! plus `reachable_by`, `part_of`, `employed_by`, `member_of`, `has_address`, and `composed_of`
//! edges—all represented as first-class `kcats` `Association`s ready to seal into a stream.

use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::Item;
use std::collections::HashSet;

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
