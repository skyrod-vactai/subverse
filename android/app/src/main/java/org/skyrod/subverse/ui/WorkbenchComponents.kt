package org.skyrod.subverse.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.ui.layout.ContentScale
import org.skyrod.subverse.ffi.PublicIdentity
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Code
import androidx.compose.material.icons.filled.DataArray
import androidx.compose.material.icons.filled.DeleteOutline
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material.icons.filled.History
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.KeyboardArrowUp
import androidx.compose.material.icons.filled.LocalOffer
import androidx.compose.material.icons.filled.Numbers
import androidx.compose.material.icons.filled.Waves
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.UiTree

@Composable
fun ReceptionBarsButton(
    netState: HostNetworkState,
    peerCount: Int = 0,
    onClick: () -> Unit
) {
    val dark = isSystemInDarkTheme()
    val (barColor, activeBars) = when {
        !netState.online -> (if (dark) Color(0xFFF87171) else Color(0xFFDC2626)) to 0
        peerCount == 0 -> (if (dark) Color(0xFFFBBF24) else Color(0xFFD97706)) to 1
        netState.metered -> (if (dark) Color(0xFFFBBF24) else Color(0xFFD97706)) to 3
        else -> (if (dark) Color(0xFF4ADE80) else Color(0xFF16A34A)) to 4
    }
    val inactiveColor = MaterialTheme.colorScheme.outlineVariant

    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(10.dp),
        color = Color.Transparent
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 6.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(5.dp)
        ) {
            Box(
                modifier = Modifier
                    .size(7.dp)
                    .clip(CircleShape)
                    .background(barColor)
            )
            Canvas(modifier = Modifier.size(width = 18.dp, height = 14.dp)) {
                val barWidth = 3.dp.toPx()
                val gap = 1.6.dp.toPx()
                val heights = listOf(0.35f, 0.55f, 0.78f, 1.0f)
                heights.forEachIndexed { idx, frac ->
                    val h = size.height * frac
                    val x = idx * (barWidth + gap)
                    val y = size.height - h
                    drawRoundRect(
                        color = if (idx < activeBars) barColor else inactiveColor,
                        topLeft = Offset(x, y),
                        size = Size(barWidth, h),
                        cornerRadius = CornerRadius(2f, 2f)
                    )
                }
            }
            if (peerCount > 0) {
                Surface(
                    shape = CircleShape,
                    color = MaterialTheme.colorScheme.primaryContainer
                ) {
                    Text(
                        text = "$peerCount",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.onPrimaryContainer,
                        modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                    )
                }
            }
        }
    }
}

