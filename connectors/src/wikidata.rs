use crate::publisher::{
    normalize_wikidata_tokens, wikidata_prefix_shard_key, DatasetPublisher, PublishReport,
};
use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use kcats::types::container::List;
use kcats::types::Item;
use kcats::derivation::*;
use quick_xml::events::Event;
use quick_xml::reader::Reader;
use rusqlite::Connection;
use serde_json::Value;
use std::collections::{BTreeSet, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct WikidataConfig {
    pub db_path: PathBuf,
    pub dump_path: PathBuf,
    pub abstracts_path: Option<PathBuf>,
    pub seed: [u8; 32],
    pub limit: Option<usize>,
    pub full_snapshot: bool,
}

struct TempAbstractDb {
    path: PathBuf,
    conn: Connection,
}

impl TempAbstractDb {
    fn open_and_load(abstracts_path: &Path) -> Result<Self, String> {
        let mut rand_bytes = [0u8; 8];
        if let Ok(sk) = graph_store::generate_signing_key().to_bytes()[..8].try_into() {
            rand_bytes = sk;
        }
        let tmp_path = std::env::temp_dir().join(format!(
            "subverse_enwiki_abstracts_{}_{}.sqlite",
            std::process::id(),
            hex::encode(rand_bytes)
        ));
        let mut conn = Connection::open(&tmp_path)
            .map_err(|e| format!("failed creating temp abstracts db: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             CREATE TABLE abstracts (
                 title TEXT PRIMARY KEY,
                 abstract_text TEXT NOT NULL
             );",
        )
        .map_err(|e| format!("failed initializing temp abstracts schema: {e}"))?;

        let raw_file = File::open(abstracts_path)
            .map_err(|e| format!("failed opening {}: {e}", abstracts_path.display()))?;
        let name_lower = abstracts_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        let reader_box: Box<dyn Read> = if name_lower.ends_with(".gz") {
            Box::new(MultiGzDecoder::new(raw_file))
        } else if name_lower.ends_with(".bz2") {
            Box::new(MultiBzDecoder::new(raw_file))
        } else {
            Box::new(raw_file)
        };

        let mut xml = Reader::from_reader(BufReader::with_capacity(256 * 1024, reader_box));
        xml.config_mut().trim_text(true);

        let mut buf = Vec::with_capacity(4096);
        let mut in_doc = false;
        let mut field: u8 = 0; // 1 = title, 2 = abstract
        let mut cur_title = String::new();
        let mut cur_abs = String::new();
        let mut batch: Vec<(String, String)> = Vec::with_capacity(2048);

        let flush_batch = |c: &mut Connection, rows: &mut Vec<(String, String)>| -> Result<(), String> {
            if rows.is_empty() {
                return Ok(());
            }
            let tx = c
                .transaction()
                .map_err(|e| format!("abstracts tx begin failed: {e}"))?;
            {
                let mut stmt = tx
                    .prepare_cached(
                        "INSERT OR REPLACE INTO abstracts (title, abstract_text) VALUES (?1, ?2)",
                    )
                    .map_err(|e| format!("abstracts prepare failed: {e}"))?;
                for (t, a) in rows.drain(..) {
                    stmt.execute([t.as_str(), a.as_str()])
                        .map_err(|e| format!("abstracts insert failed: {e}"))?;
                }
            }
            tx.commit()
                .map_err(|e| format!("abstracts tx commit failed: {e}"))?;
            Ok(())
        };

        loop {
            match xml.read_event_into(&mut buf) {
                Ok(Event::Start(ref e)) => {
                    let tag = e.name();
                    if tag.as_ref() == b"doc" {
                        in_doc = true;
                        field = 0;
                        cur_title.clear();
                        cur_abs.clear();
                    } else if in_doc && tag.as_ref() == b"title" {
                        field = 1;
                    } else if in_doc && tag.as_ref() == b"abstract" {
                        field = 2;
                    } else {
                        field = 0;
                    }
                }
                Ok(Event::End(ref e)) => {
                    let tag = e.name();
                    if tag.as_ref() == b"doc" && in_doc {
                        in_doc = false;
                        field = 0;
                        let clean_title = cur_title
                            .trim()
                            .strip_prefix("Wikipedia: ")
                            .unwrap_or(cur_title.trim())
                            .to_string();
                        let clean_abs = cur_abs.trim().to_string();
                        if !clean_title.is_empty()
                            && !clean_abs.is_empty()
                            && !clean_abs.starts_with("#REDIRECT")
                            && !clean_abs.starts_with("REDIRECT ")
                        {
                            batch.push((clean_title, clean_abs));
                            if batch.len() >= 2000 {
                                flush_batch(&mut conn, &mut batch)?;
                            }
                        }
                    } else if tag.as_ref() == b"title" || tag.as_ref() == b"abstract" {
                        field = 0;
                    }
                }
                Ok(Event::Text(ref t)) => {
                    if field != 0 {
                        if let Ok(txt) = t.xml10_content() {
                            if field == 1 {
                                cur_title.push_str(&txt);
                            } else if field == 2 {
                                cur_abs.push_str(&txt);
                            }
                        }
                    }
                }
                Ok(Event::GeneralRef(ref r)) => {
                    if field != 0 {
                        if let Ok(txt) = r.xml10_content() {
                            if field == 1 {
                                cur_title.push_str(&txt);
                            } else if field == 2 {
                                cur_abs.push_str(&txt);
                            }
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Err(e) => {
                    let _ = fs::remove_file(&tmp_path);
                    return Err(format!(
                        "failed parsing abstracts XML at {}: {e}",
                        abstracts_path.display()
                    ));
                }
                _ => {}
            }
            buf.clear();
        }
        flush_batch(&mut conn, &mut batch)?;
        Ok(Self {
            path: tmp_path,
            conn,
        })
    }

    fn lookup(&self, wikipedia_title: &str) -> Option<String> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT abstract_text FROM abstracts WHERE title = ?1 LIMIT 1")
            .ok()?;
        stmt.query_row([wikipedia_title], |r| r.get::<_, String>(0))
            .ok()
    }
}

impl Drop for TempAbstractDb {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn parse_qid_num(id: &str) -> Option<u64> {
    let digits = id.strip_prefix('Q')?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()
}

fn map_p31_to_node_type(p31_qids: &[String]) -> &'static str {
    for q in p31_qids {
        match q.as_str() {
            "Q5" => return "Person",
            "Q515" | "Q1549591" | "Q3957" | "Q532" => return "City",
            "Q35657" | "Q10864048" | "Q34876" => return "StateProvince",
            "Q6256" | "Q3624078" => return "Country",
            "Q43229" | "Q4830453" | "Q3918" | "Q783794" => return "Organization",
            "Q571" | "Q7725634" | "Q47461344" => return "Book",
            "Q82794" | "Q2221906" | "Q618123" | "Q8502" | "Q4022" => return "Place",
            _ => {}
        }
    }
    "Entity"
}

fn map_claim_property_to_relation(prop: &str) -> Option<&'static str> {
    match prop {
        "P31" => Some("instance_of"),
        "P279" => Some("subclass_of"),
        "P361" | "P131" | "P17" => Some("part_of"),
        "P463" | "P108" => Some("member_of"),
        "P22" | "P25" => Some("child_of"),
        "P26" => Some("spouse_of"),
        "P50" => Some("authored_by"),
        "P2860" => Some("cites"),
        "P136" => Some("has_genre"),
        "P800" => Some("notable_work"),
        "P19" => Some("place_of_birth"),
        "P20" => Some("place_of_death"),
        "P27" => Some("country_of_citizenship"),
        "P106" => Some("occupation"),
        "P69" => Some("educated_at"),
        "P123" => Some("publisher"),
        "P495" => Some("country_of_origin"),
        _ => None,
    }
}

fn extract_entity_id_claims(claims: &Value, prop: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(arr) = claims.get(prop).and_then(|v| v.as_array()) else {
        return out;
    };
    for st in arr {
        let Some(snak) = st.get("mainsnak") else {
            continue;
        };
        if snak.get("snaktype").and_then(|v| v.as_str()) != Some("value") {
            continue;
        }
        if let Some(qid) = snak
            .get("datavalue")
            .and_then(|dv| dv.get("value"))
            .and_then(|val| val.get("id"))
            .and_then(|idv| idv.as_str())
        {
            out.push(qid.to_string());
        }
    }
    out
}

fn extract_string_claims(claims: &Value, prop: &str) -> Vec<String> {
    let mut out = Vec::new();
    let Some(arr) = claims.get(prop).and_then(|v| v.as_array()) else {
        return out;
    };
    for st in arr {
        let Some(snak) = st.get("mainsnak") else {
            continue;
        };
        if snak.get("snaktype").and_then(|v| v.as_str()) != Some("value") {
            continue;
        }
        if let Some(s) = snak
            .get("datavalue")
            .and_then(|dv| dv.get("value"))
            .and_then(|val| val.as_str())
        {
            let trimmed = s.trim();
            if !trimmed.is_empty() {
                out.push(trimmed.to_string());
            }
        }
    }
    out
}

fn extract_time_claim(claims: &Value, prop: &str) -> Option<String> {
    let arr = claims.get(prop).and_then(|v| v.as_array())?;
    for st in arr {
        let Some(snak) = st.get("mainsnak") else {
            continue;
        };
        if snak.get("snaktype").and_then(|v| v.as_str()) != Some("value") {
            continue;
        }
        if let Some(t) = snak
            .get("datavalue")
            .and_then(|dv| dv.get("value"))
            .and_then(|val| val.get("time"))
            .and_then(|tv| tv.as_str())
        {
            let trimmed = t.trim().trim_start_matches('+');
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Streams a Wikidata `.json.bz2` / `.json.gz` / `.json` dump in O(1) memory, filters to
/// English-Wikipedia entities, shards uniformly into 1,024 Q-ID buckets + 256 prefix shards,
/// and publishes idempotent incremental diffs into `GraphStore`.
pub fn ingest_wikidata(cfg: &WikidataConfig) -> Result<PublishReport, String> {
    let abstracts_db = match &cfg.abstracts_path {
        Some(p) => Some(TempAbstractDb::open_and_load(p)?),
        None => None,
    };

    let mut publisher =
        DatasetPublisher::open(&cfg.db_path, cfg.seed, "wikidata", "Wikidata English Catalog")?;

    let dump_file = File::open(&cfg.dump_path)
        .map_err(|e| format!("failed opening dump {}: {e}", cfg.dump_path.display()))?;
    let name_lower = cfg
        .dump_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let reader_box: Box<dyn Read> = if name_lower.ends_with(".bz2") {
        Box::new(MultiBzDecoder::new(dump_file))
    } else if name_lower.ends_with(".gz") {
        Box::new(MultiGzDecoder::new(dump_file))
    } else {
        Box::new(dump_file)
    };
    let mut reader = BufReader::with_capacity(256 * 1024, reader_box);
    let mut line_buf = String::with_capacity(16 * 1024);
    let mut kept_entities: usize = 0;

    loop {
        line_buf.clear();
        let n = reader
            .read_line(&mut line_buf)
            .map_err(|e| format!("error reading Wikidata dump: {e}"))?;
        if n == 0 {
            break;
        }
        let mut trimmed = line_buf.trim();
        if trimmed.is_empty() || trimmed == "[" || trimmed == "]" {
            continue;
        }
        if let Some(stripped) = trimmed.strip_suffix(',') {
            trimmed = stripped.trim();
        }
        if !trimmed.starts_with('{') {
            continue;
        }

        let entity: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(_) => continue,
        };
        if entity.get("type").and_then(|v| v.as_str()) != Some("item") {
            continue;
        }
        let Some(qid) = entity.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(q_num) = parse_qid_num(qid) else {
            continue;
        };

        let Some(enwiki_title) = entity
            .get("sitelinks")
            .and_then(|s| s.get("enwiki"))
            .and_then(|ew| ew.get("title"))
            .and_then(|t| t.as_str())
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            continue;
        };

        if let Some(lim) = cfg.limit {
            if kept_entities >= lim {
                break;
            }
        }
        kept_entities += 1;

        let sitelink_count = entity
            .get("sitelinks")
            .and_then(|s| s.as_object())
            .map(|m| m.len() as i64)
            .unwrap_or(1);

        let label = entity
            .get("labels")
            .and_then(|l| l.get("en"))
            .and_then(|e| e.get("value"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(enwiki_title)
            .to_string();

        let description = entity
            .get("descriptions")
            .and_then(|d| d.get("en"))
            .and_then(|e| e.get("value"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .unwrap_or_default()
            .to_string();

        let aliases: Vec<String> = entity
            .get("aliases")
            .and_then(|a| a.get("en"))
            .and_then(|arr| arr.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|it| it.get("value").and_then(|v| v.as_str()))
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string)
                    .collect()
            })
            .unwrap_or_default();

        let claims = entity.get("claims").unwrap_or(&Value::Null);
        let p31_qids = extract_entity_id_claims(claims, "P31");
        let node_type = map_p31_to_node_type(&p31_qids);
        let entity_id = format!("wikidata:{qid}");
        let bucket_key = format!("bucket_{:04}", q_num % 1024);
        let bucket_title = format!("Wikidata {bucket_key}");

        let mut node_props: Vec<(String, Item)> = vec![
            ("qid".to_string(), qid.to_string().fit()),
            ("wikipedia_title".to_string(), enwiki_title.to_string().fit()),
            ("sitelink_count".to_string(), Item::Int(sitelink_count)),
        ];
        if !description.is_empty() {
            node_props.push(("description".to_string(), description.clone().fit()));
        }
        if !aliases.is_empty() {
            let alias_items: Vec<Item> = aliases.iter().map(|s| s.clone().fit()).collect();
            node_props.push(("aliases".to_string(), List::derive_iter(alias_items).fit()));
        }
        if let Some(ref abs_db) = abstracts_db {
            if let Some(abs_txt) = abs_db.lookup(enwiki_title) {
                node_props.push(("abstract_text".to_string(), abs_txt.fit()));
            }
        }
        if let Some(bdate) = extract_time_claim(claims, "P569") {
            node_props.push(("birth_date".to_string(), bdate.fit()));
        }
        if let Some(ddate) = extract_time_claim(claims, "P570") {
            node_props.push(("death_date".to_string(), ddate.fit()));
        }
        if let Some(pdate) = extract_time_claim(claims, "P577") {
            node_props.push(("publication_date".to_string(), pdate.fit()));
        }

        let pg_ebooks = extract_string_claims(claims, "P2034");
        if let Some(first_ebook) = pg_ebooks.first() {
            node_props.push(("gutenberg_ebook_id".to_string(), first_ebook.clone().fit()));
        }
        let pg_authors = extract_string_claims(claims, "P1938");
        if let Some(first_author) = pg_authors.first() {
            node_props.push(("gutenberg_author_id".to_string(), first_author.clone().fit()));
        }
        let isbns = extract_string_claims(claims, "P212");
        if let Some(first_isbn) = isbns.first() {
            node_props.push(("isbn_13".to_string(), first_isbn.clone().fit()));
        }

        publisher.upsert_node_if_changed(
            &bucket_key,
            "entity_bucket",
            &bucket_title,
            &entity_id,
            node_type,
            &label,
            node_props,
        )?;

        if let Some(claims_obj) = claims.as_object() {
            let mut emitted_edges: HashSet<(String, String)> = HashSet::new();
            for (prop, _arr) in claims_obj {
                let Some(rel) = map_claim_property_to_relation(prop.as_str()) else {
                    continue;
                };
                for target_qid in extract_entity_id_claims(claims, prop.as_str()) {
                    let dst = format!("wikidata:{target_qid}");
                    if emitted_edges.insert((rel.to_string(), dst.clone())) {
                        publisher.upsert_edge_if_changed(
                            &bucket_key,
                            "entity_bucket",
                            &bucket_title,
                            &entity_id,
                            rel,
                            &dst,
                            vec![("property".to_string(), prop.clone().fit())],
                        )?;
                    }
                }
            }
        }

        for pg_id in pg_ebooks {
            let dst = format!("pg:ebook:{pg_id}");
            publisher.upsert_edge_if_changed(
                &bucket_key,
                "entity_bucket",
                &bucket_title,
                &entity_id,
                "same_entity_as",
                &dst,
                vec![("property".to_string(), "P2034".to_string().fit())],
            )?;
        }
        for pg_aid in pg_authors {
            let dst = format!("pg:author:{pg_aid}");
            publisher.upsert_edge_if_changed(
                &bucket_key,
                "entity_bucket",
                &bucket_title,
                &entity_id,
                "same_entity_as",
                &dst,
                vec![("property".to_string(), "P1938".to_string().fit())],
            )?;
        }

        // Index tokens into up to 8 uniform 2-char FNV-1a prefix shards
        let mut prefix_keys: BTreeSet<String> = BTreeSet::new();
        for tok in normalize_wikidata_tokens(&label) {
            let b = tok.as_bytes();
            prefix_keys.insert(wikidata_prefix_shard_key(&[b[0], b[1]]));
            if prefix_keys.len() >= 8 {
                break;
            }
        }
        if prefix_keys.len() < 8 {
            for al in &aliases {
                for tok in normalize_wikidata_tokens(al) {
                    let b = tok.as_bytes();
                    prefix_keys.insert(wikidata_prefix_shard_key(&[b[0], b[1]]));
                    if prefix_keys.len() >= 8 {
                        break;
                    }
                }
                if prefix_keys.len() >= 8 {
                    break;
                }
            }
        }

        let aliases_text = aliases.join(" | ");
        for pk in prefix_keys {
            let idx_id = format!("wikidata:idx:{pk}:{qid}");
            let pk_title = format!("Wikidata {pk}");
            let mut idx_props: Vec<(String, Item)> = vec![
                ("qid".to_string(), qid.to_string().fit()),
                ("entity_id".to_string(), entity_id.clone().fit()),
                ("q_num".to_string(), Item::Int(q_num as i64)),
                ("entity_type".to_string(), node_type.to_string().fit()),
                ("sitelink_count".to_string(), Item::Int(sitelink_count)),
            ];
            if !description.is_empty() {
                idx_props.push(("description".to_string(), description.clone().fit()));
            }
            if !aliases_text.is_empty() {
                idx_props.push(("aliases_text".to_string(), aliases_text.clone().fit()));
            }
            publisher.upsert_node_if_changed(
                &pk,
                "prefix_index",
                &pk_title,
                &idx_id,
                "EntityIndex",
                &label,
                idx_props,
            )?;
        }
    }

    publisher.finalize_and_seal("Wikidata English Catalog", cfg.full_snapshot)
}
