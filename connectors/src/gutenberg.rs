use crate::{
    axiom_record_err, build_edge_record, extract_assoc_entries, item_as_str, item_as_usize,
    make_bounded_handoff, normalize_tokens, prefix_shard_key, wrap_shard_record,
};
use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use kcats::axiom::Builtin;
use kcats::derivation::*;
use kcats::fit;
use kcats::types::container::associative as assoc;
use kcats::types::container::List;
use kcats::types::{Item, StepResult};
use roxmltree::{Document, Node};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tar::Archive;

#[derive(Clone, Debug)]
pub struct GutenbergConfig {
    pub rdf_path: PathBuf,
    pub epub_mirror: Option<PathBuf>,
    pub limit: Option<usize>,
    pub book_buckets: usize,
    pub prefix_shards: usize,
}

impl Default for GutenbergConfig {
    fn default() -> Self {
        Self {
            rdf_path: PathBuf::new(),
            epub_mirror: None,
            limit: None,
            book_buckets: 64,
            prefix_shards: 64,
        }
    }
}

#[derive(Clone, Debug, Default)]
struct ParsedAgent {
    id: String,
    name: String,
    birthdate: Option<i64>,
    deathdate: Option<i64>,
}

fn rdf_about_attr<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    node.attribute(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "about"))
        .or_else(|| node.attribute("about"))
}

fn rdf_resource_attr<'a>(node: Node<'a, 'a>) -> Option<&'a str> {
    node.attribute(("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "resource"))
        .or_else(|| node.attribute("resource"))
}

fn slugify(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_underscore = false;
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_underscore = false;
        } else if !prev_underscore && !out.is_empty() {
            out.push('_');
            prev_underscore = true;
        }
    }
    out.trim_matches('_').to_string()
}

fn extract_agent_id(about_str: &str, name: &str) -> String {
    if let Some(tail) = about_str.rsplit('/').next() {
        if !tail.is_empty() && tail.bytes().all(|b| b.is_ascii_digit()) {
            return format!("pg:author:{tail}");
        }
    }
    let slug = slugify(name);
    if slug.is_empty() {
        format!("pg:author:{}", slugify(about_str))
    } else {
        format!("pg:author:{slug}")
    }
}

fn parse_agent_node(node: Node<'_, '_>) -> Option<ParsedAgent> {
    let about = rdf_about_attr(node).unwrap_or_default();
    let mut name = String::new();
    let mut birthdate: Option<i64> = None;
    let mut deathdate: Option<i64> = None;

    for child in node.children().filter(|c| c.is_element()) {
        match child.tag_name().name() {
            "name" => {
                if let Some(t) = child.text() {
                    let trimmed = t.trim();
                    if !trimmed.is_empty() {
                        name = trimmed.to_string();
                    }
                }
            }
            "birthdate" => {
                birthdate = child.text().and_then(|t| t.trim().parse::<i64>().ok());
            }
            "deathdate" => {
                deathdate = child.text().and_then(|t| t.trim().parse::<i64>().ok());
            }
            _ => {}
        }
    }

    if name.is_empty() {
        return None;
    }
    let id = extract_agent_id(about, &name);
    Some(ParsedAgent {
        id,
        name,
        birthdate,
        deathdate,
    })
}

