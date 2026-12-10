#[allow(unused_imports)]
use crate::*;


pub(crate) fn install_subverse_module(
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
    for slot in &keys.base_known_device_slots {
        push_own(keys.derive_vault_read_cap_for_slot(slot).stream_id);
        for r in DEFAULT_ROLES {
            if !is_global_vault_role(r) {
                continue;
            }
            push_own(keys.derive_role_read_cap_for_slot(r, slot).stream_id);
        }
    }
    for slot in &keys.known_device_slots {
        for r in DEFAULT_ROLES {
            if is_global_vault_role(r) || r == "contacts" {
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

pub(crate) const NOTIFY_REVOKED_WORDS: &[&str] = &[
    "add-battery",
    "aead-open",
    "aead-seal",
    "animate",
    "archive-weave",
    "attend",
    "batteries",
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
    "delete-weave",
    "dht-get",
    "dht-put",
    "enable-battery",
    "ensure-stream",
    "file-in",
    "file-out",
    "follow",
    "graph-edge",
    "graph-frontier",
    "graph-node",
    "graph-stream",
    "graph-tombstone",
    "graph-view-apply",
    "graph-view-ensure",
    "graph-view-step",
    "graph-watch",
    "halt",
    "handoff",
    "hide-weave",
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
    "pause-weave",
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
    "remove-weave",
    "reset-notify",
    "respond-to",
    "responses",
    "resume-weave",
    "root-assign",
    "root-create",
    "root-revoke",
    "root-revoke-self",
    "send-to",
    "sender",
    "serversocket",
    "show-weave",
    "socket",
    "standard",
    "start-weave",
    "starter-weaves",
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
    "task-for",
    "timer",
    "unhide-weave",
    "vault",
    "view-stream",
    "weave-items",
    "weave-job",
    "weave-pipe",
    "weave-task",
    "weaves",
    "my-identities",
    "personas",
    "new-identity",
    "new-persona",
    "set-profile",
    "update-profile",
    "edit-profile",
    "new-anon",
    "act-as",
    "unmask-as",
    "prove-identity",
];

pub(crate) const WEAVE_REVOKED_WORDS: &[&str] = &[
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
    "graph-view-apply",
    "graph-view-ensure",
    "graph-view-step",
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
    "weave-task",
    "task-for",
    "weave-job",
    "weaves",
    "pause-weave",
    "resume-weave",
    "start-weave",
    "hide-weave",
    "show-weave",
    "unhide-weave",
    "delete-weave",
    "archive-weave",
    "remove-weave",
    "batteries",
    "starter-weaves",
    "enable-battery",
    "add-battery",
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
    "my-identities",
    "personas",
    "new-identity",
    "new-persona",
    "set-profile",
    "update-profile",
    "edit-profile",
    "new-anon",
    "act-as",
    "unmask-as",
    "prove-identity",
];

/// Builds the read-only DB sandbox dictionary for notification predicates:
/// strips mutating/I/O/network/concurrency/sentinel words while retaining read-only
/// `graph-query`, `cypher`, `graph-fts`, `graph-activate`, `identity-status`, `timestamps`,
/// `trusted`, `photos`, `images`, `contacts`, `identity`, `weaves-db`, `schemas`, `schema`, and registers `notify.kcats`.
pub(crate) fn build_notify_dictionary(base_env: &Environment, extra_module_ns: &[Namespace]) -> Dictionary {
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
pub(crate) fn build_weave_dictionary(base_env: &Environment, extra_module_ns: &[Namespace]) -> Dictionary {
    let mut dict = base_env.dictionary.clone();
    strip_words_from_dict(&mut dict, WEAVE_REVOKED_WORDS, extra_module_ns);
    dict
}

#[derive(Default, Serialize, Deserialize)]
pub(crate) struct NotifyPrefsV1 {
    #[serde(default)]
    pub(crate) category_defaults: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) weave_policies: BTreeMap<String, String>,
}

pub(crate) fn category_key(cat: WeaveCategory) -> &'static str {
    match cat {
        WeaveCategory::Workspace => "workspace",
        WeaveCategory::Dm => "dm",
        WeaveCategory::Group => "group",
        WeaveCategory::Merchant => "merchant",
        WeaveCategory::Agent => "agent",
        WeaveCategory::Custom => "custom",
    }
}

pub(crate) fn parse_category_key(raw: &str) -> Option<WeaveCategory> {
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

pub(crate) fn default_predicate_for_category(cat: WeaveCategory) -> &'static str {
    match cat {
        WeaveCategory::Workspace | WeaveCategory::Custom => "[silent]",
        WeaveCategory::Dm
        | WeaveCategory::Group
        | WeaveCategory::Merchant
        | WeaveCategory::Agent => "[all]",
    }
}

pub(crate) fn default_category_defaults_map() -> HashMap<WeaveCategory, String> {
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

pub(crate) fn is_predicate_trivially_silent(pred: &str) -> bool {
    matches!(pred.trim(), "[silent]" | "[🔳]" | "[[]]")
}

pub(crate) fn item_to_predicate_source(item: &Item) -> String {
    match item {
        Item::Nothing => "[]".to_string(),
        Item::List(l) if l.is_empty() => "[]".to_string(),
        Item::Program(p) if List::derive((**p).clone()).is_empty() => "[]".to_string(),
        other => other.emit(),
    }
}

pub(crate) fn parse_notify_predicate_quotation(raw: &str) -> Result<(String, Item), String> {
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

pub(crate) fn effective_notify_predicate_for_weave(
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

pub(crate) fn build_weave_summary(
    w: &WeaveInstance,
    category_defaults: &HashMap<WeaveCategory, String>,
) -> WeaveSummary {
    let mut s = w.summary.clone();
    s.peer_root_address = w.peer_root.clone();
    if w.kind == WeaveKind::Peer {
        if s.provenance.starts_with("E2EE P2P Peer · ") {
            s.provenance = "E2EE P2P Peer".to_string();
        } else if s.provenance == "Introduced in person (QR)" {
            s.provenance = "Self-introduced".to_string();
        }
    }
    let eff = effective_notify_predicate_for_weave(w, category_defaults);
    s.category = w.category;
    s.notify_inherited =
        w.category != WeaveCategory::Workspace && w.explicit_notify_policy.is_none();
    s.is_muted = w.category == WeaveCategory::Workspace || is_predicate_trivially_silent(&eff);
    s.notify_predicate = eff;
    s.last_notify_error = w.last_notify_error.clone();
    s.is_paused = w.is_paused;
    s.is_hidden = w.is_hidden;
    s.is_deletable = w.kind != WeaveKind::Workspace;
    s.battery_id = w.battery_id.clone();
    s.is_running = if w.is_paused || w.kind == WeaveKind::Workspace {
        false
    } else if let Some(Item::Task(ref t)) = w.task_handle {
        t.status_str() == "running"
    } else {
        w.kind != WeaveKind::Custom
    };
    if w.items.is_empty() && !s.is_running && w.kind != WeaveKind::Workspace {
        s.preview = if w.is_paused {
            "Paused".to_string()
        } else {
            "Stopped".to_string()
        };
    }
    s
}

pub(crate) fn sync_weave_notify_summary(
    w: &mut WeaveInstance,
    category_defaults: &HashMap<WeaveCategory, String>,
) {
    w.summary = build_weave_summary(w, category_defaults);
}

pub(crate) fn load_notify_prefs(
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

pub(crate) fn serialize_notify_prefs_bytes(guard: &SessionInner) -> Option<Vec<u8>> {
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

pub(crate) fn extract_numeric_field(row: &BTreeMap<String, Item>, key: &str) -> Option<i64> {
    match row.get(key) {
        Some(Item::Int(n)) => Some(*n),
        Some(Item::Float(f)) => Some(f.round() as i64),
        _ => None,
    }
}

/// Resolves a numeric trust score for an incoming item's sender from local `GraphStore`.
/// Must be called inside `kcats_db::with_scoped_db_path(...)`.
pub(crate) fn resolve_sender_trust_scoped_db(author_id: &str, author_name: &str) -> i64 {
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

pub(crate) fn build_mentions_list(identity: &PublicIdentity) -> Item {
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
pub(crate) fn eval_notify_predicate_sync(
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

pub(crate) fn message_body_for_notification(
    db_path: &Path,
    item: &Item,
    author_names: Option<&HashMap<String, String>>,
    intro_statuses: Option<&HashMap<String, String>>,
) -> String {
    if let Some(entries) = extract_assoc_entries(item) {
        let is_msg = entries
            .get("type")
            .and_then(item_as_str)
            .map(|t| t.eq_ignore_ascii_case("message") || t.eq_ignore_ascii_case("chatmessage"))
            .unwrap_or(false);
        if is_msg {
            if let Some(content) = entries.get("content") {
                if let Some(ce) = extract_assoc_entries(content) {
                    let is_intro = ce
                        .get("type")
                        .and_then(item_as_str)
                        .is_some_and(|t| {
                            t.eq_ignore_ascii_case("introductioninvite")
                                || t.eq_ignore_ascii_case("introinvite")
                        });
                    if is_intro {
                        let invite_id = ce
                            .get("invite_id")
                            .or_else(|| ce.get("id"))
                            .and_then(item_as_str)
                            .unwrap_or_default();
                        let introducer_addr = ce
                            .get("introducer_address")
                            .and_then(item_as_str)
                            .unwrap_or_default();
                        let introducer_name = author_names
                            .and_then(|m| m.get(&introducer_addr))
                            .filter(|s| !s.trim().is_empty())
                            .cloned()
                            .or_else(|| {
                                ce.get("introducer_name")
                                    .and_then(item_as_str)
                                    .filter(|s| !s.trim().is_empty())
                            })
                            .unwrap_or_else(|| "Contact".to_string());
                        let subject = ce
                            .get("subject_display_name")
                            .and_then(item_as_str)
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| "a contact".to_string());
                        let note = ce
                            .get("note")
                            .and_then(item_as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                        let status = intro_statuses
                            .and_then(|m| m.get(&invite_id))
                            .map(String::as_str)
                            .unwrap_or("pending");
                        return match (status, note) {
                            ("auto_accepted", Some(n)) => {
                                format!("⚡ Auto-added {subject} via {introducer_name}: \"{n}\"")
                            }
                            ("auto_accepted", None) => {
                                format!("⚡ Auto-added {subject} via {introducer_name}")
                            }
                            ("already_contact", _) => {
                                format!(
                                    "🔗 {introducer_name} introduced you to {subject} (already a contact)"
                                )
                            }
                            (_, Some(n)) => {
                                format!("🔗 {introducer_name} wants to introduce you to {subject}: \"{n}\"")
                            }
                            (_, None) => {
                                format!("🔗 {introducer_name} wants to introduce you to {subject}")
                            }
                        };
                    }
                }
                return preview_summary_for_item(db_path, content);
            }
        }
    }
    preview_summary_for_item(db_path, item)
}

pub(crate) fn maybe_evaluate_and_emit_notification(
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
