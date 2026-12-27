import SwiftUI
@preconcurrency import SubverseCoreFFI

/// Unified representation of an inspected `kcats` word (from either a `SuggestedWord` or a `WordCompletion`).
public struct InspectedWordInfo: Identifiable, Equatable {
    public var id: String { "\(module)::\(word)" }
    public let word: String
    public let matchedAlias: String?
    public let module: String
    public let specSummary: String
    public let doc: String?
    public let isPeerWord: Bool
    public let slotChecks: [SpecSlotCheck]
    public let examples: [WordExample]
    public let bridges: [StackBridge]

    public init(from suggested: SuggestedWord) {
        self.word = suggested.word
        self.matchedAlias = suggested.label == suggested.word ? nil : suggested.label
        self.module = suggested.module
        self.specSummary = suggested.specSummary
        self.doc = suggested.doc
        self.isPeerWord = suggested.isPeerWord
        self.slotChecks = suggested.slotChecks
        self.examples = suggested.examples
        self.bridges = []
    }

    public init(from completion: WordCompletion) {
        self.word = completion.word
        self.matchedAlias = completion.matchedAlias
        self.module = completion.module
        self.specSummary = completion.specSummary
        self.doc = completion.doc
        self.isPeerWord = false
        self.slotChecks = completion.slotChecks
        self.examples = completion.examples
        self.bridges = completion.bridges
    }
}

/// `[spec]`-driven Suggested Word Bar + expandable Module-Filtered Word Palette + Hover Tooltips + Word Inspector.
public struct WordPaletteView: View {
    @Bindable var runtime: SubverseRuntime
    public let draftIsEmpty: Bool
    public let onTapWord: (String) -> Void
    public let onRunSnippet: (String) -> Void

    @State private var expandedPalette: Bool = false
    @State private var selectedModule: String?
    @State private var inspectedWord: InspectedWordInfo?

    public init(
        runtime: SubverseRuntime,
        draftIsEmpty: Bool,
        onTapWord: @escaping (String) -> Void,
        onRunSnippet: @escaping (String) -> Void
    ) {
        self.runtime = runtime
        self.draftIsEmpty = draftIsEmpty
        self.onTapWord = onTapWord
        self.onRunSnippet = onRunSnippet
    }

    private var filteredWords: [SuggestedWord] {
        guard let mod = selectedModule else { return runtime.wordSuggestions }
        return runtime.wordSuggestions.filter { $0.module == mod }
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            if let inspected = inspectedWord {
                WordInspectorCard(
                    info: inspected,
                    draftIsEmpty: draftIsEmpty,
                    onTapWord: { w in
                        onTapWord(w)
                        inspectedWord = nil
                    },
                    onRunSnippet: { code in
                        onRunSnippet(code)
                        inspectedWord = nil
                    },
                    onClose: { inspectedWord = nil }
                )
                .padding(.horizontal, 12)
                .padding(.top, 4)
            }

            if !runtime.draftProjectedTypes.isEmpty && !draftIsEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        Text("Projected ToS:")
                            .font(.caption2.weight(.semibold))
                            .foregroundStyle(.secondary)
                        ForEach(Array(runtime.draftProjectedTypes.prefix(6).enumerated()), id: \.offset) { _, t in
                            Text(t)
                                .font(.caption2.monospaced())
                                .padding(.horizontal, 6)
                                .padding(.vertical, 2)
                                .background(.quaternary.opacity(0.5), in: Capsule())
                        }
                    }
                    .padding(.horizontal, 12)
                }
            }

            if !runtime.wordSuggestions.isEmpty {
                HStack(spacing: 6) {
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 6) {
                            ForEach(Array((expandedPalette ? filteredWords : Array(runtime.wordSuggestions.prefix(14))).enumerated()), id: \.offset) { _, word in
                                SuggestedWordChipView(
                                    word: word,
                                    onTap: { onTapWord(word.word) },
                                    onInspect: { inspectedWord = InspectedWordInfo(from: word) }
                                )
                            }
                        }
                        .padding(.leading, 12)
                        .padding(.trailing, 4)
                    }

                    Button {
                        withAnimation(.easeInOut(duration: 0.15)) {
                            expandedPalette.toggle()
                        }
                    } label: {
                        Image(systemName: expandedPalette ? "chevron.down.circle.fill" : "ellipsis.circle")
                            .font(.callout)
                    }
                    .buttonStyle(.borderless)
                    .padding(.trailing, 10)
                    .help(expandedPalette ? "Collapse word palette" : "Browse words by module")
                }
            }

            if expandedPalette && !runtime.wordModules.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        moduleChip(title: "All", count: UInt32(runtime.wordSuggestions.count), isSelected: selectedModule == nil) {
                            selectedModule = nil
                        }
                        ForEach(runtime.wordModules, id: \.module) { m in
                            moduleChip(title: m.module, count: m.count, isSelected: selectedModule == m.module) {
                                selectedModule = (selectedModule == m.module) ? nil : m.module
                            }
                        }
                    }
                    .padding(.horizontal, 12)
                }

                LazyVGrid(columns: [GridItem(.adaptive(minimum: 110), spacing: 6)], alignment: .leading, spacing: 6) {
                    ForEach(Array(filteredWords.prefix(48).enumerated()), id: \.offset) { _, word in
                        SuggestedWordChipView(
                            word: word,
                            onTap: { onTapWord(word.word) },
                            onInspect: { inspectedWord = InspectedWordInfo(from: word) }
                        )
                    }
                }
                .padding(.horizontal, 12)
                .padding(.bottom, 4)
            }
        }
        .padding(.vertical, 4)
    }

    private func moduleChip(title: String, count: UInt32, isSelected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text("\(title) (\(count))")
                .font(.caption2.weight(isSelected ? .semibold : .regular))
                .padding(.horizontal, 8)
                .padding(.vertical, 4)
                .background(isSelected ? Color.accentColor.opacity(0.22) : Color.secondary.opacity(0.12), in: Capsule())
                .overlay(
                    Capsule()
                        .strokeBorder(isSelected ? Color.accentColor : Color.clear, lineWidth: 1)
                )
        }
        .buttonStyle(.plain)
    }
}

