import Foundation

public struct KcatsDraftPrefixScan: Equatable, Sendable {
    public let inString: Bool
    public let inComment: Bool
    public let bracketDepth: Int
    public let trailingPrefix: String

    public init(inString: Bool, inComment: Bool, bracketDepth: Int, trailingPrefix: String) {
        self.inString = inString
        self.inComment = inComment
        self.bracketDepth = bracketDepth
        self.trailingPrefix = trailingPrefix
    }
}

/// Pure Swift port of Subverse's `scanKcatsDraftPrefix` & token editing helpers
/// so live `kcats` completions, word insertion, and bracket auto-pairing match Desktop & Android.
public enum KcatsDraftScanner {
    public static func scan(draftBeforeCursor: String) -> KcatsDraftPrefixScan {
        let scalars = Array(draftBeforeCursor.unicodeScalars)
        let len = scalars.count
        var i = 0
        var bracketDepth = 0
        var inString = false
        var inComment = false
        var trailingPrefix = ""

        func isWhitespace(_ s: UnicodeScalar) -> Bool {
            CharacterSet.whitespacesAndNewlines.contains(s)
        }

        while i < len {
            let cp = scalars[i]

            // `;;` line comment
            if cp == ";" && i + 1 < len && scalars[i + 1] == ";" {
                inComment = true
                i += 2
                while i < len && scalars[i] != "\n" {
                    i += 1
                }
                if i < len && scalars[i] == "\n" {
                    inComment = false
                    i += 1
                }
                continue
            }

            if isWhitespace(cp) {
                i += 1
                continue
            }

            if cp == "\"" {
                i += 1
                var closed = false
                var escaped = false
                while i < len {
                    let c = scalars[i]
                    i += 1
                    if escaped {
                        escaped = false
                    } else if c == "\\" {
                        escaped = true
                    } else if c == "\"" {
                        closed = true
                        break
                    }
                }
                if !closed {
                    inString = true
                    trailingPrefix = ""
                    break
                }
                continue
            }

            if cp == "[" {
                bracketDepth += 1
                i += 1
                continue
            }

            if cp == "]" {
                if bracketDepth > 0 { bracketDepth -= 1 }
                i += 1
                continue
            }

            let start = i
            while i < len {
                let c = scalars[i]
                if isWhitespace(c) || c == "[" || c == "]" || c == "\"" || c == ";" {
                    break
                }
                i += 1
            }
            if i == start {
                i += 1
                continue
            }

            let atom = String(String.UnicodeScalarView(scalars[start..<i]))
            if atom == "#b64" {
                var j = i
                while j < len && isWhitespace(scalars[j]) {
                    j += 1
                }
                if j < len && scalars[j] == "\"" {
                    j += 1
                    var closed = false
                    var escaped = false
                    while j < len {
                        let c = scalars[j]
                        j += 1
                        if escaped {
                            escaped = false
                        } else if c == "\\" {
                            escaped = true
                        } else if c == "\"" {
                            closed = true
                            break
                        }
                    }
                    if !closed {
                        inString = true
                        trailingPrefix = ""
                        break
                    }
                    i = j
                    continue
                }
            }

            if i == len {
                trailingPrefix = atom
            }
        }

        return KcatsDraftPrefixScan(
            inString: inString,
            inComment: inComment,
            bracketDepth: bracketDepth,
            trailingPrefix: trailingPrefix
        )
    }

    /// Replaces the trailing partial `kcats` token at the end of `draft` with `replacementWord`.
    public static func applyCompletion(to draft: String, replacementWord: String) -> String {
        let scanResult = scan(draftBeforeCursor: draft)
        guard !scanResult.inString, !scanResult.inComment, !scanResult.trailingPrefix.isEmpty else {
            return insertWord(into: draft, word: replacementWord)
        }
        guard draft.hasSuffix(scanResult.trailingPrefix) else {
            return insertWord(into: draft, word: replacementWord)
        }
        let prefixEnd = draft.index(draft.endIndex, offsetBy: -scanResult.trailingPrefix.count)
        return String(draft[..<prefixEnd]) + replacementWord + " "
    }

