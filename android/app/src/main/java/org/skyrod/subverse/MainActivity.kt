package org.skyrod.subverse

import android.app.Activity
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.core.content.IntentCompat
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.layout.widthIn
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
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import androidx.core.view.WindowCompat
import java.io.ByteArrayOutputStream
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.ffi.ConversationSummary
import org.skyrod.subverse.ffi.HistoryEntry
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.PeerMeshStatus
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.TimelineMessage
import org.skyrod.subverse.ffi.UiTree
import org.skyrod.subverse.ui.PersonaBadgeButton
import org.skyrod.subverse.ui.ReceptionBarsButton
import org.skyrod.subverse.ui.StackWorkbenchDock
import org.skyrod.subverse.ui.TypeIconBadge
import org.skyrod.subverse.ui.UiTreeView
import kotlin.math.roundToInt

private data class ShareArrival(
    val ingestedCount: Int,
    val errorMessage: String?
)

private object SubverseRuntime {
    val ioScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val shareChannel = Channel<ShareArrival>(Channel.BUFFERED)
    val shareEvents = shareChannel.receiveAsFlow()

    @Volatile
    var host: AndroidPlatformHost? = null

    @Volatile
    var node: SubverseNode? = null

    @Synchronized
    fun ensure(appContext: Context): Pair<AndroidPlatformHost, SubverseNode> {
        val existingHost = host
        val existingNode = node
        if (existingHost != null && existingNode != null) {
            return existingHost to existingNode
        }

        val cache = Cache(appContext)
        cache.init()
        val cachePath = cache.getPath().canonicalPath
        val schemasPath = cache.getSchemasPath().canonicalPath
        val dbFile = appContext.getDatabasePath("subverse.db").apply {
            parentFile?.mkdirs()
        }
        val dbPath = dbFile.canonicalPath
        val deviceName = listOfNotNull(
            Build.MANUFACTURER?.trim()?.takeIf { it.isNotEmpty() },
            Build.MODEL?.trim()?.takeIf { it.isNotEmpty() }
        ).distinct().joinToString(" ").ifBlank { "Android" }

        val newHost = AndroidPlatformHost(appContext)
        val newNode = SubverseNode(cachePath, schemasPath, dbPath, deviceName, newHost)
        newHost.attachedNode = newNode
        newHost.startMonitoring()

        host = newHost
        node = newNode
        return newHost to newNode
    }

    fun ingestShareIntent(appContext: Context, node: SubverseNode, intent: Intent?) {
        val action = intent?.action ?: return
        if (action != Intent.ACTION_SEND && action != Intent.ACTION_SEND_MULTIPLE) return

        ioScope.launch {
            val uris = LinkedHashSet<Uri>()
            if (action == Intent.ACTION_SEND) {
                IntentCompat.getParcelableExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.let { uris.add(it) }
            } else if (action == Intent.ACTION_SEND_MULTIPLE) {
                IntentCompat.getParcelableArrayListExtra(intent, Intent.EXTRA_STREAM, Uri::class.java)
                    ?.forEach { uris.add(it) }
            }
            intent.clipData?.let { clip ->
                for (i in 0 until clip.itemCount) {
                    clip.getItemAt(i)?.uri?.let { uris.add(it) }
                }
            }

            var ingested = 0
            var firstError: String? = null

            for (uri in uris) {
                val res = runCatching {
                    ingestSingleUri(appContext, node, uri, intent.type)
                }
                res.fold(
                    onSuccess = { outcome ->
                        if (outcome.ok) {
                            ingested++
                        } else if (firstError == null) {
                            firstError = outcome.errorMessage
                        }
                    },
                    onFailure = { err ->
                        if (firstError == null) {
                            firstError = err.message ?: "Failed reading shared item"
                        }
                    }
                )
            }

            if (uris.isEmpty()) {
                val sharedText = intent.getStringExtra(Intent.EXTRA_TEXT)?.trim().orEmpty()
                if (sharedText.isNotEmpty()) {
                    val outcome = if (sharedText.contains("BEGIN:VCARD", ignoreCase = true)) {
                        node.ingestSharedVcard(sharedText)
                    } else {
                        node.ingestSharedText(sharedText)
                    }
                    if (outcome.ok) {
                        ingested++
                    } else if (firstError == null) {
                        firstError = outcome.errorMessage
                    }
                }
            }

            if (ingested > 0 || firstError != null) {
                shareChannel.trySend(ShareArrival(ingestedCount = ingested, errorMessage = firstError))
            }
        }
    }