private struct SuggestedWordChipView: View {
    let word: SuggestedWord
    let onTap: () -> Void
    let onInspect: () -> Void

    @State private var isHovering: Bool = false

    var body: some View {
        HStack(spacing: 4) {
            if word.isPeerWord {
                Image(systemName: "sparkles")
                    .font(.caption2)
                    .foregroundStyle(.purple)
            }
            Text(word.word)
                .font(.caption.monospaced().weight(word.isPrimary ? .semibold : .regular))
            if word.label != word.word && !word.label.isEmpty {
                Text(word.label)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
        }
        .padding(.horizontal, 9)
        .padding(.vertical, 5)
        .background(
            word.isPeerWord
                ? Color.purple.opacity(0.15)
                : (word.isPrimary ? Color.accentColor.opacity(0.16) : Color.secondary.opacity(0.12)),
            in: Capsule()
        )
        .overlay(
            Capsule()
                .strokeBorder(
                    word.isPeerWord ? Color.purple.opacity(0.55) : (word.isPrimary ? Color.accentColor.opacity(0.4) : Color.clear),
                    lineWidth: 1
                )
        )
        .contentShape(Capsule())
        .onTapGesture(perform: onTap)
        .onLongPressGesture(minimumDuration: 0.35, perform: onInspect)
        .contextMenu {
            Button(action: onTap) {
                Label("Use Word (\(word.word))", systemImage: "play")
            }
            Button(action: onInspect) {
                Label("Inspect Spec & Examples", systemImage: "info.circle")
            }
        }
        #if os(macOS)
        .onHover { hovering in
            isHovering = hovering
        }
        .popover(isPresented: $isHovering, arrowEdge: .top) {
            wordHoverTooltip
        }
        #endif
    }

    private var wordHoverTooltip: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 6) {
                Text(word.word)
                    .font(.callout.monospaced().bold())
                if !word.module.isEmpty {
                    Text(word.module)
                        .font(.caption2)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(.quaternary, in: Capsule())
                }
            }
            if !word.specSummary.isEmpty {
                Text(word.specSummary)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
            }
            if let doc = word.doc, !doc.isEmpty {
                Text(doc)
                    .font(.caption)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if !word.slotChecks.isEmpty {
                HStack(spacing: 4) {
                    ForEach(word.slotChecks, id: \.slotIndex) { chk in
                        Label(
                            "\(chk.expectedType)\(chk.actualType.map { " ← \($0)" } ?? "")",
                            systemImage: chk.matches ? "checkmark.circle.fill" : "xmark.circle"
                        )
                        .font(.caption2.monospaced())
                        .foregroundStyle(chk.matches ? .green : .orange)
                    }
                }
            }
        }
        .padding(10)
        .frame(maxWidth: 320, alignment: .leading)
    }
}

