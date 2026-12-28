package dev.splitgrid.remote.ui.terminal

import kotlin.math.max
import kotlin.math.min

/**
 * Self-contained VT100 / xterm-256color terminal emulator for interactive SSH panes.
 *
 * Supports:
 * - Streaming UTF-8 decoding (safe across arbitrary chunk boundaries)
 * - Standard 16, 256-color, and 24-bit truecolor SGR attributes (bold, dim, italic, underline, inverse, strikethrough)
 * - Cursor positioning (CUU/CUD/CUF/CUB/CNL/CPL/CHA/CUP/HVP/VPA), DECSC/DECRC, SCP/RCP
 * - Screen/line erase (ED 0/1/2/3, EL 0/1/2), insert/delete lines & chars (IL/DL/ICH/DCH/ECH)
 * - Scroll regions (DECSTBM), scroll up/down (SU/SD), index/reverse index (IND/RI/NEL)
 * - Alternate screen buffer (`CSI ?1049h/l`, `?47h/l`, `?1047h/l`)
 * - Application cursor key mode (`CSI ?1h/l`), bracketed paste (`CSI ?2004h/l`), cursor visibility (`CSI ?25h/l`)
 * - OSC window title (`ESC ] 0 ; ... BEL/ST`, `ESC ] 2 ; ... BEL/ST`)
 * - Scrollback ring buffer (up to [maxScrollback] lines)
 */
