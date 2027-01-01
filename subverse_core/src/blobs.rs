#[allow(unused_imports)]
use crate::*;


/// Creates a public (unencrypted) stream signed by this node's `delegate-auth` lock script,
/// seals `items` into it, and returns `(stream_id, script_hash_bytes)`.
pub(crate) fn create_populated_public_script_stream(
    peer_assoc: &Item,
    keys: &NodeKeys,
    items: &[Item],
) -> Result<(String, [u8; 32]), String> {
    let secret = *seed::os_csprng_32()?;
    let (stream_id, _) = derive_stream_capability(&secret);
    let lock_item = serialize::parse(keys.deleg_lock_edn.clone())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "missing deleg_lock_edn".to_string())?;
    let signer_item = serialize::parse(keys.deleg_signer_edn.clone())
        .ok()
        .and_then(|mut l| l.pop_front())
        .ok_or_else(|| "missing deleg_signer_edn".to_string())?;
    let opts = assoc::Association::derive_iter([
        (fit!("id"), stream_id.clone().fit()),
        (fit!("encrypted"), false.fit()),
        (fit!("share"), true.fit()),
        (fit!("provide"), true.fit()),
        (fit!("lock"), lock_item),
        (fit!("signer"), signer_item),
        (fit!("script-hash"), keys.root_id_bytes.to_vec().fit()),
        (fit!("root-id"), keys.root_id_bytes.to_vec().fit()),
    ])
    .fit();
    let writer_root = keys.root_address.clone();
    let peer_cloned = peer_assoc.clone();
    let items_vec = items.to_vec();
    block_on_tokio(kcats_p2p::with_scoped_writer_root(
        Some(writer_root),
        async move {
            let pipe_item = kcats_p2p::stream_open(peer_cloned, opts)
                .into_future()
                .await
                .map_err(|e| format!("public stream_open failed: {e:?}"))?;
            let Item::StreamIn(ref stream_in) = pipe_item else {
                return Err("expected StreamIn pipe".to_string());
            };
            stream_in
                .put_batch(&items_vec)
                .await
                .map_err(|e| format!("public stream put_batch failed: {e:?}"))?;
            Ok::<(), String>(())
        },
    ))?;
    Ok((stream_id, keys.root_id_bytes))
}

/// Generates a tiny valid uncompressed PNG (`w x h` RGB gradient) with zero external image crates.
#[cfg(test)]
pub(crate) fn make_gradient_png(w: u32, h: u32, r0: u8, g0: u8, b0: u8) -> Vec<u8> {
    fn crc32(bytes: &[u8]) -> u32 {
        let mut crc: u32 = 0xFFFF_FFFF;
        for &b in bytes {
            crc ^= b as u32;
            for _ in 0..8 {
                if (crc & 1) != 0 {
                    crc = (crc >> 1) ^ 0xEDB8_8320;
                } else {
                    crc >>= 1;
                }
            }
        }
        !crc
    }

    fn adler32(bytes: &[u8]) -> u32 {
        let mut a: u32 = 1;
        let mut b: u32 = 0;
        for &x in bytes {
            a = (a + x as u32) % 65_521;
            b = (b + a) % 65_521;
        }
        (b << 16) | a
    }

    fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(tag);
        out.extend_from_slice(data);
        let mut crc_in = Vec::with_capacity(4 + data.len());
        crc_in.extend_from_slice(tag);
        crc_in.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
    }

    let mut raw_scanlines = Vec::with_capacity(((w * 3 + 1) * h) as usize);
    for y in 0..h {
        raw_scanlines.push(0u8); // filter = None
        for x in 0..w {
            let r = r0.saturating_add(((x * 60) / w.max(1)) as u8);
            let g = g0.saturating_add(((y * 60) / h.max(1)) as u8);
            let b = b0.saturating_add((((x + y) * 35) / (w + h).max(1)) as u8);
            raw_scanlines.push(r);
            raw_scanlines.push(g);
            raw_scanlines.push(b);
        }
    }

    // Zlib stream with uncompressed Deflate blocks (max 65535 bytes per block)
    let mut zlib = vec![0x78, 0x01];
    let chunks: Vec<&[u8]> = raw_scanlines.chunks(65_535).collect();
    for (i, ch) in chunks.iter().enumerate() {
        let is_last = i + 1 == chunks.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len = ch.len() as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(ch);
    }
    zlib.extend_from_slice(&adler32(&raw_scanlines).to_be_bytes());

    let mut out = vec![137, 80, 78, 71, 13, 10, 26, 10];
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &zlib);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

/// Creates a granular encrypted stream on `peer_assoc`, puts `items` into it, and returns
/// `(stream_pipe, stream_id_str, pubkey_bytes_32, key_bytes_32_opt)`.
pub(crate) fn create_populated_substream(
    peer_assoc: &Item,
    share_p2p: bool,
    provide_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    let opts = assoc::Association::derive_iter([
        (fit!("share"), share_p2p.fit()),
        (fit!("provide"), provide_dht.fit()),
    ])
    .fit();

    let pipe_item = block_on_tokio(kcats_p2p::stream_open(peer_assoc.clone(), opts).into_future())
        .map_err(|e| format!("stream_open failed: {e:?}"))?;

    let Item::StreamIn(ref stream_in) = pipe_item else {
        return Err("expected StreamIn pipe".to_string());
    };

    block_on_tokio(stream_in.put_batch(items))
        .map_err(|e| format!("stream put_batch failed: {e:?}"))?;

    let info = kcats_p2p::stream_info(pipe_item.clone())
        .map_err(|e| format!("stream_info failed: {e:?}"))?;
    let info_entries = extract_assoc_entries(&info).ok_or("invalid stream_info")?;
    let sid = info_entries
        .get("id")
        .and_then(item_as_str)
        .ok_or("missing stream id")?;
    let pubkey = match info_entries.get("pubkey") {
        Some(Item::Bytes(b)) => b.to_vec(),
        _ => Vec::new(),
    };
    let key = match info_entries.get("key") {
        Some(Item::Bytes(b)) => Some(b.to_vec()),
        _ => None,
    };

    Ok((pipe_item, sid, pubkey, key))
}

/// Creates a granular encrypted stream on `peer_assoc` (with DHT provider enabled when `share_dht` is true).
pub(crate) fn create_populated_stream(
    peer_assoc: &Item,
    share_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    create_populated_substream(peer_assoc, share_dht, share_dht, items)
}

