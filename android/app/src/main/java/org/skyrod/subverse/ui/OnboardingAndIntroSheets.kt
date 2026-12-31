package org.skyrod.subverse.ui

import android.Manifest
import android.app.Activity
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color as AndroidColor
import android.net.Uri
import android.os.SystemClock
import android.provider.ContactsContract
import android.view.ViewGroup
import android.view.WindowManager
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.EncodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeWriter
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.ffi.AvatarUpload
import org.skyrod.subverse.ffi.ContactProvenance
import org.skyrod.subverse.ffi.IntroFieldChoice
import org.skyrod.subverse.ffi.IntroFieldConflict
import org.skyrod.subverse.ffi.IntroPolicy
import org.skyrod.subverse.ffi.OnboardingStage
import org.skyrod.subverse.ffi.OnboardingStatus
import org.skyrod.subverse.ffi.PairDeviceStage
import org.skyrod.subverse.ffi.ProfileFieldItem
import org.skyrod.subverse.ffi.ProfileFieldKind
import org.skyrod.subverse.ffi.QrIntroStage
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.UiKind

private enum class AndroidWelcomeMode {
    LANDING,
    ENTROPY,
    RESTORE,
    PAIR_DEVICE
}

@Composable
fun GettingStartedScreen(
    node: SubverseNode,
    status: OnboardingStatus,
    pairStage: PairDeviceStage = PairDeviceStage.Idle,
    defaultDeviceName: String,
    onCompleted: () -> Unit,
    onStatusRefresh: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var mode by remember { mutableStateOf(AndroidWelcomeMode.LANDING) }
    var liveStatus by remember(status) { mutableStateOf(status) }
    var errorMsg by remember { mutableStateOf<String?>(null) }

    // Backup quiz state
    var backupQuizStep by remember { mutableStateOf(false) }
    var backupQuizFailed by remember { mutableStateOf(false) }
    var acceptLostKeyRisk by remember { mutableStateOf(false) }
    var quizWordA by remember { mutableStateOf("") }
    var quizWordB by remember { mutableStateOf("") }

    // Restore state
    var restorePhrase by remember { mutableStateOf(TextFieldValue("")) }
    var restorePassphrase by remember { mutableStateOf("") }
    var wordSuggestions by remember { mutableStateOf<List<String>>(emptyList()) }

    // Entropy pad state
    var keyMashText by remember { mutableStateOf("") }
    val trailPoints = remember { mutableStateListOf<Offset>() }

    // Profile setup state
    var displayName by remember { mutableStateOf(defaultDeviceName) }
    var bio by remember { mutableStateOf("") }
    val profileFields = remember {
        mutableStateListOf(
            ProfileFieldItem(ProfileFieldKind.PHONE, "Phone", "", false),
            ProfileFieldItem(ProfileFieldKind.EMAIL, "Email", "", false),
            ProfileFieldItem(ProfileFieldKind.ORGANIZATION, "Organization", "", false)
        )
    }
    var avatarUpload by remember { mutableStateOf<AvatarUpload?>(null) }

    // Prevent screenshots / screen recordings while 12-word recovery phrase is displayed!
    val isShowingWords = liveStatus.stage is OnboardingStage.AwaitingBackup
    DisposableEffect(isShowingWords) {
        val window = (context as? Activity)?.window
        if (isShowingWords) {
            window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
        onDispose {
            window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
        }
    }

    val photoPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickVisualMedia()
    ) { uri: Uri? ->
        if (uri != null) {
            scope.launch(Dispatchers.IO) {
                val upload = decodeAvatarFromUri(context, uri)
                withContext(Dispatchers.Main) {
                    if (upload != null) {
                        avatarUpload = upload
                        errorMsg = null
                    } else {
                        errorMsg = "Could not decode selected profile photo."
                    }
                }
            }
        }
    }

    val contactPickerLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickContact()
    ) { contactUri: Uri? ->
        if (contactUri != null) {
            scope.launch(Dispatchers.IO) {
                val vcf = readVcardFromPickedContact(context, contactUri)
                if (!vcf.isNullOrBlank()) {
                    val draft = node.parseVcardForProfile(vcf)
                    withContext(Dispatchers.Main) {
                        if (draft.displayName.isNotBlank()) displayName = draft.displayName
                        if (draft.bio.isNotBlank()) bio = draft.bio
                        if (draft.fields.isNotEmpty()) {
                            profileFields.clear()
                            profileFields.addAll(draft.fields)
                        }
                        errorMsg = null
                    }
                } else {
                    withContext(Dispatchers.Main) {
                        errorMsg = "Could not read vCard fields from selected contact."
                    }
                }
            }
        }
    }

    val contactsPermissionLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            scope.launch(Dispatchers.IO) {
                val myProfileVcf = readAndroidMyProfileVcard(context)
                if (!myProfileVcf.isNullOrBlank()) {
                    val draft = node.parseVcardForProfile(myProfileVcf)
                    withContext(Dispatchers.Main) {
                        if (draft.displayName.isNotBlank()) displayName = draft.displayName
                        if (draft.bio.isNotBlank()) bio = draft.bio
                        if (draft.fields.isNotEmpty()) {
                            profileFields.clear()
                            profileFields.addAll(draft.fields)
                        }
                        errorMsg = null
                    }
                } else {
                    withContext(Dispatchers.Main) {
                        contactPickerLauncher.launch(null)
                    }
                }
            }
        } else {
            errorMsg = "Contacts permission declined — you can enter profile fields manually."
        }
    }

    Scaffold(
        modifier = Modifier
            .fillMaxSize()
            .imePadding()
    ) { padding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 18.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp)
        ) {
            when (val st = liveStatus.stage) {
                is OnboardingStage.Unprovisioned -> {
                    when (mode) {
                        AndroidWelcomeMode.LANDING -> {
                            Text(
                                text = "Welcome to Subverse",
                                style = MaterialTheme.typography.headlineSmall,
                                fontWeight = FontWeight.Bold
                            )
                            Text(
                                text = "Own your cryptographic identity, social trust graph, and encrypted Vault. No central servers or accounts.",
                                style = MaterialTheme.typography.bodyMedium,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            Spacer(modifier = Modifier.height(6.dp))
                            Button(
                                onClick = {
                                    errorMsg = null
                                    mode = AndroidWelcomeMode.ENTROPY
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text("✨ Create New Subverse Identity")
                            }
                            OutlinedButton(
                                onClick = {
                                    errorMsg = null
                                    mode = AndroidWelcomeMode.RESTORE
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text("🔑 Restore from 12-Word Phrase")
                            }
                            OutlinedButton(
                                onClick = {
                                    errorMsg = null
                                    mode = AndroidWelcomeMode.PAIR_DEVICE
                                    scope.launch(Dispatchers.IO) {
                                        node.startPairNewDevice()
                                        withContext(Dispatchers.Main) {
                                            onStatusRefresh()
                                        }
                                    }
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text("📱 Pair with Existing Device")
                            }
                        }

                        AndroidWelcomeMode.ENTROPY -> {
                            val collected = liveStatus.entropyEvents.toInt()
                            val target = liveStatus.entropyTarget.toInt().coerceAtLeast(1)
                            val progress = (collected.toFloat() / target.toFloat()).coerceIn(0f, 1f)
                            val accent = MaterialTheme.colorScheme.primary

                            Text(
                                text = "Step 1 of 3 · Gather True Randomness",
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.Bold
                            )
                            Text(
                                text = "Swirl your finger randomly across the pad below or type random characters. Your touch timing jitter is mixed via HKDF-SHA256 with Android SecureRandom & Linux getrandom.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )

                            Surface(
                                shape = RoundedCornerShape(16.dp),
                                border = BorderStroke(1.5.dp, accent.copy(alpha = 0.6f)),
                                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .height(170.dp)
                                    .pointerInput(Unit) {
                                        detectDragGestures { change, _ ->
                                            val pos = change.position
                                            val ns = SystemClock.elapsedRealtimeNanos().toULong()
                                            if (trailPoints.size > 48) trailPoints.removeAt(0)
                                            trailPoints.add(pos)
                                            val buf = ByteBuffer.allocate(8)
                                                .putFloat(pos.x)
                                                .putFloat(pos.y)
                                                .array()
                                            scope.launch(Dispatchers.IO) {
                                                val next = node.recordUserEntropy(buf, ns)
                                                withContext(Dispatchers.Main) {
                                                    liveStatus = next
                                                }
                                            }
                                        }
                                    }
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Canvas(modifier = Modifier.fillMaxSize()) {
                                        trailPoints.forEach { pt ->
                                            drawCircle(
                                                color = accent.copy(alpha = 0.45f),
                                                radius = 8f,
                                                center = pt
                                            )
                                        }
                                    }
                                    Text(
                                        text = "🎲 Swirl Finger Here ($collected / $target)",
                                        style = MaterialTheme.typography.labelLarge,
                                        fontFamily = FontFamily.Monospace
                                    )
                                }
                            }

                            LinearProgressIndicator(
                                progress = { progress },
                                modifier = Modifier.fillMaxWidth()
                            )

                            OutlinedTextField(
                                value = keyMashText,
                                onValueChange = { next ->
                                    keyMashText = next
                                    val ns = SystemClock.elapsedRealtimeNanos().toULong()
                                    scope.launch(Dispatchers.IO) {
                                        val updated = node.recordUserEntropy(
                                            next.toByteArray(Charsets.UTF_8),
                                            ns
                                        )
                                        withContext(Dispatchers.Main) {
                                            liveStatus = updated
                                        }
                                    }
                                },
                                label = { Text("Or mash random keystrokes here") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )

                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                TextButton(onClick = { mode = AndroidWelcomeMode.LANDING }) {
                                    Text("← Back")
                                }
                                Button(
                                    enabled = liveStatus.entropyReady,
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            val out = node.generateOnboardingSeed()
                                            val next = node.onboardingStatus()
                                            withContext(Dispatchers.Main) {
                                                liveStatus = next
                                                if (out.ok) {
                                                    errorMsg = null
                                                    backupQuizStep = false
                                                    backupQuizFailed = false
                                                    acceptLostKeyRisk = false
                                                    quizWordA = ""
                                                    quizWordB = ""
                                                    onStatusRefresh()
                                                } else {
                                                    errorMsg = out.errorMessage
                                                }
                                            }
                                        }
                                    }
                                ) {
                                    Text("Generate 12-Word Key →")
                                }
                            }
                        }

                        AndroidWelcomeMode.RESTORE -> {
                            Text(
                                text = "Restore 12-Word Recovery Phrase",
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.Bold
                            )
                            Text(
                                text = "Enter your 12 BIP-39 words separated by spaces. A delegated hot key will be signed for this phone and the root key immediately wiped.",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            OutlinedTextField(
                                value = restorePhrase,
                                onValueChange = { v ->
                                    restorePhrase = v
                                    val raw = v.text
                                    val trailing = if (raw.endsWith(' ')) "" else raw.trim().substringAfterLast(' ')
                                    scope.launch(Dispatchers.IO) {
                                        val sugg = if (trailing.isBlank()) {
                                            emptyList()
                                        } else {
                                            node.suggestMnemonicWords(trailing, 6u)
                                        }
                                        withContext(Dispatchers.Main) {
                                            wordSuggestions = sugg
                                        }
                                    }
                                },
                                label = { Text("12-Word Phrase") },
                                textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = FontFamily.Monospace),
                                modifier = Modifier.fillMaxWidth()
                            )
                            if (wordSuggestions.isNotEmpty()) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .horizontalScroll(rememberScrollState()),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp)
                                ) {
                                    wordSuggestions.forEach { word ->
                                        FilterChip(
                                            selected = false,
                                            onClick = {
                                                val raw = restorePhrase.text
                                                val parts = raw.trim().split(Regex("\\s+")).filter { it.isNotEmpty() }.toMutableList()
                                                if (parts.isNotEmpty() && !raw.endsWith(' ')) {
                                                    parts.removeAt(parts.lastIndex)
                                                }
                                                parts.add(word)
                                                val updated = parts.joinToString(" ") + " "
                                                restorePhrase = TextFieldValue(
                                                    text = updated,
                                                    selection = TextRange(updated.length)
                                                )
                                                wordSuggestions = emptyList()
                                            },
                                            label = { Text(word, fontFamily = FontFamily.Monospace) }
                                        )
                                    }
                                }
                            }
                            OutlinedTextField(
                                value = restorePassphrase,
                                onValueChange = { restorePassphrase = it },
                                label = { Text("Optional BIP-39 Passphrase") },
                                singleLine = true,
                                modifier = Modifier.fillMaxWidth()
                            )
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                TextButton(onClick = { mode = AndroidWelcomeMode.LANDING }) {
                                    Text("← Back")
                                }
                                Button(
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            val out = node.restoreFromMnemonic(restorePhrase.text, restorePassphrase)
                                            val next = node.onboardingStatus()
                                            withContext(Dispatchers.Main) {
                                                liveStatus = next
                                                if (out.ok) {
                                                    restorePhrase = TextFieldValue("")
                                                    restorePassphrase = ""
                                                    errorMsg = null
                                                    onStatusRefresh()
                                                    if (next.stage is OnboardingStage.Ready) {
                                                        onCompleted()
                                                    }
                                                } else {
                                                    errorMsg = out.errorMessage
                                                }
                                            }
                                        }
                                    }
                                ) {
                                    Text("Restore Identity →")
                                }
                            }
                        }

                        AndroidWelcomeMode.PAIR_DEVICE -> {
                            Text(
                                text = "Pair with Existing Subverse Device",
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.Bold
                            )
                            when (pairStage) {
                                is PairDeviceStage.WaitingForExistingDevice -> {
                                    val qrBmp = rememberQrCodeBitmap(pairStage.qrPayload)
                                    Text(
                                        text = "Scan this QR code from your already signed-in Subverse device (no paper recovery phrase needed).",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant
                                    )
                                    if (qrBmp != null) {
                                        Surface(
                                            shape = RoundedCornerShape(14.dp),
                                            color = androidx.compose.ui.graphics.Color.White,
                                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                            modifier = Modifier
                                                .size(210.dp)
                                                .align(Alignment.CenterHorizontally)
                                        ) {
                                            Image(
                                                bitmap = qrBmp,
                                                contentDescription = "Subverse Device Pair QR",
                                                modifier = Modifier
                                                    .fillMaxSize()
                                                    .padding(8.dp)
                                            )
                                        }
                                    }
                                    TextButton(
                                        onClick = {
                                            val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                            cb.setPrimaryClip(ClipData.newPlainText("Subverse Pair URI", pairStage.qrPayload))
                                        },
                                        modifier = Modifier.align(Alignment.CenterHorizontally)
                                    ) {
                                        Text("Copy Pairing URI")
                                    }
                                }

                                is PairDeviceStage.Confirming -> {
                                    Text(
                                        text = "Verify this code matches ${pairStage.peerDeviceName} and tap Approve on that device:",
                                        style = MaterialTheme.typography.bodyMedium
                                    )
                                    Surface(
                                        shape = RoundedCornerShape(12.dp),
                                        color = MaterialTheme.colorScheme.secondaryContainer,
                                        modifier = Modifier.fillMaxWidth()
                                    ) {
                                        Row(
                                            modifier = Modifier.padding(14.dp),
                                            horizontalArrangement = Arrangement.SpaceEvenly,
                                            verticalAlignment = Alignment.CenterVertically
                                        ) {
                                            Text(pairStage.sasEmoji, style = MaterialTheme.typography.headlineMedium)
                                            Spacer(modifier = Modifier.width(12.dp))
                                            SelectionContainer {
                                                Text(
                                                    text = "SAS: ${pairStage.sasCode}",
                                                    style = MaterialTheme.typography.titleLarge,
                                                    fontFamily = FontFamily.Monospace,
                                                    fontWeight = FontWeight.Bold
                                                )
                                            }
                                        }
                                    }
                                }

                                is PairDeviceStage.Failed -> {
                                    SelectionContainer {
                                        Text(
                                            text = pairStage.message,
                                            color = MaterialTheme.colorScheme.error,
                                            style = MaterialTheme.typography.bodyMedium
                                        )
                                    }
                                }

                                else -> {
                                    Text(
                                        text = "⏳ Starting secure device pairing session…",
                                        style = MaterialTheme.typography.bodyMedium
                                    )
                                }
                            }
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween
                            ) {
                                TextButton(
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            node.cancelDevicePairing()
                                            withContext(Dispatchers.Main) {
                                                mode = AndroidWelcomeMode.LANDING
                                                onStatusRefresh()
                                            }
                                        }
                                    }
                                ) {
                                    Text("← Back")
                                }
                                OutlinedButton(
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            node.startPairNewDevice()
                                            withContext(Dispatchers.Main) { onStatusRefresh() }
                                        }
                                    }
                                ) {
                                    Text("↻ New QR")
                                }
                            }
                        }
                    }
                }

                is OnboardingStage.AwaitingBackup -> {
                    if (!backupQuizStep) {
                        Text(
                            text = "Step 2 of 3 · Back Up Your 12 Words",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.Bold
                        )
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.errorContainer,
                            contentColor = MaterialTheme.colorScheme.onErrorContainer,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text(
                                text = "⚠️ Write these 12 words on a physical piece of paper in exact order. They are the keys to your Subverse kingdom and all your data. Screenshots are disabled — on the next screen these words will be hidden to test your backup, and your master root key is permanently wiped from this phone.",
                                style = MaterialTheme.typography.bodySmall,
                                modifier = Modifier.padding(12.dp)
                            )
                        }

                        st.words.chunked(2).forEachIndexed { rowIdx, pair ->
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                pair.forEachIndexed { colIdx, w ->
                                    val idxNum = rowIdx * 2 + colIdx + 1
                                    Surface(
                                        shape = RoundedCornerShape(10.dp),
                                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.55f),
                                        modifier = Modifier.weight(1f)
                                    ) {
                                        Text(
                                            text = "${idxNum.toString().padStart(2, ' ')}. $w",
                                            fontFamily = FontFamily.Monospace,
                                            fontWeight = FontWeight.SemiBold,
                                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp)
                                        )
                                    }
                                }
                            }
                        }

                        Button(
                            onClick = {
                                backupQuizStep = true
                                backupQuizFailed = false
                                acceptLostKeyRisk = false
                                quizWordA = ""
                                quizWordB = ""
                                errorMsg = null
                            },
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text("OK, I've Written Them Down →")
                        }
                    } else {
                        Text(
                            text = "Step 2 of 3 · Verify Your Paper Backup",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.Bold
                        )
                        Text(
                            text = "Your 12 words are hidden. Enter these two words from your written backup:",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(8.dp)
                        ) {
                            OutlinedTextField(
                                value = quizWordA,
                                onValueChange = { quizWordA = it },
                                label = { Text("Word #${st.quizIndexA.toInt() + 1}") },
                                singleLine = true,
                                modifier = Modifier.weight(1f)
                            )
                            OutlinedTextField(
                                value = quizWordB,
                                onValueChange = { quizWordB = it },
                                label = { Text("Word #${st.quizIndexB.toInt() + 1}") },
                                singleLine = true,
                                modifier = Modifier.weight(1f)
                            )
                        }
                        Button(
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    val out = node.confirmSeedBackup(quizWordA, quizWordB)
                                    val next = node.onboardingStatus()
                                    withContext(Dispatchers.Main) {
                                        liveStatus = next
                                        if (out.ok) {
                                            quizWordA = ""
                                            quizWordB = ""
                                            backupQuizStep = false
                                            backupQuizFailed = false
                                            acceptLostKeyRisk = false
                                            errorMsg = null
                                            onStatusRefresh()
                                        } else {
                                            backupQuizFailed = true
                                            errorMsg = out.errorMessage
                                        }
                                    }
                                }
                            },
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text("Verify Backup & Wipe Root Key →")
                        }
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            OutlinedButton(
                                onClick = {
                                    backupQuizStep = false
                                    backupQuizFailed = false
                                    acceptLostKeyRisk = false
                                    errorMsg = null
                                }
                            ) {
                                Text("← Go Back & View 12 Words")
                            }
                            if (!backupQuizFailed) {
                                TextButton(onClick = { backupQuizFailed = true }) {
                                    Text("Didn't write them down?")
                                }
                            }
                        }
                        if (backupQuizFailed) {
                            Surface(
                                shape = RoundedCornerShape(12.dp),
                                color = MaterialTheme.colorScheme.errorContainer,
                                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Column(
                                    modifier = Modifier.padding(12.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Text(
                                        text = "⚠️ If you didn't write down all 12 words, losing, wiping, or breaking this phone means permanently losing your Subverse identity and encrypted data and starting over from scratch.",
                                        style = MaterialTheme.typography.bodySmall
                                    )
                                    OutlinedButton(
                                        onClick = {
                                            backupQuizStep = false
                                            backupQuizFailed = false
                                            acceptLostKeyRisk = false
                                            errorMsg = null
                                        },
                                        modifier = Modifier.fillMaxWidth()
                                    ) {
                                        Text("← Go Back & View 12 Words")
                                    }
                                    Row(
                                        verticalAlignment = Alignment.CenterVertically,
                                        modifier = Modifier.fillMaxWidth()
                                    ) {
                                        Checkbox(
                                            checked = acceptLostKeyRisk,
                                            onCheckedChange = { acceptLostKeyRisk = it }
                                        )
                                        Text(
                                            text = "I accept that losing my keys means starting over",
                                            style = MaterialTheme.typography.bodySmall
                                        )
                                    }
                                    Button(
                                        enabled = acceptLostKeyRisk,
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                val out = node.skipSeedBackupAcceptingRisk()
                                                val next = node.onboardingStatus()
                                                withContext(Dispatchers.Main) {
                                                    liveStatus = next
                                                    if (out.ok) {
                                                        quizWordA = ""
                                                        quizWordB = ""
                                                        backupQuizStep = false
                                                        backupQuizFailed = false
                                                        acceptLostKeyRisk = false
                                                        errorMsg = null
                                                        onStatusRefresh()
                                                    } else {
                                                        errorMsg = out.errorMessage
                                                    }
                                                }
                                            }
                                        },
                                        modifier = Modifier.fillMaxWidth()
                                    ) {
                                        Text("Continue Without Backup →")
                                    }
                                }
                            }
                        }
                    }
                }

                is OnboardingStage.AwaitingProfile -> {
                    val avatarBmp = rememberDecodedBitmap(avatarUpload?.bytes)

                    Text(
                        text = "Step 3 of 3 · Public Profile Stream",
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.Bold
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        VisualHashBadge(
                            rootId = st.rootAddress,
                            label = "Root Identity",
                            size = 40.dp
                        )
                        Text(
                            text = "Your Identity Badge · Tap to copy, hold to inspect",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    Text(
                        text = "Uncheck any contact fields you do NOT want published on your public profile stream.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )

                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        if (avatarBmp != null) {
                            Image(
                                bitmap = avatarBmp,
                                contentDescription = "Avatar",
                                contentScale = ContentScale.Crop,
                                modifier = Modifier
                                    .size(56.dp)
                                    .clip(CircleShape)
                            )
                        }
                        OutlinedButton(
                            onClick = {
                                photoPickerLauncher.launch(
                                    PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly)
                                )
                            }
                        ) {
                            Text("📷 Photo")
                        }
                        OutlinedButton(
                            onClick = {
                                val granted = ContextCompat.checkSelfPermission(
                                    context,
                                    Manifest.permission.READ_CONTACTS
                                ) == PackageManager.PERMISSION_GRANTED
                                if (granted) {
                                    contactPickerLauncher.launch(null)
                                } else {
                                    contactsPermissionLauncher.launch(Manifest.permission.READ_CONTACTS)
                                }
                            }
                        ) {
                            Text("📇 Import Contact")
                        }
                    }

                    OutlinedTextField(
                        value = displayName,
                        onValueChange = { displayName = it },
                        label = { Text("Display Name (Public)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    OutlinedTextField(
                        value = bio,
                        onValueChange = { bio = it },
                        label = { Text("Bio / Note (Optional, Public)") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )

                    profileFields.forEachIndexed { idx, field ->
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            OutlinedTextField(
                                value = field.value,
                                onValueChange = { nextVal ->
                                    profileFields[idx] = field.copy(value = nextVal)
                                },
                                label = { Text("${field.label} (${if (field.publishPublic) "Public" else "Private"})") },
                                singleLine = true,
                                modifier = Modifier.weight(1f)
                            )
                            Column(horizontalAlignment = Alignment.CenterHorizontally) {
                                Checkbox(
                                    checked = field.publishPublic,
                                    onCheckedChange = { pub ->
                                        profileFields[idx] = field.copy(publishPublic = pub)
                                    }
                                )
                                Text("Public", style = MaterialTheme.typography.labelSmall)
                            }
                        }
                    }

                    HorizontalDivider()

                    Button(
                        onClick = {
                            scope.launch(Dispatchers.IO) {
                                val out = node.completeProfileSetup(
                                    displayName,
                                    bio,
                                    profileFields.toList(),
                                    avatarUpload,
                                    null
                                )
                                val next = node.onboardingStatus()
                                withContext(Dispatchers.Main) {
                                    liveStatus = next
                                    if (out.ok) {
                                        errorMsg = null
                                        onStatusRefresh()
                                        onCompleted()
                                    } else {
                                        errorMsg = out.errorMessage
                                    }
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text("Finish & Seal Public Profile →")
                    }
                }

                is OnboardingStage.Ready -> {
                    LaunchedEffect(Unit) { onCompleted() }
                }
            }

            if (!errorMsg.isNullOrBlank()) {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    modifier = Modifier.fillMaxWidth()
                ) {
                    SelectionContainer {
                        Text(
                            text = errorMsg!!,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(10.dp)
                        )
                    }
                }
            }
        }
    }
}

@Composable
fun IntroPolicySelector(
    policy: IntroPolicy,
    onPolicyChange: (IntroPolicy) -> Unit,
    compact: Boolean = false
) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
        Row(horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            listOf(
                IntroPolicy.OFF to "Off",
                IntroPolicy.ASK to "Ask",
                IntroPolicy.AUTO to "Auto"
            ).forEach { (option, label) ->
                FilterChip(
                    selected = policy == option,
                    onClick = { onPolicyChange(option) },
                    label = { Text(label) }
                )
            }
        }
        if (!compact) {
            Text(
                text = when (policy) {
                    IntroPolicy.OFF -> "Block incoming introductions from this contact"
                    IntroPolicy.ASK -> "Ask before adding introduced contacts"
                    IntroPolicy.AUTO -> "Automatically add introduced contacts (Off transitively)"
                },
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun QrIntroduceSheet(
    node: SubverseNode,
    qrStage: QrIntroStage,
    onDismiss: () -> Unit,
    onConfirmedWeave: (String?) -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var hasCameraPerm by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    val cameraPermLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted ->
        hasCameraPerm = granted
    }

    var manualQrInput by remember { mutableStateOf("") }
    var localName by remember { mutableStateOf("") }
    var introPolicy by remember { mutableStateOf(IntroPolicy.ASK) } // Default Ask for in-person QR!
    var errorMsg by remember { mutableStateOf<String?>(null) }

    LaunchedEffect(qrStage) {
        if (qrStage is QrIntroStage.Confirming) {
            localName = qrStage.peerDisplayName
            introPolicy = IntroPolicy.ASK
        } else if (qrStage is QrIntroStage.Completed) {
            onConfirmedWeave(qrStage.weaveId)
        }
    }

    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalAlignment = Alignment.CenterHorizontally
        ) {
            Text(
                text = "🤝 In-Person Introduction",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )

            when (qrStage) {
                is QrIntroStage.WaitingForScan -> {
                    val qrBmp = rememberQrCodeBitmap(qrStage.qrPayload)
                    Text(
                        text = "Show your QR code OR scan theirs below — only ONE scan is needed!",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    if (qrBmp != null) {
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = androidx.compose.ui.graphics.Color.White,
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.size(190.dp)
                        ) {
                            Image(
                                bitmap = qrBmp,
                                contentDescription = "Subverse Intro QR",
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(8.dp)
                            )
                        }
                    }
                    TextButton(
                        onClick = {
                            val cb = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                            cb.setPrimaryClip(ClipData.newPlainText("Subverse Intro", qrStage.qrPayload))
                        }
                    ) {
                        Text("Copy Intro URI")
                    }

                    HorizontalDivider()

                    if (hasCameraPerm) {
                        Text(
                            text = "Aim camera at peer's QR code:",
                            style = MaterialTheme.typography.labelMedium
                        )
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(230.dp)
                                .clip(RoundedCornerShape(14.dp))
                                .background(androidx.compose.ui.graphics.Color.Black)
                        ) {
                            CameraXQrScannerView(
                                onQrDetected = { raw, resetScan ->
                                    scope.launch(Dispatchers.IO) {
                                        val res = node.submitScannedQr(raw)
                                        if (!res.ok) {
                                            withContext(Dispatchers.Main) {
                                                errorMsg = res.errorMessage
                                            }
                                            delay(1500)
                                            resetScan()
                                        }
                                    }
                                }
                            )
                            Canvas(modifier = Modifier.fillMaxSize()) {
                                val frameSize = minOf(size.width, size.height) * 0.62f
                                val left = (size.width - frameSize) / 2f
                                val top = (size.height - frameSize) / 2f
                                val right = left + frameSize
                                val bottom = top + frameSize
                                val corner = frameSize * 0.18f
                                val stroke = 3.dp.toPx()
                                val c = androidx.compose.ui.graphics.Color.White.copy(alpha = 0.85f)
                                // Top-left corner
                                drawLine(c, Offset(left, top), Offset(left + corner, top), stroke, StrokeCap.Round)
                                drawLine(c, Offset(left, top), Offset(left, top + corner), stroke, StrokeCap.Round)
                                // Top-right corner
                                drawLine(c, Offset(right - corner, top), Offset(right, top), stroke, StrokeCap.Round)
                                drawLine(c, Offset(right, top), Offset(right, top + corner), stroke, StrokeCap.Round)
                                // Bottom-left corner
                                drawLine(c, Offset(left, bottom), Offset(left + corner, bottom), stroke, StrokeCap.Round)
                                drawLine(c, Offset(left, bottom - corner), Offset(left, bottom), stroke, StrokeCap.Round)
                                // Bottom-right corner
                                drawLine(c, Offset(right - corner, bottom), Offset(right, bottom), stroke, StrokeCap.Round)
                                drawLine(c, Offset(right, bottom - corner), Offset(right, bottom), stroke, StrokeCap.Round)
                            }
                        }
                    } else {
                        OutlinedButton(
                            onClick = { cameraPermLauncher.launch(Manifest.permission.CAMERA) }
                        ) {
                            Text("📷 Enable Camera to Scan QR")
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        OutlinedTextField(
                            value = manualQrInput,
                            onValueChange = { manualQrInput = it },
                            label = { Text("Or paste subverse:intro2:…") },
                            singleLine = true,
                            modifier = Modifier.weight(1f)
                        )
                        Button(
                            enabled = manualQrInput.isNotBlank(),
                            onClick = {
                                val raw = manualQrInput.trim()
                                scope.launch(Dispatchers.IO) {
                                    val res = node.submitScannedQr(raw)
                                    withContext(Dispatchers.Main) {
                                        if (!res.ok) errorMsg = res.errorMessage
                                    }
                                }
                            }
                        ) {
                            Text("Go")
                        }
                    }
                }

                is QrIntroStage.Connecting -> {
                    Text(
                        text = "⏳ Verifying single-use QR secret & delegated signature…",
                        style = MaterialTheme.typography.bodyMedium
                    )
                }

                is QrIntroStage.Confirming -> {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Row(
                            modifier = Modifier.padding(14.dp),
                            horizontalArrangement = Arrangement.SpaceEvenly,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(qrStage.sasEmoji, style = MaterialTheme.typography.headlineMedium)
                            Spacer(modifier = Modifier.width(12.dp))
                            SelectionContainer {
                                Text(
                                    text = "SAS: ${qrStage.sasCode}",
                                    style = MaterialTheme.typography.titleLarge,
                                    fontFamily = FontFamily.Monospace,
                                    fontWeight = FontWeight.Bold
                                )
                            }
                        }
                    }
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        VisualHashBadge(
                            rootId = qrStage.peerAddress,
                            label = "Peer Root ID",
                            size = 40.dp
                        )
                        Text(
                            text = "Peer Identity · Tap to copy, hold to inspect",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    OutlinedTextField(
                        value = localName,
                        onValueChange = { localName = it },
                        label = { Text("Local Name") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    Column(
                        modifier = Modifier.fillMaxWidth(),
                        verticalArrangement = Arrangement.spacedBy(4.dp)
                    ) {
                        Text(
                            text = "Allow this person to introduce me to others",
                            style = MaterialTheme.typography.bodyMedium
                        )
                        IntroPolicySelector(
                            policy = introPolicy,
                            onPolicyChange = { introPolicy = it }
                        )
                    }
                    Button(
                        onClick = {
                            scope.launch(Dispatchers.IO) {
                                val out = node.confirmQrIntroduction(
                                    qrStage.sessionId,
                                    localName,
                                    introPolicy
                                )
                                withContext(Dispatchers.Main) {
                                    if (out.ok) {
                                        onConfirmedWeave(null)
                                    } else {
                                        errorMsg = out.errorMessage
                                    }
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text("✓ Confirm & Add to Trust Graph")
                    }
                }

                is QrIntroStage.Failed -> {
                    SelectionContainer {
                        Text(
                            text = qrStage.message,
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodyMedium
                        )
                    }
                }

                else -> {
                    Text("Preparing QR session…", style = MaterialTheme.typography.bodySmall)
                }
            }

            if (!errorMsg.isNullOrBlank()) {
                SelectionContainer {
                    Text(
                        text = errorMsg!!,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            }
            Spacer(modifier = Modifier.height(12.dp))
        }
    }
}

@Composable
fun OnlineIntroConfirmDialog(
    invite: UiKind.IntroInvite,
    onDismiss: () -> Unit,
    onConfirm: (localName: String, introPolicy: IntroPolicy) -> Unit
) {
    var localName by remember(invite.inviteId) { mutableStateOf(invite.subjectDisplayName) }
    var introPolicy by remember(invite.inviteId) { mutableStateOf(IntroPolicy.OFF) } // Default Off for online intros!

    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("Accept Introduction from ${invite.introducerName}") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp)
                ) {
                    VisualHashBadge(
                        rootId = invite.subjectAddress,
                        label = "Subject Root ID",
                        size = 36.dp
                    )
                    Text(
                        text = "Subject Identity · Tap to copy, hold to inspect",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                }
                invite.note?.takeIf { it.isNotBlank() }?.let { note ->
                    Surface(
                        shape = RoundedCornerShape(8.dp),
                        color = MaterialTheme.colorScheme.surfaceVariant,
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        SelectionContainer {
                            Text(
                                text = "\"$note\"",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp)
                            )
                        }
                    }
                }
                OutlinedTextField(
                    value = localName,
                    onValueChange = { localName = it },
                    label = { Text("Local Name") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(
                        text = "Allow to introduce me to others",
                        style = MaterialTheme.typography.bodySmall
                    )
                    IntroPolicySelector(
                        policy = introPolicy,
                        onPolicyChange = { introPolicy = it }
                    )
                }
            }
        },
        confirmButton = {
            Button(onClick = { onConfirm(localName, introPolicy) }) {
                Text("Add Contact")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) {
                Text("Cancel")
            }
        }
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun IntroduceContactsSheet(
    node: SubverseNode,
    contacts: List<ContactProvenance>,
    initialPartyAAddress: String?,
    onDismiss: () -> Unit,
    onSent: () -> Unit
) {
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var partyA by remember(initialPartyAAddress) { mutableStateOf(initialPartyAAddress) }
    var partyB by remember { mutableStateOf<String?>(null) }
    var note by remember { mutableStateOf("") }
    var sending by remember { mutableStateOf(false) }
    var errorMsg by remember { mutableStateOf<String?>(null) }
    var conflicts by remember { mutableStateOf<List<IntroFieldConflict>>(emptyList()) }
    var conflictChoices by remember { mutableStateOf<Map<Pair<String, String>, Boolean>>(emptyMap()) }
    var awaitingConflictChoice by remember { mutableStateOf(false) }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 20.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)
        ) {
            Text(
                text = "🔗 Introduce Two Contacts",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )

            if (contacts.size < 2) {
                Text(
                    text = "Add at least two trusted contacts first to introduce them.",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
            } else if (awaitingConflictChoice && conflicts.isNotEmpty()) {
                Text(
                    text = "Your local overlay differs from these public profile fields. Choose which values to share in this introduction (defaults to Public, even if blank):",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    conflicts.forEach { c ->
                        val key = c.partyAddress to c.fieldKey
                        val useOverlay = conflictChoices[key] ?: false
                        val pubDisplay = c.publicValue.ifBlank { "(blank)" }
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.45f),
                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Column(
                                modifier = Modifier.padding(10.dp),
                                verticalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                Text(
                                    text = "${c.partyLabel} · ${c.fieldLabel}",
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold
                                )
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    FilterChip(
                                        selected = !useOverlay,
                                        onClick = { conflictChoices = conflictChoices + (key to false) },
                                        label = { Text("Public: $pubDisplay") }
                                    )
                                    FilterChip(
                                        selected = useOverlay,
                                        onClick = { conflictChoices = conflictChoices + (key to true) },
                                        label = { Text("My Overlay: ${c.overlayValue}") }
                                    )
                                }
                            }
                        }
                    }
                }
                errorMsg?.let { err ->
                    SelectionContainer {
                        Text(
                            text = err,
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall
                        )
                    }
                }
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    OutlinedButton(
                        enabled = !sending,
                        onClick = {
                            awaitingConflictChoice = false
                            conflicts = emptyList()
                            conflictChoices = emptyMap()
                            errorMsg = null
                        },
                        modifier = Modifier.weight(1f)
                    ) {
                        Text("← Back")
                    }
                    Button(
                        enabled = !sending,
                        onClick = {
                            val a = partyA ?: return@Button
                            val b = partyB ?: return@Button
                            sending = true
                            val noteArg = note.trim().ifEmpty { null }
                            val choiceList = conflictChoices.map { (k, useOv) ->
                                IntroFieldChoice(
                                    partyAddress = k.first,
                                    fieldKey = k.second,
                                    useOverlay = useOv
                                )
                            }
                            scope.launch(Dispatchers.IO) {
                                val res = node.introduceContactsWithChoices(a, b, noteArg, choiceList)
                                withContext(Dispatchers.Main) {
                                    sending = false
                                    if (res.ok) {
                                        onSent()
                                    } else {
                                        errorMsg = res.errorMessage ?: "Failed to send introduction."
                                    }
                                }
                            }
                        },
                        modifier = Modifier.weight(1.4f)
                    ) {
                        Text(if (sending) "Sending…" else "🔗 Confirm & Send")
                    }
                }
            } else {
                Text(
                    text = "First Contact",
                    style = MaterialTheme.typography.labelLarge
                )
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    contacts.forEach { c ->
                        val isSelected = partyA == c.address
                        val isOther = partyB == c.address
                        val label = c.localName.ifBlank { c.displayName }
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(
                                1.dp,
                                if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
                            ),
                            color = if (isSelected) {
                                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.4f)
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable(enabled = !isOther) {
                                    partyA = c.address
                                    errorMsg = null
                                }
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                VisualHashBadge(rootId = c.address, label = label, size = 28.dp)
                                Text(
                                    text = label,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = if (isOther) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.weight(1f)
                                )
                                if (isSelected) {
                                    Text(
                                        text = "✓ Selected",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.primary
                                    )
                                }
                            }
                        }
                    }
                }

                Text(
                    text = "Second Contact",
                    style = MaterialTheme.typography.labelLarge
                )
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    contacts.forEach { c ->
                        val isSelected = partyB == c.address
                        val isOther = partyA == c.address
                        val label = c.localName.ifBlank { c.displayName }
                        Surface(
                            shape = RoundedCornerShape(10.dp),
                            border = BorderStroke(
                                1.dp,
                                if (isSelected) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.outlineVariant
                            ),
                            color = if (isSelected) {
                                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.4f)
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable(enabled = !isOther) {
                                    partyB = c.address
                                    errorMsg = null
                                }
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(10.dp)
                            ) {
                                VisualHashBadge(rootId = c.address, label = label, size = 28.dp)
                                Text(
                                    text = label,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = if (isOther) MaterialTheme.colorScheme.onSurfaceVariant else MaterialTheme.colorScheme.onSurface,
                                    modifier = Modifier.weight(1f)
                                )
                                if (isSelected) {
                                    Text(
                                        text = "✓ Selected",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.primary
                                    )
                                }
                            }
                        }
                    }
                }

                OutlinedTextField(
                    value = note,
                    onValueChange = { note = it },
                    label = { Text("Optional note (e.g. how they know each other)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth()
                )

                errorMsg?.let { err ->
                    SelectionContainer {
                        Text(
                            text = err,
                            color = MaterialTheme.colorScheme.error,
                            style = MaterialTheme.typography.bodySmall
                        )
                    }
                }

                val canSend = partyA != null && partyB != null && partyA != partyB && !sending
                Button(
                    enabled = canSend,
                    onClick = {
                        val a = partyA ?: return@Button
                        val b = partyB ?: return@Button
                        sending = true
                        val noteArg = note.trim().ifEmpty { null }
                        scope.launch(Dispatchers.IO) {
                            val check = node.checkIntroConflicts(a, b)
                            if (check.conflicts.isNotEmpty()) {
                                withContext(Dispatchers.Main) {
                                    sending = false
                                    conflicts = check.conflicts
                                    conflictChoices = check.conflicts.associate {
                                        (it.partyAddress to it.fieldKey) to false
                                    }
                                    awaitingConflictChoice = true
                                    errorMsg = null
                                }
                            } else {
                                val res = node.introduceContactsWithChoices(a, b, noteArg, emptyList())
                                withContext(Dispatchers.Main) {
                                    sending = false
                                    if (res.ok) {
                                        onSent()
                                    } else {
                                        errorMsg = res.errorMessage ?: "Failed to send introduction."
                                    }
                                }
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text(if (sending) "Sending…" else "🔗 Send Introductions")
                }
            }
            Spacer(modifier = Modifier.height(12.dp))
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun LinkNewDeviceSheet(
    node: SubverseNode,
    pairStage: PairDeviceStage,
    onDismiss: () -> Unit,
    onPaired: () -> Unit
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

    var manualUri by remember { mutableStateOf("") }
    var errorMsg by remember { mutableStateOf<String?>(null) }
    var hasCameraPerm by remember {
        mutableStateOf(
            ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) ==
                PackageManager.PERMISSION_GRANTED
        )
    }
    val cameraPermLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission()
    ) { granted -> hasCameraPerm = granted }

    LaunchedEffect(pairStage) {
        if (pairStage is PairDeviceStage.Completed) {
            onPaired()
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = sheetState
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .imePadding()
                .padding(horizontal = 20.dp, vertical = 12.dp)
                .verticalScroll(rememberScrollState()),
            verticalArrangement = Arrangement.spacedBy(12.dp),
            horizontalAlignment = Alignment.CenterHorizontally
        ) {
            Text(
                text = "🔗 Link New Device",
                style = MaterialTheme.typography.titleMedium,
                fontWeight = FontWeight.Bold
            )

            when (pairStage) {
                is PairDeviceStage.Confirming -> {
                    if (pairStage.isAuthorizer) {
                        Text(
                            text = "Confirm SAS code matches ${pairStage.peerDeviceName}:",
                            style = MaterialTheme.typography.bodyMedium
                        )
                        Surface(
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.secondaryContainer,
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Row(
                                modifier = Modifier.padding(14.dp),
                                horizontalArrangement = Arrangement.SpaceEvenly,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(pairStage.sasEmoji, style = MaterialTheme.typography.headlineMedium)
                                Spacer(modifier = Modifier.width(12.dp))
                                SelectionContainer {
                                    Text(
                                        text = "SAS: ${pairStage.sasCode}",
                                        style = MaterialTheme.typography.titleLarge,
                                        fontFamily = FontFamily.Monospace,
                                        fontWeight = FontWeight.Bold
                                    )
                                }
                            }
                        }
                        Button(
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    val out = node.confirmDevicePairing(pairStage.sessionId)
                                    withContext(Dispatchers.Main) {
                                        if (out.ok) {
                                            onPaired()
                                        } else {
                                            errorMsg = out.errorMessage
                                        }
                                    }
                                }
                            },
                            modifier = Modifier.fillMaxWidth()
                        ) {
                            Text("✓ Approve Device Delegation")
                        }
                    } else {
                        Text("Waiting for pairing confirmation…", style = MaterialTheme.typography.bodyMedium)
                    }
                }

                else -> {
                    Text(
                        text = "Scan the `subverse:pair2:...` QR shown on your new device or paste the URI below.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    if (hasCameraPerm) {
                        Box(
                            modifier = Modifier
                                .fillMaxWidth()
                                .height(220.dp)
                                .clip(RoundedCornerShape(14.dp))
                                .background(androidx.compose.ui.graphics.Color.Black)
                        ) {
                            CameraXQrScannerView(
                                expectedPrefix = "subverse:pair2:",
                                onQrDetected = { raw, resetScan ->
                                    scope.launch(Dispatchers.IO) {
                                        val res = node.submitScannedPairQr(raw)
                                        if (!res.ok) {
                                            withContext(Dispatchers.Main) {
                                                errorMsg = res.errorMessage
                                            }
                                            delay(1500)
                                            resetScan()
                                        }
                                    }
                                }
                            )
                        }
                    } else {
                        OutlinedButton(onClick = { cameraPermLauncher.launch(Manifest.permission.CAMERA) }) {
                            Text("📷 Enable Camera to Scan Pair QR")
                        }
                    }

                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        OutlinedTextField(
                            value = manualUri,
                            onValueChange = { manualUri = it },
                            label = { Text("Or paste subverse:pair2:…") },
                            singleLine = true,
                            modifier = Modifier.weight(1f)
                        )
                        Button(
                            enabled = manualUri.isNotBlank(),
                            onClick = {
                                val raw = manualUri.trim()
                                scope.launch(Dispatchers.IO) {
                                    val res = node.submitScannedPairQr(raw)
                                    withContext(Dispatchers.Main) {
                                        if (!res.ok) errorMsg = res.errorMessage
                                    }
                                }
                            }
                        ) {
                            Text("Go")
                        }
                    }
                }
            }

            val displayError = errorMsg ?: (pairStage as? PairDeviceStage.Failed)?.message
            if (!displayError.isNullOrBlank()) {
                SelectionContainer {
                    Text(
                        text = displayError,
                        color = MaterialTheme.colorScheme.error,
                        style = MaterialTheme.typography.bodySmall
                    )
                }
            }
            Spacer(modifier = Modifier.height(12.dp))
        }
    }
}

