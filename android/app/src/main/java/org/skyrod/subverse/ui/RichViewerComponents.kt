package org.skyrod.subverse.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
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
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.audio.ActiveAudioPlayback
import org.skyrod.subverse.ffi.ItemRelationsView
import org.skyrod.subverse.ffi.MdAnchor
import org.skyrod.subverse.ffi.MdBlock
import org.skyrod.subverse.ffi.MdLink
import org.skyrod.subverse.ffi.MdSpan
import org.skyrod.subverse.ffi.MdTableAlign
import org.skyrod.subverse.ffi.MdTableCell
import org.skyrod.subverse.ffi.MdTableRow
import org.skyrod.subverse.ffi.ResponseTargetOption
import org.skyrod.subverse.ffi.ScopeRollup
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.UiItemRef
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiNode
import org.skyrod.subverse.ffi.UiTree

internal fun formatDurationMs(ms: Long, roundUpSubsecond: Boolean): String {
    val totalSecs = when {
        ms <= 0L -> 0L
        roundUpSubsecond && ms < 1000L -> 1L
        else -> ms / 1000L
    }
    return String.format("%02d:%02d", totalSecs / 60L, totalSecs % 60L)
}

internal fun formatSpeedLabel(speed: Float): String {
    return when {
        abs(speed - 1.5f) < 0.05f -> "1.5×"
        abs(speed - 2.0f) < 0.05f -> "2×"
        else -> "1×"
    }
}

internal fun slugifyHeading(text: String): String {
    val sb = StringBuilder()
    for (ch in text.trim()) {
        if (ch.isLetterOrDigit()) {
            sb.append(ch.lowercaseChar())
        } else if (ch == ' ' || ch == '-' || ch == '_') {
            sb.append(if (ch == ' ') '-' else ch)
        }
    }
    return sb.toString()
}

private fun percentDecode(s: String): String {
    val bytes = s.toByteArray(Charsets.UTF_8)
    val out = ArrayList<Byte>(bytes.size)
    var i = 0
    while (i < bytes.size) {
        if (bytes[i] == '%'.code.toByte() && i + 2 < bytes.size) {
            val hi = (bytes[i + 1].toInt() and 0xFF).toChar().digitToIntOrNull(16)
            val lo = (bytes[i + 2].toInt() and 0xFF).toChar().digitToIntOrNull(16)
            if (hi != null && lo != null) {
                out.add(((hi shl 4) or lo).toByte())
                i += 3
                continue
            }
        }
        out.add(bytes[i])
        i++
    }
    return out.toByteArray().toString(Charsets.UTF_8)
}

internal fun resolveMdAnchor(anchors: List<MdAnchor>, target: String): Int? {
    val raw = target.trim().trimStart('#').trim()
    if (raw.isEmpty()) return null
    anchors.firstOrNull { it.id == raw }?.let { return it.blockIndex.toInt() }
    val rawLower = raw.lowercase()
    anchors.firstOrNull { it.id.lowercase() == rawLower }?.let { return it.blockIndex.toInt() }
    val decoded = percentDecode(raw)
    if (decoded != raw) {
        anchors.firstOrNull { it.id == decoded }?.let { return it.blockIndex.toInt() }
        val decLower = decoded.lowercase()
        anchors.firstOrNull { it.id.lowercase() == decLower }?.let { return it.blockIndex.toInt() }
    }
    val slug = slugifyHeading(decoded)
    if (slug.isNotEmpty()) {
        anchors.firstOrNull { it.id.lowercase() == slug }?.let { return it.blockIndex.toInt() }
    }
    return null
}

@Composable
fun RecordingBanner(
    elapsedMs: Long,
    liveBars: List<Int>,
    onCancel: () -> Unit,
    onStopToStack: () -> Unit,
    modifier: Modifier = Modifier
) {
    val accent = MaterialTheme.colorScheme.primary
    val danger = MaterialTheme.colorScheme.error
    val secs = elapsedMs / 1000L

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.35f),
        border = BorderStroke(1.dp, danger.copy(alpha = 0.45f)),
        modifier = modifier.fillMaxWidth()
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            Text("🔴", style = MaterialTheme.typography.bodyMedium)
            Text(
                text = String.format("%02d:%02d", secs / 60L, secs % 60L),
                style = MaterialTheme.typography.labelMedium,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
                color = danger
            )
            Row(
                modifier = Modifier
                    .weight(1f)
                    .height(22.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp)
            ) {
                liveBars.forEach { level ->
                    val frac = (level.coerceIn(6, 100) / 100f)
                    Box(
                        modifier = Modifier
                            .weight(1f)
                            .height((frac * 18f).coerceAtLeast(3f).dp)
                            .clip(RoundedCornerShape(1.5.dp))
                            .background(accent)
                    )
                }
            }
            TextButton(
                onClick = onCancel,
                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp)
            ) {
                Text("Cancel", style = MaterialTheme.typography.labelSmall)
            }
            Button(
                onClick = onStopToStack,
                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp),
                colors = ButtonDefaults.buttonColors(containerColor = accent),
                modifier = Modifier.height(30.dp)
            ) {
                Text("⏹ Stop", style = MaterialTheme.typography.labelSmall)
            }
        }
    }
}

@Composable
fun RespondsToChip(
    parent: UiItemRef,
    onOpenCitation: ((targetId: String, itemHandle: String?) -> Unit)?,
    modifier: Modifier = Modifier
) {
    val label = when {
        parent.authorName.isNotBlank() && parent.title.isNotBlank() ->
            "↩ Responds to ${parent.authorName}: ${parent.title}"
        parent.title.isNotBlank() ->
            "↩ Responds to ${parent.title}"
        else ->
            "↩ Responds to ${parent.targetId}"
    }
    DisableSelection {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.55f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = modifier
                .clip(RoundedCornerShape(8.dp))
                .clickable(enabled = onOpenCitation != null) {
                    onOpenCitation?.invoke(parent.targetId, parent.itemHandle)
                }
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.primary,
                maxLines = 1,
                overflow = TextOverflow.Ellipsis,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
            )
        }
    }
}

