package org.skyrod.subverse

import android.app.Service
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.ServiceCompat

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
        val (host, node) = SubverseRuntime.ensure(applicationContext)
        val netOnline = host.liveNetwork.value.online
        val peerCount = runCatching { node.peerMeshStatus().connectedPeers.size }.getOrDefault(0)
        val notif = SubverseNotifications.buildMeshForegroundNotification(
            applicationContext,
            online = netOnline,
            peerCount = peerCount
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
        SubverseRuntime.lastKnownPeerCount = peerCount
        SubverseRuntime.lastMeshNotifKey = (netOnline to peerCount)
        SubverseRuntime.meshServiceActive = true
        return START_STICKY
    }

    override fun onDestroy() {
        SubverseRuntime.meshServiceActive = false
        SubverseRuntime.lastMeshNotifKey = null
        super.onDestroy()
    }
}
