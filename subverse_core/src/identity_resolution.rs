use crate::*;
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug, Clone)]
pub(crate) struct RawSameActorEdge {
    pub(crate) source_address: String,
    pub(crate) target_address: String,
    pub(crate) asserter: String,
    pub(crate) stream_id: String,
    pub(crate) stream_kind: String,
    pub(crate) role: String,
    pub(crate) label: Option<String>,
    pub(crate) primary: Option<String>,
    pub(crate) revoked: bool,
    pub(crate) verified_at_ms: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct RawIntroducedEdge {
    pub(crate) source_address: String,
    pub(crate) target_address: String,
    pub(crate) asserter: String,
    pub(crate) stream_id: String,
    pub(crate) timestamp_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct RawIdentityLinkGraph {
    pub(crate) same_actor_edges: Vec<RawSameActorEdge>,
    pub(crate) introduced_edges: Vec<RawIntroducedEdge>,
    pub(crate) dead_roots: HashSet<String>,
}

fn strip_subverse_prefix(raw: &str) -> String {
    raw.trim()
        .strip_prefix("subverse_")
        .unwrap_or(raw.trim())
        .to_string()
}

impl RawIdentityLinkGraph {
    /// Loads raw `same_actor_as` and `introduced` edges from `GraphStore`.
    /// Must NOT be called while holding `SubverseNode.inner`.
    pub(crate) fn load_from_db(db_path: &Path) -> Self {
        let Ok(shared) = kcats_db::open_shared_store(db_path) else {
            return Self::default();
        };
        let Ok(store) = shared.lock() else {
            return Self::default();
        };

        let mut same_actor_edges = Vec::new();
        let mut candidate_roots = HashSet::new();

        if let Ok(mut stmt) = store.connection().prepare(
            "SELECT e.source_id, e.target_id, e.properties, e.timestamp, e._stream_id, e._asserter, e._stream_kind
             FROM current_edges e
             WHERE e.relation = 'same_actor_as'",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2).unwrap_or_default(),
                    r.get::<_, i64>(3).unwrap_or(0),
                    r.get::<_, String>(4).unwrap_or_default(),
                    r.get::<_, String>(5).unwrap_or_default(),
                    r.get::<_, String>(6).unwrap_or_default(),
                ))
            }) {
                for row in rows.flatten() {
                    let (src_raw, dst_raw, props_str, ts_sec, stream_id, asserter, stream_kind) =
                        row;
                    let src = strip_subverse_prefix(&src_raw);
                    let dst = strip_subverse_prefix(&dst_raw);
                    if src.is_empty() || dst.is_empty() || src == dst {
                        continue;
                    }
                    let mut role = "persona".to_string();
                    let mut label: Option<String> = None;
                    let mut primary: Option<String> = None;
                    let mut revoked = false;
                    let mut verified_at_ms = ts_sec.saturating_mul(1000);

                    if let Ok(serde_json::Value::Object(map)) = serde_json::from_str(&props_str) {
                        if let Some(r) = map.get("role").and_then(|v| v.as_str()) {
                            let r_low = r.trim().to_ascii_lowercase();
                            if r_low == "proxy" || r_low == "persona" {
                                role = r_low;
                            }
                        }
                        if let Some(l) = map
                            .get("label")
                            .and_then(|v| v.as_str())
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                        {
                            label = Some(l.to_string());
                        }
                        if let Some(p) = map
                            .get("primary")
                            .and_then(|v| v.as_str())
                            .map(strip_subverse_prefix)
                            .filter(|s| !s.is_empty())
                        {
                            primary = Some(p);
                        }
                        if let Some(rv_val) = map.get("revoked") {
                            revoked = rv_val.as_bool() == Some(true)
                                || rv_val.as_str().is_some_and(|s| {
                                    s == "✅" || s.eq_ignore_ascii_case("true")
                                });
                        }
                        if let Some(vms) = map.get("verified_at_ms").and_then(|v| v.as_i64()) {
                            if vms > 0 {
                                verified_at_ms = vms;
                            }
                        }
                    }

                    candidate_roots.insert(src.clone());
                    candidate_roots.insert(dst.clone());
                    same_actor_edges.push(RawSameActorEdge {
                        source_address: src,
                        target_address: dst,
                        asserter: asserter.trim().to_string(),
                        stream_id,
                        stream_kind,
                        role,
                        label,
                        primary,
                        revoked,
                        verified_at_ms,
                    });
                }
            }
        }

        let mut dead_roots = HashSet::new();
        for addr in &candidate_roots {
            if let Ok(bytes) = decode_digest_32(addr) {
                if store.dead_identity_reason(&bytes).ok().flatten().is_some() {
                    dead_roots.insert(addr.clone());
                }
            }
        }

        let mut introduced_edges = Vec::new();
        if !same_actor_edges.is_empty() {
            if let Ok(mut stmt) = store.connection().prepare(
                "SELECT e.source_id, e.target_id, e.timestamp, e._stream_id, e._asserter
                 FROM current_edges e
                 WHERE e.relation = 'introduced'",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2).unwrap_or(0),
                        r.get::<_, String>(3).unwrap_or_default(),
                        r.get::<_, String>(4).unwrap_or_default(),
                    ))
                }) {
                    for (s_raw, t_raw, ts_sec, sid, asserter) in rows.flatten() {
                        let s = strip_subverse_prefix(&s_raw);
                        let t = strip_subverse_prefix(&t_raw);
                        if !s.is_empty() && !t.is_empty() && s != t {
                            introduced_edges.push(RawIntroducedEdge {
                                source_address: s,
                                target_address: t,
                                asserter: asserter.trim().to_string(),
                                stream_id: sid,
                                timestamp_ms: ts_sec.saturating_mul(1000),
                            });
                        }
                    }
                }
            }
        }

        Self {
            same_actor_edges,
            introduced_edges,
            dead_roots,
        }
    }
}

