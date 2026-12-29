package dev.splitgrid.remote.ui.screens

import android.net.Uri
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.Send
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.AttachFile
import androidx.compose.material.icons.filled.AudioFile
import androidx.compose.material.icons.filled.Check
import androidx.compose.material.icons.filled.CheckCircle
import androidx.compose.material.icons.filled.Close
import androidx.compose.material.icons.filled.ContentPaste
import androidx.compose.material.icons.filled.Description
import androidx.compose.material.icons.filled.Error
import androidx.compose.material.icons.filled.ExpandLess
import androidx.compose.material.icons.filled.ExpandMore
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material.icons.filled.Image
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Notifications
import androidx.compose.material.icons.filled.NotificationsOff
import androidx.compose.material.icons.filled.PanTool
import androidx.compose.material.icons.filled.PhotoLibrary
import androidx.compose.material.icons.filled.Psychology
import androidx.compose.material.icons.filled.QuestionAnswer
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material.icons.filled.SmartToy
import androidx.compose.material.icons.filled.Stop
import androidx.compose.material.icons.filled.Terminal
import androidx.compose.material.icons.filled.VideoFile
import androidx.compose.material.icons.filled.Visibility
import androidx.compose.material.icons.filled.Warning
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.OutlinedTextFieldDefaults
import androidx.compose.material3.RadioButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.TopAppBarDefaults
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.state.FileDownloadPhase
import dev.splitgrid.remote.ui.components.AgentBadgeIcon
import dev.splitgrid.remote.ui.components.EmptyStateView
import dev.splitgrid.remote.ui.components.InlineStatusLine
import dev.splitgrid.remote.ui.components.MarkdownContent
import dev.splitgrid.remote.ui.components.MutedAllBanner
import dev.splitgrid.remote.ui.components.StateDot
import dev.splitgrid.remote.ui.components.StatePill
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.sg_remote_core.Answer
import uniffi.sg_remote_core.Attachment
import uniffi.sg_remote_core.ChatRow
import uniffi.sg_remote_core.CmdAction
import uniffi.sg_remote_core.CmdPhase
import uniffi.sg_remote_core.CmdState
import uniffi.sg_remote_core.ConnStatus
import uniffi.sg_remote_core.Item
import uniffi.sg_remote_core.ItemFile
import uniffi.sg_remote_core.PastedText
import uniffi.sg_remote_core.Pending
import uniffi.sg_remote_core.PermissionOption
import uniffi.sg_remote_core.ProducerState
import uniffi.sg_remote_core.Question
import uniffi.sg_remote_core.QuestionForm
import uniffi.sg_remote_core.Resumable
import uniffi.sg_remote_core.RowWindow
import uniffi.sg_remote_core.Session
import uniffi.sg_remote_core.SlashCommand
import uniffi.sg_remote_core.ToolEntry
import uniffi.sg_remote_core.UploadState
import uniffi.sg_remote_core.agentLabel
import uniffi.sg_remote_core.answerable
import uniffi.sg_remote_core.attachmentsReady
import uniffi.sg_remote_core.buildAnswers
import uniffi.sg_remote_core.canTypeOther
import uniffi.sg_remote_core.chatRowId
import uniffi.sg_remote_core.chooseOther
import uniffi.sg_remote_core.cmdErrorText
import uniffi.sg_remote_core.currentProtocolVersion
import uniffi.sg_remote_core.emptyForm
import uniffi.sg_remote_core.fileSizeText
import uniffi.sg_remote_core.filterCommands
import uniffi.sg_remote_core.filterModels
import uniffi.sg_remote_core.filterResumable
import uniffi.sg_remote_core.isQuestionAnswered
import uniffi.sg_remote_core.itemKey
import uniffi.sg_remote_core.modelChoices
import uniffi.sg_remote_core.modelCommand
import uniffi.sg_remote_core.modelMatches
import uniffi.sg_remote_core.modelQuery
import uniffi.sg_remote_core.pastedText
import uniffi.sg_remote_core.pendingKey
import uniffi.sg_remote_core.pendingSignature
import uniffi.sg_remote_core.pickCommand
import uniffi.sg_remote_core.prettyJson
import uniffi.sg_remote_core.promptDisplayText
import uniffi.sg_remote_core.relativeTime
import uniffi.sg_remote_core.resumeCommand
import uniffi.sg_remote_core.resumePrompt
import uniffi.sg_remote_core.resumeQuery
import uniffi.sg_remote_core.rowWindowHasEarlier
import uniffi.sg_remote_core.rowWindowSettle
import uniffi.sg_remote_core.rowWindowSettleLoaded
import uniffi.sg_remote_core.rowWindowShowEarlier
import uniffi.sg_remote_core.rowWindowStart
import uniffi.sg_remote_core.sentPromptShows
import uniffi.sg_remote_core.slashQuery
import uniffi.sg_remote_core.sourceLabel
import uniffi.sg_remote_core.taskCounts
import uniffi.sg_remote_core.taskElapsed
import uniffi.sg_remote_core.taskStateLabel
import uniffi.sg_remote_core.toggleQuestionOption
import uniffi.sg_remote_core.utf8Bytes
import uniffi.sg_remote_core.withModel
import uniffi.sg_remote_core.withResume
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

