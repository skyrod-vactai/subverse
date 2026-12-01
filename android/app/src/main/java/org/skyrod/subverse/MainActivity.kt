package org.skyrod.subverse

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ArrowForward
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
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.skyrod.subverse.ffi.ConversationSummary
import org.skyrod.subverse.ffi.HistoryEntry
import org.skyrod.subverse.ffi.HostNetworkState
import org.skyrod.subverse.ffi.StackPill
import org.skyrod.subverse.ffi.SubverseNode
import org.skyrod.subverse.ffi.SuggestedWord
import org.skyrod.subverse.ffi.TimelineMessage
import org.skyrod.subverse.ffi.UiTree
import org.skyrod.subverse.ui.PersonaBadgeButton
import org.skyrod.subverse.ui.ReceptionBarsButton
import org.skyrod.subverse.ui.StackWorkbenchDock
import org.skyrod.subverse.ui.UiTreeView

class MainActivity : ComponentActivity() {
    private lateinit var platformHost: AndroidPlatformHost
    private lateinit var subverseNode: SubverseNode

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        val cache = Cache(applicationContext)
        cache.init()
        val cachePath = cache.getPath().canonicalPath
        val dbPath = applicationContext.getDatabasePath("subverse.db").canonicalPath

        platformHost = AndroidPlatformHost(applicationContext)
        subverseNode = SubverseNode(cachePath, dbPath, platformHost)
        platformHost.attachedNode = subverseNode
        platformHost.startMonitoring()