    /// Appends `word` with clean token spacing.
    public static func insertWord(into draft: String, word: String) -> String {
        if draft.isEmpty {
            return word + " "
        }
        let needsSpace: Bool
        if let last = draft.last {
            needsSpace = !last.isWhitespace && last != "["
        } else {
            needsSpace = false
        }
        return draft + (needsSpace ? " " : "") + word + " "
    }

    /// Parses drag-and-drop payload `"subverse-slot:<UInt32>"` emitted by stack pills.
    public static func parseDraggedStackSlot(_ payload: String) -> UInt32? {
        let prefix = "subverse-slot:"
        guard payload.hasPrefix(prefix) else { return nil }
        return UInt32(payload.dropFirst(prefix.count).trimmingCharacters(in: .whitespacesAndNewlines))
    }

    public static func makeDraggedStackSlotPayload(_ index: UInt32) -> String {
        "subverse-slot:\(index)"
    }

    /// Applies balanced bracket pairing on single-character insertions (`[` -> `[]`)
    /// and paired deletions of empty `[]` pairs outside strings and `;;` comments.
    public static func applyBracketPairing(previous: String, incoming: String) -> String {
        if previous == incoming { return incoming }
        let oldChars = Array(previous)
        let newChars = Array(incoming)

        // Single character inserted
        if newChars.count == oldChars.count + 1 {
            var prefix = 0
            while prefix < oldChars.count && oldChars[prefix] == newChars[prefix] {
                prefix += 1
            }
            var suffix = 0
            while suffix < oldChars.count - prefix
                && oldChars[oldChars.count - 1 - suffix] == newChars[newChars.count - 1 - suffix]
            {
                suffix += 1
            }
            if prefix + suffix == oldChars.count && newChars[prefix] == "[" {
                let before = String(oldChars[..<prefix])
                let state = scan(draftBeforeCursor: before)
                if !state.inString && !state.inComment {
                    return before + "[]" + String(oldChars[prefix...])
                }
            }
            return incoming
        }

        // Single character deleted
        if oldChars.count == newChars.count + 1 {
            var prefix = 0
            while prefix < newChars.count && oldChars[prefix] == newChars[prefix] {
                prefix += 1
            }
            var suffix = 0
            while suffix < newChars.count - prefix
                && oldChars[oldChars.count - 1 - suffix] == newChars[newChars.count - 1 - suffix]
            {
                suffix += 1
            }
            if prefix + suffix == newChars.count {
                let deletedIdx = prefix
                let deleted = oldChars[deletedIdx]
                // Deleted `[` immediately followed by `]`
                if deleted == "[" && deletedIdx + 1 < oldChars.count && oldChars[deletedIdx + 1] == "]" {
                    let before = String(oldChars[..<deletedIdx])
                    let state = scan(draftBeforeCursor: before)
                    if !state.inString && !state.inComment {
                        return before + String(oldChars[(deletedIdx + 2)...])
                    }
                }
                // Deleted `]` immediately preceded by `[`
                if deleted == "]" && deletedIdx > 0 && oldChars[deletedIdx - 1] == "[" {
                    let before = String(oldChars[..<(deletedIdx - 1)])
                    let state = scan(draftBeforeCursor: before)
                    if !state.inString && !state.inComment {
                        return before + String(oldChars[(deletedIdx + 1)...])
                    }
                }
            }
        }

        return incoming
    }

    /// Returns whether the composer dock is operating in `kcats` REPL mode (and should therefore
    /// display `kcats` word hints and completions) rather than plain message mode.
    public static func shouldShowKcatsWordHints(
        isWorkspace: Bool,
        hasLocalInput: Bool,
        isReplMode: Bool
    ) -> Bool {
        isWorkspace || !hasLocalInput || isReplMode
    }
}
