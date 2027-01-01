#[allow(unused_imports)]
use crate::*;

use std::future::Future;
use std::ops::Index;
use std::sync::Weak;

pub(crate) static AXIOM_NODE: Builtin = Builtin {
    f: &axiom_node,
    name: "node",
};

pub(crate) static AXIOM_WEAVE_NODE: Builtin = Builtin {
    f: &axiom_weave_node,
    name: "node",
};

pub(crate) static SUBVERSE_AXIOMS: &[(&'static str, &'static Builtin)] = &[("node", &AXIOM_NODE)];

pub(crate) fn axiom_node(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "node", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let cap = node.inner.lock().unwrap().node_cap_assoc.clone();
    match cap {
        Some(item) => env.stack.push_front(item),
        None => subverse_axiom_err(
            env,
            "node",
            Vec::new(),
            "Subverse node capability pipes are not initialized.",
        ),
    }
    StepResult::Done
}

pub(crate) fn axiom_weave_node(env: &mut Environment) -> StepResult {
    let node = match lookup_current_node() {
        Ok(n) => n,
        Err(msg) => {
            subverse_axiom_err(env, "node", Vec::new(), &msg);
            return StepResult::Done;
        }
    };
    let (base_cap, weave_ctl_opt) = {
        let g = node.inner.lock().unwrap();
        let ctl = g.weaves.values().find_map(|w| {
            let tns = w.dyn_ctl.tag_ns?;
            if env.dictionary.modules.contains(&tns) {
                w.dyn_ctl.internal_control_assoc.clone()
            } else {
                None
            }
        });
        (g.weave_node_cap_assoc.clone(), ctl)
    };
    match base_cap {
        Some(item) => {
            let out = if let Some(ctl) = weave_ctl_opt {
                if let Some(mut entries) = extract_assoc_entries(&item) {
                    entries.insert("weave".to_string(), ctl);
                    assoc::Association::derive_iter(
                        entries
                            .into_iter()
                            .map(|(k, v)| (key_item_from_str(&k), v)),
                    )
                    .fit()
                } else {
                    item
                }
            } else {
                item
            };
            env.stack.push_front(out);
        }
        None => subverse_axiom_err(
            env,
            "node",
            Vec::new(),
            "Subverse weave capability pipes are not initialized.",
        ),
    }
    StepResult::Done
}

fn node_error_item(op: &str, msg: impl Into<String>) -> Item {
    assoc::Association::derive_iter([
        (fit!("type"), fit!("Error")),
        (fit!("op"), op.to_string().fit()),
        (fit!("message"), msg.into().fit()),
    ])
    .fit()
}

fn extract_pipe_request(raw: Item) -> (Item, Option<flume::Sender<Item>>) {
    if let Some(entries) = extract_assoc_entries(&raw) {
        if let Some(Item::Handoff(h)) = entries.get("reply") {
            let arg = entries.get("arg").cloned().unwrap_or(Item::Nothing);
            return (arg, h.sender.clone());
        }
    }
    (raw, None)
}

fn assoc_from_pairs(pairs: Vec<(&str, Item)>) -> Item {
    assoc::Association::derive_iter(
        pairs
            .into_iter()
            .map(|(k, v)| (key_item_from_str(k), v)),
    )
    .fit()
}

fn push_delegated_auth_opts(keys: &NodeKeys, pairs: &mut Vec<(assoc::KeyItem, Item)>) -> bool {
    if keys.deleg_lock_edn.is_empty() || keys.deleg_signer_edn.is_empty() {
        return false;
    }
    if let (Some(l), Some(s)) = (
        serialize::parse(keys.deleg_lock_edn.clone())
            .ok()
            .and_then(|mut x| x.pop_front()),
        serialize::parse(keys.deleg_signer_edn.clone())
            .ok()
            .and_then(|mut x| x.pop_front()),
    ) {
        pairs.push((fit!("lock"), l));
        pairs.push((fit!("signer"), s));
        pairs.push((fit!("script-hash"), keys.root_id_bytes.to_vec().fit()));
        pairs.push((fit!("root-id"), keys.root_id_bytes.to_vec().fit()));
        return true;
    }
    false
}

fn extract_pair_arg(
    arg: Item,
    op: &str,
    keys_a: &[&str],
    keys_b: &[&str],
) -> Result<(Item, Item), String> {
    if let Some(entries) = extract_assoc_entries(&arg) {
        let a = keys_a
            .iter()
            .find_map(|k| entries.get(*k).cloned())
            .ok_or_else(|| format!("{op} assoc requires [{} ...]", keys_a[0]))?;
        let b = keys_b
            .iter()
            .find_map(|k| entries.get(*k).cloned())
            .ok_or_else(|| format!("{op} assoc requires [{} ...]", keys_b[0]))?;
        return Ok((a, b));
    }
    if let Item::List(l) = arg {
        if l.len() == 2 {
            return Ok((l.index(0).clone(), l.index(1).clone()));
        }
    }
    Err(format!(
        "{op} expects [{} {}] or [[{} ...] [{} ...]].",
        keys_a[0], keys_b[0], keys_a[0], keys_b[0]
    ))
}

fn spawn_single_pipe<F, Fut>(
    node_weak: &Weak<SubverseNode>,
    aborts: &mut Vec<AbortHandle>,
    op: &'static str,
    handler: F,
) -> Item
where
    F: Fn(Arc<SubverseNode>, Item) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Item, String>> + Send + 'static,
{
    let (handoff, rx) = Handoff::unbounded_sink();
    let weak = node_weak.clone();
    let handler = Arc::new(handler);
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let Some(node) = weak.upgrade() else {
                break;
            };
            let (arg, reply_tx) = extract_pipe_request(raw);
            let h = handler.clone();
            TOKIO_RT.spawn(async move {
                let item = match h(node, arg).await {
                    Ok(v) => v,
                    Err(msg) => node_error_item(op, msg),
                };
                if let Some(tx) = reply_tx {
                    let _ = tx.send_async(item).await;
                }
            });
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

fn spawn_stream_pipe<F, Fut>(
    node_weak: &Weak<SubverseNode>,
    aborts: &mut Vec<AbortHandle>,
    op: &'static str,
    handler: F,
) -> Item
where
    F: Fn(Arc<SubverseNode>, Item) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Vec<Item>, String>> + Send + 'static,
{
    let (handoff, rx) = Handoff::unbounded_sink();
    let weak = node_weak.clone();
    let handler = Arc::new(handler);
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let Some(node) = weak.upgrade() else {
                break;
            };
            let (arg, reply_tx) = extract_pipe_request(raw);
            let h = handler.clone();
            TOKIO_RT.spawn(async move {
                match h(node, arg).await {
                    Ok(items) => {
                        if let Some(tx) = reply_tx {
                            for it in items {
                                if tx.send_async(it).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(msg) => {
                        if let Some(tx) = reply_tx {
                            let _ = tx.send_async(node_error_item(op, msg)).await;
                        }
                    }
                }
            });
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

pub(crate) fn spawn_node_actor(node: &Arc<SubverseNode>) -> (Item, Item, Vec<AbortHandle>) {
    let weak = Arc::downgrade(node);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let mut aborts: Vec<AbortHandle> = Vec::new();

    // --- streams ---
    let streams_open = spawn_single_pipe(&weak, &mut aborts, "streams/open", handle_streams_open);
    let streams_roles =
        spawn_single_pipe(&weak, &mut aborts, "streams/roles", handle_streams_roles);
    let streams_assoc = assoc_from_pairs(vec![("open", streams_open), ("roles", streams_roles)]);

    // --- follow ---
    let follow_pipe = spawn_single_pipe(&weak, &mut aborts, "follow", handle_follow);

    // --- weaves & weaves/jobs ---
    let weaves_list = spawn_stream_pipe(&weak, &mut aborts, "weaves/list", handle_weaves_list);
    let weaves_new = spawn_single_pipe(&weak, &mut aborts, "weaves/new", handle_weaves_new);
    let weaves_input = spawn_single_pipe(&weak, &mut aborts, "weaves/input", handle_weaves_input);
    let weaves_output =
        spawn_single_pipe(&weak, &mut aborts, "weaves/output", handle_weaves_output);
    let weaves_send = spawn_single_pipe(&weak, &mut aborts, "weaves/send", handle_weaves_send);
    let weaves_task = spawn_single_pipe(&weak, &mut aborts, "weaves/task", handle_weaves_task);
    let weaves_items = spawn_stream_pipe(&weak, &mut aborts, "weaves/items", handle_weaves_items);
    let weaves_scope = spawn_single_pipe(&weak, &mut aborts, "weaves/scope", handle_weaves_scope);
    let weaves_focus = spawn_single_pipe(&weak, &mut aborts, "weaves/focus", handle_weaves_focus);
    let weaves_wait = spawn_single_pipe(&weak, &mut aborts, "weaves/wait", handle_weaves_wait);
    let weaves_pause = spawn_single_pipe(&weak, &mut aborts, "weaves/pause", handle_weaves_pause);
    let weaves_resume =
        spawn_single_pipe(&weak, &mut aborts, "weaves/resume", handle_weaves_resume);
    let weaves_hide = spawn_single_pipe(&weak, &mut aborts, "weaves/hide", handle_weaves_hide);
    let weaves_show = spawn_single_pipe(&weak, &mut aborts, "weaves/show", handle_weaves_show);
    let weaves_delete =
        spawn_single_pipe(&weak, &mut aborts, "weaves/delete", handle_weaves_delete);
    let weaves_room = spawn_single_pipe(&weak, &mut aborts, "weaves/room", handle_weaves_room);
    let weaves_batteries = spawn_stream_pipe(
        &weak,
        &mut aborts,
        "weaves/batteries",
        handle_weaves_batteries,
    );
    let weaves_enable_battery = spawn_single_pipe(
        &weak,
        &mut aborts,
        "weaves/enable-battery",
        handle_weaves_enable_battery,
    );

    let weaves_control =
        spawn_single_pipe(&weak, &mut aborts, "weaves/control", handle_weaves_control);
    let weaves_inputs =
        spawn_single_pipe(&weak, &mut aborts, "weaves/inputs", handle_weaves_inputs);
    let weaves_add_input = spawn_single_pipe(
        &weak,
        &mut aborts,
        "weaves/add-input",
        handle_weaves_add_input,
    );
    let weaves_remove_input = spawn_single_pipe(
        &weak,
        &mut aborts,
        "weaves/remove-input",
        handle_weaves_remove_input,
    );

    let jobs_start = spawn_single_pipe(&weak, &mut aborts, "weaves/jobs/start", handle_jobs_start);
    let jobs_list = spawn_stream_pipe(&weak, &mut aborts, "weaves/jobs/list", handle_jobs_list);
    let jobs_stop = spawn_single_pipe(&weak, &mut aborts, "weaves/jobs/stop", handle_jobs_stop);
    let jobs_assoc = assoc_from_pairs(vec![
        ("start", jobs_start),
        ("list", jobs_list),
        ("stop", jobs_stop),
    ]);

    let weaves_assoc = assoc_from_pairs(vec![
        ("list", weaves_list),
        ("new", weaves_new),
        ("control", weaves_control),
        ("inputs", weaves_inputs),
        ("add-input", weaves_add_input),
        ("remove-input", weaves_remove_input),
        ("input", weaves_input),
        ("output", weaves_output),
        ("send", weaves_send),
        ("task", weaves_task),
        ("items", weaves_items),
        ("scope", weaves_scope),
        ("focus", weaves_focus),
        ("wait", weaves_wait),
        ("pause", weaves_pause),
        ("resume", weaves_resume),
        ("hide", weaves_hide),
        ("show", weaves_show),
        ("delete", weaves_delete),
        ("room", weaves_room),
        ("batteries", weaves_batteries),
        ("enable-battery", weaves_enable_battery),
        ("jobs", jobs_assoc),
    ]);

    // --- personas ---
    let personas_list =
        spawn_stream_pipe(&weak, &mut aborts, "personas/list", handle_personas_list);
    let personas_current = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/current",
        handle_personas_current,
    );
    let personas_new = spawn_single_pipe(&weak, &mut aborts, "personas/new", handle_personas_new);
    let personas_anon =
        spawn_single_pipe(&weak, &mut aborts, "personas/anon", handle_personas_anon);
    let personas_act_as = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/act-as",
        handle_personas_act_as,
    );
    let personas_profile = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/profile",
        handle_personas_profile,
    );
    let personas_unmask = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/unmask",
        handle_personas_unmask,
    );
    let personas_introduce = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/introduce",
        handle_personas_introduce,
    );
    let personas_enc_key = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/encryption-key",
        handle_personas_encryption_key,
    );
    let personas_shared_secret = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/shared-secret",
        handle_personas_shared_secret,
    );
    let personas_trust_scope = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/trust-scope",
        handle_personas_trust_scope,
    );
    let personas_link =
        spawn_single_pipe(&weak, &mut aborts, "personas/link", handle_personas_link);
    let personas_unlink = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/unlink",
        handle_personas_unlink,
    );
    let personas_resolve = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/resolve",
        handle_personas_resolve,
    );
    let personas_upgrade_hop1 = spawn_single_pipe(
        &weak,
        &mut aborts,
        "personas/upgrade-hop1",
        handle_personas_upgrade_hop1,
    );

    let personas_assoc = assoc_from_pairs(vec![
        ("list", personas_list),
        ("current", personas_current),
        ("new", personas_new),
        ("anon", personas_anon),
        ("act-as", personas_act_as),
        ("profile", personas_profile),
        ("unmask", personas_unmask),
        ("link", personas_link),
        ("unlink", personas_unlink),
        ("resolve", personas_resolve),
        ("introduce", personas_introduce),
        ("encryption-key", personas_enc_key),
        ("shared-secret", personas_shared_secret),
        ("trust-scope", personas_trust_scope.clone()),
        ("upgrade-hop1", personas_upgrade_hop1),
    ]);

    // --- notify (swap-semantic policy & category default pipes) ---
    let notify_policy =
        spawn_single_pipe(&weak, &mut aborts, "notify/policy", handle_notify_policy_swap);
    let notify_default = spawn_single_pipe(
        &weak,
        &mut aborts,
        "notify/default",
        handle_notify_default_swap,
    );
    let notify_assoc = assoc_from_pairs(vec![
        ("policy", notify_policy),
        ("default", notify_default),
    ]);

    // --- gc (periodic half-life mark-and-sweep GC + swap-semantic config pipes) ---
    let gc_now = spawn_single_pipe(&weak, &mut aborts, "gc/now", handle_gc_now);
    let gc_threshold =
        spawn_single_pipe(&weak, &mut aborts, "gc/threshold", handle_gc_threshold_swap);
    let gc_interval =
        spawn_single_pipe(&weak, &mut aborts, "gc/interval", handle_gc_interval_swap);
    let gc_space_pct =
        spawn_single_pipe(&weak, &mut aborts, "gc/space-pct", handle_gc_space_pct_swap);
    let gc_assoc = assoc_from_pairs(vec![
        ("now", gc_now),
        ("threshold", gc_threshold),
        ("interval", gc_interval),
        ("space-pct", gc_space_pct),
    ]);

    // --- os ---
    let os_open = spawn_single_pipe(&weak, &mut aborts, "os/open", handle_os_open);
    let os_contacts = spawn_os_watch_pipe(&weak, &mut aborts, OsDataDomain::Contacts);
    let os_calendar = spawn_os_watch_pipe(&weak, &mut aborts, OsDataDomain::Calendar);
    let os_location = spawn_os_location_pipe(&weak, &mut aborts);
    let os_share_location = spawn_single_pipe(
        &weak,
        &mut aborts,
        "os/share-location",
        handle_os_share_location,
    );
    let os_location_shares = spawn_single_pipe(
        &weak,
        &mut aborts,
        "os/location-shares",
        handle_os_location_shares,
    );
    let os_stop_location = spawn_single_pipe(
        &weak,
        &mut aborts,
        "os/stop-location",
        handle_os_stop_location,
    );
    let os_status = spawn_single_pipe(&weak, &mut aborts, "os/status", handle_os_status);
    let os_add_native =
        spawn_single_pipe(&weak, &mut aborts, "os/add-native", handle_os_add_native);
    let os_timezone = spawn_single_pipe(&weak, &mut aborts, "os/timezone", handle_os_timezone);
    let os_assoc = assoc_from_pairs(vec![
        ("open", os_open),
        ("contacts", os_contacts),
        ("calendar", os_calendar),
        ("location", os_location),
        ("share-location", os_share_location),
        ("location-shares", os_location_shares),
        ("stop-location", os_stop_location),
        ("status", os_status),
        ("add-native", os_add_native),
        ("timezone", os_timezone.clone()),
    ]);

    // --- backup ---
    let backup_offer = spawn_single_pipe(&weak, &mut aborts, "backup/offer", handle_backup_offer);
    let backup_accept =
        spawn_single_pipe(&weak, &mut aborts, "backup/accept", handle_backup_accept);
    let backup_status =
        spawn_single_pipe(&weak, &mut aborts, "backup/status", handle_backup_status);
    let backup_health =
        spawn_single_pipe(&weak, &mut aborts, "backup/health", handle_backup_health);
    let backup_sync = spawn_single_pipe(&weak, &mut aborts, "backup/sync", handle_backup_sync);
    let backup_assoc = assoc_from_pairs(vec![
        ("offer", backup_offer),
        ("accept", backup_accept),
        ("status", backup_status),
        ("health", backup_health),
        ("sync", backup_sync),
    ]);

    let full_node = assoc_from_pairs(vec![
        ("peer", peer_assoc.clone()),
        ("follow", follow_pipe),
        ("streams", streams_assoc),
        ("weaves", weaves_assoc),
        ("personas", personas_assoc),
        ("notify", notify_assoc),
        ("gc", gc_assoc),
        ("os", os_assoc),
        ("backup", backup_assoc),
    ]);

    // Read-only attenuated `node` for sandboxed weaves: only `peer`, `personas/trust-scope`, + `os/timezone`.
    let weave_personas = assoc_from_pairs(vec![("trust-scope", personas_trust_scope)]);
    let weave_os = assoc_from_pairs(vec![("timezone", os_timezone)]);
    let weave_node = assoc_from_pairs(vec![
        ("peer", peer_assoc),
        ("personas", weave_personas),
        ("os", weave_os),
    ]);

    (full_node, weave_node, aborts)
}

