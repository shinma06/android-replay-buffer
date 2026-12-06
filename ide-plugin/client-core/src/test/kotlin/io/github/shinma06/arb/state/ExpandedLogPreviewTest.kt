package io.github.shinma06.arb.state

import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class ExpandedLogPreviewTest {
    @Test
    fun aSmallMessageIsShownWhole() {
        for (text in listOf("", "a", "a\nb", "a\n", "a\r\nb\r\n", "\n\n")) {
            val preview = ExpandedLogPreview.of(text)
            assertEquals(text.lines().map { it.removeSuffix("\r") }, preview.lines, "lines of ${text.replace("\n", "\\n")}")
            assertFalse(preview.truncated, text)
            assertEquals("", preview.notice)
        }
    }

    @Test
    fun aHugeSingleLineIsCutAndCountedInKiB() {
        val detail = "x".repeat(256 * 1024)
        val preview = ExpandedLogPreview.of(detail)
        assertEquals(1, preview.lines.size)
        assertEquals(ExpandedLogPreview.MAX_LINE_CHARS, preview.lines.single().length)
        assertEquals(0, preview.omittedLines)
        assertEquals((detail.length - ExpandedLogPreview.MAX_LINE_CHARS).toLong(), preview.omittedChars)
        assertTrue(preview.truncated)
        assertEquals("残り 252 KiB は省略しています（「コピー」で全文を取得できます）", preview.notice)
    }

    @Test
    fun aLongStackTraceKeepsTheHeadAndCountsTheRestOfTheLines() {
        val detail = (1..20_000).joinToString("\n") { "\tat com.example.Frame$it(Frame.kt:$it)" }
        val preview = ExpandedLogPreview.of(detail)
        assertEquals(ExpandedLogPreview.MAX_LINES, preview.lines.size)
        assertEquals("\tat com.example.Frame1(Frame.kt:1)", preview.lines.first())
        assertEquals(20_000 - ExpandedLogPreview.MAX_LINES, preview.omittedLines)
        assertTrue(preview.notice.startsWith("残り 19,500 行 / "), preview.notice)
        assertTrue(preview.notice.endsWith("は省略しています（「コピー」で全文を取得できます）"), preview.notice)
    }

    @Test
    fun theTotalSizeIsBoundedEvenWhenEveryLineIsLong() {
        val line = "y".repeat(3_000)
        val detail = (1..100).joinToString("\n") { line }
        val preview = ExpandedLogPreview.of(detail)
        assertTrue(preview.lines.sumOf { it.length } <= ExpandedLogPreview.MAX_CHARS)
        assertTrue(preview.omittedLines > 0)
    }
}
