package dev.splitgrid.remote.push

import android.content.Context
import com.google.firebase.FirebaseApp
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/**
 * Shared holder for the current FCM registration token so [AppViewModel] reacts to token
 * arrivals/refreshes without tight coupling to [FirebaseMessagingService].
 */
object PushTokenBus {
    private val _token = MutableStateFlow<String?>(null)
    val token: StateFlow<String?> = _token.asStateFlow()

    private val _statusNote = MutableStateFlow<String?>(null)
    val statusNote: StateFlow<String?> = _statusNote.asStateFlow()

    fun onToken(newToken: String) {
        if (newToken.isNotBlank()) {
            _token.value = newToken
            _statusNote.value = null
        }
    }

    fun clear() {
        _token.value = null
    }

    /**
     * Fetches the current FCM token if Firebase is configured (i.e. `google-services.json` was
     * bundled in this build). Gracefully reports unavailability when absent.
     */
    fun refreshToken(context: Context) {
        val apps = runCatching { FirebaseApp.getApps(context) }.getOrDefault(emptyList())
        if (apps.isEmpty()) {
            _statusNote.value = "Firebase is not configured in this build (add google-services.json)."
            return
        }
        runCatching {
            FirebaseMessaging.getInstance().token
                .addOnSuccessListener { tok ->
                    if (!tok.isNullOrBlank()) {
                        _token.value = tok
                        _statusNote.value = null
                    }
                }
                .addOnFailureListener { e ->
                    _statusNote.value = "FCM token error: ${e.localizedMessage ?: "unknown"}"
                }
        }.onFailure { e ->
            _statusNote.value = "FCM unavailable: ${e.localizedMessage ?: "unknown"}"
        }
    }

    fun deleteToken(context: Context) {
        _token.value = null
        val apps = runCatching { FirebaseApp.getApps(context) }.getOrDefault(emptyList())
        if (apps.isEmpty()) return
        runCatching {
            FirebaseMessaging.getInstance().deleteToken()
        }
    }
}

class SplitGridMessagingService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        super.onNewToken(token)
        PushTokenBus.onToken(token)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        super.onMessageReceived(message)
        val data = message.data
        val producerId = data[NotificationHelper.EXTRA_PRODUCER_ID] ?: return
        val sessionId = data[NotificationHelper.EXTRA_SESSION_ID] ?: return
        val workspaceId = data[NotificationHelper.EXTRA_WORKSPACE_ID]

        val title = message.notification?.title
            ?: data["title"]
            ?: "SplitGrid Alert"
        val body = message.notification?.body
            ?: data["body"]
            ?: "Session needs your attention"
        val subtitle = data["subtitle"]

        NotificationHelper.showAlert(
            context = applicationContext,
            title = title,
            subtitle = subtitle,
            body = body,
            producerId = producerId,
            workspaceId = workspaceId,
            sessionId = sessionId,
        )
    }
}