// ---------------------------------------------------------------------------
// Stream handlers
// ---------------------------------------------------------------------------

fn has_writable_keyring_in_store(db_path: &Path, stream_id: &str) -> bool {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return false;
    };
    let store = kcats_db::lock_shared_store(&shared);
    store
        .get_keyring(stream_id)
        .ok()
        .flatten()
        .is_some_and(|kr| {
            kr.signing_secret.is_some()
                || (kr.auth_script.is_some() && kr.signer_prog.is_some())
        })
}

pub(crate) fn resolve_persona_keys_from_entries(
    node: &Arc<SubverseNode>,
    entries: Option<&BTreeMap<String, Item>>,
    op: &str,
) -> Result<NodeKeys, String> {
    if let Some(addr) = entries
        .and_then(|e| {
            e.get("persona")
                .or_else(|| e.get("persona-address"))
                .or_else(|| e.get("persona_address"))
        })
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        let guard = node.inner.lock().unwrap();
        return guard
            .personas_keys
            .get(&addr)
            .cloned()
            .ok_or_else(|| format!("{op}: unknown persona '{addr}' on this node"));
    }
    Ok(node.keys_snapshot())
}

async fn open_public_profile_stream(
    node: &Arc<SubverseNode>,
    keys: &NodeKeys,
) -> Result<Item, String> {
    if !keys.provisioned || keys.device_slot_hex.is_empty() {
        return Err("Complete key setup before opening public stream.".to_string());
    }
    {
        let n = node.clone();
        let root = keys.root_address.clone();
        tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
            .await
            .map_err(|e| format!("task join error: {e}"))??;
    }
    let prof_sid = derive_profile_stream_id_for_slot(&keys.root_id_bytes, &keys.device_slot_hex);
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let meta: Item = assoc::Association::derive_iter([
        (fit!("type"), fit!("StreamMeta")),
        (fit!("title"), "Public Profile".to_string().fit()),
    ])
    .fit();
    let mut p_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), prof_sid.clone().fit()),
        (fit!("encrypted"), false.fit()),
        (fit!("share"), true.fit()),
        (fit!("provide"), true.fit()),
        (fit!("skip-unchanged"), true.fit()),
        (fit!("metadata"), meta),
    ];
    if !push_delegated_auth_opts(&keys, &mut p_pairs) {
        let prof_sec = hkdf_derive_32(
            &keys.root_id_bytes,
            b"subverse-profile-stream-v1",
            keys.device_slot_hex.as_bytes(),
        );
        p_pairs.push((fit!("secret"), prof_sec.to_vec().fit()));
    }
    let p_opts: Item = assoc::Association::derive_iter(p_pairs).fit();
    let opened = kcats_p2p::with_scoped_writer_root(
        Some(keys.root_address.clone()),
        kcats_p2p::stream_open(peer_assoc, p_opts).into_future(),
    )
    .await
    .map_err(|e| format!("public stream open failed: {e:?}"))?;
    grant_stream_to_persona(&node.db_path, &keys.root_address, &prof_sid);
    spawn_own_profile_slot_watcher(node, &keys.device_slot_hex);
    sync_profile_slots_async(node).await;
    Ok(opened)
}

async fn open_keyed_stream(
    node: &Arc<SubverseNode>,
    keys: &NodeKeys,
    entries: &BTreeMap<String, Item>,
) -> Result<Item, String> {
    if !keys.provisioned {
        return Err("Complete key setup before opening a keyed stream.".to_string());
    }
    {
        let n = node.clone();
        let root = keys.root_address.clone();
        tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
            .await
            .map_err(|e| format!("task join error: {e}"))??;
    }

    let mut pairs: Vec<(assoc::KeyItem, Item)> = Vec::new();
    let mut has_secret = false;
    let mut has_lock = false;
    let mut has_signer = false;
    let mut has_share = false;
    let mut has_meta = false;
    let mut title_opt: Option<String> = None;
    let key_opt = entries
        .get("key")
        .or_else(|| entries.get("role"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    for (k, v) in entries {
        match k.as_str() {
            "key" | "role" | "persona" | "persona-address" | "persona_address" => {}
            "title" => {
                title_opt = item_as_str(v).filter(|s| !s.trim().is_empty());
            }
            "secret" => {
                has_secret = true;
                pairs.push((fit!("secret"), v.clone()));
            }
            "lock" => {
                has_lock = true;
                pairs.push((fit!("lock"), v.clone()));
            }
            "signer" => {
                has_signer = true;
                pairs.push((fit!("signer"), v.clone()));
            }
            "share" => {
                has_share = true;
                pairs.push((fit!("share"), v.clone()));
            }
            "metadata" => {
                has_meta = true;
                if *v != Item::Nothing {
                    pairs.push((fit!("metadata"), v.clone()));
                }
            }
            _ => {
                pairs.push((key_item_from_str(k), v.clone()));
            }
        }
    }

    if !has_secret {
        let key_str = key_opt
            .as_deref()
            .ok_or_else(|| "Keyed stream spec requires [key \"...\"] or [secret ...]".to_string())?;
        let derived_secret =
            hkdf_derive_32(&keys.root_id_bytes, b"subverse-keyed-stream-v1", key_str.as_bytes());
        pairs.push((fit!("secret"), derived_secret.to_vec().fit()));
        if title_opt.is_none() {
            title_opt = Some(key_str.to_string());
        }
    }
    if !has_lock && !has_signer {
        push_delegated_auth_opts(&keys, &mut pairs);
    }
    if !has_share {
        pairs.push((fit!("share"), true.fit()));
    }
    if !has_meta {
        if let Some(title) = title_opt {
            let meta: Item = assoc::Association::derive_iter([
                (fit!("type"), fit!("StreamMeta")),
                (fit!("title"), title.fit()),
            ])
            .fit();
            pairs.push((fit!("metadata"), meta));
        }
    }

    let open_opts = assoc::Association::derive_iter(pairs).fit();
    if keys.provisioned {
        let n = node.clone();
        let root = keys.root_address.clone();
        tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
            .await
            .map_err(|e| format!("task join error: {e}"))??;
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let stream_in = kcats_p2p::with_scoped_writer_root(
        Some(keys.root_address.clone()),
        kcats_p2p::stream_open(peer_assoc, open_opts).into_future(),
    )
    .await
    .map_err(|e| format!("streams/open failed: {e:?}"))?;
    if let Item::StreamIn(ref s_in) = stream_in {
        grant_stream_to_persona(&node.db_path, &keys.root_address, &s_in.stream_id);
    }
    Ok(stream_in)
}

async fn handle_streams_open(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    let writer_scope = keys.provisioned.then(|| keys.root_address.clone());

    // 1. Bare string: reopen existing writable stream by ID, otherwise create new stream with title.
    if let Some(s) = item_as_str(&arg) {
        let clean = s.trim().to_string();
        if clean.is_empty() {
            return Err("streams/open requires a non-empty title or stream ID.".to_string());
        }
        if has_writable_keyring_in_store(&node.db_path, &clean) {
            let opened = kcats_p2p::with_scoped_writer_root(
                writer_scope,
                kcats_p2p::stream_open(peer_assoc, clean.fit()).into_future(),
            )
            .await
            .map_err(|e| format!("reopen stream failed: {e:?}"))?;
            return Ok(opened);
        }
        // Create new stream with title `clean`.
        if keys.provisioned {
            let n = node.clone();
            let root = keys.root_address.clone();
            tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
                .await
                .map_err(|e| format!("task join error: {e}"))??;
        }
        let meta_assoc: Item = assoc::Association::derive_iter([
            (fit!("type"), fit!("StreamMeta")),
            (fit!("title"), clean.fit()),
        ])
        .fit();
        return open_new_stream_with_meta(&node, &keys, peer_assoc, meta_assoc).await;
    }

    // 2. Association: public role, built-in Vault role, keyed stream, existing StreamMeta/record reopen, or new stream metadata.
    if let Some(entries) = extract_assoc_entries(&arg) {
        let keys = resolve_persona_keys_from_entries(&node, Some(&entries), "streams/open")?;
        let writer_scope = keys.provisioned.then(|| keys.root_address.clone());
        if let Some(role_raw) = entries.get("role").and_then(item_as_str) {
            let role_clean = role_raw.trim().to_ascii_lowercase();
            if role_clean == "public" {
                return open_public_profile_stream(&node, &keys).await;
            }
            if DEFAULT_ROLES.contains(&role_clean.as_str())
                && !entries.contains_key("key")
                && !entries.contains_key("secret")
            {
                return open_builtin_role_stream(&node, &keys, &role_clean).await;
            }
        }
        if entries.contains_key("key")
            || entries.contains_key("role")
            || entries.contains_key("secret")
        {
            return open_keyed_stream(&node, &keys, &entries).await;
        }
        // Reopen existing stream from StreamMeta or Stream descriptor (`stream_id` / `stream-id` / `id`).
        let explicit_sid = entries
            .get("stream_id")
            .or_else(|| entries.get("stream-id"))
            .or_else(|| entries.get("_stream"))
            .and_then(crate::mapper::resolve_stream_id_field);
        let candidate_sid = explicit_sid
            .clone()
            .or_else(|| entries.get("id").and_then(crate::mapper::resolve_stream_id_field));
        let is_stream_meta = entries
            .get("type")
            .and_then(item_as_str)
            .is_some_and(|t| t == "StreamMeta");
        if let Some(sid) = candidate_sid {
            if has_writable_keyring_in_store(&node.db_path, &sid) {
                let opened = kcats_p2p::with_scoped_writer_root(
                    writer_scope,
                    kcats_p2p::stream_open(peer_assoc, sid.clone().fit()).into_future(),
                )
                .await
                .map_err(|e| format!("reopen stream '{sid}' failed: {e:?}"))?;
                return Ok(opened);
            }
            if explicit_sid.is_some() || is_stream_meta {
                return Err(format!(
                    "streams/open: stream '{sid}' is not a writable stream in this persona's keyring"
                ));
            }
        }
        // Otherwise create a new stream using `arg` as StreamMeta.
        if keys.provisioned {
            let n = node.clone();
            let root = keys.root_address.clone();
            tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
                .await
                .map_err(|e| format!("task join error: {e}"))??;
        }
        let mut pairs: Vec<(assoc::KeyItem, Item)> = entries
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "persona" | "persona-address" | "persona_address"))
            .map(|(k, v)| (key_item_from_str(k), v.clone()))
            .collect();
        if !entries.contains_key("type") {
            pairs.insert(0, (fit!("type"), fit!("StreamMeta")));
        }
        let meta_assoc = assoc::Association::derive_iter(pairs).fit();
        return open_new_stream_with_meta(&node, &keys, peer_assoc, meta_assoc).await;
    }

    Err("streams/open expects a title string, existing stream ID, StreamMeta record, or spec association.".to_string())
}

pub(crate) async fn open_new_stream_with_meta(
    node: &Arc<SubverseNode>,
    keys: &NodeKeys,
    peer_assoc: Item,
    meta_assoc: Item,
) -> Result<Item, String> {
    let title_opt = extract_assoc_entries(&meta_assoc)
        .and_then(|e| e.get("title").and_then(item_as_str));
    let mut opts_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("share"), true.fit()),
        (fit!("metadata"), meta_assoc),
    ];
    if keys.provisioned {
        push_delegated_auth_opts(keys, &mut opts_pairs);
    }
    let open_opts = assoc::Association::derive_iter(opts_pairs).fit();
    let writer_scope = keys.provisioned.then(|| keys.root_address.clone());
    let stream_in = kcats_p2p::with_scoped_writer_root(
        writer_scope,
        kcats_p2p::stream_open(peer_assoc.clone(), open_opts).into_future(),
    )
    .await
    .map_err(|e| format!("streams/open failed: {e:?}"))?;
    if keys.provisioned {
        if let Item::StreamIn(ref s_in) = stream_in {
            grant_stream_to_persona(&node.db_path, &keys.root_address, &s_in.stream_id);
            if let Some(vault_item) = build_vault_custom_stream_item(
                &node.db_path,
                &s_in.stream_id,
                &keys.root_address,
                title_opt.as_deref(),
            ) {
                flush_pending_writes_async(
                    &peer_assoc,
                    vec![(keys.vault_cap.clone(), vec![vault_item])],
                )
                .await;
            }
        }
    }
    Ok(stream_in)
}

