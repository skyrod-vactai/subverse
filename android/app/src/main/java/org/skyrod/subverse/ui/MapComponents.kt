package org.skyrod.subverse.ui

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.Button
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableDoubleStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.FilterQuality
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.atan
import kotlin.math.ceil
import kotlin.math.cos
import kotlin.math.floor
import kotlin.math.ln
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sinh
import kotlin.math.tan
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.conflate
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.SubverseRuntime
import org.skyrod.subverse.ffi.ItemRelationsView
import org.skyrod.subverse.ffi.MapRenderedTile
import org.skyrod.subverse.ffi.MapViewportQuery
import org.skyrod.subverse.ffi.NodeEvent
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiMapMarker
import org.skyrod.subverse.ffi.UiMapPoint
import org.skyrod.subverse.ffi.UiNode
import org.skyrod.subverse.ffi.UiTree

private const val MAX_MERCATOR_LAT = 85.05112878
private const val MIN_MAP_ZOOM = 1.0
private const val MAX_MAP_ZOOM = 18.0
private const val TILE_PX = 256.0

private val mapTileBitmapCache = object : LruCache<String, ImageBitmap>(384) {}

private data class ViewportFetchRequest(
    val centerLat: Double,
    val centerLon: Double,
    val zoom: Double,
    val widthPx: Int,
    val heightPx: Int,
    val tilePublisher: String?,
    val tileRootStreamId: String?,
    val meshTick: Int
)

internal fun clampMercatorLat(lat: Double): Double {
    if (!lat.isFinite()) return 0.0
    return lat.coerceIn(-MAX_MERCATOR_LAT, MAX_MERCATOR_LAT)
}

internal fun wrapMercatorLon(lon: Double): Double {
    if (!lon.isFinite()) return 0.0
    var w = ((lon + 180.0) % 360.0 + 360.0) % 360.0 - 180.0
    if (w >= 180.0) w -= 360.0
    return w
}

internal fun latLonToWorldPx(lat: Double, lon: Double, zoom: Double): Pair<Double, Double> {
    val clat = clampMercatorLat(lat)
    val wlon = wrapMercatorLon(lon)
    val z = zoom.coerceIn(0.0, MAX_MAP_ZOOM)
    val worldPx = TILE_PX * 2.0.pow(z)
    val x = ((wlon + 180.0) / 360.0) * worldPx
    val latRad = Math.toRadians(clat)
    val mercY = (1.0 - ln(tan(latRad) + 1.0 / cos(latRad)) / PI) * 0.5
    val y = (mercY * worldPx).coerceIn(0.0, worldPx)
    return x to y
}

internal fun worldPxToLatLon(wx: Double, wy: Double, zoom: Double): Pair<Double, Double> {
    val z = zoom.coerceIn(0.0, MAX_MAP_ZOOM)
    val worldPx = TILE_PX * 2.0.pow(z)
    val normX = ((wx / worldPx) % 1.0 + 1.0) % 1.0
    val normY = (wy / worldPx).coerceIn(0.0, 1.0)
    val lon = normX * 360.0 - 180.0
    val n = PI * (1.0 - 2.0 * normY)
    val lat = Math.toDegrees(atan(sinh(n)))
    return clampMercatorLat(lat) to wrapMercatorLon(lon)
}

internal fun wrappedWorldDeltaX(wx: Double, cx: Double, worldPx: Double): Double {
    if (worldPx <= 0.0) return wx - cx
    return (((wx - cx + worldPx * 0.5) % worldPx + worldPx) % worldPx) - worldPx * 0.5
}

internal fun parseHexColorOrDefault(hex: String?, fallback: Color): Color {
    val clean = hex?.trim()?.removePrefix("#") ?: return fallback
    return runCatching {
        when (clean.length) {
            6 -> Color(clean.toLong(16) or 0xFF000000L)
            8 -> Color(clean.toLong(16))
            else -> fallback
        }
    }.getOrDefault(fallback)
}

internal fun computeAutoFitCamera(
    map: UiKind.Map,
    widthPx: Float,
    heightPx: Float
): Triple<Double, Double, Double> {
    val pts = buildList {
        map.markers.forEach { add(it.lat to it.lon) }
        map.tracks.forEach { tr -> tr.points.forEach { p -> add(p.lat to p.lon) } }
    }
    if (pts.isEmpty()) {
        return Triple(map.initialCenterLat, map.initialCenterLon, map.initialZoom)
    }
    if (pts.size == 1) {
        val (la, lo) = pts[0]
        return Triple(clampMercatorLat(la), wrapMercatorLon(lo), max(13.0, map.initialZoom))
    }
    var minLat = Double.POSITIVE_INFINITY
    var maxLat = Double.NEGATIVE_INFINITY
    var minLon = Double.POSITIVE_INFINITY
    var maxLon = Double.NEGATIVE_INFINITY
    for ((la, lo) in pts) {
        val cla = clampMercatorLat(la)
        val wlo = wrapMercatorLon(lo)
        minLat = min(minLat, cla)
        maxLat = max(maxLat, cla)
        minLon = min(minLon, wlo)
        maxLon = max(maxLon, wlo)
    }
    val cLat = (minLat + maxLat) * 0.5
    val cLon = (minLon + maxLon) * 0.5
    val usableW = max(160.0, widthPx.toDouble() - 96.0)
    val usableH = max(140.0, heightPx.toDouble() - 96.0)
    var bestZ = 2.0
    for (zi in 15 downTo 2) {
        val z = zi.toDouble()
        val (x0, y0) = latLonToWorldPx(maxLat, minLon, z)
        val (x1, y1) = latLonToWorldPx(minLat, maxLon, z)
        if (abs(x1 - x0) <= usableW && abs(y1 - y0) <= usableH) {
            bestZ = z
            break
        }
    }
    return Triple(cLat, cLon, bestZ)
}

