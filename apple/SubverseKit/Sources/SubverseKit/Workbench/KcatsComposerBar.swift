import PhotosUI
import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Unified Chat / `kcats` REPL Composer Bar with:
/// - Live `VoiceRecordingBannerView` + `+` Media/Document/File menu & Voice Note mic button
/// - Live `KcatsCompletionsStrip` + `Tab` / `Shift+Tab` completion cycling
/// - `[spec]`-driven `WordPaletteView` (when in REPL mode)
/// - Hardware keyboard IDE shortcuts (`Return` send/eval, `Shift+Return` newline, `↑/↓` history, `[` / `"` auto-pairing, `Esc` dismiss)
/// - Quick delimiter buttons (`[]`, `""`), Command History sheet trigger, and `?` Help trigger
public struct KcatsComposerBar: View {
    @Bindable var runtime: SubverseRuntime
    public let weave: WeaveSummary
    @Binding public var replMode: Bool
    @Binding public var draft: String
    public let onOpenHistory: () -> Void
    public let onOpenHelp: () -> Void
    public let onOpenDocComposer: () -> Void
    public let onOpenFileImporter: () -> Void

    @FocusState private var isFocused: Bool
    @State private var selectedCompletionIndex: Int = 0
    @State private var historyCursor: Int?
    @State private var savedPreHistoryDraft: String = ""
    @State private var inspectedCompletion: InspectedWordInfo?
    @State private var selectedPhotosItem: PhotosPickerItem?
    @State private var showPhotosPicker: Bool = false

    public init(
        runtime: SubverseRuntime,
        weave: WeaveSummary,
        replMode: Binding<Bool>,
        draft: Binding<String>,
        onOpenHistory: @escaping () -> Void,
        onOpenHelp: @escaping () -> Void,
        onOpenDocComposer: @escaping () -> Void = {},
        onOpenFileImporter: @escaping () -> Void = {}
    ) {
        self.runtime = runtime
        self.weave = weave
        self._replMode = replMode
        self._draft = draft
        self.onOpenHistory = onOpenHistory
        self.onOpenHelp = onOpenHelp
        self.onOpenDocComposer = onOpenDocComposer
        self.onOpenFileImporter = onOpenFileImporter
    }

    private var isWorkspace: Bool { weave.category == .workspace }
    private var inRepl: Bool {
        KcatsDraftScanner.shouldShowKcatsWordHints(
            isWorkspace: isWorkspace,
            hasLocalInput: weave.hasLocalInput,
            isReplMode: replMode
        )
    }

