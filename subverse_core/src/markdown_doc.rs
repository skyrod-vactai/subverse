use crate::ui_model::{MdAnchor, MdBlock, MdLink, MdSpan, MdTableAlign, MdTableCell, MdTableRow};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use std::collections::HashMap;

/// Parsed Markdown blocks paired with referenced Subverse media, citation target IDs,
/// and resolved intra-document anchor offsets.
#[derive(Clone)]
pub struct ParsedMarkdown {
    pub blocks: Vec<MdBlock>,
    pub anchors: Vec<MdAnchor>,
    pub media_refs: Vec<String>,
    pub citation_refs: Vec<String>,
}

/// Extracts unique `subverse:<id>` targets referenced by Markdown links or image embeds.
pub fn extract_subverse_refs_from_markdown(md: &str) -> (Vec<String>, Vec<String>) {
    let parsed = parse_markdown_raw(md);
    (parsed.media_refs, parsed.citation_refs)
}

/// Builds a compact plain-text excerpt from Markdown source when no explicit summary is set.
pub fn summarize_markdown_excerpt(md: &str, max_chars: usize) -> String {
    let mut out = String::new();
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    for ev in Parser::new_ext(md, opts) {
        match ev {
            Event::Text(t) | Event::Code(t) => {
                let cleaned = t.replace('\n', " ");
                let trimmed = cleaned.trim();
                if !trimmed.is_empty() {
                    if !out.is_empty() {
                        out.push(' ');
                    }
                    out.push_str(trimmed);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if !out.ends_with(' ') && !out.is_empty() {
                    out.push(' ');
                }
            }
            _ => {}
        }
        if out.chars().count() >= max_chars + 16 {
            break;
        }
    }
    let mut chars = out.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head.trim().to_string()
    }
}

/// Estimates whole-minute reading time (200 wpm, minimum 1 min for non-empty content).
pub fn estimate_reading_time_mins(md: &str) -> u32 {
    let words = md.split_whitespace().count();
    ((words + 199) / 200).max(1) as u32
}

fn push_unique(vec: &mut Vec<String>, id: &str) {
    if !id.is_empty() && !vec.iter().any(|existing| existing == id) {
        vec.push(id.to_string());
    }
}