@Composable
fun MapCardView(
    tree: UiTree,
    node: UiNode,
    map: UiKind.Map,
    callbacks: UiRenderCallbacks,
    showActions: Boolean,
    modifier: Modifier = Modifier
) {
    val accentColor = MaterialTheme.colorScheme.primary
    var centerLat by remember(map.mapId) { mutableDoubleStateOf(map.initialCenterLat) }
    var centerLon by remember(map.mapId) { mutableDoubleStateOf(map.initialCenterLon) }
    var zoom by remember(map.mapId) {
        mutableDoubleStateOf(map.initialZoom.coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM))
    }
    var selectedMarkerId by remember(map.mapId) { mutableStateOf<String?>(null) }
    var isFullscreen by remember(map.mapId) { mutableStateOf(false) }
    var inlineDocNodeIdx by remember(map.mapId) { mutableStateOf<Int?>(null) }
    var userMovedCamera by remember(map.mapId) { mutableStateOf(false) }

    // Track live updates (e.g. moving FlightStatus aircraft or pinning into World Map)
    // automatically until the user manually pans or zooms; tapping `⊡` Fit re-enables auto-follow.
    var prevMarkerCount by remember(map.mapId) { mutableIntStateOf(map.markers.size) }
    LaunchedEffect(
        map.initialCenterLat,
        map.initialCenterLon,
        map.initialZoom,
        map.markers.size,
        map.tracks.size
    ) {
        if (!userMovedCamera || (prevMarkerCount == 0 && map.markers.isNotEmpty())) {
            centerLat = map.initialCenterLat
            centerLon = map.initialCenterLon
            zoom = map.initialZoom.coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM)
        }
        prevMarkerCount = map.markers.size
        if (selectedMarkerId != null && map.markers.none { it.markerId == selectedMarkerId }) {
            selectedMarkerId = null
        }
    }

    DisposableEffect(map.mapId) {
        onDispose {
            val mid = map.mapId
            SubverseRuntime.ioScope.launch {
                runCatching { SubverseRuntime.node?.closeMapViewport(mid) }
            }
        }
    }

    val handleCameraUpdate: (Double, Double, Double, Boolean) -> Unit =
        { nLat, nLon, nZoom, isManual ->
            centerLat = nLat
            centerLon = nLon
            zoom = nZoom
            userMovedCamera = isManual
        }

    if (!showActions) {
        // Embedded inside a parent card (e.g. materialized FlightStatus card or DM live-location bubble):
        // render the rounded interactive viewport directly without nested card chrome.
        InteractiveMapViewport(
            tree = tree,
            map = map,
            centerLat = centerLat,
            centerLon = centerLon,
            zoom = zoom,
            selectedMarkerId = selectedMarkerId,
            isFullscreen = false,
            showEmbeddedTitlePill = map.mapId.startsWith("loc_map:"),
            callbacks = callbacks,
            onUpdateCamera = handleCameraUpdate,
            onSelectMarker = { mid -> selectedMarkerId = mid },
            onToggleFullscreen = { isFullscreen = true },
            onOpenInlineDoc = { docIdx -> inlineDocNodeIdx = docIdx },
            modifier = modifier
                .fillMaxWidth()
                .height(230.dp)
                .clip(RoundedCornerShape(12.dp))
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, RoundedCornerShape(12.dp))
        )
    } else {
        Card(
            shape = RoundedCornerShape(14.dp),
            border = BorderStroke(
                1.dp,
                if (node.onStack) accentColor else MaterialTheme.colorScheme.outlineVariant
            ),
            colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
            modifier = modifier.fillMaxWidth()
        ) {
            Column(
                modifier = Modifier.padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                // Card Header
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.weight(1f)
                    ) {
                        Text(text = "🗺️", fontSize = 18.sp)
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = map.title.ifBlank { "Map" },
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                            val placeSummary = buildString {
                                if (map.markers.isNotEmpty()) {
                                    append("${map.markers.size} ${if (map.markers.size == 1) "place" else "places"}")
                                }
                                if (map.tracks.isNotEmpty()) {
                                    if (isNotEmpty()) append(" · ")
                                    append("${map.tracks.size} ${if (map.tracks.size == 1) "track" else "tracks"}")
                                }
                                if (isEmpty()) {
                                    append("z${zoom.roundToInt()}")
                                } else {
                                    append(" · z${zoom.roundToInt()}")
                                }
                            }
                            Text(
                                text = placeSummary,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }

                    DisableSelection {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            OutlinedButton(
                                onClick = { isFullscreen = true },
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                                modifier = Modifier.height(30.dp)
                            ) {
                                Text(
                                    text = "⛶ Expand",
                                    style = MaterialTheme.typography.labelSmall
                                )
                            }
                            node.itemHandle?.let { handle ->
                                PlusStackButton(
                                    onStack = node.onStack,
                                    sealedInStream = node.sealedInTosStream,
                                    onClick = { callbacks.onTapHandle(handle) }
                                )
                            }
                        }
                    }
                }

                // Interactive inline viewport
                InteractiveMapViewport(
                    tree = tree,
                    map = map,
                    centerLat = centerLat,
                    centerLon = centerLon,
                    zoom = zoom,
                    selectedMarkerId = selectedMarkerId,
                    isFullscreen = false,
                    showEmbeddedTitlePill = false,
                    callbacks = callbacks,
                    onUpdateCamera = handleCameraUpdate,
                    onSelectMarker = { mid -> selectedMarkerId = mid },
                    onToggleFullscreen = { isFullscreen = true },
                    onOpenInlineDoc = { docIdx -> inlineDocNodeIdx = docIdx },
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(300.dp)
                        .clip(RoundedCornerShape(12.dp))
                )
            }
        }
    }

    if (isFullscreen) {
        Dialog(
            onDismissRequest = { isFullscreen = false },
            properties = DialogProperties(
                usePlatformDefaultWidth = false,
                decorFitsSystemWindows = false
            )
        ) {
            Surface(
                modifier = Modifier.fillMaxSize(),
                color = MaterialTheme.colorScheme.background
            ) {
                InteractiveMapViewport(
                    tree = tree,
                    map = map,
                    centerLat = centerLat,
                    centerLon = centerLon,
                    zoom = zoom,
                    selectedMarkerId = selectedMarkerId,
                    isFullscreen = true,
                    showEmbeddedTitlePill = false,
                    callbacks = callbacks,
                    onUpdateCamera = handleCameraUpdate,
                    onSelectMarker = { mid -> selectedMarkerId = mid },
                    onToggleFullscreen = { isFullscreen = false },
                    onOpenInlineDoc = { docIdx -> inlineDocNodeIdx = docIdx },
                    modifier = Modifier.fillMaxSize()
                )
            }
        }
    }

    inlineDocNodeIdx?.let { docIdx ->
        val docNode = tree.nodes.getOrNull(docIdx)
        val docKind = docNode?.kind as? UiKind.Document
        if (docKind != null) {
            val subTree = remember(tree, docIdx) {
                UiTree(root = docIdx.toUInt(), nodes = tree.nodes)
            }
            val emptyRel = remember(docKind.docId, docKind.title) {
                ItemRelationsView(
                    targetId = docKind.docId,
                    targetTitle = docKind.title,
                    responses = emptyList(),
                    citedBy = emptyList()
                )
            }
            DocumentReaderDialog(
                docId = docKind.docId,
                tree = subTree,
                relations = emptyRel,
                initialAnchor = null,
                callbacks = callbacks,
                onDismiss = { inlineDocNodeIdx = null },
                onBackInHistory = null
            )
        } else {
            inlineDocNodeIdx = null
        }
    }
}

