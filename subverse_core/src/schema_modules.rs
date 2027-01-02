#[allow(unused_imports)]
use crate::*;
use base64ct::{Base64UrlUnpadded, Encoding};
use kcats::types::container::dictionary::{
    default_structural_custom_type_check, is_core_spec_type, Entry as DictEntry, Executable,
    TypeOracle,
};
use std::collections::VecDeque;

#[derive(Clone, Debug)]
struct NodeTypeRecord {
    id: String,
    name: String,
    aliases: Vec<String>,
    schema_stream_id: String,
    stream_id: String,
    required_fields: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct KcatsModuleRecord {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) stream_id: String,
    pub(crate) stream_kind: String,
    pub(crate) asserter: String,
    pub(crate) code_src: String,
    pub(crate) suggest_quot: Option<Item>,
    pub(crate) declared_schemas: Vec<String>,
}

#[derive(Clone)]
struct CachedWorkspaceOverlay {
    base_words_ptr: usize,
    base_modules: Vec<Namespace>,
    module_sig: Vec<(String, String)>,
    dict: Dictionary,
    overlay_namespaces: Vec<Namespace>,
    peer_modules: HashMap<Namespace, String>,
    local_modules: HashMap<Namespace, String>,
    active_suggest_quotations: Vec<Item>,
}

#[derive(Default)]
struct CachedSchemaGraph {
    commit_seq: i64,
    node_types: Vec<NodeTypeRecord>,
    by_name: HashMap<String, Vec<usize>>,
    supertypes_by_id: HashMap<String, HashSet<String>>,
    modules: Vec<KcatsModuleRecord>,
    module_part_of: HashMap<String, HashSet<String>>,
    schema_deps: HashMap<String, HashSet<String>>,
    module_scopes: HashMap<Namespace, HashSet<String>>,
    functional_dict: Option<Dictionary>,
    compiled_trampolines:
        HashMap<(String, bool), (Namespace, Vec<(kcats::types::Word, DictEntry)>)>,
    compiled_overlays: HashMap<String, (Namespace, Vec<(kcats::types::Word, DictEntry)>)>,
    workspace_overlay: Option<CachedWorkspaceOverlay>,
}

pub(crate) struct SchemaModuleRegistry {
    db_path: PathBuf,
    cache: Mutex<CachedSchemaGraph>,
}

impl SchemaModuleRegistry {
    pub(crate) fn new(db_path: PathBuf) -> Self {
        Self {
            db_path,
            cache: Mutex::new(CachedSchemaGraph {
                commit_seq: -1,
                ..Default::default()
            }),
        }
    }

    pub(crate) fn refresh_if_needed(&self) -> bool {
        let Ok(shared) = kcats_db::open_shared_store(&self.db_path) else {
            return false;
        };
        let store = kcats_db::lock_shared_store(&shared);
        let clock_seq: i64 = store
            .connection()
            .query_row("SELECT seq FROM commit_clock WHERE id = 1", [], |r| r.get(0))
            .unwrap_or(0);

        {
            let guard = self.cache.lock().unwrap();
            if guard.commit_seq == clock_seq {
                return false;
            }
        }

        let loaded = load_schema_graph_from_store(&store, clock_seq);
        let mut guard = self.cache.lock().unwrap();
        let func_dict = guard.functional_dict.take();
        let scopes = std::mem::take(&mut guard.module_scopes);
        let trampolines = std::mem::take(&mut guard.compiled_trampolines);
        let overlays = std::mem::take(&mut guard.compiled_overlays);
        let ws_overlay = guard.workspace_overlay.take();
        *guard = loaded;
        guard.functional_dict = func_dict;
        guard.module_scopes = scopes;
        guard.compiled_trampolines = trampolines;
        guard.compiled_overlays = overlays;
        guard.workspace_overlay = ws_overlay;
        true
    }

    pub(crate) fn register_module_scope(&self, ns: Namespace, schemas: HashSet<String>) {
        if schemas.is_empty() {
            return;
        }
        self.refresh_if_needed();
        let mut guard = self.cache.lock().unwrap();
        let expanded = expand_schema_dependencies(&guard.schema_deps, &schemas);
        guard.module_scopes.insert(ns, expanded);
    }

    pub(crate) fn functional_dictionary(&self) -> Dictionary {
        {
            let guard = self.cache.lock().unwrap();
            if let Some(ref d) = guard.functional_dict {
                return d.clone();
            }
        }
        let mut init_env = Environment::default();
        if serialize::parse_input(&mut init_env, "functional".to_string()).is_ok() {
            let evaluated = block_on_tokio(axiom::eval_with_limit(init_env, 10_000));
            if let Ok(done_env) = evaluated {
                if let Some(Item::Dictionary(d)) = done_env.stack.front() {
                    let dict = (**d).clone();
                    let mut guard = self.cache.lock().unwrap();
                    guard.functional_dict = Some(dict.clone());
                    return dict;
                }
            }
        }
        Environment::default().dictionary
    }

    fn modules_for_weave(
        &self,
        weave_opt: Option<&WeaveInstance>,
        _local_roots: &HashSet<String>,
    ) -> Vec<(KcatsModuleRecord, bool, HashSet<String>)> {
        self.refresh_if_needed();
        let guard = self.cache.lock().unwrap();

        let peer_root = weave_opt.and_then(|w| w.peer_root.as_deref());
        let input_sids: HashSet<&str> = weave_opt
            .map(|w| w.input_caps.iter().map(|c| c.stream_id.as_str()).collect())
            .unwrap_or_default();
        let declared_sids: HashSet<&str> = weave_opt
            .map(|w| w.declared_schemas.iter().map(String::as_str).collect())
            .unwrap_or_default();
        let is_workspace = weave_opt.is_none_or(|w| w.kind == WeaveKind::Workspace);

        let mut out = Vec::new();
        for rec in &guard.modules {
            let mut scope_seeds: HashSet<String> = HashSet::new();
            scope_seeds.insert(rec.stream_id.clone());
            for s in &rec.declared_schemas {
                scope_seeds.insert(s.clone());
            }
            if let Some(parts) = guard.module_part_of.get(&rec.id) {
                scope_seeds.extend(parts.iter().cloned());
            }
            for ds in &declared_sids {
                scope_seeds.insert((*ds).to_string());
            }

            let is_bundled_subverse_schema = rec.stream_kind == "schema"
                && is_expected_schema_asserter(&rec.stream_id, &rec.asserter)
                && (rec.stream_id == "stream_schema_core_v1"
                    || rec.stream_id.starts_with("stream_schema_subverse_"));
            if is_bundled_subverse_schema {
                // Global core/bundled Subverse schema modules (e.g. `subverse_backup.json`)
                out.push((rec.clone(), false, scope_seeds));
                continue;
            }
            if is_workspace {
                continue;
            }
            let asserter_matches_peer =
                peer_root.is_some_and(|pr| !pr.is_empty() && rec.asserter == pr);
            let stream_in_weave = input_sids.contains(rec.stream_id.as_str())
                || declared_sids.contains(rec.stream_id.as_str())
                || guard
                    .module_part_of
                    .get(&rec.id)
                    .is_some_and(|ps| ps.iter().any(|p| declared_sids.contains(p.as_str())));

            if asserter_matches_peer || stream_in_weave {
                out.push((rec.clone(), true, scope_seeds));
            }
        }
        out
    }
}

