package org.skyrod.subverse

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

class SubverseBootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent?) {
        val action = intent?.action ?: return
        if (action == Intent.ACTION_BOOT_COMPLETED || action == Intent.ACTION_MY_PACKAGE_REPLACED) {
            SubverseNotifications.ensureChannels(context.applicationContext)
            SubverseRuntime.syncBackgroundSchedule(context.applicationContext)
        }
    }
}
