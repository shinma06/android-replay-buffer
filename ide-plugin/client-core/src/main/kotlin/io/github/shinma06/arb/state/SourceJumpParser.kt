package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.CrashMarker
import io.github.shinma06.arb.model.ScreenSpan

/**
 * Pure PC-side source navigation target parsed from Android logcat stack traces,
 * crash markers, or Activity screen spans. Requires zero device interaction.
 */
data class SourceJumpTarget(
    val displayLabel: String,
    val classFqn: String? = null,
    val shortClassName: String? = null,
    val fileName: String? = null,
    val lineNumber: Int? = null,
) {
    val isResolvable: Boolean
        get() = !classFqn.isNullOrBlank() || !shortClassName.isNullOrBlank() || !fileName.isNullOrBlank()
}

/**
 * One non-framework stack-trace frame extracted from a multi-line log message, together with
 * its inclusive character span (`startOffset..endOffset`) inside the original text so expanded
 * log rows can render each frame as an individually clickable link.
 */
data class ParsedStackFrame(
    val target: SourceJumpTarget,
    val startOffset: Int,
    val endOffset: Int,
) {
    /** Inclusive character range matching `text.substring(range)`. */
    val range: IntRange get() = startOffset..endOffset

    /** Exclusive end offset for span builders that use `[start, end)` semantics. */
    val endOffsetExclusive: Int get() = endOffset + 1
}

/**
 * Bounded LRU cache for lazy [SourceJumpParser.parseLogText] resolution on visible log rows.
 * Caches negative (`null`) results as well as hits so scrolling over plain log lines stays O(1).
 */
class LazySourceJumpCache(val maxEntries: Int = 500) {
    init {
        require(maxEntries >= 1) { "maxEntries must be >= 1, got $maxEntries" }
    }

    private val lock = Any()
    private val cache = object : LinkedHashMap<String, Any>(minOf(maxEntries, 64) * 2, 0.75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Any>?): Boolean =
            size > maxEntries
    }

    @Volatile
    private var hits: Long = 0L

    @Volatile
    private var misses: Long = 0L

    val size: Int
        get() = synchronized(lock) { cache.size }

    val cacheHits: Long
        get() = hits

    val cacheMisses: Long
        get() = misses

    fun resolveLogText(text: String): SourceJumpTarget? {
        if (text.isBlank()) return null
        synchronized(lock) {
            val cached = cache[text]
            if (cached != null) {
                hits++
                return if (cached === NULL_SENTINEL) null else cached as SourceJumpTarget
            }
        }
        val parsed = SourceJumpParser.parseLogText(text)
        synchronized(lock) {
            misses++
            cache[text] = parsed ?: NULL_SENTINEL
        }
        return parsed
    }

    fun resolve(row: SyncedEventRow): SourceJumpTarget? {
        row.sourceJumpTarget?.let { return it }
        if (row.kind != SyncedEventKind.LOG) return null
        return resolveLogText(row.detail)
    }

    fun clear() {
        synchronized(lock) {
            cache.clear()
            hits = 0L
            misses = 0L
        }
    }

    private companion object {
        val NULL_SENTINEL = Any()
    }
}

/**
 * Deterministic parser for Java/Kotlin stack-trace frames, file:line references,
 * Activity screen spans, and Android crash markers.
 */
object SourceJumpParser {
    // Matches: "at com.example.app.ui.CheckoutViewModel.submit(CheckoutViewModel.kt:84)"
    // or "at com.example.app.Foo$Bar.invoke(Foo.kt:12)"
    private val STACK_FRAME_REGEX = Regex(
        """(?:^|\s)at\s+([A-Za-z_][A-Za-z0-9_$.]*)\.([A-Za-z0-9_<>$]+)\(([^():\s]+\.(?:kt|java|kts)):(\d+)\)""",
    )

    // Matches standalone "(LoginActivity.kt:42)" or "CheckoutActivity.java:108"
    private val FILE_LINE_REGEX = Regex(
        """\b([A-Z][A-Za-z0-9_]*\.(?:kt|java)):(\d+)\b""",
    )

    // Matches FQN ending in an Activity/Fragment/ViewModel/Service class token in log text
    private val FQN_CLASS_REGEX = Regex(
        """\b((?:[a-z][a-z0-9_]*\.){2,}[A-Z][A-Za-z0-9_]*)(?:\$[A-Za-z0-9_]+)?\b""",
    )