    public var body: some View {
        let canDirectSend = !isWorkspace && weave.hasLocalInput && !replMode

        VStack(spacing: 0) {
            if runtime.voiceRecorder.isRecording {
                VoiceRecordingBannerView(
                    elapsedMs: runtime.voiceRecorder.elapsedMs,
                    liveBars: runtime.voiceRecorder.liveBars,
                    canSendDirectlyToWeave: !isWorkspace && weave.hasLocalInput,
                    onCancel: { runtime.cancelVoiceRecording() },
                    onSaveToStack: { runtime.finishVoiceRecording(sendToWeaveId: nil) },
                    onSendToWeave: { runtime.finishVoiceRecording(sendToWeaveId: weave.weaveId) }
                )
                Divider()
            }

            if let inspected = inspectedCompletion {
                WordInspectorCard(
                    info: inspected,
                    draftIsEmpty: draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    onTapWord: { word in
                        acceptCompletion(word)
                        inspectedCompletion = nil
                    },
                    onRunSnippet: { code in
                        runtime.evalSmokeKcats(code, weaveId: weave.weaveId)
                        inspectedCompletion = nil
                    },
                    onClose: { inspectedCompletion = nil }
                )
                .padding(.horizontal, 12)
                .padding(.top, 6)
            }

            if inRepl && !runtime.wordCompletions.isEmpty {
                completionsStrip
            }

            if inRepl {
                WordPaletteView(
                    runtime: runtime,
                    draftIsEmpty: draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
                    onTapWord: { word in
                        if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                            runtime.evalSmokeKcats(word, weaveId: weave.weaveId)
                        } else {
                            draft = KcatsDraftScanner.insertWord(into: draft, word: word)
                            runtime.updateDraftIntelligence(draft: draft, weaveId: weave.weaveId)
                        }
                    },
                    onRunSnippet: { code in
                        runtime.evalSmokeKcats(code, weaveId: weave.weaveId)
                    }
                )
            }

            HStack(alignment: .bottom, spacing: 8) {
                Menu {
                    Button {
                        showPhotosPicker = true
                    } label: {
                        Label("Photo Library…", systemImage: "photo.on.rectangle")
                    }
                    Button {
                        onOpenFileImporter()
                    } label: {
                        Label("Attach File (.md, .vcf, .ics, any)…", systemImage: "paperclip")
                    }
                    Button {
                        onOpenDocComposer()
                    } label: {
                        Label("New Markdown Document…", systemImage: "doc.richtext")
                    }
                    Divider()
                    Button {
                        runtime.startVoiceRecording()
                    } label: {
                        Label("Record Voice Note", systemImage: "waveform.and.mic")
                    }
                } label: {
                    Image(systemName: "plus.circle.fill")
                        .font(.title3)
                }
                .buttonStyle(.borderless)
                .help("Attach Photo, File, Markdown Document, or Voice Note")

                if !isWorkspace && weave.hasLocalInput {
                    Button {
                        replMode.toggle()
                        if replMode {
                            runtime.updateDraftIntelligence(draft: draft, weaveId: weave.weaveId)
                        }
                    } label: {
                        Image(systemName: replMode ? "terminal.fill" : "bubble.left.fill")
                    }
                    .buttonStyle(.bordered)
                    .help(replMode ? "Switch to Chat mode (💬)" : "Switch to kcats REPL (>_)")
                }

                if inRepl {
                    Menu {
                        Button("Insert [ … ] Program / List") {
                            appendDelimiterPair(open: "[", close: "]")
                        }
                        Button("Insert \" … \" String") {
                            appendDelimiterPair(open: "\"", close: "\"")
                        }
                        Divider()
                        Button {
                            onOpenHistory()
                        } label: {
                            Label("Command History", systemImage: "clock.arrow.circlepath")
                        }
                        Button {
                            onOpenHelp()
                        } label: {
                            Label("kcats REPL Help", systemImage: "questionmark.circle")
                        }
                    } label: {
                        Image(systemName: "curlybraces.square")
                    }
                    .buttonStyle(.bordered)
                    .help("Delimiters, History & REPL Help")
                }

                TextField(
                    inRepl ? "kcats expression…" : "Message \(weave.title)…",
                    text: $draft,
                    axis: .vertical
                )
                .focused($isFocused)
                .font(inRepl ? .body.monospaced() : .body)
                .textFieldStyle(.roundedBorder)
                .lineLimit(1...6)
                #if os(iOS)
                .textInputAutocapitalization(inRepl ? .never : .sentences)
                #endif
                .autocorrectionDisabled(inRepl)
                .onChange(of: draft) { oldValue, newValue in
                    selectedCompletionIndex = 0
                    if inRepl {
                        handleAutoPairIfNeeded(oldValue: oldValue, newValue: newValue)
                        runtime.updateDraftIntelligence(draft: draft, weaveId: weave.weaveId)
                    }
                }
                .onKeyPress(phases: .down) { keyPress in
                    handleKeyPress(keyPress)
                }
                .onSubmit {
                    submit()
                }

                if inRepl {
                    Button(action: onOpenHistory) {
                        Image(systemName: "clock.arrow.circlepath")
                    }
                    .buttonStyle(.borderless)
                    .help("Command History (↑/↓)")

                    Button(action: onOpenHelp) {
                        Image(systemName: "questionmark.circle")
                    }
                    .buttonStyle(.borderless)
                    .help("kcats REPL Help")
                }

                if draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty && !runtime.voiceRecorder.isRecording {
                    Button {
                        runtime.startVoiceRecording()
                    } label: {
                        Image(systemName: "mic.circle.fill")
                            .font(.title2)
                    }
                    .buttonStyle(.borderless)
                    .help("Record Voice Note (16 kHz mono FLAC)")
                } else {
                    Button(action: submit) {
                        Image(systemName: inRepl ? "play.circle.fill" : "arrow.up.circle.fill")
                            .font(.title2)
                    }
                    .buttonStyle(.borderless)
                    .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .padding(.horizontal, 12)
            .padding(.vertical, 9)
        }
        .background(.bar)
        .photosPicker(isPresented: $showPhotosPicker, selection: $selectedPhotosItem, matching: .images)
        .onChange(of: selectedPhotosItem) { _, item in
            guard let item else { return }
            let sendTarget: String? = canDirectSend ? weave.weaveId : nil
            Task {
                if let rawData = try? await item.loadTransferable(type: Data.self) {
                    let ext = item.supportedContentTypes.first?.preferredFilenameExtension ?? "jpg"
                    runtime.ingestExternalData(
                        filename: "photo.\(ext)",
                        mimeHint: item.supportedContentTypes.first?.preferredMIMEType,
                        data: rawData,
                        sendToWeaveId: sendTarget
                    )
                }
                selectedPhotosItem = nil
            }
        }
    }

    // MARK: - Live Completions Strip

    private var completionsStrip: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(Array(runtime.wordCompletions.enumerated()), id: \.offset) { idx, comp in
                    let isSelected = idx == selectedCompletionIndex
                    HStack(spacing: 5) {
                        Text(comp.word)
                            .font(.caption.monospaced().bold())
                        if let alias = comp.matchedAlias, !alias.isEmpty, alias != comp.word {
                            Text(alias)
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        if !comp.specSummary.isEmpty {
                            Text(comp.specSummary)
                                .font(.caption2.monospaced())
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        Button {
                            inspectedCompletion = InspectedWordInfo(from: comp)
                        } label: {
                            Image(systemName: "info.circle")
                                .font(.caption2)
                                .foregroundStyle(.secondary)
                        }
                        .buttonStyle(.plain)
                    }
                    .padding(.horizontal, 9)
                    .padding(.vertical, 5)
                    .background(
                        isSelected
                            ? Color.accentColor.opacity(0.24)
                            : (comp.fitsStack ? Color.green.opacity(0.14) : Color.secondary.opacity(0.12)),
                        in: Capsule()
                    )
                    .overlay(
                        Capsule()
                            .strokeBorder(isSelected ? Color.accentColor : Color.clear, lineWidth: 1.2)
                    )
                    .contentShape(Capsule())
                    .onTapGesture {
                        acceptCompletion(comp.word)
                    }
                }
            }
            .padding(.horizontal, 12)
            .padding(.top, 6)
            .padding(.bottom, 2)
        }
    }

