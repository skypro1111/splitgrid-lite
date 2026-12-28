package dev.splitgrid.remote

import android.content.Intent
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.viewModels
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import dev.splitgrid.remote.auth.AuthManager
import dev.splitgrid.remote.push.NotificationHelper
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.ui.SplitGridApp
import dev.splitgrid.remote.ui.theme.SplitGridTheme

class MainActivity : ComponentActivity() {
    private val viewModel: AppViewModel by viewModels()

    private val processObserver = object : DefaultLifecycleObserver {
        override fun onStart(owner: LifecycleOwner) {
            viewModel.onForegroundChanged(true)
        }

        override fun onStop(owner: LifecycleOwner) {
            viewModel.onForegroundChanged(false)
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(0xFF141414.toInt()),
            navigationBarStyle = SystemBarStyle.dark(0xFF141414.toInt()),
        )
        ProcessLifecycleOwner.get().lifecycle.addObserver(processObserver)
        handleIncomingIntent(intent)

        setContent {
            SplitGridTheme {
                SplitGridApp(viewModel = viewModel)
            }
        }
    }

    override fun onResume() {
        super.onResume()
        // If user dismissed Chrome Custom Tab without completing OAuth, clear signing-in spinner.
        if (intent?.data?.scheme != "splitgrid") {
            viewModel.cancelSigningInIfIdle()
        }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        handleIncomingIntent(intent)
    }

    override fun onDestroy() {
        ProcessLifecycleOwner.get().lifecycle.removeObserver(processObserver)
        super.onDestroy()
    }

    private fun handleIncomingIntent(intent: Intent?) {
        val uri = intent?.data
        if (uri != null && uri.toString().startsWith(AuthManager.REDIRECT_URI, ignoreCase = true)) {
            viewModel.handleOAuthCallback(uri.toString())
            // Consume data so re-resuming doesn't replay the callback.
            intent.data = null
            return
        }
        val link = NotificationHelper.extractDeepLink(intent)
        if (link != null) {
            viewModel.handleNotificationDeepLink(link)
            intent?.removeExtra(NotificationHelper.EXTRA_SESSION_ID)
        }
    }
}