impl SubverseNode {
    /// Returns `commit_clock`-cached `RawIdentityLinkGraph` from `GraphStore`.
    /// Must NOT be called while holding `self.inner`.
    pub(crate) fn cached_identity_link_graph(&self) -> Arc<RawIdentityLinkGraph> {
        if let Some(clock_seq) = read_db_commit_seq(&self.db_path) {
            {
                let guard = self.db_relations_cache.lock().unwrap();
                if guard.identity_links_commit_seq == clock_seq {
                    return Arc::clone(&guard.identity_link_graph);
                }
            }
            let loaded = Arc::new(RawIdentityLinkGraph::load_from_db(&self.db_path));
            let mut guard = self.db_relations_cache.lock().unwrap();
            guard.identity_links_commit_seq = clock_seq;
            guard.identity_link_graph = Arc::clone(&loaded);
            return loaded;
        }
        Arc::new(RawIdentityLinkGraph::load_from_db(&self.db_path))
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn write_identity_link_assertion(
        &self,
        weave_id: Option<String>,
        target_address: String,
        role: String,
        label: Option<String>,
        explicit_primary: Option<String>,
        self_is_proxy: bool,
        revoked: bool,
    ) -> EvalOutcome {
        let keys = self.keys_snapshot();
        if !keys.provisioned || keys.root_address.is_empty() {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Complete key setup before asserting identity links.".to_string()),
                stack_depth: d,
            };
        }
        let target_clean = strip_subverse_prefix(&target_address);
        if target_clean.is_empty() || decode_digest_32(&target_clean).is_err() {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some(format!("Invalid Subverse root address: \"{target_address}\"")),
                stack_depth: d,
            };
        }
        if target_clean == keys.root_address {
            let d = self.inner.lock().unwrap().env.stack.len() as u32;
            return EvalOutcome {
                ok: false,
                error_message: Some("Cannot link an identity to itself.".to_string()),
                stack_depth: d,
            };
        }
        if keys.is_anonymous {
            let _ = self.ensure_persona_root_published(&keys.root_address);
        }

