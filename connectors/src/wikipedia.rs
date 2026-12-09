use crate::{
    axiom_record_err, extract_assoc_entries, item_as_str, item_as_usize, key_item_from_str,
    make_bounded_handoff, normalize_tokens, wrap_shard_record,
};
use bzip2::read::{BzDecoder, MultiBzDecoder};
use flate2::read::MultiGzDecoder;
use kcats::axiom::Builtin;
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::List;
use kcats::types::{Item, StepResult};
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use serde::Serialize;
use serde_json::{Map as JsonMap, Value as JsonValue};
use sha2::{Digest, Sha256};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_TITLE_SHARDS: usize = 256;
pub const DEFAULT_EXACT_BUCKETS: usize = 65_536;
pub const DEFAULT_PACK_MAX_BYTES: u64 = 256 * 1024 * 1024;
pub const DEFAULT_MAX_PREFIX_RESULTS: usize = 250;
pub const MAX_ARTICLE_MARKDOWN_BYTES: usize = 80_000;
const SPILL_MAGIC: u8 = 0x57;
const SPILL_KIND_ARTICLE: u8 = 1;
const SPILL_KIND_REDIRECT: u8 = 2;

#[derive(Clone, Debug)]
pub struct WikipediaConfig {
    pub dump_path: PathBuf,
    pub index_path: Option<PathBuf>,
    pub work_dir: Option<PathBuf>,
    pub limit: Option<usize>,
    pub title_shards: usize,
    pub exact_buckets: usize,
    pub pack_max_bytes: u64,
    pub max_prefix_results: usize,
    pub threads: usize,
}

impl Default for WikipediaConfig {
    fn default() -> Self {
        let default_threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(1, 48);
        Self {
            dump_path: PathBuf::new(),
            index_path: None,
            work_dir: None,
            limit: None,
            title_shards: DEFAULT_TITLE_SHARDS,
            exact_buckets: DEFAULT_EXACT_BUCKETS,
            pack_max_bytes: DEFAULT_PACK_MAX_BYTES,
            max_prefix_results: DEFAULT_MAX_PREFIX_RESULTS,
            threads: default_threads,
        }
    }
}