    private fun ingestSingleUri(
        appContext: Context,
        node: SubverseNode,
        uri: Uri,
        fallbackMime: String?
    ): org.skyrod.subverse.ffi.EvalOutcome {
        val resolver = appContext.contentResolver
        val displayName = queryDisplayName(appContext, uri)
        val mime = (resolver.getType(uri) ?: fallbackMime ?: "").lowercase()
        val lowerName = displayName.lowercase()

        if (mime.contains("vcard") || lowerName.endsWith(".vcf")) {
            val vcfText = resolver.openInputStream(uri)?.use {
                it.bufferedReader(Charsets.UTF_8).readText()
            } ?: throw IllegalArgumentException("Unable to open shared vCard URI")
            return node.ingestSharedVcard(vcfText)
        }

        val looksLikeImage = mime.startsWith("image/") ||
            lowerName.endsWith(".jpg") ||
            lowerName.endsWith(".jpeg") ||
            lowerName.endsWith(".png") ||
            lowerName.endsWith(".webp")

        if (looksLikeImage) {
            val rawBytes = resolver.openInputStream(uri)?.use { it.readBytes() }
                ?: throw IllegalArgumentException("Unable to read shared image URI")
            val decoded = BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size)
                ?: throw IllegalArgumentException("Unsupported image format: $displayName")

            val w = decoded.width
            val h = decoded.height
            val maxEdge = maxOf(w, h)
            return if (maxEdge <= 1280 && rawBytes.size <= 512_000) {
                val outMime = mime.takeIf { it.startsWith("image/") } ?: "image/jpeg"
                node.ingestSharedImage(displayName, outMime, w.toUInt(), h.toUInt(), rawBytes)
            } else {
                val scale = if (maxEdge > 1280) 1280f / maxEdge.toFloat() else 1f
                val targetW = (w * scale).roundToInt().coerceAtLeast(1)
                val targetH = (h * scale).roundToInt().coerceAtLeast(1)
                val scaled = if (targetW != w || targetH != h) {
                    Bitmap.createScaledBitmap(decoded, targetW, targetH, true)
                } else {
                    decoded
                }
                val out = ByteArrayOutputStream()
                scaled.compress(Bitmap.CompressFormat.JPEG, 85, out)
                val jpegBytes = out.toByteArray()
                val baseName = displayName.substringBeforeLast('.', displayName)
                node.ingestSharedImage(
                    "$baseName.jpg",
                    "image/jpeg",
                    scaled.width.toUInt(),
                    scaled.height.toUInt(),
                    jpegBytes
                )
            }
        }

