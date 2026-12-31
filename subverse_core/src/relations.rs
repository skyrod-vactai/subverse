#[allow(unused_imports)]
use crate::*;


/// Reads the current `commit_clock.seq` watermark from `GraphStore` in O(1).
/// Must NOT be called while holding `self.inner`.
pub(crate) fn read_db_commit_seq(db_path: &Path) -> Option<i64> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = shared.lock().ok()?;
    store
        .connection()
        .query_row(
            "SELECT COALESCE(seq, 0) FROM commit_clock WHERE id = 1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .ok()
}

impl SubverseNode {
    /// Returns `commit_clock`-cached `SubverseIdentity` display names from `GraphStore`.
    /// Must NOT be called while holding `self.inner`.
    pub(crate) fn cached_identity_names(&self) -> Arc<LoadedIdentityNames> {
        if let Some(clock_seq) = read_db_commit_seq(&self.db_path) {
            {
                let guard = self.db_relations_cache.lock().unwrap();
                if guard.identity_commit_seq == clock_seq {
                    return Arc::clone(&guard.identity_names);
                }
            }
            let loaded = Arc::new(load_subverse_identity_names(&self.db_path));
            let mut guard = self.db_relations_cache.lock().unwrap();
            guard.identity_commit_seq = clock_seq;
            guard.identity_names = Arc::clone(&loaded);
            return loaded;
        }
        Arc::new(load_subverse_identity_names(&self.db_path))
    }

    /// Returns `commit_clock`-cached `(identity_names, relation_counts)` from `GraphStore`.
    /// Must NOT be called while holding `self.inner`.
    pub(crate) fn cached_db_relations(
        &self,
    ) -> (
        Arc<LoadedIdentityNames>,
        Arc<HashMap<String, (u32, u32)>>,
    ) {
        let fb_edges: Vec<(String, String, String)> = {
            let g = self.inner.lock().unwrap();
            let mut edges = Vec::new();
            for w in g.weaves.values() {
                for rec in &w.items {
                    for edge in extract_relation_edges_from_item(&rec.item) {
                        if let Some(ee) = extract_assoc_entries(&edge) {
                            let rel = ee.get("relation").and_then(item_as_str).unwrap_or_default();
                            let src = ee.get("source").and_then(item_as_str).unwrap_or_default();
                            let dst = ee.get("target").and_then(item_as_str).unwrap_or_default();
                            if matches!(rel.as_str(), "responds_to" | "replies_to" | "cites")
                                && !src.is_empty()
                                && !dst.is_empty()
                            {
                                edges.push((rel, src, dst));
                            }
                        }
                    }
                }
            }
            edges
        };
        let fb_len = fb_edges.len();
        if let Some(clock_seq) = read_db_commit_seq(&self.db_path) {
            let (cached_names, cached_rels) = {
                let guard = self.db_relations_cache.lock().unwrap();
                (
                    (guard.identity_commit_seq == clock_seq)
                        .then(|| Arc::clone(&guard.identity_names)),
                    (guard.relations_commit_seq == clock_seq
                        && guard.relations_fb_edge_count == fb_len)
                        .then(|| Arc::clone(&guard.relation_counts)),
                )
            };
            let names = match cached_names {
                Some(n) => n,
                None => {
                    let loaded = Arc::new(load_subverse_identity_names(&self.db_path));
                    let mut guard = self.db_relations_cache.lock().unwrap();
                    guard.identity_commit_seq = clock_seq;
                    guard.identity_names = Arc::clone(&loaded);
                    loaded
                }
            };
            let rels = match cached_rels {
                Some(r) => r,
                None => {
                    let loaded = Arc::new(load_relation_counts(&self.db_path, &fb_edges));
                    let mut guard = self.db_relations_cache.lock().unwrap();
                    guard.relations_commit_seq = clock_seq;
                    guard.relations_fb_edge_count = fb_len;
                    guard.relation_counts = Arc::clone(&loaded);
                    loaded
                }
            };
            return (names, rels);
        }
        (
            Arc::new(load_subverse_identity_names(&self.db_path)),
            Arc::new(load_relation_counts(&self.db_path, &fb_edges)),
        )
    }
}

/// Loads `SubverseIdentity` display names from `GraphStore`, partitioned into:
/// - `public_names`: self-asserted (`_asserter == address`) rows (`address -> display_name`)
/// - `contact_view_names`: materialized `view:*` assertions (`view_stream_id -> address -> (ts, display_name)`),
///   so any persona's `"contacts"` view stream (`_asserter == owner_root`) cleanly overrides public assertions.
/// Must NOT be called while holding `self.inner`.
pub(crate) fn load_subverse_identity_names(db_path: &Path) -> LoadedIdentityNames {
    let mut best_public: HashMap<String, (bool, i64, String)> = HashMap::new();
    let mut contact_view_names: HashMap<String, HashMap<String, (i64, String)>> = HashMap::new();
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return LoadedIdentityNames::default();
    };
    let Ok(store) = shared.lock() else {
        return LoadedIdentityNames::default();
    };
    let Ok(res) = store.execute_cypher(
        "MATCH (s:SubverseIdentity) RETURN s.address AS addr, s.display_name AS dn, s.name AS n, s.updated_at_ms AS ts, s._asserter AS asserter, s._stream_id AS sid, s._stream_kind AS skind",
        &HashMap::new(),
    ) else {
        return LoadedIdentityNames::default();
    };
    for row in &res.rows {
        let Some(addr) = row
            .get("addr")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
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
        let asserter = row.get("asserter").and_then(|v| v.as_str()).unwrap_or("");
        let skind = row.get("skind").and_then(|v| v.as_str()).unwrap_or("");
        let sid = row.get("sid").and_then(|v| v.as_str()).unwrap_or("");

        if skind == "view" && !sid.is_empty() {
            let per_stream = contact_view_names.entry(sid.to_string()).or_default();
            let replace_v = per_stream
                .get(addr)
                .is_none_or(|&(prev_ts, _)| ts >= prev_ts);
            if replace_v {
                per_stream.insert(addr.to_string(), (ts, clean_name.to_string()));
            }
        }
        if asserter == addr {
            let is_view = skind == "view";
            let replace = match best_public.get(addr) {
                None => true,
                Some(&(prev_v, prev_ts, _)) => (is_view, ts) >= (prev_v, prev_ts),
            };
            if replace {
                best_public.insert(addr.to_string(), (is_view, ts, clean_name.to_string()));
            }
        }
    }
    LoadedIdentityNames {
        public_names: best_public.into_iter().map(|(k, (_, _, v))| (k, v)).collect(),
        contact_view_names,
    }
}

