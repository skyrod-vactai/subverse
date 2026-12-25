use directories::ProjectDirs;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use subverse_core::{
    HostNetworkState, HostPowerState, NativeCalendarEventRecord, NativeContactRecord, NodeEvent,
    OsDataDomain, OsPermissionStatus, PlatformHost,
};

pub struct DesktopPlatformHost {
    data_dir: PathBuf,
    keystore_path: PathBuf,
    keystore_lock: Mutex<()>,
    event_tx: flume::Sender<NodeEvent>,
}

impl DesktopPlatformHost {
    pub fn new(data_dir: &Path, event_tx: flume::Sender<NodeEvent>) -> Self {
        let _ = fs::create_dir_all(data_dir);
        Self {
            data_dir: data_dir.to_path_buf(),
            keystore_path: data_dir.join("keystore.json"),
            keystore_lock: Mutex::new(()),
            event_tx,
        }
    }

    fn read_keystore_map(&self) -> BTreeMap<String, String> {
        let Ok(raw) = fs::read_to_string(&self.keystore_path) else {
            return BTreeMap::new();
        };
        serde_json::from_str(&raw).unwrap_or_default()
    }

    fn write_keystore_map(&self, map: &BTreeMap<String, String>) -> bool {
        let Ok(serialized) = serde_json::to_string_pretty(map) else {
            return false;
        };
        if fs::write(&self.keystore_path, serialized).is_err() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = fs::set_permissions(&self.keystore_path, fs::Permissions::from_mode(0o600));
        }
        true
    }
}

impl PlatformHost for DesktopPlatformHost {
    fn network_state(&self) -> HostNetworkState {
        detect_desktop_network()
    }

    fn power_state(&self) -> HostPowerState {
        detect_desktop_power()
    }

    fn os_entropy(&self, num_bytes: u32) -> Vec<u8> {
        let mut buf = vec![0u8; num_bytes as usize];
        if getrandom::getrandom(&mut buf).is_ok() {
            buf
        } else {
            Vec::new()
        }
    }

    fn secure_get(&self, key: String) -> Option<Vec<u8>> {
        let _g = self.keystore_lock.lock().ok()?;
        let map = self.read_keystore_map();
        let hex_val = map.get(&key)?;
        hex::decode(hex_val).ok()
    }

    fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
        let Ok(_g) = self.keystore_lock.lock() else {
            return false;
        };
        let mut map = self.read_keystore_map();
        map.insert(key, hex::encode(value));
        self.write_keystore_map(&map)
    }

    fn set_multicast_lock(&self, _enabled: bool) {
        // Desktop OSes allow UDP multicast on LAN without a mobile Wi-Fi lock.
    }

    fn launch_payment_uri(&self, uri: String) -> bool {
        #[cfg(target_os = "linux")]
        {
            Command::new("xdg-open").arg(&uri).spawn().is_ok()
        }
        #[cfg(target_os = "macos")]
        {
            Command::new("open").arg(&uri).spawn().is_ok()
        }
        #[cfg(target_os = "windows")]
        {
            Command::new("cmd")
                .args(["/C", "start", "", &uri])
                .spawn()
                .is_ok()
        }
        #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
        {
            let _ = uri;
            false
        }
    }

    fn os_permission_status(&self, _domain: OsDataDomain) -> OsPermissionStatus {
        OsPermissionStatus::Unsupported
    }

    fn ensure_os_domain_started(&self, _domain: OsDataDomain) -> bool {
        false
    }

    fn present_native_add_contact(&self, contact: NativeContactRecord) -> bool {
        let exports_dir = self.data_dir.join("pim_exports");
        let _ = fs::create_dir_all(&exports_dir);
        let slug = subverse_core::vcard::slugify(&contact.full_name);
        let out_path = exports_dir.join(format!("{slug}.vcf"));
        let vcf = subverse_core::vcard::native_contact_to_vcard(&contact);
        if fs::write(&out_path, vcf).is_err() {
            return false;
        }
        if std::env::var_os("SUBVERSE_NO_SPAWN").is_none() {
            let _ = crate::file_io::spawn_desktop_viewer(&out_path.to_string_lossy());
        }
        true
    }

    fn present_native_add_calendar_event(&self, event: NativeCalendarEventRecord) -> bool {
        let exports_dir = self.data_dir.join("pim_exports");
        let _ = fs::create_dir_all(&exports_dir);
        let slug = subverse_core::vcard::slugify(&event.title);
        let out_path = exports_dir.join(format!("{slug}.ics"));
        let ics = subverse_core::ical::native_event_to_ics(&event);
        if fs::write(&out_path, ics).is_err() {
            return false;
        }
        if std::env::var_os("SUBVERSE_NO_SPAWN").is_none() {
            let _ = crate::file_io::spawn_desktop_viewer(&out_path.to_string_lossy());
        }
        true
    }

    fn on_event(&self, event: NodeEvent) {
        let _ = self.event_tx.send(event);
    }
}

