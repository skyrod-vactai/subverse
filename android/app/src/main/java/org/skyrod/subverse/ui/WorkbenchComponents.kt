package org.skyrod.subverse.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.gestures.detectDragGesturesAfterLongPress
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Close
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
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isShiftPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.PeerMeshStatus
import org.skyrod.subverse.ffi.PublicIdentity
import org.skyrod.subverse.ffi.SpecSlotCheck
import org.skyrod.subverse.ffi.StackBridge
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.UiTree
import org.skyrod.subverse.ffi.WordCompletion
import org.skyrod.subverse.ffi.WordExample
import org.skyrod.subverse.ffi.WordModuleCount

@Composable
fun ReceptionBarsButton(
    netState: HostNetworkState,
    peerMesh: PeerMeshStatus,
    onClick: () -> Unit
) {
    val dark = isSystemInDarkTheme()
    val hasMeshPeers = peerMesh.connectedPeers.isNotEmpty() ||
        peerMesh.activeRelaysForUs.isNotEmpty() ||
        peerMesh.lanPeerCount > 0u
    val (barColor, activeBars) = when {
        !netState.online -> (if (dark) Color(0xFFF87171) else Color(0xFFDC2626)) to 0
        !hasMeshPeers || (!peerMesh.isDirectReachable && peerMesh.activeRelaysForUs.isEmpty() && peerMesh.lanPeerCount == 0u) ->
            (if (dark) Color(0xFFFBBF24) else Color(0xFFD97706)) to 1
        netState.metered || (!peerMesh.isDirectReachable && peerMesh.activeRelaysForUs.size == 1) ->
            (if (dark) Color(0xFFFBBF24) else Color(0xFFD97706)) to 3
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

data class KcatsDraftPrefixScan(
    val inString: Boolean,
    val inComment: Boolean,
    val bracketDepth: Int,
    val trailingPrefix: String
)

/**
 * Scans [draftBeforeCursor] like `subverse_core::word_help::tokenize_kcats_draft` to find
 * whether the cursor is inside a string/comment, current bracket nesting, and trailing partial atom.
 */
fun scanKcatsDraftPrefix(draftBeforeCursor: String): KcatsDraftPrefixScan {
    val len = draftBeforeCursor.length
    var i = 0
    var bracketDepth = 0
    var inString = false
    var inComment = false
    var trailingPrefix = ""

    while (i < len) {
        val cp = Character.codePointAt(draftBeforeCursor, i)
        val chCount = Character.charCount(cp)

        if (cp == ';'.code && i + 1 < len && draftBeforeCursor[i + 1] == ';') {
            inComment = true
            i += 2
            while (i < len && draftBeforeCursor[i] != '\n') {
                i++
            }
            if (i < len && draftBeforeCursor[i] == '\n') {
                inComment = false
                i++
            }
            continue
        }

        if (Character.isWhitespace(cp)) {
            i += chCount
            continue
        }

        if (cp == '"'.code) {
            i++
            var closed = false
            var escaped = false
            while (i < len) {
                val c = Character.codePointAt(draftBeforeCursor, i)
                i += Character.charCount(c)
                if (escaped) {
                    escaped = false
                } else if (c == '\\'.code) {
                    escaped = true
                } else if (c == '"'.code) {
                    closed = true
                    break
                }
            }
            if (!closed) {
                inString = true
                trailingPrefix = ""
                break
            }
            continue
        }

        if (cp == '['.code) {
            bracketDepth++
            i++
            continue
        }

        if (cp == ']'.code) {
            if (bracketDepth > 0) bracketDepth--
            i++
            continue
        }

        val start = i
        while (i < len) {
            val c = Character.codePointAt(draftBeforeCursor, i)
            if (Character.isWhitespace(c) || c == '['.code || c == ']'.code || c == '"'.code || c == ';'.code) {
                break
            }
            i += Character.charCount(c)
        }
        if (i == start) {
            // Standalone `;` (not `;;`) should still advance safely without looping.
            i += chCount
            continue
        }
        val atom = draftBeforeCursor.substring(start, i)
        if (atom == "#b64") {
            var j = i
            while (j < len) {
                val c = Character.codePointAt(draftBeforeCursor, j)
                if (!Character.isWhitespace(c)) break
                j += Character.charCount(c)
            }
            if (j < len && draftBeforeCursor[j] == '"') {
                j++
                var closed = false
                var escaped = false
                while (j < len) {
                    val c = Character.codePointAt(draftBeforeCursor, j)
                    j += Character.charCount(c)
                    if (escaped) {
                        escaped = false
                    } else if (c == '\\'.code) {
                        escaped = true
                    } else if (c == '"'.code) {
                        closed = true
                        break
                    }
                }
                if (!closed) {
                    inString = true
                    trailingPrefix = ""
                    break
                }
                i = j
                continue
            }
        }

        if (i == len) {
            trailingPrefix = atom
        }
    }

    return KcatsDraftPrefixScan(
        inString = inString,
        inComment = inComment,
        bracketDepth = bracketDepth,
        trailingPrefix = trailingPrefix
    )
}

/**
 * Inserts [word] at the current cursor/selection in [current] with clean spacing for kcats tokens.
 */
fun insertWordAtCursor(current: TextFieldValue, word: String): TextFieldValue {
    val text = current.text
    val start = current.selection.min.coerceIn(0, text.length)
    val end = current.selection.max.coerceIn(0, text.length)
    val needsLeadingSpace = start > 0 && !text[start - 1].isWhitespace() && text[start - 1] != '['
    val hasTrailingSpace = end < text.length && text[end].isWhitespace()
    val leading = if (needsLeadingSpace) " " else ""
    val trailing = if (!hasTrailingSpace) " " else ""
    val inserted = "$leading$word$trailing"
    val newText = text.substring(0, start) + inserted + text.substring(end)
    val newCursor = (start + inserted.length + (if (hasTrailingSpace) 1 else 0))
        .coerceAtMost(newText.length)
    return TextFieldValue(text = newText, selection = TextRange(newCursor))
}

/**
 * Inserts paired delimiters ([open], [close]) at cursor (placing cursor inside) or wraps the active selection.
 */
fun insertPairedDelimiter(current: TextFieldValue, open: String, close: String): TextFieldValue {
    val text = current.text
    val start = current.selection.min.coerceIn(0, text.length)
    val end = current.selection.max.coerceIn(0, text.length)
    if (start != end) {
        val selected = text.substring(start, end)
        val inserted = "$open$selected$close"
        val newText = text.substring(0, start) + inserted + text.substring(end)
        val newCursor = (start + inserted.length).coerceAtMost(newText.length)
        return TextFieldValue(text = newText, selection = TextRange(newCursor))
    }
    val needsLeadingSpace = start > 0 && !text[start - 1].isWhitespace() && text[start - 1] != '['
    val leading = if (needsLeadingSpace) " " else ""
    val inserted = "$leading$open$close"
    val newText = text.substring(0, start) + inserted + text.substring(end)
    val newCursor = (start + leading.length + open.length).coerceAtMost(newText.length)
    return TextFieldValue(text = newText, selection = TextRange(newCursor))
}

/**
 * Applies balanced bracket pairing for interactive `kcats` typing and deletion:
 * - Typing `[` outside strings/comments inserts `[]` with cursor inside (or wraps active selection).
 * - Typing `]` right before an existing `]` outside strings/comments skips over it.
 * - Deleting either `[` or `]` of an empty `[]` pair outside strings/comments deletes both brackets.
 */
fun applyKcatsBracketPairing(
    previous: TextFieldValue,
    incoming: TextFieldValue
): TextFieldValue {
    val oldText = previous.text
    val newText = incoming.text
    if (oldText == newText) return incoming

    val oldStart = previous.selection.min.coerceIn(0, oldText.length)
    val oldEnd = previous.selection.max.coerceIn(0, oldText.length)

    // 1. Typing `[` with a non-empty selection wraps the selection in `[...]`
    if (oldStart < oldEnd &&
        incoming.selection.collapsed &&
        incoming.selection.start == oldStart + 1 &&
        newText == oldText.substring(0, oldStart) + "[" + oldText.substring(oldEnd)
    ) {
        val scan = scanKcatsDraftPrefix(oldText.substring(0, oldStart))
        if (!scan.inString && !scan.inComment) {
            val selected = oldText.substring(oldStart, oldEnd)
            val wrapped = "[$selected]"
            val result = oldText.substring(0, oldStart) + wrapped + oldText.substring(oldEnd)
            return TextFieldValue(
                text = result,
                selection = TextRange(oldStart + wrapped.length)
            )
        }
        return incoming
    }

    if (!previous.selection.collapsed || !incoming.selection.collapsed) {
        return incoming
    }

    val pos = oldStart
    val newPos = incoming.selection.start.coerceIn(0, newText.length)

    // 2. Single character inserted at `pos`
    if (newText.length == oldText.length + 1 &&
        newPos == pos + 1 &&
        newText.substring(0, pos) == oldText.substring(0, pos) &&
        newText.substring(pos + 1) == oldText.substring(pos)
    ) {
        val inserted = newText[pos]
        val scan = scanKcatsDraftPrefix(oldText.substring(0, pos))
        if (!scan.inString && !scan.inComment) {
            if (inserted == '[') {
                val result = oldText.substring(0, pos) + "[]" + oldText.substring(pos)
                return TextFieldValue(
                    text = result,
                    selection = TextRange(pos + 1)
                )
            }
            if (inserted == ']' && pos < oldText.length && oldText[pos] == ']') {
                return TextFieldValue(
                    text = oldText,
                    selection = TextRange(pos + 1)
                )
            }
        }
        return incoming
    }

    // 3. Single character deleted (Backspace at `pos - 1` or forward Delete at `pos`)
    if (oldText.length == newText.length + 1) {
        // 3a. Backspace deleted character at `pos - 1`
        if (pos > 0 &&
            newPos == pos - 1 &&
            newText == oldText.substring(0, pos - 1) + oldText.substring(pos)
        ) {
            val deleted = oldText[pos - 1]
            // Cursor was between `[` and `]` (`[|]`): delete both
            if (deleted == '[' && pos < oldText.length && oldText[pos] == ']') {
                val scan = scanKcatsDraftPrefix(oldText.substring(0, pos - 1))
                if (!scan.inString && !scan.inComment) {
                    val result = oldText.substring(0, pos - 1) + oldText.substring(pos + 1)
                    return TextFieldValue(
                        text = result,
                        selection = TextRange(pos - 1)
                    )
                }
            }
            // Cursor was right after empty `[]` (`[]|`): delete both
            if (deleted == ']' && pos >= 2 && oldText[pos - 2] == '[') {
                val scan = scanKcatsDraftPrefix(oldText.substring(0, pos - 2))
                if (!scan.inString && !scan.inComment) {
                    val result = oldText.substring(0, pos - 2) + oldText.substring(pos)
                    return TextFieldValue(
                        text = result,
                        selection = TextRange(pos - 2)
                    )
                }
            }
        }

        // 3b. Forward Delete removed `[` at `pos` when immediately followed by `]`
        if (pos < oldText.length &&
            newPos == pos &&
            newText == oldText.substring(0, pos) + oldText.substring(pos + 1) &&
            oldText[pos] == '[' &&
            pos + 1 < oldText.length &&
            oldText[pos + 1] == ']'
        ) {
            val scan = scanKcatsDraftPrefix(oldText.substring(0, pos))
            if (!scan.inString && !scan.inComment) {
                val result = oldText.substring(0, pos) + oldText.substring(pos + 2)
                return TextFieldValue(
                    text = result,
                    selection = TextRange(pos)
                )
            }
        }
    }

    return incoming
}

/**
 * Returns whether the composer dock is operating in kcats REPL mode (and should therefore display
 * kcats word hints and completions) rather than plain message mode.
 */
fun shouldShowKcatsWordHints(
    isWorkspace: Boolean,
    hasLocalInput: Boolean,
    isKcatsMode: Boolean
): Boolean = isWorkspace || !hasLocalInput || isKcatsMode

/**
 * Replaces the trailing partial kcats token before cursor with [replacementWord].
 */
fun applyTokenCompletion(current: TextFieldValue, replacementWord: String): TextFieldValue {
    val text = current.text
    val start = current.selection.min.coerceIn(0, text.length)
    val end = current.selection.max.coerceIn(0, text.length)
    val scan = scanKcatsDraftPrefix(text.substring(0, start))
    val replaceStart = if (!scan.inString && !scan.inComment && scan.trailingPrefix.isNotEmpty()) {
        (start - scan.trailingPrefix.length).coerceAtLeast(0)
    } else {
        start
    }
    val hasTrailingSpace = end < text.length && text[end].isWhitespace()
    val inserted = replacementWord + (if (!hasTrailingSpace) " " else "")
    val newText = text.substring(0, replaceStart) + inserted + text.substring(end)
    val newCursor = (replaceStart + inserted.length + (if (hasTrailingSpace) 1 else 0))
        .coerceAtMost(newText.length)
    return TextFieldValue(text = newText, selection = TextRange(newCursor))
}

@Composable
fun WorkspaceHelpButton(onClick: () -> Unit) {
    Surface(
        onClick = onClick,
        shape = CircleShape,
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .size(30.dp)
            .semantics { contentDescription = "Workspace REPL Help" }
    ) {
        Box(contentAlignment = Alignment.Center) {
            Text(
                text = "?",
                style = MaterialTheme.typography.labelLarge,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.Bold,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

private data class WorkspaceStarterExpr(val code: String, val summary: String)

private val WORKSPACE_STARTER_EXPRESSIONS = listOf(
    WorkspaceStarterExpr("node", "Inspect node action pipes (streams, weaves, personas, follow, notify)"),
    WorkspaceStarterExpr("schemas graph-query", "Browse all loaded graph_node schemas"),
    WorkspaceStarterExpr("photos trusted graph-query", "Query trusted photos in subverse.db"),
    WorkspaceStarterExpr("contacts trusted graph-query", "Query trusted contacts"),
    WorkspaceStarterExpr("identity graph-query", "Inspect local identity records"),
    WorkspaceStarterExpr("peers", "Show connected P2P mesh peers")
)

@Composable
fun WorkspaceHelpDialog(
    schemaCount: Int,
    provenanceText: String,
    onDismiss: () -> Unit,
    onRunExpression: (String) -> Unit,
    onLoadExpression: (String) -> Unit,
    onOpenQrIntro: () -> Unit
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = "Personal Workspace · kcats REPL",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.SemiBold
            )
        },
        text = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                val baseLead = "Private kcats REPL over local subverse.db ($schemaCount schemas loaded). Evaluated values push onto your Stack (ToS = #0) and render in the Object Browser."
                val desc = if (provenanceText.isNotBlank() &&
                    !provenanceText.contains("Private kcats REPL over local subverse.db", ignoreCase = true)
                ) {
                    "$provenanceText — $baseLead"
                } else {
                    baseLead
                }
                SelectionContainer {
                    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                        Text(
                            text = desc,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )

                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(
                                modifier = Modifier.padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                Text(
                                    text = "• Tap a word chip to run it (when input is empty) or insert it into your draft.",
                                    style = MaterialTheme.typography.labelSmall
                                )
                                Text(
                                    text = "• Long-press any word chip to inspect its [spec], stack checks, and examples.",
                                    style = MaterialTheme.typography.labelSmall
                                )
                                Text(
                                    text = "• Type prefixes or English aliases (e.g. map, get, len) for live emoji completions.",
                                    style = MaterialTheme.typography.labelSmall
                                )
                            }
                        }
                    }
                }

                Text(
                    text = "Starter Expressions (tap to run)",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold
                )

                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    WORKSPACE_STARTER_EXPRESSIONS.forEach { expr ->
                        Surface(
                            onClick = { onRunExpression(expr.code) },
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .padding(start = 10.dp, end = 4.dp, top = 7.dp, bottom = 7.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Column(
                                    modifier = Modifier.weight(1f),
                                    verticalArrangement = Arrangement.spacedBy(2.dp)
                                ) {
                                    Text(
                                        text = expr.code,
                                        style = MaterialTheme.typography.labelMedium,
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.SemiBold,
                                        color = MaterialTheme.colorScheme.primary
                                    )
                                    Text(
                                        text = expr.summary,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant
                                    )
                                }
                                TextButton(
                                    onClick = { onLoadExpression(expr.code) },
                                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp)
                                ) {
                                    Text("Edit", style = MaterialTheme.typography.labelSmall)
                                }
                            }
                        }
                    }
                }

                OutlinedButton(
                    onClick = onOpenQrIntro,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("📷 Introduce Contact via QR")
                }
            }
        },
        confirmButton = {
            TextButton(onClick = onDismiss) {
                Text("Close")
            }
        }
    )
}