@Composable
private fun rememberQrCodeBitmap(payload: String): ImageBitmap? {
    if (payload.isBlank()) return null
    return remember(payload) {
        runCatching {
            val hints = mapOf(EncodeHintType.MARGIN to 2)
            val matrix = QRCodeWriter().encode(payload, BarcodeFormat.QR_CODE, 560, 560, hints)
            val w = matrix.width
            val h = matrix.height
            val pixels = IntArray(w * h)
            for (y in 0 until h) {
                val offset = y * w
                for (x in 0 until w) {
                    pixels[offset + x] = if (matrix.get(x, y)) AndroidColor.BLACK else AndroidColor.WHITE
                }
            }
            Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888).apply {
                setPixels(pixels, 0, w, 0, 0, w, h)
            }.asImageBitmap()
        }.getOrNull()
    }
}

@Composable
private fun CameraXQrScannerView(
    expectedPrefix: String = "subverse:intro2:",
    onQrDetected: (String, () -> Unit) -> Unit
) {
    val lifecycleOwner = LocalLifecycleOwner.current
    val detectedOnce = remember { AtomicBoolean(false) }
    val boundProvider = remember { AtomicReference<ProcessCameraProvider?>(null) }
    val executor = remember { Executors.newSingleThreadExecutor() }

    DisposableEffect(Unit) {
        onDispose {
            runCatching { boundProvider.getAndSet(null)?.unbindAll() }
            executor.shutdown()
        }
    }

    AndroidView(
        factory = { ctx ->
            // COMPATIBLE uses TextureView so CameraX obeys Compose Z-order, rounded clipping,
            // and vertical scrolling inside ModalBottomSheet instead of SurfaceView punch-through.
            val previewView = PreviewView(ctx).apply {
                implementationMode = PreviewView.ImplementationMode.COMPATIBLE
                scaleType = PreviewView.ScaleType.FILL_CENTER
                layoutParams = ViewGroup.LayoutParams(
                    ViewGroup.LayoutParams.MATCH_PARENT,
                    ViewGroup.LayoutParams.MATCH_PARENT
                )
            }
            val cameraProviderFuture = ProcessCameraProvider.getInstance(ctx)
            cameraProviderFuture.addListener({
                runCatching {
                    val cameraProvider = cameraProviderFuture.get()
                    boundProvider.set(cameraProvider)
                    val preview = Preview.Builder().build().also {
                        it.setSurfaceProvider(previewView.surfaceProvider)
                    }
                    val reader = MultiFormatReader().apply {
                        setHints(
                            mapOf(
                                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                                DecodeHintType.TRY_HARDER to true
                            )
                        )
                    }
                    val analysis = ImageAnalysis.Builder()
                        .setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST)
                        .build()
                        .also { ia ->
                            ia.setAnalyzer(executor) { imageProxy ->
                                decodeZxingQrFrame(reader, imageProxy)?.let { text ->
                                    if (text.startsWith(expectedPrefix) &&
                                        detectedOnce.compareAndSet(false, true)
                                    ) {
                                        onQrDetected(text) {
                                            detectedOnce.set(false)
                                        }
                                    }
                                }
                            }
                        }
                    cameraProvider.unbindAll()
                    cameraProvider.bindToLifecycle(
                        lifecycleOwner,
                        CameraSelector.DEFAULT_BACK_CAMERA,
                        preview,
                        analysis
                    )
                }
            }, ContextCompat.getMainExecutor(ctx))
            previewView
        },
        modifier = Modifier.fillMaxSize()
    )
}

