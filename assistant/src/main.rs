use clap::Parser;
use directories::ProjectDirs;
use kcats::types::container::pipe::db as kcats_db;
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use subverse_assistant::kcats_driver::KcatsDriver;
use subverse_assistant::localai::{LocalAiClient, LocalAiConfig};
use subverse_assistant::scope_isolation::{ScopeIsolationManager, INTERNAL_RUNS_STREAM_KEY};
use subverse_assistant::state_graph::{KcatsCheckpointBackend, StateGraphEngine};
use subverse_assistant::tools::graph_rag::AskGraphTool;
use subverse_assistant::tools::web::{
    ScrapeWebpageTool, TopicChangeTool, WebClient, WebResearchConfig, WebSearchTool,
};
use subverse_assistant::tools::{SpawnSubtaskTool, ToolRegistry};
use subverse_assistant::weave_router::{WeaveRouter, WeaveTurnObserver};
use subverse_assistant::ASSISTANT_MODULE_KCATS;
use subverse_core::{
    HeadlessNodeConfig, HostNetworkState, HostPowerState, NodeEvent, PlatformHost, QrIntroStage,
    SubverseNode,
};

#[derive(Parser, Debug)]
#[command(
    name = "subverse-assistant",
    version,
    about = "Subverse-native LocalAI research and Graph DB assistant with DB-persisted resumable StateGraph"
)]
struct Cli {
    /// Directory for subverse.db, keystore.json, and subverse.lock
    #[arg(long, env = "SUBVERSE_ASSISTANT_DATA_DIR", value_name = "PATH")]
    data_dir: Option<PathBuf>,

    /// Directory containing graph_node core JSON schemas (including agents_and_workflows.json)
    #[arg(long, env = "SUBVERSE_SCHEMAS_DIR", value_name = "PATH")]
    schemas_dir: Option<PathBuf>,

    /// Directory containing compiled kcats stdlib cache
    #[arg(long, env = "KCATS_CACHE", value_name = "PATH")]
    cache_dir: Option<PathBuf>,

    /// Assistant display name published in Subverse identity metadata
    #[arg(long, env = "SUBVERSE_ASSISTANT_NAME", default_value = "Emitt")]
    name: String,

    /// OpenAI-compatible LocalAI URL (e.g. http://127.0.0.1:8080/v1)
    #[arg(
        long,
        env = "LOCALAI_URL",
        default_value = "http://127.0.0.1:8080/v1"
    )]
    localai_url: String,

    /// API key for LocalAI (if required)
    #[arg(long, env = "LOCALAI_API_KEY", default_value = "not-needed")]
    localai_api_key: String,

    /// Primary LocalAI model identifier (used for `large` reasoning & synthesis states)
    #[arg(long, env = "LOCALAI_MODEL", default_value = "qwen3.8-27b")]
    model: String,

    /// Optional fast LocalAI model for `small` states (defaults to --model with reasoning_effort=none)
    #[arg(long, env = "LOCALAI_SMALL_MODEL")]
    small_model: Option<String>,

    /// Default thinking effort (`none`, `low`, `medium`, `high`)
    #[arg(long, env = "LOCALAI_EFFORT", default_value = "low")]
    effort: String,

    /// Optional Brave Search API key (matches mybot's Brave Search subscription)
    #[arg(long, env = "BRAVE_API_KEY")]
    brave_api_key: Option<String>,

    /// Optional Tavily API key for web search and extraction
    #[arg(long, env = "TAVILY_API_KEY")]
    tavily_api_key: Option<String>,

    /// Optional self-hosted SearXNG URL (e.g. http://localhost:8888)
    #[arg(long, env = "SEARXNG_URL")]
    searxng_url: Option<String>,

    /// Public dataset publisher Root Address to follow globally (repeatable, e.g. English Wikipedia)
    #[arg(long = "follow-publisher", value_name = "ROOT_ADDRESS")]
    follow_publishers: Vec<String>,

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

    /// Print Root Address, Peer ID, Listen multiaddrs, and QR Invite on startup
    #[arg(long, default_value_t = true)]
    print_invite: bool,

    /// Automatically accept QR and peer introductions
    #[arg(long, default_value_t = true)]
    auto_accept_invites: bool,

    /// Half-life in seconds for intermediate thinking/tool progress cards in weaves
    #[arg(long, env = "SUBVERSE_ASSISTANT_STEP_HALF_LIFE", default_value_t = 3600)]
    step_half_life: i64,
}

