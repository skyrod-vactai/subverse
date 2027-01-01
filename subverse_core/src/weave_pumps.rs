#[allow(unused_imports)]
use crate::*;

pub(crate) fn extract_item_notify_override(item: &Item) -> Option<bool> {
    let entries = extract_assoc_entries(item)?;
    if let Some(v) = entries.get("notify").or_else(|| entries.get("notify?")) {
        return Some(axiom::is_truthy(v));
    }
    let outer_type = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(outer_type.as_str(), "message" | "chatmessage") {
        if let Some(inner) = entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .and_then(extract_assoc_entries)
        {
            if let Some(v) = inner.get("notify").or_else(|| inner.get("notify?")) {
                return Some(axiom::is_truthy(v));
            }
        }
    }
    None
}

pub(crate) fn is_machine_backup_status_item(item: &Item) -> bool {
    is_silent_plumbing_item(item)
}

fn assoc_type_lower(entries: &BTreeMap<String, Item>) -> String {
    entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

fn is_silent_plumbing_type(t_low: &str) -> bool {
    matches!(
        t_low,
        "backupstatus"
            | "kcatsmodule"
            | "nodetype"
            | "schema"
            | "weavestreamgrant"
            | "streammeta"
            | "identitylinkclaim"
            | "identityunlinkclaim"
            | "identitylinkchallenge"
            | "identitylinkproof"
            | "snippet"
            | "skip"
            | "citationnotfound"
            | "agycontrol"
            | "assistantcontrol"
            | "toolapprovalresponse"
            | "thinking"
    )
}

/// Returns `true` for internal protocol, control, module, or thinking-trace items that should
/// never trigger default push notifications or clobber a weave's front-page 1-line summary.
pub(crate) fn is_silent_plumbing_item(item: &Item) -> bool {
    let Some(entries) = extract_assoc_entries(item) else {
        return match item {
            Item::Program(_) | Item::Nothing => true,
            Item::List(l) => {
                l.is_empty()
                    || l.iter()
                        .any(|el| matches!(el, Item::Word(_) | Item::Program(_)))
            }
            _ => false,
        };
    };
    if entries
        .get("id")
        .and_then(item_as_str)
        .is_some_and(|id| id == WEAVE_INTRO_NOTE_ID)
    {
        return true;
    }
    let outer_t = assoc_type_lower(&entries);
    if is_silent_plumbing_type(&outer_t) {
        return true;
    }
    if matches!(outer_t.as_str(), "message" | "chatmessage") {
        if let Some(ce) = entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .and_then(extract_assoc_entries)
        {
            if is_silent_plumbing_type(&assoc_type_lower(&ce)) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` for items that should be skipped when picking a weave's 1-line summary in the
/// weave list whenever a real user-facing message/record exists (e.g. silent plumbing, ephemeral
/// thinking/tool trace steps, or background progress bars/workspace seed cards).
pub(crate) fn is_non_preview_weave_item(item: &Item) -> bool {
    if is_silent_plumbing_item(item) {
        return true;
    }
    let Some(entries) = extract_assoc_entries(item) else {
        return false;
    };
    let outer_t = assoc_type_lower(&entries);
    let inner_opt = if matches!(outer_t.as_str(), "message" | "chatmessage") {
        entries
            .get("content")
            .or_else(|| entries.get("payload"))
            .and_then(extract_assoc_entries)
    } else {
        None
    };
    let eff_t = inner_opt
        .as_ref()
        .map(assoc_type_lower)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| outer_t.clone());
    if matches!(eff_t.as_str(), "progressbar" | "workspace" | "agystatus" | "stagingnotice") {
        return true;
    }
    let explicit_silent = extract_item_notify_override(item) == Some(false);
    let no_branch = entries.get("no_branch?").is_some_and(axiom::is_truthy)
        || inner_opt
            .as_ref()
            .and_then(|ie| ie.get("no_branch?"))
            .is_some_and(axiom::is_truthy);
    let hl = entries
        .get("half_life")
        .or_else(|| entries.get("half_life_seconds"))
        .and_then(mapper::item_as_i64)
        .or_else(|| {
            inner_opt.as_ref().and_then(|ie| {
                ie.get("half_life")
                    .or_else(|| ie.get("half_life_seconds"))
                    .and_then(mapper::item_as_i64)
            })
        });
    if explicit_silent && no_branch && hl.is_some_and(|h| h > 0 && h <= 86_400) {
        return true;
    }
    false
}

/// Recomputes `w.summary.preview` from the latest meaningful item in `w.items`, skipping
/// internal plumbing, code/module packets, and ephemeral thinking/tool trace steps.
pub(crate) fn refresh_weave_preview(
    db_path: &Path,
    w: &mut WeaveInstance,
    fallback_item: Option<&Item>,
) {
    for rec in w.items.iter().rev() {
        if is_non_preview_weave_item(&rec.item) {
            continue;
        }
        let p = preview_summary_for_weave_record(db_path, w, &rec.item);
        if !p.trim().is_empty() {
            w.preview_update(&p);
            return;
        }
    }
    for rec in w.items.iter().rev() {
        if is_silent_plumbing_item(&rec.item) {
            continue;
        }
        let p = preview_summary_for_weave_record(db_path, w, &rec.item);
        if !p.trim().is_empty() {
            w.preview_update(&p);
            return;
        }
    }
    if let Some(fb) = fallback_item {
        if !is_silent_plumbing_item(fb) {
            let p = preview_summary_for_weave_record(db_path, w, fb);
            if !p.trim().is_empty() {
                w.preview_update(&p);
            }
        }
    }
}

fn clean_preview_prose(raw: &str) -> String {
    let mut prose_lines: Vec<String> = Vec::new();
    let mut in_fence = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence || trimmed.is_empty() {
            continue;
        }
        let mut s = trimmed;
        while let Some(rest) = s.strip_prefix('#') {
            s = rest;
        }
        s = s.trim_start();
        if let Some(rest) = s.strip_prefix("> ") {
            s = rest.trim_start();
        }
        let cleaned = s.replace("**", "");
        let collapsed = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
        if !collapsed.is_empty() {
            prose_lines.push(collapsed);
        }
    }
    if !prose_lines.is_empty() {
        return prose_lines.join(" ");
    }
    // Fallback if message was solely a code block: take first non-fence line without raw kcats clutter
    for line in raw.lines() {
        let trimmed = line.trim();
        if !trimmed.is_empty() && !trimmed.starts_with("```") {
            return trimmed.split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}

fn humanize_camel_type(raw_t: &str) -> String {
    let trimmed = raw_t.trim();
    if trimmed.is_empty() {
        return "Item".to_string();
    }
    let mut out = String::with_capacity(trimmed.len() + 4);
    let mut prev_lower = false;
    for ch in trimmed.chars() {
        if ch == '_' || ch == '-' {
            if !out.ends_with(' ') {
                out.push(' ');
            }
            prev_lower = false;
            continue;
        }
        if ch.is_uppercase() && prev_lower && !out.ends_with(' ') {
            out.push(' ');
        }
        out.push(ch);
        prev_lower = ch.is_lowercase();
    }
    out
}


pub(crate) fn mark_invoice_paid_if_matching(item: &Item, invoice_id: &str) -> Option<(Item, String)> {
    let entries = extract_assoc_entries(item)?;
    let is_inv = entries
        .get("type")
        .and_then(item_as_str)
        .map(|t| t.eq_ignore_ascii_case("invoice"))
        .unwrap_or(false);
    let id_matches = entries.get("id").and_then(item_as_str).as_deref() == Some(invoice_id);
    if !is_inv || !id_matches {
        return None;
    }
    let b11 = entries
        .get("bolt11")
        .and_then(item_as_str)
        .unwrap_or_default();
    let uri = if b11.is_empty() {
        String::new()
    } else {
        format!("lightning:{b11}")
    };
    let mut updated: Vec<(assoc::KeyItem, Item)> = entries
        .iter()
        .filter(|(k, _)| k.as_str() != "paid?")
        .filter_map(|(k, v)| assoc::KeyItem::try_derive(k.as_str()).ok().map(|ki| (ki, v.clone())))
        .collect();
    updated.push((fit!("paid?"), true.fit()));
    Some((assoc::Association::derive_iter(updated).fit(), uri))
}

pub(crate) fn intro_invite_subject_and_sender(entries: &BTreeMap<String, Item>) -> Option<(String, String)> {
    let raw_t = entries.get("type").and_then(item_as_str).unwrap_or_default();
    if raw_t.eq_ignore_ascii_case("introductioninvite") || raw_t.eq_ignore_ascii_case("introinvite")
    {
        let subj = entries
            .get("subject_display_name")
            .and_then(item_as_str)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "a contact".to_string());
        let introducer = entries
            .get("introducer_address")
            .and_then(item_as_str)
            .unwrap_or_default();
        Some((subj, introducer))
    } else {
        None
    }
}

pub(crate) fn preview_summary_for_weave_record(db_path: &Path, w: &WeaveInstance, item: &Item) -> String {
    if w.kind == WeaveKind::Peer {
        if let Some(entries) = extract_assoc_entries(item) {
            let intro_entries = entries
                .get("content")
                .and_then(extract_assoc_entries)
                .filter(|ce| intro_invite_subject_and_sender(ce).is_some())
                .unwrap_or(entries);
            if let Some((subj, introducer)) = intro_invite_subject_and_sender(&intro_entries) {
                let is_from_peer = w.peer_root.as_deref() == Some(introducer.as_str());
                return if is_from_peer {
                    format!("🔗 Introduction to {subj}")
                } else {
                    format!("🔗 Sent introduction to {subj}")
                };
            }
        }
    }
    preview_summary_for_item(db_path, item)
}

pub(crate) fn preview_summary_for_item(db_path: &Path, item: &Item) -> String {
    match item {
        Item::Nothing => String::new(),
        Item::String(s) => clean_preview_prose(s),
        Item::Int(n) => n.to_string(),
        Item::Float(f) => format!("{f}"),
        Item::Bytes(b) => format!("{} bytes", b.len()),
        Item::Program(_) => String::new(),
        other => {
            if let Some(entries) = extract_assoc_entries(other) {
                let raw_t = entries
                    .get("type")
                    .and_then(item_as_str)
                    .unwrap_or_default();
                let t_low = raw_t.trim().to_ascii_lowercase();
                if t_low == "thinking" {
                    return entries
                        .get("title")
                        .or_else(|| entries.get("summary"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "💭 Thinking…".to_string());
                }
                if is_silent_plumbing_type(&t_low) {
                    return String::new();
                }
                if let Some((subj, _)) = intro_invite_subject_and_sender(&entries) {
                    format!("🔗 Introduction to {subj}")
                } else if t_low == "backuphealth" {
                    let synced = entries
                        .get("synced_streams")
                        .and_then(mapper::item_as_i64)
                        .unwrap_or(0);
                    let total = entries
                        .get("total_streams")
                        .and_then(mapper::item_as_i64)
                        .unwrap_or(0);
                    if total > 0 {
                        let pct = entries
                            .get("progress")
                            .and_then(|v| match v {
                                Item::Float(f) => Some(*f * 100.0),
                                Item::Int(i) => Some(*i as f64 * 100.0),
                                _ => None,
                            })
                            .unwrap_or(100.0);
                        format!("🛡️ Backup health · {pct:.0}% ({synced}/{total} streams)")
                    } else {
                        let pinned = entries
                            .get("pinned_streams")
                            .and_then(mapper::item_as_i64)
                            .unwrap_or(0);
                        format!("🛡️ Backup health · {pinned} streams pinned")
                    }
                } else if t_low == "backupoffer" {
                    let targets = entries
                        .get("target_count")
                        .and_then(mapper::item_as_i64)
                        .unwrap_or(0);
                    format!("🛡️ Backup offer · {targets} streams")
                } else if matches!(t_low.as_str(), "map" | "mapview" | "mapcard" | "interactivemap") {
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Map".to_string());
                    format!("🗺️ {title}")
                } else if t_low == "stream" {
                    let sid = entries
                        .get("id")
                        .and_then(mapper::resolve_stream_id_field)
                        .unwrap_or_default();
                    let (title, _, _, _) =
                        mapper::inspect_stream_contents(db_path, &sid, None, None);
                    format!("Shared stream: {title}")
                } else if matches!(t_low.as_str(), "image" | "photo") {
                    let label = entries
                        .get("caption")
                        .or_else(|| entries.get("title"))
                        .or_else(|| entries.get("filename"))
                        .or_else(|| {
                            entries
                                .get("name")
                                .filter(|v| item_as_str(v).as_deref() != Some(""))
                        })
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Image".to_string());
                    format!("🖼️ {label}")
                } else if matches!(
                    t_low.as_str(),
                    "document" | "documentsummary" | "article" | "blogpost"
                ) {
                    let label = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Document".to_string());
                    let summary_raw = entries
                        .get("summary")
                        .or_else(|| entries.get("body"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty() && *s != label);
                    if let Some(excerpt) = summary_raw {
                        let clipped = if excerpt.chars().count() > 140 {
                            let head: String = excerpt.chars().take(139).collect();
                            format!("{head}…")
                        } else {
                            excerpt
                        };
                        format!("📄 {label} — {clipped}")
                    } else {
                        format!("📄 {label}")
                    }
                } else if matches!(t_low.as_str(), "audio" | "voice" | "voicenote") {
                    let label = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Voice Note".to_string());
                    format!("🎙️ {label}")
                } else if t_low == "video" {
                    let label = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Video".to_string());
                    format!("🎬 {label}")
                } else if matches!(t_low.as_str(), "file" | "fileattachment") {
                    let label = entries
                        .get("filename")
                        .or_else(|| entries.get("title"))
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "File".to_string());
                    format!("📎 {label}")
                } else if t_low == "book" {
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Book".to_string());
                    let author = entries
                        .get("author")
                        .or_else(|| entries.get("creator"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty());
                    if let Some(a) = author {
                        format!("📚 {title} — {a}")
                    } else {
                        format!("📚 {title}")
                    }
                } else if matches!(t_low.as_str(), "flightstatus" | "flightstate") {
                    let title = entries
                        .get("title")
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| {
                            let code = entries
                                .get("flight")
                                .or_else(|| entries.get("flight_iata"))
                                .and_then(item_as_str)
                                .unwrap_or_else(|| "Flight".to_string());
                            format!("✈️ {code}")
                        });
                    let desc = entries
                        .get("description")
                        .or_else(|| entries.get("status"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty());
                    if let Some(d) = desc {
                        format!("{title} — {d}")
                    } else {
                        title
                    }
                } else if t_low == "flightevent" {
                    entries
                        .get("summary")
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| {
                            let code = entries
                                .get("flight_iata")
                                .and_then(item_as_str)
                                .unwrap_or_else(|| "Flight".to_string());
                            let kind = entries
                                .get("kind")
                                .and_then(item_as_str)
                                .unwrap_or_else(|| "update".to_string());
                            format!("✈️ {code}: {kind}")
                        })
                } else if matches!(t_low.as_str(), "replytext" | "note") {
                    entries
                        .get("text")
                        .or_else(|| entries.get("body"))
                        .or_else(|| entries.get("content"))
                        .or_else(|| entries.get("summary"))
                        .or_else(|| entries.get("title"))
                        .map(|c| preview_summary_for_item(db_path, c))
                        .unwrap_or_default()
                } else if matches!(t_low.as_str(), "message" | "chatmessage") {
                    entries
                        .get("content")
                        .or_else(|| entries.get("payload"))
                        .or_else(|| entries.get("text"))
                        .map(|c| preview_summary_for_item(db_path, c))
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            entries
                                .get("title")
                                .or_else(|| entries.get("summary"))
                                .and_then(item_as_str)
                                .map(|s| clean_preview_prose(&s))
                        })
                        .unwrap_or_default()
                } else if matches!(t_low.as_str(), "program" | "kcatsprogram") {
                    entries
                        .get("value")
                        .filter(|v| !matches!(v, Item::Program(_) | Item::List(_) | Item::Nothing))
                        .map(|v| preview_summary_for_item(db_path, v))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Submitted answer".to_string())
                } else if t_low == "progressbar" {
                    let label = entries
                        .get("label")
                        .or_else(|| entries.get("title"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .unwrap_or_default();
                    let detail = entries
                        .get("detail")
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .unwrap_or_default();
                    match (label.is_empty(), detail.is_empty()) {
                        (false, false) => format!("{label} · {detail}"),
                        (false, true) => label,
                        (true, false) => detail,
                        (true, true) => "Progress".to_string(),
                    }
                } else if matches!(t_low.as_str(), "subverseidentity" | "person" | "contact") {
                    let name = entries
                        .get("display_name")
                        .or_else(|| entries.get("full_name"))
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Contact".to_string());
                    name
                } else if t_low == "calendarevent" {
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("summary"))
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Calendar event".to_string());
                    format!("📅 {title}")
                } else if matches!(t_low.as_str(), "location" | "place") {
                    let label = entries
                        .get("name")
                        .or_else(|| entries.get("title"))
                        .or_else(|| entries.get("address"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .or_else(|| {
                            let lat = entries.get("lat").and_then(mapper::item_as_f64)?;
                            let lon = entries.get("lon").and_then(mapper::item_as_f64)?;
                            Some(format!("{lat:.4}, {lon:.4}"))
                        })
                        .unwrap_or_else(|| "Location".to_string());
                    format!("📍 {label}")
                } else if t_low == "invoice" {
                    let label = entries
                        .get("fiat_display")
                        .or_else(|| entries.get("amount_display"))
                        .or_else(|| entries.get("memo"))
                        .or_else(|| entries.get("title"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Lightning invoice".to_string());
                    format!("⚡ {label}")
                } else if t_low == "toolapprovalrequest" {
                    let tool = entries
                        .get("tool")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "tool".to_string());
                    let cmd = entries
                        .get("command")
                        .or_else(|| entries.get("summary"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty());
                    if let Some(c) = cmd {
                        format!("⚠️ Approval needed: {tool} — {c}")
                    } else {
                        format!("⚠️ Approval needed: {tool}")
                    }
                } else if t_low == "workspace" {
                    let name = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .or_else(|| entries.get("slug"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Workspace".to_string());
                    format!("📁 {name}")
                } else if t_low == "weave" {
                    let title = entries
                        .get("title")
                        .or_else(|| entries.get("name"))
                        .and_then(item_as_str)
                        .map(|s| clean_preview_prose(&s))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Weave".to_string());
                    let icon = entries
                        .get("icon")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "🧶".to_string());
                    format!("{icon} {title}")
                } else {
                    // Generic association fallback — extract human-readable fields, NEVER raw kcats EDN
                    let pick_field = |keys: &[&str]| -> Option<String> {
                        for &k in keys {
                            if let Some(val) = entries.get(k).and_then(item_as_str) {
                                let cleaned = clean_preview_prose(&val);
                                if !cleaned.is_empty() {
                                    return Some(cleaned);
                                }
                            }
                        }
                        None
                    };
                    let primary = pick_field(&[
                        "title",
                        "display_name",
                        "full_name",
                        "name",
                        "label",
                        "filename",
                        "subject",
                    ]);
                    let secondary = pick_field(&[
                        "summary",
                        "description",
                        "text",
                        "body",
                        "prompt",
                        "message",
                        "question",
                        "comment",
                        "caption",
                        "note",
                        "detail",
                        "status",
                    ]);
                    let mut embedded_media_glyph: Option<&'static str> = None;
                    let mut embedded_media_summaries: Vec<String> = Vec::new();
                    let mut inspect_embedded_val = |val: &Item| {
                        let Some(ve) = extract_assoc_entries(val) else {
                            return;
                        };
                        let vt = ve
                            .get("type")
                            .and_then(item_as_str)
                            .unwrap_or_default()
                            .trim()
                            .to_ascii_lowercase();
                        let glyph = match vt.as_str() {
                            "image" | "photo" => Some("🖼️"),
                            "audio" | "voice" | "voicenote" => Some("🎙️"),
                            "video" => Some("🎬"),
                            "file" | "fileattachment" | "attachment" | "storedfile" | "rawfile" => {
                                Some("📎")
                            }
                            _ => None,
                        };
                        if let Some(g) = glyph {
                            if embedded_media_glyph.is_none() {
                                embedded_media_glyph = Some(g);
                            }
                            let sub_s = preview_summary_for_item(db_path, val);
                            if !sub_s.is_empty() {
                                embedded_media_summaries.push(sub_s);
                            }
                        }
                    };
                    for v in entries.values() {
                        if let Item::List(vl) = v {
                            if extract_assoc_entries(v).is_none() {
                                for elem in vl.iter() {
                                    inspect_embedded_val(elem);
                                }
                                continue;
                            }
                        }
                        inspect_embedded_val(v);
                    }
                    let base_text = match (primary, secondary) {
                        (Some(p), Some(s)) if p != s => Some(format!("{p} — {s}")),
                        (Some(p), _) => Some(p),
                        (None, Some(s)) => Some(s),
                        (None, None) => None,
                    };
                    match (base_text, embedded_media_glyph) {
                        (Some(txt), Some(g)) if !txt.starts_with(g) => format!("{g} {txt}"),
                        (Some(txt), _) => txt,
                        (None, _) if !embedded_media_summaries.is_empty() => {
                            let first = &embedded_media_summaries[0];
                            if embedded_media_summaries.len() > 1 {
                                format!("{first} (+{} more)", embedded_media_summaries.len() - 1)
                            } else {
                                first.clone()
                            }
                        }
                        (None, _) => {
                            if !raw_t.trim().is_empty() {
                                humanize_camel_type(&raw_t)
                            } else {
                                String::new()
                            }
                        }
                    }
                }
            } else if let Item::List(l) = other {
                if l.is_empty() {
                    String::new()
                } else {
                    let mut prose_parts: Vec<String> = Vec::new();
                    let mut media_glyph: Option<&'static str> = None;
                    let mut elem_summaries: Vec<String> = Vec::new();
                    for elem in l.iter() {
                        if let Item::String(s) = elem {
                            let cleaned = clean_preview_prose(s);
                            if !cleaned.is_empty() {
                                prose_parts.push(cleaned);
                            }
                            continue;
                        }
                        if let Some(ee) = extract_assoc_entries(elem) {
                            let et = ee
                                .get("type")
                                .and_then(item_as_str)
                                .unwrap_or_default()
                                .trim()
                                .to_ascii_lowercase();
                            let g = match et.as_str() {
                                "image" | "photo" => Some("🖼️"),
                                "audio" | "voice" | "voicenote" => Some("🎙️"),
                                "video" => Some("🎬"),
                                "file" | "fileattachment" | "attachment" | "storedfile"
                                | "rawfile" => Some("📎"),
                                _ => None,
                            };
                            if media_glyph.is_none() && g.is_some() {
                                media_glyph = g;
                            }
                            let es = preview_summary_for_item(db_path, elem);
                            if !es.is_empty() {
                                elem_summaries.push(es);
                            }
                        }
                    }
                    if !prose_parts.is_empty() {
                        let txt = prose_parts.join(" ");
                        if let Some(g) = media_glyph {
                            format!("{g} {txt}")
                        } else {
                            txt
                        }
                    } else if !elem_summaries.is_empty() {
                        let first_sum = &elem_summaries[0];
                        let total_rest = l.len().saturating_sub(1);
                        if total_rest > 0 {
                            format!("{first_sum} (+{total_rest} more)")
                        } else {
                            first_sum.clone()
                        }
                    } else {
                        String::new()
                    }
                }
            } else if let Item::Word(w) = other {
                let s = w.data.as_ref();
                if s == "✅" {
                    "Yes".to_string()
                } else {
                    String::new()
                }
            } else if matches!(other, Item::Error(_)) {
                "⚠️ Error".to_string()
            } else {
                String::new()
            }
        }
    }
}

static LAST_OUTBOUND_EPOCH_MS: std::sync::atomic::AtomicI64 =
    std::sync::atomic::AtomicI64::new(0);

pub(crate) fn monotonic_outbound_epoch_ms() -> i64 {
    use std::sync::atomic::Ordering;
    loop {
        let prev = LAST_OUTBOUND_EPOCH_MS.load(Ordering::Relaxed);
        let candidate = now_epoch_ms().max(prev.saturating_add(1));
        if LAST_OUTBOUND_EPOCH_MS
            .compare_exchange_weak(prev, candidate, Ordering::SeqCst, Ordering::Relaxed)
            .is_ok()
        {
            return candidate;
        }
    }
}

pub(crate) fn append_outbound_item_to_weave(
    db_path: &Path,
    guard: &mut SessionInner,
    weave_id: &str,
    item: Item,
) -> Option<(StreamWriteCap, Item)> {
    guard.next_msg_seq += 1;
    let seq_num = guard.next_msg_seq;
    let sent_at_ms = monotonic_outbound_epoch_ms();
    let preview_str = extract_assoc_entries(&item)
        .and_then(|e| intro_invite_subject_and_sender(&e))
        .map(|(subj, _)| format!("🔗 Sent introduction to {subj}"))
        .unwrap_or_else(|| preview_summary_for_item(db_path, &item));

    let (
        is_anon,
        out_cap_opt,
        peer_announce,
        owner_root_for_weave,
        resolved_focus_id,
        focused_branch_on_input,
        focus_popped,
    ) = {
        let Some(weave) = guard.weaves.get_mut(weave_id) else {
            return None;
        };
        if !is_non_preview_weave_item(&item) && !preview_str.trim().is_empty() {
            weave.preview_update(&preview_str);
        }
        let ann = if weave.kind == WeaveKind::Peer {
            weave.peer_root.clone().zip(weave.peer_dh_pub.clone())
        } else {
            None
        };
        let (resolved_fid, branch_on_in, popped) =
            resolve_outbound_focus_scope(&weave.items, weave.focus_id.as_deref());
        (
            weave.summary.is_anonymous,
            weave.output_caps.first().cloned(),
            ann,
            weave.owner_root.clone(),
            resolved_fid,
            branch_on_in,
            popped,
        )
    };
    if let Some((peer_root, peer_dh_pub)) = peer_announce {
        if !guard.announced_dm_weaves.contains(weave_id) {
            if let Some(weak) = guard.self_ref.clone() {
                let owner_opt = owner_root_for_weave.clone();
                TOKIO_RT.spawn(async move {
                    if let Some(node_arc) = weak.upgrade() {
                        announce_dm_slot_async(&node_arc, owner_opt, &peer_root, peer_dh_pub).await;
                    }
                });
            }
        }
    }

    let owner_is_anon_persona = owner_root_for_weave
        .as_deref()
        .and_then(|r| guard.persona_records.get(r))
        .is_some_and(|rec| rec.is_anonymous);
    let author_id = if is_anon && !owner_is_anon_persona {
        "anon".to_string()
    } else {
        owner_root_for_weave.unwrap_or_else(|| guard.public_identity.address.clone())
    };

    // Pass top-level or wrapped `Snippet` items through directly without `part_of` or `branch_on_input` wrapping.
    if let Some((target_id, op_opt, code, snip_sent, _)) = extract_snippet_from_stream_item(&item) {
        let mut snip_item = unwrap_snippet_item(&item).unwrap_or(item);
        let mut eff_snip_sent = snip_sent;
        if let Some(se) = extract_assoc_entries(&snip_item) {
            let mut pairs: Vec<(assoc::KeyItem, Item)> = se
                .into_iter()
                .map(|(k, v)| (key_item_from_str(&k), v))
                .collect();
            if !pairs.iter().any(|(k, _)| mapper::key_to_string(k) == "id") {
                let snip_id = format!("snip_{}_{}", sent_at_ms, seq_num);
                pairs.push((fit!("id"), snip_id.fit()));
            }
            if !pairs.iter().any(|(k, _)| mapper::key_to_string(k) == "sent_at") {
                pairs.push((fit!("sent_at"), Item::Int(sent_at_ms)));
                eff_snip_sent = sent_at_ms;
            }
            snip_item = assoc::Association::derive_iter(pairs).fit();
        }
        if let Some(out_cap) = out_cap_opt {
            return Some((out_cap, snip_item));
        }
        if let Some(weave) = guard.weaves.get_mut(weave_id) {
            let _ = apply_snippet_to_weave_items_sync(
                db_path,
                weave,
                &target_id,
                op_opt.as_deref(),
                &code,
                eff_snip_sent,
            );
        }
        return None;
    }

    let outbound_meta = extract_weave_item_meta("", &item);
    let effective_part_of = outbound_meta
        .parent_id
        .clone()
        .or_else(|| resolved_focus_id.clone());

    // Unpack optional `[type ReplyText]` wrapper and hoist `[responds_to ...]` / `[part_of ...]` / `[half_life ...]` / `[no_branch? ...]` onto Message envelope
    let (content_item, responds_to_opt, replace_flag, replace_key_opt, notify_opt, half_life_opt, no_branch_flag) =
        if let Some(ie) = extract_assoc_entries(&item) {
            let itype = ie.get("type").and_then(item_as_str).unwrap_or_default();
            let rto = ie.get("responds_to").or_else(|| ie.get("reply_to")).cloned();
            let rep_flag = ie.get("replace").is_some_and(axiom::is_truthy);
            let mut rep_key = ie
                .get("replace_key")
                .and_then(item_as_str)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let notify_flag = ie
                .get("notify")
                .or_else(|| ie.get("notify?"))
                .map(axiom::is_truthy);
            let hl_opt = ie
                .get("half_life")
                .or_else(|| ie.get("half_life_seconds"))
                .and_then(mapper::item_as_i64)
                .filter(|&v| v > 0);
            let no_br = ie
                .get("no_branch?")
                .or_else(|| ie.get("no_branch"))
                .is_some_and(axiom::is_truthy);
            if itype.eq_ignore_ascii_case("replytext") {
                if rep_flag && rep_key.is_none() {
                    rep_key = ie
                        .get("id")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty());
                }
                let txt = ie.get("text").cloned().unwrap_or_else(|| item.clone());
                (txt, rto, rep_flag, rep_key, notify_flag, hl_opt, no_br)
            } else {
                (item, rto, rep_flag, rep_key, notify_flag, hl_opt, no_br)
            }
        } else {
            (item, None, false, None, None, None, false)
        };

    let is_identity_link_proof = extract_assoc_entries(&content_item).is_some_and(|ce| {
        ce.get("type").and_then(item_as_str).is_some_and(|t| {
            matches!(
                t.to_ascii_lowercase().as_str(),
                "identitylinkintent" | "identitylinkchallenge" | "identitylinkproof"
            )
        })
    });

    // Outbound `[type "IdentityLinkClaim"]` / `[type "IdentityUnlinkClaim"]` writes a signed
    // `same_actor_as` edge directly onto `out_cap` (without creating a visible chat bubble).
    if let Some(ce) = extract_assoc_entries(&content_item) {
        let ctype = ce
            .get("type")
            .and_then(item_as_str)
            .unwrap_or_default()
            .to_ascii_lowercase();
        if ctype == "identitylinkclaim" || ctype == "identityunlinkclaim" {
            let target_addr = ce
                .get("target")
                .or_else(|| ce.get("target_address"))
                .or_else(|| ce.get("linked_address"))
                .and_then(item_as_str)
                .map(|s| s.trim().strip_prefix("subverse_").unwrap_or(s.trim()).to_string())
                .unwrap_or_default();
            if let Some(out_cap) = out_cap_opt {
                if !target_addr.is_empty() && target_addr != author_id {
                    let role = ce
                        .get("role")
                        .and_then(item_as_str)
                        .unwrap_or_else(|| "persona".to_string())
                        .to_ascii_lowercase();
                    let label = ce.get("label").and_then(item_as_str);
                    let revoked = ctype == "identityunlinkclaim"
                        || ce.get("revoked").is_some_and(axiom::is_truthy);
                    let self_is_proxy = ce.get("self_is_proxy?").is_some_and(axiom::is_truthy);
                    let primary = ce
                        .get("primary")
                        .and_then(item_as_str)
                        .map(|s| s.trim().strip_prefix("subverse_").unwrap_or(s.trim()).to_string())
                        .or_else(|| {
                            (role == "proxy").then(|| {
                                if self_is_proxy {
                                    target_addr.clone()
                                } else {
                                    author_id.clone()
                                }
                            })
                        });
                    let edge_item = build_same_actor_edge_item_ext(
                        &author_id,
                        &target_addr,
                        sent_at_ms,
                        &author_id,
                        Some(&role),
                        label.as_deref(),
                        primary.as_deref(),
                        revoked,
                    );
                    return Some((out_cap, edge_item));
                }
            }
            return None;
        }
        if ctype == "weavestreamgrant" {
            if let (Some(out_cap), Some(stream_val)) = (out_cap_opt, ce.get("stream").cloned()) {
                if StreamReadCap::from_item(&stream_val).is_some() {
                    let grant_item = assoc::Association::derive_iter([
                        (fit!("type"), fit!("WeaveStreamGrant")),
                        (fit!("stream"), stream_val),
                        (fit!("sent_at"), Item::Int(sent_at_ms)),
                    ])
                    .fit();
                    return Some((out_cap, grant_item));
                }
            }
            return None;
        }
    }

    if let Some(out_cap) = out_cap_opt {
        let mut rand_id = [0u8; 16];
        if getrandom::getrandom(&mut rand_id).is_err() {
            let fb = Sha256::digest(
                format!("{}:{}:{}", out_cap.stream_id, sent_at_ms, seq_num).as_bytes(),
            );
            rand_id.copy_from_slice(&fb[..16]);
        }
        let msg_id = format!("msg_{}", hex::encode(rand_id));
        let mut msg_pairs = vec![
            (fit!("type"), fit!("Message")),
            (fit!("id"), msg_id.clone().fit()),
            (fit!("author_id"), author_id.fit()),
            (fit!("sent_at"), Item::Int(sent_at_ms)),
            (fit!("content"), content_item),
        ];
        if let Some(rto) = responds_to_opt {
            msg_pairs.push((fit!("responds_to"), rto));
        }
        if let Some(ref pid) = effective_part_of {
            if !is_identity_link_proof {
                msg_pairs.push((fit!("part_of"), pid.clone().fit()));
            }
        }
        if replace_flag {
            msg_pairs.push((fit!("replace"), true.fit()));
        }
        if let Some(rk) = replace_key_opt {
            msg_pairs.push((fit!("replace_key"), rk.fit()));
        }
        if let Some(notify_val) = notify_opt {
            msg_pairs.push((fit!("notify"), notify_val.fit()));
        }
        if let Some(hl) = half_life_opt {
            msg_pairs.push((fit!("half_life"), Item::Int(hl)));
        }
        if no_branch_flag {
            msg_pairs.push((fit!("no_branch?"), true.fit()));
        }
        let msg_item: Item = assoc::Association::derive_iter(msg_pairs).fit();
        if !is_identity_link_proof {
            if let Some(weave) = guard.weaves.get_mut(weave_id) {
                let _ = insert_or_replace_weave_record(
                    db_path,
                    weave,
                    msg_id.clone(),
                    sent_at_ms,
                    msg_item.clone(),
                    None,
                );
                if focus_popped && outbound_meta.parent_id.is_none() && !outbound_meta.no_branch {
                    weave.focus_id = resolved_focus_id.clone();
                }
                if focused_branch_on_input
                    && !outbound_meta.no_branch
                    && outbound_meta.replace_id.is_none()
                {
                    let out_canon = mapper::canonical_target_id_for_item(&msg_item).unwrap_or(msg_id);
                    weave.focus_id = Some(out_canon);
                }
            }
        }
        return Some((out_cap, msg_item));
    }

    // Local-only weaves without a backing output stream
    let local_id = format!("m_{seq_num}");
    let mut local_msg = make_message_item(&author_id, "You", sent_at_ms, content_item);
    if let Some(me) = extract_assoc_entries(&local_msg) {
        let mut pairs: Vec<(assoc::KeyItem, Item)> = me
            .into_iter()
            .map(|(k, v)| (key_item_from_str(&k), v))
            .collect();
        if !pairs.iter().any(|(k, _)| mapper::key_to_string(k) == "id") {
            pairs.push((fit!("id"), local_id.clone().fit()));
        }
        if let Some(rto) = responds_to_opt {
            pairs.push((fit!("responds_to"), rto));
        }
        if let Some(ref pid) = effective_part_of {
            pairs.push((fit!("part_of"), pid.clone().fit()));
        }
        if replace_flag {
            pairs.push((fit!("replace"), true.fit()));
        }
        if let Some(rk) = replace_key_opt {
            pairs.push((fit!("replace_key"), rk.fit()));
        }
        if let Some(notify_val) = notify_opt {
            pairs.push((fit!("notify"), notify_val.fit()));
        }
        if let Some(hl) = half_life_opt {
            pairs.push((fit!("half_life"), Item::Int(hl)));
        }
        if no_branch_flag {
            pairs.push((fit!("no_branch?"), true.fit()));
        }
        local_msg = assoc::Association::derive_iter(pairs).fit();
    }
    if let Some(weave) = guard.weaves.get_mut(weave_id) {
        let _ = insert_or_replace_weave_record(
            db_path,
            weave,
            local_id.clone(),
            sent_at_ms,
            local_msg.clone(),
            None,
        );
        if focus_popped && outbound_meta.parent_id.is_none() && !outbound_meta.no_branch {
            weave.focus_id = resolved_focus_id.clone();
        }
        if focused_branch_on_input
            && !outbound_meta.no_branch
            && outbound_meta.replace_id.is_none()
        {
            let out_canon = mapper::canonical_target_id_for_item(&local_msg).unwrap_or(local_id);
            weave.focus_id = Some(out_canon);
        }
    }
    None
}

pub(crate) fn drain_weave_receivers(
    db_path: &Path,
    guard: &mut SessionInner,
) -> (Vec<String>, Vec<(StreamWriteCap, Vec<Item>)>, Vec<String>) {
    let mut pending: Vec<(String, Item)> = Vec::new();
    let mut blocked: Vec<String> = Vec::new();
    for (wid, weave) in guard.weaves.iter() {
        let writable = is_weave_writable_by(weave, &guard.active_root_address);
        if let Some(ref rx) = weave.local_input_rx {
            while let Ok(raw_item) = rx.try_recv() {
                if !writable {
                    if let Err(msg) =
                        ensure_weave_writable_by_active(guard, &guard.active_root_address, wid)
                    {
                        blocked.push(msg);
                    }
                    continue;
                }
                if let Ok(wire_item) =
                    serialize_for_conversation(db_path, Some(&guard.active_root_address), raw_item)
                {
                    pending.push((wid.clone(), wire_item));
                }
            }
        }
    }
    let mut touched = Vec::new();
    let mut stream_writes: Vec<(StreamWriteCap, Vec<Item>)> = Vec::new();
    for (wid, wire_item) in pending {
        if let Some((out_cap, msg_item)) =
            append_outbound_item_to_weave(db_path, guard, &wid, wire_item)
        {
            stream_writes.push((out_cap, with_relation_edges(msg_item)));
        }
        if !touched.contains(&wid) {
            touched.push(wid);
        }
    }
    (touched, stream_writes, blocked)
}

pub(crate) async fn replay_pending_snippets_for_target_async(
    node: &SubverseNode,
    wid: &str,
    target_id: &str,
) -> bool {
    for _attempt in 0..8 {
        let (base_opt, log_snap) = {
            let g = node.inner.lock().unwrap();
            let Some(w) = g.weaves.get(wid) else {
                return false;
            };
            let b = w.snippet_bases.get(target_id).cloned();
            let l = w
                .snippet_logs
                .get(target_id)
                .cloned()
                .unwrap_or_default();
            if l.is_empty() && b.is_none() {
                return false;
            }
            (b, l)
        };

        let (base_ts, mut cur_opt, outer_env_opt, content_key) = match base_opt {
            Some((bts, ref item)) => {
                let (c, oe, ck) = unwrap_snippet_base_entity(item);
                (bts, c, oe, ck)
            }
            None => (0, None, None, String::new()),
        };

        let mut max_ts = base_ts;
        for entry in &log_snap {
            max_ts = max_ts.max(entry.sent_at);
            let is_tomb = entry.op.as_deref().is_some_and(|o| {
                o.eq_ignore_ascii_case("tombstone") || o.eq_ignore_ascii_case("delete")
            });
            if is_tomb {
                cur_opt = None;
            } else if let Ok(next_opt) =
                kcats::types::container::pipe::materialize::eval_snippet_on_entity(
                    cur_opt.clone(),
                    &entry.code,
                    kcats::types::container::pipe::materialize::DEFAULT_SNIPPET_MAX_STEPS,
                )
                .await
            {
                cur_opt = next_opt;
            }
        }

        let mut g = node.inner.lock().unwrap();
        let Some(w) = g.weaves.get_mut(wid) else {
            return false;
        };
        let base_matches = w.snippet_bases.get(target_id).map(|(t, _)| *t)
            == base_opt.as_ref().map(|(t, _)| *t);
        let log_matches = w
            .snippet_logs
            .get(target_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
            == log_snap.as_slice();
        if !base_matches || !log_matches {
            continue;
        }
        let idx_opt = if cur_opt.is_none() {
            None
        } else {
            w.items.iter().rposition(|r| {
                r.id == target_id || extract_weave_item_meta(&r.id, &r.item).matches_id(target_id)
            })
        };
        return commit_snippet_result_in_weave(
            &node.db_path,
            w,
            target_id,
            idx_opt,
            outer_env_opt,
            &content_key,
            cur_opt,
            max_ts,
        );
    }
    false
}

pub(crate) async fn apply_logged_snippet_on_node_async(
    node: &SubverseNode,
    wid: &str,
    target_id: &str,
    order_key: String,
    op_opt: Option<String>,
    code: String,
    snip_sent: i64,
) -> bool {
    {
        let mut g = node.inner.lock().unwrap();
        let Some(w) = g.weaves.get_mut(wid) else {
            return false;
        };
        if !w.snippet_bases.contains_key(target_id) {
            if let Some(idx) = w.items.iter().rposition(|r| {
                r.id == target_id || extract_weave_item_meta(&r.id, &r.item).matches_id(target_id)
            }) {
                let base_rec = &w.items[idx];
                w.snippet_bases
                    .insert(target_id.to_string(), (base_rec.sent_at, base_rec.item.clone()));
            }
        }
        if let Some((base_ts, _)) = w.snippet_bases.get(target_id) {
            if snip_sent < *base_ts {
                return false;
            }
        }
        let log = w.snippet_logs.entry(target_id.to_string()).or_default();
        if log.iter().any(|e| e.order_key == order_key) {
            return false;
        }
        log.push(LoggedWeaveSnippet {
            sent_at: snip_sent,
            order_key,
            op: op_opt,
            code,
        });
        log.sort_by(|a, b| (a.sent_at, &a.order_key).cmp(&(b.sent_at, &b.order_key)));
    }
    replay_pending_snippets_for_target_async(node, wid, target_id).await
}

pub(crate) fn spawn_weave_input_watchers(
    node: &Arc<SubverseNode>,
    watchers: Vec<(String, StreamReadCap, u64)>,
) {
    let weak_node = Arc::downgrade(node);
    for (wid, cap, from_seq) in watchers {
        let should_spawn = {
            let g = node.inner.lock().unwrap();
            g.weaves
                .get(&wid)
                .is_some_and(|w| !w.watched_inputs.contains_key(&cap.stream_id))
        };
        if !should_spawn {
            continue;
        }
        let peer_assoc = node.inner.lock().unwrap().peer_assoc.clone();
        let db_path = node.db_path.clone();
        let weak_w = Weak::clone(&weak_node);
        let wid_task = wid.clone();
        let cap_sid = cap.stream_id.clone();
        let sid_task = cap.stream_id.clone();

        let join = TOKIO_RT.spawn(async move {
            let _ = register_read_cap_in_store(&db_path, &cap);
            let spec = cap.to_watch_spec(from_seq, true);
            if kcats_p2p::stream_follow(peer_assoc.clone(), spec)
                .into_future()
                .await
                .is_err()
            {
                return;
            }
            let Ok(stream_out) = watch_stream_nodes_at(&db_path, &sid_task, from_seq, false)
            else {
                return;
            };

            let mut notified_cursor: u64 = kcats_db::open_shared_store(&db_path)
                .ok()
                .and_then(|s| {
                    Some(kcats_db::lock_shared_store(&s)).and_then(|g| g.get_cursor(NOTIFY_CURSOR_CONSUMER, &sid_task).ok())
                })
                .unwrap_or(0);
            let mut local_seq = from_seq;
            while let Ok(row_item) = stream_out.receiver.recv_async().await {
                let Some(row_entries) = extract_assoc_entries(&row_item) else {
                    continue;
                };
                let Some(ev_item) = row_entries.get("item").cloned() else {
                    continue;
                };
                let cur_seq_u64 = match row_entries.get("seq") {
                    Some(Item::Int(n)) if *n >= 0 => *n as u64,
                    _ => local_seq,
                };
                let seq_idx = cur_seq_u64 as usize;
                local_seq = cur_seq_u64.saturating_add(1);
                let Some(node_live) = weak_w.upgrade() else {
                    return;
                };
                let is_unseen = cur_seq_u64 >= notified_cursor;
                if local_seq > notified_cursor {
                    notified_cursor = local_seq;
                    if let Ok(shared) = kcats_db::open_shared_store(&db_path) {
                        {
        let store_guard = kcats_db::lock_shared_store(&shared);
                            let _ = store_guard.set_cursor(
                                NOTIFY_CURSOR_CONSUMER,
                                &sid_task,
                                notified_cursor,
                            );
                        }
                    }
                }
                if let Some((target_id, op_opt, code, snip_sent, notify_explicit)) =
                    extract_snippet_from_stream_item(&ev_item)
                {
                    let seq_key = format!("seq:{sid_task}:{seq_idx}");
                    let already_seen = {
                        let mut g = node_live.inner.lock().unwrap();
                        g.weaves
                            .get_mut(&wid_task)
                            .is_none_or(|w| !w.seen_msg_ids.insert(seq_key))
                    };
                    if already_seen {
                        continue;
                    }
                    if let Some(snip_item) = unwrap_snippet_item(&ev_item) {
                        let _ = materialize_snippet_event_async(
                            &node_live.db_path,
                            &sid_task,
                            &cap.pubkey,
                            &snip_item,
                        )
                        .await;
                    }
                    let order_key = format!("seq:{sid_task}:{seq_idx:012}");
                    let changed = apply_logged_snippet_on_node_async(
                        &node_live,
                        &wid_task,
                        &target_id,
                        order_key,
                        op_opt,
                        code,
                        snip_sent,
                    )
                    .await;
                    if changed {
                        node_live.host.on_event(NodeEvent::WeaveUpdated {
                            weave_id: wid_task.clone(),
                        });
                        if is_unseen && notify_explicit {
                            let node_eval = Arc::clone(&node_live);
                            let wid_eval = wid_task.clone();
                            let materialized_opt = {
                                let g = node_live.inner.lock().unwrap();
                                g.weaves.get(&wid_task).and_then(|w| {
                                    w.items
                                        .iter()
                                        .rev()
                                        .find(|r| {
                                            r.id == target_id
                                                || extract_weave_item_meta(&r.id, &r.item)
                                                    .matches_id(&target_id)
                                        })
                                        .map(|r| r.item.clone())
                                })
                            };
                            if let Some(msg_for_notify) = materialized_opt {
                                if !is_silent_plumbing_item(&msg_for_notify) {
                                    let notif_body = message_body_for_notification(
                                        &node_live.db_path,
                                        &msg_for_notify,
                                        None,
                                        None,
                                    );
                                    if !notif_body.trim().is_empty() {
                                        let _ = tokio::task::spawn_blocking(move || {
                                            maybe_evaluate_and_emit_notification(
                                                &node_eval,
                                                &wid_eval,
                                                &msg_for_notify,
                                                &notif_body,
                                                snip_sent,
                                            );
                                        })
                                        .await;
                                    }
                                }
                            }
                        }
                    }
                    continue;
                }
                let Some((msg_id, sent_at, msg_item)) =
                    parse_message_from_stream_item(&ev_item, &sid_task, seq_idx)
                else {
                    if let Some(granted_cap) = extract_weave_stream_grant(&ev_item) {
                        let granted_root_opt = granted_cap.root_id.map(|r| encode_b64(&r));
                        let (grant_writes, extra_watchers, need_profile_watch) = {
                            let mut g = node_live.inner.lock().unwrap();
                            let owner_keys = g
                                .weaves
                                .get(&wid_task)
                                .and_then(|w| w.owner_root.as_deref())
                                .and_then(|r| g.personas_keys.get(r).cloned())
                                .unwrap_or_else(|| node_live.keys_snapshot());
                            let mut writes = Vec::new();
                            let mut watchers = Vec::new();
                            let mut added = false;
                            if let Some(w) = g.weaves.get_mut(&wid_task) {
                                if (w.kind == WeaveKind::Peer || w.kind == WeaveKind::Group)
                                    && w.input_caps.len() < 16
                                    && !w.input_caps.iter().any(|c| c.stream_id == granted_cap.stream_id)
                                {
                                    let _ = register_read_cap_in_store(&node_live.db_path, &granted_cap);
                                    grant_stream_to_persona(
                                        &node_live.db_path,
                                        &owner_keys.root_address,
                                        &granted_cap.stream_id,
                                    );
                                    w.input_caps.push(granted_cap);
                                    w.summary.source_count = w.input_caps.len().max(1) as u32;
                                    watchers = hydrate_weave_inputs_sync(&node_live.db_path, w, None)
                                        .into_iter()
                                        .map(|(c, f)| (wid_task.clone(), c, f))
                                        .collect();
                                    added = true;
                                }
                            }
                            if added && owner_keys.provisioned {
                                queue_weave_persist(&owner_keys, &mut g, &wid_task, &mut writes);
                            }
                            let watch_prof = granted_root_opt.filter(|gr| {
                                !gr.is_empty()
                                    && !local_identity_list(&g).contains(gr)
                                    && !g.watched_public_profiles.contains_key(gr)
                            });
                            (writes, watchers, watch_prof)
                        };
                        if !grant_writes.is_empty() {
                            flush_pending_writes_async(&peer_assoc, grant_writes).await;
                        }
                        if let Some(ref groot) = need_profile_watch {
                            if stream_tree_size_in_store(&node_live.db_path, groot) == 0 {
                                if let Ok(lbytes) = decode_digest_32(groot) {
                                    let r_spec = assoc::Association::derive_iter([
                                        (fit!("id"), groot.clone().fit()),
                                        (fit!("root-id"), lbytes.to_vec().fit()),
                                        (fit!("script-hash"), lbytes.to_vec().fit()),
                                        (fit!("kind"), fit!("root")),
                                        (fit!("encrypted"), false.fit()),
                                        (fit!("timeout-ms"), Item::Int(1000)),
                                        (fit!("min-tree-size"), Item::Int(1)),
                                        (fit!("share"), true.fit()),
                                    ])
                                    .fit();
                                    let _ = kcats_p2p::stream_sync(peer_assoc.clone(), r_spec)
                                        .into_future()
                                        .await;
                                }
                            }
                            spawn_public_profile_watcher(&node_live, groot);
                        }
                        if !extra_watchers.is_empty() {
                            spawn_weave_input_watchers(&node_live, extra_watchers);
                            let _ = node_live.weave_seq_tx.send_modify(|s| *s = s.wrapping_add(1));
                            node_live.host.on_event(NodeEvent::WeaveUpdated {
                                weave_id: wid_task.clone(),
                            });
                        }
                        continue;
                    }
                    let is_same_actor_edge = extract_assoc_entries(&ev_item).is_some_and(|ee| {
                        ee.get("relation")
                            .and_then(item_as_str)
                            .is_some_and(|r| r == "same_actor_as")
                    });
                    if is_same_actor_edge {
                        let _ = node_live.weave_seq_tx.send_modify(|s| *s = s.wrapping_add(1));
                        node_live.host.on_event(NodeEvent::WeaveUpdated {
                            weave_id: wid_task.clone(),
                        });
                    }
                    continue;
                };

                // Gate incoming IntroductionInvite messages against authenticated stream owner & trust path!
                let (owner_keys, contacts_sids, contacts_snap) = {
                    let g = node_live.inner.lock().unwrap();
                    let ok = g
                        .weaves
                        .get(&wid_task)
                        .and_then(|w| w.owner_root.as_deref())
                        .and_then(|r| g.personas_keys.get(r).cloned())
                        .unwrap_or_else(|| node_live.keys_snapshot());
                    let role_caps = g.persona_role_caps.get(&ok.root_address).unwrap_or(&g.role_caps);
                    let csids = ok.all_contacts_stream_ids(role_caps);
                    let cmap = g
                        .persona_contacts
                        .get(&ok.root_address)
                        .unwrap_or(&g.contacts)
                        .clone();
                    (ok, csids, cmap)
                };
                let self_root = owner_keys.root_address.clone();
                let self_dh_sk = owner_keys.dh_secret;
                match evaluate_incoming_intro_invite(
                    &node_live.db_path,
                    &self_root,
                    &contacts_sids,
                    &contacts_snap,
                    &cap,
                    &msg_item,
                    sent_at,
                ) {
                    IntroGateOutcome::NotIntro => {}
                    IntroGateOutcome::DropSilently => {
                        let mut g = node_live.inner.lock().unwrap();
                        if let Some(w) = g.weaves.get_mut(&wid_task) {
                            w.seen_msg_ids.insert(msg_id);
                        }
                        continue;
                    }
                    IntroGateOutcome::OwnSentIntro { invite_id } => {
                        let mut g = node_live.inner.lock().unwrap();
                        g.intro_statuses
                            .entry(invite_id)
                            .or_insert_with(|| "sent".to_string());
                    }
                    IntroGateOutcome::Ask {
                        mut view,
                        subject_dh,
                        subject_slots,
                        intro_rv_token,
                    } => {
                        view.introducer_weave_id = peer_weave_id_for_persona(
                            owner_keys.persona_index,
                            &owner_keys.root_address,
                            &view.introducer_address,
                        );
                        let mut drop_ignored = false;
                        let mut need_already_decision = false;
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            let existing_st = g.intro_statuses.get(&view.invite_id).cloned();
                            if existing_st.as_deref() == Some("ignored") {
                                if let Some(w) = g.weaves.get_mut(&wid_task) {
                                    w.seen_msg_ids.insert(msg_id.clone());
                                }
                                drop_ignored = true;
                            } else if let Some(st) = existing_st {
                                view.status = st;
                            } else if g
                                .persona_contacts
                                .get(&owner_keys.root_address)
                                .unwrap_or(&g.contacts)
                                .contains_key(&view.subject_address)
                            {
                                g.intro_statuses
                                    .insert(view.invite_id.clone(), "already_contact".to_string());
                                need_already_decision = true;
                            } else {
                                g.intro_statuses
                                    .insert(view.invite_id.clone(), "pending".to_string());
                                g.pending_intro_dh
                                    .insert(view.invite_id.clone(), subject_dh);
                                if let Some(rv) = intro_rv_token {
                                    g.pending_intro_rv.insert(view.invite_id.clone(), rv);
                                }
                                if !subject_slots.is_empty() {
                                    g.pending_intro_slots
                                        .insert(view.invite_id.clone(), subject_slots);
                                }
                                g.pending_intros.insert(view.invite_id.clone(), view.clone());
                            }
                        }
                        if need_already_decision && owner_keys.provisioned {
                            let mut writes = Vec::new();
                            {
                                let mut g = node_live.inner.lock().unwrap();
                                queue_role_write(
                                    &owner_keys,
                                    &mut g,
                                    "contacts",
                                    build_intro_decision_item(&view.invite_id, "already_contact"),
                                    &mut writes,
                                );
                            }
                            flush_pending_writes_async(&peer_assoc, writes).await;
                        }
                        if drop_ignored {
                            continue;
                        }
                    }
                    IntroGateOutcome::AutoAccept {
                        mut view,
                        subject_dh,
                        subject_slots,
                        intro_rv_token,
                    } => {
                        view.introducer_weave_id = peer_weave_id_for_persona(
                            owner_keys.persona_index,
                            &owner_keys.root_address,
                            &view.introducer_address,
                        );
                        let mut drop_ignored = false;
                        let mut auto_writes = Vec::new();
                        let mut auto_watchers = Vec::new();
                        let mut auto_added = Vec::new();
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            let existing_st = g.intro_statuses.get(&view.invite_id).cloned();
                            if existing_st.as_deref() == Some("ignored") {
                                if let Some(w) = g.weaves.get_mut(&wid_task) {
                                    w.seen_msg_ids.insert(msg_id.clone());
                                }
                                drop_ignored = true;
                            } else if existing_st.is_none() {
                                auto_added = queue_auto_intros_locked(
                                    &node_live.db_path,
                                    &owner_keys,
                                    &mut g,
                                    vec![PendingAutoIntro {
                                        view,
                                        subject_dh,
                                        subject_slots,
                                        intro_rv_token,
                                    }],
                                    &mut auto_writes,
                                    &mut auto_watchers,
                                );
                            }
                        }
                        if drop_ignored {
                            continue;
                        }
                        if !auto_writes.is_empty() {
                            flush_pending_writes_async(&peer_assoc, auto_writes).await;
                        }
                        if !auto_watchers.is_empty() {
                            spawn_weave_input_watchers(&node_live, auto_watchers);
                            spawn_weave_local_input_pumps(&node_live);
                        }
                        if !auto_added.is_empty() {
                            node_live.wake_mesh_worker();
                            let weak_poll = Arc::downgrade(&node_live);
                            let auto_wids: Vec<String> =
                                auto_added.iter().map(|(w, _, _)| w.clone()).collect();
                            TOKIO_RT.spawn(async move {
                                if let Some(n) = weak_poll.upgrade() {
                                    poll_peer_dm_slots_async(&n).await;
                                }
                                for delay_ms in [350u64, 750, 1200, 1800, 2500] {
                                    tokio::time::sleep(Duration::from_millis(delay_ms)).await;
                                    let Some(n) = weak_poll.upgrade() else {
                                        return;
                                    };
                                    let all_in = {
                                        let g = n.inner.lock().unwrap();
                                        auto_wids.iter().all(|wid| {
                                            g.weaves
                                                .get(wid)
                                                .is_none_or(|w| w.dm_in_secret.is_some())
                                        })
                                    };
                                    if all_in {
                                        return;
                                    }
                                    poll_peer_dm_slots_async(&n).await;
                                }
                            });
                            for (new_wid, _intro_wid, subj_addr) in auto_added {
                                spawn_public_profile_watcher(&node_live, &subj_addr);
                                node_live
                                    .host
                                    .on_event(NodeEvent::WeaveUpdated { weave_id: new_wid });
                            }
                        }
                    }
                }

                // If this message carries a deniable cross-persona IdentityLinkIntent/Proof and we haven't
                // synced the linked root stream yet, best-effort sync its public root stream first!
                if let Some(linked_addr) = extract_assoc_entries(&msg_item)
                    .and_then(|me| me.get("content").cloned())
                    .and_then(|c| extract_assoc_entries(&c))
                    .filter(|ce| {
                        ce.get("type")
                            .and_then(item_as_str)
                            .map(|t| {
                                t.eq_ignore_ascii_case("identitylinkintent")
                                    || t.eq_ignore_ascii_case("identitylinkproof")
                            })
                            .unwrap_or(false)
                    })
                    .and_then(|ce| ce.get("linked_address").and_then(item_as_str))
                {
                    if !contacts_snap.contains_key(&linked_addr)
                        && stream_tree_size_in_store(&node_live.db_path, &linked_addr) == 0
                    {
                        if let Ok(lbytes) = decode_digest_32(&linked_addr) {
                            let r_spec = assoc::Association::derive_iter([
                                (fit!("id"), linked_addr.fit()),
                                (fit!("root-id"), lbytes.to_vec().fit()),
                                (fit!("script-hash"), lbytes.to_vec().fit()),
                                (fit!("kind"), fit!("root")),
                                (fit!("encrypted"), false.fit()),
                                (fit!("timeout-ms"), Item::Int(1000)),
                                (fit!("min-tree-size"), Item::Int(1)),
                                (fit!("share"), true.fit()),
                            ])
                            .fit();
                            let _ = kcats_p2p::stream_sync(peer_assoc.clone(), r_spec)
                                .into_future()
                                .await;
                        }
                    }
                }

                let pending_tags_snap = node_live
                    .inner
                    .lock()
                    .unwrap()
                    .pending_incoming_link_tags
                    .clone();
                let _ = self_dh_sk;
                match evaluate_incoming_identity_link(
                    &node_live.db_path,
                    &self_root,
                    &contacts_snap,
                    &pending_tags_snap,
                    &cap,
                    &msg_item,
                    sent_at,
                ) {
                    IdentityLinkOutcome::NotLink => {}
                    IdentityLinkOutcome::DropSilently => {
                        let mut g = node_live.inner.lock().unwrap();
                        if let Some(w) = g.weaves.get_mut(&wid_task) {
                            w.seen_msg_ids.insert(msg_id);
                        }
                        continue;
                    }
                    IdentityLinkOutcome::IncomingIntent {
                        challenge_id,
                        current_address,
                        linked_address,
                        linked_kem_pk,
                    } => {
                        if let Ok((kem_ct, expected_tag)) = intro::build_kem_link_challenge(
                            &linked_kem_pk,
                            &current_address,
                            &linked_address,
                            &self_root,
                        ) {
                            let outbound_opt = {
                                let mut g = node_live.inner.lock().unwrap();
                                if let Some(w) = g.weaves.get_mut(&wid_task) {
                                    w.seen_msg_ids.insert(msg_id);
                                }
                                g.pending_incoming_link_tags.insert(
                                    challenge_id.clone(),
                                    (
                                        current_address.clone(),
                                        linked_address.clone(),
                                        expected_tag,
                                    ),
                                );
                                let ch_content = assoc::Association::derive_iter([
                                    (fit!("type"), fit!("IdentityLinkChallenge")),
                                    (fit!("id"), challenge_id.fit()),
                                    (fit!("current_address"), self_root.clone().fit()),
                                    (fit!("linked_address"), linked_address.fit()),
                                    (fit!("peer_address"), current_address.fit()),
                                    (fit!("kem_ciphertext"), kem_ct.fit()),
                                    (fit!("sent_at"), Item::Int(now_epoch_ms())),
                                ])
                                .fit();
                                append_outbound_item_to_weave(
                                    &node_live.db_path,
                                    &mut g,
                                    &wid_task,
                                    ch_content,
                                )
                            };
                            if let Some((out_cap, out_msg)) = outbound_opt {
                                flush_pending_writes_async(
                                    &peer_assoc,
                                    vec![(out_cap, vec![out_msg])],
                                )
                                .await;
                            }
                        } else {
                            let mut g = node_live.inner.lock().unwrap();
                            if let Some(w) = g.weaves.get_mut(&wid_task) {
                                w.seen_msg_ids.insert(msg_id);
                            }
                        }
                        continue;
                    }
                    IdentityLinkOutcome::IncomingChallenge {
                        challenge_id,
                        challenger_address,
                        linked_address,
                        kem_ciphertext,
                    } => {
                        let other_seed_opt = {
                            let mut g = node_live.inner.lock().unwrap();
                            if let Some(w) = g.weaves.get_mut(&wid_task) {
                                w.seen_msg_ids.insert(msg_id);
                            }
                            g.pending_outgoing_link_seeds
                                .get(&(challenger_address.clone(), linked_address.clone()))
                                .map(|z| **z)
                                .or_else(|| {
                                    g.personas_keys
                                        .get(&linked_address)
                                        .map(|pk| pk.dh_secret)
                                })
                        };
                        if let Some(mut other_seed) = other_seed_opt {
                            let tag_res = intro::respond_kem_link_challenge(
                                &other_seed,
                                &kem_ciphertext,
                                &self_root,
                                &linked_address,
                                &challenger_address,
                            );
                            other_seed.zeroize();
                            if let Ok(proof_tag) = tag_res {
                                let outbound_opt = {
                                    let mut g = node_live.inner.lock().unwrap();
                                    let pr_content = assoc::Association::derive_iter([
                                        (fit!("type"), fit!("IdentityLinkProof")),
                                        (fit!("challenge_id"), challenge_id.fit()),
                                        (fit!("current_address"), self_root.clone().fit()),
                                        (fit!("linked_address"), linked_address.fit()),
                                        (fit!("peer_address"), challenger_address.fit()),
                                        (fit!("proof"), proof_tag.to_vec().fit()),
                                        (fit!("sent_at"), Item::Int(now_epoch_ms())),
                                    ])
                                    .fit();
                                    append_outbound_item_to_weave(
                                        &node_live.db_path,
                                        &mut g,
                                        &wid_task,
                                        pr_content,
                                    )
                                };
                                if let Some((out_cap, out_msg)) = outbound_opt {
                                    flush_pending_writes_async(
                                        &peer_assoc,
                                        vec![(out_cap, vec![out_msg])],
                                    )
                                    .await;
                                }
                            }
                        }
                        continue;
                    }
                    IdentityLinkOutcome::Accept {
                        challenge_id,
                        current_address,
                        linked_address,
                        verified_at_ms,
                    } => {
                        let mut link_writes = Vec::new();
                        {
                            let mut g = node_live.inner.lock().unwrap();
                            g.pending_incoming_link_tags.remove(&challenge_id);
                            if let Some(w) = g.weaves.get_mut(&wid_task) {
                                w.seen_msg_ids.insert(msg_id);
                            }
                            queue_verified_links_locked(
                                &node_live.db_path,
                                &owner_keys,
                                &mut g,
                                vec![(current_address, linked_address, verified_at_ms)],
                                &mut link_writes,
                            );
                        }
                        flush_pending_writes_async(&peer_assoc, link_writes).await;
                        continue;
                    }
                }

                let msg_author_id = extract_assoc_entries(&msg_item)
                    .and_then(|e| e.get("author_id").and_then(item_as_str))
                    .unwrap_or_default();
                let db_author_names = node_live.cached_identity_names();
                let msg_for_notify = msg_item.clone();
                let (notif_body, inserted, was_replacement, replay_target_opt, watch_sender_root) = {
                    let mut g = node_live.inner.lock().unwrap();
                    let author_names = build_known_author_names(db_author_names, &g);
                    let nb = message_body_for_notification(
                        &node_live.db_path,
                        &msg_item,
                        Some(&author_names),
                        Some(&g.intro_statuses),
                    );
                    let need_profile = !msg_author_id.is_empty()
                        && msg_author_id != "anon"
                        && !local_identity_list(&g).contains(&msg_author_id)
                        && decode_digest_32(&msg_author_id).is_ok()
                        && !g.watched_public_profiles.contains_key(&msg_author_id);
                    let meta_rk = extract_weave_item_meta(&msg_id, &msg_item).replace_id;
                    let seq_key = format!("seq:{sid_task}:{seq_idx}");
                    let (ins, was_rep, need_replay) = if let Some(w) = g.weaves.get_mut(&wid_task) {
                        let res = insert_or_replace_weave_record(
                            &node_live.db_path,
                            w,
                            msg_id,
                            sent_at,
                            msg_item,
                            Some(seq_key),
                        );
                        let rk_opt = if res.0 {
                            meta_rk.filter(|rk| w.snippet_logs.get(rk).is_some_and(|l| !l.is_empty()))
                        } else {
                            None
                        };
                        (res.0, res.1, rk_opt)
                    } else {
                        (false, false, None)
                    };
                    (
                        nb,
                        ins,
                        was_rep,
                        need_replay,
                        if need_profile { Some(msg_author_id) } else { None },
                    )
                };
                if let Some(sender_root) = watch_sender_root {
                    spawn_public_profile_watcher(&node_live, &sender_root);
                }
                let mut replay_changed = false;
                if let Some(ref rk) = replay_target_opt {
                    replay_changed =
                        replay_pending_snippets_for_target_async(&node_live, &wid_task, rk).await;
                }
                if inserted || replay_changed {
                    node_live.host.on_event(NodeEvent::WeaveUpdated {
                        weave_id: wid_task.clone(),
                    });
                    let want_notify = if !inserted || is_machine_backup_status_item(&msg_for_notify) {
                        false
                    } else {
                        extract_item_notify_override(&msg_for_notify).unwrap_or(!was_replacement)
                    };
                    if is_unseen && want_notify {
                        let node_eval = Arc::clone(&node_live);
                        let wid_eval = wid_task.clone();
                        let _ = tokio::task::spawn_blocking(move || {
                            maybe_evaluate_and_emit_notification(
                                &node_eval,
                                &wid_eval,
                                &msg_for_notify,
                                &notif_body,
                                sent_at,
                            );
                        })
                        .await;
                    }
                }
            }
        });

        let ah = join.abort_handle();
        let mut g = node.inner.lock().unwrap();
        if let Some(w) = g.weaves.get_mut(&wid) {
            if w.watched_inputs.contains_key(&cap_sid) {
                ah.abort();
            } else {
                w.watched_inputs.insert(cap_sid, ah);
            }
        } else {
            ah.abort();
        }
    }
}

pub(crate) fn spawn_weave_local_input_pumps(node: &Arc<SubverseNode>) {
    let weak_node = Arc::downgrade(node);
    let to_spawn: Vec<(String, flume::Receiver<Item>)> = {
        let g = node.inner.lock().unwrap();
        g.weaves
            .iter()
            .filter_map(|(wid, w)| {
                if w.is_paused || g.watched_local_inputs.contains_key(wid) {
                    None
                } else {
                    w.local_input_rx.as_ref().map(|rx| (wid.clone(), rx.clone()))
                }
            })
            .collect()
    };
    for (wid, rx) in to_spawn {
        let weak_w = Weak::clone(&weak_node);
        let wid_task = wid.clone();
        let join = TOKIO_RT.spawn(async move {
            while let Ok(raw_item) = rx.recv_async().await {
                let Some(node_live) = weak_w.upgrade() else {
                    return;
                };
                let (peer_assoc, outbound, allowed) = {
                    let mut g = node_live.inner.lock().unwrap();
                    let active_root = g.active_root_address.clone();
                    let Ok(wire_item) =
                        serialize_for_conversation(&node_live.db_path, Some(&active_root), raw_item)
                    else {
                        continue;
                    };
                    let writable = g
                        .weaves
                        .get(&wid_task)
                        .is_some_and(|w| is_weave_writable_by(w, &active_root));
                    if !writable {
                        (g.peer_assoc.clone(), None, false)
                    } else {
                        let out = append_outbound_item_to_weave(
                            &node_live.db_path,
                            &mut g,
                            &wid_task,
                            wire_item,
                        );
                        (g.peer_assoc.clone(), out, true)
                    }
                };
                if !allowed {
                    continue;
                }
                if let Some((out_cap, msg_item)) = outbound {
                    let active_r = node_live.keys_snapshot().root_address;
                    if !active_r.is_empty() {
                        let _ = node_live.ensure_persona_root_published(&active_r);
                    }
                    let bundled = bundle_pim_substream_if_needed_async(
                        &peer_assoc,
                        &node_live.db_path,
                        (!active_r.is_empty()).then_some(active_r.as_str()),
                        msg_item,
                    )
                    .await;
                    flush_pending_writes_async(&peer_assoc, vec![(out_cap, with_relation_edges(bundled))]).await;
                }
                node_live.host.on_event(NodeEvent::WeaveUpdated {
                    weave_id: wid_task.clone(),
                });
            }
        });
        let ah = join.abort_handle();
        let mut g = node.inner.lock().unwrap();
        if !g.weaves.contains_key(&wid) || g.watched_local_inputs.contains_key(&wid) {
            ah.abort();
        } else {
            g.watched_local_inputs.insert(wid, ah);
        }
    }
}

pub(crate) fn spawn_weave_display_pump(
    weak_node: Weak<SubverseNode>,
    weave_id: String,
    display_rx: flume::Receiver<Item>,
) {
    TOKIO_RT.spawn(async move {
        let display_cursor_key = format!("weave_display:{weave_id}");
        let mut notified_display_seq: Option<u64> = None;
        let mut display_seq: u64 = 0;

        while let Ok(first_item) = display_rx.recv_async().await {
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let mut batch = Vec::with_capacity(16);
            batch.push(first_item);
            while batch.len() < 64 {
                match display_rx.try_recv() {
                    Ok(next) => batch.push(next),
                    Err(_) => break,
                }
            }
            let mut any_updated = false;
            let mut pending_notifs: Vec<(Item, String, i64)> = Vec::new();
            let mut latest_notify_cursor: Option<u64> = None;

            for item in batch {
                if matches!(item, Item::Nothing) {
                    continue;
                }
                if let Some(entries) = extract_assoc_entries(&item) {
                    let type_str = entries.get("type").and_then(item_as_str);
                    if type_str.as_deref().is_some_and(|t| t.eq_ignore_ascii_case("Skip")) {
                        continue;
                    }
                    if type_str
                        .as_deref()
                        .is_some_and(|t| t.eq_ignore_ascii_case("CitationNotFound"))
                    {
                        let mut g = node.inner.lock().unwrap();
                        if !g.weaves.contains_key(&weave_id) {
                            return;
                        }
                        if let Some(req_id) = entries
                            .get("requested_id")
                            .and_then(item_as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                        {
                            g.citation_misses.insert(req_id);
                        }
                        continue;
                    }
                }
                let cur_seq = display_seq;
                display_seq = display_seq.saturating_add(1);
                let preview_str = preview_summary_for_item(&node.db_path, &item);
                let notif_body = message_body_for_notification(&node.db_path, &item, None, None);
                let item_for_notify = item.clone();
                let sent_at = extract_assoc_entries(&item)
                    .and_then(|e| e.get("sent_at").and_then(mapper::item_as_i64))
                    .unwrap_or_else(now_epoch_ms);
                let replace_id = extract_assoc_entries(&item).and_then(|e| {
                    if let Some(rk) = e
                        .get("replace_key")
                        .and_then(item_as_str)
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                    {
                        return Some(rk);
                    }
                    let wants_replace = e.get("replace").is_some_and(axiom::is_truthy);
                    if wants_replace {
                        return e
                            .get("id")
                            .and_then(item_as_str)
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty());
                    }
                    None
                });
                let (should_track, was_replacement) = {
                    let mut g = node.inner.lock().unwrap();
                    if let Some(entries) = extract_assoc_entries(&item) {
                        for key_field in ["id", "requested_id"] {
                            if let Some(key_val) = entries
                                .get(key_field)
                                .and_then(item_as_str)
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                            {
                                g.handles.insert(key_val, item.clone());
                            }
                        }
                    }
                    g.next_msg_seq += 1;
                    let rec_id = replace_id
                        .clone()
                        .unwrap_or_else(|| format!("wv_{}", g.next_msg_seq));
                    if let Some(w) = g.weaves.get_mut(&weave_id) {
                        let track_cursor = !w.input_caps.is_empty()
                            || (w.kind == WeaveKind::Custom
                                && !w.summary.has_local_input
                                && !w.program_item.as_ref().is_some_and(contains_ephemeral_item));
                        if !is_non_preview_weave_item(&item) && !preview_str.trim().is_empty() {
                            w.preview_update(&preview_str);
                        }
                        let replaced = if let Some((target_id, op_opt, code, snip_sent, _)) =
                            extract_snippet_from_stream_item(&item)
                        {
                            let _ = apply_snippet_to_weave_items_sync(
                                &node.db_path,
                                w,
                                &target_id,
                                op_opt.as_deref(),
                                &code,
                                snip_sent,
                            );
                            true
                        } else if let Some(rk) = replace_id.as_deref() {
                            let existing_idx = w
                                .items
                                .iter()
                                .rposition(|r| r.id == rk)
                                .or_else(|| {
                                    w.items.iter().rposition(|r| {
                                        extract_weave_item_meta(&r.id, &r.item).matches_id(rk)
                                    })
                                });
                            if let Some(idx) = existing_idx {
                                w.items[idx].sent_at = sent_at;
                                w.items[idx].item = item;
                                true
                            } else {
                                w.items.push(WeaveRecord {
                                    id: rec_id,
                                    sent_at,
                                    item,
                                });
                                false
                            }
                        } else {
                            w.items.push(WeaveRecord {
                                id: rec_id,
                                sent_at,
                                item,
                            });
                            false
                        };
                        sync_weave_intro_note(w);
                        refresh_weave_preview(&node.db_path, w, None);
                        any_updated = true;
                        (track_cursor, replaced)
                    } else {
                        return;
                    }
                };

                let allow_for_item = if is_machine_backup_status_item(&item_for_notify) {
                    false
                } else {
                    extract_item_notify_override(&item_for_notify).unwrap_or(!was_replacement)
                };

                let should_notify = if !allow_for_item {
                    false
                } else if should_track {
                    let prev = *notified_display_seq.get_or_insert_with(|| {
                        kcats_db::open_shared_store(&node.db_path)
                            .ok()
                            .and_then(|s| {
                                Some(kcats_db::lock_shared_store(&s)).and_then(|g| g.get_cursor(NOTIFY_CURSOR_CONSUMER, &display_cursor_key).ok())
                            })
                            .unwrap_or(0)
                    });
                    if cur_seq >= prev {
                        notified_display_seq = Some(display_seq);
                        latest_notify_cursor = Some(display_seq);
                        true
                    } else {
                        false
                    }
                } else {
                    true
                };

                if should_notify {
                    pending_notifs.push((item_for_notify, notif_body, sent_at));
                }
            }

            if let Some(seq) = latest_notify_cursor {
                if let Ok(shared) = kcats_db::open_shared_store(&node.db_path) {
                    {
        let sg = kcats_db::lock_shared_store(&shared);
                        let _ = sg.set_cursor(NOTIFY_CURSOR_CONSUMER, &display_cursor_key, seq);
                    }
                }
            }

            if any_updated {
                node.host.on_event(NodeEvent::WeaveUpdated {
                    weave_id: weave_id.clone(),
                });
            }

            for (item_for_notify, notif_body, sent_at) in pending_notifs {
                let node_eval = Arc::clone(&node);
                let wid_eval = weave_id.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    maybe_evaluate_and_emit_notification(
                        &node_eval,
                        &wid_eval,
                        &item_for_notify,
                        &notif_body,
                        sent_at,
                    );
                })
                .await;
            }
        }
    });
}