fn auto_detect_multistream_index(dump_path: &Path) -> Option<PathBuf> {
    let fname = dump_path.file_name()?.to_str()?;
    let parent = dump_path.parent()?;
    if let Some(prefix) = fname.strip_suffix("-pages-articles-multistream.xml.bz2") {
        for cand in [
            format!("{prefix}-pages-articles-multistream-index.txt.bz2"),
            format!("{prefix}-pages-articles-multistream-index.txt"),
        ] {
            let p = parent.join(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    } else if let Some(prefix) = fname.strip_suffix("-pages-articles-multistream.xml") {
        for cand in [
            format!("{prefix}-pages-articles-multistream-index.txt.bz2"),
            format!("{prefix}-pages-articles-multistream-index.txt"),
        ] {
            let p = parent.join(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn parse_wikipedia_config(item: &Item) -> Result<WikipediaConfig, String> {
    if let Some(path_str) = item_as_str(item) {
        let clean = path_str.trim();
        if clean.is_empty() {
            return Err("wikipedia-prepare expects a non-empty dump path".to_string());
        }
        let dump_path = PathBuf::from(clean);
        let index_path = auto_detect_multistream_index(&dump_path);
        return Ok(WikipediaConfig {
            dump_path,
            index_path,
            ..Default::default()
        });
    }

    let entries = extract_assoc_entries(item).ok_or_else(|| {
        "wikipedia-prepare expects a dump path string or options association".to_string()
    })?;
    let path_str = entries
        .get("path")
        .or_else(|| entries.get("dump_path"))
        .or_else(|| entries.get("dump-path"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "wikipedia-prepare options require [path \"...\"]".to_string())?;

    let mut cfg = WikipediaConfig {
        dump_path: PathBuf::from(&path_str),
        ..Default::default()
    };

    if let Some(ip) = entries
        .get("index_path")
        .or_else(|| entries.get("index-path"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.index_path = Some(PathBuf::from(ip));
    } else {
        cfg.index_path = auto_detect_multistream_index(&cfg.dump_path);
    }

    if let Some(wd) = entries
        .get("work_dir")
        .or_else(|| entries.get("work-dir"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        cfg.work_dir = Some(PathBuf::from(wd));
    }

    if let Some(lim) = entries.get("limit").and_then(item_as_usize) {
        if lim > 0 {
            cfg.limit = Some(lim);
        }
    }
    if let Some(ts) = entries
        .get("title_shards")
        .or_else(|| entries.get("title-shards"))
        .and_then(item_as_usize)
    {
        cfg.title_shards = ts.max(1);
    }
    if let Some(eb) = entries
        .get("exact_buckets")
        .or_else(|| entries.get("exact-buckets"))
        .and_then(item_as_usize)
    {
        cfg.exact_buckets = eb.max(1);
    }
    if let Some(pm) = entries
        .get("pack_max_bytes")
        .or_else(|| entries.get("pack-max-bytes"))
        .and_then(item_as_usize)
    {
        cfg.pack_max_bytes = (pm as u64).max(16 * 1024);
    }
    if let Some(mp) = entries
        .get("max_prefix_results")
        .or_else(|| entries.get("max-prefix-results"))
        .and_then(item_as_usize)
    {
        cfg.max_prefix_results = mp.max(1);
    }
    if let Some(th) = entries.get("threads").and_then(item_as_usize) {
        cfg.threads = th.clamp(1, 64);
    }
    Ok(cfg)
}

/// Decodes `%XX` hex escape sequences into raw UTF-8 (lossily if malformed),
/// matching `kcats` `pct-decode` byte-for-byte.
pub fn percent_decode_lossy(s: &str) -> String {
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

fn strip_ascii_ci_prefix<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    s.get(..prefix.len())
        .filter(|head| head.eq_ignore_ascii_case(prefix))
        .map(|_| &s[prefix.len()..])
}

/// Normalizes a Wikipedia article title or `subverse:wiki:...` URI into canonical
/// lookup form, lowercasing ASCII `A..=Z` only so SHA-256 routing matches pure `kcats`.
pub fn normalize_wiki_title(raw: &str) -> String {
    let mut s = raw.trim();
    if let Some(rest) = strip_ascii_ci_prefix(s, "subverse:") {
        s = rest.trim_start();
    }
    if let Some(rest) = strip_ascii_ci_prefix(s, "wiki:") {
        s = rest;
    }
    if let Some(hash_idx) = s.find('#') {
        s = &s[..hash_idx];
    }
    let decoded = percent_decode_lossy(s);
    let mut collapsed = String::with_capacity(decoded.len());
    let mut prev_space = true;
    for ch in decoded.chars() {
        if matches!(ch, '_' | ' ' | '\t' | '\n' | '\r') {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            let c = if ch.is_ascii_uppercase() {
                ch.to_ascii_lowercase()
            } else {
                ch
            };
            collapsed.push(c);
            prev_space = false;
        }
    }
    if collapsed.ends_with(' ') {
        collapsed.pop();
    }
    collapsed
}

/// Mirrors `subverse_core::markdown_doc::slugify_heading` so `#anchor` fragments match reader blocks.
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

/// Percent-encodes spaces (`_`), parentheses (`%28`/`%29`), brackets, quotes, `%`, `#`, `<`, `>`
/// so `pulldown_cmark` parses `subverse:wiki:<encoded>` links reliably.
pub fn encode_wiki_link_target(target: &str) -> String {
    let trimmed = target.trim();
    let (base_raw, frag_opt) = match trimmed.find('#') {
        Some(idx) => (&trimmed[..idx], Some(&trimmed[idx + 1..])),
        None => (trimmed, None),
    };
    let clean_base = base_raw.trim().trim_start_matches(':').trim();
    let mut norm_base = String::with_capacity(clean_base.len());
    let mut prev_us = false;
    for ch in clean_base.chars() {
        if matches!(ch, ' ' | '_' | '\t' | '\n' | '\r') {
            if !prev_us && !norm_base.is_empty() {
                norm_base.push('_');
                prev_us = true;
            }
        } else {
            norm_base.push(ch);
            prev_us = false;
        }
    }
    while norm_base.ends_with('_') {
        norm_base.pop();
    }

    let mut encoded = String::with_capacity(norm_base.len() + 8);
    let hex_digits = b"0123456789ABCDEF";
    for ch in norm_base.chars() {
        if ch.is_ascii() {
            let b = ch as u8;
            if b <= 0x20
                || matches!(
                    b,
                    b'%' | b'(' | b')' | b'[' | b']' | b'"' | b'<' | b'>' | b'#' | b'\\'
                )
            {
                encoded.push('%');
                encoded.push(hex_digits[(b >> 4) as usize] as char);
                encoded.push(hex_digits[(b & 0x0F) as usize] as char);
            } else {
                encoded.push(ch);
            }
        } else {
            encoded.push(ch);
        }
    }

    if let Some(frag_raw) = frag_opt {
        let slug = slugify_heading(frag_raw);
        if !slug.is_empty() {
            encoded.push('#');
            encoded.push_str(&slug);
        }
    }
    encoded
}

pub fn exact_bucket_for_norm(norm_title: &str, exact_buckets: usize) -> usize {
    let digest = Sha256::digest(norm_title.as_bytes());
    (((digest[0] as usize) << 8) | (digest[1] as usize)) % exact_buckets.max(1)
}

pub fn search_shard_for_prefix(pfx: &str, title_shards: usize) -> usize {
    let digest = Sha256::digest(pfx.as_bytes());
    (digest[0] as usize) % title_shards.max(1)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConvertedPage {
    Redirect {
        title: String,
        norm_title: String,
        target: String,
    },
    Article {
        title: String,
        norm_title: String,
        markdown: String,
        summary: String,
        reading_time_mins: u16,
        search_text_lower: String,
        importance: i32,
    },
}

pub fn parse_redirect_target(wikitext: &str) -> Option<String> {
    let trimmed = wikitext.trim_start();
    if trimmed.len() < 12
        || !trimmed
            .get(..9)
            .is_some_and(|head| head.eq_ignore_ascii_case("#redirect"))
    {
        return None;
    }
    let rest = &trimmed[9..];
    let start = rest.find("[[")?;
    let after = &rest[start + 2..];
    let end = after.find("]]")?;
    let raw = &after[..end];
    let before_pipe = raw.split('|').next().unwrap_or(raw);
    let clean = before_pipe.trim().trim_start_matches(':').replace('_', " ");
    if clean.is_empty() {
        None
    } else {
        Some(clean)
    }
}

fn find_ascii_ci(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    let hb = haystack.as_bytes();
    let nb = needle.as_bytes();
    if nb.is_empty() || from + nb.len() > hb.len() {
        return None;
    }
    let first_l = nb[0].to_ascii_lowercase();
    let first_u = nb[0].to_ascii_uppercase();
    let mut i = from;
    while i + nb.len() <= hb.len() {
        let b = hb[i];
        if (b == first_l || b == first_u)
            && haystack
                .get(i..i + nb.len())
                .is_some_and(|win| win.eq_ignore_ascii_case(needle))
        {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn find_tag_close_gt(s: &str, start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
        } else if b == b'"' || b == b'\'' {
            quote = Some(b);
        } else if b == b'>' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn decode_html_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(rel) = s[i..].find('&') {
        let amp = i + rel;
        out.push_str(&s[i..amp]);
        let tail = &s[amp + 1..];
        let mut max_len = tail.len().min(12);
        while max_len > 0 && !tail.is_char_boundary(max_len) {
            max_len -= 1;
        }
        if let Some(semi) = tail[..max_len].find(';') {
            let ent = &tail[..semi];
            let decoded_char: Option<&str> = match ent {
                "nbsp" => Some(" "),
                "ndash" => Some("–"),
                "mdash" => Some("—"),
                "amp" => Some("&"),
                "lt" => Some("<"),
                "gt" => Some(">"),
                "quot" => Some("\""),
                "apos" => Some("'"),
                "hellip" => Some("…"),
                "times" => Some("×"),
                "minus" => Some("−"),
                "plusmn" => Some("±"),
                "deg" => Some("°"),
                "middot" => Some("·"),
                "bull" => Some("•"),
                "lsquo" | "rsquo" => Some("'"),
                "ldquo" | "rdquo" => Some("\""),
                _ => None,
            };
            if let Some(rep) = decoded_char {
                out.push_str(rep);
                i = amp + 1 + semi + 1;
                continue;
            }
            if let Some(hex_body) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                if let Ok(code) = u32::from_str_radix(hex_body, 16) {
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                        i = amp + 1 + semi + 1;
                        continue;
                    }
                }
            } else if let Some(dec_body) = ent.strip_prefix('#') {
                if let Ok(code) = dec_body.parse::<u32>() {
                    if let Some(ch) = char::from_u32(code) {
                        out.push(ch);
                        i = amp + 1 + semi + 1;
                        continue;
                    }
                }
            }
        }
        out.push('&');
        i = amp + 1;
    }
    out.push_str(&s[i..]);
    out
}

fn strip_comments_and_tags(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if raw[i..].starts_with("<!--") {
            if let Some(end) = raw[i + 4..].find("-->") {
                i = i + 4 + end + 3;
            } else {
                break;
            }
            continue;
        }
        if bytes[i] != b'<' {
            let next_lt = raw[i..].find('<').map(|off| i + off).unwrap_or(bytes.len());
            out.push_str(&raw[i..next_lt]);
            i = next_lt;
            continue;
        }
        let Some(gt) = find_tag_close_gt(raw, i + 1) else {
            out.push('<');
            i += 1;
            continue;
        };
        let inside = raw[i + 1..gt].trim();
        let is_closing = inside.starts_with('/');
        let name_part = inside.trim_start_matches('/').trim_end_matches('/');
        let tag_name = name_part
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let self_closing = inside.ends_with('/');

        if is_closing {
            match tag_name.as_str() {
                "blockquote" => out.push('\n'),
                "br" => out.push(' '),
                "p" | "div" | "li" | "tr" => out.push('\n'),
                _ => {}
            }
            i = gt + 1;
            continue;
        }

        match tag_name.as_str() {
            "ref" | "gallery" | "imagemap" | "timeline" | "score" | "graph" | "mapframe"
            | "templatestyles" | "references" | "noinclude" | "includeonly" | "onlyinclude" => {
                if self_closing {
                    i = gt + 1;
                } else {
                    let close_pat = format!("</{tag_name}>");
                    if let Some(end_tag) = find_ascii_ci(raw, &close_pat, gt + 1) {
                        if let Some(close_gt) = find_tag_close_gt(raw, end_tag + 2) {
                            i = close_gt + 1;
                        } else {
                            i = end_tag + close_pat.len();
                        }
                    } else {
                        i = gt + 1;
                    }
                }
            }
            "math" | "chem" | "ce" | "code" => {
                if self_closing {
                    i = gt + 1;
                } else {
                    let close_pat = format!("</{tag_name}>");
                    if let Some(end_tag) = find_ascii_ci(raw, &close_pat, gt + 1) {
                        let body = raw[gt + 1..end_tag].trim().replace('\n', " ");
                        if !body.is_empty() && !body.contains('`') {
                            out.push('`');
                            out.push_str(&body);
                            out.push('`');
                        }
                        if let Some(close_gt) = find_tag_close_gt(raw, end_tag + 2) {
                            i = close_gt + 1;
                        } else {
                            i = end_tag + close_pat.len();
                        }
                    } else {
                        i = gt + 1;
                    }
                }
            }
            "pre" | "syntaxhighlight" | "source" => {
                if self_closing {
                    i = gt + 1;
                } else {
                    let close_pat = format!("</{tag_name}>");
                    if let Some(end_tag) = find_ascii_ci(raw, &close_pat, gt + 1) {
                        let body = raw[gt + 1..end_tag].trim_matches('\n');
                        if !body.is_empty() {
                            out.push_str("\n```\n");
                            out.push_str(body);
                            out.push_str("\n```\n");
                        }
                        if let Some(close_gt) = find_tag_close_gt(raw, end_tag + 2) {
                            i = close_gt + 1;
                        } else {
                            i = end_tag + close_pat.len();
                        }
                    } else {
                        i = gt + 1;
                    }
                }
            }
            "blockquote" => {
                if self_closing {
                    i = gt + 1;
                } else if let Some(end_tag) = find_ascii_ci(raw, "</blockquote>", gt + 1) {
                    let body = raw[gt + 1..end_tag].trim();
                    for line in body.lines() {
                        let t = line.trim();
                        if !t.is_empty() {
                            out.push_str("\n> ");
                            out.push_str(t);
                        }
                    }
                    out.push('\n');
                    if let Some(close_gt) = find_tag_close_gt(raw, end_tag + 2) {
                        i = close_gt + 1;
                    } else {
                        i = end_tag + "</blockquote>".len();
                    }
                } else {
                    i = gt + 1;
                }
            }
            "br" => {
                out.push(' ');
                i = gt + 1;
            }
            "hr" => {
                out.push_str("\n---\n");
                i = gt + 1;
            }
            "nowiki" => {
                if self_closing {
                    i = gt + 1;
                } else if let Some(end_tag) = find_ascii_ci(raw, "</nowiki>", gt + 1) {
                    out.push_str(&raw[gt + 1..end_tag]);
                    i = end_tag + "</nowiki>".len();
                } else {
                    i = gt + 1;
                }
            }
            "span" | "div" | "p" | "sub" | "sup" | "small" | "big" | "b" | "strong" | "i"
            | "em" | "u" | "s" | "del" | "ins" | "center" | "font" | "poem" | "cite"
            | "abbr" | "dfn" | "var" | "kbd" | "samp" | "time" | "wbr" => {
                if tag_name == "p" || tag_name == "div" {
                    out.push('\n');
                }
                i = gt + 1;
            }
            _ => {
                // Unknown tag (could be math/chem literal `<` or obscure HTML tag)
                if tag_name.chars().all(|c| c.is_ascii_alphanumeric()) && !tag_name.is_empty() {
                    i = gt + 1;
                } else {
                    out.push('<');
                    i += 1;
                }
            }
        }
    }
    out
}

fn split_template_args(inner: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = inner.as_bytes();
    let mut brace_depth = 0usize;
    let mut bracket_depth = 0usize;
    let mut start = 0usize;
    let mut i = 0usize;

    while i < bytes.len() {
        if i + 1 < bytes.len() {
            if bytes[i] == b'{' && bytes[i + 1] == b'{' {
                brace_depth += 1;
                i += 2;
                continue;
            }
            if bytes[i] == b'}' && bytes[i + 1] == b'}' && brace_depth > 0 {
                brace_depth -= 1;
                i += 2;
                continue;
            }
            if bytes[i] == b'[' && bytes[i + 1] == b'[' {
                bracket_depth += 1;
                i += 2;
                continue;
            }
            if bytes[i] == b']' && bytes[i + 1] == b']' && bracket_depth > 0 {
                bracket_depth -= 1;
                i += 2;
                continue;
            }
        }
        if bytes[i] == b'|' && brace_depth == 0 && bracket_depth == 0 {
            parts.push(&inner[start..i]);
            start = i + 1;
        }
        i += 1;
    }
    parts.push(&inner[start..]);
    parts
}

fn format_infobox_key(raw_key: &str) -> String {
    let spaced = raw_key.trim().replace('_', " ");
    let mut chars = spaced.chars();
    match chars.next() {
        Some(first) => {
            let mut res: String = first.to_uppercase().collect();
            res.push_str(chars.as_str());
            res
        }
        None => String::new(),
    }
}

fn is_infobox_skip_key(key_lower: &str) -> bool {
    const SKIP_FRAGMENTS: &[&str] = &[
        "image",
        "caption",
        "alt",
        "logo",
        "flag",
        "seal",
        "shield",
        "coa",
        "arms",
        "map",
        "pushpin",
        "coordinates",
        "lat",
        "lon",
        "module",
        "embed",
        "child",
        "style",
        "class",
        "width",
        "height",
        "upright",
        "border",
        "website",
        "url",
        "signature",
        "pronunciation",
        "ipa",
        "footnotes",
        "color",
        "bgcolour",
        "bgcolor",
        "header",
    ];
    if key_lower.is_empty() || key_lower.bytes().all(|b| b.is_ascii_digit()) {
        return true;
    }
    SKIP_FRAGMENTS.iter().any(|frag| key_lower.contains(frag))
}

fn format_date_parts(args: &[&str]) -> String {
    let nums: Vec<&str> = args
        .iter()
        .copied()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.contains('=') && s.bytes().all(|b| b.is_ascii_digit()))
        .take(3)
        .collect();
    if nums.len() == 3 {
        format!(
            "{}-{:0>2}-{:0>2}",
            nums[0], nums[1], nums[2]
        )
    } else if !nums.is_empty() {
        nums.join("-")
    } else {
        String::new()
    }
}

fn extract_positional_args<'a>(args: &[&'a str]) -> Vec<&'a str> {
    args.iter()
        .copied()
        .map(str::trim)
        .filter(|a| !a.is_empty() && !a.contains('='))
        .collect()
}

fn find_named_arg<'a>(args: &[&'a str], names: &[&str]) -> Option<&'a str> {
    for raw in args {
        if let Some((k, v)) = raw.split_once('=') {
            let kl = k.trim().to_ascii_lowercase();
            if names.iter().any(|&n| n == kl) {
                let vt = v.trim();
                if !vt.is_empty() {
                    return Some(vt);
                }
            }
        }
    }
    None
}

fn render_template_block(
    inner: &str,
    short_desc: &mut Option<String>,
    infobox_lines: &mut Vec<String>,
    depth: usize,
) -> String {
    if depth > 6 {
        return String::new();
    }
    let parts = split_template_args(inner);
    let Some(raw_name) = parts.first() else {
        return String::new();
    };
    let name_norm = raw_name
        .trim()
        .trim_start_matches(':')
        .replace(['_', '\n'], " ")
        .trim()
        .to_ascii_lowercase();
    let args = &parts[1..];

    if name_norm.starts_with("infobox")
        || name_norm.starts_with("speciesbox")
        || name_norm.starts_with("taxobox")
    {
        if infobox_lines.len() >= 8 {
            return String::new();
        }
        for raw_arg in args {
            if infobox_lines.len() >= 8 {
                break;
            }
            let Some((k, v)) = raw_arg.split_once('=') else {
                continue;
            };
            let kl = k.trim().replace('_', " ").to_ascii_lowercase();
            if is_infobox_skip_key(&kl) {
                continue;
            }
            let cleaned_v =
                expand_templates_recursive(v.trim(), short_desc, &mut Vec::new(), depth + 1);
            let linked_v = process_wikilinks(&cleaned_v, &mut Vec::new());
            let ext_v = process_external_links(&linked_v);
            let decoded_v = convert_wiki_quotes(&decode_html_entities(&ext_v));
            let inline_v = decoded_v
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ");
            if !inline_v.is_empty() && strip_basic_wiki_for_summary(&inline_v).len() <= 140 {
                infobox_lines.push(format!("> **{}:** {}", format_infobox_key(k), inline_v));
            }
        }
        return String::new();
    }

    match name_norm.as_str() {
        "short description" | "short desc" => {
            if short_desc.is_none() {
                if let Some(d) = args.first().map(|s| s.trim()).filter(|s| !s.is_empty()) {
                    let cleaned = strip_basic_wiki_for_summary(d);
                    if !cleaned.is_empty() {
                        *short_desc = Some(cleaned);
                    }
                }
            }
            String::new()
        }
        "main" | "main article" => {
            let pos = extract_positional_args(args);
            if pos.is_empty() {
                String::new()
            } else {
                let links: Vec<String> = pos
                    .into_iter()
                    .take(4)
                    .map(|t| format!("[[{t}]]"))
                    .collect();
                format!("\n*Main article: {}*\n", links.join(", "))
            }
        }
        "see also" | "further" | "further information" => {
            let pos = extract_positional_args(args);
            if pos.is_empty() {
                String::new()
            } else {
                let links: Vec<String> = pos
                    .into_iter()
                    .take(4)
                    .map(|t| format!("[[{t}]]"))
                    .collect();
                format!("\n*See also: {}*\n", links.join(", "))
            }
        }
        "distinguish" => {
            let pos = extract_positional_args(args);
            if pos.is_empty() {
                String::new()
            } else {
                format!("\n*Not to be confused with [[{}]].*\n", pos[0])
            }
        }
        "convert" | "cvt" => {
            let pos = extract_positional_args(args);
            if pos.len() >= 2 {
                format!("{} {}", pos[0], pos[1])
            } else if let Some(first) = pos.first() {
                first.to_string()
            } else {
                String::new()
            }
        }
        "val" => {
            let pos = extract_positional_args(args);
            let unit = find_named_arg(args, &["u", "ul", "s"]).unwrap_or("");
            match (pos.first(), unit.is_empty()) {
                (Some(num), false) => format!("{num} {unit}"),
                (Some(num), true) => (*num).to_string(),
                _ => String::new(),
            }
        }
        "frac" | "sfrac" => {
            let pos = extract_positional_args(args);
            match pos.len() {
                2 => format!("{}/{}", pos[0], pos[1]),
                3 => format!("{} {}/{}", pos[0], pos[1], pos[2]),
                _ => String::new(),
            }
        }
        "as of" | "asof" => {
            let pos = extract_positional_args(args);
            if pos.is_empty() {
                "as of".to_string()
            } else {
                format!("As of {}", pos.join(" "))
            }
        }
        "circa" | "c." => {
            let pos = extract_positional_args(args);
            match pos.first() {
                Some(y) => format!("c. {y}"),
                None => "c.".to_string(),
            }
        }
        "birth date and age" | "birth date" | "bda" | "death date and age" | "death date"
        | "dda" | "start date" | "end date" => format_date_parts(args),
        "lang" | "transl" => {
            let pos = extract_positional_args(args);
            pos.last()
                .map(|t| {
                    let expanded =
                        expand_templates_recursive(t, short_desc, infobox_lines, depth + 1);
                    if expanded.is_empty() {
                        String::new()
                    } else {
                        format!("*{expanded}*")
                    }
                })
                .unwrap_or_default()
        }
        "nowrap" | "nobr" | "small" | "big" | "sc" | "smallcaps" | "strong" => {
            let val = find_named_arg(args, &["1"]).or_else(|| args.first().copied().map(str::trim));
            val.map(|t| expand_templates_recursive(t, short_desc, infobox_lines, depth + 1))
                .unwrap_or_default()
        }
        "code" | "kbd" | "math" | "mvar" | "mono" | "tt" | "t" => {
            let val = find_named_arg(args, &["1"]).or_else(|| args.first().copied().map(str::trim));
            val.filter(|s| !s.is_empty() && !s.contains('`'))
                .map(|t| format!("`{t}`"))
                .unwrap_or_default()
        }
        "quote" | "blockquote" | "cquote" => {
            let body = find_named_arg(args, &["text", "quote", "1"])
                .or_else(|| args.first().copied().map(str::trim));
            if let Some(q) = body.filter(|s| !s.is_empty()) {
                let expanded =
                    expand_templates_recursive(q, short_desc, infobox_lines, depth + 1);
                format!("\n> {}\n", expanded.replace('\n', " "))
            } else {
                String::new()
            }
        }
        "ndash" | "endash" => "–".to_string(),
        "mdash" | "emdash" => "—".to_string(),
        "nbsp" => " ".to_string(),
        "•" | "middot" => "·".to_string(),
        "'" => "'".to_string(),
        "\"" => "\"".to_string(),
        "=" => "=".to_string(),
        "!" => "|".to_string(),
        n if n.starts_with("lang-") => {
            let pos = extract_positional_args(args);
            pos.first()
                .map(|t| expand_templates_recursive(t, short_desc, infobox_lines, depth + 1))
                .unwrap_or_default()
        }
        _ => String::new(),
    }
}

fn expand_templates_recursive(
    input: &str,
    short_desc: &mut Option<String>,
    infobox_lines: &mut Vec<String>,
    depth: usize,
) -> String {
    if !input.contains("{{") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'{' {
            let start = i + 2;
            let mut brace_depth = 1usize;
            let mut j = start;
            while j + 1 < bytes.len() {
                if bytes[j] == b'{' && bytes[j + 1] == b'{' {
                    brace_depth += 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b'}' && bytes[j + 1] == b'}' {
                    brace_depth -= 1;
                    if brace_depth == 0 {
                        let inner = &input[start..j];
                        out.push_str(&render_template_block(
                            inner,
                            short_desc,
                            infobox_lines,
                            depth,
                        ));
                        j += 2;
                        break;
                    }
                    j += 2;
                    continue;
                }
                j += 1;
            }
            if brace_depth > 0 {
                out.push_str(&input[i..]);
                break;
            }
            i = j;
        } else {
            let next = input[i..].find("{{").map(|o| i + o).unwrap_or(bytes.len());
            out.push_str(&input[i..next]);
            i = next;
        }
    }
    out
}

fn strip_wiki_tables(input: &str) -> String {
    if !input.contains("{|") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'{' && bytes[i + 1] == b'|' {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j + 1 < bytes.len() {
                if bytes[j] == b'{' && bytes[j + 1] == b'|' {
                    depth += 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b'|' && bytes[j + 1] == b'}' {
                    depth -= 1;
                    j += 2;
                    if depth == 0 {
                        break;
                    }
                    continue;
                }
                j += 1;
            }
            out.push('\n');
            if depth > 0 {
                break;
            }
            i = j;
        } else {
            let next = input[i..].find("{|").map(|o| i + o).unwrap_or(bytes.len());
            out.push_str(&input[i..next]);
            i = next;
        }
    }
    out
}

fn is_non_article_wikilink_prefix(target: &str) -> bool {
    let t = target.trim_start();
    let Some((raw_ns, rest)) = t.split_once(':') else {
        return false;
    };
    let ns_lower = raw_ns.trim().to_ascii_lowercase();
    if matches!(
        ns_lower.as_str(),
        "file"
            | "image"
            | "media"
            | "wikipedia"
            | "wp"
            | "template"
            | "help"
            | "portal"
            | "module"
            | "special"
            | "talk"
            | "user"
            | "draft"
            | "mediawiki"
            | "timedtext"
            | "wikt"
            | "wiktionary"
            | "commons"
            | "wikisource"
            | "wikiquote"
            | "wikibooks"
            | "wikinews"
            | "wikiversity"
            | "meta"
            | "metawikimedia"
            | "mw"
            | "c"
            | "s"
            | "q"
    ) {
        return true;
    }
    let trimmed_ns = raw_ns.trim();
    if (2..=3).contains(&trimmed_ns.len())
        && trimmed_ns.bytes().all(|b| b.is_ascii_lowercase())
        && !rest.starts_with(' ')
    {
        return true;
    }
    false
}

fn split_wikilink_top_level(inner: &str) -> (&str, Option<&str>) {
    let bytes = inner.as_bytes();
    let mut depth = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() {
            if bytes[i] == b'[' && bytes[i + 1] == b'[' {
                depth += 1;
                i += 2;
                continue;
            }
            if bytes[i] == b']' && bytes[i + 1] == b']' && depth > 0 {
                depth -= 1;
                i += 2;
                continue;
            }
        }
        if bytes[i] == b'|' && depth == 0 {
            return (&inner[..i], Some(&inner[i + 1..]));
        }
        i += 1;
    }
    (inner, None)
}

fn pipe_trick_display(target: &str) -> String {
    let stripped = target.trim().trim_start_matches(':');
    let no_ns = match stripped.split_once(':') {
        Some((_, r)) => r,
        None => stripped,
    };
    if let Some(paren) = no_ns.rfind(" (") {
        no_ns[..paren].trim().to_string()
    } else if let Some(comma) = no_ns.find(", ") {
        no_ns[..comma].trim().to_string()
    } else {
        no_ns.trim().to_string()
    }
}

fn sanitize_link_display(s: &str) -> String {
    s.replace('[', "(")
        .replace(']', ")")
        .replace("'''''", "")
        .replace("'''", "")
        .replace("''", "")
        .trim()
        .to_string()
}

fn process_wikilinks(input: &str, categories: &mut Vec<String>) -> String {
    if !input.contains("[[") {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'[' && bytes[i + 1] == b'[' {
            let start = i + 2;
            let mut depth = 1usize;
            let mut j = start;
            while j + 1 < bytes.len() {
                if bytes[j] == b'[' && bytes[j + 1] == b'[' {
                    depth += 1;
                    j += 2;
                    continue;
                }
                if bytes[j] == b']' && bytes[j + 1] == b']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    j += 2;
                    continue;
                }
                j += 1;
            }
            if depth > 0 {
                out.push_str(&input[i..]);
                break;
            }
            let inner = &input[start..j];
            i = j + 2;

            // Consume optional immediate ASCII alphabetic trail: [[compute]]r -> computer
            let trail_start = i;
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let trail = &input[trail_start..i];

            let (raw_target, raw_disp_opt) = split_wikilink_top_level(inner);
            let target_trimmed = raw_target.trim();
            let target_no_colon = target_trimmed.trim_start_matches(':').trim();

            if let Some(cat_rest) = strip_ascii_ci_prefix(target_no_colon, "category:") {
                let cat_clean = cat_rest.trim().replace('_', " ");
                if !cat_clean.is_empty()
                    && categories.len() < 12
                    && !categories.iter().any(|c| c == &cat_clean)
                {
                    categories.push(cat_clean);
                }
                continue;
            }

            if !target_trimmed.starts_with(':') && is_non_article_wikilink_prefix(target_no_colon) {
                continue;
            }
            if target_no_colon.starts_with("File:")
                || target_no_colon.starts_with("file:")
                || target_no_colon.starts_with("Image:")
                || target_no_colon.starts_with("image:")
                || target_no_colon.starts_with("Media:")
                || target_no_colon.starts_with("media:")
            {
                continue;
            }

            let disp_base = match raw_disp_opt {
                Some("") => pipe_trick_display(target_no_colon),
                Some(d) => sanitize_link_display(d),
                None => target_no_colon.trim_start_matches('#').replace('_', " "),
            };
            let display = format!("{disp_base}{trail}");
            if display.is_empty() {
                continue;
            }

            if let Some(anchor_raw) = target_no_colon.strip_prefix('#') {
                let slug = slugify_heading(anchor_raw);
                if slug.is_empty() {
                    out.push_str(&display);
                } else {
                    out.push('[');
                    out.push_str(&display);
                    out.push_str("](#");
                    out.push_str(&slug);
                    out.push(')');
                }
                continue;
            }

            let enc_target = encode_wiki_link_target(target_no_colon);
            if enc_target.is_empty() {
                out.push_str(&display);
            } else {
                out.push('[');
                out.push_str(&display);
                out.push_str("](subverse:wiki:");
                out.push_str(&enc_target);
                out.push(')');
            }
        } else {
            let next = input[i..].find("[[").map(|o| i + o).unwrap_or(bytes.len());
            out.push_str(&input[i..next]);
            i = next;
        }
    }
    out
}

