#[derive(Debug, Clone, uniffi::Record)]
pub struct HostNetworkState {
    pub online: bool,
    pub metered: bool,
    pub saver: bool,
    /// `"wifi"`, `"cellular"`, `"wired"`, `"other"`, or `None` when offline.
    pub kind: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HostPowerState {
    /// `"battery"`, `"ac"`, or `"unknown"`.
    pub source: String,
    pub level: Option<i64>,
    pub charging: bool,
    pub saver: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct RelayStatusItem {
    pub host_label: String,
    pub transport: String,
    pub confirmed: bool,
    pub rtt_ms: Option<u32>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct RecentSyncItem {
    pub label: String,
    pub direction: String,
    pub detail: String,
    pub age_secs: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PeerMeshStatus {
    pub peer_id: String,
    pub listen_addrs: Vec<String>,
    pub connected_peers: Vec<String>,
    pub nat_status: String,
    pub relay_role: String,
    pub known_peer_count: u32,
    pub reachability_label: String,
    pub is_direct_reachable: bool,
    pub active_relays_for_us: Vec<RelayStatusItem>,
    pub target_relays_for_us: u32,
    pub relaying_for_others_peers: u32,
    pub relaying_for_others_circuits: u32,
    pub relay_pause_reason: Option<String>,
    pub provided_count: u32,
    pub lan_peer_count: u32,
    pub recent_syncs: Vec<RecentSyncItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum WeaveCategory {
    Workspace,
    Dm,
    Group,
    Merchant,
    Agent,
    Custom,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct NotificationPayload {
    pub weave_id: String,
    pub weave_title: String,
    pub avatar_glyph: String,
    pub category: WeaveCategory,
    pub sender_name: Option<String>,
    pub title: String,
    pub body: String,
    pub urgent: bool,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct NotifyTestReport {
    pub valid: bool,
    pub canonical_predicate: String,
    pub matched_count: u32,
    pub total_tested: u32,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum NodeEvent {
    StackChanged { depth: u32 },
    WeaveUpdated { weave_id: String },
    NetworkChanged { state: HostNetworkState },
    PeersChanged { count: u32 },
    Notify { notification: NotificationPayload },
    OnboardingChanged,
    QrIntroChanged,
    DevicePairChanged,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StackPill {
    pub index: u32,
    pub type_name: String,
    pub type_hue: u16,
    pub summary: String,
    pub is_container: bool,
    pub is_append_only: bool,
    pub can_send_to_weave: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum CollectionMode {
    List,
    Grid,
    Table,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SubstreamEntry {
    pub stream_id: String,
    pub title: String,
    pub author: String,
    pub size_bytes: u64,
    pub reshare_allowed: bool,
    pub include_key: bool,
    pub preview_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UiField {
    pub key: String,
    pub value_node: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UiKeyValueRow {
    pub key: String,
    pub value_node: u32,
    pub preview_hint: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UiItemRef {
    pub target_id: String,
    pub stream_id: Option<String>,
    pub author_id: Option<String>,
    pub author_name: String,
    pub target_type: String,
    pub title: String,
    pub item_handle: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ResponseTargetOption {
    pub kind: String,
    pub target_id: String,
    pub label: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ItemRelationsView {
    pub target_id: String,
    pub target_title: String,
    pub responses: Vec<WeaveItem>,
    pub cited_by: Vec<WeaveItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MdLink {
    SubverseCitation {
        target_id: String,
        stream_id: Option<String>,
        item_handle: Option<String>,
    },
    InternalAnchor {
        anchor: String,
    },
    ExternalCopyOnly {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdAnchor {
    pub id: String,
    pub block_index: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdSpan {
    pub text: String,
    pub bold: bool,
    pub italic: bool,
    pub monospace: bool,
    pub strikethrough: bool,
    pub link: Option<MdLink>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MdTableAlign {
    None,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdTableCell {
    pub spans: Vec<MdSpan>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct MdTableRow {
    pub cells: Vec<MdTableCell>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum MdBlock {
    Heading { level: u8, spans: Vec<MdSpan> },
    Paragraph { spans: Vec<MdSpan> },
    CodeBlock { lang: Option<String>, code: String },
    Quote { lines: Vec<MdSpan> },
    ListItem { bullet: String, spans: Vec<MdSpan> },
    Table {
        alignments: Vec<MdTableAlign>,
        headers: Vec<MdTableCell>,
        rows: Vec<MdTableRow>,
    },
    EmbeddedMedia {
        ref_id: String,
        caption: String,
        media_node: Option<u32>,
    },
    ExternalImageBlocked {
        alt: String,
        url: String,
    },
    Rule,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UiMapPoint {
    pub lat: f64,
    pub lon: f64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UiMapTrack {
    pub track_id: String,
    pub color_hex: Option<String>,
    pub points: Vec<UiMapPoint>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct UiMapMarker {
    pub marker_id: String,
    pub lat: f64,
    pub lon: f64,
    pub icon: String,
    pub color_hex: Option<String>,
    pub heading_deg: Option<f64>,
    pub title: String,
    pub subtitle: String,
    pub summary_markdown: String,
    pub doc_node: Option<u32>,
    pub citation_target: Option<String>,
    pub item_handle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MapViewportQuery {
    pub map_id: String,
    pub center_lat: f64,
    pub center_lon: f64,
    pub zoom: f64,
    pub width_px: u32,
    pub height_px: u32,
    pub tile_publisher: Option<String>,
    pub tile_root_stream_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MapRenderedTile {
    pub z: u8,
    pub x: u32,
    pub y: u32,
    pub source_z: u8,
    pub source_x: u32,
    pub source_y: u32,
    pub uv_min_x: f32,
    pub uv_min_y: f32,
    pub uv_max_x: f32,
    pub uv_max_y: f32,
    pub png_bytes: Vec<u8>,
}

/// Fixed native leaf primitives + smart structural containers (`AssociationCard` & `CollectionView`).
/// Child references are arena indices into `UiTree.nodes` so arbitrary nesting crosses FFI cleanly.
#[derive(Debug, Clone, uniffi::Enum)]
pub enum UiKind {
    Text {
        value: String,
        monospace: bool,
    },
    Markdown {
        blocks: Vec<MdBlock>,
        raw_markdown: String,
    },
    Number {
        value: String,
    },
    Bool {
        value: bool,
    },
    Money {
        amount_display: String,
        currency: String,
        sats: Option<u64>,
    },
    Timestamp {
        epoch_ms: i64,
        display: String,
    },
    Image {
        stream_id: String,
        alt: String,
        size_bytes: Option<u64>,
        author: Option<String>,
        reshare_allowed: bool,
        preview_bytes: Option<Vec<u8>>,
    },
    Audio {
        audio_id: String,
        stream_id: String,
        title: String,
        duration_ms: u64,
        waveform: Vec<u8>,
        size_bytes: Option<u64>,
        author: Option<String>,
        reshare_allowed: bool,
        blob_ready: bool,
    },
    Video {
        stream_id: String,
        title: String,
        duration_secs: Option<u32>,
    },
    FileAttachment {
        file_id: String,
        filename: String,
        mime_type: String,
        extension: String,
        byte_size: u64,
        sha256_short: String,
        author: Option<String>,
        reshare_allowed: bool,
        blob_ready: bool,
        has_key: bool,
        open_blocked: bool,
    },
    Location {
        lat: Option<f64>,
        lon: Option<f64>,
        address: String,
    },
    Document {
        doc_id: String,
        stream_id: Option<String>,
        title: String,
        summary: String,
        author_id: String,
        author_name: String,
        published_at_ms: Option<i64>,
        published_at_display: String,
        reading_time_mins: u32,
        hero_media_node: Option<u32>,
        blocks: Vec<MdBlock>,
        anchors: Vec<MdAnchor>,
        raw_markdown: String,
        body_loaded: bool,
    },
    Invoice {
        invoice_id: String,
        bolt11: String,
        fiat_display: String,
        sats: u64,
        memo: String,
        shipping_address: Option<String>,
        paid: bool,
    },
    IntroInvite {
        invite_id: String,
        introducer_address: String,
        introducer_name: String,
        subject_address: String,
        subject_display_name: String,
        note: Option<String>,
        is_own: bool,
        subject_weave_id: Option<String>,
        status: String,
    },
    StreamView {
        stream_id: String,
        title: String,
        total_bytes: u64,
        substreams: Vec<SubstreamEntry>,
        truncated_count: u32,
    },
    PipeView {
        label: String,
        direction: String,
        hint: String,
    },
    Program {
        code: String,
    },
    Message {
        author_id: String,
        author_name: String,
        is_own: bool,
        sent_at_ms: Option<i64>,
        sent_at_display: String,
        content_node: u32,
        signer_id: Option<String>,
        signer_label: Option<String>,
    },
    AssociationCard {
        type_label: Option<String>,
        title: Option<String>,
        metric_node: Option<u32>,
        media_node: Option<u32>,
        description: Option<String>,
        fields: Vec<UiField>,
    },
    CollectionView {
        default_mode: CollectionMode,
        supports_table: bool,
        table_columns: Vec<String>,
        items: Vec<u32>,
        is_set: bool,
        truncated_count: u32,
    },
    DrilldownRef {
        type_name: String,
        type_hue: u16,
        summary: String,
        drill_kcats: Option<String>,
    },
    KeyValueCard {
        type_label: String,
        type_hue: u16,
        subtitle: Option<String>,
        is_error: bool,
        rows: Vec<UiKeyValueRow>,
        truncated_count: u32,
    },
    BytesView {
        byte_len: u64,
        preview: String,
    },
    ProgressBar {
        label: String,
        value: f64,
        detail: String,
        tone: String,
    },
    Map {
        map_id: String,
        title: String,
        initial_center_lat: f64,
        initial_center_lon: f64,
        initial_zoom: f64,
        tile_publisher: Option<String>,
        tile_root_stream_id: Option<String>,
        markers: Vec<UiMapMarker>,
        tracks: Vec<UiMapTrack>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScopeCrumb {
    pub item_id: String,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScopeRollup {
    pub target_id: String,
    pub is_scope: bool,
    pub child_count: u32,
    pub descendant_count: u32,
    pub latest_preview: String,
    pub latest_at_ms: Option<i64>,
    pub latest_at_display: String,
    pub active_status: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UiNode {
    pub id: u32,
    pub kind: UiKind,
    /// Handle into `SubverseNode`'s raw `kcats::Item` registry so pressing `+` pushes raw domain data.
    pub item_handle: Option<String>,
    pub item_id: Option<String>,
    pub responds_to: Option<UiItemRef>,
    pub response_count: u32,
    pub cited_by_count: u32,
    pub on_stack: bool,
    pub sealed_in_tos_stream: bool,
    pub scope_rollup: Option<ScopeRollup>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct UiTree {
    pub root: u32,
    pub nodes: Vec<UiNode>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SpecSlotCheck {
    pub slot_index: u32,
    pub expected_type: String,
    pub param_name: Option<String>,
    pub actual_type: Option<String>,
    pub matches: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WordExample {
    pub code: String,
    pub expected: String,
    pub description: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StackBridge {
    pub code: String,
    pub explanation: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WordCompletion {
    pub word: String,
    pub matched_alias: Option<String>,
    pub module: String,
    pub spec_summary: String,
    pub fits_stack: bool,
    pub doc: Option<String>,
    pub slot_checks: Vec<SpecSlotCheck>,
    pub examples: Vec<WordExample>,
    pub bridges: Vec<StackBridge>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WordModuleCount {
    pub module: String,
    pub count: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WordSuggestionsResult {
    pub words: Vec<SuggestedWord>,
    pub modules: Vec<WordModuleCount>,
    pub draft_projected_types: Vec<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SuggestedWord {
    pub word: String,
    pub label: String,
    pub doc: Option<String>,
    pub is_primary: bool,
    pub is_peer_word: bool,
    pub module: String,
    pub spec_summary: String,
    pub slot_checks: Vec<SpecSlotCheck>,
    pub examples: Vec<WordExample>,
    pub score: i32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WeaveItem {
    pub id: String,
    pub content: UiTree,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WeaveScopeView {
    pub weave_id: String,
    pub focus_id: Option<String>,
    pub breadcrumbs: Vec<ScopeCrumb>,
    pub focused_header: Option<WeaveItem>,
    pub branch_on_input: bool,
    pub active_mode: CollectionMode,
    pub supports_table: bool,
    pub table_columns: Vec<String>,
    pub items: Vec<WeaveItem>,
    pub collection_tree: Option<UiTree>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct WeaveSummary {
    pub weave_id: String,
    pub title: String,
    pub avatar_glyph: String,
    pub peer_root_address: Option<String>,
    pub has_local_input: bool,
    pub is_anonymous: bool,
    pub provenance: String,
    pub preview: String,
    pub source_count: u32,
    pub output_count: u32,
    pub is_running: bool,
    pub is_paused: bool,
    pub is_hidden: bool,
    pub is_deletable: bool,
    pub battery_id: Option<String>,
    pub category: WeaveCategory,
    pub notify_predicate: String,
    pub notify_inherited: bool,
    pub is_muted: bool,
    pub last_notify_error: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct StarterWeaveInfo {
    pub battery_id: String,
    pub weave_id: String,
    pub title: String,
    pub icon: String,
    pub description: String,
    pub default_enabled: bool,
    pub installed: bool,
    pub program_source: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct HistoryEntry {
    pub action_label: String,
    pub kcats_source: String,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct EvalOutcome {
    pub ok: bool,
    pub error_message: Option<String>,
    pub stack_depth: u32,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PublicIdentity {
    pub address: String,
    pub display_name: String,
    pub handle: String,
    pub initials: String,
    pub bio: String,
    pub avatar_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct SchemaSummary {
    pub name: String,
    pub description: String,
    pub stream_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum OnboardingStage {
    Unprovisioned,
    AwaitingBackup {
        words: Vec<String>,
        quiz_index_a: u32,
        quiz_index_b: u32,
    },
    AwaitingProfile {
        root_address: String,
    },
    Ready,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OnboardingStatus {
    pub stage: OnboardingStage,
    pub entropy_events: u32,
    pub entropy_target: u32,
    pub entropy_ready: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProfileFieldKind {
    Phone,
    Email,
    Organization,
    Address,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProfileFieldItem {
    pub kind: ProfileFieldKind,
    pub label: String,
    pub value: String,
    pub publish_public: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ParsedProfileDraft {
    pub display_name: String,
    pub bio: String,
    pub fields: Vec<ProfileFieldItem>,
    pub private_shipping_address: String,
    pub save_shipping_privately: bool,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct AvatarUpload {
    pub file_name: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum QrIntroStage {
    Idle,
    WaitingForScan {
        session_id: String,
        qr_payload: String,
        expires_at_ms: i64,
    },
    Connecting {
        session_id: String,
    },
    Confirming {
        session_id: String,
        peer_address: String,
        peer_display_name: String,
        peer_avatar_bytes: Option<Vec<u8>>,
        sas_emoji: String,
        sas_code: String,
    },
    Completed {
        peer_address: String,
        weave_id: String,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum IntroPolicy {
    Off,
    Ask,
    Auto,
}

impl IntroPolicy {
    pub fn as_str(self) -> &'static str {
        match self {
            IntroPolicy::Off => "off",
            IntroPolicy::Ask => "ask",
            IntroPolicy::Auto => "auto",
        }
    }

    pub fn from_str_or_bool(raw: Option<&str>, legacy_can_introduce: bool) -> Self {
        match raw.map(str::trim).unwrap_or("") {
            s if s.eq_ignore_ascii_case("auto") => IntroPolicy::Auto,
            s if s.eq_ignore_ascii_case("ask") => IntroPolicy::Ask,
            s if s.eq_ignore_ascii_case("off") => IntroPolicy::Off,
            _ => {
                if legacy_can_introduce {
                    IntroPolicy::Ask
                } else {
                    IntroPolicy::Off
                }
            }
        }
    }

    pub fn allows_introductions(self) -> bool {
        !matches!(self, IntroPolicy::Off)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PendingIntroView {
    pub invite_id: String,
    pub introducer_address: String,
    pub introducer_weave_id: String,
    pub introducer_name: String,
    pub subject_address: String,
    pub subject_display_name: String,
    pub note: Option<String>,
    pub sent_at_ms: i64,
    pub status: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ContactProvenance {
    pub address: String,
    pub weave_id: String,
    pub display_name: String,
    pub local_name: String,
    pub method: String,
    pub is_self_introduced: bool,
    pub introduced_by_address: Option<String>,
    pub introduced_by_name: Option<String>,
    pub hop_depth: u32,
    pub intro_policy: IntroPolicy,
    pub can_introduce: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IdentityProfileView {
    pub address: String,
    pub public_display_name: String,
    pub public_bio: String,
    pub public_fields: Vec<ProfileFieldItem>,
    pub overlay_display_name: String,
    pub overlay_bio: String,
    pub overlay_fields: Vec<ProfileFieldItem>,
    pub effective_display_name: String,
    pub has_overlay: bool,
    pub is_contact: bool,
    pub is_own: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LocalProfileOverlayPatch {
    pub display_name: String,
    pub bio: String,
    pub fields: Vec<ProfileFieldItem>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IntroFieldConflict {
    pub party_address: String,
    pub party_label: String,
    pub field_key: String,
    pub field_label: String,
    pub public_value: String,
    pub overlay_value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IntroConflictCheck {
    pub party_a_address: String,
    pub party_b_address: String,
    pub conflicts: Vec<IntroFieldConflict>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IntroFieldChoice {
    pub party_address: String,
    pub field_key: String,
    pub use_overlay: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PairDeviceStage {
    Idle,
    WaitingForExistingDevice {
        session_id: String,
        qr_payload: String,
        expires_at_ms: i64,
    },
    Confirming {
        session_id: String,
        peer_device_name: String,
        sas_emoji: String,
        sas_code: String,
        is_authorizer: bool,
    },
    Completed {
        root_address: String,
        hop_depth: u32,
    },
    Failed {
        message: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DeviceDelegationInfo {
    pub root_address: String,
    pub device_slot_hex: String,
    pub child_hash_b64: String,
    pub hop_depth: u32,
    pub known_device_count: u32,
    pub can_upgrade_to_direct: bool,
    pub supports_chain_delegation: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct VaultDeviceInfo {
    pub device_slot_hex: String,
    pub child_hash_b64: String,
    pub device_name: String,
    pub hop_depth: u32,
    pub is_current_device: bool,
    pub is_revoked: bool,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LinkedIdentityView {
    pub source_address: String,
    pub target_address: String,
    pub verified_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IdentityLinkEvidence {
    pub from_address: String,
    pub from_name: String,
    pub to_address: String,
    pub to_name: String,
    pub role: String,
    pub label: Option<String>,
    pub scope: String,
    pub stream_id: String,
    pub verified_at_ms: i64,
    pub verified_at_display: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IdentityGroupMember {
    pub address: String,
    pub display_name: String,
    pub role: String,
    pub is_local_persona: bool,
    pub is_signer: bool,
    pub is_canonical: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct IdentityResolutionView {
    pub signer_address: String,
    pub signer_name: String,
    pub canonical_address: String,
    pub canonical_name: String,
    pub is_merged: bool,
    pub is_own: bool,
    pub selection_reason: String,
    pub members: Vec<IdentityGroupMember>,
    pub proofs: Vec<IdentityLinkEvidence>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct ExportedFileResult {
    pub ok: bool,
    pub path: Option<String>,
    pub filename: String,
    pub mime_type: String,
    pub byte_size: u64,
    pub open_blocked: bool,
    pub open_block_reason: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct PersonaActionResult {
    pub ok: bool,
    pub error_message: Option<String>,
    pub persona: Option<crate::PersonaInfo>,
    pub weave_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum OsDataDomain {
    Contacts,
    Calendar,
    Location,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum OsPermissionStatus {
    NotDetermined,
    Granted,
    Denied,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OsDomainSyncSummary {
    pub domain: OsDataDomain,
    pub permission: OsPermissionStatus,
    pub entity_count: u32,
    pub last_synced_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NativeLocationExtra {
    pub key: String,
    pub string_val: Option<String>,
    pub float_val: Option<f64>,
    pub int_val: Option<i64>,
    pub bool_val: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct NativeLocationRecord {
    pub lat: f64,
    pub lon: f64,
    pub timestamp_ms: i64,
    pub accuracy_m: Option<f64>,
    pub altitude_m: Option<f64>,
    pub vertical_accuracy_m: Option<f64>,
    pub speed_mps: Option<f64>,
    pub speed_accuracy_mps: Option<f64>,
    pub heading_deg: Option<f64>,
    pub heading_accuracy_deg: Option<f64>,
    pub floor: Option<i32>,
    pub provider: Option<String>,
    pub is_mock: Option<bool>,
    pub msl_altitude_m: Option<f64>,
    pub msl_altitude_accuracy_m: Option<f64>,
    pub elapsed_realtime_ns: Option<i64>,
    pub elapsed_realtime_uncertainty_ns: Option<f64>,
    pub satellites: Option<i32>,
    pub network_location_type: Option<String>,
    pub ellipsoidal_altitude_m: Option<f64>,
    pub is_produced_by_accessory: Option<bool>,
    pub description: Option<String>,
    pub extras: Vec<NativeLocationExtra>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ActiveLocationShareInfo {
    pub stream_id: String,
    pub title: String,
    pub started_at_ms: i64,
    pub expires_at_ms: i64,
    pub point_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativePhoneField {
    pub label: String,
    pub number: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeEmailField {
    pub label: String,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativePostalAddress {
    pub label: String,
    pub street: String,
    pub city: String,
    pub region: String,
    pub postal_code: String,
    pub country: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeContactRecord {
    pub source_id: String,
    pub full_name: String,
    pub first_name: String,
    pub last_name: String,
    pub organization: String,
    pub notes: String,
    pub groups: Vec<String>,
    pub phones: Vec<NativePhoneField>,
    pub emails: Vec<NativeEmailField>,
    pub addresses: Vec<NativePostalAddress>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeAttendeeField {
    pub name: String,
    pub email: String,
    pub status: String,
    pub is_organizer: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeCalendarRecord {
    pub source_id: String,
    pub name: String,
    pub color: Option<String>,
    pub is_primary: bool,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NativeCalendarEventRecord {
    pub source_id: String,
    pub calendar_source_id: String,
    pub calendar_name: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub url: String,
    pub status: String,
    pub is_all_day: bool,
    pub start_epoch_ms: i64,
    pub end_epoch_ms: Option<i64>,
    pub rrule: Option<String>,
    pub reminder_minutes: Vec<u32>,
    pub organizer: Option<NativeAttendeeField>,
    pub attendees: Vec<NativeAttendeeField>,
}
