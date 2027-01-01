#[allow(unused_imports)]
use crate::*;


pub(crate) const WEAVE_INTRO_NOTE_ID: &str = "__weave_intro_note__";

pub(crate) fn make_weave_intro_note_record(note_markdown: &str) -> WeaveRecord {
    let item = assoc::Association::derive_iter([
        (fit!("type"), fit!("Message")),
        (fit!("id"), WEAVE_INTRO_NOTE_ID.to_string().fit()),
        (fit!("replace_key"), WEAVE_INTRO_NOTE_ID.to_string().fit()),
        (fit!("replace"), true.fit()),
        (fit!("notify"), Item::Nothing),
        (fit!("format"), fit!("markdown")),
        (fit!("content"), note_markdown.to_string().fit()),
    ])
    .fit();
    WeaveRecord {
        id: WEAVE_INTRO_NOTE_ID.to_string(),
        sent_at: 0,
        item,
    }
}

/// Ensures `WEAVE_INTRO_NOTE_ID` is present iff `w` has an `intro_note` and zero real items,
/// automatically removing the explanation note once the first real item arrives.
pub(crate) fn sync_weave_intro_note(w: &mut WeaveInstance) {
    let has_real_items = w.items.iter().any(|r| r.id != WEAVE_INTRO_NOTE_ID);
    if has_real_items || w.intro_note.is_none() {
        w.items.retain(|r| r.id != WEAVE_INTRO_NOTE_ID);
        return;
    }
    if let Some(ref md) = w.intro_note {
        if let Some(existing) = w.items.iter_mut().find(|r| r.id == WEAVE_INTRO_NOTE_ID) {
            *existing = make_weave_intro_note_record(md);
        } else {
            w.items.push(make_weave_intro_note_record(md));
        }
    }
}

pub(crate) fn ensure_workspace_weave(guard: &mut SessionInner) {
    if guard.weaves.contains_key("workspace") {
        return;
    }
    let base_ts = now_epoch_ms();
    let mut workspace = WeaveInstance {
        summary: WeaveSummary {
            weave_id: "workspace".to_string(),
            title: "Personal Workspace".to_string(),
            avatar_glyph: "🗂️".to_string(),
            peer_root_address: None,
            has_local_input: false,
            is_anonymous: false,
            provenance: "Private kcats REPL over local subverse.db (schemas loaded)".to_string(),
            preview: "Try: node, schemas graph-query, photos trusted graph-query, identity graph-query, peers".to_string(),
            source_count: 1,
            output_count: 0,
            is_running: true,
            is_paused: false,
            is_hidden: false,
            is_deletable: false,
            battery_id: None,
            category: WeaveCategory::Workspace,
            notify_predicate: "[silent]".to_string(),
            notify_inherited: false,
            is_muted: true,
            last_notify_error: None,
        },
        kind: WeaveKind::Workspace,
        category: WeaveCategory::Workspace,
        owner_root: None,
        linked_local_roots: Vec::new(),
        is_paused: false,
        is_hidden: false,
        battery_id: None,
        explicit_notify_policy: Some("[silent]".to_string()),
        last_notify_error: None,
        room_id: None,
        peer_root: None,
        publisher_root: None,
        peer_dh_pub: None,
        peer_author_pk: None,
        dm_out_secret: None,
        dm_in_secret: None,
        intro_rv_token: None,
        input_caps: Vec::new(),
        output_caps: Vec::new(),
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: None,
        program_source: None,
        inline_module: None,
        declared_schemas: Vec::new(),
        intro_note: None,
        items: vec![WeaveRecord {
            id: "w_0".to_string(),
            sent_at: base_ts - 200_000,
            item: "REPL over subverse.db (schemas loaded). Try `node`, `schemas graph-query`, `photos trusted graph-query`, `contacts trusted graph-query`, `identity graph-query`, `peers`, or introduce contacts via QR!"
                .to_string()
                .fit(),
        }],
        local_input_pipe: None,
        local_input_rx: None,
        wrap_local_input: false,
        role_output: None,
        task_handle: None,
        citation_prefix: None,
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: Default::default(),
    };
    sync_weave_notify_summary(&mut workspace, &guard.category_defaults);
    guard.weaves.insert("workspace".to_string(), workspace);
    guard.weave_order.insert(0, "workspace".to_string());
}


pub(crate) fn build_stream_nodes_constraints(stream_id: &str, from_seq: u64) -> Result<Item, String> {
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

pub(crate) fn watch_stream_nodes_at(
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

pub(crate) async fn follow_and_watch_stream_nodes(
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

pub(crate) fn derive_public_keyed_stream_cap(
    owner_root: &str,
    stream_key: &str,
) -> Result<StreamReadCap, String> {
    let root_bytes = decode_digest_32(owner_root.trim())
        .map_err(|e| format!("invalid publisher root '{owner_root}': {e}"))?;
    let secret = hkdf_derive_32(
        &root_bytes,
        b"subverse-keyed-stream-v1",
        stream_key.trim().as_bytes(),
    );
    let (stream_id, key) = derive_stream_capability(&secret);
    Ok(StreamReadCap {
        stream_id,
        pubkey: root_bytes.to_vec(),
        script_hash: Some(root_bytes),
        root_id: Some(root_bytes),
        key: Some(key),
        secret: Some(secret),
    })
}

pub(crate) fn wrap_weave_input_envelope(source: &str, payload: Item) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("WeaveInput")),
        (fit!("source"), source.to_string().fit()),
        (fit!("value"), payload),
    ])
    .fit()
}

pub(crate) fn resolve_anchor_keys(guard: &SessionInner, fallback: &NodeKeys) -> Option<NodeKeys> {
    let ak = guard
        .personas_order
        .first()
        .and_then(|r| guard.personas_keys.get(r))
        .unwrap_or(fallback);
    ak.provisioned.then(|| ak.clone())
}

