mod audio_io;
mod onboarding;
mod platform;
mod theme;
mod ui_tree;
mod visual_hash;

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
    view_onboarding_overlay, view_online_accept_modal, view_qr_intro_modal,
    view_upgrade_delegation_modal, BrokerIntroModalState, OnboardingAction, OnboardingUiState,
    PendingOnlineAccept, WelcomeChoice,
};
use platform::{
    default_device_name, resolve_desktop_data_dir, resolve_kcats_cache_dir, resolve_schemas_dir,
    DesktopPlatformHost,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use subverse_core::{
    AvatarUpload, CollectionMode, ContactProvenance, DeviceDelegationInfo, HistoryEntry,
    HostNetworkState, IntroIdentityChoice, IntroPolicy, ItemRelationsView, NodeEvent,
    NotificationPayload, OnboardingStage, PairDeviceStage, PeerMeshStatus, PendingIntroView,
    PersonaBadgeInfo, PersonaInfo, PlatformHost, ProfileFieldItem, ProfileFieldKind, PublicIdentity,
    ResponseTargetOption, SchemaSummary, StackPill, StarterWeaveInfo, SubverseNode, SuggestedWord,
    UiKind, UiTree, WeaveItem, WeavePersonaStatus, WeaveSummary, WordCompletion, WordModuleCount,
};
use theme::{
    card_box, chip_box, configure_emoji_fonts, drop_target_box, hue_to_color, panel_box,
    primary_button, subtle_button, txt as text, with_rich_tooltip, with_tooltip,
    KcatsEmojiHighlighter, Palette, EMOJI_FONT,
};
use ui_tree::{md_anchor_container_id, render_ui_tree, DocScope, UiAction, UiRenderCtx};

struct FindDocAnchorOffset {
    scroll_widget_id: WidgetId,
    target_widget_id: WidgetId,
    pending_scroll: Option<(Rectangle, Rectangle)>,
    active_scroll: Option<(Rectangle, Rectangle)>,
    found_offset_y: Option<f32>,
}

impl FindDocAnchorOffset {
    fn new(scroll_widget_id: WidgetId, target_widget_id: WidgetId) -> Self {
        Self {
            scroll_widget_id,
            target_widget_id,
            pending_scroll: None,
            active_scroll: None,
            found_offset_y: None,
        }
    }
}

impl Operation<Option<f32>> for FindDocAnchorOffset {
    fn scrollable(
        &mut self,
        _state: &mut dyn operation::Scrollable,
        id: Option<&WidgetId>,
        bounds: Rectangle,
        content_bounds: Rectangle,
        _translation: iced::Vector,
    ) {
        if id == Some(&self.scroll_widget_id) {
            self.pending_scroll = Some((bounds, content_bounds));
        }
    }

    fn container(
        &mut self,
        id: Option<&WidgetId>,
        bounds: Rectangle,
        operate_on_children: &mut dyn FnMut(&mut dyn Operation<Option<f32>>),
    ) {
        let entered_scroll = id == Some(&self.scroll_widget_id) && self.pending_scroll.is_some();
        let prev_scroll = if entered_scroll {
            std::mem::replace(&mut self.active_scroll, self.pending_scroll.take())
        } else {
            None
        };

        if id == Some(&self.target_widget_id) {
            if let Some((s_bounds, s_content_bounds)) = self.active_scroll {
                let max_scroll = (s_content_bounds.height - s_bounds.height).max(0.0);
                self.found_offset_y =
                    Some((bounds.y - s_content_bounds.y - 8.0).clamp(0.0, max_scroll));
            }
        }

        operate_on_children(self);

        if entered_scroll {
            self.active_scroll = prev_scroll;
        }
    }

    fn finish(&self) -> operation::Outcome<Option<f32>> {
        operation::Outcome::Some(self.found_offset_y)
    }
}

fn clamp_char_boundary(s: &str, byte_idx: usize) -> usize {
    let mut i = byte_idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn draft_before_cursor(editor: &text_editor::Content) -> String {
    let (line_idx, col_bytes) = editor.cursor_position();
    let mut out = String::new();
    for i in 0..=line_idx {
        let Some(line_str) = editor.line(i) else {
            break;
        };
        if i < line_idx {
            out.push_str(&line_str);
            out.push('\n');
        } else {
            let safe = clamp_char_boundary(&line_str, col_bytes);
            out.push_str(&line_str[..safe]);
        }
    }
    out
}

fn char_after_cursor(editor: &text_editor::Content) -> Option<char> {
    let (line_idx, col_bytes) = editor.cursor_position();
    let line_str = editor.line(line_idx)?;
    let safe = clamp_char_boundary(&line_str, col_bytes);
    line_str[safe..].chars().next()
}

fn slim_scrollbar() -> scrollable::Scrollbar {
    scrollable::Scrollbar::new()
        .width(6)
        .scroller_width(6)
        .spacing(4)
}

fn append_word_details_to_col<'a>(
    mut col: Column<'a, Message>,
    spec_summary: &'a str,
    slot_checks: &'a [subverse_core::SpecSlotCheck],
    doc: Option<&'a String>,
    examples: &'a [subverse_core::WordExample],
    dark: bool,
) -> Column<'a, Message> {
    let p = Palette::for_theme(dark);
    if !spec_summary.is_empty() {
        col = col.push(
            text(spec_summary)
                .size(12)
                .font(Font::MONOSPACE)
                .color(p.accent),
        );
    }

    if !slot_checks.is_empty() {
        let mut checks_col = column![].spacing(2);
        for sc in slot_checks {
            let slot_lbl = if sc.slot_index == 0 {
                "ToS".to_string()
            } else {
                format!("#{}", sc.slot_index)
            };
            let actual = sc.actual_type.as_deref().unwrap_or("<empty>");
            let param = sc
                .param_name
                .as_deref()
                .map(|n| format!(" {n}"))
                .unwrap_or_default();
            let mark = if sc.matches { "✓" } else { "✗" };
            checks_col = checks_col.push(
                text(format!(
                    "{mark} {slot_lbl}: {actual}  vs  {}{param}",
                    sc.expected_type
                ))
                .size(11)
                .font(Font::MONOSPACE)
                .color(if sc.matches { p.ok } else { p.danger }),
            );
        }
        col = col.push(checks_col);
    }

    if let Some(doc_str) = doc {
        let trimmed = doc_str.trim();
        if !trimmed.is_empty() {
            col = col.push(text(trimmed).size(12).color(p.text_primary));
        }
    }

    if !examples.is_empty() {
        let mut ex_col = column![text("Examples:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted)]
        .spacing(2);
        for ex in examples.iter().take(3) {
            let mut ex_row = row![text(format!("{}  =>  {}", ex.code, ex.expected))
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_primary)]
            .spacing(6);
            if let Some(ref desc) = ex.description {
                ex_row = ex_row.push(text(format!("· {desc}")).size(11).color(p.text_muted));
            }
            ex_col = ex_col.push(ex_row);
        }
        col = col.push(ex_col);
    }

    col
}

fn build_word_rich_tooltip<'a>(sw: &'a SuggestedWord, dark: bool) -> Element<'a, Message> {
    let p = Palette::for_theme(dark);
    let is_pure_emoji = !sw.word.is_ascii() && !sw.word.chars().any(|c| c.is_ascii_alphanumeric());
    let header_col = column![row![
        text(sw.word.as_str())
            .size(if is_pure_emoji { 18 } else { 14 })
            .font(if is_pure_emoji {
                EMOJI_FONT
            } else {
                Font::MONOSPACE
            })
            .color(p.text_primary),
        text(format!("[{}]", sw.module))
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted),
    ]
    .spacing(8)
    .align_y(Alignment::Center)]
    .spacing(4);

    append_word_details_to_col(
        header_col,
        sw.spec_summary.as_str(),
        &sw.slot_checks,
        sw.doc.as_ref(),
        &sw.examples,
        dark,
    )
    .into()
}

fn build_completion_rich_tooltip<'a>(c: &'a WordCompletion, dark: bool) -> Element<'a, Message> {
    let p = Palette::for_theme(dark);
    let is_pure_emoji = !c.word.is_ascii() && !c.word.chars().any(|ch| ch.is_ascii_alphanumeric());
    let mut title_row = row![text(c.word.as_str())
        .size(if is_pure_emoji { 18 } else { 14 })
        .font(if is_pure_emoji {
            EMOJI_FONT
        } else {
            Font::MONOSPACE
        })
        .color(p.text_primary)]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(ref alias) = c.matched_alias {
        title_row = title_row.push(
            text(format!("· {alias}"))
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted),
        );
    }
    title_row = title_row.push(
        text(format!("[{}]", c.module))
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted),
    );

    let mut tip_col = append_word_details_to_col(
        column![title_row].spacing(4),
        c.spec_summary.as_str(),
        &c.slot_checks,
        c.doc.as_ref(),
        &c.examples,
        dark,
    );
    if !c.fits_stack && !c.bridges.is_empty() {
        let mut br_col = column![text("Stack bridges:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.warn)]
        .spacing(2);
        for b in &c.bridges {
            br_col = br_col.push(
                text(format!("{}  ·  {}", b.code, b.explanation))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.accent),
            );
        }
        tip_col = tip_col.push(br_col);
    }
    tip_col.into()
}

fn render_word_chip<'a>(
    sw: &'a SuggestedWord,
    is_inspected: bool,
    dark: bool,
) -> Element<'a, Message> {
    let is_pure_emoji = !sw.word.chars().any(|c| c.is_ascii_alphanumeric());
    let (btn_body, pad): (Element<'a, Message>, [u16; 2]) = if is_pure_emoji {
        (
            text(sw.word.as_str()).size(17).font(EMOJI_FONT).into(),
            [4, 9],
        )
    } else {
        (
            text(sw.word.as_str())
                .size(13)
                .font(Font::MONOSPACE)
                .into(),
            [5, 10],
        )
    };
    let btn = button(btn_body)
        .padding(pad)
        .style(subtle_button(dark, sw.is_primary || is_inspected, 7.0))
        .on_press(Message::InsertWord(sw.word.clone()));
    with_rich_tooltip(
        mouse_area(btn).on_right_press(Message::InspectWord(sw.word.clone())),
        build_word_rich_tooltip(sw, dark),
        dark,
    )
}