@Composable
fun PersonaBadgeButton(
    isAnonymous: Boolean,
    identity: PublicIdentity? = null,
    onClick: () -> Unit
) {
    val accent = MaterialTheme.colorScheme.primary
    val avatarBmp = rememberDecodedBitmap(identity?.avatarBytes)
    val initials = identity?.initials?.ifBlank { "SV" } ?: "SV"
    val shortName = identity?.displayName
        ?.trim()
        ?.substringBefore(' ')
        ?.ifBlank { "Profile" }
        ?: "Profile"

    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = if (isAnonymous) {
            MaterialTheme.colorScheme.surfaceVariant
        } else {
            accent.copy(alpha = 0.14f)
        },
        border = BorderStroke(
            1.dp,
            if (isAnonymous) MaterialTheme.colorScheme.outlineVariant else accent.copy(alpha = 0.45f)
        )
    ) {
        Row(
            modifier = Modifier.padding(start = 4.dp, end = 10.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp)
        ) {
            if (isAnonymous) {
                Box(
                    modifier = Modifier
                        .size(24.dp)
                        .clip(CircleShape)
                        .background(Color(0xFF1F2937)),
                    contentAlignment = Alignment.Center
                ) {
                    CloakedSilhouetteIcon(
                        tint = Color(0xFFF3F4F6),
                        modifier = Modifier.size(15.dp)
                    )
                }
                Text(
                    text = "Anon",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium
                )
            } else {
                if (avatarBmp != null) {
                    Image(
                        bitmap = avatarBmp,
                        contentDescription = identity?.displayName,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .size(24.dp)
                            .clip(CircleShape)
                    )
                } else if (!identity?.address.isNullOrBlank()) {
                    VisualHashAvatar(
                        rootId = identity!!.address,
                        size = 24.dp
                    )
                } else {
                    Box(
                        modifier = Modifier
                            .size(24.dp)
                            .clip(CircleShape)
                            .background(accent),
                        contentAlignment = Alignment.Center
                    ) {
                        Text(
                            text = initials,
                            color = MaterialTheme.colorScheme.onPrimary,
                            style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.Bold
                        )
                    }
                }
                Text(
                    text = shortName,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
        }
    }
}

@Composable
fun CloakedSilhouetteIcon(tint: Color, modifier: Modifier = Modifier) {
    Canvas(modifier = modifier) {
        val w = size.width
        val h = size.height
        val hood = Path().apply {
            moveTo(w * 0.5f, h * 0.08f)
            cubicTo(w * 0.22f, h * 0.08f, w * 0.16f, h * 0.36f, w * 0.15f, h * 0.52f)
            lineTo(w * 0.08f, h * 0.90f)
            lineTo(w * 0.92f, h * 0.90f)
            lineTo(w * 0.85f, h * 0.52f)
            cubicTo(w * 0.84f, h * 0.36f, w * 0.78f, h * 0.08f, w * 0.5f, h * 0.08f)
            close()
        }
        drawPath(hood, color = tint)
        drawOval(
            color = Color(0xFF111827),
            topLeft = Offset(w * 0.28f, h * 0.24f),
            size = Size(w * 0.44f, h * 0.28f)
        )
    }
}

@Composable
fun TypeIconBadge(typeName: String, hue: UShort) {
    val dark = isSystemInDarkTheme()
    val lightness = if (dark) 0.68f else 0.44f
    val color = Color.hsl(hue.toFloat() % 360f, 0.75f, lightness)
    val icon = when (typeName.lowercase()) {
        "pipe" -> Icons.AutoMirrored.Filled.ArrowForward
        "stream" -> Icons.Default.Waves
        "list", "collection" -> Icons.Default.DataArray
        "photo", "image" -> Icons.Default.Image
        "audio", "voice", "voicenote" -> Icons.Default.AudioFile
        "file", "attachment", "storedfile", "rawfile" -> Icons.Default.DataArray
        "document", "documentsummary", "article", "blogpost" -> Icons.Default.Edit
        "product" -> Icons.Default.LocalOffer
        "program" -> Icons.Default.Code
        "number" -> Icons.Default.Numbers
        else -> Icons.Default.DataArray
    }

    Box(
        modifier = Modifier
            .size(22.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(color.copy(alpha = 0.18f))
            .border(1.dp, color.copy(alpha = 0.45f), RoundedCornerShape(6.dp)),
        contentAlignment = Alignment.Center
    ) {
        Icon(
            imageVector = icon,
            contentDescription = typeName,
            tint = color,
            modifier = Modifier.size(14.dp)
        )
    }
}

@Composable
fun StackWorkbenchDock(
    pills: List<StackPill>,
    selectedSlot: Int,
    expanded: Boolean,
    inspectedTree: UiTree?,
    suggestedWords: List<SuggestedWord>,
    isWorkspace: Boolean,
    hasLocalInput: Boolean = true,
    isKcatsMode: Boolean,
    composerText: String,
    weaveTitle: String,
    isRecording: Boolean = false,
    recordingElapsedMs: Long = 0L,
    recordingBars: List<Int> = emptyList(),
    uiCallbacks: UiRenderCallbacks,
    onDockTopYChanged: (Float) -> Unit,
    onPillDragUpdate: (StackPill?, Offset?) -> Unit,
    onPillDropAtRoot: (Int, Offset) -> Unit,
    onSendSlotToWeave: (Int) -> Unit,
    onToggleExpand: () -> Unit,
    onSelectSlot: (Int) -> Unit,
    onDropSlot: (Int) -> Unit,
    onReorderStack: (Int, Int) -> Unit,
    onPutIntoContainer: (Int, Int) -> Unit,
    onOpenHistory: () -> Unit,
    onRunWord: (String) -> Unit,
    onToggleInputMode: () -> Unit,
    onComposerChange: (String) -> Unit,
    onSubmitInput: () -> Unit,
    onStartVoiceRecording: () -> Unit = {},
    onStopVoiceRecording: () -> Unit = {},
    onCancelVoiceRecording: () -> Unit = {},
    onOpenDocComposer: () -> Unit = {},
    onPickImage: () -> Unit = {},
    onAttachFile: () -> Unit = {}
) {
    val dark = isSystemInDarkTheme()
    val accent = MaterialTheme.colorScheme.primary
    val onAccent = MaterialTheme.colorScheme.onPrimary
    val peerAccent = if (dark) Color(0xFFF59E0B) else Color(0xFFB45309)
    val onPeerAccent = if (dark) Color(0xFF1C1305) else Color.White
    val canUseInputDock = !isWorkspace && hasLocalInput
    val effectiveKcats = !canUseInputDock || isKcatsMode

    var editMode by remember { mutableStateOf(false) }
    var movingIdx by remember(pills.size, editMode) { mutableStateOf<Int?>(null) }

    var textFieldValue by remember {
        mutableStateOf(TextFieldValue(text = composerText, selection = TextRange(composerText.length)))
    }
    LaunchedEffect(composerText) {
        if (textFieldValue.text != composerText) {
            textFieldValue = TextFieldValue(
                text = composerText,
                selection = TextRange(composerText.length)
            )
        }
    }

    val showStackPanel = pills.isNotEmpty() || effectiveKcats
    val isExpandedOpen = showStackPanel && expanded && inspectedTree != null
    val screenHeightDp = LocalConfiguration.current.screenHeightDp
    val expandedHeight = (screenHeightDp * 0.67f).dp

    Surface(
        tonalElevation = 2.dp,
        shadowElevation = 6.dp,
        color = MaterialTheme.colorScheme.surface,
        modifier = Modifier.onGloballyPositioned { coords ->
            onDockTopYChanged(coords.positionInRoot().y)
        }
    ) {
        Column(
            modifier = if (isExpandedOpen) {
                Modifier
                    .fillMaxWidth()
                    .height(expandedHeight)
            } else {
                Modifier.fillMaxWidth()
            }
        ) {
            HorizontalDivider()

            if (showStackPanel) {
                Column(
                    modifier = (if (isExpandedOpen) Modifier.weight(1f) else Modifier)
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f))
                ) {
                    // Stack Header
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 4.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            modifier = Modifier.clickable { onToggleExpand() }
                        ) {
                            Icon(
                                imageVector = if (expanded) Icons.Default.KeyboardArrowDown else Icons.Default.KeyboardArrowUp,
                                contentDescription = "Toggle Stack Canvas",
                                modifier = Modifier.size(18.dp)
                            )
                            Text(
                                text = "Stack",
                                style = MaterialTheme.typography.labelLarge,
                                fontWeight = FontWeight.SemiBold
                            )
                            Surface(
                                shape = CircleShape,
                                color = MaterialTheme.colorScheme.secondaryContainer
                            ) {
                                Text(
                                    text = pills.size.toString(),
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace,
                                    modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp)
                                )
                            }
                            if (canUseInputDock && pills.any { it.canSendToWeave } && !editMode) {
                                Text(
                                    text = "Hold & drag ↑ to send",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }

                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp),
                            modifier = Modifier.horizontalScroll(rememberScrollState())
                        ) {
                            DockMiniChip(
                                label = "📝",
                                active = false,
                                onClick = onOpenDocComposer
                            )
                            DockMiniChip(
                                label = if (isRecording) "⏹" else "🎙️",
                                active = isRecording,
                                onClick = if (isRecording) onStopVoiceRecording else onStartVoiceRecording
                            )
                            DockMiniChip(
                                label = "🖼️",
                                active = false,
                                onClick = onPickImage
                            )
                            DockMiniChip(
                                label = "📎",
                                active = false,
                                onClick = onAttachFile
                            )

                            Surface(
                                onClick = {
                                    editMode = !editMode
                                    movingIdx = null
                                },
                                shape = RoundedCornerShape(8.dp),
                                color = if (editMode) accent else MaterialTheme.colorScheme.surface,
                                border = BorderStroke(
                                    1.dp,
                                    if (editMode) accent else MaterialTheme.colorScheme.outlineVariant
                                )
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    Icon(
                                        Icons.Default.Edit,
                                        contentDescription = "Edit Stack",
                                        modifier = Modifier.size(13.dp),
                                        tint = if (editMode) onAccent else MaterialTheme.colorScheme.onSurface
                                    )
                                    Text(
                                        text = "Edit",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (editMode) onAccent else MaterialTheme.colorScheme.onSurface
                                    )
                                }
                            }

                            IconButton(
                                onClick = { if (pills.isNotEmpty()) onDropSlot(0) },
                                modifier = Modifier.size(28.dp)
                            ) {
                                Icon(
                                    Icons.Default.DeleteOutline,
                                    contentDescription = "Drop ToS",
                                    modifier = Modifier.size(16.dp)
                                )
                            }

                            IconButton(
                                onClick = onOpenHistory,
                                modifier = Modifier.size(28.dp)
                            ) {
                                Icon(
                                    Icons.Default.History,
                                    contentDescription = "REPL History",
                                    modifier = Modifier.size(16.dp)
                                )
                            }
                        }
                    }

                    if (editMode) {
                        Text(
                            text = if (movingIdx == null) {
                                "Edit mode: tap an item to move, then tap a gap to reorder, a container to 📮, or 🗑️"
                            } else {
                                "Moving #${movingIdx!! + 1}: tap a gap to insert, a container to 📮 put, ↑ Send, or 🗑️"
                            },
                            style = MaterialTheme.typography.labelSmall,
                            color = accent,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp)
                        )
                    }

                    // Horizontally Scrollable Thin Stack Strip (ToS at index 0 on Left)
                    val pillBounds = remember { mutableStateMapOf<Int, Rect>() }
                    var dragSourceIdx by remember { mutableStateOf<Int?>(null) }
                    var hoveredTargetIdx by remember { mutableStateOf<Int?>(null) }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        if (pills.isEmpty()) {
                            Text(
                                text = "Empty stack",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        } else {
                            if (editMode) {
                                GapTargetSlot(
                                    active = movingIdx != null && movingIdx != 0,
                                    accent = accent,
                                    onClick = {
                                        movingIdx?.let { src ->
                                            onReorderStack(src, 0)
                                            movingIdx = null
                                        }
                                    }
                                )
                            }

                            pills.forEachIndexed { idx, pill ->
                                val isSelected = expanded && idx == selectedSlot
                                val isMovingThis = movingIdx == idx
                                val isDragTargetCandidate =
                                    dragSourceIdx != null && dragSourceIdx != idx && pill.isContainer
                                val isDragHoveredTarget =
                                    isDragTargetCandidate && hoveredTargetIdx == idx
                                val canAcceptPut =
                                    (editMode && movingIdx != null && movingIdx != idx && pill.isContainer) ||
                                        isDragHoveredTarget
                                var pillRootOrigin by remember { mutableStateOf(Offset.Zero) }
                                var dragTouchRoot by remember { mutableStateOf(Offset.Zero) }

                                Surface(
                                    onClick = {
                                        if (editMode) {
                                            val src = movingIdx
                                            if (src == null) {
                                                movingIdx = idx
                                            } else if (src == idx) {
                                                movingIdx = null
                                            } else if (pill.isContainer) {
                                                onPutIntoContainer(src, idx)
                                                movingIdx = null
                                            } else {
                                                movingIdx = idx
                                            }
                                        } else {
                                            onSelectSlot(idx)
                                        }
                                    },
                                    shape = RoundedCornerShape(12.dp),
                                    color = when {
                                        isMovingThis || isDragHoveredTarget -> accent.copy(alpha = 0.18f)
                                        else -> MaterialTheme.colorScheme.surface
                                    },
                                    border = BorderStroke(
                                        width = if (isSelected || canAcceptPut || isMovingThis) 2.dp else 1.dp,
                                        color = when {
                                            canAcceptPut -> accent
                                            isDragTargetCandidate -> accent.copy(alpha = 0.5f)
                                            isSelected -> accent
                                            else -> MaterialTheme.colorScheme.outlineVariant
                                        }
                                    ),
                                    modifier = Modifier
                                        .onGloballyPositioned { coords ->
                                            pillRootOrigin = coords.positionInRoot()
                                            pillBounds[idx] = coords.boundsInRoot()
                                        }
                                        .pointerInput(idx, pill, pills.size) {
                                            detectDragGesturesAfterLongPress(
                                                onDragStart = { startOffset ->
                                                    dragSourceIdx = idx
                                                    hoveredTargetIdx = null
                                                    dragTouchRoot = pillRootOrigin + startOffset
                                                    onPillDragUpdate(pill, dragTouchRoot)
                                                },
                                                onDrag = { change, dragAmount ->
                                                    change.consume()
                                                    dragTouchRoot += dragAmount
                                                    hoveredTargetIdx = pills.indices.firstOrNull { targetIdx ->
                                                        targetIdx != idx &&
                                                            pillBounds[targetIdx]?.contains(dragTouchRoot) == true
                                                    }
                                                    onPillDragUpdate(pill, dragTouchRoot)
                                                },
                                                onDragEnd = {
                                                    val dropTarget = hoveredTargetIdx
                                                    val targetPill = dropTarget?.let { pills.getOrNull(it) }
                                                    if (dropTarget != null && dropTarget != idx && targetPill?.isContainer == true) {
                                                        onPutIntoContainer(idx, dropTarget)
                                                    } else {
                                                        onPillDropAtRoot(idx, dragTouchRoot)
                                                    }
                                                    dragSourceIdx = null
                                                    hoveredTargetIdx = null
                                                    onPillDragUpdate(null, null)
                                                },
                                                onDragCancel = {
                                                    dragSourceIdx = null
                                                    hoveredTargetIdx = null
                                                    onPillDragUpdate(null, null)
                                                }
                                            )
                                        }
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                                    ) {
                                        if (isEmptyListPill(pill)) {
                                            Text(
                                                text = "🔳",
                                                style = MaterialTheme.typography.labelLarge
                                            )
                                        } else {
                                            TypeIconBadge(typeName = pill.typeName, hue = pill.typeHue)
                                            Text(
                                                text = pill.summary,
                                                style = MaterialTheme.typography.labelMedium,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                                modifier = Modifier.width(width = 110.dp)
                                            )
                                        }
                                    }
                                }

                                if (editMode) {
                                    GapTargetSlot(
                                        active = movingIdx != null && movingIdx != idx && movingIdx != idx + 1,
                                        accent = accent,
                                        onClick = {
                                            movingIdx?.let { src ->
                                                val dest = if (idx + 1 > src) idx else idx + 1
                                                onReorderStack(src, dest)
                                                movingIdx = null
                                            }
                                        }
                                    )
                                } else {
                                    Spacer(modifier = Modifier.width(6.dp))
                                }
                            }

                            if (editMode && movingIdx != null) {
                                val srcIdx = movingIdx!!
                                val srcPill = pills.getOrNull(srcIdx)
                                if (canUseInputDock && srcPill?.canSendToWeave == true) {
                                    Surface(
                                        onClick = {
                                            onSendSlotToWeave(srcIdx)
                                            movingIdx = null
                                        },
                                        shape = RoundedCornerShape(10.dp),
                                        border = BorderStroke(1.dp, accent),
                                        color = accent.copy(alpha = 0.14f),
                                        modifier = Modifier.padding(start = 6.dp)
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                                        ) {
                                            Icon(
                                                Icons.Default.ArrowUpward,
                                                contentDescription = "Send to weave",
                                                tint = accent,
                                                modifier = Modifier.size(14.dp)
                                            )
                                            Text(
                                                text = "Send",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = accent,
                                                fontWeight = FontWeight.SemiBold
                                            )
                                        }
                                    }
                                }

                                Surface(
                                    onClick = {
                                        onDropSlot(srcIdx)
                                        movingIdx = null
                                    },
                                    shape = RoundedCornerShape(10.dp),
                                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error),
                                    color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.4f),
                                    modifier = Modifier.padding(start = 6.dp)
                                ) {
                                    Text(
                                        text = "🗑️",
                                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                                    )
                                }
                            }
                        }
                    }

                    // Expandable Master-Detail Stack Object Canvas (occupies remaining 2/3 dock height)
                    if (isExpandedOpen) {
                        Column(
                            modifier = Modifier
                                .weight(1f)
                                .fillMaxWidth()
                                .background(MaterialTheme.colorScheme.surface)
                        ) {
                            HorizontalDivider()
                            Box(
                                modifier = Modifier
                                    .weight(1f)
                                    .fillMaxWidth()
                                    .verticalScroll(rememberScrollState())
                                    .padding(12.dp)
                            ) {
                                inspectedTree?.let { tree ->
                                    UiTreeView(
                                        tree = tree,
                                        callbacks = uiCallbacks.copy(inStackInspector = true)
                                    )
                                }
                            }
                        }
                    }

                    HorizontalDivider()
                }
            }

            // [spec]-Matched Suggested Words Row
            if (suggestedWords.isNotEmpty()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 6.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    suggestedWords.forEach { w ->
                        if (w.isPrimary || w.isPeerWord) {
                            val chipContainer = if (w.isPeerWord) {
                                if (w.isPrimary) peerAccent else peerAccent.copy(alpha = 0.16f)
                            } else {
                                accent
                            }
                            val chipContent = if (w.isPeerWord) {
                                if (w.isPrimary) onPeerAccent else peerAccent
                            } else {
                                onAccent
                            }
                            val chipBorder = if (w.isPeerWord && !w.isPrimary) {
                                BorderStroke(1.dp, peerAccent)
                            } else {
                                null
                            }
                            Button(
                                onClick = { onRunWord(w.word) },
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                border = chipBorder,
                                colors = ButtonDefaults.buttonColors(
                                    containerColor = chipContainer,
                                    contentColor = chipContent
                                ),
                                modifier = Modifier.height(32.dp)
                            ) {
                                Text(
                                    text = w.label,
                                    fontFamily = FontFamily.Monospace,
                                    style = MaterialTheme.typography.labelMedium
                                )
                            }
                        } else {
                            OutlinedButton(
                                onClick = { onRunWord(w.word) },
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                modifier = Modifier.height(32.dp)
                            ) {
                                Text(
                                    text = w.label,
                                    fontFamily = FontFamily.Monospace,
                                    style = MaterialTheme.typography.labelMedium
                                )
                            }
                        }
                    }
                }
                HorizontalDivider()
            }

            if (isRecording) {
                Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                    RecordingBanner(
                        elapsedMs = recordingElapsedMs,
                        liveBars = recordingBars,
                        onCancel = onCancelVoiceRecording,
                        onStopToStack = onStopVoiceRecording
                    )
                }
                HorizontalDivider()
            } else if (!showStackPanel && canUseInputDock) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 5.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    DockMiniChip(label = "📝 New Doc", active = false, onClick = onOpenDocComposer)
                    DockMiniChip(label = "🎙️ Voice Note", active = false, onClick = onStartVoiceRecording)
                    DockMiniChip(label = "🖼️ Image", active = false, onClick = onPickImage)
                    DockMiniChip(label = "📎 File", active = false, onClick = onAttachFile)
                }
                HorizontalDivider()
            }

            // Input Composer (REPL-only in Personal Workspace or read-only weaves; Input / kcats toggle when local-input is active)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                if (!canUseInputDock) {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.7f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                    ) {
                        Text(
                            text = if (isWorkspace) ">_ REPL" else ">_ kcats",
                            style = MaterialTheme.typography.labelMedium,
                            fontFamily = FontFamily.Monospace,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 10.dp)
                        )
                    }
                } else {
                    Surface(
                        onClick = onToggleInputMode,
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                    ) {
                        Text(
                            text = if (effectiveKcats) ">_ kcats" else "💬 Input",
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 10.dp)
                        )
                    }
                }

                OutlinedTextField(
                    value = textFieldValue,
                    onValueChange = { next ->
                        textFieldValue = next
                        if (next.text != composerText) {
                            onComposerChange(next.text)
                        }
                    },
                    singleLine = false,
                    maxLines = 4,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Send),
                    keyboardActions = KeyboardActions(onSend = { onSubmitInput() }),
                    placeholder = {
                        Text(
                            text = if (effectiveKcats) "Evaluate kcats…" else "Send to $weaveTitle…",
                            style = MaterialTheme.typography.bodySmall
                        )
                    },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(
                        fontFamily = if (effectiveKcats) FontFamily.Monospace else FontFamily.Default
                    ),
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .weight(1f)
                        .onPreviewKeyEvent { keyEvent ->
                            if (keyEvent.type == KeyEventType.KeyDown &&
                                (keyEvent.key == Key.Enter || keyEvent.key == Key.NumPadEnter)
                            ) {
                                if (keyEvent.isShiftPressed) {
                                    val sel = textFieldValue.selection
                                    val start = sel.min.coerceIn(0, textFieldValue.text.length)
                                    val end = sel.max.coerceIn(0, textFieldValue.text.length)
                                    val updatedText = buildString {
                                        append(textFieldValue.text.substring(0, start))
                                        append('\n')
                                        append(textFieldValue.text.substring(end))
                                    }
                                    val updatedVal = TextFieldValue(
                                        text = updatedText,
                                        selection = TextRange(start + 1)
                                    )
                                    textFieldValue = updatedVal
                                    onComposerChange(updatedText)
                                    true
                                } else {
                                    onSubmitInput()
                                    true
                                }
                            } else {
                                false
                            }
                        }
                )

                Button(
                    onClick = onSubmitInput,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = accent,
                        contentColor = onAccent
                    ),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp)
                ) {
                    Text(
                        text = if (effectiveKcats) "Run" else "Send",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            }
        }
    }
}

@Composable
private fun DockMiniChip(
    label: String,
    active: Boolean,
    onClick: () -> Unit
) {
    val accent = MaterialTheme.colorScheme.primary
    Surface(
        onClick = onClick,
        shape = RoundedCornerShape(8.dp),
        color = if (active) accent.copy(alpha = 0.16f) else MaterialTheme.colorScheme.surface,
        border = BorderStroke(
            1.dp,
            if (active) accent else MaterialTheme.colorScheme.outlineVariant
        )
    ) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelSmall,
            color = if (active) accent else MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
        )
    }
}

@Composable
private fun GapTargetSlot(active: Boolean, accent: Color, onClick: () -> Unit) {
    // Widened >50% reorder gap slot in Edit Mode!
    Box(
        modifier = Modifier
            .width(22.dp)
            .height(34.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(if (active) accent.copy(alpha = 0.16f) else Color.Transparent)
            .clickable(enabled = active, onClick = onClick),
        contentAlignment = Alignment.Center
    ) {
        if (active) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .height(22.dp)
                    .clip(CircleShape)
                    .background(accent)
            )
        }
    }
}
