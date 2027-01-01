use directories::ProjectDirs;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;
use subverse_core::{
    HostNetworkState, HostPowerState, NativeCalendarEventRecord, NativeContactRecord,
    NativeLocationExtra, NativeLocationRecord, NodeEvent, OsDataDomain, OsPermissionStatus,
    PlatformHost, SubverseNode,
};

const LOCATION_PERM_KEYSTORE_KEY: &str = "os_perm_location_v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DesktopLocationDecision {
    AllowAlways,
    AllowSession,
    Deny,
}

pub struct DesktopPlatformHost {
    data_dir: PathBuf,
    keystore_path: PathBuf,
    keystore_lock: Mutex<()>,
    event_tx: flume::Sender<NodeEvent>,
    location_prompt_tx: flume::Sender<flume::Sender<DesktopLocationDecision>>,
    node_weak: Mutex<Option<Weak<SubverseNode>>>,
    /// `0` = defer to keystore, `1` = granted for session, `2` = denied for session.
    session_location_perm: AtomicU8,
    /// Test-only mode: `0` = fast-fail (`false`), `1` = prompt & fail provider, `2` = prompt & emit synthetic fix.
    #[cfg(test)]
    test_location_mode: AtomicU8,
    location_stop_tx: Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    monitor_started: AtomicBool,
}

impl DesktopPlatformHost {
    #[allow(dead_code)]
    pub fn new(data_dir: &Path, event_tx: flume::Sender<NodeEvent>) -> Self {
        let (prompt_tx, _) = flume::unbounded();
        Self::new_with_location_prompts(data_dir, event_tx, prompt_tx)
    }

    pub fn new_with_location_prompts(
        data_dir: &Path,
        event_tx: flume::Sender<NodeEvent>,
        location_prompt_tx: flume::Sender<flume::Sender<DesktopLocationDecision>>,
    ) -> Self {
        let _ = fs::create_dir_all(data_dir);
        Self {
            data_dir: data_dir.to_path_buf(),
            keystore_path: data_dir.join("keystore.json"),
            keystore_lock: Mutex::new(()),
            event_tx,
            location_prompt_tx,
            node_weak: Mutex::new(None),
            session_location_perm: AtomicU8::new(0),
            #[cfg(test)]
            test_location_mode: AtomicU8::new(0),
            location_stop_tx: Mutex::new(None),
            monitor_started: AtomicBool::new(false),
        }
    }

    #[cfg(test)]
    pub fn set_test_location_mode(&self, mode: u8) {
        self.test_location_mode.store(mode, Ordering::Release);
        self.session_location_perm.store(0, Ordering::Release);
    }

