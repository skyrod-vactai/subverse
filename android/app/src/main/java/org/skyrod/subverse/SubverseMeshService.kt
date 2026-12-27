package org.skyrod.subverse

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.ServiceCompat
import kotlinx.coroutines.launch

class SubverseMeshService : Service() {

    companion object {
        const val ACTION_STOP_MESH = "org.skyrod.subverse.ACTION_STOP_MESH"
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == ACTION_STOP_MESH) {
            SubverseRuntime.meshServiceActive = false
            SubverseRuntime.lastMeshNotifKey = null
            SubverseRuntime.setBackgroundMeshEnabled(applicationContext, false)
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            stopSelf()
            return START_NOT_STICKY
        }

        SubverseNotifications.ensureChannels(applicationContext)
        // Call startForeground() immediately on the main thread using cached state so slow
        // node boot / FFI calls never trigger an Android 20s Service ANR.
        val cachedOnline = SubverseRuntime.host?.liveNetwork?.value?.online ?: true
        val cachedPeers = SubverseRuntime.lastKnownPeerCount
        val notif = SubverseNotifications.buildMeshForegroundNotification(
            applicationContext,
            online = cachedOnline,
            peerCount = cachedPeers
        )

        val fgType = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE) {
            ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE
        } else {
            0
        }
        ServiceCompat.startForeground(
            this,
            SubverseNotifications.MESH_NOTIFICATION_ID,
            notif,
            fgType
        )
        SubverseRuntime.lastMeshNotifKey = (cachedOnline to cachedPeers)
        SubverseRuntime.meshServiceActive = true

        val appCtx = applicationContext
        SubverseRuntime.ioScope.launch {
            runCatching {
                val (host, node) = SubverseRuntime.ensure(appCtx)
                val netOnline = host.liveNetwork.value.online
                val peerCount = runCatching { node.peerMeshStatus().connectedPeers.size }
                    .getOrDefault(SubverseRuntime.lastKnownPeerCount)
                SubverseRuntime.lastKnownPeerCount = peerCount
                SubverseRuntime.updateMeshNotificationIfNeeded(
                    appCtx,
                    online = netOnline,
                    peerCount = peerCount,
                    force = true
                )
            }
        }
        return START_STICKY
    }

    override fun onDestroy() {
        SubverseRuntime.meshServiceActive = false
        SubverseRuntime.lastMeshNotifKey = null
        super.onDestroy()
    }
}