fn process_external_links(input: &str) -> String {
    if !input.contains('[') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'[' {
            let after = &input[i + 1..];
            if after.starts_with("http://") || after.starts_with("https://") {
                if let Some(close) = after.find(']') {
                    if !after[..close].contains('\n') {
                        let inner = &after[..close];
                        let (url, label) = match inner.split_once(char::is_whitespace) {
                            Some((u, l)) => {
                                let clean_l = sanitize_link_display(l);
                                if clean_l.is_empty() {
                                    (u.trim(), u.trim().to_string())
                                } else {
                                    (u.trim(), clean_l)
                                }
                            }
                            None => (inner.trim(), inner.trim().to_string()),
                        };
                        out.push('[');
                        out.push_str(&label);
                        out.push_str("](");
                        out.push_str(url);
                        out.push(')');
                        i = i + 1 + close + 1;
                        continue;
                    }
                }
            }
        }
        let next = input[i..].find('[').map(|o| i + o).unwrap_or(bytes.len());
        if next == i {
            out.push('[');
            i += 1;
        } else {
            out.push_str(&input[i..next]);
            i = next;
        }
    }
    out
}

fn convert_wiki_quotes(line: &str) -> String {
    if !line.contains("''") {
        return line.to_string();
    }
    let mut s = line.to_string();
    // Convert balanced pairs of ''''' -> ***, ''' -> **, '' -> *
    for (wiki_tok, md_tok) in [("'''''", "***"), ("'''", "**"), ("''", "*")] {
        let mut out = String::with_capacity(s.len());
        let mut count = 0usize;
        let parts: Vec<&str> = s.split(wiki_tok).collect();
        if parts.len() >= 3 {
            // Even number of balanced delimiters
            let pairs = (parts.len() - 1) / 2;
            let usable = pairs * 2;
            for (idx, part) in parts.iter().enumerate() {
                out.push_str(part);
                if idx < parts.len() - 1 {
                    if count < usable {
                        out.push_str(md_tok);
                        count += 1;
                    } else {
                        out.push_str(wiki_tok);
                    }
                }
            }
            s = out;
        }
    }
    s
}