fn effective_battery_publisher_root(tpl: &BatteryTemplate) -> Option<String> {
    if tpl.battery_id == "kcats_tutorial" {
        if let Ok(env_root) = std::env::var("SUBVERSE_TUTORIAL_PUBLISHER_ROOT") {
            let trimmed = env_root.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    tpl.publisher_root
        .clone()
        .or_else(|| (tpl.battery_id == "kcats_tutorial").then(|| DEFAULT_TUTORIAL_PUBLISHER_ROOT.to_string()))
}

pub(crate) fn ensure_role_output_registered_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    role_opt: Option<&str>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) {
    let Some(role) = role_opt.map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    let Some(ak) = resolve_anchor_keys(guard, keys) else {
        return;
    };
    let already_cap = guard
        .persona_role_caps
        .get(&ak.root_address)
        .and_then(|m| m.get(role))
        .cloned();
    let cap = already_cap.unwrap_or_else(|| {
        let c = ak.derive_role_cap(role);
        guard
            .persona_role_caps
            .entry(ak.root_address.clone())
            .or_default()
            .insert(role.to_string(), c.clone());
        if ak.root_address == keys.root_address {
            guard.role_caps.insert(role.to_string(), c.clone());
        }
        c
    });
    if guard.recorded_vault_roles.insert(role.to_string()) {
        pending_writes.push((ak.vault_cap.clone(), vec![build_vault_stream_item(role, &cap)]));
    }
}

pub(crate) fn weave_has_persisted_reply_output(w: &WeaveInstance) -> bool {
    match w.kind {
        WeaveKind::Peer | WeaveKind::Group => w.summary.has_local_input,
        WeaveKind::Custom => w.role_output.is_some() || !w.output_caps.is_empty(),
        WeaveKind::Workspace => false,
    }
}

pub(crate) fn resolve_weave_persisted_output_cap_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    wid: &str,
    pending_vault_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> Option<StreamWriteCap> {
    let (first_out, role_opt) = {
        let w = guard.weaves.get(wid)?;
        (w.output_caps.first().cloned(), w.role_output.clone())
    };
    if let Some(cap) = first_out {
        return Some(cap);
    }
    let role = role_opt.filter(|s| !s.trim().is_empty())?;
    ensure_role_output_registered_locked(keys, guard, Some(&role), pending_vault_writes);
    let ak = resolve_anchor_keys(guard, keys)?;
    Some(
        guard
            .persona_role_caps
            .get(&ak.root_address)
            .and_then(|m| m.get(&role))
            .cloned()
            .unwrap_or_else(|| ak.derive_role_cap(&role)),
    )
}

pub(crate) struct ParsedCustomWeaveMeta {
    pub(crate) spec: BTreeMap<String, Item>,
    pub(crate) title: String,
    pub(crate) weave_id: String,
    pub(crate) icon: String,
    pub(crate) has_local_input: bool,
    pub(crate) wrap_local_input: bool,
    pub(crate) role_output: Option<String>,
    pub(crate) os_input: Option<String>,
    pub(crate) view_output: Option<String>,
    pub(crate) publisher_root: Option<String>,
    pub(crate) derived_input_caps: Vec<StreamReadCap>,
    pub(crate) is_curriculum_battery: bool,
    pub(crate) is_anonymous: bool,
    pub(crate) citation_prefix: Option<String>,
    pub(crate) is_hidden: bool,
    pub(crate) battery_id: Option<String>,
    pub(crate) raw_prog: Item,
    pub(crate) program_source: String,
    pub(crate) explicit_notify: Option<String>,
    pub(crate) provenance_override: Option<String>,
    pub(crate) inline_module: Option<Item>,
    pub(crate) declared_schemas: Vec<String>,
    pub(crate) intro_note: Option<String>,
}

pub(crate) fn parse_custom_weave_spec_meta(spec_item: &Item) -> Result<ParsedCustomWeaveMeta, String> {
    let Some(spec) = extract_assoc_entries(spec_item) else {
        return Err(
            "new-weave expects a spec association ([[title ...] [program [ ... ]]]).".to_string(),
        );
    };
    let Some(raw_title) = spec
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
        .unwrap_or_else(|| format!("weave_{}", slugify_weave_id(&raw_title)));
    let raw_icon = spec
        .get("icon")
        .or_else(|| spec.get("avatar_glyph"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "🧶".to_string());
    let is_anonymous = spec
        .get("anonymous?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let is_hidden = spec
        .get("hidden?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let explicit_battery_id = spec
        .get("battery_id")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    let tpl_opt = explicit_battery_id
        .as_deref()
        .and_then(find_battery_template)
        .or_else(|| {
            if weave_id.starts_with("battery_") || weave_id == "weave_kcats_tutorial" {
                find_battery_template(&weave_id)
            } else {
                None
            }
        });
    let battery_id = explicit_battery_id.or_else(|| tpl_opt.map(|t| t.battery_id.clone()));
    let title = tpl_opt.map(|t| t.title.clone()).unwrap_or(raw_title);
    let icon = tpl_opt.map(|t| t.icon.clone()).unwrap_or(raw_icon);
    let has_local_input = spec
        .get("local-input?")
        .or_else(|| spec.get("local_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or_else(|| tpl_opt.is_some_and(|tpl| tpl.has_local_input));
    let wrap_local_input = spec
        .get("wrap-input?")
        .or_else(|| spec.get("wrap_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or_else(|| tpl_opt.is_some_and(|tpl| tpl.wrap_local_input));
    let role_output = spec
        .get("role-output")
        .or_else(|| spec.get("role_output"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| tpl_opt.and_then(|tpl| tpl.role_output.clone()));
    // Device-local OS input & view output capabilities are ONLY honored from built-in battery
    // templates, never from untrusted remote `[type Weave]` specs.
    let os_input = tpl_opt.and_then(|tpl| tpl.os_input.clone());
    let view_output = tpl_opt.and_then(|tpl| tpl.view_output.clone());
    let publisher_root = if let Some(tpl) = tpl_opt {
        effective_battery_publisher_root(tpl).or_else(|| {
            spec.get("publisher-root")
                .or_else(|| spec.get("publisher_root"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
    } else {
        spec.get("publisher-root")
            .or_else(|| spec.get("publisher_root"))
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let stream_key = spec
        .get("stream-key")
        .or_else(|| spec.get("stream_key"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| tpl_opt.and_then(|tpl| tpl.stream_key.clone()));
    let citation_prefix = spec
        .get("citation-prefix")
        .or_else(|| spec.get("citation_prefix"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| tpl_opt.and_then(|tpl| tpl.citation_prefix.clone()));
    let derived_input_caps = match (publisher_root.as_deref(), stream_key.as_deref()) {
        (Some(pr), Some(sk)) => vec![derive_public_keyed_stream_cap(pr, sk)?],
        _ => Vec::new(),
    };
    let is_curriculum_battery =
        tpl_opt.is_some_and(|tpl| tpl.publisher_root.is_some() && tpl.stream_key.is_some());
    let raw_prog = if let Some(tpl) = tpl_opt {
        tpl.program_item.clone()
    } else {
        spec.get("program")
            .cloned()
            .filter(|p| matches!(p, Item::Program(_) | Item::List(_)))
            .ok_or_else(|| "new-weave spec requires a [program [ ... ]] quotation".to_string())?
    };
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
    let provenance_override = spec.get("provenance").and_then(item_as_str);
    let inline_module = tpl_opt
        .and_then(|tpl| tpl.inline_module.clone())
        .or_else(|| spec.get("module").cloned());
    let declared_schemas: Vec<String> = extract_spec_list(spec.get("schemas"))
        .into_iter()
        .filter_map(|i| item_as_str(&i))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let intro_note = tpl_opt
        .and_then(|tpl| tpl.note.clone())
        .or_else(|| {
            spec.get("note")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        });
    Ok(ParsedCustomWeaveMeta {
        spec,
        title,
        weave_id,
        icon,
        has_local_input,
        wrap_local_input,
        role_output,
        os_input,
        view_output,
        publisher_root,
        derived_input_caps,
        is_curriculum_battery,
        is_anonymous,
        citation_prefix,
        is_hidden,
        battery_id,
        raw_prog,
        program_source,
        explicit_notify,
        provenance_override,
        inline_module,
        declared_schemas,
        intro_note,
    })
}

pub(crate) fn build_paused_custom_weave_instance(
    db_path: &Path,
    spec_item: &Item,
) -> Result<WeaveInstance, String> {
    let meta = parse_custom_weave_spec_meta(spec_item)?;
    let mut input_caps: Vec<StreamReadCap> = Vec::new();
    let mut raw_input_count = 0u32;
    if !meta.is_curriculum_battery {
        for inp in extract_spec_list(meta.spec.get("inputs")) {
            raw_input_count += 1;
            if let Some(cap) = StreamReadCap::from_item(&inp) {
                input_caps.push(cap);
            } else {
                let norm = normalize_pairlist_spec(inp);
                if let Some(cap) = resolve_read_cap_from_spec(db_path, &norm) {
                    input_caps.push(cap);
                }
            }
        }
    }
    for cap in meta.derived_input_caps {
        if !input_caps.iter().any(|c| c.stream_id == cap.stream_id) {
            raw_input_count += 1;
            input_caps.push(cap);
        }
    }
    let mut output_caps: Vec<StreamWriteCap> = Vec::new();
    let mut raw_output_count = 0u32;
    for outp in extract_spec_list(meta.spec.get("outputs")) {
        raw_output_count += 1;
        if let Some(cap) = StreamWriteCap::from_item(&outp) {
            output_caps.push(cap);
        } else if let Some(sid) = item_as_str(&outp) {
            if let Some(cap) = extract_write_cap_from_store(db_path, &sid) {
                output_caps.push(cap);
            }
        }
    }
    let display_output_count = raw_output_count + u32::from(meta.role_output.is_some());
    let provenance = meta.provenance_override.unwrap_or_else(|| {
        format!(
            "Custom Weave · {} source{}, {} output{}",
            raw_input_count,
            if raw_input_count == 1 { "" } else { "s" },
            display_output_count,
            if display_output_count == 1 { "" } else { "s" }
        )
    });
    let explicit_notify = meta.explicit_notify;
    let owner_root = if raw_output_count > 0 {
        meta.spec
            .get("owner_root")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
    } else {
        None
    };
    let linked_local_roots: Vec<String> = match meta.spec.get("linked_roots") {
        Some(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
        _ => Vec::new(),
    };
    let mut inst = WeaveInstance {
        summary: WeaveSummary {
            weave_id: meta.weave_id,
            title: meta.title,
            avatar_glyph: meta.icon,
            peer_root_address: None,
            has_local_input: meta.has_local_input,
            is_anonymous: meta.is_anonymous,
            provenance,
            preview: "Paused".to_string(),
            source_count: raw_input_count,
            output_count: display_output_count,
            is_running: false,
            is_paused: true,
            is_hidden: meta.is_hidden,
            is_deletable: true,
            battery_id: meta.battery_id.clone(),
            category: WeaveCategory::Custom,
            notify_predicate: "[silent]".to_string(),
            notify_inherited: explicit_notify.is_none(),
            is_muted: explicit_notify
                .as_deref()
                .is_none_or(is_predicate_trivially_silent),
            last_notify_error: None,
        },
        kind: WeaveKind::Custom,
        category: WeaveCategory::Custom,
        owner_root,
        linked_local_roots,
        is_paused: true,
        is_hidden: meta.is_hidden,
        battery_id: meta.battery_id,
        explicit_notify_policy: explicit_notify,
        last_notify_error: None,
        room_id: None,
        peer_root: None,
        publisher_root: meta.publisher_root,
        peer_dh_pub: None,
        peer_author_pk: None,
        dm_out_secret: None,
        dm_in_secret: None,
        intro_rv_token: None,
        input_caps,
        output_caps,
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(meta.raw_prog),
        program_source: Some(meta.program_source),
        inline_module: meta.inline_module,
        declared_schemas: meta.declared_schemas,
        intro_note: meta.intro_note,
        items: Vec::new(),
        local_input_pipe: None,
        local_input_rx: None,
        wrap_local_input: meta.wrap_local_input,
        role_output: meta.role_output,
        task_handle: None,
        citation_prefix: meta.citation_prefix,
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: Default::default(),
    };
    sync_weave_intro_note(&mut inst);
    Ok(inst)
}

pub(crate) struct PendingCustomWeaveLaunch {
    pub(crate) wid: String,
    pub(crate) spec_item: Item,
    pub(crate) peer_assoc: Item,
    pub(crate) weave_dict: Dictionary,
    pub(crate) effective_owner_root: Option<String>,
    pub(crate) anchor_keys_opt: Option<NodeKeys>,
    pub(crate) is_hidden: bool,
    pub(crate) linked_local_roots: Vec<String>,
    pub(crate) battery_id: Option<String>,
    pub(crate) preserve_existing_items: bool,
    pub(crate) persist_weave: bool,
    pub(crate) persist_settings: bool,
    pub(crate) register_role_output: bool,
}

pub(crate) struct LaunchedCustomWeave {
    pub(crate) pending: PendingCustomWeaveLaunch,
    pub(crate) instance: WeaveInstance,
    pub(crate) display_rx: flume::Receiver<Item>,
    pub(crate) new_labels: HashMap<usize, String>,
}

pub(crate) fn queue_pending_custom_weave_launch(
    deferred: &mut Vec<PendingCustomWeaveLaunch>,
    launch: PendingCustomWeaveLaunch,
) {
    if let Some(pos) = deferred.iter().position(|p| p.wid == launch.wid) {
        deferred[pos] = launch;
    } else {
        deferred.push(launch);
    }
}

pub(crate) fn execute_pending_custom_weave_launch_sync(
    db_path: &Path,
    pending: PendingCustomWeaveLaunch,
) -> Result<LaunchedCustomWeave, String> {
    let mut new_labels = HashMap::new();
    let (instance, display_rx) = launch_custom_weave_instance(
        db_path,
        &pending.peer_assoc,
        &pending.weave_dict,
        &mut new_labels,
        &pending.spec_item,
        pending.effective_owner_root.as_deref(),
        pending.anchor_keys_opt.as_ref(),
    )?;
    Ok(LaunchedCustomWeave {
        pending,
        instance,
        display_rx,
        new_labels,
    })
}

pub(crate) async fn execute_pending_custom_weave_launch_async(
    db_path: &Path,
    pending: PendingCustomWeaveLaunch,
) -> Result<LaunchedCustomWeave, String> {
    let mut new_labels = HashMap::new();
    let (instance, display_rx) = launch_custom_weave_instance_async(
        db_path,
        &pending.peer_assoc,
        &pending.weave_dict,
        &mut new_labels,
        &pending.spec_item,
        pending.effective_owner_root.as_deref(),
        pending.anchor_keys_opt.as_ref(),
    )
    .await?;
    Ok(LaunchedCustomWeave {
        pending,
        instance,
        display_rx,
        new_labels,
    })
}

pub(crate) fn commit_launched_custom_weave_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    launched: LaunchedCustomWeave,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    display_pumps: &mut Vec<(String, flume::Receiver<Item>)>,
    touched_weaves: &mut Vec<String>,
) -> String {
    let LaunchedCustomWeave {
        pending,
        mut instance,
        display_rx,
        new_labels,
    } = launched;
    let wid = pending.wid;
    if pending.register_role_output {
        let launched_role_output = instance.role_output.clone();
        ensure_role_output_registered_locked(
            keys,
            guard,
            launched_role_output.as_deref(),
            pending_writes,
        );
    }
    guard.handoff_labels.extend(new_labels);
    if let Some(prev) = guard.weaves.get(&wid) {
        if pending.preserve_existing_items {
            instance.items = prev.items.clone();
            sync_weave_intro_note(&mut instance);
            instance.seen_msg_ids = prev.seen_msg_ids.clone();
        }
        if instance.explicit_notify_policy.is_none() {
            instance.explicit_notify_policy = prev.explicit_notify_policy.clone();
        }
    }
    if instance.explicit_notify_policy.is_none() {
        instance.explicit_notify_policy = guard.persisted_weave_policies.get(&wid).cloned();
    }
    instance.is_paused = false;
    instance.is_hidden = pending.is_hidden;
    for lr in &pending.linked_local_roots {
        if !instance.linked_local_roots.contains(lr) {
            instance.linked_local_roots.push(lr.clone());
        }
    }
    if instance.battery_id.is_none() {
        instance.battery_id = pending.battery_id;
    }
    sync_weave_notify_summary(&mut instance, &guard.category_defaults);
    if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
        ah.abort();
    }
    if let Some(mut prev) = guard.weaves.insert(wid.clone(), instance) {
        for (_, ah) in prev.watched_inputs.drain() {
            ah.abort();
        }
        release_weave_dynamic_streams_locked(&mut prev, guard);
        if let Some(Item::Task(old_t)) = prev.task_handle.take() {
            old_t.halt();
        }
    }
    if !guard.weave_order.contains(&wid) {
        guard.weave_order.push(wid.clone());
    }
    if keys.provisioned {
        if pending.persist_weave {
            queue_weave_persist(keys, guard, &wid, pending_writes);
        }
        if pending.persist_settings {
            let s_item = build_settings_item(
                &guard.shipping_address,
                &guard.saved_relays,
                &guard.seeded_batteries,
            );
            queue_role_write(keys, guard, "settings", s_item, pending_writes);
        }
    }
    display_pumps.push((wid.clone(), display_rx));
    if !touched_weaves.contains(&wid) {
        touched_weaves.push(wid.clone());
    }
    wid
}

pub(crate) fn launch_custom_weave_instance(
    db_path: &Path,
    peer_assoc: &Item,
    weave_dict: &Dictionary,
    handoff_labels: &mut HashMap<usize, String>,
    spec_item: &Item,
    owner_candidate: Option<&str>,
    anchor_keys_opt: Option<&NodeKeys>,
) -> Result<(WeaveInstance, flume::Receiver<Item>), String> {
    block_on_tokio(launch_custom_weave_instance_async(
        db_path,
        peer_assoc,
        weave_dict,
        handoff_labels,
        spec_item,
        owner_candidate,
        anchor_keys_opt,
    ))
}

pub(crate) async fn launch_custom_weave_instance_async(
    db_path: &Path,
    peer_assoc: &Item,
    weave_dict: &Dictionary,
    handoff_labels: &mut HashMap<usize, String>,
    spec_item: &Item,
    owner_candidate: Option<&str>,
    anchor_keys_opt: Option<&NodeKeys>,
) -> Result<(WeaveInstance, flume::Receiver<Item>), String> {
    let meta = parse_custom_weave_spec_meta(spec_item)?;
    let spec = meta.spec;
    let title = meta.title;
    let weave_id = meta.weave_id;
    let icon = meta.icon;
    let has_local_input = meta.has_local_input;
    let wrap_local_input = meta.wrap_local_input;
    let role_output = meta.role_output;
    let os_input = meta.os_input;
    let view_output = meta.view_output;
    let publisher_root = meta.publisher_root;
    let derived_input_caps = meta.derived_input_caps;
    let is_curriculum_battery = meta.is_curriculum_battery;
    let is_anonymous = meta.is_anonymous;
    let citation_prefix = meta.citation_prefix;
    let is_hidden = meta.is_hidden;
    let battery_id = meta.battery_id;
    let raw_prog = meta.raw_prog;
    let explicit_notify = meta.explicit_notify;
    let program_source = meta.program_source;
    let inline_module = meta.inline_module;
    let declared_schemas = meta.declared_schemas;
    let intro_note = meta.intro_note;
    let resolved_prog = raw_prog.clone();

    let raw_outputs = extract_spec_list(spec.get("outputs"));
    let owner_from_spec = spec
        .get("owner_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    let (effective_owner, effective_writer_root): (Option<String>, Option<String>) =
        if let Some(ref role) = role_output {
            let ak = anchor_keys_opt.ok_or_else(|| {
                format!(
                    "Custom weave \"{title}\" requires provisioned anchor keys for role-output \"{role}\""
                )
            })?;
            let role_cap = ak.derive_role_cap(role);
            let writer_root = role_cap
                .root_id
                .map(|rid| encode_b64(&rid))
                .unwrap_or_else(|| ak.root_address.clone());
            (Some(ak.root_address.clone()), Some(writer_root))
        } else if !raw_outputs.is_empty() {
            let own = owner_from_spec
                .clone()
                .or_else(|| owner_candidate.map(ToString::to_string));
            (own.clone(), own)
        } else {
            (None, None)
        };
    let instance_owner_root = if !raw_outputs.is_empty() {
        owner_from_spec.or_else(|| owner_candidate.map(ToString::to_string))
    } else {
        None
    };
    let linked_local_roots: Vec<String> = match spec.get("linked_roots") {
        Some(Item::List(l)) => l.iter().filter_map(item_as_str).collect(),
        _ => Vec::new(),
    };

    let (
        resolved_inputs,
        input_caps,
        resolved_outputs,
        output_caps,
        display_rx,
        ui_sink_opt,
        task_item,
        dyn_state,
    ) = kcats_db::with_scoped_persona_root(
        effective_owner.clone(),
        kcats_p2p::with_scoped_writer_root(effective_writer_root, async {
            let mut resolved_inputs: Vec<Item> = Vec::new();
            let mut input_caps: Vec<StreamReadCap> = Vec::new();
            if !is_curriculum_battery {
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
                            if let Some(cap) =
                                extract_read_cap_from_pipe(db_path, &inp, &s_in.stream_id)
                            {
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
                            if let Some(ref own) = effective_owner {
                                grant_stream_to_persona(db_path, own, &s_in.stream_id);
                            }
                            resolved_inputs.push(Item::GraphWatch(watched));
                        }
                        other => {
                            if let Some(cap) = StreamReadCap::from_item(&other) {
                                let sid = cap.stream_id.clone();
                                if effective_owner.is_none() {
                                    let _ = register_read_cap_in_store(db_path, &cap);
                                }
                                let watch_spec = cap.to_watch_spec(0, true);
                                let watched = follow_and_watch_stream_nodes(
                                    db_path,
                                    peer_assoc.clone(),
                                    watch_spec,
                                    &sid,
                                    0,
                                )
                                .await
                                .map_err(|e| format!("new-weave input follow/watch failed: {e}"))?;
                                if let Some(ref own) = effective_owner {
                                    grant_stream_to_persona(db_path, own, &sid);
                                }
                                input_caps.push(cap);
                                resolved_inputs.push(Item::GraphWatch(watched));
                            } else {
                                let norm = normalize_pairlist_spec(other);
                                kcats_p2p::stream_follow(peer_assoc.clone(), norm.clone())
                                    .into_future()
                                    .await
                                    .map_err(|e| {
                                        format!("new-weave input stream-follow failed: {e:?}")
                                    })?;
                                if let Some(cap) = resolve_read_cap_from_spec(db_path, &norm) {
                                    if let Some(ref own) = effective_owner {
                                        grant_stream_to_persona(db_path, own, &cap.stream_id);
                                    }
                                    input_caps.push(cap);
                                }
                                let constraints =
                                    kcats::types::container::pipe::structural_query::stream_clauses(
                                        norm,
                                    )
                                    .map_err(|e| {
                                        format!("new-weave input stream-clauses failed: {e:?}")
                                    })?;
                                let returns = serialize::parse("[n?]".to_string())
                                    .ok()
                                    .and_then(|mut l| l.pop_front())
                                    .ok_or_else(|| "failed parsing [n?]".to_string())?;
                                let watched =
                                    kcats_db::graph_watch_at(db_path, constraints, returns, true)
                                        .map_err(|e| {
                                            format!("new-weave input graph-watch failed: {e:?}")
                                        })?;
                                resolved_inputs.push(Item::GraphWatch(watched));
                            }
                        }
                    }
                }
            }
            for cap in derived_input_caps {
                if input_caps.iter().any(|c| c.stream_id == cap.stream_id) {
                    continue;
                }
                let sid = cap.stream_id.clone();
                if effective_owner.is_none() {
                    let _ = register_read_cap_in_store(db_path, &cap);
                }
                let watch_spec = cap.to_watch_spec(0, true);
                let watched = follow_and_watch_stream_nodes(
                    db_path,
                    peer_assoc.clone(),
                    watch_spec,
                    &sid,
                    0,
                )
                .await
                .map_err(|e| format!("new-weave derived input follow/watch failed: {e}"))?;
                if let Some(ref own) = effective_owner {
                    grant_stream_to_persona(db_path, own, &sid);
                }
                input_caps.push(cap);
                resolved_inputs.push(Item::GraphWatch(watched));
            }

            if let Some(ref domain_str) = os_input {
                let domain = parse_os_data_domain(domain_str).ok_or_else(|| {
                    format!("Unknown battery os-input domain: \"{domain_str}\"")
                })?;
                let (os_tx, os_rx) = flume::unbounded::<Item>();
                let (id_alloc, _) = Handoff::unbounded_sink();
                let os_pipe = Handoff {
                    receiver: Some(os_rx),
                    sender: None,
                    bidirectional: false,
                    id: id_alloc.id,
                };
                handoff_labels.insert(os_pipe.id, format!("os:{domain_str}"));
                OsPimHub::subscribe_into_sender_by_db_path(db_path.to_path_buf(), domain, os_tx);
                resolved_inputs.push(Item::Handoff(Box::new(os_pipe)));
            }

            let mut resolved_outputs: Vec<Item> = Vec::new();
            let mut output_caps: Vec<StreamWriteCap> = Vec::new();
            for outp in raw_outputs {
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
                            if effective_owner.is_none() {
                                let _ = register_write_cap_in_store(db_path, &cap);
                            }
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
                            if let Some(ref own) = effective_owner {
                                grant_stream_to_persona(db_path, own, &s_in.stream_id);
                            }
                            if !output_caps.iter().any(|c| c.stream_id == s_in.stream_id) {
                                if let Some(cap) =
                                    extract_write_cap_from_store(db_path, &s_in.stream_id)
                                {
                                    output_caps.push(cap);
                                }
                            }
                        }
                        resolved_outputs.push(opened);
                    }
                }
            }
            if let Some(ref role) = role_output {
                let ak = anchor_keys_opt.ok_or_else(|| {
                    format!("missing anchor keys for role-output \"{role}\"")
                })?;
                let role_cap = ak.derive_role_cap(role);
                let opened = kcats_p2p::stream_open(peer_assoc.clone(), role_cap.to_open_opts())
                    .into_future()
                    .await
                    .map_err(|e| {
                        format!("new-weave role-output '{role}' stream-open failed: {e:?}")
                    })?;
                grant_stream_to_persona(db_path, &ak.root_address, &role_cap.stream_id);
                for (epoch, ep_sec) in ak.all_vault_epoch_secrets() {
                    let own_ep_cap = ak.derive_role_read_cap_for_slot_at_epoch(
                        role,
                        &ak.base_device_slot_hex,
                        epoch,
                        &ep_sec,
                    );
                    grant_stream_to_persona(db_path, &ak.root_address, &own_ep_cap.stream_id);
                    for slot_hex in &ak.base_known_device_slots {
                        let sib_cap = ak.derive_role_read_cap_for_slot_at_epoch(
                            role,
                            slot_hex,
                            epoch,
                            &ep_sec,
                        );
                        grant_stream_to_persona(db_path, &ak.root_address, &sib_cap.stream_id);
                    }
                }
                resolved_outputs.push(opened);
            }
            if let Some(ref view_id) = view_output {
                let primary_root = anchor_keys_opt
                    .filter(|ak| ak.persona_index == 0)
                    .map(|ak| ak.root_address.clone());
                let view_sink = spawn_view_sink_pipe(
                    db_path.to_path_buf(),
                    primary_root,
                    view_id.clone(),
                    handoff_labels,
                )?;
                resolved_outputs.push(view_sink);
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

            let (dyn_id_alloc, dyn_rx) = Handoff::unbounded_sink();
            let dyn_tx = dyn_id_alloc.sender.clone();
            let (rx_id_alloc, _) = Handoff::unbounded_sink();
            let dyn_events_handoff = Handoff {
                receiver: Some(dyn_rx),
                sender: None,
                bidirectional: false,
                id: rx_id_alloc.id,
            };
            handoff_labels.insert(dyn_events_handoff.id, format!("{title} dynamic-in"));
            let dyn_events_item = Item::Handoff(Box::new(dyn_events_handoff));
            let display_item = Item::Handoff(Box::new(display_sink));
            let local_in_item = prog_src_opt.map(|p| Item::Handoff(Box::new(p)));

            let (internal_ctl, ctl_aborts) = crate::node_actor::build_internal_weave_control_assoc(
                db_path,
                &weave_id,
                &title,
                &resolved_inputs,
                &resolved_outputs,
                display_item.clone(),
                local_in_item.clone(),
                dyn_events_item.clone(),
            );

            let mut ctx_pairs: Vec<(assoc::KeyItem, Item)> = vec![
                (fit!("inputs"), List::derive_iter(resolved_inputs.clone()).fit()),
                (fit!("outputs"), List::derive_iter(resolved_outputs.clone()).fit()),
                (fit!("display"), display_item),
                (fit!("dynamic-in"), dyn_events_item),
                (fit!("control"), internal_ctl.clone()),
            ];
            if let Some(li_it) = local_in_item {
                ctx_pairs.push((fit!("local-input"), li_it));
            }
            if let Some(ref pr) = publisher_root {
                ctx_pairs.push((fit!("publisher-root"), pr.clone().fit()));
            }
            let ctx_assoc = assoc::Association::derive_iter(ctx_pairs).fit();

            let tag_ns = weave_tag_namespace(&weave_id);
            let mut tagged_dict = weave_dict.clone();
            if !tagged_dict.modules.contains(&tag_ns) {
                tagged_dict.modules.push(tag_ns);
            }
            let mut launch_env = Environment {
                stack: Default::default(),
                program: Default::default(),
                dictionary: tagged_dict,
            };
            launch_env.stack.push_front(ctx_assoc);
            launch_env.stack.push_front(resolved_prog);
            let _ = serialize::parse_input(&mut launch_env, "future".to_string());
            launch_env =
                kcats_db::with_scoped_db_path(db_path.to_path_buf(), axiom::eval(launch_env))
                    .await;
            let task_item = match launch_env.stack.pop_front() {
                Some(Item::Task(t)) => Item::Task(t),
                other => {
                    for ah in ctl_aborts {
                        ah.abort();
                    }
                    return Err(format!("Failed launching weave \"{title}\": {:?}", other));
                }
            };

            let dyn_state = WeaveDynamicState {
                tag_ns: Some(tag_ns),
                effective_grant_owner: effective_owner.clone(),
                dynamic_inputs: HashMap::new(),
                dynamic_events_tx: dyn_tx,
                internal_control_assoc: Some(internal_ctl),
                external_control_assoc: None,
                control_aborts: ctl_aborts,
            };

            Ok::<_, String>((
                resolved_inputs,
                input_caps,
                resolved_outputs,
                output_caps,
                display_rx,
                ui_sink_opt,
                task_item,
                dyn_state,
            ))
        }),
    )
    .await?;

    let source_count = resolved_inputs.len() as u32;
    let output_count = resolved_outputs.len() as u32;
    let provenance = meta.provenance_override.unwrap_or_else(|| {
        format!(
            "Custom Weave · {} source{}, {} output{}",
            source_count,
            if source_count == 1 { "" } else { "s" },
            output_count,
            if output_count == 1 { "" } else { "s" }
        )
    });

    let mut instance = WeaveInstance {
        summary: WeaveSummary {
            weave_id,
            title,
            avatar_glyph: icon,
            peer_root_address: None,
            has_local_input,
            is_anonymous,
            provenance,
            preview: if has_local_input {
                "Interactive weave running".to_string()
            } else {
                "Automatic view running".to_string()
            },
            source_count,
            output_count,
            is_running: true,
            is_paused: false,
            is_hidden,
            is_deletable: true,
            battery_id: battery_id.clone(),
            category: WeaveCategory::Custom,
            notify_predicate: "[silent]".to_string(),
            notify_inherited: explicit_notify.is_none(),
            is_muted: explicit_notify.as_deref().is_none_or(is_predicate_trivially_silent),
            last_notify_error: None,
        },
        kind: WeaveKind::Custom,
        category: WeaveCategory::Custom,
        owner_root: instance_owner_root,
        linked_local_roots,
        is_paused: false,
        is_hidden,
        battery_id,
        explicit_notify_policy: explicit_notify,
        last_notify_error: None,
        room_id: None,
        peer_root: None,
        publisher_root,
        peer_dh_pub: None,
        peer_author_pk: None,
        dm_out_secret: None,
        dm_in_secret: None,
        intro_rv_token: None,
        input_caps,
        output_caps,
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(raw_prog),
        program_source: Some(program_source),
        inline_module,
        declared_schemas,
        intro_note,
        items: Vec::new(),
        local_input_pipe: ui_sink_opt,
        local_input_rx: None,
        wrap_local_input,
        role_output,
        task_handle: Some(task_item),
        citation_prefix,
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: dyn_state,
    };
    sync_weave_intro_note(&mut instance);
    Ok((instance, display_rx))
}

pub(crate) fn extract_read_cap_from_pipe(db_path: &Path, pipe_item: &Item, stream_id: &str) -> Option<StreamReadCap> {
    if let Ok(info) = kcats_p2p::stream_info(pipe_item.clone()) {
        if let Some(cap) = StreamReadCap::from_item(&info) {
            return Some(cap);
        }
    }
    resolve_read_cap_from_spec(db_path, &stream_id.to_string().fit())
}

pub(crate) fn acquire_dynamic_stream_ref_locked(guard: &mut SessionInner, sid: &str) -> usize {
    let e = guard.dynamic_stream_refs.entry(sid.to_string()).or_insert(0);
    *e = e.saturating_add(1);
    *e
}

/// Decrements `dynamic_stream_refs` for `sids` and returns the subset of stream IDs whose
/// dynamic refcount dropped to `0` AND are not referenced by any other active weave's static
/// `input_caps`, so the caller can safely invoke `kcats_p2p::stream_unfollow`.
pub(crate) fn decrement_dynamic_stream_refs_locked(
    guard: &mut SessionInner,
    sids: impl IntoIterator<Item = String>,
) -> Vec<String> {
    let mut unfollow = Vec::new();
    for sid in sids {
        let hit_zero = match guard.dynamic_stream_refs.get_mut(&sid) {
            Some(cnt) if *cnt > 1 => {
                *cnt -= 1;
                false
            }
            Some(_) => {
                guard.dynamic_stream_refs.remove(&sid);
                true
            }
            None => false,
        };
        if hit_zero {
            let held_statically = guard.weaves.values().any(|w| {
                !w.is_paused && w.input_caps.iter().any(|c| c.stream_id == sid)
            });
            if !held_statically && !unfollow.contains(&sid) {
                unfollow.push(sid);
            }
        }
    }
    unfollow
}

pub(crate) fn release_weave_dynamic_streams_locked(
    w: &mut WeaveInstance,
    guard: &mut SessionInner,
) {
    let released = w.dyn_ctl.abort_all_tasks();
    if released.is_empty() {
        return;
    }
    let to_unfollow = decrement_dynamic_stream_refs_locked(guard, released);
    if !to_unfollow.is_empty() {
        let peer_assoc = guard.peer_assoc.clone();
        TOKIO_RT.spawn(async move {
            for sid in to_unfollow {
                let _ = kcats_p2p::stream_unfollow(peer_assoc.clone(), sid.fit())
                    .into_future()
                    .await;
            }
        });
    }
}

pub(crate) fn resolve_read_cap_from_spec(db_path: &Path, spec: &Item) -> Option<StreamReadCap> {
    if let Some(cap) = StreamReadCap::from_item(spec) {
        return Some(cap);
    }
    let sid = item_as_str(spec)?;
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = kcats_db::lock_shared_store(&shared);
    let info = store.stream_info(&sid).ok()?;
    let kr = store.get_keyring(&sid).ok().flatten().unwrap_or_default();
    let sh: Option<[u8; 32]> = if info.auth_mode == "script" {
        info.pubkey.as_slice().try_into().ok()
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

pub(crate) fn extract_write_cap_from_store(db_path: &Path, stream_id: &str) -> Option<StreamWriteCap> {
    let shared = kcats_db::open_shared_store(db_path).ok()?;
    let store = kcats_db::lock_shared_store(&shared);
    let info = store.stream_info(stream_id).ok()?;
    let kr = store.get_keyring(stream_id).ok().flatten()?;
    let root_id = info.root_id;
    if info.auth_mode == "script" {
        let lock_edn = kr.auth_script?;
        let signer_edn = kr.signer_prog?;
        let rid: [u8; 32] = root_id.or_else(|| info.pubkey.as_slice().try_into().ok())?;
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
pub(crate) fn apply_persisted_weave_item(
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
    Vec<PendingAutoIntro>,
)> {
    let mut deferred = Vec::new();
    let mut out = apply_persisted_weave_item_deferred(
        db_path,
        keys,
        from_sibling,
        guard,
        spec_item,
        &mut deferred,
    );
    for pending in deferred {
        if let Ok(launched) = execute_pending_custom_weave_launch_sync(db_path, pending) {
            let mut dummy_writes = Vec::new();
            let mut pumps = Vec::new();
            let mut dummy_touched = Vec::new();
            let wid = commit_launched_custom_weave_locked(
                keys,
                guard,
                launched,
                &mut dummy_writes,
                &mut pumps,
                &mut dummy_touched,
            );
            let pump_opt = pumps.into_iter().next();
            out = Some((wid, Vec::new(), pump_opt, Vec::new(), Vec::new()));
        }
    }
    out
}

#[allow(clippy::type_complexity)]
pub(crate) fn apply_persisted_weave_item_deferred(
    db_path: &Path,
    keys: &NodeKeys,
    from_sibling: bool,
    guard: &mut SessionInner,
    spec_item: &Item,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) -> Option<(
    String,
    Vec<(String, StreamReadCap, u64)>,
    Option<(String, flume::Receiver<Item>)>,
    Vec<(String, String, i64)>,
    Vec<PendingAutoIntro>,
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
        deferred_launches.retain(|p| p.wid != wid);
        guard.archived_weaves.insert(wid.clone());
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
        return Some((wid, Vec::new(), None, Vec::new(), Vec::new()));
    }
    guard.archived_weaves.remove(&wid);

    let is_paused = status.eq_ignore_ascii_case("paused");
    let is_hidden = entries
        .get("hidden?")
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    let battery_id = entries
        .get("battery_id")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());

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
    let spec_owner_root = entries
        .get("owner_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    let linked_local_roots: Vec<String> = extract_spec_list(entries.get("linked_roots"))
        .into_iter()
        .filter_map(|i| item_as_str(&i))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let inline_module = entries.get("module").cloned();
    let declared_schemas: Vec<String> = extract_spec_list(entries.get("schemas"))
        .into_iter()
        .filter_map(|i| item_as_str(&i))
        .filter(|s| !s.trim().is_empty())
        .collect();
    let owner_keys_owned = spec_owner_root
        .as_deref()
        .and_then(|r| guard.personas_keys.get(r).cloned());
    let owner_keys: &NodeKeys = owner_keys_owned.as_ref().unwrap_or(keys);
    let effective_owner_root: Option<String> = spec_owner_root.or_else(|| {
        if kind != WeaveKind::Workspace {
            Some(owner_keys.root_address.clone())
        } else {
            None
        }
    });

    let has_local_input = entries
        .get("local-input?")
        .or_else(|| entries.get("local_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or(kind != WeaveKind::Custom);
    let is_anonymous = entries
        .get("anonymous?")
        .map(mapper::item_as_bool)
        .unwrap_or(owner_keys.is_anonymous);
    let raw_provenance = entries
        .get("provenance")
        .and_then(item_as_str)
        .unwrap_or_else(|| "Subverse Stream Weave".to_string());
    let provenance = if raw_provenance == "Introduced in person (QR)" {
        "Self-introduced".to_string()
    } else {
        raw_provenance
    };
    let room_id = entries.get("room_id").and_then(item_as_str);
    let mut peer_root = entries
        .get("peer_root")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    if peer_root.is_none() && kind == WeaveKind::Peer {
        if let Some(prefix) = peer_prefix_from_weave_id(&wid) {
            let search_contacts = guard
                .persona_contacts
                .get(&owner_keys.root_address)
                .unwrap_or(&guard.contacts);
            peer_root = search_contacts
                .keys()
                .find(|addr| addr.starts_with(prefix))
                .cloned();
        }
    }
    let peer_dh_pub = entries.get("peer_dh_pub").and_then(extract_var_bytes);
    let peer_author_pk = entries.get("peer_author_pk").and_then(extract_var_bytes);
    let mut dm_out_secret = entries.get("dm_out_secret").and_then(extract_bytes_32);
    let mut dm_in_secret = entries.get("dm_in_secret").and_then(extract_bytes_32);
    let mut intro_rv_token = entries.get("intro_rv_token").and_then(extract_bytes_32);
    if let Some(ref pr) = peer_root {
        let existing_c = guard
            .persona_contacts
            .get(&owner_keys.root_address)
            .and_then(|m| m.get(pr))
            .or_else(|| guard.contacts.get(pr));
        if let Some(c) = existing_c {
            if dm_out_secret.is_none() {
                dm_out_secret = c.dm_out_secret;
            }
            if dm_in_secret.is_none() {
                dm_in_secret = c.dm_in_secret;
            }
            if intro_rv_token.is_none() {
                intro_rv_token = c.intro_rv_token;
            }
        }
        if let Some(ex_w) = guard.weaves.get(&wid) {
            if dm_out_secret.is_none() {
                dm_out_secret = ex_w.dm_out_secret;
            }
            if dm_in_secret.is_none() {
                dm_in_secret = ex_w.dm_in_secret;
            }
            if intro_rv_token.is_none() {
                intro_rv_token = ex_w.intro_rv_token;
            }
        }
    }

    if kind == WeaveKind::Custom {
        let is_safe_sibling_battery = battery_id
            .as_deref()
            .and_then(find_battery_template)
            .is_some_and(|tpl| tpl.os_input.is_none())
            && extract_spec_list(entries.get("outputs")).is_empty();
        if from_sibling && !is_safe_sibling_battery {
            // Never launch or take over writing to a sibling's custom weave outputs.
            return None;
        }
        if let Some(ref bid) = battery_id {
            if !guard.seeded_batteries.contains(bid) {
                guard.seeded_batteries.push(bid.clone());
            }
        }
        let incoming_meta_opt = parse_custom_weave_spec_meta(spec_item).ok();
        let incoming_prog_src = incoming_meta_opt
            .as_ref()
            .map(|m| m.program_source.clone())
            .or_else(|| entries.get("program").map(|p| p.emit()));
        if is_paused {
            deferred_launches.retain(|p| p.wid != wid);
            if let Ok(mut inst) = build_paused_custom_weave_instance(db_path, spec_item) {
                if inst.owner_root.is_none() && !inst.output_caps.is_empty() {
                    inst.owner_root = effective_owner_root.clone();
                }
                for lr in &linked_local_roots {
                    if !inst.linked_local_roots.contains(lr) {
                        inst.linked_local_roots.push(lr.clone());
                    }
                }
                if let Some(prev) = guard.weaves.get(&wid) {
                    inst.items = prev.items.clone();
                    sync_weave_intro_note(&mut inst);
                    inst.seen_msg_ids = prev.seen_msg_ids.clone();
                    if inst.explicit_notify_policy.is_none() {
                        inst.explicit_notify_policy = prev.explicit_notify_policy.clone();
                    }
                }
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
                return Some((wid, Vec::new(), None, Vec::new(), Vec::new()));
            }
            return None;
        }
        if let Some(ex) = guard.weaves.get_mut(&wid) {
            let meta_matches = incoming_meta_opt.as_ref().is_some_and(|m| {
                let same_inline_mod = ex.inline_module.as_ref().map(|x| x.emit())
                    == m.inline_module.as_ref().map(|x| x.emit());
                let same_derived_inputs = if m.is_curriculum_battery {
                    if from_sibling && ex.battery_id.is_some() && ex.battery_id == battery_id {
                        // Do not clobber an already-running local curriculum battery because a
                        // sibling device's persisted copy lists its own device-slot tutorial stream.
                        true
                    } else {
                        let cur: HashSet<&str> =
                            ex.input_caps.iter().map(|c| c.stream_id.as_str()).collect();
                        let inc: HashSet<&str> = m
                            .derived_input_caps
                            .iter()
                            .map(|c| c.stream_id.as_str())
                            .collect();
                        cur == inc
                    }
                } else {
                    true
                };
                ex.summary.has_local_input == m.has_local_input
                    && ex.wrap_local_input == m.wrap_local_input
                    && ex.role_output == m.role_output
                    && ex.citation_prefix == m.citation_prefix
                    && same_inline_mod
                    && same_derived_inputs
            });
            if ex.kind == WeaveKind::Custom
                && ex.program_source == incoming_prog_src
                && meta_matches
                && !ex.is_paused
                && ex.task_handle.is_some()
            {
                ex.summary.title = title;
                ex.summary.avatar_glyph = icon;
                ex.summary.is_anonymous = is_anonymous;
                ex.is_hidden = is_hidden;
                if ex.owner_root.is_none() && !ex.output_caps.is_empty() {
                    ex.owner_root = effective_owner_root.clone();
                }
                for lr in &linked_local_roots {
                    if !ex.linked_local_roots.contains(lr) {
                        ex.linked_local_roots.push(lr.clone());
                    }
                }
                if battery_id.is_some() {
                    ex.battery_id = battery_id;
                }
                if inline_module.is_some() {
                    ex.inline_module = inline_module;
                }
                if !declared_schemas.is_empty() {
                    ex.declared_schemas = declared_schemas;
                }
                if let Some(ref m) = incoming_meta_opt {
                    ex.intro_note = m.intro_note.clone();
                    sync_weave_intro_note(ex);
                }
                if let Some(np) = entries
                    .get("notify_policy")
                    .and_then(item_as_str)
                    .and_then(|s| parse_notify_predicate_quotation(&s).ok().map(|(c, _)| c))
                {
                    if ex.explicit_notify_policy.is_none() {
                        ex.explicit_notify_policy = Some(np);
                    }
                }
                sync_weave_notify_summary(ex, &guard.category_defaults);
                deferred_launches.retain(|p| p.wid != wid);
                return Some((wid, Vec::new(), None, Vec::new(), Vec::new()));
            }
        }
        let anchor_keys_opt = resolve_anchor_keys(guard, keys);
        let weave_dict = guard.weave_dict.clone();
        let peer_assoc = guard.peer_assoc.clone();
        queue_pending_custom_weave_launch(
            deferred_launches,
            PendingCustomWeaveLaunch {
                wid,
                spec_item: spec_item.clone(),
                peer_assoc,
                weave_dict,
                effective_owner_root,
                anchor_keys_opt,
                is_hidden,
                linked_local_roots,
                battery_id,
                preserve_existing_items: false,
                persist_weave: false,
                persist_settings: false,
                register_role_output: false,
            },
        );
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
            if let Some(ref pr) = peer_root {
                let out_sec = dm_out_secret.unwrap_or_else(|| {
                    let s = seed::os_csprng_32()
                        .map(|z| *z)
                        .unwrap_or_else(|_| {
                            hkdf_derive_32(
                                &owner_keys.dh_secret,
                                b"subverse-dm-out-fallback-v2",
                                pr.as_bytes(),
                            )
                        });
                    dm_out_secret = Some(s);
                    s
                });
                for slot in &owner_keys.known_device_slots {
                    let sread = owner_keys.derive_my_dm_read_cap_for_slot(pr, &out_sec, slot);
                    if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
                        input_caps.push(sread);
                    }
                }
                let my_out = owner_keys.derive_my_dm_out_cap(pr, &out_sec);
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
            for slot in &owner_keys.known_device_slots {
                let sread = owner_keys.derive_group_read_cap_for_slot(rkey, slot);
                if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
                    input_caps.push(sread);
                }
            }
            let my_out = owner_keys.derive_group_room_cap(rkey);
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
    for cap in &input_caps {
        grant_stream_to_persona(db_path, &owner_keys.root_address, &cap.stream_id);
    }
    for cap in &output_caps {
        grant_stream_to_persona(db_path, &owner_keys.root_address, &cap.stream_id);
    }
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
    let owner_role_caps = guard
        .persona_role_caps
        .get(&owner_keys.root_address)
        .unwrap_or(&guard.role_caps);
    let contacts_sids = owner_keys.all_contacts_stream_ids(owner_role_caps);
    let owner_root_str = owner_keys.root_address.clone();

    if guard.weaves.contains_key(&wid) {
        let (watchers, pending_links, pending_auto): (
            Vec<(String, StreamReadCap, u64)>,
            Vec<(String, String, i64)>,
            Vec<PendingAutoIntro>,
        ) = {
            let SessionInner {
                ref mut weaves,
                ref mut pending_intros,
                ref mut pending_intro_dh,
                ref mut pending_intro_rv,
                ref mut pending_intro_slots,
                ref mut intro_statuses,
                ref contacts,
                ref persona_contacts,
                ..
            } = *guard;
            let owner_contacts = persona_contacts.get(&owner_root_str).unwrap_or(contacts);
            let existing = weaves.get_mut(&wid).unwrap();
            existing.summary.title = title;
            existing.summary.avatar_glyph = icon;
            existing.summary.has_local_input = has_local_input;
            existing.summary.is_anonymous = is_anonymous;
            existing.summary.provenance = provenance;
            if existing.owner_root.is_none() {
                existing.owner_root = effective_owner_root.clone();
            }
            for lr in &linked_local_roots {
                if !existing.linked_local_roots.contains(lr) {
                    existing.linked_local_roots.push(lr.clone());
                }
            }
            existing.category = cat;
            existing.is_paused = is_paused;
            existing.is_hidden = is_hidden;
            if battery_id.is_some() {
                existing.battery_id = battery_id;
            }
            if inline_module.is_some() {
                existing.inline_module = inline_module;
            }
            if !declared_schemas.is_empty() {
                existing.declared_schemas = declared_schemas;
            }
            if is_paused {
                for (_, ah) in existing.watched_inputs.drain() {
                    ah.abort();
                }
            }
            if let Some(p) = effective_explicit_policy {
                existing.explicit_notify_policy = Some(p);
            }
            existing.room_id = room_id;
            if peer_root.is_some() {
                existing.peer_root = peer_root.clone();
            }
            if peer_dh_pub.is_some() {
                existing.peer_dh_pub = peer_dh_pub;
            }
            if peer_author_pk.is_some() {
                existing.peer_author_pk = peer_author_pk;
            }
            if dm_out_secret.is_some() {
                existing.dm_out_secret = dm_out_secret;
            }
            if dm_in_secret.is_some() {
                existing.dm_in_secret = dm_in_secret;
            }
            if intro_rv_token.is_some() {
                existing.intro_rv_token = intro_rv_token;
            }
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
                self_root: &owner_keys.root_address,
                self_dh_sk: &owner_keys.dh_secret,
                contacts_sids,
                contacts: owner_contacts,
                pending_intros,
                pending_intro_dh,
                pending_intro_rv,
                pending_intro_slots,
                intro_statuses,
                pending_links: Vec::new(),
                pending_auto_intros: Vec::new(),
            };
            let watchers: Vec<(String, StreamReadCap, u64)> =
                hydrate_weave_inputs_sync(db_path, existing, Some(&mut ictx))
                    .into_iter()
                    .filter(|_| !is_paused)
                    .map(|(c, f)| (wid.clone(), c, f))
                    .collect();
            (watchers, ictx.pending_links, ictx.pending_auto_intros)
        };
        return Some((wid, watchers, None, pending_links, pending_auto));
    }

    let (pipe, rx) = Handoff::unbounded_sink();
    guard.handoff_labels.insert(pipe.id, title.clone());
    let mut inst = WeaveInstance {
        summary: WeaveSummary {
            weave_id: wid.clone(),
            title,
            avatar_glyph: icon,
            peer_root_address: peer_root.clone(),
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
            is_running: !is_paused,
            is_paused,
            is_hidden,
            is_deletable: kind != WeaveKind::Workspace,
            battery_id: battery_id.clone(),
            category: cat,
            notify_predicate: default_predicate_for_category(cat).to_string(),
            notify_inherited: true,
            is_muted: cat == WeaveCategory::Workspace || cat == WeaveCategory::Custom,
            last_notify_error: None,
        },
        kind,
        category: cat,
        is_paused,
        is_hidden,
        battery_id,
        explicit_notify_policy: effective_explicit_policy,
        last_notify_error: None,
        room_id,
        peer_root,
        publisher_root: None,
        peer_dh_pub,
        peer_author_pk,
        dm_out_secret,
        dm_in_secret,
        intro_rv_token,
        input_caps,
        output_caps,
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_source: prog_item.as_ref().map(|p| p.emit()),
        program_item: prog_item,
        inline_module,
        declared_schemas,
        intro_note: None,
        items: Vec::new(),
        local_input_pipe: Some(pipe),
        local_input_rx: Some(rx),
        wrap_local_input: false,
        role_output: None,
        task_handle: None,
        citation_prefix: None,
        owner_root: effective_owner_root,
        linked_local_roots,
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: Default::default(),
    };
    sync_weave_notify_summary(&mut inst, &cat_defaults_copy);
    let (watchers, links, pending_auto): (
        Vec<(String, StreamReadCap, u64)>,
        Vec<(String, String, i64)>,
        Vec<PendingAutoIntro>,
    ) = {
        let owner_contacts = guard
            .persona_contacts
            .get(&owner_root_str)
            .unwrap_or(&guard.contacts);
        let mut ictx = HydrateIntroContext {
            self_root: &owner_keys.root_address,
            self_dh_sk: &owner_keys.dh_secret,
            contacts_sids,
            contacts: owner_contacts,
            pending_intros: &mut guard.pending_intros,
            pending_intro_dh: &mut guard.pending_intro_dh,
            pending_intro_rv: &mut guard.pending_intro_rv,
            pending_intro_slots: &mut guard.pending_intro_slots,
            intro_statuses: &mut guard.intro_statuses,
            pending_links: Vec::new(),
            pending_auto_intros: Vec::new(),
        };
        let w = hydrate_weave_inputs_sync(db_path, &mut inst, Some(&mut ictx))
            .into_iter()
            .filter(|_| !is_paused)
            .map(|(c, f)| (wid.clone(), c, f))
            .collect();
        (w, ictx.pending_links, ictx.pending_auto_intros)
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
    Some((wid, watchers, None, links, pending_auto))
}

pub(crate) fn persisted_battery_program_is_stale(spec_item: &Item) -> bool {
    let Some(entries) = extract_assoc_entries(spec_item) else {
        return false;
    };
    let wid_opt = entries
        .get("weave_id")
        .or_else(|| entries.get("id"))
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    let explicit_bid = entries
        .get("battery_id")
        .and_then(item_as_str)
        .filter(|s| !s.trim().is_empty());
    let Some(tpl) = explicit_bid
        .as_deref()
        .and_then(find_battery_template)
        .or_else(|| {
            wid_opt.as_deref().and_then(|wid| {
                if wid.starts_with("battery_") || wid == "weave_kcats_tutorial" {
                    find_battery_template(wid)
                } else {
                    None
                }
            })
        })
    else {
        return false;
    };
    if explicit_bid.as_deref() != Some(tpl.battery_id.as_str()) {
        return true;
    }
    if entries
        .get("title")
        .or_else(|| entries.get("name"))
        .and_then(item_as_str)
        .as_deref()
        != Some(tpl.title.as_str())
    {
        return true;
    }
    if entries
        .get("program")
        .map(|p| p.emit() != tpl.program_item.emit())
        .unwrap_or(true)
    {
        return true;
    }
    let persisted_inline_mod = entries.get("module").map(|m| m.emit());
    let expected_inline_mod = tpl.inline_module.as_ref().map(|m| m.emit());
    if persisted_inline_mod != expected_inline_mod {
        return true;
    }
    let persisted_wrap = entries
        .get("wrap-input?")
        .or_else(|| entries.get("wrap_input?"))
        .map(mapper::item_as_bool)
        .unwrap_or(false);
    if persisted_wrap != tpl.wrap_local_input {
        return true;
    }
    let persisted_role_output = entries
        .get("role-output")
        .or_else(|| entries.get("role_output"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if persisted_role_output != tpl.role_output {
        return true;
    }
    if let (Some(pub_root), Some(sk)) = (effective_battery_publisher_root(tpl), tpl.stream_key.as_deref()) {
        if let Ok(expected_cap) = derive_public_keyed_stream_cap(&pub_root, sk) {
            let persisted_sids: Vec<String> = extract_spec_list(entries.get("inputs"))
                .into_iter()
                .filter_map(|i| StreamReadCap::from_item(&i).map(|c| c.stream_id))
                .collect();
            if !persisted_sids.iter().any(|sid| sid == &expected_cap.stream_id) {
                return true;
            }
        }
    }
    let persisted_note = entries
        .get("note")
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if persisted_note != tpl.note {
        return true;
    }
    let persisted_citation_prefix = entries
        .get("citation-prefix")
        .or_else(|| entries.get("citation_prefix"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    persisted_citation_prefix != tpl.citation_prefix
}

pub(crate) fn build_battery_spec_item(b: &BatteryTemplate) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("weave_id"), b.weave_id.clone().fit()),
        (fit!("title"), b.title.clone().fit()),
        (fit!("icon"), b.icon.clone().fit()),
        (fit!("battery_id"), b.battery_id.clone().fit()),
        (
            fit!("provenance"),
            format!("Starter Weave · {}", b.battery_id).fit(),
        ),
        (fit!("program"), b.program_item.clone()),
    ];
    if b.has_local_input {
        pairs.push((fit!("local-input?"), fit!("✅")));
    }
    if b.wrap_local_input {
        pairs.push((fit!("wrap-input?"), fit!("✅")));
    }
    if let Some(ref role) = b.role_output {
        pairs.push((fit!("role-output"), role.clone().fit()));
    }
    if let Some(pub_root) = effective_battery_publisher_root(b) {
        pairs.push((fit!("publisher-root"), pub_root.fit()));
    }
    if let Some(ref sk) = b.stream_key {
        pairs.push((fit!("stream-key"), sk.clone().fit()));
    }
    if let Some(ref cp) = b.citation_prefix {
        pairs.push((fit!("citation-prefix"), cp.clone().fit()));
    }
    if let Some(ref m) = b.inline_module {
        pairs.push((fit!("module"), m.clone()));
    }
    if let Some(ref n) = b.note {
        pairs.push((fit!("note"), n.clone().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) fn find_battery_template(query: &str) -> Option<&'static BatteryTemplate> {
    let q = query.trim();
    if q.is_empty() {
        return None;
    }
    let templates = load_battery_templates();
    let q_low = q.to_lowercase();
    templates
        .iter()
        .find(|b| b.battery_id == q || b.weave_id == q)
        .or_else(|| {
            templates.iter().find(|b| {
                b.battery_id.eq_ignore_ascii_case(&q_low)
                    || b.weave_id.eq_ignore_ascii_case(&q_low)
                    || b.title.eq_ignore_ascii_case(&q_low)
            })
        })
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn enable_battery_weave_locked(
    _db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    battery_id_or_query: &str,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    _display_pumps: &mut Vec<(String, flume::Receiver<Item>)>,
    touched_weaves: &mut Vec<String>,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) -> Result<String, String> {
    let Some(tpl) = find_battery_template(battery_id_or_query) else {
        return Err(format!("Unknown starter weave: \"{battery_id_or_query}\""));
    };
    let wid = tpl.weave_id.clone();
    guard.archived_weaves.remove(&wid);
    let mut settings_dirty = false;
    if !guard.seeded_batteries.contains(&tpl.battery_id) {
        guard.seeded_batteries.push(tpl.battery_id.clone());
        settings_dirty = true;
    }

    if let Some(existing) = guard.weaves.get_mut(&wid) {
        let needs_relaunch = existing.is_paused
            || existing
                .task_handle
                .as_ref()
                .is_none_or(|t| !matches!(t, Item::Task(tp) if tp.status_str() == "running"))
            || persisted_battery_program_is_stale(&build_weave_spec_from_instance(existing));
        let was_hidden = existing.is_hidden;
        if !needs_relaunch {
            if was_hidden {
                existing.is_hidden = false;
                sync_weave_notify_summary(existing, &guard.category_defaults);
                if keys.provisioned {
                    queue_weave_persist(keys, guard, &wid, pending_writes);
                }
                if !touched_weaves.contains(&wid) {
                    touched_weaves.push(wid.clone());
                }
            }
            if settings_dirty && keys.provisioned {
                let s_item = build_settings_item(
                    &guard.shipping_address,
                    &guard.saved_relays,
                    &guard.seeded_batteries,
                );
                queue_role_write(keys, guard, "settings", s_item, pending_writes);
            }
            return Ok(wid);
        }
    }

    let spec_item = build_battery_spec_item(tpl);
    let anchor_keys_opt = resolve_anchor_keys(guard, keys);
    let peer_assoc = guard.peer_assoc.clone();
    let weave_dict = guard.weave_dict.clone();
    queue_pending_custom_weave_launch(
        deferred_launches,
        PendingCustomWeaveLaunch {
            wid: wid.clone(),
            spec_item,
            peer_assoc,
            weave_dict,
            effective_owner_root: keys.provisioned.then(|| keys.root_address.clone()),
            anchor_keys_opt,
            is_hidden: false,
            linked_local_roots: Vec::new(),
            battery_id: Some(tpl.battery_id.clone()),
            preserve_existing_items: false,
            persist_weave: true,
            persist_settings: settings_dirty,
            register_role_output: true,
        },
    );
    Ok(wid)
}

pub(crate) fn seed_default_batteries_deferred(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) {
    let mut settings_dirty = false;
    for tpl in load_battery_templates() {
        if !tpl.default_enabled {
            continue;
        }
        if guard.seeded_batteries.contains(&tpl.battery_id) {
            continue;
        }
        guard.seeded_batteries.push(tpl.battery_id.clone());
        settings_dirty = true;
        if guard.weaves.contains_key(&tpl.weave_id) || guard.archived_weaves.contains(&tpl.weave_id)
        {
            continue;
        }
        let spec_item = build_battery_spec_item(tpl);
        let anchor_keys_opt = resolve_anchor_keys(guard, keys);
        let peer_assoc = guard.peer_assoc.clone();
        let weave_dict = guard.weave_dict.clone();
        queue_pending_custom_weave_launch(
            deferred_launches,
            PendingCustomWeaveLaunch {
                wid: tpl.weave_id.clone(),
                spec_item,
                peer_assoc,
                weave_dict,
                effective_owner_root: keys.provisioned.then(|| keys.root_address.clone()),
                anchor_keys_opt,
                is_hidden: false,
                linked_local_roots: Vec::new(),
                battery_id: Some(tpl.battery_id.clone()),
                preserve_existing_items: false,
                persist_weave: true,
                persist_settings: false,
                register_role_output: true,
            },
        );
    }
    if settings_dirty && keys.provisioned {
        let s_item = build_settings_item(
            &guard.shipping_address,
            &guard.saved_relays,
            &guard.seeded_batteries,
        );
        queue_role_write(keys, guard, "settings", s_item, pending_writes);
    }
}

pub(crate) fn seed_default_batteries_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    display_pumps: &mut Vec<(String, flume::Receiver<Item>)>,
    touched_weaves: &mut Vec<String>,
) {
    let mut deferred = Vec::new();
    seed_default_batteries_deferred(keys, guard, pending_writes, &mut deferred);
    for pending in deferred {
        if let Ok(launched) = execute_pending_custom_weave_launch_sync(db_path, pending) {
            let _ = commit_launched_custom_weave_locked(
                keys,
                guard,
                launched,
                pending_writes,
                display_pumps,
                touched_weaves,
            );
        }
    }
}

pub(crate) fn build_starter_weaves_list(guard: &SessionInner) -> Vec<StarterWeaveInfo> {
    load_battery_templates()
        .iter()
        .map(|tpl| StarterWeaveInfo {
            battery_id: tpl.battery_id.clone(),
            weave_id: tpl.weave_id.clone(),
            title: tpl.title.clone(),
            icon: tpl.icon.clone(),
            description: tpl.description.clone(),
            default_enabled: tpl.default_enabled,
            installed: guard.weaves.contains_key(&tpl.weave_id),
            program_source: tpl.program_source.clone(),
        })
        .collect()
}

pub(crate) fn pause_weave_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    query: &str,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    touched_weaves: &mut Vec<String>,
) -> Result<String, String> {
    let wid = lookup_weave_id_flexible(&guard.weaves, query)
        .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
    if wid == "workspace"
        || guard
            .weaves
            .get(&wid)
            .is_some_and(|w| w.kind == WeaveKind::Workspace)
    {
        return Err("Personal Workspace cannot be paused.".to_string());
    }
    if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
        ah.abort();
    }
    let cat_defaults = guard.category_defaults.clone();
    let mut paused_inst_opt = guard.weaves.remove(&wid);
    if let Some(ref mut w) = paused_inst_opt {
        w.is_paused = true;
        if let Some(Item::Task(t)) = w.task_handle.take() {
            t.halt();
        }
        for (_, ah) in w.watched_inputs.drain() {
            ah.abort();
        }
        release_weave_dynamic_streams_locked(w, guard);
        w.summary.source_count = w.input_caps.len() as u32;
        sync_weave_notify_summary(w, &cat_defaults);
    }
    if let Some(w) = paused_inst_opt {
        guard.weaves.insert(wid.clone(), w);
    }
    if keys.provisioned {
        queue_weave_persist(keys, guard, &wid, pending_writes);
    }
    if !touched_weaves.contains(&wid) {
        touched_weaves.push(wid.clone());
    }
    Ok(wid)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn resume_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    query: &str,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    _display_pumps: &mut Vec<(String, flume::Receiver<Item>)>,
    new_watchers: &mut Vec<(String, StreamReadCap, u64)>,
    touched_weaves: &mut Vec<String>,
    deferred_launches: &mut Vec<PendingCustomWeaveLaunch>,
) -> Result<String, String> {
    let wid = lookup_weave_id_flexible(&guard.weaves, query)
        .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
    let Some((kind, already_running_custom, spec_item, w_owner_opt, old_state)) =
        guard.weaves.get(&wid).map(|w| {
            let running_custom = !w.is_paused
                && w.task_handle
                    .as_ref()
                    .is_some_and(|t| matches!(t, Item::Task(tp) if tp.status_str() == "running"));
            let spec = if w.kind == WeaveKind::Custom {
                Some(build_weave_spec_from_instance(w))
            } else {
                None
            };
            let saved = (
                w.items.clone(),
                w.seen_msg_ids.clone(),
                w.explicit_notify_policy.clone(),
                w.is_hidden,
                w.battery_id.clone(),
            );
            (w.kind, running_custom, spec, w.owner_root.clone(), saved)
        })
    else {
        return Err(format!("Unknown weave: \"{query}\""));
    };

    match kind {
        WeaveKind::Workspace => Ok(wid),
        WeaveKind::Custom => {
            if already_running_custom {
                return Ok(wid);
            }
            let spec_item = spec_item
                .ok_or_else(|| format!("Custom weave \"{wid}\" has no spec to relaunch."))?;
            let anchor_keys_opt = resolve_anchor_keys(guard, keys);
            let peer_assoc = guard.peer_assoc.clone();
            let weave_dict = guard.weave_dict.clone();
            let (_, _, _, old_hidden, old_battery) = old_state;
            let eff_owner = w_owner_opt
                .or_else(|| keys.provisioned.then(|| keys.root_address.clone()));
            queue_pending_custom_weave_launch(
                deferred_launches,
                PendingCustomWeaveLaunch {
                    wid: wid.clone(),
                    spec_item,
                    peer_assoc,
                    weave_dict,
                    effective_owner_root: eff_owner,
                    anchor_keys_opt,
                    is_hidden: old_hidden,
                    linked_local_roots: Vec::new(),
                    battery_id: old_battery,
                    preserve_existing_items: true,
                    persist_weave: true,
                    persist_settings: false,
                    register_role_output: true,
                },
            );
            Ok(wid)
        }
        WeaveKind::Peer | WeaveKind::Group => {
            let owner_keys = w_owner_opt
                .as_deref()
                .and_then(|r| guard.personas_keys.get(r).cloned())
                .unwrap_or_else(|| keys.clone());
            let owner_role_caps = guard
                .persona_role_caps
                .get(&owner_keys.root_address)
                .unwrap_or(&guard.role_caps);
            let contacts_sids = owner_keys.all_contacts_stream_ids(owner_role_caps);
            let cat_defaults = guard.category_defaults.clone();
            let owner_root_str = owner_keys.root_address.clone();
            let (pending_links, pending_auto) = {
                let SessionInner {
                    ref mut weaves,
                    ref contacts,
                    ref persona_contacts,
                    ref mut pending_intros,
                    ref mut pending_intro_dh,
                    ref mut pending_intro_rv,
                    ref mut pending_intro_slots,
                    ref mut intro_statuses,
                    ..
                } = *guard;
                let owner_contacts = persona_contacts.get(&owner_root_str).unwrap_or(contacts);
                let w = weaves.get_mut(&wid).unwrap();
                w.is_paused = false;
                sync_weave_notify_summary(w, &cat_defaults);
                let (ws, links, autos) = if kind == WeaveKind::Peer {
                    let mut ictx = HydrateIntroContext {
                        self_root: &owner_keys.root_address,
                        self_dh_sk: &owner_keys.dh_secret,
                        contacts_sids,
                        contacts: owner_contacts,
                        pending_intros,
                        pending_intro_dh,
                        pending_intro_rv,
                        pending_intro_slots,
                        intro_statuses,
                        pending_links: Vec::new(),
                        pending_auto_intros: Vec::new(),
                    };
                    let ws = hydrate_weave_inputs_sync(db_path, w, Some(&mut ictx));
                    (ws, ictx.pending_links, ictx.pending_auto_intros)
                } else {
                    (
                        hydrate_weave_inputs_sync(db_path, w, None),
                        Vec::new(),
                        Vec::new(),
                    )
                };
                for (c, f) in ws {
                    new_watchers.push((wid.clone(), c, f));
                }
                (links, autos)
            };
            queue_verified_links_locked(db_path, &owner_keys, guard, pending_links, pending_writes);
            let auto_added = queue_auto_intros_locked(
                db_path,
                &owner_keys,
                guard,
                pending_auto,
                pending_writes,
                new_watchers,
            );
            for (awid, iwid, _) in auto_added {
                if !touched_weaves.contains(&awid) {
                    touched_weaves.push(awid);
                }
                if guard.weaves.contains_key(&iwid) && !touched_weaves.contains(&iwid) {
                    touched_weaves.push(iwid);
                }
            }
            if owner_keys.provisioned {
                queue_weave_persist(&owner_keys, guard, &wid, pending_writes);
            }
            if !touched_weaves.contains(&wid) {
                touched_weaves.push(wid.clone());
            }
            Ok(wid)
        }
    }
}

pub(crate) fn set_weave_hidden_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    query: &str,
    hidden: bool,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    touched_weaves: &mut Vec<String>,
) -> Result<String, String> {
    let wid = lookup_weave_id_flexible(&guard.weaves, query)
        .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
    if hidden
        && (wid == "workspace"
            || guard
                .weaves
                .get(&wid)
                .is_some_and(|w| w.kind == WeaveKind::Workspace))
    {
        return Err("Personal Workspace cannot be hidden.".to_string());
    }
    let cat_defaults = guard.category_defaults.clone();
    if let Some(w) = guard.weaves.get_mut(&wid) {
        w.is_hidden = hidden;
        sync_weave_notify_summary(w, &cat_defaults);
    }
    if keys.provisioned {
        queue_weave_persist(keys, guard, &wid, pending_writes);
    }
    if !touched_weaves.contains(&wid) {
        touched_weaves.push(wid.clone());
    }
    Ok(wid)
}

pub(crate) fn delete_weave_locked(
    keys: &NodeKeys,
    guard: &mut SessionInner,
    query: &str,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
    touched_weaves: &mut Vec<String>,
    prefs_dirty: &mut bool,
) -> Result<String, String> {
    let wid = lookup_weave_id_flexible(&guard.weaves, query)
        .ok_or_else(|| format!("Unknown weave: \"{query}\""))?;
    if wid == "workspace"
        || guard
            .weaves
            .get(&wid)
            .is_some_and(|w| w.kind == WeaveKind::Workspace)
    {
        return Err("Personal Workspace cannot be deleted.".to_string());
    }
    if let Some(ah) = guard.watched_local_inputs.remove(&wid) {
        ah.abort();
    }
    let Some(mut removed) = guard.weaves.remove(&wid) else {
        return Err(format!("Unknown weave: \"{query}\""));
    };
    guard.weave_order.retain(|id| id != &wid);
    guard.archived_weaves.insert(wid.clone());
    if guard.persisted_weave_policies.remove(&wid).is_some() {
        *prefs_dirty = true;
    }
    for (_, ah) in removed.watched_inputs.drain() {
        ah.abort();
    }
    release_weave_dynamic_streams_locked(&mut removed, guard);
    if let Some(Item::Task(t)) = removed.task_handle.take() {
        t.halt();
    }
    if keys.provisioned {
        let arch_item = build_archived_weave_item(&removed);
        queue_role_write(keys, guard, "weaves", arch_item, pending_writes);
    }
    drop(removed);
    if !touched_weaves.contains(&wid) {
        touched_weaves.push(wid.clone());
    }
    Ok(wid)
}
#[allow(clippy::too_many_arguments)]
pub(crate) fn ensure_peer_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    remote_root_addr: &str,
    remote_name: &str,
    remote_dh_pk: &[u8],
    remote_author_pk: Option<&[u8]>,
    explicit_provenance: Option<&str>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> (String, bool, Vec<(String, StreamReadCap, u64)>) {
    let weave_id = peer_weave_id_for_persona(keys.persona_index, &keys.root_address, remote_root_addr);
    let display_name = remote_name.to_string();
    let provenance = explicit_provenance
        .map(str::to_string)
        .unwrap_or_else(|| "E2EE P2P Peer".to_string());

    let (contact_out_opt, contact_in_opt, contact_rv_opt, remote_slots) = {
        let c_opt = guard
            .persona_contacts
            .get(&keys.root_address)
            .and_then(|m| m.get(remote_root_addr))
            .or_else(|| guard.contacts.get(remote_root_addr));
        let w_opt = guard.weaves.get(&weave_id);
        let out_s = c_opt
            .and_then(|c| c.dm_out_secret)
            .or_else(|| w_opt.and_then(|w| w.dm_out_secret));
        let in_s = c_opt
            .and_then(|c| c.dm_in_secret)
            .or_else(|| w_opt.and_then(|w| w.dm_in_secret));
        let rv_t = c_opt
            .and_then(|c| c.intro_rv_token)
            .or_else(|| w_opt.and_then(|w| w.intro_rv_token));
        let slots = c_opt
            .map(|c| c.known_device_slots.clone())
            .unwrap_or_default();
        (out_s, in_s, rv_t, slots)
    };
    let my_dm_out_sec = contact_out_opt.unwrap_or_else(|| {
        let generated = seed::os_csprng_32()
            .map(|z| *z)
            .unwrap_or_else(|_| {
                hkdf_derive_32(
                    &keys.dh_secret,
                    b"subverse-dm-out-fallback-v2",
                    remote_root_addr.as_bytes(),
                )
            });
        let mut updated_contact = None;
        if let Some(c) = guard
            .persona_contacts
            .entry(keys.root_address.clone())
            .or_default()
            .get_mut(remote_root_addr)
        {
            c.dm_out_secret = Some(generated);
            updated_contact = Some(c.clone());
        }
        if keys.root_address == guard.active_root_address {
            if let Some(c) = guard.contacts.get_mut(remote_root_addr) {
                c.dm_out_secret = Some(generated);
                if updated_contact.is_none() {
                    updated_contact = Some(c.clone());
                }
            }
        }
        if let Some(c) = updated_contact {
            if keys.provisioned {
                queue_role_write(
                    keys,
                    guard,
                    "contacts",
                    build_peer_contact_item(&c),
                    pending_writes,
                );
            }
        }
        generated
    });

    let my_out_cap = keys.derive_my_dm_out_cap(remote_root_addr, &my_dm_out_sec);
    let my_own_reads: Vec<StreamReadCap> = keys
        .known_device_slots
        .iter()
        .map(|slot| keys.derive_my_dm_read_cap_for_slot(remote_root_addr, &my_dm_out_sec, slot))
        .collect();
    let mut peer_in_caps: Vec<StreamReadCap> = Vec::new();
    if let Some(ref in_sec) = contact_in_opt {
        for slot in &remote_slots {
            let cap = keys.derive_peer_in_cap_for_slot(
                remote_root_addr,
                in_sec,
                remote_author_pk,
                Some(slot),
            );
            if !peer_in_caps.iter().any(|x| x.stream_id == cap.stream_id) {
                peer_in_caps.push(cap);
            }
        }
    }
    let owner_role_caps = guard
        .persona_role_caps
        .get(&keys.root_address)
        .unwrap_or(&guard.role_caps);
    let contacts_sids = keys.all_contacts_stream_ids(owner_role_caps);

    if guard.weaves.contains_key(&weave_id) {
        let changed = {
            let SessionInner {
                ref mut weaves,
                ref mut handoff_labels,
                ..
            } = *guard;
            let existing = weaves.get_mut(&weave_id).unwrap();
            let mut ch = false;
            if existing.owner_root.as_deref() != Some(keys.root_address.as_str()) {
                existing.owner_root = Some(keys.root_address.clone());
                ch = true;
            }
            if existing.summary.is_anonymous != keys.is_anonymous {
                existing.summary.is_anonymous = keys.is_anonymous;
                ch = true;
            }
            if existing.summary.title != display_name {
                existing.summary.title = display_name.clone();
                ch = true;
            }
            if explicit_provenance.is_some() && existing.summary.provenance != provenance {
                existing.summary.provenance = provenance.clone();
                ch = true;
            }
            if existing.peer_root.as_deref() != Some(remote_root_addr) {
                existing.peer_root = Some(remote_root_addr.to_string());
                existing.summary.peer_root_address = Some(remote_root_addr.to_string());
                ch = true;
            }
            if existing.peer_dh_pub.as_deref() != Some(remote_dh_pk)
                || existing.peer_author_pk.as_deref() != remote_author_pk
            {
                existing.peer_dh_pub = Some(remote_dh_pk.to_vec());
                existing.peer_author_pk = remote_author_pk.map(|b| b.to_vec());
                ch = true;
            }
            if existing.dm_out_secret != Some(my_dm_out_sec) {
                existing.dm_out_secret = Some(my_dm_out_sec);
                ch = true;
            }
            if contact_in_opt.is_some() && existing.dm_in_secret != contact_in_opt {
                existing.dm_in_secret = contact_in_opt;
                ch = true;
            }
            if contact_rv_opt.is_some() && existing.intro_rv_token != contact_rv_opt {
                existing.intro_rv_token = contact_rv_opt;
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
            for cap in &existing.input_caps {
                grant_stream_to_persona(db_path, &keys.root_address, &cap.stream_id);
            }
            for ocap in &existing.output_caps {
                grant_stream_to_persona(db_path, &keys.root_address, &ocap.stream_id);
            }
            if let Some(ref pipe) = existing.local_input_pipe {
                handoff_labels.insert(pipe.id, display_name);
            }
            ch
        };
        let (mut watchers, pending_links, pending_autos): (
            Vec<(String, StreamReadCap, u64)>,
            Vec<(String, String, i64)>,
            Vec<PendingAutoIntro>,
        ) = {
            let SessionInner {
                ref mut weaves,
                ref contacts,
                ref persona_contacts,
                ref mut pending_intros,
                ref mut pending_intro_dh,
                ref mut pending_intro_rv,
                ref mut pending_intro_slots,
                ref mut intro_statuses,
                ..
            } = *guard;
            let owner_contacts = persona_contacts.get(&keys.root_address).unwrap_or(contacts);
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
                    contacts: owner_contacts,
                    pending_intros,
                    pending_intro_dh,
                    pending_intro_rv,
                    pending_intro_slots,
                    intro_statuses,
                    pending_links: Vec::new(),
                    pending_auto_intros: Vec::new(),
                };
                let ws = hydrate_weave_inputs_sync(db_path, existing, Some(&mut ictx))
                    .into_iter()
                    .map(|(c, f)| (weave_id.clone(), c, f))
                    .collect();
                (ws, ictx.pending_links, ictx.pending_auto_intros)
            } else {
                (Vec::new(), Vec::new(), Vec::new())
            }
        };
        queue_verified_links_locked(db_path, keys, guard, pending_links, pending_writes);
        if !pending_autos.is_empty() {
            let _ = queue_auto_intros_locked(
                db_path,
                keys,
                guard,
                pending_autos,
                pending_writes,
                &mut watchers,
            );
        }
        if changed {
            queue_weave_persist(keys, guard, &weave_id, pending_writes);
        }
        return (weave_id, changed, watchers);
    }

    let _ = register_write_cap_in_store(db_path, &my_out_cap);
    grant_stream_to_persona(db_path, &keys.root_address, &my_out_cap.stream_id);
    let mut input_caps = vec![my_out_cap.to_read_cap()];
    for sr in my_own_reads {
        grant_stream_to_persona(db_path, &keys.root_address, &sr.stream_id);
        if !input_caps.iter().any(|c| c.stream_id == sr.stream_id) {
            input_caps.push(sr);
        }
    }
    for pic in peer_in_caps {
        let _ = register_read_cap_in_store(db_path, &pic);
        grant_stream_to_persona(db_path, &keys.root_address, &pic.stream_id);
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
            peer_root_address: Some(remote_root_addr.to_string()),
            has_local_input: true,
            is_anonymous: keys.is_anonymous,
            provenance,
            preview: "Connected via Subverse P2P".to_string(),
            source_count: input_caps.len() as u32,
            output_count: 1,
            is_running: true,
            is_paused: false,
            is_hidden: false,
            is_deletable: true,
            battery_id: None,
            category: WeaveCategory::Dm,
            notify_predicate: "[all]".to_string(),
            notify_inherited: true,
            is_muted: false,
            last_notify_error: None,
        },
        kind: WeaveKind::Peer,
        category: WeaveCategory::Dm,
        is_paused: false,
        is_hidden: false,
        battery_id: None,
        explicit_notify_policy: explicit_policy,
        last_notify_error: None,
        room_id: None,
        peer_root: Some(remote_root_addr.to_string()),
        publisher_root: None,
        peer_dh_pub: Some(remote_dh_pk.to_vec()),
        peer_author_pk: remote_author_pk.map(|b| b.to_vec()),
        dm_out_secret: Some(my_dm_out_sec),
        dm_in_secret: contact_in_opt,
        intro_rv_token: contact_rv_opt,
        input_caps,
        output_caps: vec![my_out_cap],
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(default_chat_weaver_program()),
        program_source: Some(
            ";; E2EE 1:1 Peer weave\n;; inputs: [my_out_stream ...slots peer_in_streams]\n;; outputs: [my_out_stream]\n;; local-input: enabled"
                .to_string(),
        ),
        inline_module: None,
        declared_schemas: Vec::new(),
        intro_note: None,
        items: Vec::new(),
        local_input_pipe: Some(dm_pipe),
        local_input_rx: Some(dm_rx),
        wrap_local_input: false,
        role_output: None,
        task_handle: None,
        citation_prefix: None,
        owner_root: Some(keys.root_address.clone()),
        linked_local_roots: Vec::new(),
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: Default::default(),
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let (mut watchers, pending_links, pending_autos): (
        Vec<(String, StreamReadCap, u64)>,
        Vec<(String, String, i64)>,
        Vec<PendingAutoIntro>,
    ) = {
        let SessionInner {
            ref contacts,
            ref persona_contacts,
            ref mut pending_intros,
            ref mut pending_intro_dh,
            ref mut pending_intro_rv,
            ref mut pending_intro_slots,
            ref mut intro_statuses,
            ..
        } = *guard;
        let owner_contacts = persona_contacts.get(&keys.root_address).unwrap_or(contacts);
        let mut ictx = HydrateIntroContext {
            self_root: &keys.root_address,
            self_dh_sk: &keys.dh_secret,
            contacts_sids,
            contacts: owner_contacts,
            pending_intros,
            pending_intro_dh,
            pending_intro_rv,
            pending_intro_slots,
            intro_statuses,
            pending_links: Vec::new(),
            pending_auto_intros: Vec::new(),
        };
        let ws = hydrate_weave_inputs_sync(db_path, &mut inst, Some(&mut ictx))
            .into_iter()
            .map(|(c, f)| (weave_id.clone(), c, f))
            .collect();
        (ws, ictx.pending_links, ictx.pending_auto_intros)
    };
    guard.archived_weaves.remove(&weave_id);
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
    if !pending_autos.is_empty() {
        let _ = queue_auto_intros_locked(
            db_path,
            keys,
            guard,
            pending_autos,
            pending_writes,
            &mut watchers,
        );
    }
    queue_weave_persist(keys, guard, &weave_id, pending_writes);
    (weave_id, true, watchers)
}

pub(crate) fn ensure_group_weave_locked(
    db_path: &Path,
    keys: &NodeKeys,
    guard: &mut SessionInner,
    raw_room: &str,
    peer_room_cap: Option<&StreamReadCap>,
    pending_writes: &mut Vec<(StreamWriteCap, Vec<Item>)>,
) -> (String, Handoff<Item>, bool, bool, Vec<(String, StreamReadCap, u64)>) {
    let (base_wid, title, glyph) = parse_room_slug(raw_room);
    let existing_for_persona = guard
        .weaves
        .iter()
        .find(|(_, w)| {
            w.kind == WeaveKind::Group
                && w.room_id.as_deref() == Some(base_wid.as_str())
                && w.owner_root.as_deref() == Some(keys.root_address.as_str())
        })
        .map(|(id, _)| id.clone());
    let weave_id = if let Some(found) = existing_for_persona {
        found
    } else if let Some(ex) = guard.weaves.get(&base_wid) {
        if ex.owner_root.as_deref() == Some(keys.root_address.as_str()) {
            base_wid.clone()
        } else {
            format!(
                "{base_wid}:as:{}",
                &keys.root_address[..8.min(keys.root_address.len())]
            )
        }
    } else {
        base_wid.clone()
    };

    if let Some(existing) = guard.weaves.get_mut(&weave_id) {
        let mut cap_added = false;
        let rkey = existing.room_id.as_deref().unwrap_or(&base_wid);
        for slot in &keys.known_device_slots {
            let sread = keys.derive_group_read_cap_for_slot(rkey, slot);
            grant_stream_to_persona(db_path, &keys.root_address, &sread.stream_id);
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
            grant_stream_to_persona(db_path, &keys.root_address, &rcap.stream_id);
            if !existing
                .input_caps
                .iter()
                .any(|c| c.stream_id == rcap.stream_id)
            {
                existing.input_caps.push(rcap.clone());
                cap_added = true;
            }
        }
        for ocap in &existing.output_caps {
            grant_stream_to_persona(db_path, &keys.root_address, &ocap.stream_id);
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

    let my_room_cap = keys.derive_group_room_cap(&base_wid);
    let _ = register_write_cap_in_store(db_path, &my_room_cap);
    grant_stream_to_persona(db_path, &keys.root_address, &my_room_cap.stream_id);
    let mut input_caps = vec![my_room_cap.to_read_cap()];
    for slot in &keys.known_device_slots {
        let sread = keys.derive_group_read_cap_for_slot(&base_wid, slot);
        grant_stream_to_persona(db_path, &keys.root_address, &sread.stream_id);
        if !input_caps.iter().any(|c| c.stream_id == sread.stream_id) {
            input_caps.push(sread);
        }
    }
    if let Some(rcap) = peer_room_cap {
        grant_stream_to_persona(db_path, &keys.root_address, &rcap.stream_id);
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
            peer_root_address: None,
            has_local_input: true,
            is_anonymous: keys.is_anonymous,
            provenance: "Live Mesh Group Room · Explicit capability group weave".to_string(),
            preview: "Mesh group room ready".to_string(),
            source_count: input_caps.len() as u32,
            output_count: 1,
            is_running: true,
            is_paused: false,
            is_hidden: false,
            is_deletable: true,
            battery_id: None,
            category: WeaveCategory::Group,
            notify_predicate: "[all]".to_string(),
            notify_inherited: true,
            is_muted: false,
            last_notify_error: None,
        },
        kind: WeaveKind::Group,
        category: WeaveCategory::Group,
        is_paused: false,
        is_hidden: false,
        battery_id: None,
        explicit_notify_policy: explicit_policy,
        last_notify_error: None,
        room_id: Some(base_wid),
        peer_root: None,
        publisher_root: None,
        peer_dh_pub: None,
        peer_author_pk: None,
        dm_out_secret: None,
        dm_in_secret: None,
        intro_rv_token: None,
        input_caps,
        output_caps: vec![my_room_cap],
        watched_inputs: HashMap::new(),
        seen_msg_ids: HashSet::new(),
        program_item: Some(default_chat_weaver_program()),
        program_source: Some(
            ";; Persistent mesh group weave\n;; inputs: [my_room_stream ...peers]\n;; outputs: [my_room_stream]\n;; local-input: enabled"
                .to_string(),
        ),
        inline_module: None,
        declared_schemas: Vec::new(),
        intro_note: None,
        items: Vec::new(),
        local_input_pipe: Some(pipe.clone()),
        local_input_rx: Some(rx),
        wrap_local_input: false,
        role_output: None,
        task_handle: None,
        citation_prefix: None,
        owner_root: Some(keys.root_address.clone()),
        linked_local_roots: Vec::new(),
        focus_id: None,
        scope_modes: HashMap::new(),
        snippet_bases: HashMap::new(),
        snippet_logs: HashMap::new(),
        dyn_ctl: Default::default(),
    };
    sync_weave_notify_summary(&mut inst, &guard.category_defaults);
    let watchers: Vec<(String, StreamReadCap, u64)> =
        hydrate_weave_inputs_sync(db_path, &mut inst, None)
            .into_iter()
            .map(|(c, f)| (weave_id.clone(), c, f))
            .collect();
    guard.archived_weaves.remove(&weave_id);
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

pub(crate) fn lookup_weave_id_flexible(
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
impl WeaveInstance {
    pub(crate) fn preview_update(&mut self, text: &str) {
        let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            return;
        }
        let mut chars = collapsed.chars();
        let head: String = chars.by_ref().take(80).collect();
        self.summary.preview = if chars.next().is_some() {
            format!("{head}…")
        } else {
            head
        };
    }
}

