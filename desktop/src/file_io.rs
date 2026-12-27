#[allow(unused_imports)]
use crate::*;
#[allow(unused_imports)]
use iced::widget::column;

impl SubverseDesktop {
    pub(crate) fn ingest_image_from_path(&mut self, path: &Path, send_to_weave: Option<String>) {
        let raw_bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.last_error = Some(format!("Failed reading {}: {e}", path.display()));
                return;
            }
        };
        let reader = match ::image::io::Reader::new(std::io::Cursor::new(&raw_bytes))
            .with_guessed_format()
        {
            Ok(r) => r,
            Err(e) => {
                self.last_error = Some(format!("Failed detecting image format: {e}"));
                return;
            }
        };
        let Some(fmt) = reader.format() else {
            self.last_error = Some(format!("Unrecognized image format: {}", path.display()));
            return;
        };
        let dyn_img = match reader.decode() {
            Ok(img) => img,
            Err(e) => {
                self.last_error = Some(format!("Failed decoding {}: {e}", path.display()));
                return;
            }
        };

        let (w, h) = (dyn_img.width(), dyn_img.height());
        let orig_filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("image.png")
            .to_string();

        let (final_name, mime, final_w, final_h, final_bytes) =
            if w.max(h) > 1600 && raw_bytes.len() > 1_500_000 {
                let resized =
                    dyn_img.resize(1600, 1600, ::image::imageops::FilterType::Lanczos3);
                let mut buf = Vec::new();
                let mut cursor = std::io::Cursor::new(&mut buf);
                if let Err(e) = resized.write_to(&mut cursor, ::image::ImageOutputFormat::Jpeg(85))
                {
                    self.last_error = Some(format!("Failed encoding resized JPEG: {e}"));
                    return;
                }
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("image");
                (
                    format!("{stem}.jpg"),
                    "image/jpeg".to_string(),
                    resized.width(),
                    resized.height(),
                    buf,
                )
            } else {
                match fmt {
                    ::image::ImageFormat::Png => {
                        (orig_filename, "image/png".to_string(), w, h, raw_bytes)
                    }
                    ::image::ImageFormat::Jpeg => {
                        (orig_filename, "image/jpeg".to_string(), w, h, raw_bytes)
                    }
                    ::image::ImageFormat::WebP => {
                        (orig_filename, "image/webp".to_string(), w, h, raw_bytes)
                    }
                    ::image::ImageFormat::Gif => {
                        (orig_filename, "image/gif".to_string(), w, h, raw_bytes)
                    }
                    ::image::ImageFormat::Bmp => {
                        (orig_filename, "image/bmp".to_string(), w, h, raw_bytes)
                    }
                    _ => {
                        let mut buf = Vec::new();
                        let mut cursor = std::io::Cursor::new(&mut buf);
                        if let Err(e) = dyn_img.write_to(&mut cursor, ::image::ImageOutputFormat::Png)
                        {
                            self.last_error = Some(format!("Failed encoding PNG: {e}"));
                            return;
                        }
                        let stem = path
                            .file_stem()
                            .and_then(|s| s.to_str())
                            .filter(|s| !s.is_empty())
                            .unwrap_or("image");
                        (format!("{stem}.png"), "image/png".to_string(), w, h, buf)
                    }
                }
            };

        let outcome = self.node.ingest_shared_image(
            final_name.clone(),
            mime,
            final_w,
            final_h,
            final_bytes,
        );
        if !outcome.ok {
            self.last_error = outcome.error_message;
            self.refresh_stack_and_suggestions();
            return;
        }

        if let Some(wid) = send_to_weave {
            let send_out = self.node.send_stack_slot_to_weave(0, wid.clone());
            if !send_out.ok {
                self.last_error = send_out.error_message;
            } else {
                self.last_error = None;
                self.status_note = Some(format!("Sent image '{final_name}' to {wid}"));
            }
        } else {
            self.last_error = None;
            self.status_note = Some(format!("Imported image '{final_name}' onto Stack"));
        }

        self.selected_slot = 0;
        self.refresh_stack_and_suggestions();
        self.refresh_weaves();
    }

    pub(crate) fn ingest_file_from_path(&mut self, path: &Path, send_to_weave: Option<String>) {
        let raw_bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                self.last_error = Some(format!("Failed reading {}: {e}", path.display()));
                return;
            }
        };
        let is_raster_image = ::image::io::Reader::new(std::io::Cursor::new(&raw_bytes))
            .with_guessed_format()
            .ok()
            .is_some_and(|r| r.format().is_some() && r.decode().is_ok());
        if is_raster_image {
            self.ingest_image_from_path(path, send_to_weave);
            return;
        }

        let orig_filename = path
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("attachment.bin")
            .to_string();

        let outcome =
            self.node
                .ingest_file_attachment(orig_filename.clone(), String::new(), raw_bytes);
        if !outcome.ok {
            self.last_error = outcome.error_message;
            self.refresh_stack_and_suggestions();
            return;
        }

        let kind_label = self
            .node
            .stack_strip()
            .first()
            .map(|p| p.type_name.as_str())
            .unwrap_or("File")
            .to_string();
        if let Some(wid) = send_to_weave {
            let send_out = self.node.send_stack_slot_to_weave(0, wid.clone());
            if !send_out.ok {
                self.last_error = send_out.error_message;
            } else {
                self.last_error = None;
                self.status_note = Some(format!("Sent {kind_label} '{orig_filename}' to {wid}"));
            }
        } else {
            self.last_error = None;
            self.status_note = Some(format!(
                "Attached {kind_label} '{orig_filename}' onto Stack"
            ));
        }

        self.selected_slot = 0;
        self.refresh_stack_and_suggestions();
        self.refresh_weaves();
    }

}