fn format_wiki_lines(text: &str) -> String {
    let mut lines_out: Vec<String> = Vec::new();
    let mut in_code = false;

    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with("```") {
            in_code = !in_code;
            lines_out.push(trimmed.to_string());
            continue;
        }
        if in_code {
            lines_out.push(raw_line.to_string());
            continue;
        }
        if trimmed.is_empty() {
            if lines_out.last().is_some_and(|l| !l.is_empty()) {
                lines_out.push(String::new());
            }
            continue;
        }
        if trimmed == "----" || trimmed.starts_with("----") && trimmed.chars().all(|c| c == '-') {
            lines_out.push("---".to_string());
            continue;
        }
        // Headings: `== Heading ==` .. `====== Heading ======`
        if trimmed.starts_with('=') && trimmed.ends_with('=') && trimmed.len() >= 4 {
            let left = trimmed.bytes().take_while(|&b| b == b'=').count();
            let right = trimmed.bytes().rev().take_while(|&b| b == b'=').count();
            let eq = left.min(right);
            if (1..=6).contains(&eq) && trimmed.len() > eq * 2 {
                let inner = trimmed[eq..trimmed.len() - eq].trim();
                let cleaned_h = convert_wiki_quotes(inner);
                if !cleaned_h.is_empty() {
                    let level = eq.max(2).min(6);
                    lines_out.push(format!("{} {}", "#".repeat(level), cleaned_h));
                    continue;
                }
            }
        }
        // Lists `*` / `#`, quotes `:`, definition lists `; term : def`
        if trimmed.starts_with('*')
            && !trimmed.starts_with("**")
            && !trimmed.starts_with("*Main article:")
            && !trimmed.starts_with("*See also:")
            && !trimmed.starts_with("*Not to be confused")
        {
            let body = convert_wiki_quotes(trimmed[1..].trim_start());
            if !body.is_empty() {
                lines_out.push(format!("- {body}"));
            }
            continue;
        }
        if trimmed.starts_with("**") {
            let depth = trimmed.bytes().take_while(|&b| b == b'*').count().min(4);
            let body = convert_wiki_quotes(trimmed[depth..].trim_start());
            if !body.is_empty() {
                lines_out.push(format!("{}- {body}", "  ".repeat(depth.saturating_sub(1))));
            }
            continue;
        }
        if trimmed.starts_with('#') {
            let depth = trimmed.bytes().take_while(|&b| b == b'#').count().min(4);
            let body = convert_wiki_quotes(trimmed[depth..].trim_start());
            if !body.is_empty() {
                lines_out.push(format!("{}1. {body}", "  ".repeat(depth.saturating_sub(1))));
            }
            continue;
        }
        if trimmed.starts_with(':') {
            let body = convert_wiki_quotes(trimmed.trim_start_matches(':').trim_start());
            if !body.is_empty() {
                lines_out.push(format!("> {body}"));
            }
            continue;
        }
        if let Some(after_semi) = trimmed.strip_prefix(';') {
            let clean = after_semi.trim();
            if !clean.is_empty() {
                if let Some((term, def)) = clean.split_once(" : ") {
                    let t = convert_wiki_quotes(term.trim());
                    let d = convert_wiki_quotes(def.trim());
                    lines_out.push(format!("**{t}** — {d}"));
                } else {
                    lines_out.push(format!("**{}**", convert_wiki_quotes(clean)));
                }
            }
            continue;
        }

        // Normal paragraph prose: collapse internal excess whitespace cleanly
        let mut clean_line = String::with_capacity(trimmed.len());
        let mut prev_ws = false;
        for ch in trimmed.chars() {
            if ch == ' ' || ch == '\t' {
                if !prev_ws {
                    clean_line.push(' ');
                    prev_ws = true;
                }
            } else {
                clean_line.push(ch);
                prev_ws = false;
            }
        }
        let quoted = convert_wiki_quotes(&clean_line);
        if !quoted.is_empty() {
            lines_out.push(quoted);
        }
    }

    // Prune empty sections (headings with no content before the next heading of <= level or EOF)
    prune_empty_sections(&mut lines_out);
    while lines_out.last().is_some_and(|l| l.is_empty()) {
        lines_out.pop();
    }
    lines_out.join("\n")
}

fn heading_hashes(line: &str) -> Option<usize> {
    if !line.starts_with('#') {
        return None;
    }
    let n = line.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&n) && line.as_bytes().get(n) == Some(&b' ') {
        Some(n)
    } else {
        None
    }
}

fn prune_empty_sections(lines: &mut Vec<String>) {
    loop {
        let mut changed = false;
        let mut keep = vec![true; lines.len()];
        let mut i = 0;
        while i < lines.len() {
            if let Some(lvl) = heading_hashes(&lines[i]) {
                let mut j = i + 1;
                while j < lines.len() && lines[j].trim().is_empty() {
                    j += 1;
                }
                let next_is_peer_or_eof = if j >= lines.len() {
                    true
                } else if let Some(next_lvl) = heading_hashes(&lines[j]) {
                    next_lvl <= lvl
                } else {
                    false
                };
                if next_is_peer_or_eof {
                    keep[i] = false;
                    changed = true;
                }
            }
            i += 1;
        }
        if !changed {
            break;
        }
        let mut next_lines = Vec::with_capacity(lines.len());
        for (idx, line) in lines.iter().enumerate() {
            if keep[idx] {
                if line.is_empty() && next_lines.last().is_some_and(|l: &String| l.is_empty()) {
                    continue;
                }
                next_lines.push(line.clone());
            }
        }
        *lines = next_lines;
    }
}

fn strip_basic_wiki_for_summary(s: &str) -> String {
    // Strips markdown links `[disp](url)` -> `disp`, `**`, `*`, `` ` `` for clean single-line excerpts
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(mid) = s[i + 1..].find("](") {
                let disp_end = i + 1 + mid;
                if let Some(close) = s[disp_end + 2..].find(')') {
                    out.push_str(&s[i + 1..disp_end]);
                    i = disp_end + 2 + close + 1;
                    continue;
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        if !matches!(ch, '*' | '`') {
            out.push(ch);
        }
        i += ch.len_utf8();
    }
    let mut collapsed = String::with_capacity(out.len());
    let mut prev_ws = true;
    for ch in out.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
    }
    if collapsed.ends_with(' ') {
        collapsed.pop();
    }
    collapsed
}

fn truncate_utf8_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", head.trim_end())
    } else {
        head.trim().to_string()
    }
}

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let cut = s[..end].rfind("\n\n").unwrap_or(end);
    format!(
        "{}\n\n---\n*[Article truncated at 80 KB for Subverse reader]*",
        s[..cut].trim_end()
    )
}

fn build_article_summary(short_desc: Option<&str>, body_md: &str) -> String {
    let mut first_para = String::new();
    for line in body_md.lines() {
        let t = line.trim();
        if t.is_empty()
            || t.starts_with('#')
            || t.starts_with('>')
            || t == "---"
            || t.starts_with("*Main article:")
            || t.starts_with("*See also:")
            || t.starts_with("*Not to be confused")
            || t.starts_with("**Categories:**")
        {
            if !first_para.is_empty() {
                break;
            }
            continue;
        }
        if !first_para.is_empty() {
            first_para.push(' ');
        }
        first_para.push_str(t);
        if first_para.len() >= 260 {
            break;
        }
    }
    let clean_lead = strip_basic_wiki_for_summary(&first_para);
    let combined = match (short_desc.filter(|d| !d.is_empty()), clean_lead.is_empty()) {
        (Some(d), false) => {
            if clean_lead.to_ascii_lowercase().starts_with(&d.to_ascii_lowercase()) {
                clean_lead
            } else {
                format!("{d} — {clean_lead}")
            }
        }
        (Some(d), true) => d.to_string(),
        (None, false) => clean_lead,
        (None, true) => String::new(),
    };
    truncate_utf8_chars(&combined, 210)
}

fn compute_article_importance(title: &str, body_bytes: usize) -> i32 {
    let mut score: i32 = 5_000;
    if title.contains('(') {
        score -= 1_200;
    }
    if title.contains("(disambiguation)") {
        score -= 1_800;
    }
    if title.starts_with("List of ")
        || title.starts_with("Index of ")
        || title.starts_with("Outline of ")
        || title.starts_with("Timeline of ")
    {
        score -= 2_600;
    }
    if title.contains(':') {
        score -= 900;
    }
    score += ((body_bytes.min(MAX_ARTICLE_MARKDOWN_BYTES) / 80) as i32).min(1_200);
    score -= (title.len() as i32) * 20;
    score
}

/// Converts a single mainspace MediaWiki `<page>` (`title`, `redirect_attr_opt`, `wikitext`)
/// into either a `ConvertedPage::Redirect` or a formatted Markdown `ConvertedPage::Article`.
pub fn convert_wiki_page(
    title: &str,
    redirect_attr: Option<&str>,
    raw_wikitext: &str,
) -> Option<ConvertedPage> {
    let clean_title = title.trim();
    if clean_title.is_empty() {
        return None;
    }
    let norm_title = normalize_wiki_title(clean_title);
    if norm_title.is_empty() {
        return None;
    }

    if let Some(redir) = redirect_attr
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| parse_redirect_target(raw_wikitext))
    {
        return Some(ConvertedPage::Redirect {
            title: clean_title.to_string(),
            norm_title,
            target: redir,
        });
    }

    // Cap raw pathological pages cleanly before conversion
    let bounded_raw = if raw_wikitext.len() > 600_000 {
        let mut end = 600_000;
        while end > 0 && !raw_wikitext.is_char_boundary(end) {
            end -= 1;
        }
        &raw_wikitext[..end]
    } else {
        raw_wikitext
    };

    let no_tags = strip_comments_and_tags(bounded_raw);
    let mut short_desc: Option<String> = None;
    let mut infobox_lines: Vec<String> = Vec::new();
    let expanded = expand_templates_recursive(&no_tags, &mut short_desc, &mut infobox_lines, 0);
    let no_tables = strip_wiki_tables(&expanded);
    let mut categories: Vec<String> = Vec::new();
    let with_links = process_wikilinks(&no_tables, &mut categories);
    let with_ext = process_external_links(&with_links);
    let decoded = decode_html_entities(&with_ext);
    let body_md = format_wiki_lines(&decoded);

    let mut full_md = String::with_capacity(body_md.len() + 256);
    if !infobox_lines.is_empty() {
        for line in &infobox_lines {
            full_md.push_str(line);
            full_md.push('\n');
        }
        if !body_md.is_empty() {
            full_md.push('\n');
        }
    }
    full_md.push_str(&body_md);
    if !categories.is_empty() {
        if !full_md.is_empty() {
            full_md.push_str("\n\n---\n\n");
        }
        full_md.push_str("**Categories:** ");
        full_md.push_str(&categories.join(" · "));
    }

    let final_md = truncate_utf8_bytes(full_md.trim(), MAX_ARTICLE_MARKDOWN_BYTES);
    if final_md.is_empty() {
        return None;
    }

    let summary = build_article_summary(short_desc.as_deref(), &body_md);
    let word_count = final_md.split_whitespace().count();
    let reading_time_mins = (((word_count + 199) / 200).max(1)).min(u16::MAX as usize) as u16;
    let importance = compute_article_importance(clean_title, final_md.len());
    let search_desc = short_desc
        .as_deref()
        .map(str::to_ascii_lowercase)
        .unwrap_or_else(|| summary.to_ascii_lowercase());
    let title_tokens = normalize_tokens(clean_title).join(" ");
    let search_text_lower = if search_desc.is_empty() {
        title_tokens
    } else {
        format!("{title_tokens} {search_desc}")
            .chars()
            .take(160)
            .collect()
    };

    Some(ConvertedPage::Article {
        title: clean_title.to_string(),
        norm_title,
        markdown: final_md,
        summary,
        reading_time_mins,
        search_text_lower,
        importance,
    })
}