pub(crate) fn build_image_and_blob_stream(
    peer_assoc: &Item,
    local_index_pipe: Option<&Item>,
    filename: &str,
    caption: &str,
    author: &str,
    evening_tag: Option<&str>,
    mime_type: &str,
    width: u32,
    height: u32,
    reshare: bool,
    image_bytes: Vec<u8>,
) -> Result<Item, String> {
    let sha_hex = hex::encode(Sha256::digest(&image_bytes));
    let short_sha = &sha_hex[..12];
    let byte_len = image_bytes.len() as i64;

    let blob_record = assoc::Association::derive_iter([
        (fit!("type"), fit!("Blob")),
        (fit!("id"), format!("blob_{short_sha}").fit()),
        (fit!("sha256"), sha_hex.clone().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("data"), image_bytes.fit()),
    ])
    .fit();

    let (_blob_pipe, blob_sid, blob_pk, blob_key_opt) =
        create_populated_substream(peer_assoc, true, true, &[blob_record])?;

    let fmt_str = mime_type
        .split('/')
        .nth(1)
        .unwrap_or("jpeg")
        .to_lowercase();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), "Image".to_string().fit()),
        (fit!("id"), format!("image_{short_sha}").fit()),
        (fit!("name"), filename.to_string().fit()),
        (fit!("filename"), filename.to_string().fit()),
        (fit!("caption"), caption.to_string().fit()),
        (fit!("format"), fmt_str.fit()),
        (fit!("width"), Item::Int(width as i64)),
        (fit!("height"), Item::Int(height as i64)),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("sha256"), sha_hex.fit()),
        (fit!("author"), author.to_string().fit()),
        (fit!("blob_stream_id"), blob_sid.fit()),
        (fit!("blob_pubkey"), blob_pk.fit()),
        (fit!("reshare?"), reshare.fit()),
    ];
    if let Some(ev) = evening_tag {
        pairs.push((fit!("evening"), ev.to_string().fit()));
    }
    if reshare {
        if let Some(k) = blob_key_opt {
            pairs.push((fit!("blob_key"), k.fit()));
        }
    }

    let img_item: Item = assoc::Association::derive_iter(pairs).fit();

    if let Some(Item::StreamIn(idx_pipe)) = local_index_pipe {
        let _ = block_on_tokio(idx_pipe.put(img_item.clone()).into_future());
    }

    Ok(img_item)
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_audio_and_blob_stream(
    peer_assoc: &Item,
    local_index_pipe: Option<&Item>,
    title: &str,
    author: &str,
    author_id: &str,
    mime_type: &str,
    duration_ms: u64,
    waveform: &[u8],
    reshare: bool,
    audio_bytes: Vec<u8>,
) -> Result<Item, String> {
    let sha_hex = hex::encode(Sha256::digest(&audio_bytes));
    let short_sha = &sha_hex[..12];
    let byte_len = audio_bytes.len() as i64;

    let blob_record = assoc::Association::derive_iter([
        (fit!("type"), fit!("Blob")),
        (fit!("id"), format!("blob_{short_sha}").fit()),
        (fit!("sha256"), sha_hex.clone().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("data"), audio_bytes.fit()),
    ])
    .fit();

    let (_blob_pipe, blob_sid, blob_pk, blob_key_opt) =
        create_populated_substream(peer_assoc, true, true, &[blob_record])?;

    let wf_items: Vec<Item> = waveform
        .iter()
        .map(|&v| Item::Int(v as i64))
        .collect();

    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Audio")),
        (fit!("id"), format!("audio_{short_sha}").fit()),
        (fit!("title"), title.to_string().fit()),
        (fit!("mime_type"), mime_type.to_string().fit()),
        (fit!("duration_ms"), Item::Int(duration_ms as i64)),
        (fit!("duration_secs"), Item::Int((duration_ms / 1000) as i64)),
        (fit!("waveform"), List::derive_iter(wf_items).fit()),
        (fit!("byte_size"), Item::Int(byte_len)),
        (fit!("sha256"), sha_hex.fit()),
        (fit!("author"), author.to_string().fit()),
        (fit!("author_id"), author_id.to_string().fit()),
        (fit!("blob_stream_id"), blob_sid.fit()),
        (fit!("blob_pubkey"), blob_pk.fit()),
        (fit!("reshare?"), reshare.fit()),
    ];
    if reshare {
        if let Some(k) = blob_key_opt {
            pairs.push((fit!("blob_key"), k.fit()));
        }
    }

    let audio_item: Item = assoc::Association::derive_iter(pairs).fit();

    if let Some(Item::StreamIn(idx_pipe)) = local_index_pipe {
        let _ = block_on_tokio(idx_pipe.put(audio_item.clone()).into_future());
    }

    Ok(audio_item)
}

pub(crate) fn strip_private_keys_if_no_reshare(item: &Item) -> Item {
    let Some(entries) = extract_assoc_entries(item) else {
        return item.clone();
    };
    let allow = entries.get("reshare?").map(mapper::item_as_bool).unwrap_or(true);
    if allow {
        return normalize_wire_item(item.clone());
    }
    let pairs: Vec<(assoc::KeyItem, Item)> = entries
        .into_iter()
        .filter(|(k, _)| !matches!(k.as_str(), "blob_key" | "doc_key" | "contact_key" | "key"))
        .map(|(k, v)| {
            let clean_val = if k == "blob" {
                if let Some(blob_entries) = extract_assoc_entries(&v) {
                    let blob_pairs: Vec<(assoc::KeyItem, Item)> = blob_entries
                        .into_iter()
                        .filter(|(bk, _)| !matches!(bk.as_str(), "blob_key" | "key"))
                        .map(|(bk, bv)| (key_item_from_str(&bk), bv))
                        .collect();
                    assoc::Association::derive_iter(blob_pairs).fit()
                } else {
                    v
                }
            } else {
                v
            };
            (key_item_from_str(&k), clean_val)
        })
        .collect();
    normalize_wire_item(assoc::Association::derive_iter(pairs).fit())
}

pub(crate) fn sanitize_attachment_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw).trim();
    let mut cleaned = String::with_capacity(base.len());
    for ch in base.chars() {
        let is_bidi = matches!(
            ch,
            '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
        );
        let is_unsafe = matches!(ch, '<' | '>' | ':' | '"' | '|' | '?' | '*');
        if ch.is_control() || is_bidi || is_unsafe {
            continue;
        }
        cleaned.push(ch);
    }
    let trimmed = cleaned.trim_start_matches(['.', ' ']).trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        return "attachment.bin".to_string();
    }
    if trimmed.chars().count() <= 180 {
        return trimmed.to_string();
    }
    if let Some((stem, ext)) = trimmed.rsplit_once('.') {
        if !ext.is_empty() && ext.chars().count() <= 16 {
            let max_stem = 180usize.saturating_sub(ext.chars().count() + 1).max(1);
            let s: String = stem.chars().take(max_stem).collect();
            return format!("{s}.{ext}");
        }
    }
    trimmed.chars().take(180).collect()
}

pub(crate) fn extract_extension_lower(filename: &str) -> String {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let Some((stem, ext)) = base.rsplit_once('.') else {
        return String::new();
    };
    if stem.is_empty() || ext.is_empty() || ext.len() > 16 || !ext.chars().all(|c| c.is_ascii_alphanumeric()) {
        return String::new();
    }
    ext.to_ascii_lowercase()
}

pub(crate) fn infer_mime_type_from_filename(filename: &str, provided: &str) -> String {
    let prov = provided.trim();
    if !prov.is_empty() && !prov.eq_ignore_ascii_case("application/octet-stream") {
        return prov.to_string();
    }
    match extract_extension_lower(filename).as_str() {
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xls" => "application/vnd.ms-excel",
        "csv" => "text/csv",
        "tsv" => "text/tab-separated-values",
        "pdf" => "application/pdf",
        "odt" => "application/vnd.oasis.opendocument.text",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "doc" => "application/msword",
        "odp" => "application/vnd.oasis.opendocument.presentation",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "xml" => "application/xml",
        "html" | "htm" => "text/html",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "7z" => "application/x-7z-compressed",
        "epub" => "application/epub+zip",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "wav" => "audio/wav",
        "mp4" | "m4v" => "video/mp4",
        "webm" => "video/webm",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "blend" => "application/x-blender",
        _ => "application/octet-stream",
    }
    .to_string()
}

pub(crate) fn is_markdown_file_candidate(filename: &str, bytes: &[u8]) -> Option<String> {
    if !filename.to_ascii_lowercase().ends_with(".md") || bytes.contains(&0) {
        return None;
    }
    std::str::from_utf8(bytes).ok().map(str::to_string)
}

pub(crate) fn derive_markdown_title(filename: &str, md_text: &str) -> String {
    for line in md_text.lines() {
        let trimmed = line.trim();
        if let Some(after) = trimmed.strip_prefix('#') {
            let heading = after.trim_start_matches('#').trim();
            if !heading.is_empty() {
                return heading.to_string();
            }
        }
    }
    let stem = filename
        .rsplit_once('.')
        .map(|(s, _)| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("Markdown Document");
    stem.to_string()
}

pub(crate) fn check_open_safety(filename: &str, mime_type: &str) -> Option<String> {
    let ext = extract_extension_lower(filename);
    let dangerous_ext = matches!(
        ext.as_str(),
        "exe"
            | "msi"
            | "bat"
            | "cmd"
            | "com"
            | "scr"
            | "ps1"
            | "psm1"
            | "vbs"
            | "vbe"
            | "js"
            | "jse"
            | "mjs"
            | "cjs"
            | "wsf"
            | "wsh"
            | "sh"
            | "bash"
            | "zsh"
            | "ksh"
            | "csh"
            | "fish"
            | "run"
            | "appimage"
            | "desktop"
            | "apk"
            | "xapk"
            | "apkm"
            | "dex"
            | "jar"
            | "dmg"
            | "pkg"
            | "command"
            | "elf"
            | "so"
            | "dll"
            | "dylib"
            | "deb"
            | "rpm"
            | "hta"
            | "lnk"
            | "reg"
            | "pif"
    );
    let lower_mime = mime_type
        .split(';')
        .next()
        .unwrap_or(mime_type)
        .trim()
        .to_ascii_lowercase();
    let dangerous_mime = matches!(
        lower_mime.as_str(),
        "application/x-executable"
            | "application/x-sharedlib"
            | "application/x-pie-executable"
            | "application/x-msdownload"
            | "application/x-msdos-program"
            | "application/vnd.microsoft.portable-executable"
            | "application/x-msi"
            | "application/x-sh"
            | "application/x-shellscript"
            | "text/x-shellscript"
            | "application/x-bat"
            | "application/x-desktop"
            | "application/vnd.android.package-archive"
            | "application/java-archive"
            | "application/x-apple-diskimage"
            | "application/x-debian-package"
            | "application/x-rpm"
            | "text/javascript"
            | "application/javascript"
    );
    if dangerous_ext || dangerous_mime {
        let label = if ext.is_empty() {
            lower_mime
        } else {
            format!(".{ext}")
        };
        Some(format!(
            "Direct Open is blocked for executable/script file '{filename}' ({label}). Use Save Copy to export it safely."
        ))
    } else {
        None
    }
}

pub(crate) fn is_open_blocked(filename: &str, mime_type: &str) -> bool {
    check_open_safety(filename, mime_type).is_some()
}

pub(crate) fn set_strict_read_only(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o444))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms)
    }
}

