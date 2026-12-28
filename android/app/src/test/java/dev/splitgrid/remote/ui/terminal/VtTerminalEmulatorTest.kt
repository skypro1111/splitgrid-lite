package dev.splitgrid.remote.ui.terminal

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class VtTerminalEmulatorTest {

    @Test
    fun basicTextAndCarriageReturnLineFeed() {
        val emu = VtTerminalEmulator(initialCols = 40, initialRows = 6)
        emu.feedText("hello\r\nworld")
        val lines = emu.visibleText().split("\n")
        assertEquals("hello", lines[0])
        assertEquals("world", lines[1])
        val snap = emu.snapshot()
        assertEquals(1, snap.cursorRow)
        assertEquals(5, snap.cursorCol)
    }

    @Test
    fun sgrStandard256AndTruecolorAttributes() {
        val emu = VtTerminalEmulator(initialCols = 40, initialRows = 4)
        // Bold red 'A', 256-color 'B', 24-bit RGB (10,20,30) 'C', reset 'D'
        emu.feedText("\u001B[1;31mA\u001B[0;38;5;196mB\u001B[38;2;10;20;30mC\u001B[0mD")
        val row = emu.snapshot().lines[0]
        assertEquals('A', row[0].char)
        assertEquals(VtTerminalEmulator.ANSI_16[1], row[0].fg)
        assertTrue((row[0].attrs and VtTerminalEmulator.ATTR_BOLD) != 0)

        assertEquals('B', row[1].char)
        assertEquals(VtTerminalEmulator.xterm256Color(196), row[1].fg)
        assertEquals(0, row[1].attrs)

        assertEquals('C', row[2].char)
        assertEquals(VtTerminalEmulator.rgbColor(10, 20, 30), row[2].fg)

        assertEquals('D', row[3].char)
        assertEquals(VtTerminalEmulator.DEFAULT_FG, row[3].fg)
    }

    @Test
    fun cursorMovementAndLineErase() {
        val emu = VtTerminalEmulator(initialCols = 20, initialRows = 5)
        emu.feedText("abcdefghij\u001B[1;4HXY\u001B[K")
        val line = emu.visibleText().split("\n")[0]
        assertEquals("abcXY", line)
    }

    @Test
    fun alternateScreenPreservesMainBufferAndScrollback() {
        val emu = VtTerminalEmulator(initialCols = 20, initialRows = 4)
        emu.feedText("main1\r\nmain2\r\nmain3\r\nmain4\r\nmain5")
        assertEquals(1, emu.snapshot().scrollbackCount)

        // Enter alt screen (like vim/htop)
        emu.feedText("\u001B[?1049hALT SCREEN")
        val altSnap = emu.snapshot()
        assertTrue(altSnap.altScreen)
        assertEquals(0, altSnap.scrollbackCount)
        assertTrue(emu.visibleText().startsWith("ALT SCREEN"))

        // Exit alt screen -> main buffer & scrollback restored
        emu.feedText("\u001B[?1049l")
        val backSnap = emu.snapshot()
        assertFalse(backSnap.altScreen)
        assertEquals(1, backSnap.scrollbackCount)
        assertTrue(emu.visibleText().contains("main5"))
    }

    @Test
    fun utf8MultiByteSplitAcrossChunks() {
        val emu = VtTerminalEmulator(initialCols = 20, initialRows = 4)
        val utf8 = "✓ λ ∑".toByteArray(Charsets.UTF_8)
        // Feed byte-by-byte to guarantee chunk-boundary resilience.
        for (b in utf8) {
            emu.feed(byteArrayOf(b))
        }
        assertEquals("✓ λ ∑", emu.visibleText().split("\n")[0])
    }

    @Test
    fun oscWindowTitleAndApplicationCursorKeys() {
        var observedTitle = ""
        val emu = VtTerminalEmulator(
            initialCols = 30,
            initialRows = 5,
            onTitleChanged = { observedTitle = it },
        )
        emu.feedText("\u001B]0;user@server: ~/code\u0007\u001B[?1h")
        assertEquals("user@server: ~/code", observedTitle)
        assertEquals("user@server: ~/code", emu.title)
        assertEquals("\u001BOA", String(emu.encodeSpecialKey(TerminalKey.UP), Charsets.US_ASCII))

        emu.feedText("\u001B[?1l")
        assertEquals("\u001B[A", String(emu.encodeSpecialKey(TerminalKey.UP), Charsets.US_ASCII))
    }

    @Test
    fun ctrlCharEncoding() {
        assertEquals(0x03.toByte(), encodeCtrlChar('c'))
        assertEquals(0x03.toByte(), encodeCtrlChar('C'))
        assertEquals(0x04.toByte(), encodeCtrlChar('d'))
        assertEquals(0x1B.toByte(), encodeCtrlChar('['))
        assertNull(encodeCtrlChar('1'))
    }
}
