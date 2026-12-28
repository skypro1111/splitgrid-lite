package dev.splitgrid.remote.ui.terminal

import android.graphics.Paint
import android.graphics.Typeface
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.key.isCtrlPressed
import androidx.compose.ui.input.key.key
import androidx.compose.ui.input.key.onPreviewKeyEvent
import androidx.compose.ui.input.key.type
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.TextRange
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.TextFieldValue
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.splitgrid.remote.ui.theme.SgColors
import kotlin.math.ceil
import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/**
 * Interactive Compose Canvas renderer for [VtTerminalEmulator] with soft-keyboard & hardware-key
 * input bridging, vertical scrollback drag, optional horizontal scrolling (Mac width mode),
 * and automatic cols/rows viewport sizing.
 */
@Composable
fun TerminalCanvas(
    snapshot: VtTerminalEmulator.ScreenSnapshot,
    fontSizeSp: Float,
    interactive: Boolean,
    ctrlArmed: Boolean,
    macWidthCols: Int?,
    onCtrlConsumed: () -> Unit,
    onSendBytes: (ByteArray) -> Unit,
    onSpecialKey: (TerminalKey) -> Unit,
    onGridSizeChanged: (cols: Int, rows: Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val density = LocalDensity.current
    val fontSizePx = with(density) { fontSizeSp.sp.toPx() }
    val focusRequester = remember { FocusRequester() }

    val basePaint = remember(fontSizePx) {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.MONOSPACE
            textSize = fontSizePx
        }
    }
    val boldPaint = remember(fontSizePx) {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD)
            textSize = fontSizePx
        }
    }
    val italicPaint = remember(fontSizePx) {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.ITALIC)
            textSize = fontSizePx
        }
    }
    val boldItalicPaint = remember(fontSizePx) {
        Paint(Paint.ANTI_ALIAS_FLAG).apply {
            typeface = Typeface.create(Typeface.MONOSPACE, Typeface.BOLD_ITALIC)
            textSize = fontSizePx
        }
    }

    val cellWidth = remember(basePaint) { max(4f, basePaint.measureText("M")) }
    val fontMetrics = remember(basePaint) { basePaint.fontMetrics }
    val cellHeight = remember(fontMetrics) { max(8f, ceil(fontMetrics.descent - fontMetrics.ascent + fontMetrics.leading)) }
    val baselineOffset = remember(fontMetrics) { -fontMetrics.ascent }

    var viewportSize by remember { mutableStateOf(IntSize.Zero) }
    // 0 = pinned to bottom (live view); >0 = lines scrolled up into scrollback.
    var scrollOffsetLines by remember { mutableIntStateOf(0) }
    var dragRemainderPx by remember { mutableStateOf(0f) }

    // Clamp scroll offset whenever scrollback size shrinks or alt-screen switches on.
    LaunchedEffect(snapshot.scrollbackCount, snapshot.altScreen) {
        if (snapshot.altScreen) {
            scrollOffsetLines = 0
        } else if (scrollOffsetLines > snapshot.scrollbackCount) {
            scrollOffsetLines = snapshot.scrollbackCount
        }
    }

    // Recompute terminal grid dimensions when viewport or font size changes.
    LaunchedEffect(viewportSize, cellWidth, cellHeight, macWidthCols) {
        if (viewportSize.width <= 0 || viewportSize.height <= 0) return@LaunchedEffect
        val padPx = with(density) { 8.dp.toPx() }
        val availW = max(1f, viewportSize.width - padPx)
        val availH = max(1f, viewportSize.height - padPx)
        val computedCols = (macWidthCols ?: floor(availW / cellWidth).toInt()).coerceIn(10, 300)
        val computedRows = floor(availH / cellHeight).toInt().coerceIn(4, 160)
        onGridSizeChanged(computedCols, computedRows)
    }

    // Hidden sentinel text field captures soft keyboard (IME) text & backspace smoothly.
    val sentinel = " "
    var imeValue by remember { mutableStateOf(TextFieldValue(sentinel, TextRange(1))) }

    val canvasWidthDp = with(density) {
        val colsForWidth = macWidthCols ?: snapshot.cols
        val needed = colsForWidth * cellWidth + 8.dp.toPx()
        max(viewportSize.width.toFloat(), needed).toDp()
    }
    val canvasHeightDp = with(density) { max(1, viewportSize.height).toDp() }
    val hScroll = rememberScrollState()

    Box(
        modifier = modifier
            .background(SgColors.Background)
            .onSizeChanged { viewportSize = it }
            .clickable(enabled = interactive) {
                runCatching { focusRequester.requestFocus() }
            }
            .pointerInput(snapshot.scrollbackCount, cellHeight) {
                detectVerticalDragGestures(
                    onDragEnd = { dragRemainderPx = 0f },
                    onDragCancel = { dragRemainderPx = 0f },
                ) { _, dragAmount ->
                    dragRemainderPx += dragAmount
                    val deltaLines = (dragRemainderPx / cellHeight).toInt()
                    if (deltaLines != 0) {
                        dragRemainderPx -= deltaLines * cellHeight
                        scrollOffsetLines = (scrollOffsetLines + deltaLines).coerceIn(0, snapshot.scrollbackCount)
                    }
                }
            }
    ) {
        if (interactive) {
            BasicTextField(
                value = imeValue,
                onValueChange = { next ->
                    val text = next.text
                    if (text.isEmpty()) {
                        // Backspace deleted the sentinel space.
                        onSpecialKey(TerminalKey.BACKSPACE)
                    } else if (text.length > sentinel.length) {
                        val added = if (text.startsWith(sentinel)) text.substring(1) else text
                        for (ch in added) {
                            when {
                                ch == '\n' -> onSpecialKey(TerminalKey.ENTER)
                                ctrlArmed -> {
                                    val ctrlByte = encodeCtrlChar(ch)
                                    if (ctrlByte != null) {
                                        onSendBytes(byteArrayOf(ctrlByte))
                                    } else {
                                        onSendBytes(ch.toString().toByteArray(Charsets.UTF_8))
                                    }
                                    onCtrlConsumed()
                                }
                                else -> onSendBytes(ch.toString().toByteArray(Charsets.UTF_8))
                            }
                        }
                        scrollOffsetLines = 0
                    }
                    imeValue = TextFieldValue(sentinel, TextRange(1))
                },
                keyboardOptions = KeyboardOptions(
                    autoCorrectEnabled = false,
                    keyboardType = KeyboardType.Ascii,
                    imeAction = ImeAction.None,
                ),
                modifier = Modifier
                    .size(1.dp)
                    .alpha(0f)
                    .focusRequester(focusRequester)
                    .onPreviewKeyEvent { event ->
                        if (event.type != KeyEventType.KeyDown) return@onPreviewKeyEvent false
                        val handled = when (event.key) {
                            Key.Enter, Key.NumPadEnter -> { onSpecialKey(TerminalKey.ENTER); true }
                            Key.Backspace -> { onSpecialKey(TerminalKey.BACKSPACE); true }
                            Key.Escape -> { onSpecialKey(TerminalKey.ESC); true }
                            Key.Tab -> { onSpecialKey(TerminalKey.TAB); true }
                            Key.DirectionUp -> { onSpecialKey(TerminalKey.UP); true }
                            Key.DirectionDown -> { onSpecialKey(TerminalKey.DOWN); true }
                            Key.DirectionLeft -> { onSpecialKey(TerminalKey.LEFT); true }
                            Key.DirectionRight -> { onSpecialKey(TerminalKey.RIGHT); true }
                            Key.MoveHome -> { onSpecialKey(TerminalKey.HOME); true }
                            Key.MoveEnd -> { onSpecialKey(TerminalKey.END); true }
                            Key.PageUp -> { onSpecialKey(TerminalKey.PGUP); true }
                            Key.PageDown -> { onSpecialKey(TerminalKey.PGDN); true }
                            else -> {
                                if (event.isCtrlPressed) {
                                    val u = event.nativeKeyEvent.unicodeChar
                                    if (u in 1..127) {
                                        encodeCtrlChar(u.toChar())?.let { onSendBytes(byteArrayOf(it)) }
                                        true
                                    } else false
                                } else false
                            }
                        }
                        if (handled) scrollOffsetLines = 0
                        handled
                    },
            )
        }

        val canvasModifier = if (macWidthCols != null) {
            Modifier
                .fillMaxSize()
                .horizontalScroll(hScroll)
                .width(canvasWidthDp)
                .height(canvasHeightDp)
        } else {
            Modifier.fillMaxSize()
        }

        Canvas(modifier = canvasModifier) {
            val padX = 4.dp.toPx()
            val padY = 4.dp.toPx()
            val totalLines = snapshot.lines.size
            val bottomStart = max(0, totalLines - snapshot.rows)
            val startLine = (bottomStart - scrollOffsetLines).coerceIn(0, bottomStart)
            val endLine = min(totalLines, startLine + snapshot.rows)

            drawIntoCanvas { canvas ->
                val native = canvas.nativeCanvas
                for (rowIdx in 0 until (endLine - startLine)) {
                    val line = snapshot.lines[startLine + rowIdx]
                    val topY = padY + rowIdx * cellHeight
                    val baselineY = topY + baselineOffset

                    for (colIdx in line.indices) {
                        val cell = line[colIdx]
                        val inverse = (cell.attrs and VtTerminalEmulator.ATTR_INVERSE) != 0
                        val fg = if (inverse) cell.bg else cell.fg
                        val bg = if (inverse) cell.fg else cell.bg
                        val x = padX + colIdx * cellWidth

                        if (bg != VtTerminalEmulator.DEFAULT_BG) {
                            drawRect(
                                color = Color(bg),
                                topLeft = Offset(x, topY),
                                size = Size(cellWidth + 0.5f, cellHeight + 0.5f),
                            )
                        }

                        if (cell.char != ' ' && (cell.attrs and VtTerminalEmulator.ATTR_HIDDEN) == 0) {
                            val bold = (cell.attrs and VtTerminalEmulator.ATTR_BOLD) != 0
                            val italic = (cell.attrs and VtTerminalEmulator.ATTR_ITALIC) != 0
                            val paint = when {
                                bold && italic -> boldItalicPaint
                                bold -> boldPaint
                                italic -> italicPaint
                                else -> basePaint
                            }
                            val alphaAdjustedFg = if ((cell.attrs and VtTerminalEmulator.ATTR_DIM) != 0) {
                                (fg and 0x00FFFFFF) or (0x99 shl 24)
                            } else {
                                fg
                            }
                            paint.color = alphaAdjustedFg
                            paint.isUnderlineText = (cell.attrs and VtTerminalEmulator.ATTR_UNDERLINE) != 0
                            paint.isStrikeThruText = (cell.attrs and VtTerminalEmulator.ATTR_STRIKE) != 0
                            native.drawText(cell.char.toString(), x, baselineY, paint)
                        }
                    }
                }
            }

            // Render live cursor when pinned to bottom and cursor is visible.
            if (scrollOffsetLines == 0 && snapshot.cursorVisible) {
                val cx = padX + snapshot.cursorCol * cellWidth
                val cy = padY + snapshot.cursorRow * cellHeight
                drawRect(
                    color = SgColors.Accent.copy(alpha = 0.65f),
                    topLeft = Offset(cx, cy),
                    size = Size(cellWidth, cellHeight),
                )
            }
        }
    }
}

/** Converts ASCII character to its Ctrl control byte (e.g. 'c'/'C' -> 0x03). */
fun encodeCtrlChar(ch: Char): Byte? {
    val upper = ch.uppercaseChar()
    return when {
        upper in 'A'..'Z' -> (upper.code - '@'.code).toByte()
        upper == '[' -> 0x1B.toByte()
        upper == '\\' -> 0x1C.toByte()
        upper == ']' -> 0x1D.toByte()
        upper == '^' -> 0x1E.toByte()
        upper == '_' -> 0x1F.toByte()
        upper == ' ' || upper == '@' -> 0x00.toByte()
        else -> null
    }
}