private fun decodeZxingQrFrame(reader: MultiFormatReader, imageProxy: ImageProxy): String? {
    try {
        val plane = imageProxy.planes.firstOrNull() ?: return null
        val w = imageProxy.width
        val h = imageProxy.height
        val rowStride = plane.rowStride
        val buf = plane.buffer
        val yBytes = ByteArray(w * h)
        if (rowStride == w) {
            buf.rewind()
            buf.get(yBytes, 0, w * h)
        } else {
            val row = ByteArray(w)
            for (y in 0 until h) {
                buf.position(y * rowStride)
                buf.get(row, 0, w)
                System.arraycopy(row, 0, yBytes, y * w, w)
            }
        }

        val src0 = PlanarYUVLuminanceSource(yBytes, w, h, 0, 0, w, h, false)
        runCatching {
            return reader.decodeWithState(BinaryBitmap(HybridBinarizer(src0))).text
        }
        reader.reset()

        // Try 90-degree rotated Y plane for portrait camera sensors
        val rot = ByteArray(w * h)
        for (y in 0 until h) {
            for (x in 0 until w) {
                rot[x * h + (h - y - 1)] = yBytes[y * w + x]
            }
        }
        val src90 = PlanarYUVLuminanceSource(rot, h, w, 0, 0, h, w, false)
        return runCatching {
            reader.decodeWithState(BinaryBitmap(HybridBinarizer(src90))).text
        }.getOrNull()
    } finally {
        reader.reset()
        imageProxy.close()
    }
}

