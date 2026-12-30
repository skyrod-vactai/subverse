package org.skyrod.subverse

import android.app.job.JobInfo
import android.app.job.JobScheduler
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.os.Build
import android.os.PowerManager
import android.provider.OpenableColumns
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import androidx.core.content.IntentCompat
import java.io.ByteArrayOutputStream
import kotlin.math.roundToInt
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import org.skyrod.subverse.ffi.EvalOutcome
import org.skyrod.subverse.ffi.NodeEvent
import org.skyrod.subverse.ffi.SubverseNode

internal data class ShareArrival(
    val ingestedCount: Int,
    val errorMessage: String?
)

internal object SubverseRuntime {
    private const val PREFS_NAME = "subverse_prefs"
    private const val KEY_BG_MESH_ENABLED = "background_mesh_enabled"

    val ioScope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    private val shareChannel = Channel<ShareArrival>(Channel.BUFFERED)
    val shareEvents: Flow<ShareArrival> = shareChannel.receiveAsFlow()

    private val openWeaveChannel = Channel<String>(Channel.BUFFERED)
    val openWeaveEvents: Flow<String> = openWeaveChannel.receiveAsFlow()

    @Volatile
    var host: AndroidPlatformHost? = null

    @Volatile
    var node: SubverseNode? = null

    @Volatile
    var meshServiceActive: Boolean = false

    @Volatile
    var foregroundActive: Boolean = false

    @Volatile
    var lastKnownPeerCount: Int = 0

    @Volatile
    var lastMeshNotifKey: Pair<Boolean, Int>? = null

    private const val BG_MESH_NOTIF_MIN_INTERVAL_MS = 30_000L
    private var lastMeshNotifPostMs: Long = 0L
    private var pendingMeshNotifJob: Job? = null

    fun setAppForeground(foreground: Boolean) {
        foregroundActive = foreground
        ioScope.launch {
            runCatching { node?.setAppForeground(foregroundActive) }
            if (foregroundActive) {
                host?.pimBridge?.refreshActiveDomains()
            }
        }
    }

    @Synchronized
    fun updateMeshNotificationIfNeeded(
        ctx: Context,
        online: Boolean,
        peerCount: Int,
        force: Boolean = false
    ) {
        if (!meshServiceActive || !SubverseNotifications.canPostNotifications(ctx)) {
            return
        }
        val key = online to peerCount
        if (!force && key == lastMeshNotifKey) {
            return
        }
        val prevOnline = lastMeshNotifKey?.first
        val nowMs = android.os.SystemClock.elapsedRealtime()
        val elapsedMs = nowMs - lastMeshNotifPostMs
        val shouldThrottle = !force &&
            !foregroundActive &&
            prevOnline == online &&
            lastMeshNotifPostMs > 0L &&
            elapsedMs < BG_MESH_NOTIF_MIN_INTERVAL_MS
        if (shouldThrottle) {
            if (pendingMeshNotifJob?.isActive != true) {
                val waitMs = (BG_MESH_NOTIF_MIN_INTERVAL_MS - elapsedMs).coerceAtLeast(1_000L)
                val appCtx = ctx.applicationContext
                pendingMeshNotifJob = ioScope.launch {
                    delay(waitMs)
                    val liveOnline = host?.liveNetwork?.value?.online ?: online
                    updateMeshNotificationIfNeeded(
                        appCtx,
                        online = liveOnline,
                        peerCount = lastKnownPeerCount,
                        force = false
                    )
                }
            }
            return
        }
        pendingMeshNotifJob?.cancel()
        pendingMeshNotifJob = null
        lastMeshNotifKey = key
        lastMeshNotifPostMs = nowMs
        runCatching {
            val notif = SubverseNotifications.buildMeshForegroundNotification(
                ctx,
                online = online,
                peerCount = peerCount
            )
            NotificationManagerCompat.from(ctx).notify(
                SubverseNotifications.MESH_NOTIFICATION_ID,
                notif
            )
        }
    }

