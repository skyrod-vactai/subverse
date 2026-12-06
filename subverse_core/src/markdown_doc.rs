use crate::ui_model::{MdBlock, MdLink, MdSpan};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Parsed Markdown blocks paired with referenced Subverse media and citation target IDs.
pub struct ParsedMarkdown {
    pub blocks: Vec<MdBlock>,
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
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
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

/// Parses CommonMark/GFM Markdown into flat `MdBlock` / `MdSpan` nodes with strict
/// Subverse privacy rules (no remote image fetches; external URLs stay copy-only).
pub fn parse_markdown_raw(md: &str) -> ParsedMarkdown {
    let opts = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let parser = Parser::new_ext(md, opts);

    let mut blocks: Vec<MdBlock> = Vec::new();
    let mut media_refs: Vec<String> = Vec::new();
    let mut citation_refs: Vec<String> = Vec::new();

    #[derive(Clone, Copy)]
    enum ContainerKind {
        Paragraph,
        Heading(u8),
        ListItem,
        Quote,
        CodeBlock,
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

    let flush_spans = |blocks: &mut Vec<MdBlock>,
                       kind: Option<ContainerKind>,
                       spans: &mut Vec<MdSpan>,
                       bullet: &str,
                       quote_spans: &mut Vec<MdSpan>| {
        let taken = std::mem::take(spans);
        if taken.is_empty() {
            return;
        }
        match kind {
            Some(ContainerKind::Heading(level)) => {
                blocks.push(MdBlock::Heading { level, spans: taken });
            }
            Some(ContainerKind::ListItem) => {
                blocks.push(MdBlock::ListItem {
                    bullet: bullet.to_string(),
                    spans: taken,
                });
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
                blocks.push(MdBlock::Paragraph { spans: taken });
            }
            Some(ContainerKind::CodeBlock) => {}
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
                    if let Some(ref_id) = parse_subverse_target(&dest) {
                        push_unique(&mut media_refs, &ref_id);
                        flush_spans(
                            &mut blocks,
                            current_container,
                            &mut span_buf,
                            &current_bullet,
                            &mut quote_spans,
                        );
                        blocks.push(MdBlock::EmbeddedMedia {
                            ref_id,
                            caption: alt,
                            media_node: None,
                        });
                    } else {
                        flush_spans(
                            &mut blocks,
                            current_container,
                            &mut span_buf,
                            &current_bullet,
                            &mut quote_spans,
                        );
                        blocks.push(MdBlock::ExternalImageBlocked { alt, url: dest });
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
                    );
                    if !in_quote {
                        current_container = None;
                    }
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
                );
                current_container = Some(ContainerKind::Heading(heading_level_u8(level)));
            }
            Event::End(TagEnd::Heading(_)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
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
                );
                let lines = std::mem::take(&mut quote_spans);
                if !lines.is_empty() {
                    blocks.push(MdBlock::Quote { lines });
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
                blocks.push(MdBlock::CodeBlock {
                    lang: code_lang.take(),
                    code,
                });
                current_container = None;
            }
            Event::Start(Tag::List(start)) => {
                flush_spans(
                    &mut blocks,
                    current_container,
                    &mut span_buf,
                    &current_bullet,
                    &mut quote_spans,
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
                );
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
                );
                blocks.push(MdBlock::Rule);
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
    );
    if !quote_spans.is_empty() {
        blocks.push(MdBlock::Quote { lines: quote_spans });
    }

    ParsedMarkdown {
        blocks,
        media_refs,
        citation_refs,
    }
}
