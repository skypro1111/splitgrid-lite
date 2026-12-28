package dev.splitgrid.remote.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.DesktopWindows
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.PhoneAndroid
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.ui.terminal.TerminalCanvas
import dev.splitgrid.remote.ui.terminal.TerminalKey
import dev.splitgrid.remote.ui.terminal.VtTerminalEmulator
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import uniffi.sg_remote_core.CmdBody
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.TrackedCmd
import uniffi.sg_remote_core.TrackedCmdPhase
import uniffi.sg_remote_core.trackedCmdErrorText

enum class SshSizeMode {
    FIT_PHONE,
    MAC_WIDTH,
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SshTerminalScreen(
    producerId: String,
    paneId: String,
    uiState: AppUiState,
    viewModel: AppViewModel,
    onBack: () -> Unit,
) {
    val clipboard = LocalClipboardManager.current
    val producer = uiState.producers[producerId]
    val pane = remember(uiState.stateVersion, producerId, paneId) {
        viewModel.sshPane(producerId, paneId)
    }
    val canControl = producer?.online == true && producer.control
    val fontSizeSp = uiState.settings.sshFontSizeSp

    var sizeMode by remember { mutableStateOf(SshSizeMode.FIT_PHONE) }
    var ctrlArmed by remember { mutableStateOf(false) }
    var termTitle by remember { mutableStateOf<String?>(null) }
    var lastDims by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var lastSentDims by remember { mutableStateOf<Pair<Int, Int>?>(null) }
    var showMenu by remember { mutableStateOf(false) }
    var showCloseConfirm by remember { mutableStateOf(false) }
    var reconnectCmd by remember { mutableStateOf<TrackedCmd?>(null) }

    val emulator = remember(producerId, paneId) {
        VtTerminalEmulator(
            initialCols = 80,
            initialRows = 24,
            onTitleChanged = { title -> if (title.isNotBlank()) termTitle = title },
            onReply = { reply -> if (viewModel.canControl(producerId)) viewModel.sendTermInput(producerId, paneId, reply) },
        )
    }
    var snapshot by remember(emulator) { mutableStateOf(emulator.snapshot()) }

    // Subscribe to live TermData frames for this SSH pane.
    LaunchedEffect(producerId, paneId, emulator) {
        viewModel.termDataEvents.collect { event ->
            if (event.producerId == producerId && event.paneId == paneId) {
                emulator.feed(event.data, resetFirst = event.reset)
                snapshot = emulator.snapshot()
            }
        }
    }

    // Open & close the terminal stream cleanly.
    DisposableEffect(producerId, paneId) {
        val dims = if (sizeMode == SshSizeMode.FIT_PHONE) lastDims else null
        viewModel.openSshStream(producerId, paneId, dims?.first, dims?.second)
        onDispose {
            viewModel.closeSshStream(producerId, paneId)
        }
    }

    // Re-open stream whenever the WebSocket reconnects or the window comes back online.
    LaunchedEffect(uiState.connStatus, producer?.online) {
        if (uiState.connStatus == ConnStatus.OPEN && producer?.online == true) {
            val dims = if (sizeMode == SshSizeMode.FIT_PHONE) lastDims else null
            viewModel.openSshStream(producerId, paneId, dims?.first, dims?.second)
        }
    }

    val headerTitle = pane?.title?.takeIf { it.isNotBlank() }
        ?: termTitle?.takeIf { it.isNotBlank() }
        ?: "SSH"
    val headerSub = remember(pane, sizeMode) {
        val addr = pane?.address?.takeIf { it.isNotBlank() }
        when {
            addr != null && sizeMode == SshSizeMode.MAC_WIDTH && pane.cols != null && pane.rows != null ->
                "$addr · ${pane.cols}×${pane.rows}"
            addr != null -> addr
            else -> pane?.state
        }
    }
    val dotColor = if (producer?.online == true) SgColors.sshState(pane?.state ?: "") else SgColors.TextSecondary

    fun toggleSizeMode() {
        val next = if (sizeMode == SshSizeMode.FIT_PHONE) SshSizeMode.MAC_WIDTH else SshSizeMode.FIT_PHONE
        sizeMode = next
        if (!canControl) return
        if (next == SshSizeMode.MAC_WIDTH) {
            lastSentDims = null
            viewModel.sendTermResize(producerId, paneId, 0, 0)
        } else {
            val dims = lastDims
            if (dims != null && dims.first >= 10 && dims.second >= 4) {
                lastSentDims = dims
                viewModel.sendTermResize(producerId, paneId, dims.first, dims.second)
            }
        }
    }

    fun sendSpecial(key: TerminalKey) {
        if (!canControl) return
        val bytes = emulator.encodeSpecialKey(key)
        viewModel.sendTermInput(producerId, paneId, bytes)
    }

    Scaffold(
        containerColor = SgColors.Background,
        modifier = Modifier.imePadding(),
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                title = {
                    Column {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(dotColor),
                            )
                            Text(
                                text = headerTitle,
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        if (!headerSub.isNullOrBlank()) {
                            Text(
                                text = headerSub,
                                style = MaterialTheme.typography.labelSmall,
                                fontFamily = MonoFontFamily,
                                color = SgColors.TextSecondary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                },
                actions = {
                    TextButton(
                        onClick = ::toggleSizeMode,
                        enabled = canControl,
                        contentPadding = PaddingValues(horizontal = 8.dp, vertical = 4.dp),
                    ) {
                        Icon(
                            imageVector = if (sizeMode == SshSizeMode.FIT_PHONE) Icons.Default.PhoneAndroid else Icons.Default.DesktopWindows,
                            contentDescription = null,
                            modifier = Modifier.size(16.dp),
                        )
                        Text(
                            text = if (sizeMode == SshSizeMode.FIT_PHONE) " Fit" else " Mac",
                            style = MaterialTheme.typography.labelMedium,
                        )
                    }
                    Box {
                        IconButton(onClick = { showMenu = true }) {
                            Icon(Icons.Default.MoreVert, contentDescription = "Terminal menu")
                        }
                        DropdownMenu(expanded = showMenu, onDismissRequest = { showMenu = false }) {
                            DropdownMenuItem(
                                text = { Text("Larger text (${fontSizeSp.toInt()}sp)") },
                                onClick = {
                                    showMenu = false
                                    viewModel.setSshFontSize(fontSizeSp + 1f)
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Smaller text") },
                                onClick = {
                                    showMenu = false
                                    viewModel.setSshFontSize(fontSizeSp - 1f)
                                },
                            )
                            DropdownMenuItem(
                                text = { Text("Reset text size") },
                                onClick = {
                                    showMenu = false
                                    viewModel.setSshFontSize(13f)
                                },
                            )
                            if (canControl) {
                                HorizontalDivider(color = SgColors.Border)
                                DropdownMenuItem(
                                    text = { Text("Send Ctrl-C") },
                                    onClick = {
                                        showMenu = false
                                        viewModel.sendTermInput(producerId, paneId, byteArrayOf(0x03))
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("Paste clipboard") },
                                    onClick = {
                                        showMenu = false
                                        val txt = clipboard.getText()?.text
                                        if (!txt.isNullOrEmpty()) {
                                            val payload = if (emulator.bracketedPaste) {
                                                "\u001B[200~$txt\u001B[201~"
                                            } else txt
                                            viewModel.sendTermInput(producerId, paneId, payload.toByteArray(Charsets.UTF_8))
                                        }
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("Reconnect SSH") },
                                    leadingIcon = { Icon(Icons.Default.Refresh, contentDescription = null, modifier = Modifier.size(18.dp)) },
                                    onClick = {
                                        showMenu = false
                                        reconnectCmd = viewModel.trackCmd(CmdBody.SshReconnect(paneId), producerId)
                                    },
                                )
                                HorizontalDivider(color = SgColors.Border)
                                DropdownMenuItem(
                                    text = { Text("Close SSH pane", color = SgColors.Error) },
                                    onClick = {
                                        showMenu = false
                                        showCloseConfirm = true
                                    },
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
        bottomBar = {
            if (canControl) {
                TerminalQuickKeyBar(
                    ctrlArmed = ctrlArmed,
                    onToggleCtrl = { ctrlArmed = !ctrlArmed },
                    onSpecialKey = ::sendSpecial,
                    onSendBytes = { bytes -> viewModel.sendTermInput(producerId, paneId, bytes) },
                    onReconnect = {
                        reconnectCmd = viewModel.trackCmd(CmdBody.SshReconnect(paneId), producerId)
                    },
                )
            }
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            SshStatusBanner(
                producerOnline = producer?.online == true,
                canControl = canControl,
                pane = pane,
                reconnectPhase = viewModel.trackedPhase(reconnectCmd),
                onReconnect = { reconnectCmd = viewModel.trackCmd(CmdBody.SshReconnect(paneId), producerId) },
                onDismissReconnectError = { reconnectCmd = null },
            )

            val macCols = if (sizeMode == SshSizeMode.MAC_WIDTH) maxOf(40, pane?.cols ?: 100) else null
            TerminalCanvas(
                snapshot = snapshot,
                fontSizeSp = fontSizeSp,
                interactive = canControl,
                ctrlArmed = ctrlArmed,
                macWidthCols = macCols,
                onCtrlConsumed = { ctrlArmed = false },
                onSendBytes = { bytes ->
                    if (canControl) viewModel.sendTermInput(producerId, paneId, bytes)
                },
                onSpecialKey = ::sendSpecial,
                onGridSizeChanged = { cols, rows ->
                    emulator.resize(cols, rows)
                    snapshot = emulator.snapshot()
                    lastDims = cols to rows
                    if (sizeMode == SshSizeMode.FIT_PHONE && canControl) {
                        if (lastSentDims != (cols to rows)) {
                            lastSentDims = cols to rows
                            viewModel.sendTermResize(producerId, paneId, cols, rows)
                        }
                    }
                },
                modifier = Modifier
                    .fillMaxWidth()
                    .weight(1f),
            )
        }
    }

    if (showCloseConfirm) {
        AlertDialog(
            onDismissRequest = { showCloseConfirm = false },
            containerColor = SgColors.Surface,
            title = { Text("Close $headerTitle?") },
            text = { Text("The SSH session ends and the pane closes in SplitGrid Lite.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        showCloseConfirm = false
                        viewModel.closePane(producerId, paneId)
                        onBack()
                    },
                ) {
                    Text("Close SSH pane", color = SgColors.Error)
                }
            },
            dismissButton = {
                TextButton(onClick = { showCloseConfirm = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun SshStatusBanner(
    producerOnline: Boolean,
    canControl: Boolean,
    pane: uniffi.sg_remote_core.SshPane?,
    reconnectPhase: TrackedCmdPhase?,
    onReconnect: () -> Unit,
    onDismissReconnectError: () -> Unit,
) {
    val banner: Triple<String, Color, String?>? = when {
        !producerOnline -> Triple("Window offline — SSH disconnected.", SgColors.TextSecondary, null)
        pane?.state == "connecting" -> Triple("Connecting to ${pane.address ?: pane.title}…", SgColors.Waiting, null)
        pane?.state == "failed" -> Triple(
            pane.error?.takeIf { it.isNotBlank() } ?: "Connection failed.",
            SgColors.Error,
            if (canControl) "Reconnect" else null,
        )
        pane?.state == "closed" || pane?.state == "disconnected" -> Triple(
            if (pane.state == "closed") "SSH session closed." else "SSH pane disconnected.",
            SgColors.TextSecondary,
            if (canControl) "Connect" else null,
        )
        !canControl -> Triple("Control is off in SplitGrid Lite — view only.", SgColors.TextSecondary, null)
        else -> null
    }

    if (banner != null) {
        Surface(color = SgColors.Surface, modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(
                    text = banner.first,
                    style = MaterialTheme.typography.bodySmall,
                    color = banner.second,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (banner.third != null) {
                    OutlinedButton(
                        onClick = onReconnect,
                        contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                    ) {
                        Text(banner.third!!, style = MaterialTheme.typography.labelSmall)
                    }
                }
            }
        }
    }

    if (reconnectPhase is TrackedCmdPhase.Error) {
        Surface(color = SgColors.Error.copy(alpha = 0.14f), modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    text = trackedCmdErrorText(reconnectPhase) ?: "Reconnect failed",
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.Error,
                    modifier = Modifier.weight(1f),
                )
                TextButton(onClick = onDismissReconnectError) { Text("Dismiss") }
            }
        }
    }
}

@Composable
private fun TerminalQuickKeyBar(
    ctrlArmed: Boolean,
    onToggleCtrl: () -> Unit,
    onSpecialKey: (TerminalKey) -> Unit,
    onSendBytes: (ByteArray) -> Unit,
    onReconnect: () -> Unit,
) {
    Surface(
        color = SgColors.Surface,
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding(),
    ) {
        Column {
            HorizontalDivider(color = SgColors.Border)
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .horizontalScroll(rememberScrollState())
                    .padding(horizontal = 8.dp, vertical = 6.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                QuickKey("Esc") { onSpecialKey(TerminalKey.ESC) }
                QuickKey("Tab") { onSpecialKey(TerminalKey.TAB) }
                QuickKey("Ctrl", active = ctrlArmed, onClick = onToggleCtrl)
                QuickKey("^C") { onSendBytes(byteArrayOf(0x03)) }
                QuickKey("^D") { onSendBytes(byteArrayOf(0x04)) }
                QuickKey("←") { onSpecialKey(TerminalKey.LEFT) }
                QuickKey("↓") { onSpecialKey(TerminalKey.DOWN) }
                QuickKey("↑") { onSpecialKey(TerminalKey.UP) }
                QuickKey("→") { onSpecialKey(TerminalKey.RIGHT) }
                QuickKey("Home") { onSpecialKey(TerminalKey.HOME) }
                QuickKey("End") { onSpecialKey(TerminalKey.END) }
                QuickKey("PgUp") { onSpecialKey(TerminalKey.PGUP) }
                QuickKey("PgDn") { onSpecialKey(TerminalKey.PGDN) }
                QuickKey("/") { onSendBytes("/".toByteArray()) }
                QuickKey("-") { onSendBytes("-".toByteArray()) }
                QuickKey("|") { onSendBytes("|".toByteArray()) }
                QuickKey("↻", onClick = onReconnect)
            }
        }
    }
}

@Composable
private fun QuickKey(
    label: String,
    active: Boolean = false,
    onClick: () -> Unit,
) {
    Surface(
        color = if (active) SgColors.Accent else SgColors.SurfaceElevated,
        shape = RoundedCornerShape(7.dp),
        modifier = Modifier.clickable(onClick = onClick),
    ) {
        Text(
            text = label,
            fontFamily = MonoFontFamily,
            fontSize = 12.sp,
            fontWeight = FontWeight.SemiBold,
            color = if (active) Color(0xFF0A192F) else SgColors.TextPrimary,
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 7.dp),
        )
    }
}
