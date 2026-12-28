package dev.splitgrid.remote.ui.screens

import android.Manifest
import android.content.Intent
import android.os.Build
import android.provider.Settings
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.BuildConfig
import dev.splitgrid.remote.push.NotificationHelper
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.state.AuthPhase
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import kotlinx.coroutines.launch
import uniffi.sg_remote_core.PushRoute
import uniffi.sg_remote_core.RelayUrlException
import uniffi.sg_remote_core.agentLabel
import uniffi.sg_remote_core.authUserDisplay
import uniffi.sg_remote_core.cleanAgentCommands
import uniffi.sg_remote_core.commandAgents
import uniffi.sg_remote_core.coreVersion
import uniffi.sg_remote_core.currentProtocolVersion
import uniffi.sg_remote_core.defaultCommand
import uniffi.sg_remote_core.defaultRelayUrl
import uniffi.sg_remote_core.offersCommand
import uniffi.sg_remote_core.relayTarget

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SettingsScreen(
    uiState: AppUiState,
    viewModel: AppViewModel,
) {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()

    var relayUrl by remember(uiState.settings.relayUrl) { mutableStateOf(uiState.settings.relayUrl) }
    var devMode by remember(uiState.settings.devMode) { mutableStateOf(uiState.settings.devMode) }
    var agentCommands by remember(uiState.settings.agentCommands) { mutableStateOf(uiState.settings.agentCommands) }
    var confirmSignOut by remember { mutableStateOf(false) }
    var pushFeedback by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    var sendingTestPush by remember { mutableStateOf(false) }
    var hasNotifPerm by remember { mutableStateOf(NotificationHelper.hasPermission(context)) }

    val notifPermLauncher = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.RequestPermission(),
    ) { granted ->
        hasNotifPerm = granted || NotificationHelper.hasPermission(context)
        if (hasNotifPerm) viewModel.syncPushDevice()
    }

    LaunchedEffect(Unit) {
        hasNotifPerm = NotificationHelper.hasPermission(context)
        viewModel.loadPushStatus()
    }

    val urlError = remember(relayUrl, devMode) {
        try {
            relayTarget(relayUrl, devMode)
            null
        } catch (e: RelayUrlException) {
            when (e) {
                is RelayUrlException.Invalid -> "Enter the relay's address, like https://stream.splitgrid.dev."
                is RelayUrlException.Insecure -> "The relay must use https. Plain http is allowed only for localhost in dev mode."
            }
        }
    }
    val relayChanged = relayUrl.trim() != uiState.settings.relayUrl || devMode != uiState.settings.devMode
    val commandsChanged = cleanAgentCommands(agentCommands) != uiState.settings.agentCommands
    val canSave = (relayChanged || commandsChanged) && (!relayChanged || urlError == null)

    val allLaunchers = remember(uiState.producers) {
        uiState.producers.values.flatMap { it.launchers.orEmpty() }
    }
    val agentsForSettings = remember(allLaunchers) { commandAgents(allLaunchers) }

    Scaffold(
        containerColor = SgColors.Background,
        topBar = {
            TopAppBar(
                title = { Text("Settings") },
                actions = {
                    TextButton(
                        onClick = {
                            if (commandsChanged) viewModel.updateAgentCommands(agentCommands)
                            if (relayChanged) viewModel.applyRelaySettings(relayUrl.trim(), devMode)
                        },
                        enabled = canSave,
                    ) {
                        Text("Save")
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = SgColors.Background,
                    titleContentColor = SgColors.TextPrimary,
                ),
            )
        },
    ) { innerPadding ->
        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            // ── Account ─────────────────────────────────────────────────────
            item(key = "sec_account") {
                SettingsCard(title = "Account") {
                    when (val auth = uiState.authPhase) {
                        is AuthPhase.SignedIn -> {
                            val display = auth.user?.let { authUserDisplay(it) }?.takeIf { it.isNotBlank() } ?: "WorkOS account"
                            Text(display, style = MaterialTheme.typography.bodyLarge)
                            OutlinedButton(
                                onClick = { confirmSignOut = true },
                                colors = ButtonDefaults.outlinedButtonColors(contentColor = SgColors.Error),
                            ) {
                                Text("Sign out")
                            }
                        }
                        AuthPhase.Dev -> {
                            Text("Dev mode (no sign-in)", style = MaterialTheme.typography.bodyMedium, color = SgColors.TextSecondary)
                        }
                        else -> {
                            Text("Not signed in", style = MaterialTheme.typography.bodyMedium, color = SgColors.TextSecondary)
                        }
                    }
                }
            }

            // ── Relay ───────────────────────────────────────────────────────
            item(key = "sec_relay") {
                SettingsCard(title = "Relay") {
                    OutlinedTextField(
                        value = relayUrl,
                        onValueChange = { relayUrl = it },
                        label = { Text("Relay URL") },
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFontFamily),
                        modifier = Modifier.fillMaxWidth(),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Dev mode", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                "Allows http://localhost:<port> with DEV_FAKE_AUTH=1.",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                        }
                        Switch(checked = devMode, onCheckedChange = { devMode = it })
                    }
                    if (urlError != null) {
                        Text(urlError, style = MaterialTheme.typography.bodySmall, color = SgColors.Error)
                    }
                    TextButton(
                        onClick = {
                            relayUrl = defaultRelayUrl()
                            devMode = false
                        },
                        enabled = relayUrl != defaultRelayUrl() || devMode,
                    ) {
                        Text("Reset to default")
                    }
                }
            }

            // ── Notifications & FCM ─────────────────────────────────────────
            item(key = "sec_notifications") {
                SettingsCard(title = "Notifications & Push") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Notify me", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                "Alerts when an agent needs permission, asks a question, or finishes.",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                        }
                        Switch(
                            checked = uiState.settings.notifyEnabled,
                            onCheckedChange = { viewModel.setNotifyEnabled(it) },
                        )
                    }

                    if (!hasNotifPerm) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                "Notification permission not granted",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.Waiting,
                                modifier = Modifier.weight(1f),
                            )
                            OutlinedButton(
                                onClick = {
                                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU) {
                                        notifPermLauncher.launch(Manifest.permission.POST_NOTIFICATIONS)
                                    } else {
                                        val intent = Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS).apply {
                                            putExtra(Settings.EXTRA_APP_PACKAGE, context.packageName)
                                        }
                                        runCatching { context.startActivity(intent) }
                                    }
                                },
                            ) {
                                Text("Enable")
                            }
                        }
                    }

                    val pushStatusText = when {
                        uiState.push.route == PushRoute.NATIVE && !uiState.push.registeredToken.isNullOrBlank() -> "FCM registered & active"
                        uiState.push.route == PushRoute.NATIVE -> "Relay push active"
                        uiState.push.nativeInfo?.available == true -> "Relay supports FCM (waiting for token)"
                        uiState.push.nativeInfo != null -> "Relay push not configured"
                        else -> "Checking relay…"
                    }
                    InfoRow("Push status", pushStatusText)

                    if (!uiState.push.problem.isNullOrBlank()) {
                        Text(uiState.push.problem!!, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                    }

                    if (uiState.push.route == PushRoute.NATIVE) {
                        Button(
                            onClick = {
                                sendingTestPush = true
                                scope.launch {
                                    val err = viewModel.sendTestPush()
                                    pushFeedback = if (err != null) err to true else "Test push sent." to false
                                    sendingTestPush = false
                                }
                            },
                            enabled = !sendingTestPush,
                        ) {
                            Text(if (sendingTestPush) "Sending…" else "Send test push")
                        }
                    }

                    pushFeedback?.let { (msg, isErr) ->
                        Text(
                            text = msg,
                            style = MaterialTheme.typography.bodySmall,
                            color = if (isErr) SgColors.Error else SgColors.Done,
                        )
                    }
                }
            }

            // ── Mutes ───────────────────────────────────────────────────────
            item(key = "sec_mutes") {
                val mutedWorkspaces = uiState.mutes.workspaces
                val mutedSessions = uiState.mutes.sessions
                SettingsCard(title = "Muted notifications") {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.SpaceBetween,
                    ) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text("Mute all notifications", style = MaterialTheme.typography.bodyMedium)
                            Text(
                                "Silence alerts from all workspaces and sessions across your devices.",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                        }
                        Switch(
                            checked = uiState.mutes.all,
                            onCheckedChange = { viewModel.setMutedAll(it) },
                        )
                    }
                    HorizontalDivider(color = SgColors.Border)
                    if (mutedWorkspaces.isEmpty() && mutedSessions.isEmpty()) {
                        Text(
                            "No muted workspaces or sessions.",
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.TextSecondary,
                        )
                    } else {
                        mutedWorkspaces.forEach { w ->
                            val producer = uiState.producers[w.producerId]
                            val wsName = producer?.workspaces?.firstOrNull { it.id == w.workspaceId }?.name ?: w.workspaceId
                            val label = "${producer?.envName ?: w.producerId} › $wsName"
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(label, style = MaterialTheme.typography.bodyMedium)
                                    Text("Workspace", style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
                                }
                                TextButton(onClick = { viewModel.toggleWorkspaceMute(w.producerId, w.workspaceId) }) {
                                    Text("Unmute")
                                }
                            }
                            HorizontalDivider(color = SgColors.Border)
                        }
                        mutedSessions.forEach { s ->
                            val producer = uiState.producers[s.producerId]
                            val sessTitle = producer?.sessions?.firstOrNull { it.id == s.sessionId }?.title ?: s.sessionId
                            Row(
                                modifier = Modifier.fillMaxWidth(),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(sessTitle, style = MaterialTheme.typography.bodyMedium)
                                    Text("Session", style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
                                }
                                TextButton(onClick = { viewModel.toggleSessionMute(s.producerId, s.sessionId) }) {
                                    Text("Unmute")
                                }
                            }
                            HorizontalDivider(color = SgColors.Border)
                        }
                    }
                }
            }

            // ── Agent launch commands ───────────────────────────────────────
            item(key = "sec_agent_cmds") {
                SettingsCard(title = "Agent launch commands") {
                    Text(
                        "Optional wrapper command for \"New agent\" (empty uses the agent's default).",
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                    )
                    agentsForSettings.forEach { agent ->
                        val typed = agentCommands[agent].orEmpty()
                        OutlinedTextField(
                            value = typed,
                            onValueChange = { v -> agentCommands = agentCommands + (agent to v) },
                            label = { Text(agentLabel(agent)) },
                            placeholder = { Text(defaultCommand(agent), fontFamily = MonoFontFamily) },
                            singleLine = true,
                            textStyle = MaterialTheme.typography.bodyMedium.copy(fontFamily = MonoFontFamily),
                            modifier = Modifier.fillMaxWidth(),
                        )
                        val cleaned = cleanAgentCommands(agentCommands)[agent]
                        if (allLaunchers.isNotEmpty() && cleaned != null && !offersCommand(allLaunchers, agent, cleaned)) {
                            Text(
                                "No open window offers \"$cleaned\" for ${agentLabel(agent)}; default will be used.",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.Waiting,
                            )
                        }
                    }
                }
            }

            // ── About ───────────────────────────────────────────────────────
            item(key = "sec_about") {
                SettingsCard(title = "About") {
                    InfoRow("App version", BuildConfig.VERSION_NAME)
                    InfoRow("Rust core", coreVersion())
                    InfoRow("Protocol", "v${currentProtocolVersion()}")
                }
            }
        }
    }

    if (confirmSignOut) {
        AlertDialog(
            onDismissRequest = { confirmSignOut = false },
            containerColor = SgColors.Surface,
            title = { Text("Sign out of SplitGrid Remote?") },
            text = { Text("This unregisters push notifications on this device and clears cached transcripts.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        confirmSignOut = false
                        viewModel.signOut()
                    },
                ) {
                    Text("Sign out", color = SgColors.Error)
                }
            },
            dismissButton = {
                TextButton(onClick = { confirmSignOut = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun SettingsCard(
    title: String,
    content: @Composable () -> Unit,
) {
    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Text(
                text = title.uppercase(),
                style = MaterialTheme.typography.labelSmall,
                color = SgColors.TextSecondary,
            )
            content()
        }
    }
}

@Composable
private fun InfoRow(label: String, value: String) {
    Row(
        modifier = Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.SpaceBetween,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(label, style = MaterialTheme.typography.bodyMedium, color = SgColors.TextSecondary)
        Text(value, style = MaterialTheme.typography.bodyMedium, fontFamily = MonoFontFamily, color = SgColors.TextPrimary)
    }
}
