package org.skyrod.subverse.ui

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.widget.Toast
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.DisableSelection
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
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
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import org.skyrod.subverse.ffi.IdentityResolutionView
import org.skyrod.subverse.ffi.visualHashPortrait

internal fun copyIdToClipboard(context: Context, label: String, rawId: String) {
    val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
    cb.setPrimaryClip(ClipData.newPlainText(label, rawId))
    Toast.makeText(context, "Copied $label", Toast.LENGTH_SHORT).show()
}

@Composable
fun VisualHashAvatar(
    rootId: String,
    size: Dp,
    modifier: Modifier = Modifier
) {
    val portrait = remember(rootId) { visualHashPortrait(rootId) }

    Canvas(
        modifier = modifier
            .size(size)
            .clip(CircleShape)
    ) {
        val side = minOf(this.size.width, this.size.height).coerceAtLeast(1f)
        val s = side / 64f
        val ox = (this.size.width - side) * 0.5f
        val oy = (this.size.height - side) * 0.5f

        fun px(x: Float) = ox + x * s
        fun py(y: Float) = oy + y * s
        fun pt(x: Float, y: Float) = Offset(px(x), py(y))
        fun stroke(w: Float) = Stroke(
            width = (w * s).coerceAtLeast(0.8f),
            cap = StrokeCap.Round,
            join = StrokeJoin.Round
        )

        val bg = Color(portrait.bgArgb.toInt())
        val shirt = Color(portrait.shirtArgb.toInt())
        val skin = Color(portrait.skinArgb.toInt())
        val hair = Color(portrait.hairArgb.toInt())
        val ink = Color(portrait.inkArgb.toInt())
        val cheek = Color(portrait.cheekArgb.toInt())

        val headShape = portrait.headShape.toInt()
        val hairStyle = portrait.hairStyle.toInt()
        val eyeStyle = portrait.eyeStyle.toInt()
        val mouthStyle = portrait.mouthStyle.toInt()
        val accentStyle = portrait.accentStyle.toInt()

        // 1. Circular badge backdrop
        drawCircle(color = bg, radius = 31f * s, center = pt(32f, 32f))

        // 2. Behind hair (sleek bob or wide afro halo)
        when (hairStyle) {
            6 -> drawCircle(color = hair, radius = 23.5f * s, center = pt(32f, 29f))
            4 -> {
                val bobBack = Path().apply {
                    moveTo(px(11f), py(28f))
                    cubicTo(px(11f), py(12f), px(53f), py(12f), px(53f), py(28f))
                    lineTo(px(53f), py(49f))
                    quadraticTo(px(47f), py(51f), px(45f), py(45f))
                    lineTo(px(45f), py(26f))
                    lineTo(px(19f), py(26f))
                    lineTo(px(19f), py(45f))
                    quadraticTo(px(17f), py(51f), px(11f), py(49f))
                    close()
                }
                drawPath(bobBack, color = hair)
            }
        }

        // 3. Shoulders (clipped cleanly by CircleShape)
        val shoulders = Path().apply {
            moveTo(px(10f), py(64f))
            cubicTo(px(13f), py(50f), px(51f), py(50f), px(54f), py(64f))
            close()
        }
        drawPath(shoulders, color = shirt)

        // 4. Head shape
        when (headShape) {
            0 -> drawCircle(color = skin, radius = 18.5f * s, center = pt(32f, 34f))
            1 -> drawOval(
                color = skin,
                topLeft = pt(15.5f, 14f),
                size = Size(33f * s, 40f * s)
            )
            else -> drawRoundRect(
                color = skin,
                topLeft = pt(14.5f, 15f),
                size = Size(35f * s, 38f * s),
                cornerRadius = CornerRadius(12f * s, 12f * s)
            )
        }

        // 5. Nose / cheek accents
        when (accentStyle) {
            0 -> {
                val nose = Path().apply {
                    moveTo(px(32f), py(34.5f))
                    lineTo(px(30.5f), py(38f))
                    lineTo(px(33.5f), py(38f))
                    close()
                }
                drawPath(nose, color = ink.copy(alpha = 0.55f))
            }
            1 -> if (mouthStyle != 3) {
                val c = cheek.copy(alpha = 0.65f)
                drawCircle(color = c, radius = 2.6f * s, center = pt(20.5f, 38.5f))
                drawCircle(color = c, radius = 2.6f * s, center = pt(43.5f, 38.5f))
            }
            2 -> if (mouthStyle != 3) {
                val f = ink.copy(alpha = 0.55f)
                drawCircle(color = f, radius = 1f * s, center = pt(20f, 38f))
                drawCircle(color = f, radius = 1f * s, center = pt(23f, 39.5f))
                drawCircle(color = f, radius = 1f * s, center = pt(44f, 38f))
                drawCircle(color = f, radius = 1f * s, center = pt(41f, 39.5f))
            }
        }

        // 6. Eyes & eyewear
        when (eyeStyle) {
            0 -> {
                val st = stroke(2.2f)
                drawCircle(color = ink, radius = 5.5f * s, center = pt(24.5f, 32.5f), style = st)
                drawCircle(color = ink, radius = 5.5f * s, center = pt(39.5f, 32.5f), style = st)
                drawLine(color = ink, start = pt(30f, 32.5f), end = pt(34f, 32.5f), strokeWidth = st.width)
                drawCircle(color = ink, radius = 1.9f * s, center = pt(24.5f, 32.5f))
                drawCircle(color = ink, radius = 1.9f * s, center = pt(39.5f, 32.5f))
            }
            1 -> {
                val st = stroke(2.2f)
                drawRoundRect(
                    color = ink,
                    topLeft = pt(19f, 28f),
                    size = Size(10.5f * s, 8f * s),
                    cornerRadius = CornerRadius(2f * s, 2f * s),
                    style = st
                )
                drawRoundRect(
                    color = ink,
                    topLeft = pt(34.5f, 28f),
                    size = Size(10.5f * s, 8f * s),
                    cornerRadius = CornerRadius(2f * s, 2f * s),
                    style = st
                )
                drawLine(color = ink, start = pt(29.5f, 32f), end = pt(34.5f, 32f), strokeWidth = st.width)
                drawCircle(color = ink, radius = 1.8f * s, center = pt(24.2f, 32f))
                drawCircle(color = ink, radius = 1.8f * s, center = pt(39.8f, 32f))
            }
            2 -> {
                drawRoundRect(
                    color = ink,
                    topLeft = pt(17.5f, 27.5f),
                    size = Size(12.5f * s, 8.5f * s),
                    cornerRadius = CornerRadius(3f * s, 3f * s)
                )
                drawRoundRect(
                    color = ink,
                    topLeft = pt(34f, 27.5f),
                    size = Size(12.5f * s, 8.5f * s),
                    cornerRadius = CornerRadius(3f * s, 3f * s)
                )
                drawLine(
                    color = ink,
                    start = pt(30f, 30.5f),
                    end = pt(34f, 30.5f),
                    strokeWidth = (2.5f * s).coerceAtLeast(1f)
                )
                drawLine(
                    color = Color.White.copy(alpha = 0.45f),
                    start = pt(20f, 29f),
                    end = pt(24f, 34f),
                    strokeWidth = (1.4f * s).coerceAtLeast(0.8f),
                    cap = StrokeCap.Round
                )
            }
            3 -> {
                drawCircle(color = ink, radius = 2.6f * s, center = pt(24.5f, 32f))
                val wink = Path().apply {
                    moveTo(px(35.5f), py(32.5f))
                    quadraticTo(px(39.5f), py(28f), px(43.5f), py(32.5f))
                }
                drawPath(wink, color = ink, style = stroke(2.4f))
            }
            4 -> {
                drawCircle(color = ink, radius = 3.4f * s, center = pt(24.5f, 32f))
                drawCircle(color = ink, radius = 3.4f * s, center = pt(39.5f, 32f))
                drawCircle(color = Color.White, radius = 1.2f * s, center = pt(25.5f, 30.8f))
                drawCircle(color = Color.White, radius = 1.2f * s, center = pt(40.5f, 30.8f))
            }
            5 -> {
                val st = stroke(2.4f)
                val lArc = Path().apply {
                    moveTo(px(20.5f), py(33.5f))
                    quadraticTo(px(24.5f), py(28f), px(28.5f), py(33.5f))
                }
                val rArc = Path().apply {
                    moveTo(px(35.5f), py(33.5f))
                    quadraticTo(px(39.5f), py(28f), px(43.5f), py(33.5f))
                }
                drawPath(lArc, color = ink, style = st)
                drawPath(rArc, color = ink, style = st)
            }
            6 -> {
                val st = stroke(2.2f)
                drawLine(color = ink, start = pt(20f, 31f), end = pt(29f, 31f), strokeWidth = st.width, cap = StrokeCap.Round)
                drawArc(
                    color = ink,
                    startAngle = 0f,
                    sweepAngle = 180f,
                    useCenter = true,
                    topLeft = pt(21f, 27.5f),
                    size = Size(7f * s, 7f * s)
                )
                drawLine(color = ink, start = pt(35f, 31f), end = pt(44f, 31f), strokeWidth = st.width, cap = StrokeCap.Round)
                drawArc(
                    color = ink,
                    startAngle = 0f,
                    sweepAngle = 180f,
                    useCenter = true,
                    topLeft = pt(36f, 27.5f),
                    size = Size(7f * s, 7f * s)
                )
            }
            else -> {
                val st = stroke(2.2f)
                val lBrow = Path().apply {
                    moveTo(px(20f), py(27f))
                    quadraticTo(px(24.5f), py(25f), px(28.5f), py(27.5f))
                }
                val rBrow = Path().apply {
                    moveTo(px(35.5f), py(27.5f))
                    quadraticTo(px(39.5f), py(25f), px(44f), py(27f))
                }
                drawPath(lBrow, color = ink, style = st)
                drawPath(rBrow, color = ink, style = st)
                drawCircle(color = ink, radius = 2.4f * s, center = pt(24.5f, 32.5f))
                drawCircle(color = ink, radius = 2.4f * s, center = pt(39.5f, 32.5f))
            }
        }

        // 7. Mouth / beard
        when (mouthStyle) {
            0 -> {
                val smile = Path().apply {
                    moveTo(px(25.5f), py(41.5f))
                    quadraticTo(px(32f), py(46.5f), px(38.5f), py(41.5f))
                }
                drawPath(smile, color = ink, style = stroke(2.4f))
            }
            1 -> {
                drawArc(
                    color = ink,
                    startAngle = 0f,
                    sweepAngle = 180f,
                    useCenter = true,
                    topLeft = pt(25f, 33.5f),
                    size = Size(14f * s, 13f * s)
                )
            }
            2 -> {
                val stache = Path().apply {
                    moveTo(px(20f), py(42.5f))
                    quadraticTo(px(26f), py(37f), px(32f), py(41.5f))
                    quadraticTo(px(38f), py(37f), px(44f), py(42.5f))
                    quadraticTo(px(38f), py(44f), px(32f), py(42f))
                    quadraticTo(px(26f), py(44f), px(20f), py(42.5f))
                    close()
                }
                drawPath(stache, color = hair)
                val smile = Path().apply {
                    moveTo(px(28f), py(45.5f))
                    quadraticTo(px(32f), py(47.5f), px(36f), py(45.5f))
                }
                drawPath(smile, color = ink, style = stroke(1.8f))
            }
            3 -> {
                val beard = Path().apply {
                    moveTo(px(16f), py(36f))
                    cubicTo(px(16f), py(55f), px(48f), py(55f), px(48f), py(36f))
                    cubicTo(px(44f), py(40f), px(39f), py(40f), px(32f), py(40f))
                    cubicTo(px(25f), py(40f), px(20f), py(40f), px(16f), py(36f))
                    close()
                }
                drawPath(beard, color = hair)
                drawArc(
                    color = skin,
                    startAngle = 0f,
                    sweepAngle = 180f,
                    useCenter = true,
                    topLeft = pt(26f, 38f),
                    size = Size(12f * s, 9f * s)
                )
            }
            4 -> {
                val catMouth = Path().apply {
                    moveTo(px(25.5f), py(42f))
                    quadraticTo(px(28.8f), py(45f), px(32f), py(42f))
                    quadraticTo(px(35.2f), py(45f), px(38.5f), py(42f))
                }
                drawPath(catMouth, color = ink, style = stroke(2.2f))
            }
            else -> {
                drawOval(
                    color = ink,
                    topLeft = pt(28.8f, 39f),
                    size = Size(6.4f * s, 8f * s)
                )
            }
        }

        // 8. Front hair / cap
        when (hairStyle) {
            0 -> {
                val swoop = Path().apply {
                    moveTo(px(14f), py(29f))
                    cubicTo(px(14f), py(14f), px(50f), py(14f), px(50f), py(28f))
                    cubicTo(px(44f), py(21f), px(31f), py(20f), px(21f), py(27f))
                    cubicTo(px(17f), py(29f), px(14f), py(29f), px(14f), py(29f))
                    close()
                }
                drawPath(swoop, color = hair)
            }
            1 -> {
                drawCircle(color = hair, radius = 7f * s, center = pt(32f, 10.5f))
                val band = Path().apply {
                    moveTo(px(15f), py(26f))
                    cubicTo(px(18f), py(15f), px(46f), py(15f), px(49f), py(26f))
                    cubicTo(px(40f), py(22f), px(24f), py(22f), px(15f), py(26f))
                    close()
                }
                drawPath(band, color = hair)
            }
            2 -> {
                drawCircle(color = hair, radius = 8f * s, center = pt(15f, 18f))
                drawCircle(color = hair, radius = 8f * s, center = pt(49f, 18f))
                val bangs = Path().apply {
                    moveTo(px(17f), py(24f))
                    quadraticTo(px(32f), py(18f), px(47f), py(24f))
                    quadraticTo(px(32f), py(23f), px(17f), py(24f))
                    close()
                }
                drawPath(bangs, color = hair)
            }
            3 -> {
                val spikes = Path().apply {
                    moveTo(px(15f), py(27f))
                    lineTo(px(18f), py(12f))
                    lineTo(px(26f), py(19f))
                    lineTo(px(32f), py(9f))
                    lineTo(px(38f), py(19f))
                    lineTo(px(46f), py(12f))
                    lineTo(px(49f), py(27f))
                    lineTo(px(40f), py(22f))
                    lineTo(px(24f), py(22f))
                    close()
                }
                drawPath(spikes, color = hair)
            }
            4 -> {
                val fringe = Path().apply {
                    moveTo(px(15f), py(24f))
                    quadraticTo(px(32f), py(16f), px(49f), py(24f))
                    lineTo(px(47f), py(26f))
                    quadraticTo(px(32f), py(21f), px(17f), py(26f))
                    close()
                }
                drawPath(fringe, color = hair)
            }
            5 -> {
                drawCircle(color = hair, radius = 4.5f * s, center = pt(32f, 8.5f))
                val dome = Path().apply {
                    moveTo(px(14f), py(25f))
                    cubicTo(px(14f), py(12f), px(50f), py(12f), px(50f), py(25f))
                    close()
                }
                drawPath(dome, color = shirt)
                drawRoundRect(
                    color = hair,
                    topLeft = pt(13f, 21.5f),
                    size = Size(38f * s, 5.5f * s),
                    cornerRadius = CornerRadius(2.75f * s, 2.75f * s)
                )
            }
            6 -> {
                val edge = Path().apply {
                    moveTo(px(17f), py(24f))
                    quadraticTo(px(32f), py(18f), px(47f), py(24f))
                }
                drawPath(edge, color = hair, style = stroke(3f))
            }
            else -> {
                drawRoundRect(
                    color = hair,
                    topLeft = pt(16f, 10.5f),
                    size = Size(32f * s, 12.5f * s),
                    cornerRadius = CornerRadius(3.5f * s, 3.5f * s)
                )
            }
        }
    }
}

