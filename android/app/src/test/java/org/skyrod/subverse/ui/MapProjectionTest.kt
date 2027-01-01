package org.skyrod.subverse.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiMapMarker

class MapProjectionTest {

    @Test
    fun mercatorWorldPxRoundtripAndDatelineWrap() {
        val (wx, wy) = latLonToWorldPx(35.6812, 139.7671, 14.5)
        val (lat2, lon2) = worldPxToLatLon(wx, wy, 14.5)
        assertEquals(35.6812, lat2, 1e-4)
        assertEquals(139.7671, lon2, 1e-4)

        // Across +-180 Pacific dateline at z=2 (worldPx = 1024)
        val worldPx = 256.0 * 4.0
        val (wxEast, _) = latLonToWorldPx(0.0, 179.0, 2.0)
        val (wxWest, _) = latLonToWorldPx(0.0, -179.0, 2.0)
        val delta = wrappedWorldDeltaX(wxWest, wxEast, worldPx)
        assertTrue("Expected short positive delta across dateline, got $delta", delta > 0.0 && delta < 20.0)
    }

    @Test
    fun autoFitCameraFramesMultipleMarkers() {
        val map = UiKind.Map(
            mapId = "test_map",
            title = "Tokyo Landmarks",
            initialCenterLat = 0.0,
            initialCenterLon = 0.0,
            initialZoom = 2.0,
            tilePublisher = null,
            tileRootStreamId = null,
            markers = listOf(
                UiMapMarker(
                    markerId = "m1",
                    lat = 35.6586,
                    lon = 139.7454,
                    icon = "🗼",
                    colorHex = "#EF4444",
                    headingDeg = null,
                    title = "Tokyo Tower",
                    subtitle = "Minato",
                    summaryMarkdown = "Landmark",
                    docNode = null,
                    citationTarget = null,
                    itemHandle = null
                ),
                UiMapMarker(
                    markerId = "m2",
                    lat = 35.7101,
                    lon = 139.8107,
                    icon = "⛩️",
                    colorHex = null,
                    headingDeg = null,
                    title = "Tokyo Skytree",
                    subtitle = "Sumida",
                    summaryMarkdown = "Tower",
                    docNode = null,
                    citationTarget = null,
                    itemHandle = null
                )
            ),
            tracks = emptyList()
        )
        val (cLat, cLon, fitZ) = computeAutoFitCamera(map, 600f, 400f)
        assertEquals(35.68435, cLat, 0.01)
        assertEquals(139.77805, cLon, 0.01)
        assertTrue("Expected city-level zoom 11..14, got $fitZ", fitZ in 11.0..14.0)
    }
}