async fn open_builtin_role_stream(
    node: &Arc<SubverseNode>,
    keys: &NodeKeys,
    role: &str,
) -> Result<Item, String> {
    if !keys.provisioned {
        return Err(format!("Complete key setup before opening role stream '{role}'."));
    }
    let (peer_assoc, cap, owner_root, writer_root, vault_writes) = {
        let mut guard = node.inner.lock().unwrap();
        let mut vault_writes = Vec::new();
        let target_keys = if is_global_vault_role(role) {
            resolve_anchor_keys(&guard, keys).unwrap_or_else(|| keys.clone())
        } else {
            keys.clone()
        };
        if is_global_vault_role(role) {
            ensure_role_output_registered_locked(
                keys,
                &mut guard,
                Some(role),
                &mut vault_writes,
            );
        }
        let cap = guard
            .persona_role_caps
            .get(&target_keys.root_address)
            .and_then(|m| m.get(role))
            .cloned()
            .or_else(|| {
                (target_keys.root_address == keys.root_address)
                    .then(|| guard.role_caps.get(role).cloned())
                    .flatten()
            })
            .unwrap_or_else(|| target_keys.derive_role_cap(role));
        let writer_root = cap
            .root_id
            .map(|rid| encode_b64(&rid))
            .unwrap_or_else(|| target_keys.root_address.clone());
        (
            guard.peer_assoc.clone(),
            cap,
            target_keys.root_address.clone(),
            writer_root,
            vault_writes,
        )
    };
    if !vault_writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, vault_writes).await;
    }
    let opened = kcats_p2p::with_scoped_writer_root(
        Some(writer_root),
        kcats_p2p::stream_open(peer_assoc.clone(), cap.to_open_opts()).into_future(),
    )
    .await
    .map_err(|e| format!("open role stream '{role}' failed: {e:?}"))?;
    grant_stream_to_persona(&node.db_path, &owner_root, &cap.stream_id);
    if owner_root != keys.root_address {
        grant_stream_to_persona(&node.db_path, &keys.root_address, &cap.stream_id);
    }
    let _ = kcats_p2p::stream_follow(peer_assoc, cap.to_read_cap().to_watch_spec(0, true))
        .into_future()
        .await;
    Ok(opened)
}

async fn handle_streams_roles(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let guard = node.inner.lock().unwrap();
    let role_id = |r: &str| {
        guard
            .role_caps
            .get(r)
            .map(|c| c.stream_id.clone())
            .unwrap_or_else(|| keys.derive_role_cap(r).stream_id)
    };
    Ok(assoc::Association::derive_iter([
        (fit!("type"), fit!("RoleStreams")),
        (fit!("public_identity"), keys.root_address.clone().fit()),
        (fit!("vault_stream"), keys.vault_cap.stream_id.clone().fit()),
        (fit!("weaves_stream"), role_id("weaves").fit()),
        (fit!("contacts_stream"), role_id("contacts").fit()),
        (fit!("media_stream"), role_id("media").fit()),
        (fit!("settings_stream"), role_id("settings").fit()),
        (fit!("tutorial_stream"), role_id("tutorial").fit()),
    ])
    .fit())
}

// ---------------------------------------------------------------------------
// Follow handler
// ---------------------------------------------------------------------------

async fn handle_follow(node: Arc<SubverseNode>, target: Item) -> Result<Item, String> {
    follow_target_async(node, target).await
}

// ---------------------------------------------------------------------------
// Weaves & Jobs handlers
// ---------------------------------------------------------------------------

async fn handle_weaves_list(node: Arc<SubverseNode>, _arg: Item) -> Result<Vec<Item>, String> {
    let guard = node.inner.lock().unwrap();
    let mut rows: Vec<Item> = Vec::new();
    for wid in &guard.weave_order {
        let Some(w) = guard.weaves.get(wid) else {
            continue;
        };
        let running = if w.is_paused || w.kind == WeaveKind::Workspace {
            false
        } else if let Some(Item::Task(ref t)) = w.task_handle {
            t.status_str() == "running"
        } else {
            true
        };
        let status_str = if w.is_paused {
            "paused"
        } else if running {
            "active"
        } else {
            "stopped"
        };
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("WeaveInfo")),
            (fit!("weave_id"), w.summary.weave_id.clone().fit()),
            (fit!("title"), w.summary.title.clone().fit()),
            (fit!("icon"), w.summary.avatar_glyph.clone().fit()),
            (fit!("status"), status_str.to_string().fit()),
            (fit!("running?"), running.fit()),
            (fit!("paused?"), w.is_paused.fit()),
            (fit!("hidden?"), w.is_hidden.fit()),
            (fit!("local-input?"), w.summary.has_local_input.fit()),
            (
                fit!("source_count"),
                Item::Int((w.input_caps.len() + w.dyn_ctl.dynamic_inputs.len()).max(1) as i64),
            ),
        ];
        if let Some(ref pr) = w.peer_root {
            pairs.push((fit!("peer_root_address"), pr.clone().fit()));
        }
        if let Some(ref owner) = w.owner_root {
            pairs.push((fit!("owner_root"), owner.clone().fit()));
        }
        if let Some(ref bid) = w.battery_id {
            pairs.push((fit!("battery_id"), bid.clone().fit()));
        }
        if let Some(Item::Task(ref t)) = w.task_handle {
            pairs.push((fit!("task"), Item::Task(t.clone())));
        }
        rows.push(assoc::Association::derive_iter(pairs).fit());
    }
    Ok(rows)
}

async fn handle_weaves_new(node: Arc<SubverseNode>, spec_item: Item) -> Result<Item, String> {
    new_weave_from_spec_async(node, spec_item).await
}

async fn handle_weaves_input(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| {
        "weaves/input requires a weave_id or title string.".to_string()
    })?;
    let guard = node.inner.lock().unwrap();
    let wid = lookup_weave_id_for_active(&guard, &wid_q)
        .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
    ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)?;
    let w = guard
        .weaves
        .get(&wid)
        .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
    w.local_input_pipe
        .clone()
        .map(|h| Item::Handoff(Box::new(h)))
        .ok_or_else(|| format!("Weave '{}' does not have a local-input pipe.", w.summary.title))
}

async fn handle_weaves_send(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let arg_entries = extract_assoc_entries(&arg);
    let acting_keys = resolve_persona_keys_from_entries(&node, arg_entries.as_ref(), "weaves/send")?;
    let explicit_persona = arg_entries
        .as_ref()
        .and_then(|e| {
            e.get("persona")
                .or_else(|| e.get("persona-address"))
                .or_else(|| e.get("persona_address"))
        })
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let (wid_item, raw_payload) = extract_pair_arg(
        arg,
        "weaves/send",
        &["weave_id", "id", "target", "weave"],
        &["payload", "value", "item"],
    )?;
    let wid_q = item_as_str(&wid_item)
        .ok_or_else(|| "weaves/send requires a weave_id or title string.".to_string())?;
    if acting_keys.provisioned {
        let needs_pub = {
            let g = node.inner.lock().unwrap();
            let eff_root = explicit_persona
                .as_deref()
                .unwrap_or(g.active_root_address.as_str());
            lookup_weave_id_for_active(&g, &wid_q)
                .and_then(|wid| g.weaves.get(&wid))
                .is_some_and(|w| {
                    is_weave_writable_by(w, eff_root)
                        && w.kind != WeaveKind::Custom
                        && w.kind != WeaveKind::Workspace
                })
        };
        if needs_pub {
            let n = node.clone();
            let root = acting_keys.root_address.clone();
            tokio::task::spawn_blocking(move || n.ensure_persona_root_published(&root))
                .await
                .map_err(|e| format!("task join error: {e}"))??;
        }
    }

    enum Delivery {
        DirectToCustom(flume::Sender<Item>, Item),
        StreamPublish(String, Item, StreamWriteCap, Item, String),
        LocalOnly(String),
    }

    let delivery = {
        let mut guard = node.inner.lock().unwrap();
        let peer_assoc = guard.peer_assoc.clone();
        let wid = lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let active_root = explicit_persona
            .clone()
            .unwrap_or_else(|| guard.active_root_address.clone());
        ensure_weave_writable_by_active(&guard, &active_root, &wid)?;
        let (is_custom, has_local_input, wrap_local_input, title, custom_tx, focus_id) = {
            let w = guard
                .weaves
                .get(&wid)
                .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
            (
                w.kind == WeaveKind::Custom,
                w.summary.has_local_input,
                w.wrap_local_input,
                w.summary.title.clone(),
                w.local_input_pipe.as_ref().and_then(|p| p.sender.clone()),
                w.focus_id.clone(),
            )
        };
        if !has_local_input {
            return Err("This weave does not accept local input.".to_string());
        }
        let wire_item = serialize_for_conversation(&node.db_path, Some(&active_root), raw_payload)?;
        if is_custom {
            let tx = custom_tx.ok_or_else(|| {
                format!("Weave '{title}' does not have an open local-input pipe.")
            })?;
            let item_to_send = if wrap_local_input {
                let scoped = node_api::attach_part_of_if_assoc(wire_item, focus_id.as_deref());
                wrap_weave_input_envelope("repl", scoped)
            } else if !axiom::is_truthy(&wire_item) {
                return Err(
                    "Empty value (🔳 / \"\") cannot be sent to a non-wrapped weave (it would close its input pipe)."
                        .to_string(),
                );
            } else {
                node_api::attach_part_of_if_assoc(wire_item, focus_id.as_deref())
            };
            Delivery::DirectToCustom(tx, item_to_send)
        } else if let Some((out_cap, msg_item)) =
            append_outbound_item_to_weave(&node.db_path, &mut guard, &wid, wire_item)
        {
            Delivery::StreamPublish(wid, peer_assoc, out_cap, msg_item, active_root)
        } else {
            Delivery::LocalOnly(wid)
        }
    };

    match delivery {
        Delivery::DirectToCustom(tx, item) => {
            tx.send(item)
                .map_err(|_| "Weave local-input pipe is closed.".to_string())?;
        }
        Delivery::StreamPublish(wid, peer_assoc, out_cap, msg_item, active_root) => {
            let bundled = bundle_pim_substream_if_needed_async(
                &peer_assoc,
                &node.db_path,
                Some(&active_root),
                msg_item,
            )
            .await;
            flush_pending_writes_async(&peer_assoc, vec![(out_cap, with_relation_edges(bundled))])
                .await;
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        Delivery::LocalOnly(wid) => {
            node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
    }
    Ok(true.fit())
}

async fn handle_weaves_output(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid)
        .ok_or_else(|| "weaves/output requires a weave_id or title string.".to_string())?;
    let keys = node.keys_snapshot();
    let (peer_assoc, cap, writer_root, active_root, vault_writes) = {
        let mut guard = node.inner.lock().unwrap();
        let wid = lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)?;
        let mut vault_writes = Vec::new();
        let cap = resolve_weave_persisted_output_cap_locked(
            &keys,
            &mut guard,
            &wid,
            &mut vault_writes,
        )
        .ok_or_else(|| format!("Weave '{wid_q}' does not have a persisted output stream."))?;
        let writer_root = cap
            .root_id
            .map(|rid| encode_b64(&rid))
            .unwrap_or_else(|| keys.root_address.clone());
        (
            guard.peer_assoc.clone(),
            cap,
            writer_root,
            guard.active_root_address.clone(),
            vault_writes,
        )
    };
    if !vault_writes.is_empty() {
        flush_pending_writes_async(&peer_assoc, vault_writes).await;
    }
    let opened = kcats_p2p::with_scoped_writer_root(
        (!writer_root.is_empty()).then_some(writer_root),
        kcats_p2p::stream_open(peer_assoc.clone(), cap.to_open_opts()).into_future(),
    )
    .await
    .map_err(|e| format!("weaves/output stream-open failed: {e:?}"))?;
    if !active_root.is_empty() {
        grant_stream_to_persona(&node.db_path, &active_root, &cap.stream_id);
    }
    let _ = kcats_p2p::stream_follow(peer_assoc, cap.to_read_cap().to_watch_spec(0, true))
        .into_future()
        .await;
    Ok(opened)
}

async fn handle_weaves_task(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| {
        "weaves/task requires a weave_id or title string.".to_string()
    })?;
    let guard = node.inner.lock().unwrap();
    let wid = lookup_weave_id_for_active(&guard, &wid_q)
        .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
    let w = guard
        .weaves
        .get(&wid)
        .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
    Ok(w.task_handle.clone().unwrap_or(Item::Nothing))
}

fn resolve_focus_target_id(item: &Item) -> Option<String> {
    if matches!(item, Item::Nothing) || !axiom::is_truthy(item) {
        return None;
    }
    if let Some(s) = item_as_str(item) {
        let t = s.trim();
        return (!t.is_empty()).then(|| t.to_string());
    }
    if let Some(e) = extract_assoc_entries(item) {
        if let Some(tid) = e
            .get("target_id")
            .and_then(item_as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            return Some(tid);
        }
        return mapper::canonical_target_id_for_entries(&e)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
    }
    None
}

fn parse_collection_mode_str(s: &str) -> Result<CollectionMode, String> {
    match s {
        "list" => Ok(CollectionMode::List),
        "grid" => Ok(CollectionMode::Grid),
        "table" => Ok(CollectionMode::Table),
        _ => Err(format!(
            "Unsupported scope mode '{s}' (expected \"list\", \"grid\", or \"table\")."
        )),
    }
}

fn collection_mode_str(mode: CollectionMode) -> &'static str {
    match mode {
        CollectionMode::List => "list",
        CollectionMode::Grid => "grid",
        CollectionMode::Table => "table",
    }
}

