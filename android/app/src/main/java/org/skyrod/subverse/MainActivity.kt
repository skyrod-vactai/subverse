package org.skyrod.subverse

import android.Manifest
import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import java.io.File
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import kotlin.math.roundToInt
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.audio.AndroidVoicePlayer
import org.skyrod.subverse.audio.AndroidVoiceRecorder
import org.skyrod.subverse.ffi.ContactProvenance
import org.skyrod.subverse.ffi.DeviceDelegationInfo
import org.skyrod.subverse.ffi.HistoryEntry
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.ItemRelationsView
import org.skyrod.subverse.ffi.IntroPolicy
import org.skyrod.subverse.ffi.OnboardingStage
import org.skyrod.subverse.ffi.OnboardingStatus
import org.skyrod.subverse.ffi.PairDeviceStage
import org.skyrod.subverse.ffi.PeerMeshStatus
import org.skyrod.subverse.ffi.PendingIntroView
import org.skyrod.subverse.ffi.PublicIdentity
import org.skyrod.subverse.ffi.QrIntroStage
import org.skyrod.subverse.ffi.ResponseTargetOption
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiTree
import org.skyrod.subverse.ffi.WeaveItem
import org.skyrod.subverse.ffi.WeaveSummary
import org.skyrod.subverse.ui.DocumentReaderDialog
import org.skyrod.subverse.ui.CopyIdChip
import org.skyrod.subverse.ui.GettingStartedScreen
import org.skyrod.subverse.ui.ImageLightboxDialog
import org.skyrod.subverse.ui.ItemRelationsDialog
import org.skyrod.subverse.ui.IntroPolicySelector
import org.skyrod.subverse.ui.IntroduceContactsSheet
import org.skyrod.subverse.ui.LinkNewDeviceSheet
import org.skyrod.subverse.ui.MarkdownDocComposerDialog
import org.skyrod.subverse.ui.OnlineIntroConfirmDialog
import org.skyrod.subverse.ui.PersonaBadgeButton
import org.skyrod.subverse.ui.QrIntroduceSheet
import org.skyrod.subverse.ui.ReceptionBarsButton
import org.skyrod.subverse.ui.RespondDialog
import org.skyrod.subverse.ui.StackWorkbenchDock
import org.skyrod.subverse.ui.TypeIconBadge
import org.skyrod.subverse.ui.UiRenderCallbacks
import org.skyrod.subverse.ui.UiTreeView
import org.skyrod.subverse.ui.VisualHashBadge
import org.skyrod.subverse.ui.UpgradeDelegationDialog
import org.skyrod.subverse.ui.rememberDecodedBitmap

class MainActivity : ComponentActivity() {
    private val requestNotificationPermission =
        registerForActivityResult(ActivityResultContracts.RequestPermission()) { _ -> }

    private fun handleOpenWeaveIntent(intent: Intent?) {
        val targetWeaveId = intent
            ?.getStringExtra(SubverseNotifications.EXTRA_OPEN_WEAVE_ID)
            ?.takeIf { it.isNotBlank() }
            ?: return
        intent.removeExtra(SubverseNotifications.EXTRA_OPEN_WEAVE_ID)
        SubverseRuntime.notifyOpenWeave(targetWeaveId)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        SubverseNotifications.ensureChannels(applicationContext)
        val (platformHost, subverseNode) = SubverseRuntime.ensure(applicationContext)
        SubverseRuntime.syncBackgroundSchedule(applicationContext)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !SubverseNotifications.canPostNotifications(this)
        ) {
            requestNotificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }

        if (savedInstanceState == null) {
            SubverseRuntime.ingestShareIntent(applicationContext, subverseNode, intent)
        }
        handleOpenWeaveIntent(intent)

        setContent {
            SubverseTheme {
                SubverseApp(node = subverseNode, host = platformHost)
            }
        }
    }

    override fun onStart() {
        super.onStart()
        SubverseRuntime.setAppForeground(true)
    }

    override fun onStop() {
        SubverseRuntime.setAppForeground(false)
        super.onStop()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val (_, subverseNode) = SubverseRuntime.ensure(applicationContext)
        SubverseRuntime.ingestShareIntent(applicationContext, subverseNode, intent)
        handleOpenWeaveIntent(intent)
    }
}