@Composable
private fun InteractiveMapViewport(
    tree: UiTree,
    map: UiKind.Map,
    centerLat: Double,
    centerLon: Double,
    zoom: Double,
    selectedMarkerId: String?,
    isFullscreen: Boolean,
    showEmbeddedTitlePill: Boolean = false,
    callbacks: UiRenderCallbacks,
    onUpdateCamera: (Double, Double, Double, Boolean) -> Unit,
    onSelectMarker: (String?) -> Unit,
    onToggleFullscreen: () -> Unit,
    onOpenInlineDoc: (Int) -> Unit,
    modifier: Modifier = Modifier
) {
    var viewportSize by remember { mutableStateOf(IntSize(560, 320)) }
    var meshTick by remember { mutableIntStateOf(0) }
    var cacheRev by remember { mutableIntStateOf(0) }
    var tiles by remember(map.mapId) { mutableStateOf<List<MapRenderedTile>>(emptyList()) }
    val currentMap by androidx.compose.runtime.rememberUpdatedState(map)
    val pubKey = map.tilePublisher ?: ""
    val pubState = remember { mutableStateOf(map.tilePublisher) }
    val rootSidState = remember { mutableStateOf(map.tileRootStreamId) }
    pubState.value = map.tilePublisher
    rootSidState.value = map.tileRootStreamId

    // Reactively refresh tiles whenever QuadKey stream commits or CAS tile blobs arrive over P2P
    LaunchedEffect(map.mapId) {
        val host = SubverseRuntime.host ?: return@LaunchedEffect
        host.events.collect { ev ->
            if (ev is NodeEvent.WeaveUpdated || ev is NodeEvent.PeersChanged) {
                meshTick++
            }
        }
    }

    // Continuous conflated tile loader: runs continuously DURING pan/pinch gestures (never cancelled
    // mid-query by 120Hz touch move frames) and prefetches a +512px (1-tile all-around) overscan halo.
    LaunchedEffect(map.mapId) {
        snapshotFlow {
            ViewportFetchRequest(
                centerLat = centerLat,
                centerLon = centerLon,
                zoom = zoom,
                widthPx = viewportSize.width,
                heightPx = viewportSize.height,
                tilePublisher = pubState.value,
                tileRootStreamId = rootSidState.value,
                meshTick = meshTick
            )
        }
            .conflate()
            .collect { req ->
                val node = SubverseRuntime.node ?: return@collect
                if (req.widthPx <= 0 || req.heightPx <= 0) return@collect
                val q = MapViewportQuery(
                    mapId = currentMap.mapId,
                    centerLat = req.centerLat,
                    centerLon = req.centerLon,
                    zoom = req.zoom,
                    widthPx = (req.widthPx + 512).coerceIn(128, 4096).toUInt(),
                    heightPx = (req.heightPx + 512).coerceIn(128, 4096).toUInt(),
                    tilePublisher = req.tilePublisher,
                    tileRootStreamId = req.tileRootStreamId
                )
                val fetched = withContext(Dispatchers.IO) {
                    runCatching { node.mapViewportTiles(q) }.getOrDefault(emptyList())
                }
                val pKey = req.tilePublisher ?: ""
                val addedAny = withContext(Dispatchers.Default) {
                    var decodedCount = 0
                    for (t in fetched) {
                        val cacheKey = "$pKey:${t.sourceZ}:${t.sourceX}:${t.sourceY}"
                        val fallbackKey = ":${t.sourceZ}:${t.sourceX}:${t.sourceY}"
                        val alreadyCached = synchronized(mapTileBitmapCache) {
                            mapTileBitmapCache.get(cacheKey) != null
                        }
                        if (!alreadyCached && t.pngBytes.isNotEmpty()) {
                            val bmp = BitmapFactory.decodeByteArray(t.pngBytes, 0, t.pngBytes.size)
                            if (bmp != null) {
                                val imgBmp = bmp.asImageBitmap()
                                synchronized(mapTileBitmapCache) {
                                    mapTileBitmapCache.put(cacheKey, imgBmp)
                                    if (pKey.isNotEmpty()) {
                                        mapTileBitmapCache.put(fallbackKey, imgBmp)
                                    }
                                }
                                decodedCount++
                            }
                        }
                    }
                    decodedCount > 0
                }
                tiles = fetched
                if (addedAny) {
                    cacheRev++
                }
            }
    }

    // Stationary sharpness convergence: while the viewport has missing or ancestor-upscaled
    // blurry tiles (`sourceZ < targetZoomInt`), automatically re-poll every 1.2s (up to 25 ticks)
    // so newly materialized QuadKey substreams & CAS tile blobs snap to full resolution without
    // requiring the user to wiggle the map. Stops completely once sharp (0% idle CPU/battery).
    val targetZoomInt = zoom.roundToInt().coerceIn(0, 18)
    val needsSharpTiles = remember(tiles, targetZoomInt) {
        tiles.isEmpty() || tiles.any { it.sourceZ.toInt() < targetZoomInt }
    }
    var sharpnessRetry by remember(map.mapId, centerLat, centerLon, targetZoomInt) {
        mutableIntStateOf(0)
    }
    LaunchedEffect(
        map.mapId,
        centerLat,
        centerLon,
        targetZoomInt,
        needsSharpTiles,
        sharpnessRetry
    ) {
        if (needsSharpTiles && sharpnessRetry < 60) {
            delay(if (sharpnessRetry < 6) 450L else 1_200L)
            sharpnessRetry++
            meshTick++
        }
    }

    val selectedMarker = remember(map.markers, selectedMarkerId) {
        map.markers.firstOrNull { it.markerId == selectedMarkerId }
    }
    val primaryColor = MaterialTheme.colorScheme.primary
    val oceanBg = Color(0xFF1A2634)
    val gridLineColor = Color.White.copy(alpha = 0.08f)

    // Keep latest camera values readable inside gesture lambdas without restarting pointerInput
    var liveLat by remember { mutableDoubleStateOf(centerLat) }
    var liveLon by remember { mutableDoubleStateOf(centerLon) }
    var liveZoom by remember { mutableDoubleStateOf(zoom) }
    liveLat = centerLat
    liveLon = centerLon
    liveZoom = zoom

    Box(
        modifier = modifier
            .background(oceanBg)
            .clipToBounds()
            .onSizeChanged { sz ->
                if (sz.width > 0 && sz.height > 0) {
                    viewportSize = sz
                }
            }
    ) {
        // 1. Tile Compositor + Track Polylines + Pan/Pinch Gesture Surface
        Canvas(
            modifier = Modifier
                .fillMaxSize()
                .pointerInput(map.mapId) {
                    detectTapGestures(
                        onTap = { onSelectMarker(null) },
                        onDoubleTap = { tapOffset ->
                            val w = size.width.toDouble().coerceAtLeast(1.0)
                            val h = size.height.toDouble().coerceAtLeast(1.0)
                            val oldZ = liveZoom
                            val newZ = (oldZ + 1.0).coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM)
                            val (cx, cy) = latLonToWorldPx(liveLat, liveLon, oldZ)
                            val ax = cx + (tapOffset.x.toDouble() - w * 0.5)
                            val ay = cy + (tapOffset.y.toDouble() - h * 0.5)
                            val (aLat, aLon) = worldPxToLatLon(ax, ay, oldZ)
                            val (nax, nay) = latLonToWorldPx(aLat, aLon, newZ)
                            val ncx = nax - (tapOffset.x.toDouble() - w * 0.5)
                            val ncy = nay - (tapOffset.y.toDouble() - h * 0.5)
                            val (nLat, nLon) = worldPxToLatLon(ncx, ncy, newZ)
                            onUpdateCamera(nLat, nLon, newZ, true)
                        }
                    )
                }
                .pointerInput(map.mapId) {
                    detectTransformGestures { centroid, pan, zoomChange, _ ->
                        val w = size.width.toDouble().coerceAtLeast(1.0)
                        val h = size.height.toDouble().coerceAtLeast(1.0)
                        val oldZ = liveZoom
                        val zDelta = if (zoomChange > 0f && zoomChange.isFinite()) {
                            ln(zoomChange.toDouble()) / ln(2.0)
                        } else {
                            0.0
                        }
                        val newZ = (oldZ + zDelta).coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM)
                        val (cx, cy) = latLonToWorldPx(liveLat, liveLon, oldZ)
                        if (abs(newZ - oldZ) > 1e-4) {
                            val fx = centroid.x.toDouble()
                            val fy = centroid.y.toDouble()
                            val ax = cx + (fx - w * 0.5)
                            val ay = cy + (fy - h * 0.5)
                            val (aLat, aLon) = worldPxToLatLon(ax, ay, oldZ)
                            val (nax, nay) = latLonToWorldPx(aLat, aLon, newZ)
                            val ncx = nax - (fx + pan.x.toDouble() - w * 0.5)
                            val ncy = nay - (fy + pan.y.toDouble() - h * 0.5)
                            val (nLat, nLon) = worldPxToLatLon(ncx, ncy, newZ)
                            onUpdateCamera(nLat, nLon, newZ, true)
                        } else if (pan.x != 0f || pan.y != 0f) {
                            val ncx = cx - pan.x.toDouble()
                            val ncy = cy - pan.y.toDouble()
                            val (nLat, nLon) = worldPxToLatLon(ncx, ncy, oldZ)
                            onUpdateCamera(nLat, nLon, oldZ, true)
                        }
                    }
                }
        ) {
            // Subscribe Canvas draw phase to background bitmap decode completions
            if (cacheRev < 0) return@Canvas
            val w = size.width.toDouble()
            val h = size.height.toDouble()
            if (w <= 1.0 || h <= 1.0) return@Canvas

            val targetZ = zoom.roundToInt().coerceIn(0, 18)
            val scale = 2.0.pow(zoom - targetZ.toDouble())
            val tileDrawPx = TILE_PX * scale
            val worldZPx = TILE_PX * (1 shl targetZ).toDouble()
            val (cxZ, cyZ) = latLonToWorldPx(centerLat, centerLon, targetZ.toDouble())

            // Subtle placeholder grid when tiles are still syncing
            val gridStep = tileDrawPx.toFloat().coerceAtLeast(32f)
            var gx = ((w * 0.5 - (cxZ % TILE_PX) * scale) % gridStep).toFloat()
            if (gx < 0f) gx += gridStep
            while (gx < size.width) {
                drawLine(gridLineColor, Offset(gx, 0f), Offset(gx, size.height), strokeWidth = 1f)
                gx += gridStep
            }
            var gy = ((h * 0.5 - (cyZ % TILE_PX) * scale) % gridStep).toFloat()
            if (gy < 0f) gy += gridStep
            while (gy < size.height) {
                drawLine(gridLineColor, Offset(0f, gy), Offset(size.width, gy), strokeWidth = 1f)
                gy += gridStep
            }

            // Direct 0ms synchronous lookup of visible `(targetZ, tx, ty)` tiles (and UV-cropped
            // cached ancestors `targetZ downTo 0`) straight from `mapTileBitmapCache`, so panning
            // onto previously viewed or overscan-prefetched tiles renders seamlessly during active drag.
            val n = 1 shl targetZ
            val nLong = n.toLong()
            val halfWZ = (w * 0.5) / scale
            val halfHZ = (h * 0.5) / scale
            val minTxRaw = floor((cxZ - halfWZ) / TILE_PX).toLong()
            var maxTxRaw = floor((cxZ + halfWZ) / TILE_PX).toLong()
            if (maxTxRaw - minTxRaw >= nLong) {
                maxTxRaw = minTxRaw + nLong - 1L
            }
            val maxIdx = (n - 1).coerceAtLeast(0)
            val minTy = floor((cyZ - halfHZ) / TILE_PX).toInt().coerceIn(0, maxIdx)
            val maxTy = floor((cyZ + halfHZ) / TILE_PX).toInt().coerceIn(0, maxIdx)
            val dstDim = max(1, ceil(tileDrawPx + 0.5).toInt())

            for (ty in minTy..maxTy) {
                for (txRaw in minTxRaw..maxTxRaw) {
                    val tx = ((txRaw % nLong + nLong) % nLong).toInt()
                    var resolvedBmp: ImageBitmap? = null
                    var resolvedShift = 0
                    for (ancZ in targetZ downTo 0) {
                        val shift = targetZ - ancZ
                        val ax = tx ushr shift
                        val ay = ty ushr shift
                        val key = "$pubKey:$ancZ:$ax:$ay"
                        val hit = synchronized(mapTileBitmapCache) {
                            mapTileBitmapCache.get(key)
                                ?: mapTileBitmapCache.get(":$ancZ:$ax:$ay")
                        }
                        if (hit != null) {
                            resolvedBmp = hit
                            resolvedShift = shift
                            break
                        }
                    }
                    val bmp = resolvedBmp ?: continue
                    val txZ = tx.toDouble() * TILE_PX
                    val tyZ = ty.toDouble() * TILE_PX
                    val dcx = wrappedWorldDeltaX(txZ + 128.0, cxZ, worldZPx)
                    val dstX = (w * 0.5 + (dcx - 128.0) * scale).roundToInt()
                    val dstY = (h * 0.5 + (tyZ - cyZ) * scale).roundToInt()

                    val srcX: Int
                    val srcY: Int
                    val srcW: Int
                    val srcH: Int
                    if (resolvedShift == 0) {
                        srcX = 0
                        srcY = 0
                        srcW = bmp.width
                        srcH = bmp.height
                    } else {
                        val span = (1 shl resolvedShift).toFloat()
                        val mask = (1 shl resolvedShift) - 1
                        val subX = (tx and mask).toFloat()
                        val subY = (ty and mask).toFloat()
                        srcX = ((subX / span) * bmp.width).roundToInt().coerceIn(0, max(0, bmp.width - 1))
                        srcY = ((subY / span) * bmp.height).roundToInt().coerceIn(0, max(0, bmp.height - 1))
                        srcW = ((1f / span) * bmp.width).roundToInt()
                            .coerceIn(1, max(1, bmp.width - srcX))
                        srcH = ((1f / span) * bmp.height).roundToInt()
                            .coerceIn(1, max(1, bmp.height - srcY))
                    }

                    drawImage(
                        image = bmp,
                        srcOffset = IntOffset(srcX, srcY),
                        srcSize = IntSize(srcW, srcH),
                        dstOffset = IntOffset(dstX, dstY),
                        dstSize = IntSize(dstDim, dstDim),
                        filterQuality = FilterQuality.Medium
                    )
                }
            }

            // Track Polylines (e.g. live ADS-B flight tracks or routes)
            val worldContPx = TILE_PX * 2.0.pow(zoom)
            val (cxCont, cyCont) = latLonToWorldPx(centerLat, centerLon, zoom)
            for (track in map.tracks) {
                if (track.points.size < 2) continue
                val strokeColor = parseHexColorOrDefault(track.colorHex, primaryColor)
                val path = Path()
                var prevSx: Float? = null
                for (pt: UiMapPoint in track.points) {
                    val (wx, wy) = latLonToWorldPx(pt.lat, pt.lon, zoom)
                    val dx = wrappedWorldDeltaX(wx, cxCont, worldContPx)
                    val sx = (w * 0.5 + dx).toFloat()
                    val sy = (h * 0.5 + (wy - cyCont)).toFloat()
                    if (prevSx == null || abs(sx - prevSx) > (size.width * 0.75f)) {
                        path.moveTo(sx, sy)
                    } else {
                        path.lineTo(sx, sy)
                    }
                    prevSx = sx
                }
                drawPath(
                    path = path,
                    color = Color.Black.copy(alpha = 0.38f),
                    style = Stroke(width = 7f, cap = StrokeCap.Round, join = StrokeJoin.Round)
                )
                drawPath(
                    path = path,
                    color = strokeColor,
                    style = Stroke(width = 4f, cap = StrokeCap.Round, join = StrokeJoin.Round)
                )
            }
        }

        // 2. Interactive Custom-Icon Marker Pins Layer
        val density = LocalDensity.current
        val wPx = viewportSize.width.toDouble()
        val hPx = viewportSize.height.toDouble()
        val worldContPx = TILE_PX * 2.0.pow(zoom)
        val (cxCont, cyCont) = latLonToWorldPx(centerLat, centerLon, zoom)

        map.markers.forEach { marker ->
            val (wx, wy) = latLonToWorldPx(marker.lat, marker.lon, zoom)
            val dx = wrappedWorldDeltaX(wx, cxCont, worldContPx)
            val sx = wPx * 0.5 + dx
            val sy = hPx * 0.5 + (wy - cyCont)
            if (sx >= -48.0 && sx <= wPx + 48.0 && sy >= -48.0 && sy <= hPx + 48.0) {
                val isSelected = marker.markerId == selectedMarkerId
                val pinTint = parseHexColorOrDefault(marker.colorHex, primaryColor)
                val pinDp = if (isSelected) 40.dp else 34.dp
                val halfPinPx = with(density) { (pinDp * 0.5f).toPx() }

                DisableSelection {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        modifier = Modifier
                            .offset {
                                IntOffset(
                                    (sx - halfPinPx).roundToInt(),
                                    (sy - halfPinPx).roundToInt()
                                )
                            }
                            .clickable {
                                onSelectMarker(marker.markerId)
                            }
                    ) {
                        Surface(
                            shape = CircleShape,
                            color = if (isSelected) pinTint else MaterialTheme.colorScheme.surface,
                            border = BorderStroke(
                                if (isSelected) 2.5.dp else 1.8.dp,
                                if (isSelected) Color.White else pinTint
                            ),
                            modifier = Modifier
                                .size(if (isSelected) 40.dp else 34.dp)
                                .shadow(if (isSelected) 8.dp else 4.dp, CircleShape)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                val rot = marker.headingDeg?.toFloat()
                                Text(
                                    text = marker.icon.ifBlank { "📍" },
                                    fontSize = if (isSelected) 19.sp else 16.sp,
                                    modifier = if (rot != null && marker.icon == "✈️") {
                                        // Airplane emoji points NE (~45°) by default
                                        Modifier.rotate(rot - 45f)
                                    } else {
                                        Modifier
                                    }
                                )
                            }
                        }
                        if (isSelected || zoom >= 11.5 || map.markers.size <= 8) {
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = MaterialTheme.colorScheme.surface.copy(alpha = 0.92f),
                                border = BorderStroke(
                                    0.5.dp,
                                    MaterialTheme.colorScheme.outlineVariant
                                ),
                                modifier = Modifier
                                    .padding(top = 2.dp)
                                    .widthIn(max = 136.dp)
                            ) {
                                Text(
                                    text = marker.title,
                                    style = MaterialTheme.typography.labelSmall,
                                    fontWeight = if (isSelected) FontWeight.Bold else FontWeight.Medium,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                                )
                            }
                        }
                    }
                }
            }
        }

        // 3. Top-Left Title Banner in Fullscreen Mode (or compact status pill for embedded live-location cards)
        if (isFullscreen) {
            DisableSelection {
                Surface(
                    shape = RoundedCornerShape(22.dp),
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.94f),
                    shadowElevation = 4.dp,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(start = 16.dp, top = 40.dp)
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier.padding(start = 6.dp, end = 14.dp, top = 4.dp, bottom = 4.dp)
                    ) {
                        IconButton(
                            onClick = onToggleFullscreen,
                            modifier = Modifier.size(32.dp)
                        ) {
                            Icon(Icons.Default.Close, contentDescription = "Close Fullscreen Map")
                        }
                        Text(
                            text = map.title.ifBlank { "Map" },
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold
                        )
                    }
                }
            }
        } else if (showEmbeddedTitlePill && map.title.isNotBlank()) {
            DisableSelection {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.88f),
                    shadowElevation = 2.dp,
                    modifier = Modifier
                        .align(Alignment.TopStart)
                        .padding(start = 10.dp, top = 10.dp, end = 52.dp)
                ) {
                    Text(
                        text = map.title,
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp)
                    )
                }
            }
        }

        // 4. Floating Map Controls (+ / − / ⊡ Fit / Fullscreen)
        DisableSelection {
            Column(
                verticalArrangement = Arrangement.spacedBy(6.dp),
                modifier = Modifier
                    .align(Alignment.TopEnd)
                    .padding(
                        end = 10.dp,
                        top = if (isFullscreen) 40.dp else 10.dp
                    )
            ) {
                MapControlPillButton(label = "+") {
                    val nz = (floor(zoom) + 1.0).coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM)
                    onUpdateCamera(centerLat, centerLon, nz, true)
                }
                MapControlPillButton(label = "−") {
                    val nz = (ceil(zoom) - 1.0).coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM)
                    onUpdateCamera(centerLat, centerLon, nz, true)
                }
                if (map.markers.isNotEmpty() || map.tracks.isNotEmpty()) {
                    MapControlPillButton(label = "⊡") {
                        val (fLat, fLon, fZ) = computeAutoFitCamera(
                            map,
                            viewportSize.width.toFloat(),
                            viewportSize.height.toFloat()
                        )
                        onUpdateCamera(fLat, fLon, fZ.coerceIn(MIN_MAP_ZOOM, MAX_MAP_ZOOM), false)
                    }
                }
                MapControlPillButton(label = if (isFullscreen) "✕" else "⛶") {
                    onToggleFullscreen()
                }
            }
        }

        // 5. OpenStreetMap Attribution Pill (Bottom-End, shifts above Place Card when open)
        if (selectedMarker == null) {
            DisableSelection {
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = MaterialTheme.colorScheme.surface.copy(alpha = 0.82f),
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(8.dp)
                ) {
                    Text(
                        text = if (tiles.isEmpty()) "Syncing tiles… · © OpenStreetMap" else "© OpenStreetMap",
                        style = MaterialTheme.typography.labelSmall,
                        fontSize = 10.sp,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                    )
                }
            }
        }

        // 6. Google Maps-Style Place Card Sheet on Marker Selection
        if (selectedMarker != null) {
            MapPlaceCardOverlay(
                tree = tree,
                marker = selectedMarker,
                callbacks = callbacks,
                onDismiss = { onSelectMarker(null) },
                onCenterHere = {
                    onUpdateCamera(selectedMarker.lat, selectedMarker.lon, max(zoom, 14.0), true)
                },
                onOpenInlineDoc = onOpenInlineDoc,
                modifier = Modifier
                    .align(Alignment.BottomCenter)
                    .fillMaxWidth()
                    .padding(if (isFullscreen) 16.dp else 8.dp)
            )
        }
    }
}