/// Extracts `(display_name, bio, fields, updated_at_ms)` from a hydrated `SubverseIdentity` entity tree
/// (`has_phone`, `has_email`, `works_at`, `lives_at`), falling back to `vcard` if no graph sub-nodes exist.
pub(crate) fn extract_profile_from_subverse_identity_item(
    item: &Item,
    publish_public_flag: bool,
) -> (String, String, Vec<ProfileFieldItem>, i64) {
    let Some(e) = extract_assoc_entries(item) else {
        return (String::new(), String::new(), Vec::new(), 0);
    };
    let name = e
        .get("display_name")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            e.get("name")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_default();
    let mut bio = e
        .get("bio")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let ts = e
        .get("updated_at_ms")
        .and_then(mapper::item_as_i64)
        .unwrap_or(0);

    let mut fields = Vec::new();
    let mut extract_rel = |rel_key: &str,
                           kind: ProfileFieldKind,
                           val_prop: &str,
                           default_lbl: &str| {
        let Some(rel_item) = e.get(rel_key) else {
            return;
        };
        let Some(map_entries) = extract_assoc_entries(rel_item) else {
            return;
        };
        for (slot_key, child) in map_entries {
            let Some(ce) = extract_assoc_entries(&child) else {
                continue;
            };
            let Some(val) = ce
                .get(val_prop)
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let lbl = ce
                .get("label")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| {
                    if slot_key == "primary" || slot_key.is_empty() {
                        default_lbl.to_string()
                    } else {
                        default_lbl.to_string()
                    }
                });
            fields.push(ProfileFieldItem {
                kind,
                label: lbl,
                value: val,
                publish_public: publish_public_flag,
            });
        }
    };
    extract_rel("has_phone", ProfileFieldKind::Phone, "number", "Phone");
    extract_rel("has_email", ProfileFieldKind::Email, "address", "Email");
    extract_rel(
        "works_at",
        ProfileFieldKind::Organization,
        "name",
        "Organization",
    );
    extract_rel(
        "lives_at",
        ProfileFieldKind::Address,
        "street_line1",
        "Address",
    );

    if fields.is_empty() {
        if let Some(vcard) = e
            .get("vcard")
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            let draft = intro::build_profile_draft_from_vcard(&vcard);
            if bio.is_empty() && !draft.bio.trim().is_empty() {
                bio = draft.bio.trim().to_string();
            }
            for mut f in draft.fields {
                if !f.value.trim().is_empty() {
                    f.publish_public = publish_public_flag;
                    fields.push(f);
                }
            }
        }
    }

    (name, bio, fields, ts)
}

/// Loads both **their** self-asserted `SubverseIdentity` (`_asserter == subject_address`) and
/// **our** contact-stream `SubverseIdentity` (`view:<contacts_sid>`, `_asserter == our_root`)
/// for `subject_address` from `GraphStore`.
pub(crate) fn load_identity_assertions_for_address(
    db_path: &Path,
    subject_address: &str,
    contacts_view_sids: &[String],
) -> (
    (String, String, Vec<ProfileFieldItem>),
    Option<(String, String, Vec<ProfileFieldItem>)>,
) {
    let clean = subject_address.trim();
    if clean.is_empty() {
        return ((String::new(), String::new(), Vec::new()), None);
    }
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return ((String::new(), String::new(), Vec::new()), None);
    };
    let Ok(store) = shared.lock() else {
        return ((String::new(), String::new(), Vec::new()), None);
    };
    let target_id = format!("subverse_{clean}");

    // 1. Their self-asserted public profile (`_asserter == subject_address`).
    let mut best_public: Option<((bool, i64, i64), (String, String, Vec<ProfileFieldItem>))> = None;
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT _stream_id, _stream_kind, properties, timestamp
         FROM current_nodes
         WHERE type = 'SubverseIdentity'
           AND _asserter = ?1
           AND (id = ?2 OR json_extract(properties, '$.address') = ?1)",
    ) {
        if let Ok(rows) = stmt.query_map([clean, target_id.as_str()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, i64>(3)?,
            ))
        }) {
            for row in rows.flatten() {
                let (sid, skind, props_json, row_ts) = row;
                let is_view = skind == "view";
                let parsed = if is_view {
                    store
                        .load_view_entity_tree(&sid, &target_id)
                        .ok()
                        .and_then(|snap| {
                            kcats::types::container::pipe::materialize::hydrate_typed_item(
                                &target_id, &snap,
                            )
                            .ok()
                            .flatten()
                        })
                        .map(|it| extract_profile_from_subverse_identity_item(&it, true))
                } else {
                    None
                };
                let (name, bio, fields, prop_ts) = match parsed {
                    Some(p) => p,
                    None => {
                        let val: serde_json::Value =
                            serde_json::from_str(&props_json).unwrap_or_default();
                        let dn = val
                            .get("display_name")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                val.get("name")
                                    .and_then(|v| v.as_str())
                                    .map(str::trim)
                                    .filter(|s| !s.is_empty())
                            })
                            .unwrap_or("")
                            .to_string();
                        let bio_prop = val
                            .get("bio")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("")
                            .to_string();
                        let vcard = val
                            .get("vcard")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .unwrap_or("");
                        let ts = val
                            .get("updated_at_ms")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        let (eff_bio, fs) = if !vcard.is_empty() {
                            let draft = intro::build_profile_draft_from_vcard(vcard);
                            let b = if !bio_prop.is_empty() {
                                bio_prop
                            } else {
                                draft.bio.trim().to_string()
                            };
                            let fs = draft
                                .fields
                                .into_iter()
                                .filter(|f| !f.value.trim().is_empty())
                                .map(|mut f| {
                                    f.publish_public = true;
                                    f
                                })
                                .collect();
                            (b, fs)
                        } else {
                            (bio_prop, Vec::new())
                        };
                        (dn, eff_bio, fs, ts)
                    }
                };
                let rank = (is_view, prop_ts, row_ts);
                if best_public.as_ref().is_none_or(|(prev_r, _)| rank >= *prev_r) {
                    best_public = Some((rank, (name, bio, fields)));
                }
            }
        }
    }
    let theirs = best_public
        .map(|(_, p)| p)
        .unwrap_or_else(|| (String::new(), String::new(), Vec::new()));

    // 2. Our contact assertion (`view:<contacts_sid>`, `_asserter == our_persona_root`).
    let mut best_ours: Option<(i64, (String, String, Vec<ProfileFieldItem>))> = None;
    for vsid in contacts_view_sids {
        let Ok(snap) = store.load_view_entity_tree(vsid, &target_id) else {
            continue;
        };
        let Ok(Some(item)) =
            kcats::types::container::pipe::materialize::hydrate_typed_item(&target_id, &snap)
        else {
            continue;
        };
        let (name, bio, fields, ts) = extract_profile_from_subverse_identity_item(&item, false);
        let non_empty =
            !name.is_empty() || !bio.is_empty() || fields.iter().any(|f| !f.value.trim().is_empty());
        if non_empty && best_ours.as_ref().is_none_or(|(prev_ts, _)| ts >= *prev_ts) {
            best_ours = Some((ts, (name, bio, fields)));
        }
    }

    (theirs, best_ours.map(|(_, p)| p))
}