        let norm_role = if role.trim().eq_ignore_ascii_case("proxy") {
            "proxy"
        } else {
            "persona"
        };
        let eff_primary = explicit_primary
            .map(|p| strip_subverse_prefix(&p))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (norm_role == "proxy").then(|| {
                    if self_is_proxy {
                        target_clean.clone()
                    } else {
                        keys.root_address.clone()
                    }
                })
            });

        let now_ms = now_epoch_ms();
        let edge_item = build_same_actor_edge_item_ext(
            &keys.root_address,
            &target_clean,
            now_ms,
            &keys.root_address,
            Some(norm_role),
            label.as_deref(),
            eff_primary.as_deref(),
            revoked,
        );

        let mut writes = Vec::new();
        let (peer_assoc, touched_wid, depth) = {
            let mut guard = self.inner.lock().unwrap();
            let d = guard.env.stack.len() as u32;
            let mut resolved_wid: Option<String> = None;
            if let Some(ref wid_q) = weave_id.as_ref().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                let Some(wid) = lookup_weave_id_for_active(&guard, wid_q) else {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(format!("Unknown weave: \"{wid_q}\"")),
                        stack_depth: d,
                    };
                };
                if let Err(msg) =
                    ensure_weave_writable_by_active(&guard, &guard.active_root_address, &wid)
                {
                    return EvalOutcome {
                        ok: false,
                        error_message: Some(msg),
                        stack_depth: d,
                    };
                }
                if let Some(out_cap) = guard
                    .weaves
                    .get(&wid)
                    .and_then(|w| w.output_caps.first().cloned())
                {
                    writes.push((out_cap, vec![edge_item.clone()]));
                }
                resolved_wid = Some(wid);
            }

            let src_name = guard.public_identity.display_name.clone();
            let dst_name = label
                .clone()
                .or_else(|| guard.contacts.get(&target_clean).map(|c| c.device_name.clone()))
                .unwrap_or_else(|| target_clean.clone());
            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_trusted_identity_node_item(&keys.root_address, &src_name),
                &mut writes,
            );
            queue_role_write(
                &keys,
                &mut guard,
                "contacts",
                build_trusted_identity_node_item(&target_clean, &dst_name),
                &mut writes,
            );
            queue_role_write(&keys, &mut guard, "contacts", edge_item, &mut writes);
            (guard.peer_assoc.clone(), resolved_wid, d)
        };

        flush_pending_writes_sync(&peer_assoc, writes);
        let _ = self.weave_seq_tx.send_modify(|s| *s = s.wrapping_add(1));
        if let Some(wid) = touched_wid {
            self.host.on_event(NodeEvent::WeaveUpdated { weave_id: wid });
        }
        EvalOutcome {
            ok: true,
            error_message: None,
            stack_depth: depth,
        }
    }
}

#[derive(Debug, Clone)]
struct AuthenticatedAssertion {
    from_address: String,
    to_address: String,
    role: String,
    label: Option<String>,
    primary: Option<String>,
    scope: String,
    stream_id: String,
    verified_at_ms: i64,
    revoked: bool,
}

#[derive(Debug, Clone)]
struct MutualEdge {
    proxy_leaf: Option<String>,
    label: Option<String>,
}

#[derive(Debug, Clone)]
pub(crate) struct ResolvedAuthor {
    pub(crate) canonical_id: String,
    pub(crate) canonical_name: String,
    pub(crate) is_own: bool,
    pub(crate) signer_id: Option<String>,
    pub(crate) signer_label: Option<String>,
}

pub(crate) struct IdentityResolver {
    primary_local_root: Option<String>,
    weave_owner_root: Option<String>,
    local_named_order: Vec<String>,
    local_anon_set: HashSet<String>,
    all_local_ids: HashSet<String>,
    direct_contacts: HashMap<String, i64>,
    wot_hops: HashMap<String, (u32, i64)>,
    directed: HashMap<(String, String), AuthenticatedAssertion>,
    mutual_adj: HashMap<String, Vec<(String, MutualEdge)>>,
}

