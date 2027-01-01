package dev.splitgrid.remote.ui.screens

import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.ArrowUpward
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Home
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.ViewModule
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.ui.components.EmptyStateView
import dev.splitgrid.remote.ui.components.InlineStatusLine
import dev.splitgrid.remote.ui.components.MutedIcon
import dev.splitgrid.remote.ui.components.TagChip
import dev.splitgrid.remote.ui.components.WaitingBadge
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.CmdBody
import uniffi.sg_remote_core.CmdData
import uniffi.sg_remote_core.DirListing
import uniffi.sg_remote_core.SpawnStatus
import uniffi.sg_remote_core.TrackedCmd
import uniffi.sg_remote_core.TrackedCmdPhase
import uniffi.sg_remote_core.WorkspaceNode
import uniffi.sg_remote_core.cmdErrorText
import uniffi.sg_remote_core.currentProtocolVersion
import uniffi.sg_remote_core.joinPath
import uniffi.sg_remote_core.pathCrumbs
import uniffi.sg_remote_core.tildePath
import uniffi.sg_remote_core.trackedCmdErrorText

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WindowScreen(
    producerId: String,
    uiState: AppUiState,
    viewModel: AppViewModel,
    onBack: () -> Unit,
    onOpenWorkspace: (producerId: String, workspaceId: String) -> Unit,
) {
    val env = viewModel.envNode(producerId)
    val currentProtoV = currentProtocolVersion()

    var showNewWs by remember { mutableStateOf(false) }
    var renamingWs by remember { mutableStateOf<WorkspaceNode?>(null) }
    var pickingFolderFor by remember { mutableStateOf<WorkspaceNode?>(null) }
    var closingWs by remember { mutableStateOf<WorkspaceNode?>(null) }
    var trackedByWs by remember { mutableStateOf<Map<String, TrackedCmd>>(emptyMap()) }

    val manage = env?.producer?.let { it.online && it.control } == true

    Scaffold(
        containerColor = SgColors.Background,
        topBar = {
            TopAppBar(
                title = { Text(env?.producer?.envName?.ifBlank { "Window" } ?: "Window") },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                colors = TopAppBarDefaults.topAppBarColors(
                    containerColor = SgColors.Background,
                    titleContentColor = SgColors.TextPrimary,
                ),
            )
        },
        floatingActionButton = {
            if (manage) {
                FloatingActionButton(
                    onClick = { showNewWs = true },
                    containerColor = SgColors.Accent,
                    contentColor = Color(0xFF0A192F),
                ) {
                    Icon(Icons.Default.Add, contentDescription = "New workspace")
                }
            }
        },
    ) { innerPadding ->
        if (env == null) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                contentAlignment = Alignment.Center,
            ) {
                EmptyStateView(
                    title = "Window gone",
                    description = "This window is no longer connected to the relay.",
                )
            }
            return@Scaffold
        }

        val p = env.producer
        val isOutdated = p.online && (p.v ?: 1) < currentProtoV
        val shown = env.workspaces.filter { w ->
            w.panes.isNotEmpty() ||
                w.sshPanes.isNotEmpty() ||
                w.browserPanes.isNotEmpty() ||
                (w.real && (manage || !p.launchers.isNullOrEmpty())) ||
                viewModel.spawnStatus(producerId, w.id) != null
        }

        LazyColumn(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
            contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 84.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            if (!p.online || !p.control) {
                item(key = "status_note") {
                    Surface(
                        color = SgColors.Surface,
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = if (!p.online) {
                                "This window is offline; showing its last known state."
                            } else {
                                "Control is off in this window: view only."
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.TextSecondary,
                            modifier = Modifier.padding(12.dp),
                        )
                    }
                }
            }
            if (isOutdated) {
                item(key = "outdated_window") {
                    Surface(
                        color = SgColors.Waiting.copy(alpha = 0.12f),
                        shape = RoundedCornerShape(10.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Text(
                            text = "This window runs an older SplitGrid Lite. Update and restart Lite on your Mac for full session sync and attachments.",
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.Waiting,
                            modifier = Modifier.padding(12.dp),
                        )
                    }
                }
            }
            if (shown.isEmpty()) {
                item(key = "empty_ws") {
                    EmptyStateView(
                        title = "No workspaces",
                        description = if (manage) "Tap + to create a workspace." else "No agent sessions or SSH panes.",
                    )
                }
            } else {
                items(items = shown, key = { it.id }) { ws ->
                    val muted = viewModel.isWorkspaceMuted(producerId, ws.id)
                    val tracked = trackedByWs[ws.id]
                    val phase = viewModel.trackedPhase(tracked)
                    val spawn = viewModel.spawnStatus(producerId, ws.id)
                    WorkspaceListCard(
                        workspace = ws,
                        muted = muted,
                        manage = manage && ws.real,
                        trackedPhase = phase,
                        spawnStatus = spawn,
                        onDismissTracked = { trackedByWs = trackedByWs - ws.id },
                        onDismissSpawn = { viewModel.dismissSpawn(producerId, ws.id) },
                        onClick = { onOpenWorkspace(producerId, ws.id) },
                        onToggleMute = { viewModel.toggleWorkspaceMute(producerId, ws.id) },
                        onRename = { renamingWs = ws },
                        onSetFolder = { pickingFolderFor = ws },
                        onActivate = {
                            trackedByWs = trackedByWs + (ws.id to viewModel.trackCmd(CmdBody.WsActivate(ws.id), producerId))
                        },
                        onClose = { closingWs = ws },
                    )
                }
            }
        }
    }

    if (showNewWs) {
        NewWorkspaceDialog(
            producerId = producerId,
            viewModel = viewModel,
            onDismiss = { showNewWs = false },
        )
    }

    renamingWs?.let { ws ->
        RenameWorkspaceDialog(
            producerId = producerId,
            workspace = ws,
            viewModel = viewModel,
            onDismiss = { renamingWs = null },
        )
    }

    pickingFolderFor?.let { ws ->
        FolderPickerDialog(
            producerId = producerId,
            startPath = ws.cwd,
            title = "Folder for ${ws.name.ifBlank { "Workspace" }}",
            viewModel = viewModel,
            onPick = { cwd ->
                trackedByWs = trackedByWs + (ws.id to viewModel.trackCmd(CmdBody.WsFolder(ws.id, cwd), producerId))
                pickingFolderFor = null
            },
            onDismiss = { pickingFolderFor = null },
        )
    }

    closingWs?.let { ws ->
        AlertDialog(
            onDismissRequest = { closingWs = null },
            containerColor = SgColors.Surface,
            title = { Text("Close ${ws.name.ifBlank { "workspace" }}?") },
            text = {
                Text("Its terminals and agents will end. The workspace moves to Open Recent in SplitGrid Lite.")
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        trackedByWs = trackedByWs + (ws.id to viewModel.trackCmd(CmdBody.WsClose(ws.id), producerId))
                        closingWs = null
                    },
                ) {
                    Text("Close workspace", color = SgColors.Error)
                }
            },
            dismissButton = {
                TextButton(onClick = { closingWs = null }) { Text("Cancel") }
            },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun WorkspaceListCard(
    workspace: WorkspaceNode,
    muted: Boolean,
    manage: Boolean,
    trackedPhase: TrackedCmdPhase?,
    spawnStatus: Pair<String, SpawnStatus>?,
    onDismissTracked: () -> Unit,
    onDismissSpawn: () -> Unit,
    onClick: () -> Unit,
    onToggleMute: () -> Unit,
    onRename: () -> Unit,
    onSetFolder: () -> Unit,
    onActivate: () -> Unit,
    onClose: () -> Unit,
) {
    var menuOpen by remember { mutableStateOf(false) }
    val summaryParts = buildList {
        if (workspace.sessionCount > 0) {
            add("${workspace.sessionCount} ${if (workspace.sessionCount == 1) "session" else "sessions"}")
        }
        if (workspace.sshPanes.isNotEmpty()) {
            add("${workspace.sshPanes.size} SSH")
        }
        if (workspace.browserPanes.isNotEmpty()) {
            add("${workspace.browserPanes.size} ${if (workspace.browserPanes.size == 1) "browser" else "browsers"}")
        }
    }
    val summary = if (summaryParts.isEmpty()) "No sessions or SSH" else summaryParts.joinToString(" · ")

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier
            .fillMaxWidth()
            .combinedClickable(
                onClick = onClick,
                onLongClick = { menuOpen = true },
            ),
    ) {
        Column(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = Icons.Default.ViewModule,
                    contentDescription = null,
                    tint = if (workspace.active) SgColors.Accent else SgColors.TextSecondary,
                    modifier = Modifier.size(22.dp),
                )
                Column(
                    modifier = Modifier.weight(1f),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            text = workspace.name.ifBlank { "Workspace" },
                            style = MaterialTheme.typography.titleMedium,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            modifier = Modifier.weight(1f, fill = false),
                        )
                        if (workspace.active) TagChip("active", color = SgColors.Accent)
                        if (muted) MutedIcon()
                    }
                    if (!workspace.cwd.isNullOrBlank()) {
                        Text(
                            text = workspace.cwd!!,
                            style = MaterialTheme.typography.bodySmall,
                            fontFamily = MonoFontFamily,
                            color = SgColors.TextSecondary,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                    }
                    Text(
                        text = summary,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                    )
                }
                WaitingBadge(workspace.waiting)
                Box {
                    IconButton(onClick = { menuOpen = true }, modifier = Modifier.size(32.dp)) {
                        Icon(Icons.Default.MoreVert, contentDescription = "Actions", tint = SgColors.TextSecondary)
                    }
                    DropdownMenu(expanded = menuOpen, onDismissRequest = { menuOpen = false }) {
                        DropdownMenuItem(
                            text = { Text(if (muted) "Unmute notifications" else "Mute notifications") },
                            onClick = {
                                menuOpen = false
                                onToggleMute()
                            },
                        )
                        if (manage) {
                            DropdownMenuItem(
                                text = { Text("Rename") },
                                onClick = { menuOpen = false; onRename() },
                            )
                            DropdownMenuItem(
                                text = { Text("Set folder…") },
                                onClick = { menuOpen = false; onSetFolder() },
                            )
                            if (!workspace.active) {
                                DropdownMenuItem(
                                    text = { Text("Make active") },
                                    onClick = { menuOpen = false; onActivate() },
                                )
                            }
                            DropdownMenuItem(
                                text = { Text("Close workspace", color = SgColors.Error) },
                                onClick = { menuOpen = false; onClose() },
                            )
                        }
                    }
                }
            }

            if (trackedPhase != null) {
                when (trackedPhase) {
                    TrackedCmdPhase.Pending -> InlineStatusLine("Updating workspace…", isError = false)
                    is TrackedCmdPhase.Error -> InlineStatusLine(
                        text = trackedCmdErrorText(trackedPhase) ?: "Command failed.",
                        isError = true,
                        onDismiss = onDismissTracked,
                    )
                    is TrackedCmdPhase.Ok -> Unit
                }
            }

            if (spawnStatus != null) {
                val (launcher, st) = spawnStatus
                when (st) {
                    SpawnStatus.Sending -> InlineStatusLine("Sending $launcher…", isError = false)
                    SpawnStatus.Starting -> InlineStatusLine("Starting $launcher…", isError = false)
                    is SpawnStatus.Error -> InlineStatusLine(
                        text = "Couldn't start $launcher: ${cmdErrorText(st.error)}",
                        isError = true,
                        onDismiss = onDismissSpawn,
                    )
                }
            }
        }
    }
}