@Composable
fun ScopeRollupBanner(
    rollup: ScopeRollup,
    onFocusScope: ((String) -> Unit)?,
    modifier: Modifier = Modifier
) {
    val countLabel = when (val n = rollup.childCount.toInt()) {
        0 -> "Empty scope"
        1 -> "1 item"
        else -> "$n items"
    }
    val summaryLabel = if (rollup.descendantCount > rollup.childCount) {
        "$countLabel (${rollup.descendantCount} total)"
    } else {
        countLabel
    }

    DisableSelection {
        Surface(
            shape = RoundedCornerShape(10.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = modifier
                .fillMaxWidth()
                .then(
                    if (onFocusScope != null) {
                        Modifier
                            .clip(RoundedCornerShape(10.dp))
                            .clickable { onFocusScope(rollup.targetId) }
                    } else {
                        Modifier
                    }
                )
        ) {
            Column(
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
                verticalArrangement = Arrangement.spacedBy(3.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Row(
                        modifier = Modifier.weight(1f),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "⑂",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary
                        )
                        Text(
                            text = summaryLabel,
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                        rollup.activeStatus?.let { st ->
                            Surface(
                                shape = RoundedCornerShape(6.dp),
                                color = MaterialTheme.colorScheme.tertiaryContainer
                            ) {
                                Text(
                                    text = st,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onTertiaryContainer,
                                    modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp)
                                )
                            }
                        }
                        if (rollup.latestAtDisplay.isNotBlank()) {
                            Text(
                                text = rollup.latestAtDisplay,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1
                            )
                        }
                    }
                    if (onFocusScope != null) {
                        Surface(
                            shape = RoundedCornerShape(7.dp),
                            color = MaterialTheme.colorScheme.primaryContainer
                        ) {
                            Text(
                                text = "Open ›",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp)
                            )
                        }
                    }
                }
                if (rollup.latestPreview.isNotBlank()) {
                    Text(
                        text = rollup.latestPreview,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
        }
    }
}

@Composable
fun RelationsFooterRow(
    itemHandle: String?,
    itemId: String?,
    responseCount: UInt,
    citedByCount: UInt,
    summaryHint: String,
    callbacks: UiRenderCallbacks,
    modifier: Modifier = Modifier,
    allowBranch: Boolean = false,
    includeInlineRespond: Boolean = true
) {
    val hasRespond = itemHandle != null && itemId != null && callbacks.onStartRespond != null
    val isRespondingHere = itemHandle != null && callbacks.inlineRespond?.targetHandle == itemHandle
    val tid = itemId
    val hasBranch = allowBranch && tid != null && callbacks.onFocusScope != null
    val hasCounts = tid != null && (responseCount > 0u || citedByCount > 0u) && callbacks.onOpenRelations != null
    if (!hasRespond && !hasBranch && !hasCounts && !(includeInlineRespond && isRespondingHere)) return

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(6.dp)
    ) {
        DisableSelection {
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                if (hasRespond) {
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = if (isRespondingHere) {
                            MaterialTheme.colorScheme.primaryContainer
                        } else {
                            MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)
                        },
                        border = BorderStroke(
                            1.dp,
                            if (isRespondingHere) {
                                MaterialTheme.colorScheme.primary
                            } else {
                                MaterialTheme.colorScheme.outlineVariant
                            }
                        ),
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { callbacks.onStartRespond?.invoke(itemHandle!!, summaryHint) }
                    ) {
                        Text(
                            text = "↩ Respond",
                            style = MaterialTheme.typography.labelSmall,
                            color = if (isRespondingHere) {
                                MaterialTheme.colorScheme.onPrimaryContainer
                            } else {
                                MaterialTheme.colorScheme.onSurface
                            },
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                        )
                    }
                }
                if (hasBranch) {
                    val targetId = tid!!
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier
                            .clip(RoundedCornerShape(8.dp))
                            .clickable { callbacks.onFocusScope?.invoke(targetId) }
                    ) {
                        Text(
                            text = "⑂ Branch",
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                        )
                    }
                }
                if (hasCounts) {
                    val targetId = tid!!
                    if (responseCount > 0u) {
                        Surface(
                            shape = RoundedCornerShape(8.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier
                                .clip(RoundedCornerShape(8.dp))
                                .clickable { callbacks.onOpenRelations?.invoke(targetId, summaryHint) }
                        ) {
                            Text(
                                text = "💬 $responseCount",
                                style = MaterialTheme.typography.labelSmall,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                            )
                        }
                    }
                    if (citedByCount > 0u) {
                        Surface(
                            shape = RoundedCornerShape(8.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier
                                .clip(RoundedCornerShape(8.dp))
                                .clickable { callbacks.onOpenRelations?.invoke(targetId, summaryHint) }
                        ) {
                            Text(
                                text = "🔗 $citedByCount",
                                style = MaterialTheme.typography.labelSmall,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                            )
                        }
                    }
                }
            }
        }
        if (includeInlineRespond) {
            InlineRespondSlot(
                itemHandle = itemHandle,
                callbacks = callbacks,
                modifier = Modifier.fillMaxWidth()
            )
        }
    }
}

@Composable
fun InlineRespondSlot(
    itemHandle: String?,
    callbacks: UiRenderCallbacks,
    modifier: Modifier = Modifier
) {
    val active = callbacks.inlineRespond?.takeIf { itemHandle != null && it.targetHandle == itemHandle }
        ?: return
    InlineRespondBox(
        state = active,
        onCancel = { callbacks.onCancelRespond?.invoke() },
        onSubmitText = { opt, text -> callbacks.onSubmitRespondText?.invoke(opt, text) },
        onSubmitStackTos = { opt -> callbacks.onSubmitRespondStackTos?.invoke(opt) },
        modifier = modifier
    )
}

@Composable
fun InlineRespondBox(
    state: InlineRespondState,
    onCancel: () -> Unit,
    onSubmitText: (option: ResponseTargetOption, text: String) -> Unit,
    onSubmitStackTos: (option: ResponseTargetOption) -> Unit,
    modifier: Modifier = Modifier
) {
    var selectedIdx by remember(state.targetHandle, state.targets) { mutableStateOf(0) }
    var draftText by remember(state.targetHandle) { mutableStateOf("") }
    var localError by remember(state.errorMessage) { mutableStateOf(state.errorMessage) }
    val focusRequester = remember { FocusRequester() }

    LaunchedEffect(state.targetHandle) {
        runCatching { focusRequester.requestFocus() }
    }

    DisableSelection {
        Surface(
            shape = RoundedCornerShape(12.dp),
            color = MaterialTheme.colorScheme.surfaceContainerLow,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)),
            modifier = modifier.fillMaxWidth()
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(10.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                if (state.targets.isEmpty()) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "No writable destination weave available.",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.error,
                            modifier = Modifier.weight(1f)
                        )
                        TextButton(onClick = onCancel) {
                            Text("Close", style = MaterialTheme.typography.labelSmall)
                        }
                    }
                } else {
                    if (state.targets.size > 1) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            state.targets.forEachIndexed { idx, opt ->
                                FilterChip(
                                    selected = idx == selectedIdx,
                                    onClick = {
                                        selectedIdx = idx
                                        localError = null
                                    },
                                    label = { Text(opt.label, style = MaterialTheme.typography.labelSmall) }
                                )
                            }
                        }
                    }

                    OutlinedTextField(
                        value = draftText,
                        onValueChange = {
                            draftText = it
                            localError = null
                        },
                        placeholder = { Text("Write a response…") },
                        maxLines = 5,
                        modifier = Modifier
                            .fillMaxWidth()
                            .focusRequester(focusRequester)
                    )

                    if (!localError.isNullOrBlank()) {
                        Text(
                            text = localError!!,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error
                        )
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        if (state.hasStackTos) {
                            OutlinedButton(
                                onClick = {
                                    val opt = state.targets.getOrNull(selectedIdx)
                                    if (opt == null) {
                                        localError = "No destination selected."
                                    } else {
                                        onSubmitStackTos(opt)
                                    }
                                },
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                            ) {
                                Text(
                                    text = "Send ToS (${state.stackTosSummary ?: "Stack"})",
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    style = MaterialTheme.typography.labelSmall
                                )
                            }
                        }
                        TextButton(
                            onClick = onCancel,
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                        ) {
                            Text("Cancel", style = MaterialTheme.typography.labelSmall)
                        }
                        Button(
                            enabled = draftText.trim().isNotEmpty(),
                            onClick = {
                                val opt = state.targets.getOrNull(selectedIdx)
                                if (opt == null) {
                                    localError = "No destination selected."
                                } else {
                                    onSubmitText(opt, draftText)
                                }
                            },
                            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 4.dp)
                        ) {
                            Text("Send", style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun VoiceNoteCard(
    node: UiNode,
    audio: UiKind.Audio,
    callbacks: UiRenderCallbacks,
    showActions: Boolean,
    modifier: Modifier = Modifier
) {
    val accentColor = MaterialTheme.colorScheme.primary
    val active = callbacks.activeAudio?.takeIf { it.audioId == audio.audioId }
    val isPlaying = active?.playing == true
    val progress = active?.progress?.coerceIn(0f, 1f) ?: 0f
    val posMs = active?.positionMs ?: 0L
    val declaredDur = audio.durationMs.toLong()
    val effDurMs = active?.durationMs?.takeIf { it > 0L }
        ?: declaredDur.takeIf { it > 0L }
        ?: 0L
    val speed = active?.speed ?: callbacks.audioSpeed
    val canAttemptPlay = audio.blobReady || audio.reshareAllowed
    val highlighted = node.onStack || node.sealedInTosStream

    Surface(
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(
            1.dp,
            if (highlighted) accentColor else MaterialTheme.colorScheme.outlineVariant
        ),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        modifier = modifier.fillMaxWidth()
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            if (showActions && node.respondsTo != null) {
                RespondsToChip(
                    parent = node.respondsTo!!,
                    onOpenCitation = callbacks.onOpenCitation
                )
            }

            DisableSelection {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    if (canAttemptPlay && callbacks.onToggleAudioPlay != null) {
                        Surface(
                            onClick = {
                                callbacks.onToggleAudioPlay.invoke(
                                    audio.audioId,
                                    node.itemHandle,
                                    effDurMs
                                )
                            },
                            shape = RoundedCornerShape(10.dp),
                            color = if (isPlaying) accentColor else MaterialTheme.colorScheme.surface,
                            border = BorderStroke(
                                1.dp,
                                if (isPlaying) accentColor else MaterialTheme.colorScheme.outlineVariant
                            )
                        ) {
                            Box(
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                                contentAlignment = Alignment.Center
                            ) {
                                if (isPlaying) {
                                    Text(
                                        text = "⏸",
                                        color = MaterialTheme.colorScheme.onPrimary,
                                        style = MaterialTheme.typography.labelLarge
                                    )
                                } else {
                                    Icon(
                                        Icons.Default.PlayArrow,
                                        contentDescription = if (audio.blobReady) "Play voice note" else "Sync & play voice note",
                                        tint = accentColor,
                                        modifier = Modifier.size(18.dp)
                                    )
                                }
                            }
                        }
                    } else {
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surface,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                        ) {
                            Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                                Icon(
                                    Icons.Default.Lock,
                                    contentDescription = "Key withheld",
                                    tint = MaterialTheme.colorScheme.tertiary,
                                    modifier = Modifier.size(18.dp)
                                )
                            }
                        }
                    }

                    ScrubbableWaveform(
                        waveform = audio.waveform,
                        progress = progress,
                        isActive = active != null,
                        enabled = canAttemptPlay && callbacks.onSeekAudio != null,
                        onSeek = { frac ->
                            callbacks.onSeekAudio?.invoke(
                                audio.audioId,
                                node.itemHandle,
                                effDurMs,
                                frac
                            )
                        },
                        modifier = Modifier
                            .weight(1f)
                            .height(34.dp)
                    )

                    if ((canAttemptPlay || active != null) && callbacks.onCycleAudioSpeed != null) {
                        val speedActive = abs(speed - 1.0f) > 0.05f
                        Surface(
                            onClick = callbacks.onCycleAudioSpeed,
                            shape = RoundedCornerShape(8.dp),
                            color = if (speedActive) accentColor.copy(alpha = 0.16f) else MaterialTheme.colorScheme.surface,
                            border = BorderStroke(
                                1.dp,
                                if (speedActive) accentColor else MaterialTheme.colorScheme.outlineVariant
                            )
                        ) {
                            Text(
                                text = formatSpeedLabel(speed),
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                fontWeight = FontWeight.SemiBold,
                                color = if (speedActive) accentColor else MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp)
                            )
                        }
                    }
                }
            }

            val metaParts = mutableListOf<String>()
            if (effDurMs > 0L || posMs > 0L) {
                metaParts.add(
                    "${formatDurationMs(posMs, false)} / ${formatDurationMs(effDurMs, true)}"
                )
            }
            if (!audio.author.isNullOrBlank()) metaParts.add(audio.author!!)
            audio.sizeBytes?.let { metaParts.add(formatBytesUi(it.toLong())) }
            if (!audio.blobReady) {
                metaParts.add(if (audio.reshareAllowed) "⏳ Syncing audio…" else "🔒 Eyes-only (key withheld)")
            } else if (!audio.reshareAllowed) {
                metaParts.add("🔒 Eyes-only")
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text("🎙️", style = MaterialTheme.typography.bodyMedium)
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = audio.title,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = FontWeight.Medium,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                    if (metaParts.isNotEmpty()) {
                        Text(
                            text = metaParts.joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                node.itemHandle?.let { handle ->
                    PlusStackButton(
                        onStack = node.onStack,
                        sealedInStream = node.sealedInTosStream,
                        onClick = { callbacks.onTapHandle(handle) }
                    )
                }
            }

            if (showActions) {
                if (!callbacks.inStackInspector) {
                    node.scopeRollup?.let { ScopeRollupBanner(it, callbacks.onFocusScope) }
                }
                RelationsFooterRow(
                    itemHandle = node.itemHandle,
                    itemId = node.itemId,
                    responseCount = node.responseCount,
                    citedByCount = node.citedByCount,
                    summaryHint = audio.title,
                    callbacks = callbacks,
                    allowBranch = !callbacks.inStackInspector && node.scopeRollup == null
                )
            }
        }
    }
}