pub(crate) fn is_crypto_bytes_key(k: &str) -> bool {
    matches!(
        k,
        "blob_pubkey"
            | "blob_key"
            | "doc_pubkey"
            | "doc_key"
            | "contact_pubkey"
            | "contact_key"
            | "pubkey"
            | "key"
    )
}

pub(crate) fn key_item_from_str(k: &str) -> assoc::KeyItem {
    assoc::KeyItem::try_derive(k).unwrap_or_else(|_| assoc::KeyItem::String(k.to_string()))
}

pub(crate) fn normalize_wire_item(item: Item) -> Item {
    match item {
        Item::Assoc(a) => {
            let pairs: Vec<(assoc::KeyItem, Item)> = a
                .iter()
                .map(|(k, v)| {
                    let key_str = mapper::key_to_string(k);
                    let nv = if is_crypto_bytes_key(&key_str) {
                        mapper::resolve_bytes_32_field(v)
                            .map(|b| b.to_vec().fit())
                            .unwrap_or_else(|| normalize_wire_item(v.clone()))
                    } else {
                        normalize_wire_item(v.clone())
                    };
                    (k.clone(), nv)
                })
                .collect();
            assoc::Association::derive_iter(pairs).fit()
        }
        Item::List(l) => {
            if l.is_empty() {
                return Item::List(l);
            }
            let as_list = Item::List(l.clone());
            if let Some(entries) = extract_assoc_entries(&as_list) {
                if entries.keys().any(|k| is_crypto_bytes_key(k.as_str())) {
                    let pairs: Vec<(assoc::KeyItem, Item)> = entries
                        .into_iter()
                        .map(|(k, v)| {
                            let ki = key_item_from_str(&k);
                            let nv = if is_crypto_bytes_key(&k) {
                                mapper::resolve_bytes_32_field(&v)
                                    .map(|b| b.to_vec().fit())
                                    .unwrap_or_else(|| normalize_wire_item(v))
                            } else {
                                normalize_wire_item(v)
                            };
                            (ki, nv)
                        })
                        .collect();
                    return assoc::Association::derive_iter(pairs).fit();
                }
            }
            let elems: Vec<Item> = l.iter().cloned().map(normalize_wire_item).collect();
            List::derive_iter(elems).fit()
        }
        other => other,
    }
}

/// Serializes a stack `Item` for transmission into a conversation:
/// - Rejects local/ephemeral non-stream pipes (`Watch`, `Handoff`, sockets, timers, errors).
/// - Serializes `StreamIn` / `StreamOut` (and `StreamMeta` carrying a `stream_id` in the UI send path)
///   as `[[type Stream] [id <32-byte Bytes>] [pubkey <32-byte Bytes>] [key <optional 32-byte Bytes>]]`
///   so remote peers can verify heads and `stream-sync` metadata (item #1) + items into their `subverse.db`.
pub(crate) fn serialize_for_conversation(
    db_path: &Path,
    persona_root: Option<&str>,
    item: Item,
) -> Result<Item, String> {
    if mapper::contains_non_stream_pipe(&item) {
        return Err(
            "Non-stream pipes are local handles and cannot be sent into a conversation."
                .to_string(),
        );
    }
    let prepared = serialize_for_conversation_rec(db_path, persona_root, item, 0)?;
    Ok(normalize_wire_item(prepared))
}

fn serialize_for_conversation_rec(
    db_path: &Path,
    persona_root: Option<&str>,
    item: Item,
    depth: u8,
) -> Result<Item, String> {
    if depth > 8 {
        return Ok(item);
    }
    match item {
        Item::StreamIn(ref s) => serialize_stream_capability(&item, &s.stream_id, s.id_bytes_32()),
        other => {
            if let Some(entries) = extract_assoc_entries(&other) {
                let is_stream_meta = entries
                    .get("type")
                    .and_then(item_as_str)
                    .is_some_and(|t| t == "StreamMeta");
                if is_stream_meta {
                    if let Some(sid) = entries
                        .get("stream_id")
                        .or_else(|| entries.get("stream-id"))
                        .and_then(crate::mapper::resolve_stream_id_field)
                    {
                        if let Some(id_bytes) = kcats_db::decode_stream_id_32(&sid) {
                            if let Ok(cap) = serialize_stream_capability_from_store(
                                db_path,
                                persona_root,
                                &sid,
                                id_bytes,
                            ) {
                                return Ok(cap);
                            }
                        }
                    }
                }
                let enriched = enrich_pim_item_summary_sync(db_path, persona_root, other);
                if let Some(en_entries) = extract_assoc_entries(&enriched) {
                    let mut pairs = Vec::with_capacity(en_entries.len());
                    for (k, v) in en_entries {
                        let next_v = if is_crypto_bytes_key(&k) {
                            v
                        } else {
                            serialize_for_conversation_rec(db_path, persona_root, v, depth + 1)?
                        };
                        pairs.push((key_item_from_str(&k), next_v));
                    }
                    return Ok(assoc::Association::derive_iter(pairs).fit());
                }
                return Ok(enriched);
            }
            if let Item::List(l) = other {
                // Reject raw unevaluated lists containing Words/Programs only when non-stream pipes exist (checked above);
                // recursively serialize elements inside value lists (e.g. `[<Image> <StreamIn> "note"]`).
                if l.iter()
                    .any(|el| matches!(el, Item::Word(_) | Item::Program(_)))
                {
                    return Ok(Item::List(l));
                }
                let mut elems = Vec::with_capacity(l.len());
                for elem in l.iter().cloned() {
                    elems.push(serialize_for_conversation_rec(
                        db_path,
                        persona_root,
                        elem,
                        depth + 1,
                    )?);
                }
                return Ok(List::derive_iter(elems).fit());
            }
            Ok(other)
        }
    }
}

/// Synchronously enriches an outbound `Person` or `CalendarEvent` item (or `[type Message]`
/// wrapping one) with summary fields and `.vcf` / `.ics` payload from SQLite (never locks
/// `SessionInner` and never calls `block_on_tokio`).
fn enrich_pim_item_summary_sync(db_path: &Path, persona_root: Option<&str>, item: Item) -> Item {
    let Some(entries) = extract_assoc_entries(&item) else {
        return item;
    };
    let ty = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default();
    if ty.eq_ignore_ascii_case("message") {
        if let Some(inner) = entries.get("content").cloned() {
            let enriched = enrich_pim_item_summary_sync(db_path, persona_root, inner);
            let pairs: Vec<(assoc::KeyItem, Item)> = entries
                .into_iter()
                .map(|(k, v)| {
                    if k == "content" {
                        (key_item_from_str(&k), enriched.clone())
                    } else {
                        (key_item_from_str(&k), v)
                    }
                })
                .collect();
            return assoc::Association::derive_iter(pairs).fit();
        }
        return item;
    }
    if ty.eq_ignore_ascii_case("Person") {
        if let Some((contact, _)) =
            vcard::resolve_native_contact_from_item_and_db(db_path, persona_root, &item)
        {
            let mut map = entries;
            map.entry("name".to_string())
                .or_insert_with(|| contact.full_name.clone().fit());
            if let Some(p) = contact.phones.first() {
                map.entry("phone".to_string())
                    .or_insert_with(|| p.number.clone().fit());
            }
            if let Some(e) = contact.emails.first() {
                map.entry("email".to_string())
                    .or_insert_with(|| e.address.clone().fit());
            }
            if !contact.organization.is_empty() {
                map.entry("organization".to_string())
                    .or_insert_with(|| contact.organization.clone().fit());
            }
            map.entry("vcard".to_string())
                .or_insert_with(|| vcard::native_contact_to_vcard(&contact).fit());
            return assoc::Association::derive_iter(
                map.into_iter().map(|(k, v)| (key_item_from_str(&k), v)),
            )
            .fit();
        }
    } else if ty.eq_ignore_ascii_case("CalendarEvent") {
        if let Some((ev, _)) =
            ical::resolve_native_calendar_event_from_item_and_db(db_path, persona_root, &item)
        {
            let mut map = entries;
            map.entry("title".to_string())
                .or_insert_with(|| ev.title.clone().fit());
            map.entry("name".to_string())
                .or_insert_with(|| ev.title.clone().fit());
            if ev.start_epoch_ms != 0 {
                map.entry("start_epoch_ms".to_string())
                    .or_insert(Item::Int(ev.start_epoch_ms));
                map.entry("start_time".to_string())
                    .or_insert_with(|| ical::epoch_ms_to_iso_utc(ev.start_epoch_ms, ev.is_all_day).fit());
            }
            if let Some(end_ms) = ev.end_epoch_ms {
                map.entry("end_epoch_ms".to_string())
                    .or_insert(Item::Int(end_ms));
                map.entry("end_time".to_string())
                    .or_insert_with(|| ical::epoch_ms_to_iso_utc(end_ms, ev.is_all_day).fit());
            }
            if !ev.location.is_empty() {
                map.entry("location".to_string())
                    .or_insert_with(|| ev.location.clone().fit());
            }
            map.entry("is_all_day".to_string())
                .or_insert_with(|| ev.is_all_day.fit());
            map.entry("ics".to_string())
                .or_insert_with(|| ical::native_event_to_ics(&ev).fit());
            return assoc::Association::derive_iter(
                map.into_iter().map(|(k, v)| (key_item_from_str(&k), v)),
            )
            .fit();
        }
    }
    item
}