/// Loads the latest public `SubverseIdentity` assertions (`display_name`, `bio`, `fields`)
/// for a single `subject_address` from `GraphStore`.
pub(crate) fn load_public_profile_for_address(
    db_path: &Path,
    subject_address: &str,
) -> (String, String, Vec<ProfileFieldItem>) {
    load_identity_assertions_for_address(db_path, subject_address, &[]).0
}

/// Extracted metadata for scope routing, in-place replacement, and rollup badges on any weave item.
#[derive(Debug, Clone)]
pub(crate) struct WeaveItemMeta {
    pub(crate) canonical_id: String,
    pub(crate) outer_id: Option<String>,
    pub(crate) parent_id: Option<String>,
    pub(crate) replace_id: Option<String>,
    pub(crate) explicit_scope: bool,
    pub(crate) branch_on_input: bool,
    pub(crate) no_branch: bool,
    pub(crate) half_life_secs: Option<i64>,
    pub(crate) entity_type_low: String,
    pub(crate) status_badge: Option<String>,
    pub(crate) hinted_mode: Option<CollectionMode>,
}

impl WeaveItemMeta {
    pub(crate) fn matches_id(&self, id: &str) -> bool {
        self.canonical_id == id
            || self.outer_id.as_deref() == Some(id)
            || self.replace_id.as_deref() == Some(id)
    }

    /// Returns `true` when this item is an ephemeral or non-branchable trace/status scope
    /// (e.g. an assistant `Thinking` card, a `no_branch?` card, or a short-lived `half_life`
    /// item <= 24h) that users may open to inspect, but should NOT silently become the
    /// `part_of` parent of normal chat replies.
    pub(crate) fn is_non_conversational_scope(&self) -> bool {
        self.no_branch
            || self.entity_type_low == "thinking"
            || self.half_life_secs.is_some_and(|hl| hl > 0 && hl <= 86_400)
    }
}

/// Resolves the nearest enclosing conversational scope for outbound input when the weave
/// is currently focused on `focus_id`. Walks up `part_of` ancestors past any missing or
/// non-conversational / ephemeral trace scopes and returns:
/// `(resolved_parent_id, branch_on_input, focus_popped)`.
pub(crate) fn resolve_outbound_focus_scope(
    items: &[WeaveRecord],
    focus_id: Option<&str>,
) -> (Option<String>, bool, bool) {
    let Some(start) = focus_id.map(str::trim).filter(|s| !s.is_empty()) else {
        return (None, false, false);
    };
    let mut cur_id: Option<String> = Some(start.to_string());
    let mut popped = false;
    let mut visited: HashSet<String> = HashSet::new();

    for _ in 0..32 {
        let Some(target) = cur_id.clone() else {
            return (None, false, popped);
        };
        if !visited.insert(target.clone()) {
            return (None, false, true);
        }
        let Some(rec) = items
            .iter()
            .rev()
            .find(|r| r.id == target || extract_weave_item_meta(&r.id, &r.item).matches_id(&target))
        else {
            // Focused item was GC'd or removed: never stamp a zombie `part_of`.
            return (None, false, true);
        };
        let meta = extract_weave_item_meta(&rec.id, &rec.item);
        if meta.is_non_conversational_scope() {
            popped = true;
            cur_id = meta.parent_id;
            continue;
        }
        let resolved = if popped {
            Some(meta.canonical_id)
        } else {
            Some(target)
        };
        return (resolved, meta.branch_on_input, popped);
    }

    (None, false, true)
}