@Composable
private fun ScrubbableWaveform(
    waveform: ByteArray,
    progress: Float,
    isActive: Boolean,
    enabled: Boolean,
    onSeek: (Float) -> Unit,
    modifier: Modifier = Modifier
) {
    val accent = MaterialTheme.colorScheme.primary
    val inactive = MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.35f)
    val thumbColor = MaterialTheme.colorScheme.onSurface
    val currentOnSeek by rememberUpdatedState(onSeek)

    val bars = remember(waveform) {
        if (waveform.isEmpty()) {
            IntArray(48) { 35 }
        } else {
            IntArray(waveform.size) { idx -> (waveform[idx].toInt() and 0xFF).coerceIn(8, 100) }
        }
    }

    Canvas(
        modifier = modifier
            .pointerInput(enabled) {
                if (!enabled) return@pointerInput
                detectTapGestures { offset ->
                    val w = size.width.toFloat().coerceAtLeast(1f)
                    currentOnSeek((offset.x / w).coerceIn(0f, 1f))
                }
            }
            .pointerInput(enabled) {
                if (!enabled) return@pointerInput
                detectHorizontalDragGestures { change, _ ->
                    change.consume()
                    val w = size.width.toFloat().coerceAtLeast(1f)
                    currentOnSeek((change.position.x / w).coerceIn(0f, 1f))
                }
            }
    ) {
        val n = max(bars.size, 1)
        val slotW = size.width / n.toFloat()
        val barW = (slotW * 0.64f).coerceIn(2.dp.toPx(), 6.dp.toPx())
        val maxH = (size.height - 6.dp.toPx()).coerceAtLeast(6.dp.toPx())
        val midY = size.height * 0.5f

        for (i in 0 until n) {
            val frac = (i + 0.5f) / n.toFloat()
            val ampNorm = bars[i] / 100f
            val h = (ampNorm * maxH).coerceAtLeast(3.dp.toPx())
            val x = i * slotW + (slotW - barW) * 0.5f
            val y = midY - h * 0.5f
            drawRoundRect(
                color = if (frac <= progress) accent else inactive,
                topLeft = Offset(x, y),
                size = Size(barW, h),
                cornerRadius = CornerRadius(2f, 2f)
            )
        }

        if (isActive || (progress > 0f && progress < 1f)) {
            val thumbW = 1.5.dp.toPx()
            val maxX = (size.width - thumbW).coerceAtLeast(0f)
            val px = (progress.coerceIn(0f, 1f) * maxX).coerceIn(0f, maxX)
            drawRect(
                color = thumbColor,
                topLeft = Offset(px, 2.dp.toPx()),
                size = Size(thumbW, (size.height - 4.dp.toPx()).coerceAtLeast(4.dp.toPx()))
            )
        }
    }
}

