use clap::Parser;
use directories::ProjectDirs;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, IsTerminal, Read, Write};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, IntroPolicy, NodeEvent, OnboardingStage,
    PersonaProfilePatch, PlatformHost, QrIntroStage, SubverseNode,
};

#[derive(Parser, Debug)]
#[command(
    name = "subverse",
    version,
    about = "General-purpose headless Subverse P2P kcats runtime for bots, servers, and dataset publishers"
)]
struct Cli {
    /// Directory for subverse.db, keystore.json, and subverse.lock
    #[arg(long, value_name = "PATH")]
    data_dir: Option<PathBuf>,

    /// Directory containing graph_node core JSON schemas
    #[arg(long, value_name = "PATH")]
    schemas_dir: Option<PathBuf>,

    /// Directory containing compiled kcats stdlib cache
    #[arg(long, value_name = "PATH")]
    cache_dir: Option<PathBuf>,

    /// Human-readable device name published in local identity metadata
    #[arg(long, value_name = "NAME")]
    name: Option<String>,

    /// Persona root address or label to activate on boot before applying --name or startup scripts
    #[arg(long, value_name = "ADDRESS_OR_LABEL")]
    persona: Option<String>,

    /// libp2p listen multiaddr (repeatable)
    #[arg(long, value_name = "MULTIADDR")]
    listen: Vec<String>,

    /// libp2p circuit relay multiaddr (repeatable)
    #[arg(long, value_name = "MULTIADDR")]
    relay: Vec<String>,

    /// Disable built-in default community relay
    #[arg(long)]
    no_default_relay: bool,

    /// Disable local mDNS peer discovery
    #[arg(long)]
    no_mdns: bool,

    /// Run as a dedicated libp2p circuit relay v2 + Kademlia DHT server
    #[arg(long)]
    relay_server: bool,

    /// Keep running as a daemon after startup program / invite printing until SIGINT or SIGTERM
    #[arg(long)]
    daemon: bool,

    /// Print root address, listen addresses, and a QR contact invite payload
    #[arg(long)]
    print_invite: bool,

    /// Automatically confirm scanned QR introductions and incoming peer introductions
    #[arg(long)]
    auto_accept_invites: bool,

    /// Mint a fresh BIP-39 identity in an empty --data-dir, print the 12-word seed once, and exit
    #[arg(long, conflicts_with = "restore_seed")]
    init_seed: bool,

    /// Restore an identity into an empty --data-dir from a 12-word BIP-39 mnemonic read via stdin
    #[arg(long, conflicts_with = "init_seed")]
    restore_seed: bool,

    /// Evaluate an inline kcats program string and print the resulting stack
    #[arg(short = 'p', long = "program", value_name = "CODE")]
    program: Option<String>,

    /// Evaluate a .kcats script file and print the resulting stack
    #[arg(short = 'f', long = "file", value_name = "PATH")]
    file: Option<PathBuf>,

    /// Start an interactive line-oriented kcats REPL over stdin/stdout
    #[arg(short = 'r', long = "repl")]
    repl: bool,

    /// Start machine-readable length-prefixed framing mode (`<len>\n<utf8>`) compatible with `kcats -i`
    #[arg(short = 'i', long = "interactive")]
    interactive: bool,

    /// Positional .kcats script path (when neither -p nor -f is provided)
    script: Option<PathBuf>,
}

struct HeadlessPlatformHost {
    keystore_path: PathBuf,
    keystore_lock: Mutex<()>,
    event_tx: flume::Sender<NodeEvent>,
}

