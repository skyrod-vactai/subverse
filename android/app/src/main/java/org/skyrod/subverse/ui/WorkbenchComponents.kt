package org.skyrod.subverse.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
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
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.UiTree

private val PrimaryBlue = Color(0xFF2563EB)

@Composable
fun ReceptionBarsButton(
    netState: HostNetworkState,
    onClick: () -> Unit
) {
    val (barColor, activeBars) = when {
        !netState.online -> Color(0xFFDC2626) to 0
        netState.metered -> Color(0xFFD97706) to 2
        else -> Color(0xFF16A34A) to 4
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
        }
    }
}

@Composable
fun PersonaBadgeButton(
    isAnonymous: Boolean,
    onClick: () -> Unit
) {
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = if (isAnonymous) {
            MaterialTheme.colorScheme.surfaceVariant
        } else {
            PrimaryBlue.copy(alpha = 0.12f)
        },
        border = BorderStroke(
            1.dp,
            if (isAnonymous) MaterialTheme.colorScheme.outlineVariant else PrimaryBlue.copy(alpha = 0.45f)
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
                Box(
                    modifier = Modifier
                        .size(24.dp)
                        .clip(CircleShape)
                        .background(PrimaryBlue),
                    contentAlignment = Alignment.Center
                ) {
                    Text(
                        text = "AM",
                        color = Color.White,
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.Bold
                    )
                }
                Text(
                    text = "Alex",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.Medium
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
    val color = Color.hsl(hue.toFloat() % 360f, 0.72f, 0.46f)
    val icon = when (typeName.lowercase()) {
        "pipe" -> Icons.AutoMirrored.Filled.ArrowForward
        "stream" -> Icons.Default.Waves
        "list", "collection" -> Icons.Default.DataArray
        "photo", "image" -> Icons.Default.Image
        "product" -> Icons.Default.LocalOffer
        "program" -> Icons.Default.Code
        "number" -> Icons.Default.Numbers
        else -> Icons.Default.DataArray
    }

    Box(
        modifier = Modifier
            .size(22.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(color.copy(alpha = 0.16f))
            .border(1.dp, color.copy(alpha = 0.4f), RoundedCornerShape(6.dp)),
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
    isKcatsMode: Boolean,
    composerText: String,
    chatTitle: String,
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
    onTapItemHandle: (String) -> Unit,
    onPayInvoice: (String) -> Unit
) {
    var editMode by remember { mutableStateOf(false) }
    var movingIdx by remember(pills.size, editMode) { mutableStateOf<Int?>(null) }

    val showStackPanel = pills.isNotEmpty() || isKcatsMode

    Surface(
        tonalElevation = 2.dp,
        shadowElevation = 6.dp,
        color = MaterialTheme.colorScheme.surface
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            HorizontalDivider()

            AnimatedVisibility(visible = showStackPanel) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f))
                ) {
                    // Clean Stack Header (no "ToS left", clean History clock icon)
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
                        }

                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Surface(
                                onClick = {
                                    editMode = !editMode
                                    movingIdx = null
                                },
                                shape = RoundedCornerShape(8.dp),
                                color = if (editMode) PrimaryBlue else MaterialTheme.colorScheme.surface,
                                border = BorderStroke(1.dp, if (editMode) PrimaryBlue else MaterialTheme.colorScheme.outlineVariant)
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
                                        tint = if (editMode) Color.White else MaterialTheme.colorScheme.onSurface
                                    )
                                    Text(
                                        text = "Edit",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (editMode) Color.White else MaterialTheme.colorScheme.onSurface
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
                                "Edit mode: tap an item to move, then tap a blue gap to reorder, a container to 📮, or 🗑️"
                            } else {
                                "Moving #${movingIdx!! + 1}: tap a gap to insert, tap a container to 📮 put, or tap 🗑️"
                            },
                            style = MaterialTheme.typography.labelSmall,
                            color = PrimaryBlue,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 2.dp)
                        )
                    }

                    // Horizontally Scrollable Thin Stack Strip (ToS at index 0 on Left + Expanded Edit Gaps)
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
                                val canAcceptPut = editMode && movingIdx != null && movingIdx != idx && pill.isContainer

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
                                        isMovingThis -> PrimaryBlue.copy(alpha = 0.18f)
                                        else -> MaterialTheme.colorScheme.surface
                                    },
                                    border = BorderStroke(
                                        width = if (isSelected || canAcceptPut || isMovingThis) 2.dp else 1.dp,
                                        color = when {
                                            canAcceptPut -> PrimaryBlue
                                            isSelected -> PrimaryBlue
                                            else -> MaterialTheme.colorScheme.outlineVariant
                                        }
                                    )
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 6.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                                    ) {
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

                                if (editMode) {
                                    GapTargetSlot(
                                        active = movingIdx != null && movingIdx != idx && movingIdx != idx + 1,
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
                                Surface(
                                    onClick = {
                                        movingIdx?.let { src ->
                                            onDropSlot(src)
                                            movingIdx = null
                                        }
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

                    // Expandable Master-Detail Stack Object Canvas
                    AnimatedVisibility(visible = expanded && inspectedTree != null) {
                        Column(
                            modifier = Modifier
                                .fillMaxWidth()
                                .background(MaterialTheme.colorScheme.surface)
                        ) {
                            HorizontalDivider()
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .heightIn(max = 280.dp)
                                    .verticalScroll(rememberScrollState())
                                    .padding(12.dp)
                            ) {
                                inspectedTree?.let { tree ->
                                    UiTreeView(
                                        tree = tree,
                                        onTapHandle = onTapItemHandle,
                                        onPayInvoice = onPayInvoice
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
                        if (w.isPrimary) {
                            Button(
                                onClick = { onRunWord(w.word) },
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                colors = ButtonDefaults.buttonColors(containerColor = PrimaryBlue),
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

            // Dual-Mode Input Composer (Chat vs kcats)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Surface(
                    onClick = onToggleInputMode,
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                ) {
                    Text(
                        text = if (isKcatsMode) ">_ kcats" else "💬 Chat",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 10.dp)
                    )
                }

                OutlinedTextField(
                    value = composerText,
                    onValueChange = onComposerChange,
                    singleLine = true,
                    placeholder = {
                        Text(
                            text = if (isKcatsMode) "Evaluate kcats…" else "Message $chatTitle…",
                            style = MaterialTheme.typography.bodySmall
                        )
                    },
                    textStyle = MaterialTheme.typography.bodyMedium.copy(
                        fontFamily = if (isKcatsMode) FontFamily.Monospace else FontFamily.Default
                    ),
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier.weight(1f)
                )

                Button(
                    onClick = onSubmitInput,
                    shape = RoundedCornerShape(12.dp),
                    colors = ButtonDefaults.buttonColors(containerColor = PrimaryBlue),
                    contentPadding = PaddingValues(horizontal = 14.dp, vertical = 10.dp)
                ) {
                    Text(
                        text = if (isKcatsMode) "Run" else "Send",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold
                    )
                }
            }
        }
    }
}

@Composable
private fun GapTargetSlot(active: Boolean, onClick: () -> Unit) {
    // Widened >50% reorder gap slot in Edit Mode!
    Box(
        modifier = Modifier
            .width(22.dp)
            .height(34.dp)
            .clip(RoundedCornerShape(6.dp))
            .background(if (active) PrimaryBlue.copy(alpha = 0.14f) else Color.Transparent)
            .clickable(enabled = active, onClick = onClick),
        contentAlignment = Alignment.Center
    ) {
        if (active) {
            Box(
                modifier = Modifier
                    .width(3.dp)
                    .height(22.dp)
                    .clip(CircleShape)
                    .background(PrimaryBlue)
            )
        }
    }
}
