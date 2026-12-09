package org.skyrod.subverse

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import org.skyrod.subverse.ffi.MdAnchor
import org.skyrod.subverse.ui.fileCategoryGlyph
import org.skyrod.subverse.ui.formatBytesUi
import org.skyrod.subverse.ui.formatDurationMs
import org.skyrod.subverse.ui.formatSpeedLabel
import org.skyrod.subverse.ui.resolveMdAnchor
import org.skyrod.subverse.ui.slugifyHeading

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
}
