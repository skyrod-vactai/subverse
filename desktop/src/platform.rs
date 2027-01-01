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
            location_stop_tx: Mutex::new(None),
            monitor_started: AtomicBool::new(false),
        }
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
            let mut status = self.desktop_location_permission_status();
            if status == OsPermissionStatus::NotDetermined {
                if cfg!(test) {
                    return false;
                }
                let (reply_tx, reply_rx) = flume::bounded::<DesktopLocationDecision>(1);
                if self.location_prompt_tx.send(reply_tx).is_err() {
                    return false;
                }
                match reply_rx.recv_timeout(Duration::from_secs(45)) {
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
                    Ok(DesktopLocationDecision::Deny) | Err(_) => {
                        self.session_location_perm.store(2, Ordering::Release);
                        return false;
                    }
                }
            }
            if status != OsPermissionStatus::Granted {
                return false;
            }

            let Some(node_weak) = self.node_weak.lock().unwrap().clone() else {
                return false;
            };
            {
                let mut g = self.location_stop_tx.lock().unwrap();
                if let Some(ref existing) = *g {
                    if !existing.is_closed() {
                        return true;
                    }
                }
                let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
                *g = Some(stop_tx);
                let _ = std::thread::Builder::new()
                    .name("subverse-linux-location".to_string())
                    .spawn(move || {
                        let Ok(rt) = tokio::runtime::Builder::new_current_thread()
                            .enable_all()
                            .build()
                        else {
                            return;
                        };
                        rt.block_on(run_linux_location_worker(node_weak, stop_rx));
                    });
            }
            true
        }
    }
}

#[cfg(target_os = "linux")]
fn linux_location_backend_available() -> bool {
    Path::new("/usr/share/dbus-1/system-services/org.freedesktop.GeoClue2.service").exists()
        || Path::new("/usr/libexec/geoclue").exists()
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_some()
}