impl HeadlessPlatformHost {
    fn new(data_dir: &Path, event_tx: flume::Sender<NodeEvent>) -> Self {
        let _ = fs::create_dir_all(data_dir);
        Self {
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

impl PlatformHost for HeadlessPlatformHost {
    fn network_state(&self) -> HostNetworkState {
        HostNetworkState {
            online: true,
            metered: false,
            saver: false,
            kind: Some("wired".to_string()),
        }
    }

    fn power_state(&self) -> HostPowerState {
        HostPowerState {
            source: "ac".to_string(),
            level: None,
            charging: true,
            saver: false,
        }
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

    fn set_multicast_lock(&self, _enabled: bool) {}

    fn launch_payment_uri(&self, _uri: String) -> bool {
        false
    }

    fn os_permission_status(&self, _domain: subverse_core::OsDataDomain) -> subverse_core::OsPermissionStatus {
        subverse_core::OsPermissionStatus::Unsupported
    }

    fn ensure_os_domain_started(&self, _domain: subverse_core::OsDataDomain) -> bool {
        false
    }

    fn stop_os_domain(&self, _domain: subverse_core::OsDataDomain) {}

    fn present_native_add_contact(&self, _contact: subverse_core::NativeContactRecord) -> bool {
        false
    }

    fn present_native_add_calendar_event(
        &self,
        _event: subverse_core::NativeCalendarEventRecord,
    ) -> bool {
        false
    }

    fn on_event(&self, event: NodeEvent) {
        let _ = self.event_tx.send(event);
    }
}

fn resolve_data_dir(cli_dir: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli_dir {
        return p;
    }
    if let Ok(env_dir) = std::env::var("SUBVERSE_DATA_DIR") {
        let trimmed = env_dir.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Some(proj) = ProjectDirs::from("org", "skyrod", "subverse") {
        return proj.data_local_dir().to_path_buf();
    }
    PathBuf::from(".subverse")
}

fn resolve_schemas_dir(cli_dir: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli_dir {
        return p;
    }
    for var in ["SUBVERSE_SCHEMAS_DIR", "SUBVERSE_SCHEMAS"] {
        if let Ok(env_dir) = std::env::var(var) {
            let p = PathBuf::from(env_dir.trim());
            if p.exists() {
                return p;
            }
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

fn resolve_cache_dir(cli_dir: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli_dir {
        return p;
    }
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

fn resolve_device_name(cli_name: Option<String>) -> String {
    if let Some(n) = cli_name {
        let clean = n.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    if let Ok(n) = std::env::var("SUBVERSE_DEVICE_NAME") {
        let clean = n.trim();
        if !clean.is_empty() {
            return clean.to_string();
        }
    }
    let host = fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Server".to_string());
    format!("{host} (Headless)")
}

fn acquire_data_dir_lock(data_dir: &Path) -> Result<File, String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("failed creating data directory {}: {e}", data_dir.display()))?;
    let lock_path = data_dir.join("subverse.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("failed opening lockfile {}: {e}", lock_path.display()))?;
    let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
    if rc != 0 {
        return Err(format!(
            "Another subverse process is already running on {} ({} is locked)",
            data_dir.display(),
            lock_path.display()
        ));
    }
    Ok(file)
}

fn eval_and_print_once(node: &SubverseNode, code: String) -> Result<(), i32> {
    let outcome = node.eval_kcats("workspace".to_string(), code);
    if !outcome.ok {
        eprintln!(
            "{}",
            outcome
                .error_message
                .unwrap_or_else(|| "kcats evaluation failed".to_string())
        );
        return Err(1);
    }
    let out = node.stack_items_edn().join(" ");
    println!("{out}");
    let _ = io::stdout().flush();
    Ok(())
}

fn run_interactive_framed(node: &SubverseNode) {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut len_line = String::new();
    loop {
        len_line.clear();
        match reader.read_line(&mut len_line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        let Ok(len) = len_line.trim().parse::<usize>() else {
            break;
        };
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u8; len];
        if reader.read_exact(&mut buf).is_err() {
            break;
        }
        let Ok(program) = String::from_utf8(buf) else {
            break;
        };
        let outcome = node.eval_kcats("workspace".to_string(), program);
        let reply = if outcome.ok {
            node.stack_items_edn().join(" ")
        } else {
            format!(
                "ERROR: {}",
                outcome
                    .error_message
                    .unwrap_or_else(|| "kcats evaluation failed".to_string())
            )
        };
        println!("{}\n{}", reply.len(), reply);
        let _ = io::stdout().flush();
    }
}

fn run_line_repl(node: &SubverseNode) {
    let stdin = io::stdin();
    let mut reader = BufReader::new(stdin.lock());
    let mut line = String::new();
    loop {
        print!("subverse> ");
        let _ = io::stdout().flush();
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => break,
        }
        if line.trim().is_empty() {
            continue;
        }
        let outcome = node.eval_kcats("workspace".to_string(), line.clone());
        if outcome.ok {
            println!("{}", node.stack_items_edn().join(" "));
        } else {
            eprintln!(
                "Error: {}",
                outcome
                    .error_message
                    .unwrap_or_else(|| "kcats evaluation failed".to_string())
            );
        }
    }
}

fn wait_for_shutdown_signal() {
    let Ok(rt) = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    else {
        return;
    };
    rt.block_on(async {
        #[cfg(unix)]
        {
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("install SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
    });
}

fn format_invite_banner(node: &SubverseNode) -> String {
    let start = Instant::now();
    let mut mesh = node.peer_mesh_status();
    while mesh.listen_addrs.is_empty() && start.elapsed() < Duration::from_millis(500) {
        std::thread::sleep(Duration::from_millis(25));
        mesh = node.peer_mesh_status();
    }
    let id = node.public_identity();
    let qr = node.start_qr_introduction();

    let mut lines = vec![
        format!("Root Address: {}", id.address),
        format!("Peer ID: {}", mesh.peer_id),
    ];
    for addr in &mesh.listen_addrs {
        if addr.contains("/p2p/") || mesh.peer_id.is_empty() {
            lines.push(format!("Listen: {addr}"));
        } else {
            lines.push(format!("Listen: {addr}/p2p/{}", mesh.peer_id));
        }
    }
    if let QrIntroStage::WaitingForScan { qr_payload, .. } = qr {
        lines.push(format!("QR Invite: {qr_payload}"));
    }
    lines.join("\n")
}

fn spawn_auto_accept_worker(
    node: Arc<SubverseNode>,
    event_rx: flume::Receiver<NodeEvent>,
    keep_qr_ready: bool,
) {
    std::thread::Builder::new()
        .name("subverse-auto-accept".to_string())
        .spawn(move || {
            for ev in event_rx {
                if matches!(ev, NodeEvent::QrIntroChanged) {
                    if let QrIntroStage::Confirming {
                        session_id,
                        peer_display_name,
                        ..
                    } = node.qr_intro_status()
                    {
                        let _ = node.confirm_qr_introduction(
                            session_id,
                            peer_display_name,
                            IntroPolicy::Off,
                        );
                        if keep_qr_ready {
                            let _ = node.start_qr_introduction();
                        }
                    }
                }
                for pending in node.pending_introductions() {
                    let _ = node.accept_introduction(
                        pending.invite_id,
                        pending.subject_display_name,
                        IntroPolicy::Off,
                    );
                }
            }
        })
        .ok();
}

fn main() {
    let cli = Cli::parse();
    let data_dir = resolve_data_dir(cli.data_dir);
    let _lock_guard = match acquire_data_dir_lock(&data_dir) {
        Ok(f) => f,
        Err(msg) => {
            eprintln!("{msg}");
            std::process::exit(1);
        }
    };

    let schemas_dir = resolve_schemas_dir(cli.schemas_dir);
    let cache_dir = resolve_cache_dir(cli.cache_dir);
    let explicit_cli_name = cli
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let device_name = resolve_device_name(cli.name);
    let db_path = data_dir.join("subverse.db");

    let (event_tx, event_rx) = flume::unbounded();
    let host = Arc::new(HeadlessPlatformHost::new(&data_dir, event_tx));

    if cli.init_seed || cli.restore_seed {
        let ks_path = data_dir.join("keystore.json");
        if ks_path.exists() {
            eprintln!(
                "Refusing to overwrite existing identity at {}. Remove or choose an empty --data-dir.",
                ks_path.display()
            );
            std::process::exit(1);
        }
        let node = SubverseNode::new(
            cache_dir.to_string_lossy().to_string(),
            schemas_dir.to_string_lossy().to_string(),
            db_path.to_string_lossy().to_string(),
            device_name,
            host.clone(),
        );
        if cli.init_seed {
            for i in 0..32u64 {
                let sample = host.os_entropy(8);
                let _ = node.record_user_entropy(sample, i.wrapping_mul(1_000_003));
            }
            let gen = node.generate_onboarding_seed();
            if !gen.ok {
                eprintln!(
                    "Failed to generate onboarding seed: {}",
                    gen.error_message.unwrap_or_default()
                );
                std::process::exit(1);
            }
            let status = node.onboarding_status();
            let (words, idx_a, idx_b) = match status.stage {
                OnboardingStage::AwaitingBackup {
                    words,
                    quiz_index_a,
                    quiz_index_b,
                } => (words, quiz_index_a as usize, quiz_index_b as usize),
                other => {
                    eprintln!("Unexpected onboarding stage after seed generation: {other:?}");
                    std::process::exit(1);
                }
            };
            let conf = node.confirm_seed_backup(words[idx_a].clone(), words[idx_b].clone());
            if !conf.ok {
                eprintln!(
                    "Failed to finalize seed onboarding: {}",
                    conf.error_message.unwrap_or_default()
                );
                std::process::exit(1);
            }
            let ident = node.public_identity();
            println!("=== Subverse Fresh Identity Initialized ===");
            println!("Data Dir:     {}", data_dir.display());
            println!("Root Address: {}", ident.address);
            println!("12-Word Seed: {}", words.join(" "));
            println!("===========================================");
            println!("WRITE DOWN THE 12-WORD SEED ABOVE AND STORE IT SAFELY.");
            println!("It has been wiped from memory and will NOT be printed again.");
            return;
        } else {
            if io::stdin().is_terminal() {
                eprint!("Enter 12-word BIP-39 mnemonic: ");
                let _ = io::stderr().flush();
            }
            let mut phrase = String::new();
            if io::stdin().read_line(&mut phrase).is_err() {
                eprintln!("Failed to read mnemonic from stdin.");
                std::process::exit(1);
            }
            let clean_phrase = phrase.split_whitespace().collect::<Vec<_>>().join(" ");
            let res = node.restore_from_mnemonic(clean_phrase, String::new());
            if !res.ok {
                eprintln!(
                    "Failed to restore from mnemonic: {}",
                    res.error_message.unwrap_or_default()
                );
                std::process::exit(1);
            }
            let ident = node.public_identity();
            println!("Restored Subverse identity into {}", data_dir.display());
            println!("Root Address: {}", ident.address);
            return;
        }
    }

    let node = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
            device_name,
            listen_addrs: cli.listen,
            relays: cli.relay,
            mdns: !cli.no_mdns,
            use_default_relay: !cli.no_default_relay,
            relay_server: cli.relay_server,
        },
        host,
    );

    if let Some(ref target_persona) = cli.persona {
        let trimmed = target_persona.trim();
        if !trimmed.is_empty() {
            let res = node.switch_active_persona(trimmed.to_string());
            if !res.ok {
                eprintln!(
                    "Failed activating --persona '{}': {}",
                    trimmed,
                    res.error_message.unwrap_or_else(|| "unknown error".to_string())
                );
                std::process::exit(1);
            }
        }
    } else if explicit_cli_name.is_some() {
        // When --name is provided on a multi-persona node without --persona, anchor back to
        // primary Persona 0 so restarts never overwrite a secondary service persona's profile.
        if let Some(p0) = node.personas().into_iter().find(|p| p.index == 0) {
            if node.active_persona().root_address != p0.root_address {
                let _ = node.switch_active_persona(p0.root_address);
            }
        }
    }

    if let Some(target_name) = explicit_cli_name {
        if !node.active_persona().is_anonymous && node.public_identity().display_name != target_name
        {
            let _ = node.apply_profile_patch(PersonaProfilePatch {
                display_name: Some(target_name),
                ..Default::default()
            });
        }
    }

    #[cfg(feature = "connectors")]
    if let Err(err) = subverse_connectors::register_connectors_module(&node) {
        eprintln!("Failed registering connectors module: {err}");
        std::process::exit(1);
    }

    if cli.auto_accept_invites {
        spawn_auto_accept_worker(node.clone(), event_rx, cli.print_invite || cli.daemon);
    }

    let file_path = cli.file.or(cli.script);
    let has_startup_prog = cli.program.is_some() || file_path.is_some();
    let piped_stdin = !io::stdin().is_terminal();
    let initial_root_addr = node.public_identity().address;

    if cli.print_invite {
        let banner = format_invite_banner(&node);
        if has_startup_prog || cli.interactive || (!cli.repl && !cli.daemon && piped_stdin) {
            eprintln!("{banner}");
        } else {
            println!("{banner}");
            let _ = io::stdout().flush();
        }
    }

    if let Some(code) = cli.program {
        if let Err(code) = eval_and_print_once(&node, code) {
            std::process::exit(code);
        }
    }
    if let Some(path) = file_path {
        let src = match fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("Failed reading script {}: {e}", path.display());
                std::process::exit(1);
            }
        };
        if let Err(code) = eval_and_print_once(&node, src) {
            std::process::exit(code);
        }
    }

    // If the startup script switched to a different persona (e.g. a dedicated service persona
    // like "Flight Status"), re-arm QR introduction for that active persona and print its invite.
    if cli.print_invite && has_startup_prog {
        let current_id = node.public_identity();
        if current_id.address != initial_root_addr {
            let banner = format_invite_banner(&node);
            eprintln!("--- Active Persona ({}) ---\n{banner}", current_id.display_name);
        }
    }

    if cli.interactive {
        run_interactive_framed(&node);
    } else if cli.repl {
        run_line_repl(&node);
    } else if cli.daemon {
        wait_for_shutdown_signal();
    } else if !has_startup_prog && !cli.print_invite {
        if piped_stdin {
            let mut buf = String::new();
            if let Err(e) = io::stdin().read_to_string(&mut buf) {
                eprintln!("Failed reading stdin: {e}");
                std::process::exit(1);
            }
            if !buf.trim().is_empty() {
                if let Err(code) = eval_and_print_once(&node, buf) {
                    std::process::exit(code);
                }
            }
        } else {
            run_line_repl(&node);
        }
    }
}