@Composable
fun MarkdownDocumentCard(
    tree: UiTree,
    node: UiNode,
    doc: UiKind.Document,
    callbacks: UiRenderCallbacks,
    showActions: Boolean,
    modifier: Modifier = Modifier
) {
    val accentColor = MaterialTheme.colorScheme.primary
    val highlighted = node.onStack || node.sealedInTosStream

    val showAuthorInCard = showActions
    val hasAuthorProfile = showAuthorInCard && doc.authorId.isNotBlank() && doc.authorId != "anon"
    val showReadingTime = showActions || doc.readingTimeMins > 1u
    val meta = listOfNotNull(
        if (!showAuthorInCard || hasAuthorProfile) null else doc.authorName.takeIf { it.isNotBlank() },
        doc.publishedAtDisplay.takeIf { it.isNotBlank() },
        if (showReadingTime) "${max(doc.readingTimeMins.toInt(), 1)} min read" else null
    ).joinToString(" · ")

    Surface(
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(
            1.dp,
            if (highlighted) accentColor else MaterialTheme.colorScheme.outlineVariant
        ),
        color = MaterialTheme.colorScheme.surface,
        modifier = modifier.fillMaxWidth()
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            if (showActions && node.respondsTo != null) {
                RespondsToChip(
                    parent = node.respondsTo!!,
                    onOpenCitation = callbacks.onOpenCitation
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text(
                    text = doc.title.ifBlank { "Untitled Document" },
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.Bold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f)
                )
                if (callbacks.onOpenDocReader != null) {
                    DisableSelection {
                        OutlinedButton(
                            onClick = { callbacks.onOpenDocReader.invoke(node.itemHandle, doc.docId) },
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                            modifier = Modifier.height(30.dp)
                        ) {
                            Text("📖 Read", style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
                node.itemHandle?.let { handle ->
                    PlusStackButton(
                        onStack = node.onStack,
                        sealedInStream = node.sealedInTosStream,
                        onClick = { callbacks.onTapHandle(handle) }
                    )
                }
            }

            if (hasAuthorProfile || meta.isNotEmpty()) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    if (hasAuthorProfile) {
                        VisualHashBadge(
                            rootId = doc.authorId,
                            label = "${doc.authorName.ifBlank { "Author" }} Root ID",
                            size = 18.dp
                        )
                        DisableSelection {
                            Text(
                                text = doc.authorName.ifBlank { "No public name" },
                                style = MaterialTheme.typography.labelSmall,
                                color = accentColor,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier
                                    .clip(RoundedCornerShape(4.dp))
                                    .clickable { callbacks.onOpenIdentityProfile?.invoke(doc.authorId) }
                                    .padding(horizontal = 3.dp, vertical = 1.dp)
                            )
                        }
                    }
                    if (meta.isNotEmpty()) {
                        Text(
                            text = meta,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }

            val heroImage = doc.heroMediaNode?.toInt()
                ?.let { tree.nodes.getOrNull(it)?.kind as? UiKind.Image }
            val heroBmp = rememberDecodedBitmap(heroImage?.previewBytes)
            val previewText = doc.summary.ifBlank { doc.rawMarkdown.trim() }

            if (heroBmp != null || previewText.isNotBlank()) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    if (heroBmp != null) {
                        Image(
                            bitmap = heroBmp,
                            contentDescription = heroImage?.alt ?: doc.title,
                            contentScale = ContentScale.Crop,
                            modifier = Modifier
                                .size(68.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .clickable(enabled = callbacks.onOpenImageLightbox != null) {
                                    heroImage?.previewBytes?.let { bytes ->
                                        callbacks.onOpenImageLightbox?.invoke(
                                            heroImage.alt.ifBlank { doc.title },
                                            bytes
                                        )
                                    }
                                }
                        )
                    }
                    if (previewText.isNotBlank()) {
                        Text(
                            text = previewText,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 4,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                    }
                }
            }

            if (showActions) {
                if (!callbacks.inStackInspector) {
                    node.scopeRollup?.let { ScopeRollupBanner(it, callbacks.onFocusScope) }
                }
                RelationsFooterRow(
                    itemHandle = node.itemHandle,
                    itemId = node.itemId,
                    responseCount = node.responseCount,
                    citedByCount = node.citedByCount,
                    summaryHint = doc.title.ifBlank { "Document" },
                    callbacks = callbacks,
                    allowBranch = !callbacks.inStackInspector && node.scopeRollup == null
                )
            }
        }
    }
}

@Composable
fun MarkdownBlockView(
    tree: UiTree,
    block: MdBlock,
    anchors: List<MdAnchor>,
    callbacks: UiRenderCallbacks,
    onScrollToBlock: (Int) -> Unit,
    onAnchorNotFound: (String) -> Unit,
    modifier: Modifier = Modifier
) {
    SelectionContainer(modifier = modifier) {
        when (block) {
            is MdBlock.Heading -> {
                val style = when (block.level.toInt()) {
                    1 -> MaterialTheme.typography.headlineSmall.copy(fontWeight = FontWeight.Bold)
                    2 -> MaterialTheme.typography.titleLarge.copy(fontWeight = FontWeight.Bold)
                    3 -> MaterialTheme.typography.titleMedium.copy(fontWeight = FontWeight.SemiBold)
                    else -> MaterialTheme.typography.titleSmall.copy(fontWeight = FontWeight.SemiBold)
                }
                Column(modifier = Modifier.fillMaxWidth()) {
                    Spacer(modifier = Modifier.height(4.dp))
                    RichMdSpansText(
                        spans = block.spans,
                        style = style,
                        anchors = anchors,
                        callbacks = callbacks,
                        onScrollToBlock = onScrollToBlock,
                        onAnchorNotFound = onAnchorNotFound,
                        modifier = Modifier
                    )
                }
            }

            is MdBlock.Paragraph -> {
                RichMdSpansText(
                    spans = block.spans,
                    style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 22.sp),
                    anchors = anchors,
                    callbacks = callbacks,
                    onScrollToBlock = onScrollToBlock,
                    onAnchorNotFound = onAnchorNotFound,
                    modifier = Modifier
                )
            }

            is MdBlock.Quote -> {
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Row(modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp)) {
                        Box(
                            modifier = Modifier
                                .width(3.dp)
                                .heightIn(min = 20.dp)
                                .clip(CircleShape)
                                .background(MaterialTheme.colorScheme.primary)
                        )
                        Spacer(modifier = Modifier.width(10.dp))
                        RichMdSpansText(
                            spans = block.lines,
                            style = MaterialTheme.typography.bodyMedium.copy(
                                fontStyle = FontStyle.Italic,
                                lineHeight = 21.sp
                            ),
                            anchors = anchors,
                            callbacks = callbacks,
                            onScrollToBlock = onScrollToBlock,
                            onAnchorNotFound = onAnchorNotFound,
                            modifier = Modifier.weight(1f)
                        )
                    }
                }
            }

            is MdBlock.ListItem -> {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.Top
                ) {
                    Text(
                        text = block.bullet,
                        style = MaterialTheme.typography.bodyMedium,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.primary,
                        fontWeight = FontWeight.SemiBold
                    )
                    RichMdSpansText(
                        spans = block.spans,
                        style = MaterialTheme.typography.bodyMedium.copy(lineHeight = 21.sp),
                        anchors = anchors,
                        callbacks = callbacks,
                        onScrollToBlock = onScrollToBlock,
                        onAnchorNotFound = onAnchorNotFound,
                        modifier = Modifier.weight(1f)
                    )
                }
            }

            is MdBlock.CodeBlock -> {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = block.lang?.takeIf { it.isNotBlank() } ?: "code",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            DisableSelection {
                                TextButton(
                                    onClick = { callbacks.onCopyText?.invoke("code block", block.code) },
                                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                                    modifier = Modifier.height(26.dp)
                                ) {
                                    Text("📋 Copy", style = MaterialTheme.typography.labelSmall)
                                }
                            }
                        }
                        Box(modifier = Modifier.horizontalScroll(rememberScrollState())) {
                            Text(
                                text = block.code,
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = FontFamily.Monospace
                            )
                        }
                    }
                }
            }

            is MdBlock.EmbeddedMedia -> {
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(4.dp)
                ) {
                    val mNode = block.mediaNode?.toInt()?.let { tree.nodes.getOrNull(it) }
                    if (mNode != null) {
                        UiNodeView(
                            tree = tree,
                            node = mNode,
                            callbacks = callbacks,
                            showActions = false
                        )
                    } else {
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text(
                                text = "⏳ Syncing embedded media (subverse:${block.refId})…",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(10.dp)
                            )
                        }
                    }
                    if (block.caption.isNotBlank()) {
                        Text(
                            text = block.caption,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }

            is MdBlock.ExternalImageBlocked -> {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.45f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text("🛡️", style = MaterialTheme.typography.bodyMedium)
                        Text(
                            text = if (block.alt.isBlank()) {
                                "External image blocked (no remote HTTP fetch)"
                            } else {
                                "External image blocked (no remote HTTP fetch): ${block.alt}"
                            },
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.weight(1f)
                        )
                        DisableSelection {
                            TextButton(
                                onClick = { callbacks.onCopyText?.invoke("external URL", block.url) },
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp)
                            ) {
                                Text("📋 Copy URL", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                    }
                }
            }

            is MdBlock.Table -> {
                MarkdownTableBlockView(
                    alignments = block.alignments,
                    headers = block.headers,
                    rows = block.rows,
                    anchors = anchors,
                    callbacks = callbacks,
                    onScrollToBlock = onScrollToBlock,
                    onAnchorNotFound = onAnchorNotFound
                )
            }

            MdBlock.Rule -> HorizontalDivider(modifier = Modifier.padding(vertical = 4.dp))
        }
    }
}