    fun fromScreenSpan(span: ScreenSpan): SourceJumpTarget = SourceJumpTarget(
        displayLabel = span.shortName,
        classFqn = span.activityName.substringBefore('$'),
        shortClassName = span.shortName.substringBefore('$'),
    )

    fun fromCrashMarker(marker: CrashMarker): SourceJumpTarget {
        parseLogText(marker.message)?.let { return it }
        val cleanClass = marker.exceptionClass.substringBefore('$').trim()
        val shortName = cleanClass.substringAfterLast('.')
        return SourceJumpTarget(
            displayLabel = shortName.ifEmpty { marker.processName },
            classFqn = cleanClass.takeIf { it.contains('.') },
            shortClassName = shortName.takeIf { it.isNotEmpty() },
        )
    }

    /**
     * Extracts every non-framework stack frame from a single- or multi-line stack trace in
     * appearance order, preserving the exact inclusive character range (`startOffset..endOffset`)
     * starting at `"at "` through the closing `")"`.
     */
    fun parseAllStackFrames(text: String): List<ParsedStackFrame> {
        if (text.isBlank()) return emptyList()
        val out = mutableListOf<ParsedStackFrame>()
        for (match in STACK_FRAME_REGEX.findAll(text)) {
            val rawClass = match.groupValues[1]
            if (isSystemNoiseClass(rawClass)) continue
            var start = match.range.first
            val end = match.range.last
            while (start <= end && text[start].isWhitespace()) {
                start++
            }
            out.add(
                ParsedStackFrame(
                    target = buildStackFrameTarget(rawClass, match.groupValues[3], match.groupValues[4]),
                    startOffset = start,
                    endOffset = end,
                ),
            )
        }
        return out
    }

    fun parseLogText(text: String): SourceJumpTarget? {
        if (text.isBlank()) return null

        STACK_FRAME_REGEX.findAll(text).firstOrNull { !isSystemNoiseClass(it.groupValues[1]) }?.let { m ->
            return buildStackFrameTarget(m.groupValues[1], m.groupValues[3], m.groupValues[4])
        }

        // Stack frames were present but all framework noise: no fallback to a framework file:line.
        if (STACK_FRAME_REGEX.containsMatchIn(text)) return null

        FILE_LINE_REGEX.find(text)?.let { m ->
            val fileName = m.groupValues[1]
            val line = m.groupValues[2].toIntOrNull()?.takeIf { it > 0 }
            val shortName = fileName.substringBeforeLast('.')
            val label = if (line != null) "$fileName:$line" else fileName
            return SourceJumpTarget(
                displayLabel = label,
                shortClassName = shortName,
                fileName = fileName,
                lineNumber = line,
            )
        }

        FQN_CLASS_REGEX.findAll(text).firstOrNull { !isSystemNoiseClass(it.groupValues[1]) }?.let { m ->
            val fqn = m.groupValues[1]
            val shortName = fqn.substringAfterLast('.')
            return SourceJumpTarget(
                displayLabel = shortName,
                classFqn = fqn,
                shortClassName = shortName,
            )
        }

        return null
    }

    private fun buildStackFrameTarget(rawClass: String, fileName: String, rawLine: String): SourceJumpTarget {
        val outerClass = rawClass.substringBefore('$')
        val line = rawLine.toIntOrNull()?.takeIf { it > 0 }
        val shortName = outerClass.substringAfterLast('.')
        val label = if (line != null) "$fileName:$line" else fileName
        return SourceJumpTarget(
            displayLabel = label,
            classFqn = outerClass,
            shortClassName = shortName.takeIf { it.isNotEmpty() },
            fileName = fileName,
            lineNumber = line,
        )
    }

    internal fun isSystemNoiseClass(fqn: String): Boolean =
        fqn.startsWith("java.") ||
            fqn.startsWith("javax.") ||
            fqn.startsWith("kotlin.") ||
            fqn.startsWith("kotlinx.") ||
            fqn.startsWith("dalvik.") ||
            fqn.startsWith("android.") ||
            fqn.startsWith("androidx.") ||
            fqn.startsWith("com.android.") ||
            fqn.startsWith("com.google.android.") ||
            fqn.startsWith("sun.")
}