fn load_multistream_offsets(index_path: &Path) -> Result<Vec<u64>, String> {
    let f = File::open(index_path)
        .map_err(|e| format!("failed opening multistream index {}: {e}", index_path.display()))?;
    let is_bz2 = index_path
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.to_ascii_lowercase().ends_with(".bz2"));
    let reader_box: Box<dyn Read> = if is_bz2 {
        Box::new(MultiBzDecoder::new(BufReader::with_capacity(256 * 1024, f)))
    } else {
        Box::new(f)
    };
    let mut buf_reader = BufReader::with_capacity(512 * 1024, reader_box);
    let mut line = String::new();
    let mut offsets: Vec<u64> = Vec::with_capacity(200_000);
    let mut last_off: Option<u64> = None;

    while buf_reader
        .read_line(&mut line)
        .map_err(|e| format!("failed reading multistream index {}: {e}", index_path.display()))?
        > 0
    {
        if let Some((off_s, _)) = line.split_once(':') {
            if let Ok(off) = off_s.trim().parse::<u64>() {
                if last_off != Some(off) {
                    offsets.push(off);
                    last_off = Some(off);
                }
            }
        }
        line.clear();
    }
    offsets.sort_unstable();
    offsets.dedup();
    if offsets.is_empty() {
        return Err(format!(
            "multistream index {} contained no byte offsets",
            index_path.display()
        ));
    }
    Ok(offsets)
}

#[derive(Debug)]
struct RawXmlPage {
    title: String,
    redirect_attr: Option<String>,
    wikitext: String,
}