    pub fn start_monitoring(&self, node: Arc<SubverseNode>) {
        *self.node_weak.lock().unwrap() = Some(Arc::downgrade(&node));
        if cfg!(test) || self.monitor_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let weak_node = Arc::downgrade(&node);
        drop(node);
        let _ = std::thread::Builder::new()
            .name("subverse-net-monitor".to_string())
            .spawn(move || run_desktop_network_monitor(weak_node));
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

    fn os_permission_status(&self, domain: OsDataDomain) -> OsPermissionStatus {
        match domain {
            OsDataDomain::Contacts | OsDataDomain::Calendar => OsPermissionStatus::Unsupported,
            OsDataDomain::Location => self.desktop_location_permission_status(),
        }
    }

    fn ensure_os_domain_started(&self, domain: OsDataDomain) -> bool {
        match domain {
            OsDataDomain::Contacts | OsDataDomain::Calendar => false,
            OsDataDomain::Location => self.ensure_desktop_location_started(),
        }
    }

    fn stop_os_domain(&self, domain: OsDataDomain) {
        if domain == OsDataDomain::Location {
            if let Some(stop_tx) = self.location_stop_tx.lock().unwrap().take() {
                let _ = stop_tx.send(true);
            }
        }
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

#[derive(Debug, Clone, PartialEq, Eq)]
struct DesktopNetworkSignature {
    online: bool,
    metered: bool,
    saver: bool,
    kind: Option<String>,
    route_v4: Option<Ipv4Addr>,
    route_v6: Option<Ipv6Addr>,
}

fn is_virtual_non_carrier_iface(name: &str) -> bool {
    name == "lo"
        || name.starts_with("docker")
        || name.starts_with("veth")
        || name.starts_with("virbr")
        || name.starts_with("br-")
        || name.starts_with("podman")
        || name.starts_with("cni")
        || name.starts_with("flannel")
        || name.starts_with("tun")
        || name.starts_with("tap")
        || name.starts_with("wg")
        || name.starts_with("tailscale")
        || name.starts_with("zt")
        || name.starts_with("dummy")
}

fn probe_active_route_ips() -> (Option<Ipv4Addr>, Option<Ipv6Addr>) {
    let v4 = UdpSocket::bind("0.0.0.0:0")
        .ok()
        .and_then(|sock| {
            sock.connect("1.1.1.1:80").ok()?;
            match sock.local_addr().ok()? {
                SocketAddr::V4(sa) => {
                    let ip = *sa.ip();
                    (!ip.is_unspecified() && !ip.is_loopback() && !ip.is_link_local()).then_some(ip)
                }
                _ => None,
            }
        });
    let v6 = UdpSocket::bind("[::]:0")
        .ok()
        .and_then(|sock| {
            sock.connect("[2001:4860:4860::8888]:80").ok()?;
            match sock.local_addr().ok()? {
                SocketAddr::V6(sa) => {
                    let ip = *sa.ip();
                    let seg0 = ip.segments()[0];
                    (!ip.is_unspecified()
                        && !ip.is_loopback()
                        && !ip.is_multicast()
                        && (seg0 & 0xffc0) != 0xfe80)
                        .then_some(ip)
                }
                _ => None,
            }
        });
    (v4, v6)
}

fn detect_desktop_network_with_sig() -> (HostNetworkState, DesktopNetworkSignature) {
    let (route_v4, route_v6) = probe_active_route_ips();
    let has_route = route_v4.is_some() || route_v6.is_some();

    #[cfg(target_os = "linux")]
    {
        if let Ok(entries) = fs::read_dir("/sys/class/net") {
            let mut saw_any_non_lo = false;
            let mut saw_wifi = false;
            let mut saw_wired = false;
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name == "lo" {
                    continue;
                }
                saw_any_non_lo = true;
                if is_virtual_non_carrier_iface(&name) {
                    continue;
                }
                let oper = fs::read_to_string(entry.path().join("operstate"))
                    .unwrap_or_default()
                    .trim()
                    .to_lowercase();
                let carrier_up = oper == "up"
                    || (oper == "unknown"
                        && fs::read_to_string(entry.path().join("carrier"))
                            .unwrap_or_default()
                            .trim()
                            == "1");
                if carrier_up {
                    if entry.path().join("wireless").exists() || name.starts_with("wl") {
                        saw_wifi = true;
                    } else {
                        saw_wired = true;
                    }
                }
            }
            let state = if saw_wired {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wired".to_string()),
                }
            } else if saw_wifi {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("wifi".to_string()),
                }
            } else if has_route {
                HostNetworkState {
                    online: true,
                    metered: false,
                    saver: false,
                    kind: Some("other".to_string()),
                }
            } else if saw_any_non_lo {
                HostNetworkState {
                    online: false,
                    metered: false,
                    saver: false,
                    kind: None,
                }
            } else {
                HostNetworkState {
                    online: has_route,
                    metered: false,
                    saver: false,
                    kind: has_route.then(|| "wired".to_string()),
                }
            };
            let sig = DesktopNetworkSignature {
                online: state.online,
                metered: state.metered,
                saver: state.saver,
                kind: state.kind.clone(),
                route_v4,
                route_v6,
            };
            return (state, sig);
        }
    }

    let state = HostNetworkState {
        online: has_route || !cfg!(unix),
        metered: false,
        saver: false,
        kind: if has_route || !cfg!(unix) {
            Some("wired".to_string())
        } else {
            None
        },
    };
    let sig = DesktopNetworkSignature {
        online: state.online,
        metered: state.metered,
        saver: state.saver,
        kind: state.kind.clone(),
        route_v4,
        route_v6,
    };
    (state, sig)
}

fn detect_desktop_network() -> HostNetworkState {
    detect_desktop_network_with_sig().0
}

#[cfg(target_os = "linux")]
fn open_linux_netlink_route_socket() -> Option<std::os::fd::OwnedFd> {
    use std::os::fd::{FromRawFd, OwnedFd};
    unsafe {
        let fd = libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_DGRAM | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        );
        if fd < 0 {
            return None;
        }
        let owned = OwnedFd::from_raw_fd(fd);
        let mut addr: libc::sockaddr_nl = std::mem::zeroed();
        addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
        addr.nl_groups = (libc::RTMGRP_LINK
            | libc::RTMGRP_IPV4_IFADDR
            | libc::RTMGRP_IPV6_IFADDR
            | libc::RTMGRP_IPV4_ROUTE
            | libc::RTMGRP_IPV6_ROUTE) as u32;
        if libc::bind(
            fd,
            (&addr as *const libc::sockaddr_nl).cast::<libc::sockaddr>(),
            std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
        ) < 0
        {
            return None;
        }
        let tv = libc::timeval {
            tv_sec: 2,
            tv_usec: 0,
        };
        let _ = libc::setsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&tv as *const libc::timeval).cast::<libc::c_void>(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        );
        Some(owned)
    }
}

