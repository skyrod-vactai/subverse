mod audio_io;
mod map_widget;
mod onboarding;
mod platform;
mod selectable_text;
mod theme;
mod ui_tree;
mod visual_hash;
mod file_io;
mod tooltips;
mod update;
mod views_chrome;
mod views_modals;
mod views_workspace;
#[cfg(test)]
mod tests;

use audio_io::{AudioPlayer, VoiceRecorder};
use iced::advanced::text::highlighter;
use iced::advanced::widget::{operation, Id as WidgetId, Operation};
use iced::futures::stream;
use iced::keyboard;
use iced::mouse;
use iced::widget::{
    button, column, container, horizontal_rule, horizontal_space, image as iced_image,
    mouse_area, opaque, pane_grid, row, scrollable, stack, text_editor, text_input, vertical_rule,
    Column, Row, Space,
};
use iced::{
    Alignment, Background, Color, ContentFit, Element, Font, Length, Padding, Point, Rectangle,
    Subscription, Task, Theme,
};
use onboarding::{
    view_broker_intro_modal, view_intro_policy_picker, view_link_device_modal,
    view_onboarding_overlay, view_online_accept_modal, view_persona_profile_modal,
    view_qr_intro_modal, BrokerIntroModalState, OnboardingAction, OnboardingUiState,
    PendingOnlineAccept, ProfileModalMode, WelcomeChoice,
};
use platform::{
    default_device_name, resolve_desktop_data_dir, resolve_kcats_cache_dir, resolve_schemas_dir,
    DesktopLocationDecision, DesktopPlatformHost,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use subverse_core::{
    ActiveLocationShareInfo, AvatarUpload, CollectionMode, ContactProvenance,
    DeviceDelegationInfo, EvalOutcome, HistoryEntry, HostNetworkState, IntroIdentityChoice,
    IntroPolicy, ItemRelationsView, NodeEvent, NotificationPayload, OnboardingStage,
    PairDeviceStage, PeerMeshStatus, PendingIntroView, PersonaBadgeInfo, PersonaInfo, PlatformHost,
    ProfileFieldItem, ProfileFieldKind, PublicIdentity, ResponseTargetOption, SchemaSummary,
    StackPill, StarterWeaveInfo, SubverseNode, SuggestedWord, UiKind, UiTree, WeaveItem,
    WeavePersonaStatus, WeaveScopeView, WeaveSummary, WordCompletion, WordModuleCount,
};
use theme::{
    card_box, chip_box, configure_emoji_fonts, drop_target_box, floating_pill_box, hue_to_color,
    panel_box, peer_word_button, primary_button, subtle_button, txt as text, view_mode_icon,
    with_rich_tooltip, with_tooltip, KcatsEmojiHighlighter, Palette, EMOJI_FONT,
};
use ui_tree::{
    format_pill_colon_label, format_pill_paren_label, is_empty_list_pill, is_empty_list_summary,
    md_anchor_container_id, pill_summary_label, render_ui_tree, scalar_preview, DocScope, UiAction,
    UiRenderCtx,
};

#[allow(unused_imports)]
use file_io::*;

pub(crate) const MAX_VISIBLE_COMPLETIONS: usize = 8;
pub(crate) const KC_QUERY_SCHEMAS: &str = "schemas graph-query";
pub(crate) const KC_QUERY_PHOTOS: &str = "photos trusted graph-query [[i] 🔍] 🚜 ▶️";
pub(crate) const KC_INSPECT_IDENTITY: &str = "identity graph-query first [i] 🔍";

pub(crate) fn schema_inspect_kcats(name: &str) -> String {
    let quoted = serde_json::to_string(name).unwrap_or_else(|_| {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    });
    format!("{quoted} schema graph-query first [t] 🔍")
}
#[allow(unused_imports)]
use tooltips::*;
#[allow(unused_imports)]
use views_modals::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IdePane {
    Sidebar,
    Inspector,
    Workbench,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Weaves,
    Schemas,
    History,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TopDrawer {
    Mesh,
    Identity,
}

#[derive(Debug, Clone)]
enum Message {
    NodeEvent(NodeEvent),
    ToggleTheme,
    ToggleDrawer(TopDrawer),
    SelectSidebarTab(SidebarTab),
    SchemaFilterChanged(String),
    FocusWorkbench,
    SelectWeave(String),
    SetWeaveFocus(String, Option<String>),
    PopWeaveFocus(String),
    SetWeaveScopeMode(String, CollectionMode),
    SwitchActivePersona(String),
    ToggleNewPersonaForm,
    OpenEditProfileModal,
    NewPersonaNameChanged(String),
    NewPersonaGlyphChanged(String),
    CreateNamedPersonaSubmit,
    CreateAnonymousPersona,
    UnmaskWeaveAs(String),
    InputDraftChanged(String),
    SendToWeave,
    PushWeavePipe,
    InspectWeaveProgram,
    EditWeaveNotifyPolicy,
    ToggleStarterWeaves,
    EnableBatteryWeave(String),
    ToggleHiddenWeaves,
    SetWeaveHidden(String, bool),
    RequestDeleteWeave(String),
    CancelDeleteWeave,
    ConfirmDeleteWeave(String),
    ResumeWeave(String),
    StackPillPressed(u32),
    StackDragMoved(Point),
    StackDragReleased,
    WeaveDropTargetEnter(String),
    WeaveDropTargetExit(String),
    StackSlotDropTargetEnter(u32),
    StackSlotDropTargetExit(u32),
    ToggleWorkbenchInspector,
    ToggleStackEdit,
    DropStackSlot(u32),
    MoveStackSlot { from: u32, to: u32 },
    SwapTopTwo,
    PutTosInto(u32),
    SendSlotToWeave(u32),
    RunWord(String),
    InsertWord(String),
    ChipWordClicked(String),
    ToggleWordsExpanded,
    SelectWordModule(Option<String>),
    InspectWord(String),
    CloseInspectedWord,
    EditorAction(text_editor::Action),
    EditorOpenBracket,
    EditorCloseBracket,
    EditorBackspace,
    AcceptSelectedCompletion,
    AcceptCompletion(String),
    CompletionTab { reverse: bool },
    CompletionNext,
    CompletionPrev,
    DismissCompletions,
    HistoryPrev,
    HistoryNext,
    LoadEditorText(String),
    RunEditor,
    EvalFinished { outcome: EvalOutcome },
    ClearEditor,
    DismissError,
    RelayInputChanged(String),
    ConnectRelay,
    ToggleBootstrapRelays,
    RemoveSavedRelay(String),
    PollMeshDrawer,
    WindowFocused,
    MapConvergenceTick,
    RefreshMesh,
    UiTreeAction(UiAction),
    CloseLightbox,
    OpenDocComposer,
    CloseDocComposer,
    DocComposerTitleChanged(String),
    DocComposerSummaryChanged(String),
    DocComposerEditorAction(text_editor::Action),
    DocComposerInsertSnippet(String),
    DocComposerTogglePreview,
    SaveDocumentToStack,
    CloseDocReader,
    DocReaderBack,
    CloseRelationsModal,
    SelectResponseTarget(usize),
    ResponseDraftChanged(String),
    SubmitTextResponse,
    SubmitStackTosResponse,
    CancelResponseDraft,
    ToggleWeaveDocExpand(String),
    StartVoiceRecording,
    StopVoiceRecording,
    CancelVoiceRecording,
    AudioTick,
    PickImageFile { send_to_weave: Option<String> },
    ImageFilePicked {
        path: Option<PathBuf>,
        error: Option<String>,
        send_to_weave: Option<String>,
    },
    ImageFileDropped(PathBuf),
    PickAnyFile { send_to_weave: Option<String> },
    AnyFilePicked {
        path: Option<PathBuf>,
        error: Option<String>,
        send_to_weave: Option<String>,
    },
    FileOpenFinished {
        filename: String,
        result: Result<String, String>,
    },
    FileSaveFinished {
        filename: String,
        result: Result<Option<String>, String>,
    },
    Onboarding(OnboardingAction),
    EntropyKeyPress(String),
    OpenIntroduceModal,
    OpenBrokerIntroModal(Option<String>),
    SetContactIntroPolicy(IntroPolicy),
    OpenNotificationWeave(String),
    DismissNotification,
    VcardFilePicked {
        path: Option<PathBuf>,
        error: Option<String>,
    },
    AvatarFilePicked {
        path: Option<PathBuf>,
        error: Option<String>,
    },
    PaneResized(pane_grid::ResizeEvent),
    PaneDragged(pane_grid::DragEvent),
    IdBadge(visual_hash::IdBadgeAction),
    IdBadgeLongPressFired(u64),
    CopyPeekId,
    ClosePeekId,
    OpenIdentityResolution(String),
    CloseIdentityResolution,
    OpenIdentityProfile(String),
    CloseIdentityProfile,
    IdentityOverlayNameChanged(String),
    IdentityOverlayBioChanged(String),
    IdentityOverlayFieldChanged(usize, String),
    IdentityOverlayAddField(ProfileFieldKind),
    IdentityOverlayRemoveField(usize),
    SaveIdentityOverlay,
    ClearIdentityOverlay,
    ClearCopyToast(u64),
    CopyText(String, String),
    WeaveFeedScrolled(scrollable::Viewport),
    JumpWeaveFeedToBottom,
    LocationPermissionRequested(flume::Sender<DesktopLocationDecision>),
    AnswerLocationPermission(DesktopLocationDecision),
    OpenLocationShareModal { send_to_weave: Option<String> },
    CloseLocationShareModal,
    LocationCustomMinutesChanged(String),
    StartLocationShare { duration_ms: u64 },
    StartCustomLocationShare,
    LocationShareFinished {
        duration_ms: u64,
        send_to_weave: Option<String>,
        outcome: EvalOutcome,
    },
    StopLocationShare(Option<String>),
    NoOp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PeekIdState {
    label: String,
    raw_id: String,
    show_portrait: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct IdentityOverlayModalState {
    pub(crate) profile: subverse_core::IdentityProfileView,
    pub(crate) display_name: String,
    pub(crate) bio: String,
    pub(crate) fields: Vec<ProfileFieldItem>,
    pub(crate) error: Option<String>,
}

#[derive(Debug, Clone)]
struct StackDragState {
    slot: u32,
    origin: Option<Point>,
    current: Option<Point>,
    active: bool,
}

struct LightboxState {
    title: String,
    handle: iced_image::Handle,
    dimensions: (u32, u32),
}

struct DocComposerState {
    title: String,
    summary: String,
    body: text_editor::Content,
    split_preview: bool,
    preview_tree: Option<UiTree>,
    error: Option<String>,
}

struct DocReaderState {
    doc_id: String,
    item_handle: Option<String>,
    tree: UiTree,
    relations: ItemRelationsView,
    history: Vec<(Option<String>, String)>,
}

struct RelationsModalState {
    view: ItemRelationsView,
    target_tree: Option<UiTree>,
}

pub(crate) struct ResponseDraftState {
    pub(crate) target_handle: String,
    #[allow(dead_code)]
    pub(crate) target_summary: String,
    pub(crate) targets: Vec<ResponseTargetOption>,
    pub(crate) selected_idx: usize,
    pub(crate) text: String,
    pub(crate) error: Option<String>,
}

pub(crate) struct LocationShareModalState {
    pub(crate) send_to_weave: Option<String>,
    pub(crate) custom_minutes: String,
    pub(crate) busy: bool,
    pub(crate) error: Option<String>,
}

struct SubverseDesktop {
    node: Arc<SubverseNode>,
    #[cfg_attr(not(test), allow(dead_code))]
    host: Arc<DesktopPlatformHost>,
    event_rx: flume::Receiver<NodeEvent>,
    location_prompt_rx: flume::Receiver<flume::Sender<DesktopLocationDecision>>,
    db_path: PathBuf,
    dark_mode: bool,
    panes: pane_grid::State<IdePane>,
    sidebar_tab: SidebarTab,
    schema_filter: String,
    open_drawer: Option<TopDrawer>,

    // Live snapshots from SubverseNode
    identity: PublicIdentity,
    personas: Vec<PersonaInfo>,
    active_persona: PersonaInfo,
    active_weave_persona_status: Option<WeavePersonaStatus>,
    weave_persona_statuses: HashMap<String, WeavePersonaStatus>,
    new_persona_form_open: bool,
    new_persona_name: String,
    new_persona_glyph: String,
    net_state: HostNetworkState,
    mesh: PeerMeshStatus,
    schemas: Vec<SchemaSummary>,
    weaves: Vec<WeaveSummary>,
    starter_weaves: Vec<StarterWeaveInfo>,
    show_starter_weaves: bool,
    show_hidden_weaves: bool,
    confirm_delete_weave: Option<String>,
    active_weave_id: Option<String>,
    weave_items: Vec<WeaveItem>,
    weave_scope: Option<WeaveScopeView>,
    weave_feed_at_bottom: bool,
    weave_feed_unread_below: usize,
    weave_feed_force_follow_until: Option<std::time::Instant>,
    weave_feed_last_ctx: Option<(String, Option<String>)>,
    pending_weave_scroll_bottom: bool,
    stack: Vec<StackPill>,
    selected_slot: u32,
    inspected_tree: Option<UiTree>,
    suggested_words: Vec<SuggestedWord>,
    word_modules: Vec<WordModuleCount>,
    draft_projected_types: Vec<String>,
    words_expanded: bool,
    selected_word_module: Option<String>,
    completions: Vec<WordCompletion>,
    completion_index: Option<usize>,
    inspected_word: Option<String>,
    history_cursor: Option<usize>,
    history_stashed_draft: String,
    history: Vec<HistoryEntry>,

    // Interactive UI state
    stack_edit_mode: bool,
    show_workbench_inspector: bool,
    stack_drag: Option<StackDragState>,
    weave_drop_target: Option<String>,
    stack_slot_drop_target: Option<u32>,
    editor: text_editor::Content,
    eval_in_flight: bool,
    input_draft: String,
    relay_input: String,
    saved_relays: Vec<String>,
    show_bootstrap_relays: bool,
    last_error: Option<String>,
    status_note: Option<String>,
    collection_modes: HashMap<u32, CollectionMode>,
    map_states: HashMap<String, map_widget::DesktopMapViewState>,
    expanded_map_id: Option<String>,
    expanded_doc_weaves: HashSet<String>,
    lightbox: Option<LightboxState>,
    audio_player: AudioPlayer,
    voice_recorder: Option<VoiceRecorder>,
    doc_composer: Option<DocComposerState>,
    doc_reader: Option<DocReaderState>,
    relations_modal: Option<RelationsModalState>,
    response_draft: Option<ResponseDraftState>,
    onboarding: OnboardingUiState,
    delegation_info: DeviceDelegationInfo,
    active_provenance: Option<ContactProvenance>,
    pending_intros: Vec<PendingIntroView>,
    trusted_contacts: Vec<ContactProvenance>,
    active_notification: Option<NotificationPayload>,
    peek_id: Option<PeekIdState>,
    identity_resolution_modal: Option<subverse_core::IdentityResolutionView>,
    identity_overlay_modal: Option<IdentityOverlayModalState>,
    location_permission_prompt: Option<flume::Sender<DesktopLocationDecision>>,
    location_share_modal: Option<LocationShareModalState>,
    active_location_shares: Vec<ActiveLocationShareInfo>,
    active_id_press: Option<(u64, PeekIdState)>,
    id_press_seq: u64,
    copy_toast: Option<(u64, String)>,
    copy_toast_seq: u64,
}

impl SubverseDesktop {
    fn boot() -> (Self, Task<Message>) {
        configure_emoji_fonts();
        let data_dir = resolve_desktop_data_dir();
        let db_path = data_dir.join("subverse.db");
        let cache_dir = resolve_kcats_cache_dir();
        let schemas_dir = resolve_schemas_dir();
        let device_name = default_device_name();

        let (event_tx, event_rx) = flume::unbounded();
        let (location_prompt_tx, location_prompt_rx) = flume::unbounded();
        let host = Arc::new(DesktopPlatformHost::new_with_location_prompts(
            &data_dir,
            event_tx,
            location_prompt_tx,
        ));
        let host_for_node: Arc<dyn PlatformHost> = host.clone();
        let net_state = host.network_state();

        let node = if cfg!(test) {
            SubverseNode::new_clean(
                cache_dir.to_string_lossy().to_string(),
                schemas_dir.to_string_lossy().to_string(),
                db_path.to_string_lossy().to_string(),
                device_name.clone(),
                host_for_node,
            )
        } else {
            SubverseNode::new_unprovisioned(
                cache_dir.to_string_lossy().to_string(),
                schemas_dir.to_string_lossy().to_string(),
                db_path.to_string_lossy().to_string(),
                device_name.clone(),
                host_for_node,
            )
        };
        host.start_monitoring(Arc::clone(&node));

        let mut onboarding_ui = OnboardingUiState::new(node.onboarding_status(), &device_name);
        let delegation_info = node.device_delegation_info();
        let identity = node.public_identity();
        let personas = node.personas();
        let active_persona = node.active_persona();
        onboarding_ui.qr_personas = personas.clone();
        onboarding_ui.qr_identity_choice = IntroIdentityChoice::Existing {
            root_address: active_persona.root_address.clone(),
        };
        let mesh = node.peer_mesh_status();
        let schemas = node.loaded_schemas();
        let weaves = node.weaves();
        let mut weave_persona_statuses = HashMap::new();
        for w in &weaves {
            if let Some(st) = node.weave_persona_status(w.weave_id.clone()) {
                weave_persona_statuses.insert(w.weave_id.clone(), st);
            }
        }
        let pending_intros = node.pending_introductions();
        let trusted_contacts = node.trusted_contacts();
        let starter_weaves = node.starter_weaves();
        let stack = node.stack_strip();
        let inspected_tree = if !stack.is_empty() {
            node.inspect_slot(0)
        } else {
            None
        };
        let word_res = node.suggest_words_for_draft("workspace".to_string(), String::new());
        let suggested_words = word_res.words;
        let word_modules = word_res.modules;
        let draft_projected_types = word_res.draft_projected_types;
        let history = node.command_history();

        // Build 3-pane IDE layout: Sidebar on left, Inspector over Workbench on right
        let (mut panes, sidebar_pane) = pane_grid::State::new(IdePane::Sidebar);
        if let Some((inspector_pane, split_lr)) =
            panes.split(pane_grid::Axis::Vertical, sidebar_pane, IdePane::Inspector)
        {
            panes.resize(split_lr, 0.24);
            if let Some((_workbench_pane, split_tb)) = panes.split(
                pane_grid::Axis::Horizontal,
                inspector_pane,
                IdePane::Workbench,
            ) {
                panes.resize(split_tb, 0.58);
            }
        }

        let saved_relays = node.saved_relays();
        let active_location_shares = node.active_location_shares();
        let app = Self {
            node,
            host,
            event_rx,
            location_prompt_rx,
            db_path,
            dark_mode: true,
            panes,
            sidebar_tab: SidebarTab::Weaves,
            schema_filter: String::new(),
            open_drawer: None,
            identity,
            personas,
            active_persona,
            active_weave_persona_status: None,
            weave_persona_statuses,
            new_persona_form_open: false,
            new_persona_name: String::new(),
            new_persona_glyph: "🙂".to_string(),
            net_state,
            mesh,
            schemas,
            weaves,
            starter_weaves,
            show_starter_weaves: false,
            show_hidden_weaves: false,
            confirm_delete_weave: None,
            active_weave_id: None,
            weave_items: Vec::new(),
            weave_scope: None,
            weave_feed_at_bottom: true,
            weave_feed_unread_below: 0,
            weave_feed_force_follow_until: None,
            weave_feed_last_ctx: None,
            pending_weave_scroll_bottom: false,
            stack,
            selected_slot: 0,
            inspected_tree,
            suggested_words,
            word_modules,
            draft_projected_types,
            words_expanded: false,
            selected_word_module: None,
            completions: Vec::new(),
            completion_index: None,
            inspected_word: None,
            history_cursor: None,
            history_stashed_draft: String::new(),
            history,
            stack_edit_mode: false,
            show_workbench_inspector: true,
            stack_drag: None,
            weave_drop_target: None,
            stack_slot_drop_target: None,
            editor: text_editor::Content::new(),
            eval_in_flight: false,
            input_draft: String::new(),
            relay_input: String::new(),
            saved_relays,
            show_bootstrap_relays: false,
            last_error: None,
            status_note: None,
            collection_modes: HashMap::new(),
            map_states: HashMap::new(),
            expanded_map_id: None,
            expanded_doc_weaves: HashSet::new(),
            lightbox: None,
            audio_player: AudioPlayer::new(),
            voice_recorder: None,
            doc_composer: None,
            doc_reader: None,
            relations_modal: None,
            response_draft: None,
            onboarding: onboarding_ui,
            delegation_info,
            active_provenance: None,
            pending_intros,
            trusted_contacts,
            active_notification: None,
            peek_id: None,
            identity_resolution_modal: None,
            identity_overlay_modal: None,
            location_permission_prompt: None,
            location_share_modal: None,
            active_location_shares,
            active_id_press: None,
            id_press_seq: 0,
            copy_toast: None,
            copy_toast_seq: 0,
        };

        (app, Task::none())
    }

}

fn main() -> iced::Result {
    configure_emoji_fonts();
    iced::application(
        SubverseDesktop::title,
        SubverseDesktop::update,
        SubverseDesktop::view,
    )
    .subscription(SubverseDesktop::subscription)
    .theme(SubverseDesktop::theme)
    .window(iced::window::Settings {
        size: iced::Size::new(1320.0, 840.0),
        icon: iced::window::icon::from_file_data(
            include_bytes!("../../assets/app_icon.png"),
            None,
        )
        .ok(),
        ..Default::default()
    })
    .run_with(SubverseDesktop::boot)
}