@Composable
fun PeekIdDialog(
    label: String,
    rawId: String,
    showPortrait: Boolean,
    onDismiss: () -> Unit
) {
    val context = LocalContext.current
    AlertDialog(
        onDismissRequest = onDismiss,
        title = {
            Text(
                text = label,
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )
        },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalAlignment = Alignment.CenterHorizontally
            ) {
                if (showPortrait) {
                    VisualHashAvatar(rootId = rawId, size = 72.dp)
                }
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    SelectionContainer {
                        Text(
                            text = rawId,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier.padding(10.dp)
                        )
                    }
                }
                Text(
                    text = "Long-press text above to select, or tap Copy.",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            }
        },
        confirmButton = {
            TextButton(
                onClick = {
                    copyIdToClipboard(context, label, rawId)
                }
            ) {
                Text("Copy")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Done")
            }
        }
    )
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun VisualHashBadge(
    rootId: String,
    label: String,
    size: Dp,
    modifier: Modifier = Modifier,
    onClickOverride: (() -> Unit)? = null
) {
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var showPeek by remember { mutableStateOf(false) }

    DisableSelection {
        VisualHashAvatar(
            rootId = rootId,
            size = size,
            modifier = modifier
                .clip(CircleShape)
                .combinedClickable(
                    onClick = {
                        if (onClickOverride != null) {
                            onClickOverride()
                        } else {
                            copyIdToClipboard(context, label, rootId)
                        }
                    },
                    onLongClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        showPeek = true
                    }
                )
        )
    }

    if (showPeek) {
        PeekIdDialog(
            label = label,
            rawId = rootId,
            showPortrait = true,
            onDismiss = { showPeek = false }
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
fun CopyIdChip(
    rawId: String,
    label: String,
    chipText: String,
    modifier: Modifier = Modifier
) {
    val context = LocalContext.current
    val haptic = LocalHapticFeedback.current
    var showPeek by remember { mutableStateOf(false) }

    DisableSelection {
        Surface(
            shape = RoundedCornerShape(8.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
            modifier = modifier
                .clip(RoundedCornerShape(8.dp))
                .combinedClickable(
                    onClick = { copyIdToClipboard(context, label, rawId) },
                    onLongClick = {
                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                        showPeek = true
                    }
                )
        ) {
            Text(
                text = chipText,
                style = MaterialTheme.typography.labelSmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
            )
        }
    }

    if (showPeek) {
        PeekIdDialog(
            label = label,
            rawId = rawId,
            showPortrait = false,
            onDismiss = { showPeek = false }
        )
    }
}

@Composable
fun IdentityResolutionDialog(
    view: IdentityResolutionView,
    onDismiss: () -> Unit
) {
    val context = LocalContext.current
    val shownTitle = if (view.isOwn) "${view.canonicalName} (You)" else view.canonicalName

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("🔗 Identity Resolution") },
        text = {
            SelectionContainer {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    Surface(
                        shape = RoundedCornerShape(10.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Column(
                            modifier = Modifier.padding(10.dp),
                            verticalArrangement = Arrangement.spacedBy(4.dp)
                        ) {
                            Text(
                                text = "DISPLAYED AS",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                if (view.canonicalAddress.isNotBlank()) {
                                    VisualHashAvatar(rootId = view.canonicalAddress, size = 34.dp)
                                }
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = shownTitle,
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.SemiBold
                                    )
                                    Text(
                                        text = "Why selected: ${view.selectionReason}",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.primary
                                    )
                                    Text(
                                        text = view.canonicalAddress,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant
                                    )
                                }
                            }
                        }
                    }

                    if (view.signerAddress != view.canonicalAddress && view.signerAddress.isNotBlank()) {
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.4f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(
                                modifier = Modifier.padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(4.dp)
                            ) {
                                Text(
                                    text = "SIGNED BY STREAM AUTHOR",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    VisualHashAvatar(rootId = view.signerAddress, size = 30.dp)
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = view.signerName,
                                            style = MaterialTheme.typography.bodySmall,
                                            fontWeight = FontWeight.SemiBold
                                        )
                                        Text(
                                            text = view.signerAddress,
                                            style = MaterialTheme.typography.labelSmall,
                                            fontFamily = FontFamily.Monospace,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                }
                            }
                        }
                    }

                    if (view.members.size > 1) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "MERGED EQUIVALENCE GROUP (${view.members.size})",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            view.members.forEach { m ->
                                val tags = buildList {
                                    add(m.role)
                                    if (m.isSigner) add("signer")
                                    if (m.isLocalPersona) add("local key")
                                }.joinToString(" · ")
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    VisualHashAvatar(rootId = m.address, size = 20.dp)
                                    Text(
                                        text = "${m.displayName} ($tags)",
                                        style = MaterialTheme.typography.bodySmall,
                                        modifier = Modifier.weight(1f)
                                    )
                                }
                            }
                        }
                    }

                    if (view.proofs.isNotEmpty()) {
                        Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(
                                text = "VERIFIED MUTUAL ASSERTIONS (${view.proofs.size})",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            view.proofs.forEach { pr ->
                                val lbl = pr.label?.let { " · \"$it\"" } ?: ""
                                Text(
                                    text = "✓ ${pr.fromName} ──same_actor_as──▶ ${pr.toName}\n  role: ${pr.role}$lbl · scope: ${pr.scope} · ${pr.verifiedAtDisplay}",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            if (view.signerAddress.isNotBlank()) {
                TextButton(
                    onClick = {
                        copyIdToClipboard(context, "Signer Root ID", view.signerAddress)
                    }
                ) {
                    Text("Copy Signer ID")
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Done")
            }
        }
    )
}