fn expand_schema_dependencies(
    deps_map: &HashMap<String, HashSet<String>>,
    seeds: &HashSet<String>,
) -> HashSet<String> {
    let mut visited: HashSet<String> = HashSet::new();
    let mut queue: VecDeque<String> = seeds.iter().cloned().collect();
    while let Some(s) = queue.pop_front() {
        if !visited.insert(s.clone()) {
            continue;
        }
        if let Some(deps) = deps_map.get(&s) {
            for d in deps {
                if !visited.contains(d) {
                    queue.push_back(d.clone());
                }
            }
        }
    }
    visited
}

fn load_schema_graph_from_store(
    store: &graph_store::GraphStore,
    clock_seq: i64,
) -> CachedSchemaGraph {
    let mut node_types: Vec<NodeTypeRecord> = Vec::new();
    let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();

    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT id, name, properties, _stream_id FROM current_nodes WHERE type = 'NodeType'",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        }) {
            for (id, col_name, props_json, stream_id) in rows.flatten() {
                let props: serde_json::Value =
                    serde_json::from_str(&props_json).unwrap_or(serde_json::Value::Null);
                let name = if !col_name.trim().is_empty() {
                    col_name
                } else {
                    props
                        .get("name")
                        .and_then(|v| v.as_str())
                        .unwrap_or_default()
                        .to_string()
                };
                if name.trim().is_empty() {
                    continue;
                }
                let schema_stream_id = props
                    .get("stream_id")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(stream_id.as_str())
                    .to_string();
                let mut aliases: Vec<String> = Vec::new();
                if let Some(arr) = props.get("aliases").and_then(|v| v.as_array()) {
                    for a in arr {
                        if let Some(s) = a.as_str().filter(|s| !s.trim().is_empty()) {
                            aliases.push(s.to_string());
                        }
                    }
                }
                let mut required_fields: Vec<String> = Vec::new();
                if let Some(arr) = props.get("required_fields").and_then(|v| v.as_array()) {
                    for f in arr {
                        if let Some(k) = f.as_str().filter(|s| !is_ignored_req_field(s)) {
                            if !required_fields.iter().any(|existing| existing == k) {
                                required_fields.push(k.to_string());
                            }
                        }
                    }
                }
                if let Some(obj) = props.get("fields").and_then(|v| v.as_object()) {
                    for (k, v) in obj {
                        if is_ignored_req_field(k) {
                            continue;
                        }
                        if v.as_str()
                            .is_some_and(|desc| desc.to_ascii_lowercase().contains("required"))
                            && !required_fields.iter().any(|existing| existing == k)
                        {
                            required_fields.push(k.clone());
                        }
                    }
                }
                let idx = node_types.len();
                by_name.entry(name.clone()).or_default().push(idx);
                for a in &aliases {
                    by_name.entry(a.clone()).or_default().push(idx);
                }
                node_types.push(NodeTypeRecord {
                    id,
                    name,
                    aliases,
                    schema_stream_id,
                    stream_id,
                    required_fields,
                });
            }
        }
    }

    let mut composed_direct: HashMap<String, Vec<String>> = HashMap::new();
    let mut module_part_of: HashMap<String, HashSet<String>> = HashMap::new();
    let mut schema_deps: HashMap<String, HashSet<String>> = HashMap::new();

    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT source_id, target_id, relation FROM current_edges \
         WHERE relation IN ('composed_of', 'part_of', 'depends_on')",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        }) {
            for (src, dst, rel) in rows.flatten() {
                match rel.as_str() {
                    "composed_of" => {
                        composed_direct.entry(src).or_default().push(dst);
                    }
                    "part_of" => {
                        module_part_of.entry(src).or_default().insert(dst);
                    }
                    "depends_on" => {
                        schema_deps.entry(src).or_default().insert(dst);
                    }
                    _ => {}
                }
            }
        }
    }

    let mut supertypes_by_id: HashMap<String, HashSet<String>> = HashMap::new();
    for nt in &node_types {
        let mut supers: HashSet<String> = HashSet::new();
        let mut queue: VecDeque<(String, usize)> = VecDeque::new();
        queue.push_back((nt.id.clone(), 0));
        while let Some((cur, depth)) = queue.pop_front() {
            if depth >= 8 {
                continue;
            }
            if let Some(parents) = composed_direct.get(&cur) {
                for p in parents {
                    if p != &nt.id && supers.insert(p.clone()) {
                        queue.push_back((p.clone(), depth + 1));
                    }
                }
            }
        }
        if !supers.is_empty() {
            supertypes_by_id.insert(nt.id.clone(), supers);
        }
    }

    let mut modules: Vec<KcatsModuleRecord> = Vec::new();
    if let Ok(mut stmt) = store.connection().prepare(
        "SELECT id, name, properties, _stream_id, _asserter, _stream_kind \
         FROM current_nodes WHERE type = 'KcatsModule'",
    ) {
        if let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        }) {
            for (id, col_name, props_json, stream_id, asserter, stream_kind) in rows.flatten() {
                let Some(item) = mapper::item_from_properties_json(&props_json) else {
                    continue;
                };
                if let Some(rec) = parse_kcats_module_item(
                    &item,
                    Some(&id),
                    Some(&col_name),
                    &stream_id,
                    &stream_kind,
                    &asserter,
                ) {
                    modules.push(rec);
                }
            }
        }
    }

    CachedSchemaGraph {
        commit_seq: clock_seq,
        node_types,
        by_name,
        supertypes_by_id,
        modules,
        module_part_of,
        schema_deps,
        module_scopes: HashMap::new(),
        functional_dict: None,
        compiled_trampolines: HashMap::new(),
        compiled_overlays: HashMap::new(),
        workspace_overlay: None,
    }
}