/// Looks up the latest live materialized record matching `target_id` across active/known weaves.
pub(crate) fn lookup_live_weave_item(guard: &SessionInner, target_id: &str) -> Option<Item> {
    let clean = target_id.trim();
    if clean.is_empty() {
        return None;
    }
    if let Some(ref fg_wid) = guard.active_foreground_weave {
        if let Some(w) = guard.weaves.get(fg_wid) {
            if let Some(rec) = w
                .items
                .iter()
                .rev()
                .find(|r| r.id == clean || extract_weave_item_meta(&r.id, &r.item).matches_id(clean))
            {
                return Some(rec.item.clone());
            }
        }
    }
    for wid in &guard.weave_order {
        if guard.active_foreground_weave.as_deref() == Some(wid.as_str()) {
            continue;
        }
        if let Some(w) = guard.weaves.get(wid) {
            if let Some(rec) = w
                .items
                .iter()
                .rev()
                .find(|r| r.id == clean || extract_weave_item_meta(&r.id, &r.item).matches_id(clean))
            {
                return Some(rec.item.clone());
            }
        }
    }
    for w in guard.weaves.values() {
        if let Some(rec) = w
            .items
            .iter()
            .rev()
            .find(|r| r.id == clean || extract_weave_item_meta(&r.id, &r.item).matches_id(clean))
        {
            return Some(rec.item.clone());
        }
    }
    None
}

fn unwrap_message_content_entries(entries: &BTreeMap<String, Item>) -> Option<BTreeMap<String, Item>> {
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if matches!(t.as_str(), "message" | "chatmessage") {
        entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .and_then(extract_assoc_entries)
    } else {
        None
    }
}

pub(crate) fn extract_part_of_id_from_entries(entries: &BTreeMap<String, Item>) -> Option<String> {
    let raw = entries.get("part_of")?;
    let id = match raw {
        Item::String(s) => s.trim().to_string(),
        Item::Word(w) => w.data.trim().to_string(),
        other => extract_assoc_entries(other)
            .and_then(|re| {
                re.get("target_id")
                    .or_else(|| re.get("id"))
                    .and_then(item_as_str)
            })
            .map(|s| s.trim().to_string())
            .unwrap_or_default(),
    };
    if id.is_empty() {
        None
    } else {
        Some(id)
    }
}

fn assoc_truthy(entries: &BTreeMap<String, Item>, keys: &[&str]) -> bool {
    keys.iter()
        .any(|k| entries.get(*k).is_some_and(axiom::is_truthy))
}

fn assoc_nonempty_str(entries: &BTreeMap<String, Item>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|k| entries.get(*k).and_then(item_as_str))
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_collection_mode_str(raw: &str) -> Option<CollectionMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "table" => Some(CollectionMode::Table),
        "grid" => Some(CollectionMode::Grid),
        "list" | "timeline" | "single" => Some(CollectionMode::List),
        _ => None,
    }
}