async fn create_populated_stream_async(
    peer_assoc: &Item,
    share_dht: bool,
    items: &[Item],
) -> Result<(Item, String, Vec<u8>, Option<Vec<u8>>), String> {
    let opts = assoc::Association::derive_iter([
        (fit!("share"), share_dht.fit()),
        (fit!("provide"), share_dht.fit()),
    ])
    .fit();
    let pipe_item = kcats_p2p::stream_open(peer_assoc.clone(), opts)
        .into_future()
        .await
        .map_err(|e| format!("stream_open failed: {e:?}"))?;
    let Item::StreamIn(ref stream_in) = pipe_item else {
        return Err("expected StreamIn pipe".to_string());
    };
    for it in items {
        stream_in
            .put(it.clone())
            .into_future()
            .await
            .map_err(|e| format!("stream put failed: {e:?}"))?;
    }
    let info = kcats_p2p::stream_info(pipe_item.clone())
        .map_err(|e| format!("stream_info failed: {e:?}"))?;
    let info_entries = extract_assoc_entries(&info).ok_or("invalid stream_info")?;
    let sid = info_entries
        .get("id")
        .and_then(item_as_str)
        .ok_or("missing stream id")?;
    let pubkey = match info_entries.get("pubkey") {
        Some(Item::Bytes(b)) => b.to_vec(),
        _ => Vec::new(),
    };
    let key = match info_entries.get("key") {
        Some(Item::Bytes(b)) => Some(b.to_vec()),
        _ => None,
    };
    Ok((pipe_item, sid, pubkey, key))
}

fn prepare_pim_bundle_graph(
    db_path: &Path,
    persona_root: Option<&str>,
    item: &Item,
) -> Option<(&'static str, Vec<Item>, BTreeMap<String, Item>)> {
    let entries = extract_assoc_entries(item)?;
    let ty = entries.get("type").and_then(item_as_str)?;
    if ty.eq_ignore_ascii_case("Person") && !entries.contains_key("contact_stream_id") {
        let (_, graph_events) =
            vcard::resolve_native_contact_from_item_and_db(db_path, persona_root, item)?;
        if !graph_events.is_empty() {
            return Some(("contact", graph_events, entries));
        }
    } else if ty.eq_ignore_ascii_case("CalendarEvent")
        && !entries.contains_key("calendar_stream_id")
    {
        let (_, graph_events) =
            ical::resolve_native_calendar_event_from_item_and_db(db_path, persona_root, item)?;
        if !graph_events.is_empty() {
            return Some(("calendar", graph_events, entries));
        }
    }
    None
}

fn attach_pim_substream_fields(
    prefix: &str,
    mut map: BTreeMap<String, Item>,
    sid: String,
    pk: Vec<u8>,
    key_opt: Option<Vec<u8>>,
) -> Item {
    map.insert(format!("{prefix}_stream_id"), sid.fit());
    map.insert(format!("{prefix}_pubkey"), pk.fit());
    if let Some(k) = key_opt {
        map.insert(format!("{prefix}_key"), k.fit());
    }
    assoc::Association::derive_iter(
        map.into_iter().map(|(k, v)| (key_item_from_str(&k), v)),
    )
    .fit()
}

/// Seals a 1-hop `Person` or `CalendarEvent` subgraph into an encrypted shareable substream when
/// sending outside `self.inner.lock()` (synchronous wrapper).
pub(crate) fn bundle_pim_substream_if_needed(
    peer_assoc: &Item,
    db_path: &Path,
    persona_root: Option<&str>,
    item: Item,
) -> Item {
    bundle_pim_substream_rec(peer_assoc, db_path, persona_root, item, 0)
}

fn bundle_pim_substream_rec(
    peer_assoc: &Item,
    db_path: &Path,
    persona_root: Option<&str>,
    item: Item,
    depth: u8,
) -> Item {
    if depth > 6 {
        return item;
    }
    if let Some((prefix, graph_events, map)) = prepare_pim_bundle_graph(db_path, persona_root, &item)
    {
        if let Ok((_, sid, pk, key_opt)) = create_populated_stream(peer_assoc, true, &graph_events)
        {
            return attach_pim_substream_fields(prefix, map, sid, pk, key_opt);
        }
        return item;
    }
    if let Some(entries) = extract_assoc_entries(&item) {
        let mut changed = false;
        let mut pairs = Vec::with_capacity(entries.len());
        for (k, v) in entries {
            if !is_crypto_bytes_key(&k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
                let next_v =
                    bundle_pim_substream_rec(peer_assoc, db_path, persona_root, v.clone(), depth + 1);
                if next_v != v {
                    changed = true;
                }
                pairs.push((key_item_from_str(&k), next_v));
            } else {
                pairs.push((key_item_from_str(&k), v));
            }
        }
        if changed {
            return assoc::Association::derive_iter(pairs).fit();
        }
        return item;
    }
    if let Item::List(l) = item {
        let mut changed = false;
        let mut elems = Vec::with_capacity(l.len());
        for elem in l.iter().cloned() {
            let next_el = if matches!(elem, Item::Assoc(_) | Item::List(_)) {
                bundle_pim_substream_rec(peer_assoc, db_path, persona_root, elem.clone(), depth + 1)
            } else {
                elem.clone()
            };
            if next_el != elem {
                changed = true;
            }
            elems.push(next_el);
        }
        if changed {
            return List::derive_iter(elems).fit();
        }
        return Item::List(l);
    }
    item
}

/// Async variant of `bundle_pim_substream_if_needed` (call outside `self.inner.lock()`).
pub(crate) async fn bundle_pim_substream_if_needed_async(
    peer_assoc: &Item,
    db_path: &Path,
    persona_root: Option<&str>,
    item: Item,
) -> Item {
    bundle_pim_substream_rec_async(peer_assoc, db_path, persona_root, item, 0).await
}

fn bundle_pim_substream_rec_async<'a>(
    peer_assoc: &'a Item,
    db_path: &'a Path,
    persona_root: Option<&'a str>,
    item: Item,
    depth: u8,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Item> + Send + 'a>> {
    Box::pin(async move {
        if depth > 6 {
            return item;
        }
        if let Some((prefix, graph_events, map)) =
            prepare_pim_bundle_graph(db_path, persona_root, &item)
        {
            if let Ok((_, sid, pk, key_opt)) =
                create_populated_stream_async(peer_assoc, true, &graph_events).await
            {
                return attach_pim_substream_fields(prefix, map, sid, pk, key_opt);
            }
            return item;
        }
        if let Some(entries) = extract_assoc_entries(&item) {
            let mut changed = false;
            let mut pairs = Vec::with_capacity(entries.len());
            for (k, v) in entries {
                if !is_crypto_bytes_key(&k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
                    let next_v = bundle_pim_substream_rec_async(
                        peer_assoc,
                        db_path,
                        persona_root,
                        v.clone(),
                        depth + 1,
                    )
                    .await;
                    if next_v != v {
                        changed = true;
                    }
                    pairs.push((key_item_from_str(&k), next_v));
                } else {
                    pairs.push((key_item_from_str(&k), v));
                }
            }
            if changed {
                return assoc::Association::derive_iter(pairs).fit();
            }
            return item;
        }
        if let Item::List(l) = item {
            let mut changed = false;
            let mut elems = Vec::with_capacity(l.len());
            for elem in l.iter().cloned() {
                let next_el = if matches!(elem, Item::Assoc(_) | Item::List(_)) {
                    bundle_pim_substream_rec_async(
                        peer_assoc,
                        db_path,
                        persona_root,
                        elem.clone(),
                        depth + 1,
                    )
                    .await
                } else {
                    elem.clone()
                };
                if next_el != elem {
                    changed = true;
                }
                elems.push(next_el);
            }
            if changed {
                return List::derive_iter(elems).fit();
            }
            return Item::List(l);
        }
        item
    })
}