impl IdentityResolver {
    pub(crate) fn from_session(
        raw: &RawIdentityLinkGraph,
        guard: &SessionInner,
        weave_owner_root: Option<&str>,
    ) -> Self {
        let all_local_vec = local_identity_list(guard);
        let all_local_ids: HashSet<String> = all_local_vec.into_iter().collect();

        let primary_local_root = guard
            .personas_order
            .first()
            .cloned()
            .filter(|s| !s.is_empty())
            .or_else(|| {
                (!guard.public_identity.address.is_empty())
                    .then(|| guard.public_identity.address.clone())
            });

        let mut local_named_order = Vec::new();
        let mut local_anon_set = HashSet::new();
        for addr in &guard.personas_order {
            if addr.is_empty() {
                continue;
            }
            let is_anon = guard
                .personas_keys
                .get(addr)
                .map(|k| k.is_anonymous)
                .unwrap_or(false);
            if is_anon {
                local_anon_set.insert(addr.clone());
            } else if !local_named_order.contains(addr) {
                local_named_order.push(addr.clone());
            }
        }
        if let Some(ref p0) = primary_local_root {
            if !local_anon_set.contains(p0) && !local_named_order.contains(p0) {
                local_named_order.insert(0, p0.clone());
            }
        }

        let mut trusted_vault_streams = HashSet::new();
        for (addr, pk) in &guard.personas_keys {
            let rcaps = guard.persona_role_caps.get(addr).unwrap_or(&guard.role_caps);
            for sid in pk.all_contacts_stream_ids(rcaps) {
                trusted_vault_streams.insert(sid);
            }
        }

        let mut direct_contacts: HashMap<String, i64> = HashMap::new();
        for cmap in guard.persona_contacts.values() {
            for addr in cmap.keys() {
                direct_contacts.entry(addr.clone()).or_insert(0);
            }
        }
        for addr in guard.contacts.keys() {
            direct_contacts.entry(addr.clone()).or_insert(0);
        }

        let mut directed: HashMap<(String, String), AuthenticatedAssertion> = HashMap::new();
        for e in &raw.same_actor_edges {
            if raw.dead_roots.contains(&e.source_address)
                || raw.dead_roots.contains(&e.target_address)
            {
                continue;
            }
            let is_vault = trusted_vault_streams.contains(&e.stream_id);
            let is_self_signed = !e.asserter.is_empty() && e.asserter == e.source_address;
            if !is_self_signed && !is_vault {
                continue;
            }
            let scope = if is_vault {
                "vault".to_string()
            } else if e.stream_id == e.source_address || e.stream_kind == "root" {
                "public".to_string()
            } else {
                "weave".to_string()
            };

            let key = (e.source_address.clone(), e.target_address.clone());
            let replace = match directed.get(&key) {
                None => true,
                Some(prev) => e.verified_at_ms >= prev.verified_at_ms,
            };
            if replace {
                directed.insert(
                    key,
                    AuthenticatedAssertion {
                        from_address: e.source_address.clone(),
                        to_address: e.target_address.clone(),
                        role: e.role.clone(),
                        label: e.label.clone(),
                        primary: e.primary.clone(),
                        scope,
                        stream_id: e.stream_id.clone(),
                        verified_at_ms: e.verified_at_ms,
                        revoked: e.revoked,
                    },
                );
            }
        }

        let mut mutual_adj: HashMap<String, Vec<(String, MutualEdge)>> = HashMap::new();
        let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
        for ((u, v), uv) in &directed {
            if uv.revoked {
                continue;
            }
            let pair = if u < v {
                (u.clone(), v.clone())
            } else {
                (v.clone(), u.clone())
            };
            if !seen_pairs.insert(pair) {
                continue;
            }
            let Some(vu) = directed.get(&(v.clone(), u.clone())) else {
                continue;
            };
            if vu.revoked {
                continue;
            }

            let proxy_leaf = infer_proxy_leaf(u, v, uv, vu);
            let label = uv.label.clone().or_else(|| vu.label.clone());
            let edge = MutualEdge { proxy_leaf, label };
            mutual_adj
                .entry(u.clone())
                .or_default()
                .push((v.clone(), edge.clone()));
            mutual_adj
                .entry(v.clone())
                .or_default()
                .push((u.clone(), edge));
        }
        for nbrs in mutual_adj.values_mut() {
            nbrs.sort_by(|a, b| a.0.cmp(&b.0));
        }

        let mut wot_hops: HashMap<String, (u32, i64)> = HashMap::new();
        if !mutual_adj.is_empty() {
            let mut intro_adj: HashMap<String, Vec<(String, i64)>> = HashMap::new();
            for ie in &raw.introduced_edges {
                if ie.asserter == ie.source_address
                    || trusted_vault_streams.contains(&ie.stream_id)
                {
                    intro_adj
                        .entry(ie.source_address.clone())
                        .or_default()
                        .push((ie.target_address.clone(), ie.timestamp_ms));
                }
            }
            let mut q: VecDeque<(String, u32, i64)> = VecDeque::new();
            for loc in &all_local_ids {
                if loc != "You" && !loc.is_empty() {
                    wot_hops.insert(loc.clone(), (0, 0));
                    q.push_back((loc.clone(), 0, 0));
                }
            }
            for (c_addr, &ts) in &direct_contacts {
                wot_hops.entry(c_addr.clone()).or_insert((1, ts));
                q.push_back((c_addr.clone(), 1, ts));
            }
            while let Some((cur, depth, first_ts)) = q.pop_front() {
                if depth >= 6 {
                    continue;
                }
                if let Some(nexts) = intro_adj.get(&cur) {
                    for (nxt, ts) in nexts {
                        let eff_ts = if first_ts > 0 { first_ts } else { *ts };
                        let next_depth = depth + 1;
                        let better = match wot_hops.get(nxt) {
                            None => true,
                            Some(&(prev_d, prev_ts)) => {
                                (next_depth, eff_ts) < (prev_d, prev_ts)
                            }
                        };
                        if better {
                            wot_hops.insert(nxt.clone(), (next_depth, eff_ts));
                            if let Some(dc_ts) = direct_contacts.get_mut(nxt) {
                                if *dc_ts == 0 || (eff_ts > 0 && eff_ts < *dc_ts) {
                                    *dc_ts = eff_ts;
                                }
                            }
                            q.push_back((nxt.clone(), next_depth, eff_ts));
                        }
                    }
                }
            }
        }

        Self {
            primary_local_root,
            weave_owner_root: weave_owner_root
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string),
            local_named_order,
            local_anon_set,
            all_local_ids,
            direct_contacts,
            wot_hops,
            directed,
            mutual_adj,
        }
    }

    /// Collects the equivalence component for `start` enforcing leaf-only proxy non-transitivity:
    /// a proxy leaf `L` may only step to its `primary` owner when `L == start`, and when entered
    /// from its `primary` owner `N -> L` it is a terminal sink with zero outgoing expansion.
    fn collect_component(
        &self,
        start: &str,
    ) -> (Vec<String>, HashSet<String>, Vec<(String, String)>) {
        let mut expanded: HashMap<String, bool> = HashMap::new();
        let mut proxy_leaves_in_comp: HashSet<String> = HashSet::new();
        let mut pairs: HashSet<(String, String)> = HashSet::new();
        let mut q: VecDeque<(String, bool)> = VecDeque::new();

        expanded.insert(start.to_string(), true);
        q.push_back((start.to_string(), true));

        while let Some((curr, can_expand)) = q.pop_front() {
            if !can_expand {
                continue;
            }
            let Some(nbrs) = self.mutual_adj.get(&curr) else {
                continue;
            };
            for (nbr, edge) in nbrs {
                let next_can_expand = match edge.proxy_leaf.as_deref() {
                    Some(leaf) if leaf == curr => {
                        if curr != start {
                            continue;
                        }
                        proxy_leaves_in_comp.insert(curr.clone());
                        true
                    }
                    Some(leaf) if leaf == nbr => {
                        proxy_leaves_in_comp.insert(nbr.clone());
                        false
                    }
                    _ => true,
                };

                let ord_pair = if &curr < nbr {
                    (curr.clone(), nbr.clone())
                } else {
                    (nbr.clone(), curr.clone())
                };
                pairs.insert(ord_pair);

                match expanded.get(nbr).copied() {
                    None => {
                        expanded.insert(nbr.clone(), next_can_expand);
                        q.push_back((nbr.clone(), next_can_expand));
                    }
                    Some(false) if next_can_expand => {
                        expanded.insert(nbr.clone(), true);
                        q.push_back((nbr.clone(), true));
                    }
                    _ => {}
                }
            }
        }

        let mut members: Vec<String> = expanded.into_keys().collect();
        members.sort();
        let mut sorted_pairs: Vec<(String, String)> = pairs.into_iter().collect();
        sorted_pairs.sort();
        (members, proxy_leaves_in_comp, sorted_pairs)
    }

    fn candidate_rank_and_reason(
        &self,
        cand: &str,
        proxy_leaves: &HashSet<String>,
        author_names: &HashMap<String, String>,
    ) -> ((u8, usize, u32, u8, u8, i64, String), String) {
        let (local_tier, local_idx, local_reason) =
            if self.primary_local_root.as_deref() == Some(cand) {
                (0u8, 0usize, Some("Your primary Subverse identity".to_string()))
            } else if self.weave_owner_root.as_deref() == Some(cand)
                && self.all_local_ids.contains(cand)
            {
                (
                    1u8,
                    0usize,
                    Some("Your active persona owning this weave".to_string()),
                )
            } else if let Some(pos) = self.local_named_order.iter().position(|a| a == cand) {
                (2u8, pos, Some("Your local named persona".to_string()))
            } else if self.local_anon_set.contains(cand) {
                (3u8, 0usize, Some("Your local anonymous persona".to_string()))
            } else {
                (4u8, usize::MAX, None)
            };

        let (wot_depth, wot_ts) = if self.direct_contacts.contains_key(cand) {
            let ts = self
                .wot_hops
                .get(cand)
                .map(|&(_, t)| t)
                .or_else(|| self.direct_contacts.get(cand).copied())
                .unwrap_or(0);
            (1u32, ts)
        } else if let Some(&(d, ts)) = self.wot_hops.get(cand) {
            (d.max(1), ts)
        } else {
            (u32::MAX, i64::MAX)
        };

        let is_proxy = u8::from(proxy_leaves.contains(cand));
        let has_human_name = author_names
            .get(cand)
            .map(|s| s.trim())
            .is_some_and(|s| !s.is_empty() && s != "Anonymous" && s != cand);
        let unnamed_rank = u8::from(!has_human_name);
        let eff_ts = if wot_ts <= 0 { i64::MAX - 1 } else { wot_ts };

        let reason = if let Some(lr) = local_reason {
            lr
        } else if wot_depth == 1 {
            "Direct trusted contact (1 hop)".to_string()
        } else if wot_depth < u32::MAX {
            format!("Closest trusted contact ({wot_depth} hops)")
        } else if is_proxy == 0 && !proxy_leaves.is_empty() {
            "Designated primary identity (non-proxy)".to_string()
        } else if unnamed_rank == 0 {
            "Named public profile identity".to_string()
        } else {
            "Canonical root ID tie-breaker".to_string()
        };

        (
            (
                local_tier,
                local_idx,
                wot_depth,
                is_proxy,
                unnamed_rank,
                eff_ts,
                cand.to_string(),
            ),
            reason,
        )
    }

    fn display_name_for(
        &self,
        addr: &str,
        author_names: &HashMap<String, String>,
        wire_fallback: Option<&str>,
    ) -> String {
        if addr == "anon" {
            return "Anonymous".to_string();
        }
        if let Some(name) = author_names
            .get(addr)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return name.to_string();
        }
        if let Some(fb) = wire_fallback.map(str::trim).filter(|s| !s.is_empty()) {
            return fb.to_string();
        }
        if addr.trim().is_empty() {
            String::new()
        } else {
            crate::UNKNOWN_PUBLIC_NAME.to_string()
        }
    }

    fn signer_badge_label(
        &self,
        signer_id: &str,
        canonical_name: &str,
        author_names: &HashMap<String, String>,
        wire_fallback: Option<&str>,
    ) -> String {
        if let Some(nbrs) = self.mutual_adj.get(signer_id) {
            for (_, edge) in nbrs {
                if edge.proxy_leaf.as_deref() == Some(signer_id) {
                    if let Some(ref lbl) = edge.label {
                        return lbl.clone();
                    }
                }
            }
            for (_, edge) in nbrs {
                if let Some(ref lbl) = edge.label {
                    return lbl.clone();
                }
            }
        }
        if let Some(name) = author_names
            .get(signer_id)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != canonical_name)
        {
            return name.to_string();
        }
        if let Some(fb) = wire_fallback
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != canonical_name)
        {
            return fb.to_string();
        }
        "alias".to_string()
    }

    pub(crate) fn resolve_fast(
        &self,
        raw_author_id: &str,
        author_names: &HashMap<String, String>,
        wire_fallback: Option<&str>,
    ) -> ResolvedAuthor {
        let clean = raw_author_id.trim();
        if clean.is_empty() || clean == "anon" || !self.mutual_adj.contains_key(clean) {
            let is_own = !clean.is_empty() && self.all_local_ids.contains(clean);
            let canonical_name = self.display_name_for(clean, author_names, wire_fallback);
            return ResolvedAuthor {
                canonical_id: clean.to_string(),
                canonical_name,
                is_own,
                signer_id: None,
                signer_label: None,
            };
        }

        let (members, proxy_leaves, _) = self.collect_component(clean);
        let mut best_cand = clean.to_string();
        let mut best_key: Option<(u8, usize, u32, u8, u8, i64, String)> = None;
        for m in &members {
            let (rk, _) = self.candidate_rank_and_reason(m, &proxy_leaves, author_names);
            if best_key.as_ref().is_none_or(|prev| &rk < prev) {
                best_cand = m.clone();
                best_key = Some(rk);
            }
        }

        let is_own = self.all_local_ids.contains(&best_cand);
        let canonical_name = self.display_name_for(&best_cand, author_names, None);
        if best_cand == clean {
            ResolvedAuthor {
                canonical_id: best_cand,
                canonical_name,
                is_own,
                signer_id: None,
                signer_label: None,
            }
        } else {
            let lbl = self.signer_badge_label(clean, &canonical_name, author_names, wire_fallback);
            ResolvedAuthor {
                canonical_id: best_cand,
                canonical_name,
                is_own,
                signer_id: Some(clean.to_string()),
                signer_label: Some(lbl),
            }
        }
    }

    pub(crate) fn explain(
        &self,
        raw_author_id: &str,
        author_names: &HashMap<String, String>,
    ) -> IdentityResolutionView {
        let clean = strip_subverse_prefix(raw_author_id);
        let signer_name = self.display_name_for(&clean, author_names, None);
        if clean.is_empty() || clean == "anon" || !self.mutual_adj.contains_key(&clean) {
            let is_own = !clean.is_empty() && self.all_local_ids.contains(&clean);
            let reason = if is_own {
                "Signed directly by your local identity".to_string()
            } else {
                "Signed directly by this identity (no merged aliases)".to_string()
            };
            let members = if clean.is_empty() {
                Vec::new()
            } else {
                vec![IdentityGroupMember {
                    address: clean.clone(),
                    display_name: signer_name.clone(),
                    role: "canonical".to_string(),
                    is_local_persona: is_own,
                    is_signer: true,
                    is_canonical: true,
                }]
            };
            return IdentityResolutionView {
                signer_address: clean.clone(),
                signer_name: signer_name.clone(),
                canonical_address: clean,
                canonical_name: signer_name,
                is_merged: false,
                is_own,
                selection_reason: reason,
                members,
                proofs: Vec::new(),
            };
        }

        let (comp_members, proxy_leaves, pairs) = self.collect_component(&clean);
        let mut best_cand = clean.clone();
        let mut best_reason = String::new();
        let mut best_key: Option<(u8, usize, u32, u8, u8, i64, String)> = None;
        for m in &comp_members {
            let (rk, reason) = self.candidate_rank_and_reason(m, &proxy_leaves, author_names);
            if best_key.as_ref().is_none_or(|prev| &rk < prev) {
                best_cand = m.clone();
                best_reason = reason;
                best_key = Some(rk);
            }
        }

        let canonical_name = self.display_name_for(&best_cand, author_names, None);
        let is_own = self.all_local_ids.contains(&best_cand);
        let signer_display = if clean != best_cand {
            self.signer_badge_label(&clean, &canonical_name, author_names, None)
        } else {
            signer_name
        };

        let mut members: Vec<IdentityGroupMember> = comp_members
            .iter()
            .map(|m| {
                let is_canon = m == &best_cand;
                let is_sig = m == &clean;
                let role = if is_canon {
                    "canonical".to_string()
                } else if proxy_leaves.contains(m) {
                    "proxy".to_string()
                } else {
                    "persona".to_string()
                };
                let dname = if proxy_leaves.contains(m) {
                    self.signer_badge_label(m, &canonical_name, author_names, None)
                } else {
                    self.display_name_for(m, author_names, None)
                };
                IdentityGroupMember {
                    address: m.clone(),
                    display_name: dname,
                    role,
                    is_local_persona: self.all_local_ids.contains(m),
                    is_signer: is_sig,
                    is_canonical: is_canon,
                }
            })
            .collect();
        members.sort_by_key(|m| (!m.is_canonical, !m.is_signer, m.address.clone()));

        let mut proofs = Vec::new();
        for (u, v) in &pairs {
            for (from, to) in [(u, v), (v, u)] {
                if let Some(a) = self.directed.get(&(from.clone(), to.clone())) {
                    let from_name = if proxy_leaves.contains(from) {
                        self.signer_badge_label(from, &canonical_name, author_names, None)
                    } else {
                        self.display_name_for(from, author_names, None)
                    };
                    let to_name = if proxy_leaves.contains(to) {
                        self.signer_badge_label(to, &canonical_name, author_names, None)
                    } else {
                        self.display_name_for(to, author_names, None)
                    };
                    proofs.push(IdentityLinkEvidence {
                        from_address: a.from_address.clone(),
                        from_name,
                        to_address: a.to_address.clone(),
                        to_name,
                        role: a.role.clone(),
                        label: a.label.clone(),
                        scope: a.scope.clone(),
                        stream_id: a.stream_id.clone(),
                        verified_at_ms: a.verified_at_ms,
                        verified_at_display: mapper::format_epoch_ms(a.verified_at_ms),
                    });
                }
            }
        }

        IdentityResolutionView {
            signer_address: clean.clone(),
            signer_name: signer_display,
            canonical_address: best_cand.clone(),
            canonical_name,
            is_merged: comp_members.len() > 1,
            is_own,
            selection_reason: best_reason,
            members,
            proofs,
        }
    }
}