    fun notifyOpenWeave(weaveId: String) {
        if (weaveId.isNotBlank()) {
            openWeaveChannel.trySend(weaveId)
        }
    }

    fun peek(): Pair<AndroidPlatformHost, SubverseNode>? {
        val h = host
        val n = node
        return if (h != null && n != null) (h to n) else null
    }

    @Synchronized
    fun ensure(appContext: Context): Pair<AndroidPlatformHost, SubverseNode> {
        val ctx = appContext.applicationContext
        val existingHost = host
        val existingNode = node
        if (existingHost != null && existingNode != null) {
            return existingHost to existingNode
        }

        val cache = Cache(ctx)
        cache.init()
        val cachePath = cache.getPath().canonicalPath
        val schemasPath = cache.getSchemasPath().canonicalPath
        val dbFile = ctx.getDatabasePath("subverse.db").apply {
            parentFile?.mkdirs()
        }
        val dbPath = dbFile.canonicalPath
        val deviceName = listOfNotNull(
            Build.MANUFACTURER?.trim()?.takeIf { it.isNotEmpty() },
            Build.MODEL?.trim()?.takeIf { it.isNotEmpty() }
        ).distinct().joinToString(" ").ifBlank { "Android" }

        val newHost = AndroidPlatformHost(ctx)
        val newNode = SubverseNode(cachePath, schemasPath, dbPath, deviceName, newHost)
        newHost.attachedNode = newNode
        newHost.startMonitoring()
        if (foregroundActive) {
            newNode.setAppForeground(true)
        }

        ioScope.launch(start = CoroutineStart.UNDISPATCHED) {
            newHost.events.collect { event ->
                when (event) {
                    is NodeEvent.Notify -> {
                        val wl = runCatching {
                            val pm = ctx.getSystemService(Context.POWER_SERVICE) as PowerManager
                            pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "subverse:notify_wake").apply {
                                setReferenceCounted(false)
                                acquire(3_000L)
                            }
                        }.getOrNull()
                        try {
                            SubverseNotifications.postWeaveNotification(ctx, event.notification)
                        } finally {
                            runCatching {
                                if (wl?.isHeld == true) wl.release()
                            }
                        }
                    }

                    is NodeEvent.PeersChanged -> {
                        lastKnownPeerCount = event.count.toInt()
                        updateMeshNotificationIfNeeded(
                            ctx,
                            newHost.liveNetwork.value.online,
                            lastKnownPeerCount
                        )
                    }

                    is NodeEvent.NetworkChanged -> {
                        updateMeshNotificationIfNeeded(
                            ctx,
                            event.state.online,
                            lastKnownPeerCount
                        )
                    }

                    else -> Unit
                }
            }
        }

