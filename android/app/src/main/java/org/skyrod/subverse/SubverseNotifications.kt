package org.skyrod.subverse

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.app.Person
import androidx.core.content.ContextCompat
import java.util.concurrent.ConcurrentHashMap
import org.skyrod.subverse.ffi.NotificationPayload
import org.skyrod.subverse.ffi.WeaveCategory

object SubverseNotifications {
    const val CHANNEL_MESH_STATUS = "subverse_mesh_status"
    const val CHANNEL_WEAVES_DEFAULT = "subverse_weaves_default"
    const val CHANNEL_WEAVES_URGENT = "subverse_weaves_urgent"
    const val MESH_NOTIFICATION_ID = 41017
    const val EXTRA_OPEN_WEAVE_ID = "org.skyrod.subverse.EXTRA_OPEN_WEAVE_ID"

    private const val MAX_HISTORY_PER_WEAVE = 5
    private val recentMessages = ConcurrentHashMap<String, ArrayDeque<Triple<String, String, Long>>>()

    fun ensureChannels(context: Context) {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.O) return
        val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager

        val meshChannel = NotificationChannel(
            CHANNEL_MESH_STATUS,
            "Background Mesh",
            NotificationManager.IMPORTANCE_LOW
        ).apply {
            description = "Keeps P2P relay circuits, stream serving, and live weaves active"
            setShowBadge(false)
        }

        val defaultChannel = NotificationChannel(
            CHANNEL_WEAVES_DEFAULT,
            "Weaves & Messages",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "Incoming messages and custom weave notifications"
        }

        val urgentChannel = NotificationChannel(
            CHANNEL_WEAVES_URGENT,
            "Urgent Weave Alerts",
            NotificationManager.IMPORTANCE_HIGH
        ).apply {
            description = "High-priority alerts returned by custom kcats predicates"
            enableVibration(true)
        }

        nm.createNotificationChannels(listOf(meshChannel, defaultChannel, urgentChannel))
    }

    fun weaveNotificationId(weaveId: String): Int =
        50_000 + (weaveId.hashCode() and 0x7FFF)

    fun canPostNotifications(context: Context): Boolean {
        return Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU ||
            ContextCompat.checkSelfPermission(
                context,
                Manifest.permission.POST_NOTIFICATIONS
            ) == PackageManager.PERMISSION_GRANTED
    }

    fun buildMeshForegroundNotification(
        context: Context,
        online: Boolean,
        peerCount: Int
    ): Notification {
        ensureChannels(context)

        val tapIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
        }
        val tapPending = PendingIntent.getActivity(
            context,
            MESH_NOTIFICATION_ID,
            tapIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val stopIntent = Intent(context, SubverseMeshService::class.java).apply {
            action = SubverseMeshService.ACTION_STOP_MESH
        }
        val stopPending = PendingIntent.getService(
            context,
            MESH_NOTIFICATION_ID + 1,
            stopIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val subtitle = when {
            !online -> "Offline · waiting for network"
            peerCount == 1 -> "Connected · 1 peer"
            else -> "Connected · $peerCount peers"
        }

        return NotificationCompat.Builder(context, CHANNEL_MESH_STATUS)
            .setSmallIcon(R.drawable.ic_stat_subverse)
            .setContentTitle("Subverse Mesh Active")
            .setContentText(subtitle)
            .setOngoing(true)
            .setSilent(true)
            .setPriority(NotificationCompat.PRIORITY_LOW)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(tapPending)
            .addAction(0, "Pause", stopPending)
            .build()
    }

    fun postWeaveNotification(context: Context, payload: NotificationPayload) {
        if (!canPostNotifications(context)) return
        ensureChannels(context)

        val channelId = if (payload.urgent) CHANNEL_WEAVES_URGENT else CHANNEL_WEAVES_DEFAULT
        val notifId = weaveNotificationId(payload.weaveId)

        val openIntent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(EXTRA_OPEN_WEAVE_ID, payload.weaveId)
        }
        val openPending = PendingIntent.getActivity(
            context,
            notifId,
            openIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE
        )

        val msgTs = payload.timestampMs.takeIf { it > 0L } ?: System.currentTimeMillis()
        val builder = NotificationCompat.Builder(context, channelId)
            .setSmallIcon(R.drawable.ic_stat_subverse)
            .setContentIntent(openPending)
            .setAutoCancel(true)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setWhen(msgTs)
            .setGroup("subverse_weave_${payload.weaveId}")

        val sender = payload.senderName?.takeIf { it.isNotBlank() }
        if (sender != null) {
            val deque = recentMessages.getOrPut(payload.weaveId) { ArrayDeque() }
            val snapshot = synchronized(deque) {
                while (deque.size >= MAX_HISTORY_PER_WEAVE) {
                    deque.removeFirst()
                }
                deque.addLast(Triple(sender, payload.body, msgTs))
                deque.toList()
            }
            val me = Person.Builder().setName("You").build()
            val style = NotificationCompat.MessagingStyle(me)
            if (payload.category == WeaveCategory.GROUP) {
                style.setConversationTitle("${payload.avatarGlyph} ${payload.weaveTitle}".trim())
                style.isGroupConversation = true
            }
            for ((sName, sBody, sTs) in snapshot) {
                val person = Person.Builder().setName(sName).build()
                style.addMessage(sBody, sTs, person)
            }
            builder
                .setContentTitle(payload.title)
                .setContentText(payload.body)
                .setStyle(style)
        } else {
            val formattedTitle = "${payload.avatarGlyph} ${payload.title}".trim()
            builder
                .setContentTitle(formattedTitle)
                .setContentText(payload.body)
                .setStyle(NotificationCompat.BigTextStyle().bigText(payload.body))
        }

        runCatching {
            NotificationManagerCompat.from(context).notify(notifId, builder.build())
        }
    }

    fun cancelForWeave(context: Context, weaveId: String) {
        recentMessages.remove(weaveId)
        NotificationManagerCompat.from(context).cancel(weaveNotificationId(weaveId))
    }
}