fn run_desktop_network_monitor(weak_node: std::sync::Weak<SubverseNode>) {
    let (_, mut last_sig) = detect_desktop_network_with_sig();

    #[cfg(target_os = "linux")]
    if let Some(nl_sock) = open_linux_netlink_route_socket() {
        use std::os::fd::AsRawFd;
        let raw_fd = nl_sock.as_raw_fd();
        let mut buf = [0u8; 4096];
        loop {
            if weak_node.strong_count() == 0 {
                return;
            }
            let n = unsafe {
                libc::recv(
                    raw_fd,
                    buf.as_mut_ptr().cast::<libc::c_void>(),
                    buf.len(),
                    0,
                )
            };
            if n > 0 {
                // Coalesce rapid link + DHCP/SLAAC route bursts into one clean notification.
                std::thread::sleep(Duration::from_millis(180));
                unsafe {
                    while libc::recv(
                        raw_fd,
                        buf.as_mut_ptr().cast::<libc::c_void>(),
                        buf.len(),
                        libc::MSG_DONTWAIT,
                    ) > 0
                    {}
                }
            }
            let Some(node) = weak_node.upgrade() else {
                return;
            };
            let (next_state, next_sig) = detect_desktop_network_with_sig();
            if next_sig != last_sig {
                last_sig = next_sig;
                node.notify_network_changed(next_state);
            }
        }
    }

    loop {
        std::thread::sleep(Duration::from_secs(2));
        let Some(node) = weak_node.upgrade() else {
            return;
        };
        let (next_state, next_sig) = detect_desktop_network_with_sig();
        if next_sig != last_sig {
            last_sig = next_sig;
            node.notify_network_changed(next_state);
        }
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
        PathBuf::from("/home/v/workspace/graph_node/schemas"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/schemas"),
    ];
    for c in candidates {
        if c.exists() {
            return c;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas")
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

impl DesktopPlatformHost {
    fn desktop_location_permission_status(&self) -> OsPermissionStatus {
        #[cfg(not(target_os = "linux"))]
        {
            return OsPermissionStatus::Unsupported;
        }
        #[cfg(target_os = "linux")]
        {
            match self.session_location_perm.load(Ordering::Acquire) {
                1 => return OsPermissionStatus::Granted,
                2 => return OsPermissionStatus::Denied,
                _ => {}
            }
            if let Some(bytes) = self.secure_get(LOCATION_PERM_KEYSTORE_KEY.to_string()) {
                match std::str::from_utf8(&bytes).unwrap_or("").trim() {
                    "granted" => return OsPermissionStatus::Granted,
                    "denied" => return OsPermissionStatus::Denied,
                    _ => {}
                }
            }
            if !linux_location_backend_available() {
                return OsPermissionStatus::Unsupported;
            }
            OsPermissionStatus::NotDetermined
        }
    }

    fn ensure_desktop_location_started(&self) -> bool {
        #[cfg(not(target_os = "linux"))]
        {
            return false;
        }
        #[cfg(target_os = "linux")]
        {
            #[cfg(test)]
            let test_mode = self.test_location_mode.load(Ordering::Acquire);
            #[cfg(not(test))]
            let test_mode = 0u8;

            let mut status = if cfg!(test) && test_mode > 0 {
                match self.session_location_perm.load(Ordering::Acquire) {
                    1 => OsPermissionStatus::Granted,
                    2 => OsPermissionStatus::Denied,
                    _ => OsPermissionStatus::NotDetermined,
                }
            } else {
                self.desktop_location_permission_status()
            };
            if status == OsPermissionStatus::NotDetermined {
                if cfg!(test) && test_mode == 0 {
                    return false;
                }
                let (reply_tx, reply_rx) = flume::bounded::<DesktopLocationDecision>(1);
                if self.location_prompt_tx.send(reply_tx).is_err() {
                    return false;
                }
                let wait_dur = if cfg!(test) {
                    Duration::from_secs(5)
                } else {
                    Duration::from_secs(45)
                };
                match reply_rx.recv_timeout(wait_dur) {
                    Ok(DesktopLocationDecision::AllowAlways) => {
                        let _ = self.secure_set(
                            LOCATION_PERM_KEYSTORE_KEY.to_string(),
                            b"granted".to_vec(),
                        );
                        self.session_location_perm.store(1, Ordering::Release);
                        status = OsPermissionStatus::Granted;
                    }
                    Ok(DesktopLocationDecision::AllowSession) => {
                        self.session_location_perm.store(1, Ordering::Release);
                        status = OsPermissionStatus::Granted;
                    }
                    Ok(DesktopLocationDecision::Deny) => {
                        self.session_location_perm.store(2, Ordering::Release);
                        return false;
                    }
                    Err(_) => {
                        // Prompt timed out or channel dropped without an explicit Deny:
                        // leave `session_location_perm` undetermined so retrying prompts again.
                        return false;
                    }
                }
            }
            if status != OsPermissionStatus::Granted {
                return false;
            }

            #[cfg(test)]
            if test_mode > 0 {
                if test_mode == 2 {
                    if let Some(node) = self.node_weak.lock().unwrap().as_ref().and_then(Weak::upgrade) {
                        let _ = node.sync_native_location(NativeLocationRecord {
                            lat: 35.6812,
                            lon: 139.7671,
                            timestamp_ms: 1_798_800_000_000,
                            accuracy_m: Some(12.0),
                            altitude_m: None,
                            vertical_accuracy_m: None,
                            speed_mps: None,
                            speed_accuracy_mps: None,
                            heading_deg: None,
                            heading_accuracy_deg: None,
                            floor: None,
                            provider: Some("test_portal".to_string()),
                            is_mock: Some(true),
                            msl_altitude_m: None,
                            msl_altitude_accuracy_m: None,
                            elapsed_realtime_ns: None,
                            elapsed_realtime_uncertainty_ns: None,
                            satellites: None,
                            network_location_type: None,
                            ellipsoidal_altitude_m: None,
                            is_produced_by_accessory: None,
                            description: Some("Synthetic test fix".to_string()),
                            extras: Vec::new(),
                        });
                    }
                    return true;
                }
                return false;
            }

            ensure_linux_desktop_entry_installed();

            let Some(node_weak) = self.node_weak.lock().unwrap().clone() else {
                return false;
            };
            let startup_rx = {
                let mut g = self.location_stop_tx.lock().unwrap();
                if let Some(ref existing) = *g {
                    if !existing.is_closed() {
                        return true;
                    }
                }
                let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
                let (startup_tx, startup_rx) = flume::bounded::<bool>(1);
                *g = Some(stop_tx);
                let _ = std::thread::Builder::new()
                    .name("subverse-linux-location".to_string())
                    .spawn(move || {
                        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        else {
                            let _ = startup_tx.send(false);
                            return;
                        };
                        rt.block_on(run_linux_location_worker(node_weak, stop_rx, startup_tx));
                    });
                startup_rx
            };
            match startup_rx.recv_timeout(Duration::from_secs(38)) {
                Ok(true) => true,
                _ => {
                    if let Some(stop_tx) = self.location_stop_tx.lock().unwrap().take() {
                        let _ = stop_tx.send(true);
                    }
                    false
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn ensure_linux_desktop_entry_installed() {
    if cfg!(test) {
        return;
    }
    let apps_dir = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|base| base.join("applications"));
    let Some(apps_dir) = apps_dir else {
        return;
    };
    let entry_path = apps_dir.join("org.skyrod.subverse.desktop");
    if entry_path.exists() {
        return;
    }
    let _ = fs::create_dir_all(&apps_dir);
    let exe_str = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|| "subverse-desktop".to_string());
    let contents = format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Version=1.0\n\
         Name=Subverse\n\
         Comment=Decentralized Post-Quantum Messaging & Workspace\n\
         Exec={exe_str}\n\
         Terminal=false\n\
         Categories=Network;InstantMessaging;\n\
         X-Geoclue-Reason=Read or share your current or live location when requested in Subverse.\n"
    );
    let _ = fs::write(&entry_path, contents);
}

#[cfg(target_os = "linux")]
fn linux_location_backend_available() -> bool {
    Path::new("/usr/share/dbus-1/system-services/org.freedesktop.GeoClue2.service").exists()
        || Path::new("/usr/libexec/geoclue").exists()
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortalLocationOutcome {
    StartedWithFix,
    RejectedOrNoFix,
    PortalUnavailable,
}

#[cfg(target_os = "linux")]
async fn run_linux_location_worker(
    node_weak: Weak<SubverseNode>,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
    startup_tx: flume::Sender<bool>,
) {
    // 1. Try XDG Desktop Portal `org.freedesktop.portal.Location` on the session bus first.
    match run_xdg_portal_location_session(&node_weak, &mut stop_rx, &startup_tx).await {
        PortalLocationOutcome::StartedWithFix => return,
        PortalLocationOutcome::RejectedOrNoFix => {
            // Portal handled the request and either the user/OS rejected permission or the
            // underlying location daemon produced no fix; do not double-wait on GeoClue2.
            let _ = startup_tx.send(false);
            return;
        }
        PortalLocationOutcome::PortalUnavailable => {}
    }
    if *stop_rx.borrow() {
        let _ = startup_tx.send(false);
        return;
    }
    // 2. Fall back to system GeoClue2 (`org.freedesktop.GeoClue2`) on non-portal desktops.
    if !run_geoclue2_location_session(&node_weak, &mut stop_rx, &startup_tx).await {
        let _ = startup_tx.send(false);
    }
}

#[cfg(target_os = "linux")]
fn parse_variant_f64(val: &zbus::zvariant::OwnedValue) -> Option<f64> {
    use zbus::zvariant::Value;
    match &**val {
        Value::F64(f) if f.is_finite() => Some(*f),
        Value::I64(i) => Some(*i as f64),
        Value::U64(u) => Some(*u as f64),
        Value::I32(i) => Some(*i as f64),
        Value::U32(u) => Some(*u as f64),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn parse_variant_timestamp_ms(val: &zbus::zvariant::OwnedValue) -> Option<i64> {
    use zbus::zvariant::Value;
    if let Value::Structure(s) = &**val {
        let fields = s.fields();
        if fields.len() >= 2 {
            let secs = match &fields[0] {
                Value::U64(u) => Some(*u as i64),
                Value::I64(i) => Some(*i),
                _ => None,
            }?;
            let micros = match &fields[1] {
                Value::U64(u) => Some(*u as i64),
                Value::I64(i) => Some(*i),
                _ => None,
            }
            .unwrap_or(0);
            if secs > 0 {
                return Some(secs.saturating_mul(1000).saturating_add(micros / 1000));
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn portal_map_to_location_record(
    props: &HashMap<String, zbus::zvariant::OwnedValue>,
    provider_name: &str,
) -> Option<NativeLocationRecord> {
    use zbus::zvariant::Value;
    let lat = props.get("Latitude").and_then(parse_variant_f64)?;
    let lon = props.get("Longitude").and_then(parse_variant_f64)?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) {
        return None;
    }
    let accuracy_m = props
        .get("Accuracy")
        .and_then(parse_variant_f64)
        .filter(|&a| a >= 0.0 && a < 1.0e9);
    // GeoClue2/Portal uses `-f64::MAX` (`-1.7976931348623157e308`) when Altitude is unknown.
    let altitude_m = props
        .get("Altitude")
        .and_then(parse_variant_f64)
        .filter(|&a| a > -1.0e100 && a < 1.0e9);
    let speed_mps = props
        .get("Speed")
        .and_then(parse_variant_f64)
        .filter(|&s| s >= 0.0 && s < 1.0e6);
    let heading_deg = props
        .get("Heading")
        .and_then(parse_variant_f64)
        .filter(|&h| (0.0..=360.0).contains(&h));
    let description = props.get("Description").and_then(|v| match &**v {
        Value::Str(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
        _ => None,
    });
    let timestamp_ms = props
        .get("Timestamp")
        .and_then(parse_variant_timestamp_ms)
        .unwrap_or_else(|| {
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0)
        });

    let mut extras = Vec::new();
    for (k, v) in props {
        if matches!(
            k.as_str(),
            "Latitude"
                | "Longitude"
                | "Accuracy"
                | "Altitude"
                | "Speed"
                | "Heading"
                | "Description"
                | "Timestamp"
        ) {
            continue;
        }
        let extra = match &**v {
            Value::Str(s) if !s.trim().is_empty() => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: Some(s.trim().to_string()),
                float_val: None,
                int_val: None,
                bool_val: None,
            }),
            Value::Bool(b) => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: None,
                int_val: None,
                bool_val: Some(*b),
            }),
            Value::F64(f) if f.is_finite() => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: Some(*f),
                int_val: None,
                bool_val: None,
            }),
            Value::I64(i) => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: None,
                int_val: Some(*i),
                bool_val: None,
            }),
            Value::U64(u) => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: None,
                int_val: Some(*u as i64),
                bool_val: None,
            }),
            Value::I32(i) => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: None,
                int_val: Some(*i as i64),
                bool_val: None,
            }),
            Value::U32(u) => Some(NativeLocationExtra {
                key: format!("linux_{}", k.to_ascii_lowercase()),
                string_val: None,
                float_val: None,
                int_val: Some(*u as i64),
                bool_val: None,
            }),
            _ => None,
        };
        if let Some(ex) = extra {
            extras.push(ex);
        }
    }

    Some(NativeLocationRecord {
        lat,
        lon,
        timestamp_ms,
        accuracy_m,
        altitude_m,
        vertical_accuracy_m: None,
        speed_mps,
        speed_accuracy_mps: None,
        heading_deg,
        heading_accuracy_deg: None,
        floor: None,
        provider: Some(provider_name.to_string()),
        is_mock: None,
        msl_altitude_m: None,
        msl_altitude_accuracy_m: None,
        elapsed_realtime_ns: None,
        elapsed_realtime_uncertainty_ns: None,
        satellites: None,
        network_location_type: None,
        ellipsoidal_altitude_m: None,
        is_produced_by_accessory: None,
        description,
        extras,
    })
}