private const val MAX_OTHER_BYTES: UInt = 2048u

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChatScreen(
    producerId: String,
    sessionId: String,
    uiState: AppUiState,
    viewModel: AppViewModel,
    onBack: () -> Unit,
    onOpenSession: (producerId: String, sessionId: String) -> Unit,
) {
    DisposableEffect(producerId, sessionId) {
        viewModel.onEnterSession(producerId, sessionId)
        onDispose {
            viewModel.onLeaveSession(producerId, sessionId)
        }
    }

    val producer = uiState.producers[producerId]
    val session = producer?.sessions?.firstOrNull { it.id == sessionId }
    val sessionKey = itemKey(producerId, sessionId)
    val attachmentsMap by viewModel.attachmentsByKey.collectAsState()
    val attachments = attachmentsMap[sessionKey].orEmpty()

    var closeArmed by remember(sessionId) { mutableStateOf(false) }
    LaunchedEffect(closeArmed) {
        if (closeArmed) {
            delay(4_000L)
            closeArmed = false
        }
    }

    val isSub = session?.parentId != null
    val canControl = producer != null && producer.online && producer.control
    val mutedDirectly = viewModel.isSessionMutedDirectly(producerId, sessionId)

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
                    if (session != null) {
                        Column {
                            Text(
                                text = session.title?.takeIf { it.isNotBlank() } ?: "${agentLabel(session.agent)} session",
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(5.dp),
                            ) {
                                AgentBadgeIcon(agent = session.agent, size = 12.dp)
                                StateDot(state = session.state)
                                Text(
                                    text = session.state,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = SgColors.TextSecondary,
                                )
                            }
                        }
                    } else {
                        Text("Session")
                    }
                },
                actions = {
                    if (session != null && !isSub) {
                        IconButton(onClick = { viewModel.toggleSessionMute(producerId, sessionId) }) {
                            Icon(
                                imageVector = if (mutedDirectly) Icons.Default.NotificationsOff else Icons.Default.Notifications,
                                contentDescription = if (mutedDirectly) "Unmute session" else "Mute session",
                                tint = if (mutedDirectly) SgColors.TextSecondary else SgColors.TextPrimary,
                            )
                        }
                        if (canControl) {
                            if (closeArmed) {
                                TextButton(
                                    onClick = {
                                        closeArmed = false
                                        viewModel.closePane(producerId, session.paneId)
                                        onBack()
                                    },
                                ) {
                                    Text("Tap to close", color = SgColors.Error, fontSize = 12.sp)
                                }
                            } else {
                                IconButton(onClick = { closeArmed = true }) {
                                    Icon(Icons.Default.Close, contentDescription = "Close pane", tint = SgColors.TextSecondary)
                                }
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
            if (producer != null && session != null && !isSub) {
                val parent = session.parentId?.let { pid -> producer.sessions.firstOrNull { it.id == pid } }
                val working = session.state == "working" && parent?.state != "ended"
                val lastCmd = viewModel.lastCmdState(producerId, sessionId)
                val why = when {
                    !producer.online -> "This window is offline."
                    !producer.control -> "Control is off in this window (view only)."
                    else -> null
                }
                ChatComposer(
                    producer = producer,
                    session = session,
                    canControl = canControl,
                    why = why,
                    working = working,
                    lastCmd = lastCmd?.second,
                    attachments = attachments,
                    onSendPrompt = { draft -> viewModel.sendPromptWithAttachments(producerId, sessionId, draft) },
                    onInterrupt = { viewModel.sendInterrupt(producerId, sessionId) },
                    onAttachUris = { uris, isImage ->
                        uris.forEach { uri -> viewModel.attachUri(producerId, sessionId, uri, isImage) }
                    },
                    onAttachLongText = { bytes -> viewModel.attachTextBytes(producerId, sessionId, bytes) },
                    onRemoveAttachment = { id -> viewModel.uploadManager.remove(sessionKey, id) },
                    onRetryAttachment = { id -> viewModel.uploadManager.retry(sessionKey, id) },
                )
            }
        },
    ) { innerPadding ->
        if (producer == null || session == null) {
            Box(
                modifier = Modifier
                    .fillMaxSize()
                    .padding(innerPadding),
                contentAlignment = Alignment.Center,
            ) {
                val connected = uiState.connStatus == ConnStatus.OPEN
                EmptyStateView(
                    title = if (connected) "Session gone" else "Not connected",
                    description = if (connected) {
                        "This session is no longer shown."
                    } else {
                        "The session appears again once the app reconnects."
                    },
                )
            }
            return@Scaffold
        }

        val items = remember(uiState.stateVersion, producerId, sessionId) {
            viewModel.viewStore.items(producerId, sessionId)
        }
        val loaded = remember(uiState.stateVersion, producerId, sessionId) {
            viewModel.viewStore.isLoaded(producerId, sessionId)
        }
        val allRows = remember(items) { viewModel.viewStore.groupedChatRows(producerId, sessionId) }

        var rowWindow by remember(sessionKey) { mutableStateOf(RowWindow(firstId = null, expanded = false)) }
        LaunchedEffect(allRows.firstOrNull()?.let { chatRowId(it) }, loaded) {
            rowWindow = if (loaded) rowWindowSettleLoaded(rowWindow, allRows) else rowWindowSettle(rowWindow, allRows)
        }

        val startIdx = remember(rowWindow, allRows) { rowWindowStart(rowWindow, allRows).toInt().coerceIn(0, allRows.size) }
        val visibleRows = remember(allRows, startIdx) { allRows.subList(startIdx, allRows.size) }
        val hasEarlier = remember(rowWindow, allRows) { rowWindowHasEarlier(rowWindow, allRows) }

        val echoPrompt = remember(uiState.sentPrompts, items, uiState.stateVersion) {
            val sp = uiState.sentPrompts[sessionKey] ?: return@remember null
            val cmd = viewModel.viewStore.cmdState(sp.cmdId)
            if (sentPromptShows(sp, items, cmd)) sp else null
        }

        val pending = if (isSub) null else session.pending
        val pendingSig = remember(pending) { pendingSignature(pending) }
        var panelCmdBySig by remember(sessionKey) { mutableStateOf<Pair<String, String?>?>(null) }
        LaunchedEffect(pendingSig) {
            if (panelCmdBySig?.first != pendingSig) panelCmdBySig = null
        }

        val parent = session.parentId?.let { pid -> producer.sessions.firstOrNull { it.id == pid } }
        val working = session.state == "working" && parent?.state != "ended"
        val why = when {
            !producer.online -> "This window is offline."
            !producer.control -> "Control is off in this window (view only)."
            else -> null
        }

        val listState = rememberLazyListState()
        val coroutineScope = rememberCoroutineScope()
        val isNearBottom by remember {
            derivedStateOf {
                val info = listState.layoutInfo
                val lastVisible = info.visibleItemsInfo.lastOrNull()?.index ?: 0
                info.totalItemsCount == 0 || lastVisible >= info.totalItemsCount - 2
            }
        }
        var hasAutoScrolled by remember(sessionKey) { mutableStateOf(false) }

        // Scroll to bottom on initial load and when new messages arrive while pinned near bottom.
        LaunchedEffect(visibleRows.size, echoPrompt, pendingSig, working) {
            val total = listState.layoutInfo.totalItemsCount
            if (total > 0 && (!hasAutoScrolled || isNearBottom)) {
                hasAutoScrolled = true
                listState.scrollToItem(total - 1)
            }
        }

        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            if (uiState.mutes.all) {
                MutedAllBanner(
                    onUnmute = { viewModel.setMutedAll(false) },
                    modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                )
            }
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth(),
            ) {
            LazyColumn(
                state = listState,
                modifier = Modifier.fillMaxSize(),
                contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                item(key = "chat_header") {
                    ChatHeaderCard(
                        producer = producer,
                        session = session,
                        parent = parent,
                        nowMs = uiState.nowMs,
                        onOpenSession = { sid -> onOpenSession(producerId, sid) },
                    )
                }

                if (!loaded && items.isEmpty() && !producer.online) {
                    item(key = "offline_empty") {
                        Text(
                            text = "No saved messages. They appear once this window is online.",
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.TextSecondary,
                            textAlign = TextAlign.Center,
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 20.dp),
                        )
                    }
                } else if (!loaded && items.isEmpty()) {
                    item(key = "loading_backlog") {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 24.dp),
                            horizontalArrangement = Arrangement.Center,
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp, color = SgColors.Accent)
                            Spacer(modifier = Modifier.width(10.dp))
                            Text("Loading transcript…", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                        }
                    }
                } else if (loaded && allRows.isEmpty()) {
                    item(key = "no_messages") {
                        Text(
                            text = "No messages yet.",
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.TextSecondary,
                            textAlign = TextAlign.Center,
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(vertical = 20.dp),
                        )
                    }
                }

                if (hasEarlier) {
                    item(key = "load_earlier") {
                        Box(modifier = Modifier.fillMaxWidth(), contentAlignment = Alignment.Center) {
                            OutlinedButton(
                                onClick = {
                                    val res = rowWindowShowEarlier(rowWindow, allRows)
                                    rowWindow = res.window
                                },
                            ) {
                                Text("Load earlier messages")
                            }
                        }
                    }
                }

                items(
                    items = visibleRows,
                    key = { row -> chatRowId(row) },
                ) { row ->
                    when (row) {
                        is ChatRow.Message -> {
                            MessageRowView(
                                item = row.item,
                                fileDownloads = uiState.fileDownloads,
                                onOpenFile = { f -> viewModel.openItemFile(producerId, sessionId, f) },
                            )
                        }
                        is ChatRow.Tool -> {
                            ToolCallCard(call = row.call, result = row.result)
                        }
                        is ChatRow.ToolGroup -> {
                            ToolGroupCard(tools = row.tools)
                        }
                    }
                }

                if (echoPrompt != null) {
                    item(key = "echo_prompt") {
                        MessageRowView(
                            item = Item(
                                id = "echo",
                                seq = Double.POSITIVE_INFINITY,
                                ts = null,
                                kind = "user",
                                text = echoPrompt.text,
                                tool = null,
                                callId = null,
                                isError = null,
                                files = null,
                            ),
                            fileDownloads = emptyMap(),
                            onOpenFile = {},
                            modifier = Modifier.alpha(0.55f),
                        )
                    }
                }

                if (working) {
                    item(key = "working_indicator") {
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = SgColors.Working)
                            Text(
                                text = session.detail?.takeIf { it.isNotBlank() } ?: "Working…",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                        }
                    }
                }

                if (pending != null) {
                    item(key = "pending_$pendingSig") {
                        val panelCmdId = panelCmdBySig?.takeIf { it.first == pendingSig }?.second
                        val panelState = panelCmdId?.let { viewModel.viewStore.cmdState(it) }
                        PendingPanel(
                            pending = pending,
                            session = session,
                            canControl = canControl,
                            why = why,
                            cmdState = panelState,
                            sendFailedOffline = panelCmdBySig != null && panelCmdBySig?.first == pendingSig && panelCmdId == null,
                            onPermission = { opt ->
                                val key = pendingKey(pending) ?: ""
                                val id = viewModel.sendPermission(producerId, sessionId, key, opt)
                                panelCmdBySig = pendingSig to id
                            },
                            onReject = {
                                val id = viewModel.sendInterrupt(producerId, sessionId)
                                panelCmdBySig = pendingSig to id
                            },
                            onAnswer = { answers ->
                                val key = pendingKey(pending) ?: ""
                                val id = viewModel.sendAnswer(producerId, sessionId, key, answers)
                                panelCmdBySig = pendingSig to id
                            },
                        )
                    }
                }
            }

            if (!isNearBottom && visibleRows.isNotEmpty()) {
                SmallFloatingActionButton(
                    onClick = {
                        coroutineScope.launch {
                            val total = listState.layoutInfo.totalItemsCount
                            if (total > 0) listState.animateScrollToItem(total - 1)
                        }
                    },
                    containerColor = SgColors.SurfaceElevated,
                    contentColor = SgColors.TextPrimary,
                    modifier = Modifier
                        .align(Alignment.BottomEnd)
                        .padding(14.dp),
                ) {
                    Icon(Icons.Default.KeyboardArrowDown, contentDescription = "Jump to latest")
                }
            }
            }
        }
    }
}