@Composable
private fun MapControlPillButton(
    label: String,
    onClick: () -> Unit
) {
    Surface(
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surface.copy(alpha = 0.92f),
        shadowElevation = 3.dp,
        border = BorderStroke(0.5.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .size(34.dp)
            .clickable { onClick() }
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(
                text = label,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )
        }
    }
}

@Composable
private fun MapPlaceCardOverlay(
    tree: UiTree,
    marker: UiMapMarker,
    callbacks: UiRenderCallbacks,
    onDismiss: () -> Unit,
    onCenterHere: () -> Unit,
    onOpenInlineDoc: (Int) -> Unit,
    modifier: Modifier = Modifier
) {
    val docNodeIdx = marker.docNode?.toInt()?.takeIf { it in tree.nodes.indices }
    val docUiNode = docNodeIdx?.let { tree.nodes[it] }
    val docKind = docUiNode?.kind as? UiKind.Document
    val coordLabel = remember(marker.lat, marker.lon) {
        String.format("%.5f, %.5f", marker.lat, marker.lon)
    }

    Surface(
        shape = RoundedCornerShape(16.dp),
        color = MaterialTheme.colorScheme.surface.copy(alpha = 0.97f),
        shadowElevation = 8.dp,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = modifier.heightIn(max = 220.dp)
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.weight(1f)
                ) {
                    Text(text = marker.icon.ifBlank { "📍" }, fontSize = 22.sp)
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = marker.title,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        if (marker.subtitle.isNotBlank()) {
                            Text(
                                text = marker.subtitle,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                }
                DisableSelection {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        marker.itemHandle?.let { h ->
                            PlusStackButton(
                                onStack = false,
                                sealedInStream = false,
                                onClick = { callbacks.onTapHandle(h) }
                            )
                        }
                        IconButton(
                            onClick = onDismiss,
                            modifier = Modifier.size(28.dp)
                        ) {
                            Icon(
                                Icons.Default.Close,
                                contentDescription = "Close Place Card",
                                modifier = Modifier.size(16.dp)
                            )
                        }
                    }
                }
            }

            if (marker.summaryMarkdown.isNotBlank()) {
                val cleanPreview = remember(marker.summaryMarkdown) {
                    marker.summaryMarkdown
                        .replace("**", "")
                        .replace("`", "")
                        .lines()
                        .filter { !it.trim().startsWith("[Read linked article]") }
                        .joinToString(" · ") { it.trim().removePrefix("- ") }
                }
                if (cleanPreview.isNotBlank()) {
                    Text(
                        text = cleanPreview,
                        style = MaterialTheme.typography.bodySmall,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }

            DisableSelection {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = coordLabel,
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.clickable {
                            callbacks.onCopyText?.invoke("Coordinates", coordLabel)
                            onCenterHere()
                        }
                    )

                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        marker.citationTarget?.takeIf { it.isNotBlank() }?.let { cit ->
                            OutlinedButton(
                                onClick = {
                                    callbacks.onOpenCitation?.invoke(cit, marker.itemHandle)
                                },
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                modifier = Modifier.height(30.dp)
                            ) {
                                Text("🔗 Article", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                        if (docNodeIdx != null && docKind != null) {
                            Button(
                                onClick = {
                                    onOpenInlineDoc(docNodeIdx)
                                },
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                modifier = Modifier.height(30.dp)
                            ) {
                                Text("📖 Details", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                    }
                }
            }
        }
    }
}