class VtTerminalEmulator(
    initialCols: Int = 80,
    initialRows: Int = 24,
    private val maxScrollback: Int = 2000,
    private val onTitleChanged: ((String) -> Unit)? = null,
    private val onReply: ((ByteArray) -> Unit)? = null,
) {
    companion object {
        const val DEFAULT_FG: Int = 0xFFE6E6E6.toInt()
        const val DEFAULT_BG: Int = 0xFF141414.toInt()
        const val ATTR_BOLD: Int = 1 shl 0
        const val ATTR_DIM: Int = 1 shl 1
        const val ATTR_ITALIC: Int = 1 shl 2
        const val ATTR_UNDERLINE: Int = 1 shl 3
        const val ATTR_INVERSE: Int = 1 shl 4
        const val ATTR_HIDDEN: Int = 1 shl 5
        const val ATTR_STRIKE: Int = 1 shl 6

        val ANSI_16: IntArray = intArrayOf(
            0xFF1E1E1E.toInt(), // 0 black
            0xFFE06C75.toInt(), // 1 red
            0xFF98C379.toInt(), // 2 green
            0xFFE5C07B.toInt(), // 3 yellow
            0xFF61AFEF.toInt(), // 4 blue
            0xFFC678DD.toInt(), // 5 magenta
            0xFF56B6C2.toInt(), // 6 cyan
            0xFFD4D4D4.toInt(), // 7 white
            0xFF5C6370.toInt(), // 8 bright black
            0xFFFF7B86.toInt(), // 9 bright red
            0xFFB5E890.toInt(), // 10 bright green
            0xFFFFD68A.toInt(), // 11 bright yellow
            0xFF7CC4FF.toInt(), // 12 bright blue
            0xFFE091F5.toInt(), // 13 bright magenta
            0xFF6ED5E2.toInt(), // 14 bright cyan
            0xFFFFFFFF.toInt(), // 15 bright white
        )

        fun xterm256Color(index: Int): Int {
            val idx = index.coerceIn(0, 255)
            if (idx < 16) return ANSI_16[idx]
            if (idx < 232) {
                val n = idx - 16
                val r = n / 36
                val g = (n % 36) / 6
                val b = n % 6
                val rv = if (r == 0) 0 else 55 + r * 40
                val gv = if (g == 0) 0 else 55 + g * 40
                val bv = if (b == 0) 0 else 55 + b * 40
                return (0xFF shl 24) or (rv shl 16) or (gv shl 8) or bv
            }
            val gray = 8 + (idx - 232) * 10
            return (0xFF shl 24) or (gray shl 16) or (gray shl 8) or gray
        }

        fun rgbColor(r: Int, g: Int, b: Int): Int {
            val rv = r.coerceIn(0, 255)
            val gv = g.coerceIn(0, 255)
            val bv = b.coerceIn(0, 255)
            return (0xFF shl 24) or (rv shl 16) or (gv shl 8) or bv
        }
    }

    data class Cell(
        var char: Char = ' ',
        var fg: Int = DEFAULT_FG,
        var bg: Int = DEFAULT_BG,
        var attrs: Int = 0,
    ) {
        fun reset(fg: Int = DEFAULT_FG, bg: Int = DEFAULT_BG) {
            char = ' '
            this.fg = fg
            this.bg = bg
            attrs = 0
        }

        fun copyFrom(other: Cell) {
            char = other.char
            fg = other.fg
            bg = other.bg
            attrs = other.attrs
        }
    }

    data class ScreenSnapshot(
        val cols: Int,
        val rows: Int,
        val lines: List<Array<Cell>>,
        val scrollbackCount: Int,
        val cursorRow: Int,
        val cursorCol: Int,
        val cursorVisible: Boolean,
        val altScreen: Boolean,
        val applicationCursorKeys: Boolean,
        val bracketedPaste: Boolean,
        val title: String,
    )

    private enum class ParseState {
        GROUND,
        ESC,
        ESC_INTERMEDIATE,
        CSI_ENTRY,
        OSC_STRING,
        OSC_ESC,
        DCS_IGNORE,
        DCS_ESC,
    }

    var cols: Int = initialCols.coerceAtLeast(10)
        private set
    var rows: Int = initialRows.coerceAtLeast(4)
        private set

    private var grid: Array<Array<Cell>> = allocGrid(rows, cols)
    private val scrollback: ArrayDeque<Array<Cell>> = ArrayDeque()

    // Saved main screen when alt screen is active.
    private var savedMainGrid: Array<Array<Cell>>? = null
    private var savedMainCursorRow = 0
    private var savedMainCursorCol = 0
    private var inAltScreen = false

    private var cursorRow = 0
    private var cursorCol = 0
    private var pendingWrap = false
    private var cursorVisible = true
    private var autoWrap = true
    var applicationCursorKeys = false
        private set
    var bracketedPaste = false
        private set
    var title: String = ""
        private set

    private var scrollTop = 0
    private var scrollBottom = rows - 1

    private var curFg = DEFAULT_FG
    private var curBg = DEFAULT_BG
    private var curAttrs = 0

    // DECSC / DECRC saved state
    private var savedCursorRow = 0
    private var savedCursorCol = 0
    private var savedFg = DEFAULT_FG
    private var savedBg = DEFAULT_BG
    private var savedAttrs = 0

    private var state = ParseState.GROUND
    private val csiBuf = StringBuilder(32)
    private val oscBuf = StringBuilder(128)

    // Incremental UTF-8 decoder state
    private var utf8Codepoint = 0
    private var utf8Remaining = 0

    private val lock = Any()

    private fun allocRow(width: Int): Array<Cell> = Array(width) { Cell() }
    private fun allocGrid(height: Int, width: Int): Array<Array<Cell>> = Array(height) { allocRow(width) }

    fun reset() = synchronized(lock) {
        inAltScreen = false
        savedMainGrid = null
        grid = allocGrid(rows, cols)
        scrollback.clear()
        cursorRow = 0
        cursorCol = 0
        pendingWrap = false
        cursorVisible = true
        autoWrap = true
        applicationCursorKeys = false
        bracketedPaste = false
        scrollTop = 0
        scrollBottom = rows - 1
        curFg = DEFAULT_FG
        curBg = DEFAULT_BG
        curAttrs = 0
        savedCursorRow = 0
        savedCursorCol = 0
        savedFg = DEFAULT_FG
        savedBg = DEFAULT_BG
        savedAttrs = 0
        state = ParseState.GROUND
        csiBuf.clear()
        oscBuf.clear()
        utf8Remaining = 0
    }

    fun resize(newCols: Int, newRows: Int) = synchronized(lock) {
        val c = newCols.coerceIn(10, 400)
        val r = newRows.coerceIn(4, 200)
        if (c == cols && r == rows) return
        val next = allocGrid(r, c)
        val copyRows = min(rows, r)
        val copyCols = min(cols, c)
        for (y in 0 until copyRows) {
            for (x in 0 until copyCols) {
                next[y][x].copyFrom(grid[y][x])
            }
        }
        grid = next
        if (savedMainGrid != null) {
            val oldSaved = savedMainGrid!!
            val nextSaved = allocGrid(r, c)
            val sRows = min(oldSaved.size, r)
            for (y in 0 until sRows) {
                val sCols = min(oldSaved[y].size, c)
                for (x in 0 until sCols) {
                    nextSaved[y][x].copyFrom(oldSaved[y][x])
                }
            }
            savedMainGrid = nextSaved
        }
        cols = c
        rows = r
        scrollTop = 0
        scrollBottom = rows - 1
        cursorRow = cursorRow.coerceIn(0, rows - 1)
        cursorCol = cursorCol.coerceIn(0, cols - 1)
        pendingWrap = false
    }

    fun feed(bytes: ByteArray, resetFirst: Boolean = false) = synchronized(lock) {
        if (resetFirst) {
            reset()
        }
        for (raw in bytes) {
            val b = raw.toInt() and 0xFF
            if (utf8Remaining > 0) {
                if ((b and 0xC0) == 0x80) {
                    utf8Codepoint = (utf8Codepoint shl 6) or (b and 0x3F)
                    utf8Remaining--
                    if (utf8Remaining == 0) {
                        processChar(utf8Codepoint)
                    }
                    continue
                } else {
                    // Malformed continuation; reset decoder and process this byte cleanly.
                    utf8Remaining = 0
                }
            }
            when {
                b < 0x80 -> processChar(b)
                (b and 0xE0) == 0xC0 -> {
                    utf8Codepoint = b and 0x1F
                    utf8Remaining = 1
                }
                (b and 0xF0) == 0xE0 -> {
                    utf8Codepoint = b and 0x0F
                    utf8Remaining = 2
                }
                (b and 0xF8) == 0xF0 -> {
                    utf8Codepoint = b and 0x07
                    utf8Remaining = 3
                }
                else -> processChar(0xFFFD)
            }
        }
    }

    fun feedText(text: String, resetFirst: Boolean = false) {
        feed(text.toByteArray(Charsets.UTF_8), resetFirst)
    }

    fun snapshot(): ScreenSnapshot = synchronized(lock) {
        val sbList = if (inAltScreen) emptyList() else scrollback.map { row ->
            Array(row.size) { i -> row[i].copy() }
        }
        val activeList = grid.map { row ->
            Array(row.size) { i -> row[i].copy() }
        }
        ScreenSnapshot(
            cols = cols,
            rows = rows,
            lines = sbList + activeList,
            scrollbackCount = sbList.size,
            cursorRow = cursorRow,
            cursorCol = cursorCol,
            cursorVisible = cursorVisible,
            altScreen = inAltScreen,
            applicationCursorKeys = applicationCursorKeys,
            bracketedPaste = bracketedPaste,
            title = title,
        )
    }

    /** Returns plain text of the visible active grid (handy for debugging and unit tests). */
    fun visibleText(): String = synchronized(lock) {
        grid.joinToString("\n") { row ->
            String(CharArray(row.size) { row[it].char }).trimEnd()
        }
    }

    private fun processChar(cp: Int) {
        when (state) {
            ParseState.GROUND -> processGround(cp)
            ParseState.ESC -> processEsc(cp)
            ParseState.ESC_INTERMEDIATE -> {
                if (cp in 0x30..0x7E) state = ParseState.GROUND
                else if (cp == 0x1B) state = ParseState.ESC
            }
            ParseState.CSI_ENTRY -> processCsi(cp)
            ParseState.OSC_STRING -> {
                when (cp) {
                    0x07 -> {
                        finishOsc()
                        state = ParseState.GROUND
                    }
                    0x1B -> state = ParseState.OSC_ESC
                    else -> if (oscBuf.length < 1024) oscBuf.append(cp.toChar())
                }
            }
            ParseState.OSC_ESC -> {
                if (cp == '\\'.code) {
                    finishOsc()
                    state = ParseState.GROUND
                } else {
                    finishOsc()
                    state = ParseState.ESC
                    processEsc(cp)
                }
            }
            ParseState.DCS_IGNORE -> {
                if (cp == 0x1B) state = ParseState.DCS_ESC
                else if (cp == 0x07) state = ParseState.GROUND
            }
            ParseState.DCS_ESC -> {
                state = if (cp == '\\'.code) ParseState.GROUND else ParseState.DCS_IGNORE
            }
        }
    }

    private fun processGround(cp: Int) {
        when (cp) {
            0x1B -> state = ParseState.ESC
            0x07 -> { /* BEL */ }
            0x08 -> { // BS
                pendingWrap = false
                if (cursorCol > 0) cursorCol--
            }
            0x09 -> { // TAB
                pendingWrap = false
                val nextStop = ((cursorCol / 8) + 1) * 8
                cursorCol = min(cols - 1, nextStop)
            }
            0x0A, 0x0B, 0x0C -> { // LF / VT / FF
                pendingWrap = false
                lineFeed()
            }
            0x0D -> { // CR
                pendingWrap = false
                cursorCol = 0
            }
            0x0E, 0x0F -> { /* SO / SI charset shift */ }
            else -> {
                if (cp >= 0x20 && cp != 0x7F) {
                    putChar(if (cp <= 0xFFFF) cp.toChar() else '\uFFFD')
                }
            }
        }
    }

    private fun processEsc(cp: Int) {
        when (cp) {
            '['.code -> {
                csiBuf.clear()
                state = ParseState.CSI_ENTRY
            }
            ']'.code -> {
                oscBuf.clear()
                state = ParseState.OSC_STRING
            }
            'P'.code, '_'.code, '^'.code, 'X'.code -> {
                state = ParseState.DCS_IGNORE
            }
            '('.code, ')'.code, '*'.code, '+'.code, '#'.code -> {
                state = ParseState.ESC_INTERMEDIATE
            }
            '7'.code -> { // DECSC
                saveCursor()
                state = ParseState.GROUND
            }
            '8'.code -> { // DECRC
                restoreCursor()
                state = ParseState.GROUND
            }
            'D'.code -> { // IND
                pendingWrap = false
                lineFeed()
                state = ParseState.GROUND
            }
            'M'.code -> { // RI
                pendingWrap = false
                reverseIndex()
                state = ParseState.GROUND
            }
            'E'.code -> { // NEL
                pendingWrap = false
                cursorCol = 0
                lineFeed()
                state = ParseState.GROUND
            }
            'c'.code -> { // RIS
                reset()
                state = ParseState.GROUND
            }
            '='.code, '>'.code -> { // Keypad modes
                state = ParseState.GROUND
            }
            else -> state = ParseState.GROUND
        }
    }

    private fun processCsi(cp: Int) {
        // C0 controls can occur inside CSI in xterm
        if (cp < 0x20) {
            when (cp) {
                0x1B -> state = ParseState.ESC
                0x08 -> if (cursorCol > 0) cursorCol--
                0x0A, 0x0B, 0x0C -> lineFeed()
                0x0D -> cursorCol = 0
            }
            return
        }
        if (cp in 0x40..0x7E) {
            executeCsi(cp.toChar(), csiBuf.toString())
            state = ParseState.GROUND
        } else if (csiBuf.length < 64) {
            csiBuf.append(cp.toChar())
        }
    }

    private fun parseParams(raw: String): List<Int> {
        if (raw.isEmpty()) return emptyList()
        return raw.split(';').map { it.toIntOrNull() ?: 0 }
    }

    private fun executeCsi(finalChar: Char, rawParams: String) {
        val privatePrefix = rawParams.startsWith("?")
        val secondaryPrefix = rawParams.startsWith(">") || rawParams.startsWith("!")
        val clean = if (privatePrefix || secondaryPrefix) rawParams.substring(1) else rawParams
        val params = parseParams(clean)

        fun p(idx: Int, default: Int = 1): Int {
            val v = params.getOrElse(idx) { 0 }
            return if (v <= 0) default else v
        }

        if (privatePrefix) {
            when (finalChar) {
                'h' -> params.forEach { setPrivateMode(it, true) }
                'l' -> params.forEach { setPrivateMode(it, false) }
            }
            return
        }
        if (secondaryPrefix) return

        when (finalChar) {
            'A' -> { // CUU
                pendingWrap = false
                cursorRow = max(scrollTop, cursorRow - p(0))
            }
            'B', 'e' -> { // CUD
                pendingWrap = false
                cursorRow = min(scrollBottom, cursorRow + p(0))
            }
            'C', 'a' -> { // CUF
                pendingWrap = false
                cursorCol = min(cols - 1, cursorCol + p(0))
            }
            'D' -> { // CUB
                pendingWrap = false
                cursorCol = max(0, cursorCol - p(0))
            }
            'E' -> { // CNL
                pendingWrap = false
                cursorRow = min(scrollBottom, cursorRow + p(0))
                cursorCol = 0
            }
            'F' -> { // CPL
                pendingWrap = false
                cursorRow = max(scrollTop, cursorRow - p(0))
                cursorCol = 0
            }
            'G', '`' -> { // CHA
                pendingWrap = false
                cursorCol = (p(0) - 1).coerceIn(0, cols - 1)
            }
            'H', 'f' -> { // CUP / HVP
                pendingWrap = false
                cursorRow = (p(0) - 1).coerceIn(0, rows - 1)
                cursorCol = (p(1) - 1).coerceIn(0, cols - 1)
            }
            'd' -> { // VPA
                pendingWrap = false
                cursorRow = (p(0) - 1).coerceIn(0, rows - 1)
            }
            'J' -> eraseDisplay(params.getOrElse(0) { 0 })
            'K' -> eraseLine(params.getOrElse(0) { 0 })
            'L' -> insertLines(p(0))
            'M' -> deleteLines(p(0))
            '@' -> insertChars(p(0))
            'P' -> deleteChars(p(0))
            'X' -> eraseChars(p(0))
            'S' -> scrollUp(p(0))
            'T' -> scrollDown(p(0))
            'r' -> { // DECSTBM
                val top = (p(0, 1) - 1).coerceIn(0, rows - 1)
                val bottom = (p(1, rows) - 1).coerceIn(0, rows - 1)
                if (top < bottom) {
                    scrollTop = top
                    scrollBottom = bottom
                } else {
                    scrollTop = 0
                    scrollBottom = rows - 1
                }
                cursorRow = 0
                cursorCol = 0
                pendingWrap = false
            }
            's' -> saveCursor()
            'u' -> restoreCursor()
            'm' -> applySgr(params)
            'n' -> { // DSR
                if (params.getOrElse(0) { 0 } == 6) {
                    val reply = "\u001B[${cursorRow + 1};${cursorCol + 1}R"
                    onReply?.invoke(reply.toByteArray(Charsets.US_ASCII))
                }
            }
        }
    }

    private fun setPrivateMode(mode: Int, enabled: Boolean) {
        when (mode) {
            1 -> applicationCursorKeys = enabled
            7 -> autoWrap = enabled
            25 -> cursorVisible = enabled
            47, 1047 -> switchAltScreen(enabled, saveCursor = false)
            1049 -> switchAltScreen(enabled, saveCursor = true)
            2004 -> bracketedPaste = enabled
        }
    }

    private fun switchAltScreen(enable: Boolean, saveCursor: Boolean) {
        if (enable && !inAltScreen) {
            if (saveCursor) saveCursor()
            savedMainGrid = grid
            savedMainCursorRow = cursorRow
            savedMainCursorCol = cursorCol
            grid = allocGrid(rows, cols)
            cursorRow = 0
            cursorCol = 0
            scrollTop = 0
            scrollBottom = rows - 1
            pendingWrap = false
            inAltScreen = true
        } else if (!enable && inAltScreen) {
            grid = savedMainGrid ?: allocGrid(rows, cols)
            savedMainGrid = null
            inAltScreen = false
            scrollTop = 0
            scrollBottom = rows - 1
            if (saveCursor) {
                restoreCursor()
            } else {
                cursorRow = savedMainCursorRow.coerceIn(0, rows - 1)
                cursorCol = savedMainCursorCol.coerceIn(0, cols - 1)
            }
            pendingWrap = false
        }
    }

    private fun applySgr(params: List<Int>) {
        val codes = if (params.isEmpty()) listOf(0) else params
        var i = 0
        while (i < codes.size) {
            when (val code = codes[i]) {
                0 -> {
                    curFg = DEFAULT_FG
                    curBg = DEFAULT_BG
                    curAttrs = 0
                }
                1 -> curAttrs = curAttrs or ATTR_BOLD
                2 -> curAttrs = curAttrs or ATTR_DIM
                3 -> curAttrs = curAttrs or ATTR_ITALIC
                4 -> curAttrs = curAttrs or ATTR_UNDERLINE
                7 -> curAttrs = curAttrs or ATTR_INVERSE
                8 -> curAttrs = curAttrs or ATTR_HIDDEN
                9 -> curAttrs = curAttrs or ATTR_STRIKE
                21, 22 -> curAttrs = curAttrs and (ATTR_BOLD or ATTR_DIM).inv()
                23 -> curAttrs = curAttrs and ATTR_ITALIC.inv()
                24 -> curAttrs = curAttrs and ATTR_UNDERLINE.inv()
                27 -> curAttrs = curAttrs and ATTR_INVERSE.inv()
                28 -> curAttrs = curAttrs and ATTR_HIDDEN.inv()
                29 -> curAttrs = curAttrs and ATTR_STRIKE.inv()
                in 30..37 -> curFg = ANSI_16[code - 30]
                38 -> {
                    val mode = codes.getOrNull(i + 1)
                    if (mode == 5 && i + 2 < codes.size) {
                        curFg = xterm256Color(codes[i + 2])
                        i += 2
                    } else if (mode == 2 && i + 4 < codes.size) {
                        curFg = rgbColor(codes[i + 2], codes[i + 3], codes[i + 4])
                        i += 4
                    }
                }
                39 -> curFg = DEFAULT_FG
                in 40..47 -> curBg = ANSI_16[code - 40]
                48 -> {
                    val mode = codes.getOrNull(i + 1)
                    if (mode == 5 && i + 2 < codes.size) {
                        curBg = xterm256Color(codes[i + 2])
                        i += 2
                    } else if (mode == 2 && i + 4 < codes.size) {
                        curBg = rgbColor(codes[i + 2], codes[i + 3], codes[i + 4])
                        i += 4
                    }
                }
                49 -> curBg = DEFAULT_BG
                in 90..97 -> curFg = ANSI_16[code - 90 + 8]
                in 100..107 -> curBg = ANSI_16[code - 100 + 8]
            }
            i++
        }
    }

    private fun finishOsc() {
        val raw = oscBuf.toString()
        oscBuf.clear()
        val sep = raw.indexOf(';')
        if (sep < 0) return
        val cmd = raw.substring(0, sep)
        if (cmd == "0" || cmd == "2") {
            val newTitle = raw.substring(sep + 1).trim()
            if (newTitle != title) {
                title = newTitle
                onTitleChanged?.invoke(newTitle)
            }
        }
    }

    private fun putChar(ch: Char) {
        if (pendingWrap) {
            pendingWrap = false
            cursorCol = 0
            lineFeed()
        }
        val cell = grid[cursorRow][cursorCol]
        cell.char = ch
        cell.fg = curFg
        cell.bg = curBg
        cell.attrs = curAttrs
        if (cursorCol == cols - 1) {
            if (autoWrap) pendingWrap = true
        } else {
            cursorCol++
        }
    }

    private fun lineFeed() {
        if (cursorRow == scrollBottom) {
            scrollUp(1)
        } else if (cursorRow < rows - 1) {
            cursorRow++
        }
    }

    private fun reverseIndex() {
        if (cursorRow == scrollTop) {
            scrollDown(1)
        } else if (cursorRow > 0) {
            cursorRow--
        }
    }

    private fun scrollUp(count: Int) {
        val n = count.coerceIn(1, scrollBottom - scrollTop + 1)
        for (i in 0 until n) {
            if (!inAltScreen && scrollTop == 0 && scrollBottom == rows - 1) {
                scrollback.addLast(grid[0])
                while (scrollback.size > maxScrollback) {
                    scrollback.removeFirst()
                }
            }
            for (y in scrollTop until scrollBottom) {
                grid[y] = grid[y + 1]
            }
            grid[scrollBottom] = allocRow(cols)
        }
    }

    private fun scrollDown(count: Int) {
        val n = count.coerceIn(1, scrollBottom - scrollTop + 1)
        for (i in 0 until n) {
            for (y in scrollBottom downTo scrollTop + 1) {
                grid[y] = grid[y - 1]
            }
            grid[scrollTop] = allocRow(cols)
        }
    }

    private fun eraseDisplay(mode: Int) {
        pendingWrap = false
        when (mode) {
            0 -> {
                eraseLine(0)
                for (y in (cursorRow + 1) until rows) {
                    grid[y].forEach { it.reset(DEFAULT_FG, curBg) }
                }
            }
            1 -> {
                for (y in 0 until cursorRow) {
                    grid[y].forEach { it.reset(DEFAULT_FG, curBg) }
                }
                eraseLine(1)
            }
            2 -> {
                for (y in 0 until rows) {
                    grid[y].forEach { it.reset(DEFAULT_FG, curBg) }
                }
            }
            3 -> {
                scrollback.clear()
            }
        }
    }

    private fun eraseLine(mode: Int) {
        pendingWrap = false
        val row = grid[cursorRow]
        when (mode) {
            0 -> for (x in cursorCol until cols) row[x].reset(DEFAULT_FG, curBg)
            1 -> for (x in 0..cursorCol) row[x].reset(DEFAULT_FG, curBg)
            2 -> for (x in 0 until cols) row[x].reset(DEFAULT_FG, curBg)
        }
    }

    private fun insertLines(count: Int) {
        if (cursorRow !in scrollTop..scrollBottom) return
        val n = count.coerceIn(1, scrollBottom - cursorRow + 1)
        for (y in scrollBottom downTo cursorRow + n) {
            grid[y] = grid[y - n]
        }
        for (y in cursorRow until min(scrollBottom + 1, cursorRow + n)) {
            grid[y] = allocRow(cols)
        }
        cursorCol = 0
        pendingWrap = false
    }

    private fun deleteLines(count: Int) {
        if (cursorRow !in scrollTop..scrollBottom) return
        val n = count.coerceIn(1, scrollBottom - cursorRow + 1)
        for (y in cursorRow..(scrollBottom - n)) {
            grid[y] = grid[y + n]
        }
        for (y in (scrollBottom - n + 1)..scrollBottom) {
            grid[y] = allocRow(cols)
        }
        cursorCol = 0
        pendingWrap = false
    }

    private fun insertChars(count: Int) {
        val n = count.coerceIn(1, cols - cursorCol)
        val row = grid[cursorRow]
        for (x in cols - 1 downTo cursorCol + n) {
            row[x].copyFrom(row[x - n])
        }
        for (x in cursorCol until min(cols, cursorCol + n)) {
            row[x].reset(DEFAULT_FG, curBg)
        }
    }

    private fun deleteChars(count: Int) {
        val n = count.coerceIn(1, cols - cursorCol)
        val row = grid[cursorRow]
        for (x in cursorCol until cols - n) {
            row[x].copyFrom(row[x + n])
        }
        for (x in (cols - n) until cols) {
            row[x].reset(DEFAULT_FG, curBg)
        }
    }

    private fun eraseChars(count: Int) {
        val n = count.coerceIn(1, cols - cursorCol)
        val row = grid[cursorRow]
        for (x in cursorCol until cursorCol + n) {
            row[x].reset(DEFAULT_FG, curBg)
        }
    }

    private fun saveCursor() {
        savedCursorRow = cursorRow
        savedCursorCol = cursorCol
        savedFg = curFg
        savedBg = curBg
        savedAttrs = curAttrs
    }

    private fun restoreCursor() {
        cursorRow = savedCursorRow.coerceIn(0, rows - 1)
        cursorCol = savedCursorCol.coerceIn(0, cols - 1)
        curFg = savedFg
        curBg = savedBg
        curAttrs = savedAttrs
        pendingWrap = false
    }

    /** Encodes arrow/special keys respecting DECCKM (`applicationCursorKeys`). */
    fun encodeSpecialKey(key: TerminalKey): ByteArray = synchronized(lock) {
        val app = applicationCursorKeys
        val s = when (key) {
            TerminalKey.ESC -> "\u001B"
            TerminalKey.TAB -> "\t"
            TerminalKey.ENTER -> "\r"
            TerminalKey.BACKSPACE -> "\u007F"
            TerminalKey.UP -> if (app) "\u001BOA" else "\u001B[A"
            TerminalKey.DOWN -> if (app) "\u001BOB" else "\u001B[B"
            TerminalKey.RIGHT -> if (app) "\u001BOC" else "\u001B[C"
            TerminalKey.LEFT -> if (app) "\u001BOD" else "\u001B[D"
            TerminalKey.HOME -> if (app) "\u001BOH" else "\u001B[H"
            TerminalKey.END -> if (app) "\u001BOF" else "\u001B[F"
            TerminalKey.PGUP -> "\u001B[5~"
            TerminalKey.PGDN -> "\u001B[6~"
        }
        s.toByteArray(Charsets.US_ASCII)
    }
}

enum class TerminalKey {
    ESC, TAB, ENTER, BACKSPACE, UP, DOWN, LEFT, RIGHT, HOME, END, PGUP, PGDN
}
