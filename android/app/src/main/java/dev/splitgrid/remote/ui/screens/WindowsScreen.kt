package dev.splitgrid.remote.ui.screens

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Computer
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.ui.components.EmptyStateView
import dev.splitgrid.remote.ui.components.MuteAllActionButton
import dev.splitgrid.remote.ui.components.MutedAllBanner
import dev.splitgrid.remote.ui.components.OutdatedLiteBanner
import dev.splitgrid.remote.ui.components.TagChip
import dev.splitgrid.remote.ui.components.WaitingBadge
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.EnvNode
import uniffi.sg_remote_core.currentProtocolVersion

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WindowsScreen(
    uiState: AppUiState,
    onSetMutedAll: (Boolean) -> Unit,
    onOpenWindow: (producerId: String) -> Unit,
) {
    val devices = uiState.devices
    val currentProtoV = currentProtocolVersion()

    Scaffold(
        containerColor = SgColors.Background,
        topBar = {
            TopAppBar(
                title = { Text("Devices") },
                actions = {
                    MuteAllActionButton(
                        mutedAll = uiState.mutes.all,
                        onToggle = { onSetMutedAll(!uiState.mutes.all) },
                    )
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = SgColors.Background,
                    titleContentColor = SgColors.TextPrimary,
                ),
            )
        },
    ) { innerPadding ->
        if (devices.isEmpty()) {
            Column(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
            ) {
                if (uiState.mutes.all) {
                    MutedAllBanner(
                        onUnmute = { onSetMutedAll(false) },
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                    )
                }
                Box(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    contentAlignment = Alignment.Center,
                ) {
                    if (uiState.connStatus == ConnStatus.OPEN) {
                        EmptyStateView(
                            title = "No windows connected",
                            description = "Turn on Remote in a SplitGrid Lite window and sign in with the same account.",
                        )
                    } else {
                        EmptyStateView(
                            title = "Connecting to the relay…",
                            description = uiState.connectionProblem ?: "Looking for your Macs.",
                            loading = true,
                        )
                    }
                }
            }
        } else {
            LazyColumn(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (uiState.mutes.all) {
                    item(key = "muted_all_devices_banner") {
                        MutedAllBanner(onUnmute = { onSetMutedAll(false) })
                    }
                }
                if (uiState.outdatedProducers.isNotEmpty()) {
                    item(key = "outdated_devices_banner") {
                        OutdatedLiteBanner(outdatedProducers = uiState.outdatedProducers)
                    }
                }
                devices.forEach { device ->
                    item(key = "header_${device.deviceId}") {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(top = 6.dp, bottom = 2.dp, start = 4.dp, end = 4.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Default.Computer,
                                contentDescription = null,
                                tint = SgColors.TextSecondary,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = device.deviceName.ifBlank { "Mac" },
                                style = MaterialTheme.typography.titleSmall,
                                color = SgColors.TextSecondary,
                                modifier = Modifier.weight(1f),
                            )
                            WaitingBadge(device.waiting)
                        }
                    }
                    items(
                        items = device.envs,
                        key = { it.producer.producerId },
                    ) { env ->
                        WindowCard(
                            env = env,
                            currentProtoV = currentProtoV,
                            onClick = { onOpenWindow(env.producer.producerId) },
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun WindowCard(
    env: EnvNode,
    currentProtoV: Int,
    onClick: () -> Unit,
) {
    val p = env.producer
    val isOutdated = p.online && (p.v ?: 1) < currentProtoV
    val wsCount = env.workspaces.count { it.real }
    val sessionCount = env.sessionCount
    val summary = "$wsCount ${if (wsCount == 1) "workspace" else "workspaces"} · $sessionCount ${if (sessionCount == 1) "session" else "sessions"}"

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (p.online) 1f else 0.6f)
            .clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Default.DesktopWindows,
                contentDescription = null,
                tint = if (p.online) SgColors.Accent else SgColors.TextSecondary,
                modifier = Modifier.size(26.dp),
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = p.envName.ifBlank { "Window" },
                    style = MaterialTheme.typography.titleMedium,
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (!p.online) {
                        TagChip("offline")
                    } else {
                        if (isOutdated) TagChip("update Lite", color = SgColors.Waiting)
                        if (!p.control) TagChip("view only", color = SgColors.Waiting)
                    }
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                    )
                }
            }
            WaitingBadge(env.waiting)
            Icon(
                imageVector = Icons.Default.ChevronRight,
                contentDescription = null,
                tint = SgColors.TextTertiary,
            )
        }
    }
}