fn find_descendant_text(node: Node<'_, '_>, tag_name: &str) -> Option<String> {
    for desc in node.descendants().filter(|n| n.is_element()) {
        if desc.tag_name().name() == tag_name {
            if let Some(t) = desc.text() {
                let trimmed = t.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn resolve_epub_path(mirror: &Path, ebook_num: u64) -> Option<PathBuf> {
    let id_str = ebook_num.to_string();
    let mut candidates: Vec<PathBuf> = vec![
        mirror.join(format!("pg{id_str}.epub")),
        mirror.join(format!("{id_str}.epub")),
        mirror.join(format!("pg{id_str}-images.epub")),
        mirror.join(format!("pg{id_str}-images-3.epub")),
        mirror.join(&id_str).join(format!("pg{id_str}.epub")),
        mirror.join(&id_str).join(format!("pg{id_str}-images.epub")),
        mirror
            .join(&id_str)
            .join(format!("pg{id_str}-images-3.epub")),
        mirror.join("epub").join(&id_str).join(format!("pg{id_str}.epub")),
        mirror
            .join("epub")
            .join(&id_str)
            .join(format!("pg{id_str}-images.epub")),
        mirror
            .join("cache")
            .join("epub")
            .join(&id_str)
            .join(format!("pg{id_str}.epub")),
    ];

    if id_str.len() >= 2 {
        let mut split_dir = mirror.to_path_buf();
        for ch in id_str[..id_str.len() - 1].chars() {
            split_dir.push(ch.to_string());
        }
        split_dir.push(&id_str);
        candidates.push(split_dir.join(format!("pg{id_str}.epub")));
        candidates.push(split_dir.join(format!("{id_str}-0.epub")));
        candidates.push(split_dir.join(format!("pg{id_str}-images.epub")));
    }

    candidates.into_iter().find(|p| p.is_file())
}

fn emit_rdf_xml_records(
    xml_str: &str,
    tx: &flume::Sender<Item>,
    epub_mirror: Option<&Path>,
    book_buckets: usize,
    prefix_shards: usize,
    ingested_books: &mut usize,
    limit: Option<usize>,
) -> bool {
    if let Some(lim) = limit {
        if *ingested_books >= lim {
            return false;
        }
    }

    let Ok(doc) = Document::parse(xml_str) else {
        return true;
    };

    let mut global_agents: HashMap<String, ParsedAgent> = HashMap::new();
    for node in doc.descendants().filter(|n| n.is_element()) {
        if node.tag_name().name() == "agent" {
            if let Some(about) = rdf_about_attr(node) {
                if let Some(ag) = parse_agent_node(node) {
                    global_agents.insert(about.to_string(), ag);
                }
            }
        }
    }

    let Some(ebook_node) = doc
        .descendants()
        .find(|n| n.is_element() && n.tag_name().name() == "ebook")
    else {
        return true;
    };
    let Some(about) = rdf_about_attr(ebook_node) else {
        return true;
    };
    let Some(ebook_num_str) = about.strip_prefix("ebooks/") else {
        return true;
    };
    let Ok(ebook_num) = ebook_num_str.trim().parse::<u64>() else {
        return true;
    };

    *ingested_books += 1;

    let mut title = format!("Project Gutenberg #{ebook_num}");
    let mut issued = String::new();
    let mut rights = String::new();
    let mut downloads: Option<i64> = None;
    let mut languages: Vec<String> = Vec::new();
    let mut subjects: Vec<String> = Vec::new();
    let mut creators: Vec<ParsedAgent> = Vec::new();

    for child in ebook_node.children().filter(|c| c.is_element()) {
        match child.tag_name().name() {
            "title" => {
                if let Some(t) = child.text() {
                    let clean = t.trim().replace('\n', " ");
                    if !clean.is_empty() {
                        title = clean;
                    }
                }
            }
            "issued" => {
                if let Some(t) = child.text() {
                    issued = t.trim().to_string();
                }
            }
            "rights" => {
                if let Some(t) = child.text() {
                    rights = t.trim().to_string();
                }
            }
            "downloads" => {
                downloads = child.text().and_then(|t| t.trim().parse::<i64>().ok());
            }
            "language" => {
                if let Some(lang) = find_descendant_text(child, "value")
                    .or_else(|| child.text().map(|s| s.trim().to_string()))
                {
                    if !lang.is_empty() && !languages.contains(&lang) {
                        languages.push(lang);
                    }
                }
            }
            "subject" => {
                if let Some(subj) = find_descendant_text(child, "value")
                    .or_else(|| child.text().map(|s| s.trim().to_string()))
                {
                    if !subj.is_empty() && !subjects.contains(&subj) {
                        subjects.push(subj);
                    }
                }
            }
            "creator" => {
                if let Some(agent_el) = child
                    .children()
                    .find(|n| n.is_element() && n.tag_name().name() == "agent")
                {
                    if let Some(ag) = parse_agent_node(agent_el) {
                        creators.push(ag);
                    }
                } else if let Some(res_uri) = rdf_resource_attr(child) {
                    if let Some(ag) = global_agents.get(res_uri) {
                        creators.push(ag.clone());
                    }
                }
            }
            _ => {}
        }
    }

    let bucket_key = format!("bucket_{}", ebook_num % (book_buckets.max(1) as u64));
    let book_id = format!("pg:ebook:{ebook_num}");

    let mut dedup_creators: Vec<ParsedAgent> = Vec::new();
    let mut seen_creators = HashSet::new();
    for ag in creators {
        if seen_creators.insert(ag.id.clone()) {
            dedup_creators.push(ag);
        }
    }

    let mut dedup_subjects: Vec<String> = Vec::new();
    let mut seen_subjects = HashSet::new();
    for subj in subjects {
        let slug = slugify(&subj);
        if !slug.is_empty() && seen_subjects.insert(slug) {
            dedup_subjects.push(subj);
        }
    }

    let mut book_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), book_id.clone().fit()),
        (fit!("type"), fit!("Book")),
        (fit!("name"), title.clone().fit()),
        (fit!("ebook_id"), Item::Int(ebook_num as i64)),
        (fit!("title"), title.clone().fit()),
    ];
    if !issued.is_empty() {
        book_pairs.push((fit!("issued"), issued.fit()));
    }
    if !rights.is_empty() {
        book_pairs.push((fit!("rights"), rights.fit()));
    }
    if let Some(dl) = downloads {
        book_pairs.push((fit!("downloads"), Item::Int(dl)));
    }
    if !languages.is_empty() {
        let items: List = languages.into_iter().map(|s| s.fit()).collect();
        book_pairs.push((fit!("languages"), items.fit()));
    }
    if !dedup_creators.is_empty() {
        let author_names: List = dedup_creators.iter().map(|a| a.name.clone().fit()).collect();
        book_pairs.push((fit!("authors"), author_names.fit()));
    }
    if !dedup_subjects.is_empty() {
        let subj_items: List = dedup_subjects.iter().map(|s| s.clone().fit()).collect();
        book_pairs.push((fit!("subjects"), subj_items.fit()));
    }
    let book_item: Item = assoc::Association::derive_iter(book_pairs).fit();

    if let Some(epub_path) = epub_mirror.and_then(|m| resolve_epub_path(m, ebook_num)) {
        let abs_str = epub_path.to_string_lossy().to_string();
        let fname = epub_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("book.epub")
            .to_string();
        let env_item: Item = assoc::Association::derive_iter([
            (fit!("shard"), bucket_key.clone().fit()),
            (fit!("epub_path"), abs_str.fit()),
            (fit!("mime_type"), "application/epub+zip".to_string().fit()),
            (fit!("filename"), fname.fit()),
            (fit!("record"), book_item),
        ])
        .fit();
        if tx.send(env_item).is_err() {
            return false;
        }
    } else if tx.send(wrap_shard_record(&bucket_key, book_item)).is_err() {
        return false;
    }

    for ag in &dedup_creators {
        let mut ag_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), ag.id.clone().fit()),
            (fit!("type"), fit!("Person")),
            (fit!("name"), ag.name.clone().fit()),
        ];
        if let Some(bd) = ag.birthdate {
            ag_pairs.push((fit!("birth_year"), Item::Int(bd)));
        }
        if let Some(dd) = ag.deathdate {
            ag_pairs.push((fit!("death_year"), Item::Int(dd)));
        }
        let ag_item: Item = assoc::Association::derive_iter(ag_pairs).fit();
        if tx.send(wrap_shard_record(&bucket_key, ag_item)).is_err() {
            return false;
        }
        let edge = build_edge_record(&book_id, "authored_by", &ag.id, Vec::new());
        if tx.send(wrap_shard_record(&bucket_key, edge)).is_err() {
            return false;
        }
    }

    for subj in &dedup_subjects {
        let subj_id = format!("pg:subject:{}", slugify(subj));
        let subj_item: Item = assoc::Association::derive_iter([
            (fit!("id"), subj_id.clone().fit()),
            (fit!("type"), fit!("Concept")),
            (fit!("name"), subj.clone().fit()),
        ])
        .fit();
        if tx.send(wrap_shard_record(&bucket_key, subj_item)).is_err() {
            return false;
        }
        let edge = build_edge_record(&book_id, "about", &subj_id, Vec::new());
        if tx.send(wrap_shard_record(&bucket_key, edge)).is_err() {
            return false;
        }
    }

    let mut prefix_keys: BTreeSet<String> = BTreeSet::new();
    let authors_text: String = dedup_creators
        .iter()
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join(" | ");
    let subjects_text: String = dedup_subjects.join(" | ");
    for text_field in [&title, &authors_text, &subjects_text] {
        for tok in normalize_tokens(text_field) {
            let b = tok.as_bytes();
            prefix_keys.insert(prefix_shard_key(&[b[0], b[1]], prefix_shards));
            if prefix_keys.len() >= 12 {
                break;
            }
        }
        if prefix_keys.len() >= 12 {
            break;
        }
    }

    for pk in prefix_keys {
        let idx_id = format!("pg:idx:{pk}:{ebook_num}");
        let mut idx_pairs: Vec<(assoc::KeyItem, Item)> = vec![
            (fit!("id"), idx_id.fit()),
            (fit!("type"), fit!("BookIndex")),
            (fit!("name"), title.clone().fit()),
            (fit!("ebook_id"), Item::Int(ebook_num as i64)),
            (fit!("book_id"), book_id.clone().fit()),
            (fit!("title"), title.clone().fit()),
        ];
        if !authors_text.is_empty() {
            idx_pairs.push((fit!("authors_text"), authors_text.clone().fit()));
        }
        if !subjects_text.is_empty() {
            idx_pairs.push((fit!("subjects_text"), subjects_text.clone().fit()));
        }
        if let Some(dl) = downloads {
            idx_pairs.push((fit!("downloads"), Item::Int(dl)));
        }
        let idx_item: Item = assoc::Association::derive_iter(idx_pairs).fit();
        if tx.send(wrap_shard_record(&pk, idx_item)).is_err() {
            return false;
        }
    }

    true
}