fn detect_desktop_network() -> HostNetworkState {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = fs::read_dir("/sys/class/net") {
            let mut saw_any_non_lo = false;
            let mut saw_wifi = false;
            let mut saw_wired = false;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name == "lo" || name.starts_with("docker") || name.starts_with("veth") {
                    continue;
                }
                saw_any_non_lo = true;
                let oper = fs::read_to_string(entry.path().join("operstate"))
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                if oper == "up" || oper == "unknown" {
                    if entry.path().join("wireless").exists() || name.starts_with("wl") {
                        saw_wifi = true;
                    } else {
                        saw_wired = true;
                    }
                }
            }
            if saw_wired {
                return HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wired".to_string()),
                };
            }
            if saw_wifi {
                return HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wifi".to_string()),
                };
            }
            if saw_any_non_lo {
                return HostNetworkState {
                    online: false,
                    metered: false,
                    saver: false,
                    kind: None,
                };
            }
        }
    }

    HostNetworkState {
        online: true,
        metered: false,
        saver: false,
        kind: Some("wired".to_string()),
    }
}

fn detect_desktop_power() -> HostPowerState {
    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = fs::read_dir("/sys/class/power_supply") {
            let mut mains_online = false;
            let mut battery: Option<(Option<i64>, String)> = None;
            for entry in entries.flatten() {
                let p = entry.path();
                let kind = fs::read_to_string(p.join("type"))
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                if kind == "mains" {
                    let online = fs::read_to_string(p.join("online"))
                        .unwrap_or_default()
                        .trim()
                        == "1";
                    if online {
                        mains_online = true;
                    }
                } else if kind == "battery" && battery.is_none() {
                    let level = fs::read_to_string(p.join("capacity"))
                        .ok()
                        .and_then(|s| s.trim().parse::<i64>().ok());
                    let status = fs::read_to_string(p.join("status"))
                        .unwrap_or_default()
                        .trim()
                        .to_lowercase();
                    battery = Some((level, status));
                }
            }
            if let Some((level, status)) = battery {
                let charging = mains_online || status == "charging" || status == "full";
                return HostPowerState {
                    source: if mains_online {
                        "ac".to_string()
                    } else {
                        "battery".to_string()
                    },
                    level,
                    charging,
                    saver: false,
                };
            }
        }
    }

    HostPowerState {
        source: "ac".to_string(),
        level: None,
        charging: true,
        saver: false,
    }
}

pub fn resolve_desktop_data_dir() -> PathBuf {
    if let Ok(override_dir) = std::env::var("SUBVERSE_DATA_DIR") {
        let trimmed = override_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(proj) = ProjectDirs::from("org", "skyrod", "subverse_desktop") {
        return proj.data_local_dir().to_path_buf();
    }
    PathBuf::from(".subverse_desktop")
}

pub fn resolve_kcats_cache_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("KCATS_CACHE") {
        let p = PathBuf::from(env_dir.trim());
        if p.exists() {
            return p;
        }
    }
    let repo_fallback = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../android/app/src/main/assets/cache");
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(proj) = ProjectDirs::from("org", "skyrod", "kcats") {
        candidates.push(proj.data_dir().join("cache"));
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home).join(".local/share/kcats/cache"));
    }
    candidates.push(PathBuf::from("/home/jweiss/.local/share/kcats/cache"));
    candidates.push(PathBuf::from("/home/v/.local/share/kcats/cache"));
    candidates.push(repo_fallback.clone());
    subverse_core::resolve_preferred_kcats_cache_dir(&candidates).unwrap_or(repo_fallback)
}

pub fn resolve_schemas_dir() -> PathBuf {
    if let Ok(env_dir) = std::env::var("SUBVERSE_SCHEMAS") {
        let p = PathBuf::from(env_dir);
        if p.exists() {
            return p;
        }
    }
    let candidates = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas"),
        PathBuf::from("/home/jweiss/workspace/graph_node/schemas"),
        PathBuf::from("/home/v/workspace/graph_node/schemas"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/schemas"),
    ];
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from("/home/jweiss/workspace/graph_node/schemas")
}

pub fn default_device_name() -> String {
    if let Ok(name) = std::env::var("SUBVERSE_DEVICE_NAME") {
        if !name.trim().is_empty() {
            return name.trim().to_string();
        }
    }
    let host = fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| {
            Command::new("hostname")
                .arg("-s")
                .output()
                .ok()
                .filter(|o| o.status.success())
                .and_then(|o| String::from_utf8(o.stdout).ok())
        })
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Desktop".to_string());
    format!("{host} (Workbench)")
}