pub(crate) fn serialize_stream_capability_from_store(
    db_path: &Path,
    persona_root: Option<&str>,
    stream_id: &str,
    id_bytes: [u8; 32],
) -> Result<Item, String> {
    let shared = kcats_db::open_shared_store(db_path)
        .map_err(|e| format!("open store for stream capability failed: {e:?}"))?;
    let store = kcats_db::lock_shared_store(&shared);
    if let Some(p) = persona_root.filter(|s| !s.is_empty()) {
        if !store.persona_has_stream(p, stream_id).unwrap_or(false) {
            return Err(format!(
                "stream '{stream_id}' is not accessible to active persona"
            ));
        }
    }
    let info = kcats_p2p::build_stream_info_assoc(&store, stream_id)
        .map_err(|e| format!("stream-info failed for '{stream_id}': {e:?}"))?;
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Stream")),
        (fit!("id"), id_bytes.to_vec().fit()),
    ];
    if let Some(entries) = extract_assoc_entries(&info) {
        if let Some(pk) = entries.get("pubkey") {
            pairs.push((fit!("pubkey"), pk.clone()));
        }
        if let Some(sh) = entries.get("script-hash") {
            pairs.push((fit!("script-hash"), sh.clone()));
        }
        if let Some(rid) = entries.get("root-id") {
            pairs.push((fit!("root-id"), rid.clone()));
        }
        if let Some(k) = entries.get("key") {
            pairs.push((fit!("key"), k.clone()));
        }
    }
    Ok(assoc::Association::derive_iter(pairs).fit())
}

pub(crate) fn serialize_stream_capability(
    pipe_item: &Item,
    stream_id: &str,
    id_bytes_opt: Option<[u8; 32]>,
) -> Result<Item, String> {
    let id_bytes =
        id_bytes_opt.ok_or_else(|| format!("Stream '{stream_id}' does not have a 32-byte ID"))?;
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("type"), fit!("Stream")),
        (fit!("id"), id_bytes.to_vec().fit()),
    ];
    if let Ok(info) = kcats_p2p::stream_info(pipe_item.clone()) {
        if let Some(entries) = extract_assoc_entries(&info) {
            if let Some(pk) = entries.get("pubkey") {
                pairs.push((fit!("pubkey"), pk.clone()));
            }
            if let Some(sh) = entries.get("script-hash") {
                pairs.push((fit!("script-hash"), sh.clone()));
            }
            if let Some(rid) = entries.get("root-id") {
                pairs.push((fit!("root-id"), rid.clone()));
            }
            if let Some(k) = entries.get("key") {
                pairs.push((fit!("key"), k.clone()));
            }
        }
    }
    Ok(assoc::Association::derive_iter(pairs).fit())
}

/// Syncs a single stream capability with short bounded retry/backoff when initial DHT/relay lookup has not converged yet.
pub(crate) async fn sync_stream_spec_with_retry(
    peer_assoc: &Item,
    db_path: &Path,
    sid: &str,
    spec: Item,
    skip_if_nonempty: bool,
) {
    if skip_if_nonempty && read_stream_with_frontier(db_path, sid).1 > 0 {
        return;
    }
    for attempt in 0..3 {
        let res = kcats_p2p::stream_sync(peer_assoc.clone(), spec.clone())
            .into_future()
            .await;
        if res.is_ok() && read_stream_with_frontier(db_path, sid).1 > 0 {
            return;
        }
        if attempt < 2 {
            tokio::time::sleep(Duration::from_millis(150 * (attempt as u64 + 1))).await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn sync_capability_with_retry_opts(
    peer_assoc: &Item,
    db_path: &Path,
    sid: String,
    pk_bytes: &[u8],
    script_hash_opt: Option<[u8; 32]>,
    key_bytes_opt: Option<[u8; 32]>,
    unencrypted_explicit: bool,
    skip_if_nonempty: bool,
) {
    let mut spec_pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sid.clone().fit()),
        (fit!("pubkey"), pk_bytes.to_vec().fit()),
        (fit!("timeout-ms"), Item::Int(5000)),
    ];
    if let Some(sh) = script_hash_opt {
        spec_pairs.push((fit!("script-hash"), sh.to_vec().fit()));
        spec_pairs.push((fit!("root-id"), sh.to_vec().fit()));
    }
    if let Some(k) = key_bytes_opt {
        spec_pairs.push((fit!("key"), k.to_vec().fit()));
    } else if script_hash_opt.is_some() || unencrypted_explicit {
        spec_pairs.push((fit!("encrypted"), false.fit()));
    }
    let spec = assoc::Association::derive_iter(spec_pairs).fit();
    sync_stream_spec_with_retry(peer_assoc, db_path, &sid, spec, skip_if_nonempty).await;
}

pub(crate) async fn sync_capability_with_retry(
    peer_assoc: &Item,
    db_path: &Path,
    sid: String,
    pk_bytes: &[u8],
    script_hash_opt: Option<[u8; 32]>,
    key_bytes_opt: Option<[u8; 32]>,
    skip_if_nonempty: bool,
) {
    sync_capability_with_retry_opts(
        peer_assoc,
        db_path,
        sid,
        pk_bytes,
        script_hash_opt,
        key_bytes_opt,
        false,
        skip_if_nonempty,
    )
    .await;
}

async fn sync_referenced_streams_recursively_inner(
    peer_assoc: &Item,
    db_path: &Path,
    item: &Item,
    depth: u8,
    visited: &mut HashSet<String>,
) {
    if depth > 8 {
        return;
    }
    let refs = extract_embedded_substreams(item);
    for sub in refs {
        if !visited.insert(sub.stream_id.clone()) {
            continue;
        }
        let (existing_pk, existing_sh, existing_encrypted, stored_key) =
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                let store = kcats_db::lock_shared_store(&shared);
                let info = store.stream_info(&sub.stream_id).ok();
                let kr_key = store
                    .get_keyring(&sub.stream_id)
                    .ok()
                    .flatten()
                    .and_then(|kr| kr.stream_key);
                let pk = info.as_ref().map(|i| i.pubkey.clone());
                let sh: Option<[u8; 32]> = info
                    .as_ref()
                    .filter(|i| i.auth_mode == "script")
                    .and_then(|i| i.pubkey.as_slice().try_into().ok());
                let enc = info.as_ref().map(|i| i.encrypted);
                (pk, sh, enc, kr_key)
            } else {
                (None, None, None, None)
            };
        let eff_sh = sub.script_hash.or(existing_sh);
        let Some(pk) = sub
            .pubkey
            .clone()
            .or_else(|| eff_sh.map(|s| s.to_vec()))
            .or(existing_pk)
        else {
            continue;
        };
        let eff_key = sub.key.or(stored_key);
        let eff_encrypted = existing_encrypted.unwrap_or(sub.encrypted);
        sync_capability_with_retry_opts(
            peer_assoc,
            db_path,
            sub.stream_id.clone(),
            &pk,
            eff_sh,
            eff_key,
            !eff_encrypted,
            true,
        )
        .await;

        let inner_items = if let Ok(shared) = kcats_db::open_shared_store(db_path) {
            shared
                .lock()
                .map(|g| kcats_db::read_stream_items_from_store(&g, &sub.stream_id))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        for inner in &inner_items {
            Box::pin(sync_referenced_streams_recursively_inner(
                peer_assoc,
                db_path,
                inner,
                depth + 1,
                visited,
            ))
            .await;
        }
    }
}

/// Syncs any remote stream capabilities referenced inside `item` into this node's `GraphStore`!
pub(crate) async fn sync_referenced_streams_recursively(
    peer_assoc: &Item,
    db_path: &Path,
    item: &Item,
    depth: u8,
) {
    let mut visited = HashSet::new();
    sync_referenced_streams_recursively_inner(peer_assoc, db_path, item, depth, &mut visited).await;
}

/// Returns `true` if `item` references any stream ID in `targets` (at any nesting depth).
pub(crate) fn item_references_any_stream(item: &Item, targets: &HashSet<String>) -> bool {
    if targets.is_empty() {
        return false;
    }
    extract_embedded_substreams(item)
        .into_iter()
        .any(|sub| targets.contains(&sub.stream_id))
}

pub(crate) fn default_chat_weaver_program() -> Item {
    serialize::parse(DEFAULT_CHAT_WEAVER_SRC.trim().to_string())
        .ok()
        .and_then(|mut l| l.pop_front())
        .unwrap_or_default()
}

pub(crate) fn contains_ephemeral_item(item: &Item) -> bool {
    if is_non_stream_pipe(item) {
        return true;
    }
    match item {
        Item::List(l) => l.iter().any(contains_ephemeral_item),
        Item::Program(p) => List::derive((**p).clone()).iter().any(contains_ephemeral_item),
        Item::Assoc(a) => a.iter().any(|(_, v)| contains_ephemeral_item(v)),
        _ => false,
    }
}

pub(crate) fn register_read_cap_in_store(db_path: &Path, cap: &StreamReadCap) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    kcats_db::ensure_head_verifier_registered();
    let mut promoted = 0usize;
    let frontier = {
        let mut store = kcats_db::lock_shared_store(&shared);
        let auth_mode = if cap.script_hash.is_some() {
            "script"
        } else {
            RAW_SIG_AUTH_MODE
        };
        let encrypted = cap.key.is_some() || cap.secret.is_some();
        if store
            .ensure_stream_with_auth(
                &cap.stream_id,
                &cap.pubkey,
                "stream",
                encrypted,
                auth_mode,
                cap.root_id.as_ref(),
            )
            .is_err()
        {
            return 0;
        }
        if cap.key.is_some() || cap.secret.is_some() {
            let _ = store.put_keyring(&cap.stream_id, None, cap.key.as_ref(), cap.secret.as_ref());
            if let Some(ref k) = cap.key {
                promoted = store.unlock_stream(&cap.stream_id, k).unwrap_or(0);
            }
        }
        store.contiguous_readable_seq(&cap.stream_id).unwrap_or(0)
    };
    if promoted > 0 {
        kcats_db::notify_local_stream(db_path, &cap.stream_id);
    }
    frontier
}

