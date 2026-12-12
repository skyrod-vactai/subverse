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
            for it in items_vec {
                stream_in
                    .put(it)
                    .into_future()
                    .await
                    .map_err(|e| format!("public stream put failed: {e:?}"))?;
            }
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

    for it in items {
        block_on_tokio(stream_in.put(it.clone()).into_future())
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
        create_populated_substream(peer_assoc, true, false, &[blob_record])?;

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
        create_populated_substream(peer_assoc, true, false, &[blob_record])?;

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
    if is_non_stream_pipe(&item) {
        return Err(
            "Non-stream pipes are local handles and cannot be sent into a conversation."
                .to_string(),
        );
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
            }
            Ok(normalize_wire_item(other))
        }
    }
}

pub(crate) fn serialize_stream_capability_from_store(
    db_path: &Path,
    persona_root: Option<&str>,
    stream_id: &str,
    id_bytes: [u8; 32],
) -> Result<Item, String> {
    let shared = kcats_db::open_shared_store(db_path)
        .map_err(|e| format!("open store for stream capability failed: {e:?}"))?;
    let store = shared
        .lock()
        .map_err(|_| "store lock poisoned".to_string())?;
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
    pk_bytes: [u8; 32],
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
    pk_bytes: [u8; 32],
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

/// Syncs any remote stream capabilities referenced inside `item` into this node's `GraphStore`!
pub(crate) async fn sync_referenced_streams_recursively(
    peer_assoc: &Item,
    db_path: &Path,
    item: &Item,
    depth: u8,
) {
    if depth > 5 {
        return;
    }
    if let Item::List(l) = item {
        if extract_assoc_entries(item).is_none() {
            for elem in l.iter() {
                Box::pin(sync_referenced_streams_recursively(
                    peer_assoc,
                    db_path,
                    elem,
                    depth + 1,
                ))
                .await;
            }
            return;
        }
    }

    let Some(entries) = extract_assoc_entries(item) else {
        return;
    };

    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();

    // 1. Outer `[type Stream]` capability
    if t == "stream" {
        let sh_opt = entries
            .get("script-hash")
            .or_else(|| entries.get("root-id"))
            .and_then(mapper::resolve_bytes_32_field);
        if let (Some(sid), Some(pk)) = (
            entries
                .get("stream_id")
                .or_else(|| entries.get("id"))
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("pubkey")
                .and_then(mapper::resolve_bytes_32_field)
                .or(sh_opt),
        ) {
            let key_opt = entries.get("key").and_then(mapper::resolve_bytes_32_field);
            let unencrypted_explicit = entries
                .get("encrypted")
                .is_some_and(|v| !mapper::item_as_bool(v));
            sync_capability_with_retry_opts(
                peer_assoc,
                db_path,
                sid.clone(),
                pk,
                sh_opt,
                key_opt,
                unencrypted_explicit,
                false,
            )
            .await;

            // Recursively sync any blob_stream_id / contact_stream_id inside the newly synced stream items!
            let inner_items = if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                shared
                    .lock()
                    .map(|g| kcats_db::read_stream_items_from_store(&g, &sid))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            for inner in &inner_items {
                Box::pin(sync_referenced_streams_recursively(
                    peer_assoc,
                    db_path,
                    inner,
                    depth + 1,
                ))
                .await;
            }
        }
    }

    // 2. `Image` binary `blob_stream_id`
    if mapper::resolve_blob_bytes(db_path, &entries).is_none() {
        if let (Some(blob_sid), Some(blob_pk)) = (
            entries
                .get("blob_stream_id")
                .and_then(mapper::resolve_stream_id_field),
            entries
                .get("blob_pubkey")
                .and_then(mapper::resolve_bytes_32_field),
        ) {
            let blob_key = entries
                .get("blob_key")
                .and_then(mapper::resolve_bytes_32_field);
            sync_capability_with_retry(peer_assoc, db_path, blob_sid, blob_pk, None, blob_key, true)
                .await;
        }
    }

    // 3. `Person` decomposed `contact_stream_id`
    if let (Some(c_sid), Some(c_pk)) = (
        entries
            .get("contact_stream_id")
            .and_then(mapper::resolve_stream_id_field),
        entries
            .get("contact_pubkey")
            .and_then(mapper::resolve_bytes_32_field),
    ) {
        let c_key = entries
            .get("contact_key")
            .and_then(mapper::resolve_bytes_32_field);
        sync_capability_with_retry(peer_assoc, db_path, c_sid, c_pk, None, c_key, false).await;
    }

    // 4. Nested association / list values (e.g. `[photo [[type Image] [blob_stream_id ...]]]`)
    for (k, v) in &entries {
        if !is_crypto_bytes_key(k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
            Box::pin(sync_referenced_streams_recursively(
                peer_assoc,
                db_path,
                v,
                depth + 1,
            ))
            .await;
        }
    }
}

pub(crate) fn collect_unresolved_blob_streams(
    db_path: &Path,
    item: &Item,
    out: &mut Vec<String>,
    depth: u8,
) {
    if depth > 5 {
        return;
    }
    if let Item::List(l) = item {
        if extract_assoc_entries(item).is_none() {
            for elem in l.iter() {
                collect_unresolved_blob_streams(db_path, elem, out, depth + 1);
            }
            return;
        }
    }
    let Some(entries) = extract_assoc_entries(item) else {
        return;
    };
    let t = entries
        .get("type")
        .and_then(item_as_str)
        .unwrap_or_default()
        .to_lowercase();
    if t == "stream" {
        if let Some(sid) = entries
            .get("stream_id")
            .or_else(|| entries.get("id"))
            .and_then(mapper::resolve_stream_id_field)
        {
            if let Ok(shared) = kcats_db::open_shared_store(db_path) {
                if let Ok(guard) = shared.lock() {
                    let inner_items = kcats_db::read_stream_items_from_store(&guard, &sid);
                    drop(guard);
                    for inner in &inner_items {
                        collect_unresolved_blob_streams(db_path, inner, out, depth + 1);
                    }
                }
            }
        }
    }
    if let Some(blob_sid) = entries
        .get("blob_stream_id")
        .and_then(mapper::resolve_stream_id_field)
        .filter(|s| !s.is_empty())
    {
        if mapper::resolve_blob_bytes(db_path, &entries).is_none() && !out.contains(&blob_sid) {
            out.push(blob_sid);
        }
    }
    for (k, v) in &entries {
        if !is_crypto_bytes_key(k) && matches!(v, Item::Assoc(_) | Item::List(_)) {
            collect_unresolved_blob_streams(db_path, v, out, depth + 1);
        }
    }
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
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
        let auth_mode = if cap.script_hash.is_some() {
            "script"
        } else {
            "ed25519"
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
        let Ok(mut store) = shared.lock() else {
            return 0;
        };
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
                    "ed25519",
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
        if let Ok(store) = shared.lock() {
            let _ = store.grant_persona_stream(persona_root, stream_id);
        }
    }
}

pub(crate) fn read_stream_with_frontier(db_path: &Path, stream_id: &str) -> (Vec<Item>, u64) {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return (Vec::new(), 0);
    };
    let Ok(store) = shared.lock() else {
        return (Vec::new(), 0);
    };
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
    let Ok(store) = shared.lock() else {
        return 0;
    };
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
        for it in items {
            stream_in
                .put(it.clone())
                .into_future()
                .await
                .map_err(|e| format!("stream put '{}' failed: {e:?}", cap.stream_id))?;
        }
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
pub(crate) struct EmbeddedStreamKey {
    pub(crate) stream_id: String,
    pub(crate) key: [u8; 32],
    pub(crate) pubkey: Option<[u8; 32]>,
    pub(crate) root_id: Option<[u8; 32]>,
    pub(crate) script_hash: Option<[u8; 32]>,
}

fn extract_embedded_stream_keys_rec(item: &Item, depth: u8, out: &mut Vec<EmbeddedStreamKey>) {
    if depth > 6 {
        return;
    }
    if let Some(entries) = extract_assoc_entries(item) {
        let ty = entries.get("type").and_then(item_as_str);
        if matches!(
            ty.as_deref(),
            Some("VaultStream" | "VaultCustomStream" | "VaultFollowedStream")
        ) {
            return;
        }
        // 1. Stream capability: `[type Stream]` (or any assoc with `id`/`stream_id` + `pubkey`/`script-hash` + `key`)
        if let Some(key) = entries.get("key").and_then(extract_bytes_32) {
            if let Some(sid) = entries
                .get("blob_stream_id")
                .and_then(crate::mapper::resolve_stream_id_field)
            {
                if kcats_db::decode_stream_id_32(&sid).is_some() {
                    out.push(EmbeddedStreamKey {
                        stream_id: sid,
                        key,
                        pubkey: entries
                            .get("blob_pubkey")
                            .or_else(|| entries.get("pubkey"))
                            .and_then(extract_bytes_32),
                        root_id: entries.get("root-id").and_then(extract_bytes_32),
                        script_hash: entries.get("script-hash").and_then(extract_bytes_32),
                    });
                }
            } else if ty.as_deref() == Some("Stream")
                || entries.contains_key("pubkey")
                || entries.contains_key("script-hash")
            {
                if let Some(sid) = entries
                    .get("stream_id")
                    .or_else(|| entries.get("stream-id"))
                    .or_else(|| entries.get("id"))
                    .and_then(crate::mapper::resolve_stream_id_field)
                {
                    if kcats_db::decode_stream_id_32(&sid).is_some() {
                        out.push(EmbeddedStreamKey {
                            stream_id: sid,
                            key,
                            pubkey: entries.get("pubkey").and_then(extract_bytes_32),
                            root_id: entries.get("root-id").and_then(extract_bytes_32),
                            script_hash: entries.get("script-hash").and_then(extract_bytes_32),
                        });
                    }
                }
            }
        }
        // 2. DocumentSummary sub-stream pointer (`doc_stream_id` + `doc_key`)
        if let (Some(doc_sid), Some(doc_key)) = (
            entries
                .get("doc_stream_id")
                .and_then(crate::mapper::resolve_stream_id_field),
            entries.get("doc_key").and_then(extract_bytes_32),
        ) {
            if kcats_db::decode_stream_id_32(&doc_sid).is_some() {
                out.push(EmbeddedStreamKey {
                    stream_id: doc_sid,
                    key: doc_key,
                    pubkey: entries.get("doc_pubkey").and_then(extract_bytes_32),
                    root_id: None,
                    script_hash: None,
                });
            }
        }
        // 3. Recurse into container fields (`content`, `attachments`, `hero_image`)
        for field in ["content", "attachments", "hero_image"] {
            if let Some(sub) = entries.get(field) {
                extract_embedded_stream_keys_rec(sub, depth + 1, out);
            }
        }
        return;
    }
    if let Item::List(list) = item {
        for elem in list.iter() {
            extract_embedded_stream_keys_rec(elem, depth + 1, out);
        }
    }
}

pub(crate) fn extract_embedded_stream_keys(item: &Item) -> Vec<EmbeddedStreamKey> {
    let mut out = Vec::new();
    extract_embedded_stream_keys_rec(item, 0, &mut out);
    out
}

/// Scans newly committed `nodes` rows (`rowid > last_rowid`) for embedded stream keys,
/// registers any unseen `(stream_id, key)` into `stream_keyring` (O(1) dedup), grants
/// `persona_streams` only to the persona(s) owning the source stream, and runs
/// `unlock_stream` to immediately promote any buffered `opaque_chunks`.
/// Never auto-follows or initiates network downloads.
pub(crate) fn index_stream_keys_from_commits_since(
    db_path: &Path,
    last_rowid: i64,
) -> (i64, usize) {
    let Ok(shared) = kcats_db::open_shared_store(db_path) else {
        return (last_rowid, 0);
    };
    let mut max_rowid = last_rowid;
    let mut unlocked_streams: Vec<String> = Vec::new();
    let mut total_promoted = 0usize;

    {
        let Ok(mut store) = shared.lock() else {
            return (last_rowid, 0);
        };
        let rows: Vec<(i64, String, String)> = {
            let Ok(mut stmt) = store.connection().prepare(
                "SELECT n.rowid, i.identifier, n.properties
                 FROM nodes n
                 JOIN identities i ON i.id = n.identity_id
                 WHERE n.rowid > ?1 AND n.op = 'upsert'
                 ORDER BY n.rowid ASC",
            ) else {
                return (last_rowid, 0);
            };
            let collected = match stmt.query_map([last_rowid], |r| {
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
            if rowid > max_rowid {
                max_rowid = rowid;
            }
            if !props.contains("key") {
                continue;
            }
            let Some(item) = mapper::item_from_properties_json(&props) else {
                continue;
            };
            let keys = extract_embedded_stream_keys(&item);
            if keys.is_empty() {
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

            for ek in keys {
                // O(1) dedup: if stream_keyring already has a key for this stream_id, skip immediately!
                if store
                    .get_keyring(&ek.stream_id)
                    .ok()
                    .flatten()
                    .and_then(|kr| kr.stream_key)
                    .is_some()
                {
                    continue;
                }
                let exists = store.stream_info(&ek.stream_id).is_ok();
                if !exists {
                    let Some(pk) = ek.pubkey.or(ek.script_hash) else {
                        continue;
                    };
                    let auth_mode = if ek.script_hash.is_some() {
                        "script"
                    } else {
                        "ed25519"
                    };
                    if store
                        .ensure_stream_with_auth(
                            &ek.stream_id,
                            &pk,
                            "stream",
                            true,
                            auth_mode,
                            ek.root_id.as_ref(),
                        )
                        .is_err()
                    {
                        continue;
                    }
                }
                let _ = store.put_keyring(&ek.stream_id, None, Some(&ek.key), None);
                for p in &source_personas {
                    let _ = store.grant_persona_stream(p, &ek.stream_id);
                }
                let promoted = store.unlock_stream(&ek.stream_id, &ek.key).unwrap_or(0);
                if promoted > 0 {
                    total_promoted += promoted;
                    unlocked_streams.push(ek.stream_id);
                }
            }
        }
    }

    for sid in unlocked_streams {
        kcats_db::notify_local_stream(db_path, &sid);
    }
    (max_rowid, total_promoted)
}