@Composable
fun SubverseTheme(content: @Composable () -> Unit) {
    val darkTheme = isSystemInDarkTheme()
    val context = LocalContext.current
    val colorScheme = when {
        Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> darkColorScheme()
        else -> lightColorScheme()
    }

    val view = LocalView.current
    if (!view.isInEditMode) {
        SideEffect {
            val window = (view.context as? Activity)?.window ?: return@SideEffect
            @Suppress("DEPRECATION")
            window.statusBarColor = colorScheme.surface.toArgb()
            @Suppress("DEPRECATION")
            window.navigationBarColor = colorScheme.surface.toArgb()
            val controller = WindowCompat.getInsetsController(window, view)
            controller.isAppearanceLightStatusBars = !darkTheme
            controller.isAppearanceLightNavigationBars = !darkTheme
        }
    }

    MaterialTheme(
        colorScheme = colorScheme,
        content = content
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SubverseApp(node: SubverseNode, host: AndroidPlatformHost) {
    val context = LocalContext.current
    val lifecycleOwner = LocalLifecycleOwner.current
    val scope = rememberCoroutineScope()
    val netState by host.liveNetwork.collectAsState()

    var activeWeaveId by remember { mutableStateOf<String?>("workspace") }
    var refreshTick by remember { mutableIntStateOf(0) }

    var weaves by remember { mutableStateOf<List<WeaveSummary>>(emptyList()) }
    var weaveItems by remember { mutableStateOf<List<WeaveItem>>(emptyList()) }
    var stackPills by remember { mutableStateOf<List<StackPill>>(emptyList()) }
    var selectedSlot by remember { mutableIntStateOf(0) }
    var stackExpanded by remember { mutableStateOf(false) }
    var inspectedTree by remember { mutableStateOf<UiTree?>(null) }
    var suggestedWords by remember { mutableStateOf<List<SuggestedWord>>(emptyList()) }
    var historyEntries by remember { mutableStateOf<List<HistoryEntry>>(emptyList()) }

    var isKcatsMode by remember { mutableStateOf(false) }
    var composerText by remember { mutableStateOf("") }
    var errorBanner by remember { mutableStateOf<String?>(null) }
    var statusBanner by remember { mutableStateOf<String?>(null) }
    var showContactInfo by remember { mutableStateOf(false) }
    var showNetDialog by remember { mutableStateOf(false) }
    var showPersonaSheet by remember { mutableStateOf(false) }
    var showHistorySheet by remember { mutableStateOf(false) }
    var showQrIntroSheet by remember { mutableStateOf(false) }
    var showLinkDeviceSheet by remember { mutableStateOf(false) }
    var showUpgradeDelegationDialog by remember { mutableStateOf(false) }
    var pendingOnlineInvite by remember { mutableStateOf<UiKind.IntroInvite?>(null) }
    var showDocComposer by remember { mutableStateOf(false) }
    var docReaderState by remember { mutableStateOf<DocReaderUiState?>(null) }
    var relationsModalState by remember { mutableStateOf<RelationsUiState?>(null) }
    var respondModalState by remember { mutableStateOf<RespondUiState?>(null) }
    var lightboxImage by remember { mutableStateOf<Pair<String, ByteArray>?>(null) }

    val voiceRecorder = remember { AndroidVoiceRecorder() }
    val voicePlayer = remember { AndroidVoicePlayer() }
    DisposableEffect(Unit) {
        onDispose {
            voiceRecorder.cancel()
            voicePlayer.release()
        }
    }
    val isRecording by voiceRecorder.isRecording.collectAsState()
    val recordingElapsedMs by voiceRecorder.elapsedMs.collectAsState()
    val recordingBars by voiceRecorder.liveBars.collectAsState()
    val activeAudio by voicePlayer.activePlayback.collectAsState()
    val audioSpeed by voicePlayer.stickySpeed.collectAsState()
    val audioBytesCache = remember { LinkedHashMap<String, ByteArray>(16, 0.75f, true) }

    fun startRecordingNow() {
        voicePlayer.stop()
        voiceRecorder.start().fold(
            onSuccess = {
                errorBanner = null
                statusBanner = "Recording voice note…"
            },
            onFailure = { err ->
                errorBanner = err.message ?: "Could not start voice recording"
            }
        )
    }

    val micPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestPermission()
    ) { granted ->
        if (granted) {
            startRecordingNow()
        } else {
            errorBanner = "Microphone permission is required to record voice notes."
        }
    }

    fun requestOrStartVoiceRecording() {
        val granted = ContextCompat.checkSelfPermission(
            context,
            Manifest.permission.RECORD_AUDIO
        ) == PackageManager.PERMISSION_GRANTED
        if (granted) {
            startRecordingNow()
        } else {
            micPermissionLauncher.launch(Manifest.permission.RECORD_AUDIO)
        }
    }

    val imagePickerLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.GetContent()
    ) { uri ->
        if (uri != null) {
            scope.launch(Dispatchers.IO) {
                val res = runCatching { SubverseRuntime.ingestImageUri(context, node, uri) }
                withContext(Dispatchers.Main) {
                    res.fold(
                        onSuccess = { out ->
                            if (out.ok) {
                                errorBanner = null
                                statusBanner = "Added image onto Stack (ToS)"
                                stackExpanded = true
                                selectedSlot = 0
                                refreshTick++
                            } else {
                                errorBanner = out.errorMessage
                            }
                        },
                        onFailure = { err ->
                            errorBanner = err.message ?: "Failed reading selected image"
                        }
                    )
                }
            }
        }
    }

    val filePickerLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.OpenDocument()
    ) { uri ->
        if (uri != null) {
            scope.launch(Dispatchers.IO) {
                val res = runCatching { SubverseRuntime.ingestArbitraryUri(context, node, uri) }
                withContext(Dispatchers.Main) {
                    res.fold(
                        onSuccess = { out ->
                            if (out.ok) {
                                errorBanner = null
                                statusBanner = "Attached file onto Stack (ToS)"
                                stackExpanded = true
                                selectedSlot = 0
                                refreshTick++
                            } else {
                                errorBanner = out.errorMessage
                            }
                        },
                        onFailure = { err ->
                            errorBanner = err.message ?: "Failed attaching selected file"
                        }
                    )
                }
            }
        }
    }

    var pendingSaveFile by remember { mutableStateOf<Triple<String, String, String>?>(null) }
    val saveFileLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.StartActivityForResult()
    ) { result ->
        val pending = pendingSaveFile
        pendingSaveFile = null
        if (pending == null || result.resultCode != Activity.RESULT_OK) {
            return@rememberLauncherForActivityResult
        }
        val destUri = result.data?.data ?: return@rememberLauncherForActivityResult
        val (handle, filename, _) = pending
        statusBanner = "Saving copy '$filename'…"
        scope.launch(Dispatchers.IO) {
            val res = runCatching {
                val exported = node.exportFileAttachment(handle, forOpen = false)
                if (!exported.ok || exported.path == null) {
                    throw IllegalStateException(
                        exported.errorMessage ?: "Failed exporting '${exported.filename}'"
                    )
                }
                val srcFile = File(exported.path!!)
                context.contentResolver.openOutputStream(destUri)?.use { out ->
                    srcFile.inputStream().use { inp -> inp.copyTo(out) }
                } ?: throw IllegalStateException("Could not open destination URI for writing")
                exported.filename
            }
            withContext(Dispatchers.Main) {
                res.fold(
                    onSuccess = { savedName ->
                        errorBanner = null
                        statusBanner = "Saved copy '$savedName'"
                    },
                    onFailure = { err ->
                        errorBanner = err.message ?: "Failed saving file copy"
                    }
                )
            }
        }
    }
    var showIntroduceContactsSheet by remember { mutableStateOf(false) }
    var introInitialPartyA by remember { mutableStateOf<String?>(null) }
    var onboardingStatus by remember { mutableStateOf(node.onboardingStatus()) }
    var publicIdentity by remember { mutableStateOf(node.publicIdentity()) }
    var qrIntroStatus by remember { mutableStateOf(node.qrIntroStatus()) }
    var pairStage by remember { mutableStateOf(node.devicePairStatus()) }
    var delegationInfo by remember { mutableStateOf(node.deviceDelegationInfo()) }
    var activeProvenance by remember { mutableStateOf<ContactProvenance?>(null) }
    var pendingIntros by remember { mutableStateOf<List<PendingIntroView>>(emptyList()) }
    var trustedContacts by remember { mutableStateOf<List<ContactProvenance>>(emptyList()) }
    var shippingAddress by remember { mutableStateOf("") }
    var peerMesh by remember {
        mutableStateOf(
            PeerMeshStatus(
                peerId = "",
                listenAddrs = emptyList(),
                connectedPeers = emptyList(),
                natStatus = "unknown",
                relayRole = "client",
                knownPeerCount = 0u
            )
        )
    }

    var dockTopRootY by remember { mutableFloatStateOf(Float.MAX_VALUE) }
    var draggingPill by remember { mutableStateOf<StackPill?>(null) }
    var dragRootOffset by remember { mutableStateOf<Offset?>(null) }

    LaunchedEffect(lifecycleOwner, host) {
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            refreshTick++
            host.events.collect {
                refreshTick++
            }
        }
    }

    LaunchedEffect(Unit) {
        SubverseRuntime.openWeaveEvents.collect { targetId ->
            showContactInfo = false
            errorBanner = null
            activeWeaveId = targetId
            SubverseNotifications.cancelForWeave(context, targetId)
            refreshTick++
        }
    }

    LaunchedEffect(Unit) {
        SubverseRuntime.shareEvents.collect { arrival ->
            if (activeWeaveId == null) {
                activeWeaveId = "workspace"
            }
            if (arrival.ingestedCount > 0) {
                stackExpanded = true
                selectedSlot = 0
            }
            errorBanner = arrival.errorMessage
            refreshTick++
        }
    }

    DisposableEffect(lifecycleOwner, activeWeaveId) {
        fun syncFg(resumed: Boolean) {
            val fg = if (resumed && activeWeaveId != null && activeWeaveId != "workspace") {
                activeWeaveId
            } else {
                null
            }
            if (fg != null) {
                SubverseNotifications.cancelForWeave(context, fg)
            }
            SubverseRuntime.ioScope.launch {
                runCatching { node.setActiveForegroundWeave(fg) }
            }
        }

        val observer = LifecycleEventObserver { _, event ->
            when (event) {
                Lifecycle.Event.ON_RESUME -> syncFg(true)
                Lifecycle.Event.ON_PAUSE -> syncFg(false)
                else -> Unit
            }
        }
        lifecycleOwner.lifecycle.addObserver(observer)
        syncFg(lifecycleOwner.lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED))

        onDispose {
            lifecycleOwner.lifecycle.removeObserver(observer)
            SubverseRuntime.ioScope.launch {
                runCatching { node.setActiveForegroundWeave(null) }
            }
        }
    }

    LaunchedEffect(activeWeaveId, selectedSlot, stackExpanded, refreshTick) {
        val snapshot = withContext(Dispatchers.IO) {
            val weaveList = node.weaves()
            val wid = activeWeaveId
            val items = if (wid != null) node.weaveItems(wid) else emptyList()
            val pills = node.stackStrip()
            val safeSlot = selectedSlot.coerceIn(0, (pills.size - 1).coerceAtLeast(0))
            val tree = if (stackExpanded && pills.isNotEmpty()) {
                node.inspectSlot(safeSlot.toUInt())
            } else {
                null
            }
            val words = if (wid != null) node.suggestedWords(wid) else emptyList()
            val hist = node.commandHistory()
            val addr = node.shippingAddress()
            val mesh = node.peerMeshStatus()
            val onb = node.onboardingStatus()
            val pubId = node.publicIdentity()
            val qrSt = node.qrIntroStatus()
            val pairSt = node.devicePairStatus()
            val delInfo = node.deviceDelegationInfo()
            val prov = if (wid != null) node.contactProvenance(wid) else null
            val openDoc = docReaderState?.let { dr ->
                val lookup = dr.itemHandle ?: dr.docId
                val updatedTree = node.inspectItemByHandleOrId(lookup)
                    ?: node.inspectItemByHandleOrId(dr.docId)
                val updatedRel = node.inspectItemRelations(dr.docId)
                updatedTree to updatedRel
            }
            val openRel = relationsModalState?.let { rm ->
                val tid = rm.view.targetId
                node.inspectItemByHandleOrId(tid) to node.inspectItemRelations(tid)
            }
            val pending = node.pendingIntroductions()
            val trusted = node.trustedContacts()
            RefreshSnapshot(weaveList, items, pills, safeSlot, tree, words, hist, addr, mesh, onb, pubId, qrSt, pairSt, delInfo, prov, openDoc, openRel, pending, trusted)
        }
        weaves = snapshot.weaves
        weaveItems = snapshot.items
        stackPills = snapshot.pills
        selectedSlot = snapshot.safeSlot
        inspectedTree = snapshot.tree
        suggestedWords = snapshot.words
        historyEntries = snapshot.history
        shippingAddress = snapshot.shippingAddress
        peerMesh = snapshot.peerMesh
        onboardingStatus = snapshot.onboarding
        publicIdentity = snapshot.publicIdentity
        if (snapshot.qrStage is QrIntroStage.Confirming && qrIntroStatus !is QrIntroStage.Confirming) {
            showQrIntroSheet = true
        }
        qrIntroStatus = snapshot.qrStage
        pairStage = snapshot.pairStage
        delegationInfo = snapshot.delegationInfo
        activeProvenance = snapshot.provenance
        snapshot.openDocRefresh?.let { (t, rel) ->
            docReaderState = docReaderState?.copy(tree = t ?: docReaderState!!.tree, relations = rel)
        }
        snapshot.openRelRefresh?.let { (t, rel) ->
            relationsModalState = relationsModalState?.copy(targetTree = t, view = rel)
        }
        pendingIntros = snapshot.pendingIntros
        trustedContacts = snapshot.trustedContacts
    }

    if (onboardingStatus.stage !is OnboardingStage.Ready) {
        GettingStartedScreen(
            node = node,
            status = onboardingStatus,
            pairStage = pairStage,
            defaultDeviceName = publicIdentity.displayName,
            onCompleted = { refreshTick++ },
            onStatusRefresh = { refreshTick++ }
        )
        return
    }

    fun openDocumentReader(
        itemHandle: String?,
        docId: String,
        initialAnchor: String? = null,
        pushHistory: Boolean = false
    ) {
        val baseId = docId.substringBefore('#')
        val history = if (pushHistory) {
            val cur = docReaderState
            if (cur != null && cur.docId != baseId) {
                cur.history + (cur.itemHandle to cur.docId)
            } else {
                cur?.history ?: emptyList()
            }
        } else {
            emptyList()
        }
        scope.launch(Dispatchers.IO) {
            val lookup = itemHandle ?: baseId
            runCatching { node.ensureDocumentSynced(lookup) }
            val tree = node.inspectItemByHandleOrId(lookup)
                ?: node.inspectItemByHandleOrId(baseId)
            if (tree == null) {
                withContext(Dispatchers.Main) {
                    errorBanner = "Could not open document '$baseId'."
                }
                return@launch
            }
            val rootNode = tree.nodes.getOrNull(tree.root.toInt())
            val effId = when (val rk = rootNode?.kind) {
                is UiKind.Document -> rk.docId.ifBlank { baseId }
                else -> rootNode?.itemId ?: baseId
            }
            val relations = node.inspectItemRelations(effId)
            withContext(Dispatchers.Main) {
                errorBanner = null
                docReaderState = DocReaderUiState(
                    docId = effId,
                    itemHandle = itemHandle,
                    tree = tree,
                    relations = relations,
                    initialAnchor = initialAnchor,
                    history = history
                )
            }
        }
    }

    fun openCitationTarget(targetId: String, itemHandle: String?) {
        val parts = targetId.split('#', limit = 2)
        val baseId = parts[0]
        val fragOpt = parts.getOrNull(1)?.trim()?.takeIf { it.isNotEmpty() }
        scope.launch(Dispatchers.IO) {
            val key = itemHandle ?: baseId
            runCatching { node.ensureDocumentSynced(key) }
            val treeOpt = node.inspectItemByHandleOrId(key)
                ?: node.inspectItemByHandleOrId(baseId)
            val rootKind = treeOpt?.nodes?.getOrNull(treeOpt.root.toInt())?.kind
            if (rootKind is UiKind.Document) {
                withContext(Dispatchers.Main) {
                    openDocumentReader(
                        itemHandle = itemHandle,
                        docId = baseId,
                        initialAnchor = fragOpt,
                        pushHistory = docReaderState != null
                    )
                }
                return@launch
            }
            if (treeOpt == null && baseId.startsWith("wiki:", ignoreCase = true)) {
                withContext(Dispatchers.Main) {
                    statusBanner = "Page '$baseId' not found in dataset"
                }
                return@launch
            }
            val view = node.inspectItemRelations(baseId)
            withContext(Dispatchers.Main) {
                relationsModalState = RelationsUiState(view = view, targetTree = treeOpt)
            }
        }
    }

    fun toggleAudioPlay(audioId: String, itemHandle: String?, durationMs: Long) {
        if (isRecording) {
            voiceRecorder.cancel()
        }
        val activeSame = activeAudio?.audioId == audioId
        if (activeSame) {
            voicePlayer.playOrToggle(audioId, ByteArray(0), durationMs).onFailure {
                errorBanner = it.message
            }
            return
        }
        val cached = audioBytesCache[audioId]
        if (cached != null) {
            voicePlayer.playOrToggle(audioId, cached, durationMs).fold(
                onSuccess = { errorBanner = null },
                onFailure = { errorBanner = it.message }
            )
            return
        }
        scope.launch(Dispatchers.IO) {
            val lookup = itemHandle ?: audioId
            val bytes = node.readAudioBytes(lookup)
            withContext(Dispatchers.Main) {
                if (bytes == null || bytes.isEmpty()) {
                    errorBanner = "Audio stream is not synced locally yet (or key is withheld)."
                } else {
                    if (audioBytesCache.size >= 16) {
                        audioBytesCache.keys.firstOrNull()?.let { audioBytesCache.remove(it) }
                    }
                    audioBytesCache[audioId] = bytes
                    voicePlayer.playOrToggle(audioId, bytes, durationMs).fold(
                        onSuccess = { errorBanner = null },
                        onFailure = { errorBanner = it.message }
                    )
                }
            }
        }
    }

    fun seekAudio(audioId: String, itemHandle: String?, durationMs: Long, fraction: Float) {
        if (isRecording) {
            voiceRecorder.cancel()
        }
        val activeSame = activeAudio?.audioId == audioId
        if (activeSame) {
            voicePlayer.seekFraction(audioId, null, durationMs, fraction).onFailure {
                errorBanner = it.message
            }
            return
        }
        val cached = audioBytesCache[audioId]
        if (cached != null) {
            voicePlayer.seekFraction(audioId, cached, durationMs, fraction).fold(
                onSuccess = { errorBanner = null },
                onFailure = { errorBanner = it.message }
            )
            return
        }
        scope.launch(Dispatchers.IO) {
            val bytes = node.readAudioBytes(itemHandle ?: audioId)
            withContext(Dispatchers.Main) {
                if (bytes == null || bytes.isEmpty()) {
                    errorBanner = "Audio stream is not synced locally yet (or key is withheld)."
                } else {
                    if (audioBytesCache.size >= 16) {
                        audioBytesCache.keys.firstOrNull()?.let { audioBytesCache.remove(it) }
                    }
                    audioBytesCache[audioId] = bytes
                    voicePlayer.seekFraction(audioId, bytes, durationMs, fraction).fold(
                        onSuccess = { errorBanner = null },
                        onFailure = { errorBanner = it.message }
                    )
                }
            }
        }
    }

    val uiCallbacks = UiRenderCallbacks(
        onTapHandle = { h ->
            scope.launch(Dispatchers.IO) {
                node.tapItemHandle(h)
                withContext(Dispatchers.Main) { refreshTick++ }
            }
        },
        onPayInvoice = { invId ->
            val targetWeave = activeWeaveId ?: "workspace"
            scope.launch(Dispatchers.IO) {
                node.payInvoice(targetWeave, invId)
                withContext(Dispatchers.Main) { refreshTick++ }
            }
        },
        onAcceptIntro = { invite ->
            pendingOnlineInvite = invite
        },
        onIgnoreIntro = { invId ->
            scope.launch(Dispatchers.IO) {
                node.ignoreIntroduction(invId)
                withContext(Dispatchers.Main) { refreshTick++ }
            }
        },
        activeAudio = activeAudio,
        audioSpeed = audioSpeed,
        onToggleAudioPlay = { aid, handle, dur -> toggleAudioPlay(aid, handle, dur) },
        onSeekAudio = { aid, handle, dur, frac -> seekAudio(aid, handle, dur, frac) },
        onCycleAudioSpeed = { voicePlayer.cycleSpeed() },
        onOpenDocReader = { handle, did -> openDocumentReader(handle, did) },
        onOpenCitation = { tid, handle -> openCitationTarget(tid, handle) },
        onStartRespond = { handle, summary ->
            scope.launch(Dispatchers.IO) {
                val targets = node.responseTargetsForHandle(handle, activeWeaveId)
                withContext(Dispatchers.Main) {
                    respondModalState = RespondUiState(
                        targetHandle = handle,
                        targetSummary = summary,
                        targets = targets
                    )
                }
            }
        },
        onOpenRelations = { tid, title ->
            scope.launch(Dispatchers.IO) {
                val targetTree = node.inspectItemByHandleOrId(tid)
                val view = node.inspectItemRelations(tid)
                val effView = if (view.targetTitle == tid && title.isNotBlank()) {
                    view.copy(targetTitle = title)
                } else {
                    view
                }
                withContext(Dispatchers.Main) {
                    relationsModalState = RelationsUiState(view = effView, targetTree = targetTree)
                }
            }
        },
        onCopyText = { label, text ->
            val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
            cm.setPrimaryClip(ClipData.newPlainText("Subverse $label", text))
            statusBanner = "Copied $label to clipboard"
        },
        onOpenImageLightbox = { title, bytes ->
            lightboxImage = title to bytes
        },
        onOpenFileFromStack = { handle, filename, _ ->
            statusBanner = "Preparing '$filename'…"
            scope.launch(Dispatchers.IO) {
                val exportRes = node.exportFileAttachment(handle, forOpen = true)
                if (!exportRes.ok || exportRes.path == null) {
                    withContext(Dispatchers.Main) {
                        errorBanner = exportRes.openBlockReason
                            ?: exportRes.errorMessage
                            ?: "Could not export '$filename'"
                    }
                    return@launch
                }
                val stageRes = runCatching {
                    val srcFile = File(exportRes.path!!)
                    val shortKey = srcFile.parentFile?.name?.take(16)?.ifBlank { "cas" } ?: "cas"
                    val exportsDir = File(context.cacheDir, "shared_exports/$shortKey").apply {
                        mkdirs()
                    }
                    val stagedFile = File(exportsDir, exportRes.filename)
                    if (!stagedFile.exists() || stagedFile.length() != srcFile.length()) {
                        if (stagedFile.exists()) {
                            stagedFile.setWritable(true)
                            stagedFile.delete()
                        }
                        srcFile.inputStream().use { inp ->
                            stagedFile.outputStream().use { out -> inp.copyTo(out) }
                        }
                    }
                    stagedFile.setReadOnly()
                    FileProvider.getUriForFile(
                        context,
                        "${context.packageName}.fileprovider",
                        stagedFile
                    )
                }
                withContext(Dispatchers.Main) {
                    stageRes.fold(
                        onSuccess = { contentUri ->
                            val viewIntent = Intent(Intent.ACTION_VIEW)
                                .setDataAndType(contentUri, exportRes.mimeType.ifBlank { "*/*" })
                                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                            try {
                                context.startActivity(viewIntent)
                                errorBanner = null
                                statusBanner = "Opened '${exportRes.filename}'"
                            } catch (_: ActivityNotFoundException) {
                                statusBanner =
                                    "No app installed to open ${exportRes.filename} (${exportRes.mimeType}). Use Save to export a copy."
                            } catch (e: Exception) {
                                errorBanner = e.message ?: "Failed opening '${exportRes.filename}'"
                            }
                        },
                        onFailure = { err ->
                            errorBanner = err.message ?: "Failed staging '${exportRes.filename}' for viewer"
                        }
                    )
                }
            }
        },
        onSaveFileFromStack = { handle, filename, mimeType ->
            pendingSaveFile = Triple(handle, filename, mimeType)
            val saveIntent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(mimeType.ifBlank { "*/*" })
                .putExtra(Intent.EXTRA_TITLE, filename)
            try {
                saveFileLauncher.launch(saveIntent)
            } catch (_: ActivityNotFoundException) {
                pendingSaveFile = null
                errorBanner = "No document provider available to save '$filename'."
            }
        },
        onOpenWeave = { targetWid ->
            showContactInfo = false
            errorBanner = null
            activeWeaveId = targetWid
        }
    )

    if (activeWeaveId == null) {
        WeavesScreen(
            weaves = weaves,
            pendingIntros = pendingIntros,
            identity = publicIdentity,
            netState = netState,
            peerCount = peerMesh.connectedPeers.size,
            onOpenWeave = { id ->
                showContactInfo = false
                errorBanner = null
                activeWeaveId = id
            },
            onOpenNetDialog = { showNetDialog = true },
            onOpenPersona = { showPersonaSheet = true }
        )
    } else {
        val cidNonNull = activeWeaveId!!
        val isWorkspace = cidNonNull == "workspace"
        val currentSummary = weaves.find { it.weaveId == cidNonNull }
        val hasLocalInput = currentSummary?.hasLocalInput == true

        BackHandler {
            draggingPill = null
            dragRootOffset = null
            activeWeaveId = null
        }

        Box(modifier = Modifier.fillMaxSize()) {
            Scaffold(
                modifier = Modifier
                    .fillMaxSize()
                    .imePadding(),
                topBar = {
                    Column(modifier = Modifier.background(MaterialTheme.colorScheme.surface)) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 8.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(4.dp),
                                modifier = Modifier.weight(1f)
                            ) {
                                IconButton(onClick = { activeWeaveId = null }) {
                                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Weaves")
                                }
                                val peerRoot = currentSummary?.peerRootAddress?.takeIf { it.isNotBlank() }
                                if (peerRoot != null) {
                                    VisualHashBadge(
                                        rootId = peerRoot,
                                        label = "${currentSummary?.title ?: "Contact"} Root ID",
                                        size = 34.dp
                                    )
                                }
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(10.dp))
                                        .clickable { showContactInfo = !showContactInfo }
                                        .padding(horizontal = 6.dp, vertical = 4.dp)
                                ) {
                                    if (peerRoot == null) {
                                        Surface(
                                            shape = CircleShape,
                                            color = MaterialTheme.colorScheme.secondaryContainer,
                                            modifier = Modifier.size(32.dp)
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Text(text = currentSummary?.avatarGlyph ?: "💬")
                                            }
                                        }
                                    }
                                    Text(
                                        text = currentSummary?.title ?: cidNonNull,
                                        style = MaterialTheme.typography.titleMedium,
                                        fontWeight = FontWeight.SemiBold,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis
                                    )
                                }
                            }

                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                if (!isWorkspace && hasLocalInput) {
                                    IconButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                node.pushWeavePipe(cidNonNull)
                                                withContext(Dispatchers.Main) {
                                                    stackExpanded = true
                                                    selectedSlot = 0
                                                    refreshTick++
                                                }
                                            }
                                        },
                                        modifier = Modifier.size(34.dp)
                                    ) {
                                        Icon(
                                            Icons.AutoMirrored.Filled.ArrowForward,
                                            contentDescription = "Push Weave Pipe"
                                        )
                                    }
                                }

                                if (!isWorkspace && currentSummary != null) {
                                    val bellGlyph = when {
                                        currentSummary.isMuted -> "🔕"
                                        !currentSummary.notifyInherited -> "⚡"
                                        else -> "🔔"
                                    }
                                    Surface(
                                        shape = RoundedCornerShape(8.dp),
                                        color = if (showContactInfo) {
                                            MaterialTheme.colorScheme.secondaryContainer
                                        } else {
                                            MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f)
                                        },
                                        modifier = Modifier
                                            .clip(RoundedCornerShape(8.dp))
                                            .clickable { showContactInfo = !showContactInfo }
                                    ) {
                                        Text(
                                            text = bellGlyph,
                                            style = MaterialTheme.typography.labelLarge,
                                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                        )
                                    }
                                }

                                ReceptionBarsButton(
                                    netState = netState,
                                    peerCount = peerMesh.connectedPeers.size,
                                    onClick = { showNetDialog = true }
                                )

                                PersonaBadgeButton(
                                    isAnonymous = currentSummary?.isAnonymous == true,
                                    identity = publicIdentity,
                                    onClick = { showPersonaSheet = true }
                                )
                            }
                        }

                        AnimatedVisibility(visible = showContactInfo && currentSummary != null) {
                            val summary = currentSummary
                            Surface(
                                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Column(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 16.dp, vertical = 10.dp),
                                    verticalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    val contactRoot = summary?.peerRootAddress?.takeIf { it.isNotBlank() }
                                        ?: activeProvenance?.address?.takeIf { it.isNotBlank() }
                                    Row(
                                        modifier = Modifier.fillMaxWidth(),
                                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                                        verticalAlignment = Alignment.CenterVertically
                                    ) {
                                        if (contactRoot != null) {
                                            VisualHashBadge(
                                                rootId = contactRoot,
                                                label = "${summary?.title ?: "Contact"} Root ID",
                                                size = 40.dp
                                            )
                                        }
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = summary?.provenance ?: "",
                                                style = MaterialTheme.typography.bodySmall
                                            )
                                            if (contactRoot != null) {
                                                Text(
                                                    text = "Tap badge to copy · Long-press to inspect ID",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                                )
                                            }
                                        }
                                        TextButton(onClick = { showContactInfo = false }) {
                                            Text("Close")
                                        }
                                    }

                                    activeProvenance?.let { prov ->
                                        val viaLabel = when {
                                            prov.isSelfIntroduced -> "🤝 Self-introduced"
                                            prov.introducedByName != null -> "🔗 Introduced by ${prov.introducedByName}"
                                            else -> "🤝 Trusted Contact"
                                        }
                                        Column(
                                            modifier = Modifier.fillMaxWidth(),
                                            verticalArrangement = Arrangement.spacedBy(8.dp)
                                        ) {
                                            Text(
                                                text = viaLabel,
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.SemiBold,
                                                color = MaterialTheme.colorScheme.primary
                                            )
                                            Text(
                                                text = "Allow ${prov.localName} to introduce me to others",
                                                style = MaterialTheme.typography.bodySmall
                                            )
                                            IntroPolicySelector(
                                                policy = prov.introPolicy,
                                                compact = true,
                                                onPolicyChange = { policy ->
                                                    scope.launch(Dispatchers.IO) {
                                                        node.updateContactTrust(cidNonNull, "", policy)
                                                        withContext(Dispatchers.Main) { refreshTick++ }
                                                    }
                                                }
                                            )
                                            OutlinedButton(
                                                onClick = {
                                                    introInitialPartyA = prov.address
                                                    showContactInfo = false
                                                    showIntroduceContactsSheet = true
                                                },
                                                modifier = Modifier.fillMaxWidth()
                                            ) {
                                                Text("🔗 Introduce ${prov.localName} to…")
                                            }
                                        }
                                    }

                                    if (!isWorkspace && summary != null) {
                                        var predicateDraft by remember(cidNonNull, summary.notifyPredicate) {
                                            mutableStateOf(summary.notifyPredicate)
                                        }
                                        var policyFeedback by remember(cidNonNull) {
                                            mutableStateOf<String?>(null)
                                        }
                                        var policyFeedbackError by remember(cidNonNull) {
                                            mutableStateOf(false)
                                        }

                                        fun applyPolicy(preset: String?, successLabel: String) {
                                            scope.launch(Dispatchers.IO) {
                                                val outcome = node.setWeaveNotifyPolicy(cidNonNull, preset)
                                                withContext(Dispatchers.Main) {
                                                    if (outcome.ok) {
                                                        policyFeedback = successLabel
                                                        policyFeedbackError = false
                                                        refreshTick++
                                                    } else {
                                                        policyFeedback = outcome.errorMessage
                                                            ?: "Failed to update notification policy"
                                                        policyFeedbackError = true
                                                    }
                                                }
                                            }
                                        }

                                        val trimmedCurrent = summary.notifyPredicate.trim()
                                        val presets = listOf(
                                            Triple("Default", summary.notifyInherited, null),
                                            Triple("All", !summary.notifyInherited && trimmedCurrent in setOf("[]", "[all]"), "[all]"),
                                            Triple("Mentions", !summary.notifyInherited && trimmedCurrent == "[mentions]", "[mentions]"),
                                            Triple("Contacts", !summary.notifyInherited && trimmedCurrent == "[1 min-trust]", "[1 min-trust]"),
                                            Triple("Payments/Streams", !summary.notifyInherited && trimmedCurrent == "[[Invoice Stream] kinds]", "[[Invoice Stream] kinds]"),
                                            Triple("Silent", !summary.notifyInherited && summary.isMuted, "[silent]")
                                        )

                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .horizontalScroll(rememberScrollState()),
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            for ((label, isSelected, presetExpr) in presets) {
                                                FilterChip(
                                                    selected = isSelected,
                                                    onClick = {
                                                        val msg = if (presetExpr == null) {
                                                            "Reset to category default"
                                                        } else {
                                                            "Applied $presetExpr"
                                                        }
                                                        applyPolicy(presetExpr, msg)
                                                    },
                                                    label = { Text(label, style = MaterialTheme.typography.labelSmall) }
                                                )
                                            }
                                        }

                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            verticalAlignment = Alignment.CenterVertically,
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            OutlinedTextField(
                                                value = predicateDraft,
                                                onValueChange = { predicateDraft = it },
                                                label = { Text("Notify Predicate (kcats)") },
                                                singleLine = true,
                                                textStyle = MaterialTheme.typography.bodySmall.copy(
                                                    fontFamily = FontFamily.Monospace
                                                ),
                                                modifier = Modifier.weight(1f)
                                            )
                                            TextButton(
                                                onClick = {
                                                    val expr = predicateDraft
                                                    scope.launch(Dispatchers.IO) {
                                                        val rep = node.testWeaveNotifyPolicy(cidNonNull, expr)
                                                        withContext(Dispatchers.Main) {
                                                            if (rep.valid) {
                                                                policyFeedback =
                                                                    "✓ Valid · Matches ${rep.matchedCount} of ${rep.totalTested} items"
                                                                policyFeedbackError = false
                                                            } else {
                                                                policyFeedback =
                                                                    rep.errorMessage ?: "Invalid predicate"
                                                                policyFeedbackError = true
                                                            }
                                                        }
                                                    }
                                                }
                                            ) {
                                                Text("Test")
                                            }
                                            TextButton(
                                                onClick = {
                                                    val expr = predicateDraft
                                                    applyPolicy(expr, "Saved $expr")
                                                }
                                            ) {
                                                Text("Apply")
                                            }
                                        }

                                        Text(
                                            text = "Words: all · silent · mentions · [\"kw\"] keywords · 5 min-trust · [Invoice Stream] kinds · \"Alice\" from",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )

                                        if (!policyFeedback.isNullOrBlank()) {
                                            Text(
                                                text = policyFeedback!!,
                                                style = MaterialTheme.typography.labelSmall,
                                                color = if (policyFeedbackError) {
                                                    MaterialTheme.colorScheme.error
                                                } else {
                                                    MaterialTheme.colorScheme.primary
                                                }
                                            )
                                        }

                                        val runtimeErr = summary.lastNotifyError
                                        if (!runtimeErr.isNullOrBlank()) {
                                            Text(
                                                text = "Last predicate runtime error: $runtimeErr",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.error
                                            )
                                        }
                                    }
                                }
                            }
                        }

                        AnimatedVisibility(visible = statusBanner != null) {
                            Surface(
                                color = MaterialTheme.colorScheme.secondaryContainer,
                                contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Text(
                                        text = statusBanner ?: "",
                                        style = MaterialTheme.typography.bodySmall,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                    IconButton(
                                        onClick = { statusBanner = null },
                                        modifier = Modifier.size(28.dp)
                                    ) {
                                        Icon(
                                            Icons.Default.Close,
                                            contentDescription = "Dismiss status",
                                            modifier = Modifier.size(16.dp)
                                        )
                                    }
                                }
                            }
                        }

                        AnimatedVisibility(visible = errorBanner != null) {
                            Surface(
                                color = MaterialTheme.colorScheme.errorContainer,
                                contentColor = MaterialTheme.colorScheme.onErrorContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.SpaceBetween
                                ) {
                                    Text(
                                        text = errorBanner ?: "",
                                        style = MaterialTheme.typography.bodySmall,
                                        maxLines = 3,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f)
                                    )
                                    IconButton(
                                        onClick = { errorBanner = null },
                                        modifier = Modifier.size(28.dp)
                                    ) {
                                        Icon(
                                            Icons.Default.Close,
                                            contentDescription = "Dismiss error",
                                            modifier = Modifier.size(16.dp)
                                        )
                                    }
                                }
                            }
                        }

                        HorizontalDivider()
                    }
                },
                bottomBar = {
                    StackWorkbenchDock(
                        pills = stackPills,
                        selectedSlot = selectedSlot,
                        expanded = stackExpanded,
                        inspectedTree = inspectedTree,
                        suggestedWords = suggestedWords,
                        isWorkspace = isWorkspace,
                        hasLocalInput = hasLocalInput,
                        isKcatsMode = isKcatsMode,
                        composerText = composerText,
                        weaveTitle = currentSummary?.title ?: "",
                        isRecording = isRecording,
                        recordingElapsedMs = recordingElapsedMs,
                        recordingBars = recordingBars,
                        uiCallbacks = uiCallbacks,
                        onDockTopYChanged = { y -> dockTopRootY = y },
                        onPillDragUpdate = { pill, rootPos ->
                            draggingPill = pill
                            dragRootOffset = rootPos
                        },
                        onPillDropAtRoot = { slotIdx, rootPos ->
                            if (!isWorkspace && hasLocalInput && rootPos.y < dockTopRootY) {
                                scope.launch(Dispatchers.IO) {
                                    val outcome = node.sendStackSlotToWeave(slotIdx.toUInt(), cidNonNull)
                                    withContext(Dispatchers.Main) {
                                        errorBanner = if (outcome.ok) null else outcome.errorMessage
                                        refreshTick++
                                    }
                                }
                            }
                        },
                        onSendSlotToWeave = { slotIdx ->
                            if (!isWorkspace && hasLocalInput) {
                                scope.launch(Dispatchers.IO) {
                                    val outcome = node.sendStackSlotToWeave(slotIdx.toUInt(), cidNonNull)
                                    withContext(Dispatchers.Main) {
                                        errorBanner = if (outcome.ok) null else outcome.errorMessage
                                        refreshTick++
                                    }
                                }
                            }
                        },
                        onToggleExpand = { stackExpanded = !stackExpanded },
                        onSelectSlot = { idx ->
                            if (stackExpanded && selectedSlot == idx) {
                                stackExpanded = false
                            } else {
                                selectedSlot = idx
                                stackExpanded = true
                            }
                        },
                        onDropSlot = { idx ->
                            scope.launch(Dispatchers.IO) {
                                node.dropSlot(idx.toUInt())
                                withContext(Dispatchers.Main) { refreshTick++ }
                            }
                        },
                        onReorderStack = { from, to ->
                            scope.launch(Dispatchers.IO) {
                                node.reorderStack(from.toUInt(), to.toUInt())
                                withContext(Dispatchers.Main) {
                                    selectedSlot = to.coerceAtLeast(0)
                                    refreshTick++
                                }
                            }
                        },
                        onPutIntoContainer = { valIdx, contIdx ->
                            scope.launch(Dispatchers.IO) {
                                node.putInto(valIdx.toUInt(), contIdx.toUInt())
                                withContext(Dispatchers.Main) { refreshTick++ }
                            }
                        },
                        onOpenHistory = { showHistorySheet = true },
                        onRunWord = { w ->
                            scope.launch(Dispatchers.IO) {
                                val outcome = node.evalKcats(cidNonNull, w)
                                withContext(Dispatchers.Main) {
                                    errorBanner = if (outcome.ok) null else outcome.errorMessage
                                    if (w in setOf("photos", "images", "contacts", "schemas", "peers", "jobs", "launch", "new-stream")) {
                                        stackExpanded = true
                                        selectedSlot = 0
                                    }
                                    refreshTick++
                                }
                            }
                        },
                        onToggleInputMode = {
                            if (!isWorkspace && hasLocalInput) {
                                isKcatsMode = !isKcatsMode
                            }
                        },
                        onComposerChange = { composerText = it },
                        onSubmitInput = {
                            val text = composerText.trim()
                            if (text.isNotEmpty()) {
                                composerText = ""
                                scope.launch(Dispatchers.IO) {
                                    if (isWorkspace || !hasLocalInput || isKcatsMode) {
                                        val outcome = node.evalKcats(cidNonNull, text)
                                        withContext(Dispatchers.Main) {
                                            errorBanner = if (outcome.ok) null else outcome.errorMessage
                                            refreshTick++
                                        }
                                    } else {
                                        node.sendToWeave(cidNonNull, text)
                                        withContext(Dispatchers.Main) {
                                            errorBanner = null
                                            refreshTick++
                                        }
                                    }
                                }
                            }
                        },
                        onStartVoiceRecording = { requestOrStartVoiceRecording() },
                        onStopVoiceRecording = {
                            scope.launch(Dispatchers.IO) {
                                val (sr, pcm) = voiceRecorder.stop()
                                val outcome = node.ingestVoiceNotePcm("Voice Note", sr.toUInt(), pcm)
                                withContext(Dispatchers.Main) {
                                    if (outcome.ok) {
                                        errorBanner = null
                                        statusBanner = "Saved Voice Note onto Stack (ToS)"
                                        stackExpanded = true
                                        selectedSlot = 0
                                        refreshTick++
                                    } else {
                                        errorBanner = outcome.errorMessage
                                    }
                                }
                            }
                        },
                        onCancelVoiceRecording = {
                            voiceRecorder.cancel()
                            statusBanner = "Canceled voice recording"
                        },
                        onOpenDocComposer = { showDocComposer = true },
                        onPickImage = { imagePickerLauncher.launch("image/*") },
                        onAttachFile = { filePickerLauncher.launch(arrayOf("*/*")) }
                    )
                }
            ) { innerPadding ->
                val hoveringWeave = !isWorkspace &&
                    hasLocalInput &&
                    draggingPill != null &&
                    dragRootOffset != null &&
                    dragRootOffset!!.y < dockTopRootY

                val dropBorderColor = when {
                    !hoveringWeave -> null
                    draggingPill?.canSendToWeave == true -> MaterialTheme.colorScheme.primary
                    else -> MaterialTheme.colorScheme.error
                }

                Box(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(innerPadding)
                        .background(MaterialTheme.colorScheme.background)
                        .then(
                            if (dropBorderColor != null) {
                                Modifier.border(
                                    width = 2.5.dp,
                                    color = dropBorderColor,
                                    shape = RoundedCornerShape(12.dp)
                                )
                            } else {
                                Modifier
                            }
                        )
                ) {
                    LazyColumn(
                        modifier = Modifier.fillMaxSize(),
                        contentPadding = PaddingValues(12.dp),
                        verticalArrangement = Arrangement.spacedBy(10.dp)
                    ) {
                        items(weaveItems, key = { it.id }) { item ->
                            UiTreeView(
                                tree = item.content,
                                callbacks = uiCallbacks,
                                modifier = Modifier.fillMaxWidth()
                            )
                        }
                    }

                    if (hoveringWeave && draggingPill != null) {
                        val canSend = draggingPill!!.canSendToWeave
                        Surface(
                            shape = RoundedCornerShape(14.dp),
                            color = if (canSend) {
                                MaterialTheme.colorScheme.primaryContainer
                            } else {
                                MaterialTheme.colorScheme.errorContainer
                            },
                            contentColor = if (canSend) {
                                MaterialTheme.colorScheme.onPrimaryContainer
                            } else {
                                MaterialTheme.colorScheme.onErrorContainer
                            },
                            shadowElevation = 4.dp,
                            modifier = Modifier
                                .align(Alignment.BottomCenter)
                                .padding(14.dp)
                        ) {
                            Text(
                                text = if (canSend) {
                                    "Release to send ${draggingPill!!.summary} to ${currentSummary?.title ?: cidNonNull}"
                                } else {
                                    "Local pipe (${draggingPill!!.summary}) cannot be sent to weave"
                                },
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)
                            )
                        }
                    }
                }
            }

            // Floating Ghost Pill while dragging from Stack Strip
            val ghostPill = draggingPill
            val ghostPos = dragRootOffset
            if (ghostPill != null && ghostPos != null) {
                Surface(
                    shape = RoundedCornerShape(12.dp),
                    color = MaterialTheme.colorScheme.surface,
                    border = BorderStroke(2.dp, MaterialTheme.colorScheme.primary),
                    shadowElevation = 10.dp,
                    modifier = Modifier.offset {
                        IntOffset(
                            x = (ghostPos.x - 90f).roundToInt().coerceAtLeast(8),
                            y = (ghostPos.y - 64f).roundToInt().coerceAtLeast(8)
                        )
                    }
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp)
                    ) {
                        TypeIconBadge(typeName = ghostPill.typeName, hue = ghostPill.typeHue)
                        Text(
                            text = ghostPill.summary,
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            maxLines = 1
                        )
                    }
                }
            }
        }
    }

    if (showNetDialog) {
        var peerAddrInput by remember { mutableStateOf("/dns6/home.jweiss.com/tcp/41017") }
        var meshFeedback by remember { mutableStateOf<String?>(null) }
        var bgMeshEnabled by remember {
            mutableStateOf(SubverseRuntime.isBackgroundMeshEnabled(context))
        }
        LaunchedEffect(Unit) {
            peerMesh = withContext(Dispatchers.IO) { node.peerMeshStatus() }
        }
        val pm = context.getSystemService(Context.POWER_SERVICE) as PowerManager
        val ignoringBatteryOpt = runCatching {
            pm.isIgnoringBatteryOptimizations(context.packageName)
        }.getOrDefault(false)

        AlertDialog(
            onDismissRequest = { showNetDialog = false },
            title = {
                Text(
                    when {
                        !netState.online -> "Offline · P2P Mesh"
                        peerMesh.connectedPeers.isEmpty() -> "No Peers (${netState.kind ?: "online"}) · P2P Mesh"
                        netState.metered -> "Connected (Metered) · P2P Mesh"
                        else -> "Connected (${netState.kind ?: "online"}) · P2P Mesh"
                    }
                )
            },
            text = {
                Column(
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        if (!netState.online) {
                            "No network connection. Messages and stream seals stay queued locally."
                        } else if (peerMesh.connectedPeers.isEmpty()) {
                            "Network is online (${netState.kind ?: "connected"}), but no P2P peers or relay are connected yet."
                        } else if (netState.metered) {
                            "Metered connection detected; mDNS + Relay circuit discovery active."
                        } else {
                            "Unmetered connection active; mDNS + Kademlia DHT + Relay sync active."
                        },
                        style = MaterialTheme.typography.bodySmall
                    )
                    HorizontalDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Column(modifier = Modifier.weight(1f).padding(end = 8.dp)) {
                            Text(
                                text = "Background Mesh Service",
                                style = MaterialTheme.typography.labelLarge
                            )
                            Text(
                                text = "Keep P2P relay & weaves active in background (uses 15m sync when off)",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                        Switch(
                            checked = bgMeshEnabled,
                            onCheckedChange = { checked ->
                                bgMeshEnabled = checked
                                SubverseRuntime.setBackgroundMeshEnabled(context, checked)
                            }
                        )
                    }
                    if (!ignoringBatteryOpt) {
                        TextButton(
                            onClick = {
                                runCatching {
                                    context.startActivity(
                                        Intent(
                                            Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS,
                                            Uri.parse("package:${context.packageName}")
                                        )
                                    )
                                }
                            }
                        ) {
                            Text("Allow Unrestricted Battery")
                        }
                    }
                    HorizontalDivider()
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        Text(
                            text = "Local Mesh Peer",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                        if (peerMesh.peerId.isBlank()) {
                            Text(
                                text = "initializing…",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace
                            )
                        } else {
                            CopyIdChip(
                                rawId = peerMesh.peerId,
                                label = "Local PeerId",
                                chipText = "📋 Copy PeerId"
                            )
                        }
                    }
                    Text(
                        text = "Role: ${peerMesh.relayRole} · NAT: ${peerMesh.natStatus} · Known: ${peerMesh.knownPeerCount}",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Text(
                        text = "Connected Peers (${peerMesh.connectedPeers.size}): " +
                            if (peerMesh.connectedPeers.isEmpty()) {
                                "none yet"
                            } else {
                                peerMesh.connectedPeers.joinToString(", ") { it.take(16) + "…" }
                            },
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace
                    )
                    if (peerMesh.listenAddrs.isNotEmpty()) {
                        Text(
                            text = "Listen: ${peerMesh.listenAddrs.take(3).joinToString(", ")}",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    OutlinedTextField(
                        value = peerAddrInput,
                        onValueChange = { peerAddrInput = it },
                        label = { Text("Relay or Peer Multiaddr") },
                        placeholder = { Text("/dns6/home.jweiss.com/tcp/41017") },
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                        modifier = Modifier.fillMaxWidth()
                    )
                    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        TextButton(
                            enabled = peerAddrInput.isNotBlank(),
                            onClick = {
                                val target = peerAddrInput.trim()
                                scope.launch(Dispatchers.IO) {
                                    val res = node.connectRelay(target)
                                    val updated = node.peerMeshStatus()
                                    withContext(Dispatchers.Main) {
                                        peerMesh = updated
                                        meshFeedback = if (res.ok) {
                                            "Relay circuit reserved ($target)"
                                        } else {
                                            res.errorMessage ?: "Relay connection failed"
                                        }
                                        refreshTick++
                                    }
                                }
                            }
                        ) {
                            Text("Connect Relay")
                        }
                        TextButton(
                            enabled = peerAddrInput.isNotBlank(),
                            onClick = {
                                val target = peerAddrInput.trim()
                                scope.launch(Dispatchers.IO) {
                                    val res = node.connectPeer(target)
                                    val updated = node.peerMeshStatus()
                                    withContext(Dispatchers.Main) {
                                        peerMesh = updated
                                        meshFeedback = if (res.ok) {
                                            "Dialed peer ($target)"
                                        } else {
                                            res.errorMessage ?: "Peer dial failed"
                                        }
                                        refreshTick++
                                    }
                                }
                            }
                        ) {
                            Text("Dial Peer")
                        }
                    }
                    if (!meshFeedback.isNullOrBlank()) {
                        Text(
                            text = meshFeedback!!,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.primary
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(onClick = { showNetDialog = false }) { Text("Close") }
            }
        )
    }

    if (showPersonaSheet) {
        val cid = activeWeaveId
        val currentAnon = weaves.find { it.weaveId == cid }?.isAnonymous == true
        var editedAddr by remember(shippingAddress) { mutableStateOf(shippingAddress) }
        val avatarBmp = rememberDecodedBitmap(publicIdentity.avatarBytes)
        val personaSheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)

        ModalBottomSheet(
            onDismissRequest = { showPersonaSheet = false },
            sheetState = personaSheetState
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .imePadding()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
                horizontalAlignment = Alignment.CenterHorizontally
            ) {
                if (avatarBmp != null) {
                    Image(
                        bitmap = avatarBmp,
                        contentDescription = publicIdentity.displayName,
                        contentScale = ContentScale.Crop,
                        modifier = Modifier
                            .size(64.dp)
                            .clip(CircleShape)
                    )
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        VisualHashBadge(
                            rootId = publicIdentity.address,
                            label = "Subverse Root ID",
                            size = 32.dp
                        )
                        Text(
                            text = publicIdentity.displayName,
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold
                        )
                    }
                } else {
                    VisualHashBadge(
                        rootId = publicIdentity.address,
                        label = "Subverse Root ID",
                        size = 64.dp
                    )
                    Text(
                        text = publicIdentity.displayName,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold
                    )
                }
                Text(
                    text = "Tap badge to copy · Long-press to inspect ID",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )
                if (delegationInfo.canUpgradeToDirect) {
                    OutlinedButton(
                        onClick = {
                            showPersonaSheet = false
                            showUpgradeDelegationDialog = true
                        },
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        val upgradeLabel = if (!delegationInfo.supportsChainDelegation) {
                            "🔑 Legacy 1-Hop Key · Upgrade for Multi-Device"
                        } else {
                            "🔗 ${delegationInfo.hopDepth}-hop Chained · Upgrade to 1-Hop Direct"
                        }
                        Text(upgradeLabel)
                    }
                } else {
                    Text(
                        text = "🛡️ ${delegationInfo.hopDepth.toInt().coerceAtLeast(1)}-hop Direct · ${delegationInfo.knownDeviceCount} Device(s)",
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.primary
                    )
                }
                Button(
                    onClick = {
                        showPersonaSheet = false
                        scope.launch(Dispatchers.IO) {
                            val st = node.startQrIntroduction()
                            withContext(Dispatchers.Main) {
                                qrIntroStatus = st
                                showQrIntroSheet = true
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("🤝 Introduce (Show / Scan QR)")
                }
                OutlinedButton(
                    onClick = {
                        introInitialPartyA = null
                        showPersonaSheet = false
                        showIntroduceContactsSheet = true
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("🔗 Introduce Contacts")
                }
                OutlinedButton(
                    onClick = {
                        showPersonaSheet = false
                        showLinkDeviceSheet = true
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("🔗 Link New Device")
                }

                HorizontalDivider()
                if (cid != null) {
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        FilterChip(
                            selected = currentAnon,
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    node.setPersonaAnonymous(cid, true)
                                    withContext(Dispatchers.Main) { refreshTick++ }
                                }
                            },
                            label = { Text("Anonymous Cloak") }
                        )
                        FilterChip(
                            selected = !currentAnon,
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    node.setPersonaAnonymous(cid, false)
                                    withContext(Dispatchers.Main) { refreshTick++ }
                                }
                            },
                            label = { Text("${publicIdentity.displayName} (Public)") }
                        )
                    }
                }
                OutlinedTextField(
                    value = editedAddr,
                    onValueChange = { editedAddr = it },
                    label = { Text("Private Vault Shipping Address") },
                    modifier = Modifier.fillMaxWidth()
                )
                TextButton(
                    onClick = {
                        scope.launch(Dispatchers.IO) {
                            node.setShippingAddress(editedAddr)
                            withContext(Dispatchers.Main) { refreshTick++ }
                        }
                        showPersonaSheet = false
                    },
                    modifier = Modifier.align(Alignment.End)
                ) {
                    Text("Save")
                }
            }
        }
    }

    if (showQrIntroSheet) {
        QrIntroduceSheet(
            node = node,
            qrStage = qrIntroStatus,
            onDismiss = {
                showQrIntroSheet = false
                scope.launch(Dispatchers.IO) {
                    node.cancelQrIntroduction()
                    withContext(Dispatchers.Main) { refreshTick++ }
                }
            },
            onConfirmedWeave = { targetWid ->
                showQrIntroSheet = false
                if (!targetWid.isNullOrBlank()) {
                    activeWeaveId = targetWid
                }
                refreshTick++
            }
        )
    }

    if (showLinkDeviceSheet) {
        LinkNewDeviceSheet(
            node = node,
            pairStage = pairStage,
            onDismiss = {
                showLinkDeviceSheet = false
                scope.launch(Dispatchers.IO) {
                    node.cancelDevicePairing()
                    withContext(Dispatchers.Main) { refreshTick++ }
                }
            },
            onPaired = {
                showLinkDeviceSheet = false
                refreshTick++
            }
        )
    }

    if (showUpgradeDelegationDialog) {
        UpgradeDelegationDialog(
            node = node,
            info = delegationInfo,
            onDismiss = { showUpgradeDelegationDialog = false },
            onUpgraded = {
                showUpgradeDelegationDialog = false
                refreshTick++
            }
        )
    }

    pendingOnlineInvite?.let { invite ->
        OnlineIntroConfirmDialog(
            invite = invite,
            onDismiss = { pendingOnlineInvite = null },
            onConfirm = { localName, introPolicy ->
                val invId = invite.inviteId
                pendingOnlineInvite = null
                scope.launch(Dispatchers.IO) {
                    val out = node.acceptIntroduction(invId, localName, introPolicy)
                    withContext(Dispatchers.Main) {
                        if (!out.ok) errorBanner = out.errorMessage
                        refreshTick++
                    }
                }
            }
        )
    }

    if (showDocComposer) {
        MarkdownDocComposerDialog(
            node = node,
            stackPills = stackPills,
            callbacks = uiCallbacks,
            onDismiss = { showDocComposer = false },
            onSavedToStack = { savedTitle ->
                showDocComposer = false
                errorBanner = null
                statusBanner = "Saved Document '$savedTitle' onto Stack (ToS)"
                stackExpanded = true
                selectedSlot = 0
                refreshTick++
            }
        )
    }

    docReaderState?.let { dr ->
        DocumentReaderDialog(
            docId = dr.docId,
            tree = dr.tree,
            relations = dr.relations,
            initialAnchor = dr.initialAnchor,
            callbacks = uiCallbacks,
            onDismiss = { docReaderState = null },
            onBackInHistory = if (dr.history.isNotEmpty()) {
                {
                    val prev = dr.history.last()
                    val rest = dr.history.dropLast(1)
                    docReaderState = dr.copy(history = rest)
                    openDocumentReader(
                        itemHandle = prev.first,
                        docId = prev.second,
                        initialAnchor = null,
                        pushHistory = false
                    )
                }
            } else {
                null
            }
        )
    }

    relationsModalState?.let { rm ->
        ItemRelationsDialog(
            view = rm.view,
            targetTree = rm.targetTree,
            callbacks = uiCallbacks,
            onDismiss = { relationsModalState = null }
        )
    }

    respondModalState?.let { draft ->
        val tosPill = stackPills.firstOrNull()
        RespondDialog(
            targetSummary = draft.targetSummary,
            targets = draft.targets,
            hasStackTos = tosPill != null,
            stackTosSummary = tosPill?.summary,
            errorMessage = draft.errorMessage,
            onDismiss = { respondModalState = null },
            onSubmitText = { opt, replyText ->
                scope.launch(Dispatchers.IO) {
                    val out = node.sendResponse(
                        draft.targetHandle,
                        opt.kind,
                        opt.targetId,
                        replyText,
                        null
                    )
                    withContext(Dispatchers.Main) {
                        if (out.ok) {
                            respondModalState = null
                            errorBanner = null
                            statusBanner = "Published response → ${opt.label}"
                            refreshTick++
                        } else {
                            respondModalState = draft.copy(errorMessage = out.errorMessage)
                        }
                    }
                }
            },
            onSubmitStackTos = { opt ->
                scope.launch(Dispatchers.IO) {
                    val out = node.sendResponse(
                        draft.targetHandle,
                        opt.kind,
                        opt.targetId,
                        "",
                        0u
                    )
                    withContext(Dispatchers.Main) {
                        if (out.ok) {
                            respondModalState = null
                            errorBanner = null
                            statusBanner = "Published Stack ToS response → ${opt.label}"
                            refreshTick++
                        } else {
                            respondModalState = draft.copy(errorMessage = out.errorMessage)
                        }
                    }
                }
            }
        )
    }

    lightboxImage?.let { (imgTitle, imgBytes) ->
        ImageLightboxDialog(
            title = imgTitle,
            bytes = imgBytes,
            onDismiss = { lightboxImage = null }
        )
    }

    if (showIntroduceContactsSheet) {
        IntroduceContactsSheet(
            node = node,
            contacts = trustedContacts,
            initialPartyAAddress = introInitialPartyA,
            onDismiss = { showIntroduceContactsSheet = false },
            onSent = {
                showIntroduceContactsSheet = false
                refreshTick++
            }
        )
    }

    if (showHistorySheet) {
        ModalBottomSheet(onDismissRequest = { showHistorySheet = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Text("REPL Command History", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
                if (historyEntries.isEmpty()) {
                    Text("No commands recorded yet.", style = MaterialTheme.typography.bodySmall)
                } else {
                    LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                        items(historyEntries.reversed()) { h ->
                            Surface(
                                shape = RoundedCornerShape(10.dp),
                                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Column(modifier = Modifier.padding(10.dp)) {
                                    Text(h.actionLabel, style = MaterialTheme.typography.labelSmall)
                                    Text(
                                        text = "> ${h.kcatsSource}",
                                        fontFamily = FontFamily.Monospace,
                                        style = MaterialTheme.typography.bodySmall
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

private data class DocReaderUiState(
    val docId: String,
    val itemHandle: String?,
    val tree: UiTree,
    val relations: ItemRelationsView,
    val initialAnchor: String?,
    val history: List<Pair<String?, String>>
)

private data class RelationsUiState(
    val view: ItemRelationsView,
    val targetTree: UiTree?
)

private data class RespondUiState(
    val targetHandle: String,
    val targetSummary: String,
    val targets: List<ResponseTargetOption>,
    val errorMessage: String? = null
)

private data class RefreshSnapshot(
    val weaves: List<WeaveSummary>,
    val items: List<WeaveItem>,
    val pills: List<StackPill>,
    val safeSlot: Int,
    val tree: UiTree?,
    val words: List<SuggestedWord>,
    val history: List<HistoryEntry>,
    val shippingAddress: String,
    val peerMesh: PeerMeshStatus,
    val onboarding: OnboardingStatus,
    val publicIdentity: PublicIdentity,
    val qrStage: QrIntroStage,
    val pairStage: PairDeviceStage,
    val delegationInfo: DeviceDelegationInfo,
    val provenance: ContactProvenance?,
    val openDocRefresh: Pair<UiTree?, ItemRelationsView>? = null,
    val openRelRefresh: Pair<UiTree?, ItemRelationsView>? = null,
    val pendingIntros: List<PendingIntroView>,
    val trustedContacts: List<ContactProvenance>
)

@Composable
private fun WeavesScreen(
    weaves: List<WeaveSummary>,
    pendingIntros: List<PendingIntroView>,
    identity: PublicIdentity,
    netState: HostNetworkState,
    peerCount: Int,
    onOpenWeave: (String) -> Unit,
    onOpenNetDialog: () -> Unit,
    onOpenPersona: () -> Unit
) {
    Scaffold(
        topBar = {
            Column(modifier = Modifier.background(MaterialTheme.colorScheme.surface)) {
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 12.dp),
                        horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Text("Weaves", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        ReceptionBarsButton(netState = netState, peerCount = peerCount, onClick = onOpenNetDialog)
                        PersonaBadgeButton(isAnonymous = false, identity = identity, onClick = onOpenPersona)
                    }
                }
                HorizontalDivider()
            }
        }
    ) { padding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(padding)
                .background(MaterialTheme.colorScheme.background)
        ) {
            items(weaves, key = { it.weaveId }) { w ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenWeave(w.weaveId) }
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    val peerRoot = w.peerRootAddress?.takeIf { it.isNotBlank() }
                    if (peerRoot != null) {
                        VisualHashBadge(
                            rootId = peerRoot,
                            label = "${w.title} Root ID",
                            size = 44.dp,
                            onClickOverride = { onOpenWeave(w.weaveId) }
                        )
                    } else {
                        Surface(
                            shape = CircleShape,
                            color = MaterialTheme.colorScheme.secondaryContainer,
                            modifier = Modifier.size(44.dp)
                        ) {
                            Box(contentAlignment = Alignment.Center) {
                                Text(w.avatarGlyph, style = MaterialTheme.typography.titleMedium)
                            }
                        }
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Row(
                                modifier = Modifier.weight(1f),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                Text(
                                    text = w.title,
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                if (w.weaveId != "workspace") {
                                    when {
                                        w.isMuted -> Text(
                                            text = "🔕",
                                            style = MaterialTheme.typography.labelSmall
                                        )
                                        !w.notifyInherited -> Text(
                                            text = "⚡",
                                            style = MaterialTheme.typography.labelSmall
                                        )
                                    }
                                }
                                val pendingCount = pendingIntros.count { it.introducerWeaveId == w.weaveId }
                                if (pendingCount > 0) {
                                    Surface(
                                        shape = CircleShape,
                                        color = MaterialTheme.colorScheme.primaryContainer
                                    ) {
                                        Text(
                                            text = "🔗 $pendingCount",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onPrimaryContainer,
                                            fontWeight = FontWeight.SemiBold,
                                            modifier = Modifier.padding(horizontal = 6.dp, vertical = 2.dp)
                                        )
                                    }
                                }
                            }
                            if (w.isAnonymous) {
                                Text(
                                    text = "Anon",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                        Text(
                            text = w.preview,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis
                        )
                    }
                }
                HorizontalDivider()
            }
        }
    }
}