pub(crate) fn register_write_cap_in_store(db_path: &Path, cap: &StreamWriteCap) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    kcats_db::ensure_head_verifier_registered();
    let (frontier, promoted) = {
        let mut store = kcats_db::lock_shared_store(&shared);
        if let Some((ref lock_edn, ref signer_edn, ref rid)) = cap.script_auth {
            if store
                .ensure_stream_with_auth(
                    &cap.stream_id,
                    &cap.pubkey,
                    "stream",
                    true,
                    "script",
                    Some(rid),
                )
                .is_err()
            {
                return 0;
            }
            let _ = store.put_keyring(&cap.stream_id, None, Some(&cap.key), Some(&cap.secret));
            let _ = store.put_script_keyring(
                &cap.stream_id,
                Some(lock_edn.as_str()),
                Some(signer_edn.as_str()),
            );
        } else {
            if store
                .ensure_stream_with_auth(
                    &cap.stream_id,
                    &cap.pubkey,
                    "stream",
                    true,
                    RAW_SIG_AUTH_MODE,
                    cap.root_id.as_ref(),
                )
                .is_err()
            {
                return 0;
            }
            let _ = store.put_keyring(
                &cap.stream_id,
                Some(&cap.signing_secret),
                Some(&cap.key),
                Some(&cap.secret),
            );
        }
        let promoted = store.unlock_stream(&cap.stream_id, &cap.key).unwrap_or(0);
        if let Some(rid) = cap.script_auth.as_ref().map(|(_, _, r)| *r).or(cap.root_id) {
            let _ = store.grant_persona_stream(&encode_b64(&rid), &cap.stream_id);
        }
        let frontier = store.contiguous_readable_seq(&cap.stream_id).unwrap_or(0);
        (frontier, promoted)
    };
    if promoted > 0 {
        kcats_db::notify_local_stream(db_path, &cap.stream_id);
    }
    frontier
}

pub(crate) fn grant_stream_to_persona(db_path: &Path, persona_root: &str, stream_id: &str) {
    if persona_root.trim().is_empty() || stream_id.trim().is_empty() {
        return;
    }
    if let Ok(shared) = kcats_db::open_shared_store(db_path) {
        {
        let store = kcats_db::lock_shared_store(&shared);
            let _ = store.grant_persona_stream(persona_root, stream_id);
        }
    }
}

pub(crate) fn read_stream_with_frontier(db_path: &Path, stream_id: &str) -> (Vec<Item>, u64) {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return (Vec::new(), 0);
    };
    let store = kcats_db::lock_shared_store(&shared);
    let frontier = store.contiguous_readable_seq(stream_id).unwrap_or(0);
    if frontier == 0 {
        return (Vec::new(), 0);
    }
    let items = kcats_db::read_stream_items_from_store(&store, stream_id);
    (items, frontier)
}

pub(crate) fn stream_tree_size_in_store(db_path: &Path, stream_id: &str) -> u64 {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return 0;
    };
    let store = kcats_db::lock_shared_store(&shared);
    store.stream_info(stream_id).map(|i| i.tree_size).unwrap_or(0)
}

pub(crate) async fn put_items_to_write_stream_async(
    peer_assoc: &Item,
    cap: &StreamWriteCap,
    items: &[Item],
) -> Result<(), String> {
    if items.is_empty() {
        return Ok(());
    }
    let cap_writer_root = cap.root_id.map(|rid| encode_b64(&rid));
    kcats_p2p::with_scoped_writer_root(cap_writer_root, async {
        let pipe_item = kcats_p2p::stream_open(peer_assoc.clone(), cap.to_open_opts())
            .into_future()
            .await
            .map_err(|e| format!("stream_open '{}' failed: {e:?}", cap.stream_id))?;
        let Item::StreamIn(stream_in) = pipe_item else {
            return Err("expected StreamIn pipe".to_string());
        };
        stream_in
            .put_batch(items)
            .await
            .map_err(|e| format!("stream put_batch '{}' failed: {e:?}", cap.stream_id))?;
        Ok(())
    })
    .await
}

pub(crate) async fn flush_pending_writes_async(peer_assoc: &Item, writes: Vec<(StreamWriteCap, Vec<Item>)>) {
    for (cap, items) in writes {
        if let Err(e) = put_items_to_write_stream_async(peer_assoc, &cap, &items).await {
            eprintln!("SUBVERSE STREAM WRITE ERR: {e}");
        }
    }
}

pub(crate) fn flush_pending_writes_sync(peer_assoc: &Item, writes: Vec<(StreamWriteCap, Vec<Item>)>) {
    if writes.is_empty() {
        return;
    }
    block_on_tokio(flush_pending_writes_async(peer_assoc, writes));
}

#[derive(Debug, Clone)]
pub(crate) struct EmbeddedSubstreamRef {
    pub(crate) stream_id: String,
    pub(crate) pubkey: Option<Vec<u8>>,
    pub(crate) root_id: Option<[u8; 32]>,
    pub(crate) script_hash: Option<[u8; 32]>,
    pub(crate) key: Option<[u8; 32]>,
    pub(crate) encrypted: bool,
}

fn push_or_merge_substream(out: &mut Vec<EmbeddedSubstreamRef>, cand: EmbeddedSubstreamRef) {
    if kcats_db::decode_stream_id_32(&cand.stream_id).is_none() {
        return;
    }
    if let Some(existing) = out.iter_mut().find(|r| r.stream_id == cand.stream_id) {
        if existing.pubkey.is_none() {
            existing.pubkey = cand.pubkey;
        }
        if existing.root_id.is_none() {
            existing.root_id = cand.root_id;
        }
        if existing.script_hash.is_none() {
            existing.script_hash = cand.script_hash;
        }
        if existing.key.is_none() {
            existing.key = cand.key;
        }
        if cand.key.is_some() {
            existing.encrypted = true;
        }
    } else {
        out.push(cand);
    }
}