fn parse_pages_from_reader<R: Read>(
    reader: R,
    on_page: &mut dyn FnMut(RawXmlPage) -> bool,
) -> Result<(), String> {
    let mut xml = Reader::from_reader(BufReader::with_capacity(256 * 1024, reader));
    xml.config_mut().trim_text(false);
    xml.config_mut().check_end_names = false;
    xml.config_mut().allow_unmatched_ends = true;

    let mut buf = Vec::with_capacity(8192);
    let mut in_page = false;
    let mut in_revision = false;
    let mut field: u8 = 0; // 1 = title, 2 = ns, 3 = text
    let mut cur_title = String::new();
    let mut cur_ns = String::new();
    let mut cur_redir: Option<String> = None;
    let mut cur_text = String::new();

    loop {
        match xml.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let tag = e.name();
                match tag.as_ref() {
                    b"page" => {
                        in_page = true;
                        in_revision = false;
                        field = 0;
                        cur_title.clear();
                        cur_ns.clear();
                        cur_redir = None;
                        cur_text.clear();
                    }
                    b"title" if in_page && !in_revision => field = 1,
                    b"ns" if in_page && !in_revision => field = 2,
                    b"revision" if in_page => {
                        in_revision = true;
                        field = 0;
                    }
                    b"text" if in_page && in_revision => field = 3,
                    b"redirect" if in_page && !in_revision => {
                        for attr in e.attributes().flatten() {
                            if attr.key.as_ref() == b"title" {
                                cur_redir = Some(decode_html_entities(
                                    &String::from_utf8_lossy(&attr.value),
                                ));
                            }
                        }
                        field = 0;
                    }
                    _ => field = 0,
                }
            }
            Ok(Event::Empty(ref e)) => {
                if in_page && !in_revision && e.name().as_ref() == b"redirect" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"title" {
                            cur_redir = Some(decode_html_entities(
                                &String::from_utf8_lossy(&attr.value),
                            ));
                        }
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let tag = e.name();
                match tag.as_ref() {
                    b"page" if in_page => {
                        in_page = false;
                        in_revision = false;
                        field = 0;
                        if cur_ns.trim() == "0" && !cur_title.trim().is_empty() {
                            if !on_page(RawXmlPage {
                                title: std::mem::take(&mut cur_title),
                                redirect_attr: cur_redir.take(),
                                wikitext: std::mem::take(&mut cur_text),
                            }) {
                                break;
                            }
                        }
                    }
                    b"revision" => {
                        in_revision = false;
                        field = 0;
                    }
                    b"title" | b"ns" | b"text" => field = 0,
                    _ => {}
                }
            }
            Ok(Event::Text(ref t)) => {
                if field != 0 {
                    if let Ok(txt) = t.xml10_content() {
                        match field {
                            1 => cur_title.push_str(&txt),
                            2 => cur_ns.push_str(&txt),
                            3 => cur_text.push_str(&txt),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::CData(ref c)) => {
                if field != 0 {
                    if let Ok(txt) = std::str::from_utf8(c.as_ref()) {
                        match field {
                            1 => cur_title.push_str(txt),
                            2 => cur_ns.push_str(txt),
                            3 => cur_text.push_str(txt),
                            _ => {}
                        }
                    }
                }
            }
            Ok(Event::GeneralRef(ref r)) => {
                if field != 0 {
                    let target = match field {
                        1 => Some(&mut cur_title),
                        2 => Some(&mut cur_ns),
                        3 => Some(&mut cur_text),
                        _ => None,
                    };
                    if let Some(dst) = target {
                        if let Ok(Some(ch)) = r.resolve_char_ref() {
                            dst.push(ch);
                        } else if let Ok(txt) = r.xml10_content() {
                            match txt.as_ref() {
                                "lt" => dst.push('<'),
                                "gt" => dst.push('>'),
                                "amp" => dst.push('&'),
                                "quot" => dst.push('"'),
                                "apos" => dst.push('\''),
                                other => {
                                    dst.push('&');
                                    dst.push_str(other);
                                    dst.push(';');
                                }
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => {
                return Err(format!("failed parsing Wikipedia XML: {e}"));
            }
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

fn write_exact_spill(
    w: &mut BufWriter<File>,
    bucket: usize,
    page: &ConvertedPage,
    pack_idx: u32,
    offset: u64,
    len: u32,
) -> Result<(), String> {
    let (kind, norm, title_or_target, mins, summary): (u8, &str, &str, u16, &str) = match page {
        ConvertedPage::Article {
            title,
            norm_title,
            summary,
            reading_time_mins,
            ..
        } => (
            SPILL_KIND_ARTICLE,
            norm_title.as_str(),
            title.as_str(),
            *reading_time_mins,
            summary.as_str(),
        ),
        ConvertedPage::Redirect {
            norm_title, target, ..
        } => (
            SPILL_KIND_REDIRECT,
            norm_title.as_str(),
            target.as_str(),
            0,
            "",
        ),
    };

    fn cap_utf8(s: &str) -> &[u8] {
        let mut end = s.len().min(u16::MAX as usize);
        while end > 0 && !s.is_char_boundary(end) {
            end -= 1;
        }
        &s.as_bytes()[..end]
    }
    let norm_b = cap_utf8(norm);
    let tit_b = cap_utf8(title_or_target);
    let sum_b = cap_utf8(summary);

    let mut hdr = Vec::with_capacity(64 + norm_b.len() + tit_b.len() + sum_b.len());
    hdr.push(SPILL_MAGIC);
    hdr.push(kind);
    hdr.extend_from_slice(&(bucket as u32).to_le_bytes());
    hdr.extend_from_slice(&(norm_b.len() as u16).to_le_bytes());
    hdr.extend_from_slice(norm_b);
    hdr.extend_from_slice(&(tit_b.len() as u16).to_le_bytes());
    hdr.extend_from_slice(tit_b);
    if kind == SPILL_KIND_ARTICLE {
        hdr.extend_from_slice(&pack_idx.to_le_bytes());
        hdr.extend_from_slice(&offset.to_le_bytes());
        hdr.extend_from_slice(&len.to_le_bytes());
        hdr.extend_from_slice(&mins.to_le_bytes());
        hdr.extend_from_slice(&(sum_b.len() as u16).to_le_bytes());
        hdr.extend_from_slice(sum_b);
    }
    w.write_all(&hdr)
        .map_err(|e| format!("exact spill write failed: {e}"))
}

#[derive(Clone, Debug)]
enum ExactEntry {
    Article {
        title: String,
        pack_idx: u32,
        offset: u64,
        len: u32,
        mins: u16,
        summary: String,
    },
    Redirect {
        target: String,
    },
}

fn read_exact_spill_buckets(path: &Path) -> Result<HashMap<usize, HashMap<String, ExactEntry>>, String> {
    let f = File::open(path)
        .map_err(|e| format!("failed opening exact spill {}: {e}", path.display()))?;
    let mut r = BufReader::with_capacity(256 * 1024, f);
    let mut out: HashMap<usize, HashMap<String, ExactEntry>> = HashMap::new();
    let mut u8_2 = [0u8; 2];
    let mut u8_4 = [0u8; 4];
    let mut u8_8 = [0u8; 8];

    loop {
        let mut magic_kind = [0u8; 2];
        match r.read_exact(&mut magic_kind) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(format!("exact spill read failed: {e}")),
        }
        if magic_kind[0] != SPILL_MAGIC {
            return Err(format!("corrupt exact spill magic in {}", path.display()));
        }
        let kind = magic_kind[1];
        r.read_exact(&mut u8_4).map_err(|e| format!("spill eof: {e}"))?;
        let bucket = u32::from_le_bytes(u8_4) as usize;

        r.read_exact(&mut u8_2).map_err(|e| format!("spill eof: {e}"))?;
        let norm_len = u16::from_le_bytes(u8_2) as usize;
        let mut norm_buf = vec![0u8; norm_len];
        r.read_exact(&mut norm_buf).map_err(|e| format!("spill eof: {e}"))?;
        let norm = String::from_utf8_lossy(&norm_buf).into_owned();

        r.read_exact(&mut u8_2).map_err(|e| format!("spill eof: {e}"))?;
        let tit_len = u16::from_le_bytes(u8_2) as usize;
        let mut tit_buf = vec![0u8; tit_len];
        r.read_exact(&mut tit_buf).map_err(|e| format!("spill eof: {e}"))?;
        let tit = String::from_utf8_lossy(&tit_buf).into_owned();

        let entry = if kind == SPILL_KIND_ARTICLE {
            r.read_exact(&mut u8_4).map_err(|e| format!("spill eof: {e}"))?;
            let pack_idx = u32::from_le_bytes(u8_4);
            r.read_exact(&mut u8_8).map_err(|e| format!("spill eof: {e}"))?;
            let offset = u64::from_le_bytes(u8_8);
            r.read_exact(&mut u8_4).map_err(|e| format!("spill eof: {e}"))?;
            let len = u32::from_le_bytes(u8_4);
            r.read_exact(&mut u8_2).map_err(|e| format!("spill eof: {e}"))?;
            let mins = u16::from_le_bytes(u8_2);
            r.read_exact(&mut u8_2).map_err(|e| format!("spill eof: {e}"))?;
            let sum_len = u16::from_le_bytes(u8_2) as usize;
            let mut sum_buf = vec![0u8; sum_len];
            r.read_exact(&mut sum_buf).map_err(|e| format!("spill eof: {e}"))?;
            let summary = String::from_utf8_lossy(&sum_buf).into_owned();
            ExactEntry::Article {
                title: tit,
                pack_idx,
                offset,
                len,
                mins,
                summary,
            }
        } else {
            ExactEntry::Redirect { target: tit }
        };

        let bucket_map = out.entry(bucket).or_default();
        match (bucket_map.get(&norm), &entry) {
            (Some(ExactEntry::Article { .. }), ExactEntry::Redirect { .. }) => {}
            _ => {
                bucket_map.insert(norm, entry);
            }
        }
    }
    Ok(out)
}

#[derive(Clone, Eq, PartialEq)]
struct SearchPosting {
    importance: i32,
    rev_title_len: i32,
    title: String,
    search_lower: String,
    pack_idx: u32,
    offset: u64,
    len: u32,
    mins: u16,
    summary: String,
}

impl Ord for SearchPosting {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.importance
            .cmp(&other.importance)
            .then_with(|| self.rev_title_len.cmp(&other.rev_title_len))
            .then_with(|| other.title.cmp(&self.title))
    }
}

impl PartialOrd for SearchPosting {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Clone, Serialize)]
struct SearchPostingJson<'a> {
    t: &'a str,
    k: &'a str,
    p: u32,
    o: u64,
    l: u32,
    m: u16,
    s: &'a str,
}

struct PackMeta {
    key: String,
    path: PathBuf,
    filename: String,
    mime_type: String,
}

struct RollingPackWriter {
    work_dir: PathBuf,
    kind_prefix: &'static str,
    file_prefix: &'static str,
    ext: &'static str,
    mime_type: &'static str,
    max_bytes: u64,
    packs: Vec<PackMeta>,
    current: Option<(BufWriter<File>, u64)>,
}

impl RollingPackWriter {
    fn new(
        work_dir: PathBuf,
        kind_prefix: &'static str,
        file_prefix: &'static str,
        ext: &'static str,
        mime_type: &'static str,
        max_bytes: u64,
    ) -> Self {
        Self {
            work_dir,
            kind_prefix,
            file_prefix,
            ext,
            mime_type,
            max_bytes,
            packs: Vec::new(),
            current: None,
        }
    }

    fn append(&mut self, bytes: &[u8]) -> Result<(usize, u64, u32), String> {
        let need_rotate = self
            .current
            .as_ref()
            .is_some_and(|(_, cur_len)| *cur_len > 0 && *cur_len + (bytes.len() as u64) > self.max_bytes);
        if need_rotate {
            self.flush_current()?;
        }
        if self.current.is_none() {
            let idx = self.packs.len();
            let filename = format!("{}_{:03}.{}", self.file_prefix, idx, self.ext);
            let path = self.work_dir.join(&filename);
            let file = File::create(&path)
                .map_err(|e| format!("failed creating pack {}: {e}", path.display()))?;
            self.packs.push(PackMeta {
                key: format!("{}:{idx}", self.kind_prefix),
                path,
                filename,
                mime_type: self.mime_type.to_string(),
            });
            self.current = Some((BufWriter::with_capacity(512 * 1024, file), 0));
        }
        let pack_idx = self.packs.len() - 1;
        let (writer, cur_len) = self.current.as_mut().unwrap();
        let off = *cur_len;
        writer
            .write_all(bytes)
            .map_err(|e| format!("failed writing pack bytes: {e}"))?;
        *cur_len += bytes.len() as u64;
        Ok((pack_idx, off, bytes.len() as u32))
    }

    fn flush_current(&mut self) -> Result<(), String> {
        if let Some((mut w, _)) = self.current.take() {
            w.flush()
                .map_err(|e| format!("failed flushing pack file: {e}"))?;
        }
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<PackMeta>, String> {
        self.flush_current()?;
        Ok(self.packs)
    }
}

struct ShardRecordSpec {
    shard_key: String,
    node_id: String,
    node_type: &'static str,
    name: String,
    pack_key: String,
    offset: u64,
    len: u32,
}

fn default_work_dir(dump_path: &Path) -> Result<PathBuf, String> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir_name = format!("subverse_wiki_work_{}_{:x}", std::process::id(), nanos);
    if let Some(parent) = dump_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        let candidate = parent.join(&dir_name);
        if fs::create_dir_all(&candidate).is_ok() {
            return Ok(candidate);
        }
    }
    let fallback = std::env::temp_dir().join(&dir_name);
    fs::create_dir_all(&fallback)
        .map_err(|e| format!("failed creating wikipedia work_dir {}: {e}", fallback.display()))?;
    Ok(fallback)
}

fn collect_title_prefixes(title: &str) -> Vec<String> {
    let tokens = normalize_tokens(title);
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for tok in tokens.into_iter().take(8) {
        let bytes = tok.as_bytes();
        let max_k = bytes.len().min(3);
        for k in 1..=max_k {
            if let Ok(pfx) = std::str::from_utf8(&bytes[..k]) {
                if seen.insert(pfx.to_string()) {
                    out.push(pfx.to_string());
                }
            }
        }
    }
    out
}

pub fn prepare_wikipedia_dataset(cfg: &WikipediaConfig) -> Result<Item, String> {
    if !cfg.dump_path.is_file() {
        return Err(format!(
            "Wikipedia dump not found: {}",
            cfg.dump_path.display()
        ));
    }

    let work_dir = match &cfg.work_dir {
        Some(wd) => {
            fs::create_dir_all(wd)
                .map_err(|e| format!("failed creating work_dir {}: {e}", wd.display()))?;
            wd.clone()
        }
        None => default_work_dir(&cfg.dump_path)?,
    };

    let t_start = Instant::now();
    let num_shards = cfg.title_shards.max(1);
    let spill_dir = work_dir.join("spill");
    fs::create_dir_all(&spill_dir)
        .map_err(|e| format!("failed creating spill dir: {e}"))?;
    let mut exact_spills: Vec<BufWriter<File>> = Vec::with_capacity(num_shards);
    let mut exact_spill_paths: Vec<PathBuf> = Vec::with_capacity(num_shards);
    for s in 0..num_shards {
        let p = spill_dir.join(format!("exact_{s}.bin"));
        let f = File::create(&p)
            .map_err(|e| format!("failed creating spill {}: {e}", p.display()))?;
        exact_spills.push(BufWriter::with_capacity(64 * 1024, f));
        exact_spill_paths.push(p);
    }

    let mut article_packs = RollingPackWriter::new(
        work_dir.clone(),
        "pack",
        "wiki_articles",
        "mdpack",
        "text/markdown",
        cfg.pack_max_bytes,
    );
    let mut prefix_heaps: HashMap<String, BinaryHeap<Reverse<SearchPosting>>> = HashMap::new();
    let mut article_count: usize = 0;
    let mut redirect_count: usize = 0;
    let mut total_pages: usize = 0;
    let mut last_log = Instant::now();

    let (batch_tx, batch_rx) = flume::bounded::<Vec<ConvertedPage>>(cfg.threads * 4);
    let dump_path = cfg.dump_path.clone();
    let limit = cfg.limit;
    let threads = cfg.threads;

    let offsets_opt = match &cfg.index_path {
        Some(ip) if ip.is_file() => Some(load_multistream_offsets(ip)?),
        Some(ip) => {
            return Err(format!("Wikipedia multistream index not found: {}", ip.display()));
        }
        None => None,
    };

    let file_len = fs::metadata(&dump_path)
        .map_err(|e| format!("failed statting {}: {e}", dump_path.display()))?
        .len();

    let producer_res: Arc<std::sync::Mutex<Result<(), String>>> =
        Arc::new(std::sync::Mutex::new(Ok(())));
    let producer_res_bg = Arc::clone(&producer_res);

    let producer_handle = std::thread::spawn(move || {
        let produced_pages = AtomicUsize::new(0);
        let run_result: Result<(), String> = if let Some(offsets) = offsets_opt {
            let next_block = AtomicUsize::new(0);
            let num_blocks = offsets.len();
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(threads);
                for _ in 0..threads {
                    handles.push(scope.spawn(|| -> Result<(), String> {
                        let mut file = File::open(&dump_path)
                            .map_err(|e| format!("worker failed opening {}: {e}", dump_path.display()))?;
                        let mut out_batch = Vec::with_capacity(64);
                        loop {
                            if let Some(lim) = limit {
                                if produced_pages.load(Ordering::Relaxed) >= lim {
                                    break;
                                }
                            }
                            let idx = next_block.fetch_add(1, Ordering::Relaxed);
                            if idx >= num_blocks {
                                break;
                            }
                            let start_off = offsets[idx];
                            let end_off = offsets.get(idx + 1).copied().unwrap_or(file_len);
                            if start_off >= file_len || end_off <= start_off {
                                continue;
                            }
                            file.seek(SeekFrom::Start(start_off))
                                .map_err(|e| format!("seek failed at {start_off}: {e}"))?;
                            let slice_len = end_off - start_off;
                            let limited = (&mut file).take(slice_len);
                            let dec = BzDecoder::new(BufReader::with_capacity(128 * 1024, limited));
                            let mut parse_err: Option<String> = None;
                            let res = parse_pages_from_reader(dec, &mut |raw_page| {
                                if let Some(lim) = limit {
                                    if produced_pages.load(Ordering::Relaxed) >= lim {
                                        return false;
                                    }
                                }
                                if let Some(conv) = convert_wiki_page(
                                    &raw_page.title,
                                    raw_page.redirect_attr.as_deref(),
                                    &raw_page.wikitext,
                                ) {
                                    produced_pages.fetch_add(1, Ordering::Relaxed);
                                    out_batch.push(conv);
                                    if out_batch.len() >= 64 {
                                        let sending = std::mem::replace(&mut out_batch, Vec::with_capacity(64));
                                        if batch_tx.send(sending).is_err() {
                                            parse_err = Some("consumer channel closed".to_string());
                                            return false;
                                        }
                                    }
                                }
                                true
                            });
                            res?;
                            if let Some(err) = parse_err {
                                return Err(err);
                            }
                            if !out_batch.is_empty() {
                                let sending = std::mem::replace(&mut out_batch, Vec::with_capacity(64));
                                if batch_tx.send(sending).is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(())
                    }));
                }
                for h in handles {
                    match h.join() {
                        Ok(Ok(())) => {}
                        Ok(Err(e)) => return Err(e),
                        Err(_) => return Err("wikipedia worker thread panicked".to_string()),
                    }
                }
                Ok(())
            })
        } else {
            // Sequential streaming decompression -> parallel worker conversion
            let (raw_tx, raw_rx) = flume::bounded::<Vec<RawXmlPage>>(threads * 4);
            std::thread::scope(|scope| {
                let raw_tx_reader = raw_tx.clone();
                let reader_h = scope.spawn(|| -> Result<(), String> {
                    let f = File::open(&dump_path)
                        .map_err(|e| format!("failed opening {}: {e}", dump_path.display()))?;
                    let name_lower = dump_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    let dec_box: Box<dyn Read> = if name_lower.ends_with(".bz2") {
                        Box::new(MultiBzDecoder::new(BufReader::with_capacity(256 * 1024, f)))
                    } else if name_lower.ends_with(".gz") {
                        Box::new(MultiGzDecoder::new(BufReader::with_capacity(256 * 1024, f)))
                    } else {
                        Box::new(BufReader::with_capacity(256 * 1024, f))
                    };
                    let mut raw_batch = Vec::with_capacity(64);
                    parse_pages_from_reader(dec_box, &mut |raw_page| {
                        raw_batch.push(raw_page);
                        if raw_batch.len() >= 64 {
                            let sending = std::mem::replace(&mut raw_batch, Vec::with_capacity(64));
                            if raw_tx_reader.send(sending).is_err() {
                                return false;
                            }
                        }
                        true
                    })?;
                    if !raw_batch.is_empty() {
                        let _ = raw_tx_reader.send(raw_batch);
                    }
                    drop(raw_tx_reader);
                    Ok(())
                });
                drop(raw_tx);

                let mut workers = Vec::with_capacity(threads);
                let produced_ref = &produced_pages;
                for _ in 0..threads {
                    let rx_w = raw_rx.clone();
                    let tx_w = batch_tx.clone();
                    workers.push(scope.spawn(move || {
                        while let Ok(raw_batch) = rx_w.recv() {
                            let mut out = Vec::with_capacity(raw_batch.len());
                            for rp in raw_batch {
                                if let Some(lim) = limit {
                                    if produced_ref.load(Ordering::Relaxed) >= lim {
                                        return;
                                    }
                                }
                                if let Some(conv) = convert_wiki_page(
                                    &rp.title,
                                    rp.redirect_attr.as_deref(),
                                    &rp.wikitext,
                                ) {
                                    produced_ref.fetch_add(1, Ordering::Relaxed);
                                    out.push(conv);
                                }
                            }
                            if !out.is_empty() && tx_w.send(out).is_err() {
                                return;
                            }
                        }
                    }));
                }
                drop(batch_tx);
                let r_res = reader_h.join().map_err(|_| "xml reader thread panicked".to_string())?;
                for w in workers {
                    let _ = w.join();
                }
                r_res
            })
        };
        if let Err(e) = run_result {
            if let Ok(mut g) = producer_res_bg.lock() {
                if g.is_ok() {
                    *g = Err(e);
                }
            }
        }
    });

    'consume: while let Ok(batch) = batch_rx.recv() {
        for page in batch {
            if let Some(lim) = cfg.limit {
                if total_pages >= lim {
                    break 'consume;
                }
            }
            total_pages += 1;
            match &page {
                ConvertedPage::Redirect { norm_title, .. } => {
                    redirect_count += 1;
                    let bucket = exact_bucket_for_norm(norm_title, cfg.exact_buckets);
                    let shard = bucket % num_shards;
                    write_exact_spill(&mut exact_spills[shard], bucket, &page, 0, 0, 0)?;
                }
                ConvertedPage::Article {
                    title,
                    norm_title,
                    markdown,
                    summary,
                    reading_time_mins,
                    search_text_lower,
                    importance,
                } => {
                    article_count += 1;
                    let (pack_idx, offset, len) = article_packs.append(markdown.as_bytes())?;
                    let bucket = exact_bucket_for_norm(norm_title, cfg.exact_buckets);
                    let shard = bucket % num_shards;
                    write_exact_spill(
                        &mut exact_spills[shard],
                        bucket,
                        &page,
                        pack_idx as u32,
                        offset,
                        len,
                    )?;

                    for pfx in collect_title_prefixes(title) {
                        let posting = SearchPosting {
                            importance: *importance,
                            rev_title_len: -(title.len() as i32),
                            title: title.clone(),
                            search_lower: search_text_lower.clone(),
                            pack_idx: pack_idx as u32,
                            offset,
                            len,
                            mins: *reading_time_mins,
                            summary: summary.clone(),
                        };
                        let heap = prefix_heaps.entry(pfx).or_default();
                        if heap.len() < cfg.max_prefix_results {
                            heap.push(Reverse(posting));
                        } else if let Some(min_top) = heap.peek() {
                            if posting > min_top.0 {
                                heap.pop();
                                heap.push(Reverse(posting));
                            }
                        }
                    }
                }
            }
            if total_pages % 100_000 == 0 || last_log.elapsed().as_secs() >= 15 {
                eprintln!(
                    "[wikipedia] processed {total_pages} pages ({article_count} articles, {redirect_count} redirects) in {:.1}s",
                    t_start.elapsed().as_secs_f64()
                );
                last_log = Instant::now();
            }
        }
    }

    drop(batch_rx);
    let join_res = producer_handle.join();
    if let Ok(g) = producer_res.lock() {
        if let Err(ref e) = *g {
            if cfg.limit.is_none() || total_pages == 0 {
                let _ = fs::remove_dir_all(&work_dir);
                return Err(e.clone());
            }
        }
    }
    if join_res.is_err() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("wikipedia producer worker thread panicked during XML extraction".to_string());
    }
    if total_pages == 0 && cfg.limit.is_none() {
        let _ = fs::remove_dir_all(&work_dir);
        return Err("wikipedia-prepare extracted 0 pages from dump".to_string());
    }

    for w in &mut exact_spills {
        w.flush()
            .map_err(|e| format!("failed flushing exact spill: {e}"))?;
    }
    drop(exact_spills);

    let mut all_packs = article_packs.finish()?;
    let mut exact_packs = RollingPackWriter::new(
        work_dir.clone(),
        "exact",
        "wiki_exact",
        "idxpack",
        "application/json",
        cfg.pack_max_bytes,
    );
    let mut descriptor_records: Vec<ShardRecordSpec> = Vec::with_capacity(75_000);

    for (s_idx, sp_path) in exact_spill_paths.iter().enumerate() {
        let shard_name = format!("title_{s_idx}");
        let buckets = read_exact_spill_buckets(sp_path)?;
        let _ = fs::remove_file(sp_path);
        let mut sorted_buckets: Vec<(usize, HashMap<String, ExactEntry>)> =
            buckets.into_iter().collect();
        sorted_buckets.sort_unstable_by_key(|(b, _)| *b);
        for (bucket, entries) in sorted_buckets {
            let mut obj = JsonMap::with_capacity(entries.len());
            for (norm_t, entry) in entries {
                let val = match entry {
                    ExactEntry::Redirect { target } => {
                        let mut m = JsonMap::with_capacity(1);
                        m.insert("r".to_string(), JsonValue::String(target));
                        JsonValue::Object(m)
                    }
                    ExactEntry::Article {
                        title,
                        pack_idx,
                        offset,
                        len,
                        mins,
                        summary,
                    } => {
                        let mut m = JsonMap::with_capacity(6);
                        m.insert("t".to_string(), JsonValue::String(title));
                        m.insert("p".to_string(), JsonValue::from(pack_idx));
                        m.insert("o".to_string(), JsonValue::from(offset));
                        m.insert("l".to_string(), JsonValue::from(len));
                        m.insert("m".to_string(), JsonValue::from(mins));
                        m.insert("s".to_string(), JsonValue::String(summary));
                        JsonValue::Object(m)
                    }
                };
                obj.insert(norm_t, val);
            }
            let json_bytes = serde_json::to_vec(&JsonValue::Object(obj))
                .map_err(|e| format!("failed serializing exact bucket json: {e}"))?;
            let (ep_idx, offset, len) = exact_packs.append(&json_bytes)?;
            descriptor_records.push(ShardRecordSpec {
                shard_key: shard_name.clone(),
                node_id: format!("wiki:exact:{bucket}"),
                node_type: "WikiExactBucket",
                name: format!("Exact bucket {bucket}"),
                pack_key: format!("exact:{ep_idx}"),
                offset,
                len,
            });
        }
    }
    let _ = fs::remove_dir_all(&spill_dir);
    all_packs.extend(exact_packs.finish()?);

    let mut search_packs = RollingPackWriter::new(
        work_dir.clone(),
        "search",
        "wiki_search",
        "idxpack",
        "application/json",
        cfg.pack_max_bytes,
    );
    let mut sorted_pfxs: Vec<(String, BinaryHeap<Reverse<SearchPosting>>)> =
        prefix_heaps.into_iter().collect();
    sorted_pfxs.sort_by(|(a, _), (b, _)| a.cmp(b));
    for (pfx, heap) in sorted_pfxs {
        let shard_idx = search_shard_for_prefix(&pfx, num_shards);
        let shard_name = format!("title_{shard_idx}");
        let mut items: Vec<SearchPosting> = heap.into_iter().map(|r| r.0).collect();
        items.sort_by(|a, b| b.cmp(a));
        let json_items: Vec<SearchPostingJson<'_>> = items
            .iter()
            .map(|it| SearchPostingJson {
                t: it.title.as_str(),
                k: it.search_lower.as_str(),
                p: it.pack_idx,
                o: it.offset,
                l: it.len,
                m: it.mins,
                s: it.summary.as_str(),
            })
            .collect();
        let json_bytes = serde_json::to_vec(&json_items)
            .map_err(|e| format!("failed serializing search prefix json: {e}"))?;
        let (sp_idx, offset, len) = search_packs.append(&json_bytes)?;
        descriptor_records.push(ShardRecordSpec {
            shard_key: shard_name,
            node_id: format!("wiki:pfx:{pfx}"),
            node_type: "WikiSearchPrefix",
            name: pfx,
            pack_key: format!("search:{sp_idx}"),
            offset,
            len,
        });
    }
    all_packs.extend(search_packs.finish()?);

    let pack_count = all_packs.len();
    let record_count = descriptor_records.len();
    eprintln!(
        "[wikipedia] prepared {article_count} articles, {redirect_count} redirects, {pack_count} CAS pack(s), {record_count} shard descriptors in {:.1}s",
        t_start.elapsed().as_secs_f64()
    );

    let pack_items: List = all_packs
        .into_iter()
        .map(|pm| {
            assoc::Association::derive_iter([
                (fit!("key"), pm.key.fit()),
                (fit!("path"), pm.path.to_string_lossy().into_owned().fit()),
                (fit!("filename"), pm.filename.fit()),
                (fit!("mime_type"), pm.mime_type.fit()),
            ])
            .fit()
        })
        .collect();

    let (tx, handoff) = make_bounded_handoff(256);
    std::thread::spawn(move || {
        for rec in descriptor_records {
            let record_item = assoc::Association::derive_iter([
                (fit!("id"), rec.node_id.fit()),
                (fit!("type"), key_item_from_str(rec.node_type).fit()),
                (fit!("name"), rec.name.fit()),
                (fit!("pack_key"), rec.pack_key.fit()),
                (fit!("offset"), Item::Int(rec.offset as i64)),
                (fit!("len"), Item::Int(rec.len as i64)),
            ])
            .fit();
            let env = wrap_shard_record(&rec.shard_key, record_item);
            if tx.send(env).is_err() {
                break;
            }
        }
        drop(tx);
    });

    Ok(assoc::Association::derive_iter([
        (fit!("type"), fit!("WikipediaPrepare")),
        (fit!("packs"), Item::List(Box::new(pack_items))),
        (fit!("records"), Item::Handoff(Box::new(handoff))),
        (
            fit!("work_dir"),
            work_dir.to_string_lossy().into_owned().fit(),
        ),
        (fit!("title_shards"), Item::Int(num_shards as i64)),
        (fit!("exact_buckets"), Item::Int(cfg.exact_buckets as i64)),
        (fit!("article_count"), Item::Int(article_count as i64)),
        (fit!("redirect_count"), Item::Int(redirect_count as i64)),
    ])
    .fit())
}

fn axiom_wikipedia_prepare(
    env: &mut kcats::types::container::environment::Environment,
) -> StepResult {
    let Some(opts_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "wikipedia-prepare",
            Vec::new(),
            "stack underflow: wikipedia-prepare expects path or options association",
        );
        return StepResult::Done;
    };
    let cfg = match parse_wikipedia_config(&opts_item) {
        Ok(c) => c,
        Err(msg) => {
            axiom_record_err(env, "wikipedia-prepare", vec![opts_item], &msg);
            return StepResult::Done;
        }
    };
    match prepare_wikipedia_dataset(&cfg) {
        Ok(res_item) => env.stack.push_front(res_item),
        Err(msg) => axiom_record_err(env, "wikipedia-prepare", vec![opts_item], &msg),
    }
    StepResult::Done
}

pub static AXIOM_WIKIPEDIA_PREPARE: Builtin = Builtin {
    f: &axiom_wikipedia_prepare,
    name: "wikipedia-prepare",
};

fn axiom_wikipedia_cleanup(
    env: &mut kcats::types::container::environment::Environment,
) -> StepResult {
    let Some(path_item) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "wikipedia-cleanup",
            Vec::new(),
            "stack underflow: wikipedia-cleanup expects work_dir path string",
        );
        return StepResult::Done;
    };
    let Some(path_str) = item_as_str(&path_item) else {
        axiom_record_err(
            env,
            "wikipedia-cleanup",
            vec![path_item],
            "wikipedia-cleanup expects a work_dir string path",
        );
        return StepResult::Done;
    };
    let path = Path::new(&path_str);
    let is_safe_work_dir = path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.starts_with("subverse_wiki_work_"));
    if !is_safe_work_dir {
        axiom_record_err(
            env,
            "wikipedia-cleanup",
            vec![path_item],
            "refusing to remove directory whose basename does not start with 'subverse_wiki_work_'",
        );
        return StepResult::Done;
    }
    if path.exists() {
        if let Err(e) = fs::remove_dir_all(path) {
            axiom_record_err(
                env,
                "wikipedia-cleanup",
                vec![path_item],
                &format!("failed removing work_dir {}: {e}", path.display()),
            );
            return StepResult::Done;
        }
    }
    env.stack.push_front(fit!("✅"));
    StepResult::Done
}