@Composable
private fun ChatHeaderCard(
    producer: ProducerState,
    session: Session,
    parent: Session?,
    nowMs: Double,
    onOpenSession: (String) -> Unit,
) {
    val currentProtoV = currentProtocolVersion()
    val isOutdated = producer.online && (producer.v ?: 1) < currentProtoV
    var tasksExpanded by remember { mutableStateOf(false) }

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(12.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                AgentBadgeIcon(agent = session.agent, size = 18.dp)
                Text(agentLabel(session.agent), style = MaterialTheme.typography.titleSmall)
                if (!session.model.isNullOrBlank()) {
                    Surface(
                        color = SgColors.SurfaceHighlight,
                        shape = RoundedCornerShape(50),
                    ) {
                        Text(
                            text = session.model!!,
                            style = MaterialTheme.typography.labelSmall,
                            color = SgColors.TextSecondary,
                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        )
                    }
                }
                StatePill(session.state)
            }

            if (!session.cwd.isNullOrBlank()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Default.Folder, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(14.dp))
                    Text(
                        text = session.cwd!!,
                        style = MaterialTheme.typography.bodySmall,
                        fontFamily = MonoFontFamily,
                        color = SgColors.TextSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }
            }

            if (!session.detail.isNullOrBlank()) {
                Text(
                    text = session.detail!!,
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.TextSecondary,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            if (isOutdated) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Icon(Icons.Default.Warning, contentDescription = null, tint = SgColors.Waiting, modifier = Modifier.size(14.dp))
                    Text(
                        text = "Older SplitGrid Lite — update and restart on Mac",
                        style = MaterialTheme.typography.labelSmall,
                        color = SgColors.Waiting,
                    )
                }
            }

            if (session.parentId != null) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Surface(color = SgColors.SurfaceHighlight, shape = RoundedCornerShape(50)) {
                        Text(
                            text = "Subagent · read only",
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 3.dp),
                        )
                    }
                    if (parent != null) {
                        TextButton(
                            onClick = { onOpenSession(parent.id) },
                            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
                        ) {
                            Text(
                                text = "← ${parent.title?.ifBlank { null } ?: "Parent"}",
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                                style = MaterialTheme.typography.labelSmall,
                            )
                        }
                    }
                }
            }

            val tasks = session.tasks.orEmpty()
            if (tasks.isNotEmpty()) {
                val counts = taskCounts(session)
                Column {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { tasksExpanded = !tasksExpanded }
                            .padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (counts.subagents > 0) {
                            TaskCountChip("${counts.subagents} subagent${if (counts.subagents == 1) "" else "s"}", SgColors.Working)
                        }
                        if (counts.shells > 0) {
                            TaskCountChip("${counts.shells} shell${if (counts.shells == 1) "" else "s"}", SgColors.Working)
                        }
                        if (counts.finished > 0) {
                            TaskCountChip("${counts.finished} finished", SgColors.TextSecondary)
                        }
                        Spacer(modifier = Modifier.weight(1f))
                        Icon(
                            imageVector = if (tasksExpanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                            contentDescription = null,
                            tint = SgColors.TextSecondary,
                            modifier = Modifier.size(18.dp),
                        )
                    }
                    AnimatedVisibility(visible = tasksExpanded) {
                        Column(
                            modifier = Modifier.padding(top = 6.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            tasks.forEach { task ->
                                val stateText = taskStateLabel(task, session)
                                val elapsed = taskElapsed(task, nowMs, session.state == "ended")
                                val canOpenSub = task.sessionId != null && producer.sessions.any { it.id == task.sessionId }
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable(enabled = canOpenSub) { task.sessionId?.let(onOpenSession) }
                                        .padding(vertical = 3.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                                ) {
                                    Icon(
                                        imageVector = if (task.kind == "subagent") Icons.Default.SmartToy else Icons.Default.Terminal,
                                        contentDescription = null,
                                        tint = SgColors.TextSecondary,
                                        modifier = Modifier.size(14.dp),
                                    )
                                    Text(
                                        text = task.title.ifBlank { task.kind },
                                        style = MaterialTheme.typography.bodySmall,
                                        color = SgColors.TextPrimary,
                                        maxLines = 2,
                                        overflow = TextOverflow.Ellipsis,
                                        modifier = Modifier.weight(1f),
                                    )
                                    Text(
                                        text = stateText,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = if (stateText == "running") SgColors.Working else SgColors.TextSecondary,
                                    )
                                    if (!elapsed.isNullOrBlank()) {
                                        Text(
                                            text = elapsed,
                                            style = MaterialTheme.typography.labelSmall,
                                            fontFamily = MonoFontFamily,
                                            color = SgColors.TextSecondary,
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun TaskCountChip(text: String, color: Color) {
    Surface(color = color.copy(alpha = 0.14f), shape = RoundedCornerShape(50)) {
        Text(
            text = text,
            color = color,
            style = MaterialTheme.typography.labelSmall,
            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
        )
    }
}

@Composable
private fun MessageRowView(
    item: Item,
    fileDownloads: Map<String, FileDownloadPhase>,
    onOpenFile: (ItemFile) -> Unit,
    modifier: Modifier = Modifier,
) {
    when (item.kind) {
        "notice" -> {
            Text(
                text = item.text.orEmpty(),
                style = MaterialTheme.typography.bodySmall,
                color = SgColors.TextSecondary,
                textAlign = TextAlign.Center,
                modifier = modifier
                    .fillMaxWidth()
                    .padding(vertical = 4.dp),
            )
        }
        "thinking" -> {
            CollapsibleThinkingCard(text = item.text.orEmpty(), modifier = modifier)
        }
        "user" -> {
            val files = item.files.orEmpty()
            val displayText = remember(item.text, files) { promptDisplayText(item.text.orEmpty(), files) }
            Column(
                modifier = modifier
                    .fillMaxWidth()
                    .padding(start = 40.dp),
                horizontalAlignment = Alignment.End,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (displayText.isNotBlank()) {
                    Surface(
                        color = SgColors.Accent.copy(alpha = 0.18f),
                        shape = RoundedCornerShape(16.dp),
                    ) {
                        MarkdownContent(
                            text = displayText,
                            modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                        )
                    }
                }
                if (files.isNotEmpty()) {
                    FileChipList(files = files, downloads = fileDownloads, onOpenFile = onOpenFile)
                }
                item.ts?.let { ts ->
                    Text(formatClockTime(ts), style = MaterialTheme.typography.labelSmall, color = SgColors.TextTertiary)
                }
            }
        }
        else -> {
            val files = item.files.orEmpty()
            Column(
                modifier = modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.Start,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                if (!item.text.isNullOrBlank()) {
                    MarkdownContent(text = item.text!!)
                }
                if (files.isNotEmpty()) {
                    FileChipList(files = files, downloads = fileDownloads, onOpenFile = onOpenFile)
                }
                item.ts?.let { ts ->
                    Text(formatClockTime(ts), style = MaterialTheme.typography.labelSmall, color = SgColors.TextTertiary)
                }
            }
        }
    }
}

@Composable
private fun CollapsibleThinkingCard(text: String, modifier: Modifier = Modifier) {
    var expanded by remember { mutableStateOf(false) }
    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(10.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expanded = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Icon(Icons.Default.Psychology, contentDescription = null, tint = SgColors.TextSecondary, modifier = Modifier.size(16.dp))
                Text("Thinking", style = MaterialTheme.typography.labelMedium, color = SgColors.TextSecondary, modifier = Modifier.weight(1f))
                Icon(
                    imageVector = if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                    contentDescription = null,
                    tint = SgColors.TextSecondary,
                    modifier = Modifier.size(16.dp),
                )
            }
            AnimatedVisibility(visible = expanded) {
                Text(
                    text = text,
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.TextSecondary,
                    modifier = Modifier.padding(top = 6.dp),
                )
            }
        }
    }
}

@Composable
private fun ToolGroupCard(tools: List<ToolEntry>) {
    var expanded by remember { mutableStateOf(false) }
    val runningTool = tools.lastOrNull { it.result == null }
    val errorCount = tools.count { it.result?.isError == true }
    val preview = remember(tools, runningTool) {
        if (runningTool != null) {
            "Running ${runningTool.call?.tool?.name ?: "tool"}…"
        } else {
            tools.map { it.call?.tool?.name ?: "Tool" }.distinct().take(3).joinToString(", ")
        }
    }

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(12.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expanded = !expanded }
                    .padding(horizontal = 12.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    runningTool != null -> CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = SgColors.Accent)
                    errorCount > 0 -> Icon(Icons.Default.Error, contentDescription = "Error", tint = SgColors.Error, modifier = Modifier.size(16.dp))
                    else -> Icon(Icons.Default.CheckCircle, contentDescription = "Success", tint = SgColors.Done, modifier = Modifier.size(16.dp))
                }
                Text(
                    text = "${tools.size} tool calls",
                    style = MaterialTheme.typography.labelMedium,
                    fontWeight = FontWeight.SemiBold,
                    color = SgColors.TextPrimary,
                )
                if (errorCount > 0) {
                    Text(
                        text = "· $errorCount failed",
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.Error,
                    )
                } else if (preview.isNotEmpty()) {
                    Text(
                        text = preview,
                        style = MaterialTheme.typography.bodySmall,
                        color = SgColors.TextSecondary,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.weight(1f),
                    )
                } else {
                    Spacer(modifier = Modifier.weight(1f))
                }
                Icon(
                    imageVector = if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                    contentDescription = if (expanded) "Collapse" else "Expand",
                    tint = SgColors.TextSecondary,
                    modifier = Modifier.size(18.dp),
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(modifier = Modifier.fillMaxWidth()) {
                    HorizontalDivider(color = SgColors.Border, modifier = Modifier.padding(horizontal = 10.dp))
                    Column(
                        modifier = Modifier.padding(8.dp),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        tools.forEach { entry ->
                            ToolCallCard(call = entry.call, result = entry.result)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolCallCard(call: Item?, result: Item?) {
    var expanded by remember { mutableStateOf(false) }
    val name = call?.tool?.name ?: "Tool result"
    val summary = call?.tool?.summary.orEmpty()
    val prettyInput = remember(call?.tool?.inputJson) {
        call?.tool?.inputJson?.takeIf { it.isNotBlank() && it != "null" }?.let { prettyJson(it) }
    }

    Surface(
        color = SgColors.Surface,
        shape = RoundedCornerShape(10.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp)) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { expanded = !expanded },
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                when {
                    result == null -> CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = SgColors.Accent)
                    result.isError == true -> Icon(Icons.Default.Error, contentDescription = "Error", tint = SgColors.Error, modifier = Modifier.size(16.dp))
                    else -> Icon(Icons.Default.CheckCircle, contentDescription = "Success", tint = SgColors.Done, modifier = Modifier.size(16.dp))
                }
                Text(name, style = MaterialTheme.typography.labelMedium, fontWeight = FontWeight.SemiBold, color = SgColors.TextPrimary)
                Text(
                    text = summary,
                    style = MaterialTheme.typography.bodySmall,
                    fontFamily = MonoFontFamily,
                    color = SgColors.TextSecondary,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = if (expanded) Icons.Default.ExpandLess else Icons.Default.ExpandMore,
                    contentDescription = null,
                    tint = SgColors.TextSecondary,
                    modifier = Modifier.size(16.dp),
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(
                    modifier = Modifier.padding(top = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    if (prettyInput != null) {
                        Text("INPUT", style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
                        ToolCodeBox(prettyInput)
                    }
                    if (result != null) {
                        Text(
                            text = if (result.isError == true) "ERROR" else "RESULT",
                            style = MaterialTheme.typography.labelSmall,
                            color = if (result.isError == true) SgColors.Error else SgColors.TextSecondary,
                        )
                        ToolCodeBox(result.text?.takeIf { it.isNotBlank() } ?: "(empty)")
                    } else {
                        Text("Running…", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                    }
                }
            }
        }
    }
}

@Composable
private fun ToolCodeBox(text: String) {
    Surface(
        color = SgColors.SurfaceElevated,
        shape = RoundedCornerShape(6.dp),
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 260.dp),
    ) {
        Row(
            modifier = Modifier
                .horizontalScroll(rememberScrollState())
                .padding(8.dp),
        ) {
            Text(
                text = text,
                fontFamily = MonoFontFamily,
                fontSize = 11.5.sp,
                lineHeight = 16.sp,
                color = SgColors.TextPrimary,
            )
        }
    }
}

@Composable
private fun FileChipList(
    files: List<ItemFile>,
    downloads: Map<String, FileDownloadPhase>,
    onOpenFile: (ItemFile) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        files.forEach { f ->
            val phase = downloads[f.path]
            val icon = when (f.kind) {
                "image" -> Icons.Default.Image
                "audio" -> Icons.Default.AudioFile
                "video" -> Icons.Default.VideoFile
                else -> Icons.Default.Description
            }
            Surface(
                color = SgColors.SurfaceElevated,
                shape = RoundedCornerShape(10.dp),
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onOpenFile(f) },
            ) {
                Row(
                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Icon(icon, contentDescription = null, tint = SgColors.Accent, modifier = Modifier.size(22.dp))
                    Column(modifier = Modifier.weight(1f)) {
                        Text(f.name, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        when (phase) {
                            is FileDownloadPhase.Loading -> Text(
                                text = "Downloading from Mac… tap to cancel",
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                            is FileDownloadPhase.Failed -> Text(
                                text = phase.message,
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.Error,
                            )
                            else -> Text(
                                text = fileSizeText(f.size),
                                style = MaterialTheme.typography.bodySmall,
                                color = SgColors.TextSecondary,
                            )
                        }
                    }
                    when (phase) {
                        is FileDownloadPhase.Loading -> CircularProgressIndicator(modifier = Modifier.size(18.dp), strokeWidth = 2.dp)
                        else -> Icon(Icons.Default.Visibility, contentDescription = "Open", tint = SgColors.TextSecondary, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }
}

@Composable
private fun PendingPanel(
    pending: Pending,
    session: Session,
    canControl: Boolean,
    why: String?,
    cmdState: CmdState?,
    sendFailedOffline: Boolean,
    onPermission: (Int) -> Unit,
    onReject: () -> Unit,
    onAnswer: (List<Answer>) -> Unit,
) {
    val live = session.state == "waiting" && canControl && answerable(pending)
    val busy = cmdState?.state == CmdPhase.PENDING || cmdState?.state == CmdPhase.OK

    Surface(
        color = SgColors.Waiting.copy(alpha = 0.08f),
        border = BorderStroke(1.dp, SgColors.Waiting.copy(alpha = 0.45f)),
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(
            modifier = Modifier.padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            when (pending) {
                is Pending.Permission -> {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.Default.PanTool, contentDescription = null, tint = SgColors.Waiting, modifier = Modifier.size(18.dp))
                        Text(
                            text = if (live) "Permission needed" else "Waiting for permission",
                            style = MaterialTheme.typography.titleMedium,
                            color = SgColors.Waiting,
                        )
                    }
                    Text(pending.tool, style = MaterialTheme.typography.titleSmall)
                    if (pending.summary.isNotBlank()) {
                        ToolCodeBox(pending.summary)
                    }
                    if (live) {
                        val opts = pending.options?.takeIf { it.isNotEmpty() }
                            ?: listOf(PermissionOption(n = 1, label = "Yes"))
                        opts.forEach { opt ->
                            OutlinedButton(
                                onClick = { onPermission(opt.n) },
                                enabled = !busy,
                                modifier = Modifier.fillMaxWidth(),
                                contentPadding = PaddingValues(horizontal = 12.dp, vertical = 10.dp),
                            ) {
                                Row(
                                    modifier = Modifier.fillMaxWidth(),
                                    verticalAlignment = Alignment.CenterVertically,
                                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                                ) {
                                    Surface(color = SgColors.Accent.copy(alpha = 0.2f), shape = CircleShape) {
                                        Text(
                                            text = opt.n.toString(),
                                            style = MaterialTheme.typography.labelMedium,
                                            fontFamily = MonoFontFamily,
                                            color = SgColors.Accent,
                                            modifier = Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                                        )
                                    }
                                    Text(opt.label, color = SgColors.TextPrimary, modifier = Modifier.weight(1f))
                                }
                            }
                        }
                        OutlinedButton(
                            onClick = onReject,
                            enabled = !busy,
                            border = BorderStroke(1.dp, SgColors.Error.copy(alpha = 0.6f)),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            Text("Esc · No", color = SgColors.Error)
                        }
                    } else {
                        val hint = if (pending.key != null && session.state == "waiting" && why != null) {
                            "$why Answer it in SplitGrid Lite."
                        } else {
                            "Approve or deny it in SplitGrid Lite."
                        }
                        Text(hint, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                    }
                }

                is Pending.Question -> {
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        Icon(Icons.Default.QuestionAnswer, contentDescription = null, tint = SgColors.Waiting, modifier = Modifier.size(18.dp))
                        Text(
                            text = if (pending.questions.size > 1) "${pending.questions.size} questions" else "Question",
                            style = MaterialTheme.typography.titleMedium,
                            color = SgColors.Waiting,
                        )
                    }
                    if (live) {
                        QuestionInteractiveForm(
                            questions = pending.questions,
                            busy = busy,
                            onSubmit = onAnswer,
                        )
                    } else {
                        pending.questions.forEach { q ->
                            if (!q.header.isNullOrBlank()) {
                                Text(q.header!!, style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
                            }
                            Text(q.question, style = MaterialTheme.typography.bodyMedium)
                            q.options.forEachIndexed { idx, opt ->
                                Text(
                                    text = "${idx + 1}. ${opt.label}${opt.description?.let { " — $it" } ?: ""}",
                                    style = MaterialTheme.typography.bodySmall,
                                    color = SgColors.TextSecondary,
                                )
                            }
                        }
                        Text(
                            text = why?.let { "$it Answer it in SplitGrid Lite." } ?: "Pick an option in SplitGrid Lite, or type an answer below.",
                            style = MaterialTheme.typography.bodySmall,
                            color = SgColors.TextSecondary,
                        )
                    }
                }
            }

            if (sendFailedOffline) {
                InlineStatusLine("Not connected to the relay. Try again once reconnected.", isError = true)
            } else if (cmdState != null) {
                when (cmdState.state) {
                    CmdPhase.PENDING -> InlineStatusLine("Sending…", isError = false)
                    CmdPhase.OK -> Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Icon(Icons.Default.Check, contentDescription = null, tint = SgColors.Done, modifier = Modifier.size(16.dp))
                        Text("Sent. Waiting for agent…", style = MaterialTheme.typography.bodySmall, color = SgColors.Done)
                    }
                    CmdPhase.ERROR -> InlineStatusLine(cmdErrorText(cmdState.error), isError = true)
                }
            }
        }
    }
}

@Composable
private fun QuestionInteractiveForm(
    questions: List<Question>,
    busy: Boolean,
    onSubmit: (List<Answer>) -> Unit,
) {
    var forms by remember(questions) { mutableStateOf(emptyForm(questions.size.toUInt())) }
    val safeForms = if (forms.size == questions.size) forms else emptyForm(questions.size.toUInt())
    val builtAnswers = remember(questions, safeForms) { buildAnswers(questions, safeForms) }
    val unansweredCount = questions.zip(safeForms).count { (q, f) -> !isQuestionAnswered(q, f) }
    val otherTooLong = safeForms.any { it.other && utf8Bytes(it.otherText) > MAX_OTHER_BYTES }

    Column(verticalArrangement = Arrangement.spacedBy(12.dp)) {
        questions.forEachIndexed { qIdx, q ->
            val f = safeForms[qIdx]
            Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (!q.header.isNullOrBlank()) {
                    Surface(color = SgColors.SurfaceHighlight, shape = RoundedCornerShape(50)) {
                        Text(
                            text = q.header!!,
                            style = MaterialTheme.typography.labelSmall,
                            modifier = Modifier.padding(horizontal = 8.dp, vertical = 2.dp),
                        )
                    }
                }
                Text(q.question, style = MaterialTheme.typography.bodyMedium, fontWeight = FontWeight.Medium)
                Text(
                    text = if (q.multi) "Choose any" else "Choose one",
                    style = MaterialTheme.typography.labelSmall,
                    color = SgColors.TextSecondary,
                )

                q.options.forEachIndexed { oIdx, opt ->
                    val n = oIdx + 1
                    val selected = !f.other && f.picks.contains(n)
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable(enabled = !busy) {
                                val updated = toggleQuestionOption(q, f, n)
                                forms = safeForms.toMutableList().also { it[qIdx] = updated }
                            }
                            .padding(vertical = 4.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        if (q.multi) {
                            Checkbox(
                                checked = selected,
                                onCheckedChange = {
                                    if (!busy) {
                                        val updated = toggleQuestionOption(q, f, n)
                                        forms = safeForms.toMutableList().also { it[qIdx] = updated }
                                    }
                                },
                                enabled = !busy,
                            )
                        } else {
                            RadioButton(
                                selected = selected,
                                onClick = {
                                    if (!busy) {
                                        val updated = toggleQuestionOption(q, f, n)
                                        forms = safeForms.toMutableList().also { it[qIdx] = updated }
                                    }
                                },
                                enabled = !busy,
                            )
                        }
                        Column(modifier = Modifier.weight(1f)) {
                            Text(opt.label, style = MaterialTheme.typography.bodyMedium)
                            if (!opt.description.isNullOrBlank()) {
                                Text(opt.description!!, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                            }
                        }
                    }
                }

                if (canTypeOther(q)) {
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        RadioButton(
                            selected = f.other,
                            onClick = {
                                if (!busy) {
                                    val updated = chooseOther(f)
                                    forms = safeForms.toMutableList().also { it[qIdx] = updated }
                                }
                            },
                            enabled = !busy,
                        )
                        OutlinedTextField(
                            value = f.otherText,
                            onValueChange = { text ->
                                val updated = chooseOther(f).copy(otherText = text)
                                forms = safeForms.toMutableList().also { it[qIdx] = updated }
                            },
                            placeholder = { Text("Other…") },
                            enabled = !busy,
                            singleLine = false,
                            maxLines = 3,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
            if (qIdx < questions.lastIndex) {
                HorizontalDivider(color = SgColors.Border)
            }
        }

        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Button(
                onClick = { builtAnswers?.let(onSubmit) },
                enabled = builtAnswers != null && !busy,
            ) {
                Text("Submit")
            }
            if (builtAnswers == null && !busy) {
                Text(
                    text = when {
                        otherTooLong -> "The \"Other\" text is longer than 2 KiB"
                        unansweredCount == 1 && questions.size == 1 -> "Pick an answer"
                        else -> "$unansweredCount of ${questions.size} unanswered"
                    },
                    style = MaterialTheme.typography.bodySmall,
                    color = SgColors.TextSecondary,
                )
            }
        }
    }
}

@Composable
private fun ChatComposer(
    producer: ProducerState,
    session: Session,
    canControl: Boolean,
    why: String?,
    working: Boolean,
    lastCmd: CmdState?,
    attachments: List<Attachment>,
    onSendPrompt: (String) -> Boolean,
    onInterrupt: () -> Unit,
    onAttachUris: (List<Uri>, Boolean) -> Unit,
    onAttachLongText: (ByteArray) -> Unit,
    onRemoveAttachment: (String) -> Unit,
    onRetryAttachment: (String) -> Unit,
) {
    val clipboard = LocalClipboardManager.current
    val haptic = LocalHapticFeedback.current
    var draft by remember(session.id) { mutableStateOf("") }
    var dismissedForDraft by remember(session.id) { mutableStateOf<String?>(null) }
    var showAttachMenu by remember { mutableStateOf(false) }

    val photoPicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.PickMultipleVisualMedia(10),
    ) { uris ->
        if (uris.isNotEmpty()) onAttachUris(uris, true)
    }
    val filePicker = rememberLauncherForActivityResult(
        contract = ActivityResultContracts.OpenMultipleDocuments(),
    ) { uris ->
        if (uris.isNotEmpty()) onAttachUris(uris, false)
    }

    val resumable = producer.resumable?.get(session.id)
    val baseCommands = producer.commands?.get(session.id).orEmpty()
    val commands = remember(baseCommands, resumable, session.agent) {
        withModel(withResume(baseCommands, resumable), session.agent)
    }
    val resumeCmdName = remember { resumeCommand().name }
    val modelCmdName = remember { modelCommand().name }

    val hasResume = commands.any { it.name == resumeCmdName }
    val rq = if (hasResume) resumeQuery(draft) else null
    val resumeOpen = canControl && rq != null && dismissedForDraft != draft

    val modelCmd = commands.firstOrNull { it.name == modelCmdName }
    val mq = if (modelCmd != null) modelQuery(draft) else null
    val modelOpen = canControl && !resumeOpen && mq != null && dismissedForDraft != draft

    val sq = slashQuery(draft)
    val slashMatches = remember(commands, sq) { sq?.let { filterCommands(commands, it) }.orEmpty() }
    val slashOpen = canControl && !resumeOpen && !modelOpen && slashMatches.isNotEmpty() && dismissedForDraft != draft

    val attachOn = producer.uploads && producer.control && session.parentId == null
    val hasText = draft.trim().isNotEmpty()
    val sending = lastCmd?.state == CmdPhase.PENDING && lastCmd.action == CmdAction.PROMPT
    val canSend = canControl && (hasText || attachments.isNotEmpty()) && attachmentsReady(attachments)

    fun submit() {
        val trimmed = draft.trim()
        if (attachments.isEmpty()) {
            if (trimmed == "/$resumeCmdName" && hasResume) return
            if (trimmed == "/$modelCmdName" && modelCmd != null) return
        }
        if (onSendPrompt(draft)) {
            draft = ""
            dismissedForDraft = null
        }
    }

    Surface(
        color = SgColors.Surface,
        tonalElevation = 3.dp,
        modifier = Modifier
            .fillMaxWidth()
            .navigationBarsPadding(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            HorizontalDivider(color = SgColors.Border)

            if (slashOpen) {
                SlashCommandMenu(
                    items = slashMatches,
                    onPick = { cmd ->
                        val opensSecondLevel = cmd.name == resumeCmdName || cmd.name == modelCmdName
                        var next = pickCommand(draft, cmd)
                        if (opensSecondLevel && !next.any { it.isWhitespace() }) next += " "
                        draft = next
                        dismissedForDraft = if (opensSecondLevel) null else next
                    },
                )
            } else if (resumeOpen) {
                ResumeCommandMenu(
                    items = filterResumable(resumable.orEmpty(), rq.orEmpty()),
                    total = resumable?.size ?: 0,
                    query = rq.orEmpty(),
                    onPick = { r ->
                        if (onSendPrompt(resumePrompt(r))) {
                            draft = ""
                            dismissedForDraft = null
                        }
                    },
                )
            } else if (modelOpen) {
                ModelCommandMenu(
                    items = filterModels(modelChoices(modelCmd), mq.orEmpty()),
                    currentModel = session.model,
                    onPick = { name ->
                        if (onSendPrompt("/model $name")) {
                            draft = ""
                            dismissedForDraft = null
                        }
                    },
                )
            }

            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 8.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (why != null) {
                    Text(why, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                }
                if (lastCmd?.state == CmdPhase.ERROR) {
                    InlineStatusLine("Command failed: ${cmdErrorText(lastCmd.error)}", isError = true)
                }
                if (attachments.isNotEmpty()) {
                    LazyRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        items(items = attachments, key = { it.id }) { att ->
                            AttachmentChip(
                                attachment = att,
                                onRemove = { onRemoveAttachment(att.id) },
                                onRetry = { onRetryAttachment(att.id) },
                            )
                        }
                    }
                }

                Surface(
                    color = SgColors.SurfaceElevated,
                    shape = RoundedCornerShape(24.dp),
                    border = BorderStroke(1.dp, SgColors.Border),
                    modifier = Modifier.fillMaxWidth(),
                ) {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .padding(horizontal = 6.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.Bottom,
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        if (attachOn) {
                            Box {
                                Surface(
                                    color = SgColors.SurfaceHighlight,
                                    shape = CircleShape,
                                    modifier = Modifier
                                        .size(34.dp)
                                        .clickable(enabled = canControl) { showAttachMenu = true },
                                ) {
                                    Box(contentAlignment = Alignment.Center) {
                                        Icon(Icons.Default.Add, contentDescription = "Attach", tint = SgColors.TextSecondary, modifier = Modifier.size(20.dp))
                                    }
                                }
                                DropdownMenu(expanded = showAttachMenu, onDismissRequest = { showAttachMenu = false }) {
                                    DropdownMenuItem(
                                        text = { Text("Photos") },
                                        leadingIcon = { Icon(Icons.Default.PhotoLibrary, contentDescription = null) },
                                        onClick = {
                                            showAttachMenu = false
                                            photoPicker.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("Files") },
                                        leadingIcon = { Icon(Icons.Default.AttachFile, contentDescription = null) },
                                        onClick = {
                                            showAttachMenu = false
                                            filePicker.launch(arrayOf("*/*"))
                                        },
                                    )
                                    DropdownMenuItem(
                                        text = { Text("Paste from clipboard") },
                                        leadingIcon = { Icon(Icons.Default.ContentPaste, contentDescription = null) },
                                        onClick = {
                                            showAttachMenu = false
                                            val clipText = clipboard.getText()?.text
                                            if (!clipText.isNullOrEmpty()) {
                                                when (val p = pastedText(clipText)) {
                                                    is PastedText.Insert -> draft += p.text
                                                    is PastedText.Attach -> onAttachLongText(p.data)
                                                }
                                            }
                                        },
                                    )
                                }
                            }
                        }

                        Box(
                            modifier = Modifier
                                .weight(1f)
                                .padding(start = if (attachOn) 2.dp else 10.dp, end = 2.dp, top = 7.dp, bottom = 7.dp),
                            contentAlignment = Alignment.CenterStart,
                        ) {
                            if (draft.isEmpty()) {
                                Text(
                                    text = if (canControl) "Message ${agentLabel(session.agent)}…" else "Sending is disabled",
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = SgColors.TextSecondary,
                                    maxLines = 1,
                                    overflow = TextOverflow.Ellipsis,
                                )
                            }
                            BasicTextField(
                                value = draft,
                                onValueChange = { draft = it },
                                enabled = canControl,
                                maxLines = 5,
                                textStyle = MaterialTheme.typography.bodyLarge.copy(color = SgColors.TextPrimary),
                                cursorBrush = SolidColor(SgColors.Accent),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }

                        if (working && !hasText && attachments.isEmpty() && !sending) {
                            Surface(
                                color = if (canControl) SgColors.Error else SgColors.SurfaceHighlight,
                                shape = CircleShape,
                                modifier = Modifier
                                    .size(34.dp)
                                    .clickable(enabled = canControl) {
                                        haptic.performHapticFeedback(HapticFeedbackType.LongPress)
                                        onInterrupt()
                                    },
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    Icon(Icons.Default.Stop, contentDescription = "Stop", tint = Color.White, modifier = Modifier.size(18.dp))
                                }
                            }
                        } else {
                            Surface(
                                color = if (canSend) SgColors.Accent else SgColors.SurfaceHighlight,
                                shape = CircleShape,
                                modifier = Modifier
                                    .size(34.dp)
                                    .clickable(enabled = canSend && !sending, onClick = ::submit),
                            ) {
                                Box(contentAlignment = Alignment.Center) {
                                    if (sending) {
                                        CircularProgressIndicator(modifier = Modifier.size(16.dp), strokeWidth = 2.dp, color = Color.White)
                                    } else {
                                        Icon(
                                            imageVector = Icons.AutoMirrored.Filled.Send,
                                            contentDescription = "Send",
                                            tint = if (canSend) Color(0xFF0A192F) else SgColors.TextSecondary,
                                            modifier = Modifier.size(17.dp),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun AttachmentChip(
    attachment: Attachment,
    onRemove: () -> Unit,
    onRetry: () -> Unit,
) {
    val st = attachment.state
    val isFailed = st is UploadState.Failed
    Surface(
        color = if (isFailed) SgColors.Error.copy(alpha = 0.14f) else SgColors.SurfaceElevated,
        shape = RoundedCornerShape(10.dp),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            when (st) {
                UploadState.Queued, is UploadState.Uploading -> {
                    CircularProgressIndicator(modifier = Modifier.size(14.dp), strokeWidth = 2.dp, color = SgColors.Accent)
                }
                is UploadState.Uploaded -> {
                    Icon(Icons.Default.CheckCircle, contentDescription = null, tint = SgColors.Done, modifier = Modifier.size(14.dp))
                }
                is UploadState.Failed -> {
                    Icon(Icons.Default.Error, contentDescription = null, tint = SgColors.Error, modifier = Modifier.size(14.dp))
                }
            }
            Column {
                Text(attachment.name, style = MaterialTheme.typography.labelMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (st is UploadState.Failed) {
                    Text(st.message, style = MaterialTheme.typography.labelSmall, color = SgColors.Error, maxLines = 1)
                }
            }
            if (st is UploadState.Failed && st.retry) {
                IconButton(onClick = onRetry, modifier = Modifier.size(22.dp)) {
                    Icon(Icons.Default.Refresh, contentDescription = "Retry", tint = SgColors.Accent, modifier = Modifier.size(14.dp))
                }
            }
            IconButton(onClick = onRemove, modifier = Modifier.size(22.dp)) {
                Icon(Icons.Default.Close, contentDescription = "Remove", tint = SgColors.TextSecondary, modifier = Modifier.size(14.dp))
            }
        }
    }
}

@Composable
private fun SlashCommandMenu(
    items: List<SlashCommand>,
    onPick: (SlashCommand) -> Unit,
) {
    LazyColumn(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 220.dp)
            .background(SgColors.SurfaceElevated),
    ) {
        items(items = items, key = { it.name }) { cmd ->
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .clickable { onPick(cmd) }
                    .padding(horizontal = 14.dp, vertical = 9.dp),
                verticalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Text("/${cmd.name}", fontFamily = MonoFontFamily, fontWeight = FontWeight.SemiBold, style = MaterialTheme.typography.bodyMedium)
                    if (!cmd.args.isNullOrBlank()) {
                        Text(cmd.args!!, fontFamily = MonoFontFamily, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                    }
                    Spacer(modifier = Modifier.weight(1f))
                    Text(sourceLabel(cmd.source), style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
                }
                if (!cmd.description.isNullOrBlank()) {
                    Text(cmd.description!!, style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary, maxLines = 2)
                }
            }
            HorizontalDivider(color = SgColors.Border)
        }
    }
}

@Composable
private fun ResumeCommandMenu(
    items: List<Resumable>,
    total: Int,
    query: String,
    onPick: (Resumable) -> Unit,
) {
    val nowMs = System.currentTimeMillis().toDouble()
    val tzOffset = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 1000
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 260.dp)
            .background(SgColors.SurfaceElevated),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text("/resume", fontFamily = MonoFontFamily, fontWeight = FontWeight.SemiBold)
            Text("Earlier sessions in this project", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
        }
        HorizontalDivider(color = SgColors.Border)
        if (total == 0) {
            Text("No earlier sessions in this project", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary, modifier = Modifier.padding(14.dp))
        } else if (items.isEmpty()) {
            Text("No earlier session matches \"$query\"", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary, modifier = Modifier.padding(14.dp))
        } else {
            LazyColumn {
                items(items = items, key = { it.id }) { r ->
                    Column(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onPick(r) }
                            .padding(horizontal = 14.dp, vertical = 9.dp),
                        verticalArrangement = Arrangement.spacedBy(2.dp),
                    ) {
                        Text(r.title.ifBlank { r.id }, style = MaterialTheme.typography.bodyMedium, maxLines = 2, overflow = TextOverflow.Ellipsis)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Text(relativeTime(r.updatedAt, nowMs, tzOffset), style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                            r.prompts?.let { n ->
                                Text("$n ${if (n == 1) "prompt" else "prompts"}", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                            }
                        }
                    }
                    HorizontalDivider(color = SgColors.Border)
                }
            }
        }
    }
}

@Composable
private fun ModelCommandMenu(
    items: List<String>,
    currentModel: String?,
    onPick: (String) -> Unit,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(max = 260.dp)
            .background(SgColors.SurfaceElevated),
    ) {
        Column(modifier = Modifier.padding(horizontal = 14.dp, vertical = 8.dp)) {
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text("/model", fontFamily = MonoFontFamily, fontWeight = FontWeight.SemiBold)
                if (!currentModel.isNullOrBlank()) {
                    Text("now $currentModel", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary)
                }
            }
            Text("Also becomes the default for new sessions", style = MaterialTheme.typography.labelSmall, color = SgColors.TextSecondary)
        }
        HorizontalDivider(color = SgColors.Border)
        if (items.isEmpty()) {
            Text("No model matches; Send passes the name as typed", style = MaterialTheme.typography.bodySmall, color = SgColors.TextSecondary, modifier = Modifier.padding(14.dp))
        } else {
            LazyColumn {
                items(items = items, key = { it }) { name ->
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clickable { onPick(name) }
                            .padding(horizontal = 14.dp, vertical = 10.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(name, fontFamily = MonoFontFamily, style = MaterialTheme.typography.bodyMedium, modifier = Modifier.weight(1f))
                        if (modelMatches(name, currentModel)) {
                            Icon(Icons.Default.Check, contentDescription = "Current", tint = SgColors.Accent, modifier = Modifier.size(18.dp))
                        }
                    }
                    HorizontalDivider(color = SgColors.Border)
                }
            }
        }
    }
}

private fun formatClockTime(tsMs: Double): String {
    val fmt = SimpleDateFormat("HH:mm", Locale.getDefault())
    return fmt.format(Date(tsMs.toLong()))
}