fn is_ignored_req_field(k: &str) -> bool {
    matches!(k, "id" | "type" | "_schema" | "_stream_id")
}

pub(crate) fn parse_kcats_module_item(
    item: &Item,
    fallback_id: Option<&str>,
    fallback_name: Option<&str>,
    stream_id: &str,
    stream_kind: &str,
    asserter: &str,
) -> Option<KcatsModuleRecord> {
    let entries = extract_assoc_entries(item)?;
    let code_item = entries.get("code")?;
    let code_src = match code_item {
        Item::String(s) => (**s).clone(),
        Item::List(_) | Item::Program(_) | Item::Assoc(_) => code_item.emit(),
        _ => return None,
    };
    if code_src.trim().is_empty() {
        return None;
    }

    let name = entries
        .get("name")
        .or_else(|| entries.get("title"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            fallback_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| "Counterparty".to_string());

    let id = entries
        .get("id")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            fallback_id
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| format!("module_{}_{}", stream_id, name));

    let suggest_quot = entries.get("suggest").and_then(parse_suggest_quotation_item);

    let declared_schemas: Vec<String> = match entries.get("schemas") {
        Some(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
        Some(other) => item_as_str(other).into_iter().collect(),
        None => Vec::new(),
    };

    Some(KcatsModuleRecord {
        id,
        name,
        stream_id: stream_id.to_string(),
        stream_kind: stream_kind.to_string(),
        asserter: asserter.to_string(),
        code_src,
        suggest_quot,
        declared_schemas,
    })
}

fn parse_suggest_quotation_item(item: &Item) -> Option<Item> {
    match item {
        Item::List(_) | Item::Program(_) => Some(item.clone()),
        Item::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return None;
            }
            let mut parsed = serialize::parse(trimmed.to_string()).ok()?;
            match parsed.pop_front()? {
                it @ (Item::List(_) | Item::Program(_)) => Some(it),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_expected_schema_asserter(stream_id: &str, asserter: &str) -> bool {
    if asserter.is_empty() {
        return true;
    }
    let mut h = Sha256::new();
    h.update(b"subverse-schema-stream-v1:");
    h.update(stream_id.as_bytes());
    let digest = h.finalize();
    let mut buf = [0u8; 64];
    Base64UrlUnpadded::encode(digest.as_slice(), &mut buf)
        .ok()
        .is_some_and(|expected| asserter == expected)
}

fn ns_matches_stream(ns: &[u8], stream_id: &str) -> bool {
    if stream_id.is_empty() {
        return false;
    }
    if stream_id.as_bytes() == ns {
        return true;
    }
    let mut buf = vec![0u8; stream_id.len()];
    if Base64UrlUnpadded::decode(stream_id, &mut buf)
        .ok()
        .is_some_and(|raw| raw == ns)
    {
        return true;
    }
    let digest = Sha256::digest(stream_id.as_bytes());
    digest.as_slice() == ns
}

fn extract_type_word_parts(item: &Item) -> (Option<Namespace>, Option<String>) {
    match item {
        Item::Assoc(a) => match a.get(&fit!("type")) {
            Some(Item::Word(w)) => (w.namespace, Some(w.data.to_string())),
            Some(Item::String(s)) => (None, Some((**s).clone())),
            _ => (None, None),
        },
        Item::List(l) => {
            for el in l.iter() {
                if let Item::List(pair) = el {
                    let is_type = match pair.front() {
                        Some(Item::Word(w)) => w.data.as_str() == "type",
                        Some(Item::String(s)) => s.as_str() == "type",
                        _ => false,
                    };
                    if is_type {
                        return match pair.get(1) {
                            Some(Item::Word(w)) => (w.namespace, Some(w.data.to_string())),
                            Some(Item::String(s)) => (None, Some((**s).clone())),
                            _ => (None, None),
                        };
                    }
                }
            }
            (None, None)
        }
        _ => (None, None),
    }
}

fn candidate_matches_tag(
    nt: &NodeTypeRecord,
    item_type_ns: Option<Namespace>,
    explicit_schema: Option<&str>,
) -> bool {
    if let Some(it_ns) = item_type_ns {
        if !ns_matches_stream(it_ns.as_slice(), &nt.schema_stream_id)
            && !ns_matches_stream(it_ns.as_slice(), &nt.stream_id)
        {
            return false;
        }
    }
    if let Some(es) = explicit_schema {
        if es != nt.schema_stream_id && es != nt.stream_id {
            return false;
        }
    }
    true
}

fn has_geo_coordinates(entries: &BTreeMap<String, Item>) -> bool {
    let has_lat = entries
        .get("lat")
        .or_else(|| entries.get("latitude"))
        .and_then(crate::mapper::item_as_f64)
        .is_some_and(f64::is_finite);
    let has_lon = entries
        .get("lon")
        .or_else(|| entries.get("lng"))
        .or_else(|| entries.get("longitude"))
        .and_then(crate::mapper::item_as_f64)
        .is_some_and(f64::is_finite);
    (has_lat && has_lon) || entries.contains_key("coordinates")
}

impl TypeOracle for SchemaModuleRegistry {
    fn check_custom_type(
        &self,
        item: &Item,
        expected: &kcats::types::Word,
        def_module_ns: &Namespace,
    ) -> bool {
        let Some(entries) = extract_assoc_entries(item) else {
            return false;
        };
        let (item_type_ns, actual_type_opt) = extract_type_word_parts(item);
        let Some(actual_type_name) = actual_type_opt.filter(|s| !s.is_empty()) else {
            return false;
        };
        let explicit_schema = entries.get("_schema").and_then(item_as_str);

        // System GPS / telemetry `[type Location]` fixes carry `[lat ...]` and `[lon ...]` without
        // a place `name`, whereas `contacts_and_address.json` aliases `Location` onto `Place`
        // (`name` required). Accept coordinate-bearing `Location` / `GeoPoint` / `Place` items directly.
        if expected.namespace.is_none()
            && matches!(expected.data.as_str(), "Location" | "GeoPoint" | "Place")
            && matches!(actual_type_name.as_str(), "Location" | "GeoPoint" | "Place")
            && has_geo_coordinates(&entries)
        {
            return true;
        }

        self.refresh_if_needed();
        let guard = self.cache.lock().unwrap();

        let all_matching: Vec<&NodeTypeRecord> = guard
            .by_name
            .get(expected.data.as_str())
            .into_iter()
            .flatten()
            .filter_map(|&idx| guard.node_types.get(idx))
            .collect();

        if all_matching.is_empty() {
            return default_structural_custom_type_check(item, expected);
        }

        let candidates: Vec<&NodeTypeRecord> = if let Some(exp_ns) = expected.namespace {
            if let Some(it_ns) = item_type_ns {
                if it_ns != exp_ns {
                    return false;
                }
            }
            if let Some(ref es) = explicit_schema {
                if !ns_matches_stream(exp_ns.as_slice(), es) {
                    return false;
                }
            }
            let ns_filtered: Vec<&NodeTypeRecord> = all_matching
                .into_iter()
                .filter(|nt| {
                    ns_matches_stream(exp_ns.as_slice(), &nt.schema_stream_id)
                        || ns_matches_stream(exp_ns.as_slice(), &nt.stream_id)
                })
                .collect();
            if ns_filtered.is_empty() {
                return default_structural_custom_type_check(item, expected);
            }
            ns_filtered
        } else if let Some(scope) = guard.module_scopes.get(def_module_ns) {
            let scoped: Vec<&NodeTypeRecord> = all_matching
                .iter()
                .copied()
                .filter(|nt| scope.contains(&nt.schema_stream_id) || scope.contains(&nt.stream_id))
                .collect();
            if scoped.is_empty() {
                all_matching
            } else {
                scoped
            }
        } else {
            all_matching
        };

        let scope_opt = if expected.namespace.is_none() {
            guard.module_scopes.get(def_module_ns)
        } else {
            None
        };

        let sub_candidates_all: Vec<&NodeTypeRecord> = guard
            .by_name
            .get(&actual_type_name)
            .into_iter()
            .flatten()
            .filter_map(|&idx| guard.node_types.get(idx))
            .collect();
        let sub_candidates: Vec<&NodeTypeRecord> = if let Some(scope) = scope_opt {
            let scoped: Vec<&NodeTypeRecord> = sub_candidates_all
                .iter()
                .copied()
                .filter(|nt| scope.contains(&nt.schema_stream_id) || scope.contains(&nt.stream_id))
                .collect();
            if scoped.is_empty() {
                sub_candidates_all
            } else {
                scoped
            }
        } else {
            sub_candidates_all
        };

        for target_nt in &candidates {
            let is_direct = (actual_type_name == target_nt.name
                || target_nt.aliases.iter().any(|a| a == &actual_type_name))
                && candidate_matches_tag(target_nt, item_type_ns, explicit_schema.as_deref())
                && target_nt
                    .required_fields
                    .iter()
                    .all(|rf| entries.contains_key(rf));
            if is_direct {
                return true;
            }

            let is_subtype = sub_candidates.iter().any(|sub_nt| {
                guard
                    .supertypes_by_id
                    .get(&sub_nt.id)
                    .is_some_and(|supers| supers.contains(&target_nt.id))
                    && candidate_matches_tag(sub_nt, item_type_ns, explicit_schema.as_deref())
                    && sub_nt
                        .required_fields
                        .iter()
                        .all(|rf| entries.contains_key(rf))
                    && target_nt
                        .required_fields
                        .iter()
                        .all(|rf| entries.contains_key(rf))
            });
            if is_subtype {
                return true;
            }
        }

        false
    }

    fn subtyping_distance(
        &self,
        actual: &kcats::types::Word,
        expected: &kcats::types::Word,
        actual_ns: &Namespace,
        expected_ns: &Namespace,
    ) -> Option<u8> {
        let exp_str = expected.data.as_str();
        let act_str = actual.data.as_str();
        if exp_str == "item" {
            return Some(4);
        }
        if !is_core_spec_type(actual)
            && matches!(exp_str, "sized" | "dispenser" | "receptacle")
        {
            return Some(3);
        }
        if !is_core_spec_type(actual) && matches!(exp_str, "association" | "associative") {
            return Some(2);
        }
        if is_core_spec_type(actual) || is_core_spec_type(expected) {
            return None;
        }

        if let (Some(a_ns), Some(e_ns)) = (actual.namespace, expected.namespace) {
            if a_ns != e_ns {
                return None;
            }
        }

        self.refresh_if_needed();
        let guard = self.cache.lock().unwrap();

        let pick_records = |w: &kcats::types::Word, mod_ns: &Namespace| -> Vec<&NodeTypeRecord> {
            let all: Vec<&NodeTypeRecord> = guard
                .by_name
                .get(w.data.as_str())
                .into_iter()
                .flatten()
                .filter_map(|&idx| guard.node_types.get(idx))
                .collect();
            if let Some(wn) = w.namespace {
                return all
                    .into_iter()
                    .filter(|nt| {
                        ns_matches_stream(wn.as_slice(), &nt.schema_stream_id)
                            || ns_matches_stream(wn.as_slice(), &nt.stream_id)
                    })
                    .collect();
            }
            if let Some(scope) = guard.module_scopes.get(mod_ns) {
                let scoped: Vec<&NodeTypeRecord> = all
                    .iter()
                    .copied()
                    .filter(|nt| {
                        scope.contains(&nt.schema_stream_id) || scope.contains(&nt.stream_id)
                    })
                    .collect();
                if !scoped.is_empty() {
                    return scoped;
                }
            }
            all
        };

        let actual_recs = pick_records(actual, actual_ns);
        let expected_recs = pick_records(expected, expected_ns);

        if actual_recs.is_empty() || expected_recs.is_empty() {
            return if act_str == exp_str
                && (expected.namespace.is_none() || actual.namespace == expected.namespace)
            {
                Some(0)
            } else {
                None
            };
        }

        for a_nt in &actual_recs {
            for e_nt in &expected_recs {
                if a_nt.id == e_nt.id
                    || (act_str == e_nt.name && a_nt.schema_stream_id == e_nt.schema_stream_id)
                    || e_nt.aliases.iter().any(|al| al == act_str)
                        && a_nt.schema_stream_id == e_nt.schema_stream_id
                {
                    return Some(0);
                }
            }
        }
        for a_nt in &actual_recs {
            if let Some(supers) = guard.supertypes_by_id.get(&a_nt.id) {
                if expected_recs.iter().any(|e_nt| supers.contains(&e_nt.id)) {
                    return Some(1);
                }
            }
        }
        None
    }
}

pub(crate) struct WeaveOverlayEnv {
    pub(crate) env: Environment,
    pub(crate) overlay_namespaces: Vec<Namespace>,
    pub(crate) peer_modules: HashMap<Namespace, String>,
    pub(crate) local_modules: HashMap<Namespace, String>,
    pub(crate) active_suggest_quotations: Vec<Item>,
    pub(crate) pre_overlay_dict: Dictionary,
    pub(crate) overlay_words_ptr: usize,
    pub(crate) overlay_modules_len: usize,
}

fn compile_trampolined_module(
    base_weave_dict: &Dictionary,
    registry: &Arc<SchemaModuleRegistry>,
    target_dict: &mut Dictionary,
    code_src: &str,
    scope_seeds: &HashSet<String>,
    protected_words: &HashSet<String>,
    is_peer: bool,
    scoped_input_pipe: Option<Handoff<Item>>,
) -> Result<Namespace, String> {
    let cache_key = scoped_input_pipe
        .is_none()
        .then(|| (code_src.to_string(), is_peer));
    let cached = cache_key.as_ref().and_then(|key| {
        registry
            .cache
            .lock()
            .unwrap()
            .compiled_trampolines
            .get(key)
            .cloned()
    });

    let (mod_ns, installed_entries) = if let Some(hit) = cached {
        hit
    } else {
        let mut d_peer = base_weave_dict.clone();
        d_peer.type_oracle = Some(registry.clone());
        if let Some(pipe) = scoped_input_pipe {
            let stub_src = "[[send [[spec [[[item payload]] 🔳]] \
                             [doc \"Sends top-of-stack payload wrapped as a WeaveInput envelope to this weave's local-input pipe.\"] \
                             [definition [🗑️]]]]]";
            let helper_ns = d_peer
                .register_module_with_axioms(stub_src, &[])
                .map_err(|e| format!("Failed registering scoped send helper: {e:?}"))?;
            let prefix_items = serialize::parse(
                "[[[type WeaveInput] [source \"module\"] [value 1️⃣]] 🎒 association]".to_string(),
            )
            .ok()
            .and_then(|mut l| l.pop_front())
            .and_then(|it| List::try_derive(it).ok())
            .ok_or_else(|| "Failed parsing scoped send helper body".to_string())?;
            let mut body_vec: Vec<Item> = prefix_items.iter().cloned().collect();
            body_vec.push(Item::Handoff(Box::new(pipe)));
            body_vec.push(Item::Word(fit!("🔀")));
            body_vec.push(Item::Word(fit!("📮")));
            body_vec.push(Item::Word(fit!("🗑️")));
            let helper_list = List::derive_iter(body_vec);
            let helper_chunk = kcats::compile::compile_with_dict(&helper_list, &d_peer);
            {
                let words_mut = d_peer.words.mutate();
                let helper_key = words_mut
                    .keys()
                    .find(|w| w.namespace == Some(helper_ns) && w.data.as_str() == "send")
                    .cloned()
                    .ok_or_else(|| {
                        "Scoped send helper entry missing after registration".to_string()
                    })?;
                let entry = words_mut.get_mut(&helper_key).ok_or_else(|| {
                    "Scoped send helper entry missing after registration".to_string()
                })?;
                entry.definition = Executable::Derived(Arc::new(helper_chunk));
            }
            d_peer.rebuild_lingo();
        }
        let mod_ns = d_peer
            .register_module_with_axioms(code_src, &[])
            .map_err(|e| format!("Failed compiling KcatsModule: {e:?}"))?;

        let inner_words: Vec<(kcats::types::Word, DictEntry)> = d_peer
            .words
            .iter()
            .filter(|(w, _)| w.namespace == Some(mod_ns))
            .map(|(w, e)| (w.clone(), e.clone()))
            .collect();

        let eval_word: kcats::types::Word = fit!("evaluate-bounded");
        let spawn_word: kcats::types::Word = fit!("spawn");
        let lookup_word: kcats::types::Word = fit!("🔍");
        let restore_word: kcats::types::Word = fit!("restore");
        let stack_list_item = Item::List(Box::new(List::derive_iter([Item::Word(fit!("stack"))])));

        let mut installed_entries: Vec<(kcats::types::Word, DictEntry)> = Vec::new();
        for (ns_word, inner_entry) in inner_words {
            let w_name = ns_word.data.as_str();
            if w_name.starts_with('_') {
                continue;
            }
            if is_peer && protected_words.contains(w_name) {
                continue;
            }
            let Ok(call_word) = kcats::types::Word::try_derive(w_name) else {
                continue;
            };
            let tramp_list: List = List::derive_iter([
                Item::Dictionary(Box::new(d_peer.clone())),
                Item::List(Box::new(List::derive_iter([Item::Word(call_word)]))),
                Item::Word(spawn_word.clone()),
                Item::Int(250_000),
                Item::Word(eval_word.clone()),
                stack_list_item.clone(),
                Item::Word(lookup_word.clone()),
                Item::Word(restore_word.clone()),
            ]);
            let chunk = kcats::compile::compile_with_dict(&tramp_list, target_dict);
            installed_entries.push((
                ns_word,
                DictEntry {
                    examples: inner_entry.examples,
                    spec: inner_entry.spec,
                    definition: Executable::Derived(Arc::new(chunk)),
                    namespace: mod_ns,
                    doc: inner_entry.doc,
                    names: inner_entry.names,
                },
            ));
        }

        if let Some(key) = cache_key {
            registry
                .cache
                .lock()
                .unwrap()
                .compiled_trampolines
                .insert(key, (mod_ns, installed_entries.clone()));
        }
        (mod_ns, installed_entries)
    };
    registry.register_module_scope(mod_ns, scope_seeds.clone());
    {
        let words_mut = target_dict.words.mutate();
        for (k, v) in installed_entries {
            words_mut.insert(k, v);
        }
    }
    target_dict.modules.retain(|m| *m != mod_ns);
    target_dict.modules.push(mod_ns);
    Ok(mod_ns)
}

pub(crate) fn build_weave_overlay_env(
    _db_path: &Path,
    guard: &SessionInner,
    weave_id: &str,
) -> WeaveOverlayEnv {
    let mut env = guard.env.clone();
    env.dictionary.type_oracle = Some(guard.schema_registry.clone());
    let pre_overlay_dict = env.dictionary.clone();
    let base_words_ptr = &*pre_overlay_dict.words as *const _ as usize;

    let local_roots: HashSet<String> = guard.personas_keys.keys().cloned().collect();
    let weave_opt = guard.weaves.get(weave_id);
    let is_workspace = weave_opt.is_none_or(|w| w.kind == WeaveKind::Workspace);

    let db_modules = guard
        .schema_registry
        .modules_for_weave(weave_opt, &local_roots);

    let ws_mod_sig: Vec<(String, String)> = if is_workspace {
        let sig: Vec<(String, String)> = db_modules
            .iter()
            .map(|(m, _, _)| (m.id.clone(), m.code_src.clone()))
            .collect();
        let cached_ws = guard
            .schema_registry
            .cache
            .lock()
            .unwrap()
            .workspace_overlay
            .clone();
        if let Some(hit) = cached_ws {
            if hit.base_words_ptr == base_words_ptr
                && hit.base_modules == pre_overlay_dict.modules
                && hit.module_sig == sig
            {
                env.dictionary = hit.dict;
                let overlay_words_ptr = &*env.dictionary.words as *const _ as usize;
                let overlay_modules_len = env.dictionary.modules.len();
                return WeaveOverlayEnv {
                    env,
                    overlay_namespaces: hit.overlay_namespaces,
                    peer_modules: hit.peer_modules,
                    local_modules: hit.local_modules,
                    active_suggest_quotations: hit.active_suggest_quotations,
                    pre_overlay_dict,
                    overlay_words_ptr,
                    overlay_modules_len,
                };
            }
        }
        sig
    } else {
        Vec::new()
    };

    let mut overlay_namespaces: Vec<Namespace> = Vec::new();
    let mut peer_modules: HashMap<Namespace, String> = HashMap::new();
    let mut local_modules: HashMap<Namespace, String> = HashMap::new();
    let mut active_suggest_quotations: Vec<Item> = Vec::new();

    if let Some(ref ns_bytes) = guard.subverse_module_ns {
        local_modules.insert(intern_ns(ns_bytes), "Subverse".to_string());
    }
    if let Some(ref ns_bytes) = guard.subverse_repl_ns {
        local_modules.insert(intern_ns(ns_bytes), "Subverse".to_string());
    }
    for extra_ns in &guard.extra_module_ns {
        local_modules.insert(*extra_ns, "Subverse".to_string());
    }

    let mut protected_words: HashSet<String> = env
        .dictionary
        .lingo
        .keys()
        .map(|w| w.data.to_string())
        .collect();
    protected_words.insert("send".to_string());
    protected_words.insert("focus".to_string());
    protected_words.insert("unfocus".to_string());
    protected_words.insert("scope".to_string());
    protected_words.insert("scope-mode".to_string());

    for (mod_rec, is_peer, scope_seeds) in db_modules {
        if let Ok(mod_ns) = compile_trampolined_module(
            &guard.weave_dict,
            &guard.schema_registry,
            &mut env.dictionary,
            &mod_rec.code_src,
            &scope_seeds,
            &protected_words,
            is_peer,
            None,
        ) {
            overlay_namespaces.push(mod_ns);
            if is_peer {
                peer_modules.insert(mod_ns, mod_rec.name.clone());
            } else {
                let label = if mod_rec.stream_kind == "schema" {
                    "Subverse".to_string()
                } else {
                    mod_rec.name.clone()
                };
                local_modules.insert(mod_ns, label);
            }
            if let Some(sq) = mod_rec.suggest_quot {
                active_suggest_quotations.push(sq);
            }
        }
    }

    let wid_lit =
        serde_json::to_string(weave_id).unwrap_or_else(|_| format!("\"{weave_id}\""));
    if is_workspace {
        let ws_here_src = format!(
            "[[here [[spec [🔳 [association]]] \
               [doc \"Returns Personal Workspace's self-describing control-point capability tree.\"] \
               [definition [node [weaves control] 🔍 {wid_lit} ask 📤 •🗑️]]]]]"
        );
        let cached_ws_here = guard
            .schema_registry
            .cache
            .lock()
            .unwrap()
            .compiled_overlays
            .get(&ws_here_src)
            .cloned();
        let compiled_ws_here = if let Some(hit) = cached_ws_here {
            Some(hit)
        } else {
            let mut tmp_dict = env.dictionary.clone();
            if let Ok(overlay_ns) = tmp_dict.register_module_with_axioms(&ws_here_src, &[]) {
                let entries: Vec<(kcats::types::Word, DictEntry)> = tmp_dict
                    .words
                    .iter()
                    .filter(|(w, _)| w.namespace == Some(overlay_ns))
                    .map(|(w, e)| (w.clone(), e.clone()))
                    .collect();
                guard
                    .schema_registry
                    .cache
                    .lock()
                    .unwrap()
                    .compiled_overlays
                    .insert(ws_here_src, (overlay_ns, entries.clone()));
                Some((overlay_ns, entries))
            } else {
                None
            }
        };
        if let Some((overlay_ns, entries)) = compiled_ws_here {
            {
                let words_mut = env.dictionary.words.mutate();
                for (k, v) in entries {
                    words_mut.insert(k, v);
                }
            }
            env.dictionary.modules.retain(|m| *m != overlay_ns);
            env.dictionary.modules.push(overlay_ns);
            overlay_namespaces.push(overlay_ns);
            local_modules.insert(overlay_ns, "Subverse".to_string());
        }
    }

    if let Some(w) = weave_opt.filter(|w| w.kind != WeaveKind::Workspace) {
        if let Some(ref inline_item) = w.inline_module {
            if let Some(mod_rec) = parse_kcats_module_item(
                inline_item,
                Some(&format!("inline_{weave_id}")),
                Some(&w.summary.title),
                weave_id,
                "custom",
                "",
            ) {
                let mut scope_seeds: HashSet<String> = w.declared_schemas.iter().cloned().collect();
                scope_seeds.extend(mod_rec.declared_schemas.iter().cloned());
                let is_peer = true;
                let scoped_input_pipe = (w.kind == WeaveKind::Custom
                    && w.wrap_local_input
                    && w.summary.has_local_input
                    && is_weave_writable_by(w, &guard.active_root_address))
                .then(|| w.local_input_pipe.clone())
                .flatten();
                if let Ok(mod_ns) = compile_trampolined_module(
                    &guard.weave_dict,
                    &guard.schema_registry,
                    &mut env.dictionary,
                    &mod_rec.code_src,
                    &scope_seeds,
                    &protected_words,
                    is_peer,
                    scoped_input_pipe,
                ) {
                    overlay_namespaces.push(mod_ns);
                    peer_modules.insert(mod_ns, mod_rec.name);
                    if let Some(sq) = mod_rec.suggest_quot {
                        active_suggest_quotations.push(sq);
                    }
                }
            }
        }

        let wid_lit =
            serde_json::to_string(weave_id).unwrap_or_else(|_| format!("\"{weave_id}\""));
        let title_safe = w.summary.title.replace('"', "'");
        let writable_send = if w.summary.has_local_input && is_weave_writable_by(w, &guard.active_root_address) {
            format!(
                " [send [[spec [[[item payload]] 🔳]] \
                   [doc \"Sends top-of-stack payload into the '{title_safe}' weave.\"] \
                   [definition [{wid_lit} [[weave_id 1️⃣] [payload 2️⃣]] 🎒 association \
                                node [weaves send] 🔍 🔀 ask 📤 •🗑️ \
                                [✅ =] 🛡️ [🗑️ 🗑️] [[message] 🔍 error fail] ⚖️ ▶️]]]]"
            )
        } else {
            String::new()
        };
        let writable_output_stream = if (!w.output_caps.is_empty() || w.role_output.is_some())
            && is_weave_writable_by(w, &guard.active_root_address)
        {
            format!(
                " [output-stream [[spec [🔳 [pipe]]] \
                   [doc \"Pushes '{title_safe}' persisted output stream onto ToS, ready to drag into another conversation.\"] \
                   [definition [node [weaves output] 🔍 {wid_lit} ask 📤 •🗑️ \
                                [pipe?] 🛡️ [🗑️] [[message] 🔍 error fail] ⚖️ ▶️]]]]"
            )
        } else {
            String::new()
        };
        let writable_here = format!(
            " [here [[spec [🔳 [association]]] \
               [doc \"Returns '{title_safe}' weave's self-describing control-point capability tree (inputs, outputs, scope, items, notify, lifecycle).\"] \
               [definition [node [weaves control] 🔍 {wid_lit} ask 📤 •🗑️]]]]"
        );
        let overlay_src = format!(
            "[[focus [[spec [[[[association string boolean] target]] [WeaveScope]]] \
               [doc \"Zooms '{title_safe}' into a part_of scope item or ID (pass 🔳 for weave root).\"] \
               [definition [[[weave {wid_lit}] [focus 1️⃣]] 🎒 association node [weaves focus] 🔍 🔀 ask 📤 •🗑️]]]] \
              [unfocus [[spec [🔳 [WeaveScope]]] \
               [doc \"Pops one part_of scope level up in '{title_safe}'.\"] \
               [definition [[[weave {wid_lit}] [pop ✅]] association node [weaves focus] 🔍 🔀 ask 📤 •🗑️]]]] \
              [scope [[spec [🔳 [WeaveScope]]] \
               [doc \"Returns the active part_of WeaveScope of '{title_safe}'.\"] \
               [definition [node [weaves scope] 🔍 {wid_lit} ask 📤 •🗑️]]]] \
              [scope-mode [[spec [[[string mode]] [WeaveScope]]] \
               [doc \"Sets '{title_safe}' active scope view mode (\\\"list\\\", \\\"grid\\\", or \\\"table\\\").\"] \
               [definition [[[weave {wid_lit}] [mode 1️⃣]] 🎒 association node [weaves focus] 🔍 🔀 ask 📤 •🗑️]]]]{writable_here}{writable_send}{writable_output_stream}]"
        );
        let cached_overlay = guard
            .schema_registry
            .cache
            .lock()
            .unwrap()
            .compiled_overlays
            .get(&overlay_src)
            .cloned();
        let compiled_overlay = if let Some(hit) = cached_overlay {
            Some(hit)
        } else {
            let mut tmp_dict = env.dictionary.clone();
            if let Ok(overlay_ns) = tmp_dict.register_module_with_axioms(&overlay_src, &[]) {
                let entries: Vec<(kcats::types::Word, DictEntry)> = tmp_dict
                    .words
                    .iter()
                    .filter(|(w, _)| w.namespace == Some(overlay_ns))
                    .map(|(w, e)| (w.clone(), e.clone()))
                    .collect();
                guard
                    .schema_registry
                    .cache
                    .lock()
                    .unwrap()
                    .compiled_overlays
                    .insert(overlay_src, (overlay_ns, entries.clone()));
                Some((overlay_ns, entries))
            } else {
                None
            }
        };
        if let Some((overlay_ns, entries)) = compiled_overlay {
            {
                let words_mut = env.dictionary.words.mutate();
                for (k, v) in entries {
                    words_mut.insert(k, v);
                }
            }
            env.dictionary.modules.retain(|m| *m != overlay_ns);
            env.dictionary.modules.push(overlay_ns);
            overlay_namespaces.push(overlay_ns);
            local_modules.insert(overlay_ns, "Subverse".to_string());
        }
    }

    if !overlay_namespaces.is_empty() {
        env.dictionary.rebuild_lingo();
    }

    if is_workspace {
        guard
            .schema_registry
            .cache
            .lock()
            .unwrap()
            .workspace_overlay = Some(CachedWorkspaceOverlay {
            base_words_ptr,
            base_modules: pre_overlay_dict.modules.clone(),
            module_sig: ws_mod_sig,
            dict: env.dictionary.clone(),
            overlay_namespaces: overlay_namespaces.clone(),
            peer_modules: peer_modules.clone(),
            local_modules: local_modules.clone(),
            active_suggest_quotations: active_suggest_quotations.clone(),
        });
    }

    let overlay_words_ptr = &*env.dictionary.words as *const _ as usize;
    let overlay_modules_len = env.dictionary.modules.len();

    WeaveOverlayEnv {
        env,
        overlay_namespaces,
        peer_modules,
        local_modules,
        active_suggest_quotations,
        pre_overlay_dict,
        overlay_words_ptr,
        overlay_modules_len,
    }
}

pub(crate) fn strip_weave_overlay(
    env: &mut Environment,
    overlay_namespaces: &[Namespace],
    pre_overlay_dict: Dictionary,
    overlay_words_ptr: usize,
    overlay_modules_len: usize,
) {
    if overlay_namespaces.is_empty() {
        return;
    }
    let cur_words_ptr = &*env.dictionary.words as *const _ as usize;
    if cur_words_ptr == overlay_words_ptr && env.dictionary.modules.len() == overlay_modules_len {
        env.dictionary = pre_overlay_dict;
        return;
    }
    env.dictionary
        .modules
        .retain(|m| !overlay_namespaces.contains(m));
    {
        let words_mut = env.dictionary.words.mutate();
        words_mut.retain(|w, _| {
            !w.namespace
                .is_some_and(|ns| overlay_namespaces.contains(&ns))
        });
    }
    env.dictionary.rebuild_lingo();
}

fn intern_ns(bytes: &[u8]) -> Namespace {
    kcats::types::container::dictionary::bytes_to_ns(bytes.to_vec())
}

fn slot_descriptor_item(slot: &word_help::ProjectedSlot) -> Item {
    let mut kcats_ty = slot.type_label();
    let mut schema_ty: Option<String> = None;
    let mut first_ty: Option<String> = None;
    let mut count_val: i64 = 0;
    let mut keys_list: Option<List> = None;

    match slot {
        word_help::ProjectedSlot::Concrete(item) => {
            match item {
                Item::Assoc(a) => {
                    kcats_ty = "association".to_string();
                    count_val = a.len() as i64;
                    if let Some(entries) = extract_assoc_entries(item) {
                        schema_ty = entries.get("type").and_then(item_as_str);
                        let ks: Vec<Item> =
                            entries.keys().take(16).map(|k| k.clone().fit()).collect();
                        if !ks.is_empty() {
                            keys_list = Some(List::derive_iter(ks));
                        }
                    }
                }
                Item::List(l) => {
                    if let Some(entries) = extract_assoc_entries(item) {
                        kcats_ty = "association".to_string();
                        count_val = entries.len() as i64;
                        schema_ty = entries.get("type").and_then(item_as_str);
                        let ks: Vec<Item> =
                            entries.keys().take(16).map(|k| k.clone().fit()).collect();
                        if !ks.is_empty() {
                            keys_list = Some(List::derive_iter(ks));
                        }
                    } else {
                        count_val = l.len() as i64;
                        if let Some(head) = l.front() {
                            // O(1) first-element peek: never scan full lists inside scorer
                            first_ty = extract_assoc_entries(head)
                                .and_then(|e| e.get("type").and_then(item_as_str))
                                .or_else(|| {
                                    Some(word_help::ProjectedSlot::Concrete(head.clone()).type_label())
                                });
                        }
                    }
                }
                Item::Set(s) => {
                    count_val = s.len() as i64;
                    if let Some(head) = s.iter().next() {
                        first_ty = Some(match head {
                            assoc::KeyItem::Int(_) => "integer".to_string(),
                            assoc::KeyItem::Char(_) => "character".to_string(),
                            assoc::KeyItem::Word(_) => "word".to_string(),
                            assoc::KeyItem::Bytes(_) => "bytes".to_string(),
                            assoc::KeyItem::String(_) => "string".to_string(),
                            assoc::KeyItem::List(_) => "list".to_string(),
                        });
                    }
                }
                Item::String(s) => count_val = s.chars().count() as i64,
                Item::Bytes(b) => count_val = b.len() as i64,
                Item::Dictionary(d) => count_val = d.lingo.len() as i64,
                _ => {}
            }
        }
        word_help::ProjectedSlot::Abstract { type_name, .. } => {
            if let Ok(w) = kcats::types::Word::try_derive(type_name.as_str()) {
                if !is_core_spec_type(&w) {
                    schema_ty = Some(type_name.clone());
                    kcats_ty = "association".to_string();
                }
            }
        }
    }

    assoc::Association::derive_iter([
        (fit!("kcats_type"), kcats_ty.fit()),
        (
            fit!("schema_type"),
            schema_ty.map(|s| s.fit()).unwrap_or(Item::Nothing),
        ),
        (
            fit!("first_type"),
            first_ty.map(|s| s.fit()).unwrap_or(Item::Nothing),
        ),
        (fit!("count"), Item::Int(count_val)),
        (
            fit!("keys"),
            keys_list.map(|l| l.fit()).unwrap_or(Item::Nothing),
        ),
    ])
    .fit()
}

pub(crate) fn eval_suggest_boosts(
    registry: &Arc<SchemaModuleRegistry>,
    quotations: &[Item],
    proj_stack: &[word_help::ProjectedSlot],
    mru_words: &[String],
    weave_id: &str,
) -> HashMap<String, i32> {
    if quotations.is_empty() {
        return HashMap::new();
    }

    let slot_descs: List = proj_stack.iter().take(8).map(slot_descriptor_item).collect();
    let last_word_item = mru_words
        .first()
        .map(|s| s.clone().fit())
        .unwrap_or(Item::Nothing);
    let ctx_assoc: Item = assoc::Association::derive_iter([
        (fit!("stack"), slot_descs.fit()),
        (fit!("last_word"), last_word_item),
        (fit!("weave_id"), weave_id.to_string().fit()),
    ])
    .fit();

    let func_dict = registry.functional_dictionary();
    let exec_prog = kcats::compile::compile_with_dict(
        &List::derive_iter([Item::Word(fit!("▶️"))]),
        &func_dict,
    );
    let exec_prog = Arc::new(exec_prog);

    let mut boosts: HashMap<String, i32> = HashMap::new();
    for quot in quotations {
        let mut scorer_env = Environment {
            stack: Default::default(),
            program: Default::default(),
            dictionary: func_dict.clone(),
        };
        scorer_env.stack.push_front(ctx_assoc.clone());
        scorer_env.stack.push_front(quot.clone());
        scorer_env
            .program
            .push_frame(kcats::types::container::program::Frame {
                chunk: exec_prog.clone(),
                ip: 0,
                loop_counters: vec![],
                restore_items: vec![],
                restore_stack: None,
            });

        let Ok(done_env) = block_on_tokio(axiom::eval_with_limit(scorer_env, 5_000)) else {
            continue;
        };
        if matches!(done_env.stack.front(), Some(Item::Error(_))) {
            continue;
        }
        let Some(Item::List(pairs)) = done_env.stack.front() else {
            continue;
        };
        for pair_item in pairs.iter() {
            let Item::List(pair) = pair_item else {
                continue;
            };
            if pair.len() < 2 {
                continue;
            }
            let word_name = match pair.front() {
                Some(Item::Word(w)) => w.data.to_string(),
                Some(Item::String(s)) => (**s).clone(),
                _ => continue,
            };
            let Some(Item::Int(raw_delta)) = pair.get(1) else {
                continue;
            };
            let clamped = (*raw_delta).clamp(-50, 120) as i32;
            let entry = boosts.entry(word_name).or_insert(0);
            *entry = (*entry + clamped).clamp(-50, 120);
        }
    }

    boosts
}