@Composable
fun NewWorkspaceDialog(
    producerId: String,
    viewModel: AppViewModel,
    onDismiss: () -> Unit,
) {
    var name by remember { mutableStateOf("") }
    var cwd by remember { mutableStateOf<String?>(null) }
    var showPicker by remember { mutableStateOf(false) }
    var tracked by remember { mutableStateOf<TrackedCmd?>(null) }
    val phase = viewModel.trackedPhase(tracked)

    LaunchedEffect(phase) {
        if (phase is TrackedCmdPhase.Ok) onDismiss()
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = SgColors.Surface,
        title = { Text("New workspace") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { if (it.length <= 100) name = it },
                    label = { Text(if (cwd == null) "Name (optional)" else "Name (default: folder name)") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                OutlinedButton(
                    onClick = { showPicker = true },
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Icon(Icons.Default.Folder, contentDescription = null, modifier = Modifier.padding(end = 8.dp))
                    Text(
                        text = cwd ?: "Choose folder…",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        fontFamily = if (cwd != null) MonoFontFamily else null,
                    )
                }
                if (phase is TrackedCmdPhase.Error) {
                    InlineStatusLine(trackedCmdErrorText(phase) ?: "Failed", isError = true)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = {
                    val trimmed = name.trim().takeIf { it.isNotEmpty() }
                    tracked = viewModel.trackCmd(CmdBody.WsCreate(trimmed, cwd), producerId)
                },
                enabled = phase !is TrackedCmdPhase.Pending,
            ) {
                if (phase is TrackedCmdPhase.Pending) {
                    CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp)
                } else {
                    Text("Create")
                }
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )

    if (showPicker) {
        FolderPickerDialog(
            producerId = producerId,
            startPath = cwd,
            title = "Folder for new workspace",
            viewModel = viewModel,
            onPick = { picked ->
                cwd = picked
                showPicker = false
            },
            onDismiss = { showPicker = false },
        )
    }
}

@Composable
fun RenameWorkspaceDialog(
    producerId: String,
    workspace: WorkspaceNode,
    viewModel: AppViewModel,
    onDismiss: () -> Unit,
) {
    var name by remember { mutableStateOf(workspace.name) }
    var tracked by remember { mutableStateOf<TrackedCmd?>(null) }
    val phase = viewModel.trackedPhase(tracked)
    val trimmed = name.trim()
    val valid = trimmed.isNotEmpty() && trimmed != workspace.name

    LaunchedEffect(phase) {
        if (phase is TrackedCmdPhase.Ok) onDismiss()
    }

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = SgColors.Surface,
        title = { Text("Rename workspace") },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
                OutlinedTextField(
                    value = name,
                    onValueChange = { if (it.length <= 100) name = it },
                    label = { Text("Workspace name") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
                if (phase is TrackedCmdPhase.Error) {
                    InlineStatusLine(trackedCmdErrorText(phase) ?: "Failed", isError = true)
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { tracked = viewModel.trackCmd(CmdBody.WsRename(workspace.id, trimmed), producerId) },
                enabled = valid && phase !is TrackedCmdPhase.Pending,
            ) {
                Text("Save")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}

@Composable
fun FolderPickerDialog(
    producerId: String,
    startPath: String?,
    title: String,
    viewModel: AppViewModel,
    onPick: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    var tracked by remember { mutableStateOf<TrackedCmd?>(null) }
    var listing by remember { mutableStateOf<DirListing?>(null) }
    var typed by remember { mutableStateOf(startPath ?: "~") }
    var note by remember { mutableStateOf<String?>(null) }
    var fellBack by remember { mutableStateOf(false) }

    fun load(path: String?) {
        note = null
        tracked = viewModel.trackCmd(CmdBody.ListDir(path), producerId)
    }

    LaunchedEffect(Unit) {
        load(startPath)
    }

    val phase = viewModel.trackedPhase(tracked)
    LaunchedEffect(phase) {
        when (phase) {
            is TrackedCmdPhase.Ok -> {
                val data = phase.data
                if (data is CmdData.Listing) {
                    listing = data.listing
                    typed = tildePath(data.listing.path, data.listing.home)
                }
            }
            is TrackedCmdPhase.Error -> {
                if (listing == null && startPath != null && !fellBack) {
                    fellBack = true
                    note = "Couldn't open $startPath; showing home folder."
                    load(null)
                }
            }
            else -> Unit
        }
    }

    val loading = phase is TrackedCmdPhase.Pending

    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = SgColors.Surface,
        title = { Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        text = {
            Column(
                modifier = Modifier.fillMaxWidth(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    OutlinedTextField(
                        value = typed,
                        onValueChange = { typed = it },
                        singleLine = true,
                        textStyle = MaterialTheme.typography.bodySmall.copy(fontFamily = MonoFontFamily),
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        onClick = { typed.trim().takeIf { it.isNotEmpty() }?.let { load(it) } },
                        enabled = typed.isNotBlank() && !loading,
                    ) {
                        Text("Go")
                    }
                }

                listing?.let { l ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        val crumbs = pathCrumbs(l.path, l.home)
                        crumbs.forEachIndexed { idx, crumb ->
                            if (idx > 0 && crumbs[idx - 1].label != "/") {
                                Text("/", color = SgColors.TextTertiary, fontFamily = MonoFontFamily)
                            }
                            TextButton(
                                onClick = { load(crumb.path) },
                                contentPadding = PaddingValues(horizontal = 4.dp, vertical = 2.dp),
                            ) {
                                Text(
                                    text = crumb.label,
                                    fontFamily = MonoFontFamily,
                                    fontWeight = if (idx == crumbs.lastIndex) FontWeight.Bold else FontWeight.Normal,
                                )
                            }
                        }
                    }
                }

                if (note != null) {
                    Text(note!!, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                }
                if (phase is TrackedCmdPhase.Error && listing != null) {
                    InlineStatusLine(trackedCmdErrorText(phase) ?: "Error", isError = true)
                }

                Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    OutlinedButton(
                        onClick = { listing?.parent?.let { load(it) } },
                        enabled = listing?.parent != null && !loading,
                    ) {
                        Icon(Icons.Default.ArrowUpward, contentDescription = "Up", modifier = Modifier.size(16.dp))
                    }
                    OutlinedButton(
                        onClick = { load(null) },
                        enabled = !loading,
                    ) {
                        Icon(Icons.Default.Home, contentDescription = "Home", modifier = Modifier.size(16.dp))
                    }
                    if (loading) {
                        CircularProgressIndicator(
                            modifier = Modifier
                                .padding(start = 8.dp)
                                .size(20.dp)
                                .align(Alignment.CenterVertically),
                            strokeWidth = 2.dp,
                        )
                    }
                }

                LazyColumn(
                    modifier = Modifier
                        .fillMaxWidth()
                        .heightIn(min = 120.dp, max = 260.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    val l = listing
                    if (l != null) {
                        if (l.dirs.isEmpty()) {
                            item {
                                Text(
                                    "No subfolders",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = SgColors.TextSecondary,
                                    modifier = Modifier.padding(8.dp),
                                )
                            }
                        } else {
                            items(l.dirs) { dir ->
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(enabled = !loading) { load(joinPath(l.path, dir)) }
                                        .padding(horizontal = 6.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Icon(Icons.Default.Folder, contentDescription = null, tint = SgColors.Accent, modifier = Modifier.size(18.dp))
                                    Text(
                                        text = dir,
                                        style = MaterialTheme.typography.bodyMedium,
                                        maxLines = 1,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Icon(Icons.Default.ChevronRight, contentDescription = null, tint = SgColors.TextTertiary, modifier = Modifier.size(16.dp))
                                }
                            }
                        }
                    }
                }
            }
        },
        confirmButton = {
            Button(
                onClick = { listing?.let { onPick(it.path) } },
                enabled = listing != null && !loading,
            ) {
                Text("Use folder")
            }
        },
        dismissButton = {
            TextButton(onClick = onDismiss) { Text("Cancel") }
        },
    )
}