fn build_weave_scope_item(
    db_path: &Path,
    wid: &str,
    w: &WeaveInstance,
    focus_override: Option<Option<&str>>,
) -> Item {
    let computed = compute_weave_scope_data_for(db_path, w, focus_override);
    let breadcrumbs: List = computed
        .breadcrumbs
        .iter()
        .map(|c| {
            assoc::Association::derive_iter([
                (fit!("id"), c.item_id.clone().fit()),
                (fit!("title"), c.title.clone().fit()),
            ])
            .fit()
        })
        .collect();
    let header_item = computed
        .focused_header_record
        .as_ref()
        .map(|r| r.item.clone())
        .unwrap_or(Item::Nothing);
    let slice_items: List = computed
        .slice_records
        .iter()
        .map(|r| r.item.clone())
        .collect();
    let mut seen_rollups: HashSet<String> = HashSet::new();
    let mut rollups_vec: Vec<Item> = Vec::new();
    for rec in &computed.slice_records {
        let meta = extract_weave_item_meta(&rec.id, &rec.item);
        let ru_opt = computed
            .rollups
            .get(&meta.canonical_id)
            .or_else(|| computed.rollups.get(&rec.id))
            .or_else(|| {
                meta.outer_id
                    .as_deref()
                    .and_then(|oid| computed.rollups.get(oid))
            });
        if let Some(ru) = ru_opt {
            if seen_rollups.insert(ru.target_id.clone()) {
                let status_val = ru
                    .active_status
                    .as_ref()
                    .map(|s| s.clone().fit())
                    .unwrap_or(Item::Nothing);
                rollups_vec.push(
                    assoc::Association::derive_iter([
                        (fit!("type"), fit!("ScopeRollup")),
                        (fit!("target_id"), ru.target_id.clone().fit()),
                        (fit!("is_scope?"), ru.is_scope.fit()),
                        (fit!("child_count"), Item::Int(ru.child_count as i64)),
                        (
                            fit!("descendant_count"),
                            Item::Int(ru.descendant_count as i64),
                        ),
                        (fit!("latest_preview"), ru.latest_preview.clone().fit()),
                        (fit!("active_status"), status_val),
                    ])
                    .fit(),
                );
            }
        }
    }
    let rollups_list: List = rollups_vec.into_iter().collect();
    let focus_val = computed
        .effective_focus_id
        .map(|s| s.fit())
        .unwrap_or(Item::Nothing);
    assoc::Association::derive_iter([
        (fit!("type"), fit!("WeaveScope")),
        (fit!("weave_id"), wid.to_string().fit()),
        (fit!("title"), w.summary.title.clone().fit()),
        (fit!("focus_id"), focus_val),
        (fit!("branch_on_input?"), computed.branch_on_input.fit()),
        (
            fit!("mode"),
            collection_mode_str(computed.active_mode).to_string().fit(),
        ),
        (fit!("breadcrumbs"), breadcrumbs.fit()),
        (fit!("header"), header_item),
        (fit!("items"), slice_items.fit()),
        (fit!("rollups"), rollups_list.fit()),
    ])
    .fit()
}

async fn handle_weaves_scope(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (wid_q, focus_override): (String, Option<Option<String>>) =
        if let Some(s) = item_as_str(&arg) {
            (s, None)
        } else if let Some(e) = extract_assoc_entries(&arg) {
            let wid_q = e
                .get("weave")
                .or_else(|| e.get("weave_id"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "weaves/scope association requires [weave \"...\"] or [weave_id \"...\"]."
                        .to_string()
                })?;
            let ov = e
                .get("focus")
                .or_else(|| e.get("target"))
                .map(resolve_focus_target_id);
            (wid_q, ov)
        } else {
            return Err(
                "weaves/scope requires a weave_id/title string or [[weave ...] ...] association."
                    .to_string(),
            );
        };
    let (scope_item, needs_dm_slot_poll) = {
        let guard = node.inner.lock().unwrap();
        let wid = lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let w = guard
            .weaves
            .get(&wid)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let ov_ref = focus_override.as_ref().map(|o| o.as_deref());
        let item = build_weave_scope_item(&node.db_path, &wid, w, ov_ref);
        let peer_cap_count = w.peer_root.as_ref().map_or(0, |pr| {
            w.input_caps
                .iter()
                .filter(|c| c.root_id.map(|r| encode_b64(&r)).as_deref() == Some(pr.as_str()))
                .count()
        });
        let poll_needed = w.kind == WeaveKind::Peer && peer_cap_count <= 1;
        (item, poll_needed)
    };
    if needs_dm_slot_poll {
        let weak = Arc::downgrade(&node);
        TOKIO_RT.spawn(async move {
            let Some(n) = weak.upgrade() else {
                return;
            };
            crate::mesh_watchers::poll_peer_dm_slots_async(&n).await;
        });
    }
    Ok(scope_item)
}

async fn handle_weaves_focus(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (wid, scope_item, changed) = {
        let mut guard = node.inner.lock().unwrap();
        let (wid_q, do_pop, set_focus, set_mode): (
            String,
            bool,
            Option<Option<String>>,
            Option<CollectionMode>,
        ) = if let Some(s) = item_as_str(&arg) {
            (s, false, Some(None), None)
        } else if let Some(e) = extract_assoc_entries(&arg) {
            let wid_q = e
                .get("weave")
                .or_else(|| e.get("weave_id"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "weaves/focus association requires [weave \"...\"] or [weave_id \"...\"]."
                        .to_string()
                })?;
            let do_pop = e.get("pop").is_some_and(axiom::is_truthy);
            let set_focus = if do_pop {
                None
            } else {
                e.get("focus")
                    .or_else(|| e.get("target"))
                    .map(resolve_focus_target_id)
            };
            let set_mode = match e.get("mode").and_then(item_as_str) {
                Some(m_str) => Some(parse_collection_mode_str(
                    m_str.trim().to_ascii_lowercase().as_str(),
                )?),
                None => None,
            };
            (wid_q, do_pop, set_focus, set_mode)
        } else {
            return Err(
                "weaves/focus requires a weave_id/title string or [[weave ...] ...] association."
                    .to_string(),
            );
        };
        let wid = lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let w = guard
            .weaves
            .get_mut(&wid)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let mut ch = false;
        if do_pop {
            if let Some(ref cur_fid) = w.focus_id {
                let parent = w
                    .items
                    .iter()
                    .rev()
                    .find(|r| {
                        r.id == *cur_fid
                            || extract_weave_item_meta(&r.id, &r.item).matches_id(cur_fid)
                    })
                    .and_then(|r| extract_weave_item_meta(&r.id, &r.item).parent_id)
                    .filter(|pid| {
                        w.items.iter().any(|r| {
                            r.id == *pid
                                || extract_weave_item_meta(&r.id, &r.item).matches_id(pid)
                        })
                    });
                w.focus_id = parent;
                ch = true;
            }
        } else if let Some(next_focus) = set_focus {
            if w.focus_id != next_focus {
                w.focus_id = next_focus;
                ch = true;
            }
        }
        if let Some(mode) = set_mode {
            let scope_key = w.focus_id.clone().unwrap_or_default();
            if w.scope_modes.get(&scope_key).copied() != Some(mode) {
                w.scope_modes.insert(scope_key, mode);
                ch = true;
            }
        }
        let scope_item = build_weave_scope_item(&node.db_path, &wid, w, None);
        (wid, scope_item, ch)
    };
    if changed {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    Ok(scope_item)
}

async fn handle_weaves_items(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Vec<Item>, String> {
    let (wid_q, scoped, focus_override): (String, bool, Option<Option<String>>) =
        if let Some(s) = item_as_str(&raw_wid) {
            (s, false, None)
        } else if let Some(e) = extract_assoc_entries(&raw_wid) {
            let wid_q = e
                .get("weave")
                .or_else(|| e.get("weave_id"))
                .and_then(item_as_str)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| {
                    "weaves/items association requires [weave \"...\"] or [weave_id \"...\"]."
                        .to_string()
                })?;
            let ov = e
                .get("focus")
                .or_else(|| e.get("target"))
                .map(resolve_focus_target_id);
            (wid_q, true, ov)
        } else {
            return Err("weaves/items requires a weave_id/title string or association.".to_string());
        };
    let (items_out, needs_dm_slot_poll) = {
        let guard = node.inner.lock().unwrap();
        let wid = lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let w = guard
            .weaves
            .get(&wid)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let items = if scoped {
            let ov_ref = focus_override.as_ref().map(|o| o.as_deref());
            compute_weave_scope_data_for(&node.db_path, w, ov_ref)
                .slice_records
                .into_iter()
                .map(|r| r.item)
                .collect()
        } else {
            w.items.iter().map(|r| r.item.clone()).collect()
        };
        let peer_cap_count = w.peer_root.as_ref().map_or(0, |pr| {
            w.input_caps
                .iter()
                .filter(|c| c.root_id.map(|r| encode_b64(&r)).as_deref() == Some(pr.as_str()))
                .count()
        });
        let poll_needed = w.kind == WeaveKind::Peer && peer_cap_count <= 1;
        (items, poll_needed)
    };
    if needs_dm_slot_poll {
        let weak = Arc::downgrade(&node);
        TOKIO_RT.spawn(async move {
            let Some(n) = weak.upgrade() else {
                return;
            };
            crate::mesh_watchers::poll_peer_dm_slots_async(&n).await;
        });
    }
    Ok(items_out)
}

async fn handle_weaves_wait(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (since_opt, timeout_ms): (Option<u64>, u64) =
        if matches!(arg, Item::Nothing) || !axiom::is_truthy(&arg) {
            (None, 15_000)
        } else if let Item::Int(n) = arg {
            ((n >= 0).then_some(n as u64), 15_000)
        } else if let Some(e) = extract_assoc_entries(&arg) {
            let since = e
                .get("since")
                .or_else(|| e.get("since_seq"))
                .and_then(mapper::item_as_i64)
                .filter(|&n| n >= 0)
                .map(|n| n as u64);
            let tout = e
                .get("timeout_ms")
                .or_else(|| e.get("timeout-ms"))
                .and_then(mapper::item_as_i64)
                .unwrap_or(15_000)
                .clamp(0, 120_000) as u64;
            (since, tout)
        } else {
            return Err(
                "weaves/wait expects 🔳, sequence integer, or [[since ...] [timeout_ms ...]] association."
                    .to_string(),
            );
        };

    let mut rx = node.weave_seq_tx.subscribe();
    let cur = *rx.borrow_and_update();
    if since_opt.is_some_and(|s| s != cur) || timeout_ms == 0 {
        let changed = since_opt.is_some_and(|s| s != cur);
        return Ok(assoc::Association::derive_iter([
            (fit!("type"), fit!("WeaveWait")),
            (fit!("seq"), Item::Int(cur as i64)),
            (fit!("changed?"), changed.fit()),
        ])
        .fit());
    }

    let (seq_out, changed) =
        match tokio::time::timeout(Duration::from_millis(timeout_ms), rx.changed()).await {
            Ok(Ok(())) => (*rx.borrow(), true),
            _ => (*rx.borrow(), false),
        };
    Ok(assoc::Association::derive_iter([
        (fit!("type"), fit!("WeaveWait")),
        (fit!("seq"), Item::Int(seq_out as i64)),
        (fit!("changed?"), changed.fit()),
    ])
    .fit())
}

async fn run_weave_lifecycle_op<F>(node: Arc<SubverseNode>, op: F) -> Result<Item, String>
where
    F: FnOnce(
            &Path,
            &NodeKeys,
            &mut SessionInner,
            &mut Vec<(StreamWriteCap, Vec<Item>)>,
            &mut Vec<(String, flume::Receiver<Item>)>,
            &mut Vec<(String, StreamReadCap, u64)>,
            &mut Vec<String>,
            &mut bool,
            &mut Vec<PendingCustomWeaveLaunch>,
        ) -> Result<Item, String>
        + Send
        + 'static,
{
    let keys = node.keys_snapshot();
    let mut writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
    let mut pumps: Vec<(String, flume::Receiver<Item>)> = Vec::new();
    let mut watchers: Vec<(String, StreamReadCap, u64)> = Vec::new();
    let mut touched_weaves: Vec<String> = Vec::new();
    let mut prefs_dirty = false;
    let mut deferred_launches: Vec<PendingCustomWeaveLaunch> = Vec::new();
    let mut res = {
        let mut guard = node.inner.lock().unwrap();
        op(
            &node.db_path,
            &keys,
            &mut guard,
            &mut writes,
            &mut pumps,
            &mut watchers,
            &mut touched_weaves,
            &mut prefs_dirty,
            &mut deferred_launches,
        )
    };
    if res.is_ok() && !deferred_launches.is_empty() {
        let mut launched_ok = Vec::new();
        for pending in deferred_launches {
            match execute_pending_custom_weave_launch_async(&node.db_path, pending).await {
                Ok(l) => launched_ok.push(l),
                Err(e) => {
                    res = Err(e);
                    break;
                }
            }
        }
        if res.is_ok() && !launched_ok.is_empty() {
            let mut guard = node.inner.lock().unwrap();
            for l in launched_ok {
                let _ = commit_launched_custom_weave_locked(
                    &keys,
                    &mut guard,
                    l,
                    &mut writes,
                    &mut pumps,
                    &mut touched_weaves,
                );
            }
        }
    }
    if prefs_dirty {
        let bytes = {
            let g = node.inner.lock().unwrap();
            serialize_notify_prefs_bytes(&g)
        };
        if let Some(b) = bytes {
            let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), b);
        }
    }
    let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
    flush_pending_writes_async(&peer_assoc, writes).await;
    for (wid, rx) in pumps {
        spawn_weave_display_pump(Arc::downgrade(&node), wid, rx);
    }
    spawn_weave_input_watchers(&node, watchers);
    spawn_weave_local_input_pumps(&node);
    spawn_unwatched_contact_profiles(&node);
    for wid in touched_weaves {
        node.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
    }
    res
}

async fn handle_weaves_pause(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| "weaves/pause requires a weave_id string.".to_string())?;
    run_weave_lifecycle_op(node, move |_, keys, guard, writes, _, _, touched, _, _| {
        pause_weave_locked(keys, guard, &wid_q, writes, touched).map(|_| true.fit())
    })
    .await
}

async fn handle_weaves_resume(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| "weaves/resume requires a weave_id string.".to_string())?;
    run_weave_lifecycle_op(node, move |db_path, keys, guard, writes, pumps, watchers, touched, _, deferred| {
        resume_weave_locked(db_path, keys, guard, &wid_q, writes, pumps, watchers, touched, deferred)
            .map(|_| true.fit())
    })
    .await
}

async fn handle_weaves_hide(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| "weaves/hide requires a weave_id string.".to_string())?;
    run_weave_lifecycle_op(node, move |_, keys, guard, writes, _, _, touched, _, _| {
        set_weave_hidden_locked(keys, guard, &wid_q, true, writes, touched).map(|_| true.fit())
    })
    .await
}

async fn handle_weaves_show(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| "weaves/show requires a weave_id string.".to_string())?;
    run_weave_lifecycle_op(node, move |_, keys, guard, writes, _, _, touched, _, _| {
        set_weave_hidden_locked(keys, guard, &wid_q, false, writes, touched).map(|_| true.fit())
    })
    .await
}

async fn handle_weaves_delete(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid).ok_or_else(|| "weaves/delete requires a weave_id string.".to_string())?;
    run_weave_lifecycle_op(node, move |_, keys, guard, writes, _, _, touched, prefs_dirty, _| {
        delete_weave_locked(keys, guard, &wid_q, writes, touched, prefs_dirty).map(|_| true.fit())
    })
    .await
}

async fn handle_weaves_room(node: Arc<SubverseNode>, raw_room: Item) -> Result<Item, String> {
    join_room_async(node, raw_room).await
}

