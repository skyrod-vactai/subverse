package org.skyrod.subverse.ui

import android.graphics.BitmapFactory
import android.util.LruCache
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.Lock
import androidx.compose.material.icons.filled.Place
import androidx.compose.material.icons.filled.PlayArrow
import androidx.compose.material.icons.filled.TableChart
import androidx.compose.material.icons.filled.ViewList
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.skyrod.subverse.audio.ActiveAudioPlayback
import org.skyrod.subverse.ffi.CollectionMode
import org.skyrod.subverse.ffi.ResponseTargetOption
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiNode
import org.skyrod.subverse.ffi.UiTree

data class InlineRespondState(
    val targetHandle: String,
    val targetSummary: String,
    val targets: List<ResponseTargetOption>,
    val hasStackTos: Boolean,
    val stackTosSummary: String?,
    val errorMessage: String? = null
)

data class UiRenderCallbacks(
    val onTapHandle: (String) -> Unit,
    val onPayInvoice: (String) -> Unit,
    val onAcceptIntro: ((UiKind.IntroInvite) -> Unit)? = null,
    val onIgnoreIntro: ((String) -> Unit)? = null,
    val onOpenWeave: ((String) -> Unit)? = null,
    val activeAudio: ActiveAudioPlayback? = null,
    val audioSpeed: Float = 1.0f,
    val onToggleAudioPlay: ((audioId: String, itemHandle: String?, durationMs: Long) -> Unit)? = null,
    val onSeekAudio: ((audioId: String, itemHandle: String?, durationMs: Long, fraction: Float) -> Unit)? = null,
    val onCycleAudioSpeed: (() -> Unit)? = null,
    val onOpenDocReader: ((itemHandle: String?, docId: String) -> Unit)? = null,
    val onOpenCitation: ((targetId: String, itemHandle: String?) -> Unit)? = null,
    val onStartRespond: ((itemHandle: String, summary: String) -> Unit)? = null,
    val inlineRespond: InlineRespondState? = null,
    val onCancelRespond: (() -> Unit)? = null,
    val onSubmitRespondText: ((option: ResponseTargetOption, text: String) -> Unit)? = null,
    val onSubmitRespondStackTos: ((option: ResponseTargetOption) -> Unit)? = null,
    val onOpenRelations: ((targetId: String, title: String) -> Unit)? = null,
    val onCopyText: ((label: String, text: String) -> Unit)? = null,
    val onOpenImageLightbox: ((title: String, bytes: ByteArray) -> Unit)? = null,
    val onOpenFileFromStack: ((itemHandle: String, filename: String, mimeType: String) -> Unit)? = null,
    val onSaveFileFromStack: ((itemHandle: String, filename: String, mimeType: String) -> Unit)? = null,
    val inStackInspector: Boolean = false,
    val onFocusScope: ((targetId: String) -> Unit)? = null,
    val hideRootCollectionBar: Boolean = false,
    val onPresentNativePim: ((itemHandle: String) -> Unit)? = null,
    val onInspectIdentity: ((signerId: String) -> Unit)? = null,
    val onOpenIdentityProfile: ((address: String) -> Unit)? = null
)

