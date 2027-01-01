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
import android.os.SystemClock
import android.provider.Settings
import android.widget.Toast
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
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.GridView
import androidx.compose.material.icons.filled.TableChart
import androidx.compose.material.icons.filled.ViewList
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.toArgb
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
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
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.audio.AndroidVoicePlayer
import org.skyrod.subverse.audio.AndroidVoiceRecorder
import org.skyrod.subverse.ffi.CollectionMode
import org.skyrod.subverse.ffi.ActiveLocationShareInfo
import org.skyrod.subverse.ffi.ContactProvenance
import org.skyrod.subverse.ffi.DeviceDelegationInfo
import org.skyrod.subverse.ffi.HistoryEntry
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.IdentityProfileView
import org.skyrod.subverse.ffi.IdentityResolutionView
import org.skyrod.subverse.ffi.ItemRelationsView
import org.skyrod.subverse.ffi.IntroIdentityChoice
import org.skyrod.subverse.ffi.IntroPolicy
import org.skyrod.subverse.ffi.NodeEvent
import org.skyrod.subverse.ffi.OnboardingStage
import org.skyrod.subverse.ffi.OnboardingStatus
import org.skyrod.subverse.ffi.PairDeviceStage
import org.skyrod.subverse.ffi.ParsedProfileDraft
import org.skyrod.subverse.ffi.PeerMeshStatus
import org.skyrod.subverse.ffi.PendingIntroView
import org.skyrod.subverse.ffi.PersonaInfo
import org.skyrod.subverse.ffi.PublicIdentity
import org.skyrod.subverse.ffi.QrIntroStage
import org.skyrod.subverse.ffi.ResponseTargetOption
import org.skyrod.subverse.ffi.SchemaSummary
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.StarterWeaveInfo
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.UiKind
import org.skyrod.subverse.ffi.UiTree
import org.skyrod.subverse.ffi.WeaveItem
import org.skyrod.subverse.ffi.WeavePersonaStatus
import org.skyrod.subverse.ffi.WeaveScopeView
import org.skyrod.subverse.ffi.WeaveSummary
import org.skyrod.subverse.ffi.WordCompletion
import org.skyrod.subverse.ffi.WordModuleCount
import org.skyrod.subverse.ui.DocumentReaderDialog
import org.skyrod.subverse.ui.CopyIdChip
import org.skyrod.subverse.ui.GettingStartedScreen
import org.skyrod.subverse.ui.IdentityResolutionDialog
import org.skyrod.subverse.ui.ImageLightboxDialog
import org.skyrod.subverse.ui.InlineRespondState
import org.skyrod.subverse.ui.ItemRelationsDialog
import org.skyrod.subverse.ui.IntroPolicySelector
import org.skyrod.subverse.ui.IntroduceContactsSheet
import org.skyrod.subverse.ui.LinkNewDeviceSheet
import org.skyrod.subverse.ui.MarkdownDocComposerDialog
import org.skyrod.subverse.ui.OnlineIntroConfirmDialog
import org.skyrod.subverse.ui.PersonaBadgeButton
import org.skyrod.subverse.ui.IdentityProfileOverlaySheet
import org.skyrod.subverse.ui.PersonaProfileSheet
import org.skyrod.subverse.ui.PersonalWorkspaceBody
import org.skyrod.subverse.ui.ProfileSheetMode
import org.skyrod.subverse.ui.QrIntroduceSheet
import org.skyrod.subverse.ui.ReceptionBarsButton
import org.skyrod.subverse.ui.StackWorkbenchDock
import org.skyrod.subverse.ui.TypeIconBadge
import org.skyrod.subverse.ui.UiRenderCallbacks
import org.skyrod.subverse.ui.UiTreeView
import org.skyrod.subverse.ui.VisualHashBadge
import org.skyrod.subverse.ui.WorkspaceHelpButton
import org.skyrod.subverse.ui.WorkspaceHelpDialog
import org.skyrod.subverse.ui.isEmptyListPill
import org.skyrod.subverse.ui.rememberDecodedBitmap
import org.skyrod.subverse.ui.scanKcatsDraftPrefix
import org.skyrod.subverse.ui.shouldShowKcatsWordHints
import org.skyrod.subverse.ui.stackPillDisplaySummary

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

        val appCtx = applicationContext
        SubverseNotifications.ensureChannels(appCtx)
        SubverseRuntime.syncBackgroundSchedule(appCtx)

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            !SubverseNotifications.canPostNotifications(this)
        ) {
            requestNotificationPermission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }

        val initialShareIntent = if (savedInstanceState == null) intent else null
        handleOpenWeaveIntent(intent)

        setContent {
            SubverseTheme {
                var readyPair by remember { mutableStateOf(SubverseRuntime.peek()) }
                LaunchedEffect(Unit) {
                    val pair = readyPair ?: withContext(Dispatchers.IO) {
                        SubverseRuntime.ensure(appCtx)
                    }.also { readyPair = it }
                    if (initialShareIntent != null) {
                        SubverseRuntime.ingestShareIntent(appCtx, pair.second, initialShareIntent)
                    }
                }
                val activePair = readyPair
                if (activePair != null) {
                    SubverseApp(node = activePair.second, host = activePair.first)
                } else {
                    Surface(
                        modifier = Modifier.fillMaxSize(),
                        color = MaterialTheme.colorScheme.background
                    ) {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center
                        ) {
                            Column(
                                horizontalAlignment = Alignment.CenterHorizontally,
                                verticalArrangement = Arrangement.spacedBy(16.dp)
                            ) {
                                CircularProgressIndicator()
                                Text(
                                    text = "Opening Subverse…",
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                    }
                }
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
        handleOpenWeaveIntent(intent)
        val appCtx = applicationContext
        SubverseRuntime.ioScope.launch {
            val (_, subverseNode) = SubverseRuntime.ensure(appCtx)
            SubverseRuntime.ingestShareIntent(appCtx, subverseNode, intent)
        }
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

    var activeWeaveId by remember { mutableStateOf<String?>(null) }
    var refreshTick by remember { mutableIntStateOf(0) }
    var activeWeaveTick by remember { mutableIntStateOf(0) }
    var weaveListTick by remember { mutableIntStateOf(0) }
    var stackTick by remember { mutableIntStateOf(0) }
    var meshTick by remember { mutableIntStateOf(0) }
    var qrTick by remember { mutableIntStateOf(0) }
    var pairTick by remember { mutableIntStateOf(0) }

    var weaves by remember { mutableStateOf<List<WeaveSummary>>(emptyList()) }
    var starterWeaves by remember { mutableStateOf<List<StarterWeaveInfo>>(emptyList()) }
    var loadedSchemas by remember { mutableStateOf<List<SchemaSummary>>(emptyList()) }
    var weaveItems by remember { mutableStateOf<List<WeaveItem>>(emptyList()) }
    var weaveScope by remember { mutableStateOf<WeaveScopeView?>(null) }
    var stackPills by remember { mutableStateOf<List<StackPill>>(emptyList()) }
    var selectedSlot by remember { mutableIntStateOf(0) }
    var stackExpanded by remember { mutableStateOf(false) }
    var inspectedTree by remember { mutableStateOf<UiTree?>(null) }
    var suggestedWords by remember { mutableStateOf<List<SuggestedWord>>(emptyList()) }
    var wordModules by remember { mutableStateOf<List<WordModuleCount>>(emptyList()) }
    var draftProjectedTypes by remember { mutableStateOf<List<String>>(emptyList()) }
    var wordCompletions by remember { mutableStateOf<List<WordCompletion>>(emptyList()) }
    var historyEntries by remember { mutableStateOf<List<HistoryEntry>>(emptyList()) }

    var isKcatsMode by remember { mutableStateOf(false) }
    var feedPinnedToBottom by remember { mutableStateOf(true) }
    var feedUnreadBelowCount by remember { mutableIntStateOf(0) }
    var feedForceFollowUntilMs by remember { mutableLongStateOf(0L) }
    val markWeaveUserSubmit: () -> Unit = {
        if (activeWeaveId != null && activeWeaveId != "workspace") {
            feedPinnedToBottom = true
            feedUnreadBelowCount = 0
            feedForceFollowUntilMs = SystemClock.uptimeMillis() + 2500L
        }
    }
    var composerText by remember { mutableStateOf("") }
    var composerCursor by remember { mutableIntStateOf(0) }
    var errorBanner by remember { mutableStateOf<String?>(null) }
    var statusBanner by remember { mutableStateOf<String?>(null) }
    var showContactInfo by remember { mutableStateOf(false) }
    var showWorkspaceHelp by remember { mutableStateOf(false) }
    var showNetDialog by remember { mutableStateOf(false) }
    var showPersonaSheet by remember { mutableStateOf(false) }
    var showHistorySheet by remember { mutableStateOf(false) }
    var showQrIntroSheet by remember { mutableStateOf(false) }
    var showLinkDeviceSheet by remember { mutableStateOf(false) }
    var pendingOnlineInvite by remember { mutableStateOf<UiKind.IntroInvite?>(null) }
    var showDocComposer by remember { mutableStateOf(false) }
    var showLocationShareTarget by remember { mutableStateOf<Pair<Boolean, String?>>(false to null) }
    var locationShareBusy by remember { mutableStateOf(false) }
    var activeLocationShares by remember { mutableStateOf<List<ActiveLocationShareInfo>>(emptyList()) }
    var docReaderState by remember { mutableStateOf<DocReaderUiState?>(null) }
    var relationsModalState by remember { mutableStateOf<RelationsUiState?>(null) }
    var respondModalState by remember { mutableStateOf<RespondUiState?>(null) }
    var lightboxImage by remember { mutableStateOf<Pair<String, ByteArray>?>(null) }
    var inspectedProgram by remember { mutableStateOf<Pair<String, String>?>(null) }
    var confirmDeleteWeave by remember { mutableStateOf<Pair<String, String>?>(null) }
    var personas by remember { mutableStateOf<List<PersonaInfo>>(emptyList()) }
    var activePersona by remember { mutableStateOf<PersonaInfo?>(null) }
    var activeWeavePersonaStatus by remember { mutableStateOf<WeavePersonaStatus?>(null) }
    var weavePersonaStatuses by remember { mutableStateOf<Map<String, WeavePersonaStatus>>(emptyMap()) }
    var profileSheetState by remember { mutableStateOf<Pair<ProfileSheetMode, ParsedProfileDraft?>?>(null) }

    val voiceRecorder = remember { AndroidVoiceRecorder() }
    val voicePlayer = remember(context) { AndroidVoicePlayer(context) }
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

    val pimPermissionLauncher = rememberLauncherForActivityResult(
        ActivityResultContracts.RequestMultiplePermissions()
    ) { results ->
        host.pimBridge.onPermissionsResult(results)
    }

    DisposableEffect(host, pimPermissionLauncher) {
        host.pimBridge.attachPermissionRequester { perms ->
            pimPermissionLauncher.launch(perms)
        }
        onDispose {
            host.pimBridge.detachPermissionRequester()
        }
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
    var identityResolutionModal by remember { mutableStateOf<IdentityResolutionView?>(null) }
    var identityOverlayModal by remember { mutableStateOf<IdentityProfileView?>(null) }
    var pendingIntros by remember { mutableStateOf<List<PendingIntroView>>(emptyList()) }
    var trustedContacts by remember { mutableStateOf<List<ContactProvenance>>(emptyList()) }
    var peerMesh by remember {
        mutableStateOf(
            PeerMeshStatus(
                peerId = "",
                listenAddrs = emptyList(),
                connectedPeers = emptyList(),
                natStatus = "unknown",
                relayRole = "client",
                knownPeerCount = 0u,
                reachabilityLabel = "Connecting Relay…",
                isDirectReachable = false,
                activeRelaysForUs = emptyList(),
                targetRelaysForUs = 0u,
                relayingForOthersPeers = 0u,
                relayingForOthersCircuits = 0u,
                relayPauseReason = null,
                providedCount = 0u,
                lanPeerCount = 0u,
                recentSyncs = emptyList()
            )
        )
    }

    var dockTopRootY by remember { mutableFloatStateOf(Float.MAX_VALUE) }
    var draggingPill by remember { mutableStateOf<StackPill?>(null) }
    var dragRootOffset by remember { mutableStateOf<Offset?>(null) }

    val currentActiveWeaveId by rememberUpdatedState(activeWeaveId)

    LaunchedEffect(lifecycleOwner, host) {
        lifecycleOwner.lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            refreshTick++
            var lastWeaveMs = SystemClock.uptimeMillis()
            var pendingWeaveJob: Job? = null
            var pendingActiveWeaveDirty = false
            var lastStackMs = SystemClock.uptimeMillis()
            var pendingStackJob: Job? = null
            var lastMeshMs = SystemClock.uptimeMillis()
            var pendingMeshJob: Job? = null

            host.events.collect { ev ->
                val now = SystemClock.uptimeMillis()
                when (ev) {
                    is NodeEvent.WeaveUpdated -> {
                        val hitsActive = ev.weaveId == currentActiveWeaveId
                        val elapsed = now - lastWeaveMs
                        if (elapsed >= 100L && pendingWeaveJob?.isActive != true) {
                            lastWeaveMs = now
                            weaveListTick++
                            if (hitsActive) {
                                activeWeaveTick++
                            }
                        } else {
                            if (hitsActive) {
                                pendingActiveWeaveDirty = true
                            }
                            if (pendingWeaveJob?.isActive != true) {
                                pendingWeaveJob = launch {
                                    delay((100L - elapsed).coerceAtLeast(25L))
                                    lastWeaveMs = SystemClock.uptimeMillis()
                                    val bumpActive = pendingActiveWeaveDirty
                                    pendingActiveWeaveDirty = false
                                    weaveListTick++
                                    if (bumpActive) {
                                        activeWeaveTick++
                                    }
                                }
                            }
                        }
                    }

                    is NodeEvent.StackChanged -> {
                        val elapsed = now - lastStackMs
                        if (elapsed >= 80L && pendingStackJob?.isActive != true) {
                            lastStackMs = now
                            stackTick++
                        } else if (pendingStackJob?.isActive != true) {
                            pendingStackJob = launch {
                                delay((80L - elapsed).coerceAtLeast(20L))
                                lastStackMs = SystemClock.uptimeMillis()
                                stackTick++
                            }
                        }
                    }

                    is NodeEvent.NetworkChanged, is NodeEvent.PeersChanged -> {
                        val elapsed = now - lastMeshMs
                        if (elapsed >= 500L && pendingMeshJob?.isActive != true) {
                            lastMeshMs = now
                            meshTick++
                        } else if (pendingMeshJob?.isActive != true) {
                            pendingMeshJob = launch {
                                delay((500L - elapsed).coerceAtLeast(100L))
                                lastMeshMs = SystemClock.uptimeMillis()
                                meshTick++
                            }
                        }
                    }

                    NodeEvent.QrIntroChanged -> qrTick++
                    NodeEvent.DevicePairChanged -> pairTick++
                    NodeEvent.OnboardingChanged -> refreshTick++
                    is NodeEvent.Notify -> Unit
                }
            }
        }
    }

    LaunchedEffect(Unit) {
        SubverseRuntime.openWeaveEvents.collect { targetId ->
            showContactInfo = false
            errorBanner = null
            activeWeaveId = targetId
            SubverseNotifications.cancelForWeave(context, targetId)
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

    var lastOwnerSyncedWeaveId by remember { mutableStateOf<String?>(null) }

    // 1. Fast-path active conversation scope & feed loader (never blocked by mesh/schemas/REPL).
    LaunchedEffect(activeWeaveId, activeWeaveTick, refreshTick) {
        val wid = activeWeaveId
        if (wid == null) {
            lastOwnerSyncedWeaveId = null
            weaveScope = null
            weaveItems = emptyList()
            activeProvenance = null
            activeWeavePersonaStatus = null
            return@LaunchedEffect
        }
        val isWs = wid == "workspace"
        val needOwnerSelect = !isWs && wid != lastOwnerSyncedWeaveId
        val (scopeView, items) = withContext(Dispatchers.IO) {
            if (needOwnerSelect) {
                runCatching { node.selectWeaveAsOwner(wid) }
            }
            val sv = if (!isWs) node.weaveScopeView(wid) else null
            val it = if (sv == null) node.weaveItems(wid) else emptyList()
            sv to it
        }
        lastOwnerSyncedWeaveId = wid
        weaveScope = scopeView
        weaveItems = items

        val curDoc = docReaderState
        val curRel = relationsModalState
        val needStarterWords = !isWs &&
            (scopeView?.items.isNullOrEmpty()) &&
            scopeView?.focusId == null &&
            !isKcatsMode
        val meta = withContext(Dispatchers.IO) {
            val prov = if (!isWs) node.contactProvenance(wid) else null
            val curWeavePersona = node.weavePersonaStatus(wid)
            val ownerPersonaRefresh = if (needOwnerSelect) {
                node.activePersona() to node.publicIdentity()
            } else {
                null
            }
            val starterWords = if (needStarterWords) {
                node.suggestWordsForDraft(wid, "")
            } else {
                null
            }
            val openDoc = curDoc?.let { dr ->
                val updatedTree = dr.docId.takeIf { it.isNotBlank() }?.let { node.inspectItemByHandleOrId(it) }
                    ?: dr.itemHandle?.let { node.inspectItemByHandleOrId(it) }
                val updatedRel = node.inspectItemRelations(dr.docId)
                updatedTree to updatedRel
            }
            val openRel = curRel?.let { rm ->
                val tid = rm.view.targetId
                node.inspectItemByHandleOrId(tid) to node.inspectItemRelations(tid)
            }
            ActiveWeaveMetaSnapshot(prov, curWeavePersona, ownerPersonaRefresh, starterWords, openDoc, openRel)
        }
        activeProvenance = meta.provenance
        activeWeavePersonaStatus = meta.weavePersonaStatus
        meta.ownerPersonaRefresh?.let { (ap, pubId) ->
            activePersona = ap
            publicIdentity = pubId
        }
        meta.starterWords?.let { sw ->
            suggestedWords = sw.words
            wordModules = sw.modules
        }
        meta.openDocRefresh?.let { (t, rel) ->
            docReaderState = docReaderState?.copy(tree = t ?: docReaderState!!.tree, relations = rel)
        }
        meta.openRelRefresh?.let { (t, rel) ->
            relationsModalState = relationsModalState?.copy(targetTree = t, view = rel)
        }
    }

    // 2. Weaves list, introductions & persona directory (background weave updates skip active scope rebuild).
    var lastFullDirectoryRefreshTick by remember { mutableIntStateOf(-1) }
    LaunchedEffect(weaveListTick, refreshTick) {
        val fullSync = refreshTick != lastFullDirectoryRefreshTick
        val prevIds = weaves.map { it.weaveId }
        val snap = withContext(Dispatchers.IO) {
            val weaveList = node.weaves()
            val idsChanged = weaveList.size != prevIds.size ||
                weaveList.indices.any { idx -> weaveList[idx].weaveId != prevIds[idx] }
            val pending = node.pendingIntroductions()
            if (fullSync || idsChanged || personas.isEmpty()) {
                val starters = node.starterWeaves()
                val trusted = node.trustedContacts()
                val personaList = node.personas()
                val curPersona = node.activePersona()
                val pubId = node.publicIdentity()
                val allWeavePersonas = if (personaList.size > 1) {
                    buildMap {
                        for (w in weaveList) {
                            node.weavePersonaStatus(w.weaveId)?.let { put(w.weaveId, it) }
                        }
                    }
                } else {
                    emptyMap()
                }
                WeaveDirectorySnapshot(
                    weaves = weaveList,
                    pendingIntros = pending,
                    starterWeaves = starters,
                    trustedContacts = trusted,
                    personas = personaList,
                    activePersona = curPersona,
                    publicIdentity = pubId,
                    weavePersonaStatuses = allWeavePersonas
                )
            } else {
                WeaveDirectorySnapshot(
                    weaves = weaveList,
                    pendingIntros = pending
                )
            }
        }
        lastFullDirectoryRefreshTick = refreshTick
        weaves = snap.weaves
        pendingIntros = snap.pendingIntros
        snap.starterWeaves?.let { starterWeaves = it }
        snap.trustedContacts?.let { trustedContacts = it }
        snap.personas?.let { personas = it }
        snap.activePersona?.let { activePersona = it }
        snap.publicIdentity?.let { publicIdentity = it }
        snap.weavePersonaStatuses?.let { weavePersonaStatuses = it }
    }

    // 3. Stack strip & slot inspector.
    val isWorkspaceActive = activeWeaveId == "workspace"
    LaunchedEffect(selectedSlot, stackExpanded, isWorkspaceActive, stackTick, refreshTick) {
        val (pills, safeSlot, tree, hist) = withContext(Dispatchers.IO) {
            val p = node.stackStrip()
            val slot = selectedSlot.coerceIn(0, (p.size - 1).coerceAtLeast(0))
            val t = if ((isWorkspaceActive || stackExpanded) && p.isNotEmpty()) {
                node.inspectSlot(slot.toUInt())
            } else {
                null
            }
            val h = node.commandHistory()
            StackSnapshot(p, slot, t, h)
        }
        stackPills = pills
        selectedSlot = safeSlot
        inspectedTree = tree
        historyEntries = hist
    }

    // 4. Independent peer mesh status (Tokio actor query never blocks UI or weave loading).
    LaunchedEffect(meshTick, refreshTick) {
        peerMesh = withContext(Dispatchers.IO) { node.peerMeshStatus() }
    }

    // 5. Lazy schema list (only needed in Workspace, History/Schemas sheet, or Help dialog).
    val needLoadedSchemas = isWorkspaceActive || showHistorySheet || showWorkspaceHelp
    LaunchedEffect(needLoadedSchemas, refreshTick) {
        if (needLoadedSchemas) {
            loadedSchemas = withContext(Dispatchers.IO) { node.loadedSchemas() }
        }
    }

    // 6. Onboarding, QR intro, and device pairing state.
    LaunchedEffect(qrTick, pairTick, refreshTick) {
        val (onb, qrSt, pairSt, delInfo) = withContext(Dispatchers.IO) {
            AuthStagesSnapshot(
                node.onboardingStatus(),
                node.qrIntroStatus(),
                node.devicePairStatus(),
                node.deviceDelegationInfo()
            )
        }
        onboardingStatus = onb
        if (qrSt is QrIntroStage.Confirming && qrIntroStatus !is QrIntroStage.Confirming) {
            showQrIntroSheet = true
        }
        qrIntroStatus = qrSt
        pairStage = pairSt
        delegationInfo = delInfo
    }

    // 7. kcats REPL draft suggestions & completions (keyed on boolean hasLocalInput, not full weaves list).
    val activeHasLocalInput = weaves.find { it.weaveId == activeWeaveId }?.hasLocalInput == true
    LaunchedEffect(
        activeWeaveId,
        activeHasLocalInput,
        isKcatsMode,
        composerText,
        composerCursor,
        stackTick,
        refreshTick
    ) {
        val wid = activeWeaveId
        val isWs = wid == "workspace"
        val effectiveKcats = shouldShowKcatsWordHints(
            isWorkspace = isWs,
            hasLocalInput = activeHasLocalInput,
            isKcatsMode = isKcatsMode
        )
        if (wid != null && effectiveKcats) {
            val draftBefore = composerText.substring(0, composerCursor.coerceIn(0, composerText.length))
            val (res, comps) = withContext(Dispatchers.IO) {
                val wordRes = node.suggestWordsForDraft(wid, draftBefore)
                val scan = scanKcatsDraftPrefix(draftBefore)
                val completions = if (!scan.inString && !scan.inComment && scan.trailingPrefix.isNotEmpty()) {
                    node.completeKcatsToken(wid, scan.trailingPrefix, draftBefore)
                } else {
                    emptyList()
                }
                wordRes to completions
            }
            suggestedWords = res.words
            wordModules = res.modules
            draftProjectedTypes = res.draftProjectedTypes
            wordCompletions = comps
        } else {
            wordCompletions = emptyList()
            draftProjectedTypes = emptyList()
        }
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
                withContext(Dispatchers.Main) {
                    selectedSlot = 0
                    if (activeWeaveId != "workspace") {
                        stackExpanded = true
                    }
                    refreshTick++
                }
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
        onPresentNativePim = { handle ->
            scope.launch(Dispatchers.IO) {
                val outcome = node.presentHandleInNativeApp(handle)
                if (!outcome.ok) {
                    withContext(Dispatchers.Main) {
                        val msg = outcome.errorMessage ?: "Could not open native app."
                        errorBanner = msg
                        Toast.makeText(context, msg, Toast.LENGTH_SHORT).show()
                    }
                }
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
            if (respondModalState?.targetHandle == handle) {
                respondModalState = null
            } else {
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
            }
        },
        inlineRespond = respondModalState?.let { draft ->
            val tosPill = stackPills.firstOrNull { it.canSendToWeave }
            InlineRespondState(
                targetHandle = draft.targetHandle,
                targetSummary = draft.targetSummary,
                targets = draft.targets,
                hasStackTos = tosPill != null,
                stackTosSummary = tosPill?.let { stackPillDisplaySummary(it) },
                errorMessage = draft.errorMessage
            )
        },
        onCancelRespond = { respondModalState = null },
        onSubmitRespondText = { opt, replyText ->
            val draft = respondModalState
            if (draft != null) {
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
            }
        },
        onSubmitRespondStackTos = { opt ->
            val draft = respondModalState
            if (draft != null) {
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
        onInspectIdentity = { signerId ->
            scope.launch(Dispatchers.IO) {
                val res = node.explainIdentityResolution(signerId, activeWeaveId)
                withContext(Dispatchers.Main) {
                    identityResolutionModal = res
                }
            }
        },
        onOpenIdentityProfile = { addr ->
            scope.launch(Dispatchers.IO) {
                val prof = node.identityProfile(addr)
                withContext(Dispatchers.Main) {
                    identityOverlayModal = prof
                }
            }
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
        },
        onFocusScope = { targetId ->
            val targetWid = activeWeaveId
            if (targetWid != null && targetWid != "workspace") {
                scope.launch(Dispatchers.IO) {
                    node.setWeaveFocus(targetWid, targetId)
                    withContext(Dispatchers.Main) { refreshTick++ }
                }
            }
        }
    )

    if (activeWeaveId == null) {
        WeavesScreen(
            weaves = weaves,
            starterWeaves = starterWeaves,
            pendingIntros = pendingIntros,
            identity = publicIdentity,
            activePersona = activePersona,
            personas = personas,
            weavePersonaStatuses = weavePersonaStatuses,
            netState = netState,
            peerMesh = peerMesh,
            onOpenWeave = { id ->
                showContactInfo = false
                errorBanner = null
                activeWeaveId = id
            },
            onEnableBatteryWeave = { batteryId, targetWeaveId ->
                scope.launch(Dispatchers.IO) {
                    val out = node.enableBatteryWeave(batteryId)
                    withContext(Dispatchers.Main) {
                        if (out.ok) {
                            errorBanner = null
                            statusBanner = "Added starter weave"
                            activeWeaveId = targetWeaveId
                        } else {
                            errorBanner = out.errorMessage ?: "Failed to add starter weave"
                        }
                        refreshTick++
                    }
                }
            },
            onUnhideWeave = { id ->
                scope.launch(Dispatchers.IO) {
                    val out = node.setWeaveHidden(id, false)
                    withContext(Dispatchers.Main) {
                        if (!out.ok) {
                            errorBanner = out.errorMessage ?: "Failed to unhide weave"
                        }
                        refreshTick++
                    }
                }
            },
            onOpenNetDialog = { showNetDialog = true },
            onOpenPersona = { showPersonaSheet = true }
        )
    } else {
        val cidNonNull = activeWeaveId!!
        val isWorkspace = cidNonNull == "workspace"
        val currentSummary = weaves.find { it.weaveId == cidNonNull }
        val starterFallback = starterWeaves.firstOrNull { it.weaveId == cidNonNull }
        val displayTitle = currentSummary?.title ?: starterFallback?.title ?: cidNonNull
        val hasLocalInput = currentSummary?.hasLocalInput == true

        BackHandler {
            showWorkspaceHelp = false
            draggingPill = null
            dragRootOffset = null
            if (!isWorkspace && weaveScope?.focusId != null) {
                scope.launch(Dispatchers.IO) {
                    val popped = node.popWeaveFocus(cidNonNull)
                    withContext(Dispatchers.Main) {
                        if (popped) {
                            refreshTick++
                        } else {
                            activeWeaveId = null
                        }
                    }
                }
            } else {
                activeWeaveId = null
            }
        }

        val dropStackSlot: (Int) -> Unit = { idx ->
            scope.launch(Dispatchers.IO) {
                node.dropSlot(idx.toUInt())
                withContext(Dispatchers.Main) { refreshTick++ }
            }
        }
        val reorderStackSlots: (Int, Int) -> Unit = { from, to ->
            scope.launch(Dispatchers.IO) {
                node.reorderStack(from.toUInt(), to.toUInt())
                withContext(Dispatchers.Main) {
                    selectedSlot = to.coerceAtLeast(0)
                    refreshTick++
                }
            }
        }
        val putSlotIntoContainerAction: (Int, Int) -> Unit = { valIdx, contIdx ->
            scope.launch(Dispatchers.IO) {
                val out = node.putInto(valIdx.toUInt(), contIdx.toUInt())
                withContext(Dispatchers.Main) {
                    errorBanner = if (out.ok) null else out.errorMessage
                    refreshTick++
                }
            }
        }
        val runKcatsWord: (String) -> Unit = { w ->
            markWeaveUserSubmit()
            scope.launch(Dispatchers.IO) {
                val outcome = node.evalKcats(cidNonNull, w)
                withContext(Dispatchers.Main) {
                    errorBanner = if (outcome.ok) null else outcome.errorMessage
                    if (outcome.ok) {
                        selectedSlot = 0
                    }
                    if (!isWorkspace && w in setOf("node", "peers", "launch", "stream", "weave")) {
                        stackExpanded = true
                        selectedSlot = 0
                    }
                    refreshTick++
                }
            }
        }
        val submitComposerInput: () -> Unit = {
            val text = composerText.trim()
            if (text.isNotEmpty()) {
                composerText = ""
                composerCursor = 0
                markWeaveUserSubmit()
                scope.launch(Dispatchers.IO) {
                    if (isWorkspace || !hasLocalInput || isKcatsMode) {
                        val outcome = node.evalKcats(cidNonNull, text)
                        withContext(Dispatchers.Main) {
                            errorBanner = if (outcome.ok) null else outcome.errorMessage
                            if (outcome.ok) {
                                selectedSlot = 0
                            }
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
        }
        val stopVoiceRecordingToStack: () -> Unit = {
            scope.launch(Dispatchers.IO) {
                val (sr, pcm) = voiceRecorder.stop()
                val outcome = node.ingestVoiceNotePcm("Voice Note", sr.toUInt(), pcm)
                withContext(Dispatchers.Main) {
                    if (outcome.ok) {
                        errorBanner = null
                        statusBanner = "Saved Voice Note onto Stack (ToS)"
                        if (!isWorkspace) {
                            stackExpanded = true
                        }
                        selectedSlot = 0
                        refreshTick++
                    } else {
                        errorBanner = outcome.errorMessage
                    }
                }
            }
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
                                .padding(horizontal = 4.dp, vertical = 3.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(2.dp),
                                modifier = Modifier.weight(1f)
                            ) {
                                IconButton(
                                    onClick = {
                                        showWorkspaceHelp = false
                                        activeWeaveId = null
                                    },
                                    modifier = Modifier.size(36.dp)
                                ) {
                                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Weaves")
                                }
                                val peerRoot = currentSummary?.peerRootAddress?.takeIf { it.isNotBlank() }
                                if (peerRoot != null) {
                                    VisualHashBadge(
                                        rootId = peerRoot,
                                        label = "${currentSummary?.title ?: "Contact"} Root ID",
                                        size = 28.dp
                                    )
                                }
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(8.dp))
                                        .clickable {
                                            if (isWorkspace) {
                                                showWorkspaceHelp = true
                                            } else {
                                                showContactInfo = !showContactInfo
                                            }
                                        }
                                        .padding(horizontal = 4.dp, vertical = 2.dp)
                                ) {
                                    if (peerRoot == null) {
                                        Surface(
                                            shape = CircleShape,
                                            color = MaterialTheme.colorScheme.secondaryContainer,
                                            modifier = Modifier.size(26.dp)
                                        ) {
                                            Box(contentAlignment = Alignment.Center) {
                                                Text(
                                                    text = currentSummary?.avatarGlyph ?: starterFallback?.icon ?: "💬",
                                                    style = MaterialTheme.typography.labelMedium
                                                )
                                            }
                                        }
                                    }
                                    Text(
                                        text = if (currentSummary != null && !isWorkspace && !currentSummary.isRunning) {
                                            "⏸ $displayTitle"
                                        } else {
                                            displayTitle
                                        },
                                        style = MaterialTheme.typography.titleSmall,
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
                                if (isWorkspace) {
                                    WorkspaceHelpButton(onClick = { showWorkspaceHelp = true })
                                }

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
                                    peerMesh = peerMesh,
                                    onClick = { showNetDialog = true }
                                )

                                PersonaBadgeButton(
                                    isAnonymous = activePersona?.isAnonymous == true || currentSummary?.isAnonymous == true,
                                    identity = publicIdentity,
                                    onClick = { showPersonaSheet = true }
                                )
                            }
                        }

                        val readOnlyStatus = activeWeavePersonaStatus?.takeIf { !it.writableByActive }
                        if (readOnlyStatus != null) {
                            val owner = readOnlyStatus.owner
                            Surface(
                                color = MaterialTheme.colorScheme.tertiaryContainer,
                                contentColor = MaterialTheme.colorScheme.onTertiaryContainer,
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 12.dp, vertical = 6.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                ) {
                                    Text(
                                        text = if (owner != null) {
                                            "Read-only as ${readOnlyStatus.activePersona.displayName} · Owned by ${owner.displayName}"
                                        } else {
                                            "Read-only as ${readOnlyStatus.activePersona.displayName}"
                                        },
                                        style = MaterialTheme.typography.labelSmall,
                                        modifier = Modifier.weight(1f)
                                    )
                                    if (owner != null) {
                                        TextButton(
                                            onClick = {
                                                scope.launch(Dispatchers.IO) {
                                                    val res = node.switchActivePersona(owner.rootAddress)
                                                    withContext(Dispatchers.Main) {
                                                        if (res.ok) {
                                                            errorBanner = null
                                                            statusBanner = "Acting as ${owner.displayName}"
                                                        } else {
                                                            errorBanner = res.errorMessage ?: "Failed to switch persona"
                                                        }
                                                        refreshTick++
                                                    }
                                                }
                                            },
                                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 0.dp)
                                        ) {
                                            Text("Switch", style = MaterialTheme.typography.labelSmall)
                                        }
                                    }
                                }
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
                                        SelectionContainer(modifier = Modifier.weight(1f)) {
                                            Column {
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
                                            SelectionContainer {
                                                Text(
                                                    text = viaLabel,
                                                    style = MaterialTheme.typography.labelMedium,
                                                    fontWeight = FontWeight.SemiBold,
                                                    color = MaterialTheme.colorScheme.primary
                                                )
                                            }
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
                                            Row(
                                                modifier = Modifier.fillMaxWidth(),
                                                horizontalArrangement = Arrangement.spacedBy(8.dp)
                                            ) {
                                                OutlinedButton(
                                                    onClick = {
                                                        showContactInfo = false
                                                        scope.launch(Dispatchers.IO) {
                                                            val prof = node.identityProfile(prov.address)
                                                            withContext(Dispatchers.Main) {
                                                                identityOverlayModal = prof
                                                            }
                                                        }
                                                    },
                                                    modifier = Modifier.weight(1f)
                                                ) {
                                                    Text("👤 Profile", maxLines = 1, overflow = TextOverflow.Ellipsis)
                                                }
                                                OutlinedButton(
                                                    onClick = {
                                                        introInitialPartyA = prov.address
                                                        showContactInfo = false
                                                        showIntroduceContactsSheet = true
                                                    },
                                                    modifier = Modifier.weight(1f)
                                                ) {
                                                    Text("🔗 Introduce…", maxLines = 1, overflow = TextOverflow.Ellipsis)
                                                }
                                                if (summary?.hasLocalInput == true) {
                                                    OutlinedButton(
                                                        onClick = {
                                                            showContactInfo = false
                                                            scope.launch(Dispatchers.IO) {
                                                                val offerOut = node.evalKcats(cidNonNull, "backup-offer")
                                                                if (!offerOut.ok) {
                                                                    withContext(Dispatchers.Main) {
                                                                        errorBanner = offerOut.errorMessage ?: "Failed to build BackupOffer"
                                                                        refreshTick++
                                                                    }
                                                                    return@launch
                                                                }
                                                                val sendOut = node.sendStackSlotToWeave(0u, cidNonNull)
                                                                withContext(Dispatchers.Main) {
                                                                    if (sendOut.ok) {
                                                                        errorBanner = null
                                                                        statusBanner = "Sent BackupOffer to ${prov.localName}"
                                                                    } else {
                                                                        errorBanner = sendOut.errorMessage ?: "Failed to send BackupOffer"
                                                                    }
                                                                    refreshTick++
                                                                }
                                                            }
                                                        },
                                                        modifier = Modifier.weight(1f)
                                                    ) {
                                                        Text("🛡️ Backup Offer", maxLines = 1, overflow = TextOverflow.Ellipsis)
                                                    }
                                                }
                                            }
                                        }
                                    }

                                    if (!isWorkspace && summary != null) {
                                        Row(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .horizontalScroll(rememberScrollState()),
                                            horizontalArrangement = Arrangement.spacedBy(6.dp)
                                        ) {
                                            OutlinedButton(
                                                onClick = {
                                                    val wasRunning = summary.isRunning
                                                    scope.launch(Dispatchers.IO) {
                                                        val out = if (wasRunning) {
                                                            node.pauseWeave(cidNonNull)
                                                        } else {
                                                            node.resumeWeave(cidNonNull)
                                                        }
                                                        withContext(Dispatchers.Main) {
                                                            if (out.ok) {
                                                                errorBanner = null
                                                                statusBanner = if (wasRunning) "Paused '${summary.title}'" else "Resumed '${summary.title}'"
                                                            } else {
                                                                errorBanner = out.errorMessage ?: "Failed to toggle weave"
                                                            }
                                                            refreshTick++
                                                        }
                                                    }
                                                },
                                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                            ) {
                                                Text(
                                                    if (summary.isRunning) "⏸ Pause" else "▶ Resume",
                                                    style = MaterialTheme.typography.labelSmall
                                                )
                                            }
                                            OutlinedButton(
                                                onClick = {
                                                    val nextHidden = !summary.isHidden
                                                    scope.launch(Dispatchers.IO) {
                                                        val out = node.setWeaveHidden(cidNonNull, nextHidden)
                                                        withContext(Dispatchers.Main) {
                                                            if (out.ok) {
                                                                errorBanner = null
                                                                statusBanner = if (nextHidden) "Hidden '${summary.title}'" else "Unhidden '${summary.title}'"
                                                            } else {
                                                                errorBanner = out.errorMessage ?: "Failed to update visibility"
                                                            }
                                                            refreshTick++
                                                        }
                                                    }
                                                },
                                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                            ) {
                                                Text(
                                                    if (summary.isHidden) "👁 Show" else "👁 Hide",
                                                    style = MaterialTheme.typography.labelSmall
                                                )
                                            }
                                            OutlinedButton(
                                                onClick = {
                                                    scope.launch(Dispatchers.IO) {
                                                        val src = node.inspectWeaveProgram(cidNonNull)
                                                        withContext(Dispatchers.Main) {
                                                            if (src != null) {
                                                                inspectedProgram = summary.title to src
                                                            } else {
                                                                statusBanner = "No kcats program attached to '${summary.title}'"
                                                            }
                                                        }
                                                    }
                                                },
                                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                            ) {
                                                Text("📜 Program", style = MaterialTheme.typography.labelSmall)
                                            }
                                            if (summary.isDeletable) {
                                                OutlinedButton(
                                                    onClick = {
                                                        confirmDeleteWeave = cidNonNull to summary.title
                                                    },
                                                    contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                                ) {
                                                    Text(
                                                        "🗑 Delete",
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = MaterialTheme.colorScheme.error
                                                    )
                                                }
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

                                        SelectionContainer {
                                            Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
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
                                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    SelectionContainer(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = statusBanner ?: "",
                                            style = MaterialTheme.typography.bodySmall,
                                            maxLines = 2,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                    TextButton(
                                        onClick = {
                                            val textToCopy = statusBanner.orEmpty()
                                            if (textToCopy.isNotBlank()) {
                                                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                                cm.setPrimaryClip(ClipData.newPlainText("Subverse status", textToCopy))
                                            }
                                        },
                                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp)
                                    ) {
                                        Text("Copy", style = MaterialTheme.typography.labelSmall)
                                    }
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
                                    horizontalArrangement = Arrangement.spacedBy(4.dp)
                                ) {
                                    SelectionContainer(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = errorBanner ?: "",
                                            style = MaterialTheme.typography.bodySmall,
                                            maxLines = 3,
                                            overflow = TextOverflow.Ellipsis
                                        )
                                    }
                                    TextButton(
                                        onClick = {
                                            val textToCopy = errorBanner.orEmpty()
                                            if (textToCopy.isNotBlank()) {
                                                val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                                                cm.setPrimaryClip(ClipData.newPlainText("Subverse error", textToCopy))
                                                statusBanner = "Copied error to clipboard"
                                            }
                                        },
                                        contentPadding = PaddingValues(horizontal = 6.dp, vertical = 0.dp)
                                    ) {
                                        Text("Copy", style = MaterialTheme.typography.labelSmall)
                                    }
                                    IconButton(
                                        onClick = {
                                            errorBanner = null
                                            if (stackPills.firstOrNull()?.typeName?.equals("error", ignoreCase = true) == true) {
                                                scope.launch(Dispatchers.IO) {
                                                    node.dropSlot(0u)
                                                    withContext(Dispatchers.Main) { refreshTick++ }
                                                }
                                            }
                                        },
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
                    if (!isWorkspace) {
                        val showKcatsHints = shouldShowKcatsWordHints(
                            isWorkspace = false,
                            hasLocalInput = hasLocalInput,
                            isKcatsMode = isKcatsMode
                        )
                        StackWorkbenchDock(
                            pills = stackPills,
                            selectedSlot = selectedSlot,
                            expanded = stackExpanded,
                            inspectedTree = inspectedTree,
                            suggestedWords = if (showKcatsHints) suggestedWords else emptyList(),
                            completions = if (showKcatsHints) wordCompletions else emptyList(),
                            isWorkspace = false,
                            hasLocalInput = hasLocalInput,
                            isKcatsMode = isKcatsMode,
                            composerText = composerText,
                            composerCursor = composerCursor,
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
                                if (hasLocalInput && rootPos.y < dockTopRootY) {
                                    markWeaveUserSubmit()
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
                                if (hasLocalInput) {
                                    markWeaveUserSubmit()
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
                            onDropSlot = dropStackSlot,
                            onReorderStack = reorderStackSlots,
                            onPutIntoContainer = putSlotIntoContainerAction,
                            onOpenHistory = { showHistorySheet = true },
                            onRunWord = runKcatsWord,
                            onToggleInputMode = {
                                if (hasLocalInput) {
                                    isKcatsMode = !isKcatsMode
                                }
                            },
                            onComposerChange = {
                                composerText = it
                                composerCursor = it.length
                            },
                            onComposerStateChange = { text, cursor ->
                                composerText = text
                                composerCursor = cursor
                            },
                            onSubmitInput = submitComposerInput,
                            onStartVoiceRecording = { requestOrStartVoiceRecording() },
                            onStopVoiceRecording = stopVoiceRecordingToStack,
                            onCancelVoiceRecording = {
                                voiceRecorder.cancel()
                                statusBanner = "Canceled voice recording"
                            },
                            onOpenDocComposer = { showDocComposer = true },
                            onPickImage = { imagePickerLauncher.launch("image/*") },
                            onAttachFile = { filePickerLauncher.launch(arrayOf("*/*")) },
                            onShareLocation = {
                                activeLocationShares = runCatching { node.activeLocationShares() }.getOrDefault(emptyList())
                                showLocationShareTarget = true to (if (!isWorkspace && hasLocalInput) cidNonNull else null)
                            }
                        )
                    }
                }
            ) { innerPadding ->
                if (isWorkspace) {
                    PersonalWorkspaceBody(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(innerPadding),
                        pills = stackPills,
                        selectedSlot = selectedSlot,
                        inspectedTree = inspectedTree,
                        suggestedWords = suggestedWords,
                        wordModules = wordModules,
                        draftProjectedTypes = draftProjectedTypes,
                        completions = wordCompletions,
                        composerText = composerText,
                        composerCursor = composerCursor,
                        isRecording = isRecording,
                        recordingElapsedMs = recordingElapsedMs,
                        recordingBars = recordingBars,
                        draggingPill = draggingPill,
                        dragRootOffset = dragRootOffset,
                        dockTopRootY = dockTopRootY,
                        uiCallbacks = uiCallbacks,
                        onDockTopYChanged = { y -> dockTopRootY = y },
                        onPillDragUpdate = { pill, rootPos ->
                            draggingPill = pill
                            dragRootOffset = rootPos
                        },
                        onPillDropAtRoot = { slotIdx, rootPos ->
                            val targetPill = stackPills.getOrNull(selectedSlot)
                            if (rootPos.y < dockTopRootY &&
                                slotIdx != selectedSlot &&
                                targetPill?.isContainer == true
                            ) {
                                putSlotIntoContainerAction(slotIdx, selectedSlot)
                            }
                        },
                        onSelectSlot = { idx -> selectedSlot = idx },
                        onDropSlot = dropStackSlot,
                        onReorderStack = reorderStackSlots,
                        onPutIntoContainer = putSlotIntoContainerAction,
                        onOpenHistory = { showHistorySheet = true },
                        onOpenHelp = { showWorkspaceHelp = true },
                        onRunWord = runKcatsWord,
                        onComposerStateChange = { text, cursor ->
                            composerText = text
                            composerCursor = cursor
                        },
                        onSubmitInput = submitComposerInput,
                        onStartVoiceRecording = { requestOrStartVoiceRecording() },
                        onStopVoiceRecording = stopVoiceRecordingToStack,
                        onCancelVoiceRecording = {
                            voiceRecorder.cancel()
                            statusBanner = "Canceled voice recording"
                        },
                        onOpenDocComposer = { showDocComposer = true },
                        onPickImage = { imagePickerLauncher.launch("image/*") },
                        onAttachFile = { filePickerLauncher.launch(arrayOf("*/*")) },
                        onShareLocation = {
                            activeLocationShares = runCatching { node.activeLocationShares() }.getOrDefault(emptyList())
                            showLocationShareTarget = true to null
                        }
                    )
                } else {
                    val hoveringWeave = hasLocalInput &&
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
                        val dark = isSystemInDarkTheme()
                        val peerAccent = if (dark) Color(0xFFF59E0B) else Color(0xFFB45309)
                        val activeScope = weaveScope?.takeIf { !isWorkspace && it.weaveId == cidNonNull }
                        val isLoadingScope = !isWorkspace && activeScope == null
                        val displayItems = activeScope?.items ?: emptyList()
                        val isZoomed = activeScope?.focusId != null
                        val starterActions = if (!isLoadingScope && displayItems.isEmpty() && !isZoomed) {
                            suggestedWords.filter {
                                it.specSummary.startsWith("( 🔳 --") &&
                                    (it.isPeerWord || it.score >= 50) &&
                                    it.word != "🔳"
                            }.take(4)
                        } else {
                            emptyList()
                        }
                        val scopeNavBar = activeScope?.takeIf {
                            it.focusId != null || it.branchOnInput
                        }
                        val headerItem = activeScope
                            ?.takeIf { it.focusId != null && !it.branchOnInput }
                            ?.focusedHeader
                        val colTree = activeScope
                            ?.takeIf { it.activeMode != CollectionMode.LIST }
                            ?.collectionTree
                        val prefixLazyCount =
                            (if (starterActions.isNotEmpty()) 1 + starterActions.size else 0) +
                                (if (headerItem != null) 1 else 0)
                        val totalLazyCount = when {
                            isLoadingScope -> 1
                            colTree != null -> prefixLazyCount + 1
                            isZoomed && displayItems.isEmpty() -> prefixLazyCount + 1
                            else -> prefixLazyCount + displayItems.size
                        }
                        val feedContextKey =
                            "${cidNonNull}|${activeScope?.focusId ?: ""}|${activeScope?.activeMode ?: CollectionMode.LIST}"
                        val feedListState = remember(feedContextKey, isLoadingScope) {
                            if (isLoadingScope || totalLazyCount <= 0) {
                                LazyListState()
                            } else {
                                LazyListState(
                                    firstVisibleItemIndex = (totalLazyCount - 1).coerceAtLeast(0),
                                    firstVisibleItemScrollOffset = Int.MAX_VALUE / 4
                                )
                            }
                        }
                        var prevFeedContextKey by remember { mutableStateOf<String?>(null) }
                        var prevDisplayCount by remember { mutableIntStateOf(0) }
                        var prevLastItemId by remember { mutableStateOf<String?>(null) }
                        var prevFeedHeightPx by remember { mutableIntStateOf(0) }

                        LaunchedEffect(feedListState, isLoadingScope) {
                            if (isLoadingScope) return@LaunchedEffect
                            snapshotFlow {
                                val info = feedListState.layoutInfo
                                val total = info.totalItemsCount
                                val lastVis = info.visibleItemsInfo.lastOrNull()
                                val nearEnd = total == 0 ||
                                    !feedListState.canScrollForward ||
                                    (lastVis != null &&
                                        lastVis.index >= total - 1 &&
                                        (lastVis.offset + lastVis.size - info.viewportEndOffset) <= 120)
                                nearEnd to feedListState.isScrollInProgress
                            }.collect { (nearEnd, scrolling) ->
                                if (nearEnd) {
                                    feedPinnedToBottom = true
                                    feedUnreadBelowCount = 0
                                } else if (scrolling && SystemClock.uptimeMillis() > feedForceFollowUntilMs) {
                                    feedPinnedToBottom = false
                                }
                            }
                        }

                        val latestItemId = displayItems.lastOrNull()?.id
                        val latestNodeCount = displayItems.lastOrNull()?.content?.nodes?.size ?: 0
                        LaunchedEffect(
                            isLoadingScope,
                            feedContextKey,
                            displayItems.size,
                            latestItemId,
                            latestNodeCount
                        ) {
                            if (isLoadingScope) return@LaunchedEffect
                            val switchedContext = prevFeedContextKey != feedContextKey
                            val prevCount = prevDisplayCount
                            val prevLast = prevLastItemId
                            prevFeedContextKey = feedContextKey
                            prevDisplayCount = displayItems.size
                            prevLastItemId = latestItemId

                            if (totalLazyCount <= 0) {
                                feedUnreadBelowCount = 0
                                return@LaunchedEffect
                            }
                            val lastLazyIdx = (totalLazyCount - 1).coerceAtLeast(0)
                            if (switchedContext) {
                                feedPinnedToBottom = true
                                feedUnreadBelowCount = 0
                                feedListState.scrollToItem(lastLazyIdx, Int.MAX_VALUE / 4)
                                return@LaunchedEffect
                            }
                            val hasNewItems = displayItems.size > prevCount ||
                                (displayItems.isNotEmpty() && latestItemId != prevLast && displayItems.size >= prevCount)
                            val inForceWindow = SystemClock.uptimeMillis() <= feedForceFollowUntilMs
                            if (hasNewItems || inForceWindow) {
                                if (feedPinnedToBottom || inForceWindow) {
                                    feedPinnedToBottom = true
                                    feedUnreadBelowCount = 0
                                    val targetIdx = if (inForceWindow && displayItems.size > prevCount && prevCount > 0) {
                                        (prefixLazyCount + prevCount).coerceIn(0, lastLazyIdx)
                                    } else {
                                        lastLazyIdx
                                    }
                                    feedListState.animateScrollToItem(targetIdx)
                                } else if (hasNewItems) {
                                    feedUnreadBelowCount += (displayItems.size - prevCount).coerceAtLeast(1)
                                }
                            }
                        }

                        Column(modifier = Modifier.fillMaxSize()) {
                            if (scopeNavBar != null) {
                                val rootTitle = displayTitle
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .background(MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f))
                                        .horizontalScroll(rememberScrollState())
                                        .padding(horizontal = 10.dp, vertical = 4.dp),
                                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    if (scopeNavBar.focusId != null) {
                                        FilterChip(
                                            selected = false,
                                            onClick = {
                                                scope.launch(Dispatchers.IO) {
                                                    node.popWeaveFocus(cidNonNull)
                                                    withContext(Dispatchers.Main) { refreshTick++ }
                                                }
                                            },
                                            label = { Text("← Up", style = MaterialTheme.typography.labelSmall) }
                                        )
                                    }
                                    FilterChip(
                                        selected = scopeNavBar.focusId == null,
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                node.setWeaveFocus(cidNonNull, null)
                                                withContext(Dispatchers.Main) { refreshTick++ }
                                            }
                                        },
                                        label = {
                                            Text(
                                                rootTitle,
                                                style = MaterialTheme.typography.labelSmall,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis
                                            )
                                        }
                                    )
                                    scopeNavBar.breadcrumbs.forEachIndexed { idx, crumb ->
                                        Text(
                                            text = "›",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                        FilterChip(
                                            selected = idx == scopeNavBar.breadcrumbs.lastIndex,
                                            onClick = {
                                                scope.launch(Dispatchers.IO) {
                                                    node.setWeaveFocus(cidNonNull, crumb.itemId)
                                                    withContext(Dispatchers.Main) { refreshTick++ }
                                                }
                                            },
                                            label = {
                                                Text(
                                                    crumb.title,
                                                    style = MaterialTheme.typography.labelSmall,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                            }
                                        )
                                    }
                                    if (scopeNavBar.branchOnInput) {
                                        Surface(
                                            shape = RoundedCornerShape(8.dp),
                                            color = MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.65f)
                                        ) {
                                            Text(
                                                text = "⑂ Input branches",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                                                modifier = Modifier.padding(horizontal = 8.dp, vertical = 4.dp)
                                            )
                                        }
                                    }
                                }
                                HorizontalDivider()
                            }
                            Box(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .weight(1f)
                                    .onSizeChanged { sz ->
                                        val h = sz.height
                                        val prevH = prevFeedHeightPx
                                        prevFeedHeightPx = h
                                        if (h > 0 && prevH > 0 && h < prevH - 40 && feedPinnedToBottom && totalLazyCount > 0) {
                                            scope.launch {
                                                feedListState.scrollToItem(
                                                    (totalLazyCount - 1).coerceAtLeast(0),
                                                    Int.MAX_VALUE / 4
                                                )
                                            }
                                        }
                                    }
                            ) {
                            LazyColumn(
                                state = feedListState,
                                modifier = Modifier.fillMaxSize(),
                                contentPadding = PaddingValues(horizontal = 8.dp, vertical = 8.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp)
                            ) {
                                if (starterActions.isNotEmpty()) {
                                    item(key = "quick_actions_header") {
                                        Text(
                                            text = "Quick actions in this weave:",
                                            style = MaterialTheme.typography.labelMedium,
                                            fontWeight = FontWeight.SemiBold,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                    items(starterActions, key = { "starter_${it.word}" }) { action ->
                                        Surface(
                                            onClick = {
                                                markWeaveUserSubmit()
                                                scope.launch(Dispatchers.IO) {
                                                    val outcome = node.evalKcats(cidNonNull, action.word)
                                                    withContext(Dispatchers.Main) {
                                                        errorBanner = if (outcome.ok) null else outcome.errorMessage
                                                        stackExpanded = true
                                                        selectedSlot = 0
                                                        refreshTick++
                                                    }
                                                }
                                            },
                                            shape = RoundedCornerShape(12.dp),
                                            color = if (action.isPeerWord) {
                                                peerAccent.copy(alpha = 0.14f)
                                            } else {
                                                MaterialTheme.colorScheme.primaryContainer.copy(alpha = 0.45f)
                                            },
                                            border = BorderStroke(
                                                1.dp,
                                                if (action.isPeerWord) {
                                                    peerAccent
                                                } else {
                                                    MaterialTheme.colorScheme.primary.copy(alpha = 0.45f)
                                                }
                                            ),
                                            modifier = Modifier.fillMaxWidth()
                                        ) {
                                            Column(
                                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                                verticalArrangement = Arrangement.spacedBy(4.dp)
                                            ) {
                                                Row(
                                                    verticalAlignment = Alignment.CenterVertically,
                                                    horizontalArrangement = Arrangement.spacedBy(8.dp)
                                                ) {
                                                    Text(
                                                        text = action.label,
                                                        fontFamily = FontFamily.Monospace,
                                                        fontWeight = FontWeight.Bold,
                                                        color = if (action.isPeerWord) peerAccent else MaterialTheme.colorScheme.primary,
                                                        style = MaterialTheme.typography.titleSmall
                                                    )
                                                    Text(
                                                        text = "[${action.module}]",
                                                        fontFamily = FontFamily.Monospace,
                                                        style = MaterialTheme.typography.labelSmall,
                                                        color = if (action.isPeerWord) peerAccent else MaterialTheme.colorScheme.onSurfaceVariant
                                                    )
                                                }
                                                val docLine = action.doc?.trim()?.ifBlank { null }
                                                if (docLine != null) {
                                                    Text(
                                                        text = docLine,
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
                                if (headerItem != null) {
                                    item(key = "focused_header_${activeScope?.focusId}") {
                                        Surface(
                                            shape = RoundedCornerShape(12.dp),
                                            border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                                            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f),
                                            modifier = Modifier.fillMaxWidth()
                                        ) {
                                            Column(
                                                modifier = Modifier.padding(10.dp),
                                                verticalArrangement = Arrangement.spacedBy(6.dp)
                                            ) {
                                                Text(
                                                    text = "Focused scope",
                                                    style = MaterialTheme.typography.labelSmall,
                                                    fontFamily = FontFamily.Monospace,
                                                    color = MaterialTheme.colorScheme.primary
                                                )
                                                UiTreeView(
                                                    tree = headerItem.content,
                                                    callbacks = uiCallbacks,
                                                    modifier = Modifier.fillMaxWidth()
                                                )
                                            }
                                        }
                                    }
                                }
                                if (isLoadingScope) {
                                    item(key = "loading_scope_$cidNonNull") {
                                        Box(
                                            modifier = Modifier
                                                .fillMaxWidth()
                                                .padding(vertical = 32.dp),
                                            contentAlignment = Alignment.Center
                                        ) {
                                            CircularProgressIndicator(
                                                modifier = Modifier.size(28.dp),
                                                strokeWidth = 2.5.dp
                                            )
                                        }
                                    }
                                } else if (colTree != null) {
                                    item(key = "scope_collection_${activeScope?.focusId ?: "root"}_${activeScope?.activeMode}") {
                                        UiTreeView(
                                            tree = colTree,
                                            callbacks = uiCallbacks.copy(hideRootCollectionBar = true),
                                            modifier = Modifier.fillMaxWidth()
                                        )
                                    }
                                } else if (isZoomed && displayItems.isEmpty()) {
                                    item(key = "empty_scope_hint") {
                                        Text(
                                            text = "No items in this scope yet. Send input below to reply here.",
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                } else {
                                    items(displayItems, key = { it.id }) { item ->
                                        UiTreeView(
                                            tree = item.content,
                                            callbacks = uiCallbacks,
                                            modifier = Modifier.fillMaxWidth()
                                        )
                                    }
                                }
                            }
                            if (activeScope != null && activeScope.items.size >= 2) {
                                Surface(
                                    modifier = Modifier
                                        .align(Alignment.TopEnd)
                                        .padding(top = 8.dp, end = 10.dp),
                                    shape = RoundedCornerShape(10.dp),
                                    color = MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.90f),
                                    tonalElevation = 4.dp,
                                    shadowElevation = 4.dp,
                                    border = BorderStroke(
                                        1.dp,
                                        MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.7f)
                                    )
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 3.dp, vertical = 2.dp),
                                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                                        verticalAlignment = Alignment.CenterVertically
                                    ) {
                                        val modes = buildList {
                                            add(Triple(CollectionMode.LIST, Icons.Filled.ViewList, "List view"))
                                            add(Triple(CollectionMode.GRID, Icons.Filled.GridView, "Grid view"))
                                            if (activeScope.supportsTable) {
                                                add(Triple(CollectionMode.TABLE, Icons.Filled.TableChart, "Table view"))
                                            }
                                        }
                                        modes.forEach { (mode, iconVec, desc) ->
                                            val selected = activeScope.activeMode == mode
                                            Surface(
                                                onClick = {
                                                    scope.launch(Dispatchers.IO) {
                                                        node.setWeaveScopeMode(cidNonNull, mode)
                                                        withContext(Dispatchers.Main) { refreshTick++ }
                                                    }
                                                },
                                                shape = RoundedCornerShape(7.dp),
                                                color = if (selected) {
                                                    MaterialTheme.colorScheme.primaryContainer
                                                } else {
                                                    Color.Transparent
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
                            if (totalLazyCount > 0 && (feedUnreadBelowCount > 0 || !feedPinnedToBottom)) {
                                val hasUnread = feedUnreadBelowCount > 0
                                val pillLabel = if (hasUnread) {
                                    if (feedUnreadBelowCount == 1) "↓ 1 new message" else "↓ $feedUnreadBelowCount new messages"
                                } else {
                                    "↓ Latest"
                                }
                                Surface(
                                    onClick = {
                                        feedPinnedToBottom = true
                                        feedUnreadBelowCount = 0
                                        scope.launch {
                                            feedListState.animateScrollToItem(
                                                (totalLazyCount - 1).coerceAtLeast(0),
                                                Int.MAX_VALUE / 4
                                            )
                                        }
                                    },
                                    modifier = Modifier
                                        .align(Alignment.BottomEnd)
                                        .padding(bottom = 12.dp, end = 12.dp),
                                    shape = CircleShape,
                                    color = if (hasUnread) {
                                        MaterialTheme.colorScheme.primary
                                    } else {
                                        MaterialTheme.colorScheme.surfaceContainerHigh.copy(alpha = 0.92f)
                                    },
                                    contentColor = if (hasUnread) {
                                        MaterialTheme.colorScheme.onPrimary
                                    } else {
                                        MaterialTheme.colorScheme.onSurface
                                    },
                                    shadowElevation = 4.dp,
                                    border = if (hasUnread) {
                                        null
                                    } else {
                                        BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)
                                    }
                                ) {
                                    Text(
                                        text = pillLabel,
                                        style = MaterialTheme.typography.labelMedium,
                                        fontWeight = if (hasUnread) FontWeight.SemiBold else FontWeight.Medium,
                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 7.dp)
                                    )
                                }
                            }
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
                                        "Release to send ${stackPillDisplaySummary(draggingPill!!)} to $displayTitle"
                                    } else {
                                        "Local pipe (${stackPillDisplaySummary(draggingPill!!)}) cannot be sent to weave"
                                    },
                                    style = MaterialTheme.typography.labelMedium,
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp)
                                )
                            }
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
                        if (isEmptyListPill(ghostPill)) {
                            Text(
                                text = "🔳",
                                style = MaterialTheme.typography.labelLarge
                            )
                        } else {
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
    }

    if (showNetDialog) {
        var peerAddrInput by remember { mutableStateOf("") }
        var meshFeedback by remember { mutableStateOf<String?>(null) }
        var savedRelays by remember { mutableStateOf<List<String>>(emptyList()) }
        var showBootstrapRelays by remember { mutableStateOf(false) }
        var bgMeshEnabled by remember {
            mutableStateOf(SubverseRuntime.isBackgroundMeshEnabled(context))
        }
        LaunchedEffect(Unit) {
            while (true) {
                val (updatedMesh, updatedRelays) = withContext(Dispatchers.IO) {
                    node.peerMeshStatus() to node.savedRelays()
                }
                peerMesh = updatedMesh
                savedRelays = updatedRelays
                delay(2000)
            }
        }
        val pm = context.getSystemService(Context.POWER_SERVICE) as PowerManager
        val ignoringBatteryOpt = runCatching {
            pm.isIgnoringBatteryOptimizations(context.packageName)
        }.getOrDefault(false)

        val netKind = netState.kind ?: if (netState.online) "online" else "offline"
        val reachMode = if (peerMesh.isDirectReachable) {
            "Direct (Public)"
        } else {
            "Relayed (Behind NAT)"
        }
        val meteredSuffix = if (netState.metered) " (metered)" else ""
        val lanSuffix = if (peerMesh.lanPeerCount > 0u) " · LAN: ${peerMesh.lanPeerCount}" else ""

        AlertDialog(
            onDismissRequest = { showNetDialog = false },
            title = {
                Text(
                    if (!netState.online) "Offline" else peerMesh.reachabilityLabel
                )
            },
            text = {
                Column(
                    modifier = Modifier.verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(8.dp)
                ) {
                    Text(
                        text = if (!netState.online) {
                            "No network connection. Messages and stream seals stay queued locally."
                        } else {
                            "$reachMode · Link: $netKind$meteredSuffix$lanSuffix"
                        },
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    HorizontalDivider()
                    Text(
                        text = "Relaying for us (${peerMesh.activeRelaysForUs.size}/${peerMesh.targetRelaysForUs})",
                        style = MaterialTheme.typography.labelLarge
                    )
                    if (peerMesh.activeRelaysForUs.isEmpty()) {
                        Text(
                            text = if (netState.online) "Reserving relay slot…" else "Offline",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    } else {
                        peerMesh.activeRelaysForUs.forEach { relay ->
                            val rttText = relay.rttMs?.let { " · ${it} ms" } ?: ""
                            Text(
                                text = "• ${relay.hostLabel} · ${relay.transport}$rttText",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace
                            )
                        }
                    }
                    val donationText = if (peerMesh.relayPauseReason == null) {
                        val pCnt = peerMesh.relayingForOthersPeers
                        val cCnt = peerMesh.relayingForOthersCircuits
                        "Active · $pCnt peer${if (pCnt == 1u) "" else "s"} ($cCnt circuit${if (cCnt == 1u) "" else "s"})"
                    } else {
                        "Auto (AC + Unmetered) · ${peerMesh.relayPauseReason}"
                    }
                    Text(
                        text = "Relaying for others: $donationText",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    HorizontalDivider()
                    Text(
                        text = "Known DHT nodes: ${peerMesh.knownPeerCount} · Providing: ${peerMesh.providedCount}",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Text(
                        text = "Active syncs (last 10s)",
                        style = MaterialTheme.typography.labelLarge
                    )
                    if (peerMesh.recentSyncs.isEmpty()) {
                        Text(
                            text = "Idle — no transfers in the last 10s",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    } else {
                        peerMesh.recentSyncs.forEach { syncItem ->
                            val arrow = if (syncItem.direction == "up") "↑" else "↓"
                            Text(
                                text = "$arrow ${syncItem.label} · ${syncItem.detail} (${syncItem.ageSecs}s ago)",
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = FontFamily.Monospace
                            )
                        }
                    }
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
                                text = "Keep relay & weaves active in background (15m sync when off)",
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
                    TextButton(
                        onClick = { showBootstrapRelays = !showBootstrapRelays },
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text(
                            text = if (showBootstrapRelays) "▾ Bootstrap Relays" else "▸ Bootstrap Relays",
                            modifier = Modifier.fillMaxWidth()
                        )
                    }
                    if (showBootstrapRelays) {
                        if (savedRelays.isEmpty()) {
                            Text(
                                text = "Using built-in default relay (none customized yet).",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        } else {
                            savedRelays.forEach { relayAddr ->
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Text(
                                        text = relayAddr,
                                        style = MaterialTheme.typography.labelSmall,
                                        fontFamily = FontFamily.Monospace,
                                        modifier = Modifier.weight(1f).padding(end = 4.dp)
                                    )
                                    TextButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                val res = node.removeSavedRelay(relayAddr)
                                                val (updatedMesh, updatedRelays) =
                                                    node.peerMeshStatus() to node.savedRelays()
                                                withContext(Dispatchers.Main) {
                                                    peerMesh = updatedMesh
                                                    savedRelays = updatedRelays
                                                    meshFeedback = if (res.ok) {
                                                        "Removed relay ($relayAddr)"
                                                    } else {
                                                        res.errorMessage ?: "Failed to remove relay"
                                                    }
                                                }
                                            }
                                        }
                                    ) {
                                        Text("Remove")
                                    }
                                }
                            }
                        }
                        OutlinedTextField(
                            value = peerAddrInput,
                            onValueChange = { peerAddrInput = it },
                            label = { Text("Relay Multiaddr") },
                            placeholder = { Text("/dns6/relay.example.org/tcp/41017") },
                            singleLine = true,
                            textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = FontFamily.Monospace),
                            modifier = Modifier.fillMaxWidth()
                        )
                        TextButton(
                            enabled = peerAddrInput.isNotBlank(),
                            onClick = {
                                val target = peerAddrInput.trim()
                                scope.launch(Dispatchers.IO) {
                                    val res = node.connectRelay(target)
                                    val (updatedMesh, updatedRelays) =
                                        node.peerMeshStatus() to node.savedRelays()
                                    withContext(Dispatchers.Main) {
                                        peerMesh = updatedMesh
                                        savedRelays = updatedRelays
                                        meshFeedback = if (res.ok) {
                                            "Added relay ($target)"
                                        } else {
                                            res.errorMessage ?: "Relay connection failed"
                                        }
                                        refreshTick++
                                    }
                                }
                            }
                        ) {
                            Text("Add Relay")
                        }
                    }
                    if (!meshFeedback.isNullOrBlank()) {
                        SelectionContainer {
                            Text(
                                text = meshFeedback!!,
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary
                            )
                        }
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
        val curPersona = activePersona
        val curIsAnon = curPersona?.isAnonymous == true
        val curRoot = curPersona?.rootAddress?.takeIf { it.isNotBlank() } ?: publicIdentity.address
        val curDisplayName = curPersona?.displayName?.takeIf { it.isNotBlank() } ?: publicIdentity.displayName
        val currentAnon = weaves.find { it.weaveId == cid }?.isAnonymous == true
        val avatarBmp = if (!curIsAnon) rememberDecodedBitmap(publicIdentity.avatarBytes) else null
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
                        contentDescription = curDisplayName,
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
                            rootId = curRoot,
                            label = "$curDisplayName Root ID",
                            size = 32.dp
                        )
                        Text(
                            text = curDisplayName,
                            style = MaterialTheme.typography.titleMedium,
                            fontWeight = FontWeight.Bold
                        )
                    }
                } else {
                    VisualHashBadge(
                        rootId = curRoot,
                        label = "$curDisplayName Root ID",
                        size = 64.dp
                    )
                    Text(
                        text = if (curIsAnon) "🕶️ $curDisplayName (Anonymous)" else curDisplayName,
                        style = MaterialTheme.typography.titleMedium,
                        fontWeight = FontWeight.Bold
                    )
                }
                Text(
                    text = "Tap badge to copy · Long-press to inspect ID",
                    style = MaterialTheme.typography.labelSmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant
                )

                // Multi-identity Acting As switcher
                Column(
                    modifier = Modifier.fillMaxWidth(),
                    verticalArrangement = Arrangement.spacedBy(6.dp)
                ) {
                    Text(
                        text = "Acting As",
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                        verticalAlignment = Alignment.CenterVertically
                    ) {
                        val visiblePersonas = personas.filter { !it.isAnonymous || it.isActive }
                        for (per in visiblePersonas) {
                            val chipLabel = if (per.isAnonymous) {
                                "🕶️ ${per.displayName}"
                            } else {
                                per.displayName
                            }
                            FilterChip(
                                selected = per.isActive,
                                onClick = {
                                    if (!per.isActive) {
                                        scope.launch(Dispatchers.IO) {
                                            val res = node.switchActivePersona(per.rootAddress)
                                            withContext(Dispatchers.Main) {
                                                if (res.ok) {
                                                    errorBanner = null
                                                    statusBanner = "Acting as ${per.displayName}"
                                                } else {
                                                    errorBanner = res.errorMessage ?: "Failed to switch persona"
                                                }
                                                refreshTick++
                                            }
                                        }
                                    }
                                },
                                label = { Text(chipLabel, style = MaterialTheme.typography.labelSmall) }
                            )
                        }
                        OutlinedButton(
                            onClick = {
                                showPersonaSheet = false
                                profileSheetState = ProfileSheetMode.CreateNew to null
                            },
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                        ) {
                            Text("+ New Persona", style = MaterialTheme.typography.labelSmall)
                        }
                        OutlinedButton(
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    val res = node.createAnonymousPersonaAction(null)
                                    withContext(Dispatchers.Main) {
                                        if (res.ok) {
                                            errorBanner = null
                                            statusBanner = "Switched to new anonymous persona"
                                        } else {
                                            errorBanner = res.errorMessage ?: "Failed to create anonymous persona"
                                        }
                                        refreshTick++
                                    }
                                }
                            },
                            contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                        ) {
                            Text("🕶️ New Anon", style = MaterialTheme.typography.labelSmall)
                        }
                    }
                }

                if (!curIsAnon) {
                    OutlinedButton(
                        onClick = {
                            showPersonaSheet = false
                            scope.launch(Dispatchers.IO) {
                                val draft = node.activePersonaProfileDraft()
                                withContext(Dispatchers.Main) {
                                    profileSheetState = ProfileSheetMode.EditActive to draft
                                }
                            }
                        },
                        modifier = Modifier.fillMaxWidth()
                    ) {
                        Text("✏️ Edit Public Profile")
                    }
                }

                // Unmask / Link another local named persona into the active writable weave
                val wps = activeWeavePersonaStatus
                if (cid != null && wps != null && wps.writableByActive) {
                    val ownerRoot = wps.owner?.rootAddress
                    val linkCandidates = personas.filter { per ->
                        !per.isAnonymous &&
                            per.rootAddress != ownerRoot &&
                            wps.linkedPersonas.none { lp -> lp.rootAddress == per.rootAddress }
                    }
                    if (linkCandidates.isNotEmpty()) {
                        Column(
                            modifier = Modifier.fillMaxWidth(),
                            verticalArrangement = Arrangement.spacedBy(6.dp)
                        ) {
                            Text(
                                text = "Unmask / Link Persona in this Weave",
                                style = MaterialTheme.typography.labelMedium,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                            Row(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .horizontalScroll(rememberScrollState()),
                                horizontalArrangement = Arrangement.spacedBy(6.dp)
                            ) {
                                for (per in linkCandidates) {
                                    OutlinedButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                val out = node.linkPersonaInWeave(cid, per.rootAddress)
                                                withContext(Dispatchers.Main) {
                                                    if (out.ok) {
                                                        errorBanner = null
                                                        statusBanner = "Linked ${per.displayName} in weave"
                                                    } else {
                                                        errorBanner = out.errorMessage ?: "Failed to link persona"
                                                    }
                                                    refreshTick++
                                                }
                                            }
                                        },
                                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 4.dp)
                                    ) {
                                        Text("🔗 ${per.displayName}", style = MaterialTheme.typography.labelSmall)
                                    }
                                }
                            }
                        }
                    }
                }

                Text(
                    text = "🛡️ ${delegationInfo.knownDeviceCount.toInt().coerceAtLeast(1)} Device(s)",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary
                )
                Button(
                    onClick = {
                        showPersonaSheet = false
                        scope.launch(Dispatchers.IO) {
                            val st = if (curPersona != null) {
                                node.startQrIntroWithChoice(IntroIdentityChoice.Existing(curPersona.rootAddress))
                            } else {
                                node.startQrIntroduction()
                            }
                            withContext(Dispatchers.Main) {
                                qrIntroStatus = st
                                showQrIntroSheet = true
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("🤝 Introduce as $curDisplayName (QR)")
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
                        scope.launch(Dispatchers.IO) {
                            val cur = node.devicePairStatus()
                            if (cur is PairDeviceStage.Completed || cur is PairDeviceStage.Failed) {
                                node.cancelDevicePairing()
                            }
                            val fresh = node.devicePairStatus()
                            withContext(Dispatchers.Main) {
                                pairStage = fresh
                                showLinkDeviceSheet = true
                                refreshTick++
                            }
                        }
                    },
                    modifier = Modifier.fillMaxWidth()
                ) {
                    Text("🔗 Link New Device")
                }

                if (cid != null) {
                    HorizontalDivider()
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
            }
        }
    }

    profileSheetState?.let { (mode, draft) ->
        PersonaProfileSheet(
            node = node,
            mode = mode,
            initialDraft = draft,
            initialAvatarGlyph = if (mode == ProfileSheetMode.EditActive) {
                activePersona?.avatarGlyph ?: "🙂"
            } else {
                "🙂"
            },
            onDismiss = { profileSheetState = null },
            onSaved = { msg ->
                profileSheetState = null
                errorBanner = null
                statusBanner = msg
                refreshTick++
            }
        )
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
                qrIntroStatus = QrIntroStage.Idle
                if (!targetWid.isNullOrBlank()) {
                    activeWeaveId = targetWid
                }
                scope.launch(Dispatchers.IO) {
                    node.cancelQrIntroduction()
                    withContext(Dispatchers.Main) { refreshTick++ }
                }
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
                pairStage = PairDeviceStage.Idle
                errorBanner = null
                statusBanner = "Linked new device"
                scope.launch(Dispatchers.IO) {
                    node.cancelDevicePairing()
                    withContext(Dispatchers.Main) { refreshTick++ }
                }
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

    if (showLocationShareTarget.first) {
        val targetWid = showLocationShareTarget.second
        val targetWeaveTitle = targetWid?.let { wid ->
            weaves.firstOrNull { it.weaveId == wid }?.title ?: wid
        }
        var sendToActiveWeave by remember(targetWid) { mutableStateOf(targetWid != null) }
        AlertDialog(
            onDismissRequest = {
                if (!locationShareBusy) {
                    showLocationShareTarget = false to null
                }
            },
            title = { Text("📍 Share Location") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                    Text(
                        text = "Live location creates an encrypted stream that updates automatically and closes itself at expiration.",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant
                    )
                    if (targetWeaveTitle != null) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            FilterChip(
                                selected = sendToActiveWeave,
                                onClick = { sendToActiveWeave = true },
                                label = { Text("Send to $targetWeaveTitle") }
                            )
                            FilterChip(
                                selected = !sendToActiveWeave,
                                onClick = { sendToActiveWeave = false },
                                label = { Text("Push to Stack") }
                            )
                        }
                    }
                    if (locationShareBusy) {
                        Row(
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                            Text("Acquiring initial system location fix…", style = MaterialTheme.typography.bodyMedium)
                        }
                    } else {
                        val presets = listOf(
                            "📍 Current Location (Snapshot)" to 0UL,
                            "🟢 Live for 15 minutes" to (15UL * 60_000UL),
                            "🟢 Live for 1 hour" to (60UL * 60_000UL),
                            "🟢 Live for 8 hours" to (8UL * 3_600_000UL)
                        )
                        for ((label, durMs) in presets) {
                            OutlinedButton(
                                onClick = {
                                    locationShareBusy = true
                                    val dest = if (sendToActiveWeave) targetWid else null
                                    if (dest != null) markWeaveUserSubmit()
                                    scope.launch(Dispatchers.IO) {
                                        val out = runCatching { node.shareLocation(durMs, dest) }
                                            .getOrElse { err ->
                                                org.skyrod.subverse.ffi.EvalOutcome(
                                                    ok = false,
                                                    errorMessage = err.message ?: "Location share failed",
                                                    stackDepth = 0u
                                                )
                                            }
                                        val updatedShares = runCatching { node.activeLocationShares() }.getOrDefault(emptyList())
                                        withContext(Dispatchers.Main) {
                                            locationShareBusy = false
                                            activeLocationShares = updatedShares
                                            if (out.ok) {
                                                showLocationShareTarget = false to null
                                                errorBanner = null
                                                statusBanner = if (dest != null) {
                                                    "Shared location in conversation"
                                                } else {
                                                    stackExpanded = true
                                                    selectedSlot = 0
                                                    "Pushed Location stream onto Stack (ToS)"
                                                }
                                            } else {
                                                errorBanner = out.errorMessage ?: "Location permission denied or unavailable"
                                            }
                                            refreshTick++
                                        }
                                    }
                                },
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Text(label)
                            }
                        }
                    }
                    if (activeLocationShares.isNotEmpty()) {
                        HorizontalDivider()
                        Text(
                            text = "🟢 Active Live Shares (${activeLocationShares.size})",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.primary
                        )
                        for (sh in activeLocationShares) {
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                horizontalArrangement = Arrangement.SpaceBetween,
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = "${sh.title} (${sh.pointCount} pts)",
                                    style = MaterialTheme.typography.bodySmall,
                                    modifier = Modifier.weight(1f)
                                )
                                TextButton(
                                    onClick = {
                                        scope.launch(Dispatchers.IO) {
                                            runCatching { node.stopLocationShare(sh.streamId) }
                                            val updated = runCatching { node.activeLocationShares() }.getOrDefault(emptyList())
                                            withContext(Dispatchers.Main) {
                                                activeLocationShares = updated
                                                statusBanner = "Stopped live location share"
                                                refreshTick++
                                            }
                                        }
                                    }
                                ) {
                                    Text("⏹ Stop")
                                }
                            }
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(
                    enabled = !locationShareBusy,
                    onClick = { showLocationShareTarget = false to null }
                ) {
                    Text("Close")
                }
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

    identityResolutionModal?.let { idRes ->
        IdentityResolutionDialog(
            view = idRes,
            onDismiss = { identityResolutionModal = null }
        )
    }

    identityOverlayModal?.let { prof ->
        IdentityProfileOverlaySheet(
            node = node,
            profile = prof,
            onDismiss = { identityOverlayModal = null },
            onSaved = { msg ->
                identityOverlayModal = null
                statusBanner = msg
                refreshTick++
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
        var sheetTab by remember { mutableIntStateOf(0) } // 0 = History, 1 = Schemas
        var schemaQuery by remember { mutableStateOf("") }
        ModalBottomSheet(onDismissRequest = { showHistorySheet = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp)
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    FilterChip(
                        selected = sheetTab == 0,
                        onClick = { sheetTab = 0 },
                        label = { Text("History (${historyEntries.size})") }
                    )
                    FilterChip(
                        selected = sheetTab == 1,
                        onClick = { sheetTab = 1 },
                        label = { Text("Schemas (${loadedSchemas.size})") }
                    )
                }
                if (sheetTab == 0) {
                    if (historyEntries.isEmpty()) {
                        Text("No commands recorded yet.", style = MaterialTheme.typography.bodySmall)
                    } else {
                        LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            items(historyEntries.reversed()) { h ->
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable {
                                            isKcatsMode = true
                                            composerText = h.kcatsSource
                                            composerCursor = h.kcatsSource.length
                                            showHistorySheet = false
                                        }
                                ) {
                                    SelectionContainer {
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
                } else {
                    OutlinedTextField(
                        value = schemaQuery,
                        onValueChange = { schemaQuery = it },
                        label = { Text("Filter schemas") },
                        singleLine = true,
                        modifier = Modifier.fillMaxWidth()
                    )
                    val q = schemaQuery.trim().lowercase()
                    val filteredSchemas = loadedSchemas.filter { s ->
                        q.isEmpty() ||
                            s.name.lowercase().contains(q) ||
                            s.description.lowercase().contains(q)
                    }
                    if (filteredSchemas.isEmpty()) {
                        Text("No matching schemas.", style = MaterialTheme.typography.bodySmall)
                    } else {
                        LazyColumn(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                            items(filteredSchemas, key = { it.name }) { s ->
                                Surface(
                                    shape = RoundedCornerShape(10.dp),
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable {
                                            isKcatsMode = true
                                            val snippet = "\"${s.name}\" schema"
                                            composerText = snippet
                                            composerCursor = snippet.length
                                            showHistorySheet = false
                                        }
                                ) {
                                    SelectionContainer {
                                        Column(
                                            modifier = Modifier.padding(10.dp),
                                            verticalArrangement = Arrangement.spacedBy(2.dp)
                                        ) {
                                            Text(
                                                text = s.name,
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.SemiBold,
                                                fontFamily = FontFamily.Monospace
                                            )
                                            if (s.description.isNotBlank()) {
                                                Text(
                                                    text = s.description,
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
                        }
                    }
                }
            }
        }
    }

    if (showWorkspaceHelp && activeWeaveId == "workspace") {
        val wsSummary = weaves.find { it.weaveId == "workspace" }
        WorkspaceHelpDialog(
            schemaCount = loadedSchemas.size,
            provenanceText = wsSummary?.provenance.orEmpty(),
            onDismiss = { showWorkspaceHelp = false },
            onRunExpression = { expr ->
                showWorkspaceHelp = false
                scope.launch(Dispatchers.IO) {
                    val outcome = node.evalKcats("workspace", expr)
                    withContext(Dispatchers.Main) {
                        errorBanner = if (outcome.ok) null else outcome.errorMessage
                        if (outcome.ok) {
                            selectedSlot = 0
                        }
                        refreshTick++
                    }
                }
            },
            onLoadExpression = { expr ->
                composerText = expr
                composerCursor = expr.length
                showWorkspaceHelp = false
            },
            onOpenQrIntro = {
                showWorkspaceHelp = false
                scope.launch(Dispatchers.IO) {
                    val st = node.startQrIntroduction()
                    withContext(Dispatchers.Main) {
                        qrIntroStatus = st
                        showQrIntroSheet = true
                        refreshTick++
                    }
                }
            }
        )
    }

    inspectedProgram?.let { (progTitle, progSource) ->
        AlertDialog(
            onDismissRequest = { inspectedProgram = null },
            title = { Text("Weave Program · $progTitle") },
            text = {
                Surface(
                    shape = RoundedCornerShape(10.dp),
                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f),
                    modifier = Modifier.fillMaxWidth()
                ) {
                    SelectionContainer {
                        Text(
                            text = progSource,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = FontFamily.Monospace,
                            modifier = Modifier
                                .verticalScroll(rememberScrollState())
                                .padding(10.dp)
                        )
                    }
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val cm = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        cm.setPrimaryClip(ClipData.newPlainText("Weave program", progSource))
                        statusBanner = "Copied program to clipboard"
                        inspectedProgram = null
                    }
                ) {
                    Text("Copy")
                }
            },
            dismissButton = {
                TextButton(onClick = { inspectedProgram = null }) {
                    Text("Close")
                }
            }
        )
    }

    confirmDeleteWeave?.let { (delId, delTitle) ->
        AlertDialog(
            onDismissRequest = { confirmDeleteWeave = null },
            title = { Text("Delete '$delTitle'?") },
            text = {
                Text(
                    "This removes the weave definition from your vault. Underlying streams and messages remain intact.",
                    style = MaterialTheme.typography.bodySmall
                )
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmDeleteWeave = null
                        showContactInfo = false
                        scope.launch(Dispatchers.IO) {
                            val out = node.deleteWeave(delId)
                            withContext(Dispatchers.Main) {
                                if (out.ok) {
                                    errorBanner = null
                                    statusBanner = "Deleted '$delTitle'"
                                    if (activeWeaveId == delId) {
                                        activeWeaveId = null
                                    }
                                } else {
                                    errorBanner = out.errorMessage ?: "Failed to delete weave"
                                }
                                refreshTick++
                            }
                        }
                    }
                ) {
                    Text("Delete", color = MaterialTheme.colorScheme.error)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmDeleteWeave = null }) {
                    Text("Cancel")
                }
            }
        )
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

private data class ActiveWeaveMetaSnapshot(
    val provenance: ContactProvenance?,
    val weavePersonaStatus: WeavePersonaStatus?,
    val ownerPersonaRefresh: Pair<PersonaInfo, PublicIdentity>?,
    val starterWords: org.skyrod.subverse.ffi.WordSuggestionsResult?,
    val openDocRefresh: Pair<UiTree?, ItemRelationsView>?,
    val openRelRefresh: Pair<UiTree?, ItemRelationsView>?
)

private data class WeaveDirectorySnapshot(
    val weaves: List<WeaveSummary>,
    val pendingIntros: List<PendingIntroView>,
    val starterWeaves: List<StarterWeaveInfo>? = null,
    val trustedContacts: List<ContactProvenance>? = null,
    val personas: List<PersonaInfo>? = null,
    val activePersona: PersonaInfo? = null,
    val publicIdentity: PublicIdentity? = null,
    val weavePersonaStatuses: Map<String, WeavePersonaStatus>? = null
)

private data class StackSnapshot(
    val pills: List<StackPill>,
    val safeSlot: Int,
    val tree: UiTree?,
    val history: List<HistoryEntry>
)

private data class AuthStagesSnapshot(
    val onboarding: OnboardingStatus,
    val qrStage: QrIntroStage,
    val pairStage: PairDeviceStage,
    val delegationInfo: DeviceDelegationInfo
)

@Composable
private fun WeavesScreen(
    weaves: List<WeaveSummary>,
    starterWeaves: List<StarterWeaveInfo>,
    pendingIntros: List<PendingIntroView>,
    identity: PublicIdentity,
    activePersona: PersonaInfo?,
    personas: List<PersonaInfo>,
    weavePersonaStatuses: Map<String, WeavePersonaStatus>,
    netState: HostNetworkState,
    peerMesh: PeerMeshStatus,
    onOpenWeave: (String) -> Unit,
    onEnableBatteryWeave: (String, String) -> Unit,
    onUnhideWeave: (String) -> Unit,
    onOpenNetDialog: () -> Unit,
    onOpenPersona: () -> Unit
) {
    var showStarterWeaves by remember { mutableStateOf(false) }
    var showHiddenWeaves by remember { mutableStateOf(false) }
    val visibleWeaves = weaves.filter { !it.isHidden }
    val hiddenWeaves = weaves.filter { it.isHidden }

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
                        ReceptionBarsButton(netState = netState, peerMesh = peerMesh, onClick = onOpenNetDialog)
                        PersonaBadgeButton(
                            isAnonymous = activePersona?.isAnonymous == true,
                            identity = identity,
                            onClick = onOpenPersona
                        )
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
            if (starterWeaves.isNotEmpty()) {
                item(key = "starter_weaves_toggle") {
                    Surface(
                        color = if (showStarterWeaves) {
                            MaterialTheme.colorScheme.secondaryContainer.copy(alpha = 0.5f)
                        } else {
                            MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.35f)
                        },
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { showStarterWeaves = !showStarterWeaves }
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp, vertical = 12.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = if (showStarterWeaves) "− Starter Weaves" else "+ Starter Weaves",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                                color = MaterialTheme.colorScheme.onSurface
                            )
                            Text(
                                text = "${starterWeaves.count { it.installed }}/${starterWeaves.size}",
                                style = MaterialTheme.typography.labelMedium,
                                fontFamily = FontFamily.Monospace,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }
                    HorizontalDivider()
                }
                if (showStarterWeaves) {
                    val starterGroups = listOf(
                        Triple(
                            "INTERACTIVE",
                            "Interactive weaves you send answers or commands to",
                            starterWeaves.filter { it.batteryId == "kcats_tutorial" }
                        ),
                        Triple(
                            "AUTOMATIC VIEWS",
                            "Read-only live views — populate automatically from chats & followed streams",
                            starterWeaves.filter {
                                it.batteryId != "kcats_tutorial" &&
                                    it.batteryId != "contacts" &&
                                    it.batteryId != "calendar"
                            }
                        ),
                        Triple(
                            "DEVICE SYNC",
                            "Local-only background importers from this device",
                            starterWeaves.filter {
                                it.batteryId == "contacts" || it.batteryId == "calendar"
                            }
                        )
                    )
                    starterGroups.forEach { (groupTitle, groupSubtitle, members) ->
                        if (members.isNotEmpty()) {
                            item(key = "starter_group_$groupTitle") {
                                Surface(
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f),
                                    modifier = Modifier.fillMaxWidth()
                                ) {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(horizontal = 16.dp, vertical = 6.dp),
                                        verticalArrangement = Arrangement.spacedBy(2.dp)
                                    ) {
                                        Text(
                                            text = groupTitle,
                                            style = MaterialTheme.typography.labelSmall,
                                            fontFamily = FontFamily.Monospace,
                                            fontWeight = FontWeight.Bold,
                                            color = MaterialTheme.colorScheme.primary
                                        )
                                        Text(
                                            text = groupSubtitle,
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                }
                                HorizontalDivider()
                            }
                            items(members, key = { "starter_${it.batteryId}" }) { s ->
                                Surface(
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.22f),
                                    modifier = Modifier.fillMaxWidth()
                                ) {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .padding(horizontal = 16.dp, vertical = 10.dp),
                                        verticalArrangement = Arrangement.spacedBy(4.dp)
                                    ) {
                                        Row(
                                            modifier = Modifier.fillMaxWidth(),
                                            horizontalArrangement = Arrangement.SpaceBetween,
                                            verticalAlignment = Alignment.CenterVertically
                                        ) {
                                            Row(
                                                modifier = Modifier.weight(1f),
                                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                                verticalAlignment = Alignment.CenterVertically
                                            ) {
                                                Text(s.icon, style = MaterialTheme.typography.titleMedium)
                                                Text(
                                                    text = s.title,
                                                    style = MaterialTheme.typography.titleSmall,
                                                    fontWeight = FontWeight.SemiBold,
                                                    maxLines = 1,
                                                    overflow = TextOverflow.Ellipsis
                                                )
                                            }
                                            if (s.installed) {
                                                OutlinedButton(
                                                    onClick = { onOpenWeave(s.weaveId) },
                                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)
                                                ) {
                                                    Text("Open", style = MaterialTheme.typography.labelSmall)
                                                }
                                            } else {
                                                Button(
                                                    onClick = { onEnableBatteryWeave(s.batteryId, s.weaveId) },
                                                    contentPadding = PaddingValues(horizontal = 12.dp, vertical = 4.dp)
                                                ) {
                                                    Text("+ Add", style = MaterialTheme.typography.labelSmall)
                                                }
                                            }
                                        }
                                        Text(
                                            text = s.description,
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant
                                        )
                                    }
                                }
                                HorizontalDivider()
                            }
                        }
                    }
                }
            }

            items(visibleWeaves, key = { it.weaveId }) { w ->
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
                                if (personas.size > 1) {
                                    val owner = weavePersonaStatuses[w.weaveId]?.owner
                                    if (owner != null) {
                                        Surface(
                                            shape = RoundedCornerShape(6.dp),
                                            color = MaterialTheme.colorScheme.surfaceVariant
                                        ) {
                                            Text(
                                                text = if (owner.isAnonymous) {
                                                    "🕶️ ${owner.displayName}"
                                                } else {
                                                    owner.displayName
                                                },
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 1,
                                                modifier = Modifier.padding(horizontal = 5.dp, vertical = 1.dp)
                                            )
                                        }
                                    }
                                }
                                if (w.weaveId != "workspace" && !w.isRunning) {
                                    Text(
                                        text = "⏸",
                                        style = MaterialTheme.typography.labelSmall
                                    )
                                }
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

            if (hiddenWeaves.isNotEmpty()) {
                item(key = "hidden_weaves_toggle") {
                    Surface(
                        color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.3f),
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { showHiddenWeaves = !showHiddenWeaves }
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.SpaceBetween,
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            Text(
                                text = "${if (showHiddenWeaves) "▾" else "▸"} 👁 Hidden (${hiddenWeaves.size})",
                                style = MaterialTheme.typography.labelLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant
                            )
                        }
                    }
                    HorizontalDivider()
                }
                if (showHiddenWeaves) {
                    items(hiddenWeaves, key = { "hidden_${it.weaveId}" }) { hw ->
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onOpenWeave(hw.weaveId) }
                                .padding(horizontal = 16.dp, vertical = 10.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            verticalAlignment = Alignment.CenterVertically
                        ) {
                            val hwPeerRoot = hw.peerRootAddress?.takeIf { it.isNotBlank() }
                            if (hwPeerRoot != null) {
                                VisualHashBadge(
                                    rootId = hwPeerRoot,
                                    label = "${hw.title} Root ID",
                                    size = 28.dp,
                                    onClickOverride = { onOpenWeave(hw.weaveId) }
                                )
                            } else {
                                Text(hw.avatarGlyph, style = MaterialTheme.typography.titleMedium)
                            }
                            Row(
                                modifier = Modifier.weight(1f),
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                verticalAlignment = Alignment.CenterVertically
                            ) {
                                Text(
                                    text = hw.title,
                                    style = MaterialTheme.typography.bodyMedium,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis
                                )
                                if (hw.weaveId != "workspace" && !hw.isRunning) {
                                    Text("⏸", style = MaterialTheme.typography.labelSmall)
                                }
                            }
                            TextButton(onClick = { onUnhideWeave(hw.weaveId) }) {
                                Text("Show")
                            }
                        }
                        HorizontalDivider()
                    }
                }
            }
        }
    }
}