fn extract_embedded_substreams_rec(item: &Item, depth: u8, out: &mut Vec<EmbeddedSubstreamRef>) {
    if depth > 8 {
        return;
    }
    if let Item::List(list) = item {
        if extract_assoc_entries(item).is_none() {
            for elem in list.iter() {
                extract_embedded_substreams_rec(elem, depth + 1, out);
            }
            return;
        }
    }
    let Some(entries) = extract_assoc_entries(item) else {
        return;
    };
    let ty = entries.get("type").and_then(item_as_str);
    if matches!(
        ty.as_deref(),
        Some(
            "VaultStream"
                | "VaultCustomStream"
                | "VaultFollowedStream"
                | "VaultDevice"
                | "VaultPersona"
                | "BackupTarget"
                | "BackupOffer"
                | "BackupAcceptance"
                | "BackupStatus"
                | "DatasetShard"
                | "MapSubstream"
                | "MapTile"
        )
    ) {
        return;
    }

    // 1. Blob sub-stream (`blob_stream_id`)
    if let Some(sid) = entries
        .get("blob_stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)
    {
        push_or_merge_substream(
            out,
            EmbeddedSubstreamRef {
                stream_id: sid,
                pubkey: entries
                    .get("blob_pubkey")
                    .or_else(|| entries.get("pubkey"))
                    .and_then(mapper::resolve_bytes_field),
                root_id: entries
                    .get("root-id")
                    .or_else(|| entries.get("root_id"))
                    .and_then(mapper::resolve_bytes_32_field),
                script_hash: entries
                    .get("script-hash")
                    .or_else(|| entries.get("script_hash"))
                    .and_then(mapper::resolve_bytes_32_field),
                key: entries
                    .get("blob_key")
                    .or_else(|| entries.get("key"))
                    .and_then(mapper::resolve_bytes_32_field),
                encrypted: entries
                    .get("encrypted")
                    .map(mapper::item_as_bool)
                    .unwrap_or(true),
            },
        );
    }

    // 2. Document sub-stream (`doc_stream_id`)
    if let Some(sid) = entries
        .get("doc_stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)
    {
        push_or_merge_substream(
            out,
            EmbeddedSubstreamRef {
                stream_id: sid,
                pubkey: entries
                    .get("doc_pubkey")
                    .or_else(|| entries.get("pubkey"))
                    .and_then(mapper::resolve_bytes_field),
                root_id: entries
                    .get("root-id")
                    .or_else(|| entries.get("root_id"))
                    .and_then(mapper::resolve_bytes_32_field),
                script_hash: entries
                    .get("script-hash")
                    .or_else(|| entries.get("script_hash"))
                    .and_then(mapper::resolve_bytes_32_field),
                key: entries
                    .get("doc_key")
                    .or_else(|| entries.get("key"))
                    .and_then(mapper::resolve_bytes_32_field),
                encrypted: entries
                    .get("encrypted")
                    .map(mapper::item_as_bool)
                    .unwrap_or(true),
            },
        );
    }

    // 3. Contact sub-stream (`contact_stream_id`)
    if let Some(sid) = entries
        .get("contact_stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)
    {
        push_or_merge_substream(
            out,
            EmbeddedSubstreamRef {
                stream_id: sid,
                pubkey: entries
                    .get("contact_pubkey")
                    .or_else(|| entries.get("pubkey"))
                    .and_then(mapper::resolve_bytes_field),
                root_id: entries
                    .get("root-id")
                    .or_else(|| entries.get("root_id"))
                    .and_then(mapper::resolve_bytes_32_field),
                script_hash: entries
                    .get("script-hash")
                    .or_else(|| entries.get("script_hash"))
                    .and_then(mapper::resolve_bytes_32_field),
                key: entries
                    .get("contact_key")
                    .or_else(|| entries.get("key"))
                    .and_then(mapper::resolve_bytes_32_field),
                encrypted: entries
                    .get("encrypted")
                    .map(mapper::item_as_bool)
                    .unwrap_or(true),
            },
        );
    }

    // 3b. Calendar sub-stream (`calendar_stream_id`)
    if let Some(sid) = entries
        .get("calendar_stream_id")
        .and_then(crate::mapper::resolve_stream_id_field)
    {
        push_or_merge_substream(
            out,
            EmbeddedSubstreamRef {
                stream_id: sid,
                pubkey: entries
                    .get("calendar_pubkey")
                    .or_else(|| entries.get("pubkey"))
                    .and_then(mapper::resolve_bytes_field),
                root_id: entries
                    .get("root-id")
                    .or_else(|| entries.get("root_id"))
                    .and_then(mapper::resolve_bytes_32_field),
                script_hash: entries
                    .get("script-hash")
                    .or_else(|| entries.get("script_hash"))
                    .and_then(mapper::resolve_bytes_32_field),
                key: entries
                    .get("calendar_key")
                    .or_else(|| entries.get("key"))
                    .and_then(mapper::resolve_bytes_32_field),
                encrypted: entries
                    .get("encrypted")
                    .map(mapper::item_as_bool)
                    .unwrap_or(true),
            },
        );
    }

    // 4. Generic `[type Stream]` or untyped capability association (`stream_id` / `stream-id` / `id`)
    let is_stream_ty = ty.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("stream"));
    if is_stream_ty || ty.is_none() {
        let pubkey = entries.get("pubkey").and_then(mapper::resolve_bytes_field);
        let script_hash = entries
            .get("script-hash")
            .or_else(|| entries.get("script_hash"))
            .and_then(mapper::resolve_bytes_32_field);
        if is_stream_ty || pubkey.is_some() || script_hash.is_some() {
            if let Some(sid) = entries
                .get("stream_id")
                .or_else(|| entries.get("stream-id"))
                .or_else(|| entries.get("id"))
                .and_then(crate::mapper::resolve_stream_id_field)
            {
                let root_id = entries
                    .get("root-id")
                    .or_else(|| entries.get("root_id"))
                    .and_then(mapper::resolve_bytes_32_field);
                let key = entries.get("key").and_then(mapper::resolve_bytes_32_field);
                let encrypted = entries
                    .get("encrypted")
                    .map(mapper::item_as_bool)
                    .unwrap_or_else(|| key.is_some() || script_hash.is_none());
                push_or_merge_substream(
                    out,
                    EmbeddedSubstreamRef {
                        stream_id: sid,
                        pubkey,
                        root_id,
                        script_hash,
                        key,
                        encrypted,
                    },
                );
            }
        }
    }

    // 5. Recurse into nested associations / lists (skipping raw 32-byte key/pubkey fields).
    for (k, v) in &entries {
        if !is_crypto_bytes_key(k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
            extract_embedded_substreams_rec(v, depth + 1, out);
        }
    }
}

pub(crate) fn extract_embedded_substreams(item: &Item) -> Vec<EmbeddedSubstreamRef> {
    let mut out = Vec::new();
    extract_embedded_substreams_rec(item, 0, &mut out);
    out
}

#[derive(Default)]
pub(crate) struct SubstreamTrackerState {
    pub(crate) last_rowid: i64,
    pub(crate) followed_sids: HashSet<String>,
    pub(crate) depth_by_sid: HashMap<String, u8>,
    pub(crate) parent_sids: HashMap<String, HashSet<String>>,
    pub(crate) initialized: bool,
}

#[derive(Default)]
pub(crate) struct CommitSubstreamScanResult {
    pub(crate) promoted_chunks: usize,
    pub(crate) follow_specs: Vec<(String, Item)>,
    pub(crate) populated_sids: HashSet<String>,
}

fn build_substream_follow_spec(
    sub: &EmbeddedSubstreamRef,
    existing_info: Option<&graph_store::StreamInfo>,
    effective_key: Option<[u8; 32]>,
) -> Option<Item> {
    let effective_sh = sub.script_hash.or_else(|| {
        existing_info
            .filter(|i| i.auth_mode == "script")
            .and_then(|i| i.pubkey.as_slice().try_into().ok())
    });
    let effective_pk = sub.pubkey.clone().or_else(|| {
        existing_info
            .filter(|i| i.auth_mode != "script")
            .map(|i| i.pubkey.clone())
    });
    if existing_info.is_none() && effective_pk.is_none() && effective_sh.is_none() {
        return None;
    }
    let effective_encrypted = existing_info
        .map(|i| i.encrypted)
        .unwrap_or(sub.encrypted);
    let effective_rid = sub
        .root_id
        .or_else(|| existing_info.and_then(|i| i.root_id));
    let mut pairs: Vec<(assoc::KeyItem, Item)> = vec![
        (fit!("id"), sub.stream_id.clone().fit()),
        (fit!("encrypted"), Item::derive(effective_encrypted)),
        (fit!("share"), true.fit()),
    ];
    if let Some(pk) = effective_pk {
        pairs.push((fit!("pubkey"), pk.fit()));
    }
    if let Some(sh) = effective_sh {
        pairs.push((fit!("script-hash"), sh.to_vec().fit()));
    }
    if let Some(rid) = effective_rid {
        pairs.push((fit!("root-id"), rid.to_vec().fit()));
    }
    if let Some(k) = effective_key {
        pairs.push((fit!("key"), k.to_vec().fit()));
    }
    Some(assoc::Association::derive_iter(pairs).fit())
}

/// Scans newly committed `nodes` rows (`rowid > state.last_rowid`) for embedded substream references
/// and keys:
/// - Reconciles all 3 key states (inline key, key obtained elsewhere in `stream_keyring`, or blind `opaque_chunks`)
///   with strict persona isolation.
/// - Schedules `stream_follow` specs for unseen substreams up to depth 8 (cycle-guarded by `followed_sids`).
pub(crate) fn scan_commits_for_keys_and_substreams(
    db_path: &Path,
    state: &mut SubstreamTrackerState,
) -> CommitSubstreamScanResult {
    let mut out = CommitSubstreamScanResult::default();
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return out;
    };
    let mut unlocked_streams: Vec<String> = Vec::new();
    let mut queued_follows: HashSet<String> = HashSet::new();

    {
        let mut store = kcats_db::lock_shared_store(&shared);
        if !state.initialized {
            if let Ok(followed) = store.list_followed_streams() {
                for (sid, share) in followed {
                    if share {
                        state.followed_sids.insert(sid);
                    }
                }
            }
            state.initialized = true;
        }
        let rows: Vec<(i64, String, String)> = {
            let Ok(mut stmt) = store.connection().prepare(
                "SELECT n.rowid, i.identifier, n.properties
                 FROM nodes n
                 JOIN identities i ON i.id = n.identity_id
                 WHERE n.rowid > ?1 AND n.op = 'upsert'
                 ORDER BY n.rowid ASC",
            ) else {
                return out;
            };
            let collected = match stmt.query_map([state.last_rowid], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            }) {
                Ok(iter) => iter.flatten().collect(),
                Err(_) => Vec::new(),
            };
            collected
        };

        for (rowid, source_sid, props) in rows {
            if rowid > state.last_rowid {
                state.last_rowid = rowid;
            }
            out.populated_sids.insert(source_sid.clone());
            if !(props.contains("key")
                || props.contains("stream")
                || props.contains("Stream")
                || props.contains("script-hash")
                || props.contains("script_hash"))
            {
                continue;
            }
            let Some(item) = mapper::item_from_properties_json(&props) else {
                continue;
            };
            let subs = extract_embedded_substreams(&item);
            if subs.is_empty() {
                continue;
            }

            // Persona isolation: look up which persona(s) have access to the source stream.
            let source_personas: Vec<String> = store
                .connection()
                .prepare(
                    "SELECT ps.persona_root
                     FROM persona_streams ps
                     JOIN identities i ON i.id = ps.stream_row_id
                     WHERE i.identifier = ?1",
                )
                .ok()
                .and_then(|mut s| {
                    s.query_map([&source_sid], |r| r.get::<_, String>(0))
                        .ok()
                        .map(|it| it.flatten().collect())
                })
                .unwrap_or_default();

            let parent_depth = state.depth_by_sid.get(&source_sid).copied().unwrap_or(0);

            for sub in subs {
                if sub.stream_id == source_sid {
                    continue;
                }
                state
                    .parent_sids
                    .entry(sub.stream_id.clone())
                    .or_default()
                    .insert(source_sid.clone());
                let child_depth = parent_depth.saturating_add(1);
                state
                    .depth_by_sid
                    .entry(sub.stream_id.clone())
                    .and_modify(|d| *d = (*d).min(child_depth))
                    .or_insert(child_depth);

                let existing_info = store.stream_info(&sub.stream_id).ok();
                let stored_key = store
                    .get_keyring(&sub.stream_id)
                    .ok()
                    .flatten()
                    .and_then(|kr| kr.stream_key);

                if let Some(inline_k) = sub.key {
                    if let Some(sk) = stored_key {
                        if sk == inline_k {
                            for p in &source_personas {
                                let _ = store.grant_persona_stream(p, &sub.stream_id);
                            }
                            let promoted = store.unlock_stream(&sub.stream_id, &inline_k).unwrap_or(0);
                            if promoted > 0 {
                                out.promoted_chunks += promoted;
                                out.populated_sids.insert(sub.stream_id.clone());
                                unlocked_streams.push(sub.stream_id.clone());
                            }
                        } else {
                            continue;
                        }
                    } else {
                        if let Some(ref info) = existing_info {
                            if let Some(pk) = sub.pubkey.clone().or_else(|| sub.script_hash.map(|s| s.to_vec())) {
                                if pk != info.pubkey {
                                    continue;
                                }
                            }
                        } else {
                            let Some(pk) = sub.pubkey.clone().or_else(|| sub.script_hash.map(|s| s.to_vec())) else {
                                continue;
                            };
                            let auth_mode = if sub.script_hash.is_some() {
                                "script"
                            } else {
                                RAW_SIG_AUTH_MODE
                            };
                            if store
                                .ensure_stream_with_auth(
                                    &sub.stream_id,
                                    &pk,
                                    "stream",
                                    true,
                                    auth_mode,
                                    sub.root_id.as_ref(),
                                )
                                .is_err()
                            {
                                continue;
                            }
                        }
                        let _ = store.put_keyring(&sub.stream_id, None, Some(&inline_k), None);
                        for p in &source_personas {
                            let _ = store.grant_persona_stream(p, &sub.stream_id);
                        }
                        let promoted = store.unlock_stream(&sub.stream_id, &inline_k).unwrap_or(0);
                        if promoted > 0 {
                            out.promoted_chunks += promoted;
                            out.populated_sids.insert(sub.stream_id.clone());
                            unlocked_streams.push(sub.stream_id.clone());
                        }
                    }
                } else if let Some(sk) = stored_key {
                    // Key already known elsewhere: unlock any buffered opaque_chunks without cross-granting personas.
                    let promoted = store.unlock_stream(&sub.stream_id, &sk).unwrap_or(0);
                    if promoted > 0 {
                        out.promoted_chunks += promoted;
                        out.populated_sids.insert(sub.stream_id.clone());
                        unlocked_streams.push(sub.stream_id.clone());
                    }
                } else if !sub.encrypted {
                    if existing_info.is_none() {
                        if let Some(pk) = sub.pubkey.clone().or_else(|| sub.script_hash.map(|s| s.to_vec())) {
                            let auth_mode = if sub.script_hash.is_some() {
                                "script"
                            } else {
                                RAW_SIG_AUTH_MODE
                            };
                            let _ = store.ensure_stream_with_auth(
                                &sub.stream_id,
                                &pk,
                                "stream",
                                false,
                                auth_mode,
                                sub.root_id.as_ref(),
                            );
                        }
                    }
                    for p in &source_personas {
                        let _ = store.grant_persona_stream(p, &sub.stream_id);
                    }
                } else if existing_info.is_none() {
                    if let Some(pk) = sub.pubkey.clone().or_else(|| sub.script_hash.map(|s| s.to_vec())) {
                        let auth_mode = if sub.script_hash.is_some() {
                            "script"
                        } else {
                            RAW_SIG_AUTH_MODE
                        };
                        let _ = store.ensure_stream_with_auth(
                            &sub.stream_id,
                            &pk,
                            "opaque",
                            true,
                            auth_mode,
                            sub.root_id.as_ref(),
                        );
                    }
                }

                if child_depth <= 8
                    && !state.followed_sids.contains(&sub.stream_id)
                    && !queued_follows.contains(&sub.stream_id)
                {
                    let already_followed_and_shared_db = store
                        .connection()
                        .query_row(
                            "SELECT followed != 0 AND follow_share != 0 FROM identities WHERE identifier = ?1",
                            [&sub.stream_id],
                            |r| r.get::<_, bool>(0),
                        )
                        .unwrap_or(false);
                    if already_followed_and_shared_db {
                        state.followed_sids.insert(sub.stream_id.clone());
                    } else {
                        let updated_info = store.stream_info(&sub.stream_id).ok();
                        let effective_key = sub.key.or(stored_key);
                        if let Some(spec) =
                            build_substream_follow_spec(&sub, updated_info.as_ref(), effective_key)
                        {
                            state.followed_sids.insert(sub.stream_id.clone());
                            queued_follows.insert(sub.stream_id.clone());
                            out.follow_specs.push((sub.stream_id, spec));
                        }
                    }
                }
            }
        }
    }

    for sid in unlocked_streams {
        kcats_db::notify_local_stream(db_path, &sid);
    }
    out
}

/// Scans newly committed `nodes` rows (`rowid > last_rowid`) for embedded stream keys,
/// registers any unseen `(stream_id, key)` into `stream_keyring`, grants `persona_streams`
/// only to the persona(s) owning the source stream, and runs `unlock_stream` to immediately
/// promote any buffered `opaque_chunks`.
#[cfg(test)]
pub(crate) fn index_stream_keys_from_commits_since(
    db_path: &Path,
    last_rowid: i64,
) -> (i64, usize) {
    let mut state = SubstreamTrackerState {
        last_rowid,
        initialized: true,
        ..Default::default()
    };
    let res = scan_commits_for_keys_and_substreams(db_path, &mut state);
    (state.last_rowid, res.promoted_chunks)
}