pub static AXIOM_WIKIPEDIA_CLEANUP: Builtin = Builtin {
    f: &axiom_wikipedia_cleanup,
    name: "wikipedia-cleanup",
};

#[cfg(test)]
mod tests {
    use super::*;
    use bzip2::write::BzEncoder;
    use bzip2::Compression as BzCompression;

    #[test]
    fn title_normalization_and_encoding_round_trip() {
        assert_eq!(
            encode_wiki_link_target("Rust (programming language)"),
            "Rust_%28programming_language%29"
        );
        assert_eq!(
            encode_wiki_link_target("Albert Einstein#General relativity"),
            "Albert_Einstein#general-relativity"
        );
        assert_eq!(
            normalize_wiki_title("subverse:wiki:Rust_%28programming_language%29#Syntax"),
            "rust (programming language)"
        );
        // Preserves non-ASCII UTF-8 bytes without Unicode case folding
        assert_eq!(
            normalize_wiki_title("wiki:%C3%89variste_Galois"),
            "Évariste galois"
        );
    }

    #[test]
    fn wikitext_to_markdown_handles_infobox_links_nested_files_refs_and_redirects() {
        assert_eq!(
            parse_redirect_target("#REDIRECT [[United States]]"),
            Some("United States".to_string())
        );
        assert_eq!(
            parse_redirect_target("  #redirect [[Albert Einstein#Early life|Einstein]]"),
            Some("Albert Einstein#Early life".to_string())
        );

        let wikitext = r#"{{Short description|German-born theoretical physicist (1879–1955)}}
{{Infobox scientist
| name = Albert Einstein
| image = Albert Einstein Head.jpg
| birth_date = {{birth date|1879|3|14}}
| known_for = [[General relativity]], [[Special relativity]]
}}
<!-- Comment to ignore -->
'''Albert Einstein''' was born in [[Ulm]].<ref name="bio">{{cite web|title=Bio|url=https://example.com}}</ref>
[[File:Einstein_patent.jpg|thumb|Einstein worked in [[Bern]] at the [[Swiss Federal Institute of Intellectual Property|patent office]].]]
He developed [[General relativity]] and [[Rust (programming language)|Rust]] concepts using [[compute]]r models.

== Works ==
* ''[[Relativity: The Special and the General Theory]]''
* [https://archive.org/details/einstein Archive Copy]

== References ==
{{reflist}}

[[Category:Theoretical physicists]]
[[Category:Nobel laureates in Physics]]
"#;

        let conv = convert_wiki_page("Albert Einstein", None, wikitext).expect("article");
        let ConvertedPage::Article {
            markdown,
            summary,
            reading_time_mins,
            ..
        } = conv
        else {
            panic!("expected Article");
        };

        assert!(reading_time_mins >= 1);
        assert!(markdown.contains("> **Birth date:** 1879-03-14"), "{markdown}");
        assert!(markdown.contains("**Albert Einstein** was born in [Ulm](subverse:wiki:Ulm)."), "{markdown}");
        assert!(!markdown.contains("Einstein_patent.jpg"), "File link must be stripped: {markdown}");
        assert!(!markdown.contains("]]"), "Nested file caption brackets must not leak: {markdown}");
        assert!(!markdown.contains("cite web"), "Citation template must be stripped: {markdown}");
        assert!(markdown.contains("[Rust](subverse:wiki:Rust_%28programming_language%29)"), "{markdown}");
        assert!(markdown.contains("[computer](subverse:wiki:compute)"), "{markdown}");
        assert!(markdown.contains("## Works"), "{markdown}");
        assert!(!markdown.contains("## References"), "Empty References section should prune: {markdown}");
        assert!(markdown.contains("**Categories:** Theoretical physicists · Nobel laureates in Physics"), "{markdown}");
        assert!(summary.contains("German-born theoretical physicist"), "{summary}");
    }

    #[test]
    fn multistream_parallel_prepare_extracts_articles_and_redirects() {
        let dir = std::env::temp_dir().join(format!(
            "subverse_wiki_unit_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        let dump_path = dir.join("enwiki-test-pages-articles-multistream.xml.bz2");
        let index_path = dir.join("enwiki-test-pages-articles-multistream-index.txt.bz2");

        let header = br#"<mediawiki xmlns="http://www.mediawiki.org/xml/export-0.11/"><siteinfo><sitename>Wikipedia</sitename></siteinfo>"#;
        let stream1 = br#"<page><title>Albert Einstein</title><ns>0</ns><id>1</id><revision><text>'''Einstein''' formulated [[General relativity]].</text></revision></page><page><title>Talk:Albert Einstein</title><ns>1</ns><id>2</id><revision><text>Ignored talk page</text></revision></page>"#;
        let stream2 = br#"<page><title>USA</title><ns>0</ns><id>3</id><redirect title="United States" /><revision><text>#REDIRECT [[United States]]</text></revision></page><page><title>United States</title><ns>0</ns><id>4</id><revision><text>The '''United States''' is a country.</text></revision></page></mediawiki>"#;

        let mut dump_bytes = Vec::new();
        {
            let mut e = BzEncoder::new(&mut dump_bytes, BzCompression::fast());
            e.write_all(header).unwrap();
            e.finish().unwrap();
        }
        let off1 = dump_bytes.len();
        {
            let mut e = BzEncoder::new(&mut dump_bytes, BzCompression::fast());
            e.write_all(stream1).unwrap();
            e.finish().unwrap();
        }
        let off2 = dump_bytes.len();
        {
            let mut e = BzEncoder::new(&mut dump_bytes, BzCompression::fast());
            e.write_all(stream2).unwrap();
            e.finish().unwrap();
        }
        fs::write(&dump_path, &dump_bytes).unwrap();

        let index_txt = format!(
            "{off1}:1:Albert Einstein\n{off1}:2:Talk:Albert Einstein\n{off2}:3:USA\n{off2}:4:United States\n"
        );
        let mut idx_bytes = Vec::new();
        {
            let mut e = BzEncoder::new(&mut idx_bytes, BzCompression::fast());
            e.write_all(index_txt.as_bytes()).unwrap();
            e.finish().unwrap();
        }
        fs::write(&index_path, &idx_bytes).unwrap();

        let cfg = WikipediaConfig {
            dump_path: dump_path.clone(),
            index_path: auto_detect_multistream_index(&dump_path),
            work_dir: Some(dir.join("subverse_wiki_work_test")),
            limit: None,
            title_shards: 4,
            exact_buckets: 16,
            pack_max_bytes: 1024 * 1024,
            max_prefix_results: 50,
            threads: 2,
        };
        let res = prepare_wikipedia_dataset(&cfg).expect("prepare_wikipedia_dataset");
        let entries = extract_assoc_entries(&res).unwrap();
        assert_eq!(entries.get("article_count"), Some(&Item::Int(2)));
        assert_eq!(entries.get("redirect_count"), Some(&Item::Int(1)));

        let Some(Item::Handoff(pipe)) = entries.get("records").cloned() else {
            panic!("expected records handoff");
        };
        let mut count = 0;
        while let Some(item) = pipe.receiver.as_ref().unwrap().recv().ok() {
            if !kcats::axiom::is_truthy(&item) {
                break;
            }
            count += 1;
        }
        assert!(count >= 4, "expected bucket + prefix descriptor records, got {count}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn utf8_multibyte_boundaries_in_titles_redirects_tags_entities_and_unclosed_tables() {
        // Multi-byte UTF-8 chars straddling byte indices 5, 9, and 12
        for title in [
            "Chloé",
            "Évariste Galois",
            "Subv–test title",
            "Alphabétí–test",
            "–leading dash",
            "Wikí–page",
        ] {
            let norm = normalize_wiki_title(title);
            assert!(!norm.is_empty(), "title {title:?} failed to normalize");
            let encoded = encode_wiki_link_target(title);
            assert!(
                normalize_wiki_title(&encoded) == norm,
                "round-trip mismatch for {title:?}: {encoded}"
            );
        }

        // `#redirect` check against multi-byte UTF-8 around byte index 9
        assert_eq!(parse_redirect_target("Plain–article without redirect"), None);
        assert_eq!(
            parse_redirect_target("#REDIREcT [[Évariste Galois–math]]"),
            Some("Évariste Galois–math".to_string())
        );

        // `<ref>`, HTML entity tails with multi-byte chars around byte 12, and unclosed `{|` table ending in `'–'`
        let pathological = "A\u{2013}B <ref>note with \u{2013} inside</ref> &notanent\u{00ed}ty! {| class=\"wikitable\"\n|cell \u{2013}";
        let conv = convert_wiki_page("Alphabétí–test", None, pathological)
            .expect("pathological UTF-8 page should convert cleanly without panic");
        match conv {
            ConvertedPage::Article {
                title, markdown, ..
            } => {
                assert_eq!(title, "Alphabétí–test");
                assert!(markdown.contains("A–B"));
                assert!(!markdown.contains("wikitable"));
            }
            other => panic!("expected Article, got {other:?}"),
        }
    }

    #[test]
    fn xml_escaped_refs_comments_quotes_and_hatnotes_render_clean_markdown() {
        let xml_doc = br#"<mediawiki xmlns="http://www.mediawiki.org/xml/export-0.11/">
<page>
  <title>Matrix mechanics</title>
  <ns>0</ns>
  <id>42</id>
  <revision>
    <text>{{Main|General relativity}}
{{See also|Special relativity}}
The community is &quot;unusually friendly&quot; &#8211; text&amp;nbsp;here.&lt;ref name=&quot;p1&quot;&gt;Citation body&lt;/ref&gt; Another claim.&lt;ref name=&quot;p1&quot; /&gt;&lt;!-- hidden comment --&gt;
== References ==
&lt;references /&gt;</text>
  </revision>
</page>
</mediawiki>"#;

        let mut pages = Vec::new();
        parse_pages_from_reader(&xml_doc[..], &mut |p| {
            pages.push(p);
            true
        })
        .expect("parse_pages_from_reader");
        assert_eq!(pages.len(), 1);
        let p = &pages[0];
        let conv = convert_wiki_page(&p.title, p.redirect_attr.as_deref(), &p.wikitext)
            .expect("convert_wiki_page");
        match conv {
            ConvertedPage::Article { markdown, .. } => {
                assert!(
                    markdown.contains("*Main article: [General relativity](subverse:wiki:General_relativity)*"),
                    "{markdown}"
                );
                assert!(
                    markdown.contains("*See also: [Special relativity](subverse:wiki:Special_relativity)*"),
                    "{markdown}"
                );
                assert!(!markdown.contains("- Main article:"), "{markdown}");
                assert!(!markdown.contains("- See also:"), "{markdown}");
                assert!(
                    markdown.contains("\"unusually friendly\" – text here."),
                    "{markdown}"
                );
                for forbidden in [
                    "ltref",
                    "ltreferences",
                    "lt!--",
                    "quot",
                    "Citation body",
                    "hidden comment",
                    "## References",
                ] {
                    assert!(
                        !markdown.contains(forbidden),
                        "found {forbidden:?} in markdown:\n{markdown}"
                    );
                }
            }
            other => panic!("expected Article, got {other:?}"),
        }
    }
}
