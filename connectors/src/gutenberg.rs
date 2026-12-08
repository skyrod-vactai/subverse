use crate::publisher::{DatasetPublisher, PublishReport};
use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use graph_store::encode_b64;
use kcats::derivation::*;
use kcats::types::container::List;
use kcats::types::Item;
use roxmltree::{Document, Node};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use tar::Archive;

#[derive(Clone, Debug)]
pub struct GutenbergConfig {
    pub db_path: PathBuf,
    pub rdf_path: PathBuf,
    pub epub_mirror: Option<PathBuf>,
    pub seed: [u8; 32],
    pub limit: Option<usize>,
    pub full_snapshot: bool,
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

fn process_rdf_xml(
    xml_str: &str,
    publisher: &mut DatasetPublisher,
    epub_mirror: Option<&Path>,
    ingested_books: &mut usize,
    limit: Option<usize>,
) -> Result<bool, String> {
    if let Some(lim) = limit {
        if *ingested_books >= lim {
            return Ok(false);
        }
    }

    let Ok(doc) = Document::parse(xml_str) else {
        return Ok(true);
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
        return Ok(true);
    };
    let Some(about) = rdf_about_attr(ebook_node) else {
        return Ok(true);
    };
    let Some(ebook_num_str) = about.strip_prefix("ebooks/") else {
        return Ok(true);
    };
    let Ok(ebook_num) = ebook_num_str.trim().parse::<u64>() else {
        return Ok(true);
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

    let bucket_key = format!("bucket_{:02}", ebook_num % 64);
    let bucket_title = format!("Gutenberg {bucket_key}");
    let book_id = format!("pg:ebook:{ebook_num}");

    let mut book_props: Vec<(String, Item)> = vec![
        ("ebook_id".to_string(), Item::Int(ebook_num as i64)),
        ("title".to_string(), title.clone().fit()),
    ];
    if !issued.is_empty() {
        book_props.push(("issued".to_string(), issued.fit()));
    }
    if !rights.is_empty() {
        book_props.push(("rights".to_string(), rights.fit()));
    }
    if let Some(dl) = downloads {
        book_props.push(("downloads".to_string(), Item::Int(dl)));
    }
    if !languages.is_empty() {
        let items: Vec<Item> = languages.into_iter().map(|s| s.fit()).collect();
        book_props.push(("languages".to_string(), List::derive_iter(items).fit()));
    }

    publisher.upsert_node_if_changed(
        &bucket_key,
        "book_bucket",
        &bucket_title,
        &book_id,
        "Book",
        &title,
        book_props,
    )?;

    let mut seen_creators = HashSet::new();
    for ag in creators {
        if !seen_creators.insert(ag.id.clone()) {
            continue;
        }
        let mut ag_props: Vec<(String, Item)> = Vec::new();
        if let Some(bd) = ag.birthdate {
            ag_props.push(("birth_year".to_string(), Item::Int(bd)));
        }
        if let Some(dd) = ag.deathdate {
            ag_props.push(("death_year".to_string(), Item::Int(dd)));
        }
        publisher.upsert_node_if_changed(
            &bucket_key,
            "book_bucket",
            &bucket_title,
            &ag.id,
            "Person",
            &ag.name,
            ag_props,
        )?;
        publisher.upsert_edge_if_changed(
            &bucket_key,
            "book_bucket",
            &bucket_title,
            &book_id,
            "authored_by",
            &ag.id,
            Vec::new(),
        )?;
    }

    let mut seen_subjects = HashSet::new();
    for subj in subjects {
        let slug = slugify(&subj);
        if slug.is_empty() {
            continue;
        }
        let subj_id = format!("pg:subject:{slug}");
        if !seen_subjects.insert(subj_id.clone()) {
            continue;
        }
        publisher.upsert_node_if_changed(
            &bucket_key,
            "book_bucket",
            &bucket_title,
            &subj_id,
            "Concept",
            &subj,
            Vec::new(),
        )?;
        publisher.upsert_edge_if_changed(
            &bucket_key,
            "book_bucket",
            &bucket_title,
            &book_id,
            "about",
            &subj_id,
            Vec::new(),
        )?;
    }

    if let Some(mirror_dir) = epub_mirror {
        if let Some(epub_path) = resolve_epub_path(mirror_dir, ebook_num) {
            let bytes = fs::read(&epub_path)
                .map_err(|e| format!("failed reading {}: {e}", epub_path.display()))?;
            let fname = epub_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("book.epub")
                .to_string();
            let blob_ref = publisher.put_blob_bytes(
                &bytes,
                262_144,
                false,
                "application/epub+zip",
                &fname,
            )?;
            let merkle_b64 = encode_b64(&blob_ref.merkle_root);
            let sha_b64 = blob_ref
                .sha256
                .map(|s| encode_b64(&s))
                .unwrap_or_default();
            let blob_node_id = format!("blob:{merkle_b64}");

            let mut blob_props: Vec<(String, Item)> = vec![
                ("merkle_root".to_string(), merkle_b64.clone().fit()),
                ("byte_size".to_string(), Item::Int(blob_ref.byte_size as i64)),
                ("chunk_size".to_string(), Item::Int(blob_ref.chunk_size as i64)),
                ("chunk_count".to_string(), Item::Int(blob_ref.chunk_count as i64)),
                ("encrypted".to_string(), false.fit()),
                ("mime_type".to_string(), "application/epub+zip".to_string().fit()),
                ("filename".to_string(), fname.clone().fit()),
            ];
            if !sha_b64.is_empty() {
                blob_props.push(("sha256".to_string(), sha_b64.fit()));
            }

            publisher.upsert_node_if_changed(
                &bucket_key,
                "book_bucket",
                &bucket_title,
                &blob_node_id,
                "Blob",
                &fname,
                blob_props,
            )?;
            publisher.upsert_edge_if_changed(
                &bucket_key,
                "book_bucket",
                &bucket_title,
                &book_id,
                "has_blob",
                &blob_node_id,
                Vec::new(),
            )?;
        }
    }

    Ok(true)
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

/// Streams Project Gutenberg RDF catalog (`rdf-files.tar.bz2`, `.tar.gz`, `.tar`, or extracted
/// directory) plus optional `--epub-mirror` EPUB binaries into hybrid `BlobStore` + `GraphStore`.
pub fn ingest_gutenberg(cfg: &GutenbergConfig) -> Result<PublishReport, String> {
    let mut publisher =
        DatasetPublisher::open(&cfg.db_path, cfg.seed, "gutenberg", "Project Gutenberg Catalog")?;
    let mut ingested_books: usize = 0;

    if cfg.rdf_path.is_dir() {
        let mut files = Vec::new();
        collect_rdf_files(&cfg.rdf_path, &mut files)?;
        files.sort();
        for p in files {
            let xml_str = fs::read_to_string(&p)
                .map_err(|e| format!("failed reading {}: {e}", p.display()))?;
            let cont = process_rdf_xml(
                &xml_str,
                &mut publisher,
                cfg.epub_mirror.as_deref(),
                &mut ingested_books,
                cfg.limit,
            )?;
            if !cont {
                break;
            }
        }
    } else {
        let f = File::open(&cfg.rdf_path)
            .map_err(|e| format!("failed opening {}: {e}", cfg.rdf_path.display()))?;
        let name_lower = cfg
            .rdf_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let reader_box: Box<dyn Read> = if name_lower.ends_with(".bz2") || name_lower.ends_with(".tbz2") {
            Box::new(MultiBzDecoder::new(f))
        } else if name_lower.ends_with(".gz") || name_lower.ends_with(".tgz") {
            Box::new(MultiGzDecoder::new(f))
        } else {
            Box::new(f)
        };
        let mut archive = Archive::new(reader_box);
        let entries = archive
            .entries()
            .map_err(|e| format!("failed reading tar entries: {e}"))?;
        let mut xml_buf = String::new();
        for entry_res in entries {
            let mut entry = entry_res.map_err(|e| format!("tar entry read error: {e}"))?;
            let is_rdf = entry
                .path()
                .ok()
                .and_then(|p| p.extension().and_then(|e| e.to_str()).map(|e| e.eq_ignore_ascii_case("rdf")))
                .unwrap_or(false);
            if !is_rdf || !entry.header().entry_type().is_file() {
                continue;
            }
            xml_buf.clear();
            entry
                .read_to_string(&mut xml_buf)
                .map_err(|e| format!("failed reading RDF entry from archive: {e}"))?;
            let cont = process_rdf_xml(
                &xml_buf,
                &mut publisher,
                cfg.epub_mirror.as_deref(),
                &mut ingested_books,
                cfg.limit,
            )?;
            if !cont {
                break;
            }
        }
    }

    publisher.finalize_and_seal("Project Gutenberg Catalog", cfg.full_snapshot)
}