struct AssistantPlatformHost {
    keystore_path: PathBuf,
    keystore_lock: Mutex<()>,
    event_tx: flume::Sender<NodeEvent>,
}

impl AssistantPlatformHost {
    fn new(data_dir: &Path, event_tx: flume::Sender<NodeEvent>) -> Self {
        let _ = fs::create_dir_all(data_dir);
        Self {
            keystore_path: data_dir.join("keystore.json"),
            keystore_lock: Mutex::new(()),
            event_tx,
        }
    }

    fn read_map(&self) -> BTreeMap<String, String> {
        fs::read_to_string(&self.keystore_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn write_map(&self, map: &BTreeMap<String, String>) -> bool {
        let Ok(raw) = serde_json::to_string_pretty(map) else {
            return false;
        };
        if fs::write(&self.keystore_path, raw).is_err() {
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

impl PlatformHost for AssistantPlatformHost {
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
        let map = self.read_map();
        hex::decode(map.get(&key)?).ok()
    }

    fn secure_set(&self, key: String, value: Vec<u8>) -> bool {
        let Ok(_g) = self.keystore_lock.lock() else {
            return false;
        };
        let mut map = self.read_map();
        map.insert(key, hex::encode(value));
        self.write_map(&map)
    }

    fn set_multicast_lock(&self, _enabled: bool) {}

    fn launch_payment_uri(&self, _uri: String) -> bool {
        false
    }

    fn os_permission_status(
        &self,
        _domain: subverse_core::OsDataDomain,
    ) -> subverse_core::OsPermissionStatus {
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
        // Ignore `StackChanged` (emitted on every `eval_kcats` call!) and mesh/power telemetry
        // events so driver evaluations never trigger self-amplifying router wakeups.
        if matches!(
            event,
            NodeEvent::WeaveUpdated { .. } | NodeEvent::QrIntroChanged | NodeEvent::Notify { .. }
        ) {
            let _ = self.event_tx.send(event);
        }
    }
}

fn acquire_data_dir_lock(data_dir: &Path) -> Result<File, String> {
    fs::create_dir_all(data_dir)
        .map_err(|e| format!("failed creating {}: {e}", data_dir.display()))?;
    let lock_path = data_dir.join("subverse.lock");
    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("failed opening {}: {e}", lock_path.display()))?;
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

fn resolve_data_dir(cli: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli {
        return p;
    }
    if let Some(proj) = ProjectDirs::from("org", "skyrod", "subverse_assistant") {
        return proj.data_local_dir().to_path_buf();
    }
    PathBuf::from(".subverse_assistant")
}

fn resolve_schemas_dir(cli: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli {
        return p;
    }
    for cand in [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas"),
        PathBuf::from("/home/v/workspace/graph_node/schemas"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/schemas"),
    ] {
        if cand.exists() {
            return cand;
        }
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../graph_node/schemas")
}

fn resolve_cache_dir(cli: Option<PathBuf>) -> PathBuf {
    if let Some(p) = cli {
        return p;
    }
    let mut candidates = Vec::new();
    if let Some(proj) = ProjectDirs::from("org", "skyrod", "kcats") {
        candidates.push(proj.data_dir().join("cache"));
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home).join(".local/share/kcats/cache"));
    }
    candidates.push(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../android/app/src/main/assets/cache"),
    );
    subverse_core::resolve_preferred_kcats_cache_dir(&candidates)
        .unwrap_or_else(|| candidates[0].clone())
}

fn print_invite_banner(node: &SubverseNode, data_dir: &Path, wait_for_relay: bool) {
    let start = Instant::now();
    let max_wait = if wait_for_relay {
        Duration::from_millis(3500)
    } else {
        Duration::from_millis(500)
    };
    let mut mesh = node.peer_mesh_status();
    while start.elapsed() < max_wait {
        let has_routable_circuit = mesh.listen_addrs.iter().any(|a| {
            a.matches("/p2p-circuit").count() == 1
                && !a.starts_with("/ip4/127.")
                && !a.starts_with("/ip4/172.1")
                && !a.starts_with("/ip4/172.2")
                && !a.starts_with("/ip4/172.30.")
                && !a.starts_with("/ip4/172.31.")
                && !a.starts_with("/ip6/fe80:")
        });
        if (!wait_for_relay && !mesh.listen_addrs.is_empty())
            || (wait_for_relay && has_routable_circuit)
        {
            std::thread::sleep(Duration::from_millis(75));
            mesh = node.peer_mesh_status();
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
        mesh = node.peer_mesh_status();
    }
    let id = node.public_identity();
    eprintln!("Root Address: {}", id.address);
    eprintln!("Peer ID: {}", mesh.peer_id);
    for addr in &mesh.listen_addrs {
        if addr.contains("/p2p/") || mesh.peer_id.is_empty() {
            eprintln!("Listen: {addr}");
        } else {
            eprintln!("Listen: {addr}/p2p/{}", mesh.peer_id);
        }
    }
    if let QrIntroStage::WaitingForScan { qr_payload, .. } = node.start_qr_introduction() {
        let _ = fs::write(data_dir.join("qr_invite.txt"), format!("{qr_payload}\n"));
        eprintln!("QR Invite: {qr_payload}");
    }
}

fn main() {
    let cli = Cli::parse();
    let data_dir = resolve_data_dir(cli.data_dir);
    let schemas_dir = resolve_schemas_dir(cli.schemas_dir);
    let cache_dir = resolve_cache_dir(cli.cache_dir);

    let _lock_guard = match acquire_data_dir_lock(&data_dir) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };

    if cli.no_default_relay {
        std::env::set_var("SUBVERSE_NO_DEFAULT_RELAY", "1");
    }

    let (event_tx, event_rx) = flume::unbounded::<NodeEvent>();
    let host = Arc::new(AssistantPlatformHost::new(&data_dir, event_tx));
    let db_path = data_dir.join("subverse.db");

    let node = SubverseNode::new_headless(
        HeadlessNodeConfig {
            cache_path: cache_dir.to_string_lossy().to_string(),
            schemas_path: schemas_dir.to_string_lossy().to_string(),
            db_path: db_path.to_string_lossy().to_string(),
            device_name: cli.name.clone(),
            listen_addrs: cli.listen.clone(),
            relays: cli.relay.clone(),
            mdns: !cli.no_mdns,
            use_default_relay: !cli.no_default_relay,
            relay_server: false,
        },
        host,
    );

    if cli.print_invite {
        print_invite_banner(&node, &data_dir, !cli.no_default_relay);
    }

    let driver = KcatsDriver::spawn(node.clone());
    let shared_store = kcats_db::open_shared_store(&db_path)
        .expect("open shared GraphStore for subverse-assistant");

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("subverse-assistant-rt")
        .build()
        .expect("build subverse-assistant tokio runtime");

    rt.block_on(async move {
        // 1. Set public profile & publish counterparty `Assistant` KcatsModule onto `[[role "public"]] stream`
        let _ = driver
            .eval_unit(format!(
                "[[name {}] [icon \"🤖\"] [bio \"Subverse LocalAI Research & Graph Assistant\"]] association set-profile",
                subverse_assistant::kcats_driver::kcats_str(&cli.name)
            ))
            .await;
        if let Err(e) = driver.publish_public_module(ASSISTANT_MODULE_KCATS).await {
            eprintln!("Warning: publishing assistant_module.kcats failed: {e}");
        }

        // 2. Open private local-only checkpoint stream (`[share 🔳] [encrypted ✅]`)
        let runs_stream_id = driver
            .ensure_keyed_stream(
                INTERNAL_RUNS_STREAM_KEY,
                "Assistant WorkflowRun Checkpoints",
                true,
                false,
                true,
            )
            .await
            .expect("open private assistant:runs:v1 checkpoint stream");

        let isolation = Arc::new(ScopeIsolationManager::new(shared_store.clone()));
        isolation.register_internal_stream(&runs_stream_id);

        // 3. Follow any globally configured public dataset publishers
        for pub_root in &cli.follow_publishers {
            let trimmed = pub_root.trim();
            if !trimmed.is_empty() {
                if let Err(e) = driver.follow_peer(trimmed, Some("Publisher"), false).await {
                    eprintln!("Warning: following publisher {trimmed} failed: {e}");
                }
            }
        }

        // 4. Build LocalAI client & tool registry
        let localai = LocalAiClient::new(LocalAiConfig {
            base_url: cli.localai_url.clone(),
            api_key: cli.localai_api_key.clone(),
            large_model: cli.model.clone(),
            small_model: cli
                .small_model
                .clone()
                .unwrap_or_else(|| cli.model.clone()),
            default_effort: cli.effort.clone(),
            ..LocalAiConfig::default()
        })
        .expect("initialize LocalAiClient");

        let web_client = WebClient::new(WebResearchConfig {
            brave_api_key: cli.brave_api_key.clone(),
            tavily_api_key: cli.tavily_api_key.clone(),
            searxng_url: cli.searxng_url.clone(),
            ..WebResearchConfig::default()
        })
        .expect("initialize WebClient");

        let mut tools = ToolRegistry::new();
        tools.register(Arc::new(WebSearchTool::new(web_client.clone())));
        tools.register(Arc::new(ScrapeWebpageTool::new(web_client)));
        tools.register(Arc::new(AskGraphTool));
        tools.register(Arc::new(SpawnSubtaskTool));
        tools.register(Arc::new(TopicChangeTool));

        let checkpoints = Arc::new(KcatsCheckpointBackend::new(driver.clone(), runs_stream_id));
        let observer = Arc::new(WeaveTurnObserver::new(driver.clone(), cli.step_half_life));

        let engine = StateGraphEngine::new(
            cli.name.clone(),
            shared_store,
            isolation.clone(),
            checkpoints,
            localai.clone(),
            tools,
            Some(driver.clone()),
            observer,
        );

        // 5. Resume any interrupted `WorkflowRun`s from `subverse.db` before taking new events!
        match engine.resume_incomplete_runs().await {
            Ok(n) if n > 0 => eprintln!("Resumed {n} interrupted WorkflowRun(s) from subverse.db."),
            Ok(_) => {}
            Err(e) => eprintln!("Warning during WorkflowRun crash recovery: {e}"),
        }

        let own_root = node.public_identity().address;
        eprintln!(
            "subverse-assistant '{}' ready (LocalAI: {} @ {})",
            cli.name,
            cli.model,
            localai.config().api_root()
        );

        let router = WeaveRouter::new(
            node.clone(),
            driver,
            engine,
            isolation,
            localai,
            own_root,
            cli.name,
            cli.auto_accept_invites,
            cli.step_half_life,
            Some(data_dir.join("qr_invite.txt")),
        );

        let router_task = tokio::spawn(router.run_event_loop(event_rx));

        #[cfg(unix)]
        {
            let mut sigterm =
                tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                    .expect("install SIGTERM handler");
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = sigterm.recv() => {}
                _ = router_task => {}
            }
        }
        #[cfg(not(unix))]
        {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = router_task => {}
            }
        }
        eprintln!("Shutting down subverse-assistant...");
    });
}