@Composable
fun UiTreeView(
    tree: UiTree,
    callbacks: UiRenderCallbacks,
    modifier: Modifier = Modifier
) {
    val rootIdx = tree.root.toInt()
    if (rootIdx in tree.nodes.indices) {
        SelectionContainer(modifier = modifier) {
            UiNodeView(
                tree = tree,
                node = tree.nodes[rootIdx],
                callbacks = callbacks,
                showActions = true,
                modifier = Modifier
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun UiNodeView(
    tree: UiTree,
    node: UiNode,
    callbacks: UiRenderCallbacks,
    showActions: Boolean = true,
    modifier: Modifier = Modifier
) {
    val accentColor = MaterialTheme.colorScheme.primary
    val onTapHandle = callbacks.onTapHandle
    val onPayInvoice = callbacks.onPayInvoice
    val onAcceptIntro = callbacks.onAcceptIntro
    val onIgnoreIntro = callbacks.onIgnoreIntro
    val onOpenWeave = callbacks.onOpenWeave
    when (val k = node.kind) {
        is UiKind.Text -> {
            Text(
                text = k.value,
                style = MaterialTheme.typography.bodyMedium,
                fontFamily = if (k.monospace) FontFamily.Monospace else FontFamily.Default,
                modifier = modifier
            )
        }

        is UiKind.Markdown -> {
            if (k.blocks.isEmpty()) {
                Text(
                    text = k.rawMarkdown,
                    style = MaterialTheme.typography.bodyMedium,
                    modifier = modifier
                )
            } else {
                Column(
                    modifier = modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    k.blocks.forEach { block ->
                        MarkdownBlockView(
                            tree = tree,
                            block = block,
                            anchors = emptyList(),
                            callbacks = callbacks,
                            onScrollToBlock = {},
                            onAnchorNotFound = {},
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                }
            }
        }

        is UiKind.Number -> {
            Text(
                text = k.value,
                style = MaterialTheme.typography.bodyMedium,
                fontFamily = FontFamily.Monospace,
                fontWeight = FontWeight.SemiBold,
                modifier = modifier
            )
        }

        is UiKind.Bool -> {
            Text(
                text = if (k.value) "true" else "false",
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
                modifier = modifier
            )
        }

        is UiKind.Money -> {
            Text(
                text = k.amountDisplay,
                style = MaterialTheme.typography.titleSmall,
                fontWeight = FontWeight.Bold,
                color = MaterialTheme.colorScheme.onSurface,
                modifier = modifier
            )
        }

        is UiKind.Timestamp -> {
            Text(
                text = k.display,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = modifier
            )
        }

        is UiKind.ProgressBar -> {
            val frac = k.value.toFloat().coerceIn(0f, 1f)
            val barColor = when (k.tone) {
                "ok" -> MaterialTheme.colorScheme.primary
                "warn" -> MaterialTheme.colorScheme.tertiary
                "error" -> MaterialTheme.colorScheme.error
                else -> MaterialTheme.colorScheme.secondary
            }
            Column(
                modifier = modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(5.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = k.label,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f)
                    )
                    Text(
                        text = k.detail,
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
                Surface(
                    shape = RoundedCornerShape(6.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier
                        .fillMaxWidth()
                        .height(10.dp)
                ) {
                    Box(modifier = Modifier.fillMaxSize()) {
                        if (frac > 0f) {
                            Box(
                                modifier = Modifier
                                    .fillMaxHeight()
                                    .fillMaxWidth(frac)
                                    .clip(RoundedCornerShape(5.dp))
                                    .background(barColor)
                            )
                        }
                    }
                }
            }
        }

        is UiKind.Image -> {
            val bmp = rememberDecodedBitmap(k.previewBytes)
            Surface(
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(
                    1.dp,
                    if (node.onStack || node.sealedInTosStream) accentColor else MaterialTheme.colorScheme.outlineVariant
                ),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                modifier = modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (showActions && node.respondsTo != null) {
                        RespondsToChip(
                            parent = node.respondsTo!!,
                            onOpenCitation = callbacks.onOpenCitation
                        )
                    }
                    if (bmp != null) {
                        Image(
                            bitmap = bmp,
                            contentDescription = k.alt,
                            contentScale = ContentScale.Crop,
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(140.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .clickable(enabled = callbacks.onOpenImageLightbox != null) {
                                    k.previewBytes?.let { bytes ->
                                        callbacks.onOpenImageLightbox?.invoke(k.alt, bytes)
                                    }
                                }
                        )
                    } else if (k.previewBytes != null && k.previewBytes.isNotEmpty()) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(140.dp)
                                .clip(RoundedCornerShape(10.dp))
                                .background(MaterialTheme.colorScheme.surface.copy(alpha = 0.55f))
                        )
                    } else {
                        Surface(
                            shape = RoundedCornerShape(8.dp),
                            color = MaterialTheme.colorScheme.surface.copy(alpha = 0.65f),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                Text(
                                    text = if (!k.reshareAllowed) "🔒" else "⏳",
                                    style = MaterialTheme.typography.bodyMedium
                                )
                                Text(
                                    text = if (!k.reshareAllowed) {
                                        "Encrypted image (key withheld)"
                                    } else {
                                        "Syncing image stream…"
                                    },
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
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
                            if (bmp == null) {
                                Box(
                                    modifier = Modifier
                                        .size(40.dp)
                                        .clip(RoundedCornerShape(10.dp))
                                        .background(accentColor.copy(alpha = 0.16f)),
                                    contentAlignment = Alignment.Center
                                ) {
                                    Icon(
                                        Icons.Default.Image,
                                        contentDescription = k.alt,
                                        tint = accentColor,
                                        modifier = Modifier.size(20.dp)
                                    )
                                }
                            }
                            Column(modifier = Modifier.weight(1f)) {
                                Text(
                                    text = k.alt,
                                    style = MaterialTheme.typography.bodyMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                val parts = mutableListOf<String>()
                                if (!k.author.isNullOrBlank()) parts.add(k.author)
                                k.sizeBytes?.let { parts.add(formatBytes(it.toLong())) }
                                if (!k.reshareAllowed) parts.add("Eyes-only")
                                if (parts.isNotEmpty()) {
                                    Text(
                                        text = parts.joinToString(" · "),
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                            }
                        }
                        node.itemHandle?.let { handle ->
                            PlusStackButton(
                                onStack = node.onStack,
                                sealedInStream = node.sealedInTosStream,
                                onClick = { onTapHandle(handle) }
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
                            summaryHint = k.alt,
                            callbacks = callbacks,
                            allowBranch = !callbacks.inStackInspector && node.scopeRollup == null
                        )
                    }
                }
            }
        }

        is UiKind.Audio -> {
            VoiceNoteCard(
                node = node,
                audio = k,
                callbacks = callbacks,
                showActions = showActions,
                modifier = modifier
            )
        }

        is UiKind.Video -> {
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.surfaceVariant,
                modifier = modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier.padding(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(Icons.Default.PlayArrow, contentDescription = null, tint = accentColor)
                    Text(text = k.title, style = MaterialTheme.typography.bodyMedium)
                }
            }
        }

        is UiKind.FileAttachment -> {
            FileAttachmentCard(
                file = k,
                node = node,
                callbacks = callbacks,
                showActions = showActions,
                modifier = modifier
            )
        }

        is UiKind.Location -> {
            Surface(
                shape = RoundedCornerShape(12.dp),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f),
                modifier = modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier.padding(10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Icon(
                        Icons.Default.Place,
                        contentDescription = "Location",
                        tint = accentColor,
                        modifier = Modifier.size(18.dp)
                    )
                    Text(
                        text = k.address,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier.weight(1f)
                    )
                    node.itemHandle?.let { handle ->
                        PlusStackButton(
                            onStack = node.onStack,
                            sealedInStream = node.sealedInTosStream,
                            onClick = { onTapHandle(handle) }
                        )
                    }
                }
            }
        }

        is UiKind.Map -> {
            MapCardView(
                tree = tree,
                node = node,
                map = k,
                callbacks = callbacks,
                showActions = showActions,
                modifier = modifier
            )
        }

        is UiKind.Program -> {
            Surface(
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                modifier = modifier.fillMaxWidth()
            ) {
                Row(
                    modifier = Modifier.padding(12.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.SpaceBetween
                ) {
                    Text(
                        text = k.code,
                        fontFamily = FontFamily.Monospace,
                        style = MaterialTheme.typography.bodySmall,
                        modifier = Modifier
                            .weight(1f)
                            .padding(end = 8.dp)
                    )
                    node.itemHandle?.let { handle ->
                        PlusStackButton(
                            onStack = node.onStack,
                            sealedInStream = false,
                            onClick = { onTapHandle(handle) }
                        )
                    }
                }
            }
        }

        is UiKind.Message -> {
            val contentIdx = k.contentNode.toInt()
            val innerNode = tree.nodes.getOrNull(contentIdx)
            val parentRef = node.respondsTo ?: innerNode?.respondsTo
            val respCnt = maxOf(node.responseCount, innerNode?.responseCount ?: 0u)
            val citeCnt = maxOf(node.citedByCount, innerNode?.citedByCount ?: 0u)
            val effHandle = node.itemHandle ?: innerNode?.itemHandle
            val effId = node.itemId ?: innerNode?.itemId
            val summaryHint = innerNode?.let { nodeSummaryHint(tree, it) } ?: "Message"

            Row(
                modifier = modifier
                    .fillMaxWidth()
                    .padding(
                        start = if (k.isOwn) 16.dp else 0.dp,
                        end = if (k.isOwn) 0.dp else 16.dp
                    ),
                horizontalArrangement = if (k.isOwn) Arrangement.End else Arrangement.Start
            ) {
                Surface(
                    shape = if (k.isOwn) {
                        RoundedCornerShape(
                            topStart = 14.dp,
                            topEnd = 4.dp,
                            bottomEnd = 14.dp,
                            bottomStart = 14.dp
                        )
                    } else {
                        RoundedCornerShape(
                            topStart = 4.dp,
                            topEnd = 14.dp,
                            bottomEnd = 14.dp,
                            bottomStart = 14.dp
                        )
                    },
                    color = if (k.isOwn) {
                        MaterialTheme.colorScheme.primaryContainer
                    } else {
                        MaterialTheme.colorScheme.surface
                    },
                    contentColor = if (k.isOwn) {
                        MaterialTheme.colorScheme.onPrimaryContainer
                    } else {
                        MaterialTheme.colorScheme.onSurface
                    },
                    tonalElevation = if (k.isOwn) 0.dp else 1.dp,
                    border = if (k.isOwn) {
                        BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.28f))
                    } else {
                        BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.55f))
                    },
                    modifier = Modifier.widthIn(max = 720.dp)
                ) {
                    Column(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalArrangement = Arrangement.spacedBy(5.dp)
                    ) {
                        if (showActions && parentRef != null) {
                            RespondsToChip(
                                parent = parentRef,
                                onOpenCitation = callbacks.onOpenCitation
                            )
                        }
                        val hasAuthorBadge = !k.isOwn && k.authorId.isNotBlank() && k.authorId != "anon"
                        val sigId = k.signerId?.takeIf { it.isNotBlank() }
                        val viaLabel = k.signerLabel?.takeIf { it.isNotBlank() } ?: if (sigId != null) "alias" else null
                        if (hasAuthorBadge || (!k.isOwn && (k.authorName.isNotBlank() || sigId != null))) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                if (hasAuthorBadge) {
                                    VisualHashBadge(
                                        rootId = k.authorId,
                                        label = "${k.authorName.ifBlank { "Author" }} Root ID",
                                        size = 18.dp
                                    )
                                }
                                if (hasAuthorBadge) {
                                    DisableSelection {
                                        Text(
                                            text = k.authorName.ifBlank { "No public name" },
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.primary,
                                            fontWeight = FontWeight.SemiBold,
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(4.dp))
                                                .clickable { callbacks.onOpenIdentityProfile?.invoke(k.authorId) }
                                                .padding(horizontal = 3.dp, vertical = 1.dp)
                                        )
                                    }
                                } else if (k.authorName.isNotBlank()) {
                                    Text(
                                        text = k.authorName,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.primary,
                                        fontWeight = FontWeight.SemiBold
                                    )
                                }
                                if (sigId != null && viaLabel != null) {
                                    DisableSelection {
                                        Surface(
                                            shape = RoundedCornerShape(6.dp),
                                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(6.dp))
                                                .clickable { callbacks.onInspectIdentity?.invoke(sigId) }
                                        ) {
                                            Text(
                                                text = "🔗 via $viaLabel",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                            )
                                        }
                                    }
                                }
                            }
                        }
                        if (innerNode != null) {
                            UiNodeView(
                                tree = tree,
                                node = innerNode,
                                callbacks = callbacks,
                                showActions = false
                            )
                        }
                        if (showActions && !callbacks.inStackInspector) {
                            node.scopeRollup?.let { ScopeRollupBanner(it, callbacks.onFocusScope) }
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            if (showActions) {
                                RelationsFooterRow(
                                    itemHandle = effHandle,
                                    itemId = effId,
                                    responseCount = respCnt,
                                    citedByCount = citeCnt,
                                    summaryHint = summaryHint,
                                    callbacks = callbacks,
                                    allowBranch = !callbacks.inStackInspector && node.scopeRollup == null,
                                    includeInlineRespond = false
                                )
                            } else {
                                Spacer(modifier = Modifier.width(1.dp))
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                if (k.isOwn && sigId != null && viaLabel != null) {
                                    DisableSelection {
                                        Surface(
                                            shape = RoundedCornerShape(6.dp),
                                            color = MaterialTheme.colorScheme.surface.copy(alpha = 0.55f),
                                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.primary.copy(alpha = 0.35f)),
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(6.dp))
                                                .clickable { callbacks.onInspectIdentity?.invoke(sigId) }
                                        ) {
                                            Text(
                                                text = "🔗 via $viaLabel",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                                modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                            )
                                        }
                                    }
                                }
                                if (k.sentAtDisplay.isNotBlank()) {
                                    Text(
                                        text = k.sentAtDisplay,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (k.isOwn) {
                                            MaterialTheme.colorScheme.onPrimaryContainer.copy(alpha = 0.7f)
                                        } else {
                                            MaterialTheme.colorScheme.onSurfaceVariant
                                        }
                                    )
                                }
                            }
                        }
                        if (showActions) {
                            InlineRespondSlot(
                                itemHandle = effHandle,
                                callbacks = callbacks,
                                modifier = Modifier.fillMaxWidth()
                            )
                        }
                    }
                }
            }
        }

        is UiKind.PipeView -> {
            val handle = node.itemHandle
            val cardModifier = if (handle != null) {
                modifier.fillMaxWidth().clickable { onTapHandle(handle) }
            } else {
                modifier.fillMaxWidth()
            }
            val pipeSurface: @Composable () -> Unit = {
                Surface(
                    shape = RoundedCornerShape(14.dp),
                    border = BorderStroke(1.dp, accentColor.copy(alpha = 0.5f)),
                    color = accentColor.copy(alpha = 0.08f),
                    modifier = cardModifier
                ) {
                    Column(
                        modifier = Modifier.padding(12.dp),
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Text(
                            text = if (handle != null) "⇄ Pipe (${k.direction}) · ${k.label} ↗" else "⇄ Pipe (${k.direction}) · ${k.label}",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.SemiBold
                        )
                        Text(
                            text = k.hint,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }
            if (handle != null) {
                DisableSelection { pipeSurface() }
            } else {
                pipeSurface()
            }
        }

        is UiKind.StreamView -> {
            Card(
                shape = RoundedCornerShape(16.dp),
                border = BorderStroke(1.5.dp, accentColor.copy(alpha = 0.7f)),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                modifier = modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(
                            modifier = Modifier.weight(1f),
                            verticalArrangement = Arrangement.spacedBy(2.dp)
                        ) {
                            Text(
                                text = k.title,
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.Bold,
                                maxLines = 2,
                                overflow = TextOverflow.Ellipsis
                            )
                            val mb = String.format("%.1f MB", k.totalBytes.toDouble() / 1_000_000.0)
                            val totalItems = k.substreams.size.toUInt() + k.truncatedCount
                            Text(
                                text = "Append-only · $totalItems items · $mb",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis
                            )
                        }
                        Spacer(modifier = Modifier.width(8.dp))
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            if (k.streamId.isNotBlank()) {
                                CopyIdChip(
                                    rawId = k.streamId,
                                    label = "Stream ID",
                                    chipText = "📋 ID"
                                )
                            }
                            node.itemHandle?.let { handle ->
                                PlusStackButton(
                                    onStack = node.onStack,
                                    sealedInStream = node.sealedInTosStream,
                                    onClick = { onTapHandle(handle) }
                                )
                            }
                        }
                    }

                    k.substreams.forEach { sub ->
                        val subBmp = rememberDecodedBitmap(sub.previewBytes)
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Row(
                                    modifier = Modifier.weight(1f),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                                ) {
                                    if (subBmp != null) {
                                        Image(
                                            bitmap = subBmp,
                                            contentDescription = sub.title,
                                            contentScale = ContentScale.Crop,
                                            modifier = Modifier
                                                .size(48.dp)
                                                .clip(RoundedCornerShape(8.dp))
                                        )
                                    }
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = sub.title,
                                            style = MaterialTheme.typography.bodySmall,
                                            fontWeight = FontWeight.Medium,
                                            maxLines = 1,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                        val meta = buildString {
                                            append("By ${sub.author}")
                                            if (sub.sizeBytes > 0uL) {
                                                append(" · ")
                                                append(formatBytes(sub.sizeBytes.toLong()))
                                            }
                                        }
                                        Text(
                                            text = meta,
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                }
                                if (!sub.includeKey) {
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        horizontalArrangement = Arrangement.spacedBy(4.dp)
                                    ) {
                                        Icon(
                                            Icons.Default.Lock,
                                            contentDescription = "Key withheld",
                                            modifier = Modifier.size(14.dp),
                                            tint = MaterialTheme.colorScheme.tertiary
                                        )
                                        Text(
                                            text = "Key withheld",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.tertiary
                                        )
                                    }
                                }
                            }
                        }
                    }
                    if (k.truncatedCount > 0u) {
                        Text(
                            text = "… +${k.truncatedCount} more items",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }
        }

        is UiKind.Invoice -> {
            Card(
                shape = RoundedCornerShape(16.dp),
                border = BorderStroke(
                    1.5.dp,
                    if (k.paid) MaterialTheme.colorScheme.outlineVariant else accentColor
                ),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                modifier = modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "Lightning Invoice",
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.Bold
                        )
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            Surface(
                                shape = CircleShape,
                                color = if (k.paid) MaterialTheme.colorScheme.surfaceVariant else accentColor.copy(alpha = 0.15f)
                            ) {
                                Text(
                                    text = if (k.paid) "Paid" else "Unpaid",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = if (k.paid) MaterialTheme.colorScheme.onSurfaceVariant else accentColor,
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp)
                                )
                            }
                            node.itemHandle?.let { handle ->
                                PlusStackButton(
                                    onStack = node.onStack,
                                    sealedInStream = node.sealedInTosStream,
                                    onClick = { onTapHandle(handle) }
                                )
                            }
                        }
                    }

                    if (k.memo.isNotBlank()) {
                        Text(
                            text = k.memo,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween
                    ) {
                        Text("Total", fontWeight = FontWeight.SemiBold)
                        Text(
                            text = "${k.fiatDisplay} (${k.sats} sats)",
                            fontWeight = FontWeight.Bold,
                            fontFamily = FontFamily.Monospace
                        )
                    }

                    k.shippingAddress?.let { addr ->
                        Text(
                            text = "Ship to: $addr",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }

                    if (!k.paid) {
                        SlideToPayTrack(
                            label = "Slide to pay ${k.fiatDisplay} →",
                            onConfirmed = { onPayInvoice(k.invoiceId) }
                        )
                    }
                }
            }
        }

        is UiKind.IntroInvite -> {
            val isPending = k.status == "pending" && !k.isOwn
            val headline = when {
                k.isOwn -> "🔗 You introduced this contact to ${k.subjectDisplayName}"
                k.status == "auto_accepted" -> "⚡ ${k.introducerName} introduced you to ${k.subjectDisplayName}"
                k.status == "already_contact" -> "🔗 ${k.introducerName} introduced you to ${k.subjectDisplayName}"
                else -> "🔗 ${k.introducerName} wants to introduce you to ${k.subjectDisplayName}"
            }
            val badgeText = when (k.status) {
                "sent" -> "Sent"
                "accepted" -> "✓ Accepted"
                "auto_accepted" -> "⚡ Auto-added"
                "already_contact" -> "Already a Contact"
                "ignored" -> "Ignored"
                else -> "Pending"
            }
            val positiveStatus = k.status == "accepted" || k.status == "auto_accepted"
            Card(
                shape = RoundedCornerShape(16.dp),
                border = BorderStroke(
                    1.5.dp,
                    if (isPending) accentColor else MaterialTheme.colorScheme.outlineVariant
                ),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                modifier = modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(14.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        VisualHashBadge(
                            rootId = k.subjectAddress,
                            label = "Subject Root ID",
                            size = 36.dp
                        )
                        Text(
                            text = headline,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = FontWeight.Bold,
                            modifier = Modifier.weight(1f)
                        )
                        Surface(
                            shape = CircleShape,
                            color = when {
                                isPending -> accentColor.copy(alpha = 0.15f)
                                positiveStatus -> MaterialTheme.colorScheme.primaryContainer
                                else -> MaterialTheme.colorScheme.surfaceVariant
                            }
                        ) {
                            Text(
                                text = badgeText,
                                style = MaterialTheme.typography.labelSmall,
                                color = when {
                                    isPending -> accentColor
                                    positiveStatus -> MaterialTheme.colorScheme.onPrimaryContainer
                                    else -> MaterialTheme.colorScheme.onSurfaceVariant
                                },
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp)
                            )
                        }
                    }
                    k.note?.takeIf { it.isNotBlank() }?.let { note ->
                        Surface(
                            shape = RoundedCornerShape(8.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text(
                                text = "\"$note\"",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                            )
                        }
                    }
                    if (isPending && (onAcceptIntro != null || onIgnoreIntro != null)) {
                        DisableSelection {
                            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                                if (onAcceptIntro != null) {
                                    Button(onClick = { onAcceptIntro(k) }) {
                                        Text("Add Contact…")
                                    }
                                }
                                if (onIgnoreIntro != null) {
                                    OutlinedButton(onClick = { onIgnoreIntro(k.inviteId) }) {
                                        Text("Ignore")
                                    }
                                }
                            }
                        }
                    } else if (
                        k.status in setOf("accepted", "auto_accepted", "already_contact", "sent") &&
                            !k.subjectWeaveId.isNullOrBlank() &&
                            onOpenWeave != null
                    ) {
                        DisableSelection {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.End
                            ) {
                                OutlinedButton(onClick = { onOpenWeave(k.subjectWeaveId!!) }) {
                                    Text("Open Weave →")
                                }
                            }
                        }
                    }
                }
            }
        }

        is UiKind.AssociationCard -> {
            val isHeaderless = k.title.isNullOrBlank() && k.typeLabel.isNullOrBlank()
            val hasLeftHeader = !isHeaderless || k.mediaNode != null || !k.description.isNullOrBlank()
            val hasRightHeader = k.metricNode != null || (showActions && node.itemHandle != null)
            Card(
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(
                    1.dp,
                    if (node.onStack) accentColor else MaterialTheme.colorScheme.outlineVariant
                ),
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface),
                modifier = modifier.fillMaxWidth()
            ) {
                Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    if (showActions && node.respondsTo != null) {
                        RespondsToChip(
                            parent = node.respondsTo!!,
                            onOpenCitation = callbacks.onOpenCitation
                        )
                    }
                    if (hasLeftHeader || hasRightHeader) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            if (hasLeftHeader) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                    modifier = Modifier.weight(1f)
                                ) {
                                    if (k.mediaNode != null) {
                                        val mediaImg = tree.nodes.getOrNull(k.mediaNode.toInt())?.kind as? UiKind.Image
                                        val mediaBmp = rememberDecodedBitmap(mediaImg?.previewBytes)
                                        Box(
                                            modifier = Modifier
                                                .size(48.dp)
                                                .clip(RoundedCornerShape(10.dp))
                                                .background(MaterialTheme.colorScheme.surfaceVariant)
                                                .clickable(enabled = mediaBmp != null && callbacks.onOpenImageLightbox != null) {
                                                    mediaImg?.previewBytes?.let { bytes ->
                                                        callbacks.onOpenImageLightbox?.invoke(
                                                            k.title ?: mediaImg.alt,
                                                            bytes
                                                        )
                                                    }
                                                },
                                            contentAlignment = Alignment.Center
                                        ) {
                                            if (mediaBmp != null) {
                                                Image(
                                                    bitmap = mediaBmp,
                                                    contentDescription = k.title,
                                                    contentScale = ContentScale.Crop,
                                                    modifier = Modifier.size(48.dp)
                                                )
                                            } else {
                                                Icon(
                                                    Icons.Default.Image,
                                                    contentDescription = null,
                                                    tint = accentColor
                                                )
                                            }
                                        }
                                    }
                                    val headingText = k.title ?: k.typeLabel
                                    if (!headingText.isNullOrBlank() || !k.description.isNullOrBlank()) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            if (!headingText.isNullOrBlank()) {
                                                Text(
                                                    text = headingText,
                                                    style = MaterialTheme.typography.titleSmall,
                                                    fontWeight = FontWeight.SemiBold,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                            }
                                            if (!k.description.isNullOrBlank()) {
                                                Text(
                                                    text = k.description!!,
                                                    style = MaterialTheme.typography.bodySmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    maxLines = 2,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                            }
                                        }
                                    }
                                }
                            } else {
                                Spacer(modifier = Modifier.weight(1f))
                            }

                            if (hasRightHeader) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    k.metricNode?.toInt()?.takeIf { it in tree.nodes.indices }?.let { mIdx ->
                                        UiNodeView(
                                            tree = tree,
                                            node = tree.nodes[mIdx],
                                            callbacks = callbacks,
                                            showActions = false
                                        )
                                    }
                                    if (showActions) {
                                        node.itemHandle?.let { handle ->
                                            val pimLabel = when {
                                                k.typeLabel.equals("Person", ignoreCase = true) -> "📇 Add"
                                                k.typeLabel.equals("CalendarEvent", ignoreCase = true) -> "📅 Add"
                                                else -> null
                                            }
                                            if (pimLabel != null && callbacks.onPresentNativePim != null) {
                                                OutlinedButton(
                                                    onClick = { callbacks.onPresentNativePim.invoke(handle) },
                                                    contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                                                    modifier = Modifier.height(30.dp)
                                                ) {
                                                    Text(pimLabel, style = MaterialTheme.typography.labelSmall)
                                                }
                                            }
                                            PlusStackButton(
                                                onStack = node.onStack,
                                                sealedInStream = node.sealedInTosStream,
                                                onClick = { onTapHandle(handle) }
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }

                    if (k.fields.isNotEmpty()) {
                        val scalarFields = mutableListOf<Pair<String, String>>()
                        val nonScalarFields = mutableListOf<Pair<String, UiNode>>()
                        k.fields.forEach { f ->
                            val vIdx = f.valueNode.toInt()
                            if (vIdx in tree.nodes.indices) {
                                val valNode = tree.nodes[vIdx]
                                val vText = if (isProseAssocField(f.key, valNode, isHeaderless)) {
                                    null
                                } else {
                                    scalarTextPreview(valNode)
                                }
                                if (vText != null) {
                                    scalarFields.add(f.key to vText)
                                } else {
                                    nonScalarFields.add(f.key to valNode)
                                }
                            }
                        }

                        if (nonScalarFields.isNotEmpty()) {
                            Column(
                                modifier = Modifier.fillMaxWidth(),
                                verticalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                nonScalarFields.forEach { (key, valNode) ->
                                    if (valNode.kind is UiKind.ProgressBar || valNode.kind is UiKind.Map || shouldHideAdHocFieldLabel(key, isHeaderless)) {
                                        UiNodeView(
                                            tree = tree,
                                            node = valNode,
                                            callbacks = callbacks,
                                            showActions = false
                                        )
                                    } else {
                                        Column(
                                            modifier = Modifier.fillMaxWidth(),
                                            verticalArrangement = Arrangement.spacedBy(2.dp)
                                        ) {
                                            Text(
                                                text = key,
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant
                                            )
                                            UiNodeView(
                                                tree = tree,
                                                node = valNode,
                                                callbacks = callbacks,
                                                showActions = false
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        if (scalarFields.isNotEmpty()) {
                            FlowRow(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                scalarFields.forEach { (key, vText) ->
                                    Surface(
                                        shape = RoundedCornerShape(6.dp),
                                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f)
                                    ) {
                                        Text(
                                            text = "$key: $vText",
                                            style = MaterialTheme.typography.labelSmall,
                                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                        )
                                    }
                                }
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
                            summaryHint = k.title ?: k.typeLabel ?: "Record",
                            callbacks = callbacks,
                            allowBranch = !callbacks.inStackInspector && node.scopeRollup == null
                        )
                    }
                }
            }
        }

        is UiKind.CollectionView -> {
            var mode by remember(k.defaultMode) { mutableStateOf(k.defaultMode) }
            val hasInlineProse = !callbacks.inStackInspector &&
                !k.isSet &&
                k.truncatedCount == 0u &&
                !k.supportsTable &&
                k.defaultMode == CollectionMode.LIST &&
                k.items.any { cid ->
                    val ck = tree.nodes.getOrNull(cid.toInt())?.kind
                    ck is UiKind.Text || ck is UiKind.Markdown
                }

            Column(modifier = modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                val ignoreOverrides = (callbacks.hideRootCollectionBar && node.id == tree.root) || hasInlineProse
                val activeMode = if (ignoreOverrides) k.defaultMode else mode
                if (!ignoreOverrides && k.items.size >= 2) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "${k.items.size} items",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        DisableSelection {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(2.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                val modes = buildList {
                                    add(Triple(CollectionMode.LIST, Icons.Filled.ViewList, "List view"))
                                    add(Triple(CollectionMode.GRID, Icons.Filled.GridView, "Grid view"))
                                    if (k.supportsTable) {
                                        add(Triple(CollectionMode.TABLE, Icons.Filled.TableChart, "Table view"))
                                    }
                                }
                                modes.forEach { (m, iconVec, desc) ->
                                    val selected = activeMode == m
                                    Surface(
                                        onClick = { mode = m },
                                        shape = RoundedCornerShape(7.dp),
                                        color = if (selected) {
                                            MaterialTheme.colorScheme.primaryContainer
                                        } else {
                                            androidx.compose.ui.graphics.Color.Transparent
                                        }
                                    ) {
                                        Icon(
                                            imageVector = iconVec,
                                            contentDescription = desc,
                                            tint = if (selected) {
                                                MaterialTheme.colorScheme.onPrimaryContainer
                                            } else {
                                                MaterialTheme.colorScheme.onSurfaceVariant
                                            },
                                            modifier = Modifier
                                                .padding(horizontal = 7.dp, vertical = 5.dp)
                                                .size(16.dp)
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                when (activeMode) {
                    CollectionMode.TABLE -> {
                        ComparisonTableView(tree = tree, collection = k, callbacks = callbacks)
                    }
                    CollectionMode.GRID -> {
                        val rows = k.items.chunked(2)
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            rows.forEach { pair ->
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    pair.forEach { childId ->
                                        val cIdx = childId.toInt()
                                        if (cIdx in tree.nodes.indices) {
                                            Box(modifier = Modifier.weight(1f)) {
                                                UiNodeView(
                                                    tree = tree,
                                                    node = tree.nodes[cIdx],
                                                    callbacks = callbacks,
                                                    showActions = true
                                                )
                                            }
                                        }
                                    }
                                    if (pair.size == 1) {
                                        Spacer(modifier = Modifier.weight(1f))
                                    }
                                }
                            }
                        }
                    }
                    CollectionMode.LIST -> {
                        if (k.items.isEmpty()) {
                            Text(
                                text = if (k.isSet) "Empty set" else "🔳",
                                style = if (k.isSet) MaterialTheme.typography.bodySmall else MaterialTheme.typography.bodyMedium,
                                color = if (k.isSet) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface
                            )
                        } else {
                            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                                k.items.forEach { childId ->
                                    val cIdx = childId.toInt()
                                    if (cIdx in tree.nodes.indices) {
                                        UiNodeView(
                                            tree = tree,
                                            node = tree.nodes[cIdx],
                                            callbacks = callbacks,
                                            showActions = true
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        is UiKind.Document -> {
            MarkdownDocumentCard(
                tree = tree,
                node = node,
                doc = k,
                callbacks = callbacks,
                showActions = showActions,
                modifier = modifier
            )
        }

        is UiKind.KeyValueCard -> {
            val borderColor = when {
                k.isError -> MaterialTheme.colorScheme.error
                node.onStack || node.sealedInTosStream -> accentColor
                else -> MaterialTheme.colorScheme.outlineVariant
            }
            val bgColor = if (k.isError) {
                MaterialTheme.colorScheme.errorContainer.copy(alpha = 0.35f)
            } else {
                MaterialTheme.colorScheme.surface
            }
            Surface(
                shape = RoundedCornerShape(14.dp),
                border = BorderStroke(1.dp, borderColor),
                color = bgColor,
                modifier = modifier.fillMaxWidth()
            ) {
                Column(
                    modifier = Modifier.padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = k.typeLabel.ifBlank { "Record" },
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = if (k.isError) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurface
                            )
                            if (!k.subtitle.isNullOrBlank()) {
                                Text(
                                    text = k.subtitle!!,
                                    style = MaterialTheme.typography.bodySmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 2,
                                    overflow = TextOverflow.Ellipsis
                                )
                            }
                        }
                        node.itemHandle?.let { handle ->
                            Spacer(modifier = Modifier.width(8.dp))
                            PlusStackButton(
                                onStack = node.onStack,
                                sealedInStream = node.sealedInTosStream,
                                onClick = { onTapHandle(handle) }
                            )
                        }
                    }
                    if (k.rows.isNotEmpty()) {
                        HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f))
                        Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            k.rows.forEach { row ->
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.Top
                                ) {
                                    Text(
                                        text = row.key,
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier.padding(end = 12.dp)
                                    )
                                    val vIdx = row.valueNode.toInt()
                                    if (vIdx in tree.nodes.indices) {
                                        Box(modifier = Modifier.weight(1f), contentAlignment = Alignment.TopEnd) {
                                            UiNodeView(
                                                tree = tree,
                                                node = tree.nodes[vIdx],
                                                callbacks = callbacks,
                                                showActions = false
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if (k.truncatedCount > 0u) {
                        Text(
                            text = "+${k.truncatedCount} more…",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                }
            }
        }

        is UiKind.DrilldownRef -> {
            if (isEmptyListSummary(k.typeName, k.summary)) {
                val clickMod = node.itemHandle?.let { handle ->
                    modifier.clickable { onTapHandle(handle) }
                } ?: modifier
                DisableSelection {
                    Text(
                        text = "🔳",
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = clickMod
                    )
                }
            } else {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    modifier = modifier
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        Text(
                            text = k.typeName,
                            style = MaterialTheme.typography.labelSmall,
                            fontWeight = FontWeight.SemiBold,
                            color = accentColor
                        )
                        Text(
                            text = k.summary,
                            style = MaterialTheme.typography.bodySmall,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false)
                        )
                        node.itemHandle?.let { handle ->
                            PlusStackButton(
                                onStack = node.onStack,
                                sealedInStream = node.sealedInTosStream,
                                onClick = { onTapHandle(handle) }
                            )
                        }
                    }
                }
            }
        }

        is UiKind.BytesView -> {
            Surface(
                shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                modifier = modifier
            ) {
                Text(
                    text = "${formatBytes(k.byteLen.toLong())} • ${k.preview}",
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = FontFamily.Monospace,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                )
            }
        }
    }
}

@Composable
private fun ComparisonTableView(
    tree: UiTree,
    collection: UiKind.CollectionView,
    callbacks: UiRenderCallbacks
) {
    data class TableEntry(
        val rawNode: UiNode,
        val cardNode: UiNode,
        val card: UiKind.AssociationCard
    )

    val entries = collection.items.mapNotNull { id ->
        val raw = tree.nodes.getOrNull(id.toInt()) ?: return@mapNotNull null
        val unwrapped = (raw.kind as? UiKind.Message)?.let {
            tree.nodes.getOrNull(it.contentNode.toInt())
        } ?: raw
        val card = unwrapped.kind as? UiKind.AssociationCard ?: return@mapNotNull null
        TableEntry(raw, unwrapped, card)
    }
    if (entries.isEmpty()) return

    val hasMetric = entries.any { it.card.metricNode != null }
    val hasActionRow = entries.any { e ->
        (!callbacks.inStackInspector && callbacks.onFocusScope != null &&
            (e.rawNode.scopeRollup != null || (e.rawNode.itemId ?: e.cardNode.itemId) != null)) ||
            (e.rawNode.itemHandle ?: e.cardNode.itemHandle) != null
    }

    Surface(
        shape = RoundedCornerShape(12.dp),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        modifier = Modifier
            .fillMaxWidth()
            .horizontalScroll(rememberScrollState())
    ) {
        Column(modifier = Modifier.padding(10.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(
                    text = "Field",
                    style = MaterialTheme.typography.labelSmall,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.width(80.dp)
                )
                entries.forEach { e ->
                    Text(
                        text = e.card.title ?: e.card.typeLabel ?: "Item",
                        style = MaterialTheme.typography.labelSmall,
                        fontWeight = FontWeight.Bold,
                        modifier = Modifier.width(120.dp),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis
                    )
                }
            }
            HorizontalDivider()
            if (hasMetric) {
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        text = "price",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.width(80.dp)
                    )
                    entries.forEach { e ->
                        val priceStr = e.card.metricNode?.toInt()
                            ?.let { tree.nodes.getOrNull(it) }
                            ?.let { mNode ->
                                scalarTextPreview(mNode)
                                    ?: (mNode.kind as? UiKind.Money)?.amountDisplay
                            } ?: "—"
                        Text(
                            text = priceStr,
                            style = MaterialTheme.typography.bodySmall,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.width(120.dp)
                        )
                    }
                }
            }
            collection.tableColumns.filter { it != "name" && it != "title" && it != "price" }.forEach { col ->
                Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                    Text(
                        text = col,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.width(80.dp)
                    )
                    entries.forEach { e ->
                        val cell = if (col == "description") {
                            e.card.description ?: "—"
                        } else {
                            e.card.fields.find { it.key == col }
                                ?.let { tree.nodes.getOrNull(it.valueNode.toInt()) }
                                ?.let { scalarTextPreview(it) } ?: "—"
                        }
                        Text(
                            text = cell,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.width(120.dp),
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
            }
            if (hasActionRow) {
                HorizontalDivider()
                Row(
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text(
                        text = "Action",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.width(80.dp)
                    )
                    entries.forEach { e ->
                        val effId = e.rawNode.itemId ?: e.cardNode.itemId
                        val effHandle = e.rawNode.itemHandle ?: e.cardNode.itemHandle
                        DisableSelection {
                            Row(
                                modifier = Modifier.width(120.dp),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                if (!callbacks.inStackInspector && callbacks.onFocusScope != null) {
                                    val sr = e.rawNode.scopeRollup
                                    if (sr != null) {
                                        Surface(
                                            shape = RoundedCornerShape(7.dp),
                                            color = MaterialTheme.colorScheme.primaryContainer,
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(7.dp))
                                                .clickable { callbacks.onFocusScope.invoke(sr.targetId) }
                                        ) {
                                            Text(
                                                text = "Open ›",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp)
                                            )
                                        }
                                    } else if (effId != null) {
                                        Surface(
                                            shape = RoundedCornerShape(7.dp),
                                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.7f),
                                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                            modifier = Modifier
                                                .clip(RoundedCornerShape(7.dp))
                                                .clickable { callbacks.onFocusScope.invoke(effId) }
                                        ) {
                                            Text(
                                                text = "⑂ Branch",
                                                style = MaterialTheme.typography.labelSmall,
                                                modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp)
                                            )
                                        }
                                    }
                                }
                                if (effHandle != null) {
                                    PlusStackButton(
                                        onStack = e.rawNode.onStack || e.cardNode.onStack,
                                        sealedInStream = e.rawNode.sealedInTosStream || e.cardNode.sealedInTosStream,
                                        onClick = { callbacks.onTapHandle(effHandle) }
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

private val decodedBitmapCache = object : LruCache<Triple<Int, Int, Int>, ImageBitmap>(32 * 1024) {
    override fun sizeOf(key: Triple<Int, Int, Int>, value: ImageBitmap): Int {
        return ((value.width * value.height * 4) / 1024).coerceAtLeast(1)
    }
}

private fun decodeSampledImageBitmap(bytes: ByteArray, maxDimensionPx: Int): ImageBitmap? {
    return runCatching {
        val boundsOpts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, boundsOpts)
        var sample = 1
        val w = boundsOpts.outWidth
        val h = boundsOpts.outHeight
        if (w > 0 && h > 0 && maxDimensionPx > 0) {
            while ((w / sample) > maxDimensionPx * 2 || (h / sample) > maxDimensionPx * 2) {
                sample *= 2
            }
            if ((w / sample) > maxDimensionPx || (h / sample) > maxDimensionPx) {
                sample *= 2
            }
        }
        val decodeOpts = BitmapFactory.Options().apply { inSampleSize = sample }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, decodeOpts)?.asImageBitmap()
    }.getOrNull()
}

@Composable
internal fun rememberDecodedBitmap(bytes: ByteArray?, maxDimensionPx: Int = 1024): ImageBitmap? {
    if (bytes == null || bytes.isEmpty()) return null
    val key = remember(bytes, maxDimensionPx) {
        Triple(bytes.contentHashCode(), bytes.size, maxDimensionPx)
    }
    val cached = remember(key) {
        decodedBitmapCache.get(key) ?: if (bytes.size <= 49_152) {
            decodeSampledImageBitmap(bytes, maxDimensionPx)?.also {
                decodedBitmapCache.put(key, it)
            }
        } else {
            null
        }
    }
    var asyncBmp by remember(key) { mutableStateOf(cached) }
    if (cached == null && asyncBmp == null) {
        LaunchedEffect(key) {
            val decoded = withContext(Dispatchers.Default) {
                decodedBitmapCache.get(key)
                    ?: decodeSampledImageBitmap(bytes, maxDimensionPx)?.also {
                        decodedBitmapCache.put(key, it)
                    }
            }
            asyncBmp = decoded
        }
    }
    return cached ?: asyncBmp
}

private fun formatBytes(bytes: Long): String {
    return when {
        bytes >= 1_000_000L -> String.format("%.1f MB", bytes.toDouble() / 1_000_000.0)
        bytes >= 1_000L -> String.format("%.1f KB", bytes.toDouble() / 1_000.0)
        else -> "$bytes B"
    }
}

private fun nodeSummaryHint(tree: UiTree, node: UiNode): String {
    val raw = when (val k = node.kind) {
        is UiKind.Document -> k.title.ifBlank { "Document" }
        is UiKind.Audio -> k.title.ifBlank { "Voice Note" }
        is UiKind.Image -> k.alt.ifBlank { "Image" }
        is UiKind.FileAttachment -> k.filename.ifBlank { "File" }
        is UiKind.Text -> k.value
        is UiKind.Markdown -> k.rawMarkdown
        is UiKind.AssociationCard -> k.title ?: k.description ?: k.typeLabel ?: "Item"
        is UiKind.Message -> tree.nodes.getOrNull(k.contentNode.toInt())
            ?.let { nodeSummaryHint(tree, it) }
            ?: "Message"
        else -> "Item"
    }
    val trimmed = raw.trim()
    return if (trimmed.length > 48) trimmed.take(48) + "…" else trimmed.ifBlank { "Item" }
}

internal fun isEmptyListSummary(typeName: String, summary: String): Boolean =
    typeName == "List" && (summary == "0 items" || summary == "0 items (🔳)")

internal fun isEmptyListPill(pill: StackPill): Boolean =
    isEmptyListSummary(pill.typeName, pill.summary)

internal fun stackPillDisplaySummary(pill: StackPill): String =
    if (isEmptyListPill(pill)) "🔳" else pill.summary

internal fun stackPillDisplayLabel(pill: StackPill): String =
    if (isEmptyListPill(pill)) "🔳" else "${pill.typeName}: ${pill.summary}"

private val PROSE_ASSOC_FIELD_KEYS = setOf(
    "text", "body", "prompt", "message", "caption", "note", "description", "summary", "comment", "question"
)

private val ANONYMOUS_ADHOC_FIELD_KEYS = setOf(
    "text", "body", "prompt", "message", "caption", "note", "comment",
    "image", "images", "photo", "photos", "screenshot", "screenshots",
    "media", "attachment", "attachments", "file", "files", "audio", "voice"
)

internal fun isProseAssocField(key: String, node: UiNode, isHeaderless: Boolean): Boolean {
    return when (val k = node.kind) {
        is UiKind.Markdown -> true
        is UiKind.Text -> isHeaderless ||
            k.value.contains('\n') ||
            k.value.length > 48 ||
            key.lowercase() in PROSE_ASSOC_FIELD_KEYS
        else -> false
    }
}

internal fun shouldHideAdHocFieldLabel(key: String, isHeaderless: Boolean): Boolean =
    isHeaderless && key.lowercase() in ANONYMOUS_ADHOC_FIELD_KEYS

internal fun scalarTextPreview(node: UiNode): String? {
    return when (val k = node.kind) {
        is UiKind.Text -> k.value
        is UiKind.Markdown -> k.rawMarkdown
        is UiKind.Number -> k.value
        is UiKind.Bool -> if (k.value) "yes" else "no"
        is UiKind.Money -> k.amountDisplay
        is UiKind.DrilldownRef -> if (isEmptyListSummary(k.typeName, k.summary)) "🔳" else null
        is UiKind.CollectionView -> if (!k.isSet && k.items.isEmpty()) "🔳" else null
        else -> null
    }
}

private fun PathBuilder.addRoundedHorizontalBar(x: Float, y: Float, w: Float, h: Float) {
    val r = h * 0.5f
    moveTo(x + r, y)
    horizontalLineTo(x + w - r)
    arcTo(
        horizontalEllipseRadius = r,
        verticalEllipseRadius = r,
        theta = 0f,
        isMoreThanHalf = false,
        isPositiveArc = true,
        x1 = x + w - r,
        y1 = y + h
    )
    horizontalLineTo(x + r)
    arcTo(
        horizontalEllipseRadius = r,
        verticalEllipseRadius = r,
        theta = 0f,
        isMoreThanHalf = false,
        isPositiveArc = true,
        x1 = x + r,
        y1 = y
    )
    close()
}

private val JitteredStackIcon: ImageVector by lazy {
    ImageVector.Builder(
        name = "SubverseJitteredStack",
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f
    ).path(fill = SolidColor(Color.Black)) {
        val barWidth = 13.6f
        val barHeight = 2.2f
        val xStarts = floatArrayOf(2.4f, 7.2f, 4.0f, 8.0f, 5.0f)
        val yTops = floatArrayOf(2.8f, 6.9f, 11.0f, 15.1f, 19.2f)
        for (i in xStarts.indices) {
            addRoundedHorizontalBar(xStarts[i], yTops[i], barWidth, barHeight)
        }
    }.build()
}

@Composable
fun PlusStackButton(
    onStack: Boolean,
    sealedInStream: Boolean,
    onClick: () -> Unit
) {
    val accentColor = MaterialTheme.colorScheme.primary
    if (sealedInStream) {
        Surface(
            shape = CircleShape,
            color = MaterialTheme.colorScheme.surfaceVariant,
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = Modifier.size(32.dp)
        ) {
            Box(contentAlignment = Alignment.Center) {
                Icon(
                    Icons.Default.Check,
                    contentDescription = "Sealed in stream",
                    modifier = Modifier.size(16.dp),
                    tint = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        }
        return
    }

    OutlinedButton(
        onClick = onClick,
        shape = CircleShape,
        contentPadding = PaddingValues(0.dp),
        colors = ButtonDefaults.outlinedButtonColors(
            containerColor = if (onStack) accentColor.copy(alpha = 0.16f) else MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
            contentColor = if (onStack) accentColor else MaterialTheme.colorScheme.onSurface
        ),
        border = BorderStroke(
            1.dp,
            if (onStack) accentColor else MaterialTheme.colorScheme.outlineVariant
        ),
        modifier = Modifier.size(32.dp)
    ) {
        Icon(
            imageVector = JitteredStackIcon,
            contentDescription = if (onStack) "On Stack (tap to push again)" else "Push onto Stack (ToS)",
            modifier = Modifier.size(17.dp)
        )
    }
}

@Composable
fun SlideToPayTrack(
    label: String,
    onConfirmed: () -> Unit
) {
    var progress by remember { mutableFloatStateOf(0f) }
    var triggered by remember { mutableStateOf(false) }

    DisableSelection {
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(44.dp)
                .clip(CircleShape)
                .background(MaterialTheme.colorScheme.surfaceVariant)
                .border(1.dp, MaterialTheme.colorScheme.outlineVariant, CircleShape)
                .padding(horizontal = 10.dp),
            contentAlignment = Alignment.Center
        ) {
            Text(
                text = label,
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
            Slider(
                value = progress,
                onValueChange = { next ->
                    if (!triggered) {
                        progress = next
                        if (next >= 0.94f) {
                            triggered = true
                            progress = 1f
                            onConfirmed()
                        }
                    }
                },
                onValueChangeFinished = {
                    if (!triggered && progress < 0.94f) {
                        progress = 0f
                    }
                },
                modifier = Modifier.fillMaxWidth()
            )
        }
    }
}