        val textContent = resolver.openInputStream(uri)?.use {
            it.bufferedReader(Charsets.UTF_8).readText()
        } ?: throw IllegalArgumentException("Unable to read shared content")
        return if (textContent.contains("BEGIN:VCARD", ignoreCase = true)) {
            node.ingestSharedVcard(textContent)
        } else {
            node.ingestSharedText(textContent)
        }
    }

    private fun queryDisplayName(appContext: Context, uri: Uri): String {
        runCatching {
            appContext.contentResolver.query(
                uri,
                arrayOf(OpenableColumns.DISPLAY_NAME),
                null,
                null,
                null
            )?.use { cursor ->
                val idx = cursor.getColumnIndex(OpenableColumns.DISPLAY_NAME)
                if (idx >= 0 && cursor.moveToFirst()) {
                    val name = cursor.getString(idx)
                    if (!name.isNullOrBlank()) return name
                }
            }
        }
        return uri.lastPathSegment?.substringAfterLast('/')?.takeIf { it.isNotBlank() }
            ?: "shared_item"
    }
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val (platformHost, subverseNode) = SubverseRuntime.ensure(applicationContext)
        if (savedInstanceState == null) {
            SubverseRuntime.ingestShareIntent(applicationContext, subverseNode, intent)
        }

        setContent {
            SubverseTheme {
                SubverseApp(node = subverseNode, host = platformHost)
            }
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        val (_, subverseNode) = SubverseRuntime.ensure(applicationContext)
        SubverseRuntime.ingestShareIntent(applicationContext, subverseNode, intent)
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
    val scope = rememberCoroutineScope()
    val netState by host.liveNetwork.collectAsState()

    var activeChatId by remember { mutableStateOf<String?>("workspace") }
    var refreshTick by remember { mutableIntStateOf(0) }

    var conversations by remember { mutableStateOf<List<ConversationSummary>>(emptyList()) }
    var messages by remember { mutableStateOf<List<TimelineMessage>>(emptyList()) }
    var stackPills by remember { mutableStateOf<List<StackPill>>(emptyList()) }
    var selectedSlot by remember { mutableIntStateOf(0) }
    var stackExpanded by remember { mutableStateOf(false) }
    var inspectedTree by remember { mutableStateOf<UiTree?>(null) }
    var suggestedWords by remember { mutableStateOf<List<SuggestedWord>>(emptyList()) }
    var historyEntries by remember { mutableStateOf<List<HistoryEntry>>(emptyList()) }

    var isKcatsMode by remember { mutableStateOf(false) }
    var composerText by remember { mutableStateOf("") }
    var errorBanner by remember { mutableStateOf<String?>(null) }
    var showContactInfo by remember { mutableStateOf(false) }
    var showNetDialog by remember { mutableStateOf(false) }
    var showPersonaSheet by remember { mutableStateOf(false) }
    var showHistorySheet by remember { mutableStateOf(false) }
    var shippingAddress by remember { mutableStateOf("") }
    var peerMesh by remember {
        mutableStateOf(PeerMeshStatus(peerId = "", listenAddrs = emptyList(), connectedPeers = emptyList()))
    }

    var dockTopRootY by remember { mutableFloatStateOf(Float.MAX_VALUE) }
    var draggingPill by remember { mutableStateOf<StackPill?>(null) }
    var dragRootOffset by remember { mutableStateOf<Offset?>(null) }

    LaunchedEffect(Unit) {
        host.events.collect {
            refreshTick++
        }
    }

    LaunchedEffect(Unit) {
        SubverseRuntime.shareEvents.collect { arrival ->
            if (activeChatId == null) {
                activeChatId = "workspace"
            }
            if (arrival.ingestedCount > 0) {
                stackExpanded = true
                selectedSlot = 0
            }
            errorBanner = arrival.errorMessage
            refreshTick++
        }
    }

    LaunchedEffect(activeChatId, selectedSlot, stackExpanded, refreshTick) {
        val snapshot = withContext(Dispatchers.IO) {
            val convs = node.conversations()
            val cid = activeChatId
            val msgs = if (cid != null) node.timelineMessages(cid) else emptyList()
            val pills = node.stackStrip()
            val safeSlot = selectedSlot.coerceIn(0, (pills.size - 1).coerceAtLeast(0))
            val tree = if (stackExpanded && pills.isNotEmpty()) {
                node.inspectSlot(safeSlot.toUInt())
            } else {
                null
            }
            val words = if (cid != null) node.suggestedWords(cid) else emptyList()
            val hist = node.commandHistory()
            val addr = node.shippingAddress()
            val mesh = node.peerMeshStatus()
            RefreshSnapshot(convs, msgs, pills, safeSlot, tree, words, hist, addr, mesh)
        }
        conversations = snapshot.conversations
        messages = snapshot.messages
        stackPills = snapshot.pills
        selectedSlot = snapshot.safeSlot
        inspectedTree = snapshot.tree
        suggestedWords = snapshot.words
        historyEntries = snapshot.history
        shippingAddress = snapshot.shippingAddress
        peerMesh = snapshot.peerMesh
    }

    if (activeChatId == null) {
        InboxScreen(
            conversations = conversations,
            netState = netState,
            peerCount = peerMesh.connectedPeers.size,
            onOpenChat = { id ->
                showContactInfo = false
                errorBanner = null
                activeChatId = id
            },
            onOpenNetDialog = { showNetDialog = true },
            onOpenPersona = { showPersonaSheet = true }
        )
    } else {
        val cidNonNull = activeChatId!!
        val isWorkspace = cidNonNull == "workspace"
        val currentSummary = conversations.find { it.chatId == cidNonNull }

        BackHandler {
            draggingPill = null
            dragRootOffset = null
            activeChatId = null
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
                                modifier = Modifier.weight(1f)
                            ) {
                                IconButton(onClick = { activeChatId = null }) {
                                    Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Inbox")
                                }
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                    modifier = Modifier
                                        .clip(RoundedCornerShape(10.dp))
                                        .clickable { showContactInfo = !showContactInfo }
                                        .padding(horizontal = 6.dp, vertical = 4.dp)
                                ) {
                                    Surface(
                                        shape = CircleShape,
                                        color = MaterialTheme.colorScheme.secondaryContainer,
                                        modifier = Modifier.size(32.dp)
                                    ) {
                                        Box(contentAlignment = Alignment.Center) {
                                            Text(text = currentSummary?.avatarGlyph ?: "💬")
                                        }
                                    }
                                    Text(
                                        text = currentSummary?.displayName ?: cidNonNull,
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
                                if (!isWorkspace) {
                                    IconButton(
                                        onClick = {
                                            scope.launch(Dispatchers.IO) {
                                                node.pushChatPipe(cidNonNull)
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
                                            contentDescription = "Push Chat Pipe"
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
                                    onClick = { showPersonaSheet = true }
                                )
                            }
                        }

                        AnimatedVisibility(visible = showContactInfo && currentSummary != null) {
                            Surface(
                                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.5f),
                                modifier = Modifier.fillMaxWidth()
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 10.dp),
                                    horizontalArrangement = Arrangement.SpaceBetween,
                                    verticalAlignment = Alignment.CenterVertically
                                ) {
                                    Text(
                                        text = currentSummary?.provenance ?: "",
                                        style = MaterialTheme.typography.bodySmall
                                    )
                                    TextButton(onClick = { showContactInfo = false }) {
                                        Text("Close")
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
                        isKcatsMode = isKcatsMode,
                        composerText = composerText,
                        chatTitle = currentSummary?.displayName ?: "",
                        onDockTopYChanged = { y -> dockTopRootY = y },
                        onPillDragUpdate = { pill, rootPos ->
                            draggingPill = pill
                            dragRootOffset = rootPos
                        },
                        onPillDropAtRoot = { slotIdx, rootPos ->
                            if (!isWorkspace && rootPos.y < dockTopRootY) {
                                scope.launch(Dispatchers.IO) {
                                    val outcome = node.sendStackSlotToChat(slotIdx.toUInt(), cidNonNull)
                                    withContext(Dispatchers.Main) {
                                        errorBanner = if (outcome.ok) null else outcome.errorMessage
                                        refreshTick++
                                    }
                                }
                            }
                        },
                        onSendSlotToChat = { slotIdx ->
                            if (!isWorkspace) {
                                scope.launch(Dispatchers.IO) {
                                    val outcome = node.sendStackSlotToChat(slotIdx.toUInt(), cidNonNull)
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
                            if (!isWorkspace) {
                                isKcatsMode = !isKcatsMode
                            }
                        },
                        onComposerChange = { composerText = it },
                        onSubmitInput = {
                            val text = composerText.trim()
                            if (text.isNotEmpty()) {
                                composerText = ""
                                scope.launch(Dispatchers.IO) {
                                    if (isWorkspace || isKcatsMode) {
                                        val outcome = node.evalKcats(cidNonNull, text)
                                        withContext(Dispatchers.Main) {
                                            errorBanner = if (outcome.ok) null else outcome.errorMessage
                                            refreshTick++
                                        }
                                    } else {
                                        node.sendChatMessage(cidNonNull, text)
                                        withContext(Dispatchers.Main) {
                                            errorBanner = null
                                            refreshTick++
                                        }
                                    }
                                }
                            }
                        },
                        onTapItemHandle = { handle ->
                            scope.launch(Dispatchers.IO) {
                                node.tapItemHandle(handle)
                                withContext(Dispatchers.Main) { refreshTick++ }
                            }
                        },
                        onPayInvoice = { invId ->
                            scope.launch(Dispatchers.IO) {
                                node.payInvoice(cidNonNull, invId)
                                withContext(Dispatchers.Main) { refreshTick++ }
                            }
                        }
                    )
                }
            ) { innerPadding ->
                val hoveringChat = !isWorkspace &&
                    draggingPill != null &&
                    dragRootOffset != null &&
                    dragRootOffset!!.y < dockTopRootY

                val dropBorderColor = when {
                    !hoveringChat -> null
                    draggingPill?.canSendToChat == true -> MaterialTheme.colorScheme.primary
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
                        items(messages, key = { it.id }) { msg ->
                            TimelineMessageBubble(
                                message = msg,
                                onTapHandle = { h ->
                                    scope.launch(Dispatchers.IO) {
                                        node.tapItemHandle(h)
                                        withContext(Dispatchers.Main) { refreshTick++ }
                                    }
                                },
                                onPayInvoice = { invId ->
                                    scope.launch(Dispatchers.IO) {
                                        node.payInvoice(cidNonNull, invId)
                                        withContext(Dispatchers.Main) { refreshTick++ }
                                    }
                                }
                            )
                        }
                    }

                    if (hoveringChat && draggingPill != null) {
                        val canSend = draggingPill!!.canSendToChat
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
                                    "Release to send ${draggingPill!!.summary} to ${currentSummary?.displayName ?: cidNonNull}"
                                } else {
                                    "Local pipe (${draggingPill!!.summary}) cannot be sent in conversation"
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
        var peerAddrInput by remember { mutableStateOf("") }
        var meshFeedback by remember { mutableStateOf<String?>(null) }

        AlertDialog(
            onDismissRequest = { showNetDialog = false },
            title = {
                Text(
                    when {
                        !netState.online -> "Offline · P2P Mesh"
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
                        } else if (netState.metered) {
                            "Metered connection detected; mDNS + Relay circuit discovery active."
                        } else {
                            "Unmetered connection active; mDNS + Kademlia DHT + Relay sync active."
                        },
                        style = MaterialTheme.typography.bodySmall
                    )
                    HorizontalDivider()
                    Text(
                        text = "Local PeerId: ${peerMesh.peerId.ifBlank { "initializing…" }}",
                        style = MaterialTheme.typography.labelSmall,
                        fontFamily = FontFamily.Monospace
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
                            text = "Listen: ${peerMesh.listenAddrs.take(2).joinToString(", ")}",
                            style = MaterialTheme.typography.labelSmall,
                            fontFamily = FontFamily.Monospace,
                            color = MaterialTheme.colorScheme.onSurfaceVariant
                        )
                    }
                    OutlinedTextField(
                        value = peerAddrInput,
                        onValueChange = { peerAddrInput = it },
                        label = { Text("Relay or Peer Multiaddr") },
                        placeholder = { Text("/ip4/192.168.1.10/tcp/41017") },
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
        val cid = activeChatId
        val currentAnon = conversations.find { it.chatId == cid }?.isAnonymous == true
        var editedAddr by remember(shippingAddress) { mutableStateOf(shippingAddress) }

        ModalBottomSheet(onDismissRequest = { showPersonaSheet = false }) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp)
            ) {
                Text("Identity & Profile", style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.Bold)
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
                            label = { Text("Alex Mercer (Public)") }
                        )
                    }
                }
                OutlinedTextField(
                    value = editedAddr,
                    onValueChange = { editedAddr = it },
                    label = { Text("Saved Shipping Address") },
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

private data class RefreshSnapshot(
    val conversations: List<ConversationSummary>,
    val messages: List<TimelineMessage>,
    val pills: List<StackPill>,
    val safeSlot: Int,
    val tree: UiTree?,
    val words: List<SuggestedWord>,
    val history: List<HistoryEntry>,
    val shippingAddress: String,
    val peerMesh: PeerMeshStatus
)

@Composable
private fun InboxScreen(
    conversations: List<ConversationSummary>,
    netState: HostNetworkState,
    peerCount: Int,
    onOpenChat: (String) -> Unit,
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
                    Text("Subverse", style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp)
                    ) {
                        ReceptionBarsButton(netState = netState, peerCount = peerCount, onClick = onOpenNetDialog)
                        PersonaBadgeButton(isAnonymous = false, onClick = onOpenPersona)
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
            items(conversations, key = { it.chatId }) { c ->
                Row(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clickable { onOpenChat(c.chatId) }
                        .padding(horizontal = 16.dp, vertical = 14.dp),
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                    verticalAlignment = Alignment.CenterVertically
                ) {
                    Surface(
                        shape = CircleShape,
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        modifier = Modifier.size(44.dp)
                    ) {
                        Box(contentAlignment = Alignment.Center) {
                            Text(c.avatarGlyph, style = MaterialTheme.typography.titleMedium)
                        }
                    }
                    Column(modifier = Modifier.weight(1f)) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween
                        ) {
                            Text(c.displayName, style = MaterialTheme.typography.titleSmall, fontWeight = FontWeight.SemiBold)
                            if (c.isAnonymous) {
                                Text(
                                    text = "Anon",
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant
                                )
                            }
                        }
                        Text(
                            text = c.preview,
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

@Composable
private fun TimelineMessageBubble(
    message: TimelineMessage,
    onTapHandle: (String) -> Unit,
    onPayInvoice: (String) -> Unit
) {
    if (message.isSystem) {
        Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
            Surface(
                shape = RoundedCornerShape(12.dp),
                color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.6f)
            ) {
                Box(modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp)) {
                    UiTreeView(
                        tree = message.content,
                        onTapHandle = onTapHandle,
                        onPayInvoice = onPayInvoice
                    )
                }
            }
        }
        return
    }

    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = if (message.fromMe) Arrangement.End else Arrangement.Start
    ) {
        Surface(
            shape = RoundedCornerShape(16.dp),
            color = if (message.fromMe) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface,
            contentColor = if (message.fromMe) MaterialTheme.colorScheme.onPrimaryContainer else MaterialTheme.colorScheme.onSurface,
            tonalElevation = if (message.fromMe) 0.dp else 1.dp,
            border = if (message.fromMe) null else BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant.copy(alpha = 0.5f)),
            modifier = Modifier.widthIn(max = 360.dp)
        ) {
            Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (!message.fromMe && message.senderLabel.isNotBlank()) {
                    Text(
                        text = message.senderLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        fontWeight = FontWeight.SemiBold
                    )
                }
                UiTreeView(
                    tree = message.content,
                    onTapHandle = onTapHandle,
                    onPayInvoice = onPayInvoice
                )
            }
        }
    }
}
