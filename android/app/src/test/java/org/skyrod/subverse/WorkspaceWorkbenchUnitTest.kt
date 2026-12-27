package org.skyrod.subverse

import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.skyrod.subverse.ui.applyTokenCompletion
import org.skyrod.subverse.ui.insertPairedDelimiter
import org.skyrod.subverse.ui.insertWordAtCursor
import org.skyrod.subverse.ui.scanKcatsDraftPrefix
import org.skyrod.subverse.ui.shouldShowKcatsWordHints

class WorkspaceWorkbenchUnitTest {
    @Test
    fun scanKcatsDraftPrefixHandlesTokensStringsCommentsAndBrackets() {
        val empty = scanKcatsDraftPrefix("")
        assertFalse(empty.inString)
        assertFalse(empty.inComment)
        assertEquals(0, empty.bracketDepth)
        assertEquals("", empty.trailingPrefix)

        val ident = scanKcatsDraftPrefix("photos tr")
        assertFalse(ident.inString)
        assertFalse(ident.inComment)
        assertEquals(0, ident.bracketDepth)
        assertEquals("tr", ident.trailingPrefix)

        val emoji = scanKcatsDraftPrefix("photos 🔍")
        assertFalse(emoji.inString)
        assertEquals("🔍", emoji.trailingPrefix)

        val trailingSpace = scanKcatsDraftPrefix("photos ")
        assertFalse(trailingSpace.inString)
        assertEquals("", trailingSpace.trailingPrefix)

        val openString = scanKcatsDraftPrefix("\"hello wor")
        assertTrue(openString.inString)
        assertFalse(openString.inComment)
        assertEquals("", openString.trailingPrefix)

        val escapedQuote = scanKcatsDraftPrefix("\"a\\\"b\" map")
        assertFalse(escapedQuote.inString)
        assertEquals("map", escapedQuote.trailingPrefix)

        val unclosedB64 = scanKcatsDraftPrefix("#b64 \"YWJj")
        assertTrue(unclosedB64.inString)
        assertEquals("", unclosedB64.trailingPrefix)

        val closedB64 = scanKcatsDraftPrefix("#b64 \"YWJj\" dec")
        assertFalse(closedB64.inString)
        assertEquals("dec", closedB64.trailingPrefix)

        val openComment = scanKcatsDraftPrefix("photos ;; inspect")
        assertTrue(openComment.inComment)
        assertEquals("", openComment.trailingPrefix)

        val afterCommentLine = scanKcatsDraftPrefix(";; comment\nma")
        assertFalse(afterCommentLine.inComment)
        assertEquals("ma", afterCommentLine.trailingPrefix)

        val nested = scanKcatsDraftPrefix("[[x] g")
        assertFalse(nested.inString)
        assertFalse(nested.inComment)
        assertEquals(1, nested.bracketDepth)
        assertEquals("g", nested.trailingPrefix)
    }

    @Test
    fun insertWordAtCursorFormatsSpacingAndSelectionCleanly() {
        val fromEmpty = insertWordAtCursor(TextFieldValue("", TextRange(0)), "node")
        assertEquals("node ", fromEmpty.text)
        assertEquals(TextRange(5), fromEmpty.selection)

        val afterWord = insertWordAtCursor(TextFieldValue("photos", TextRange(6)), "trusted")
        assertEquals("photos trusted ", afterWord.text)
        assertEquals(TextRange(15), afterWord.selection)

        val insideBrackets = insertWordAtCursor(TextFieldValue("[]", TextRange(1)), "x")
        assertEquals("[x ]", insideBrackets.text)
        assertEquals(TextRange(3), insideBrackets.selection)

        val replaceSelection = insertWordAtCursor(
            TextFieldValue("photos foo query", TextRange(7, 10)),
            "trusted"
        )
        assertEquals("photos trusted query", replaceSelection.text)
        assertEquals(TextRange(15), replaceSelection.selection)
    }

    @Test
    fun insertPairedDelimiterPositionsCursorInsideOrWrapsSelection() {
        val emptyBrackets = insertPairedDelimiter(TextFieldValue("", TextRange(0)), "[", "]")
        assertEquals("[]", emptyBrackets.text)
        assertEquals(TextRange(1), emptyBrackets.selection)

        val afterWord = insertPairedDelimiter(TextFieldValue("photos", TextRange(6)), "[", "]")
        assertEquals("photos []", afterWord.text)
        assertEquals(TextRange(8), afterWord.selection)

        val nestedBrackets = insertPairedDelimiter(TextFieldValue("[]", TextRange(1)), "[", "]")
        assertEquals("[[]]", nestedBrackets.text)
        assertEquals(TextRange(2), nestedBrackets.selection)

        val quotes = insertPairedDelimiter(TextFieldValue("echo", TextRange(4)), "\"", "\"")
        assertEquals("echo \"\"", quotes.text)
        assertEquals(TextRange(6), quotes.selection)

        val sample = "x 🔍"
        val wrapped = insertPairedDelimiter(
            TextFieldValue(sample, TextRange(0, sample.length)),
            "[",
            "]"
        )
        assertEquals("[x 🔍]", wrapped.text)
        assertEquals(TextRange("[x 🔍]".length), wrapped.selection)
    }

    @Test
    fun applyTokenCompletionReplacesPrefixAndPreservesSurroundingBrackets() {
        val completed = applyTokenCompletion(TextFieldValue("photos tr", TextRange(9)), "trusted")
        assertEquals("photos trusted ", completed.text)
        assertEquals(TextRange(15), completed.selection)

        val insideBrackets = applyTokenCompletion(TextFieldValue("[[x] get]", TextRange(8)), "🔍")
        assertEquals("[[x] 🔍 ]", insideBrackets.text)
        assertEquals(TextRange("[[x] 🔍 ".length), insideBrackets.selection)

        val withTrailingSpace = applyTokenCompletion(TextFieldValue("[[x] get ]", TextRange(8)), "🔍")
        assertEquals("[[x] 🔍 ]", withTrailingSpace.text)
        assertEquals(TextRange("[[x] 🔍 ".length), withTrailingSpace.selection)
    }

    @Test
    fun shouldShowKcatsWordHintsOnlyInKcatsReplMode() {
        // Message-capable weave in message mode ("💬 Input"): must hide kcats word hints
        assertFalse(
            shouldShowKcatsWordHints(
                isWorkspace = false,
                hasLocalInput = true,
                isKcatsMode = false
            )
        )

        // Message-capable weave toggled into kcats REPL mode (">_ kcats"): show word hints
        assertTrue(
            shouldShowKcatsWordHints(
                isWorkspace = false,
                hasLocalInput = true,
                isKcatsMode = true
            )
        )

        // Read-only derived weave (no message mode, dock is kcats-only): show word hints
        assertTrue(
            shouldShowKcatsWordHints(
                isWorkspace = false,
                hasLocalInput = false,
                isKcatsMode = false
            )
        )

        // Personal Workspace REPL: always show word hints
        assertTrue(
            shouldShowKcatsWordHints(
                isWorkspace = true,
                hasLocalInput = false,
                isKcatsMode = false
            )
        )
        assertTrue(
            shouldShowKcatsWordHints(
                isWorkspace = true,
                hasLocalInput = true,
                isKcatsMode = false
            )
        )
    }
}
