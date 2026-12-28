package dev.splitgrid.remote.push

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import dev.splitgrid.remote.MainActivity

data class AlertDeepLink(
    val producerId: String,
    val workspaceId: String?,
    val sessionId: String,
)

object NotificationHelper {
    const val CHANNEL_ID = "splitgrid_alerts"
    const val CHANNEL_NAME = "SplitGrid Alerts"
    const val EXTRA_PRODUCER_ID = "producerId"
    const val EXTRA_WORKSPACE_ID = "workspaceId"
    const val EXTRA_SESSION_ID = "sessionId"
    const val EXTRA_KIND = "kind"

    fun ensureChannel(context: Context) {
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                CHANNEL_ID,
                CHANNEL_NAME,
                NotificationManager.IMPORTANCE_HIGH,
            ).apply {
                description = "Alerts when a SplitGrid agent needs permission, asks a question, or finishes."
                enableVibration(true)
                setShowBadge(true)
            }
            val nm = context.getSystemService(Context.NOTIFICATION_SERVICE) as NotificationManager
            nm.createNotificationChannel(channel)
        }
    }

    fun hasPermission(context: Context): Boolean {
        return if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) ==
                PackageManager.PERMISSION_GRANTED
        } else {
            NotificationManagerCompat.from(context).areNotificationsEnabled()
        }
    }

    fun extractDeepLink(intent: Intent?): AlertDeepLink? {
        if (intent == null) return null
        val pid = intent.getStringExtra(EXTRA_PRODUCER_ID)?.takeIf { it.isNotBlank() } ?: return null
        val sid = intent.getStringExtra(EXTRA_SESSION_ID)?.takeIf { it.isNotBlank() } ?: return null
        val wid = intent.getStringExtra(EXTRA_WORKSPACE_ID)?.takeIf { it.isNotBlank() }
        return AlertDeepLink(producerId = pid, workspaceId = wid, sessionId = sid)
    }

    fun showAlert(
        context: Context,
        title: String,
        subtitle: String?,
        body: String,
        producerId: String,
        workspaceId: String?,
        sessionId: String,
    ) {
        ensureChannel(context)
        if (!hasPermission(context)) return

        val intent = Intent(context, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(EXTRA_PRODUCER_ID, producerId)
            if (!workspaceId.isNullOrBlank()) putExtra(EXTRA_WORKSPACE_ID, workspaceId)
            putExtra(EXTRA_SESSION_ID, sessionId)
        }

        val tag = "$producerId:$sessionId"
        val requestCode = tag.hashCode()
        val pendingIntent = PendingIntent.getActivity(
            context,
            requestCode,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val builder = NotificationCompat.Builder(context, CHANNEL_ID)
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(title)
            .setContentText(body)
            .setStyle(NotificationCompat.BigTextStyle().bigText(body))
            .setPriority(NotificationCompat.PRIORITY_HIGH)
            .setCategory(NotificationCompat.CATEGORY_MESSAGE)
            .setAutoCancel(true)
            .setContentIntent(pendingIntent)

        if (!subtitle.isNullOrBlank()) {
            builder.setSubText(subtitle)
        }

        try {
            NotificationManagerCompat.from(context).notify(tag, 1, builder.build())
        } catch (_: SecurityException) {
            // Permission revoked concurrently.
        }
    }
}