pub(crate) fn spawn_desktop_viewer(path: &str) -> Result<(), String> {
    if cfg!(test) || std::env::var_os("SUBVERSE_NO_SPAWN").is_some() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = std::process::Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = std::process::Command::new("cmd");
        c.args(["/C", "start", "", path]);
        c
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(path);
        c
    };
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed launching viewer for '{path}': {e}"))
}

pub(crate) fn default_downloads_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
}

pub(crate) fn disambiguate_save_path(dir: &Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let (stem, ext_opt) = match filename.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() && !e.is_empty() => (s, Some(e)),
        _ => (filename, None),
    };
    for idx in 1..=999 {
        let alt_name = match ext_opt {
            Some(ext) => format!("{stem} ({idx}).{ext}"),
            None => format!("{stem} ({idx})"),
        };
        let p = dir.join(alt_name);
        if !p.exists() {
            return p;
        }
    }
    dir.join(format!(
        "{stem}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    ))
}

pub(crate) fn set_writable_user_perms(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
    }
    #[cfg(not(unix))]
    {
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_readonly(false);
        std::fs::set_permissions(path, perms)
    }
}

pub(crate) fn choose_and_copy_save_destination(
    src_path: &Path,
    filename: &str,
) -> Result<Option<String>, String> {
    let downloads = default_downloads_dir();
    let suggested = downloads.join(filename);
    let suggested_str = suggested.to_string_lossy().to_string();

    let dest_opt = match std::process::Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--title=Save Copy",
            &format!("--filename={suggested_str}"),
        ])
        .output()
    {
        Ok(o) if o.status.success() => {
            let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if raw.is_empty() {
                None
            } else {
                Some(PathBuf::from(raw))
            }
        }
        Ok(o) if o.status.code() == Some(1) => None,
        Ok(_) | Err(_) => {
            let _ = std::fs::create_dir_all(&downloads);
            Some(disambiguate_save_path(&downloads, filename))
        }
    };

    let Some(dest_path) = dest_opt else {
        return Ok(None);
    };
    if let Some(parent) = dest_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating destination folder: {e}"))?;
    }
    if dest_path.exists() {
        let _ = set_writable_user_perms(&dest_path);
    }
    std::fs::copy(src_path, &dest_path)
        .map_err(|e| format!("Failed copying to '{}': {e}", dest_path.display()))?;
    set_writable_user_perms(&dest_path)
        .map_err(|e| format!("Saved copy but failed setting writable permissions: {e}"))?;
    Ok(Some(dest_path.to_string_lossy().to_string()))
}

