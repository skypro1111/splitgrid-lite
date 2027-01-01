package dev.splitgrid.remote.ui.screens

import android.content.Intent
import android.graphics.BitmapFactory
import android.net.Uri
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.ChevronLeft
import androidx.compose.material.icons.filled.ChevronRight
import androidx.compose.material.icons.filled.Keyboard
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.filled.Refresh
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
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
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.state.AppUiState
import dev.splitgrid.remote.state.AppViewModel
import dev.splitgrid.remote.ui.theme.MonoFontFamily
import dev.splitgrid.remote.ui.theme.SgColors
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.withContext
import uniffi.sg_remote_core.BrowserAction
import uniffi.sg_remote_core.BrowserFrame
import uniffi.sg_remote_core.ConnStatus
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun BrowserScreen(
    producerId: String,
    paneId: String,
    uiState: AppUiState,
    viewModel: AppViewModel,
    onBack: () -> Unit,
) {
    val context = LocalContext.current
    val clipboard = LocalClipboardManager.current
    val focusManager = LocalFocusManager.current
    val config = LocalConfiguration.current
    val density = LocalDensity.current

    val producer = uiState.producers[producerId]
    val pane = remember(uiState.stateVersion, producerId, paneId) {
        viewModel.browserPane(producerId, paneId)
    }
    val canControl = producer?.online == true && producer.control

    var frame by remember(producerId, paneId) { mutableStateOf<BrowserFrame?>(null) }
    var bitmap by remember(producerId, paneId) { mutableStateOf<ImageBitmap?>(null) }
    var urlText by remember(producerId, paneId) { mutableStateOf(pane?.url.orEmpty()) }
    var urlFocused by remember { mutableStateOf(false) }
    var showKeyboardBar by remember { mutableStateOf(false) }
    var typeText by remember { mutableStateOf("") }
    var showMenu by remember { mutableStateOf(false) }
    var showCloseConfirm by remember { mutableStateOf(false) }

    var scale by remember { mutableFloatStateOf(1f) }
    var panOffset by remember { mutableStateOf(Offset.Zero) }
    var viewportSize by remember { mutableStateOf(IntSize.Zero) }
    var tapMarker by remember { mutableStateOf<Offset?>(null) }

    val desiredMaxWidth = remember(config.screenWidthDp, density.density) {
        (config.screenWidthDp * min(density.density, 2f)).toInt().coerceIn(640, 1200)
    }

    // Collect live mirrored frames and decode JPEG/PNG off the main thread.
    LaunchedEffect(producerId, paneId) {
        viewModel.browserFrameEvents.collect { incoming ->
            if (incoming.producerId == producerId && incoming.paneId == paneId) {
                frame = incoming
                if (!urlFocused && incoming.url.isNotBlank()) {
                    urlText = incoming.url
                }
                val decoded = withContext(Dispatchers.Default) {
                    BitmapFactory.decodeByteArray(incoming.data, 0, incoming.data.size)?.asImageBitmap()
                }
                if (decoded != null) {
                    bitmap = decoded
                }
            }
        }
    }

    // Clear tap ripple marker briefly after each click.
    LaunchedEffect(tapMarker) {
        if (tapMarker != null) {
            delay(360L)
            tapMarker = null
        }
    }

    // Open & close mirror stream cleanly.
    DisposableEffect(producerId, paneId, desiredMaxWidth) {
        viewModel.openBrowserMirror(producerId, paneId, desiredMaxWidth)
        onDispose {
            viewModel.closeBrowserMirror(producerId, paneId)
        }
    }

    // Re-open stream whenever the WebSocket reconnects or the window returns online.
    LaunchedEffect(uiState.connStatus, producer?.online, desiredMaxWidth) {
        if (uiState.connStatus == ConnStatus.OPEN && producer?.online == true) {
            viewModel.openBrowserMirror(producerId, paneId, desiredMaxWidth)
        }
    }

    val currentUrl = frame?.url?.takeIf { it.isNotBlank() } ?: pane?.url.orEmpty()
    val currentTitle = frame?.title?.takeIf { it.isNotBlank() }
        ?: pane?.title?.takeIf { it.isNotBlank() }
        ?: cleanHost(currentUrl)
        ?: "Browser"
    val isLoading = frame?.loading ?: pane?.loading ?: false
    val canBack = frame?.canBack ?: pane?.canBack ?: false
    val canForward = frame?.canForward ?: pane?.canForward ?: false

    LaunchedEffect(pane?.url) {
        if (!urlFocused && frame == null && !pane?.url.isNullOrBlank()) {
            urlText = pane!!.url
        }
    }

    fun send(action: BrowserAction) {
        if (!canControl) return
        viewModel.sendBrowserAction(producerId, paneId, action)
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
                            if (isLoading) {
                                CircularProgressIndicator(
                                    modifier = Modifier.size(12.dp),
                                    strokeWidth = 1.8.dp,
                                    color = SgColors.Accent,
                                )
                            }
                            Text(
                                text = currentTitle,
                                style = MaterialTheme.typography.titleMedium,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                        val host = cleanHost(currentUrl)
                        if (!host.isNullOrBlank()) {
                            Text(
                                text = host,
                                style = MaterialTheme.typography.bodySmall,
                                fontFamily = MonoFontFamily,
                                color = SgColors.TextSecondary,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                },
                actions = {
                    if (canControl) {
                        IconButton(onClick = { showKeyboardBar = !showKeyboardBar }) {
                            Icon(
                                imageVector = Icons.Default.Keyboard,
                                contentDescription = if (showKeyboardBar) "Hide keyboard bar" else "Type into page",
                                tint = if (showKeyboardBar) SgColors.Accent else SgColors.TextPrimary,
                            )
                        }
                    }
                    Box {
                        IconButton(onClick = { showMenu = true }) {
                            Icon(Icons.Default.MoreVert, contentDescription = "Browser actions")
                        }
                        DropdownMenu(expanded = showMenu, onDismissRequest = { showMenu = false }) {
                            if (currentUrl.startsWith("http://") || currentUrl.startsWith("https://")) {
                                DropdownMenuItem(
                                    text = { Text("Open in browser") },
                                    onClick = {
                                        showMenu = false
                                        runCatching {
                                            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(currentUrl)))
                                        }
                                    },
                                )
                                DropdownMenuItem(
                                    text = { Text("Copy URL") },
                                    onClick = {
                                        showMenu = false
                                        clipboard.setText(AnnotatedString(currentUrl))
                                    },
                                )
                            }
                            if (scale > 1.01f) {
                                DropdownMenuItem(
                                    text = { Text("Reset zoom") },
                                    onClick = {
                                        showMenu = false
                                        scale = 1f
                                        panOffset = Offset.Zero
                                    },
                                )
                            }
                            if (canControl) {
                                DropdownMenuItem(
                                    text = { Text("Reload") },
                                    onClick = {
                                        showMenu = false
                                        send(BrowserAction.Reload)
                                    },
                                )
                                HorizontalDivider(color = SgColors.Border)
                                DropdownMenuItem(
                                    text = { Text("Close browser pane", color = SgColors.Error) },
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
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .navigationBarsPadding(),
        ) {
            if (producer?.online == false) {
                StatusStrip("Window offline — browser preview paused.")
            } else if (producer != null && !producer.browser) {
                StatusStrip("Update SplitGrid Lite to stream browser panes.")
            } else if (!canControl) {
                StatusStrip("Control is off in SplitGrid Lite — view only.")
            }

            // Address & navigation bar
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .background(SgColors.Background)
                    .padding(horizontal = 6.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(2.dp),
            ) {
                IconButton(
                    onClick = { send(BrowserAction.Back) },
                    enabled = canControl && canBack,
                    modifier = Modifier.size(36.dp),
                ) {
                    Icon(Icons.Default.ChevronLeft, contentDescription = "Back")
                }
                IconButton(
                    onClick = { send(BrowserAction.Forward) },
                    enabled = canControl && canForward,
                    modifier = Modifier.size(36.dp),
                ) {
                    Icon(Icons.Default.ChevronRight, contentDescription = "Forward")
                }
                Surface(
                    color = SgColors.Surface,
                    shape = RoundedCornerShape(8.dp),
                    modifier = Modifier
                        .weight(1f)
                        .height(34.dp),
                ) {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(horizontal = 10.dp),
                        contentAlignment = Alignment.CenterStart,
                    ) {
                        BasicTextField(
                            value = urlText,
                            onValueChange = { urlText = it },
                            enabled = canControl,
                            singleLine = true,
                            textStyle = TextStyle(
                                color = SgColors.TextPrimary,
                                fontFamily = MonoFontFamily,
                                fontSize = 12.sp,
                            ),
                            cursorBrush = SolidColor(SgColors.Accent),
                            keyboardOptions = KeyboardOptions(
                                keyboardType = KeyboardType.Uri,
                                imeAction = ImeAction.Go,
                                autoCorrectEnabled = false,
                            ),
                            keyboardActions = KeyboardActions(
                                onGo = {
                                    val target = urlText.trim()
                                    focusManager.clearFocus()
                                    if (target.isNotEmpty()) {
                                        send(BrowserAction.Navigate(target))
                                    }
                                },
                            ),
                            modifier = Modifier
                                .fillMaxWidth()
                                .onFocusChanged { urlFocused = it.isFocused },
                        )
                    }
                }
                IconButton(
                    onClick = { send(BrowserAction.Reload) },
                    enabled = canControl,
                    modifier = Modifier.size(36.dp),
                ) {
                    Icon(Icons.Default.Refresh, contentDescription = "Reload", modifier = Modifier.size(18.dp))
                }
            }

            HorizontalDivider(color = SgColors.Border)

            // Live mirrored canvas
            Box(
                modifier = Modifier
                    .weight(1f)
                    .fillMaxWidth()
                    .background(Color.Black)
                    .clipToBounds()
                    .onSizeChanged { viewportSize = it }
                    .pointerInput(bitmap, canControl) {
                        awaitEachGesture {
                            val down = awaitFirstDown(requireUnconsumed = false)
                            val startPos = down.position
                            var prevPos = startPos
                            var moved = false
                            var pinchUsed = false
                            var pendingDx = 0.0
                            var pendingDy = 0.0
                            var lastScrollMs = 0L

                            while (true) {
                                val event = awaitPointerEvent()
                                val pressed = event.changes.filter { it.pressed }
                                if (pressed.isEmpty()) break

                                if (pressed.size >= 2) {
                                    pinchUsed = true
                                    moved = true
                                    val zoom = event.calculateZoom()
                                    val pan = event.calculatePan()
                                    val nextScale = (scale * zoom).coerceIn(1f, 4f)
                                    scale = nextScale
                                    val img = bitmap
                                    if (nextScale <= 1.01f || img == null) {
                                        panOffset = Offset.Zero
                                    } else {
                                        val rect = fittedImageRect(
                                            img.width.toFloat(),
                                            img.height.toFloat(),
                                            viewportSize.width.toFloat(),
                                            viewportSize.height.toFloat(),
                                        )
                                        panOffset = clampPan(
                                            panOffset + pan,
                                            rect,
                                            viewportSize.width.toFloat(),
                                            viewportSize.height.toFloat(),
                                            nextScale,
                                        )
                                    }
                                    event.changes.forEach { it.consume() }
                                } else {
                                    val cur = pressed[0].position
                                    val delta = cur - prevPos
                                    prevPos = cur
                                    if (!moved && hypot((cur.x - startPos.x).toDouble(), (cur.y - startPos.y).toDouble()) > 10.0) {
                                        moved = true
                                    }
                                    if (moved && !pinchUsed) {
                                        val img = bitmap
                                        if (scale > 1.01f && img != null) {
                                            val rect = fittedImageRect(
                                                img.width.toFloat(),
                                                img.height.toFloat(),
                                                viewportSize.width.toFloat(),
                                                viewportSize.height.toFloat(),
                                            )
                                            panOffset = clampPan(
                                                panOffset + delta,
                                                rect,
                                                viewportSize.width.toFloat(),
                                                viewportSize.height.toFloat(),
                                                scale,
                                            )
                                        } else if (canControl) {
                                            pendingDx += (-delta.x).toDouble() * 1.4
                                            pendingDy += (-delta.y).toDouble() * 1.4
                                            val now = System.currentTimeMillis()
                                            if (now - lastScrollMs >= 80L && (abs(pendingDx) >= 1.0 || abs(pendingDy) >= 1.0)) {
                                                val imgNow = bitmap
                                                val norm = if (imgNow != null) {
                                                    normalizedPoint(
                                                        startPos,
                                                        imgNow.width.toFloat(),
                                                        imgNow.height.toFloat(),
                                                        viewportSize.width.toFloat(),
                                                        viewportSize.height.toFloat(),
                                                        scale,
                                                        panOffset,
                                                    )
                                                } else null
                                                send(
                                                    BrowserAction.Scroll(
                                                        x = norm?.first ?: 0.5,
                                                        y = norm?.second ?: 0.5,
                                                        dx = pendingDx,
                                                        dy = pendingDy,
                                                    ),
                                                )
                                                pendingDx = 0.0
                                                pendingDy = 0.0
                                                lastScrollMs = now
                                            }
                                        }
                                        pressed[0].consume()
                                    }
                                }
                            }

                            if (!moved && !pinchUsed) {
                                focusManager.clearFocus()
                                val img = bitmap
                                if (canControl && img != null) {
                                    val norm = normalizedPoint(
                                        startPos,
                                        img.width.toFloat(),
                                        img.height.toFloat(),
                                        viewportSize.width.toFloat(),
                                        viewportSize.height.toFloat(),
                                        scale,
                                        panOffset,
                                    )
                                    if (norm != null) {
                                        send(BrowserAction.Click(x = norm.first, y = norm.second))
                                        tapMarker = startPos
                                    }
                                }
                            } else if (scale <= 1.01f && canControl && (abs(pendingDx) >= 1.0 || abs(pendingDy) >= 1.0)) {
                                val img = bitmap
                                val norm = if (img != null) {
                                    normalizedPoint(
                                        startPos,
                                        img.width.toFloat(),
                                        img.height.toFloat(),
                                        viewportSize.width.toFloat(),
                                        viewportSize.height.toFloat(),
                                        scale,
                                        panOffset,
                                    )
                                } else null
                                send(
                                    BrowserAction.Scroll(
                                        x = norm?.first ?: 0.5,
                                        y = norm?.second ?: 0.5,
                                        dx = pendingDx,
                                        dy = pendingDy,
                                    ),
                                )
                            }
                        }
                    },
                contentAlignment = Alignment.Center,
            ) {
                val img = bitmap
                if (img != null) {
                    Image(
                        bitmap = img,
                        contentDescription = currentTitle,
                        contentScale = ContentScale.Fit,
                        modifier = Modifier
                            .fillMaxSize()
                            .graphicsLayer(
                                scaleX = scale,
                                scaleY = scale,
                                translationX = panOffset.x,
                                translationY = panOffset.y,
                            ),
                    )
                    val marker = tapMarker
                    if (marker != null) {
                        Canvas(modifier = Modifier.fillMaxSize()) {
                            drawCircle(
                                color = SgColors.Accent.copy(alpha = 0.25f),
                                radius = 14.dp.toPx(),
                                center = marker,
                            )
                            drawCircle(
                                color = SgColors.Accent,
                                radius = 14.dp.toPx(),
                                center = marker,
                                style = Stroke(width = 2.dp.toPx()),
                            )
                        }
                    }
                    if (scale > 1.01f) {
                        Surface(
                            color = SgColors.Surface.copy(alpha = 0.88f),
                            shape = CircleShape,
                            modifier = Modifier
                                .align(Alignment.TopEnd)
                                .padding(10.dp)
                                .clickable {
                                    scale = 1f
                                    panOffset = Offset.Zero
                                },
                        ) {
                            Text(
                                text = "${"%.1f".format(scale)}× · Reset",
                                style = MaterialTheme.typography.labelSmall,
                                color = SgColors.TextPrimary,
                                modifier = Modifier.padding(horizontal = 10.dp, vertical = 5.dp),
                            )
                        }
                    }
                } else {
                    Column(
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(12.dp),
                    ) {
                        CircularProgressIndicator(color = SgColors.Accent)
                        Text(
                            text = if (producer?.online == false) "Window offline" else "Waiting for browser frame…",
                            style = MaterialTheme.typography.bodyMedium,
                            color = SgColors.TextSecondary,
                        )
                    }
                }
            }

            if (showKeyboardBar && canControl) {
                HorizontalDivider(color = SgColors.Border)
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .background(SgColors.Background)
                        .padding(horizontal = 10.dp, vertical = 8.dp),
                    verticalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Surface(
                            color = SgColors.Surface,
                            shape = RoundedCornerShape(8.dp),
                            modifier = Modifier
                                .weight(1f)
                                .height(38.dp),
                        ) {
                            Box(
                                modifier = Modifier
                                    .fillMaxSize()
                                    .padding(horizontal = 10.dp),
                                contentAlignment = Alignment.CenterStart,
                            ) {
                                if (typeText.isEmpty()) {
                                    Text(
                                        text = "Type into focused field…",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = SgColors.TextSecondary,
                                    )
                                }
                                BasicTextField(
                                    value = typeText,
                                    onValueChange = { typeText = it },
                                    singleLine = true,
                                    textStyle = TextStyle(
                                        color = SgColors.TextPrimary,
                                        fontSize = 14.sp,
                                    ),
                                    cursorBrush = SolidColor(SgColors.Accent),
                                    keyboardOptions = KeyboardOptions(
                                        imeAction = ImeAction.Send,
                                        autoCorrectEnabled = false,
                                    ),
                                    keyboardActions = KeyboardActions(
                                        onSend = {
                                            if (typeText.isNotEmpty()) {
                                                val t = typeText
                                                typeText = ""
                                                send(BrowserAction.Type(t))
                                            }
                                        },
                                    ),
                                    modifier = Modifier.fillMaxWidth(),
                                )
                            }
                        }
                        Button(
                            onClick = {
                                if (typeText.isNotEmpty()) {
                                    val t = typeText
                                    typeText = ""
                                    send(BrowserAction.Type(t))
                                }
                            },
                            enabled = typeText.isNotEmpty(),
                            contentPadding = PaddingValues(horizontal = 14.dp, vertical = 6.dp),
                        ) {
                            Text("Send")
                        }
                    }

                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .horizontalScroll(rememberScrollState()),
                        horizontalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        val quickKeys = listOf(
                            "Return" to "Enter",
                            "⌫" to "Backspace",
                            "Tab" to "Tab",
                            "Esc" to "Escape",
                            "↑" to "ArrowUp",
                            "↓" to "ArrowDown",
                            "Space" to " ",
                        )
                        quickKeys.forEach { (label, keyName) ->
                            OutlinedButton(
                                onClick = { send(BrowserAction.Key(keyName)) },
                                contentPadding = PaddingValues(horizontal = 10.dp, vertical = 2.dp),
                                modifier = Modifier.height(30.dp),
                            ) {
                                Text(label, style = MaterialTheme.typography.labelSmall)
                            }
                        }
                    }
                }
            }
        }
    }

    if (showCloseConfirm) {
        AlertDialog(
            onDismissRequest = { showCloseConfirm = false },
            containerColor = SgColors.Surface,
            title = { Text("Close $currentTitle?") },
            text = { Text("The browser pane closes in SplitGrid Lite.") },
            confirmButton = {
                TextButton(
                    onClick = {
                        showCloseConfirm = false
                        viewModel.closePane(producerId, paneId)
                        onBack()
                    },
                ) {
                    Text("Close browser pane", color = SgColors.Error)
                }
            },
            dismissButton = {
                TextButton(onClick = { showCloseConfirm = false }) { Text("Cancel") }
            },
        )
    }
}