/// Detailed Word Inspector card displaying `[spec]`, per-slot stack checks, one-tap bridges, and examples.
public struct WordInspectorCard: View {
    public let info: InspectedWordInfo
    public let draftIsEmpty: Bool
    public let onTapWord: (String) -> Void
    public let onRunSnippet: (String) -> Void
    public let onClose: () -> Void

    public init(
        info: InspectedWordInfo,
        draftIsEmpty: Bool,
        onTapWord: @escaping (String) -> Void,
        onRunSnippet: @escaping (String) -> Void,
        onClose: @escaping () -> Void
    ) {
        self.info = info
        self.draftIsEmpty = draftIsEmpty
        self.onTapWord = onTapWord
        self.onRunSnippet = onRunSnippet
        self.onClose = onClose
    }

    public var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text(info.word)
                    .font(.headline.monospaced())
                if let alias = info.matchedAlias, !alias.isEmpty {
                    Text("(\(alias))")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                if !info.module.isEmpty {
                    Text(info.module)
                        .font(.caption2.weight(.medium))
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(.quaternary, in: Capsule())
                }
                if info.isPeerWord {
                    Text("Peer Module")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.purple)
                }
                Spacer()
                Button(draftIsEmpty ? "Run" : "Insert") {
                    onTapWord(info.word)
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.mini)

                Button(action: onClose) {
                    Image(systemName: "xmark.circle.fill")
                        .foregroundStyle(.secondary)
                }
                .buttonStyle(.plain)
            }

            if !info.specSummary.isEmpty {
                Text(info.specSummary)
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }

            if let doc = info.doc, !doc.isEmpty {
                Text(doc)
                    .font(.caption)
                    .textSelection(.enabled)
            }

            if !info.slotChecks.isEmpty {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 6) {
                        ForEach(info.slotChecks, id: \.slotIndex) { chk in
                            HStack(spacing: 4) {
                                Image(systemName: chk.matches ? "checkmark.circle.fill" : "exclamationmark.circle")
                                    .foregroundStyle(chk.matches ? .green : .orange)
                                Text("#\(chk.slotIndex) \(chk.paramName.map { "\($0): " } ?? "")\(chk.expectedType)")
                                if let actual = chk.actualType {
                                    Text("(got \(actual))")
                                        .foregroundStyle(.secondary)
                                }
                            }
                            .font(.caption2.monospaced())
                            .padding(.horizontal, 8)
                            .padding(.vertical, 3)
                            .background(.quaternary.opacity(0.45), in: Capsule())
                        }
                    }
                }
            }

            if !info.bridges.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Stack Bridges")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(info.bridges, id: \.code) { br in
                        HStack {
                            VStack(alignment: .leading, spacing: 1) {
                                Text(br.code)
                                    .font(.caption.monospaced().weight(.semibold))
                                Text(br.explanation)
                                    .font(.caption2)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Apply") {
                                onRunSnippet(br.code)
                            }
                            .buttonStyle(.bordered)
                            .controlSize(.mini)
                        }
                    }
                }
            }

            if !info.examples.isEmpty {
                VStack(alignment: .leading, spacing: 4) {
                    Text("Examples")
                        .font(.caption2.weight(.semibold))
                        .foregroundStyle(.secondary)
                    ForEach(info.examples.prefix(3), id: \.code) { ex in
                        HStack {
                            Text("\(ex.code)  →  \(ex.expected)")
                                .font(.caption2.monospaced())
                                .textSelection(.enabled)
                            Spacer()
                            Button("Run") {
                                onRunSnippet(ex.code)
                            }
                            .buttonStyle(.borderless)
                            .font(.caption2)
                        }
                    }
                }
            }
        }
        .padding(10)
        .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 12))
        .overlay(
            RoundedRectangle(cornerRadius: 12)
                .strokeBorder(Color.secondary.opacity(0.25), lineWidth: 1)
        )
    }
}