fn spawn_db_single_pipe<F, Fut>(
    db_path: PathBuf,
    aborts: &mut Vec<AbortHandle>,
    op: &'static str,
    handler: F,
) -> Item
where
    F: Fn(Arc<SubverseNode>, Item) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Item, String>> + Send + 'static,
{
    let (handoff, rx) = Handoff::unbounded_sink();
    let handler = Arc::new(handler);
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let (arg, reply_tx) = extract_pipe_request(raw);
            let Ok(node) = lookup_node_by_db_path(&db_path) else {
                if let Some(tx) = reply_tx {
                    let _ = tx.send_async(node_error_item(op, "SubverseNode stopped")).await;
                }
                break;
            };
            let h = handler.clone();
            TOKIO_RT.spawn(async move {
                let item = match h(node, arg).await {
                    Ok(v) => v,
                    Err(msg) => node_error_item(op, msg),
                };
                if let Some(tx) = reply_tx {
                    let _ = tx.send_async(item).await;
                }
            });
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

fn spawn_db_stream_pipe<F, Fut>(
    db_path: PathBuf,
    aborts: &mut Vec<AbortHandle>,
    op: &'static str,
    handler: F,
) -> Item
where
    F: Fn(Arc<SubverseNode>, Item) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Vec<Item>, String>> + Send + 'static,
{
    let (handoff, rx) = Handoff::unbounded_sink();
    let handler = Arc::new(handler);
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let (arg, reply_tx) = extract_pipe_request(raw);
            let Ok(node) = lookup_node_by_db_path(&db_path) else {
                if let Some(tx) = reply_tx {
                    let _ = tx.send_async(node_error_item(op, "SubverseNode stopped")).await;
                }
                break;
            };
            let h = handler.clone();
            TOKIO_RT.spawn(async move {
                match h(node, arg).await {
                    Ok(items) => {
                        if let Some(tx) = reply_tx {
                            for it in items {
                                if tx.send_async(it).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Err(msg) => {
                        if let Some(tx) = reply_tx {
                            let _ = tx.send_async(node_error_item(op, msg)).await;
                        }
                    }
                }
            });
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

fn collect_input_target_items(target: &Item, out: &mut Vec<Item>) {
    match target {
        Item::Set(set) => {
            for elem in set.iter() {
                collect_input_target_items(&Item::derive(elem.clone()), out);
            }
        }
        Item::List(list) if extract_assoc_entries(target).is_none() => {
            for elem in list.iter() {
                collect_input_target_items(elem, out);
            }
        }
        other => out.push(other.clone()),
    }
}

fn resolve_dynamic_read_cap(db_path: &Path, item: &Item) -> Option<StreamReadCap> {
    match item {
        Item::StreamIn(ref s_in) => extract_read_cap_from_pipe(db_path, item, &s_in.stream_id),
        other => StreamReadCap::from_item(other).or_else(|| {
            let norm = normalize_pairlist_spec(other.clone());
            resolve_read_cap_from_spec(db_path, &norm)
        }),
    }
}

fn read_cap_to_stream_item(cap: &StreamReadCap) -> Item {
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Stream")),
        (fit!("id"), cap.stream_id.clone().fit()),
        (fit!("encrypted"), cap.key.is_some().fit()),
    ];
    if !cap.pubkey.is_empty() {
        pairs.push((fit!("pubkey"), cap.pubkey.clone().fit()));
    }
    if let Some(sh) = cap.script_hash {
        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(rid) = cap.root_id {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some(k) = cap.key {
        pairs.push((fit!("key"), k.to_vec().fit()));
    }
    assoc::Association::derive_iter(pairs).fit()
}

pub(crate) async fn weave_list_inputs_for_id(
    node: Arc<SubverseNode>,
    wid: &str,
) -> Result<Item, String> {
    let guard = node.inner.lock().unwrap();
    let w = guard
        .weaves
        .get(wid)
        .ok_or_else(|| format!("Weave '{wid}' not found."))?;
    let mut items: Vec<Item> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for cap in &w.input_caps {
        if seen.insert(cap.stream_id.clone()) {
            let mut it = read_cap_to_stream_item(cap);
            if let Some(mut e) = extract_assoc_entries(&it) {
                e.insert("dynamic?".to_string(), false.fit());
                it = assoc::Association::derive_iter(
                    e.into_iter().map(|(k, v)| (key_item_from_str(&k), v)),
                )
                .fit();
            }
            items.push(it);
        }
    }
    for (sid, (cap, _)) in &w.dyn_ctl.dynamic_inputs {
        if seen.insert(sid.clone()) {
            let mut it = read_cap_to_stream_item(cap);
            if let Some(mut e) = extract_assoc_entries(&it) {
                e.insert("dynamic?".to_string(), true.fit());
                it = assoc::Association::derive_iter(
                    e.into_iter().map(|(k, v)| (key_item_from_str(&k), v)),
                )
                .fit();
            }
            items.push(it);
        }
    }
    Ok(List::derive_iter(items).fit())
}

pub(crate) async fn weave_add_dynamic_inputs_for_id(
    node: Arc<SubverseNode>,
    wid: &str,
    target: Item,
    check_active_permission: bool,
) -> Result<Item, String> {
    let mut raw_targets = Vec::new();
    collect_input_target_items(&target, &mut raw_targets);
    if raw_targets.is_empty() {
        return Err("inputs/add expects at least one Stream capability or ID.".to_string());
    }

    let mut caps_to_add = Vec::new();
    for raw in &raw_targets {
        let cap = resolve_dynamic_read_cap(&node.db_path, raw).ok_or_else(|| {
            format!("inputs/add could not resolve Stream capability from {}", raw.emit())
        })?;
        if !caps_to_add
            .iter()
            .any(|c: &StreamReadCap| c.stream_id == cap.stream_id)
        {
            caps_to_add.push(cap);
        }
    }

    let (peer_assoc, grant_owner, dyn_tx_opt, newly_needed) = {
        let mut guard = node.inner.lock().unwrap();
        if check_active_permission {
            ensure_weave_writable_by_active(&guard, &guard.active_root_address, wid)?;
        }
        let peer_assoc = guard.peer_assoc.clone();
        let Some(w) = guard.weaves.get(wid) else {
            return Err(format!("Weave '{wid}' not found."));
        };
        if w.is_paused {
            return Err(format!("Weave '{wid}' is paused."));
        }
        let grant_owner = w
            .dyn_ctl
            .effective_grant_owner
            .clone()
            .or_else(|| w.owner_root.clone());
        let dyn_tx_opt = w.dyn_ctl.dynamic_events_tx.clone();
        let mut needed = Vec::new();
        for cap in caps_to_add {
            let already = w.input_caps.iter().any(|c| c.stream_id == cap.stream_id)
                || w.dyn_ctl.dynamic_inputs.contains_key(&cap.stream_id);
            if !already {
                needed.push(cap);
            }
        }
        for cap in &needed {
            let _ = acquire_dynamic_stream_ref_locked(&mut guard, &cap.stream_id);
        }
        (peer_assoc, grant_owner, dyn_tx_opt, needed)
    };

    if newly_needed.is_empty() {
        return Ok(List::new().fit());
    }

    let mut installed: Vec<(StreamReadCap, AbortHandle)> = Vec::new();
    let mut failed_sids: Vec<String> = Vec::new();
    let mut first_err: Option<String> = None;

    for cap in newly_needed {
        let sid = cap.stream_id.clone();
        if grant_owner.is_none() {
            let _ = register_read_cap_in_store(&node.db_path, &cap);
        } else if let Some(ref own) = grant_owner {
            let _ = register_read_cap_in_store(&node.db_path, &cap);
            grant_stream_to_persona(&node.db_path, own, &sid);
        }
        let watch_spec = cap.to_watch_spec(0, true);
        let watched_res = kcats_db::with_scoped_persona_root(
            grant_owner.clone(),
            follow_and_watch_stream_nodes(&node.db_path, peer_assoc.clone(), watch_spec, &sid, 0),
        )
        .await;
        match watched_res {
            Ok(gw) => {
                let tx_clone = dyn_tx_opt.clone();
                let sid_for_pump = sid.clone();
                let jh = TOKIO_RT.spawn(async move {
                    while let Ok(it) = gw.receiver.recv_async().await {
                        if !axiom::is_truthy(&it) {
                            continue;
                        }
                        if let Some(ref tx) = tx_clone {
                            let env_item: Item = assoc::Association::derive_iter([
                                (fit!("stream_id"), sid_for_pump.clone().fit()),
                                (fit!("item"), it),
                            ])
                            .fit();
                            if tx.send_async(env_item).await.is_err() {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                });
                installed.push((cap, jh.abort_handle()));
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
                failed_sids.push(sid);
            }
        }
    }

    let (added_items, unfollow_failed) = {
        let mut guard = node.inner.lock().unwrap();
        let unfollow_failed = decrement_dynamic_stream_refs_locked(&mut guard, failed_sids);
        let mut out_items = Vec::new();
        let mut extra_orphans = Vec::new();
        if let Some(w) = guard.weaves.get_mut(wid) {
            if w.is_paused {
                for (cap, ah) in installed {
                    ah.abort();
                    extra_orphans.push(cap.stream_id);
                }
            } else {
                for (cap, ah) in installed {
                    if w.dyn_ctl.dynamic_inputs.contains_key(&cap.stream_id) {
                        ah.abort();
                        extra_orphans.push(cap.stream_id);
                    } else {
                        out_items.push(read_cap_to_stream_item(&cap));
                        w.dyn_ctl
                            .dynamic_inputs
                            .insert(cap.stream_id.clone(), (cap, ah));
                    }
                }
                w.summary.source_count =
                    (w.input_caps.len() + w.dyn_ctl.dynamic_inputs.len()) as u32;
            }
        } else {
            for (cap, ah) in installed {
                ah.abort();
                extra_orphans.push(cap.stream_id);
            }
        }
        let mut uf = unfollow_failed;
        uf.extend(decrement_dynamic_stream_refs_locked(&mut guard, extra_orphans));
        (out_items, uf)
    };

    for sid in unfollow_failed {
        let _ = kcats_p2p::stream_unfollow(peer_assoc.clone(), sid.fit())
            .into_future()
            .await;
    }

    if added_items.is_empty() {
        if let Some(err) = first_err {
            return Err(err);
        }
    } else {
        node.host.on_event(NodeEvent::WeaveUpdated {
            weave_id: wid.to_string(),
        });
    }
    Ok(List::derive_iter(added_items).fit())
}

pub(crate) async fn weave_remove_dynamic_inputs_for_id(
    node: Arc<SubverseNode>,
    wid: &str,
    target: Item,
    check_active_permission: bool,
) -> Result<Item, String> {
    let remove_all = matches!(&target, Item::Word(w) if w.data.as_str() == "✅" || w.data.as_str() == "all")
        || item_as_str(&target).is_some_and(|s| s.trim().eq_ignore_ascii_case("all"));
    let mut target_sids: Vec<String> = Vec::new();
    if !remove_all {
        let mut raw_items = Vec::new();
        collect_input_target_items(&target, &mut raw_items);
        for raw in &raw_items {
            if let Some(s) = item_as_str(raw) {
                let t = s.trim();
                if !t.is_empty() {
                    target_sids.push(t.to_string());
                    continue;
                }
            }
            if let Some(e) = extract_assoc_entries(raw) {
                if let Some(sid) = e
                    .get("id")
                    .or_else(|| e.get("stream_id"))
                    .or_else(|| e.get("stream-id"))
                    .and_then(item_as_str)
                {
                    target_sids.push(sid);
                    continue;
                }
            }
            if let Item::StreamIn(ref s_in) = raw {
                target_sids.push(s_in.stream_id.clone());
            }
        }
        if target_sids.is_empty() {
            return Err(
                "inputs/remove expects a Stream capability, stream_id string, list, or \"all\"."
                    .to_string(),
            );
        }
    }

    let (peer_assoc, removed_count, to_unfollow) = {
        let mut guard = node.inner.lock().unwrap();
        if check_active_permission {
            ensure_weave_writable_by_active(&guard, &guard.active_root_address, wid)?;
        }
        let peer_assoc = guard.peer_assoc.clone();
        let mut removed_sids = Vec::new();
        {
            let w = guard
                .weaves
                .get_mut(wid)
                .ok_or_else(|| format!("Weave '{wid}' not found."))?;
            if remove_all {
                for (sid, (_cap, ah)) in w.dyn_ctl.dynamic_inputs.drain() {
                    ah.abort();
                    removed_sids.push(sid);
                }
            } else {
                for sid in &target_sids {
                    if let Some((_cap, ah)) = w.dyn_ctl.dynamic_inputs.remove(sid) {
                        ah.abort();
                        removed_sids.push(sid.clone());
                    }
                }
            }
            w.summary.source_count =
                (w.input_caps.len() + w.dyn_ctl.dynamic_inputs.len()) as u32;
        }
        let count = removed_sids.len();
        let uf = decrement_dynamic_stream_refs_locked(&mut guard, removed_sids);
        (peer_assoc, count, uf)
    };

    for sid in to_unfollow {
        let _ = kcats_p2p::stream_unfollow(peer_assoc.clone(), sid.fit())
            .into_future()
            .await;
    }
    if removed_count > 0 {
        node.host.on_event(NodeEvent::WeaveUpdated {
            weave_id: wid.to_string(),
        });
    }
    Ok(Item::Int(removed_count as i64))
}

async fn weave_status_item_for_id(node: Arc<SubverseNode>, wid: &str) -> Result<Item, String> {
    let rows = handle_weaves_list(node, Item::Nothing).await?;
    for row in rows {
        if let Some(e) = extract_assoc_entries(&row) {
            if e.get("weave_id").and_then(item_as_str).as_deref() == Some(wid) {
                return Ok(row);
            }
        }
    }
    Err(format!("Weave '{wid}' not found."))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_internal_weave_control_assoc(
    db_path: &Path,
    weave_id: &str,
    title: &str,
    static_inputs: &[Item],
    static_outputs: &[Item],
    display_pipe: Item,
    local_input_rx_pipe: Option<Item>,
    dynamic_events_pipe: Item,
) -> (Item, Vec<AbortHandle>) {
    let mut aborts = Vec::new();
    let db = db_path.to_path_buf();

    let wid1 = weave_id.to_string();
    let in_list = spawn_db_single_pipe(db.clone(), &mut aborts, "weave/inputs/list", move |n, _| {
        let w = wid1.clone();
        async move { weave_list_inputs_for_id(n, &w).await }
    });
    let wid2 = weave_id.to_string();
    let in_add = spawn_db_single_pipe(db.clone(), &mut aborts, "weave/inputs/add", move |n, arg| {
        let w = wid2.clone();
        async move { weave_add_dynamic_inputs_for_id(n, &w, arg, false).await }
    });
    let wid3 = weave_id.to_string();
    let in_rem =
        spawn_db_single_pipe(db.clone(), &mut aborts, "weave/inputs/remove", move |n, arg| {
            let w = wid3.clone();
            async move { weave_remove_dynamic_inputs_for_id(n, &w, arg, false).await }
        });

    let inputs_assoc = assoc_from_pairs(vec![
        ("static", List::derive_iter(static_inputs.to_vec()).fit()),
        ("list", in_list),
        ("add", in_add),
        ("remove", in_rem),
        ("events", dynamic_events_pipe),
    ]);

    let primary_out = static_outputs.first().cloned().unwrap_or(Item::Nothing);
    let outputs_assoc = assoc_from_pairs(vec![
        ("static", List::derive_iter(static_outputs.to_vec()).fit()),
        ("primary", primary_out),
    ]);

    let wid_sg = weave_id.to_string();
    let scope_get = spawn_db_single_pipe(db.clone(), &mut aborts, "weave/scope/get", move |n, _| {
        let w = wid_sg.clone();
        async move { handle_weaves_scope(n, w.fit()).await }
    });
    let wid_sf = weave_id.to_string();
    let scope_focus =
        spawn_db_single_pipe(db.clone(), &mut aborts, "weave/scope/focus", move |n, arg| {
            let w = wid_sf.clone();
            async move {
                let req = assoc::Association::derive_iter([
                    (fit!("weave"), w.fit()),
                    (fit!("focus"), arg),
                ])
                .fit();
                handle_weaves_focus(n, req).await
            }
        });
    let wid_sp = weave_id.to_string();
    let scope_pop = spawn_db_single_pipe(db.clone(), &mut aborts, "weave/scope/pop", move |n, _| {
        let w = wid_sp.clone();
        async move {
            let req = assoc::Association::derive_iter([
                (fit!("weave"), w.fit()),
                (fit!("pop"), true.fit()),
            ])
            .fit();
            handle_weaves_focus(n, req).await
        }
    });
    let wid_sm = weave_id.to_string();
    let scope_mode =
        spawn_db_single_pipe(db.clone(), &mut aborts, "weave/scope/mode", move |n, arg| {
            let w = wid_sm.clone();
            async move {
                let req = assoc::Association::derive_iter([
                    (fit!("weave"), w.fit()),
                    (fit!("mode"), arg),
                ])
                .fit();
                handle_weaves_focus(n, req).await
            }
        });
    let scope_assoc = assoc_from_pairs(vec![
        ("get", scope_get),
        ("focus", scope_focus),
        ("pop", scope_pop),
        ("mode", scope_mode),
    ]);

    let wid_it = weave_id.to_string();
    let items_pipe = spawn_db_stream_pipe(db.clone(), &mut aborts, "weave/items", move |n, _| {
        let w = wid_it.clone();
        async move { handle_weaves_items(n, w.fit()).await }
    });

    let wid_st = weave_id.to_string();
    let status_pipe =
        spawn_db_single_pipe(db, &mut aborts, "weave/lifecycle/status", move |n, _| {
            let w = wid_st.clone();
            async move { weave_status_item_for_id(n, &w).await }
        });
    let lifecycle_assoc = assoc_from_pairs(vec![("status", status_pipe)]);

    let ctl = assoc_from_pairs(vec![
        ("type", fit!("WeaveControl")),
        ("id", weave_id.to_string().fit()),
        ("title", title.to_string().fit()),
        ("display", display_pipe),
        (
            "local-input",
            local_input_rx_pipe.unwrap_or(Item::Nothing),
        ),
        ("inputs", inputs_assoc),
        ("outputs", outputs_assoc),
        ("scope", scope_assoc),
        ("items", items_pipe),
        ("lifecycle", lifecycle_assoc),
    ]);
    (ctl, aborts)
}

fn build_external_weave_control_for_instance(
    node: &Arc<SubverseNode>,
    wid: &str,
    title: &str,
    static_caps: &[StreamReadCap],
    writable: bool,
    has_local_input: bool,
    has_persisted_output: bool,
) -> (Item, Vec<AbortHandle>) {
    let weak = Arc::downgrade(node);
    let mut aborts = Vec::new();

    let static_items: Vec<Item> = static_caps.iter().map(read_cap_to_stream_item).collect();
    let wid_l = wid.to_string();
    let in_list = spawn_single_pipe(&weak, &mut aborts, "weave/inputs/list", move |n, _| {
        let w = wid_l.clone();
        async move { weave_list_inputs_for_id(n, &w).await }
    });
    let in_add = if writable {
        let wid_a = wid.to_string();
        spawn_single_pipe(&weak, &mut aborts, "weave/inputs/add", move |n, arg| {
            let w = wid_a.clone();
            async move { weave_add_dynamic_inputs_for_id(n, &w, arg, true).await }
        })
    } else {
        Item::Nothing
    };
    let in_rem = if writable {
        let wid_r = wid.to_string();
        spawn_single_pipe(&weak, &mut aborts, "weave/inputs/remove", move |n, arg| {
            let w = wid_r.clone();
            async move { weave_remove_dynamic_inputs_for_id(n, &w, arg, true).await }
        })
    } else {
        Item::Nothing
    };
    let inputs_assoc = assoc_from_pairs(vec![
        ("static", List::derive_iter(static_items).fit()),
        ("list", in_list),
        ("add", in_add),
        ("remove", in_rem),
        ("events", Item::Nothing),
    ]);

    let out_primary = if writable && has_persisted_output {
        let wid_o = wid.to_string();
        spawn_single_pipe(&weak, &mut aborts, "weave/outputs/primary", move |n, _| {
            let w = wid_o.clone();
            async move { handle_weaves_output(n, w.fit()).await }
        })
    } else {
        Item::Nothing
    };
    let outputs_assoc = assoc_from_pairs(vec![("primary", out_primary)]);

    let send_pipe = if writable && has_local_input {
        let wid_snd = wid.to_string();
        spawn_single_pipe(&weak, &mut aborts, "weave/send", move |n, payload| {
            let w = wid_snd.clone();
            async move {
                let req = assoc::Association::derive_iter([
                    (fit!("weave_id"), w.fit()),
                    (fit!("payload"), payload),
                ])
                .fit();
                handle_weaves_send(n, req).await
            }
        })
    } else {
        Item::Nothing
    };

    let wid_sg = wid.to_string();
    let scope_get = spawn_single_pipe(&weak, &mut aborts, "weave/scope/get", move |n, _| {
        let w = wid_sg.clone();
        async move { handle_weaves_scope(n, w.fit()).await }
    });
    let wid_sf = wid.to_string();
    let scope_focus =
        spawn_single_pipe(&weak, &mut aborts, "weave/scope/focus", move |n, arg| {
            let w = wid_sf.clone();
            async move {
                let req = assoc::Association::derive_iter([
                    (fit!("weave"), w.fit()),
                    (fit!("focus"), arg),
                ])
                .fit();
                handle_weaves_focus(n, req).await
            }
        });
    let wid_sp = wid.to_string();
    let scope_pop = spawn_single_pipe(&weak, &mut aborts, "weave/scope/pop", move |n, _| {
        let w = wid_sp.clone();
        async move {
            let req = assoc::Association::derive_iter([
                (fit!("weave"), w.fit()),
                (fit!("pop"), true.fit()),
            ])
            .fit();
            handle_weaves_focus(n, req).await
        }
    });
    let wid_sm = wid.to_string();
    let scope_mode =
        spawn_single_pipe(&weak, &mut aborts, "weave/scope/mode", move |n, arg| {
            let w = wid_sm.clone();
            async move {
                let req = assoc::Association::derive_iter([
                    (fit!("weave"), w.fit()),
                    (fit!("mode"), arg),
                ])
                .fit();
                handle_weaves_focus(n, req).await
            }
        });
    let scope_assoc = assoc_from_pairs(vec![
        ("get", scope_get),
        ("focus", scope_focus),
        ("pop", scope_pop),
        ("mode", scope_mode),
    ]);

    let wid_it = wid.to_string();
    let items_pipe = spawn_stream_pipe(&weak, &mut aborts, "weave/items", move |n, _| {
        let w = wid_it.clone();
        async move { handle_weaves_items(n, w.fit()).await }
    });

    let wid_np = wid.to_string();
    let notify_policy_pipe =
        spawn_single_pipe(&weak, &mut aborts, "weave/notify/policy", move |n, prog| {
            let w = wid_np.clone();
            async move {
                let pair = List::derive_iter([w.fit(), prog]).fit();
                handle_notify_policy_swap(n, pair).await
            }
        });
    let notify_assoc = assoc_from_pairs(vec![("policy", notify_policy_pipe)]);

    let wid_st = wid.to_string();
    let status_pipe =
        spawn_single_pipe(&weak, &mut aborts, "weave/lifecycle/status", move |n, _| {
            let w = wid_st.clone();
            async move { weave_status_item_for_id(n, &w).await }
        });
    let wid_pa = wid.to_string();
    let pause_pipe =
        spawn_single_pipe(&weak, &mut aborts, "weave/lifecycle/pause", move |n, _| {
            let w = wid_pa.clone();
            async move { handle_weaves_pause(n, w.fit()).await }
        });
    let wid_re = wid.to_string();
    let resume_pipe =
        spawn_single_pipe(&weak, &mut aborts, "weave/lifecycle/resume", move |n, _| {
            let w = wid_re.clone();
            async move { handle_weaves_resume(n, w.fit()).await }
        });
    let lifecycle_assoc = assoc_from_pairs(vec![
        ("status", status_pipe),
        ("pause", pause_pipe),
        ("resume", resume_pipe),
    ]);

    let ctl = assoc_from_pairs(vec![
        ("type", fit!("WeaveControl")),
        ("id", wid.to_string().fit()),
        ("title", title.to_string().fit()),
        ("display", items_pipe.clone()),
        ("local-input", send_pipe.clone()),
        ("send", send_pipe),
        ("inputs", inputs_assoc),
        ("outputs", outputs_assoc),
        ("scope", scope_assoc),
        ("items", items_pipe),
        ("notify", notify_assoc),
        ("lifecycle", lifecycle_assoc),
    ]);
    (ctl, aborts)
}

async fn handle_weaves_control(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = if matches!(raw_wid, Item::Nothing) || !axiom::is_truthy(&raw_wid) {
        "workspace".to_string()
    } else {
        item_as_str(&raw_wid)
            .ok_or_else(|| "weaves/control requires a weave_id or title string.".to_string())?
    };
    let mut guard = node.inner.lock().unwrap();
    let wid = lookup_weave_id_for_active(&guard, &wid_q)
        .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
    let active_root = guard.active_root_address.clone();
    let (title, static_caps, writable, has_li, has_out) = {
        let w = guard
            .weaves
            .get(&wid)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?;
        let wr = is_weave_writable_by(w, &active_root);
        if wr {
            if let Some(ref cached) = w.dyn_ctl.external_control_assoc {
                return Ok(cached.clone());
            }
        }
        (
            w.summary.title.clone(),
            w.input_caps.clone(),
            wr,
            w.summary.has_local_input,
            weave_has_persisted_reply_output(w),
        )
    };
    let (ctl, aborts) = build_external_weave_control_for_instance(
        &node,
        &wid,
        &title,
        &static_caps,
        writable,
        has_li,
        has_out,
    );
    if let Some(w) = guard.weaves.get_mut(&wid) {
        w.dyn_ctl.control_aborts.extend(aborts);
        if writable {
            w.dyn_ctl.external_control_assoc = Some(ctl.clone());
        }
    }
    Ok(ctl)
}

async fn handle_weaves_inputs(node: Arc<SubverseNode>, raw_wid: Item) -> Result<Item, String> {
    let wid_q = item_as_str(&raw_wid)
        .ok_or_else(|| "weaves/inputs requires a weave_id or title string.".to_string())?;
    let wid = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?
    };
    weave_list_inputs_for_id(node, &wid).await
}

async fn handle_weaves_add_input(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (wid_item, input_item) = extract_pair_arg(
        arg,
        "weaves/add-input",
        &["weave", "weave_id", "id", "target"],
        &["input", "inputs", "stream", "streams"],
    )?;
    let wid_q = item_as_str(&wid_item)
        .ok_or_else(|| "weaves/add-input requires a weave_id or title string.".to_string())?;
    let wid = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?
    };
    weave_add_dynamic_inputs_for_id(node, &wid, input_item, true).await
}

async fn handle_weaves_remove_input(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (wid_item, input_item) = extract_pair_arg(
        arg,
        "weaves/remove-input",
        &["weave", "weave_id", "id", "target"],
        &["input", "inputs", "stream", "streams"],
    )?;
    let wid_q = item_as_str(&wid_item)
        .ok_or_else(|| "weaves/remove-input requires a weave_id or title string.".to_string())?;
    let wid = {
        let guard = node.inner.lock().unwrap();
        lookup_weave_id_for_active(&guard, &wid_q)
            .ok_or_else(|| format!("Weave '{wid_q}' not found."))?
    };
    weave_remove_dynamic_inputs_for_id(node, &wid, input_item, true).await
}

async fn handle_weaves_batteries(
    node: Arc<SubverseNode>,
    _arg: Item,
) -> Result<Vec<Item>, String> {
    let guard = node.inner.lock().unwrap();
    let specs = load_battery_templates();
    let mut rows: Vec<Item> = Vec::new();
    for spec in specs {
        let installed_w = guard.weaves.get(&spec.weave_id);
        let status = match installed_w {
            None => "available",
            Some(w) if w.is_paused => "paused",
            Some(w) if w.is_hidden => "hidden",
            Some(_) => "active",
        };
        let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("type"), fit!("BatteryInfo")),
            (fit!("id"), spec.battery_id.clone().fit()),
            (fit!("weave_id"), spec.weave_id.clone().fit()),
            (fit!("title"), spec.title.clone().fit()),
            (fit!("icon"), spec.icon.clone().fit()),
            (fit!("description"), spec.description.clone().fit()),
            (fit!("default?"), spec.default_enabled.fit()),
            (fit!("installed?"), installed_w.is_some().fit()),
            (fit!("status"), status.to_string().fit()),
        ];
        if let Some(w) = installed_w {
            pairs.push((fit!("paused?"), w.is_paused.fit()));
            pairs.push((fit!("hidden?"), w.is_hidden.fit()));
        }
        rows.push(assoc::Association::derive_iter(pairs).fit());
    }
    Ok(rows)
}

async fn handle_weaves_enable_battery(
    node: Arc<SubverseNode>,
    raw_bid: Item,
) -> Result<Item, String> {
    let bid_q = item_as_str(&raw_bid)
        .ok_or_else(|| "weaves/enable-battery requires a battery_id or title string.".to_string())?;
    run_weave_lifecycle_op(node, move |db_path, keys, guard, writes, pumps, _, touched, _, deferred| {
        enable_battery_weave_locked(db_path, keys, guard, &bid_q, writes, pumps, touched, deferred)
            .map(|wid| wid.fit())
    })
    .await
}

async fn handle_jobs_start(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let arg_entries = extract_assoc_entries(&arg);
    let acting_keys =
        resolve_persona_keys_from_entries(&node, arg_entries.as_ref(), "weaves/jobs/start")?;
    let (a, b) = extract_pair_arg(arg, "weaves/jobs/start", &["name"], &["program", "task"])?;
    let (name, target) = match (a, b) {
        (Item::String(s), other) => ((*s).clone(), other),
        (other, Item::String(s)) => ((*s).clone(), other),
        _ => {
            return Err(
                "weaves/jobs/start expects a job name string and a Program or Task pipe."
                    .to_string(),
            )
        }
    };

    let task_item = match target {
        Item::Task(t) => Item::Task(t),
        Item::Program(_) | Item::List(_) => {
            let dict = node.inner.lock().unwrap().env.dictionary.clone();
            let writer_root = acting_keys
                .provisioned
                .then(|| acting_keys.root_address.clone());
            let mut launch_env = Environment {
                stack: Default::default(),
                program: Default::default(),
                dictionary: dict,
            };
            launch_env.stack.push_front(target);
            let _ = serialize::parse_input(&mut launch_env, "launch".to_string());
            launch_env = kcats_db::with_scoped_db_path(
                node.db_path.clone(),
                kcats_p2p::with_scoped_writer_root(writer_root, axiom::eval(launch_env)),
            )
            .await;
            match launch_env.stack.pop_front() {
                Some(Item::Task(t)) => Item::Task(t),
                other => {
                    return Err(format!(
                        "Failed launching background job \"{name}\": {other:?}"
                    ))
                }
            }
        }
        _ => {
            return Err(
                "weaves/jobs/start expects a Program quotation `[ ... ]` or a running Task pipe."
                    .to_string(),
            )
        }
    };
    {
        let mut guard = node.inner.lock().unwrap();
        if let Some(Item::Task(old)) = guard.jobs.insert(name, task_item) {
            old.halt();
        }
    }
    Ok(true.fit())
}

async fn handle_jobs_list(node: Arc<SubverseNode>, _arg: Item) -> Result<Vec<Item>, String> {
    let guard = node.inner.lock().unwrap();
    let mut rows: Vec<Item> = Vec::new();
    let mut job_names: Vec<String> = guard.jobs.keys().cloned().collect();
    job_names.sort();
    for name in job_names {
        if let Some(Item::Task(t)) = guard.jobs.get(&name) {
            rows.push(
                assoc::Association::derive_iter([
                    (fit!("type"), fit!("Job")),
                    (fit!("name"), name.fit()),
                    (fit!("kind"), fit!("job")),
                    (fit!("status"), t.status_str().to_string().fit()),
                    (fit!("task"), Item::Task(t.clone())),
                ])
                .fit(),
            );
        }
    }
    for wid in &guard.weave_order {
        if let Some(w) = guard.weaves.get(wid) {
            if let Some(Item::Task(ref t)) = w.task_handle {
                rows.push(
                    assoc::Association::derive_iter([
                        (fit!("type"), fit!("Job")),
                        (fit!("name"), w.summary.title.clone().fit()),
                        (fit!("weave_id"), w.summary.weave_id.clone().fit()),
                        (fit!("kind"), fit!("weave")),
                        (fit!("status"), t.status_str().to_string().fit()),
                        (fit!("task"), Item::Task(t.clone())),
                    ])
                    .fit(),
                );
            }
        }
    }
    Ok(rows)
}

async fn handle_jobs_stop(node: Arc<SubverseNode>, raw_name: Item) -> Result<Item, String> {
    let name = item_as_str(&raw_name)
        .ok_or_else(|| "weaves/jobs/stop requires a job or weave name string.".to_string())?;
    let mut stopped = false;
    let mut guard = node.inner.lock().unwrap();
    if let Some(Item::Task(t)) = guard.jobs.remove(&name) {
        t.halt();
        stopped = true;
    } else if let Some(wid) = lookup_weave_id_for_active(&guard, &name) {
        if let Some(w) = guard.weaves.get_mut(&wid) {
            if let Some(Item::Task(t)) = w.task_handle.take() {
                t.halt();
                stopped = true;
            }
        }
    }
    Ok(stopped.fit())
}

// ---------------------------------------------------------------------------
// Persona handlers
// ---------------------------------------------------------------------------

async fn handle_personas_list(node: Arc<SubverseNode>, _arg: Item) -> Result<Vec<Item>, String> {
    let personas = node.personas();
    let guard = node.inner.lock().unwrap();
    Ok(personas
        .iter()
        .map(|info| persona_info_to_item_with_guard(&guard, info))
        .collect())
}

async fn handle_personas_current(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    let info = node.active_persona();
    let guard = node.inner.lock().unwrap();
    Ok(persona_info_to_item_with_guard(&guard, &info))
}

async fn handle_personas_new(node: Arc<SubverseNode>, spec: Item) -> Result<Item, String> {
    tokio::task::spawn_blocking(move || {
        let (name_opt, glyph_opt, mut patch, has_profile_details) =
            parse_persona_profile_spec(&node, &spec, true)?;
        let label = match name_opt {
            Some(l) if !l.trim().is_empty() => l,
            _ => return Err("Persona label cannot be empty.".to_string()),
        };
        patch.display_name = Some(label.clone());
        let mut info = node.create_named_persona(label, glyph_opt)?;
        if has_profile_details {
            node.apply_active_persona_profile_patch(patch)?;
            info = node.active_persona();
        }
        let guard = node.inner.lock().unwrap();
        Ok(persona_info_to_item_with_guard(&guard, &info))
    })
    .await
    .map_err(|e| format!("personas/new task error: {e}"))?
}

async fn handle_personas_anon(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    tokio::task::spawn_blocking(move || {
        let info = node.create_anonymous_persona(None)?;
        let guard = node.inner.lock().unwrap();
        Ok(persona_info_to_item_with_guard(&guard, &info))
    })
    .await
    .map_err(|e| format!("personas/anon task error: {e}"))?
}

async fn handle_personas_act_as(node: Arc<SubverseNode>, target: Item) -> Result<Item, String> {
    let q = item_as_str(&target)
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let entries = extract_assoc_entries(&target)?;
            entries
                .get("address")
                .or_else(|| entries.get("root_address"))
                .or_else(|| entries.get("label"))
                .or_else(|| entries.get("display_name"))
                .or_else(|| entries.get("name"))
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| {
            "personas/act-as requires a persona address/label string or Persona/SubverseIdentity association."
                .to_string()
        })?;
    tokio::task::spawn_blocking(move || {
        let info = node.switch_active_persona_internal(&q)?;
        let guard = node.inner.lock().unwrap();
        Ok(persona_info_to_item_with_guard(&guard, &info))
    })
    .await
    .map_err(|e| format!("personas/act-as task error: {e}"))?
}

async fn handle_personas_profile(node: Arc<SubverseNode>, spec: Item) -> Result<Item, String> {
    tokio::task::spawn_blocking(move || {
        let (_, _, patch, _) = parse_persona_profile_spec(&node, &spec, false)?;
        node.apply_active_persona_profile_patch(patch)?;
        let info = node.active_persona();
        let guard = node.inner.lock().unwrap();
        Ok(persona_info_to_item_with_guard(&guard, &info))
    })
    .await
    .map_err(|e| format!("personas/profile task error: {e}"))?
}

async fn handle_personas_unmask(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (raw_w, raw_t) =
        extract_pair_arg(arg, "personas/unmask", &["weave", "weave_id"], &["target", "persona"])?;
    let wid_q = item_as_str(&raw_w).ok_or_else(|| "weave-id must be a string.".to_string())?;
    let target_q =
        item_as_str(&raw_t).ok_or_else(|| "target-persona must be a string.".to_string())?;
    tokio::task::spawn_blocking(move || {
        let outcome = node.link_local_persona_in_weave(wid_q.clone(), target_q.clone());
        if !outcome.ok {
            return Err(outcome
                .error_message
                .unwrap_or_else(|| "personas/unmask failed".to_string()));
        }
        let g = node.inner.lock().unwrap();
        let resolved_w = lookup_weave_id_for_active(&g, &wid_q).unwrap_or(wid_q);
        let owner = g
            .weaves
            .get(&resolved_w)
            .and_then(|w| w.owner_root.clone())
            .unwrap_or_else(|| g.active_root_address.clone());
        let linked = resolve_persona_root_by_query_locked(&g, &target_q).unwrap_or(target_q);
        Ok(assoc::Association::derive_iter([
            (fit!("type"), fit!("IdentityLinkSent")),
            (fit!("ok"), true.fit()),
            (fit!("current_address"), owner.fit()),
            (fit!("linked_address"), linked.fit()),
        ])
        .fit())
    })
    .await
    .map_err(|e| format!("personas/unmask task error: {e}"))?
}

async fn handle_personas_introduce(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (party_a, party_b) =
        extract_pair_arg(arg, "personas/introduce", &["party-a", "a"], &["party-b", "b"])?;
    introduce_parties_async(node, party_a, party_b).await
}

async fn handle_personas_link(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (weave_id, target_raw, role, label, primary, self_is_proxy) = if let Some(s) =
        item_as_str(&arg)
    {
        (None, s, "persona".to_string(), None, None, false)
    } else if let Some(entries) = extract_assoc_entries(&arg) {
        let tgt = entries
            .get("target")
            .or_else(|| entries.get("target_address"))
            .or_else(|| entries.get("address"))
            .and_then(item_as_str)
            .ok_or_else(|| "personas/link requires `[target \"<address>\"]`.".to_string())?;
        let wid = entries
            .get("weave")
            .or_else(|| entries.get("weave_id"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());
        let rl = entries
            .get("role")
            .and_then(item_as_str)
            .unwrap_or_else(|| "persona".to_string());
        let lbl = entries
            .get("label")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());
        let prim = entries
            .get("primary")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());
        let sip = entries
            .get("self_is_proxy?")
            .is_some_and(axiom::is_truthy);
        (wid, tgt, rl, lbl, prim, sip)
    } else {
        return Err(
            "personas/link requires a target address string or `[[target \"...\"] ...]` association."
                .to_string(),
        );
    };

    tokio::task::spawn_blocking(move || {
        let out = node.write_identity_link_assertion(
            weave_id.clone(),
            target_raw.clone(),
            role.clone(),
            label,
            primary,
            self_is_proxy,
            false,
        );
        if !out.ok {
            return Err(out
                .error_message
                .unwrap_or_else(|| "personas/link failed".to_string()));
        }
        let active = node.inner.lock().unwrap().active_root_address.clone();
        Ok(assoc::Association::derive_iter([
            (fit!("type"), fit!("IdentityLinkAsserted")),
            (fit!("ok"), true.fit()),
            (fit!("source_address"), active.fit()),
            (fit!("target_address"), target_raw.trim().to_string().fit()),
            (fit!("role"), role.fit()),
        ])
        .fit())
    })
    .await
    .map_err(|e| format!("personas/link task error: {e}"))?
}

async fn handle_personas_unlink(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (weave_id, target_raw) = if let Some(s) = item_as_str(&arg) {
        (None, s)
    } else if let Some(entries) = extract_assoc_entries(&arg) {
        let tgt = entries
            .get("target")
            .or_else(|| entries.get("target_address"))
            .or_else(|| entries.get("address"))
            .and_then(item_as_str)
            .ok_or_else(|| "personas/unlink requires `[target \"<address>\"]`.".to_string())?;
        let wid = entries
            .get("weave")
            .or_else(|| entries.get("weave_id"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());
        (wid, tgt)
    } else {
        return Err(
            "personas/unlink requires a target address string or `[[target \"...\"] ...]` association."
                .to_string(),
        );
    };

    tokio::task::spawn_blocking(move || {
        let out = node.revoke_identity_link(weave_id, target_raw.clone());
        if !out.ok {
            return Err(out
                .error_message
                .unwrap_or_else(|| "personas/unlink failed".to_string()));
        }
        let active = node.inner.lock().unwrap().active_root_address.clone();
        Ok(assoc::Association::derive_iter([
            (fit!("type"), fit!("IdentityLinkRevoked")),
            (fit!("ok"), true.fit()),
            (fit!("source_address"), active.fit()),
            (fit!("target_address"), target_raw.trim().to_string().fit()),
        ])
        .fit())
    })
    .await
    .map_err(|e| format!("personas/unlink task error: {e}"))?
}

async fn handle_personas_resolve(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (target_addr, weave_id) = if let Some(s) = item_as_str(&arg) {
        (s, None)
    } else if let Some(entries) = extract_assoc_entries(&arg) {
        let addr = entries
            .get("address")
            .or_else(|| entries.get("signer_address"))
            .or_else(|| entries.get("author_id"))
            .or_else(|| entries.get("target"))
            .and_then(item_as_str)
            .ok_or_else(|| "personas/resolve requires an address.".to_string())?;
        let wid = entries
            .get("weave")
            .or_else(|| entries.get("weave_id"))
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty());
        (addr, wid)
    } else {
        return Err(
            "personas/resolve requires a root address string or association.".to_string(),
        );
    };

    tokio::task::spawn_blocking(move || {
        let view = node.explain_identity_resolution(target_addr, weave_id);
        Ok(identity_resolution_view_to_item(&view))
    })
    .await
    .map_err(|e| format!("personas/resolve task error: {e}"))?
}

async fn handle_personas_encryption_key(
    node: Arc<SubverseNode>,
    _arg: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    if let Some(entries) = extract_assoc_entries(&keys.dh_assoc) {
        let pairs: Vec<(assoc::KeyItem, Item)> = entries
            .into_iter()
            .filter(|(k, _)| k != "secret")
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        Ok(assoc::Association::derive_iter(pairs).fit())
    } else {
        Ok(keys.dh_assoc)
    }
}

async fn handle_personas_shared_secret(
    node: Arc<SubverseNode>,
    peer_key: Item,
) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let guard = node.inner.lock().unwrap();
    let contacts_map = guard
        .persona_contacts
        .get(&keys.root_address)
        .unwrap_or(&guard.contacts);

    let mut matched_contact: Option<&PeerContactInfo> = None;
    if let Some(addr_str) = item_as_str(&peer_key) {
        let clean = addr_str.trim();
        matched_contact = contacts_map.get(clean);
    }
    if matched_contact.is_none() {
        if let Some(entries) = extract_assoc_entries(&peer_key) {
            if let Some(addr) = entries
                .get("address")
                .or_else(|| entries.get("root_address"))
                .and_then(item_as_str)
            {
                matched_contact = contacts_map.get(addr.trim());
            }
            if matched_contact.is_none() {
                if let Some(pk) = entries
                    .get("public")
                    .or_else(|| entries.get("pubkey"))
                    .or_else(|| entries.get("dh_pubkey"))
                    .and_then(extract_var_bytes)
                {
                    matched_contact = contacts_map.values().find(|c| c.dh_pubkey == pk);
                }
            }
        }
    }
    if matched_contact.is_none() {
        if let Some(pk) = extract_var_bytes(&peer_key) {
            matched_contact = contacts_map.values().find(|c| c.dh_pubkey == pk);
        }
    }
    let contact = matched_contact.ok_or_else(|| {
        "personas/shared-secret requires a trusted contact root address, SubverseIdentity, or contact kem-key."
            .to_string()
    })?;
    let shared = derive_contact_symmetric_secret(
        &keys.root_address,
        &contact.root_address,
        contact.dm_out_secret.as_ref(),
        contact.dm_in_secret.as_ref(),
    )
    .ok_or_else(|| {
        format!(
            "Bidirectional KEM DM secrets with contact {} have not converged yet.",
            contact.root_address
        )
    })?;
    Ok(shared.to_vec().fit())
}

fn build_trust_scope_item_for_keys(
    keys: &NodeKeys,
    role_caps: &HashMap<String, StreamWriteCap>,
) -> Item {
    let contacts_sids: Vec<Item> = keys
        .all_contacts_stream_ids(role_caps)
        .into_iter()
        .map(|s| s.fit())
        .collect();
    let mut own_streams: Vec<Item> = Vec::new();
    let mut seen_own: HashSet<String> = HashSet::new();
    let mut push_own = |sid: String| {
        if !sid.is_empty() && seen_own.insert(sid.clone()) {
            own_streams.push(sid.fit());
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
    if keys.persona_index == 0 {
        push_own(VIEW_OS_CONTACTS.to_string());
        push_own(VIEW_OS_CALENDAR.to_string());
    }
    let ts_word = serialize::parse("trusted-scope".to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
        .unwrap_or_else(|| fit!("trusted-scope"));
    let scope_items: Vec<Item> = vec![
        ts_word,
        keys.root_address.clone().fit(),
        List::derive_iter(contacts_sids).fit(),
        List::derive_iter(own_streams).fit(),
    ];
    List::derive_iter(scope_items).fit()
}

async fn handle_personas_trust_scope(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let keys = node.keys_snapshot();
    let guard = node.inner.lock().unwrap();
    if item_as_str(&arg).as_deref() == Some("all") {
        let empty_roles = HashMap::new();
        let mut scopes: Vec<Item> = Vec::new();
        for root in &guard.personas_order {
            if let Some(pkeys) = guard.personas_keys.get(root) {
                let proles = guard.persona_role_caps.get(root).unwrap_or(&empty_roles);
                scopes.push(build_trust_scope_item_for_keys(pkeys, proles));
            }
        }
        if scopes.is_empty() {
            scopes.push(build_trust_scope_item_for_keys(&keys, &guard.role_caps));
        }
        return Ok(List::derive_iter(scopes).fit());
    }
    Ok(build_trust_scope_item_for_keys(&keys, &guard.role_caps))
}

async fn handle_personas_upgrade_hop1(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (phrase, passphrase) = if let Some(s) = item_as_str(&arg) {
        (s, String::new())
    } else if let Some(entries) = extract_assoc_entries(&arg) {
        let p = entries
            .get("phrase")
            .or_else(|| entries.get("mnemonic"))
            .and_then(item_as_str)
            .ok_or_else(|| {
                "personas/upgrade-hop1 association requires [phrase \"...\"] (and optional [passphrase \"...\"])."
                    .to_string()
            })?;
        let pp = entries
            .get("passphrase")
            .and_then(item_as_str)
            .unwrap_or_default();
        (p, pp)
    } else if let Item::List(l) = arg {
        if l.is_empty() || l.len() > 2 {
            return Err(
                "personas/upgrade-hop1 expects a 12-word phrase string, [phrase passphrase], or [[phrase \"...\"] [passphrase \"...\"]]."
                    .to_string(),
            );
        }
        let p = item_as_str(l.index(0))
            .ok_or_else(|| "personas/upgrade-hop1 phrase must be a string.".to_string())?;
        let pp = if l.len() == 2 {
            item_as_str(l.index(1))
                .ok_or_else(|| "personas/upgrade-hop1 passphrase must be a string.".to_string())?
        } else {
            String::new()
        };
        (p, pp)
    } else {
        return Err(
            "personas/upgrade-hop1 expects a 12-word phrase string or [[phrase \"...\"] [passphrase \"...\"]]."
                .to_string(),
        );
    };

    tokio::task::spawn_blocking(move || {
        let out = node.upgrade_delegation_with_mnemonic(phrase, passphrase);
        if !out.ok {
            return Err(out
                .error_message
                .unwrap_or_else(|| "upgrade-hop1 failed".to_string()));
        }
        let info = node.device_delegation_info();
        Ok(assoc::Association::derive_iter([
            (fit!("type"), fit!("DelegationUpgraded")),
            (fit!("ok"), true.fit()),
            (fit!("address"), info.root_address.fit()),
            (fit!("device_slot"), info.device_slot_hex.fit()),
            (fit!("hop_depth"), Item::Int(info.hop_depth as i64)),
        ])
        .fit())
    })
    .await
    .map_err(|e| format!("personas/upgrade-hop1 task error: {e}"))?
}

// ---------------------------------------------------------------------------
// Notify handlers (swap semantics: `[target [prog]]` runs `prog` on `[old_val]`
// and returns a copy of `old_val`; `[]` reads, `[🔳]` resets to inherited/factory default)
// ---------------------------------------------------------------------------

fn extract_swap_target_and_prog(
    arg: Item,
    op: &str,
    target_keys: &[&str],
) -> Result<(String, Item), String> {
    if let Some(s) = item_as_str(&arg) {
        return Ok((s, List::new().fit()));
    }
    if let Some(entries) = extract_assoc_entries(&arg) {
        let tgt = target_keys
            .iter()
            .find_map(|k| entries.get(*k).and_then(item_as_str))
            .ok_or_else(|| format!("{op} assoc requires [{} ...]", target_keys[0]))?;
        let prog = entries
            .get("program")
            .or_else(|| entries.get("swap"))
            .or_else(|| entries.get("predicate"))
            .cloned()
            .unwrap_or_else(|| List::new().fit());
        return Ok((tgt, prog));
    }
    if let Item::List(l) = arg {
        if l.len() == 1 {
            let tgt = item_as_str(l.index(0))
                .ok_or_else(|| format!("{op} target must be a string."))?;
            return Ok((tgt, List::new().fit()));
        }
        if l.len() == 2 {
            let tgt = item_as_str(l.index(0))
                .ok_or_else(|| format!("{op} target must be a string."))?;
            return Ok((tgt, l.index(1).clone()));
        }
    }
    Err(format!(
        "{op} expects [target [prog]] (or bare target string to read)."
    ))
}

fn parse_policy_item(pred_src: String) -> Item {
    serialize::parse(pred_src)
        .ok()
        .and_then(|mut l| l.pop_front())
        .unwrap_or_else(|| {
            let fallback: Vec<Item> = vec![fit!("all")];
            List::derive_iter(fallback).fit()
        })
}

async fn handle_notify_policy_swap(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    use kcats::types::container::pipe::materialize::{
        eval_swap_program, DEFAULT_SNIPPET_MAX_STEPS,
    };

    let (wid_q, prog) = extract_swap_target_and_prog(arg, "notify/policy", &["weave", "weave_id"])?;
    let old_policy = {
        let guard = node.inner.lock().unwrap();
        let wid = lookup_weave_id_flexible(&guard.weaves, &wid_q)
            .ok_or_else(|| format!("Unknown weave: \"{wid_q}\""))?;
        let w = guard
            .weaves
            .get(&wid)
            .ok_or_else(|| format!("Unknown weave: \"{wid_q}\""))?;
        let pred_src = w
            .explicit_notify_policy
            .clone()
            .or_else(|| guard.category_defaults.get(&w.category).cloned())
            .unwrap_or_else(|| default_predicate_for_category(w.category).to_string());
        parse_policy_item(pred_src)
    };

    if matches!(&prog, Item::List(l) if l.is_empty()) {
        return Ok(old_policy);
    }

    let next_policy = eval_swap_program(old_policy.clone(), prog, DEFAULT_SNIPPET_MAX_STEPS)
        .await
        .map_err(|e| format!("notify/policy swap failed: {e:?}"))?;

    if matches!(&next_policy, Item::List(l) if l.is_empty()) {
        let _ = reset_notify_async(node, wid_q).await?;
    } else {
        let _ = set_notify_when_async(node, wid_q, next_policy).await?;
    }
    Ok(old_policy)
}

async fn handle_notify_default_swap(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    use kcats::types::container::pipe::materialize::{
        eval_swap_program, DEFAULT_SNIPPET_MAX_STEPS,
    };

    let (cat_str, prog) = extract_swap_target_and_prog(arg, "notify/default", &["category"])?;
    let Some(cat) = parse_category_key(&cat_str) else {
        return Err(format!(
            "Unknown category '{cat_str}' (expected dm, group, merchant, agent, custom)."
        ));
    };

    let old_default = {
        let guard = node.inner.lock().unwrap();
        let pred_src = guard
            .category_defaults
            .get(&cat)
            .cloned()
            .unwrap_or_else(|| default_predicate_for_category(cat).to_string());
        parse_policy_item(pred_src)
    };

    if matches!(&prog, Item::List(l) if l.is_empty()) {
        return Ok(old_default);
    }

    let next_default = eval_swap_program(old_default.clone(), prog, DEFAULT_SNIPPET_MAX_STEPS)
        .await
        .map_err(|e| format!("notify/default swap failed: {e:?}"))?;

    let prefs_bytes = if matches!(&next_default, Item::List(l) if l.is_empty()) {
        let mut guard = node.inner.lock().unwrap();
        guard.category_defaults.remove(&cat);
        let cat_defaults = guard.category_defaults.clone();
        for w in guard.weaves.values_mut() {
            if w.category == cat {
                sync_weave_notify_summary(w, &cat_defaults);
            }
        }
        serialize_notify_prefs_bytes(&guard)
    } else {
        let pred_src = item_to_predicate_source(&next_default);
        let (canon, _) = parse_notify_predicate_quotation(&pred_src)?;
        let mut guard = node.inner.lock().unwrap();
        guard.category_defaults.insert(cat, canon);
        let cat_defaults = guard.category_defaults.clone();
        for w in guard.weaves.values_mut() {
            if w.category == cat {
                sync_weave_notify_summary(w, &cat_defaults);
            }
        }
        serialize_notify_prefs_bytes(&guard)
    };

    if let Some(bytes) = prefs_bytes {
        let _ = node.host.secure_set(NOTIFY_PREFS_KEY.to_string(), bytes);
    }
    Ok(old_default)
}

// ---------------------------------------------------------------------------
// OS handlers (TODO: migrate OS/platform pipes to base kcats)
// ---------------------------------------------------------------------------

fn spawn_os_watch_pipe(
    node_weak: &Weak<SubverseNode>,
    aborts: &mut Vec<AbortHandle>,
    domain: OsDataDomain,
) -> Item {
    let (handoff, rx) = Handoff::unbounded_sink();
    let weak = node_weak.clone();
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let Some(node) = weak.upgrade() else {
                break;
            };
            let (_arg, reply_tx) = extract_pipe_request(raw);
            if let Some(tx) = reply_tx {
                OsPimHub::subscribe_into_sender(node, domain, tx);
            }
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

fn spawn_os_location_pipe(
    node_weak: &Weak<SubverseNode>,
    aborts: &mut Vec<AbortHandle>,
) -> Item {
    let (handoff, rx) = Handoff::unbounded_sink();
    let weak = node_weak.clone();
    let handle = TOKIO_RT.spawn(async move {
        while let Ok(raw) = rx.recv_async().await {
            let Some(node) = weak.upgrade() else {
                break;
            };
            let (arg, reply_tx) = extract_pipe_request(raw);
            if let Some(tx) = reply_tx {
                OsPimHub::subscribe_location_into_sender(node, arg, tx);
            }
        }
    });
    aborts.push(handle.abort_handle());
    Item::Handoff(Box::new(handoff))
}

async fn handle_os_share_location(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let (stream_item, _info) = start_live_location_share_async(node, arg).await?;
    Ok(stream_item)
}

async fn handle_os_location_shares(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    let shares = node.os_pim_hub.active_location_shares();
    Ok(active_shares_list_item(&shares))
}

async fn handle_os_stop_location(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let target = match &arg {
        Item::Nothing => None,
        Item::List(l) if l.is_empty() => None,
        Item::StreamIn(s) => Some(s.stream_id.clone()),
        _ => item_as_str(&arg).or_else(|| {
            extract_assoc_entries(&arg).and_then(|e| {
                e.get("stream_id")
                    .or_else(|| e.get("stream-id"))
                    .or_else(|| e.get("id"))
                    .and_then(crate::mapper::resolve_stream_id_field)
            })
        }),
    };
    let stopped = stop_location_share_async(node.clone(), target).await;
    let remaining = node.os_pim_hub.active_location_shares();
    Ok(assoc_from_pairs(vec![
        ("ok", true.fit()),
        ("stopped", Item::Int(stopped as i64)),
        ("active_shares", active_shares_list_item(&remaining)),
    ]))
}

async fn handle_os_open(node: Arc<SubverseNode>, target: Item) -> Result<Item, String> {
    open_external_target_async(node, target).await
}

async fn handle_os_status(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    let contacts_perm = node.host.os_permission_status(OsDataDomain::Contacts);
    let calendar_perm = node.host.os_permission_status(OsDataDomain::Calendar);
    let location_perm = node.host.os_permission_status(OsDataDomain::Location);
    let cs = node
        .os_pim_hub
        .status_summary(OsDataDomain::Contacts, contacts_perm);
    let cal = node
        .os_pim_hub
        .status_summary(OsDataDomain::Calendar, calendar_perm);
    let loc = node
        .os_pim_hub
        .status_summary(OsDataDomain::Location, location_perm);
    let shares = node.os_pim_hub.active_location_shares();
    Ok(assoc_from_pairs(vec![
        ("contacts", os_summary_to_item(&cs)),
        ("calendar", os_summary_to_item(&cal)),
        ("location", os_summary_to_item(&loc)),
        ("location_shares", active_shares_list_item(&shares)),
    ]))
}

async fn handle_os_add_native(node: Arc<SubverseNode>, target: Item) -> Result<Item, String> {
    let domain = tokio::task::spawn_blocking(move || node.present_item_in_native_app(&target))
        .await
        .map_err(|e| format!("task join error: {e}"))??;
    Ok(assoc_from_pairs(vec![
        ("ok", true.fit()),
        ("domain", domain.fit()),
    ]))
}

async fn handle_os_timezone(_node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    let explicit_epoch_ms = match &arg {
        Item::Nothing => None,
        Item::List(l) if l.is_empty() => None,
        _ => mapper::item_as_i64(&arg).or_else(|| {
            extract_assoc_entries(&arg).and_then(|e| {
                e.get("epoch_ms")
                    .or_else(|| e.get("timestamp"))
                    .or_else(|| e.get("sent_at"))
                    .and_then(mapper::item_as_i64)
            })
        }),
    };
    let info = crate::timezone::system_timezone_info(explicit_epoch_ms);
    let mut pairs = vec![
        ("type", fit!("TimeZone")),
        ("name", info.name.fit()),
        ("offset", info.offset.fit()),
        ("offset_seconds", Item::Int(info.offset_seconds)),
        ("offset_minutes", Item::Int(info.offset_minutes)),
        ("local_iso", info.local_iso.fit()),
    ];
    if explicit_epoch_ms.is_some() {
        pairs.push(("epoch_ms", Item::Int(info.epoch_ms)));
        pairs.push(("display", info.display.fit()));
    }
    Ok(assoc_from_pairs(pairs))
}

// ---------------------------------------------------------------------------
// Backup handlers (F2F blind manifest, offer, acceptance, quota + half-life decay)
// ---------------------------------------------------------------------------

async fn handle_backup_offer(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    create_backup_offer_async(node, arg).await
}

async fn handle_backup_accept(node: Arc<SubverseNode>, arg: Item) -> Result<Item, String> {
    accept_backup_offer_async(node, arg).await
}

async fn handle_backup_status(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    backup_status_async(node).await
}

async fn handle_backup_health(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    backup_health_async(node).await
}

async fn handle_backup_sync(node: Arc<SubverseNode>, _arg: Item) -> Result<Item, String> {
    let (manifest_cap, target_count, est_bytes) = refresh_backup_manifest_async(&node).await?;
    Ok(assoc::Association::derive_iter([
        (fit!("type"), fit!("BackupManifest")),
        (fit!("stream_id"), manifest_cap.stream_id.fit()),
        (fit!("target_count"), Item::Int(target_count as i64)),
        (fit!("estimated_bytes"), Item::Int(est_bytes as i64)),
    ])
    .fit())
}
