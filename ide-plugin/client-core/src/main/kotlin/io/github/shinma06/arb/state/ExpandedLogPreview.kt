package io.github.shinma06.arb.state

/**
 * The inline preview of an expanded log row. A single message can be arbitrarily large (a 256 KiB line,
 * a 20,000-line stack trace); composing all of it would freeze the UI thread, so the preview keeps only
 * the head and says how much was left out. The full text is never lost: the row's copy action always
 * carries the complete message.
 */
class ExpandedLogPreview(
    val lines: List<String>,
    /** Whole lines that follow the preview. */
    val omittedLines: Int,
    /** Characters not shown (whole omitted lines plus the cut tails of shown ones). */
    val omittedChars: Long,
) {
    val truncated: Boolean get() = omittedLines > 0 || omittedChars > 0L

    /** `残り X 行 / Y KiB は省略しています（「コピー」で全文を取得できます）`; empty when nothing was omitted. */
    val notice: String
        get() {
            if (!truncated) return ""
            val kib = String.format(java.util.Locale.ROOT, "%,d", (omittedChars + 1023L) / 1024L)
            val amount = if (omittedLines > 0) {
                "残り ${String.format(java.util.Locale.ROOT, "%,d", omittedLines)} 行 / $kib KiB"
            } else {
                "残り $kib KiB"
            }
            return "$amount は省略しています（「コピー」で全文を取得できます）"
        }

    companion object {
        const val MAX_LINES: Int = 500
        const val MAX_CHARS: Int = 64 * 1024

        /** One shown line is cut here, which also bounds the cost of highlighting and stack-frame parsing. */
        const val MAX_LINE_CHARS: Int = 4 * 1024

        fun of(
            detail: String,
            maxLines: Int = MAX_LINES,
            maxChars: Int = MAX_CHARS,
            maxLineChars: Int = MAX_LINE_CHARS,
        ): ExpandedLogPreview {
            val shown = ArrayList<String>(minOf(maxLines, 64))
            var shownChars = 0L
            var omittedChars = 0L
            var pos = 0
            val length = detail.length
            // Same lines as `String.lines()` (a trailing newline yields a final empty line).
            while (true) {
                val newline = detail.indexOf('\n', pos).let { if (it < 0) length else it }
                var end = newline
                if (end > pos && detail[end - 1] == '\r') end--
                val take = minOf((end - pos).toLong(), maxLineChars.toLong(), maxChars - shownChars).toInt()
                shown += detail.substring(pos, pos + take)
                shownChars += take
                omittedChars += (end - pos) - take
                if (newline >= length) return ExpandedLogPreview(shown, 0, omittedChars)
                pos = newline + 1
                if (shown.size >= maxLines || shownChars >= maxChars) break
            }
            return ExpandedLogPreview(shown, countLines(detail, pos), omittedChars + (length - pos))
        }

        private fun countLines(detail: String, from: Int): Int {
            var count = 1
            var i = from
            while (true) {
                i = detail.indexOf('\n', i)
                if (i < 0) return count
                count++
                i++
            }
        }
    }
}
