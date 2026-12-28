package dev.splitgrid.remote

import android.app.Application
import dev.splitgrid.remote.push.NotificationHelper

class SplitGridApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        NotificationHelper.ensureChannel(this)
    }
}