fn can_drag_put_into(src: &StackPill, dst: &StackPill) -> Result<(), &'static str> {
    if !dst.is_container {
        return if dst.is_append_only {
            Err("Read-only stream/pipe cannot receive items")
        } else {
            Err("Target is not a receptacle")
        };
    }
    if dst.is_append_only && !src.can_send_to_weave {
        return Err("Local pipe cannot be put into a stream or pipe");
    }
    Ok(())
}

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
    SwitchActivePersona(String),
    ToggleNewPersonaForm,
    NewPersonaNameChanged(String),
    NewPersonaGlyphChanged(String),
    CreateNamedPersonaSubmit,
    CreateAnonymousPersona,
    StartFreshAnonChat(String),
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
    CompletionNext,
    CompletionPrev,
    DismissCompletions,
    HistoryPrev,
    HistoryNext,
    LoadEditorText(String),
    RunEditor,
    ClearEditor,
    DismissError,
    RelayInputChanged(String),
    ConnectRelay,
    PeerInputChanged(String),
    ConnectPeer,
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
    ClearCopyToast(u64),
    NoOp,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PeekIdState {
    label: String,
    raw_id: String,
    show_portrait: bool,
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

struct ResponseDraftState {
    target_handle: String,
    target_summary: String,
    targets: Vec<ResponseTargetOption>,
    selected_idx: usize,
    text: String,
    error: Option<String>,
}

struct SubverseDesktop {
    node: Arc<SubverseNode>,
    event_rx: flume::Receiver<NodeEvent>,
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
    stack: Vec<StackPill>,
    selected_slot: u32,
    inspected_tree: Option<UiTree>,
    suggested_words: Vec<SuggestedWord>,
    word_modules: Vec<WordModuleCount>,
    draft_projected_types: Vec<String>,
    words_expanded: bool,
    selected_word_module: Option<String>,
    completions: Vec<WordCompletion>,
    completion_index: usize,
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
    input_draft: String,
    relay_input: String,
    peer_input: String,
    last_error: Option<String>,
    status_note: Option<String>,
    collection_modes: HashMap<u32, CollectionMode>,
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
        let host = Arc::new(DesktopPlatformHost::new(&data_dir, event_tx));
        let net_state = host.network_state();

        let node = if cfg!(test) {
            SubverseNode::new_clean(
                cache_dir.to_string_lossy().to_string(),
                schemas_dir.to_string_lossy().to_string(),
                db_path.to_string_lossy().to_string(),
                device_name.clone(),
                host,
            )
        } else {
            SubverseNode::new_unprovisioned(
                cache_dir.to_string_lossy().to_string(),
                schemas_dir.to_string_lossy().to_string(),
                db_path.to_string_lossy().to_string(),
                device_name.clone(),
                host,
            )
        };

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

        let app = Self {
            node,
            event_rx,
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
            stack,
            selected_slot: 0,
            inspected_tree,
            suggested_words,
            word_modules,
            draft_projected_types,
            words_expanded: false,
            selected_word_module: None,
            completions: Vec::new(),
            completion_index: 0,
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
            input_draft: String::new(),
            relay_input: "/dns6/home.jweiss.com/tcp/41017".to_string(),
            peer_input: String::new(),
            last_error: None,
            status_note: None,
            collection_modes: HashMap::new(),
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
            active_id_press: None,
            id_press_seq: 0,
            copy_toast: None,
            copy_toast_seq: 0,
        };

        (app, Task::none())
    }

    fn ingest_image_from_path(&mut self, path: &Path, send_to_weave: Option<String>) {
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

    fn ingest_file_from_path(&mut self, path: &Path, send_to_weave: Option<String>) {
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

    fn active_context_id(&self) -> String {
        self.active_weave_id
            .clone()
            .unwrap_or_else(|| "workspace".to_string())
    }

    fn active_weave_summary(&self) -> Option<&WeaveSummary> {
        self.active_weave_id
            .as_ref()
            .and_then(|wid| self.weaves.iter().find(|w| &w.weave_id == wid))
    }

    fn refresh_stack_and_suggestions(&mut self) {
        self.stack = self.node.stack_strip();
        if self.stack.is_empty() {
            self.selected_slot = 0;
            self.inspected_tree = None;
        } else {
            if self.selected_slot as usize >= self.stack.len() {
                self.selected_slot = 0;
            }
            self.inspected_tree = self.node.inspect_slot(self.selected_slot);
        }
        self.refresh_draft_help();
        self.history = self.node.command_history();
        self.refresh_doc_composer_preview();
    }

    fn refresh_draft_help(&mut self) {
        let draft = draft_before_cursor(&self.editor);
        let ctx = self.active_context_id();
        let res = self.node.suggest_words_for_draft(ctx.clone(), draft.clone());
        self.suggested_words = res.words;
        self.word_modules = res.modules;
        self.draft_projected_types = res.draft_projected_types;
        if let Some(ref selected) = self.selected_word_module {
            if !self.word_modules.iter().any(|m| &m.module == selected) {
                self.selected_word_module = None;
            }
        }
        let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
        if !scan.in_string && !scan.in_comment && !scan.trailing_prefix.is_empty() {
            self.completions =
                self.node
                    .complete_kcats_token(ctx, scan.trailing_prefix, draft);
            if self.completion_index >= self.completions.len() {
                self.completion_index = 0;
            }
        } else {
            self.completions.clear();
            self.completion_index = 0;
        }
    }

    fn accept_completion_str(&mut self, replacement: String) {
        let draft = draft_before_cursor(&self.editor);
        let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
        if !scan.trailing_prefix.is_empty() {
            let target_len = draft.len().saturating_sub(scan.trailing_prefix.len());
            let max_steps = scan.trailing_prefix.chars().count() + 4;
            for _ in 0..max_steps {
                if draft_before_cursor(&self.editor).len() <= target_len {
                    break;
                }
                self.editor
                    .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
            }
        }
        self.editor
            .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                Arc::new(format!("{replacement} ")),
            )));
        self.completions.clear();
        self.completion_index = 0;
        self.history_cursor = None;
        self.refresh_draft_help();
    }

    fn unique_history_desc(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for entry in self.history.iter().rev() {
            let trimmed = entry.kcats_source.trim();
            if trimmed.is_empty() {
                continue;
            }
            if out.last().map(String::as_str) != Some(trimmed) {
                out.push(trimmed.to_string());
            }
        }
        out
    }

    fn refresh_personas(&mut self) {
        self.personas = self.node.personas();
        self.active_persona = self.node.active_persona();
        self.identity = self.node.public_identity();
        self.onboarding.qr_personas = self.personas.clone();
        self.active_weave_persona_status = self
            .active_weave_id
            .as_ref()
            .and_then(|wid| self.node.weave_persona_status(wid.clone()));
        let mut map = HashMap::new();
        for w in &self.weaves {
            if let Some(st) = self.node.weave_persona_status(w.weave_id.clone()) {
                map.insert(w.weave_id.clone(), st);
            }
        }
        self.weave_persona_statuses = map;
    }

    fn refresh_weaves(&mut self) {
        self.weaves = self.node.weaves();
        self.pending_intros = self.node.pending_introductions();
        self.trusted_contacts = self.node.trusted_contacts();
        self.starter_weaves = self.node.starter_weaves();
        if let Some(ref wid) = self.active_weave_id {
            if !self.weaves.iter().any(|w| &w.weave_id == wid) {
                self.active_weave_id = None;
                self.weave_items.clear();
                self.active_provenance = None;
                self.confirm_delete_weave = None;
                self.node.set_active_foreground_weave(None);
            } else {
                self.weave_items = self.node.weave_items(wid.clone());
                self.active_provenance = self.node.contact_provenance(wid.clone());
            }
        } else {
            self.active_provenance = None;
        }
        self.refresh_personas();
        self.refresh_open_modals_relations();
    }

    fn select_weave(&mut self, wid: String) {
        self.confirm_delete_weave = None;
        self.sidebar_tab = SidebarTab::Weaves;
        self.active_weave_id = Some(wid.clone());
        if let Ok(st) = self.node.select_weave_and_act_as(wid.clone()) {
            self.active_weave_persona_status = Some(st);
        } else {
            self.node.set_active_foreground_weave(Some(wid.clone()));
        }
        self.active_provenance = self.node.contact_provenance(wid.clone());
        self.weave_items = self.node.weave_items(wid.clone());
        self.refresh_personas();
        if self
            .active_notification
            .as_ref()
            .is_some_and(|n| n.weave_id == wid)
        {
            self.active_notification = None;
        }
        self.refresh_stack_and_suggestions();
    }

    fn refresh_doc_composer_preview(&mut self) {
        if let Some(ref mut comp) = self.doc_composer {
            if comp.split_preview {
                comp.preview_tree = Some(self.node.preview_markdown_draft(
                    comp.title.clone(),
                    comp.summary.clone(),
                    comp.body.text(),
                ));
            } else {
                comp.preview_tree = None;
            }
        }
    }

    fn open_document_reader(&mut self, item_handle: Option<String>, doc_id: String) {
        let next_base = doc_id.split('#').next().unwrap_or(&doc_id);
        let history = self
            .doc_reader
            .as_ref()
            .map(|dr| {
                let mut h = dr.history.clone();
                if dr.doc_id != next_base {
                    h.push((dr.item_handle.clone(), dr.doc_id.clone()));
                }
                h
            })
            .unwrap_or_default();
        self.open_document_reader_with_history(item_handle, next_base.to_string(), history);
    }

    fn open_document_reader_with_history(
        &mut self,
        item_handle: Option<String>,
        doc_id: String,
        history: Vec<(Option<String>, String)>,
    ) {
        let lookup = item_handle.clone().unwrap_or_else(|| doc_id.clone());
        let _ = self.node.ensure_document_synced(lookup.clone());
        let tree_opt = self
            .node
            .inspect_item_by_handle_or_id(lookup)
            .or_else(|| self.node.inspect_item_by_handle_or_id(doc_id.clone()));
        if let Some(tree) = tree_opt {
            let eff_id = match tree.nodes.get(tree.root as usize).map(|n| &n.kind) {
                Some(UiKind::Document { doc_id: ref d, .. }) if !d.is_empty() => d.clone(),
                _ => tree
                    .nodes
                    .get(tree.root as usize)
                    .and_then(|n| n.item_id.clone())
                    .unwrap_or_else(|| doc_id.clone()),
            };
            let relations = self.node.inspect_item_relations(eff_id.clone());
            self.doc_reader = Some(DocReaderState {
                doc_id: eff_id,
                item_handle,
                tree,
                relations,
                history,
            });
        } else {
            self.last_error = Some(format!("Could not open document '{doc_id}'."));
        }
    }

    fn refresh_open_modals_relations(&mut self) {
        if let Some(ref mut dr) = self.doc_reader {
            let lookup = dr.item_handle.clone().unwrap_or_else(|| dr.doc_id.clone());
            if let Some(tree) = self
                .node
                .inspect_item_by_handle_or_id(lookup)
                .or_else(|| self.node.inspect_item_by_handle_or_id(dr.doc_id.clone()))
            {
                dr.tree = tree;
            }
            dr.relations = self.node.inspect_item_relations(dr.doc_id.clone());
        }
        if let Some(ref mut rm) = self.relations_modal {
            let tid = rm.view.target_id.clone();
            rm.target_tree = self.node.inspect_item_by_handle_or_id(tid.clone());
            rm.view = self.node.inspect_item_relations(tid);
        }
    }

    fn submit_response_draft(&mut self, stack_slot: Option<u32>) {
        let Some(ref mut draft) = self.response_draft else {
            return;
        };
        let Some(opt) = draft.targets.get(draft.selected_idx).cloned() else {
            draft.error = Some("No destination selected.".to_string());
            return;
        };
        let out = self.node.send_response(
            draft.target_handle.clone(),
            opt.kind.clone(),
            opt.target_id.clone(),
            draft.text.clone(),
            stack_slot,
        );
        if out.ok {
            let label = opt.label;
            self.response_draft = None;
            self.last_error = None;
            self.status_note = Some(format!("Published response -> {label}"));
            self.refresh_stack_and_suggestions();
            self.refresh_weaves();
        } else if let Some(ref mut d) = self.response_draft {
            d.error = out.error_message;
        }
    }

    fn eval_code(&mut self, code: String) {
        let trimmed = code.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let outcome = self.node.eval_kcats(self.active_context_id(), trimmed);
        if outcome.ok {
            self.last_error = None;
            self.selected_slot = 0;
        } else {
            self.last_error = outcome.error_message;
        }
        self.refresh_stack_and_suggestions();
        self.refresh_weaves();
    }

    fn title(&self) -> String {
        match &self.active_weave_id {
            Some(wid) => {
                let name = self
                    .weaves
                    .iter()
                    .find(|w| &w.weave_id == wid)
                    .map(|w| w.title.as_str())
                    .unwrap_or(wid.as_str());
                format!("Subverse Workbench — {name}")
            }
            None => "Subverse Workbench — Local IDE".to_string(),
        }
    }

    fn theme(&self) -> Theme {
        if self.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        }
    }

    fn map_window_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Window(iced::window::Event::FileDropped(path)) => {
                Some(Message::ImageFileDropped(path))
            }
            iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: keyboard::Key::Named(keyboard::key::Named::Escape),
                ..
            }) => Some(Message::CloseLightbox),
            _ => None,
        }
    }

    fn map_drag_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Mouse(mouse::Event::CursorMoved { position }) => {
                Some(Message::StackDragMoved(position))
            }
            iced::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                Some(Message::StackDragReleased)
            }
            _ => None,
        }
    }

    fn map_entropy_key_event(
        event: iced::Event,
        _status: iced::event::Status,
        _window: iced::window::Id,
    ) -> Option<Message> {
        match event {
            iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) => {
                Some(Message::EntropyKeyPress(format!("{key:?}")))
            }
            _ => None,
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        let rx = self.event_rx.clone();
        let node_sub = Subscription::run_with_id(
            "subverse-node-events",
            stream::unfold(rx, |rx| async move {
                rx.recv_async()
                    .await
                    .ok()
                    .map(|ev| (Message::NodeEvent(ev), rx))
            }),
        );
        let win_sub = iced::event::listen_with(Self::map_window_event);
        let mut subs = vec![node_sub, win_sub];
        if self.onboarding.status.stage == OnboardingStage::Unprovisioned
            && self.onboarding.welcome_choice == WelcomeChoice::CollectingEntropy
        {
            subs.push(iced::event::listen_with(Self::map_entropy_key_event));
        }
        if self.stack_drag.is_some() {
            subs.push(iced::event::listen_with(Self::map_drag_event));
        }
        if self.voice_recorder.is_some() || self.audio_player.is_active() {
            subs.push(
                iced::time::every(std::time::Duration::from_millis(80))
                    .map(|_| Message::AudioTick),
            );
        }
        Subscription::batch(subs)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NodeEvent(ev) => match ev {
                NodeEvent::StackChanged { .. } => {
                    self.refresh_stack_and_suggestions();
                }
                NodeEvent::WeaveUpdated { .. } => {
                    self.refresh_weaves();
                }
                NodeEvent::NetworkChanged { state } => {
                    self.net_state = state;
                }
                NodeEvent::PeersChanged { .. } => {
                    self.mesh = self.node.peer_mesh_status();
                    self.refresh_weaves();
                }
                NodeEvent::OnboardingChanged => {
                    self.onboarding.status = self.node.onboarding_status();
                    self.delegation_info = self.node.device_delegation_info();
                    self.identity = self.node.public_identity();
                    self.schemas = self.node.loaded_schemas();
                    self.refresh_stack_and_suggestions();
                    self.refresh_weaves();
                }
                NodeEvent::QrIntroChanged => {
                    self.onboarding.sync_qr_stage(self.node.qr_intro_status());
                    self.refresh_weaves();
                }
                NodeEvent::DevicePairChanged => {
                    let st = self.node.device_pair_status();
                    self.onboarding.sync_pair_stage(st);
                    self.delegation_info = self.node.device_delegation_info();
                    self.onboarding.status = self.node.onboarding_status();
                    self.identity = self.node.public_identity();
                    self.schemas = self.node.loaded_schemas();
                    self.refresh_weaves();
                }
                NodeEvent::Notify { notification } => {
                    self.status_note =
                        Some(format!("🔔 {}: {}", notification.title, notification.body));
                    self.active_notification = Some(notification.clone());
                    #[cfg(target_os = "linux")]
                    {
                        let _ = std::process::Command::new("notify-send")
                            .arg(&notification.title)
                            .arg(&notification.body)
                            .spawn();
                    }
                }
            },

            Message::ToggleTheme => {
                self.dark_mode = !self.dark_mode;
            }

            Message::ToggleDrawer(drawer) => {
                if self.open_drawer == Some(drawer) {
                    self.open_drawer = None;
                } else {
                    if drawer == TopDrawer::Mesh {
                        self.mesh = self.node.peer_mesh_status();
                    }
                    self.open_drawer = Some(drawer);
                }
            }

            Message::SelectSidebarTab(tab) => {
                self.sidebar_tab = tab;
            }

            Message::SchemaFilterChanged(q) => {
                self.schema_filter = q;
            }

            Message::FocusWorkbench => {
                self.active_weave_id = None;
                self.active_provenance = None;
                self.active_weave_persona_status = None;
                self.confirm_delete_weave = None;
                self.node.set_active_foreground_weave(None);
                self.weave_items.clear();
                self.refresh_personas();
                self.refresh_draft_help();
            }

            Message::SelectWeave(wid) => {
                self.select_weave(wid);
            }

            Message::SwitchActivePersona(root) => {
                match self.node.set_active_persona(root) {
                    Ok(info) => {
                        self.last_error = None;
                        self.status_note = Some(format!(
                            "Acting as {} {}",
                            info.avatar_glyph, info.display_name
                        ));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_personas();
                self.refresh_stack_and_suggestions();
            }

            Message::ToggleNewPersonaForm => {
                self.new_persona_form_open = !self.new_persona_form_open;
            }

            Message::NewPersonaNameChanged(v) => {
                self.new_persona_name = v;
            }

            Message::NewPersonaGlyphChanged(v) => {
                self.new_persona_glyph = v;
            }

            Message::CreateNamedPersonaSubmit => {
                let name = self.new_persona_name.trim().to_string();
                let glyph = (!self.new_persona_glyph.trim().is_empty())
                    .then(|| self.new_persona_glyph.trim().to_string());
                match self.node.create_named_persona(name, glyph) {
                    Ok(info) => {
                        self.new_persona_form_open = false;
                        self.new_persona_name.clear();
                        self.new_persona_glyph = "🙂".to_string();
                        self.last_error = None;
                        self.status_note = Some(format!(
                            "Created & switched to {} {}",
                            info.avatar_glyph, info.display_name
                        ));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_weaves();
                self.refresh_stack_and_suggestions();
            }

            Message::CreateAnonymousPersona => {
                match self.node.create_anonymous_persona(None) {
                    Ok(info) => {
                        self.last_error = None;
                        self.status_note = Some(format!(
                            "Acting as lazy anonymous persona {}",
                            info.display_name
                        ));
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
                self.refresh_weaves();
                self.refresh_stack_and_suggestions();
            }

            Message::StartFreshAnonChat(existing_wid) => {
                match self.node.start_fresh_anon_chat(existing_wid) {
                    Ok(new_wid) => {
                        self.last_error = None;
                        self.status_note = Some(
                            "Started fresh anonymous conversation — link it later only if you choose"
                                .to_string(),
                        );
                        self.refresh_weaves();
                        self.select_weave(new_wid);
                    }
                    Err(msg) => {
                        self.last_error = Some(msg);
                    }
                }
            }

            Message::UnmaskWeaveAs(target_root) => {
                if let Some(ref wid) = self.active_weave_id {
                    let out = self.node.link_local_persona_in_weave(wid.clone(), target_root);
                    if out.ok {
                        self.last_error = None;
                        self.status_note = Some("Sent counterparty-scoped identity link".to_string());
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.refresh_weaves();
                }
            }

            Message::InputDraftChanged(text) => {
                self.input_draft = text;
            }

            Message::SendToWeave => {
                if let Some(ref wid) = self.active_weave_id {
                    let writable = self
                        .active_weave_persona_status
                        .as_ref()
                        .map(|s| s.writable_by_active)
                        .unwrap_or(true);
                    if !writable {
                        let owner_lbl = self
                            .active_weave_persona_status
                            .as_ref()
                            .and_then(|s| s.owner.as_ref())
                            .map(|o| o.display_name.clone())
                            .unwrap_or_else(|| "another persona".to_string());
                        self.last_error = Some(format!(
                            "Read-only while acting as {} — owned by {}",
                            self.active_persona.display_name, owner_lbl
                        ));
                    } else {
                        let msg = self.input_draft.trim().to_string();
                        if !msg.is_empty() {
                            self.node.send_to_weave(wid.clone(), msg);
                            self.input_draft.clear();
                            self.refresh_weaves();
                        }
                    }
                }
            }

            Message::PushWeavePipe => {
                if let Some(ref wid) = self.active_weave_id {
                    self.node.push_weave_pipe(wid.clone());
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
            }

            Message::InspectWeaveProgram => {
                if let Some(ref wid) = self.active_weave_id {
                    if let Some(src) = self.node.inspect_weave_program(wid.clone()) {
                        self.editor = text_editor::Content::with_text(&src);
                    }
                }
            }

            Message::EditWeaveNotifyPolicy => {
                if let Some(w) = self.active_weave_summary() {
                    let cmd = format!("\"{}\" {} notify-when", w.weave_id, w.notify_predicate);
                    self.editor = text_editor::Content::with_text(&cmd);
                }
            }

            Message::ToggleStarterWeaves => {
                self.show_starter_weaves = !self.show_starter_weaves;
                self.starter_weaves = self.node.starter_weaves();
            }

            Message::EnableBatteryWeave(bid) => {
                let out = self.node.enable_battery_weave(bid.clone());
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
                if out.ok {
                    let target_wid = self
                        .starter_weaves
                        .iter()
                        .find(|s| s.battery_id == bid)
                        .map(|s| s.weave_id.clone());
                    if let Some(wid) = target_wid
                        .filter(|wid| self.weaves.iter().any(|w| &w.weave_id == wid))
                    {
                        self.confirm_delete_weave = None;
                        self.active_weave_id = Some(wid.clone());
                        self.active_provenance = self.node.contact_provenance(wid.clone());
                        self.node.set_active_foreground_weave(Some(wid.clone()));
                        self.weave_items = self.node.weave_items(wid);
                        self.refresh_draft_help();
                    }
                }
            }

            Message::ToggleHiddenWeaves => {
                self.show_hidden_weaves = !self.show_hidden_weaves;
            }

            Message::SetWeaveHidden(wid, hidden) => {
                let out = self.node.set_weave_hidden(wid, hidden);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
            }

            Message::RequestDeleteWeave(wid) => {
                self.confirm_delete_weave = Some(wid);
            }

            Message::CancelDeleteWeave => {
                self.confirm_delete_weave = None;
            }

            Message::ConfirmDeleteWeave(wid) => {
                self.confirm_delete_weave = None;
                let out = self.node.delete_weave(wid);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
                self.refresh_draft_help();
            }

            Message::ResumeWeave(wid) => {
                let out = self.node.resume_weave(wid);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                }
                self.refresh_weaves();
            }

            Message::StackPillPressed(idx) => {
                self.stack_drag = Some(StackDragState {
                    slot: idx,
                    origin: None,
                    current: None,
                    active: false,
                });
                self.weave_drop_target = None;
                self.stack_slot_drop_target = None;
            }

            Message::StackDragMoved(pos) => {
                if let Some(ref mut drag) = self.stack_drag {
                    let origin = *drag.origin.get_or_insert(pos);
                    drag.current = Some(pos);
                    if !drag.active && origin.distance(pos) >= 6.0 {
                        drag.active = true;
                    }
                }
            }

            Message::StackDragReleased => {
                let drag = self.stack_drag.take();
                let stack_target = self.stack_slot_drop_target.take();
                let drop_target = self.weave_drop_target.take();
                if let Some(drag) = drag {
                    if !drag.active {
                        self.selected_slot = drag.slot;
                        self.inspected_tree = self.node.inspect_slot(drag.slot);
                    } else if let Some(dst_idx) = stack_target.filter(|&d| d != drag.slot) {
                        let src_pill_opt = self.stack.get(drag.slot as usize).cloned();
                        let dst_pill_opt = self.stack.get(dst_idx as usize).cloned();
                        if let (Some(src_pill), Some(dst_pill)) = (src_pill_opt, dst_pill_opt) {
                            match can_drag_put_into(&src_pill, &dst_pill) {
                                Ok(()) => {
                                    let out = self.node.put_into(drag.slot, dst_idx);
                                    if !out.ok {
                                        self.last_error = out.error_message;
                                    } else {
                                        self.last_error = None;
                                        self.selected_slot = 0;
                                        self.status_note = Some(format!(
                                            "Put {} into {} ({})",
                                            src_pill.type_name, dst_pill.type_name, dst_pill.summary
                                        ));
                                    }
                                    self.refresh_stack_and_suggestions();
                                    self.refresh_weaves();
                                }
                                Err(msg) => {
                                    if dst_pill.is_append_only {
                                        self.last_error = Some(msg.to_string());
                                    }
                                }
                            }
                        }
                    } else if let Some(wid) = drop_target {
                        let accepts_input = self
                            .weaves
                            .iter()
                            .any(|w| w.weave_id == wid && w.has_local_input)
                            && self
                                .weave_persona_statuses
                                .get(&wid)
                                .map(|s| s.writable_by_active)
                                .unwrap_or(true);
                        let can_send = self
                            .stack
                            .get(drag.slot as usize)
                            .is_some_and(|p| p.can_send_to_weave);
                        if accepts_input && can_send {
                            let out = self.node.send_stack_slot_to_weave(drag.slot, wid.clone());
                            if !out.ok {
                                self.last_error = out.error_message;
                            } else {
                                self.last_error = None;
                                self.status_note = Some(format!("Sent stack #{} to {wid}", drag.slot));
                            }
                            self.refresh_stack_and_suggestions();
                            self.refresh_weaves();
                        } else if !can_send {
                            self.last_error = Some(
                                "This stack value cannot be sent directly to a weave.".to_string(),
                            );
                        }
                    }
                }
            }

            Message::WeaveDropTargetEnter(wid) => {
                if self.stack_drag.is_some() {
                    self.weave_drop_target = Some(wid);
                    self.stack_slot_drop_target = None;
                }
            }

            Message::WeaveDropTargetExit(wid) => {
                if self.weave_drop_target.as_deref() == Some(wid.as_str()) {
                    self.weave_drop_target = None;
                }
            }

            Message::StackSlotDropTargetEnter(slot) => {
                if self.stack_drag.as_ref().is_some_and(|d| d.slot != slot) {
                    self.stack_slot_drop_target = Some(slot);
                    self.weave_drop_target = None;
                }
            }

            Message::StackSlotDropTargetExit(slot) => {
                if self.stack_slot_drop_target == Some(slot) {
                    self.stack_slot_drop_target = None;
                }
            }

            Message::ToggleWorkbenchInspector => {
                self.show_workbench_inspector = !self.show_workbench_inspector;
            }

            Message::ToggleStackEdit => {
                self.stack_edit_mode = !self.stack_edit_mode;
            }

            Message::DropStackSlot(idx) => {
                self.node.drop_slot(idx);
                self.refresh_stack_and_suggestions();
            }

            Message::MoveStackSlot { from, to } => {
                self.node.reorder_stack(from, to);
                self.selected_slot = to.min(self.stack.len().saturating_sub(1) as u32);
                self.refresh_stack_and_suggestions();
            }

            Message::SwapTopTwo => {
                if self.stack.len() >= 2 {
                    self.node.reorder_stack(0, 1);
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
            }

            Message::PutTosInto(container_idx) => {
                let out = self.node.put_into(0, container_idx);
                if !out.ok {
                    self.last_error = out.error_message;
                } else {
                    self.last_error = None;
                    self.selected_slot = 0;
                }
                self.refresh_stack_and_suggestions();
                self.refresh_weaves();
            }

            Message::SendSlotToWeave(slot_idx) => {
                if let Some(ref wid) = self.active_weave_id.clone() {
                    let out = self.node.send_stack_slot_to_weave(slot_idx, wid.clone());
                    if !out.ok {
                        self.last_error = out.error_message;
                    } else {
                        self.last_error = None;
                    }
                    self.refresh_stack_and_suggestions();
                    self.refresh_weaves();
                }
            }

            Message::RunWord(code) => {
                self.eval_code(code);
            }

            Message::InsertWord(word) => {
                let draft = draft_before_cursor(&self.editor);
                let needs_leading_space = !draft.is_empty()
                    && !draft.ends_with(|c: char| c.is_whitespace() || c == '[');
                let insertion = if needs_leading_space {
                    format!(" {word} ")
                } else {
                    format!("{word} ")
                };
                self.editor
                    .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                        Arc::new(insertion),
                    )));
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::ToggleWordsExpanded => {
                self.words_expanded = !self.words_expanded;
            }

            Message::SelectWordModule(module) => {
                self.selected_word_module = module;
            }

            Message::InspectWord(word) => {
                if self.inspected_word.as_deref() == Some(word.as_str()) {
                    self.inspected_word = None;
                } else {
                    self.inspected_word = Some(word);
                }
            }

            Message::CloseInspectedWord => {
                self.inspected_word = None;
            }

            Message::EditorAction(action) => {
                let is_edit = matches!(action, text_editor::Action::Edit(_));
                self.editor.perform(action);
                if is_edit {
                    self.history_cursor = None;
                }
                self.refresh_draft_help();
            }

            Message::EditorOpenBracket => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if self.editor.selection().is_none() && !scan.in_string && !scan.in_comment {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            Arc::new("[]".to_string()),
                        )));
                    self.editor
                        .perform(text_editor::Action::Move(text_editor::Motion::Left));
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Insert('[')));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::EditorCloseBracket => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if self.editor.selection().is_none()
                    && !scan.in_string
                    && !scan.in_comment
                    && char_after_cursor(&self.editor) == Some(']')
                {
                    self.editor
                        .perform(text_editor::Action::Move(text_editor::Motion::Right));
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Insert(']')));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::EditorBackspace => {
                let draft = draft_before_cursor(&self.editor);
                let scan = subverse_core::word_help::tokenize_kcats_draft(&draft);
                if self.editor.selection().is_none()
                    && !scan.in_string
                    && !scan.in_comment
                    && draft.ends_with('[')
                    && char_after_cursor(&self.editor) == Some(']')
                {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Delete));
                } else {
                    self.editor
                        .perform(text_editor::Action::Edit(text_editor::Edit::Backspace));
                }
                self.history_cursor = None;
                self.refresh_draft_help();
            }

            Message::AcceptSelectedCompletion => {
                if let Some(comp) = self.completions.get(self.completion_index).cloned() {
                    self.accept_completion_str(comp.word);
                }
            }

            Message::AcceptCompletion(word) => {
                self.accept_completion_str(word);
            }

            Message::CompletionNext => {
                if !self.completions.is_empty() {
                    self.completion_index = (self.completion_index + 1) % self.completions.len();
                }
            }

            Message::CompletionPrev => {
                if !self.completions.is_empty() {
                    self.completion_index = if self.completion_index == 0 {
                        self.completions.len() - 1
                    } else {
                        self.completion_index - 1
                    };
                }
            }

            Message::DismissCompletions => {
                self.completions.clear();
                self.completion_index = 0;
            }

            Message::HistoryPrev => {
                let entries = self.unique_history_desc();
                if !entries.is_empty() {
                    let next_idx = match self.history_cursor {
                        None => {
                            self.history_stashed_draft = self.editor.text();
                            0
                        }
                        Some(idx) => (idx + 1).min(entries.len() - 1),
                    };
                    self.history_cursor = Some(next_idx);
                    self.editor = text_editor::Content::with_text(&entries[next_idx]);
                    self.editor.perform(text_editor::Action::Move(
                        text_editor::Motion::DocumentEnd,
                    ));
                    self.refresh_draft_help();
                }
            }

            Message::HistoryNext => {
                if let Some(idx) = self.history_cursor {
                    if idx == 0 {
                        self.history_cursor = None;
                        self.editor = text_editor::Content::with_text(&self.history_stashed_draft);
                    } else {
                        let entries = self.unique_history_desc();
                        let next_idx = (idx - 1).min(entries.len().saturating_sub(1));
                        if let Some(src) = entries.get(next_idx) {
                            self.history_cursor = Some(next_idx);
                            self.editor = text_editor::Content::with_text(src);
                        } else {
                            self.history_cursor = None;
                            self.editor =
                                text_editor::Content::with_text(&self.history_stashed_draft);
                        }
                    }
                    self.editor.perform(text_editor::Action::Move(
                        text_editor::Motion::DocumentEnd,
                    ));
                    self.refresh_draft_help();
                }
            }

            Message::LoadEditorText(src) => {
                self.editor = text_editor::Content::with_text(&src);
                self.history_cursor = None;
                self.completions.clear();
                self.completion_index = 0;
                self.refresh_draft_help();
            }

            Message::RunEditor => {
                let code = self.editor.text();
                if !code.trim().is_empty() {
                    self.eval_code(code);
                    self.editor = text_editor::Content::new();
                    self.history_cursor = None;
                    self.inspected_word = None;
                    self.completions.clear();
                    self.completion_index = 0;
                    self.refresh_draft_help();
                }
            }

            Message::ClearEditor => {
                self.editor = text_editor::Content::new();
                self.last_error = None;
                self.history_cursor = None;
                self.inspected_word = None;
                self.completions.clear();
                self.completion_index = 0;
                self.refresh_draft_help();
            }

            Message::DismissError => {
                self.last_error = None;
            }

            Message::RelayInputChanged(val) => {
                self.relay_input = val;
            }

            Message::ConnectRelay => {
                let addr = self.relay_input.trim().to_string();
                if !addr.is_empty() {
                    let out = self.node.connect_relay(addr.clone());
                    if out.ok {
                        self.status_note = Some(format!("Connected relay: {addr}"));
                        self.last_error = None;
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.mesh = self.node.peer_mesh_status();
                    self.history = self.node.command_history();
                }
            }

            Message::PeerInputChanged(val) => {
                self.peer_input = val;
            }

            Message::ConnectPeer => {
                let addr = self.peer_input.trim().to_string();
                if !addr.is_empty() {
                    let out = self.node.connect_peer(addr.clone());
                    if out.ok {
                        self.status_note = Some(format!("Dialed peer: {addr}"));
                        self.last_error = None;
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.mesh = self.node.peer_mesh_status();
                    self.history = self.node.command_history();
                }
            }

            Message::RefreshMesh => {
                self.mesh = self.node.peer_mesh_status();
                self.refresh_weaves();
            }

            Message::UiTreeAction(act) => match act {
                UiAction::TapHandle(handle) => {
                    self.node.tap_item_handle(handle);
                    self.selected_slot = 0;
                    self.refresh_stack_and_suggestions();
                }
                UiAction::RunWeaveHandle(handle) => {
                    match self.node.run_weave_from_handle(&handle) {
                        Ok(wid) => {
                            self.last_error = None;
                            self.refresh_weaves();
                            self.active_weave_id = Some(wid.clone());
                            self.active_provenance = self.node.contact_provenance(wid.clone());
                            self.node.set_active_foreground_weave(Some(wid.clone()));
                            self.weave_items = self.node.weave_items(wid);
                            self.refresh_draft_help();
                        }
                        Err(err) => {
                            self.last_error = Some(err);
                        }
                    }
                }
                UiAction::OpenRunningWeave(wid) => {
                    self.refresh_weaves();
                    self.active_weave_id = Some(wid.clone());
                    self.active_provenance = self.node.contact_provenance(wid.clone());
                    self.node.set_active_foreground_weave(Some(wid.clone()));
                    self.weave_items = self.node.weave_items(wid);
                    self.refresh_draft_help();
                }
                UiAction::OpenExternalHandle(handle) => {
                    match self.node.open_handle_external(&handle) {
                        Ok(_) => {
                            self.last_error = None;
                        }
                        Err(err) => {
                            self.last_error = Some(err);
                        }
                    }
                }
                UiAction::OpenFileFromStack(handle) => {
                    let node = self.node.clone();
                    self.status_note = Some("Preparing file to open…".to_string());
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                let res = node.export_file_attachment(handle, true);
                                if !res.ok {
                                    let fname = res.filename;
                                    let err = res
                                        .open_block_reason
                                        .or(res.error_message)
                                        .unwrap_or_else(|| "Failed exporting file".to_string());
                                    return (fname, Err(err));
                                }
                                let Some(path_str) = res.path else {
                                    return (
                                        res.filename,
                                        Err("Export succeeded without a path".to_string()),
                                    );
                                };
                                if let Err(e) = spawn_desktop_viewer(&path_str) {
                                    return (res.filename, Err(e));
                                }
                                (res.filename, Ok(path_str))
                            })
                            .await
                            .unwrap_or_else(|e| {
                                ("attachment".to_string(), Err(format!("Open task failed: {e}")))
                            })
                        },
                        |(filename, result)| Message::FileOpenFinished { filename, result },
                    );
                }
                UiAction::SaveFileFromStack(handle) => {
                    let node = self.node.clone();
                    self.status_note = Some("Preparing file for Save Copy…".to_string());
                    return Task::perform(
                        async move {
                            tokio::task::spawn_blocking(move || {
                                let res = node.export_file_attachment(handle, false);
                                if !res.ok {
                                    return (
                                        res.filename,
                                        Err(res
                                            .error_message
                                            .unwrap_or_else(|| "Failed exporting file".to_string())),
                                    );
                                }
                                let Some(src_path) = res.path else {
                                    return (
                                        res.filename,
                                        Err("Export succeeded without a path".to_string()),
                                    );
                                };
                                let dest_res = choose_and_copy_save_destination(
                                    Path::new(&src_path),
                                    &res.filename,
                                );
                                (res.filename, dest_res)
                            })
                            .await
                            .unwrap_or_else(|e| {
                                ("attachment".to_string(), Err(format!("Save task failed: {e}")))
                            })
                        },
                        |(filename, result)| Message::FileSaveFinished { filename, result },
                    );
                }
                UiAction::DrillDown {
                    kcats_expr,
                    item_handle,
                } => {
                    if self.selected_slot == 0 {
                        if let Some(expr) = kcats_expr {
                            self.eval_code(expr);
                            return Task::none();
                        }
                    }
                    if let Some(handle) = item_handle {
                        self.node.tap_item_handle(handle);
                        self.selected_slot = 0;
                        self.refresh_stack_and_suggestions();
                    }
                }
                UiAction::LoadSnippet(code) => {
                    self.editor = text_editor::Content::with_text(&code);
                    self.history_cursor = None;
                    self.completions.clear();
                    self.completion_index = 0;
                    self.refresh_draft_help();
                }
                UiAction::PayInvoice(inv_id) => {
                    if let Some(ref wid) = self.active_weave_id.clone() {
                        self.node.pay_invoice(wid.clone(), inv_id);
                        self.refresh_weaves();
                    }
                }
                UiAction::SetCollectionMode { node_id, mode } => {
                    self.collection_modes.insert(node_id, mode);
                }
                UiAction::OpenImage { title, bytes } => {
                    if let Some((handle, dimensions)) = ui_tree::cached_image_for_bytes(&bytes) {
                        self.lightbox = Some(LightboxState {
                            title,
                            handle,
                            dimensions,
                        });
                    }
                }
                UiAction::OpenIntroAcceptModal {
                    invite_id,
                    introducer_name,
                    subject_address,
                    subject_display_name,
                    note,
                } => {
                    self.onboarding.online_accept = Some(PendingOnlineAccept {
                        invite_id,
                        introducer_name,
                        subject_address,
                        local_name: subject_display_name,
                        note,
                        intro_policy: IntroPolicy::Off, // Default Off for online introductions!
                    });
                }
                UiAction::IgnoreIntro(invite_id) => {
                    let out = self.node.ignore_introduction(invite_id);
                    if !out.ok {
                        self.last_error = out.error_message;
                    }
                    self.refresh_weaves();
                }
                UiAction::OpenWeave(wid) => {
                    self.select_weave(wid);
                }
                UiAction::OpenDocumentReader {
                    item_handle,
                    doc_id,
                } => {
                    self.open_document_reader(item_handle, doc_id);
                }
                UiAction::OpenCitation {
                    target_id,
                    item_handle,
                } => {
                    let (base_id, frag_opt) = match target_id.split_once('#') {
                        Some((b, f)) if !f.trim().is_empty() => {
                            (b.to_string(), Some(f.trim().to_string()))
                        }
                        Some((b, _)) => (b.to_string(), None),
                        None => (target_id.clone(), None),
                    };
                    let key = item_handle.clone().unwrap_or_else(|| base_id.clone());
                    let _ = self.node.ensure_document_synced(key.clone());
                    let tree_opt = self
                        .node
                        .inspect_item_by_handle_or_id(key)
                        .or_else(|| self.node.inspect_item_by_handle_or_id(base_id.clone()));
                    if let Some(ref tree) = tree_opt {
                        if let Some(UiKind::Document { ref anchors, .. }) =
                            tree.nodes.get(tree.root as usize).map(|n| &n.kind)
                        {
                            let target_block_idx = frag_opt.as_deref().and_then(|frag| {
                                subverse_core::markdown_doc::resolve_md_anchor(anchors, frag)
                            });
                            self.open_document_reader(item_handle, base_id);
                            if let (Some(anchor), Some(opened)) =
                                (frag_opt, self.doc_reader.as_ref())
                            {
                                if let Some(block_idx) = target_block_idx {
                                    let scroll_id = DocScope::Reader.scrollable_id();
                                    let widget_id = md_anchor_container_id(
                                        DocScope::Reader,
                                        &opened.doc_id,
                                        block_idx,
                                    );
                                    self.status_note = None;
                                    return iced::advanced::widget::operate(
                                        FindDocAnchorOffset::new(
                                            scroll_id.clone().into(),
                                            widget_id.into(),
                                        ),
                                    )
                                    .then(move |offset_opt| {
                                        if let Some(y) = offset_opt {
                                            scrollable::scroll_to(
                                                scroll_id.clone(),
                                                scrollable::AbsoluteOffset { x: 0.0, y },
                                            )
                                        } else {
                                            Task::none()
                                        }
                                    });
                                }
                                self.status_note = Some(format!(
                                    "Section #{anchor} not found in document"
                                ));
                            } else {
                                self.status_note = None;
                                return scrollable::scroll_to(
                                    DocScope::Reader.scrollable_id(),
                                    scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                                );
                            }
                            return Task::none();
                        }
                    }
                    if tree_opt.is_none()
                        && base_id
                            .get(..5)
                            .is_some_and(|p| p.eq_ignore_ascii_case("wiki:"))
                    {
                        self.status_note =
                            Some(format!("Page '{base_id}' not found in dataset"));
                        return Task::none();
                    }
                    let view = self.node.inspect_item_relations(base_id);
                    self.relations_modal = Some(RelationsModalState {
                        view,
                        target_tree: tree_opt,
                    });
                }
                UiAction::OpenRelationsModal {
                    target_id,
                    target_title,
                } => {
                    let target_tree = self.node.inspect_item_by_handle_or_id(target_id.clone());
                    let mut view = self.node.inspect_item_relations(target_id.clone());
                    if view.target_title == target_id && !target_title.trim().is_empty() {
                        view.target_title = target_title;
                    }
                    self.relations_modal = Some(RelationsModalState { view, target_tree });
                }
                UiAction::StartRespond {
                    item_handle,
                    summary,
                } => {
                    let targets = self
                        .node
                        .response_targets_for_handle(item_handle.clone(), self.active_weave_id.clone());
                    self.response_draft = Some(ResponseDraftState {
                        target_handle: item_handle,
                        target_summary: summary,
                        targets,
                        selected_idx: 0,
                        text: String::new(),
                        error: None,
                    });
                }
                UiAction::ToggleAudioPlay {
                    audio_id,
                    item_handle,
                    duration_ms,
                } => {
                    if let Some(rec) = self.voice_recorder.take() {
                        let _ = rec.stop();
                    }
                    let active_same = self
                        .audio_player
                        .active_view()
                        .is_some_and(|a| a.audio_id == audio_id);
                    let bytes = if active_same {
                        Vec::new()
                    } else {
                        let lookup = item_handle.unwrap_or_else(|| audio_id.clone());
                        match self.node.read_audio_bytes(lookup) {
                            Some(b) => b,
                            None => {
                                self.last_error = Some(
                                    "Audio stream is not synced locally yet (or key is withheld)."
                                        .to_string(),
                                );
                                return Task::none();
                            }
                        }
                    };
                    if let Err(e) = self.audio_player.play_or_toggle(audio_id, bytes, duration_ms) {
                        self.last_error = Some(e);
                    } else {
                        self.last_error = None;
                    }
                }
                UiAction::SeekAudio {
                    audio_id,
                    item_handle,
                    duration_ms,
                    fraction,
                } => {
                    if let Some(rec) = self.voice_recorder.take() {
                        let _ = rec.stop();
                    }
                    let active_same = self
                        .audio_player
                        .active_view()
                        .is_some_and(|a| a.audio_id == audio_id);
                    let bytes_opt = if active_same {
                        None
                    } else {
                        self.node
                            .read_audio_bytes(item_handle.unwrap_or_else(|| audio_id.clone()))
                    };
                    if let Err(e) = self
                        .audio_player
                        .seek_fraction(audio_id, bytes_opt, duration_ms, fraction)
                    {
                        self.last_error = Some(e);
                    } else {
                        self.last_error = None;
                    }
                }
                UiAction::CycleAudioSpeed => {
                    self.audio_player.cycle_speed();
                }
                UiAction::JumpToDocAnchor {
                    scope,
                    doc_id,
                    anchor,
                    target_block_idx,
                } => {
                    if let Some(block_idx) = target_block_idx {
                        let scroll_id = scope.scrollable_id();
                        let target_id = md_anchor_container_id(scope, &doc_id, block_idx);
                        self.status_note = None;
                        return iced::advanced::widget::operate(FindDocAnchorOffset::new(
                            scroll_id.clone().into(),
                            target_id.into(),
                        ))
                        .then(move |offset_opt| {
                            if let Some(y) = offset_opt {
                                scrollable::scroll_to(
                                    scroll_id.clone(),
                                    scrollable::AbsoluteOffset { x: 0.0, y },
                                )
                            } else {
                                Task::none()
                            }
                        });
                    } else {
                        self.status_note =
                            Some(format!("Section #{anchor} not found in document"));
                    }
                }
                UiAction::CopyExternalUrl(url) => {
                    self.status_note = Some(format!(
                        "Copied external link to clipboard (browser never opened): {url}"
                    ));
                    return iced::clipboard::write(url);
                }
                UiAction::CopyCodeBlock(code) => {
                    self.status_note = Some("Copied code block to clipboard".to_string());
                    return iced::clipboard::write(code);
                }
                UiAction::IdBadge(action) => {
                    return self.handle_id_badge_action(action);
                }
            },

            Message::CloseLightbox => {
                if self.peek_id.is_some() {
                    self.peek_id = None;
                } else if self.lightbox.is_some() {
                    self.lightbox = None;
                } else if self.response_draft.is_some() {
                    self.response_draft = None;
                } else if self.relations_modal.is_some() {
                    self.relations_modal = None;
                } else if self.doc_reader.is_some() {
                    self.doc_reader = None;
                } else {
                    self.onboarding.qr_modal_open = false;
                    self.onboarding.online_accept = None;
                    self.stack_drag = None;
                    self.weave_drop_target = None;
                }
            }

            Message::OpenDocComposer => {
                self.doc_composer = Some(DocComposerState {
                    title: String::new(),
                    summary: String::new(),
                    body: text_editor::Content::new(),
                    split_preview: true,
                    preview_tree: Some(self.node.preview_markdown_draft(
                        String::new(),
                        String::new(),
                        String::new(),
                    )),
                    error: None,
                });
            }

            Message::CloseDocComposer => {
                self.doc_composer = None;
            }

            Message::DocComposerTitleChanged(v) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.title = v;
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerSummaryChanged(v) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.summary = v;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerEditorAction(action) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.body.perform(action);
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerInsertSnippet(snippet) => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.body
                        .perform(text_editor::Action::Edit(text_editor::Edit::Paste(
                            Arc::new(snippet),
                        )));
                    comp.error = None;
                }
                self.refresh_doc_composer_preview();
            }

            Message::DocComposerTogglePreview => {
                if let Some(ref mut comp) = self.doc_composer {
                    comp.split_preview = !comp.split_preview;
                }
                self.refresh_doc_composer_preview();
            }

            Message::SaveDocumentToStack => {
                let draft_opt = self
                    .doc_composer
                    .as_ref()
                    .map(|c| (c.title.clone(), c.summary.clone(), c.body.text()));
                if let Some((title, summary, body)) = draft_opt {
                    let out = self.node.create_document_to_stack(title.clone(), summary, body);
                    if out.ok {
                        self.doc_composer = None;
                        self.last_error = None;
                        self.selected_slot = 0;
                        self.status_note = Some(format!("Saved Document '{}' onto Stack (ToS)", title.trim()));
                        self.refresh_stack_and_suggestions();
                        self.refresh_weaves();
                    } else if let Some(ref mut c) = self.doc_composer {
                        c.error = out.error_message;
                    }
                }
            }

            Message::CloseDocReader => {
                self.doc_reader = None;
            }

            Message::DocReaderBack => {
                if let Some(mut dr) = self.doc_reader.take() {
                    if let Some((prev_handle, prev_doc_id)) = dr.history.pop() {
                        self.open_document_reader_with_history(
                            prev_handle,
                            prev_doc_id,
                            dr.history,
                        );
                        self.status_note = None;
                        return scrollable::scroll_to(
                            DocScope::Reader.scrollable_id(),
                            scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
                        );
                    }
                }
            }

            Message::CloseRelationsModal => {
                self.relations_modal = None;
            }

            Message::SelectResponseTarget(idx) => {
                if let Some(ref mut d) = self.response_draft {
                    if idx < d.targets.len() {
                        d.selected_idx = idx;
                        d.error = None;
                    }
                }
            }

            Message::ResponseDraftChanged(v) => {
                if let Some(ref mut d) = self.response_draft {
                    d.text = v;
                    d.error = None;
                }
            }

            Message::SubmitTextResponse => {
                self.submit_response_draft(None);
            }

            Message::SubmitStackTosResponse => {
                self.submit_response_draft(Some(0));
            }

            Message::CancelResponseDraft => {
                self.response_draft = None;
            }

            Message::ToggleWeaveDocExpand(wid) => {
                if !self.expanded_doc_weaves.remove(&wid) {
                    self.expanded_doc_weaves.insert(wid);
                }
            }

            Message::StartVoiceRecording => {
                // Single-player lockout: stop any playing clip before capturing microphone input.
                self.audio_player.stop();
                match VoiceRecorder::start() {
                    Ok(rec) => {
                        self.voice_recorder = Some(rec);
                        self.last_error = None;
                        self.status_note = Some("Recording voice note…".to_string());
                    }
                    Err(e) => {
                        self.last_error = Some(e);
                    }
                }
            }

            Message::StopVoiceRecording => {
                if let Some(rec) = self.voice_recorder.take() {
                    let (sample_rate, pcm) = rec.stop();
                    let out = self.node.ingest_voice_note_pcm(
                        "Voice Note".to_string(),
                        sample_rate,
                        pcm,
                    );
                    if out.ok {
                        self.last_error = None;
                        self.selected_slot = 0;
                        self.status_note = Some("Saved Voice Note onto Stack (ToS)".to_string());
                    } else {
                        self.last_error = out.error_message;
                    }
                    self.refresh_stack_and_suggestions();
                    self.refresh_weaves();
                }
            }

            Message::CancelVoiceRecording => {
                if let Some(rec) = self.voice_recorder.take() {
                    let _ = rec.stop();
                    self.status_note = Some("Canceled voice recording".to_string());
                }
            }

            Message::AudioTick => {
                self.audio_player.tick();
            }

            Message::PickImageFile { send_to_weave } => {
                return Task::perform(
                    async move {
                        let out = tokio::task::spawn_blocking(|| {
                            std::process::Command::new("zenity")
                                .args([
                                    "--file-selection",
                                    "--title=Select Image for Subverse",
                                    "--file-filter=Images | *.png *.jpg *.jpeg *.webp *.gif *.bmp",
                                ])
                                .output()
                        })
                        .await;
                        match out {
                            Ok(Ok(o)) if o.status.success() => {
                                let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                if raw.is_empty() {
                                    (None, None)
                                } else {
                                    (Some(PathBuf::from(raw)), None)
                                }
                            }
                            Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                            Ok(Ok(o)) => (
                                None,
                                Some(format!(
                                    "Image picker failed (exit {:?}): {}",
                                    o.status.code(),
                                    String::from_utf8_lossy(&o.stderr).trim()
                                )),
                            ),
                            Ok(Err(e)) => (
                                None,
                                Some(format!(
                                    "Could not launch 'zenity' file picker ({e}) — drop an image file onto the window instead."
                                )),
                            ),
                            Err(e) => (None, Some(format!("Image picker task failed: {e}"))),
                        }
                    },
                    move |(path, error)| Message::ImageFilePicked {
                        path,
                        error,
                        send_to_weave: send_to_weave.clone(),
                    },
                );
            }

            Message::ImageFilePicked {
                path,
                error,
                send_to_weave,
            } => {
                if let Some(err) = error {
                    self.last_error = Some(err);
                } else if let Some(p) = path {
                    self.ingest_image_from_path(&p, send_to_weave);
                }
            }

            Message::ImageFileDropped(path) => {
                let target_weave = self
                    .active_weave_summary()
                    .filter(|w| w.has_local_input)
                    .map(|w| w.weave_id.clone());
                self.ingest_file_from_path(&path, target_weave);
            }

            Message::PickAnyFile { send_to_weave } => {
                return Task::perform(
                    async move {
                        let out = tokio::task::spawn_blocking(|| {
                            std::process::Command::new("zenity")
                                .args(["--file-selection", "--title=Attach File to Subverse"])
                                .output()
                        })
                        .await;
                        match out {
                            Ok(Ok(o)) if o.status.success() => {
                                let raw = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                if raw.is_empty() {
                                    (None, None)
                                } else {
                                    (Some(PathBuf::from(raw)), None)
                                }
                            }
                            Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                            Ok(Ok(o)) => (
                                None,
                                Some(format!(
                                    "File picker failed (exit {:?}): {}",
                                    o.status.code(),
                                    String::from_utf8_lossy(&o.stderr).trim()
                                )),
                            ),
                            Ok(Err(e)) => (
                                None,
                                Some(format!(
                                    "Could not launch 'zenity' file picker ({e}) — drag & drop any file onto the window instead."
                                )),
                            ),
                            Err(e) => (None, Some(format!("File picker task failed: {e}"))),
                        }
                    },
                    move |(path, error)| Message::AnyFilePicked {
                        path,
                        error,
                        send_to_weave: send_to_weave.clone(),
                    },
                );
            }

            Message::AnyFilePicked {
                path,
                error,
                send_to_weave,
            } => {
                if let Some(err) = error {
                    self.last_error = Some(err);
                } else if let Some(p) = path {
                    self.ingest_file_from_path(&p, send_to_weave);
                }
            }

            Message::FileOpenFinished { filename, result } => match result {
                Ok(exported_path) => {
                    self.last_error = None;
                    self.status_note = Some(format!(
                        "Opened read-only '{filename}' ({exported_path})"
                    ));
                }
                Err(err) => {
                    self.last_error = Some(err);
                }
            },

            Message::FileSaveFinished { filename, result } => match result {
                Ok(Some(saved_path)) => {
                    self.last_error = None;
                    self.status_note = Some(format!(
                        "Saved writable copy '{filename}' -> {saved_path}"
                    ));
                }
                Ok(None) => {
                    self.status_note = Some(format!("Canceled saving '{filename}'"));
                }
                Err(err) => {
                    self.last_error = Some(err);
                }
            },

            Message::EntropyKeyPress(key_desc) => {
                let ns = self.onboarding.started_instant.elapsed().as_nanos() as u64;
                self.onboarding.status = self
                    .node
                    .record_user_entropy(key_desc.into_bytes(), ns);
            }

            Message::OpenIntroduceModal => {
                self.refresh_personas();
                let choice = IntroIdentityChoice::Existing {
                    root_address: self.active_persona.root_address.clone(),
                };
                self.onboarding.qr_identity_choice = choice.clone();
                self.onboarding.qr_new_persona_name.clear();
                self.onboarding.qr_new_persona_glyph = "🙂".to_string();
                self.onboarding.qr_error = None;
                self.onboarding.qr_modal_open = true;
                match self.node.start_qr_introduction_as(choice) {
                    Ok(st) => self.onboarding.sync_qr_stage(st),
                    Err(msg) => {
                        self.onboarding.qr_error = Some(msg.clone());
                        self.onboarding.sync_qr_stage(subverse_core::QrIntroStage::Failed {
                            message: msg,
                        });
                    }
                }
            }

            Message::OpenBrokerIntroModal(preselect) => {
                self.trusted_contacts = self.node.trusted_contacts();
                self.open_drawer = None;
                self.onboarding.broker_intro = BrokerIntroModalState {
                    open: true,
                    party_a_address: preselect,
                    party_b_address: None,
                    note: String::new(),
                    error: None,
                };
            }

            Message::SetContactIntroPolicy(policy) => {
                if let Some(ref wid) = self.active_weave_id {
                    let out = self
                        .node
                        .update_contact_trust(wid.clone(), String::new(), policy);
                    if !out.ok {
                        self.last_error = out.error_message;
                    } else {
                        self.active_provenance = self.node.contact_provenance(wid.clone());
                        self.trusted_contacts = self.node.trusted_contacts();
                    }
                }
            }

            Message::OpenNotificationWeave(wid) => {
                self.select_weave(wid);
            }

            Message::DismissNotification => {
                self.active_notification = None;
            }

            Message::VcardFilePicked { path, error } => {
                if let Some(err) = error {
                    self.onboarding.error = Some(err);
                } else if let Some(p) = path {
                    match std::fs::read_to_string(&p) {
                        Ok(raw_vcf) => {
                            let draft = self.node.parse_vcard_for_profile(raw_vcf);
                            self.onboarding.apply_vcard_draft(draft);
                            self.onboarding.error = None;
                        }
                        Err(e) => {
                            self.onboarding.error =
                                Some(format!("Failed reading {}: {e}", p.display()));
                        }
                    }
                }
            }

            Message::AvatarFilePicked { path, error } => {
                if let Some(err) = error {
                    self.onboarding.error = Some(err);
                } else if let Some(p) = path {
                    match std::fs::read(&p) {
                        Ok(raw_bytes) => {
                            if let Ok(img) = ::image::load_from_memory(&raw_bytes) {
                                let thumb = img.resize(512, 512, ::image::imageops::FilterType::Lanczos3);
                                let mut buf = Vec::new();
                                let mut cur = std::io::Cursor::new(&mut buf);
                                if thumb.write_to(&mut cur, ::image::ImageOutputFormat::Jpeg(88)).is_ok() {
                                    let fname = p
                                        .file_name()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("avatar.jpg")
                                        .to_string();
                                    self.onboarding.avatar_preview =
                                        Some(iced_image::Handle::from_bytes(buf.clone()));
                                    self.onboarding.avatar_upload = Some(AvatarUpload {
                                        file_name: fname,
                                        mime_type: "image/jpeg".to_string(),
                                        width: thumb.width(),
                                        height: thumb.height(),
                                        bytes: buf,
                                    });
                                    self.onboarding.error = None;
                                }
                            } else {
                                self.onboarding.error =
                                    Some("Unsupported avatar image format.".to_string());
                            }
                        }
                        Err(e) => {
                            self.onboarding.error =
                                Some(format!("Failed reading {}: {e}", p.display()));
                        }
                    }
                }
            }

            Message::Onboarding(act) => match act {
                OnboardingAction::ChooseCreateNew => {
                    self.onboarding.welcome_choice = WelcomeChoice::CollectingEntropy;
                    self.onboarding.error = None;
                }
                OnboardingAction::ChooseRestore => {
                    self.onboarding.welcome_choice = WelcomeChoice::RestoringMnemonic;
                    self.onboarding.error = None;
                }
                OnboardingAction::BackToLanding => {
                    if self.onboarding.welcome_choice == WelcomeChoice::PairingNewDevice {
                        self.node.cancel_device_pairing();
                        self.onboarding.sync_pair_stage(PairDeviceStage::Idle);
                    }
                    self.onboarding.welcome_choice = WelcomeChoice::Landing;
                    self.onboarding.error = None;
                }
                OnboardingAction::ChoosePairDevice => {
                    self.onboarding.welcome_choice = WelcomeChoice::PairingNewDevice;
                    self.onboarding.error = None;
                    let st = self.node.start_pair_new_device();
                    self.onboarding.sync_pair_stage(st);
                }
                OnboardingAction::EntropySwirl => {
                    let ns = self.onboarding.started_instant.elapsed().as_nanos() as u64;
                    self.onboarding.status = self
                        .node
                        .record_user_entropy(ns.to_le_bytes().to_vec(), ns);
                }
                OnboardingAction::GenerateSeed => {
                    let out = self.node.generate_onboarding_seed();
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::ProceedToBackupQuiz => {
                    self.onboarding.backup_quiz_step = true;
                    self.onboarding.backup_quiz_failed = false;
                    self.onboarding.accept_lost_key_risk = false;
                    self.onboarding.quiz_word_a.clear();
                    self.onboarding.quiz_word_b.clear();
                    self.onboarding.error = None;
                }
                OnboardingAction::BackToBackupWords => {
                    self.onboarding.backup_quiz_step = false;
                    self.onboarding.backup_quiz_failed = false;
                    self.onboarding.accept_lost_key_risk = false;
                    self.onboarding.error = None;
                }
                OnboardingAction::RevealBackupRiskEscape => {
                    self.onboarding.backup_quiz_failed = true;
                }
                OnboardingAction::AcceptLostKeyRiskToggled(v) => {
                    self.onboarding.accept_lost_key_risk = v;
                }
                OnboardingAction::SkipBackupAcceptingRisk => {
                    if !self.onboarding.accept_lost_key_risk {
                        return Task::none();
                    }
                    let out = self.node.skip_seed_backup_accepting_risk();
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::QuizWordAChanged(v) => {
                    self.onboarding.quiz_word_a = v;
                }
                OnboardingAction::QuizWordBChanged(v) => {
                    self.onboarding.quiz_word_b = v;
                }
                OnboardingAction::ConfirmBackup => {
                    let out = self.node.confirm_seed_backup(
                        self.onboarding.quiz_word_a.clone(),
                        self.onboarding.quiz_word_b.clone(),
                    );
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.backup_quiz_step = false;
                        self.onboarding.backup_quiz_failed = false;
                        self.onboarding.accept_lost_key_risk = false;
                        self.onboarding.quiz_word_a.clear();
                        self.onboarding.quiz_word_b.clear();
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                    } else {
                        self.onboarding.backup_quiz_failed = true;
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::RestorePhraseChanged(v) => {
                    let trailing = if v.ends_with(char::is_whitespace) {
                        ""
                    } else {
                        v.split_whitespace().last().unwrap_or("")
                    };
                    self.onboarding.restore_suggestions = if trailing.is_empty() {
                        Vec::new()
                    } else {
                        self.node.suggest_mnemonic_words(trailing.to_string(), 6)
                    };
                    self.onboarding.restore_phrase = v;
                }
                OnboardingAction::RestorePassphraseChanged(v) => {
                    self.onboarding.restore_passphrase = v;
                }
                OnboardingAction::ApplySuggestedWord(word) => {
                    let mut parts: Vec<&str> =
                        self.onboarding.restore_phrase.split_whitespace().collect();
                    if !parts.is_empty()
                        && !self.onboarding.restore_phrase.ends_with(char::is_whitespace)
                    {
                        parts.pop();
                    }
                    let mut next = parts.join(" ");
                    if !next.is_empty() {
                        next.push(' ');
                    }
                    next.push_str(&word);
                    next.push(' ');
                    self.onboarding.restore_phrase = next;
                    self.onboarding.restore_suggestions.clear();
                }
                OnboardingAction::SubmitRestore => {
                    let out = self.node.restore_from_mnemonic(
                        self.onboarding.restore_phrase.clone(),
                        self.onboarding.restore_passphrase.clone(),
                    );
                    if out.ok {
                        self.onboarding.restore_phrase.clear();
                        self.onboarding.restore_passphrase.clear();
                        self.onboarding.error = None;
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                        self.refresh_stack_and_suggestions();
                        self.refresh_weaves();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::PickVcardFile => {
                    return Task::perform(
                        async move {
                            let out = tokio::task::spawn_blocking(|| {
                                std::process::Command::new("zenity")
                                    .args([
                                        "--file-selection",
                                        "--title=Select Contact vCard (.vcf)",
                                        "--file-filter=vCard | *.vcf",
                                    ])
                                    .output()
                            })
                            .await;
                            match out {
                                Ok(Ok(o)) if o.status.success() => {
                                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                    (if s.is_empty() { None } else { Some(PathBuf::from(s)) }, None)
                                }
                                Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                                _ => (None, Some("Could not open vCard picker.".to_string())),
                            }
                        },
                        |(path, error)| Message::VcardFilePicked { path, error },
                    );
                }
                OnboardingAction::PickAvatarFile => {
                    return Task::perform(
                        async move {
                            let out = tokio::task::spawn_blocking(|| {
                                std::process::Command::new("zenity")
                                    .args([
                                        "--file-selection",
                                        "--title=Select Profile Photo",
                                        "--file-filter=Images | *.png *.jpg *.jpeg *.webp",
                                    ])
                                    .output()
                            })
                            .await;
                            match out {
                                Ok(Ok(o)) if o.status.success() => {
                                    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
                                    (if s.is_empty() { None } else { Some(PathBuf::from(s)) }, None)
                                }
                                Ok(Ok(o)) if o.status.code() == Some(1) => (None, None),
                                _ => (None, Some("Could not open image picker.".to_string())),
                            }
                        },
                        |(path, error)| Message::AvatarFilePicked { path, error },
                    );
                }
                OnboardingAction::ClearAvatar => {
                    self.onboarding.avatar_upload = None;
                    self.onboarding.avatar_preview = None;
                }
                OnboardingAction::DisplayNameChanged(v) => {
                    self.onboarding.profile_display_name = v;
                }
                OnboardingAction::BioChanged(v) => {
                    self.onboarding.profile_bio = v;
                }
                OnboardingAction::FieldValueChanged(idx, val) => {
                    if let Some(f) = self.onboarding.profile_fields.get_mut(idx) {
                        f.value = val;
                    }
                }
                OnboardingAction::FieldPublicToggled(idx, pub_flag) => {
                    if let Some(f) = self.onboarding.profile_fields.get_mut(idx) {
                        f.publish_public = pub_flag;
                    }
                }
                OnboardingAction::AddContactField(kind) => {
                    let lbl = match kind {
                        ProfileFieldKind::Phone => "Phone",
                        ProfileFieldKind::Email => "Email",
                        ProfileFieldKind::Organization => "Organization",
                        ProfileFieldKind::Address => "Address",
                    };
                    self.onboarding.profile_fields.push(ProfileFieldItem {
                        kind,
                        label: lbl.to_string(),
                        value: String::new(),
                        publish_public: false,
                    });
                }
                OnboardingAction::PrivateShippingChanged(v) => {
                    self.onboarding.private_shipping = v;
                }
                OnboardingAction::SaveShippingPrivatelyToggled(b) => {
                    self.onboarding.save_shipping_privately = b;
                }
                OnboardingAction::CompleteProfile => {
                    let priv_ship = if self.onboarding.save_shipping_privately
                        && !self.onboarding.private_shipping.trim().is_empty()
                    {
                        Some(self.onboarding.private_shipping.clone())
                    } else {
                        None
                    };
                    let out = self.node.complete_profile_setup(
                        self.onboarding.profile_display_name.clone(),
                        self.onboarding.profile_bio.clone(),
                        self.onboarding.profile_fields.clone(),
                        self.onboarding.avatar_upload.clone(),
                        priv_ship,
                    );
                    if out.ok {
                        self.onboarding.error = None;
                        self.onboarding.status = self.node.onboarding_status();
                        self.identity = self.node.public_identity();
                        self.refresh_stack_and_suggestions();
                        self.refresh_weaves();
                    } else {
                        self.onboarding.error = out.error_message;
                    }
                }
                OnboardingAction::CloseQrModal => {
                    self.node.cancel_qr_introduction();
                    self.onboarding.qr_modal_open = false;
                    self.onboarding.qr_error = None;
                }
                OnboardingAction::CopyQrPayload(payload) => {
                    self.status_note = Some("Copied introduction URI to clipboard".to_string());
                    return iced::clipboard::write(payload);
                }
                OnboardingAction::ScanUriChanged(v) => {
                    self.onboarding.scan_uri_input = v;
                }
                OnboardingAction::SubmitScannedQr => {
                    let choice = match &self.onboarding.qr_identity_choice {
                        IntroIdentityChoice::NewNamed { .. }
                            if !self.onboarding.qr_new_persona_name.trim().is_empty() =>
                        {
                            IntroIdentityChoice::NewNamed {
                                display_name: self.onboarding.qr_new_persona_name.trim().to_string(),
                                avatar_glyph: self.onboarding.qr_new_persona_glyph.trim().to_string(),
                            }
                        }
                        other => other.clone(),
                    };
                    let out = self
                        .node
                        .submit_scanned_qr_as(self.onboarding.scan_uri_input.clone(), choice);
                    if out.ok {
                        self.onboarding.qr_error = None;
                        self.onboarding.sync_qr_stage(self.node.qr_intro_status());
                        self.refresh_weaves();
                    } else {
                        self.onboarding.qr_error = out.error_message;
                    }
                }
                OnboardingAction::QrSelectExistingPersona(root) => {
                    let choice = IntroIdentityChoice::Existing { root_address: root };
                    self.onboarding.qr_identity_choice = choice.clone();
                    match self.node.start_qr_introduction_as(choice) {
                        Ok(st) => {
                            self.onboarding.qr_error = None;
                            self.onboarding.sync_qr_stage(st);
                            self.refresh_weaves();
                        }
                        Err(msg) => self.onboarding.qr_error = Some(msg),
                    }
                }
                OnboardingAction::QrSelectFreshAnon => {
                    self.onboarding.qr_identity_choice = IntroIdentityChoice::FreshAnonymous;
                    match self
                        .node
                        .start_qr_introduction_as(IntroIdentityChoice::FreshAnonymous)
                    {
                        Ok(st) => {
                            self.onboarding.qr_error = None;
                            let minted = self.node.active_persona().root_address;
                            self.onboarding.qr_identity_choice =
                                IntroIdentityChoice::Existing { root_address: minted };
                            self.onboarding.sync_qr_stage(st);
                            self.refresh_weaves();
                        }
                        Err(msg) => self.onboarding.qr_error = Some(msg),
                    }
                }
                OnboardingAction::QrSelectNewNamedMode => {
                    self.onboarding.qr_identity_choice = IntroIdentityChoice::NewNamed {
                        display_name: self.onboarding.qr_new_persona_name.clone(),
                        avatar_glyph: self.onboarding.qr_new_persona_glyph.clone(),
                    };
                    self.onboarding.qr_error = None;
                }
                OnboardingAction::QrNewPersonaNameChanged(v) => {
                    self.onboarding.qr_new_persona_name = v;
                }
                OnboardingAction::QrNewPersonaGlyphChanged(v) => {
                    self.onboarding.qr_new_persona_glyph = v;
                }
                OnboardingAction::QrCreateAndSelectNewNamed => {
                    let choice = IntroIdentityChoice::NewNamed {
                        display_name: self.onboarding.qr_new_persona_name.trim().to_string(),
                        avatar_glyph: self.onboarding.qr_new_persona_glyph.trim().to_string(),
                    };
                    match self.node.start_qr_introduction_as(choice) {
                        Ok(st) => {
                            self.onboarding.qr_error = None;
                            let minted = self.node.active_persona().root_address;
                            self.onboarding.qr_identity_choice =
                                IntroIdentityChoice::Existing { root_address: minted };
                            self.onboarding.qr_new_persona_name.clear();
                            self.onboarding.sync_qr_stage(st);
                            self.refresh_weaves();
                        }
                        Err(msg) => self.onboarding.qr_error = Some(msg),
                    }
                }
                OnboardingAction::QrConfirmNameChanged(v) => {
                    self.onboarding.qr_confirm_name = v;
                }
                OnboardingAction::QrIntroPolicyChanged(pol) => {
                    self.onboarding.qr_intro_policy = pol;
                }
                OnboardingAction::ConfirmQrIntro(session_id) => {
                    let out = self.node.confirm_qr_introduction(
                        session_id,
                        self.onboarding.qr_confirm_name.clone(),
                        self.onboarding.qr_intro_policy,
                    );
                    if out.ok {
                        self.onboarding.qr_modal_open = false;
                        self.onboarding.qr_error = None;
                        self.sidebar_tab = SidebarTab::Weaves;
                        self.refresh_weaves();
                    } else {
                        self.onboarding.qr_error = out.error_message;
                    }
                }
                OnboardingAction::OnlineLocalNameChanged(v) => {
                    if let Some(ref mut p) = self.onboarding.online_accept {
                        p.local_name = v;
                    }
                }
                OnboardingAction::OnlineIntroPolicyChanged(pol) => {
                    if let Some(ref mut p) = self.onboarding.online_accept {
                        p.intro_policy = pol;
                    }
                }
                OnboardingAction::ConfirmOnlineIntro => {
                    if let Some(p) = self.onboarding.online_accept.take() {
                        let out = self.node.accept_introduction(
                            p.invite_id,
                            p.local_name,
                            p.intro_policy,
                        );
                        if !out.ok {
                            self.last_error = out.error_message;
                        }
                        self.refresh_weaves();
                    }
                }
                OnboardingAction::CancelOnlineIntro => {
                    self.onboarding.online_accept = None;
                }
                OnboardingAction::CloseBrokerIntroModal => {
                    self.onboarding.broker_intro.open = false;
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::BrokerSelectPartyA(addr) => {
                    if self.onboarding.broker_intro.party_b_address.as_deref() == Some(addr.as_str())
                    {
                        self.onboarding.broker_intro.party_b_address = None;
                    }
                    self.onboarding.broker_intro.party_a_address = Some(addr);
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::BrokerSelectPartyB(addr) => {
                    if self.onboarding.broker_intro.party_a_address.as_deref() == Some(addr.as_str())
                    {
                        self.onboarding.broker_intro.party_a_address = None;
                    }
                    self.onboarding.broker_intro.party_b_address = Some(addr);
                    self.onboarding.broker_intro.error = None;
                }
                OnboardingAction::BrokerNoteChanged(v) => {
                    self.onboarding.broker_intro.note = v;
                }
                OnboardingAction::SubmitBrokerIntro => {
                    if let (Some(a), Some(b)) = (
                        self.onboarding.broker_intro.party_a_address.clone(),
                        self.onboarding.broker_intro.party_b_address.clone(),
                    ) {
                        let note = {
                            let t = self.onboarding.broker_intro.note.trim().to_string();
                            (!t.is_empty()).then_some(t)
                        };
                        let out = self.node.introduce_contacts(a, b, note);
                        if out.ok {
                            self.onboarding.broker_intro = BrokerIntroModalState::default();
                            self.status_note =
                                Some("🔗 Sent introductions to both contacts".to_string());
                            self.refresh_weaves();
                        } else {
                            self.onboarding.broker_intro.error = out.error_message;
                        }
                    } else {
                        self.onboarding.broker_intro.error =
                            Some("Select two distinct trusted contacts first.".to_string());
                    }
                }
                OnboardingAction::CopyPairQrPayload(payload) => {
                    self.status_note = Some("Copied device pairing URI to clipboard".to_string());
                    return iced::clipboard::write(payload);
                }
                OnboardingAction::OpenLinkDeviceModal => {
                    self.onboarding.pair_modal_open = true;
                    self.onboarding.pair_error = None;
                    self.onboarding.sync_pair_stage(self.node.device_pair_status());
                }
                OnboardingAction::CloseLinkDeviceModal => {
                    self.node.cancel_device_pairing();
                    self.onboarding.pair_modal_open = false;
                    self.onboarding.pair_uri_input.clear();
                    self.onboarding.pair_error = None;
                    self.onboarding.sync_pair_stage(PairDeviceStage::Idle);
                }
                OnboardingAction::PairUriChanged(v) => {
                    self.onboarding.pair_uri_input = v;
                }
                OnboardingAction::SubmitPairUri => {
                    let out = self
                        .node
                        .submit_scanned_pair_qr(self.onboarding.pair_uri_input.clone());
                    if out.ok {
                        self.onboarding.pair_error = None;
                        self.onboarding.sync_pair_stage(self.node.device_pair_status());
                    } else {
                        self.onboarding.pair_error = out.error_message;
                    }
                }
                OnboardingAction::ConfirmDevicePair(session_id) => {
                    let out = self.node.confirm_device_pairing(session_id);
                    if out.ok {
                        self.onboarding.pair_modal_open = false;
                        self.onboarding.pair_uri_input.clear();
                        self.onboarding.pair_error = None;
                        self.delegation_info = self.node.device_delegation_info();
                        self.status_note = Some("Paired new device cleanly".to_string());
                        self.refresh_weaves();
                    } else {
                        self.onboarding.pair_error = out.error_message;
                    }
                }
                OnboardingAction::OpenUpgradeModal => {
                    self.onboarding.upgrade_modal_open = true;
                    self.onboarding.upgrade_error = None;
                }
                OnboardingAction::CloseUpgradeModal => {
                    self.onboarding.upgrade_modal_open = false;
                    self.onboarding.upgrade_phrase.clear();
                    self.onboarding.upgrade_passphrase.clear();
                    self.onboarding.upgrade_error = None;
                }
                OnboardingAction::UpgradePhraseChanged(v) => {
                    self.onboarding.upgrade_phrase = v;
                }
                OnboardingAction::UpgradePassphraseChanged(v) => {
                    self.onboarding.upgrade_passphrase = v;
                }
                OnboardingAction::SubmitUpgradeDelegation => {
                    let phrase = self.onboarding.upgrade_phrase.clone();
                    let pass = self.onboarding.upgrade_passphrase.clone();
                    let out = self.node.upgrade_delegation_with_mnemonic(phrase, pass);
                    if out.ok {
                        self.onboarding.upgrade_modal_open = false;
                        self.onboarding.upgrade_phrase.clear();
                        self.onboarding.upgrade_passphrase.clear();
                        self.onboarding.upgrade_error = None;
                        self.delegation_info = self.node.device_delegation_info();
                        self.status_note = Some("Upgraded to 1-hop direct delegation".to_string());
                    } else {
                        self.onboarding.upgrade_error = out.error_message;
                    }
                }
                OnboardingAction::IdBadge(action) => {
                    return self.handle_id_badge_action(action);
                }
            },

            Message::IdBadge(action) => {
                return self.handle_id_badge_action(action);
            }

            Message::IdBadgeLongPressFired(seq) => {
                if let Some((active_seq, _)) = self.active_id_press {
                    if active_seq == seq {
                        if let Some((_, item)) = self.active_id_press.take() {
                            self.peek_id = Some(item);
                        }
                    }
                }
            }

            Message::CopyPeekId => {
                if let Some(ref peek) = self.peek_id {
                    let label = peek.label.clone();
                    let raw_id = peek.raw_id.clone();
                    return self.trigger_copy_id(&label, raw_id);
                }
            }

            Message::ClosePeekId => {
                self.peek_id = None;
            }

            Message::ClearCopyToast(seq) => {
                if let Some((active_seq, _)) = self.copy_toast {
                    if active_seq == seq {
                        self.copy_toast = None;
                    }
                }
            }

            Message::NoOp => {}

            Message::PaneResized(pane_grid::ResizeEvent { split, ratio }) => {
                self.panes.resize(split, ratio);
            }

            Message::PaneDragged(pane_grid::DragEvent::Dropped { pane, target }) => {
                self.panes.drop(pane, target);
            }

            Message::PaneDragged(_) => {}
        }

        Task::none()
    }

    fn trigger_copy_id(&mut self, label: &str, raw_id: String) -> Task<Message> {
        let msg = format!("✓ Copied {label}");
        self.copy_toast_seq = self.copy_toast_seq.wrapping_add(1);
        let toast_seq = self.copy_toast_seq;
        self.copy_toast = Some((toast_seq, msg.clone()));
        self.status_note = Some(msg);
        Task::batch([
            iced::clipboard::write(raw_id),
            Task::perform(
                async move {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    toast_seq
                },
                Message::ClearCopyToast,
            ),
        ])
    }

    fn handle_id_badge_action(&mut self, action: visual_hash::IdBadgeAction) -> Task<Message> {
        match action {
            visual_hash::IdBadgeAction::PressStart {
                label,
                raw_id,
                show_portrait,
            } => {
                self.id_press_seq = self.id_press_seq.wrapping_add(1);
                let seq = self.id_press_seq;
                self.active_id_press = Some((
                    seq,
                    PeekIdState {
                        label,
                        raw_id,
                        show_portrait,
                    },
                ));
                Task::perform(
                    async move {
                        tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                        seq
                    },
                    Message::IdBadgeLongPressFired,
                )
            }
            visual_hash::IdBadgeAction::PressRelease => {
                if let Some((_, item)) = self.active_id_press.take() {
                    return self.trigger_copy_id(&item.label, item.raw_id);
                }
                Task::none()
            }
            visual_hash::IdBadgeAction::PressCancel => {
                self.active_id_press = None;
                Task::none()
            }
            visual_hash::IdBadgeAction::RightClick {
                label,
                raw_id,
                show_portrait,
            } => {
                self.active_id_press = None;
                self.peek_id = Some(PeekIdState {
                    label,
                    raw_id,
                    show_portrait,
                });
                Task::none()
            }
        }
    }

    fn view_peek_id_modal<'a>(&'a self, peek: &'a PeekIdState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let mut col = column![
            row![
                text(peek.label.as_str()).size(15).color(p.text_primary),
                horizontal_space(),
                button(text("✕ Close").size(12))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::ClosePeekId),
            ]
            .align_y(Alignment::Center),
            horizontal_rule(1),
        ]
        .spacing(10);

        if peek.show_portrait {
            col = col.push(
                container(visual_hash::visual_hash_avatar(&peek.raw_id, 72.0))
                    .width(Length::Fill)
                    .center_x(Length::Fill),
            );
        }

        col = col.push(
            text_input("", &peek.raw_id)
                .font(Font::MONOSPACE)
                .size(12)
                .on_input(|_| Message::NoOp),
        );
        col = col.push(
            row![
                text("Select text above to copy, or use the button")
                    .size(11)
                    .color(p.text_muted),
                horizontal_space(),
                button(text("📋 Copy Full ID").size(12))
                    .padding([6, 12])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::CopyPeekId),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );

        container(col)
            .padding(18)
            .max_width(480.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    fn view(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let top_bar = self.view_top_bar();
        let grid = pane_grid(&self.panes, |_pane_id, pane_kind, _is_maximized| {
            let content: Element<'_, Message> = match pane_kind {
                IdePane::Sidebar => self.view_sidebar(),
                IdePane::Inspector => self.view_inspector(),
                IdePane::Workbench => self.view_workbench(),
            };
            pane_grid::Content::new(content).style(panel_box(dark))
        })
        .width(Length::Fill)
        .height(Length::Fill)
        .spacing(6)
        .on_resize(8, Message::PaneResized)
        .on_drag(Message::PaneDragged);

        let drawer_slot: Element<'_, Message> = if let Some(drawer) = self.open_drawer {
            container(self.view_drawer(drawer))
                .width(Length::Fill)
                .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };
        let notify_banner: Element<'_, Message> = if let Some(ref notif) = self.active_notification {
            container(
                row![
                    button(
                        row![
                            text("🔔").size(13).font(EMOJI_FONT),
                            text(format!("{}: {}", notif.title, notif.body))
                                .size(12)
                                .color(p.text_primary),
                            horizontal_space(),
                            text("Open Weave →").size(11).color(p.accent),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    )
                    .padding([5, 10])
                    .width(Length::Fill)
                    .style(subtle_button(dark, true, 6.0))
                    .on_press(Message::OpenNotificationWeave(notif.weave_id.clone())),
                    button(text("✕").size(12))
                        .padding([5, 9])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::DismissNotification),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding([6, 12])
            .width(Length::Fill)
            .style(panel_box(dark))
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };
        let root_col = column![
            top_bar,
            notify_banner,
            drawer_slot,
            container(grid)
                .padding(6)
                .width(Length::Fill)
                .height(Length::Fill),
        ]
        .spacing(0);

        let base_root: Element<'_, Message> = container(root_col)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(move |_theme| container::Style {
                background: Some(Background::Color(p.bg_app)),
                text_color: Some(p.text_primary),
                ..Default::default()
            })
            .into();

        let mut active_layer: Element<'_, Message> = if self.onboarding.status.stage
            != OnboardingStage::Ready
        {
            let overlay = view_onboarding_overlay(&self.onboarding, dark).map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.onboarding.qr_modal_open {
            let overlay = view_qr_intro_modal(&self.onboarding, dark).map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.onboarding.pair_modal_open {
            let overlay = view_link_device_modal(&self.onboarding, dark).map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.onboarding.upgrade_modal_open {
            let overlay =
                view_upgrade_delegation_modal(&self.onboarding, &self.delegation_info, dark)
                    .map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(ref pending) = self.onboarding.online_accept {
            let overlay = view_online_accept_modal(pending, dark).map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if self.onboarding.broker_intro.open {
            let overlay = view_broker_intro_modal(
                &self.onboarding.broker_intro,
                &self.trusted_contacts,
                dark,
            )
            .map(Message::Onboarding);
            stack![base_root, opaque(overlay)]
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else if let Some(ref lb) = self.lightbox {
            let (w, h) = lb.dimensions;
            let modal_header = row![
                text("🖼️").size(16).font(EMOJI_FONT),
                text(lb.title.as_str()).size(15).color(p.text_primary),
                horizontal_space(),
                text(format!("{w}×{h} · Scroll to zoom, drag to pan"))
                    .size(12)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
                button(text("✕ Close (Esc)").size(12))
                    .padding([5, 11])
                    .style(subtle_button(dark, false, 7.0))
                    .on_press(Message::CloseLightbox),
            ]
            .spacing(10)
            .align_y(Alignment::Center);

            let modal_card = container(
                column![
                    modal_header,
                    horizontal_rule(1),
                    container(
                        iced_image::viewer(lb.handle.clone())
                            .width(Length::Fill)
                            .height(Length::Fill),
                    )
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .style(chip_box(dark, 8.0)),
                ]
                .spacing(10)
                .width(Length::Fill)
                .height(Length::Fill),
            )
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(card_box(dark, true, 12.0));

            modal_backdrop(base_root, modal_card, 28)
        } else if let Some(ref draft) = self.response_draft {
            modal_backdrop(base_root, self.view_response_modal(draft), 48)
        } else if let Some(ref rm) = self.relations_modal {
            modal_backdrop(base_root, self.view_relations_modal(rm), 36)
        } else if let Some(ref dr) = self.doc_reader {
            modal_backdrop(base_root, self.view_doc_reader_modal(dr), 28)
        } else if let Some(ref comp) = self.doc_composer {
            modal_backdrop(base_root, self.view_doc_composer_modal(comp), 28)
        } else if let Some(drag) = self.stack_drag.as_ref().filter(|d| d.active) {
            if let (Some(pos), Some(pill)) = (drag.current, self.stack.get(drag.slot as usize)) {
                let type_color = hue_to_color(pill.type_hue, dark);
                let (badge_hint, hint_color) = if let Some(dst_pill) = self
                    .stack_slot_drop_target
                    .filter(|&d| d != drag.slot)
                    .and_then(|d| self.stack.get(d as usize))
                {
                    match can_drag_put_into(pill, dst_pill) {
                        Ok(()) => (format!("📮 Put into {}", dst_pill.summary), p.ok),
                        Err(msg) if dst_pill.is_append_only => (msg.to_string(), p.warn),
                        Err(_) => ("Drag to stream, container, or weave".to_string(), p.text_muted),
                    }
                } else if self.weave_drop_target.is_some() {
                    if pill.can_send_to_weave {
                        ("Drop to send →".to_string(), p.ok)
                    } else {
                        ("Cannot send".to_string(), p.warn)
                    }
                } else {
                    ("Drag to stream, container, or weave".to_string(), p.text_muted)
                };
                let ghost = container(
                    column![
                        row![
                            text(format!("#{}", pill.index))
                                .size(10)
                                .font(Font::MONOSPACE)
                                .color(p.text_muted),
                            text(pill.type_name.as_str())
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(type_color),
                            text(badge_hint)
                                .size(10)
                                .color(hint_color),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        text(pill.summary.as_str()).size(12).color(p.text_primary),
                    ]
                    .spacing(2),
                )
                .padding([6, 10])
                .style(card_box(dark, true, 8.0));

                let positioned = container(ghost)
                    .padding(Padding {
                        top: (pos.y + 14.0).max(0.0),
                        left: (pos.x + 14.0).max(0.0),
                        right: 0.0,
                        bottom: 0.0,
                    })
                    .width(Length::Fill)
                    .height(Length::Fill);

                stack![base_root, positioned]
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .into()
            } else {
                base_root
            }
        } else {
            base_root
        };

        if let Some(ref peek) = self.peek_id {
            active_layer = modal_backdrop(active_layer, self.view_peek_id_modal(peek), 24);
        }

        if let Some((_, ref msg)) = self.copy_toast {
            let toast_pill = container(
                text(msg.as_str())
                    .size(12)
                    .color(if dark {
                        Color::from_rgb8(232, 238, 246)
                    } else {
                        Color::WHITE
                    }),
            )
            .padding([6, 14])
            .style(move |_theme| container::Style {
                background: Some(Background::Color(Color::from_rgba(0.08, 0.11, 0.16, 0.92))),
                border: iced::Border {
                    color: p.accent,
                    width: 1.0,
                    radius: 14.0.into(),
                },
                ..Default::default()
            });

            let toast_overlay = container(toast_pill)
                .padding(Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 20.0,
                    left: 0.0,
                })
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(Alignment::Center)
                .align_y(Alignment::End);

            active_layer = stack![active_layer, toast_overlay]
                .width(Length::Fill)
                .height(Length::Fill)
                .into();
        }

        active_layer
    }

    fn ui_render_ctx<'a>(
        &'a self,
        expand_documents_inline: bool,
        doc_scope: DocScope,
    ) -> UiRenderCtx<'a> {
        UiRenderCtx {
            node: &self.node,
            mode_overrides: &self.collection_modes,
            active_audio: self.audio_player.active_view(),
            audio_speed: self.audio_player.playback_speed(),
            doc_scope,
            expand_documents_inline,
            in_stack_inspector: matches!(doc_scope, DocScope::Inspector),
            dark: self.dark_mode,
        }
    }

    fn view_recording_banner<'a>(&self, rec: &VoiceRecorder) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let secs = rec.elapsed_ms() / 1000;
        let bars = rec.live_bars();

        let mut meter_row = row![
            text("🔴").size(13).font(EMOJI_FONT),
            text(format!("Recording {:02}:{:02}", secs / 60, secs % 60))
                .size(12)
                .font(Font::MONOSPACE)
                .color(p.danger),
        ]
        .spacing(6)
        .align_y(Alignment::Center);

        let mut bars_row = row![].spacing(2).align_y(Alignment::Center);
        for level in bars {
            let h = (((level as f32) / 100.0) * 18.0).clamp(3.0, 18.0);
            let accent = p.accent;
            bars_row = bars_row.push(
                container(Space::new(3.0, h))
                    .style(move |_theme| container::Style {
                        background: Some(Background::Color(accent)),
                        border: iced::Border {
                            radius: 1.5.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            );
        }

        meter_row = meter_row.push(bars_row);
        meter_row = meter_row.push(horizontal_space());
        meter_row = meter_row.push(
            button(text("Cancel").size(11))
                .padding([3, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CancelVoiceRecording),
        );
        meter_row = meter_row.push(
            button(text("⏹ Stop -> Stack").size(11))
                .padding([4, 10])
                .style(primary_button(dark, 6.0))
                .on_press(Message::StopVoiceRecording),
        );

        container(meter_row)
            .padding([5, 10])
            .width(Length::Fill)
            .style(chip_box(dark, 8.0))
            .into()
    }

    fn view_doc_composer_modal<'a>(&'a self, comp: &'a DocComposerState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let header = row![
            text("📝").size(16).font(EMOJI_FONT),
            text("Markdown Document Composer").size(15).color(p.text_primary),
            horizontal_space(),
            button(
                text(if comp.split_preview {
                    "Split Preview ✓"
                } else {
                    "Split Preview"
                })
                .size(12),
            )
            .padding([4, 10])
            .style(subtle_button(dark, comp.split_preview, 6.0))
            .on_press(Message::DocComposerTogglePreview),
            button(text("Cancel").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseDocComposer),
            button(text("Save -> Stack (ToS)").size(12))
                .padding([5, 12])
                .style(primary_button(dark, 7.0))
                .on_press(Message::SaveDocumentToStack),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut col = column![header, horizontal_rule(1)].spacing(8);

        if let Some(ref err) = comp.error {
            col = col.push(
                container(text(err.as_str()).size(12).color(p.danger))
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
            );
        }

        col = col.push(
            row![
                text_input("Document title…", &comp.title)
                    .size(14)
                    .on_input(Message::DocComposerTitleChanged)
                    .width(Length::FillPortion(2)),
                text_input("Optional summary / excerpt…", &comp.summary)
                    .size(13)
                    .on_input(Message::DocComposerSummaryChanged)
                    .width(Length::FillPortion(3)),
            ]
            .spacing(8),
        );

        let toolbar_snippets = [
            ("# H1", "# "),
            ("## H2", "## "),
            ("**B**", "**bold**"),
            ("*I*", "*italic*"),
            ("`Code`", "`code`"),
            ("> Quote", "> "),
            ("- List", "- "),
            ("--- Rule", "\n---\n"),
        ];
        let mut toolbar = row![text("Format:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted)]
        .spacing(5)
        .align_y(Alignment::Center);
        for (lbl, snip) in toolbar_snippets {
            toolbar = toolbar.push(
                button(text(lbl).size(11).font(Font::MONOSPACE))
                    .padding([3, 7])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::DocComposerInsertSnippet(snip.to_string())),
            );
        }
        col = col.push(toolbar);

        let mut stack_inserts = row![text("Insert from Stack:")
            .size(11)
            .font(Font::MONOSPACE)
            .color(p.text_muted)]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut any_insert = false;
        for pill in &self.stack {
            if let Some(snippet) = self.node.stack_slot_markdown_snippet(pill.index) {
                any_insert = true;
                stack_inserts = stack_inserts.push(
                    button(
                        text(format!("+ #{} {}: {}", pill.index, pill.type_name, pill.summary))
                            .size(11),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 5.0))
                    .on_press(Message::DocComposerInsertSnippet(format!("\n{snippet}\n"))),
                );
            }
        }
        if any_insert {
            col = col.push(
                scrollable(stack_inserts)
                    .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                    .width(Length::Fill),
            );
        }

        let editor_pane: Element<'a, Message> = container(
            text_editor(&comp.body)
                .placeholder(
                    "Write Markdown here… Use ![Caption](subverse:<id>) for embeds and [Title](subverse:<id>) for citations.",
                )
                .font(Font::MONOSPACE)
                .size(14)
                .height(Length::Fill)
                .on_action(Message::DocComposerEditorAction),
        )
        .padding(8)
        .width(Length::FillPortion(1))
        .height(Length::Fill)
        .style(chip_box(dark, 8.0))
        .into();

        let body_area: Element<'a, Message> = if comp.split_preview {
            let preview_el: Element<'a, Message> = if let Some(ref ptree) = comp.preview_tree {
                let ctx = self.ui_render_ctx(true, DocScope::ComposerPreview);
                render_ui_tree(ptree, &ctx).map(Message::UiTreeAction)
            } else {
                text("Start typing Markdown to see live preview…")
                    .size(12)
                    .color(p.text_muted)
                    .into()
            };
            let preview_pane = container(
                scrollable(container(preview_el).padding(8).width(Length::Fill))
                    .id(DocScope::ComposerPreview.scrollable_id())
                    .height(Length::Fill),
            )
            .padding(6)
            .width(Length::FillPortion(1))
            .height(Length::Fill)
            .style(chip_box(dark, 8.0));

            row![editor_pane, preview_pane]
                .spacing(10)
                .width(Length::Fill)
                .height(Length::Fill)
                .into()
        } else {
            editor_pane
        };

        col = col.push(body_area);

        container(col.width(Length::Fill).height(Length::Fill))
            .padding(14)
            .width(Length::Fill)
            .height(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    fn view_doc_reader_modal<'a>(&'a self, dr: &'a DocReaderState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let mut header = row![
            text("📖").size(16).font(EMOJI_FONT),
            text(dr.relations.target_title.as_str())
                .size(15)
                .color(p.text_primary),
            horizontal_space(),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        if !dr.history.is_empty() {
            header = header.push(
                button(text("← Back").size(12))
                    .padding([4, 10])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::DocReaderBack),
            );
        }

        let respond_handle = dr
            .item_handle
            .clone()
            .or_else(|| {
                dr.tree
                    .nodes
                    .get(dr.tree.root as usize)
                    .and_then(|n| n.item_handle.clone())
            })
            .unwrap_or_else(|| dr.doc_id.clone());
        header = header.push(
            button(text("↩ Respond").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::UiTreeAction(UiAction::StartRespond {
                    item_handle: respond_handle,
                    summary: dr.relations.target_title.clone(),
                })),
        );
        header = header.push(
            button(text("✕ Close (Esc)").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseDocReader),
        );

        let expanded_ctx = self.ui_render_ctx(true, DocScope::Reader);
        let compact_ctx = self.ui_render_ctx(false, DocScope::Reader);
        let mut body = column![render_ui_tree(&dr.tree, &expanded_ctx).map(Message::UiTreeAction)]
            .spacing(12)
            .width(Length::Fill);

        body = body.push(horizontal_rule(1));
        body = body.push(
            text(format!("💬 Responses ({})", dr.relations.responses.len()))
                .size(14)
                .color(p.text_primary),
        );
        if dr.relations.responses.is_empty() {
            body = body.push(
                text("No responses yet — click ↩ Respond to reply with text, voice note, or document.")
                    .size(12)
                    .color(p.text_muted),
            );
        } else {
            for r in &dr.relations.responses {
                body = body.push(render_ui_tree(&r.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        if !dr.relations.cited_by.is_empty() {
            body = body.push(horizontal_rule(1));
            body = body.push(
                text(format!("🔗 Cited by ({})", dr.relations.cited_by.len()))
                    .size(14)
                    .color(p.text_primary),
            );
            for c in &dr.relations.cited_by {
                body = body.push(render_ui_tree(&c.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        container(
            column![
                header,
                horizontal_rule(1),
                scrollable(container(body).padding([4, 12]).width(Length::Fill))
                    .id(DocScope::Reader.scrollable_id())
                    .height(Length::Fill),
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_box(dark, true, 12.0))
        .into()
    }

    fn view_relations_modal<'a>(&'a self, rm: &'a RelationsModalState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);
        let compact_ctx = self.ui_render_ctx(false, DocScope::WeaveFeed);

        let header = row![
            text("💬").size(16).font(EMOJI_FONT),
            text(format!(
                "Thread & Citations — {}",
                rm.view.target_title
            ))
            .size(15)
            .color(p.text_primary),
            horizontal_space(),
            button(text("✕ Close (Esc)").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CloseRelationsModal),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let mut body = column![].spacing(10).width(Length::Fill);
        if let Some(ref target_tree) = rm.target_tree {
            body = body.push(render_ui_tree(target_tree, &compact_ctx).map(Message::UiTreeAction));
            body = body.push(horizontal_rule(1));
        }

        body = body.push(
            text(format!("💬 Responses ({})", rm.view.responses.len()))
                .size(13)
                .color(p.text_primary),
        );
        if rm.view.responses.is_empty() {
            body = body.push(text("No responses recorded yet.").size(12).color(p.text_muted));
        } else {
            for r in &rm.view.responses {
                body = body.push(render_ui_tree(&r.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        if !rm.view.cited_by.is_empty() {
            body = body.push(horizontal_rule(1));
            body = body.push(
                text(format!("🔗 Cited by ({})", rm.view.cited_by.len()))
                    .size(13)
                    .color(p.text_primary),
            );
            for c in &rm.view.cited_by {
                body = body.push(render_ui_tree(&c.content, &compact_ctx).map(Message::UiTreeAction));
            }
        }

        container(
            column![
                header,
                horizontal_rule(1),
                scrollable(container(body).padding([4, 8]).width(Length::Fill))
                    .height(Length::Fill),
            ]
            .spacing(10)
            .width(Length::Fill)
            .height(Length::Fill),
        )
        .padding(14)
        .max_width(820.0)
        .max_height(640.0)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(card_box(dark, true, 12.0))
        .into()
    }

    fn view_response_modal<'a>(&self, draft: &'a ResponseDraftState) -> Element<'a, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let header = row![
            text(format!("↩ Respond to: {}", draft.target_summary))
                .size(15)
                .color(p.text_primary),
            horizontal_space(),
            button(text("✕ Cancel").size(12))
                .padding([4, 10])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::CancelResponseDraft),
        ]
        .spacing(8)
        .align_y(Alignment::Center);

        let dest_chips: Vec<Element<'a, Message>> = draft
            .targets
            .iter()
            .enumerate()
            .map(|(idx, opt)| {
                let selected = idx == draft.selected_idx;
                button(text(opt.label.as_str()).size(12))
                    .padding([4, 10])
                    .style(subtle_button(dark, selected, 6.0))
                    .on_press(Message::SelectResponseTarget(idx))
                    .into()
            })
            .collect();
        let dest_row = Row::with_children(dest_chips)
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap();

        let mut col = column![
            header,
            horizontal_rule(1),
            text("Publish destination:").size(12).color(p.text_muted),
            dest_row,
            row![
                text_input("Write a text response…", &draft.text)
                    .size(13)
                    .on_input(Message::ResponseDraftChanged)
                    .on_submit(Message::SubmitTextResponse)
                    .width(Length::Fill),
                button(text("Send Text Response").size(12))
                    .padding([6, 12])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::SubmitTextResponse),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10);

        if let Some(tos) = self.stack.first().filter(|sp| sp.can_send_to_weave) {
            col = col.push(
                button(
                    text(format!(
                        "Attach & Send Stack #0 ({}: {}) as Response",
                        tos.type_name, tos.summary
                    ))
                    .size(12),
                )
                .padding([6, 12])
                .style(subtle_button(dark, true, 7.0))
                .on_press(Message::SubmitStackTosResponse),
            );
        }

        if let Some(ref err) = draft.error {
            col = col.push(text(err.as_str()).size(12).color(p.danger));
        }

        container(col)
            .padding(16)
            .max_width(700.0)
            .width(Length::Fill)
            .style(card_box(dark, true, 12.0))
            .into()
    }

    fn view_top_bar(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let net_dot_color = if !self.net_state.online {
            p.danger
        } else if self.net_state.metered {
            p.warn
        } else {
            p.ok
        };
        let net_kind = self.net_state.kind.as_deref().unwrap_or("offline");
        let peer_count = self.mesh.connected_peers.len();

        let mesh_btn = button(
            row![
                text("●").size(12).color(net_dot_color),
                text(format!("Mesh · {net_kind}")).size(12),
                container(
                    text(format!("{peer_count} peers"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.accent)
                )
                .padding([1, 6])
                .style(chip_box(dark, 6.0)),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([5, 10])
        .style(subtle_button(
            dark,
            self.open_drawer == Some(TopDrawer::Mesh),
            8.0,
        ))
        .on_press(Message::ToggleDrawer(TopDrawer::Mesh));

        let schemas_btn = button(
            text(format!("📚 {} Schemas", self.schemas.len()))
                .size(12)
                .font(Font::MONOSPACE),
        )
        .padding([5, 10])
        .style(subtle_button(dark, false, 8.0))
        .on_press(Message::RunWord("schemas".to_string()));

        let linked_badges: &[PersonaBadgeInfo] = self
            .active_weave_persona_status
            .as_ref()
            .map(|st| st.linked_personas.as_slice())
            .unwrap_or(&[]);

        let active_avatar: Element<'_, Message> = if self.active_persona.is_anonymous {
            text("🕶️").size(16).font(EMOJI_FONT).into()
        } else if self.identity.address == self.active_persona.root_address {
            self.identity
                .avatar_bytes
                .as_ref()
                .and_then(|b| ui_tree::cached_image_for_bytes(b))
                .map(|(handle, _)| {
                    iced_image(handle)
                        .width(Length::Fixed(22.0))
                        .height(Length::Fixed(22.0))
                        .content_fit(ContentFit::Cover)
                        .into()
                })
                .unwrap_or_else(|| {
                    visual_hash::visual_hash_avatar(&self.active_persona.root_address, 22.0)
                })
        } else {
            visual_hash::visual_hash_avatar(&self.active_persona.root_address, 22.0)
        };

        let display_lbl = if self.active_persona.display_name.trim().is_empty() {
            "Profile"
        } else {
            self.active_persona.display_name.as_str()
        };

        let mut id_pill_row = row![active_avatar, text(display_lbl).size(12)]
            .spacing(6)
            .align_y(Alignment::Center);
        if !linked_badges.is_empty() {
            id_pill_row = id_pill_row.push(text("🔗").size(11).font(EMOJI_FONT).color(p.accent));
            for lp in linked_badges.iter().take(3) {
                let lp_av: Element<'_, Message> = if lp.is_anonymous {
                    text("🕶️").size(12).font(EMOJI_FONT).into()
                } else {
                    visual_hash::visual_hash_avatar(&lp.root_address, 16.0)
                };
                id_pill_row = id_pill_row.push(
                    row![lp_av, text(lp.display_name.as_str()).size(11).color(p.text_muted)]
                        .spacing(3)
                        .align_y(Alignment::Center),
                );
            }
        }
        let identity_content: Element<'_, Message> = id_pill_row.into();

        let identity_btn = button(identity_content)
            .padding([4, 10])
            .style(subtle_button(
                dark,
                self.open_drawer == Some(TopDrawer::Identity),
                14.0,
            ))
            .on_press(Message::ToggleDrawer(TopDrawer::Identity));

        let theme_btn = with_tooltip(
            button(text(if dark { "☀" } else { "☾" }).size(14))
                .padding([5, 9])
                .style(subtle_button(dark, false, 8.0))
                .on_press(Message::ToggleTheme),
            if dark {
                "Switch to light theme"
            } else {
                "Switch to dark theme"
            },
            dark,
        );

        let context_subtitle = match &self.active_weave_id {
            Some(wid) => self
                .weaves
                .iter()
                .find(|w| &w.weave_id == wid)
                .map(|w| format!("{}  ·  {}", w.title, w.provenance))
                .unwrap_or_else(|| wid.clone()),
            None => format!("Local REPL & Stack IDE  ·  {}", self.db_path.display()),
        };

        container(
            row![
                column![
                    text("Subverse Workbench").size(16).color(p.text_primary),
                    text(context_subtitle)
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                ]
                .spacing(1),
                horizontal_space(),
                schemas_btn,
                mesh_btn,
                identity_btn,
                theme_btn,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([10, 14])
        .width(Length::Fill)
        .style(panel_box(dark))
        .into()
    }

    fn view_drawer(&self, drawer: TopDrawer) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let content: Element<'_, Message> = match drawer {
            TopDrawer::Mesh => {
                let addrs = if self.mesh.listen_addrs.is_empty() {
                    "Listening on ephemeral TCP/QUIC…".to_string()
                } else {
                    self.mesh.listen_addrs.join("  |  ")
                };
                let peers_txt = if self.mesh.connected_peers.is_empty() {
                    "None connected yet (mDNS active on LAN)".to_string()
                } else {
                    self.mesh.connected_peers.join(", ")
                };

                let mut col = column![
                    row![
                        text("P2P Mesh & Relay Hub").size(14).color(p.text_primary),
                        horizontal_space(),
                        button(text("↻ Refresh").size(11))
                            .padding([3, 8])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::RefreshMesh),
                    ]
                    .align_y(Alignment::Center),
                    row![
                        text("Local Mesh Peer").size(12).color(p.text_muted),
                        if self.mesh.peer_id.is_empty() {
                            text("initializing…").size(11).color(p.text_muted).into()
                        } else {
                            visual_hash::copy_id_chip(
                                &self.mesh.peer_id,
                                "Local PeerId",
                                "📋 Copy PeerId",
                                dark,
                                Message::IdBadge,
                            )
                        },
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                    text(format!(
                        "Role: {}  ·  NAT: {}  ·  Known Peers: {}",
                        self.mesh.relay_role, self.mesh.nat_status, self.mesh.known_peer_count
                    ))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    text(format!("Listen: {addrs}"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    text(format!("Connected Peers: {peers_txt}"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    row![
                        text_input(
                            "Relay multiaddr (e.g. /dns6/home.jweiss.com/tcp/41017)",
                            &self.relay_input
                        )
                        .size(12)
                        .font(Font::MONOSPACE)
                        .on_input(Message::RelayInputChanged)
                        .on_submit(Message::ConnectRelay)
                        .width(Length::FillPortion(2)),
                        button(text("Connect Relay").size(12))
                            .padding([6, 12])
                            .style(primary_button(dark, 6.0))
                            .on_press(Message::ConnectRelay),
                        text_input("Direct peer multiaddr", &self.peer_input)
                            .size(12)
                            .font(Font::MONOSPACE)
                            .on_input(Message::PeerInputChanged)
                            .on_submit(Message::ConnectPeer)
                            .width(Length::FillPortion(2)),
                        button(text("Dial Peer").size(12))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::ConnectPeer),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                ]
                .spacing(6);

                if let Some(ref note) = self.status_note {
                    col = col.push(text(note.as_str()).size(11).color(p.ok));
                }
                col.into()
            }

            TopDrawer::Identity => {
                let mut row_actions = row![
                    button(text("🤝 Introduce (QR / URI)").size(12))
                        .padding([5, 12])
                        .style(primary_button(dark, 6.0))
                        .on_press(Message::OpenIntroduceModal),
                    button(text("🔗 Introduce Contacts").size(12))
                        .padding([5, 12])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::OpenBrokerIntroModal(None)),
                    button(text("🔗 Link New Device").size(12))
                        .padding([5, 12])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::Onboarding(OnboardingAction::OpenLinkDeviceModal)),
                    button(text("Inspect `identity` on Stack").size(12))
                        .padding([5, 10])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::RunWord("identity".to_string())),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                if let Some(first_pending) = self.pending_intros.first() {
                    row_actions = row_actions.push(
                        button(
                            text(format!("🔗 {} pending intro(s)", self.pending_intros.len()))
                                .size(11)
                                .color(p.accent),
                        )
                        .padding([5, 10])
                        .style(subtle_button(dark, true, 6.0))
                        .on_press(Message::SelectWeave(first_pending.introducer_weave_id.clone())),
                    );
                }

                let mut acting_chips: Vec<Element<'_, Message>> = Vec::new();
                for per in self
                    .personas
                    .iter()
                    .filter(|per| !per.is_anonymous || per.is_active)
                {
                    let chip_lbl = if per.is_anonymous {
                        format!("🕶️ {}", per.display_name)
                    } else {
                        format!("{} {}", per.avatar_glyph, per.display_name)
                    };
                    let chip_base = button(text(chip_lbl).size(11)).padding([4, 9]);
                    let chip_btn = if per.is_active {
                        chip_base.style(primary_button(dark, 6.0))
                    } else {
                        chip_base.style(subtle_button(dark, false, 6.0))
                    }
                    .on_press(Message::SwitchActivePersona(per.root_address.clone()));
                    acting_chips.push(chip_btn.into());
                }
                acting_chips.push(
                    button(text("+ New Persona").size(11))
                        .padding([4, 9])
                        .style(subtle_button(dark, self.new_persona_form_open, 6.0))
                        .on_press(Message::ToggleNewPersonaForm)
                        .into(),
                );
                acting_chips.push(
                    button(text("🕶️ New Anonymous").size(11))
                        .padding([4, 9])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::CreateAnonymousPersona)
                        .into(),
                );
                let acting_bar = row![
                    text("Acting As:").size(12).color(p.text_muted),
                    Row::with_children(acting_chips)
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .wrap(),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let new_persona_row_opt: Option<Element<'_, Message>> = if self.new_persona_form_open {
                    Some(
                        row![
                            text_input("🙂", &self.new_persona_glyph)
                                .size(12)
                                .width(Length::Fixed(48.0))
                                .on_input(Message::NewPersonaGlyphChanged),
                            text_input("New named persona label…", &self.new_persona_name)
                                .size(12)
                                .width(Length::Fixed(240.0))
                                .on_input(Message::NewPersonaNameChanged)
                                .on_submit(Message::CreateNamedPersonaSubmit),
                            button(text("Create").size(11))
                                .padding([5, 11])
                                .style(primary_button(dark, 6.0))
                                .on_press(Message::CreateNamedPersonaSubmit),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center)
                        .into(),
                    )
                } else {
                    None
                };

                let unmask_row_opt: Option<Element<'_, Message>> = self
                    .active_weave_persona_status
                    .as_ref()
                    .filter(|st| st.writable_by_active)
                    .and_then(|st| {
                        let owner = st.owner.as_ref()?;
                        let candidates: Vec<&PersonaInfo> = self
                            .personas
                            .iter()
                            .filter(|per| {
                                !per.is_anonymous
                                    && per.root_address != owner.root_address
                                    && !st
                                        .linked_personas
                                        .iter()
                                        .any(|lp| lp.root_address == per.root_address)
                            })
                            .collect();
                        if candidates.is_empty() {
                            return None;
                        }
                        let link_chips: Vec<Element<'_, Message>> = candidates
                            .into_iter()
                            .map(|per| {
                                button(
                                    text(format!("🔗 {} {}", per.avatar_glyph, per.display_name))
                                        .size(11),
                                )
                                .padding([4, 9])
                                .style(subtle_button(dark, false, 6.0))
                                .on_press(Message::UnmaskWeaveAs(per.root_address.clone()))
                                .into()
                            })
                            .collect();
                        Some(
                            row![
                                text("Unmask / Link Persona in this Weave:")
                                    .size(11)
                                    .color(p.text_muted),
                                Row::with_children(link_chips)
                                    .spacing(6)
                                    .align_y(Alignment::Center)
                                    .wrap(),
                            ]
                            .spacing(8)
                            .align_y(Alignment::Center)
                            .into(),
                        )
                    });

                let mut profile_head = row![].spacing(10).align_y(Alignment::Center);
                let photo_handle = self
                    .identity
                    .avatar_bytes
                    .as_ref()
                    .and_then(|b| ui_tree::cached_image_for_bytes(b))
                    .map(|(h, _)| h);
                let has_photo = photo_handle.is_some();
                if let Some(av_handle) = photo_handle {
                    profile_head = profile_head.push(
                        iced_image(av_handle)
                            .width(Length::Fixed(36.0))
                            .height(Length::Fixed(36.0))
                            .content_fit(ContentFit::Cover),
                    );
                }
                profile_head = profile_head.push(visual_hash::visual_hash_badge(
                    &self.identity.address,
                    "Subverse Root ID",
                    if has_photo { 28.0 } else { 38.0 },
                    dark,
                    Message::IdBadge,
                ));
                profile_head = profile_head.push(
                    column![
                        text(format!(
                            "{}  ({})",
                            self.identity.display_name, self.identity.handle
                        ))
                        .size(14)
                        .color(p.text_primary),
                        text("Click badge to copy Root ID · Hold or right-click to inspect")
                            .size(11)
                            .color(p.text_muted),
                    ]
                    .spacing(1),
                );
                profile_head = profile_head.push(horizontal_space());
                if self.delegation_info.can_upgrade_to_direct {
                    let upgrade_label = if !self.delegation_info.supports_chain_delegation {
                        "🔑 Legacy 1-Hop Key · Upgrade for Multi-Device".to_string()
                    } else {
                        format!(
                            "🔗 {}-hop Chained · Upgrade",
                            self.delegation_info.hop_depth
                        )
                    };
                    profile_head = profile_head.push(
                        button(text(upgrade_label).size(11))
                            .padding([3, 8])
                            .style(subtle_button(dark, true, 6.0))
                            .on_press(Message::Onboarding(OnboardingAction::OpenUpgradeModal)),
                    );
                } else {
                    profile_head = profile_head.push(
                        text(format!(
                            "🛡️ {}-hop Direct · {} Device(s)",
                            self.delegation_info.hop_depth.max(1),
                            self.delegation_info.known_device_count.max(1)
                        ))
                        .size(11)
                        .color(p.ok),
                    );
                }

                let mut drawer_col = column![
                    profile_head,
                    text(self.identity.bio.as_str())
                        .size(12)
                        .color(p.text_muted),
                    acting_bar,
                ]
                .spacing(6);
                if let Some(form_row) = new_persona_row_opt {
                    drawer_col = drawer_col.push(form_row);
                }
                if let Some(unmask_row) = unmask_row_opt {
                    drawer_col = drawer_col.push(unmask_row);
                }
                drawer_col.push(row_actions).into()
            }
        };

        container(content)
            .padding([10, 16])
            .width(Length::Fill)
            .style(card_box(dark, true, 0.0))
            .into()
    }

    fn view_sidebar(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let wb_active = self.active_weave_id.is_none();
        let workbench_btn = button(
            row![
                text(">_").font(Font::MONOSPACE).size(13).color(p.accent),
                text("Local Workbench").size(13),
                horizontal_space(),
                text(format!("{} on stack", self.stack.len()))
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 10])
        .width(Length::Fill)
        .style(subtle_button(dark, wb_active, 8.0))
        .on_press(Message::FocusWorkbench);

        let visible_weaves: Vec<&WeaveSummary> =
            self.weaves.iter().filter(|w| !w.is_hidden).collect();
        let hidden_weaves: Vec<&WeaveSummary> =
            self.weaves.iter().filter(|w| w.is_hidden).collect();

        let tabs = row![
            button(
                text(format!("Weaves ({})", visible_weaves.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::Weaves,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::Weaves)),
            button(
                text(format!("Schemas ({})", self.schemas.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::Schemas,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::Schemas)),
            button(
                text(format!("History ({})", self.history.len()))
                    .size(12)
                    .width(Length::Fill)
            )
            .padding([5, 8])
            .width(Length::FillPortion(1))
            .style(subtle_button(
                dark,
                self.sidebar_tab == SidebarTab::History,
                6.0
            ))
            .on_press(Message::SelectSidebarTab(SidebarTab::History)),
        ]
        .spacing(4);

        let body: Element<'_, Message> = match self.sidebar_tab {
            SidebarTab::Weaves => {
                let mut list = column![].spacing(6);
                let starter_lbl = if self.show_starter_weaves {
                    "− Starter Weaves"
                } else {
                    "+ Starter Weaves"
                };
                list = list.push(
                    button(
                        row![
                            text(starter_lbl).size(12).color(p.text_primary),
                            horizontal_space(),
                            text(format!("{}", self.starter_weaves.len()))
                                .size(11)
                                .font(Font::MONOSPACE)
                                .color(p.text_muted),
                        ]
                        .align_y(Alignment::Center),
                    )
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(subtle_button(dark, self.show_starter_weaves, 7.0))
                    .on_press(Message::ToggleStarterWeaves),
                );

                if self.show_starter_weaves {
                    let mut catalog_col = column![].spacing(6);
                    for s in &self.starter_weaves {
                        let action_btn = if s.installed {
                            button(text("Open").size(11))
                                .padding([3, 8])
                                .style(subtle_button(dark, true, 5.0))
                                .on_press(Message::SelectWeave(s.weave_id.clone()))
                        } else {
                            button(text("+ Add").size(11))
                                .padding([3, 8])
                                .style(primary_button(dark, 5.0))
                                .on_press(Message::EnableBatteryWeave(s.battery_id.clone()))
                        };
                        catalog_col = catalog_col.push(
                            container(
                                column![
                                    row![
                                        text(s.icon.as_str()).size(14).font(EMOJI_FONT),
                                        text(s.title.as_str()).size(12).color(p.text_primary),
                                        horizontal_space(),
                                        action_btn,
                                    ]
                                    .spacing(6)
                                    .align_y(Alignment::Center),
                                    text(s.description.as_str()).size(11).color(p.text_muted),
                                ]
                                .spacing(4),
                            )
                            .padding(8)
                            .width(Length::Fill)
                            .style(card_box(dark, s.installed, 8.0)),
                        );
                    }
                    list = list.push(catalog_col);
                }

                if visible_weaves.is_empty() && hidden_weaves.is_empty() {
                    list = list.push(
                        container(
                            column![
                                text("No weaves yet").size(14).color(p.text_primary),
                                text(
                                    "Weaves start empty with zero mockups. Connect a Subverse peer over LAN (mDNS) or a Relay Hub, add a Starter Weave above, or run `new-weave` in the Workbench."
                                )
                                .size(12)
                                .color(p.text_muted),
                                button(text("⇄ Configure Relay / Dial Peer").size(12))
                                    .padding([6, 10])
                                    .style(subtle_button(dark, false, 6.0))
                                    .on_press(Message::ToggleDrawer(TopDrawer::Mesh)),
                            ]
                            .spacing(10),
                        )
                        .padding(12)
                        .width(Length::Fill)
                        .style(card_box(dark, false, 10.0)),
                    );
                } else {
                    for w in visible_weaves {
                        let selected = self.active_weave_id.as_ref() == Some(&w.weave_id);
                        let avatar_el: Element<'_, Message> =
                            if let Some(ref peer_root) = w.peer_root_address {
                                visual_hash::visual_hash_avatar(peer_root, 20.0)
                            } else {
                                text(w.avatar_glyph.as_str()).size(16).font(EMOJI_FONT).into()
                            };
                        let mut title_row = row![
                            avatar_el,
                            text(w.title.as_str()).size(13),
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center);
                        if self.personas.len() > 1 {
                            if let Some(owner) = self
                                .weave_persona_statuses
                                .get(&w.weave_id)
                                .and_then(|s| s.owner.as_ref())
                            {
                                let badge_lbl = if owner.is_anonymous {
                                    format!("🕶️ {}", owner.display_name)
                                } else {
                                    format!("{} {}", owner.avatar_glyph, owner.display_name)
                                };
                                title_row = title_row.push(
                                    container(text(badge_lbl).size(10).color(p.text_muted))
                                        .padding([1, 5])
                                        .style(chip_box(dark, 6.0)),
                                );
                            }
                        }
                        if !w.is_running {
                            title_row = title_row.push(text("⏸").size(12).font(EMOJI_FONT));
                        }
                        if w.is_muted {
                            title_row = title_row.push(text("🔕").size(12).font(EMOJI_FONT));
                        } else if !w.notify_inherited {
                            title_row = title_row.push(text("⚡").size(12).font(EMOJI_FONT));
                        }
                        let pending_count = self
                            .pending_intros
                            .iter()
                            .filter(|pi| pi.introducer_weave_id == w.weave_id)
                            .count();
                        if pending_count > 0 {
                            title_row = title_row.push(
                                container(text(format!("🔗 {pending_count}")).size(10).color(p.accent))
                                    .padding([1, 5])
                                    .style(chip_box(dark, 6.0)),
                            );
                        }
                        let is_drop_hovered = self.stack_drag.as_ref().is_some_and(|d| d.active)
                            && self.weave_drop_target.as_deref() == Some(w.weave_id.as_str());
                        let weave_btn = button(
                            column![
                                title_row,
                                text(w.preview.as_str()).size(11).color(p.text_muted),
                            ]
                            .spacing(2),
                        )
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(subtle_button(dark, selected || is_drop_hovered, 8.0))
                        .on_press(Message::SelectWeave(w.weave_id.clone()));

                        let item_el: Element<'_, Message> = if w.has_local_input {
                            mouse_area(weave_btn)
                                .on_enter(Message::WeaveDropTargetEnter(w.weave_id.clone()))
                                .on_exit(Message::WeaveDropTargetExit(w.weave_id.clone()))
                                .into()
                        } else {
                            weave_btn.into()
                        };
                        list = list.push(item_el);
                    }
                    if !hidden_weaves.is_empty() {
                        let hidden_lbl = format!(
                            "{} 👁 Hidden ({})",
                            if self.show_hidden_weaves { "▾" } else { "▸" },
                            hidden_weaves.len()
                        );
                        list = list.push(
                            button(text(hidden_lbl).size(12).color(p.text_muted))
                                .padding([6, 10])
                                .width(Length::Fill)
                                .style(subtle_button(dark, self.show_hidden_weaves, 7.0))
                                .on_press(Message::ToggleHiddenWeaves),
                        );
                        if self.show_hidden_weaves {
                            for hw in hidden_weaves {
                                let selected = self.active_weave_id.as_ref() == Some(&hw.weave_id);
                                let h_avatar_el: Element<'_, Message> =
                                    if let Some(ref peer_root) = hw.peer_root_address {
                                        visual_hash::visual_hash_avatar(peer_root, 18.0)
                                    } else {
                                        text(hw.avatar_glyph.as_str())
                                            .size(14)
                                            .font(EMOJI_FONT)
                                            .into()
                                    };
                                let mut htitle = row![
                                    h_avatar_el,
                                    text(hw.title.as_str()).size(12).color(p.text_primary),
                                ]
                                .spacing(6)
                                .align_y(Alignment::Center);
                                if !hw.is_running {
                                    htitle = htitle.push(text("⏸").size(11).font(EMOJI_FONT));
                                }
                                list = list.push(
                                    row![
                                        button(htitle)
                                            .padding([6, 8])
                                            .width(Length::Fill)
                                            .style(subtle_button(dark, selected, 6.0))
                                            .on_press(Message::SelectWeave(hw.weave_id.clone())),
                                        button(text("Show").size(11))
                                            .padding([5, 8])
                                            .style(subtle_button(dark, false, 6.0))
                                            .on_press(Message::SetWeaveHidden(
                                                hw.weave_id.clone(),
                                                false,
                                            )),
                                    ]
                                    .spacing(4)
                                    .align_y(Alignment::Center),
                                );
                            }
                        }
                    }
                }
                scrollable(list).height(Length::Fill).into()
            }

            SidebarTab::Schemas => {
                let q = self.schema_filter.trim().to_lowercase();
                let mut list = column![].spacing(5);
                for s in &self.schemas {
                    if !q.is_empty()
                        && !s.name.to_lowercase().contains(&q)
                        && !s.description.to_lowercase().contains(&q)
                    {
                        continue;
                    }
                    let cmd = format!("\"{}\" schema", s.name);
                    let desc_short: String = if s.description.chars().count() > 68 {
                        let d: String = s.description.chars().take(65).collect();
                        format!("{d}…")
                    } else {
                        s.description.clone()
                    };
                    list = list.push(
                        button(
                            column![
                                row![
                                    text(s.name.as_str())
                                        .size(13)
                                        .font(Font::MONOSPACE)
                                        .color(p.accent),
                                    horizontal_space(),
                                    text("inspect →").size(10).color(p.text_muted),
                                ]
                                .align_y(Alignment::Center),
                                text(desc_short).size(11).color(p.text_muted),
                            ]
                            .spacing(2),
                        )
                        .padding([7, 9])
                        .width(Length::Fill)
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::RunWord(cmd)),
                    );
                }

                column![
                    text_input("Filter core NodeType schemas…", &self.schema_filter)
                        .size(12)
                        .on_input(Message::SchemaFilterChanged),
                    scrollable(list).height(Length::Fill),
                ]
                .spacing(8)
                .height(Length::Fill)
                .into()
            }

            SidebarTab::History => {
                if self.history.is_empty() {
                    text("No commands evaluated yet.")
                        .size(12)
                        .color(p.text_muted)
                        .into()
                } else {
                    let mut list = column![].spacing(6);
                    for entry in self.history.iter().rev() {
                        list = list.push(
                            container(
                                column![
                                    text(entry.action_label.as_str())
                                        .size(11)
                                        .color(p.text_muted),
                                    text(entry.kcats_source.as_str())
                                        .size(12)
                                        .font(Font::MONOSPACE)
                                        .color(p.text_primary),
                                    row![
                                        button(text("↳ Editor").size(11))
                                            .padding([2, 7])
                                            .style(subtle_button(dark, false, 5.0))
                                            .on_press(Message::LoadEditorText(
                                                entry.kcats_source.clone()
                                            )),
                                        button(text("▶ Re-run").size(11))
                                            .padding([2, 7])
                                            .style(subtle_button(dark, false, 5.0))
                                            .on_press(Message::RunWord(entry.kcats_source.clone())),
                                    ]
                                    .spacing(6),
                                ]
                                .spacing(4),
                            )
                            .padding(8)
                            .width(Length::Fill)
                            .style(card_box(dark, false, 8.0)),
                        );
                    }
                    scrollable(list).height(Length::Fill).into()
                }
            }
        };

        container(
            column![workbench_btn, horizontal_rule(1), tabs, body]
                .spacing(8)
                .height(Length::Fill),
        )
        .padding(10)
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
    }

    fn view_inspector(&self) -> Element<'_, Message> {
        if let Some(ref wid) = self.active_weave_id {
            return self.view_weave_and_inspector(wid);
        }
        self.view_stack_inspector_canvas()
    }

    fn view_stack_inspector_canvas(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let Some(ref tree) = self.inspected_tree else {
            return container(
                column![
                    text("Stack Inspector").size(16).color(p.text_primary),
                    text(format!(
                        "Stack is empty. {} core graph_node schemas are loaded in local subverse.db.",
                        self.schemas.len()
                    ))
                    .size(13)
                    .color(p.text_muted),
                    row![
                        button(text("schemas").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("schemas".to_string())),
                        button(text("photos").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("photos".to_string())),
                        button(text("identity").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("identity".to_string())),
                        button(text("peers").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("peers".to_string())),
                        button(text("platform").size(12).font(Font::MONOSPACE))
                            .padding([6, 12])
                            .style(subtle_button(dark, false, 7.0))
                            .on_press(Message::RunWord("platform".to_string())),
                        button(
                            row![
                                text("📝").size(14).font(EMOJI_FONT),
                                text("New Doc").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::OpenDocComposer),
                        button(
                            row![
                                text(if self.voice_recorder.is_some() {
                                    "⏹"
                                } else {
                                    "🎙️"
                                })
                                .size(14)
                                .font(EMOJI_FONT),
                                text(if self.voice_recorder.is_some() {
                                    "Stop Voice"
                                } else {
                                    "Voice Note"
                                })
                                .size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, self.voice_recorder.is_some(), 7.0))
                        .on_press(if self.voice_recorder.is_some() {
                            Message::StopVoiceRecording
                        } else {
                            Message::StartVoiceRecording
                        }),
                        button(
                            row![
                                text("🖼️").size(14).font(EMOJI_FONT),
                                text("Import Image").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::PickImageFile {
                            send_to_weave: None
                        }),
                        button(
                            row![
                                text("📎").size(14).font(EMOJI_FONT),
                                text("Attach File").size(12),
                            ]
                            .spacing(5)
                            .align_y(Alignment::Center),
                        )
                        .padding([6, 12])
                        .style(subtle_button(dark, false, 7.0))
                        .on_press(Message::PickAnyFile {
                            send_to_weave: None
                        }),
                    ]
                    .spacing(8)
                    .wrap(),
                ]
                .spacing(12),
            )
            .padding(20)
            .width(Length::Fill)
            .height(Length::Fill)
            .into();
        };

        let slot_pill = self.stack.get(self.selected_slot as usize);
        let slot_title = match slot_pill {
            Some(sp) => {
                let role = if sp.index == 0 {
                    "ToS #0"
                } else if sp.index == 1 {
                    "NoS #1"
                } else {
                    ""
                };
                if role.is_empty() {
                    format!("Slot #{} · {} ({})", sp.index, sp.type_name, sp.summary)
                } else {
                    format!("{role} · {} ({})", sp.type_name, sp.summary)
                }
            }
            None => format!("Slot #{}", self.selected_slot),
        };

        let mut header_actions = row![].spacing(6).align_y(Alignment::Center);
        if self.stack.len() >= 2 {
            header_actions = header_actions.push(with_tooltip(
                button(
                    row![
                        text("🔀").size(14).font(EMOJI_FONT),
                        text("Swap #0/#1").size(11).font(Font::MONOSPACE),
                    ]
                    .spacing(5)
                    .align_y(Alignment::Center),
                )
                .padding([4, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::SwapTopTwo),
                "Swap ToS (#0) and #1",
                dark,
            ));
        }
        header_actions = header_actions.push(with_tooltip(
            button(
                row![
                    text("🗑️").size(14).font(EMOJI_FONT),
                    text("Drop Slot").size(11),
                ]
                .spacing(5)
                .align_y(Alignment::Center),
            )
            .padding([4, 9])
            .style(subtle_button(dark, false, 6.0))
            .on_press(Message::DropStackSlot(self.selected_slot)),
            "Drop selected stack slot",
            dark,
        ));

        let header = row![
            text(slot_title)
                .size(14)
                .font(Font::MONOSPACE)
                .color(p.accent),
            horizontal_space(),
            header_actions,
        ]
        .align_y(Alignment::Center);

        let ctx = self.ui_render_ctx(true, DocScope::Inspector);
        let rendered = render_ui_tree(tree, &ctx).map(Message::UiTreeAction);

        let is_container_slot = slot_pill.is_some_and(|sp| sp.is_container);
        let active_drag_pill = self
            .stack_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| self.stack.get(d.slot as usize));
        let show_drop_banner =
            is_container_slot && active_drag_pill.is_some_and(|dp| dp.index != self.selected_slot);
        let is_drop_hovered =
            show_drop_banner && self.stack_slot_drop_target == Some(self.selected_slot);

        let mut inspector_col = column![header, horizontal_rule(1)].spacing(8).height(Length::Fill);

        if show_drop_banner {
            if let (Some(drag_pill), Some(dst_pill)) = (active_drag_pill, slot_pill) {
                let drop_check = can_drag_put_into(drag_pill, dst_pill);
                let (banner_text, banner_color) = match drop_check {
                    Err(msg) => (msg.to_string(), p.warn),
                    Ok(()) if is_drop_hovered => (
                        format!(
                            "Release to put Stack #{} ({}: {}) into {} ({})",
                            drag_pill.index,
                            drag_pill.type_name,
                            drag_pill.summary,
                            dst_pill.type_name,
                            dst_pill.summary
                        ),
                        p.ok,
                    ),
                    Ok(()) => (
                        format!(
                            "Drop Stack #{} ({}: {}) here to put into {} ({})",
                            drag_pill.index,
                            drag_pill.type_name,
                            drag_pill.summary,
                            dst_pill.type_name,
                            dst_pill.summary
                        ),
                        p.accent,
                    ),
                };
                inspector_col = inspector_col.push(
                    container(text(banner_text).size(12).color(banner_color))
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(chip_box(dark, 6.0)),
                );
            }
        }

        inspector_col = inspector_col.push(
            scrollable(container(rendered).padding([4, 6]).width(Length::Fill))
                .id(DocScope::Inspector.scrollable_id())
                .height(Length::Fill),
        );

        let inspector_box = if show_drop_banner {
            container(inspector_col)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(drop_target_box(dark, is_drop_hovered))
        } else {
            container(inspector_col)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
        };

        if is_container_slot {
            mouse_area(inspector_box)
                .on_enter(Message::StackSlotDropTargetEnter(self.selected_slot))
                .on_exit(Message::StackSlotDropTargetExit(self.selected_slot))
                .into()
        } else {
            inspector_box.into()
        }
    }

    fn view_weave_and_inspector(&self, wid: &str) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        let summary_opt = self.weaves.iter().find(|w| w.weave_id == wid);
        let title_el: Element<'_, Message> = if let Some(w) = summary_opt {
            let header_avatar: Element<'_, Message> =
                if let Some(ref peer_root) = w.peer_root_address {
                    visual_hash::visual_hash_badge(
                        peer_root,
                        &format!("{} Root ID", w.title),
                        26.0,
                        dark,
                        Message::IdBadge,
                    )
                } else {
                    text(w.avatar_glyph.as_str()).size(17).font(EMOJI_FONT).into()
                };
            row![
                header_avatar,
                text(w.title.as_str()).size(15).color(p.text_primary),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .into()
        } else {
            text(wid.to_string()).size(15).color(p.text_primary).into()
        };
        let has_local_input = summary_opt.map(|w| w.has_local_input).unwrap_or(false);
        let writable_by_active = self
            .active_weave_persona_status
            .as_ref()
            .filter(|st| st.weave_id == wid)
            .map(|st| st.writable_by_active)
            .unwrap_or(true);
        let allow_local_write = has_local_input && writable_by_active;
        let io_badge = summary_opt
            .map(|w| format!("{} in · {} out", w.source_count, w.output_count))
            .unwrap_or_default();
        let has_program = self
            .node
            .inspect_weave_program(wid.to_string())
            .is_some();

        let mut header_actions = row![].spacing(6).align_y(Alignment::Center);
        if let Some(ref prov) = self.active_provenance {
            let prov_txt = if prov.is_self_introduced {
                "🤝 Self-introduced".to_string()
            } else if let Some(ref by) = prov.introduced_by_name {
                format!("🔗 via {by}")
            } else {
                "🤝 Trusted".to_string()
            };
            header_actions = header_actions.push(
                container(text(prov_txt).size(11).color(p.ok))
                    .padding([2, 7])
                    .style(chip_box(dark, 6.0)),
            );
            header_actions = header_actions.push(
                row![
                    text("Intros:").size(11).color(p.text_muted),
                    view_intro_policy_picker(
                        prov.intro_policy,
                        dark,
                        true,
                        Message::SetContactIntroPolicy,
                    ),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            );
            header_actions = header_actions.push(
                button(text("🔗 Introduce…").size(11))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::OpenBrokerIntroModal(Some(prov.address.clone()))),
            );
            header_actions = header_actions.push(
                button(text("🕶️ Fresh Anon Chat").size(11))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::StartFreshAnonChat(wid.to_string())),
            );
        }
        if !io_badge.is_empty() {
            header_actions = header_actions.push(
                container(
                    text(io_badge)
                        .size(10)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                )
                .padding([2, 6])
                .style(chip_box(dark, 6.0)),
            );
        }
        if has_program {
            header_actions = header_actions.push(
                button(text("↳ Inspect Program").size(11).font(Font::MONOSPACE))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::InspectWeaveProgram),
            );
        }
        if allow_local_write {
            header_actions = header_actions.push(
                button(text("+ Push weave-pipe").size(11).font(Font::MONOSPACE))
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PushWeavePipe),
            );
        }
        let docs_expanded = self.expanded_doc_weaves.contains(wid);
        header_actions = header_actions.push(with_tooltip(
            button(
                text(if docs_expanded {
                    "🗂️ Cards"
                } else {
                    "📖 Full Posts"
                })
                .size(11),
            )
            .padding([4, 9])
            .style(subtle_button(dark, docs_expanded, 6.0))
            .on_press(Message::ToggleWeaveDocExpand(wid.to_string())),
            "Toggle compact article cards vs. inline full Markdown blog posts",
            dark,
        ));
        if wid != "workspace" {
            if let Some(w) = summary_opt {
                let (badge_glyph, badge_txt) = if w.is_muted {
                    ("🔕", "[silent]".to_string())
                } else if !w.notify_inherited {
                    ("⚡", w.notify_predicate.clone())
                } else {
                    ("🔔", w.notify_predicate.clone())
                };
                header_actions = header_actions.push(with_tooltip(
                    button(
                        row![
                            text(badge_glyph).size(13).font(EMOJI_FONT),
                            text(badge_txt).size(11).font(Font::MONOSPACE),
                        ]
                        .spacing(4)
                        .align_y(Alignment::Center),
                    )
                    .padding([4, 9])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::EditWeaveNotifyPolicy),
                    "Load weave notification predicate into Workbench editor",
                    dark,
                ));
            }
        }
        if let Some(w) = summary_opt {
            if w.is_deletable {
                if !w.is_running {
                    let stopped_lbl = if w.is_paused {
                        "⏸ Paused"
                    } else {
                        "⏸ Stopped"
                    };
                    header_actions = header_actions.push(
                        container(text(stopped_lbl).size(11).color(p.warn))
                            .padding([3, 7])
                            .style(chip_box(dark, 6.0)),
                    );
                    header_actions = header_actions.push(
                        button(text("▶ Restart").size(11).color(p.ok))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::ResumeWeave(w.weave_id.clone())),
                    );
                }
                let hide_lbl = if w.is_hidden { "👁 Unhide" } else { "👁 Hide" };
                header_actions = header_actions.push(
                    button(text(hide_lbl).size(11))
                        .padding([4, 9])
                        .style(subtle_button(dark, w.is_hidden, 6.0))
                        .on_press(Message::SetWeaveHidden(w.weave_id.clone(), !w.is_hidden)),
                );
                if self.confirm_delete_weave.as_deref() == Some(w.weave_id.as_str()) {
                    header_actions = header_actions.push(
                        button(text("Confirm Delete").size(11).color(p.danger))
                            .padding([4, 9])
                            .style(subtle_button(dark, true, 6.0))
                            .on_press(Message::ConfirmDeleteWeave(w.weave_id.clone())),
                    );
                    header_actions = header_actions.push(
                        button(text("Cancel").size(11))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::CancelDeleteWeave),
                    );
                } else {
                    header_actions = header_actions.push(
                        button(text("🗑 Delete").size(11).color(p.danger))
                            .padding([4, 9])
                            .style(subtle_button(dark, false, 6.0))
                            .on_press(Message::RequestDeleteWeave(w.weave_id.clone())),
                    );
                }
            }
        }

        let weave_header = row![title_el, horizontal_space(), header_actions]
            .align_y(Alignment::Center);

        let docs_expanded = self.expanded_doc_weaves.contains(wid);
        let weave_ctx = self.ui_render_ctx(docs_expanded, DocScope::WeaveFeed);
        let items_body: Element<'_, Message> = if self.weave_items.is_empty() {
            container(
                text(if has_local_input {
                    "No items yet. Send input below or drag a value from the Stack Strip."
                } else {
                    "No derived items emitted by this weave yet."
                })
                .size(12)
                .color(p.text_muted),
            )
            .padding(12)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
        } else {
            let mut items_col = column![].spacing(10).width(Length::Fill);
            for item in &self.weave_items {
                items_col = items_col.push(
                    render_ui_tree(&item.content, &weave_ctx).map(Message::UiTreeAction),
                );
            }
            scrollable(
                container(items_col)
                    .padding(Padding {
                        top: 4.0,
                        right: 16.0,
                        bottom: 8.0,
                        left: 4.0,
                    })
                    .width(Length::Fill),
            )
            .id(DocScope::WeaveFeed.scrollable_id())
            .height(Length::Fill)
            .into()
        };

        let active_drag_pill = self
            .stack_drag
            .as_ref()
            .filter(|d| d.active)
            .and_then(|d| self.stack.get(d.slot as usize));
        let is_drop_hovered = active_drag_pill.is_some()
            && self.weave_drop_target.as_deref() == Some(wid);

        let mut weave_inner = column![weave_header, horizontal_rule(1)]
            .spacing(8)
            .height(Length::Fill);

        if let Some(drag_pill) = active_drag_pill {
            if allow_local_write {
                let banner_text = if !drag_pill.can_send_to_weave {
                    format!(
                        "Stack #{} ({}) cannot be sent directly to a weave",
                        drag_pill.index, drag_pill.type_name
                    )
                } else if is_drop_hovered {
                    format!(
                        "Release to send Stack #{} ({}: {}) to this weave",
                        drag_pill.index, drag_pill.type_name, drag_pill.summary
                    )
                } else {
                    format!(
                        "Drop Stack #{} ({}: {}) here to send to this weave",
                        drag_pill.index, drag_pill.type_name, drag_pill.summary
                    )
                };
                weave_inner = weave_inner.push(
                    container(
                        text(banner_text)
                            .size(12)
                            .color(if !drag_pill.can_send_to_weave {
                                p.warn
                            } else if is_drop_hovered {
                                p.ok
                            } else {
                                p.accent
                            }),
                    )
                    .padding([6, 10])
                    .width(Length::Fill)
                    .style(chip_box(dark, 6.0)),
                );
            }
        }

        weave_inner = weave_inner.push(items_body);

        if allow_local_write {
            let input_dock = row![
                with_tooltip(
                    button(text("📝").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::OpenDocComposer),
                    "Compose Markdown document -> Stack (ToS)",
                    dark,
                ),
                with_tooltip(
                    button(
                        text(if self.voice_recorder.is_some() {
                            "⏹"
                        } else {
                            "🎙️"
                        })
                        .size(15)
                        .font(EMOJI_FONT),
                    )
                    .padding([4, 8])
                    .style(subtle_button(dark, self.voice_recorder.is_some(), 6.0))
                    .on_press(if self.voice_recorder.is_some() {
                        Message::StopVoiceRecording
                    } else {
                        Message::StartVoiceRecording
                    }),
                    if self.voice_recorder.is_some() {
                        "Stop voice recording -> Stack (ToS)"
                    } else {
                        "Record voice note -> Stack (ToS)"
                    },
                    dark,
                ),
                with_tooltip(
                    button(text("🖼️").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::PickImageFile {
                            send_to_weave: Some(wid.to_string()),
                        }),
                    "Attach & send image file (or drop an image onto window)",
                    dark,
                ),
                with_tooltip(
                    button(text("📎").size(15).font(EMOJI_FONT))
                        .padding([4, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::PickAnyFile {
                            send_to_weave: Some(wid.to_string()),
                        }),
                    "Attach & send any file (or drop onto window)",
                    dark,
                ),
                text_input("Send input to weave (Enter to send)…", &self.input_draft)
                    .size(13)
                    .on_input(Message::InputDraftChanged)
                    .on_submit(Message::SendToWeave)
                    .width(Length::Fill),
                button(text("Send").size(13))
                    .padding([6, 14])
                    .style(primary_button(dark, 7.0))
                    .on_press(Message::SendToWeave),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            weave_inner = weave_inner.push(input_dock);
        } else if has_local_input {
            let owner_opt = self
                .active_weave_persona_status
                .as_ref()
                .and_then(|st| st.owner.clone());
            let owner_lbl = owner_opt
                .as_ref()
                .map(|o| o.display_name.as_str())
                .unwrap_or("its owner");
            let lock_msg = format!(
                "🔒 Read-only while acting as {} — owned by {}",
                self.active_persona.display_name, owner_lbl
            );
            let mut lock_row = row![text(lock_msg).size(12).color(p.warn), horizontal_space()]
                .spacing(8)
                .align_y(Alignment::Center);
            if let Some(owner) = owner_opt {
                lock_row = lock_row.push(
                    button(text(format!("Act as {}", owner.display_name)).size(12))
                        .padding([5, 11])
                        .style(primary_button(dark, 6.0))
                        .on_press(Message::SwitchActivePersona(owner.root_address)),
                );
            }
            weave_inner = weave_inner.push(
                container(lock_row)
                    .padding([8, 12])
                    .width(Length::Fill)
                    .style(chip_box(dark, 7.0)),
            );
        }

        let weave_box = if active_drag_pill.is_some() && allow_local_write {
            container(weave_inner)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
                .style(drop_target_box(dark, is_drop_hovered))
        } else {
            container(weave_inner)
                .padding(12)
                .width(Length::Fill)
                .height(Length::Fill)
        };

        if allow_local_write {
            mouse_area(weave_box)
                .on_enter(Message::WeaveDropTargetEnter(wid.to_string()))
                .on_exit(Message::WeaveDropTargetExit(wid.to_string()))
                .into()
        } else {
            weave_box.into()
        }
    }

    fn view_workbench(&self) -> Element<'_, Message> {
        let dark = self.dark_mode;
        let p = Palette::for_theme(dark);

        // 1. Live Stack Strip (ToS on left)
        let mut stack_header = row![
            text(format!("Stack ({})", self.stack.len()))
                .size(12)
                .font(Font::MONOSPACE)
                .color(p.text_muted),
            with_tooltip(
                button(text("📝 New Doc").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::OpenDocComposer),
                "Compose Markdown document -> Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(
                    text(if self.voice_recorder.is_some() {
                        "⏹ Stop Rec"
                    } else {
                        "🎙️ Record"
                    })
                    .size(11),
                )
                .padding([3, 8])
                .style(subtle_button(dark, self.voice_recorder.is_some(), 6.0))
                .on_press(if self.voice_recorder.is_some() {
                    Message::StopVoiceRecording
                } else {
                    Message::StartVoiceRecording
                }),
                "Record voice note straight onto Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(text("🖼️ Image").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PickImageFile {
                        send_to_weave: None
                    }),
                "Import image file onto Stack (ToS)",
                dark,
            ),
            with_tooltip(
                button(text("📎 File").size(11))
                    .padding([3, 8])
                    .style(subtle_button(dark, false, 6.0))
                    .on_press(Message::PickAnyFile {
                        send_to_weave: None
                    }),
                "Attach any file onto Stack (ToS)",
                dark,
            ),
            horizontal_space(),
        ]
        .align_y(Alignment::Center)
        .spacing(6);

        if !self.stack.is_empty() {
            if self.active_weave_id.is_some() && self.inspected_tree.is_some() {
                stack_header = stack_header.push(with_tooltip(
                    button(
                        text(if self.show_workbench_inspector {
                            "Hide Inspector"
                        } else {
                            "Show Inspector"
                        })
                        .size(11),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, self.show_workbench_inspector, 6.0))
                    .on_press(Message::ToggleWorkbenchInspector),
                    "Toggle Stack Inspector split inside the Workbench pane",
                    dark,
                ));
            }
            stack_header = stack_header.push(
                button(
                    text(if self.stack_edit_mode {
                        "✓ Done Editing"
                    } else {
                        "✎ Edit Stack"
                    })
                    .size(11),
                )
                .padding([3, 8])
                .style(subtle_button(dark, self.stack_edit_mode, 6.0))
                .on_press(Message::ToggleStackEdit),
            );
        }

        let stack_strip_el: Element<'_, Message> = if self.stack.is_empty() {
            text("Stack empty — evaluate kcats below or click a schema on the left.")
                .size(12)
                .color(p.text_muted)
                .into()
        } else {
            let active_drag_pill = self
                .stack_drag
                .as_ref()
                .filter(|d| d.active)
                .and_then(|d| self.stack.get(d.slot as usize))
                .cloned();
            let mut pills_row = row![].spacing(8).align_y(Alignment::Center);
            for pill in &self.stack {
                let selected = pill.index == self.selected_slot;
                let type_color = hue_to_color(pill.type_hue, dark);
                let slot_tag = if pill.index == 0 {
                    "ToS".to_string()
                } else {
                    format!("#{}", pill.index)
                };

                let is_being_dragged = active_drag_pill
                    .as_ref()
                    .is_some_and(|d| d.index == pill.index);
                let drop_check = active_drag_pill
                    .as_ref()
                    .filter(|d| d.index != pill.index)
                    .map(|d| can_drag_put_into(d, pill));
                let eligible_target = drop_check.as_ref().is_some_and(|r| r.is_ok());
                let is_drop_hovered =
                    drop_check.is_some() && self.stack_slot_drop_target == Some(pill.index);
                let hovered_valid = is_drop_hovered && eligible_target;
                let hovered_invalid_pipe = is_drop_hovered
                    && pill.is_append_only
                    && drop_check.as_ref().is_some_and(|r| r.is_err());

                let mut top_row = row![
                    text(slot_tag).size(10).font(Font::MONOSPACE).color(p.text_muted),
                    text(pill.type_name.as_str())
                        .size(12)
                        .font(Font::MONOSPACE)
                        .color(type_color),
                ]
                .spacing(5)
                .align_y(Alignment::Center);
                if hovered_valid {
                    top_row = top_row.push(
                        row![
                            text("📮").size(11).font(EMOJI_FONT),
                            text("drop").size(10).color(p.ok),
                        ]
                        .spacing(2)
                        .align_y(Alignment::Center),
                    );
                }

                let mut pill_inner = column![
                    top_row,
                    text(pill.summary.as_str()).size(12).color(p.text_primary),
                ]
                .spacing(2);

                if self.stack_edit_mode {
                    let mut edit_ops = row![].spacing(4).align_y(Alignment::Center);
                    if pill.index > 0 {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("←").size(12))
                                .padding([2, 6])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::MoveStackSlot {
                                    from: pill.index,
                                    to: pill.index - 1,
                                }),
                            "Move slot toward ToS",
                            dark,
                        ));
                    }
                    if (pill.index as usize) + 1 < self.stack.len() {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("→").size(12))
                                .padding([2, 6])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::MoveStackSlot {
                                    from: pill.index,
                                    to: pill.index + 1,
                                }),
                            "Move slot deeper in stack",
                            dark,
                        ));
                    }
                    if pill.is_container && pill.index > 0 {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(
                                row![
                                    text("📮").size(14).font(EMOJI_FONT),
                                    text("Put #0").size(11),
                                ]
                                .spacing(4)
                                .align_y(Alignment::Center),
                            )
                            .padding([3, 7])
                            .style(subtle_button(dark, true, 4.0))
                            .on_press(Message::PutTosInto(pill.index)),
                            "Put ToS (#0) into this container",
                            dark,
                        ));
                    }
                    let active_accepts_input = self
                        .active_weave_summary()
                        .map(|w| w.has_local_input)
                        .unwrap_or(false)
                        && self
                            .active_weave_persona_status
                            .as_ref()
                            .map(|s| s.writable_by_active)
                            .unwrap_or(true);
                    if active_accepts_input && pill.can_send_to_weave {
                        edit_ops = edit_ops.push(with_tooltip(
                            button(text("↑ Weave").size(11))
                                .padding([3, 7])
                                .style(subtle_button(dark, false, 4.0))
                                .on_press(Message::SendSlotToWeave(pill.index)),
                            "Send this stack slot to the active weave",
                            dark,
                        ));
                    }
                    edit_ops = edit_ops.push(with_tooltip(
                        button(text("🗑️").size(14).font(EMOJI_FONT))
                            .padding([3, 7])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::DropStackSlot(pill.index)),
                        "Drop this stack slot",
                        dark,
                    ));
                    pill_inner = pill_inner.push(edit_ops);
                }

                let pill_box = container(pill_inner)
                    .padding([6, 10])
                    .style(move |_theme| {
                        let bg = if selected {
                            p.accent_soft
                        } else {
                            p.bg_elevated
                        };
                        let box_bg = if hovered_valid {
                            Color {
                                a: if dark { 0.18 } else { 0.12 },
                                ..p.ok
                            }
                        } else if hovered_invalid_pipe {
                            Color {
                                a: if dark { 0.16 } else { 0.10 },
                                ..p.warn
                            }
                        } else if is_being_dragged {
                            Color { a: 0.45, ..bg }
                        } else {
                            bg
                        };
                        let border_color = if hovered_valid {
                            p.ok
                        } else if hovered_invalid_pipe {
                            p.warn
                        } else if selected || is_being_dragged || eligible_target {
                            p.accent
                        } else {
                            p.border_subtle
                        };
                        let border_width = if hovered_valid || hovered_invalid_pipe {
                            2.0
                        } else if selected || eligible_target {
                            1.5
                        } else {
                            1.0
                        };
                        container::Style {
                            background: Some(Background::Color(box_bg)),
                            border: iced::Border {
                                color: border_color,
                                width: border_width,
                                radius: 8.0.into(),
                            },
                            text_color: Some(p.text_primary),
                            ..Default::default()
                        }
                    });

                pills_row = pills_row.push(
                    mouse_area(pill_box)
                        .on_press(Message::StackPillPressed(pill.index))
                        .on_enter(Message::StackSlotDropTargetEnter(pill.index))
                        .on_exit(Message::StackSlotDropTargetExit(pill.index))
                        .interaction(if is_being_dragged {
                            mouse::Interaction::Grabbing
                        } else {
                            mouse::Interaction::Grab
                        }),
                );
            }

            scrollable(pills_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .into()
        };

        // 2. Spec-driven Suggested Words strip + Expandable Module Browser + Pinned Inspector + REPL controls
        let header_content: Element<'_, Message> = if let Some(ref rec) = self.voice_recorder {
            column![stack_header, self.view_recording_banner(rec)]
                .spacing(6)
                .width(Length::Fill)
                .into()
        } else {
            stack_header.into()
        };
        let header_slot: Element<'_, Message> = container(header_content)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();
        let strip_slot: Element<'_, Message> = container(stack_strip_el)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();

        let clear_btn = button(text("Clear").size(12))
            .padding([4, 10])
            .style(subtle_button(dark, false, 6.0))
            .on_press(Message::ClearEditor);
        let eval_btn = button(text("▶ Eval (Ctrl+Enter)").size(12))
            .padding([4, 12])
            .style(primary_button(dark, 6.0))
            .on_press(Message::RunEditor);

        let mut spec_col = column![].spacing(6).width(Length::Fill);

        if !self.words_expanded {
            let mut words_row = row![text("[spec]:")
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted)]
            .spacing(6)
            .align_y(Alignment::Center);

            for sw in self.suggested_words.iter().take(14) {
                let is_insp = self.inspected_word.as_deref() == Some(sw.word.as_str());
                words_row = words_row.push(render_word_chip(sw, is_insp, dark));
            }
            let words_scroll = scrollable(words_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill);

            let total_words = self.suggested_words.len();
            let toggle_label = if total_words > 14 {
                format!("… (+{})", total_words - 14)
            } else {
                format!("Browse ({total_words})")
            };
            let expand_btn = button(text(toggle_label).size(11).font(Font::MONOSPACE))
                .padding([4, 9])
                .style(subtle_button(dark, false, 6.0))
                .on_press(Message::ToggleWordsExpanded);

            spec_col = spec_col.push(
                row![words_scroll, expand_btn, clear_btn, eval_btn]
                    .spacing(6)
                    .align_y(Alignment::Center),
            );
        } else {
            let total_words = self.suggested_words.len();
            let mut mod_row = row![
                text("[spec]:")
                    .size(11)
                    .font(Font::MONOSPACE)
                    .color(p.text_muted),
                button(text(format!("All ({total_words})")).size(11).font(Font::MONOSPACE))
                    .padding([3, 8])
                    .style(subtle_button(dark, self.selected_word_module.is_none(), 6.0))
                    .on_press(Message::SelectWordModule(None)),
            ]
            .spacing(6)
            .align_y(Alignment::Center);

            for mc in &self.word_modules {
                let active = self.selected_word_module.as_deref() == Some(mc.module.as_str());
                mod_row = mod_row.push(
                    button(
                        text(format!("{} ({})", mc.module, mc.count))
                            .size(11)
                            .font(Font::MONOSPACE),
                    )
                    .padding([3, 8])
                    .style(subtle_button(dark, active, 6.0))
                    .on_press(Message::SelectWordModule(Some(mc.module.clone()))),
                );
            }

            let mod_scroll = scrollable(mod_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill);

            let collapse_btn = button(text("Collapse").size(11).font(Font::MONOSPACE))
                .padding([4, 9])
                .style(subtle_button(dark, true, 6.0))
                .on_press(Message::ToggleWordsExpanded);

            spec_col = spec_col.push(
                row![mod_scroll, collapse_btn, clear_btn, eval_btn]
                    .spacing(6)
                    .align_y(Alignment::Center),
            );

            let filtered_chips: Vec<Element<'_, Message>> = self
                .suggested_words
                .iter()
                .filter(|sw| {
                    self.selected_word_module
                        .as_ref()
                        .is_none_or(|m| &sw.module == m)
                })
                .map(|sw| {
                    let is_insp = self.inspected_word.as_deref() == Some(sw.word.as_str());
                    render_word_chip(sw, is_insp, dark)
                })
                .collect();

            let grid_box = container(
                scrollable(
                    container(
                        Row::with_children(filtered_chips)
                            .spacing(6)
                            .align_y(Alignment::Center)
                            .wrap(),
                    )
                    .padding([8, 8])
                    .width(Length::Fill),
                )
                .direction(scrollable::Direction::Vertical(slim_scrollbar()))
                .width(Length::Fill)
                .height(Length::Fixed(164.0)),
            )
            .padding([6, 8])
            .width(Length::Fill)
            .style(card_box(dark, false, 8.0));

            spec_col = spec_col.push(grid_box);
        }

        if let Some(ref w_name) = self.inspected_word {
            let sw_opt = self
                .suggested_words
                .iter()
                .find(|sw| &sw.word == w_name);
            let comp_opt = self
                .completions
                .iter()
                .find(|c| &c.word == w_name);

            if let Some((word_txt, module_txt, spec_s, checks, doc_opt, examples_slice)) = sw_opt
                .map(|sw| {
                    (
                        sw.word.as_str(),
                        sw.module.as_str(),
                        sw.spec_summary.as_str(),
                        sw.slot_checks.as_slice(),
                        sw.doc.as_ref(),
                        sw.examples.as_slice(),
                    )
                })
                .or_else(|| {
                    comp_opt.map(|c| {
                        (
                            c.word.as_str(),
                            c.module.as_str(),
                            c.spec_summary.as_str(),
                            c.slot_checks.as_slice(),
                            c.doc.as_ref(),
                            c.examples.as_slice(),
                        )
                    })
                })
            {
                let is_pure_emoji =
                    !word_txt.is_ascii() && !word_txt.chars().any(|c| c.is_ascii_alphanumeric());
                let detail_header = row![
                    text(word_txt)
                        .size(if is_pure_emoji { 18 } else { 14 })
                        .font(if is_pure_emoji {
                            EMOJI_FONT
                        } else {
                            Font::MONOSPACE
                        })
                        .color(p.text_primary),
                    text(format!("[{module_txt}]"))
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.text_muted),
                    horizontal_space(),
                    button(text("Insert").size(11).font(Font::MONOSPACE))
                        .padding([2, 8])
                        .style(subtle_button(dark, true, 5.0))
                        .on_press(Message::InsertWord(word_txt.to_string())),
                    button(text("✕").size(11))
                        .padding([2, 6])
                        .style(subtle_button(dark, false, 4.0))
                        .on_press(Message::CloseInspectedWord),
                ]
                .spacing(8)
                .align_y(Alignment::Center);

                let detail_col = append_word_details_to_col(
                    column![detail_header].spacing(4),
                    spec_s,
                    checks,
                    doc_opt,
                    examples_slice,
                    dark,
                );
                spec_col = spec_col.push(
                    container(detail_col)
                        .padding([8, 10])
                        .width(Length::Fill)
                        .style(card_box(dark, true, 8.0)),
                );
            }
        }

        let spec_slot: Element<'_, Message> = container(spec_col)
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into();

        // 3. Fixed positional error banner slot
        let error_slot: Element<'_, Message> = if let Some(ref err) = self.last_error {
            container(
                container(
                    row![
                        text(format!("Error: {err}"))
                            .size(12)
                            .font(Font::MONOSPACE)
                            .color(p.danger)
                            .width(Length::Fill),
                        button(text("✕").size(11))
                            .padding([2, 6])
                            .style(subtle_button(dark, false, 4.0))
                            .on_press(Message::DismissError),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .width(Length::Fill)
                .style(card_box(dark, false, 6.0)),
            )
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };

        // 4. Fixed positional Inline Completion Strip (compact chips without specs; specs on hover/right-click)
        let completion_slot: Element<'_, Message> = if !self.completions.is_empty() {
            let mut comp_row = row![text("Tab ↹")
                .size(11)
                .font(Font::MONOSPACE)
                .color(p.text_muted)]
            .spacing(6)
            .align_y(Alignment::Center);

            for (idx, c) in self.completions.iter().take(8).enumerate() {
                let is_sel = idx == self.completion_index;
                let is_pure_emoji = !c.word.chars().any(|ch| ch.is_ascii_alphanumeric());
                let mut chip_row = row![text(c.word.as_str())
                    .size(if is_pure_emoji { 16 } else { 13 })
                    .font(if is_pure_emoji {
                        EMOJI_FONT
                    } else {
                        Font::MONOSPACE
                    })
                    .color(p.text_primary)]
                .spacing(5)
                .align_y(Alignment::Center);

                if let Some(ref alias) = c.matched_alias {
                    chip_row = chip_row.push(
                        text(format!("· {alias}"))
                            .size(11)
                            .font(Font::MONOSPACE)
                            .color(p.text_muted),
                    );
                }
                chip_row = chip_row.push(
                    text(if c.fits_stack { "✓" } else { "⚠" })
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(if c.fits_stack { p.ok } else { p.warn }),
                );

                let comp_btn = button(chip_row)
                    .padding([4, 8])
                    .style(subtle_button(dark, is_sel, 6.0))
                    .on_press(Message::AcceptCompletion(c.word.clone()));
                comp_row = comp_row.push(with_rich_tooltip(
                    mouse_area(comp_btn).on_right_press(Message::InspectWord(c.word.clone())),
                    build_completion_rich_tooltip(c, dark),
                    dark,
                ));
            }

            let mut comp_col = column![scrollable(comp_row)
                .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                .width(Length::Fill)]
            .spacing(4);

            if let Some(sel) = self.completions.get(self.completion_index) {
                if !sel.fits_stack && !sel.bridges.is_empty() {
                    let mut bridge_row = row![text("Bridge:")
                        .size(11)
                        .font(Font::MONOSPACE)
                        .color(p.warn)]
                    .spacing(6)
                    .align_y(Alignment::Center);

                    for b in &sel.bridges {
                        let btn = button(
                            text(b.code.as_str())
                                .size(12)
                                .font(Font::MONOSPACE)
                                .color(p.accent),
                        )
                        .padding([3, 8])
                        .style(subtle_button(dark, false, 6.0))
                        .on_press(Message::AcceptCompletion(b.code.clone()));
                        bridge_row =
                            bridge_row.push(with_tooltip(btn, b.explanation.as_str(), dark));
                    }
                    comp_col = comp_col.push(
                        scrollable(bridge_row)
                            .direction(scrollable::Direction::Horizontal(slim_scrollbar()))
                            .width(Length::Fill),
                    );
                }
            }

            container(
                container(comp_col)
                    .padding([5, 8])
                    .width(Length::Fill)
                    .style(card_box(dark, false, 8.0)),
            )
            .padding(Padding {
                top: 0.0,
                right: 0.0,
                bottom: 6.0,
                left: 0.0,
            })
            .width(Length::Fill)
            .into()
        } else {
            container(Space::with_height(0)).width(Length::Fill).into()
        };

        // 5. Fixed positional code editor at index 5 (keeps TextEditor focus alive across all updates!)
        let has_completions = !self.completions.is_empty();
        let can_cycle_history = !has_completions
            && (self.history_cursor.is_some() || self.editor.text().trim().is_empty());

        let code_editor = text_editor(&self.editor)
            .placeholder(
                "Write kcats expressions… (Ctrl+Enter eval · Tab complete · Right-click here for word browser)",
            )
            .font(Font::MONOSPACE)
            .size(18)
            .height(Length::Fill)
            .on_action(Message::EditorAction)
            .highlight_with::<KcatsEmojiHighlighter>((), |is_emoji, _theme| {
                if *is_emoji {
                    highlighter::Format {
                        color: None,
                        font: Some(EMOJI_FONT),
                    }
                } else {
                    highlighter::Format::default()
                }
            })
            .key_binding(move |key_press| {
                if key_press.status != text_editor::Status::Focused {
                    return text_editor::Binding::from_key_press(key_press);
                }
                if key_press.key == keyboard::Key::Named(keyboard::key::Named::Enter)
                    && key_press.modifiers.command()
                {
                    return Some(text_editor::Binding::Custom(Message::RunEditor));
                }
                if has_completions {
                    match key_press.key.as_ref() {
                        keyboard::Key::Named(keyboard::key::Named::Tab) => {
                            return Some(text_editor::Binding::Custom(
                                Message::AcceptSelectedCompletion,
                            ));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
                            return Some(text_editor::Binding::Custom(Message::CompletionNext));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
                            return Some(text_editor::Binding::Custom(Message::CompletionPrev));
                        }
                        keyboard::Key::Named(keyboard::key::Named::Escape) => {
                            return Some(text_editor::Binding::Custom(
                                Message::DismissCompletions,
                            ));
                        }
                        _ => {}
                    }
                } else if can_cycle_history {
                    match key_press.key.as_ref() {
                        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
                            return Some(text_editor::Binding::Custom(Message::HistoryPrev));
                        }
                        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
                            return Some(text_editor::Binding::Custom(Message::HistoryNext));
                        }
                        _ => {}
                    }
                }
                if !key_press.modifiers.command() {
                    if key_press.text.as_deref() == Some("[") {
                        return Some(text_editor::Binding::Custom(Message::EditorOpenBracket));
                    }
                    if key_press.text.as_deref() == Some("]") {
                        return Some(text_editor::Binding::Custom(Message::EditorCloseBracket));
                    }
                    if !key_press.modifiers.alt()
                        && matches!(
                            key_press.key.as_ref(),
                            keyboard::Key::Named(keyboard::key::Named::Backspace)
                        )
                    {
                        return Some(text_editor::Binding::Custom(Message::EditorBackspace));
                    }
                }
                text_editor::Binding::from_key_press(key_press)
            });

        let editor_slot: Element<'_, Message> =
            mouse_area(code_editor).on_right_press(Message::ToggleWordsExpanded).into();

        let col = column![
            header_slot,
            strip_slot,
            spec_slot,
            error_slot,
            completion_slot,
            editor_slot,
        ]
        .spacing(0);

        let show_inspector = self.active_weave_id.is_some()
            && self.inspected_tree.is_some()
            && self.show_workbench_inspector;

        let workbench_main = container(col.height(Length::Fill))
            .padding(10)
            .width(if show_inspector {
                Length::FillPortion(3)
            } else {
                Length::Fill
            })
            .height(Length::Fill);

        let inspector_slot: Element<'_, Message> = if show_inspector {
            container(
                row![
                    vertical_rule(1),
                    container(self.view_stack_inspector_canvas())
                        .width(Length::Fill)
                        .height(Length::Fill),
                ]
                .spacing(0)
                .width(Length::Fill)
                .height(Length::Fill),
            )
            .width(Length::FillPortion(2))
            .height(Length::Fill)
            .into()
        } else {
            container(Space::with_width(0))
                .width(Length::Shrink)
                .into()
        };

        row![workbench_main, inspector_slot]
            .spacing(0)
            .width(Length::Fill)
            .height(Length::Fill)
            .into()
    }
}