fn collect_rdf_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let entries = fs::read_dir(dir)
        .map_err(|e| format!("failed reading directory {}: {e}", dir.display()))?;
    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("dir entry error: {e}"))?;
        let p = entry.path();
        if p.is_dir() {
            collect_rdf_files(&p, out)?;
        } else if p
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("rdf"))
        {
            out.push(p);
        }
    }
    Ok(())
}

pub fn parse_gutenberg_config(opts: &Item) -> Result<GutenbergConfig, String> {
    if let Some(p) = item_as_str(opts) {
        let clean = p.trim();
        if clean.is_empty() {
            return Err("gutenberg-records expects a non-empty RDF path".to_string());
        }
        return Ok(GutenbergConfig {
            rdf_path: PathBuf::from(clean),
            ..Default::default()
        });
    }
    let Some(entries) = extract_assoc_entries(opts) else {
        return Err(
            "gutenberg-records expects an RDF path string or [[path ...] [epubs-dir ...] [limit ...] [book-buckets ...] [prefix-shards ...]] association."
                .to_string(),
        );
    };
    let path_str = entries
        .get("path")
        .or_else(|| entries.get("rdf-path"))
        .or_else(|| entries.get("rdf_path"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "gutenberg-records options require [path \"...\"]".to_string())?;
    let epub_mirror = entries
        .get("epubs-dir")
        .or_else(|| entries.get("epub-mirror"))
        .or_else(|| entries.get("epub_mirror"))
        .and_then(item_as_str)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from);
    let limit = entries.get("limit").and_then(item_as_usize);
    let book_buckets = entries
        .get("book-buckets")
        .or_else(|| entries.get("book_buckets"))
        .and_then(item_as_usize)
        .unwrap_or(64)
        .max(1);
    let prefix_shards = entries
        .get("prefix-shards")
        .or_else(|| entries.get("prefix_shards"))
        .and_then(item_as_usize)
        .unwrap_or(64)
        .max(1);
    Ok(GutenbergConfig {
        rdf_path: PathBuf::from(path_str),
        epub_mirror,
        limit,
        book_buckets,
        prefix_shards,
    })
}

