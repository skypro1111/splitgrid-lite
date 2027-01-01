package dev.splitgrid.remote.ui.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.Dns
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.ui.components.AgentBadgeIcon
import dev.splitgrid.remote.ui.components.EmptyStateView
import dev.splitgrid.remote.ui.components.InlineStatusLine
import dev.splitgrid.remote.ui.components.MutedAllBanner
import dev.splitgrid.remote.ui.components.MutedIcon
import dev.splitgrid.remote.ui.components.StateDot
import dev.splitgrid.remote.ui.components.WaitingBadge
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.CmdBody
import uniffi.sg_remote_core.CmdData
import androidx.compose.material.icons.filled.Public
import androidx.compose.material3.CircularProgressIndicator
import uniffi.sg_remote_core.BrowserPane
import uniffi.sg_remote_core.Launcher
import uniffi.sg_remote_core.PaneNode
import uniffi.sg_remote_core.Session
import uniffi.sg_remote_core.SpawnStatus
import uniffi.sg_remote_core.SshConnection
import uniffi.sg_remote_core.SshPane
import uniffi.sg_remote_core.TrackedCmd
import uniffi.sg_remote_core.TrackedCmdPhase
import uniffi.sg_remote_core.agentLabel
import uniffi.sg_remote_core.agentLaunchers
import uniffi.sg_remote_core.cmdErrorText
import uniffi.sg_remote_core.runningTasks
import uniffi.sg_remote_core.shortAge
import uniffi.sg_remote_core.splitSubs
import uniffi.sg_remote_core.taskSummary
import uniffi.sg_remote_core.trackedCmdErrorText

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceScreen(
    producerId: String,
    workspaceId: String,
    uiState: AppUiState,
    viewModel: AppViewModel,
    onBack: () -> Unit,
    onOpenSession: (producerId: String, sessionId: String) -> Unit,
    onOpenSsh: (producerId: String, paneId: String) -> Unit,
    onOpenBrowser: (producerId: String, paneId: String) -> Unit,
) {
    val env = viewModel.envNode(producerId)
    val workspace = env?.workspaces?.firstOrNull { it.id == workspaceId }

    var showSpawnSheet by remember { mutableStateOf(false) }
    var showOverflow by remember { mutableStateOf(false) }
    var showRename by remember { mutableStateOf(false) }
    var showFolder by remember { mutableStateOf(false) }
    var showCloseConfirm by remember { mutableStateOf(false) }
    var tracked by remember { mutableStateOf<TrackedCmd?>(null) }

    val phase = viewModel.trackedPhase(tracked)
    LaunchedEffect(phase) {
        if (tracked?.action == uniffi.sg_remote_core.CmdAction.SPAWN_SSH && phase is TrackedCmdPhase.Ok) {
            val data = phase.data
            if (data is CmdData.Pane) {
                tracked = null
                onOpenSsh(producerId, data.id)
            }
        }
    }

    val p = env?.producer
    val manage = workspace != null && workspace.real && p?.online == true && p.control
    val launchers: List<Launcher> = if (manage) {
        agentLaunchers(p?.launchers.orEmpty(), uiState.settings.agentCommands)
    } else emptyList()
    val sshConnections: List<SshConnection> = if (manage && p?.ssh == true) {
        p.sshConnections.orEmpty()
    } else emptyList()
    val wsMuted = viewModel.isWorkspaceMuted(producerId, workspaceId)
    val wsTitle = workspace?.name?.ifBlank { "Workspace" } ?: "Workspace"

    Scaffold(
        containerColor = SgColors.Background,
        topBar = {
            TopAppBar(
                title = { Text(wsTitle, maxLines = 1, overflow = TextOverflow.Ellipsis) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                actions = {
                    if (workspace != null) {
                        IconButton(onClick = { viewModel.toggleWorkspaceMute(producerId, workspace.id) }) {
                            Icon(
                                imageVector = if (wsMuted) Icons.Default.NotificationsOff else Icons.Default.Notifications,
                                contentDescription = if (wsMuted) "Unmute workspace" else "Mute workspace",
                                tint = if (wsMuted) SgColors.TextSecondary else SgColors.TextPrimary,
                            )
                        }
                    }
                    if (manage) {
                        Box {
                            IconButton(onClick = { showOverflow = true }) {
                                Icon(Icons.Default.MoreVert, contentDescription = "Workspace actions")
                            }
                            DropdownMenu(expanded = showOverflow, onDismissRequest = { showOverflow = false }) {
                                DropdownMenuItem(
                                    text = { Text("Rename") },
                                    onClick = { showOverflow = false; showRename = true },
                                )
                                DropdownMenuItem(
                                    text = { Text("Set folder…") },
                                    onClick = { showOverflow = false; showFolder = true },
                                )
                                if (workspace?.active == false) {
                                    DropdownMenuItem(
                                        text = { Text("Make active") },
                                        onClick = {
                                            showOverflow = false
                                            tracked = viewModel.trackCmd(CmdBody.WsActivate(workspace.id), producerId)
                                        },
                                    )
                                }
                                DropdownMenuItem(
                                    text = { Text("Close workspace", color = SgColors.Error) },
                                    onClick = { showOverflow = false; showCloseConfirm = true },
                                )
                            }
                        }
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = SgColors.Background,
                    titleContentColor = SgColors.TextPrimary,
                ),
            )
        },
        floatingActionButton = {
            if (launchers.isNotEmpty() || sshConnections.isNotEmpty()) {
                FloatingActionButton(
                    onClick = { showSpawnSheet = true },
                    containerColor = SgColors.Accent,
                    contentColor = Color(0xFF0A192F),
                ) {
                    Icon(Icons.Default.Add, contentDescription = "Start agent or SSH")
                }
            }
        },
    ) { innerPadding ->
        if (workspace == null) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                contentAlignment = Alignment.Center,
            ) {
                EmptyStateView(
                    title = "Workspace closed",
                    description = "This workspace is no longer open in the window.",
                )
            }
            return@Scaffold
        }

        val spawn = viewModel.spawnStatus(producerId, workspace.id)

        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 88.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            if (uiState.mutes.all) {
                item(key = "ws_muted_all_banner") {
                    MutedAllBanner(onUnmute = { viewModel.setMutedAll(false) })
                }
            }
            if (!workspace.cwd.isNullOrBlank() || phase != null || spawn != null) {
                item(key = "ws_info") {
                    Surface(
                        color = SgColors.Surface,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Column(
                            modifier = Modifier.padding(12.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            if (!workspace.cwd.isNullOrBlank()) {
                                Row(
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Icon(Icons.Default.Folder, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(16.dp))
                                    Text(
                                        text = workspace.cwd!!,
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = MonoFontFamily,
                                        color = SgColors.TextPrimary,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                    )
                                }
                            }
                            if (phase != null) {
                                when (phase) {
                                    TrackedCmdPhase.Pending -> InlineStatusLine("Working…", isError = false)
                                    is TrackedCmdPhase.Error -> InlineStatusLine(
                                        text = trackedCmdErrorText(phase) ?: "Failed",
                                        isError = true,
                                        onDismiss = { tracked = null },
                                    )
                                    is TrackedCmdPhase.Ok -> Unit
                                }
                            }
                            if (spawn != null) {
                                val (launcher, st) = spawn
                                when (st) {
                                    SpawnStatus.Sending -> InlineStatusLine("Sending $launcher…", isError = false)
                                    SpawnStatus.Starting -> InlineStatusLine("Starting $launcher…", isError = false)
                                    is SpawnStatus.Error -> InlineStatusLine(
                                        text = "Couldn't start $launcher: ${cmdErrorText(st.error)}",
                                        isError = true,
                                        onDismiss = { viewModel.dismissSpawn(producerId, workspace.id) },
                                    )
                                }
                            }
                        }
                    }
                }
            }

            if (workspace.panes.isEmpty() && workspace.sshPanes.isEmpty() && workspace.browserPanes.isEmpty()) {
                item(key = "empty_panes") {
                    EmptyStateView(
                        title = "No sessions yet",
                        description = if (launchers.isEmpty() && sshConnections.isEmpty()) {
                            "No agent sessions, browsers, or SSH panes in this workspace."
                        } else {
                            "Tap + to start an AI agent or open an SSH terminal."
                        },
                    )
                }
            }

            items(items = workspace.panes, key = { "pane_${it.id}" }) { pane ->
                PaneCard(
                    producerId = producerId,
                    pane = pane,
                    nowMs = uiState.nowMs,
                    isSessionMuted = { s -> viewModel.isSessionEffectivelyMuted(producerId, s) },
                    isSessionMutedDirectly = { sid -> viewModel.isSessionMutedDirectly(producerId, sid) },
                    onToggleSessionMute = { sid -> viewModel.toggleSessionMute(producerId, sid) },
                    onOpenSession = { sid -> onOpenSession(producerId, sid) },
                )
            }

            if (workspace.browserPanes.isNotEmpty()) {
                item(key = "browser_header") {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.padding(top = 4.dp, start = 4.dp),
                    ) {
                        Icon(Icons.Default.Public, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(16.dp))
                        Text("Browsers", style = MaterialTheme.typography.titleSmall, color = SgColors.TextSecondary)
                    }
                }
                items(items = workspace.browserPanes, key = { "browser_${it.id}" }) { browserPane ->
                    BrowserPaneCard(
                        pane = browserPane,
                        onClick = { onOpenBrowser(producerId, browserPane.id) },
                    )
                }
            }

            if (workspace.sshPanes.isNotEmpty()) {
                item(key = "ssh_header") {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.padding(top = 4.dp, start = 4.dp),
                    ) {
                        Icon(Icons.Default.Dns, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(16.dp))
                        Text("SSH", style = MaterialTheme.typography.titleSmall, color = SgColors.TextSecondary)
                    }
                }
                items(items = workspace.sshPanes, key = { "ssh_${it.id}" }) { sshPane ->
                    SshPaneCard(
                        pane = sshPane,
                        onClick = { onOpenSsh(producerId, sshPane.id) },
                    )
                }
            }
        }
    }

    if (showSpawnSheet && workspace != null) {
        val sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)
        ModalBottomSheet(
            onDismissRequest = { showSpawnSheet = false },
            sheetState = sheetState,
            containerColor = SgColors.Surface,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 20.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                if (launchers.isNotEmpty()) {
                    Text(
                        text = "New agent in $wsTitle",
                        style = MaterialTheme.typography.titleSmall,
                        color = SgColors.TextSecondary,
                    )
                    launchers.forEach { launcher ->
                        Surface(
                            color = SgColors.SurfaceElevated,
                            shape = RoundedCornerShape(10.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable {
                                    showSpawnSheet = false
                                    viewModel.spawnAgent(producerId, workspace.id, launcher.cmd)
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                AgentBadgeIcon(agent = launcher.agent ?: "", size = 20.dp)
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = launcher.agent?.let { agentLabel(it) } ?: launcher.cmd,
                                        style = MaterialTheme.typography.bodyLarge,
                                    )
                                    if (launcher.agent != null) {
                                        Text(
                                            text = launcher.cmd,
                                            style = MaterialTheme.typography.bodySmall,
                                            fontFamily = MonoFontFamily,
                                            color = SgColors.TextSecondary,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
                if (sshConnections.isNotEmpty()) {
                    if (launchers.isNotEmpty()) HorizontalDivider(color = SgColors.Border)
                    Text(
                        text = "New SSH in $wsTitle",
                        style = MaterialTheme.typography.titleSmall,
                        color = SgColors.TextSecondary,
                    )
                    sshConnections.forEach { conn ->
                        Surface(
                            color = SgColors.SurfaceElevated,
                            shape = RoundedCornerShape(10.dp),
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable {
                                    showSpawnSheet = false
                                    tracked = viewModel.trackCmd(CmdBody.SpawnSsh(workspace.id, conn.id), producerId)
                                },
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(12.dp),
                            ) {
                                Icon(Icons.Default.Dns, contentDescription = null, tint = SgColors.Accent, modifier = Modifier.size(20.dp))
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = conn.label.ifBlank { conn.address },
                                        style = MaterialTheme.typography.bodyLarge,
                                    )
                                    Text(
                                        text = if (!conn.group.isNullOrBlank()) "${conn.group} · ${conn.address}" else conn.address,
                                        style = MaterialTheme.typography.bodySmall,
                                        fontFamily = MonoFontFamily,
                                        color = SgColors.TextSecondary,
                                    )
                                }
                            }
                        }
                    }
                }
                Spacer(modifier = Modifier.height(24.dp))
            }
        }
    }

    if (showRename && workspace != null) {
        RenameWorkspaceDialog(
            producerId = producerId,
            workspace = workspace,
            viewModel = viewModel,
            onDismiss = { showRename = false },
        )
    }

    if (showFolder && workspace != null) {
        FolderPickerDialog(
            producerId = producerId,
            startPath = workspace.cwd,
            title = "Folder for $wsTitle",
            viewModel = viewModel,
            onPick = { cwd ->
                tracked = viewModel.trackCmd(CmdBody.WsFolder(workspace.id, cwd), producerId)
                showFolder = false
            },
            onDismiss = { showFolder = false },
        )
    }

    if (showCloseConfirm && workspace != null) {
        AlertDialog(
            onDismissRequest = { showCloseConfirm = false },
            containerColor = SgColors.Surface,
            title = { Text("Close $wsTitle?") },
            text = { Text("Its terminals and agents end. The workspace moves to Open Recent in SplitGrid Lite.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        tracked = viewModel.trackCmd(CmdBody.WsClose(workspace.id), producerId)
                        showCloseConfirm = false
                        onBack()
                    },
                ) {
                    Text("Close workspace", color = SgColors.Error)
                }
            },
            dismissButton = {
                TextButton(onClick = { showCloseConfirm = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun PaneCard(
    producerId: String,
    pane: PaneNode,
    nowMs: Double,
    isSessionMuted: (Session) -> Boolean,
    isSessionMutedDirectly: (String) -> Boolean,
    onToggleSessionMute: (String) -> Unit,
    onOpenSession: (String) -> Unit,
) {
    var showOlder by remember { mutableStateOf(false) }

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(vertical = 8.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 14.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Default.Terminal, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(15.dp))
                Text(
                    text = pane.title.ifBlank { "Pane" },
                    style = MaterialTheme.typography.labelMedium,
                    color = SgColors.TextSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                WaitingBadge(pane.waiting)
            }

            val first = pane.sessions.firstOrNull()
            if (first != null) {
                SessionWithSubsBlock(
                    session = first,
                    subs = pane.subs[first.id].orEmpty(),
                    nowMs = nowMs,
                    muted = isSessionMuted(first),
                    mutedDirectly = isSessionMutedDirectly(first.id),
                    onToggleMute = { onToggleSessionMute(first.id) },
                    onOpenSession = onOpenSession,
                )
            }

            val older = pane.sessions.drop(1)
            if (older.isNotEmpty()) {
                if (showOlder) {
                    older.forEach { s ->
                        HorizontalDivider(color = SgColors.Border, modifier = Modifier.padding(horizontal = 14.dp))
                        SessionWithSubsBlock(
                            session = s,
                            subs = pane.subs[s.id].orEmpty(),
                            nowMs = nowMs,
                            muted = isSessionMuted(s),
                            mutedDirectly = isSessionMutedDirectly(s.id),
                            onToggleMute = { onToggleSessionMute(s.id) },
                            onOpenSession = onOpenSession,
                        )
                    }
                }
                TextButton(
                    onClick = { showOlder = !showOlder },
                    modifier = Modifier.padding(horizontal = 8.dp),
                ) {
                    Text(
                        text = if (showOlder) "Hide older" else "${older.size} older ${if (older.size == 1) "session" else "sessions"}",
                        style = MaterialTheme.typography.bodySmall,
                    )
                }
            }
        }
    }
}

@Composable
private fun SessionWithSubsBlock(
    session: Session,
    subs: List<Session>,
    nowMs: Double,
    muted: Boolean,
    mutedDirectly: Boolean,
    onToggleMute: () -> Unit,
    onOpenSession: (String) -> Unit,
) {
    var showFinishedSubs by remember { mutableStateOf(false) }

    SessionRowItem(
        session = session,
        isSubagent = false,
        nowMs = nowMs,
        muted = muted,
        mutedDirectly = mutedDirectly,
        onToggleMute = onToggleMute,
        onClick = { onOpenSession(session.id) },
    )

    if (subs.isNotEmpty()) {
        val split = splitSubs(subs, session)
        split.running.forEach { sub ->
            SessionRowItem(
                session = sub,
                isSubagent = true,
                nowMs = nowMs,
                muted = false,
                mutedDirectly = false,
                onToggleMute = null,
                onClick = { onOpenSession(sub.id) },
                modifier = Modifier.padding(start = 24.dp),
            )
        }
        if (split.finished.isNotEmpty()) {
            if (showFinishedSubs) {
                split.finished.forEach { sub ->
                    SessionRowItem(
                        session = sub,
                        isSubagent = true,
                        nowMs = nowMs,
                        muted = false,
                        mutedDirectly = false,
                        onToggleMute = null,
                        onClick = { onOpenSession(sub.id) },
                        modifier = Modifier.padding(start = 24.dp),
                    )
                }
            }
            TextButton(
                onClick = { showFinishedSubs = !showFinishedSubs },
                modifier = Modifier.padding(start = 26.dp),
            ) {
                Text(
                    text = if (showFinishedSubs) {
                        "Hide finished"
                    } else {
                        "${split.finished.size} finished ${if (split.finished.size == 1) "subagent" else "subagents"}"
                    },
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRowItem(
    session: Session,
    isSubagent: Boolean,
    nowMs: Double,
    muted: Boolean,
    mutedDirectly: Boolean,
    onToggleMute: (() -> Unit)?,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val title = session.title?.takeIf { it.isNotBlank() }
        ?: if (isSubagent) "Subagent" else "${agentLabel(session.agent)} session"
    val subtitle = buildString {
        append(if (isSubagent) "subagent · ${session.state}" else "${agentLabel(session.agent)} · ${session.state}")
        if (!isSubagent && !session.detail.isNullOrBlank()) {
            append(" · ")
            append(session.detail)
        }
    }
    val runningTaskText = if (!isSubagent && runningTasks(session).isNotEmpty()) taskSummary(session) else null

    Box(modifier = modifier) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .alpha(if (session.state == "ended") 0.58f else 1f)
                .combinedClickable(
                    onClick = onClick,
                    onLongClick = { if (onToggleMute != null) menuOpen = true },
                )
                .padding(horizontal = 14.dp, vertical = 10.dp),
            verticalAlignment = Alignment.Top,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            StateDot(state = session.state, modifier = Modifier.padding(top = 5.dp))
            if (isSubagent) {
                Icon(Icons.Default.SmartToy, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(16.dp).padding(top = 2.dp))
            } else {
                AgentBadgeIcon(agent = session.agent, size = 18.dp, modifier = Modifier.padding(top = 2.dp))
            }
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text(
                        text = title,
                        style = if (isSubagent) MaterialTheme.typography.bodyMedium else MaterialTheme.typography.bodyLarge,
                        maxLines = 2,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f, fill = false),
                    )
                    if (muted && !isSubagent) MutedIcon()
                }
                Text(
                    text = subtitle,
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.TextSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (runningTaskText != null) {
                    Text(
                        text = runningTaskText,
                        style = MaterialTheme.typography.labelSmall,
                        color = SgColors.Working,
                    )
                }
            }
            Text(
                text = shortAge(session.updatedAt, nowMs),
                style = MaterialTheme.typography.bodySmall,
                fontFamily = MonoFontFamily,
                color = SgColors.TextSecondary,
            )
        }

        if (onToggleMute != null) {
            DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                DropdownMenuItem(
                    text = { Text(if (mutedDirectly) "Unmute notifications" else "Mute notifications") },
                    onClick = { menuOpen = false; onToggleMute() },
                )
            }
        }
    }
}

@Composable
private fun SshPaneCard(
    pane: SshPane,
    onClick: () -> Unit,
) {
    val sub = buildList {
        if (!pane.address.isNullOrBlank()) add(pane.address!!)
        add(pane.state)
        if (pane.state == "failed" && !pane.error.isNullOrBlank()) add(pane.error!!)
    }.joinToString(" · ")

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .alpha(if (pane.state == "closed" || pane.state == "disconnected") 0.72f else 1f)
            .clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Box(
                modifier = Modifier
                    .size(9.dp)
                    .clip(CircleShape)
                    .background(SgColors.sshState(pane.state)),
            )
            Icon(Icons.Default.Terminal, contentDescription = null, tint = SgColors.Accent, modifier = Modifier.size(18.dp))
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = pane.title.ifBlank { "SSH" },
                    style = MaterialTheme.typography.bodyLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    text = sub,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = MonoFontFamily,
                    color = SgColors.TextSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }
        }
    }
}

@Composable
private fun BrowserPaneCard(
    pane: BrowserPane,
    onClick: () -> Unit,
) {
    val cleanUrl = pane.url.trim()
        .removePrefix("https://")
        .removePrefix("http://")
    val title = pane.title.ifBlank { cleanUrl.ifBlank { "Browser" } }

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .clickable(onClick = onClick),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (pane.loading) {
                CircularProgressIndicator(
                    modifier = Modifier.size(16.dp),
                    strokeWidth = 2.dp,
                    color = SgColors.Accent,
                )
            } else {
                Icon(Icons.Default.Public, contentDescription = null, tint = SgColors.Accent, modifier = Modifier.size(18.dp))
            }
            Column(modifier = Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                Text(
                    text = title,
                    style = MaterialTheme.typography.bodyLarge,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                if (cleanUrl.isNotBlank()) {
                    Text(
                        text = cleanUrl,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = MonoFontFamily,
                        color = SgColors.TextSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }
        }
    }
}