    // MARK: - Keyboard IDE Ergonomics

    private func handleKeyPress(_ keyPress: KeyPress) -> KeyPress.Result {
        // Return vs Shift+Return
        if keyPress.key == .return {
            if keyPress.modifiers.contains(.shift) {
                draft.append("\n")
                return .handled
            }
            submit()
            return .handled
        }

        guard inRepl else { return .ignored }

        // Tab / Shift+Tab cycles or accepts completions
        if keyPress.key == .tab {
            guard !runtime.wordCompletions.isEmpty else { return .ignored }
            if runtime.wordCompletions.count == 1 {
                acceptCompletion(runtime.wordCompletions[0].word)
            } else if keyPress.modifiers.contains(.shift) {
                selectedCompletionIndex = (selectedCompletionIndex - 1 + runtime.wordCompletions.count) % runtime.wordCompletions.count
            } else {
                // First Tab on highlighted item accepts if Option isn't held and user only wants quick complete;
                // cycling with Tab updates preview selection, Enter/Click or single-item Tab accepts.
                acceptCompletion(runtime.wordCompletions[selectedCompletionIndex].word)
            }
            return .handled
        }

        // Escape dismisses inspector or completions
        if keyPress.key == .escape {
            if inspectedCompletion != nil {
                inspectedCompletion = nil
                return .handled
            }
            return .ignored
        }

        // Up / Down history navigation when single-line draft
        if keyPress.key == .upArrow && !draft.contains("\n") {
            navigateHistory(older: true)
            return .handled
        }
        if keyPress.key == .downArrow && !draft.contains("\n") && historyCursor != nil {
            navigateHistory(older: false)
            return .handled
        }

        return .ignored
    }

    private func handleAutoPairIfNeeded(oldValue: String, newValue: String) {
        // Only auto-pair when a single trailing `[` was just typed outside a string/comment.
        guard newValue.count == oldValue.count + 1,
              newValue.hasPrefix(oldValue),
              let typed = newValue.last
        else { return }

        let before = KcatsDraftScanner.scan(draftBeforeCursor: oldValue)
        guard !before.inString, !before.inComment else { return }

        if typed == "[" {
            draft = newValue + "]"
        }
    }

    private func appendDelimiterPair(open: String, close: String) {
        let needsSpace = !draft.isEmpty && !(draft.last?.isWhitespace ?? true) && draft.last != "["
        draft += (needsSpace ? " " : "") + open + close
        if inRepl {
            runtime.updateDraftIntelligence(draft: draft, weaveId: weave.weaveId)
        }
    }

    private func acceptCompletion(_ word: String) {
        draft = KcatsDraftScanner.applyCompletion(to: draft, replacementWord: word)
        selectedCompletionIndex = 0
        runtime.updateDraftIntelligence(draft: draft, weaveId: weave.weaveId)
    }

    private func navigateHistory(older: Bool) {
        let entries = runtime.commandHistory
        guard !entries.isEmpty else { return }
        if older {
            if let cur = historyCursor {
                let next = max(0, cur - 1)
                historyCursor = next
                draft = entries[next].kcatsSource
            } else {
                savedPreHistoryDraft = draft
                let last = entries.count - 1
                historyCursor = last
                draft = entries[last].kcatsSource
            }
        } else if let cur = historyCursor {
            if cur + 1 < entries.count {
                let next = cur + 1
                historyCursor = next
                draft = entries[next].kcatsSource
            } else {
                historyCursor = nil
                draft = savedPreHistoryDraft
            }
        }
    }

    private func submit() {
        let trimmed = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        draft = ""
        historyCursor = nil
        inspectedCompletion = nil
        if inRepl {
            runtime.evalSmokeKcats(trimmed, weaveId: weave.weaveId)
        } else {
            runtime.sendTextToSelectedWeave(trimmed)
        }
    }
}