fn infer_proxy_leaf(
    u: &str,
    v: &str,
    uv: &AuthenticatedAssertion,
    vu: &AuthenticatedAssertion,
) -> Option<String> {
    match (uv.primary.as_deref(), vu.primary.as_deref()) {
        (Some(p1), Some(p2)) if p1 == p2 => {
            if p1 == v {
                return Some(u.to_string());
            }
            if p1 == u {
                return Some(v.to_string());
            }
        }
        (Some(p), None) | (None, Some(p)) => {
            if p == v {
                return Some(u.to_string());
            }
            if p == u {
                return Some(v.to_string());
            }
        }
        _ => {}
    }
    if uv.role == "proxy" && vu.role != "proxy" {
        return Some(u.to_string());
    }
    if vu.role == "proxy" && uv.role != "proxy" {
        return Some(v.to_string());
    }
    None
}

pub(crate) fn identity_resolution_view_to_item(view: &IdentityResolutionView) -> Item {
    let members_list: List = view
        .members
        .iter()
        .map(|m| {
            assoc::Association::derive_iter([
                (fit!("address"), m.address.clone().fit()),
                (fit!("display_name"), m.display_name.clone().fit()),
                (fit!("role"), m.role.clone().fit()),
                (fit!("is_local_persona"), m.is_local_persona.fit()),
                (fit!("is_signer"), m.is_signer.fit()),
                (fit!("is_canonical"), m.is_canonical.fit()),
            ])
            .fit()
        })
        .collect();

    let proofs_list: List = view
        .proofs
        .iter()
        .map(|p| {
            let mut pairs = vec![
                (fit!("from_address"), p.from_address.clone().fit()),
                (fit!("from_name"), p.from_name.clone().fit()),
                (fit!("to_address"), p.to_address.clone().fit()),
                (fit!("to_name"), p.to_name.clone().fit()),
                (fit!("role"), p.role.clone().fit()),
                (fit!("scope"), p.scope.clone().fit()),
                (fit!("stream_id"), p.stream_id.clone().fit()),
                (fit!("verified_at_ms"), Item::Int(p.verified_at_ms)),
            ];
            if let Some(ref lbl) = p.label {
                pairs.push((fit!("label"), lbl.clone().fit()));
            }
            assoc::Association::derive_iter(pairs).fit()
        })
        .collect();

    assoc::Association::derive_iter([
        (fit!("type"), fit!("IdentityResolution")),
        (fit!("signer_address"), view.signer_address.clone().fit()),
        (fit!("signer_name"), view.signer_name.clone().fit()),
        (
            fit!("canonical_address"),
            view.canonical_address.clone().fit(),
        ),
        (fit!("canonical_name"), view.canonical_name.clone().fit()),
        (fit!("is_merged"), view.is_merged.fit()),
        (fit!("is_own"), view.is_own.fit()),
        (
            fit!("selection_reason"),
            view.selection_reason.clone().fit(),
        ),
        (fit!("members"), members_list.fit()),
        (fit!("proofs"), proofs_list.fit()),
    ])
    .fit()
}