pub(crate) fn extract_weave_item_meta(rec_id: &str, item: &Item) -> WeaveItemMeta {
    let Some(entries) = extract_assoc_entries(item) else {
        return WeaveItemMeta {
            canonical_id: rec_id.to_string(),
            outer_id: None,
            parent_id: None,
            replace_id: None,
            explicit_scope: false,
            branch_on_input: false,
            no_branch: false,
            half_life_secs: None,
            entity_type_low: String::new(),
            status_badge: None,
            hinted_mode: None,
        };
    };
    let outer_id = entries
        .get("id")
        .or_else(|| entries.get("doc_id"))
        .or_else(|| entries.get("audio_id"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let canonical_id = mapper::canonical_target_id_for_entries(&entries)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| rec_id.to_string());
    let inner_opt = unwrap_message_content_entries(&entries);

    let parent_id = extract_part_of_id_from_entries(&entries)
        .or_else(|| inner_opt.as_ref().and_then(extract_part_of_id_from_entries))
        .filter(|pid| pid != &canonical_id && outer_id.as_deref() != Some(pid.as_str()));

    let replace_key = assoc_nonempty_str(&entries, &["replace_key"])
        .or_else(|| inner_opt.as_ref().and_then(|ie| assoc_nonempty_str(ie, &["replace_key"])));
    let wants_replace = assoc_truthy(&entries, &["replace"])
        || inner_opt
            .as_ref()
            .is_some_and(|ie| assoc_truthy(ie, &["replace"]));
    let replace_id = replace_key.or_else(|| {
        if wants_replace && !canonical_id.is_empty() {
            Some(canonical_id.clone())
        } else {
            None
        }
    });

    let explicit_scope = assoc_truthy(&entries, &["scope?", "is_scope"])
        || inner_opt
            .as_ref()
            .is_some_and(|ie| assoc_truthy(ie, &["scope?", "is_scope"]));
    let branch_on_input = assoc_truthy(&entries, &["branch_on_input?", "branch_on_input"])
        || inner_opt
            .as_ref()
            .is_some_and(|ie| assoc_truthy(ie, &["branch_on_input?", "branch_on_input"]));
    let no_branch = assoc_truthy(&entries, &["no_branch?", "no_branch"])
        || inner_opt
            .as_ref()
            .is_some_and(|ie| assoc_truthy(ie, &["no_branch?", "no_branch"]));
    let extract_hl = |m: &BTreeMap<String, Item>| {
        m.get("half_life")
            .or_else(|| m.get("half_life_seconds"))
            .and_then(mapper::item_as_i64)
            .filter(|&v| v > 0)
    };
    let half_life_secs = extract_hl(&entries).or_else(|| inner_opt.as_ref().and_then(extract_hl));

    let raw_status = assoc_nonempty_str(&entries, &["active_status"])
        .or_else(|| inner_opt.as_ref().and_then(|ie| assoc_nonempty_str(ie, &["active_status"])))
        .or_else(|| {
            if let Some(ref ie) = inner_opt {
                let itype = ie.get("type").and_then(item_as_str).unwrap_or_default();
                if !itype.is_empty() {
                    return assoc_nonempty_str(ie, &["status"]);
                }
            }
            let otype = entries
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default()
                .to_lowercase();
            if !otype.is_empty() && !matches!(otype.as_str(), "message" | "chatmessage") {
                assoc_nonempty_str(&entries, &["status"])
            } else {
                None
            }
        });
    let entity_type_low = inner_opt
        .as_ref()
        .and_then(|ie| ie.get("type").and_then(item_as_str))
        .or_else(|| entries.get("type").and_then(item_as_str))
        .unwrap_or_default()
        .to_lowercase();
    let status_badge = raw_status.filter(|s| {
        let low = s.trim().to_ascii_lowercase();
        if entity_type_low == "toolapprovalrequest"
            && matches!(low.as_str(), "approved" | "denied" | "resolved")
        {
            return false;
        }
        !matches!(low.as_str(), "idle" | "done" | "completed")
    });

    let hinted_mode = assoc_nonempty_str(&entries, &["child_view_mode", "view_mode"])
        .or_else(|| {
            inner_opt
                .as_ref()
                .and_then(|ie| assoc_nonempty_str(ie, &["child_view_mode", "view_mode"]))
        })
        .and_then(|raw| parse_collection_mode_str(&raw));

    WeaveItemMeta {
        canonical_id,
        outer_id,
        parent_id,
        replace_id,
        explicit_scope,
        branch_on_input,
        no_branch,
        half_life_secs,
        entity_type_low,
        status_badge,
        hinted_mode,
    }
}

/// Loads live `(response_count, cited_by_count)` per target entity ID from `GraphStore` `current_edges`,
/// counting full transitive `responds_to`/`replies_to` thread descendants cycle-safely.
/// Must NOT be called while holding `self.inner`.
pub(crate) fn load_relation_counts(
    db_path: &Path,
    fallback_edges: &[(String, String, String)],
) -> HashMap<String, (u32, u32)> {
    let mut counts: HashMap<String, (u32, u32)> = HashMap::new();
    let mut cite_sources: HashMap<String, HashSet<String>> = HashMap::new();
    let mut reply_adj: HashMap<String, Vec<String>> = HashMap::new();
    let mut push_rel = |rel: &str, src: String, dst: String| {
        if rel == "cites" {
            cite_sources.entry(dst).or_default().insert(src);
        } else {
            let entry = reply_adj.entry(dst).or_default();
            if !entry.contains(&src) {
                entry.push(src);
            }
        }
    };
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        if let Ok(store) = shared.lock() {
            if let Ok(mut stmt) = store.connection().prepare(
                "SELECT relation, source_id, target_id \
                 FROM current_edges \
                 WHERE relation IN ('responds_to', 'replies_to', 'cites')",
            ) {
                if let Ok(rows) = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                }) {
                    for (rel, src, dst) in rows.flatten() {
                        push_rel(&rel, src, dst);
                    }
                }
            }
        }
    }
    for (rel, src, dst) in fallback_edges {
        push_rel(rel, src.clone(), dst.clone());
    }
    for (tid, srcs) in &cite_sources {
        let entry = counts.entry(tid.clone()).or_insert((0, 0));
        entry.1 = srcs.len() as u32;
    }
    for tid in reply_adj.keys() {
        let mut visited: HashSet<&str> = HashSet::new();
        visited.insert(tid.as_str());
        let mut queue: std::collections::VecDeque<(&str, usize)> = std::collections::VecDeque::new();
        queue.push_back((tid.as_str(), 0));
        let mut resp_total = 0u32;
        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= 64 {
                continue;
            }
            if let Some(children) = reply_adj.get(cur) {
                for child in children {
                    if visited.insert(child.as_str()) {
                        resp_total = resp_total.saturating_add(1);
                        queue.push_back((child.as_str(), depth + 1));
                    }
                }
            }
        }
        if resp_total > 0 {
            let entry = counts.entry(tid.clone()).or_insert((0, 0));
            entry.0 = resp_total;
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

    let extract_reply_target = |r_item: &Item| -> Option<String> {
        item_as_str(r_item).or_else(|| {
            extract_assoc_entries(r_item).and_then(|re| {
                re.get("target_id")
                    .or_else(|| re.get("id"))
                    .and_then(item_as_str)
            })
        })
    };
    if let Some(r_item) = entries.get("responds_to").or_else(|| entries.get("reply_to")) {
        if let Some(tid) = extract_reply_target(r_item) {
            push_edge(&canon_src, "responds_to", &tid);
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

    if let Some(pid) = extract_part_of_id_from_entries(&entries) {
        push_edge(&canon_src, "part_of", &pid);
    }

    if let Some(inner) = entries.get("content").or_else(|| entries.get("payload")) {
        if let Some(ie) = extract_assoc_entries(inner) {
            if entries.get("part_of").is_none() {
                if let Some(pid) = extract_part_of_id_from_entries(&ie) {
                    push_edge(&canon_src, "part_of", &pid);
                }
            }
            if entries.get("responds_to").or_else(|| entries.get("reply_to")).is_none() {
                if let Some(r_item) = ie.get("responds_to").or_else(|| ie.get("reply_to")) {
                    if let Some(tid) = extract_reply_target(r_item) {
                        push_edge(&canon_src, "responds_to", &tid);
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

fn item_sent_at_ms_for_sort(item: &Item) -> i64 {
    let Some(e) = extract_assoc_entries(item) else {
        return 0;
    };
    e.get("sent_at")
        .or_else(|| e.get("published_at"))
        .or_else(|| e.get("timestamp"))
        .and_then(mapper::item_as_i64)
        .unwrap_or(0)
}

/// Queries `current_edges` (plus loaded weave items as fallback) for all items transitively responding to
/// (`responds_to`/`replies_to`) or directly citing (`cites`) `target_id`.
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
                "WITH RECURSIVE thread_replies(src_id, path, depth) AS ( \
                     SELECT source_id, ',' || ?1 || ',' || source_id || ',', 1 \
                     FROM current_edges \
                     WHERE target_id = ?1 AND relation IN ('responds_to', 'replies_to') \
                     UNION ALL \
                     SELECT e.source_id, t.path || e.source_id || ',', t.depth + 1 \
                     FROM current_edges e \
                     JOIN thread_replies t ON e.target_id = t.src_id \
                     WHERE e.relation IN ('responds_to', 'replies_to') \
                       AND t.depth < 64 \
                       AND INSTR(t.path, ',' || e.source_id || ',') = 0 \
                 ) \
                 SELECT src_id FROM thread_replies ORDER BY depth ASC",
            ) {
                if let Ok(rows) = stmt.query_map([target_id], |row| row.get::<_, String>(0)) {
                    for src in rows.flatten() {
                        if !response_ids.contains(&src) {
                            response_ids.push(src);
                        }
                    }
                }
            }
            if let Ok(mut stmt) = store.connection().prepare(
                "SELECT source_id FROM current_edges \
                 WHERE target_id = ?1 AND relation = 'cites' \
                 ORDER BY timestamp ASC, id ASC",
            ) {
                if let Ok(rows) = stmt.query_map([target_id], |row| row.get::<_, String>(0)) {
                    for src in rows.flatten() {
                        if !cite_ids.contains(&src) {
                            cite_ids.push(src);
                        }
                    }
                }
            }
        }
    }

    // Also include transitive in-memory fallback weave edges so local-only/uncommitted threads work cleanly.
    let mut fb_adj: HashMap<String, Vec<String>> = HashMap::new();
    for w in fallback_weaves.values() {
        for rec in &w.items {
            for edge in extract_relation_edges_from_item(&rec.item) {
                if let Some(ee) = extract_assoc_entries(&edge) {
                    let rel = ee.get("relation").and_then(item_as_str).unwrap_or_default();
                    let src = ee.get("source").and_then(item_as_str).unwrap_or_default();
                    let dst = ee.get("target").and_then(item_as_str).unwrap_or_default();
                    if (rel == "responds_to" || rel == "replies_to")
                        && !src.is_empty()
                        && !dst.is_empty()
                    {
                        fb_adj.entry(dst).or_default().push(src);
                    }
                }
            }
        }
    }
    let mut fb_visited: HashSet<String> = HashSet::new();
    fb_visited.insert(target_id.to_string());
    let mut fb_queue: std::collections::VecDeque<(String, usize)> = std::collections::VecDeque::new();
    fb_queue.push_back((target_id.to_string(), 0));
    for existing in &response_ids {
        if fb_visited.insert(existing.clone()) {
            fb_queue.push_back((existing.clone(), 1));
        }
    }
    while let Some((cur, depth)) = fb_queue.pop_front() {
        if depth >= 64 {
            continue;
        }
        if let Some(children) = fb_adj.get(&cur) {
            for ch in children {
                if fb_visited.insert(ch.clone()) {
                    if !response_ids.contains(ch) {
                        response_ids.push(ch.clone());
                    }
                    fb_queue.push_back((ch.clone(), depth + 1));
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

    let mut responses: Vec<Item> = response_ids
        .iter()
        .filter_map(|sid| resolve_source(sid))
        .collect();
    responses.sort_by_key(item_sent_at_ms_for_sort);
    let cited_by: Vec<Item> = cite_ids
        .iter()
        .filter_map(|sid| resolve_source(sid))
        .collect();
    (responses, cited_by)
}

/// Builds the authoritative local `author_id -> display_name` map as an implicit weave:
/// offline contact fallback -> synced self-asserted `SubverseIdentity` -> own persona ->
/// our contact-stream `SubverseIdentity` assertions (`view:<contacts_sid>`, ours overrides theirs).
pub(crate) fn build_known_author_names<B: std::borrow::Borrow<LoadedIdentityNames>>(
    db_names_in: B,
    guard: &SessionInner,
) -> HashMap<String, String> {
    let db_names = db_names_in.borrow();
    let mut names: HashMap<String, String> = HashMap::new();
    names.insert("anon".to_string(), "Anonymous".to_string());
    // 1. Offline contact fallbacks (before public profile syncs).
    for cmap in guard.persona_contacts.values() {
        for (root_addr, c) in cmap {
            if !c.device_name.trim().is_empty() && c.device_name != crate::UNKNOWN_PUBLIC_NAME {
                names.insert(root_addr.clone(), c.device_name.clone());
            }
        }
    }
    for (root_addr, c) in &guard.contacts {
        if !c.device_name.trim().is_empty() && c.device_name != crate::UNKNOWN_PUBLIC_NAME {
            names.insert(root_addr.clone(), c.device_name.clone());
        }
    }
    // 2. Their self-asserted public SubverseIdentity names (`_asserter == address`).
    for (addr, pub_name) in &db_names.public_names {
        if !addr.is_empty() && !pub_name.trim().is_empty() {
            names.insert(addr.clone(), pub_name.clone());
        }
    }
    // 3. Own local personas.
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
    // 4. Our contact-stream `SubverseIdentity` assertions (`view:<contacts_sid>`): ours overrides theirs.
    let mut apply_persona_contact_views = |p_root: &str| {
        let Some(pkeys) = guard.personas_keys.get(p_root) else {
            return;
        };
        let proles = guard
            .persona_role_caps
            .get(p_root)
            .unwrap_or(&guard.role_caps);
        let mut best_for_persona: HashMap<String, (i64, String)> = HashMap::new();
        for csid in pkeys.all_contacts_stream_ids(proles) {
            let vsid = format!("view:{csid}");
            if let Some(smap) = db_names.contact_view_names.get(&vsid) {
                for (subj_addr, (ts, dname)) in smap {
                    if !subj_addr.is_empty() && !dname.trim().is_empty() {
                        let replace = best_for_persona
                            .get(subj_addr)
                            .is_none_or(|(prev_ts, _)| *ts >= *prev_ts);
                        if replace {
                            best_for_persona.insert(subj_addr.clone(), (*ts, dname.clone()));
                        }
                    }
                }
            }
        }
        for (subj_addr, (_, dname)) in best_for_persona {
            names.insert(subj_addr, dname);
        }
    };
    for p_root in &guard.personas_order {
        if p_root != &guard.active_root_address {
            apply_persona_contact_views(p_root);
        }
    }
    if !guard.active_root_address.is_empty() {
        apply_persona_contact_views(&guard.active_root_address);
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
    should_hold_multicast_lock_for(
        net,
        pow,
        app_foreground,
        !cfg!(test) && !cfg!(target_os = "android"),
    )
}

pub(crate) struct ComputedScopeData {
    pub(crate) effective_focus_id: Option<String>,
    pub(crate) breadcrumbs: Vec<ScopeCrumb>,
    pub(crate) focused_header_record: Option<WeaveRecord>,
    pub(crate) branch_on_input: bool,
    pub(crate) active_mode: CollectionMode,
    pub(crate) slice_records: Vec<WeaveRecord>,
    pub(crate) rollups: HashMap<String, ScopeRollup>,
    pub(crate) known_items: HashMap<String, Item>,
}

pub(crate) fn build_weave_known_items_map(records: &[WeaveRecord]) -> HashMap<String, Item> {
    let mut map = HashMap::with_capacity(records.len() * 2);
    for r in records {
        let meta = extract_weave_item_meta(&r.id, &r.item);
        insert_known_weave_item(&mut map, &r.id, &meta, &r.item);
    }
    map
}

fn insert_known_weave_item(
    map: &mut HashMap<String, Item>,
    rec_id: &str,
    meta: &WeaveItemMeta,
    item: &Item,
) {
    map.insert(rec_id.to_string(), item.clone());
    if let Some(ref oid) = meta.outer_id {
        map.insert(oid.clone(), item.clone());
    }
    let canon_target = extract_assoc_entries(item)
        .and_then(|entries| {
            let t = entries
                .get("type")
                .and_then(item_as_str)
                .unwrap_or_default()
                .to_lowercase();
            if matches!(t.as_str(), "message" | "chatmessage") {
                entries
                    .get("content")
                    .or_else(|| entries.get("payload"))
                    .filter(|inner| {
                        extract_assoc_entries(inner).is_some_and(|ie| {
                            ie.contains_key("id")
                                || ie.contains_key("doc_id")
                                || ie.contains_key("audio_id")
                        })
                    })
                    .cloned()
            } else {
                None
            }
        })
        .unwrap_or_else(|| item.clone());
    map.insert(meta.canonical_id.clone(), canon_target);
}

fn truncate_chars_40(s: &str) -> String {
    let clean = s.trim();
    let mut chars = clean.chars();
    let head: String = chars.by_ref().take(40).collect();
    if chars.next().is_some() {
        format!("{head}…")
    } else {
        head
    }
}

fn scope_crumb_title(db_path: &Path, w: &WeaveInstance, item: &Item) -> String {
    if let Some(entries) = extract_assoc_entries(item) {
        let inner = unwrap_message_content_entries(&entries);
        let pick = |m: &BTreeMap<String, Item>| {
            m.get("title")
                .or_else(|| m.get("name"))
                .or_else(|| m.get("caption"))
                .or_else(|| m.get("summary"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };
        if let Some(t) = inner.as_ref().and_then(pick).or_else(|| pick(&entries)) {
            return truncate_chars_40(&t);
        }
    }
    let fallback = preview_summary_for_weave_record(db_path, w, item);
    let cleaned = truncate_chars_40(&fallback);
    if cleaned.is_empty() {
        "Item".to_string()
    } else {
        cleaned
    }
}

fn is_image_weave_item(item: &Item) -> bool {
    let Some(entries) = extract_assoc_entries(item) else {
        return false;
    };
    let check_type = |m: &BTreeMap<String, Item>| {
        m.get("type")
            .and_then(item_as_str)
            .is_some_and(|t| t.eq_ignore_ascii_case("image") || t.eq_ignore_ascii_case("photo"))
    };
    check_type(&entries) || unwrap_message_content_entries(&entries).is_some_and(|ie| check_type(&ie))
}

#[derive(Clone)]
struct SubtreeStats {
    descendant_count: u32,
    latest_ts: i64,
    latest_idx: usize,
    active_status: Option<(i64, String)>,
}

pub(crate) fn compute_weave_scope_data(db_path: &Path, w: &WeaveInstance) -> ComputedScopeData {
    compute_weave_scope_data_for(db_path, w, None)
}

pub(crate) fn compute_weave_scope_data_for(
    db_path: &Path,
    w: &WeaveInstance,
    focus_override: Option<Option<&str>>,
) -> ComputedScopeData {
    let n = w.items.len();
    let metas: Vec<WeaveItemMeta> = w
        .items
        .iter()
        .map(|r| extract_weave_item_meta(&r.id, &r.item))
        .collect();

    let mut id_to_idx: HashMap<String, usize> = HashMap::with_capacity(n * 2);
    let mut known_items: HashMap<String, Item> = HashMap::with_capacity(n * 2);
    for (i, r) in w.items.iter().enumerate() {
        id_to_idx.insert(r.id.clone(), i);
        id_to_idx.insert(metas[i].canonical_id.clone(), i);
        if let Some(ref oid) = metas[i].outer_id {
            id_to_idx.insert(oid.clone(), i);
        }
        insert_known_weave_item(&mut known_items, &r.id, &metas[i], &r.item);
    }

    let parent_idx: Vec<Option<usize>> = metas
        .iter()
        .enumerate()
        .map(|(i, m)| {
            m.parent_id
                .as_deref()
                .and_then(|pid| id_to_idx.get(pid).copied())
                .filter(|&pidx| pidx != i)
        })
        .collect();

    let mut children_of: HashMap<usize, Vec<usize>> = HashMap::new();
    for (i, pidx_opt) in parent_idx.iter().enumerate() {
        if let Some(pidx) = pidx_opt {
            children_of.entry(*pidx).or_default().push(i);
        }
    }

    let requested_focus: Option<&str> = match focus_override {
        Some(ov) => ov.map(str::trim).filter(|s| !s.is_empty()),
        None => w.focus_id.as_deref(),
    };
    let focus_idx: Option<usize> = requested_focus.and_then(|fid| id_to_idx.get(fid).copied());
    let effective_focus_id: Option<String> = focus_idx.map(|i| metas[i].canonical_id.clone());

    let mut breadcrumbs: Vec<ScopeCrumb> = Vec::new();
    if let Some(mut cur) = focus_idx {
        let mut chain: Vec<usize> = Vec::new();
        let mut seen: HashSet<usize> = HashSet::new();
        while seen.insert(cur) && chain.len() < 32 {
            chain.push(cur);
            if let Some(p) = parent_idx[cur] {
                cur = p;
            } else {
                break;
            }
        }
        chain.reverse();
        for idx in chain {
            breadcrumbs.push(ScopeCrumb {
                item_id: metas[idx].canonical_id.clone(),
                title: scope_crumb_title(db_path, w, &w.items[idx].item),
            });
        }
    }

    // Cycle-safe memoized subtree aggregation
    let mut memo: Vec<Option<SubtreeStats>> = vec![None; n];
    fn eval_stats(
        i: usize,
        w: &WeaveInstance,
        metas: &[WeaveItemMeta],
        children_of: &HashMap<usize, Vec<usize>>,
        memo: &mut [Option<SubtreeStats>],
        visiting: &mut HashSet<usize>,
    ) -> SubtreeStats {
        if let Some(ref cached) = memo[i] {
            return cached.clone();
        }
        if !visiting.insert(i) {
            return SubtreeStats {
                descendant_count: 0,
                latest_ts: w.items[i].sent_at,
                latest_idx: i,
                active_status: metas[i].status_badge.clone().map(|s| (w.items[i].sent_at, s)),
            };
        }
        let mut desc_count: u32 = 0;
        let mut best_ts: i64 = w.items[i].sent_at;
        let mut best_idx: usize = i;
        let mut best_child_status: Option<(i64, String)> = None;

        if let Some(children) = children_of.get(&i) {
            for &c in children {
                let cs = eval_stats(c, w, metas, children_of, memo, visiting);
                desc_count = desc_count.saturating_add(1).saturating_add(cs.descendant_count);
                if (cs.latest_ts, cs.latest_idx) > (best_ts, best_idx) || best_idx == i {
                    best_ts = cs.latest_ts;
                    best_idx = cs.latest_idx;
                }
                if let Some((sts, ref sbadge)) = cs.active_status {
                    if best_child_status
                        .as_ref()
                        .is_none_or(|(prev_ts, _)| sts >= *prev_ts)
                    {
                        best_child_status = Some((sts, sbadge.clone()));
                    }
                }
            }
        }
        visiting.remove(&i);
        let active_status = best_child_status
            .or_else(|| metas[i].status_badge.clone().map(|s| (w.items[i].sent_at, s)));
        let res = SubtreeStats {
            descendant_count: desc_count,
            latest_ts: best_ts,
            latest_idx: best_idx,
            active_status,
        };
        memo[i] = Some(res.clone());
        res
    }

    let mut visiting: HashSet<usize> = HashSet::new();
    for i in 0..n {
        let _ = eval_stats(i, w, &metas, &children_of, &mut memo, &mut visiting);
    }

    let mut rollups: HashMap<String, ScopeRollup> = HashMap::new();
    for i in 0..n {
        let child_count = children_of.get(&i).map_or(0, |v| v.len()) as u32;
        if child_count == 0 && !metas[i].explicit_scope {
            continue;
        }
        let st = memo[i].as_ref().unwrap();
        let (latest_preview, latest_at_ms, latest_at_display) = if child_count > 0 && st.latest_idx != i {
            let raw_prev = preview_summary_for_weave_record(db_path, w, &w.items[st.latest_idx].item);
            let mut chars = raw_prev.chars();
            let head: String = chars.by_ref().take(64).collect();
            let prev = if chars.next().is_some() {
                format!("{head}…")
            } else {
                head
            };
            let ts = st.latest_ts;
            (prev, Some(ts), mapper::format_epoch_ms(ts))
        } else {
            (String::new(), None, String::new())
        };
        let ru = ScopeRollup {
            target_id: metas[i].canonical_id.clone(),
            is_scope: metas[i].explicit_scope || child_count > 0,
            child_count,
            descendant_count: st.descendant_count,
            latest_preview,
            latest_at_ms,
            latest_at_display,
            active_status: st.active_status.as_ref().map(|(_, s)| s.clone()),
        };
        rollups.insert(metas[i].canonical_id.clone(), ru.clone());
        rollups.insert(w.items[i].id.clone(), ru.clone());
        if let Some(ref oid) = metas[i].outer_id {
            rollups.insert(oid.clone(), ru);
        }
    }

    let mut slice_indices: Vec<usize> = (0..n)
        .filter(|&i| match focus_idx {
            None => parent_idx[i].is_none(),
            Some(fidx) => parent_idx[i] == Some(fidx),
        })
        .collect();

    if slice_indices.len() >= 2
        && slice_indices
            .iter()
            .all(|&i| rollups.contains_key(&metas[i].canonical_id))
    {
        slice_indices.sort_by(|&a, &b| {
            let ta = memo[a].as_ref().map_or(w.items[a].sent_at, |s| s.latest_ts);
            let tb = memo[b].as_ref().map_or(w.items[b].sent_at, |s| s.latest_ts);
            (tb, w.items[b].sent_at, b).cmp(&(ta, w.items[a].sent_at, a))
        });
    }

    let branch_on_input = focus_idx.is_some_and(|fidx| metas[fidx].branch_on_input);
    let scope_key = effective_focus_id.as_deref().unwrap_or("");
    let active_mode = w
        .scope_modes
        .get(scope_key)
        .copied()
        .or_else(|| focus_idx.and_then(|fidx| metas[fidx].hinted_mode))
        .unwrap_or_else(|| {
            if slice_indices.len() >= 2
                && slice_indices
                    .iter()
                    .all(|&i| is_image_weave_item(&w.items[i].item))
            {
                CollectionMode::Grid
            } else {
                CollectionMode::List
            }
        });

    let focused_header_record = focus_idx.map(|fidx| w.items[fidx].clone());
    let slice_records: Vec<WeaveRecord> = slice_indices.into_iter().map(|i| w.items[i].clone()).collect();

    ComputedScopeData {
        effective_focus_id,
        breadcrumbs,
        focused_header_record,
        branch_on_input,
        active_mode,
        slice_records,
        rollups,
        known_items,
    }
}