#[cfg(target_os = "linux")]
async fn run_linux_location_worker(
    node_weak: Weak<SubverseNode>,
    mut stop_rx: tokio::sync::watch::Receiver<bool>,
) {
    // 1. Try XDG Desktop Portal `org.freedesktop.portal.Location` on the session bus first.
    if run_xdg_portal_location_session(&node_weak, &mut stop_rx).await {
        return;
    }
    if *stop_rx.borrow() {
        return;
    }
    // 2. Fall back to system GeoClue2 (`org.freedesktop.GeoClue2`) if Portal Location isn't active.
    let _ = run_geoclue2_location_session(&node_weak, &mut stop_rx).await;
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
async fn run_xdg_portal_location_session(
    node_weak: &Weak<SubverseNode>,
    stop_rx: &mut tokio::sync::watch::Receiver<bool>,
) -> bool {
    use iced::futures::StreamExt;
    use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

    let Ok(conn) = zbus::Connection::session().await else {
        return false;
    };
    let Ok(portal) = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Location",
    )
    .await
    else {
        return false;
    };
    let Ok(mut loc_signals) = portal.receive_signal("LocationUpdated").await else {
        return false;
    };

    let token_id = std::process::id();
    let mut create_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let session_token = format!("subverse_loc_sess_{token_id}");
    create_opts.insert("session_handle_token", Value::from(session_token.as_str()));
    create_opts.insert("distance-threshold", Value::from(0u32));
    create_opts.insert("time-threshold", Value::from(1u32));
    create_opts.insert("accuracy", Value::from(4u32)); // EXACT

    let Ok(session_path) = portal
        .call::<_, _, OwnedObjectPath>("CreateSession", &(create_opts,))
        .await
    else {
        return false;
    };

    let mut start_opts: HashMap<&str, Value<'_>> = HashMap::new();
    let req_token = format!("subverse_loc_start_{token_id}");
    start_opts.insert("handle_token", Value::from(req_token.as_str()));
    let Ok(req_path) = portal
        .call::<_, _, OwnedObjectPath>("Start", &(&session_path, "", start_opts))
        .await
    else {
        return false;
    };

    // Listen to Request.Response so if the user denies or portal rejects Start, we bail out cleanly.
    let mut req_signals = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        req_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .ok()
    .and_then(|p| futures_lite_or_none(p));

    async fn close_portal_session(conn: &zbus::Connection, session_path: &OwnedObjectPath) {
        if let Ok(sess) = zbus::Proxy::new(
            conn,
            "org.freedesktop.portal.Desktop",
            session_path.as_str(),
            "org.freedesktop.portal.Session",
        )
        .await
        {
            let _: Result<(), _> = sess.call("Close", &()).await;
        }
    }

    let _ = &mut req_signals;
    let req_proxy_opt = zbus::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        req_path.as_str(),
        "org.freedesktop.portal.Request",
    )
    .await
    .ok();
    let mut resp_stream_opt = match req_proxy_opt {
        Some(ref rp) => rp.receive_signal("Response").await.ok(),
        None => None,
    };

    let mut got_any_fix = false;
    loop {
        if *stop_rx.borrow() || node_weak.strong_count() == 0 {
            close_portal_session(&conn, &session_path).await;
            return true;
        }
        tokio::select! {
            _ = stop_rx.changed() => {
                if *stop_rx.borrow() {
                    close_portal_session(&conn, &session_path).await;
                    return true;
                }
            }
            Some(resp_msg) = async {
                match resp_stream_opt.as_mut() {
                    Some(s) => s.next().await,
                    None => std::future::pending().await,
                }
            } => {
                resp_stream_opt = None;
                if let Ok((code, _details)) = resp_msg.body().deserialize::<(u32, HashMap<String, OwnedValue>)>() {
                    if code != 0 {
                        close_portal_session(&conn, &session_path).await;
                        return false;
                    }
                }
            }
            sig_opt = loc_signals.next() => {
                let Some(sig) = sig_opt else {
                    close_portal_session(&conn, &session_path).await;
                    return got_any_fix;
                };
                if let Ok((sig_sess, props)) = sig.body().deserialize::<(OwnedObjectPath, HashMap<String, OwnedValue>)>() {
                    if sig_sess == session_path {
                        if let Some(rec) = portal_map_to_location_record(&props, "xdg_portal") {
                            got_any_fix = true;
                            if let Some(node) = node_weak.upgrade() {
                                let _ = node.sync_native_location(rec);
                            } else {
                                close_portal_session(&conn, &session_path).await;
                                return true;
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn futures_lite_or_none<T>(_v: T) -> Option<()> {
    None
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
) -> bool {
    use iced::futures::StreamExt;
    use zbus::zvariant::OwnedObjectPath;

    let Ok(conn) = zbus::Connection::system().await else {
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
    let Ok(client_path) = mgr.call::<_, _, OwnedObjectPath>("GetClient", &()).await else {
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
        let _: Result<(), _> = mgr.call("DeleteClient", &(&client_path,)).await;
        return false;
    };
    if client.call::<_, _, ()>("Start", &()).await.is_err() {
        let _: Result<(), _> = mgr.call("DeleteClient", &(&client_path,)).await;
        return false;
    };

    if let Ok(initial_loc) = client.get_property::<OwnedObjectPath>("Location").await {
        if let Some(rec) = read_geoclue_location_object(&conn, initial_loc.as_str()).await {
            if let Some(node) = node_weak.upgrade() {
                let _ = node.sync_native_location(rec);
            }
        }
    }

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
            sig_opt = loc_signals.next() => {
                let Some(sig) = sig_opt else {
                    break;
                };
                if let Ok((_old_path, new_path)) = sig.body().deserialize::<(OwnedObjectPath, OwnedObjectPath)>() {
                    if let Some(rec) = read_geoclue_location_object(&conn, new_path.as_str()).await {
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

    let _: Result<(), _> = client.call("Stop", &()).await;
    let _: Result<(), _> = mgr.call("DeleteClient", &(&client_path,)).await;
    true
}