@Composable
private fun MarkdownTableBlockView(
    alignments: List<MdTableAlign>,
    headers: List<MdTableCell>,
    rows: List<MdTableRow>,
    anchors: List<MdAnchor>,
    callbacks: UiRenderCallbacks,
    onScrollToBlock: (Int) -> Unit,
    onAnchorNotFound: (String) -> Unit
) {
    val colCount = maxOf(
        headers.size,
        alignments.size,
        rows.maxOfOrNull { it.cells.size } ?: 0
    )
    if (colCount == 0) return

    val colWeights = IntArray(colCount) { 6 }
    headers.forEachIndexed { ci, cell ->
        val len = cell.spans.sumOf { it.text.length }.coerceIn(6, 36)
        if (len > colWeights[ci]) colWeights[ci] = len
    }
    rows.forEach { row ->
        row.cells.forEachIndexed { ci, cell ->
            if (ci < colCount) {
                val len = cell.spans.sumOf { it.text.length }.coerceIn(6, 36)
                if (len > colWeights[ci]) colWeights[ci] = len
            }
        }
    }

    val useHorizontalScroll = colCount > 4
    val headerBg = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.65f)
    val stripeBg = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.25f)

    fun alignToTextAlign(align: MdTableAlign): TextAlign = when (align) {
        MdTableAlign.CENTER -> TextAlign.Center
        MdTableAlign.RIGHT -> TextAlign.End
        MdTableAlign.LEFT, MdTableAlign.NONE -> TextAlign.Start
    }

    fun alignToBoxAlignment(align: MdTableAlign): Alignment = when (align) {
        MdTableAlign.CENTER -> Alignment.Center
        MdTableAlign.RIGHT -> Alignment.CenterEnd
        MdTableAlign.LEFT, MdTableAlign.NONE -> Alignment.CenterStart
    }

    @Composable
    fun TableRowCells(
        cells: List<MdTableCell>,
        isHeader: Boolean,
        bgColor: Color
    ) {
        Row(
            modifier = Modifier
                .then(if (useHorizontalScroll) Modifier else Modifier.fillMaxWidth())
                .background(bgColor),
            verticalAlignment = if (isHeader) Alignment.CenterVertically else Alignment.Top
        ) {
            for (ci in 0 until colCount) {
                val align = alignments.getOrElse(ci) { MdTableAlign.NONE }
                val cellMod = if (useHorizontalScroll) {
                    Modifier
                        .width((colWeights[ci] * 7 + 28).coerceIn(88, 220).dp)
                        .padding(horizontal = 10.dp, vertical = 6.dp)
                } else {
                    Modifier
                        .weight(colWeights[ci].toFloat())
                        .padding(horizontal = 10.dp, vertical = 6.dp)
                }
                Box(
                    modifier = cellMod,
                    contentAlignment = alignToBoxAlignment(align)
                ) {
                    val cellSpans = cells.getOrNull(ci)?.spans.orEmpty()
                    if (cellSpans.isNotEmpty()) {
                        val baseStyle = if (isHeader) {
                            MaterialTheme.typography.bodySmall.copy(
                                fontWeight = FontWeight.SemiBold,
                                textAlign = alignToTextAlign(align),
                                lineHeight = 18.sp
                            )
                        } else {
                            MaterialTheme.typography.bodySmall.copy(
                                textAlign = alignToTextAlign(align),
                                lineHeight = 19.sp
                            )
                        }
                        RichMdSpansText(
                            spans = cellSpans,
                            style = baseStyle,
                            anchors = anchors,
                            callbacks = callbacks,
                            onScrollToBlock = onScrollToBlock,
                            onAnchorNotFound = onAnchorNotFound,
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                }
            }
        }
    }

    Surface(
        shape = RoundedCornerShape(8.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier.fillMaxWidth()
    ) {
        val innerModifier = if (useHorizontalScroll) {
            Modifier.horizontalScroll(rememberScrollState())
        } else {
            Modifier.fillMaxWidth()
        }
        Column(modifier = innerModifier) {
            if (headers.isNotEmpty()) {
                TableRowCells(cells = headers, isHeader = true, bgColor = headerBg)
            }
            rows.forEachIndexed { ri, row ->
                if (headers.isNotEmpty() || ri > 0) {
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                }
                TableRowCells(
                    cells = row.cells,
                    isHeader = false,
                    bgColor = if (ri % 2 == 1) stripeBg else Color.Transparent
                )
            }
        }
    }
}

@Composable
private fun RichMdSpansText(
    spans: List<MdSpan>,
    style: TextStyle,
    anchors: List<MdAnchor>,
    callbacks: UiRenderCallbacks,
    onScrollToBlock: (Int) -> Unit,
    onAnchorNotFound: (String) -> Unit,
    modifier: Modifier = Modifier
) {
    if (spans.isEmpty()) return
    val accent = MaterialTheme.colorScheme.primary
    val warnColor = MaterialTheme.colorScheme.tertiary
    val chipBg = MaterialTheme.colorScheme.surfaceVariant
    val defaultColor = MaterialTheme.colorScheme.onSurface

    val annotated = buildAnnotatedString {
        spans.forEach { s ->
            val link = s.link
            val spanStyle = SpanStyle(
                fontWeight = if (s.bold) FontWeight.Bold else null,
                fontStyle = if (s.italic) FontStyle.Italic else null,
                fontFamily = if (s.monospace) FontFamily.Monospace else null,
                background = if (s.monospace) chipBg else Color.Unspecified,
                textDecoration = when {
                    s.strikethrough && link != null -> TextDecoration.combine(
                        listOf(TextDecoration.LineThrough, TextDecoration.Underline)
                    )
                    s.strikethrough -> TextDecoration.LineThrough
                    link != null -> TextDecoration.Underline
                    else -> null
                },
                color = when (link) {
                    is MdLink.SubverseCitation, is MdLink.InternalAnchor -> accent
                    is MdLink.ExternalCopyOnly -> warnColor
                    null -> if (s.monospace) accent else Color.Unspecified
                }
            )
            if (link != null) {
                val displayText = if (link is MdLink.ExternalCopyOnly) "${s.text} 📋" else s.text
                withLink(
                    LinkAnnotation.Clickable(
                        tag = "md_link",
                        styles = TextLinkStyles(style = spanStyle),
                        linkInteractionListener = {
                            when (link) {
                                is MdLink.SubverseCitation -> {
                                    callbacks.onOpenCitation?.invoke(link.targetId, link.itemHandle)
                                }
                                is MdLink.InternalAnchor -> {
                                    val idx = resolveMdAnchor(anchors, link.anchor)
                                    if (idx != null) {
                                        onScrollToBlock(idx)
                                    } else {
                                        onAnchorNotFound(link.anchor)
                                    }
                                }
                                is MdLink.ExternalCopyOnly -> {
                                    callbacks.onCopyText?.invoke(
                                        "external link (browser never opened)",
                                        link.url
                                    )
                                }
                            }
                        }
                    )
                ) {
                    append(displayText)
                }
            } else {
                withStyle(spanStyle) {
                    append(s.text)
                }
            }
        }
    }

    Text(
        text = annotated,
        style = style.copy(color = defaultColor),
        modifier = modifier
    )
}

@Composable
fun MarkdownDocComposerDialog(
    node: SubverseNode,
    stackPills: List<StackPill>,
    callbacks: UiRenderCallbacks,
    onDismiss: () -> Unit,
    onSavedToStack: (title: String) -> Unit
) {
    val scope = rememberCoroutineScope()
    var title by remember { mutableStateOf("") }
    var summary by remember { mutableStateOf("") }
    var bodyField by remember { mutableStateOf(TextFieldValue("")) }
    var previewMode by remember { mutableStateOf(false) }
    var previewTree by remember { mutableStateOf<UiTree?>(null) }
    var stackSnippets by remember { mutableStateOf<List<Pair<StackPill, String>>>(emptyList()) }
    var errorMsg by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    val previewListState = rememberLazyListState()
    var localNotice by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(stackPills) {
        val loaded = withContext(Dispatchers.IO) {
            stackPills.mapNotNull { pill ->
                node.stackSlotMarkdownSnippet(pill.index)?.let { snip -> pill to snip }
            }
        }
        stackSnippets = loaded
    }

    LaunchedEffect(previewMode, title, summary, bodyField.text) {
        if (previewMode) {
            previewTree = withContext(Dispatchers.IO) {
                node.previewMarkdownDraft(title, summary, bodyField.text)
            }
        }
    }

    fun insertSnippet(snippet: String) {
        val cur = bodyField.text
        val start = bodyField.selection.min.coerceIn(0, cur.length)
        val end = bodyField.selection.max.coerceIn(0, cur.length)
        val updated = buildString {
            append(cur.substring(0, start))
            append(snippet)
            append(cur.substring(end))
        }
        bodyField = TextFieldValue(
            text = updated,
            selection = TextRange((start + snippet.length).coerceIn(0, updated.length))
        )
        errorMsg = null
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false)
    ) {
        Surface(
            modifier = Modifier
                .fillMaxSize()
                .imePadding(),
            color = MaterialTheme.colorScheme.background
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                // Header
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surface)
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.weight(1f)
                    ) {
                        IconButton(onClick = onDismiss, modifier = Modifier.size(32.dp)) {
                            Icon(Icons.Default.Close, contentDescription = "Close")
                        }
                        Text(
                            text = "📝 Markdown Doc",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        FilterChip(
                            selected = previewMode,
                            onClick = { previewMode = !previewMode },
                            label = { Text(if (previewMode) "Write" else "Preview") }
                        )
                        Button(
                            enabled = !saving,
                            onClick = {
                                saving = true
                                errorMsg = null
                                scope.launch(Dispatchers.IO) {
                                    val out = node.createDocumentToStack(title, summary, bodyField.text)
                                    withContext(Dispatchers.Main) {
                                        saving = false
                                        if (out.ok) {
                                            onSavedToStack(title.trim())
                                        } else {
                                            errorMsg = out.errorMessage ?: "Failed creating document"
                                        }
                                    }
                                }
                            }
                        ) {
                            Text("Save → Stack")
                        }
                    }
                }
                HorizontalDivider()

                if (!errorMsg.isNullOrBlank()) {
                    Surface(
                        color = MaterialTheme.colorScheme.errorContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text(
                            text = errorMsg!!,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onErrorContainer,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)
                        )
                    }
                }

                if (!localNotice.isNullOrBlank()) {
                    Surface(
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text(
                            text = localNotice!!,
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)
                        )
                    }
                }

                Column(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                        .padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    OutlinedTextField(
                        value = title,
                        onValueChange = {
                            title = it
                            errorMsg = null
                        },
                        label = { Text("Document Title") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = summary,
                        onValueChange = { summary = it },
                        label = { Text("Optional summary / excerpt") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )

                    if (!previewMode) {
                        val toolbarSnippets = listOf(
                            "# H1" to "# ",
                            "## H2" to "## ",
                            "**B**" to "**bold**",
                            "*I*" to "*italic*",
                            "`Code`" to "`code`",
                            "> Quote" to "> ",
                            "- List" to "- ",
                            "---" to "\n---\n"
                        )
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .horizontalScroll(rememberScrollState()),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            toolbarSnippets.forEach { (lbl, snip) ->
                                OutlinedButton(
                                    onClick = { insertSnippet(snip) },
                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                    modifier = Modifier.height(30.dp)
                                ) {
                                    Text(
                                        text = lbl,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace
                                    )
                                }
                            }
                        }

                        if (stackSnippets.isNotEmpty()) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = "Stack:",
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                                stackSnippets.forEach { (pill, snip) ->
                                    FilterChip(
                                        selected = false,
                                        onClick = { insertSnippet("\n$snip\n") },
                                        label = {
                                            Text(
                                                text = "+ #${pill.index} ${stackPillDisplayLabel(pill)}",
                                                style = MaterialTheme.typography.labelSmall,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                        }
                                    )
                                }
                            }
                        }

                        OutlinedTextField(
                            value = bodyField,
                            onValueChange = {
                                bodyField = it
                                errorMsg = null
                            },
                            placeholder = {
                                Text(
                                    "Write Markdown… Use ![Caption](subverse:<id>) for embeds and [Title](subverse:<id>) for citations.",
                                    style = MaterialTheme.typography.bodySmall
                                )
                            },
                            textStyle = MaterialTheme.typography.bodyMedium.copy(
                                fontFamily = FontFamily.Monospace
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .weight(1f)
                        )
                    } else {
                        val tree = previewTree
                        val docKind = tree?.nodes?.getOrNull(tree.root.toInt())?.kind as? UiKind.Document
                        if (tree == null || docKind == null || docKind.blocks.isEmpty()) {
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .weight(1f),
                                contentAlignment = Alignment.Center
                            ) {
                                Text(
                                    text = "Start typing Markdown to see live preview…",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        } else {
                            LazyColumn(
                                state = previewListState,
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .weight(1f),
                                verticalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                itemsIndexed(docKind.blocks) { _, block ->
                                    MarkdownBlockView(
                                        tree = tree,
                                        block = block,
                                        anchors = docKind.anchors,
                                        callbacks = callbacks,
                                        onScrollToBlock = { idx ->
                                            scope.launch {
                                                previewListState.animateScrollToItem(idx)
                                            }
                                        },
                                        onAnchorNotFound = { a ->
                                            localNotice = "Section #$a not found in document"
                                        }
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun DocumentReaderDialog(
    docId: String,
    tree: UiTree,
    relations: ItemRelationsView,
    initialAnchor: String?,
    callbacks: UiRenderCallbacks,
    onDismiss: () -> Unit,
    onBackInHistory: (() -> Unit)?
) {
    val scope = rememberCoroutineScope()
    val listState = rememberLazyListState()
    var readerNotice by remember { mutableStateOf<String?>(null) }

    val rootNode = tree.nodes.getOrNull(tree.root.toInt())
    val doc = rootNode?.kind as? UiKind.Document
    val respondHandle = rootNode?.itemHandle ?: docId

    LaunchedEffect(docId, initialAnchor, doc?.blocks?.size) {
        val frag = initialAnchor?.trim()?.takeIf { it.isNotEmpty() } ?: return@LaunchedEffect
        val blocks = doc?.blocks ?: return@LaunchedEffect
        if (blocks.isEmpty()) return@LaunchedEffect
        val targetBlock = resolveMdAnchor(doc.anchors, frag)
        if (targetBlock != null) {
            // Item 0 is the document metadata header; blocks start at index 1.
            listState.animateScrollToItem((targetBlock + 1).coerceIn(0, blocks.size))
            readerNotice = null
        } else {
            readerNotice = "Section #$frag not found in document"
        }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false)
    ) {
        Surface(
            modifier = Modifier
                .fillMaxSize()
                .imePadding(),
            color = MaterialTheme.colorScheme.background
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surface)
                        .padding(horizontal = 10.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        modifier = Modifier.weight(1f)
                    ) {
                        if (onBackInHistory != null) {
                            TextButton(
                                onClick = onBackInHistory,
                                contentPadding = PaddingValues(horizontal = 6.dp, vertical = 2.dp)
                            ) {
                                Text("← Back", style = MaterialTheme.typography.labelMedium)
                            }
                        } else {
                            IconButton(onClick = onDismiss, modifier = Modifier.size(32.dp)) {
                                Icon(Icons.Default.Close, contentDescription = "Close")
                            }
                        }
                        Text(
                            text = "📖 ${doc?.title?.ifBlank { relations.targetTitle } ?: relations.targetTitle}",
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f)
                        )
                    }
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        if (callbacks.onStartRespond != null) {
                            OutlinedButton(
                                onClick = {
                                    callbacks.onStartRespond.invoke(
                                        respondHandle,
                                        doc?.title?.ifBlank { relations.targetTitle } ?: relations.targetTitle
                                    )
                                },
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                modifier = Modifier.height(32.dp)
                            ) {
                                Text("↩ Respond", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                        if (onBackInHistory != null) {
                            IconButton(onClick = onDismiss, modifier = Modifier.size(32.dp)) {
                                Icon(Icons.Default.Close, contentDescription = "Close")
                            }
                        }
                    }
                }
                HorizontalDivider()

                if (!readerNotice.isNullOrBlank()) {
                    Surface(
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text(
                            text = readerNotice!!,
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)
                        )
                    }
                }

                LazyColumn(
                    state = listState,
                    contentPadding = PaddingValues(14.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                ) {
                    item(key = "doc_header") {
                        if (doc != null) {
                            SelectionContainer {
                                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                    if (rootNode.respondsTo != null) {
                                        RespondsToChip(
                                            parent = rootNode.respondsTo!!,
                                            onOpenCitation = callbacks.onOpenCitation
                                        )
                                    }
                                    Text(
                                        text = doc.title.ifBlank { "Untitled Document" },
                                        style = MaterialTheme.typography.headlineSmall,
                                        fontWeight = FontWeight.Bold
                                    )
                                    val meta = listOfNotNull(
                                        doc.authorName.takeIf { it.isNotBlank() },
                                        doc.publishedAtDisplay.takeIf { it.isNotBlank() },
                                        "${max(doc.readingTimeMins.toInt(), 1)} min read"
                                    ).joinToString(" · ")
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.SpaceBetween,
                                        verticalAlignment = Alignment.CenterVertically
                                    ) {
                                        Text(
                                            text = meta,
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            modifier = Modifier.weight(1f)
                                        )
                                        rootNode.itemHandle?.let { h ->
                                            PlusStackButton(
                                                onStack = rootNode.onStack,
                                                sealedInStream = rootNode.sealedInTosStream,
                                                onClick = { callbacks.onTapHandle(h) }
                                            )
                                        }
                                    }
                                    HorizontalDivider()
                                }
                            }
                        } else if (rootNode != null) {
                            UiTreeView(tree = tree, callbacks = callbacks)
                        }
                    }

                    if (doc != null) {
                        if (!doc.bodyLoaded && doc.blocks.isEmpty()) {
                            item(key = "doc_syncing") {
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                    modifier = Modifier.fillMaxWidth()
                                ) {
                                    Text(
                                        text = "⏳ Syncing document sub-stream…",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.padding(12.dp)
                                    )
                                }
                            }
                        } else {
                            itemsIndexed(doc.blocks) { _, block ->
                                MarkdownBlockView(
                                    tree = tree,
                                    block = block,
                                    anchors = doc.anchors,
                                    callbacks = callbacks,
                                    onScrollToBlock = { idx ->
                                        scope.launch {
                                            listState.animateScrollToItem(
                                                (idx + 1).coerceIn(0, doc.blocks.size)
                                            )
                                        }
                                    },
                                    onAnchorNotFound = { a ->
                                        readerNotice = "Section #$a not found in document"
                                    }
                                )
                            }
                        }
                    }

                    item(key = "responses_header") {
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            HorizontalDivider(modifier = Modifier.padding(top = 6.dp))
                            Text(
                                text = "💬 Responses (${relations.responses.size})",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold
                            )
                            if (relations.responses.isEmpty()) {
                                Text(
                                    text = "No responses yet — tap ↩ Respond to reply with text or Stack ToS item.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }

                    items(relations.responses, key = { "resp_${it.id}" }) { resp ->
                        val childCallbacks = if (callbacks.inlineRespond?.targetHandle == respondHandle) {
                            callbacks.copy(inlineRespond = null)
                        } else {
                            callbacks
                        }
                        UiTreeView(tree = resp.content, callbacks = childCallbacks)
                    }

                    if (relations.citedBy.isNotEmpty()) {
                        item(key = "cited_by_header") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                HorizontalDivider(modifier = Modifier.padding(top = 6.dp))
                                Text(
                                    text = "🔗 Cited by (${relations.citedBy.size})",
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold
                                )
                            }
                        }
                        items(relations.citedBy, key = { "cite_${it.id}" }) { cited ->
                            val childCallbacks = if (callbacks.inlineRespond?.targetHandle == respondHandle) {
                                callbacks.copy(inlineRespond = null)
                            } else {
                                callbacks
                            }
                            UiTreeView(tree = cited.content, callbacks = childCallbacks)
                        }
                    }
                }
                if (callbacks.inlineRespond?.targetHandle == respondHandle) {
                    HorizontalDivider()
                    InlineRespondSlot(
                        itemHandle = respondHandle,
                        callbacks = callbacks,
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 12.dp, vertical = 8.dp)
                    )
                }
            }
        }
    }
}

@Composable
fun RespondDialog(
    targetSummary: String,
    targets: List<ResponseTargetOption>,
    hasStackTos: Boolean,
    stackTosSummary: String?,
    errorMessage: String?,
    onDismiss: () -> Unit,
    onSubmitText: (option: ResponseTargetOption, text: String) -> Unit,
    onSubmitStackTos: (option: ResponseTargetOption) -> Unit
) {
    var selectedIdx by remember(targets) { mutableStateOf(0) }
    var draftText by remember { mutableStateOf("") }
    var localError by remember(errorMessage) { mutableStateOf(errorMessage) }

    Dialog(onDismissRequest = onDismiss) {
        Surface(
            shape = RoundedCornerShape(16.dp),
            color = MaterialTheme.colorScheme.surface,
            tonalElevation = 4.dp,
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "↩ Respond to: $targetSummary",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.Bold,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    IconButton(onClick = onDismiss, modifier = Modifier.size(28.dp)) {
                        Icon(Icons.Default.Close, contentDescription = "Close")
                    }
                }

                if (targets.isEmpty()) {
                    Text(
                        text = "No writable destination weave available for this item.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error
                    )
                } else {
                    Text(
                        text = "Publish destination:",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        targets.forEachIndexed { idx, opt ->
                            FilterChip(
                                selected = idx == selectedIdx,
                                onClick = {
                                    selectedIdx = idx
                                    localError = null
                                },
                                label = { Text(opt.label, style = MaterialTheme.typography.labelSmall) }
                            )
                        }
                    }

                    OutlinedTextField(
                        value = draftText,
                        onValueChange = {
                            draftText = it
                            localError = null
                        },
                        label = { Text("Response message") },
                        maxLines = 4,
                        modifier = Modifier.fillMaxWidth()
                    )

                    if (!localError.isNullOrBlank()) {
                        Text(
                            text = localError!!,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.error
                        )
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        if (hasStackTos) {
                            OutlinedButton(
                                onClick = {
                                    val opt = targets.getOrNull(selectedIdx)
                                    if (opt == null) {
                                        localError = "No destination selected."
                                    } else {
                                        onSubmitStackTos(opt)
                                    }
                                },
                                modifier = Modifier.weight(1f)
                            ) {
                                Text(
                                    text = "Send ToS (${stackTosSummary ?: "Stack"})",
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                    style = MaterialTheme.typography.labelSmall
                                )
                            }
                        }
                        Button(
                            onClick = {
                                val opt = targets.getOrNull(selectedIdx)
                                if (opt == null) {
                                    localError = "No destination selected."
                                } else {
                                    onSubmitText(opt, draftText)
                                }
                            },
                            modifier = Modifier.weight(1f)
                        ) {
                            Text("Send Reply", style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun ItemRelationsDialog(
    view: ItemRelationsView,
    targetTree: UiTree?,
    callbacks: UiRenderCallbacks,
    onDismiss: () -> Unit
) {
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false)
    ) {
        Surface(
            modifier = Modifier
                .fillMaxSize()
                .padding(12.dp),
            shape = RoundedCornerShape(16.dp),
            color = MaterialTheme.colorScheme.background
        ) {
            Column(modifier = Modifier.fillMaxSize()) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surface)
                        .padding(horizontal = 14.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "💬 Thread & Citations — ${view.targetTitle}",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.Bold,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    IconButton(onClick = onDismiss, modifier = Modifier.size(30.dp)) {
                        Icon(Icons.Default.Close, contentDescription = "Close")
                    }
                }
                HorizontalDivider()

                LazyColumn(
                    contentPadding = PaddingValues(12.dp),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth()
                ) {
                    if (targetTree != null) {
                        item(key = "rel_target") {
                            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                UiTreeView(tree = targetTree, callbacks = callbacks)
                                HorizontalDivider()
                            }
                        }
                    }

                    item(key = "rel_resp_hdr") {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "💬 Responses (${view.responses.size})",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold
                            )
                            if (view.responses.isEmpty()) {
                                Text(
                                    text = "No responses recorded yet.",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }

                    items(view.responses, key = { "rel_resp_${it.id}" }) { resp ->
                        UiTreeView(tree = resp.content, callbacks = callbacks)
                    }

                    if (view.citedBy.isNotEmpty()) {
                        item(key = "rel_cite_hdr") {
                            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                                HorizontalDivider()
                                Text(
                                    text = "🔗 Cited by (${view.citedBy.size})",
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold
                                )
                            }
                        }
                        items(view.citedBy, key = { "rel_cite_${it.id}" }) { cited ->
                            UiTreeView(tree = cited.content, callbacks = callbacks)
                        }
                    }
                }
            }
        }
    }
}

@Composable
fun ImageLightboxDialog(
    title: String,
    bytes: ByteArray,
    onDismiss: () -> Unit
) {
    val bmp = rememberDecodedBitmap(bytes, maxDimensionPx = 2560)
    var scale by remember { mutableFloatStateOf(1f) }
    var offsetX by remember { mutableFloatStateOf(0f) }
    var offsetY by remember { mutableFloatStateOf(0f) }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false)
    ) {
        Surface(
            modifier = Modifier.fillMaxSize(),
            color = Color.Black.copy(alpha = 0.94f)
        ) {
            Box(modifier = Modifier.fillMaxSize()) {
                if (bmp != null) {
                    Image(
                        bitmap = bmp,
                        contentDescription = title,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxSize()
                            .pointerInput(Unit) {
                                detectTransformGestures { _, pan, zoom, _ ->
                                    val nextScale = (scale * zoom).coerceIn(1f, 5f)
                                    scale = nextScale
                                    if (nextScale > 1f) {
                                        offsetX += pan.x
                                        offsetY += pan.y
                                    } else {
                                        offsetX = 0f
                                        offsetY = 0f
                                    }
                                }
                            }
                            .graphicsLayer(
                                scaleX = scale,
                                scaleY = scale,
                                translationX = offsetX,
                                translationY = offsetY
                            )
                    )
                }
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .align(Alignment.TopCenter)
                        .background(Color.Black.copy(alpha = 0.55f))
                        .padding(horizontal = 12.dp, vertical = 10.dp),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = title.ifBlank { "Image" },
                        color = Color.White,
                        style = MaterialTheme.typography.titleSmall,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    IconButton(onClick = onDismiss) {
                        Icon(Icons.Default.Close, contentDescription = "Close", tint = Color.White)
                    }
                }
            }
        }
    }
}