fn modal_backdrop<'a>(
    base: Element<'a, Message>,
    card: impl Into<Element<'a, Message>>,
    pad: u16,
) -> Element<'a, Message> {
    let backdrop = container(card)
        .padding(pad)
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_theme| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.78))),
            ..Default::default()
        });
    stack![base, opaque(backdrop)]
        .width(Length::Fill)
        .height(Length::Fill)
        .into()
}

fn spawn_desktop_viewer(path: &str) -> Result<(), String> {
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

fn default_downloads_dir() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(|d| d.to_path_buf()))
        .or_else(|| directories::BaseDirs::new().map(|b| b.home_dir().join("Downloads")))
        .unwrap_or_else(std::env::temp_dir)
}

fn disambiguate_save_path(dir: &Path, filename: &str) -> PathBuf {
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

fn set_writable_user_perms(path: &Path) -> std::io::Result<()> {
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

fn choose_and_copy_save_destination(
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

fn main() -> iced::Result {
    configure_emoji_fonts();
    iced::application(
        SubverseDesktop::title,
        SubverseDesktop::update,
        SubverseDesktop::view,
    )
    .subscription(SubverseDesktop::subscription)
    .theme(SubverseDesktop::theme)
    .window_size((1320.0, 840.0))
    .run_with(SubverseDesktop::boot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{SystemTime, UNIX_EPOCH};

    static TEST_ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn desktop_boots_inside_tokio_runtime_with_empty_weaves_and_core_schemas() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            assert!(
                app.weaves
                    .iter()
                    .all(|w| w.weave_id.starts_with("peer:")),
                "no mock demo weaves should be seeded"
            );
            assert!(!app.schemas.is_empty());
            assert!(!app.identity.display_name.is_empty());
            assert!(!app.identity.address.is_empty());

            let _ = app.update(Message::RunWord("\"SubverseIdentity\" schema".to_string()));
            assert_eq!(app.stack.len(), 1);
            assert!(app.inspected_tree.is_some());

            // Also exercise full view tree construction without panic
            let _element = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn ingested_and_dropped_images_render_cached_handles_and_open_lightbox() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_img_test_{ns}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let png_path = tmp_dir.join("drop_test.png");
        let img = ::image::RgbaImage::from_fn(24, 24, |x, y| {
            ::image::Rgba([(x * 10) as u8, (y * 10) as u8, 180, 255])
        });
        img.save(&png_path).unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::ImageFileDropped(png_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);

            let tree = app
                .inspected_tree
                .as_ref()
                .expect("dropped image should inspect on ToS");
            let root = &tree.nodes[tree.root as usize];
            let bytes = match &root.kind {
                subverse_core::UiKind::Image {
                    preview_bytes: Some(ref b),
                    ..
                } => b.clone(),
                other => panic!("expected UiKind::Image with preview_bytes, got {other:?}"),
            };
            assert!(!bytes.is_empty());

            let (h1, dims1) = ui_tree::cached_image_for_bytes(&bytes).expect("cached image 1");
            let (h2, dims2) = ui_tree::cached_image_for_bytes(&bytes).expect("cached image 2");
            assert_eq!(dims1, (24, 24));
            assert_eq!(dims2, (24, 24));
            assert_eq!(h1.id(), h2.id(), "cached image handles must reuse GPU id");

            let _ = app.update(Message::UiTreeAction(UiAction::OpenImage {
                title: "drop_test".to_string(),
                bytes,
            }));
            assert!(app.lightbox.is_some());
            {
                let _modal_view = app.view();
            }

            let _ = app.update(Message::CloseLightbox);
            assert!(app.lightbox.is_none());
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn emoji_buttons_and_spec_glyphs_rasterize_to_non_empty_pixels() {
        use iced::advanced::graphics::text::{cosmic_text, font_system};

        configure_emoji_fonts();

        let colrv1_path =
            std::path::Path::new("/usr/share/fonts/google-noto-color-emoji-fonts/Noto-COLRv1.ttf");
        if colrv1_path.is_file() {
            let colrv1_bytes = std::fs::read(colrv1_path).unwrap();
            assert!(
                theme::is_unrenderable_colrv1_face(&colrv1_bytes, 0),
                "expected system Noto-COLRv1.ttf to be detected as unrenderable COLRv1"
            );
        }

        let mut fs = font_system().write().unwrap();
        let raw = fs.raw();
        for face in raw.db().faces() {
            let id = face.id;
            let unrenderable = raw
                .db()
                .with_face_data(id, theme::is_unrenderable_colrv1_face)
                .unwrap_or(false);
            assert!(
                !unrenderable,
                "unrenderable COLRv1 face should have been pruned from fontdb: {:?}",
                face.families
            );
        }

        const TEST_GLYPHS: &[&str] = &[
            "🔳", "📮", "📤", "▶️", "🔀", "🗑️", "🔍", "🚜", "🛡️", "⚖️", "🎒", "✅", "☯️",
            "👥", "🎤", "🖼️", "📍", "☑", "▶",
        ];
        let glyphs_to_test: Vec<&str> = TEST_GLYPHS.to_vec();

        let mut swash_cache = cosmic_text::SwashCache::new();
        for glyph in &glyphs_to_test {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(18.0, 22.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::Name("Noto Color Emoji")),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered_color = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.content == cosmic_text::SwashContent::Color
                            && img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered_color,
                "glyph {glyph:?} failed to rasterize in full RGBA color under EMOJI_FONT"
            );
        }

        for glyph in &glyphs_to_test {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(14.0, 18.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered,
                "glyph {glyph:?} failed to rasterize non-empty pixels under family Monospace"
            );
        }

        // Chat message & general SansSerif text must render face emojis and BMP kcats emojis
        // in full RGBA color (not hijacked by monochrome DejaVu Sans / FreeSans / Noto Emoji).
        let sans_color_emojis = [
            "😱", "😀", "🔥", "❤️", "☑", "🗑️", "👥", "✅", "🔳", "⚖️", "☯️", "🛡️",
        ];
        for glyph in &sans_color_emojis {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(16.0, 20.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                glyph,
                cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered_color = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.content == cosmic_text::SwashContent::Color
                            && img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered_color,
                "glyph {glyph:?} failed to rasterize in full RGBA color under Family::SansSerif"
            );
        }

        // Non-emoji UI symbols must still rasterize to non-empty pixels after pruning
        // monochrome emoji-stealing fallback fonts.
        let ui_symbols = ["→", "←", "↳", "✕", "✓", "✎", "●", "⇄", "↻", "×", "☾", "…"];
        for sym in &ui_symbols {
            let mut buffer =
                cosmic_text::Buffer::new(raw, cosmic_text::Metrics::new(14.0, 18.0));
            buffer.set_size(raw, Some(200.0), Some(40.0));
            buffer.set_text(
                raw,
                sym,
                cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
                cosmic_text::Shaping::Advanced,
            );
            buffer.shape_until_scroll(raw, false);

            let cache_keys: Vec<_> = buffer
                .layout_runs()
                .flat_map(|run| {
                    run.glyphs
                        .iter()
                        .map(|g| g.physical((0.0, 0.0), 1.0).cache_key)
                })
                .collect();

            let rendered = cache_keys.into_iter().any(|key| {
                swash_cache
                    .get_image_uncached(raw, key)
                    .is_some_and(|img| {
                        img.placement.width > 0
                            && img.placement.height > 0
                            && img.data.iter().any(|&b| b > 0)
                    })
            });

            assert!(
                rendered,
                "UI symbol {sym:?} failed to rasterize under Family::SansSerif"
            );
        }

        let resolve_family_name = |raw_fs: &mut cosmic_text::FontSystem, attrs: cosmic_text::Attrs<'_>| -> String {
            let mut buf =
                cosmic_text::Buffer::new(raw_fs, cosmic_text::Metrics::new(14.0, 18.0));
            buf.set_size(raw_fs, Some(400.0), Some(60.0));
            buf.set_text(
                raw_fs,
                "Frequent bouts of forgetfulness",
                attrs,
                cosmic_text::Shaping::Advanced,
            );
            buf.shape_until_scroll(raw_fs, false);
            let font_id = buf
                .layout_runs()
                .flat_map(|r| r.glyphs.iter())
                .map(|g| g.font_id)
                .next()
                .expect("shaped glyphs");
            raw_fs
                .db()
                .face(font_id)
                .and_then(|f| f.families.first())
                .map(|(n, _)| n.clone())
                .unwrap_or_default()
        };

        let sans_reg = resolve_family_name(
            raw,
            cosmic_text::Attrs::new().family(cosmic_text::Family::SansSerif),
        );
        let sans_bold = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(cosmic_text::Weight::BOLD),
        );
        let sans_ital = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .style(cosmic_text::Style::Italic),
        );
        let sans_bold_ital = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::SansSerif)
                .weight(cosmic_text::Weight::BOLD)
                .style(cosmic_text::Style::Italic),
        );
        assert_eq!(
            sans_reg, sans_bold,
            "SansSerif Bold drifted to fallback {sans_bold}"
        );
        assert_eq!(
            sans_reg, sans_ital,
            "SansSerif Italic drifted to fallback {sans_ital}"
        );
        assert_eq!(
            sans_reg, sans_bold_ital,
            "SansSerif Bold+Italic drifted to fallback {sans_bold_ital}"
        );
        for bad in ["Comfortaa", "Source Code Pro", "DejaVu Sans", "FreeSans"] {
            assert_ne!(sans_reg, bad, "SansSerif must not resolve to {bad}");
        }

        let mono_reg = resolve_family_name(
            raw,
            cosmic_text::Attrs::new().family(cosmic_text::Family::Monospace),
        );
        let mono_bold = resolve_family_name(
            raw,
            cosmic_text::Attrs::new()
                .family(cosmic_text::Family::Monospace)
                .weight(cosmic_text::Weight::BOLD),
        );
        assert_eq!(
            mono_reg, mono_bold,
            "Monospace Bold drifted to fallback {mono_bold}"
        );
    }

    #[test]
    fn kcats_emoji_highlighter_isolates_bmp_and_color_emojis() {
        let sample = "[[☑] [🗑️ 👥 [inputs] 🔍 [📤] 🚜 ▶ [display] 🔍 🔀 [📮]";
        let ranges = theme::find_emoji_ranges(sample);
        let slices: Vec<&str> = ranges.iter().map(|r| &sample[r.clone()]).collect();
        assert_eq!(
            slices,
            vec!["☑", "🗑️", "👥", "🔍", "📤", "🚜", "▶", "🔍", "🔀", "📮"]
        );
    }

    #[test]
    fn stack_drag_state_activates_after_threshold_and_clears_on_release() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_drag_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord("\"hello\" ".to_string()));
            assert_eq!(app.stack.len(), 1);

            let _ = app.update(Message::StackPillPressed(0));
            assert!(app.stack_drag.as_ref().is_some_and(|d| !d.active));

            let _ = app.update(Message::StackDragMoved(Point::new(100.0, 500.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| !d.active));

            let _ = app.update(Message::StackDragMoved(Point::new(100.0, 480.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| d.active));

            let _ = app.update(Message::WeaveDropTargetEnter("peer:test".to_string()));
            assert_eq!(app.weave_drop_target.as_deref(), Some("peer:test"));

            // Exercise view() while drag ghost is active
            let _ = app.view();

            let _ = app.update(Message::StackDragReleased);
            assert!(app.stack_drag.is_none());
            assert!(app.weave_drop_target.is_none());
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn stack_drag_onto_stream_pipe_puts_item_and_preserves_inspector_on_press() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_stream_drag_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord(
                r#""My Blog" new-stream 👥 view-stream"#.to_string(),
            ));
            assert!(app.last_error.is_none(), "setup error: {:?}", app.last_error);
            let _ = app.update(Message::RunWord(r#"🗑️ "Hello Blog""#.to_string()));
            assert!(app.last_error.is_none(), "post push error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].type_name, "Text");
            assert_eq!(app.stack[1].type_name, "Stream");
            assert!(app.stack[1].is_container);

            // Click slot #1 (the Stream) -> selects slot 1 in inspector
            let _ = app.update(Message::StackPillPressed(1));
            let _ = app.update(Message::StackDragReleased);
            assert_eq!(app.selected_slot, 1);

            // Begin dragging slot #0: pressing slot #0 must NOT clobber the inspected Stream at #1!
            let _ = app.update(Message::StackPillPressed(0));
            assert_eq!(app.selected_slot, 1);
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            assert!(app.stack_drag.as_ref().is_some_and(|d| d.active));

            // Hover and render while targeting slot #1
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            assert_eq!(app.stack_slot_drop_target, Some(1));
            let _ = app.view();

            // Release drops "Hello Blog" into the Stream pipe via `put_into`
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_none(), "drop error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Stream");
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("My Blog"));

            let blog_weave_id = app
                .weaves
                .iter()
                .find(|w| w.title == "My Blog")
                .map(|w| w.weave_id.clone())
                .expect("view-stream weave registered");
            let mut delivered = false;
            for _ in 0..30 {
                if !app.node.weave_items(blog_weave_id.clone()).is_empty() {
                    delivered = true;
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(80)).await;
            }
            assert!(delivered, "expected dropped post to stream into My Blog weave");

            // Dragging a non-stream local pipe onto the Stream pipe rejects cleanly and keeps stack intact
            let _ = app.update(Message::RunWord("timestamps".to_string()));
            assert_eq!(app.stack.len(), 2);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_some());
            assert_eq!(app.stack.len(), 2);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn stack_drag_onto_generic_receptacles_and_kcats_error_recovery() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_receptacle_drag_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // 1. Drag \o (#0) onto "fo" (#1) -> "foo"
            let _ = app.update(Message::RunWord(r#""fo" \o"#.to_string()));
            assert!(app.last_error.is_none());
            assert_eq!(app.stack.len(), 2);
            assert!(app.stack[1].is_container);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_none(), "drop Char->String error: {:?}", app.last_error);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].summary, "\"foo\"");

            // 2. Drag 42 (#0) onto [[a 1]] association (#1) -> kcats raises error, stack preserved intact
            let _ = app.update(Message::RunWord("🗑️ [[a 1]] association 42".to_string()));
            assert!(app.last_error.is_none());
            assert_eq!(app.stack.len(), 2);
            assert!(app.stack[1].is_container);
            let _ = app.update(Message::StackPillPressed(0));
            let _ = app.update(Message::StackDragMoved(Point::new(50.0, 500.0)));
            let _ = app.update(Message::StackDragMoved(Point::new(150.0, 500.0)));
            let _ = app.update(Message::StackSlotDropTargetEnter(1));
            let _ = app.view();
            let _ = app.update(Message::StackDragReleased);
            assert!(app.last_error.is_some(), "expected kcats error when putting Int into Assoc");
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].summary, "42");
            assert_eq!(app.stack[1].summary, "1 fields");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn onboarding_overlays_and_qr_introduce_modal_render_cleanly() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_onb_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            assert_eq!(app.sidebar_tab, SidebarTab::Weaves);

            // Exercise QR Introduce modal + QR RGBA rasterization
            let _ = app.update(Message::OpenIntroduceModal);
            assert!(app.onboarding.qr_modal_open);
            assert!(app.onboarding.qr_image.is_some());
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseQrModal));
            assert!(!app.onboarding.qr_modal_open);

            // Exercise Getting Started overlays across stages
            app.onboarding.status.stage = OnboardingStage::Unprovisioned;
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::ChooseCreateNew));
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::ChooseRestore));
            let _ = app.update(Message::Onboarding(OnboardingAction::RestorePhraseChanged(
                "ab".to_string(),
            )));
            assert!(!app.onboarding.restore_suggestions.is_empty());
            let _ = app.view();

            // Exercise 2-step backup flow: view 12 words -> hidden quiz -> caught failure -> back -> accept risk
            app.onboarding.status.stage = OnboardingStage::AwaitingBackup {
                words: vec![
                    "abandon", "ability", "able", "about", "above", "absent", "absorb", "abstract",
                    "absurd", "abuse", "access", "accident",
                ]
                .into_iter()
                .map(str::to_string)
                .collect(),
                quiz_index_a: 0,
                quiz_index_b: 5,
            };
            assert!(!app.onboarding.backup_quiz_step);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::ProceedToBackupQuiz));
            assert!(app.onboarding.backup_quiz_step);
            assert!(!app.onboarding.backup_quiz_failed);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::QuizWordAChanged(
                "wrong".to_string(),
            )));
            let _ = app.update(Message::Onboarding(OnboardingAction::ConfirmBackup));
            assert!(app.onboarding.backup_quiz_failed);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::BackToBackupWords));
            assert!(!app.onboarding.backup_quiz_step);
            assert!(!app.onboarding.backup_quiz_failed);
            assert!(!app.onboarding.accept_lost_key_risk);
            let _ = app.view();

            let _ = app.update(Message::Onboarding(OnboardingAction::ProceedToBackupQuiz));
            let _ = app.update(Message::Onboarding(OnboardingAction::RevealBackupRiskEscape));
            assert!(app.onboarding.backup_quiz_failed);
            let _ = app.update(Message::Onboarding(
                OnboardingAction::AcceptLostKeyRiskToggled(true),
            ));
            assert!(app.onboarding.accept_lost_key_risk);
            let _ = app.view();

            // Exercise Device Pairing onboarding view + Link New Device modal + Upgrade Delegation modal
            app.onboarding.status.stage = OnboardingStage::Unprovisioned;
            let _ = app.update(Message::Onboarding(OnboardingAction::ChoosePairDevice));
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::BackToLanding));

            app.onboarding.status.stage = OnboardingStage::Ready;
            let _ = app.update(Message::Onboarding(OnboardingAction::OpenLinkDeviceModal));
            assert!(app.onboarding.pair_modal_open);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseLinkDeviceModal));
            assert!(!app.onboarding.pair_modal_open);

            let _ = app.update(Message::Onboarding(OnboardingAction::OpenUpgradeModal));
            assert!(app.onboarding.upgrade_modal_open);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseUpgradeModal));
            assert!(!app.onboarding.upgrade_modal_open);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn utf8_draft_slice_balanced_brackets_and_insert_word() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_ide_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        assert_eq!(clamp_char_boundary("🔍+", 0), 0);
        assert_eq!(clamp_char_boundary("🔍+", 1), 0);
        assert_eq!(clamp_char_boundary("🔍+", 4), 4);
        assert_eq!(clamp_char_boundary("🔍+", 99), 5);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // `InsertWord` inserts canonical word with trailing space and NEVER auto-evaluates
            let _ = app.update(Message::InsertWord("dictionary".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "dictionary ");
            assert!(app.stack.is_empty(), "InsertWord must not evaluate onto stack");

            let _ = app.update(Message::InsertWord("🔍".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "dictionary 🔍 ");
            assert!(app.stack.is_empty());

            // `draft_before_cursor` handles multi-byte emoji safely
            assert_eq!(draft_before_cursor(&app.editor), "dictionary 🔍 ");

            // Balanced `[` / `]` / `Backspace` outside strings
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[]");
            assert_eq!(draft_before_cursor(&app.editor), "[");
            assert_eq!(char_after_cursor(&app.editor), Some(']'));

            // Typing `]` over existing closing `]` skips right
            let _ = app.update(Message::EditorCloseBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[]");
            assert_eq!(draft_before_cursor(&app.editor), "[]");

            // Inside `[]`, Backspace deletes the empty pair together
            let _ = app.update(Message::ClearEditor);
            let _ = app.update(Message::EditorOpenBracket);
            let _ = app.update(Message::EditorBackspace);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "");

            // Inside string literal `"..."` or `;;` comment, `[` does NOT auto-pair
            let _ = app.update(Message::LoadEditorText("\"".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "\"[");

            let _ = app.update(Message::LoadEditorText(";; ".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::EditorOpenBracket);
            assert_eq!(app.editor.text().trim_end_matches('\n'), ";; [");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn desktop_completion_alias_multibyte_replacement_and_repl_history() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_comp_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // Type `[1 2] map` character-by-character or via Paste and inspect completions
            let _ = app.update(Message::LoadEditorText("[1 2] map".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            app.refresh_draft_help();
            assert!(
                app.completions
                    .iter()
                    .any(|c| c.word == "🚜" && c.matched_alias.as_deref() == Some("map")),
                "expected `map` completion to surface `🚜` with matched_alias"
            );
            let idx = app
                .completions
                .iter()
                .position(|c| c.word == "🚜")
                .unwrap();
            app.completion_index = idx;
            let _ = app.update(Message::AcceptSelectedCompletion);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "[1 2] 🚜 ");
            assert!(app.completions.is_empty());

            // Multi-byte emoji prefix replacement: `🔍` prefix -> `"🔍"` / `accept_completion_str`
            let _ = app.update(Message::LoadEditorText("1 🔍".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));
            let _ = app.update(Message::AcceptCompletion("➕".to_string()));
            assert_eq!(app.editor.text().trim_end_matches('\n'), "1 ➕ ");

            // Expanded module filter & right-click toggle + view render smoke check
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(app.words_expanded);
            let _ = app.view();
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(!app.words_expanded);

            // REPL history cycling (`HistoryPrev` / `HistoryNext` + stashed draft restoration)
            let _ = app.update(Message::RunWord("1".to_string()));
            let _ = app.update(Message::RunWord("2 +".to_string()));
            let _ = app.update(Message::LoadEditorText("in-progress".to_string()));
            app.editor.perform(text_editor::Action::Move(
                text_editor::Motion::DocumentEnd,
            ));

            let _ = app.update(Message::HistoryPrev);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "2 +");
            let _ = app.update(Message::HistoryPrev);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "1");
            let _ = app.update(Message::HistoryNext);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "2 +");
            let _ = app.update(Message::HistoryNext);
            assert_eq!(app.editor.text().trim_end_matches('\n'), "in-progress");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn workbench_preserves_editor_focus_and_right_click_opens_browser() {
        use iced::advanced::widget::tree::{State, Tag, Tree};
        use iced::{Event, Point, Rectangle, Size};

        fn collect_editor_state_ptrs(tree: &Tree, tag: Tag, out: &mut Vec<usize>) {
            if tree.tag == tag {
                if let State::Some(ref b) = tree.state {
                    out.push(&**b as *const dyn std::any::Any as *const () as usize);
                }
            }
            for child in &tree.children {
                collect_editor_state_ptrs(child, tag, out);
            }
        }

        fn find_mouse_areas_right_click_count(tree: &Tree) -> usize {
            let ma_el: Element<'_, Message> =
                mouse_area(Space::new(0, 0))
                    .on_right_press(Message::ToggleWordsExpanded)
                    .into();
            let ma_tag = ma_el.as_widget().tag();
            fn count(t: &Tree, ma_tag: Tag) -> usize {
                let mut n = usize::from(t.tag == ma_tag);
                for c in &t.children {
                    n += count(c, ma_tag);
                }
                n
            }
            count(tree, ma_tag)
        }

        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_focus_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            app.onboarding.status.stage = OnboardingStage::Ready;

            let editor_tag = {
                let editor_el: Element<'_, Message> = text_editor(&app.editor)
                    .highlight_with::<KcatsEmojiHighlighter>((), |_, _| {
                        highlighter::Format::default()
                    })
                    .into();
                editor_el.as_widget().tag()
            };
            let (mut tree, editor_ptr) = {
                let initial_el = app.view();
                let tree = Tree::new(&initial_el);
                let mut initial_ptrs = Vec::new();
                collect_editor_state_ptrs(&tree, editor_tag, &mut initial_ptrs);
                assert_eq!(initial_ptrs.len(), 1, "expected exactly 1 TextEditor in workbench");
                assert!(find_mouse_areas_right_click_count(&tree) >= 1);
                (tree, initial_ptrs[0])
            };

            // 1. Typing 's' opens completions bar: TextEditor state MUST NOT be recreated!
            let _ = app.update(Message::EditorAction(text_editor::Action::Edit(
                text_editor::Edit::Insert('s'),
            )));
            assert!(!app.completions.is_empty());
            tree.diff(&app.view());
            let mut ptrs_after_s = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_after_s);
            assert_eq!(
                ptrs_after_s,
                vec![editor_ptr],
                "typing 's' to open completions must NOT recreate TextEditor widget state"
            );

            // 2. Accepting completion closes completions bar: TextEditor state MUST remain intact!
            let _ = app.update(Message::AcceptSelectedCompletion);
            assert!(app.completions.is_empty());
            tree.diff(&app.view());
            let mut ptrs_after_tab = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_after_tab);
            assert_eq!(
                ptrs_after_tab,
                vec![editor_ptr],
                "Tab completion must NOT recreate TextEditor widget state"
            );

            // 3. Expanding [spec] grid + inspecting word chip + opening top drawer all preserve editor state!
            let _ = app.update(Message::ToggleWordsExpanded);
            assert!(app.words_expanded);
            tree.diff(&app.view());
            let mut ptrs_expanded = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_expanded);
            assert_eq!(ptrs_expanded, vec![editor_ptr]);

            let first_word = app.suggested_words.first().map(|w| w.word.clone()).unwrap();
            let _ = app.update(Message::InspectWord(first_word.clone()));
            assert_eq!(app.inspected_word.as_deref(), Some(first_word.as_str()));
            tree.diff(&app.view());
            let mut ptrs_inspect = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_inspect);
            assert_eq!(ptrs_inspect, vec![editor_ptr]);

            let _ = app.update(Message::ToggleDrawer(TopDrawer::Mesh));
            tree.diff(&app.view());
            let mut ptrs_drawer = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_drawer);
            assert_eq!(ptrs_drawer, vec![editor_ptr]);

            // 4. Evaluating when active weave transitions inspected_tree None -> Some & toggling inspector preserve editor state!
            app.active_weave_id = Some("workspace".to_string());
            let _ = app.update(Message::RunWord("1".to_string()));
            assert!(app.inspected_tree.is_some());
            tree.diff(&app.view());
            let mut ptrs_insp_tree = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_insp_tree);
            assert_eq!(
                ptrs_insp_tree,
                vec![editor_ptr],
                "opening workbench inspector pane after RunWord must NOT recreate TextEditor widget state"
            );

            let _ = app.update(Message::ToggleWorkbenchInspector);
            tree.diff(&app.view());
            let mut ptrs_toggle_insp = Vec::new();
            collect_editor_state_ptrs(&tree, editor_tag, &mut ptrs_toggle_insp);
            assert_eq!(
                ptrs_toggle_insp,
                vec![editor_ptr],
                "ToggleWorkbenchInspector must NOT recreate TextEditor widget state"
            );

            // Clicking same inspected word toggles it closed
            let _ = app.update(Message::InspectWord(first_word));
            assert_eq!(app.inspected_word, None);

            // MouseArea wrapping TextEditor captures ButtonPressed(Right) cleanly
            let bounds = Rectangle::new(Point::ORIGIN, Size::new(300.0, 120.0));
            let mut ma_el: iced::advanced::graphics::core::Element<'_, Message, Theme, ()> =
                mouse_area(Space::new(300, 120))
                    .on_right_press(Message::ToggleWordsExpanded)
                    .into();
            let mut ma_tree = Tree::new(&ma_el);
            let ma_node = iced::advanced::layout::Node::new(bounds.size());
            let mut msgs = Vec::new();
            let mut shell = iced::advanced::Shell::new(&mut msgs);
            let mut dummy_clip = iced::advanced::clipboard::Null;
            let status = ma_el.as_widget_mut().on_event(
                &mut ma_tree,
                Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)),
                iced::advanced::Layout::new(&ma_node),
                mouse::Cursor::Available(Point::new(50.0, 50.0)),
                &(),
                &mut dummy_clip,
                &mut shell,
                &bounds,
            );
            assert_eq!(status, iced::event::Status::Captured);
            assert!(matches!(msgs.as_slice(), [Message::ToggleWordsExpanded]));
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn audio_player_single_lockout_speed_seek_and_no_auto_advance() {
        let mut player = AudioPlayer::new_simulated_for_test();
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.0).abs() < 0.01);

        // Speed can be cycled even while idle and sticks across subsequent clips
        player.cycle_speed();
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
        player.cycle_speed();
        assert!((player.playback_speed() - 2.0).abs() < 0.05);

        // Start clip A -> inherits sticky 2.0x speed
        player
            .play_or_toggle("clip_a".to_string(), vec![1, 2, 3], 4_000)
            .unwrap();
        assert!(player.is_active());
        let view_a = player.active_view().expect("clip_a active");
        assert_eq!(view_a.audio_id, "clip_a");
        assert!((view_a.speed - 2.0).abs() < 0.05);

        // Starting clip B enforces strict single-player lockout and keeps sticky 2.0x speed
        player
            .play_or_toggle("clip_b".to_string(), vec![4, 5, 6], 6_000)
            .unwrap();
        let view_b = player.active_view().expect("clip_b active");
        assert_eq!(view_b.audio_id, "clip_b");
        assert!(view_b.playing);
        assert!((view_b.speed - 2.0).abs() < 0.05);

        // Speed cycles live mid-playback 2x -> 1x -> 1.5x
        player.cycle_speed();
        assert!((player.playback_speed() - 1.0).abs() < 0.05);
        assert!((player.active_view().unwrap().speed - 1.0).abs() < 0.05);
        player.cycle_speed();
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
        assert!((player.active_view().unwrap().speed - 1.5).abs() < 0.05);

        // Seek to 50% (3_000 ms) preserves sticky speed
        player
            .seek_fraction("clip_b".to_string(), None, 6_000, 0.5)
            .unwrap();
        let after_seek = player.active_view().unwrap();
        assert_eq!(after_seek.position_ms, 3_000);
        assert!((after_seek.progress - 0.5).abs() < 0.02);
        assert!((after_seek.speed - 1.5).abs() < 0.05);

        // Advancing past EOF stops cleanly without auto-advancing, keeping sticky speed
        player.advance_for_test(std::time::Duration::from_millis(4_000));
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.5).abs() < 0.05);

        // Seeking into unloaded clip C inherits sticky 1.5x speed
        player
            .seek_fraction("clip_c".to_string(), Some(vec![7, 8, 9]), 2_000, 0.25)
            .unwrap();
        let view_c = player.active_view().expect("clip_c active");
        assert_eq!(view_c.audio_id, "clip_c");
        assert_eq!(view_c.position_ms, 500);
        assert!((view_c.speed - 1.5).abs() < 0.05);

        // Explicit stop preserves sticky speed
        player.stop();
        assert!(!player.is_active());
        assert!(player.active_view().is_none());
        assert!((player.playback_speed() - 1.5).abs() < 0.05);
    }

    #[test]
    fn doc_anchor_jump_finds_offset_through_modal_opaque_and_scrollable() {
        use iced::advanced::layout::Limits;
        use iced::advanced::widget::tree::Tree;
        use iced::Size;

        let scroll_id = DocScope::Reader.scrollable_id();
        let target_id = md_anchor_container_id(DocScope::Reader, "doc_anchor_test", 7);

        let el: iced::advanced::graphics::core::Element<'_, Message, Theme, ()> = stack![
            Space::new(400.0, 300.0),
            opaque(
                scrollable(
                    self::column![
                        Space::new(300.0, 600.0),
                        container(Space::new(300.0, 40.0)).id(target_id.clone()),
                        Space::new(300.0, 400.0),
                    ]
                    .width(Length::Fill),
                )
                .id(scroll_id.clone())
                .height(Length::Fixed(300.0)),
            ),
        ]
        .into();

        let mut tree = Tree::new(&el);
        let limits = Limits::new(Size::ZERO, Size::new(400.0, 300.0));
        let layout_node = el.as_widget().layout(&mut tree, &(), &limits);

        let mut op = FindDocAnchorOffset::new(scroll_id.clone().into(), target_id.into());
        el.as_widget().operate(
            &mut tree,
            iced::advanced::Layout::new(&layout_node),
            &(),
            &mut operation::black_box(&mut op),
        );

        let offset_y = match op.finish() {
            operation::Outcome::Some(Some(y)) => y,
            other => panic!("expected Some(Some(y)) anchor offset, got {:?}", other),
        };
        assert!(
            (offset_y - 592.0).abs() < 1.0,
            "expected anchor offset ~592.0 (600 - 8 margin), got {offset_y}"
        );

        let mut scroll_op = operation::scrollable::scroll_to::<()>(
            scroll_id.into(),
            scrollable::AbsoluteOffset { x: 0.0, y: offset_y },
        );
        el.as_widget().operate(
            &mut tree,
            iced::advanced::Layout::new(&layout_node),
            &(),
            &mut operation::black_box(&mut scroll_op),
        );

        // Exercise JumpToDocAnchor in SubverseDesktop::update for found & missing anchors
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_anchor_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _task_found = app.update(Message::UiTreeAction(UiAction::JumpToDocAnchor {
                scope: DocScope::Reader,
                doc_id: "doc_anchor_test".to_string(),
                anchor: "org74a729c".to_string(),
                target_block_idx: Some(7),
            }));
            assert_eq!(app.status_note, None);

            let _task_missing = app.update(Message::UiTreeAction(UiAction::JumpToDocAnchor {
                scope: DocScope::Reader,
                doc_id: "doc_anchor_test".to_string(),
                anchor: "missing-sec".to_string(),
                target_block_idx: None,
            }));
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("missing-sec"));
        });
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn desktop_document_composer_reader_voice_note_stack_and_responds_to_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_rich_test_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            // 1. Open Document Composer, test live Split Preview & save Document -> Stack (ToS)
            let _ = app.update(Message::OpenDocComposer);
            assert!(app.doc_composer.is_some());
            let _ = app.update(Message::DocComposerTitleChanged("Field Notes".to_string()));
            let _ = app.update(Message::DocComposerInsertSnippet(
                "# Field Notes\n\nCopy link [Site](https://example.org) and ![Track](https://evil.example/a.png)"
                    .to_string(),
            ));
            let _ = app.view();

            let _ = app.update(Message::SaveDocumentToStack);
            assert!(app.doc_composer.is_none());
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Document");

            // 2. Create "My Blog" stream + view-stream weave, drop Document into it, toggle Full Posts
            let _ = app.update(Message::RunWord(
                r#""My Blog" new-stream 👥 view-stream"#.to_string(),
            ));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            assert_eq!(app.stack.len(), 2);
            let _ = app.update(Message::MoveStackSlot { from: 1, to: 0 });
            let _ = app.update(Message::PutTosInto(1));
            assert_eq!(app.last_error, None);

            let blog_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "My Blog")
                .expect("My Blog weave")
                .weave_id
                .clone();
            for _ in 0..30 {
                if !app.node.weave_items(blog_wid.clone()).is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
            let _ = app.update(Message::SelectWeave(blog_wid.clone()));
            assert_eq!(app.weave_items.len(), 1);
            let _ = app.view();

            let _ = app.update(Message::ToggleWeaveDocExpand(blog_wid.clone()));
            assert!(app.expanded_doc_weaves.contains(&blog_wid));
            let _ = app.view();

            // 3. Open Document Reader modal & test copy-only external link action
            let doc_root = &app.weave_items[0].content.nodes[app.weave_items[0].content.root as usize];
            let (doc_id, doc_handle) = match &doc_root.kind {
                UiKind::Document { doc_id, .. } => (doc_id.clone(), doc_root.item_handle.clone()),
                other => panic!("expected Document in blog weave, got {other:?}"),
            };
            let _ = app.update(Message::UiTreeAction(UiAction::OpenDocumentReader {
                item_handle: doc_handle.clone(),
                doc_id: doc_id.clone(),
            }));
            assert!(app.doc_reader.is_some());
            let _ = app.view();

            let _ = app.update(Message::UiTreeAction(UiAction::CopyExternalUrl(
                "https://example.org".to_string(),
            )));
            assert!(app
                .status_note
                .as_deref()
                .unwrap_or("")
                .contains("clipboard"));

            // 4. Ingest synthetic voice note straight to ToS & send Stack #0 as response to Document
            let pcm: Vec<i16> = (0..4_000)
                .map(|i| ((i as f32 * 0.1).sin() * 8_000.0) as i16)
                .collect();
            assert!(app
                .node
                .ingest_voice_note_pcm("Reply Audio".to_string(), 16_000, pcm)
                .ok);
            app.refresh_stack_and_suggestions();
            assert_eq!(app.stack[0].type_name, "Audio");

            let _ = app.update(Message::UiTreeAction(UiAction::StartRespond {
                item_handle: doc_handle.expect("doc handle"),
                summary: "Field Notes".to_string(),
            }));
            assert!(app.response_draft.is_some());
            let stream_idx = app
                .response_draft
                .as_ref()
                .unwrap()
                .targets
                .iter()
                .position(|t| t.kind == "stack_stream")
                .expect("stack_stream response target");
            let _ = app.update(Message::SelectResponseTarget(stream_idx));
            let _ = app.view();
            let _ = app.update(Message::SubmitStackTosResponse);
            assert!(app.response_draft.is_none());
            assert_eq!(app.last_error, None);

            // 5. Open Relations modal and render cleanly
            let _ = app.update(Message::UiTreeAction(UiAction::OpenRelationsModal {
                target_id: doc_id,
                target_title: "Field Notes".to_string(),
            }));
            assert!(app.relations_modal.is_some());
            assert_eq!(app.relations_modal.as_ref().unwrap().view.responses.len(), 1);
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn shared_stream_capability_renders_plus_stack_and_taps_to_stack() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_stream_tap_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            let _ = app.update(Message::RunWord(r#""party" join-room"#.to_string()));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            let _ = app.update(Message::RunWord(r#""Alice Blog" new-stream"#.to_string()));
            assert_eq!(app.last_error, None);
            let send_res = app.node.send_stack_slot_to_weave(0, "party".to_string());
            assert!(
                send_res.ok,
                "send_stack_slot_to_weave failed: {:?}",
                send_res.error_message
            );
            app.refresh_stack_and_suggestions();
            assert!(app.stack.is_empty());

            let mut cap_handle: Option<String> = None;
            for _ in 0..30 {
                let items = app.node.weave_items("party".to_string());
                if let Some(last) = items.last() {
                    let t = &last.content;
                    if let UiKind::Message { content_node, .. } = &t.nodes[t.root as usize].kind {
                        let inner = &t.nodes[*content_node as usize];
                        if matches!(inner.kind, UiKind::StreamView { .. }) {
                            cap_handle = inner.item_handle.clone();
                            break;
                        }
                    }
                }
                tokio::time::sleep(std::time::Duration::from_millis(60)).await;
            }
            let handle = cap_handle.expect("StreamView node must carry item_handle");
            let _ = app.update(Message::SelectWeave("party".to_string()));
            let _ = app.view();

            let _ = app.update(Message::UiTreeAction(UiAction::TapHandle(handle)));
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "Stream");
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn dropped_ods_and_md_route_to_file_attachment_and_document() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_files_test_{ns}"));
        std::fs::create_dir_all(&tmp_dir).unwrap();
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let ods_path = tmp_dir.join("budget.ods");
        std::fs::write(&ods_path, b"PK\x03\x04desktop-ods-test").unwrap();

        let md_path = tmp_dir.join("notes.md");
        std::fs::write(&md_path, b"# Notes Heading\n\nBody text.\n").unwrap();

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            let _ = app.update(Message::ImageFileDropped(ods_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 1);
            assert_eq!(app.stack[0].type_name, "File");
            let tree = app.inspected_tree.as_ref().expect("inspect budget.ods");
            assert!(matches!(
                tree.nodes[tree.root as usize].kind,
                UiKind::FileAttachment {
                    ref filename,
                    open_blocked: false,
                    ..
                } if filename == "budget.ods"
            ));
            let _ = app.view();

            let _ = app.update(Message::ImageFileDropped(md_path.clone()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.stack.len(), 2);
            assert_eq!(app.stack[0].type_name, "Document");
            let doc_tree = app.inspected_tree.as_ref().expect("inspect notes.md");
            assert!(matches!(
                doc_tree.nodes[doc_tree.root as usize].kind,
                UiKind::Document { ref title, .. } if title == "Notes Heading"
            ));
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn starter_weaves_and_lifecycle_ui_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_lifecycle_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();

            assert!(app.weaves.is_empty());
            assert!(!app.starter_weaves.is_empty());
            assert!(!app.show_starter_weaves);

            // Toggle Starter Weaves catalog open and install Blog Posts.
            let _ = app.update(Message::ToggleStarterWeaves);
            assert!(app.show_starter_weaves);
            let _ = app.view();

            let _ = app.update(Message::EnableBatteryWeave("blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.active_weave_id.as_deref(), Some("battery_blog_posts"));
            let w = app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .expect("battery_blog_posts added");
            assert!(w.is_running);
            assert!(w.is_deletable);
            assert!(!w.is_hidden);
            assert!(app
                .starter_weaves
                .iter()
                .any(|s| s.battery_id == "blog_posts" && s.installed));
            let _ = app.view();

            // Hide weave: moves to hidden section while keeping it running.
            let _ = app.update(Message::SetWeaveHidden(
                "battery_blog_posts".to_string(),
                true,
            ));
            assert_eq!(app.last_error, None);
            let w_hidden = app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap();
            assert!(w_hidden.is_hidden);
            assert!(w_hidden.is_running);
            let _ = app.update(Message::ToggleHiddenWeaves);
            assert!(app.show_hidden_weaves);
            let _ = app.view();

            let _ = app.update(Message::SetWeaveHidden(
                "battery_blog_posts".to_string(),
                false,
            ));
            assert!(!app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap()
                .is_hidden);

            // Halt via REPL `weave-task halt` -> `!is_running`, then restart via UI `ResumeWeave`.
            let _ = app.update(Message::RunWord(
                r#""battery_blog_posts" weave-task halt"#.to_string(),
            ));
            assert_eq!(app.last_error, None);
            let _ = app.update(Message::DropStackSlot(0));
            assert!(!app
                .weaves
                .iter()
                .find(|w| w.weave_id == "battery_blog_posts")
                .unwrap()
                .is_running);
            let _ = app.view();

            let _ = app.update(Message::ResumeWeave("battery_blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert!(
                app.weaves
                    .iter()
                    .find(|w| w.weave_id == "battery_blog_posts")
                    .unwrap()
                    .is_running
            );

            // Two-step Delete confirmation: request -> cancel preserves; request -> confirm deletes.
            let _ = app.update(Message::RequestDeleteWeave("battery_blog_posts".to_string()));
            assert_eq!(
                app.confirm_delete_weave.as_deref(),
                Some("battery_blog_posts")
            );
            let _ = app.view();
            let _ = app.update(Message::CancelDeleteWeave);
            assert_eq!(app.confirm_delete_weave, None);
            assert!(app
                .weaves
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"));

            let _ = app.update(Message::RequestDeleteWeave("battery_blog_posts".to_string()));
            let _ = app.update(Message::ConfirmDeleteWeave("battery_blog_posts".to_string()));
            assert_eq!(app.last_error, None);
            assert_eq!(app.confirm_delete_weave, None);
            assert_eq!(app.active_weave_id, None);
            assert!(!app
                .weaves
                .iter()
                .any(|w| w.weave_id == "battery_blog_posts"));
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn id_badge_click_long_press_cancel_and_right_click_behave_cleanly() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_id_badge_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let sample_id = "sv_root_k9XmP2qR7vL4nW8yB3jT6cF1dH5zA0eN".to_string();

            // 1. Short click copies without opening peek modal
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Subverse Root ID".to_string(),
                raw_id: sample_id.clone(),
                show_portrait: true,
            }));
            assert!(app.active_id_press.is_some());
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressRelease));
            assert!(app.active_id_press.is_none());
            assert_eq!(app.peek_id, None);
            assert_eq!(
                app.status_note.as_deref(),
                Some("✓ Copied Subverse Root ID")
            );
            assert_eq!(
                app.copy_toast.as_ref().map(|(_, s)| s.as_str()),
                Some("✓ Copied Subverse Root ID")
            );
            let _ = app.view();

            let toast_seq = app.copy_toast.as_ref().unwrap().0;
            let _ = app.update(Message::ClearCopyToast(toast_seq));
            assert_eq!(app.copy_toast, None);

            // 2. Long press opens peek modal, subsequent PressRelease does not dismiss or overwrite
            app.status_note = None;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Subverse Root ID".to_string(),
                raw_id: sample_id.clone(),
                show_portrait: true,
            }));
            let press_seq = app.id_press_seq;
            let _ = app.update(Message::IdBadgeLongPressFired(press_seq));
            assert!(app.active_id_press.is_none());
            assert_eq!(
                app.peek_id,
                Some(PeekIdState {
                    label: "Subverse Root ID".to_string(),
                    raw_id: sample_id.clone(),
                    show_portrait: true,
                })
            );
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressRelease));
            assert!(app.peek_id.is_some());
            assert_eq!(app.status_note, None);
            let _ = app.view();

            // Copy from peek modal and close via Esc (CloseLightbox)
            let _ = app.update(Message::CopyPeekId);
            assert_eq!(
                app.status_note.as_deref(),
                Some("✓ Copied Subverse Root ID")
            );
            let _ = app.update(Message::CloseLightbox);
            assert_eq!(app.peek_id, None);

            // 3. Drag-off cancel suppresses both copy and long press
            app.status_note = None;
            app.copy_toast = None;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressStart {
                label: "Stream ID".to_string(),
                raw_id: "stream_abc123".to_string(),
                show_portrait: false,
            }));
            let canceled_seq = app.id_press_seq;
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::PressCancel));
            assert!(app.active_id_press.is_none());
            let _ = app.update(Message::IdBadgeLongPressFired(canceled_seq));
            assert_eq!(app.peek_id, None);
            assert_eq!(app.status_note, None);

            // 4. Right-click opens peek modal immediately and ClosePeekId dismisses it
            let _ = app.update(Message::IdBadge(visual_hash::IdBadgeAction::RightClick {
                label: "Local PeerId".to_string(),
                raw_id: "12D3KooWR8qM4nP7xT2vL".to_string(),
                show_portrait: false,
            }));
            assert_eq!(
                app.peek_id,
                Some(PeekIdState {
                    label: "Local PeerId".to_string(),
                    raw_id: "12D3KooWR8qM4nP7xT2vL".to_string(),
                    show_portrait: false,
                })
            );
            let _ = app.view();
            let _ = app.update(Message::ClosePeekId);
            assert_eq!(app.peek_id, None);
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn broker_intro_modal_and_clickable_notification_flow() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_broker_ui_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let _ = app.update(Message::RunWord(r#""room1" join-room"#.to_string()));
            let room_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "room1" || w.weave_id.contains("room1"))
                .map(|w| w.weave_id.clone())
                .unwrap_or_else(|| "room1".to_string());

            // 1. OpenBrokerIntroModal with preselect sets party_a_address cleanly and clears party_b if same
            let _ = app.update(Message::OpenBrokerIntroModal(Some("addr_alice".to_string())));
            assert!(app.onboarding.broker_intro.open);
            assert_eq!(
                app.onboarding.broker_intro.party_a_address.as_deref(),
                Some("addr_alice")
            );
            let _ = app.update(Message::Onboarding(OnboardingAction::BrokerSelectPartyB(
                "addr_bob".to_string(),
            )));
            assert_eq!(
                app.onboarding.broker_intro.party_b_address.as_deref(),
                Some("addr_bob")
            );
            let _ = app.update(Message::Onboarding(OnboardingAction::BrokerSelectPartyA(
                "addr_bob".to_string(),
            )));
            assert_eq!(
                app.onboarding.broker_intro.party_a_address.as_deref(),
                Some("addr_bob")
            );
            assert_eq!(app.onboarding.broker_intro.party_b_address, None);
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseBrokerIntroModal));
            assert!(!app.onboarding.broker_intro.open);

            // 2. NodeEvent::Notify sets active_notification and OpenNotificationWeave selects + clears
            let _ = app.update(Message::NodeEvent(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: room_wid.clone(),
                    weave_title: "room1".to_string(),
                    avatar_glyph: "💬".to_string(),
                    category: subverse_core::WeaveCategory::Group,
                    sender_name: Some("Alice".to_string()),
                    title: "Alice".to_string(),
                    body: "🔗 Alice wants to introduce you to Carol".to_string(),
                    urgent: false,
                    timestamp_ms: 1,
                },
            }));
            assert!(app.active_notification.is_some());
            let _ = app.view();
            let _ = app.update(Message::OpenNotificationWeave(room_wid.clone()));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(app.active_notification.is_none());

            // 3. DismissNotification clears active_notification without navigating
            let _ = app.update(Message::FocusWorkbench);
            let _ = app.update(Message::NodeEvent(NodeEvent::Notify {
                notification: NotificationPayload {
                    weave_id: room_wid.clone(),
                    weave_title: "room1".to_string(),
                    avatar_glyph: "💬".to_string(),
                    category: subverse_core::WeaveCategory::Group,
                    sender_name: None,
                    title: "Notice".to_string(),
                    body: "Hello".to_string(),
                    urgent: false,
                    timestamp_ms: 2,
                },
            }));
            assert!(app.active_notification.is_some());
            let _ = app.update(Message::DismissNotification);
            assert!(app.active_notification.is_none());

            // 4. UiAction::OpenWeave navigates to target weave
            let _ = app.update(Message::UiTreeAction(UiAction::OpenWeave(room_wid.clone())));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }

    #[test]
    fn multi_persona_desktop_switcher_write_lock_and_global_stack() {
        let _env_guard = TEST_ENV_LOCK.lock().unwrap();
        let ns = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let tmp_dir = std::env::temp_dir().join(format!("subverse_desktop_personas_ui_{ns}"));
        std::env::set_var("SUBVERSE_DATA_DIR", &tmp_dir);

        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let (mut app, _task) = SubverseDesktop::boot();
            let primary_root = app.active_persona.root_address.clone();

            // 1. Push global item on ToS and create Primary-owned room weave
            let _ = app.update(Message::RunWord(r#""global_item""#.to_string()));
            assert_eq!(app.stack.len(), 1);
            let _ = app.update(Message::RunWord(r#""room_alpha" join-room 🗑️"#.to_string()));
            let room_wid = app
                .weaves
                .iter()
                .find(|w| w.title == "room_alpha" || w.weave_id.contains("room_alpha"))
                .expect("room_alpha weave")
                .weave_id
                .clone();
            let _ = app.update(Message::SelectWeave(room_wid.clone()));
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| s.writable_by_active),
                "Primary-owned room_alpha should be writable initially"
            );

            // 2. Create named persona "Work" via drawer UI messages while preserving Single Global Stack
            let _ = app.update(Message::ToggleDrawer(TopDrawer::Identity));
            assert_eq!(app.open_drawer, Some(TopDrawer::Identity));
            let _ = app.update(Message::ToggleNewPersonaForm);
            let _ = app.update(Message::NewPersonaGlyphChanged("💼".to_string()));
            let _ = app.update(Message::NewPersonaNameChanged("Work".to_string()));
            let _ = app.update(Message::CreateNamedPersonaSubmit);
            assert_eq!(app.active_persona.display_name, "Work");
            assert!(
                !app.stack.is_empty() && app.stack[0].summary.contains("global_item"),
                "Single Global Stack must be preserved when minting/switching personas"
            );

            // 3. room_alpha remains selected cleanly, but is read-only locked while acting as "Work"
            assert_eq!(app.active_weave_id.as_deref(), Some(room_wid.as_str()));
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| !s.writable_by_active),
                "Primary-owned room_alpha must become read-only while manually acting as Work"
            );
            let _ = app.view();

            let before_count = app.weave_items.len();
            let _ = app.update(Message::InputDraftChanged("blocked draft".to_string()));
            let _ = app.update(Message::SendToWeave);
            assert!(
                app.last_error.as_ref().is_some_and(|e| e.contains("Read-only")),
                "SendToWeave while acting as non-owner should set clear Read-only error, got {:?}",
                app.last_error
            );
            assert_eq!(app.weave_items.len(), before_count);

            // 4. Selecting room_alpha again auto-switches Acting-As back to Primary & restores writes
            let _ = app.update(Message::SelectWeave(room_wid.clone()));
            assert_eq!(app.active_persona.root_address, primary_root);
            assert!(
                app.active_weave_persona_status
                    .as_ref()
                    .is_some_and(|s| s.writable_by_active)
            );
            assert!(
                !app.stack.is_empty() && app.stack[0].summary.contains("global_item"),
                "Global Stack must still remain intact after weave auto-switch"
            );

            // 5. Lazy anonymous persona minting & QR Introduce modal picker
            let _ = app.update(Message::CreateAnonymousPersona);
            assert!(app.active_persona.is_anonymous);
            assert!(!app.active_persona.root_published);
            let _ = app.update(Message::OpenIntroduceModal);
            assert!(app.onboarding.qr_modal_open);
            let _ = app.update(Message::Onboarding(OnboardingAction::QrSelectFreshAnon));
            let _ = app.view();
            let _ = app.update(Message::Onboarding(OnboardingAction::CloseQrModal));
            assert!(!app.onboarding.qr_modal_open);

            // Render manual switch chip path back to Primary
            let _ = app.update(Message::SwitchActivePersona(primary_root.clone()));
            assert_eq!(app.active_persona.root_address, primary_root);
            let _ = app.view();
        });

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
