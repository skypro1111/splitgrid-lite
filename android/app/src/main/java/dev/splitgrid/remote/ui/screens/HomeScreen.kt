package dev.splitgrid.remote.ui.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.combinedClickable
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
import androidx.compose.material.icons.filled.WebAsset
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AuthPhase
import dev.splitgrid.remote.ui.components.AgentBadgeIcon
import dev.splitgrid.remote.ui.components.EmptyStateView
import dev.splitgrid.remote.ui.components.MuteAllActionButton
import dev.splitgrid.remote.ui.components.MutedAllBanner
import dev.splitgrid.remote.ui.components.MutedIcon
import dev.splitgrid.remote.ui.components.OutdatedLiteBanner
import dev.splitgrid.remote.ui.components.StateDot
import dev.splitgrid.remote.ui.components.TagChip
import dev.splitgrid.remote.ui.components.WaitingBadge
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.RecentSession
import uniffi.sg_remote_core.RecentWorkspace
import uniffi.sg_remote_core.agentLabel
import uniffi.sg_remote_core.shortAge

private enum class RecentTabMode {
    SESSIONS,
    WORKSPACES,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HomeScreen(
    uiState: AppUiState,
    isMuted: (producerId: String, session: uniffi.sg_remote_core.Session) -> Boolean,
    isMutedDirectly: (producerId: String, sessionId: String) -> Boolean,
    isWorkspaceMuted: (producerId: String, workspaceId: String) -> Boolean,
    onToggleSessionMute: (producerId: String, sessionId: String) -> Unit,
    onToggleWorkspaceMute: (producerId: String, workspaceId: String) -> Unit,
    onSetMutedAll: (Boolean) -> Unit,
    onDismissOutdated: () -> Unit,
    onOpenSession: (producerId: String, sessionId: String) -> Unit,
    onOpenWorkspace: (producerId: String, workspaceId: String) -> Unit,
) {
    var mode by rememberSaveable { mutableStateOf(RecentTabMode.SESSIONS) }
    val recent = uiState.recentSessions
    val workspaces = uiState.recentWorkspaces
    val isEmpty = when (mode) {
        RecentTabMode.SESSIONS -> recent.isEmpty()
        RecentTabMode.WORKSPACES -> workspaces.isEmpty()
    }

    Scaffold(
        containerColor = SgColors.Background,
        topBar = {
            TopAppBar(
                title = {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Text("Recent")
                        if (uiState.authPhase == AuthPhase.Dev) {
                            TagChip("DEV", color = SgColors.Purple)
                        }
                        WaitingBadge(uiState.totalWaiting)
                    }
                },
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
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            SingleChoiceSegmentedButtonRow(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 16.dp, vertical = 6.dp),
            ) {
                val segColors = SegmentedButtonDefaults.colors(
                    activeContainerColor = SgColors.Accent.copy(alpha = 0.2f),
                    activeContentColor = SgColors.Accent,
                    inactiveContainerColor = SgColors.Surface,
                    inactiveContentColor = SgColors.TextSecondary,
                    activeBorderColor = SgColors.Border,
                    inactiveBorderColor = SgColors.Border,
                )
                SegmentedButton(
                    selected = mode == RecentTabMode.SESSIONS,
                    onClick = { mode = RecentTabMode.SESSIONS },
                    shape = SegmentedButtonDefaults.itemShape(index = 0, count = 2),
                    colors = segColors,
                ) {
                    Text("Sessions")
                }
                SegmentedButton(
                    selected = mode == RecentTabMode.WORKSPACES,
                    onClick = { mode = RecentTabMode.WORKSPACES },
                    shape = SegmentedButtonDefaults.itemShape(index = 1, count = 2),
                    colors = segColors,
                ) {
                    Text("Workspaces")
                }
            }

            if (isEmpty) {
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
                        if (mode == RecentTabMode.SESSIONS) {
                            EmptyStateView(
                                title = "No recent sessions",
                                description = if (uiState.producers.isEmpty()) {
                                    "Turn on Remote in a SplitGrid Lite window and sign in with the same account."
                                } else {
                                    "Sessions appear here once they get a prompt. Start one from Devices."
                                },
                            )
                        } else {
                            EmptyStateView(
                                title = "No active workspaces",
                                description = if (uiState.producers.isEmpty()) {
                                    "Turn on Remote in a SplitGrid Lite window and sign in with the same account."
                                } else {
                                    "Workspaces with recent sessions, browsers, or SSH appear here."
                                },
                            )
                        }
                    } else {
                        EmptyStateView(
                            title = "Connecting to the relay…",
                            description = uiState.connectionProblem ?: "Waiting for your SplitGrid Lite windows.",
                            loading = true,
                        )
                    }
                }
            } else {
                LazyColumn(
                    modifier = Modifier
                        .weight(1f)
                        .fillMaxWidth(),
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (uiState.mutes.all) {
                        item(key = "muted_all_banner") {
                            MutedAllBanner(onUnmute = { onSetMutedAll(false) })
                        }
                    }
                    if (uiState.outdatedProducers.isNotEmpty() && !uiState.outdatedBannerDismissed) {
                        item(key = "outdated_banner") {
                            OutdatedLiteBanner(
                                outdatedProducers = uiState.outdatedProducers,
                                onDismiss = onDismissOutdated,
                            )
                        }
                    }
                    when (mode) {
                        RecentTabMode.SESSIONS -> {
                            items(
                                items = recent,
                                key = { "s_${it.producerId}\n${it.session.id}" },
                            ) { item ->
                                RecentSessionCard(
                                    recent = item,
                                    nowMs = uiState.nowMs,
                                    muted = isMuted(item.producerId, item.session),
                                    mutedDirectly = isMutedDirectly(item.producerId, item.session.id),
                                    onClick = { onOpenSession(item.producerId, item.session.id) },
                                    onToggleMute = { onToggleSessionMute(item.producerId, item.session.id) },
                                )
                            }
                        }
                        RecentTabMode.WORKSPACES -> {
                            items(
                                items = workspaces,
                                key = { "w_${it.producerId}\n${it.workspaceId}" },
                            ) { ws ->
                                RecentWorkspaceCard(
                                    workspace = ws,
                                    nowMs = uiState.nowMs,
                                    muted = isWorkspaceMuted(ws.producerId, ws.workspaceId),
                                    onClick = { onOpenWorkspace(ws.producerId, ws.workspaceId) },
                                    onToggleMute = { onToggleWorkspaceMute(ws.producerId, ws.workspaceId) },
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RecentSessionCard(
    recent: RecentSession,
    nowMs: Double,
    muted: Boolean,
    mutedDirectly: Boolean,
    onClick: () -> Unit,
    onToggleMute: () -> Unit,
) {
    val s = recent.session
    var menuOpen by remember { mutableStateOf(false) }
    val title = s.title?.takeIf { it.isNotBlank() } ?: "${agentLabel(s.agent)} session"
    val subtitle = buildList {
        add(recent.envName.ifBlank { "Window" })
        recent.workspaceName?.let { add(it.ifBlank { "Workspace" }) }
        add(if (recent.online) s.state else "offline")
    }.joinToString(" · ")

    Box {
        Surface(
            color = SgColors.Surface,
            shape = RoundedCornerShape(12.dp),
            modifier = Modifier
                .fillMaxWidth()
                .alpha(if (s.state == "ended" || !recent.online) 0.58f else 1f)
                .combinedClickable(
                    onClick = onClick,
                    onLongClick = { menuOpen = true },
                ),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.Top,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                StateDot(state = s.state, modifier = Modifier.padding(top = 5.dp))
                AgentBadgeIcon(agent = s.agent, size = 18.dp, modifier = Modifier.padding(top = 2.dp))
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = title,
                            style = MaterialTheme.typography.bodyLarge,
                            maxLines = 2,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (muted) MutedIcon()
                    }
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Text(
                    text = shortAge(s.updatedAt, nowMs),
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = MonoFontFamily,
                    color = SgColors.TextSecondary,
                )
            }
        }

        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
            DropdownMenuItem(
                text = { Text(if (mutedDirectly) "Unmute notifications" else "Mute notifications") },
                onClick = {
                    menuOpen = false
                    onToggleMute()
                },
            )
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RecentWorkspaceCard(
    workspace: RecentWorkspace,
    nowMs: Double,
    muted: Boolean,
    onClick: () -> Unit,
    onToggleMute: () -> Unit,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val title = workspace.name.ifBlank { "Workspace" }
    val subtitle = buildList {
        add(workspace.envName.ifBlank { "Window" })
        if (workspace.sessionCount > 0) {
            add("${workspace.sessionCount} ${if (workspace.sessionCount == 1) "session" else "sessions"}")
        }
        if (workspace.browserCount > 0) {
            add("${workspace.browserCount} ${if (workspace.browserCount == 1) "browser" else "browsers"}")
        }
        if (workspace.sshCount > 0) {
            add("${workspace.sshCount} SSH")
        }
        if (!workspace.online) add("offline")
    }.joinToString(" · ")

    Box {
        Surface(
            color = SgColors.Surface,
            shape = RoundedCornerShape(12.dp),
            modifier = Modifier
                .fillMaxWidth()
                .alpha(if (workspace.online) 1f else 0.58f)
                .combinedClickable(
                    onClick = onClick,
                    onLongClick = { menuOpen = true },
                ),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 12.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.WebAsset,
                    contentDescription = null,
                    tint = if (workspace.active && workspace.online) SgColors.Accent else SgColors.TextSecondary,
                    modifier = Modifier.size(18.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(3.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = title,
                            style = MaterialTheme.typography.bodyLarge,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (workspace.active && workspace.online) {
                            TagChip("active", color = SgColors.Accent)
                        }
                        if (muted) MutedIcon()
                    }
                    Text(
                        text = subtitle,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    WaitingBadge(workspace.waiting)
                    workspace.updatedAt?.let { ts ->
                        Text(
                            text = shortAge(ts, nowMs),
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = MonoFontFamily,
                            color = SgColors.TextSecondary,
                        )
                    }
                }
            }
        }

        DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
            DropdownMenuItem(
                text = { Text(if (muted) "Unmute workspace" else "Mute workspace") },
                onClick = {
                    menuOpen = false
                    onToggleMute()
                },
            )
        }
    }
}
