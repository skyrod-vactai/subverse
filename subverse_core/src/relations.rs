#[allow(unused_imports)]
use crate::*;


/// Loads authoritative `address -> display_name` from local `GraphStore` `SubverseIdentity` nodes,
/// preferring the latest `updated_at_ms` (and self-asserted rows on timestamp ties).
/// Must NOT be called while holding `self.inner`.
pub(crate) fn load_subverse_identity_names(db_path: &Path) -> HashMap<String, String> {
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
pub(crate) fn load_relation_counts(db_path: &Path) -> HashMap<String, (u32, u32)> {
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
pub(crate) fn build_item_ref_from_item(target_item: &Item, default_author_id: &str) -> Result<Item, String> {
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
pub(crate) fn extract_relation_edges_from_item(item: &Item) -> Vec<Item> {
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

pub(crate) fn with_relation_edges(msg_item: Item) -> Vec<Item> {
    let edges = extract_relation_edges_from_item(&msg_item);
    let mut items = Vec::with_capacity(1 + edges.len());
    items.push(msg_item);
    items.extend(edges);
    items
}

/// Queries `current_edges` (plus loaded weave items as fallback) for all items responding to
/// (`responds_to`/`replies_to`) or citing (`cites`) `target_id`.
pub(crate) fn query_item_relations(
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
pub(crate) fn build_known_author_names(
    mut names: HashMap<String, String>,
    guard: &SessionInner,
) -> HashMap<String, String> {
    names.insert("anon".to_string(), "Anonymous".to_string());
    for cmap in guard.persona_contacts.values() {
        for (root_addr, c) in cmap {
            if !c.device_name.trim().is_empty() {
                names.insert(root_addr.clone(), c.device_name.clone());
            }
        }
    }
    for (root_addr, c) in &guard.contacts {
        if !c.device_name.trim().is_empty() {
            names.insert(root_addr.clone(), c.device_name.clone());
        }
    }
    for (addr, prof) in &guard.persona_profiles {
        if !addr.is_empty() && !prof.display_name.trim().is_empty() {
            names.insert(addr.clone(), prof.display_name.clone());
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
    // Map each known device's deterministic `backup_manifest` stream_id to its device name
    // so BackupHealth cards show meaningful device names (both this device and paired siblings).
    if let Some(anchor_keys) = guard
        .personas_order
        .first()
        .and_then(|r| guard.personas_keys.get(r))
        .or_else(|| guard.personas_keys.values().next())
        .filter(|k| k.provisioned)
    {
        let own_manifest = anchor_keys.derive_role_cap("backup_manifest").stream_id;
        let own_label = if guard.device_name.trim().is_empty() {
            "This Device".to_string()
        } else {
            format!("{} (This Device)", guard.device_name.trim())
        };
        names.insert(own_manifest, own_label);
        for vd in guard.vault_devices.values() {
            if vd.device_slot_hex.is_empty() || vd.device_name.trim().is_empty() {
                continue;
            }
            let sib_manifest = anchor_keys
                .derive_role_read_cap_for_slot("backup_manifest", &vd.device_slot_hex)
                .stream_id;
            names
                .entry(sib_manifest)
                .or_insert_with(|| vd.device_name.trim().to_string());
        }
    }
    names
}

pub(crate) fn resolve_author_name_from_map(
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

pub(crate) fn is_ac_power_snapshot(pow: &PowerSnapshot) -> bool {
    !pow.saver && (pow.charging || pow.level.is_none() || pow.source == "ac")
}

pub(crate) fn should_hold_multicast_lock_for(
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

pub(crate) fn should_hold_multicast_lock(
    net: &NetworkSnapshot,
    pow: &PowerSnapshot,
    app_foreground: bool,
) -> bool {
    should_hold_multicast_lock_for(net, pow, app_foreground, !cfg!(test))
}