        host = newHost
        node = newNode
        return newHost to newNode
    }

    fun isBackgroundMeshEnabled(context: Context): Boolean {
        val prefs = context.applicationContext.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        return prefs.getBoolean(KEY_BG_MESH_ENABLED, true)
    }

    fun setBackgroundMeshEnabled(context: Context, enabled: Boolean) {
        val appCtx = context.applicationContext
        val prefs = appCtx.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().putBoolean(KEY_BG_MESH_ENABLED, enabled).apply()
        syncBackgroundSchedule(appCtx)
    }

    fun syncBackgroundSchedule(context: Context) {
        val appCtx = context.applicationContext
        val jobScheduler = appCtx.getSystemService(Context.JOB_SCHEDULER_SERVICE) as JobScheduler

        fun ensurePeriodicSyncJob() {
            if (jobScheduler.getPendingJob(SubverseSyncJobService.JOB_ID) == null) {
                val info = JobInfo.Builder(
                    SubverseSyncJobService.JOB_ID,
                    ComponentName(appCtx, SubverseSyncJobService::class.java)
                )
                    .setRequiredNetworkType(JobInfo.NETWORK_TYPE_ANY)
                    .setPeriodic(15L * 60L * 1000L)
                    .setPersisted(true)
                    .build()
                jobScheduler.schedule(info)
            }
        }

        if (isBackgroundMeshEnabled(appCtx)) {
            runCatching { jobScheduler.cancel(SubverseSyncJobService.JOB_ID) }
            runCatching {
                ContextCompat.startForegroundService(
                    appCtx,
                    Intent(appCtx, SubverseMeshService::class.java)
                )
            }.onFailure {
                // Fallback to JobScheduler if OS denies foreground service start from background (Android 12+)
                runCatching { ensurePeriodicSyncJob() }
            }
        } else {
            runCatching { appCtx.stopService(Intent(appCtx, SubverseMeshService::class.java)) }
            runCatching { ensurePeriodicSyncJob() }
        }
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
                    } else if (sharedText.contains("BEGIN:VCALENDAR", ignoreCase = true)) {
                        node.ingestSharedIcal(sharedText)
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
    ): EvalOutcome {
        return ingestArbitraryUri(appContext, node, uri, fallbackMime)
    }

    fun ingestArbitraryUri(
        appContext: Context,
        node: SubverseNode,
        uri: Uri,
        explicitMime: String? = null
    ): EvalOutcome {
        val resolver = appContext.contentResolver
        val displayName = queryDisplayName(appContext, uri)
        val mime = (resolver.getType(uri) ?: explicitMime ?: "").lowercase()
        val lowerName = displayName.lowercase()

        if (mime.contains("vcard") || lowerName.endsWith(".vcf")) {
            val vcfText = resolver.openInputStream(uri)?.use {
                it.bufferedReader(Charsets.UTF_8).readText()
            } ?: throw IllegalArgumentException("Unable to open shared vCard URI")
            return node.ingestSharedVcard(vcfText)
        }
        if (mime.contains("calendar") || lowerName.endsWith(".ics")) {
            val icsText = resolver.openInputStream(uri)?.use {
                it.bufferedReader(Charsets.UTF_8).readText()
            } ?: throw IllegalArgumentException("Unable to open shared iCalendar URI")
            return node.ingestSharedIcal(icsText)
        }

        val rawBytes = resolver.openInputStream(uri)?.use { it.readBytes() }
            ?: throw IllegalArgumentException("Unable to read shared file: $displayName")

        val isSvg = mime == "image/svg+xml" || lowerName.endsWith(".svg")
        val looksLikeRasterImage = !isSvg && (
            mime.startsWith("image/") ||
                lowerName.endsWith(".jpg") ||
                lowerName.endsWith(".jpeg") ||
                lowerName.endsWith(".png") ||
                lowerName.endsWith(".webp") ||
                lowerName.endsWith(".gif") ||
                lowerName.endsWith(".bmp")
            )
        if (looksLikeRasterImage) {
            ingestRasterImageBytes(node, displayName, mime, rawBytes)?.let { return it }
        }

        return node.ingestFileAttachment(displayName, mime, rawBytes)
    }

    fun ingestImageUri(
        appContext: Context,
        node: SubverseNode,
        uri: Uri,
        explicitName: String? = null,
        explicitMime: String? = null
    ): EvalOutcome {
        val resolver = appContext.contentResolver
        val displayName = explicitName ?: queryDisplayName(appContext, uri)
        val mime = (explicitMime?.takeIf { it.isNotBlank() } ?: resolver.getType(uri) ?: "").lowercase()
        val rawBytes = resolver.openInputStream(uri)?.use { it.readBytes() }
            ?: throw IllegalArgumentException("Unable to read image URI")
        return ingestRasterImageBytes(node, displayName, mime, rawBytes)
            ?: throw IllegalArgumentException("Unsupported image format: $displayName")
    }

    private fun ingestRasterImageBytes(
        node: SubverseNode,
        displayName: String,
        mime: String,
        rawBytes: ByteArray
    ): EvalOutcome? {
        val decoded = BitmapFactory.decodeByteArray(rawBytes, 0, rawBytes.size)
            ?: return null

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

    internal fun queryDisplayName(appContext: Context, uri: Uri): String {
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