#[cfg(target_os = "linux")]
fn xdg_portal_sender_slug(conn: &zbus::Connection) -> Option<String> {
    let unique = conn.unique_name()?;
    Some(
        unique
            .as_str()
            .trim_start_matches(':')
            .chars()
            .map(|c| if c == '.' { '_' } else { c })
            .collect(),
    )
}

#[cfg(target_os = "linux")]
async fn run_xdg_portal_location_session(
    node_weak: &Weak<SubverseNode>,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    startup_tx: &flume::Sender<bool>,
) -> PortalLocationOutcome {
    use iced::futures::StreamExt;
    use std::sync::atomic::AtomicU64;
    use zbus::zvariant::{ObjectPath, OwnedObjectPath, OwnedValue, Value};

    static PORTAL_SEQ: AtomicU64 = AtomicU64::new(1);

    let Ok(Ok(conn)) = tokio::time::timeout(Duration::from_secs(3), zbus::Connection::session()).await else {
        return PortalLocationOutcome::PortalUnavailable;
    };
    let Some(sender_slug) = xdg_portal_sender_slug(&conn) else {
        return PortalLocationOutcome::PortalUnavailable;
    };
    let Ok(portal) = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Location",
    )
    .await
    else {
        return PortalLocationOutcome::PortalUnavailable;
    };
    let Ok(mut loc_signals) = portal.receive_signal("LocationUpdated").await else {
        return PortalLocationOutcome::PortalUnavailable;
    };

    let pid = std::process::id();
    let seq = PORTAL_SEQ.fetch_add(1, Ordering::Relaxed);
    let create_req_token = format!("subverse_loc_creq_{pid}_{seq}");
    let session_token = format!("subverse_loc_sess_{pid}_{seq}");
    let start_req_token = format!("subverse_loc_sreq_{pid}_{seq}");

    let create_req_path =
        format!("/org/freedesktop/portal/desktop/request/{sender_slug}/{create_req_token}");
    let fallback_session_path =
        format!("/org/freedesktop/portal/desktop/session/{sender_slug}/{session_token}");
    let start_req_path =
        format!("/org/freedesktop/portal/desktop/request/{sender_slug}/{start_req_token}");

    let create_req_proxy_opt = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        create_req_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .ok();
    let mut create_resp_stream_opt = match create_req_proxy_opt.as_ref() {
        Some(p) => p.receive_signal("Response").await.ok(),
        None => None,
    };

    // Per `org.freedesktop.portal.Location` v1:
    // - `CreateSession` takes `session_handle_token`, `distance-threshold`, `time-threshold`,
    //   and `accuracy` (`5` = `EXACT`) and returns the `Session` object path directly (`out o`).
    let mut create_opts: HashMap<&str, Value<'_>> = HashMap::new();
    create_opts.insert("session_handle_token", Value::from(session_token.as_str()));
    create_opts.insert("distance-threshold", Value::from(0u32));
    create_opts.insert("time-threshold", Value::from(1u32));
    create_opts.insert("accuracy", Value::from(5u32)); // EXACT

    let Ok(Ok(created_handle)) = tokio::time::timeout(
        Duration::from_secs(4),
        portal.call::<_, _, OwnedObjectPath>("CreateSession", &(create_opts,)),
    )
    .await
    else {
        return PortalLocationOutcome::PortalUnavailable;
    };

    let session_path_str: String = if created_handle.as_str().contains("/session/") {
        created_handle.as_str().to_string()
    } else if let Some(ref mut resp_stream) = create_resp_stream_opt {
        match tokio::time::timeout(Duration::from_secs(4), resp_stream.next()).await {
            Ok(Some(msg)) => {
                let Ok((code, details)) = msg
                    .body()
                    .deserialize::<(u32, HashMap<String, OwnedValue>)>()
                else {
                    return PortalLocationOutcome::PortalUnavailable;
                };
                if code != 0 {
                    return PortalLocationOutcome::RejectedOrNoFix;
                }
                details
                    .get("session_handle")
                    .and_then(|v| match &**v {
                        Value::Str(s) if !s.is_empty() => Some(s.to_string()),
                        Value::ObjectPath(p) => Some(p.as_str().to_string()),
                        _ => None,
                    })
                    .unwrap_or(fallback_session_path)
            }
            _ => return PortalLocationOutcome::PortalUnavailable,
        }
    } else {
        created_handle.as_str().to_string()
    };
    drop(create_resp_stream_opt);

    let Ok(session_obj_path) = ObjectPath::try_from(session_path_str.as_str()) else {
        return PortalLocationOutcome::PortalUnavailable;
    };
    let session_owned_path = OwnedObjectPath::from(session_obj_path);

    async fn close_portal_session(conn: &zbus::Connection, session_path: &str) {
        if let Ok(sess) = zbus::Proxy::new(
            conn,
            "org.freedesktop.portal.Desktop",
            session_path,
            "org.freedesktop.portal.Session",
        )
        .await
        {
            let _ = tokio::time::timeout(Duration::from_secs(2), sess.call::<_, _, ()>("Close", &())).await;
        }
    }

    // Subscribe to `Start`'s `org.freedesktop.portal.Request::Response` BEFORE calling `Start`.
    let Ok(start_req_proxy) = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        start_req_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    else {
        close_portal_session(&conn, &session_path_str).await;
        return PortalLocationOutcome::PortalUnavailable;
    };
    let Ok(mut start_resp_stream) = start_req_proxy.receive_signal("Response").await else {
        close_portal_session(&conn, &session_path_str).await;
        return PortalLocationOutcome::PortalUnavailable;
    };

    let mut start_opts: HashMap<&str, Value<'_>> = HashMap::new();
    start_opts.insert("handle_token", Value::from(start_req_token.as_str()));
    if tokio::time::timeout(
        Duration::from_secs(4),
        portal.call::<_, _, OwnedObjectPath>("Start", &(&session_owned_path, "", start_opts)),
    )
    .await
    .map(|r| r.is_ok())
    != Ok(true)
    {
        close_portal_session(&conn, &session_path_str).await;
        return PortalLocationOutcome::PortalUnavailable;
    }

    let mut start_confirmed = false;
    let mut got_any_fix = false;
    // Allow up to 30s while waiting for `Start`'s Request::Response (in case the desktop
    // environment displays a native system permission dialog), then tighten to 6s once `Start`
    // confirms `code == 0` so disabled/unavailable location providers fail promptly.
    let mut initial_deadline = tokio::time::Instant::now() + Duration::from_secs(30);

    let finish = |got_fix: bool| -> PortalLocationOutcome {
        if got_fix {
            PortalLocationOutcome::StartedWithFix
        } else {
            PortalLocationOutcome::RejectedOrNoFix
        }
    };

    loop {
        if *stop_rx.borrow() || node_weak.strong_count() == 0 {
            close_portal_session(&conn, &session_path_str).await;
            return finish(got_any_fix);
        }
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    close_portal_session(&conn, &session_path_str).await;
                    return finish(got_any_fix);
                }
            }
            _ = tokio::time::sleep_until(initial_deadline), if !got_any_fix => {
                close_portal_session(&conn, &session_path_str).await;
                return PortalLocationOutcome::RejectedOrNoFix;
            }
            Some(resp_msg) = async {
                if start_confirmed {
                    std::future::pending().await
                } else {
                    start_resp_stream.next().await
                }
            } => {
                start_confirmed = true;
                if let Ok((code, _details)) = resp_msg.body().deserialize::<(u32, HashMap<String, OwnedValue>)>() {
                    if code != 0 {
                        close_portal_session(&conn, &session_path_str).await;
                        return PortalLocationOutcome::RejectedOrNoFix;
                    }
                }
                if !got_any_fix {
                    initial_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
                }
            }
            sig_opt = loc_signals.next() => {
                let Some(sig) = sig_opt else {
                    close_portal_session(&conn, &session_path_str).await;
                    return finish(got_any_fix);
                };
                if let Ok((sig_sess, props)) = sig.body().deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>() {
                    if sig_sess.as_str() == session_path_str {
                        if let Some(rec) = portal_map_to_location_record(&props, "xdg_portal") {
                            if !got_any_fix {
                                got_any_fix = true;
                                let _ = startup_tx.send(true);
                            }
                            if let Some(node) = node_weak.upgrade() {
                                let _ = node.sync_native_location(rec);
                            } else {
                                close_portal_session(&conn, &session_path_str).await;
                                return PortalLocationOutcome::StartedWithFix;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
async fn read_geoclue_location_object(
    conn: &zbus::Connection,
    loc_path: &str,
) -> Option<NativeLocationRecord> {
    use zbus::zvariant::OwnedValue;
    if loc_path.is_empty() || loc_path == "/" {
        return None;
    }
    let props_proxy = zbus::Proxy::new(
        conn,
        "org.freedesktop.GeoClue2",
        loc_path,
        "org.freedesktop.DBus.Properties",
    )
    .await
    .ok()?;
    let all_props: HashMap<String, OwnedValue> = props_proxy
        .call("GetAll", &("org.freedesktop.GeoClue2.Location",))
        .await
        .ok()?;
    portal_map_to_location_record(&all_props, "geoclue2")
}

#[cfg(target_os = "linux")]
async fn run_geoclue2_location_session(
    node_weak: &Weak<SubverseNode>,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
    startup_tx: &flume::Sender<bool>,
) -> bool {
    use iced::futures::StreamExt;
    use zbus::zvariant::OwnedObjectPath;

    let Ok(Ok(conn)) = tokio::time::timeout(Duration::from_secs(3), zbus::Connection::system()).await else {
        return false;
    };
    let Ok(mgr) = zbus::Proxy::new(
        &conn,
        "org.freedesktop.GeoClue2",
        "/org/freedesktop/GeoClue2/Manager",
        "org.freedesktop.GeoClue2.Manager",
    )
    .await
    else {
        return false;
    };
    let Ok(Ok(client_path)) = tokio::time::timeout(
        Duration::from_secs(4),
        mgr.call::<_, _, OwnedObjectPath>("GetClient", &()),
    )
    .await
    else {
        return false;
    };
    let Ok(client) = zbus::Proxy::new(
        &conn,
        "org.freedesktop.GeoClue2",
        client_path.as_str(),
        "org.freedesktop.GeoClue2.Client",
    )
    .await
    else {
        return false;
    };
    let _ = client.set_property("DesktopId", "org.skyrod.subverse").await;
    let _ = client.set_property("RequestedAccuracyLevel", 8u32).await;
    let _ = client.set_property("DistanceThreshold", 0u32).await;
    let _ = client.set_property("TimeThreshold", 1u32).await;

    let Ok(mut loc_signals) = client.receive_signal("LocationUpdated").await else {
        let _ = tokio::time::timeout(Duration::from_secs(2), mgr.call::<_, _, ()>("DeleteClient", &(&client_path,))).await;
        return false;
    };
    if tokio::time::timeout(Duration::from_secs(6), client.call::<_, _, ()>("Start", &()))
        .await
        .map(|r| r.is_ok())
        != Ok(true)
    {
        let _ = tokio::time::timeout(Duration::from_secs(2), mgr.call::<_, _, ()>("DeleteClient", &(&client_path,))).await;
        return false;
    };

    let mut got_any_fix = false;
    if let Ok(initial_loc) = client.get_property::<OwnedObjectPath>("Location").await {
        if let Some(rec) = read_geoclue_location_object(&conn, initial_loc.as_str()).await {
            got_any_fix = true;
            let _ = startup_tx.send(true);
            if let Some(node) = node_weak.upgrade() {
                let _ = node.sync_native_location(rec);
            }
        }
    }

    let initial_deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        if *stop_rx.borrow() || node_weak.strong_count() == 0 {
            break;
        }
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    break;
                }
            }
            _ = tokio::time::sleep_until(initial_deadline), if !got_any_fix => {
                break;
            }
            sig_opt = loc_signals.next() => {
                let Some(sig) = sig_opt else {
                    break;
                };
                if let Ok((_old_path, new_path)) = sig.body().deserialize::<(OwnedObjectPath, OwnedObjectPath)>() {
                    if let Some(rec) = read_geoclue_location_object(&conn, new_path.as_str()).await {
                        if !got_any_fix {
                            got_any_fix = true;
                            let _ = startup_tx.send(true);
                        }
                        if let Some(node) = node_weak.upgrade() {
                            let _ = node.sync_native_location(rec);
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    let _ = tokio::time::timeout(Duration::from_secs(2), client.call::<_, _, ()>("Stop", &())).await;
    let _ = tokio::time::timeout(Duration::from_secs(2), mgr.call::<_, _, ()>("DeleteClient", &(&client_path,))).await;
    got_any_fix
}