private data class InspectedWordInfo(
    val word: String,
    val matchedAlias: String?,
    val module: String,
    val specSummary: String,
    val slotChecks: List<SpecSlotCheck>,
    val doc: String?,
    val examples: List<WordExample>,
    val bridges: List<StackBridge>,
    val isPeerWord: Boolean,
    val fromCompletion: Boolean
)

@OptIn(ExperimentalFoundationApi::class, ExperimentalLayoutApi::class)
@Composable
private fun KcatsCompletionsStrip(
    completions: List<WordCompletion>,
    inspectedWordName: String?,
    onApplyCompletion: (WordCompletion) -> Unit,
    onInspectWord: (String) -> Unit
) {
    if (completions.isEmpty()) return
    val dark = isSystemInDarkTheme()
    val accent = MaterialTheme.colorScheme.primary
    val warnColor = if (dark) Color(0xFFFBBF24) else Color(0xFFB45309)
    val okColor = if (dark) Color(0xFF4ADE80) else Color(0xFF15803D)

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
            .padding(horizontal = 8.dp, vertical = 2.dp),
        horizontalArrangement = Arrangement.spacedBy(5.dp),
        verticalAlignment = Alignment.CenterVertically
    ) {
        completions.forEach { comp ->
            val isInspected = inspectedWordName == comp.word
            val shape = RoundedCornerShape(9.dp)
            val borderColor = when {
                isInspected -> accent
                comp.fitsStack -> accent.copy(alpha = 0.45f)
                else -> warnColor.copy(alpha = 0.55f)
            }
            val bgColor = when {
                isInspected -> MaterialTheme.colorScheme.secondaryContainer
                comp.fitsStack -> accent.copy(alpha = 0.1f)
                else -> warnColor.copy(alpha = 0.1f)
            }
            Row(
                modifier = Modifier
                    .height(28.dp)
                    .clip(shape)
                    .background(bgColor, shape)
                    .border(BorderStroke(if (isInspected) 1.5.dp else 1.dp, borderColor), shape)
                    .combinedClickable(
                        onClick = { onApplyCompletion(comp) },
                        onLongClick = { onInspectWord(comp.word) }
                    )
                    .padding(horizontal = 8.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Text(
                    text = comp.word,
                    fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = MaterialTheme.colorScheme.onSurface,
                    maxLines = 1
                )
                comp.matchedAlias?.takeIf { it.isNotBlank() }?.let { alias ->
                    Text(
                        text = "· $alias",
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1
                    )
                }
                Text(
                    text = if (comp.fitsStack) "✓" else "⚠",
                    fontFamily = FontFamily.Monospace,
                    style = MaterialTheme.typography.labelSmall,
                    color = if (comp.fitsStack) okColor else warnColor
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SuggestedWordChip(
    word: SuggestedWord,
    isInspected: Boolean,
    accent: Color,
    onAccent: Color,
    peerAccent: Color,
    onPeerAccent: Color,
    onClick: () -> Unit,
    onLongClick: () -> Unit
) {
    val shape = CircleShape
    val containerColor = when {
        isInspected -> MaterialTheme.colorScheme.secondaryContainer
        word.isPeerWord -> if (word.isPrimary) peerAccent else peerAccent.copy(alpha = 0.16f)
        word.isPrimary -> accent
        else -> MaterialTheme.colorScheme.surface
    }
    val contentColor = when {
        isInspected -> MaterialTheme.colorScheme.onSecondaryContainer
        word.isPeerWord -> if (word.isPrimary) onPeerAccent else peerAccent
        word.isPrimary -> onAccent
        else -> MaterialTheme.colorScheme.primary
    }
    val border = when {
        isInspected -> BorderStroke(1.5.dp, accent)
        word.isPeerWord && !word.isPrimary -> BorderStroke(1.dp, peerAccent)
        !word.isPrimary && !word.isPeerWord -> BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
        else -> null
    }

    Box(
        modifier = Modifier
            .height(28.dp)
            .clip(shape)
            .background(containerColor, shape)
            .then(if (border != null) Modifier.border(border, shape) else Modifier)
            .combinedClickable(
                onClick = onClick,
                onLongClick = onLongClick
            )
            .padding(horizontal = 10.dp),
        contentAlignment = Alignment.Center
    ) {
        Text(
            text = word.label,
            fontFamily = FontFamily.Monospace,
            style = MaterialTheme.typography.labelMedium,
            color = contentColor,
            maxLines = 1
        )
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun KcatsWordInspectorCard(
    info: InspectedWordInfo,
    onInsert: () -> Unit,
    onRun: () -> Unit,
    onApplyBridge: (String) -> Unit,
    onClose: () -> Unit
) {
    val dark = isSystemInDarkTheme()
    val accent = MaterialTheme.colorScheme.primary
    val peerAccent = if (dark) Color(0xFFF59E0B) else Color(0xFFB45309)
    val okColor = if (dark) Color(0xFF4ADE80) else Color(0xFF15803D)
    val warnColor = if (dark) Color(0xFFFBBF24) else Color(0xFFB45309)

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
        border = BorderStroke(1.dp, accent.copy(alpha = 0.5f)),
        modifier = Modifier
            .fillMaxWidth()
            .padding(horizontal = 10.dp, vertical = 4.dp)
    ) {
        SelectionContainer {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 10.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(
                        text = info.word,
                        style = MaterialTheme.typography.titleSmall,
                        fontFamily = FontFamily.Monospace,
                        fontWeight = FontWeight.Bold,
                        color = MaterialTheme.colorScheme.onSurface
                    )
                    info.matchedAlias?.takeIf { it.isNotBlank() }?.let { alias ->
                        Text(
                            text = "· $alias",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    Text(
                        text = "[${info.module}]",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = if (info.isPeerWord) peerAccent else MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.weight(1f),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                    DisableSelection {
                        DockMiniChip(label = "Insert", active = false, onClick = onInsert)
                        DockMiniChip(label = "▶ Run", active = true, onClick = onRun)
                        IconButton(
                            onClick = onClose,
                            modifier = Modifier.size(24.dp)
                        ) {
                            Icon(
                                Icons.Default.Close,
                                contentDescription = "Close Word Help",
                                modifier = Modifier.size(14.dp)
                            )
                        }
                    }
                }

                if (info.specSummary.isNotBlank()) {
                    Text(
                        text = info.specSummary,
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = accent
                    )
                }

                if (info.slotChecks.isNotEmpty()) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp)
                    ) {
                        info.slotChecks.forEach { sc ->
                            val slotLbl = if (sc.slotIndex == 0u) "ToS" else "#${sc.slotIndex}"
                            val actual = sc.actualType ?: "<empty>"
                            val param = sc.paramName?.let { " $it" } ?: ""
                            val mark = if (sc.matches) "✓" else "✗"
                            Text(
                                text = "$mark $slotLbl: $actual vs ${sc.expectedType}$param",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = if (sc.matches) okColor else MaterialTheme.colorScheme.error
                            )
                        }
                    }
                }

                info.doc?.trim()?.takeIf { it.isNotEmpty() }?.let { docStr ->
                    Text(
                        text = docStr,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 3,
                        overflow = TextOverflow.Ellipsis
                    )
                }

                if (info.examples.isNotEmpty()) {
                    Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        info.examples.take(2).forEach { ex ->
                            val descPart = ex.description?.takeIf { it.isNotBlank() }?.let { " · $it" } ?: ""
                            Text(
                                text = "${ex.code} => ${ex.expected}$descPart",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                    }
                }

                if (info.bridges.isNotEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "Bridge:",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = warnColor
                        )
                        DisableSelection {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                info.bridges.forEach { bridge ->
                                    DockMiniChip(
                                        label = bridge.code,
                                        active = true,
                                        onClick = { onApplyBridge(bridge.code) }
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

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun KcatsWordPalette(
    suggestedWords: List<SuggestedWord>,
    wordModules: List<WordModuleCount>,
    draftProjectedTypes: List<String>,
    completions: List<WordCompletion>,
    textFieldValue: TextFieldValue,
    onUpdateTextFieldValue: (TextFieldValue) -> Unit,
    onRunWord: (String) -> Unit
) {
    val dark = isSystemInDarkTheme()
    val accent = MaterialTheme.colorScheme.primary
    val onAccent = MaterialTheme.colorScheme.onPrimary
    val peerAccent = if (dark) Color(0xFFF59E0B) else Color(0xFFB45309)
    val onPeerAccent = if (dark) Color(0xFF1C1305) else Color.White
    val imeVisible = WindowInsets.isImeVisible

    var wordsExpanded by remember { mutableStateOf(false) }
    var selectedModule by remember { mutableStateOf<String?>(null) }
    var inspectedWordName by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(wordModules) {
        if (selectedModule != null && wordModules.none { it.module == selectedModule }) {
            selectedModule = null
        }
    }

    val inspectedInfo = inspectedWordName?.let { target ->
        val sw = suggestedWords.find { it.word == target }
        val comp = completions.find { it.word == target }
        when {
            sw != null -> InspectedWordInfo(
                word = sw.word,
                matchedAlias = comp?.matchedAlias,
                module = sw.module,
                specSummary = sw.specSummary,
                slotChecks = sw.slotChecks,
                doc = sw.doc,
                examples = sw.examples,
                bridges = if (comp != null && !comp.fitsStack) comp.bridges else emptyList(),
                isPeerWord = sw.isPeerWord,
                fromCompletion = comp != null
            )
            comp != null -> InspectedWordInfo(
                word = comp.word,
                matchedAlias = comp.matchedAlias,
                module = comp.module,
                specSummary = comp.specSummary,
                slotChecks = comp.slotChecks,
                doc = comp.doc,
                examples = comp.examples,
                bridges = if (!comp.fitsStack) comp.bridges else emptyList(),
                isPeerWord = false,
                fromCompletion = true
            )
            else -> null
        }
    }

    val toggleInspect: (String) -> Unit = { word ->
        inspectedWordName = if (inspectedWordName == word) null else word
    }

    val handleSuggestedTap: (SuggestedWord) -> Unit = { w ->
        if (textFieldValue.text.isBlank()) {
            onRunWord(w.word)
        } else {
            onUpdateTextFieldValue(insertWordAtCursor(textFieldValue, w.word))
        }
    }

    val handleCompletionTap: (WordCompletion) -> Unit = { comp ->
        onUpdateTextFieldValue(applyTokenCompletion(textFieldValue, comp.word))
    }

    Column(modifier = Modifier.fillMaxWidth()) {
        if (inspectedInfo != null) {
            KcatsWordInspectorCard(
                info = inspectedInfo,
                onInsert = {
                    val cursor = textFieldValue.selection.min.coerceIn(0, textFieldValue.text.length)
                    val scan = scanKcatsDraftPrefix(textFieldValue.text.substring(0, cursor))
                    val shouldComplete = inspectedInfo.fromCompletion &&
                        !scan.inString &&
                        !scan.inComment &&
                        scan.trailingPrefix.isNotEmpty()
                    val updated = if (shouldComplete) {
                        applyTokenCompletion(textFieldValue, inspectedInfo.word)
                    } else {
                        insertWordAtCursor(textFieldValue, inspectedInfo.word)
                    }
                    onUpdateTextFieldValue(updated)
                },
                onRun = {
                    onRunWord(inspectedInfo.word)
                    inspectedWordName = null
                },
                onApplyBridge = { bridgeCode ->
                    onUpdateTextFieldValue(applyTokenCompletion(textFieldValue, bridgeCode))
                    inspectedWordName = null
                },
                onClose = { inspectedWordName = null }
            )
        }

        if (completions.isNotEmpty()) {
            KcatsCompletionsStrip(
                completions = completions,
                inspectedWordName = inspectedWordName,
                onApplyCompletion = handleCompletionTap,
                onInspectWord = toggleInspect
            )
            HorizontalDivider()
        }

        // Compact Word Suggest Toolbar + Quick Delimiter Helper Chips
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 8.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Row(
                modifier = Modifier
                    .weight(1f)
                    .horizontalScroll(rememberScrollState()),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp)
            ) {
                if (suggestedWords.isNotEmpty()) {
                    DockMiniChip(
                        label = "Words (${suggestedWords.size}) ${if (wordsExpanded) "▴" else "▾"}",
                        active = wordsExpanded,
                        onClick = { wordsExpanded = !wordsExpanded }
                    )
                } else {
                    Text(
                        text = "Words (0)",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
                if (textFieldValue.text.isNotBlank() && draftProjectedTypes.isNotEmpty()) {
                    Text(
                        text = "→ ${draftProjectedTypes.take(3).joinToString(" ")}",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = accent,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }

            Row(
                horizontalArrangement = Arrangement.spacedBy(4.dp),
                verticalAlignment = Alignment.CenterVertically
            ) {
                DockMiniChip(
                    label = "[ ]",
                    active = false,
                    onClick = { onUpdateTextFieldValue(insertPairedDelimiter(textFieldValue, "[", "]")) }
                )
                DockMiniChip(
                    label = "\" \"",
                    active = false,
                    onClick = { onUpdateTextFieldValue(insertPairedDelimiter(textFieldValue, "\"", "\"")) }
                )
                DockMiniChip(
                    label = "🔳",
                    active = false,
                    onClick = { onUpdateTextFieldValue(insertWordAtCursor(textFieldValue, "🔳")) }
                )
                if (textFieldValue.text.isNotEmpty()) {
                    DockMiniChip(
                        label = "Clear",
                        active = false,
                        onClick = { onUpdateTextFieldValue(TextFieldValue("", TextRange(0))) }
                    )
                }
            }
        }

        if (suggestedWords.isNotEmpty()) {
            if (!wordsExpanded) {
                if (completions.isEmpty()) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState())
                            .padding(horizontal = 8.dp, vertical = 3.dp),
                        horizontalArrangement = Arrangement.spacedBy(5.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        suggestedWords.forEach { w ->
                            SuggestedWordChip(
                                word = w,
                                isInspected = inspectedWordName == w.word,
                                accent = accent,
                                onAccent = onAccent,
                                peerAccent = peerAccent,
                                onPeerAccent = onPeerAccent,
                                onClick = { handleSuggestedTap(w) },
                                onLongClick = { toggleInspect(w.word) }
                            )
                        }
                    }
                }
            } else {
                // Expanded module-filtered word browser
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 3.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    DockMiniChip(
                        label = "All (${suggestedWords.size})",
                        active = selectedModule == null,
                        onClick = { selectedModule = null }
                    )
                    wordModules.forEach { mc ->
                        DockMiniChip(
                            label = "${mc.module} (${mc.count})",
                            active = selectedModule == mc.module,
                            onClick = { selectedModule = mc.module }
                        )
                    }
                }

                val filteredWords = if (selectedModule == null) {
                    suggestedWords
                } else {
                    suggestedWords.filter { it.module == selectedModule }
                }

                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(max = if (imeVisible) 116.dp else 168.dp)
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 10.dp, vertical = 5.dp)
                ) {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        filteredWords.forEach { w ->
                            SuggestedWordChip(
                                word = w,
                                isInspected = inspectedWordName == w.word,
                                accent = accent,
                                onAccent = onAccent,
                                peerAccent = peerAccent,
                                onPeerAccent = onPeerAccent,
                                onClick = { handleSuggestedTap(w) },
                                onLongClick = { toggleInspect(w.word) }
                            )
                        }
                    }
                }
            }
        }
    }
}

private fun Modifier.kcatsEnterKeyHandler(
    getTextFieldValue: () -> TextFieldValue,
    onUpdateTextFieldValue: (TextFieldValue) -> Unit,
    onSubmitInput: () -> Unit
): Modifier = onPreviewKeyEvent { keyEvent ->
    if (keyEvent.type == KeyEventType.KeyDown &&
        (keyEvent.key == Key.Enter || keyEvent.key == Key.NumPadEnter)
    ) {
        if (keyEvent.isShiftPressed) {
            val current = getTextFieldValue()
            val sel = current.selection
            val start = sel.min.coerceIn(0, current.text.length)
            val end = sel.max.coerceIn(0, current.text.length)
            val updatedText = buildString {
                append(current.text.substring(0, start))
                append('\n')
                append(current.text.substring(end))
            }
            onUpdateTextFieldValue(
                TextFieldValue(
                    text = updatedText,
                    selection = TextRange(start + 1)
                )
            )
            true
        } else {
            onSubmitInput()
            true
        }
    } else {
        false
    }
}

@Composable
private fun CompactKcatsTextField(
    value: TextFieldValue,
    onValueChange: (TextFieldValue) -> Unit,
    placeholder: String,
    isKcatsMode: Boolean,
    maxLines: Int = 4,
    onSubmitInput: () -> Unit,
    modifier: Modifier = Modifier
) {
    var focused by remember { mutableStateOf(false) }
    val borderColor = if (focused) {
        MaterialTheme.colorScheme.primary
    } else {
        MaterialTheme.colorScheme.outline
    }
    val textStyle = MaterialTheme.typography.bodyMedium.copy(
        fontFamily = if (isKcatsMode) FontFamily.Monospace else FontFamily.Default,
        color = MaterialTheme.colorScheme.onSurface
    )

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = MaterialTheme.colorScheme.surface,
        border = BorderStroke(if (focused) 1.5.dp else 1.dp, borderColor),
        modifier = modifier
    ) {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(min = 38.dp)
                .padding(horizontal = 10.dp, vertical = 7.dp),
            contentAlignment = Alignment.CenterStart
        ) {
            if (value.text.isEmpty()) {
                Text(
                    text = placeholder,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = if (isKcatsMode) FontFamily.Monospace else FontFamily.Default,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis
                )
            }
            BasicTextField(
                value = value,
                onValueChange = { incoming ->
                    val next = if (isKcatsMode) {
                        applyKcatsBracketPairing(previous = value, incoming = incoming)
                    } else {
                        incoming
                    }
                    onValueChange(next)
                },
                textStyle = textStyle,
                cursorBrush = SolidColor(MaterialTheme.colorScheme.primary),
                singleLine = false,
                minLines = 1,
                maxLines = maxLines,
                keyboardOptions = KeyboardOptions(
                    capitalization = if (isKcatsMode) KeyboardCapitalization.None else KeyboardCapitalization.Sentences,
                    autoCorrectEnabled = !isKcatsMode,
                    imeAction = ImeAction.Send
                ),
                keyboardActions = KeyboardActions(onSend = { onSubmitInput() }),
                modifier = Modifier
                    .fillMaxWidth()
                    .onFocusChanged { focused = it.isFocused }
                    .kcatsEnterKeyHandler(
                        getTextFieldValue = { value },
                        onUpdateTextFieldValue = onValueChange,
                        onSubmitInput = onSubmitInput
                    )
            )
        }
    }
}

@Composable
private fun StackStripSection(
    pills: List<StackPill>,
    selectedSlot: Int,
    highlightSelection: Boolean,
    showExpandToggle: Boolean,
    expanded: Boolean,
    canSendToWeave: Boolean,
    isWorkspace: Boolean,
    isRecording: Boolean,
    editMode: Boolean,
    movingIdx: Int?,
    onToggleEditMode: () -> Unit,
    onMovingIdxChange: (Int?) -> Unit,
    onToggleExpand: () -> Unit,
    onSelectSlot: (Int) -> Unit,
    onDropSlot: (Int) -> Unit,
    onReorderStack: (Int, Int) -> Unit,
    onPutIntoContainer: (Int, Int) -> Unit,
    onSendSlotToWeave: (Int) -> Unit,
    onPillDragUpdate: (StackPill?, Offset?) -> Unit,
    onPillDropAtRoot: (Int, Offset) -> Unit,
    onOpenHistory: () -> Unit,
    onStartVoiceRecording: () -> Unit,
    onStopVoiceRecording: () -> Unit,
    onOpenDocComposer: () -> Unit,
    onPickImage: () -> Unit,
    onAttachFile: () -> Unit,
    onShareLocation: () -> Unit = {}
) {
    val accent = MaterialTheme.colorScheme.primary
    val onAccent = MaterialTheme.colorScheme.onPrimary
    val isEmpty = pills.isEmpty()
    var showAddContentMenu by remember { mutableStateOf(false) }

    Column(modifier = Modifier.fillMaxWidth()) {
        // Stack Header
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 10.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(5.dp),
                modifier = if (showExpandToggle && !isEmpty) {
                    Modifier.clickable { onToggleExpand() }
                } else {
                    Modifier
                }
            ) {
                if (showExpandToggle && !isEmpty) {
                    Icon(
                        imageVector = if (expanded) Icons.Default.KeyboardArrowDown else Icons.Default.KeyboardArrowUp,
                        contentDescription = "Toggle Stack Canvas",
                        modifier = Modifier.size(15.dp)
                    )
                }
                Text(
                    text = "Stack",
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.SemiBold
                )
                Surface(
                    shape = CircleShape,
                    color = MaterialTheme.colorScheme.secondaryContainer
                ) {
                    Text(
                        text = if (isEmpty) "Empty" else pills.size.toString(),
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        modifier = Modifier.padding(horizontal = 6.dp, vertical = 1.dp)
                    )
                }
                if (!isWorkspace && canSendToWeave && pills.any { it.canSendToWeave } && !editMode) {
                    Text(
                        text = "Hold & drag ↑ to send",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(4.dp)
            ) {
                Box {
                    Box(
                        modifier = Modifier
                            .size(24.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(
                                if (isRecording) accent.copy(alpha = 0.16f) else Color.Transparent
                            )
                            .clickable { showAddContentMenu = true },
                        contentAlignment = Alignment.Center
                    ) {
                        Icon(
                            imageVector = Icons.Default.AttachFile,
                            contentDescription = "Add content",
                            modifier = Modifier.size(15.dp),
                            tint = if (isRecording) accent else MaterialTheme.colorScheme.onSurface
                        )
                    }
                    DropdownMenu(
                        expanded = showAddContentMenu,
                        onDismissRequest = { showAddContentMenu = false }
                    ) {
                        DropdownMenuItem(
                            text = { Text("📝 New Doc") },
                            onClick = {
                                showAddContentMenu = false
                                onOpenDocComposer()
                            }
                        )
                        DropdownMenuItem(
                            text = {
                                Text(if (isRecording) "⏹ Stop Voice Note" else "🎙️ Voice Note")
                            },
                            onClick = {
                                showAddContentMenu = false
                                if (isRecording) onStopVoiceRecording() else onStartVoiceRecording()
                            }
                        )
                        DropdownMenuItem(
                            text = { Text("🖼️ Image") },
                            onClick = {
                                showAddContentMenu = false
                                onPickImage()
                            }
                        )
                        DropdownMenuItem(
                            text = { Text("📎 File") },
                            onClick = {
                                showAddContentMenu = false
                                onAttachFile()
                            }
                        )
                        DropdownMenuItem(
                            text = { Text("📍 Location") },
                            onClick = {
                                showAddContentMenu = false
                                onShareLocation()
                            }
                        )
                    }
                }

                if (!isEmpty) {
                    Box(
                        modifier = Modifier
                            .size(24.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(if (editMode) accent else Color.Transparent)
                            .border(
                                width = 1.dp,
                                color = if (editMode) accent else MaterialTheme.colorScheme.outlineVariant,
                                shape = RoundedCornerShape(6.dp)
                            )
                            .clickable(onClick = onToggleEditMode),
                        contentAlignment = Alignment.Center
                    ) {
                        Icon(
                            Icons.Default.Edit,
                            contentDescription = "Edit Stack",
                            modifier = Modifier.size(14.dp),
                            tint = if (editMode) onAccent else MaterialTheme.colorScheme.onSurface
                        )
                    }

                    Box(
                        modifier = Modifier
                            .size(24.dp)
                            .clip(CircleShape)
                            .clickable { onDropSlot(0) },
                        contentAlignment = Alignment.Center
                    ) {
                        Icon(
                            Icons.Default.DeleteOutline,
                            contentDescription = "Drop ToS",
                            modifier = Modifier.size(15.dp),
                            tint = MaterialTheme.colorScheme.onSurface
                        )
                    }
                }

                Box(
                    modifier = Modifier
                        .size(24.dp)
                        .clip(CircleShape)
                        .clickable(onClick = onOpenHistory),
                    contentAlignment = Alignment.Center
                ) {
                    Icon(
                        Icons.Default.History,
                        contentDescription = "REPL History",
                        modifier = Modifier.size(15.dp),
                        tint = MaterialTheme.colorScheme.onSurface
                    )
                }
            }
        }

        if (isEmpty) {
            return
        }

        if (editMode) {
            Text(
                text = if (movingIdx == null) {
                    "Edit mode: tap an item to move, then tap a gap to reorder, a container to 📮, or 🗑️"
                } else {
                    "Moving #${movingIdx + 1}: tap a gap to insert, a container to 📮 put${if (canSendToWeave) ", ↑ Send" else ""}, or 🗑️"
                },
                style = MaterialTheme.typography.labelSmall,
                color = accent,
                modifier = Modifier.padding(horizontal = 10.dp, vertical = 2.dp)
            )
        }

        val pillBounds = remember { mutableStateMapOf<Int, Rect>() }
        var dragSourceIdx by remember { mutableStateOf<Int?>(null) }
        var hoveredTargetIdx by remember { mutableStateOf<Int?>(null) }

        Row(
            modifier = Modifier
                .fillMaxWidth()
                .horizontalScroll(rememberScrollState())
                .padding(horizontal = 10.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically
        ) {
            if (editMode) {
                    GapTargetSlot(
                        active = movingIdx != null && movingIdx != 0,
                        accent = accent,
                        onClick = {
                            movingIdx?.let { src ->
                                onReorderStack(src, 0)
                                onMovingIdxChange(null)
                            }
                        }
                    )
                }

                pills.forEachIndexed { idx, pill ->
                    val isSelected = highlightSelection && idx == selectedSlot
                    val isMovingThis = movingIdx == idx
                    val isErrorPill = pill.typeName.equals("error", ignoreCase = true)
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
                                when {
                                    movingIdx == null -> onMovingIdxChange(idx)
                                    movingIdx == idx -> onMovingIdxChange(null)
                                    pill.isContainer -> {
                                        onPutIntoContainer(movingIdx, idx)
                                        onMovingIdxChange(null)
                                    }
                                    else -> onMovingIdxChange(idx)
                                }
                            } else {
                                onSelectSlot(idx)
                            }
                        },
                        shape = RoundedCornerShape(12.dp),
                        color = when {
                            isMovingThis || isDragHoveredTarget -> accent.copy(alpha = 0.18f)
                            isErrorPill -> MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.32f)
                            else -> MaterialTheme.colorScheme.surface
                        },
                        border = BorderStroke(
                            width = if (isSelected || canAcceptPut || isMovingThis || isErrorPill) 2.dp else 1.dp,
                            color = when {
                                isErrorPill -> MaterialTheme.colorScheme.error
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
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(5.dp)
                        ) {
                            if (isWorkspace) {
                                Text(
                                    text = "#$idx",
                                    style = MaterialTheme.typography.labelSmall,
                                    fontFamily = FontFamily.Monospace,
                                    color = if (isSelected) accent else MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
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
                                    modifier = Modifier.width(width = if (isWorkspace) 104.dp else 110.dp)
                                )
                            }
                            if (isErrorPill) {
                                Box(
                                    modifier = Modifier
                                        .size(20.dp)
                                        .clip(CircleShape)
                                        .clickable { onDropSlot(idx) },
                                    contentAlignment = Alignment.Center
                                ) {
                                    Icon(
                                        Icons.Default.Close,
                                        contentDescription = "Dismiss error item",
                                        tint = MaterialTheme.colorScheme.error,
                                        modifier = Modifier.size(14.dp)
                                    )
                                }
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
                                    onMovingIdxChange(null)
                                }
                            }
                        )
                    } else {
                        Spacer(modifier = Modifier.width(6.dp))
                    }
                }

                if (editMode && movingIdx != null) {
                    val srcPill = pills.getOrNull(movingIdx)
                    if (canSendToWeave && srcPill?.canSendToWeave == true) {
                        Surface(
                            onClick = {
                                onSendSlotToWeave(movingIdx)
                                onMovingIdxChange(null)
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
                            onDropSlot(movingIdx)
                            onMovingIdxChange(null)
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
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun PersonalWorkspaceBody(
    modifier: Modifier = Modifier,
    pills: List<StackPill>,
    selectedSlot: Int,
    inspectedTree: UiTree?,
    suggestedWords: List<SuggestedWord>,
    wordModules: List<WordModuleCount>,
    draftProjectedTypes: List<String>,
    completions: List<WordCompletion>,
    composerText: String,
    composerCursor: Int,
    isRecording: Boolean = false,
    recordingElapsedMs: Long = 0L,
    recordingBars: List<Int> = emptyList(),
    draggingPill: StackPill? = null,
    dragRootOffset: Offset? = null,
    dockTopRootY: Float = Float.MAX_VALUE,
    uiCallbacks: UiRenderCallbacks,
    onDockTopYChanged: (Float) -> Unit,
    onPillDragUpdate: (StackPill?, Offset?) -> Unit,
    onPillDropAtRoot: (Int, Offset) -> Unit,
    onSelectSlot: (Int) -> Unit,
    onDropSlot: (Int) -> Unit,
    onReorderStack: (Int, Int) -> Unit,
    onPutIntoContainer: (Int, Int) -> Unit,
    onOpenHistory: () -> Unit,
    onOpenHelp: () -> Unit,
    onRunWord: (String) -> Unit,
    onComposerStateChange: (String, Int) -> Unit,
    onSubmitInput: () -> Unit,
    onStartVoiceRecording: () -> Unit = {},
    onStopVoiceRecording: () -> Unit = {},
    onCancelVoiceRecording: () -> Unit = {},
    onOpenDocComposer: () -> Unit = {},
    onPickImage: () -> Unit = {},
    onAttachFile: () -> Unit = {},
    onShareLocation: () -> Unit = {}
) {
    val accent = MaterialTheme.colorScheme.primary
    val onAccent = MaterialTheme.colorScheme.onPrimary

    var editMode by remember { mutableStateOf(false) }
    var movingIdx by remember(pills.size, editMode) { mutableStateOf<Int?>(null) }
    LaunchedEffect(pills.isEmpty()) {
        if (pills.isEmpty()) {
            editMode = false
            movingIdx = null
        }
    }

    var textFieldValue by remember {
        mutableStateOf(
            TextFieldValue(
                text = composerText,
                selection = TextRange(composerCursor.coerceIn(0, composerText.length))
            )
        )
    }
    LaunchedEffect(composerText, composerCursor) {
        if (textFieldValue.text != composerText) {
            textFieldValue = TextFieldValue(
                text = composerText,
                selection = TextRange(composerCursor.coerceIn(0, composerText.length))
            )
        }
    }

    val updateDraft: (TextFieldValue) -> Unit = { next ->
        textFieldValue = next
        onComposerStateChange(next.text, next.selection.end.coerceIn(0, next.text.length))
    }

    val selectedPill = pills.getOrNull(selectedSlot)
    val hoveringContainerDrop = draggingPill != null &&
        dragRootOffset != null &&
        dragRootOffset.y < dockTopRootY &&
        draggingPill.index.toInt() != selectedSlot &&
        selectedPill?.isContainer == true

    Column(
        modifier = modifier
            .fillMaxSize()
            .background(MaterialTheme.colorScheme.background)
    ) {
        // 1. Full-height Object Browser (flexes naturally when soft keyboard opens/closes)
        Box(
            modifier = Modifier
                .weight(1f)
                .fillMaxWidth()
                .then(
                    if (hoveringContainerDrop) {
                        Modifier.border(
                            width = 2.5.dp,
                            color = accent,
                            shape = RoundedCornerShape(10.dp)
                        )
                    } else {
                        Modifier
                    }
                )
        ) {
            if (pills.isNotEmpty()) {
                Column(modifier = Modifier.fillMaxSize()) {
                    // Slim Object Browser Header
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.28f))
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        val slotLabel = when (selectedSlot) {
                            0 -> "ToS #0"
                            1 -> "NoS #1"
                            else -> "#$selectedSlot"
                        }
                        SelectionContainer(modifier = Modifier.weight(1f)) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Text(
                                    text = slotLabel,
                                    style = MaterialTheme.typography.labelMedium,
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.Bold,
                                    color = accent
                                )
                                if (selectedPill != null) {
                                    if (isEmptyListPill(selectedPill)) {
                                        Text(text = "🔳", style = MaterialTheme.typography.labelLarge)
                                    } else {
                                        DisableSelection {
                                            TypeIconBadge(typeName = selectedPill.typeName, hue = selectedPill.typeHue)
                                        }
                                    }
                                    Text(
                                        text = "${selectedPill.typeName} · ${selectedPill.summary}",
                                        style = MaterialTheme.typography.labelMedium,
                                        fontFamily = FontFamily.Monospace,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                }
                            }
                        }

                        if (pills.size >= 2) {
                            DockMiniChip(
                                label = "🔀 #0/#1",
                                active = false,
                                onClick = { onReorderStack(1, 0) }
                            )
                        }
                        IconButton(
                            onClick = { onDropSlot(selectedSlot) },
                            modifier = Modifier.size(28.dp)
                        ) {
                            Icon(
                                Icons.Default.DeleteOutline,
                                contentDescription = "Drop Inspected Slot",
                                modifier = Modifier.size(16.dp)
                            )
                        }
                    }

                    HorizontalDivider()

                    key(selectedSlot) {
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
            } else {
                // Clean, compact empty-stack canvas
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .verticalScroll(rememberScrollState())
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                    verticalArrangement = Arrangement.spacedBy(12.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "Object Browser · Stack is empty",
                            style = MaterialTheme.typography.labelLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        DockMiniChip(
                            label = "REPL Help (?)",
                            active = false,
                            onClick = onOpenHelp
                        )
                    }

                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = "Quick queries",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            val quickQueries = listOf(
                                "schemas" to "schemas graph-query",
                                "photos" to "photos trusted graph-query",
                                "contacts" to "contacts trusted graph-query",
                                "identity" to "identity graph-query",
                                "peers" to "peers",
                                "node" to "node"
                            )
                            quickQueries.forEach { (label, expr) ->
                                OutlinedButton(
                                    onClick = { onRunWord(expr) },
                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp),
                                    modifier = Modifier.height(32.dp)
                                ) {
                                    Text(
                                        text = label,
                                        fontFamily = FontFamily.Monospace,
                                        style = MaterialTheme.typography.labelMedium
                                    )
                                }
                            }
                        }
                    }

                    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        Text(
                            text = "Create or attach onto Stack",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            DockMiniChip(label = "📝 New Doc", active = false, onClick = onOpenDocComposer)
                            DockMiniChip(
                                label = if (isRecording) "⏹ Stop Voice" else "🎙️ Voice Note",
                                active = isRecording,
                                onClick = if (isRecording) onStopVoiceRecording else onStartVoiceRecording
                            )
                            DockMiniChip(label = "🖼️ Image", active = false, onClick = onPickImage)
                            DockMiniChip(label = "📎 File", active = false, onClick = onAttachFile)
                            DockMiniChip(label = "📍 Location", active = false, onClick = onShareLocation)
                        }
                    }
                }
            }

            if (hoveringContainerDrop) {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    color = MaterialTheme.colorScheme.primaryContainer,
                    contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                    shadowElevation = 4.dp,
                    modifier = Modifier
                        .align(Alignment.BottomCenter)
                        .padding(12.dp)
                ) {
                    Text(
                        text = "Release to 📮 put ${stackPillDisplaySummary(draggingPill)} into #$selectedSlot (${stackPillDisplaySummary(selectedPill)})",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)
                    )
                }
            }
        }

        // 2. Stack Strip + Word Suggest + Full-Width REPL Input Composer
        Surface(
            tonalElevation = 2.dp,
            shadowElevation = 6.dp,
            color = MaterialTheme.colorScheme.surface,
            modifier = Modifier
                .fillMaxWidth()
                .onGloballyPositioned { coords ->
                    onDockTopYChanged(coords.positionInRoot().y)
                }
        ) {
            Column(modifier = Modifier.fillMaxWidth()) {
                HorizontalDivider()

                Box(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f))
                ) {
                    StackStripSection(
                        pills = pills,
                        selectedSlot = selectedSlot,
                        highlightSelection = true,
                        showExpandToggle = false,
                        expanded = true,
                        canSendToWeave = false,
                        isWorkspace = true,
                        isRecording = isRecording,
                        editMode = editMode,
                        movingIdx = movingIdx,
                        onToggleEditMode = {
                            editMode = !editMode
                            movingIdx = null
                        },
                        onMovingIdxChange = { movingIdx = it },
                        onToggleExpand = {},
                        onSelectSlot = onSelectSlot,
                        onDropSlot = onDropSlot,
                        onReorderStack = onReorderStack,
                        onPutIntoContainer = onPutIntoContainer,
                        onSendSlotToWeave = {},
                        onPillDragUpdate = onPillDragUpdate,
                        onPillDropAtRoot = onPillDropAtRoot,
                        onOpenHistory = onOpenHistory,
                        onStartVoiceRecording = onStartVoiceRecording,
                        onStopVoiceRecording = onStopVoiceRecording,
                        onOpenDocComposer = onOpenDocComposer,
                        onPickImage = onPickImage,
                        onAttachFile = onAttachFile,
                        onShareLocation = onShareLocation
                    )
                }

                if (isRecording) {
                    HorizontalDivider()
                    Box(modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)) {
                        RecordingBanner(
                            elapsedMs = recordingElapsedMs,
                            liveBars = recordingBars,
                            onCancel = onCancelVoiceRecording,
                            onStopToStack = onStopVoiceRecording
                        )
                    }
                }

                HorizontalDivider()

                // 3. Upgraded Word Suggest, Completions & Word Inspector
                KcatsWordPalette(
                    suggestedWords = suggestedWords,
                    wordModules = wordModules,
                    draftProjectedTypes = draftProjectedTypes,
                    completions = completions,
                    textFieldValue = textFieldValue,
                    onUpdateTextFieldValue = updateDraft,
                    onRunWord = onRunWord
                )

                HorizontalDivider()

                // 4. Full-Width REPL Input Composer Row
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 8.dp, vertical = 4.dp),
                    verticalAlignment = Alignment.Bottom,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    CompactKcatsTextField(
                        value = textFieldValue,
                        onValueChange = updateDraft,
                        placeholder = ">_ Evaluate kcats…",
                        isKcatsMode = true,
                        maxLines = 4,
                        onSubmitInput = onSubmitInput,
                        modifier = Modifier.weight(1f)
                    )

                    Button(
                        onClick = onSubmitInput,
                        shape = RoundedCornerShape(10.dp),
                        colors = ButtonDefaults.buttonColors(
                            containerColor = accent,
                            contentColor = onAccent
                        ),
                        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 0.dp),
                        modifier = Modifier.height(38.dp)
                    ) {
                        Text(
                            text = "▶ Run",
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun StackWorkbenchDock(
    pills: List<StackPill>,
    selectedSlot: Int,
    expanded: Boolean,
    inspectedTree: UiTree?,
    suggestedWords: List<SuggestedWord>,
    completions: List<WordCompletion> = emptyList(),
    isWorkspace: Boolean,
    hasLocalInput: Boolean = true,
    isKcatsMode: Boolean,
    composerText: String,
    composerCursor: Int = composerText.length,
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
    onComposerStateChange: (String, Int) -> Unit = { text, _ -> onComposerChange(text) },
    onSubmitInput: () -> Unit,
    onStartVoiceRecording: () -> Unit = {},
    onStopVoiceRecording: () -> Unit = {},
    onCancelVoiceRecording: () -> Unit = {},
    onOpenDocComposer: () -> Unit = {},
    onPickImage: () -> Unit = {},
    onAttachFile: () -> Unit = {},
    onShareLocation: () -> Unit = {}
) {
    val dark = isSystemInDarkTheme()
    val accent = MaterialTheme.colorScheme.primary
    val onAccent = MaterialTheme.colorScheme.onPrimary
    val peerAccent = if (dark) Color(0xFFF59E0B) else Color(0xFFB45309)
    val onPeerAccent = if (dark) Color(0xFF1C1305) else Color.White
    val canUseInputDock = !isWorkspace && hasLocalInput
    val effectiveKcats = shouldShowKcatsWordHints(
        isWorkspace = isWorkspace,
        hasLocalInput = hasLocalInput,
        isKcatsMode = isKcatsMode
    )

    var editMode by remember { mutableStateOf(false) }
    var movingIdx by remember(pills.size, editMode) { mutableStateOf<Int?>(null) }
    LaunchedEffect(pills.isEmpty()) {
        if (pills.isEmpty()) {
            editMode = false
            movingIdx = null
        }
    }

    var textFieldValue by remember {
        mutableStateOf(
            TextFieldValue(
                text = composerText,
                selection = TextRange(composerCursor.coerceIn(0, composerText.length))
            )
        )
    }
    LaunchedEffect(composerText, composerCursor) {
        if (textFieldValue.text != composerText) {
            textFieldValue = TextFieldValue(
                text = composerText,
                selection = TextRange(composerCursor.coerceIn(0, composerText.length))
            )
        }
    }

    val updateDraft: (TextFieldValue) -> Unit = { next ->
        textFieldValue = next
        onComposerStateChange(next.text, next.selection.end.coerceIn(0, next.text.length))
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
                    StackStripSection(
                        pills = pills,
                        selectedSlot = selectedSlot,
                        highlightSelection = expanded,
                        showExpandToggle = true,
                        expanded = expanded,
                        canSendToWeave = canUseInputDock,
                        isWorkspace = isWorkspace,
                        isRecording = isRecording,
                        editMode = editMode,
                        movingIdx = movingIdx,
                        onToggleEditMode = {
                            editMode = !editMode
                            movingIdx = null
                        },
                        onMovingIdxChange = { movingIdx = it },
                        onToggleExpand = onToggleExpand,
                        onSelectSlot = onSelectSlot,
                        onDropSlot = onDropSlot,
                        onReorderStack = onReorderStack,
                        onPutIntoContainer = onPutIntoContainer,
                        onSendSlotToWeave = onSendSlotToWeave,
                        onPillDragUpdate = onPillDragUpdate,
                        onPillDropAtRoot = onPillDropAtRoot,
                        onOpenHistory = onOpenHistory,
                        onStartVoiceRecording = onStartVoiceRecording,
                        onStopVoiceRecording = onStopVoiceRecording,
                        onOpenDocComposer = onOpenDocComposer,
                        onPickImage = onPickImage,
                        onAttachFile = onAttachFile,
                        onShareLocation = onShareLocation
                    )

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

            if (effectiveKcats && completions.isNotEmpty()) {
                KcatsCompletionsStrip(
                    completions = completions,
                    inspectedWordName = null,
                    onApplyCompletion = { comp ->
                        updateDraft(applyTokenCompletion(textFieldValue, comp.word))
                    },
                    onInspectWord = { word ->
                        updateDraft(applyTokenCompletion(textFieldValue, word))
                    }
                )
            } else if (effectiveKcats && suggestedWords.isNotEmpty()) {
                // [spec]-Matched Suggested Words Row (hidden while active token completions are showing)
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 3.dp),
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    suggestedWords.forEach { w ->
                        val onTapWord = {
                            if (effectiveKcats && textFieldValue.text.isNotBlank()) {
                                updateDraft(insertWordAtCursor(textFieldValue, w.word))
                            } else {
                                onRunWord(w.word)
                            }
                        }
                        SuggestedWordChip(
                            word = w,
                            isInspected = false,
                            accent = accent,
                            onAccent = onAccent,
                            peerAccent = peerAccent,
                            onPeerAccent = onPeerAccent,
                            onClick = onTapWord,
                            onLongClick = onTapWord
                        )
                    }
                }
            }

            if (isRecording) {
                Box(modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)) {
                    RecordingBanner(
                        elapsedMs = recordingElapsedMs,
                        liveBars = recordingBars,
                        onCancel = onCancelVoiceRecording,
                        onStopToStack = onStopVoiceRecording
                    )
                }
            } else if (!showStackPanel && canUseInputDock) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(horizontal = 8.dp, vertical = 3.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    DockMiniChip(label = "📝 New Doc", active = false, onClick = onOpenDocComposer)
                    DockMiniChip(label = "🎙️ Voice Note", active = false, onClick = onStartVoiceRecording)
                    DockMiniChip(label = "🖼️ Image", active = false, onClick = onPickImage)
                    DockMiniChip(label = "📎 File", active = false, onClick = onAttachFile)
                    DockMiniChip(label = "📍 Location", active = false, onClick = onShareLocation)
                }
            }

            // Input Composer (Input / kcats toggle when local-input is active; kcats-only on read-only weaves)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 8.dp, vertical = 4.dp),
                verticalAlignment = Alignment.Bottom,
                horizontalArrangement = Arrangement.spacedBy(6.dp)
            ) {
                if (canUseInputDock) {
                    Surface(
                        onClick = onToggleInputMode,
                        shape = RoundedCornerShape(10.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier.height(38.dp)
                    ) {
                        Box(
                            contentAlignment = Alignment.Center,
                            modifier = Modifier.padding(horizontal = 9.dp)
                        ) {
                            Text(
                                text = if (effectiveKcats) ">_" else "💬",
                                style = MaterialTheme.typography.labelMedium,
                                fontFamily = if (effectiveKcats) FontFamily.Monospace else FontFamily.Default,
                                fontWeight = FontWeight.SemiBold
                            )
                        }
                    }
                }

                CompactKcatsTextField(
                    value = textFieldValue,
                    onValueChange = updateDraft,
                    placeholder = if (effectiveKcats) ">_ Evaluate kcats…" else "Send to $weaveTitle…",
                    isKcatsMode = effectiveKcats,
                    maxLines = 4,
                    onSubmitInput = onSubmitInput,
                    modifier = Modifier.weight(1f)
                )

                Button(
                    onClick = onSubmitInput,
                    shape = RoundedCornerShape(10.dp),
                    colors = ButtonDefaults.buttonColors(
                        containerColor = accent,
                        contentColor = onAccent
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 0.dp),
                    modifier = Modifier.height(38.dp)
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
