package org.skyrod.subverse

import android.app.job.JobParameters
import android.app.job.JobService
import kotlinx.coroutines.launch

class SubverseSyncJobService : JobService() {

    companion object {
        const val JOB_ID = 41018
    }

    override fun onStartJob(params: JobParameters?): Boolean {
        SubverseRuntime.ioScope.launch {
            runCatching {
                SubverseNotifications.ensureChannels(applicationContext)
                val (_, node) = SubverseRuntime.ensure(applicationContext)
                node.syncOnceForBackground(6_000uL)
            }
            jobFinished(params, false)
        }
        return true
    }

    override fun onStopJob(params: JobParameters?): Boolean = false
}