private fun decodeAvatarFromUri(context: Context, uri: Uri): AvatarUpload? {
    return runCatching {
        val raw = context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: return null
        val bmp = BitmapFactory.decodeByteArray(raw, 0, raw.size) ?: return null
        val maxEdge = maxOf(bmp.width, bmp.height).coerceAtLeast(1)
        val scale = if (maxEdge > 512) 512f / maxEdge.toFloat() else 1f
        val tw = (bmp.width * scale).roundToInt().coerceAtLeast(1)
        val th = (bmp.height * scale).roundToInt().coerceAtLeast(1)
        val scaled = if (tw != bmp.width || th != bmp.height) {
            Bitmap.createScaledBitmap(bmp, tw, th, true)
        } else {
            bmp
        }
        val out = ByteArrayOutputStream()
        scaled.compress(Bitmap.CompressFormat.JPEG, 88, out)
        AvatarUpload(
            fileName = "avatar.jpg",
            mimeType = "image/jpeg",
            width = scaled.width.toUInt(),
            height = scaled.height.toUInt(),
            bytes = out.toByteArray()
        )
    }.getOrNull()
}

private fun readAndroidMyProfileVcard(context: Context): String? {
    return runCatching {
        val vcardUri = ContactsContract.Profile.CONTENT_VCARD_URI
        context.contentResolver.openInputStream(vcardUri)?.use {
            it.bufferedReader(Charsets.UTF_8).readText()
        }?.takeIf { it.contains("BEGIN:VCARD", ignoreCase = true) }
    }.getOrNull()
}

private fun readVcardFromPickedContact(context: Context, contactUri: Uri): String? {
    return runCatching {
        val resolver = context.contentResolver
        val lookupKey = resolver.query(
            contactUri,
            arrayOf(ContactsContract.Contacts.LOOKUP_KEY),
            null,
            null,
            null
        )?.use { cursor ->
            if (cursor.moveToFirst()) cursor.getString(0) else null
        } ?: return null
        val vcardUri = Uri.withAppendedPath(ContactsContract.Contacts.CONTENT_VCARD_URI, lookupKey)
        resolver.openInputStream(vcardUri)?.use {
            it.bufferedReader(Charsets.UTF_8).readText()
        }
    }.getOrNull()
}