internal fun fileCategoryGlyph(extension: String, mimeType: String): String {
    val ext = extension.lowercase()
    val mime = mimeType.lowercase()
    return when {
        ext in setOf("ods", "xlsx", "xls", "csv", "tsv") ||
            mime.contains("spreadsheet") ||
            mime.contains("excel") ||
            mime == "text/csv" -> "📊"
        ext in setOf("pdf", "odt", "docx", "doc", "odp", "pptx", "epub", "txt") ||
            mime.contains("pdf") ||
            mime.contains("wordprocessing") ||
            mime.contains("presentation") ||
            mime.contains("opendocument") -> "📄"
        ext in setOf("zip", "tar", "gz", "tgz", "7z") ||
            mime.contains("zip") ||
            mime.contains("tar") ||
            mime.contains("gzip") ||
            mime.contains("compressed") -> "📦"
        ext in setOf("mp4", "m4v", "webm", "mkv", "mov") || mime.startsWith("video/") -> "🎬"
        ext in setOf("mp3", "ogg", "oga", "flac", "wav") || mime.startsWith("audio/") -> "🎵"
        else -> "📎"
    }
}

@Composable
fun FileAttachmentCard(
    file: UiKind.FileAttachment,
    node: UiNode,
    callbacks: UiRenderCallbacks,
    showActions: Boolean,
    modifier: Modifier = Modifier
) {
    val accent = MaterialTheme.colorScheme.primary
    val handle = node.itemHandle
    val glyph = fileCategoryGlyph(file.extension, file.mimeType)

    Surface(
        shape = RoundedCornerShape(14.dp),
        border = BorderStroke(
            1.dp,
            if (node.onStack || node.sealedInTosStream) accent else MaterialTheme.colorScheme.outlineVariant
        ),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
        modifier = modifier.fillMaxWidth()
    ) {
        Column(
            modifier = Modifier.padding(10.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp)
        ) {
            if (showActions && node.respondsTo != null) {
                RespondsToChip(
                    parent = node.respondsTo!!,
                    onOpenCitation = callbacks.onOpenCitation
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                    modifier = Modifier.weight(1f)
                ) {
                    Text(
                        text = glyph,
                        fontSize = 22.sp
                    )
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(
                            text = file.filename,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis
                        )
                        Surface(
                            shape = RoundedCornerShape(6.dp),
                            color = MaterialTheme.colorScheme.surface.copy(alpha = 0.7f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                        ) {
                            Text(
                                text = file.mimeType,
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = accent,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                            )
                        }
                        val metaParts = buildList {
                            add(formatBytesUi(file.byteSize.toLong()))
                            if (file.sha256Short.isNotBlank()) add("sha:${file.sha256Short}")
                            file.author?.takeIf { it.isNotBlank() }?.let { add(it) }
                            add(
                                when {
                                    file.blobReady -> "✓ Local"
                                    !file.hasKey -> "🔒 Key required"
                                    else -> "☁ Sync on open"
                                }
                            )
                            if (!file.reshareAllowed) add("🔒 Eyes-only")
                        }
                        Text(
                            text = metaParts.joinToString(" · "),
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
                if (handle != null) {
                    PlusStackButton(
                        onStack = node.onStack,
                        sealedInStream = node.sealedInTosStream,
                        onClick = { callbacks.onTapHandle(handle) }
                    )
                }
            }

            if (showActions) {
                if (callbacks.inStackInspector && handle != null) {
                    DisableSelection {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            if (file.openBlocked) {
                                Surface(
                                    shape = RoundedCornerShape(8.dp),
                                    color = MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.55f),
                                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.error.copy(alpha = 0.6f))
                                ) {
                                    Text(
                                        text = "⚠ Save only",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.error,
                                        fontFamily = FontFamily.Monospace,
                                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp)
                                    )
                                }
                            } else {
                                Button(
                                    onClick = {
                                        callbacks.onOpenFileFromStack?.invoke(handle, file.filename, file.mimeType)
                                    },
                                    enabled = file.hasKey && callbacks.onOpenFileFromStack != null,
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                                ) {
                                    Text("📂 Open", style = MaterialTheme.typography.labelMedium)
                                }
                            }

                            OutlinedButton(
                                onClick = {
                                    callbacks.onSaveFileFromStack?.invoke(handle, file.filename, file.mimeType)
                                },
                                enabled = file.hasKey && callbacks.onSaveFileFromStack != null,
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 6.dp)
                            ) {
                                Text("💾 Save", style = MaterialTheme.typography.labelMedium)
                            }
                        }
                    }
                } else {
                    Text(
                        text = "Push to Stack (+) to open or save",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }

                if (!callbacks.inStackInspector) {
                    node.scopeRollup?.let { ScopeRollupBanner(it, callbacks.onFocusScope) }
                }
                RelationsFooterRow(
                    itemHandle = handle,
                    itemId = node.itemId ?: file.fileId,
                    responseCount = node.responseCount,
                    citedByCount = node.citedByCount,
                    summaryHint = file.filename,
                    callbacks = callbacks,
                    allowBranch = !callbacks.inStackInspector && node.scopeRollup == null
                )
            }
        }
    }
}

internal fun formatBytesUi(bytes: Long): String {
    return when {
        bytes >= 1_048_576L -> String.format("%.1f MB", bytes.toDouble() / 1_048_576.0)
        bytes >= 1024L -> String.format("%.1f KB", bytes.toDouble() / 1024.0)
        else -> "$bytes B"
    }
}