/// Streams a Project Gutenberg RDF archive/directory over a bounded `Handoff(256)` pipe
/// of `[[shard ...] [record ...] (optional epub_path)]` associations (zero DB/BlobStore writes in Rust).
pub fn open_gutenberg_records_pipe(
    cfg: GutenbergConfig,
) -> Result<kcats::types::container::pipe::channel::Handoff<Item>, String> {
    if !cfg.rdf_path.exists() {
        return Err(format!(
            "Gutenberg RDF path does not exist: {}",
            cfg.rdf_path.display()
        ));
    }

    enum Source {
        DirFiles(Vec<PathBuf>),
        Archive(File, String),
    }

    let source = if cfg.rdf_path.is_dir() {
        let mut files = Vec::new();
        collect_rdf_files(&cfg.rdf_path, &mut files)?;
        files.sort();
        Source::DirFiles(files)
    } else {
        let f = File::open(&cfg.rdf_path)
            .map_err(|e| format!("failed opening {}: {e}", cfg.rdf_path.display()))?;
        let name_lower = cfg
            .rdf_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        Source::Archive(f, name_lower)
    };

    let epub_mirror = cfg.epub_mirror;
    let book_buckets = cfg.book_buckets.max(1);
    let prefix_shards = cfg.prefix_shards.max(1);
    let limit = cfg.limit;
    let (tx, pipe) = make_bounded_handoff(256);

    std::thread::Builder::new()
        .name("gutenberg-records".to_string())
        .spawn(move || {
            let mut ingested_books: usize = 0;
            match source {
                Source::DirFiles(files) => {
                    for p in files {
                        let Ok(xml_str) = fs::read_to_string(&p) else {
                            continue;
                        };
                        if !emit_rdf_xml_records(
                            &xml_str,
                            &tx,
                            epub_mirror.as_deref(),
                            book_buckets,
                            prefix_shards,
                            &mut ingested_books,
                            limit,
                        ) {
                            break;
                        }
                    }
                }
                Source::Archive(f, name_lower) => {
                    let reader_box: Box<dyn Read> =
                        if name_lower.ends_with(".bz2") || name_lower.ends_with(".tbz2") {
                            Box::new(MultiBzDecoder::new(f))
                        } else if name_lower.ends_with(".gz") || name_lower.ends_with(".tgz") {
                            Box::new(MultiGzDecoder::new(f))
                        } else {
                            Box::new(f)
                        };
                    let mut archive = Archive::new(reader_box);
                    let Ok(entries) = archive.entries() else {
                        return;
                    };
                    let mut xml_buf = String::new();
                    for entry_res in entries {
                        let Ok(mut entry) = entry_res else {
                            continue;
                        };
                        let is_rdf = entry
                            .path()
                            .ok()
                            .and_then(|p| {
                                p.extension()
                                    .and_then(|e| e.to_str())
                                    .map(|e| e.eq_ignore_ascii_case("rdf"))
                            })
                            .unwrap_or(false);
                        if !is_rdf || !entry.header().entry_type().is_file() {
                            continue;
                        }
                        xml_buf.clear();
                        if entry.read_to_string(&mut xml_buf).is_err() {
                            continue;
                        }
                        if !emit_rdf_xml_records(
                            &xml_buf,
                            &tx,
                            epub_mirror.as_deref(),
                            book_buckets,
                            prefix_shards,
                            &mut ingested_books,
                            limit,
                        ) {
                            break;
                        }
                    }
                }
            }
        })
        .map_err(|e| format!("failed spawning gutenberg reader thread: {e}"))?;

    Ok(pipe)
}

fn axiom_gutenberg_records(
    env: &mut kcats::types::container::environment::Environment,
) -> StepResult {
    let Some(opts) = env.stack.pop_front() else {
        axiom_record_err(
            env,
            "gutenberg-records",
            Vec::new(),
            "gutenberg-records requires path or options",
        );
        return StepResult::Done;
    };
    let res = parse_gutenberg_config(&opts).and_then(open_gutenberg_records_pipe);
    match res {
        Ok(pipe) => env.stack.push_front(Item::Handoff(Box::new(pipe))),
        Err(msg) => axiom_record_err(env, "gutenberg-records", vec![opts], &msg),
    }
    StepResult::Done
}

pub static AXIOM_GUTENBERG_RECORDS: Builtin = Builtin {
    f: &axiom_gutenberg_records,
    name: "gutenberg-records",
};