@Composable
private fun StatusStrip(text: String) {
    Surface(
        color = SgColors.Surface,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Text(
            text = text,
            style = MaterialTheme.typography.bodySmall,
            color = SgColors.TextSecondary,
            modifier = Modifier.padding(horizontal = 12.dp, vertical = 6.dp),
        )
    }
}

private fun fittedImageRect(imgW: Float, imgH: Float, vpW: Float, vpH: Float): Rect {
    if (imgW <= 0f || imgH <= 0f || vpW <= 0f || vpH <= 0f) {
        return Rect(Offset.Zero, Size(vpW, vpH))
    }
    val ratio = min(vpW / imgW, vpH / imgH)
    val w = imgW * ratio
    val h = imgH * ratio
    val left = (vpW - w) / 2f
    val top = (vpH - h) / 2f
    return Rect(left, top, left + w, top + h)
}

private fun normalizedPoint(
    touch: Offset,
    imgW: Float,
    imgH: Float,
    vpW: Float,
    vpH: Float,
    scale: Float,
    pan: Offset,
): Pair<Double, Double>? {
    val rect = fittedImageRect(imgW, imgH, vpW, vpH)
    if (rect.width <= 0f || rect.height <= 0f) return null
    val cx = vpW / 2f
    val cy = vpH / 2f
    val unshiftedX = (touch.x - pan.x - cx) / scale + cx
    val unshiftedY = (touch.y - pan.y - cy) / scale + cy
    val nx = ((unshiftedX - rect.left) / rect.width).toDouble()
    val ny = ((unshiftedY - rect.top) / rect.height).toDouble()
    if (nx < 0.0 || nx > 1.0 || ny < 0.0 || ny > 1.0) return null
    return nx to ny
}

private fun clampPan(raw: Offset, rect: Rect, vpW: Float, vpH: Float, scale: Float): Offset {
    val maxX = max(0f, (rect.width * scale - vpW) / 2f)
    val maxY = max(0f, (rect.height * scale - vpH) / 2f)
    return Offset(
        x = raw.x.coerceIn(-maxX, maxX),
        y = raw.y.coerceIn(-maxY, maxY),
    )
}

private fun cleanHost(raw: String): String? {
    val trimmed = raw.trim()
    if (trimmed.isEmpty()) return null
    return runCatching {
        val u = Uri.parse(trimmed)
        val host = u.host
        if (!host.isNullOrBlank()) {
            if (u.port > 0) "$host:${u.port}" else host
        } else {
            trimmed
        }
    }.getOrDefault(trimmed)
}