        setContent {
            MaterialTheme {
                SubverseApp(node = subverseNode, host = platformHost)
            }
        }
    }

    override fun onDestroy() {
        platformHost.stopMonitoring()
        super.onDestroy()
    }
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
    var showContactInfo by remember { mutableStateOf(false) }
    var showNetDialog by remember { mutableStateOf(false) }
    var showPersonaSheet by remember { mutableStateOf(false) }
    var showHistorySheet by remember { mutableStateOf(false) }
    var shippingAddress by remember { mutableStateOf("") }

    LaunchedEffect(Unit) {
        host.events.collect {
            refreshTick++
        }
    }

    LaunchedEffect(activeChatId, selectedSlot, stackExpanded, refreshTick) {
        withContext(Dispatchers.IO) {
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

            conversations = convs
            messages = msgs
            stackPills = pills
            selectedSlot = safeSlot
            inspectedTree = tree
            suggestedWords = words
            historyEntries = hist
            shippingAddress = addr
        }
    }

    if (activeChatId == null) {
        InboxScreen(
            conversations = conversations,
            netState = netState,
            onOpenChat = { id ->
                showContactInfo = false
                activeChatId = id
            },
            onOpenNetDialog = { showNetDialog = true },
            onOpenPersona = { showPersonaSheet = true }
        )
    } else {
        val currentSummary = conversations.find { it.chatId == activeChatId }
        BackHandler {
            activeChatId = null
        }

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
                                    text = currentSummary?.displayName ?: activeChatId!!,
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
                            if (activeChatId != "workspace") {
                                IconButton(
                                    onClick = {
                                        val cid = activeChatId ?: return@IconButton
                                        scope.launch(Dispatchers.IO) {
                                            node.pushChatPipe(cid)
                                            stackExpanded = true
                                            selectedSlot = 0
                                            refreshTick++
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
                    isKcatsMode = isKcatsMode,
                    composerText = composerText,
                    chatTitle = currentSummary?.displayName ?: "",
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
                            refreshTick++
                        }
                    },
                    onReorderStack = { from, to ->
                        scope.launch(Dispatchers.IO) {
                            node.reorderStack(from.toUInt(), to.toUInt())
                            selectedSlot = to.coerceAtLeast(0)
                            refreshTick++
                        }
                    },
                    onPutIntoContainer = { valIdx, contIdx ->
                        scope.launch(Dispatchers.IO) {
                            node.putInto(valIdx.toUInt(), contIdx.toUInt())
                            refreshTick++
                        }
                    },
                    onOpenHistory = { showHistorySheet = true },
                    onRunWord = { w ->
                        val cid = activeChatId ?: "workspace"
                        scope.launch(Dispatchers.IO) {
                            val wasPhotosOnTos = stackPills.firstOrNull()?.summary?.startsWith("Photos") == true
                            node.evalKcats(cid, w)
                            if (w == "photos" || w == "new-stream") {
                                stackExpanded = true
                                selectedSlot = 0
                            } else if (w == "🔳" && wasPhotosOnTos) {
                                stackExpanded = true
                                selectedSlot = 1
                            }
                            refreshTick++
                        }
                    },
                    onToggleInputMode = { isKcatsMode = !isKcatsMode },
                    onComposerChange = { composerText = it },
                    onSubmitInput = {
                        val text = composerText.trim()
                        val cid = activeChatId ?: return@StackWorkbenchDock
                        if (text.isNotEmpty()) {
                            composerText = ""
                            scope.launch(Dispatchers.IO) {
                                if (isKcatsMode) {
                                    node.evalKcats(cid, text)
                                } else {
                                    node.sendChatMessage(cid, text)
                                }
                                refreshTick++
                            }
                        }
                    },
                    onTapItemHandle = { handle ->
                        scope.launch(Dispatchers.IO) {
                            node.tapItemHandle(handle)
                            refreshTick++
                        }
                    },
                    onPayInvoice = { invId ->
                        val cid = activeChatId ?: "shoes"
                        scope.launch(Dispatchers.IO) {
                            node.payInvoice(cid, invId)
                            refreshTick++
                        }
                    }
                )
            }
        ) { innerPadding ->
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding)
                    .background(MaterialTheme.colorScheme.background),
                contentPadding = PaddingValues(12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp)
            ) {
                items(messages, key = { it.id }) { msg ->
                    TimelineMessageBubble(
                        message = msg,
                        onTapHandle = { h ->
                            scope.launch(Dispatchers.IO) {
                                node.tapItemHandle(h)
                                refreshTick++
                            }
                        },
                        onPayInvoice = { invId ->
                            val cid = activeChatId ?: "shoes"
                            scope.launch(Dispatchers.IO) {
                                node.payInvoice(cid, invId)
                                refreshTick++
                            }
                        }
                    )
                }
            }
        }
    }

    if (showNetDialog) {
        AlertDialog(
            onDismissRequest = { showNetDialog = false },
            title = {
                Text(
                    when {
                        !netState.online -> "Offline"
                        netState.metered -> "Connected (Metered)"
                        else -> "Connected (${netState.kind ?: "online"})"
                    }
                )
            },
            text = {
                Text(
                    if (!netState.online) {
                        "No network connection. Messages and stream seals stay queued locally."
                    } else if (netState.metered) {
                        "Metered connection detected via PlatformHost; large sub-streams ask before syncing."
                    } else {
                        "Unmetered connection active; high trust/MB streams sync automatically."
                    }
                )
            },
            confirmButton = {
                TextButton(onClick = { showNetDialog = false }) { Text("OK") }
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
                                    refreshTick++
                                }
                            },
                            label = { Text("Anonymous Cloak") }
                        )
                        FilterChip(
                            selected = !currentAnon,
                            onClick = {
                                scope.launch(Dispatchers.IO) {
                                    node.setPersonaAnonymous(cid, false)
                                    refreshTick++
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
                            refreshTick++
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

@Composable
private fun InboxScreen(
    conversations: List<ConversationSummary>,
    netState: HostNetworkState,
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
                        ReceptionBarsButton(netState = netState, onClick = onOpenNetDialog)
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
            color = if (message.fromMe) Color(0xFF2563EB) else MaterialTheme.colorScheme.surface,
            contentColor = if (message.fromMe) Color.White else MaterialTheme.colorScheme.onSurface,
            tonalElevation = if (message.fromMe) 0.dp else 1.dp,
            modifier = Modifier.widthIn(max = 360.dp)
        ) {
            Column(modifier = Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (!message.fromMe && message.senderLabel.isNotBlank()) {
                    Text(
                        text = message.senderLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = Color(0xFF2563EB),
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
