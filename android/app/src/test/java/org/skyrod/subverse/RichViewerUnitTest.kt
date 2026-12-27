package org.skyrod.subverse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.skyrod.subverse.audio.fractionForPosition
import org.skyrod.subverse.audio.nextPlaybackSpeed
import org.skyrod.subverse.ffi.CollectionMode
import org.skyrod.subverse.ffi.MdAnchor
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiNode
import org.skyrod.subverse.ui.fileCategoryGlyph
import org.skyrod.subverse.ui.formatBytesUi
import org.skyrod.subverse.ui.formatDurationMs
import org.skyrod.subverse.ui.formatSpeedLabel
import org.skyrod.subverse.ui.isEmptyListPill
import org.skyrod.subverse.ui.isEmptyListSummary
import org.skyrod.subverse.ui.resolveMdAnchor
import org.skyrod.subverse.ui.scalarTextPreview
import org.skyrod.subverse.ui.slugifyHeading
import org.skyrod.subverse.ui.stackPillDisplayLabel
import org.skyrod.subverse.ui.stackPillDisplaySummary

class RichViewerUnitTest {
    @Test
    fun anchorResolutionHandlesExactCasePercentDecodeAndSlugs() {
        val anchors = listOf(
            MdAnchor(id = "intro", blockIndex = 0u),
            MdAnchor(id = "Getting-Started", blockIndex = 3u),
            MdAnchor(id = "section-two", blockIndex = 7u),
            MdAnchor(id = "c++_notes", blockIndex = 9u)
        )

        assertEquals(0, resolveMdAnchor(anchors, "intro"))
        assertEquals(0, resolveMdAnchor(anchors, "#intro"))
        assertEquals(3, resolveMdAnchor(anchors, "#getting-started"))
        assertEquals(7, resolveMdAnchor(anchors, "#Section%20Two"))
        assertEquals(9, resolveMdAnchor(anchors, "#c%2B%2B_notes"))
        assertNull(resolveMdAnchor(anchors, "#missing"))
    }

    @Test
    fun slugifyAndFormattersWorkAsExpected() {
        assertEquals("hello-world_1", slugifyHeading("  Hello World_1! "))
        assertEquals("00:00", formatDurationMs(0L, false))
        assertEquals("00:01", formatDurationMs(300L, true))
        assertEquals("01:05", formatDurationMs(65_000L, false))
        assertEquals("1×", formatSpeedLabel(1.0f))
        assertEquals("1.5×", formatSpeedLabel(1.5f))
        assertEquals("2×", formatSpeedLabel(2.0f))
        assertEquals("📊", fileCategoryGlyph("ods", "application/vnd.oasis.opendocument.spreadsheet"))
        assertEquals("📄", fileCategoryGlyph("pdf", "application/pdf"))
        assertEquals("📦", fileCategoryGlyph("zip", "application/zip"))
        assertEquals("🎬", fileCategoryGlyph("mp4", "video/mp4"))
        assertEquals("🎵", fileCategoryGlyph("flac", "audio/flac"))
        assertEquals("📎", fileCategoryGlyph("bin", "application/octet-stream"))
        assertEquals("512 B", formatBytesUi(512L))
        assertEquals("2.0 KB", formatBytesUi(2048L))
    }

    @Test
    fun audioSpeedAndFractionHelpersClampAndCycle() {
        assertEquals(1.5f, nextPlaybackSpeed(1.0f), 0.001f)
        assertEquals(2.0f, nextPlaybackSpeed(1.5f), 0.001f)
        assertEquals(1.0f, nextPlaybackSpeed(2.0f), 0.001f)

        assertEquals(0f, fractionForPosition(100L, 0L), 0.0001f)
        assertEquals(0f, fractionForPosition(-50L, 1_000L), 0.0001f)
        assertEquals(0.4f, fractionForPosition(400L, 1_000L), 0.0001f)
        assertEquals(1f, fractionForPosition(1_500L, 1_000L), 0.0001f)
    }

    @Test
    fun emptyListDisplayHelpersRenderWhiteSquareButton() {
        assertTrue(isEmptyListSummary("List", "0 items"))
        assertTrue(isEmptyListSummary("List", "0 items (🔳)"))
        assertFalse(isEmptyListSummary("List", "1 item"))
        assertFalse(isEmptyListSummary("Set", "0 items"))

        val emptyListPill = StackPill(
            index = 0u,
            typeName = "List",
            typeHue = 0u,
            summary = "0 items",
            isContainer = true,
            isAppendOnly = false,
            canSendToWeave = true
        )
        val nonEmptyPill = emptyListPill.copy(summary = "2 items")
        val emptySetPill = emptyListPill.copy(typeName = "Set")

        assertTrue(isEmptyListPill(emptyListPill))
        assertEquals("🔳", stackPillDisplaySummary(emptyListPill))
        assertEquals("🔳", stackPillDisplayLabel(emptyListPill))

        assertFalse(isEmptyListPill(nonEmptyPill))
        assertEquals("2 items", stackPillDisplaySummary(nonEmptyPill))
        assertEquals("List: 2 items", stackPillDisplayLabel(nonEmptyPill))

        assertFalse(isEmptyListPill(emptySetPill))
        assertEquals("0 items", stackPillDisplaySummary(emptySetPill))
        assertEquals("Set: 0 items", stackPillDisplayLabel(emptySetPill))

        fun node(kind: UiKind) = UiNode(
            id = 0u,
            kind = kind,
            itemHandle = null,
            itemId = null,
            respondsTo = null,
            responseCount = 0u,
            citedByCount = 0u,
            onStack = false,
            sealedInTosStream = false,
            scopeRollup = null
        )

        assertEquals(
            "🔳",
            scalarTextPreview(
                node(
                    UiKind.DrilldownRef(
                        typeName = "List",
                        typeHue = 0u,
                        summary = "0 items (🔳)",
                        drillKcats = null
                    )
                )
            )
        )
        assertEquals(
            "🔳",
            scalarTextPreview(
                node(
                    UiKind.CollectionView(
                        defaultMode = CollectionMode.LIST,
                        supportsTable = false,
                        tableColumns = emptyList(),
                        items = emptyList(),
                        isSet = false,
                        truncatedCount = 0u
                    )
                )
            )
        )
        assertNull(
            scalarTextPreview(
                node(
                    UiKind.CollectionView(
                        defaultMode = CollectionMode.LIST,
                        supportsTable = false,
                        tableColumns = emptyList(),
                        items = emptyList(),
                        isSet = true,
                        truncatedCount = 0u
                    )
                )
            )
        )
        assertNull(
            scalarTextPreview(
                node(
                    UiKind.DrilldownRef(
                        typeName = "List",
                        typeHue = 0u,
                        summary = "2 items",
                        drillKcats = null
                    )
                )
            )
        )
    }
}