fn parse_subverse_target(dest: &str) -> Option<String> {
    dest.trim()
        .strip_prefix("subverse:")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn parse_internal_anchor(dest: &str) -> Option<String> {
    dest.trim()
        .strip_prefix('#')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Converts a Markdown heading string into a GitHub-style anchor slug.
pub fn slugify_heading(text: &str) -> String {
    let mut out = String::new();
    for ch in text.trim().chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
        } else if ch == ' ' || ch == '-' || ch == '_' {
            out.push(if ch == ' ' { '-' } else { ch });
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            ) {
                out.push(((hi << 4) | lo) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Resolves an intra-document `#fragment` against explicit HTML/attribute anchors and GFM slugs.
pub fn resolve_md_anchor(anchors: &[MdAnchor], target: &str) -> Option<u32> {
    let raw = target.trim().trim_start_matches('#').trim();
    if raw.is_empty() {
        return None;
    }
    if let Some(a) = anchors.iter().find(|a| a.id == raw) {
        return Some(a.block_index);
    }
    let raw_lower = raw.to_lowercase();
    if let Some(a) = anchors.iter().find(|a| a.id.to_lowercase() == raw_lower) {
        return Some(a.block_index);
    }
    let decoded = percent_decode(raw);
    if decoded != raw {
        if let Some(a) = anchors.iter().find(|a| a.id == decoded) {
            return Some(a.block_index);
        }
        let dec_lower = decoded.to_lowercase();
        if let Some(a) = anchors.iter().find(|a| a.id.to_lowercase() == dec_lower) {
            return Some(a.block_index);
        }
    }
    let slug = slugify_heading(&decoded);
    if !slug.is_empty() {
        if let Some(a) = anchors.iter().find(|a| a.id.to_lowercase() == slug) {
            return Some(a.block_index);
        }
    }
    None
}

fn extract_html_anchor_ids(html: &str) -> Vec<String> {
    let mut out = Vec::new();
    let bytes = html.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        if html[i..].starts_with("<!--") {
            if let Some(end) = html[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        let mut j = i + 1;
        if j >= bytes.len() || matches!(bytes[j], b'/' | b'!' | b'?') {
            while j < bytes.len() && bytes[j] != b'>' {
                j += 1;
            }
            i = j.saturating_add(1);
            continue;
        }
        let mut quote: Option<u8> = None;
        while j < bytes.len() {
            let b = bytes[j];
            if let Some(q) = quote {
                if b == q {
                    quote = None;
                }
            } else if b == b'"' || b == b'\'' {
                quote = Some(b);
            } else if b == b'>' {
                break;
            }
            j += 1;
        }
        let tag_body = &html[(i + 1)..j.min(bytes.len())];
        i = j.saturating_add(1);

        let tb = tag_body.as_bytes();
        let mut k = 0;
        while k < tb.len() && !tb[k].is_ascii_whitespace() && tb[k] != b'/' {
            k += 1;
        }
        while k < tb.len() {
            let had_ws = tb[k].is_ascii_whitespace();
            while k < tb.len() && (tb[k].is_ascii_whitespace() || tb[k] == b'/') {
                k += 1;
            }
            if k >= tb.len() {
                break;
            }
            let name_start = k;
            while k < tb.len()
                && !tb[k].is_ascii_whitespace()
                && tb[k] != b'='
                && tb[k] != b'/'
            {
                k += 1;
            }
            let attr_name = &tag_body[name_start..k];
            let mut m = k;
            while m < tb.len() && tb[m].is_ascii_whitespace() {
                m += 1;
            }
            if m < tb.len() && tb[m] == b'=' {
                m += 1;
                while m < tb.len() && tb[m].is_ascii_whitespace() {
                    m += 1;
                }
                let val = if m < tb.len() && (tb[m] == b'"' || tb[m] == b'\'') {
                    let q = tb[m];
                    m += 1;
                    let val_start = m;
                    while m < tb.len() && tb[m] != q {
                        m += 1;
                    }
                    let slice = &tag_body[val_start..m];
                    if m < tb.len() && tb[m] == q {
                        m += 1;
                    }
                    slice
                } else {
                    let val_start = m;
                    while m < tb.len() && !tb[m].is_ascii_whitespace() && tb[m] != b'/' {
                        m += 1;
                    }
                    &tag_body[val_start..m]
                };
                if had_ws
                    && (attr_name.eq_ignore_ascii_case("id")
                        || attr_name.eq_ignore_ascii_case("name"))
                {
                    push_unique(&mut out, val.trim());
                }
                k = m;
            } else {
                k = m;
            }
        }
    }
    out
}

fn bind_pending_anchors(
    anchors: &mut Vec<MdAnchor>,
    pending: &mut Vec<String>,
    block_idx: u32,
) {
    for id in pending.drain(..) {
        if !id.is_empty() && !anchors.iter().any(|a| a.id == id) {
            anchors.push(MdAnchor {
                id,
                block_index: block_idx,
            });
        }
    }
}

fn push_block(
    blocks: &mut Vec<MdBlock>,
    block: MdBlock,
    anchors: &mut Vec<MdAnchor>,
    pending_anchors: &mut Vec<String>,
    heading_slug_counts: &mut HashMap<String, usize>,
) {
    let block_idx = blocks.len() as u32;
    bind_pending_anchors(anchors, pending_anchors, block_idx);
    if let MdBlock::Heading { ref spans, .. } = block {
        let plain: String = spans.iter().map(|s| s.text.as_str()).collect();
        let base_slug = slugify_heading(&plain);
        if !base_slug.is_empty() {
            let count = heading_slug_counts.entry(base_slug.clone()).or_insert(0);
            let slug = if *count == 0 {
                base_slug
            } else {
                format!("{base_slug}-{}", *count)
            };
            *count += 1;
            if !anchors.iter().any(|a| a.id == slug) {
                anchors.push(MdAnchor {
                    id: slug,
                    block_index: block_idx,
                });
            }
        }
    }
    blocks.push(block);
}

fn heading_level_u8(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

fn map_table_alignment(a: Alignment) -> MdTableAlign {
    match a {
        Alignment::None => MdTableAlign::None,
        Alignment::Left => MdTableAlign::Left,
        Alignment::Center => MdTableAlign::Center,
        Alignment::Right => MdTableAlign::Right,
    }
}

/// Parses CommonMark/GFM Markdown into flat `MdBlock` / `MdSpan` nodes with strict
/// Subverse privacy rules (no remote image fetches; external URLs stay copy-only).
pub fn parse_markdown_raw(md: &str) -> ParsedMarkdown {
    const MAX_CACHEABLE_MD_BYTES: usize = 262_144;
    const MAX_MD_CACHE_ENTRIES: usize = 256;
    static MD_PARSE_CACHE: std::sync::OnceLock<std::sync::Mutex<HashMap<String, ParsedMarkdown>>> =
        std::sync::OnceLock::new();

    if md.len() <= MAX_CACHEABLE_MD_BYTES {
        let cache = MD_PARSE_CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
        if let Ok(guard) = cache.lock() {
            if let Some(hit) = guard.get(md) {
                return hit.clone();
            }
        }
        let parsed = parse_markdown_uncached(md);
        if let Ok(mut guard) = cache.lock() {
            if guard.len() >= MAX_MD_CACHE_ENTRIES {
                guard.clear();
            }
            guard.insert(md.to_string(), parsed.clone());
        }
        return parsed;
    }

    parse_markdown_uncached(md)
}

fn parse_markdown_uncached(md: &str) -> ParsedMarkdown {
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_HEADING_ATTRIBUTES;
    let parser = Parser::new_ext(md, opts);

    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut anchors: Vec<MdAnchor> = Vec::new();
    let mut pending_anchors: Vec<String> = Vec::new();
    let mut heading_slug_counts: HashMap<String, usize> = HashMap::new();
    let mut media_refs: Vec<String> = Vec::new();
    let mut citation_refs: Vec<String> = Vec::new();

    #[derive(Clone, Copy)]
    enum ContainerKind {
        Paragraph,
        Heading(u8),
        ListItem,
        Quote,
        CodeBlock,
        TableCell,
    }

    let mut bold = false;
    let mut italic = false;
    let mut strike = false;
    let mut active_link: Option<MdLink> = None;
    let mut in_image_dest: Option<String> = None;
    let mut image_alt_buf = String::new();

    let mut current_container: Option<ContainerKind> = None;
    let mut in_quote = false;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut current_bullet = "•".to_string();
    let mut code_lang: Option<String> = None;
    let mut code_buf = String::new();
    let mut span_buf: Vec<MdSpan> = Vec::new();
    let mut quote_spans: Vec<MdSpan> = Vec::new();

    // Active GFM table accumulation state.
    let mut in_table = false;
    let mut in_table_head = false;
    let mut table_alignments: Vec<MdTableAlign> = Vec::new();
    let mut table_headers: Vec<MdTableCell> = Vec::new();
    let mut table_rows: Vec<MdTableRow> = Vec::new();
    let mut current_table_row: Vec<MdTableCell> = Vec::new();

    let flush_spans = |blocks: &mut Vec<MdBlock>,
                       kind: Option<ContainerKind>,
                       spans: &mut Vec<MdSpan>,
                       bullet: &str,
                       quote_spans: &mut Vec<MdSpan>,
                       anchors: &mut Vec<MdAnchor>,
                       pending_anchors: &mut Vec<String>,
                       heading_slug_counts: &mut HashMap<String, usize>| {
        let taken = std::mem::take(spans);
        if taken.is_empty() {
            return;
        }
        match kind {
            Some(ContainerKind::Heading(level)) => {
                push_block(
                    blocks,
                    MdBlock::Heading { level, spans: taken },
                    anchors,
                    pending_anchors,
                    heading_slug_counts,
                );
            }
            Some(ContainerKind::ListItem) => {
                push_block(
                    blocks,
                    MdBlock::ListItem {
                        bullet: bullet.to_string(),
                        spans: taken,
                    },
                    anchors,
                    pending_anchors,
                    heading_slug_counts,
                );
            }
            Some(ContainerKind::Quote) => {
                if !quote_spans.is_empty() {
                    quote_spans.push(MdSpan {
                        text: "\n".to_string(),
                        bold: false,
                        italic: false,
                        monospace: false,
                        strikethrough: false,
                        link: None,
                    });
                }
                quote_spans.extend(taken);
            }
            Some(ContainerKind::Paragraph) | None => {
                push_block(
                    blocks,
                    MdBlock::Paragraph { spans: taken },
                    anchors,
                    pending_anchors,
                    heading_slug_counts,
                );
            }
            Some(ContainerKind::CodeBlock) | Some(ContainerKind::TableCell) => {}
        }
    };

    for ev in parser {
        if in_image_dest.is_some() {
            match ev {
                Event::Text(t) | Event::Code(t) => {
                    image_alt_buf.push_str(&t);
                    continue;
                }
                Event::End(TagEnd::Image) => {
                    let alt = std::mem::take(&mut image_alt_buf).trim().to_string();
                    let dest = in_image_dest.take().unwrap_or_default();
                    if in_table {
                        if let Some(ref_id) = parse_subverse_target(&dest) {
                            push_unique(&mut media_refs, &ref_id);
                            let label = if alt.is_empty() {
                                format!("[media: {ref_id}]")
                            } else {
                                format!("[media: {alt}]")
                            };
                            span_buf.push(MdSpan {
                                text: label,
                                bold,
                                italic: true,
                                monospace: false,
                                strikethrough: strike,
                                link: Some(MdLink::SubverseCitation {
                                    target_id: ref_id,
                                    stream_id: None,
                                    item_handle: None,
                                }),
                            });
                        } else {
                            let label = if alt.is_empty() {
                                "🛡️ [blocked image]".to_string()
                            } else {
                                format!("🛡️ [{alt}]")
                            };
                            span_buf.push(MdSpan {
                                text: label,
                                bold,
                                italic: true,
                                monospace: false,
                                strikethrough: strike,
                                link: Some(MdLink::ExternalCopyOnly { url: dest }),
                            });
                        }
                        continue;
                    }
                    if let Some(ref_id) = parse_subverse_target(&dest) {
                        push_unique(&mut media_refs, &ref_id);
                        flush_spans(
                            &mut blocks,
                            current_container,
                            &mut span_buf,
                            &current_bullet,
                            &mut quote_spans,
                            &mut anchors,
                            &mut pending_anchors,
                            &mut heading_slug_counts,
                        );
                        push_block(
                            &mut blocks,
                            MdBlock::EmbeddedMedia {
                                ref_id,
                                caption: alt,
                                media_node: None,
                            },
                            &mut anchors,
                            &mut pending_anchors,
                            &mut heading_slug_counts,
                        );
                    } else {
                        flush_spans(
                            &mut blocks,
                            current_container,
                            &mut span_buf,
                            &current_bullet,
                            &mut quote_spans,
                            &mut anchors,
                            &mut pending_anchors,
                            &mut heading_slug_counts,
                        );
                        push_block(
                            &mut blocks,
                            MdBlock::ExternalImageBlocked { alt, url: dest },
                            &mut anchors,
                            &mut pending_anchors,
                            &mut heading_slug_counts,
                        );
                    }
                    continue;
                }
                _ => continue,
            }
        }

        match ev {
            Event::Start(Tag::Paragraph) => {
                if in_quote {
                    current_container = Some(ContainerKind::Quote);
                } else if !matches!(current_container, Some(ContainerKind::ListItem)) {
                    current_container = Some(ContainerKind::Paragraph);
                }
            }
            Event::End(TagEnd::Paragraph) => {
                if matches!(
                    current_container,
                    Some(ContainerKind::Paragraph | ContainerKind::Quote)
                ) {
                    flush_spans(
                        &mut blocks,
                        current_container,
                        &mut span_buf,
                        &current_bullet,
                        &mut quote_spans,
                        &mut anchors,
                        &mut pending_anchors,
                        &mut heading_slug_counts,
                    );
                    if !in_quote {
                        current_container = None;
                    }
                }
            }
            Event::Start(Tag::Heading { level, id, .. }) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                if let Some(hid) = id {
                    push_unique(&mut pending_anchors, hid.trim());
                }
                current_container = Some(ContainerKind::Heading(heading_level_u8(level)));
            }
            Event::End(TagEnd::Heading(_)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                current_container = None;
            }
            Event::Start(Tag::BlockQuote(_)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                in_quote = true;
                current_container = Some(ContainerKind::Quote);
            }
            Event::End(TagEnd::BlockQuote) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                let lines = std::mem::take(&mut quote_spans);
                if !lines.is_empty() {
                    push_block(
                        &mut blocks,
                        MdBlock::Quote { lines },
                        &mut anchors,
                        &mut pending_anchors,
                        &mut heading_slug_counts,
                    );
                }
                in_quote = false;
                current_container = None;
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                code_lang = match kind {
                    CodeBlockKind::Fenced(lang) if !lang.trim().is_empty() => {
                        Some(lang.trim().to_string())
                    }
                    _ => None,
                };
                code_buf.clear();
                current_container = Some(ContainerKind::CodeBlock);
            }
            Event::End(TagEnd::CodeBlock) => {
                let code = std::mem::take(&mut code_buf).trim_end_matches('\n').to_string();
                push_block(
                    &mut blocks,
                    MdBlock::CodeBlock {
                        lang: code_lang.take(),
                        code,
                    },
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                current_container = None;
            }
            Event::Start(Tag::List(start)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                list_stack.push(start);
            }
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
            }
            Event::Start(Tag::Item) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                let indent = "  ".repeat(list_stack.len().saturating_sub(1));
                current_bullet = match list_stack.last_mut() {
                    Some(Some(num)) => {
                        let b = format!("{indent}{num}.");
                        *num += 1;
                        b
                    }
                    _ => format!("{indent}•"),
                };
                current_container = Some(ContainerKind::ListItem);
            }
            Event::End(TagEnd::Item) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                current_container = None;
            }
            Event::Start(Tag::Table(aligns)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                in_table = true;
                in_table_head = false;
                table_alignments = aligns.into_iter().map(map_table_alignment).collect();
                table_headers.clear();
                table_rows.clear();
                current_table_row.clear();
                current_container = None;
            }
            Event::End(TagEnd::Table) => {
                if !current_table_row.is_empty() {
                    table_rows.push(MdTableRow {
                        cells: std::mem::take(&mut current_table_row),
                    });
                }
                let alignments = std::mem::take(&mut table_alignments);
                let headers = std::mem::take(&mut table_headers);
                let rows = std::mem::take(&mut table_rows);
                if !headers.is_empty() || !rows.is_empty() {
                    push_block(
                        &mut blocks,
                        MdBlock::Table {
                            alignments,
                            headers,
                            rows,
                        },
                        &mut anchors,
                        &mut pending_anchors,
                        &mut heading_slug_counts,
                    );
                }
                in_table = false;
                in_table_head = false;
                current_container = None;
            }
            Event::Start(Tag::TableHead) => {
                in_table_head = true;
                table_headers.clear();
            }
            Event::End(TagEnd::TableHead) => {
                in_table_head = false;
            }
            Event::Start(Tag::TableRow) => {
                current_table_row.clear();
            }
            Event::End(TagEnd::TableRow) => {
                table_rows.push(MdTableRow {
                    cells: std::mem::take(&mut current_table_row),
                });
            }
            Event::Start(Tag::TableCell) => {
                span_buf.clear();
                current_container = Some(ContainerKind::TableCell);
            }
            Event::End(TagEnd::TableCell) => {
                let cell = MdTableCell {
                    spans: std::mem::take(&mut span_buf),
                };
                if in_table_head {
                    table_headers.push(cell);
                } else {
                    current_table_row.push(cell);
                }
                current_container = None;
            }
            Event::Start(Tag::Strong) => bold = true,
            Event::End(TagEnd::Strong) => bold = false,
            Event::Start(Tag::Emphasis) => italic = true,
            Event::End(TagEnd::Emphasis) => italic = false,
            Event::Start(Tag::Strikethrough) => strike = true,
            Event::End(TagEnd::Strikethrough) => strike = false,
            Event::Start(Tag::Link { dest_url, .. }) => {
                let dest = dest_url.to_string();
                active_link = Some(if let Some(target_id) = parse_subverse_target(&dest) {
                    push_unique(&mut citation_refs, &target_id);
                    MdLink::SubverseCitation {
                        target_id,
                        stream_id: None,
                        item_handle: None,
                    }
                } else if let Some(anchor) = parse_internal_anchor(&dest) {
                    MdLink::InternalAnchor { anchor }
                } else {
                    MdLink::ExternalCopyOnly { url: dest }
                });
            }
            Event::End(TagEnd::Link) => {
                active_link = None;
            }
            Event::Start(Tag::Image { dest_url, .. }) => {
                in_image_dest = Some(dest_url.to_string());
                image_alt_buf.clear();
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                for id in extract_html_anchor_ids(&html) {
                    push_unique(&mut pending_anchors, &id);
                }
            }
            Event::Text(t) => {
                if matches!(current_container, Some(ContainerKind::CodeBlock)) {
                    code_buf.push_str(&t);
                } else {
                    span_buf.push(MdSpan {
                        text: t.to_string(),
                        bold,
                        italic,
                        monospace: false,
                        strikethrough: strike,
                        link: active_link.clone(),
                    });
                }
            }
            Event::Code(t) => {
                span_buf.push(MdSpan {
                    text: t.to_string(),
                    bold,
                    italic,
                    monospace: true,
                    strikethrough: strike,
                    link: active_link.clone(),
                });
            }
            Event::SoftBreak => {
                if matches!(current_container, Some(ContainerKind::CodeBlock)) {
                    code_buf.push('\n');
                } else {
                    span_buf.push(MdSpan {
                        text: " ".to_string(),
                        bold: false,
                        italic: false,
                        monospace: false,
                        strikethrough: false,
                        link: active_link.clone(),
                    });
                }
            }
            Event::HardBreak => {
                if matches!(current_container, Some(ContainerKind::CodeBlock)) {
                    code_buf.push('\n');
                } else {
                    span_buf.push(MdSpan {
                        text: "\n".to_string(),
                        bold: false,
                        italic: false,
                        monospace: false,
                        strikethrough: false,
                        link: active_link.clone(),
                    });
                }
            }
            Event::TaskListMarker(checked) => {
                span_buf.push(MdSpan {
                    text: if checked { "☑ ".to_string() } else { "☐ ".to_string() },
                    bold: false,
                    italic: false,
                    monospace: false,
                    strikethrough: false,
                    link: None,
                });
            }
            Event::Rule => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
                push_block(
                    &mut blocks,
                    MdBlock::Rule,
                    &mut anchors,
                    &mut pending_anchors,
                    &mut heading_slug_counts,
                );
            }
            _ => {}
        }
    }

    flush_spans(
        &mut blocks,
        current_container,
        &mut span_buf,
        &current_bullet,
        &mut quote_spans,
        &mut anchors,
        &mut pending_anchors,
        &mut heading_slug_counts,
    );
    if !quote_spans.is_empty() {
        push_block(
            &mut blocks,
            MdBlock::Quote { lines: quote_spans },
            &mut anchors,
            &mut pending_anchors,
            &mut heading_slug_counts,
        );
    }
    if !pending_anchors.is_empty() && !blocks.is_empty() {
        bind_pending_anchors(
            &mut anchors,
            &mut pending_anchors,
            (blocks.len() - 1) as u32,
        );
    }

    ParsedMarkdown {
        blocks,
        anchors,
        media_refs,
        citation_refs,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_anchors_html_ids_heading_attrs_and_gfm_slugs_resolve() {
        let md = r#"# Table of Contents

1. [Intro](#org74a729c)
2. [Second problem](#the-problem-1)
3. [Custom](#custom-id)
4. [Percent](#the%20solution)
5. [Cite](subverse:doc_abc)
6. [Web](https://example.org)

<a id="org74a729c"></a>

# The web is broken and we can do better!

<a name='sec-one'></a>

### The problem

First details.

### The problem

Second details.

### Custom Heading {#custom-id}

### The solution
"#;

        let parsed = parse_markdown_raw(md);

        let links: Vec<&MdLink> = parsed
            .blocks
            .iter()
            .filter_map(|b| match b {
                MdBlock::ListItem { spans, .. }
                | MdBlock::Paragraph { spans }
                | MdBlock::Heading { spans, .. } => Some(spans),
                _ => None,
            })
            .flat_map(|s| s.iter())
            .filter_map(|s| s.link.as_ref())
            .collect();

        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::InternalAnchor { anchor } if anchor == "org74a729c")));
        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::InternalAnchor { anchor } if anchor == "the-problem-1")));
        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::InternalAnchor { anchor } if anchor == "custom-id")));
        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::InternalAnchor { anchor } if anchor == "the%20solution")));
        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::SubverseCitation { target_id, .. } if target_id == "doc_abc")));
        assert!(links
            .iter()
            .any(|l| matches!(l, MdLink::ExternalCopyOnly { url } if url == "https://example.org")));
        assert!(
            !links.iter().any(|l| matches!(l, MdLink::ExternalCopyOnly { url } if url.starts_with('#'))),
            "hash fragment links must never become ExternalCopyOnly"
        );

        let idx_org = resolve_md_anchor(&parsed.anchors, "#org74a729c").expect("org74a729c");
        assert!(matches!(
            &parsed.blocks[idx_org as usize],
            MdBlock::Heading { level: 1, spans } if spans.iter().map(|s| s.text.as_str()).collect::<String>().contains("The web is broken")
        ));

        let idx_sec1 = resolve_md_anchor(&parsed.anchors, "sec-one").expect("sec-one");
        let idx_p0 = resolve_md_anchor(&parsed.anchors, "the-problem").expect("the-problem");
        let idx_p1 = resolve_md_anchor(&parsed.anchors, "the-problem-1").expect("the-problem-1");
        assert_eq!(idx_sec1, idx_p0);
        assert!(idx_p1 > idx_p0);
        assert!(matches!(
            &parsed.blocks[idx_p1 as usize],
            MdBlock::Heading { level: 3, .. }
        ));

        let idx_custom = resolve_md_anchor(&parsed.anchors, "#custom-id").expect("custom-id");
        assert!(matches!(
            &parsed.blocks[idx_custom as usize],
            MdBlock::Heading { level: 3, .. }
        ));

        let idx_pct = resolve_md_anchor(&parsed.anchors, "#the%20solution").expect("percent-decoded slug");
        assert!(idx_pct > idx_custom);

        assert_eq!(resolve_md_anchor(&parsed.anchors, "#nonexistent"), None);
    }

    #[test]
    fn html_anchor_extractor_skips_comments_and_closing_tags() {
        let html = r#"<!-- <a id="ignored-comment"></a> --></a><a id="ok_1" name='ok_2'></a><span id=unquoted_3>"#;
        assert_eq!(
            extract_html_anchor_ids(html),
            vec!["ok_1".to_string(), "ok_2".to_string(), "unquoted_3".to_string()]
        );
    }

    #[test]
    fn gfm_tables_parse_alignments_inline_spans_citations_and_anchors() {
        let md = r#"### Summary

<a id="cal-table"></a>

| Calendar | Events | Link | Notes |
| :--- | ---: | :---: | --- |
| **Work** | `12` | [Spec](subverse:doc_42) | *sync* & ~~old~~ |
| Personal | 3 | [Web](https://example.org) | ![ext](https://evil.example/x.png) |
"#;

        let parsed = parse_markdown_raw(md);
        assert_eq!(parsed.citation_refs, vec!["doc_42".to_string()]);

        let table_idx = resolve_md_anchor(&parsed.anchors, "#cal-table").expect("cal-table anchor");
        match &parsed.blocks[table_idx as usize] {
            MdBlock::Table {
                alignments,
                headers,
                rows,
            } => {
                assert_eq!(
                    alignments,
                    &vec![
                        MdTableAlign::Left,
                        MdTableAlign::Right,
                        MdTableAlign::Center,
                        MdTableAlign::None,
                    ]
                );
                assert_eq!(headers.len(), 4);
                assert_eq!(headers[0].spans[0].text, "Calendar");
                assert_eq!(headers[1].spans[0].text, "Events");
                assert_eq!(rows.len(), 2);

                // Row 0: bold, monospace, subverse citation, italic + strikethrough
                assert!(rows[0].cells[0].spans[0].bold);
                assert_eq!(rows[0].cells[0].spans[0].text, "Work");
                assert!(rows[0].cells[1].spans[0].monospace);
                assert_eq!(rows[0].cells[1].spans[0].text, "12");
                assert!(matches!(
                    &rows[0].cells[2].spans[0].link,
                    Some(MdLink::SubverseCitation { target_id, .. }) if target_id == "doc_42"
                ));
                assert!(rows[0].cells[3].spans.iter().any(|s| s.italic && s.text == "sync"));
                assert!(rows[0].cells[3].spans.iter().any(|s| s.strikethrough && s.text == "old"));

                // Row 1: external link copy-only + blocked external image stays inline in cell
                assert!(matches!(
                    &rows[1].cells[2].spans[0].link,
                    Some(MdLink::ExternalCopyOnly { url }) if url == "https://example.org"
                ));
                assert!(matches!(
                    &rows[1].cells[3].spans[0].link,
                    Some(MdLink::ExternalCopyOnly { url }) if url == "https://evil.example/x.png"
                ));
            }
            other => panic!("expected MdBlock::Table at anchor, got {other:?}"),
        }

        let excerpt = summarize_markdown_excerpt(md, 120);
        assert!(excerpt.contains("Calendar"));
        assert!(excerpt.contains("Work"));
        assert!(!excerpt.contains("| :--- |"), "table separator should not appear in excerpt: {excerpt}");
    }
}
