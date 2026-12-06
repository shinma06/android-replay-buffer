package io.github.shinma06.arb.state

import java.util.concurrent.CancellationException
import java.util.regex.Pattern
import java.util.regex.PatternSyntaxException

/** Minimum log level shown by the severity pill (`V` shows everything, the default). */
enum class LogSeverityFloor(val letter: String, val rank: Int) {
    VERBOSE("V", 0),
    DEBUG("D", 1),
    INFO("I", 2),
    WARN("W", 3),
    ERROR("E", 4),
    ;

    companion object {
        /** Rank of a logcat level letter (`F`/`A` are above `E`); `null` for non-level markers. */
        fun rankOfLevel(level: String?): Int? {
            val c = level?.trim()?.firstOrNull()?.uppercaseChar() ?: return null
            return when (c) {
                'V' -> 0
                'D' -> 1
                'I' -> 2
                'W' -> 3
                'E' -> 4
                'F', 'A' -> 5
                else -> null
            }
        }
    }

    /**
     * `true` when [row] passes this floor. Only `LOG` rows are filtered; crashes always pass (they
     * rank above `E`), and taps/screen transitions carry no severity so they are never hidden.
     * A log whose level cannot be parsed is kept — a row is never dropped on a guess.
     */
    fun accepts(row: SyncedEventRow): Boolean {
        if (rank == 0 || row.kind != SyncedEventKind.LOG) return true
        val r = rankOfLevel(row.level) ?: return true
        return r >= rank
    }
}

/** Search bar state: highlight + prev/next by default, optionally narrowing to hits only. */
data class LogSearchQuery(
    val text: String = "",
    val caseSensitive: Boolean = false,
    val regex: Boolean = false,
    val filterToHitsOnly: Boolean = false,
    val minLevel: LogSeverityFloor = LogSeverityFloor.VERBOSE,
)

/**
 * A [LogSearchQuery] compiled once and reused for the whole row set and for per-row highlight
 * spans. [regexError] is non-null (and [isActive] false) when the regex failed to compile —
 * compilation never throws.
 */
class CompiledLogQuery internal constructor(
    val query: LogSearchQuery,
    private val pattern: Regex?,
    private val needle: String?,
    val regexError: String?,
) {
    /** `true` when there is a non-blank, valid search term. */
    val isActive: Boolean get() = pattern != null || needle != null

    /**
     * Whether [text] contains a non-empty match. A pattern that only matches the empty string
     * (e.g. `q*` on a line without `q`) is not a hit, because it would highlight nothing.
     *
     * @throws RegexTooComplexException when matching overflows the stack or exceeds the read budget
     * @throws LogSearchCancelledException when [checkCancel] throws
     */
    internal fun matches(text: String, checkCancel: () -> Unit): Boolean {
        if (text.isEmpty()) return false
        pattern?.let { p ->
            try {
                val m = p.toPattern().matcher(CancellableCharSequence(text, checkCancel))
                while (m.find()) {
                    if (m.end() > m.start()) return true
                }
                return false
            } catch (_: StackOverflowError) {
                throw RegexTooComplexException()
            }
        }
        val n = needle ?: return false
        return text.contains(n, ignoreCase = !query.caseSensitive)
    }

    /**
     * Inclusive, ordered, non-overlapping, non-empty match ranges (at most [MAX_RANGES]). Never
     * throws: a regex that overflows the stack or exceeds the read budget yields no highlights.
     */
    fun matchRanges(text: String): List<IntRange> {
        if (text.isEmpty() || !isActive) return emptyList()
        val out = ArrayList<IntRange>(4)
        val p = pattern
        if (p != null) {
            try {
                val m = p.toPattern().matcher(CancellableCharSequence(text, {}))
                while (m.find()) {
                    if (m.end() <= m.start()) continue
                    out.add(m.start() until m.end())
                    if (out.size >= MAX_RANGES) break
                }
            } catch (_: StackOverflowError) {
                return emptyList()
            } catch (_: RegexTooComplexException) {
                return emptyList()
            }
            return out
        }
        val n = needle ?: return emptyList()
        var from = 0
        while (from <= text.length - n.length) {
            val at = text.indexOf(n, from, ignoreCase = !query.caseSensitive)
            if (at < 0) break
            out.add(at until at + n.length)
            if (out.size >= MAX_RANGES) break
            from = at + n.length
        }
        return out
    }

    companion object {
        const val MAX_RANGES: Int = 200
    }
}

/** Internal signal: a regex match overflowed the stack or exhausted its read budget. */
internal class RegexTooComplexException : RuntimeException("regex too complex", null, false, false)

/** Thrown through a running regex match when the evaluation is cancelled. */
class LogSearchCancelledException : CancellationException("log search cancelled")

/** A [CharSequence] view that polls a cancellation hook so a catastrophic regex stays interruptible. */
private class CancellableCharSequence(
    private val delegate: String,
    private val checkCancel: () -> Unit,
    private val budget: ReadBudget = ReadBudget(),
) : CharSequence {
    /** Shared by sub-sequences so one match attempt has a single read allowance. */
    class ReadBudget(var remaining: Long = MAX_READS_PER_MATCH)

    override val length: Int get() = delegate.length
    override fun get(index: Int): Char {
        val left = --budget.remaining
        if (left < 0) throw RegexTooComplexException()
        if ((left and 0x3FFF) == 0L) checkCancel()
        return delegate[index]
    }
    override fun subSequence(startIndex: Int, endIndex: Int): CharSequence =
        CancellableCharSequence(delegate.substring(startIndex, endIndex), checkCancel, budget)
    override fun toString(): String = delegate

    private companion object {
        /** Catastrophic backtracking guard: ~100 ms of regex work per text, far above normal use. */
        const val MAX_READS_PER_MATCH: Long = 10_000_000L
    }
}

/**
 * Immutable outcome of [LogTimelineSearch.evaluate]. All `*Indices` are positions in
 * [visibleRows] (display positions), ascending.
 */
class LogSearchResult(
    val query: LogSearchQuery,
    /** Short message when the regex was invalid (rows are then shown unfiltered), else `null`. */
    val regexError: String?,
    /** Rows to display: visible layers, severity floor and (only if requested) hits only. */
    val visibleRows: List<SyncedEventRow>,
    /** Positions in the *input* list of each visible row (same length/order as [visibleRows]). */
    val visibleSourceIndices: IntArray,
    val hitRowIndices: IntArray,
    /** Hits found in layers that are currently switched off, e.g. `{OS: 12}`; zero-count layers omitted. */
    val hiddenLayerHitCounts: Map<LogLayer, Int>,
    val errorRowIndices: IntArray,
    val scrubberErrorBuckets: BooleanArray,
    val scrubberHitBuckets: BooleanArray,
    val totalRowCount: Int,
    /**
     * Search hits (in any layer) removed only because [LogSearchQuery.minLevel] hides their level.
     * Lets the UI explain "0 hits" as "N more below the severity floor".
     */
    val belowSeverityHitCount: Int = 0,
) {
    val visibleCount: Int get() = visibleRows.size
    val hitCount: Int get() = hitRowIndices.size
    val errorCount: Int get() = errorRowIndices.size
    val hasHiddenLayerHits: Boolean get() = hiddenLayerHitCounts.isNotEmpty()
    val hasBelowSeverityHits: Boolean get() = belowSeverityHitCount > 0

    /** Circular next hit strictly after [current] (`null` current = before the first row). */
    fun nextHitIndex(current: Int?): Int? = circularNext(hitRowIndices, current)

    fun prevHitIndex(current: Int?): Int? = circularPrev(hitRowIndices, current)

    fun nextErrorIndex(current: Int?): Int? = circularNext(errorRowIndices, current)

    fun prevErrorIndex(current: Int?): Int? = circularPrev(errorRowIndices, current)

    /** 1-based ordinal of [displayIndex] among the hits (`3` in `3 / 24`), or `null` if it is not a hit. */
    fun hitOrdinal(displayIndex: Int): Int? {
        val pos = hitRowIndices.binarySearch(displayIndex)
        return if (pos >= 0) pos + 1 else null
    }

    companion object {
        val EMPTY = LogSearchResult(
            query = LogSearchQuery(),
            regexError = null,
            visibleRows = emptyList(),
            visibleSourceIndices = IntArray(0),
            hitRowIndices = IntArray(0),
            hiddenLayerHitCounts = emptyMap(),
            errorRowIndices = IntArray(0),
            scrubberErrorBuckets = BooleanArray(0),
            scrubberHitBuckets = BooleanArray(0),
            totalRowCount = 0,
        )

        internal fun circularNext(sorted: IntArray, current: Int?): Int? {
            if (sorted.isEmpty()) return null
            if (current == null) return sorted[0]
            // First element strictly greater than current.
            var lo = 0
            var hi = sorted.size
            while (lo < hi) {
                val mid = (lo + hi) ushr 1
                if (sorted[mid] <= current) lo = mid + 1 else hi = mid
            }
            return if (lo < sorted.size) sorted[lo] else sorted[0]
        }

        internal fun circularPrev(sorted: IntArray, current: Int?): Int? {
            if (sorted.isEmpty()) return null
            if (current == null) return sorted[sorted.size - 1]
            // Last element strictly less than current.
            var lo = 0
            var hi = sorted.size
            while (lo < hi) {
                val mid = (lo + hi) ushr 1
                if (sorted[mid] < current) lo = mid + 1 else hi = mid
            }
            return if (lo > 0) sorted[lo - 1] else sorted[sorted.size - 1]
        }
    }
}

/**
 * Context-preserving log search (design 28 §1.4). By default no row is removed by the query: hits
 * are highlighted and reachable with prev/next; [LogSearchQuery.filterToHitsOnly] narrows the list.
 * Pure Kotlin, deterministic, single pass over the rows (plus one regex/substring test per row).
 */
object LogTimelineSearch {
    const val DEFAULT_SCRUBBER_BUCKETS: Int = 240
    private const val CANCEL_POLL_ROWS: Int = 1024
    private const val MAX_REGEX_ERROR_LENGTH: Int = 120
    internal const val REGEX_TOO_COMPLEX_MESSAGE: String = "正規表現が複雑すぎるため検索を中断しました"

    /** Compiles [query]; never throws. A blank `text` yields an inactive query without error. */
    fun compile(query: LogSearchQuery): CompiledLogQuery {
        val text = query.text
        if (text.isBlank()) return CompiledLogQuery(query, null, null, null)
        if (!query.regex) return CompiledLogQuery(query, null, text.trim(), null)
        return try {
            val flags = if (query.caseSensitive) 0 else Pattern.CASE_INSENSITIVE or Pattern.UNICODE_CASE
            CompiledLogQuery(query, Pattern.compile(text, flags).toRegex(), null, null)
        } catch (e: PatternSyntaxException) {
            CompiledLogQuery(query, null, null, shortRegexError(e))
        } catch (e: IllegalArgumentException) {
            CompiledLogQuery(query, null, null, shortRegexError(e))
        } catch (e: StackOverflowError) {
            CompiledLogQuery(query, null, null, REGEX_TOO_COMPLEX_MESSAGE)
        }
    }

    /** Highlight spans of [compiledQuery] in [text] (inclusive ranges, ascending, non-overlapping). */
    fun findMatchRanges(text: String, compiledQuery: CompiledLogQuery): List<IntRange> =
        compiledQuery.matchRanges(text)

    /**
     * Whether [row] matches [compiled]. Never throws: a regex that overflows the stack or exceeds the
     * read budget is treated as "no match" (the same safe outcome [matchRanges] has).
     */
    fun rowMatches(row: SyncedEventRow, compiled: CompiledLogQuery): Boolean =
        try {
            rowMatches(row, compiled) { }
        } catch (_: RegexTooComplexException) {
            false
        } catch (_: StackOverflowError) {
            false
        }

    private fun rowMatches(row: SyncedEventRow, compiled: CompiledLogQuery, checkCancel: () -> Unit): Boolean =
        compiled.matches(row.title, checkCancel) ||
            compiled.matches(row.detail, checkCancel) ||
            (row.tag?.let { compiled.matches(it, checkCancel) } == true) ||
            (row.packageName?.let { compiled.matches(it, checkCancel) } == true)

    /**
     * Evaluates the whole row set in one pass.
     *
     * @param allRows complete, classified, time-ordered rows (layer already assigned)
     * @param visibility which [LogLayer]s are shown
     * @param durationNs video duration used to bucket rows for the scrubber markers
     * @param isCancelled polled periodically (and inside regex matching); `true` aborts with
     *   [LogSearchCancelledException]
     */
    fun evaluate(
        allRows: List<SyncedEventRow>,
        visibility: LogLayerVisibility,
        query: LogSearchQuery,
        durationNs: Long,
        scrubberBucketCount: Int = DEFAULT_SCRUBBER_BUCKETS,
        isCancelled: () -> Boolean = { false },
    ): LogSearchResult {
        val compiled = compile(query)
        return evaluate(allRows, visibility, compiled, durationNs, scrubberBucketCount, isCancelled)
    }

    fun evaluate(
        allRows: List<SyncedEventRow>,
        visibility: LogLayerVisibility,
        compiled: CompiledLogQuery,
        durationNs: Long,
        scrubberBucketCount: Int = DEFAULT_SCRUBBER_BUCKETS,
        isCancelled: () -> Boolean = { false },
    ): LogSearchResult {
        require(scrubberBucketCount >= 1) { "scrubberBucketCount must be >= 1, got $scrubberBucketCount" }
        return try {
            evaluateRows(allRows, visibility, compiled, durationNs, scrubberBucketCount, isCancelled)
        } catch (_: RegexTooComplexException) {
            // Catastrophic or too-deep regex: never crash; show the rows unfiltered with a hint.
            val fallback = CompiledLogQuery(compiled.query, null, null, REGEX_TOO_COMPLEX_MESSAGE)
            evaluateRows(allRows, visibility, fallback, durationNs, scrubberBucketCount, isCancelled)
        }
    }

    private fun evaluateRows(
        allRows: List<SyncedEventRow>,
        visibility: LogLayerVisibility,
        compiled: CompiledLogQuery,
        durationNs: Long,
        scrubberBucketCount: Int,
        isCancelled: () -> Boolean,
    ): LogSearchResult {
        val query = compiled.query
        val active = compiled.isActive
        val hitsOnly = query.filterToHitsOnly && active
        val checkCancel = { if (isCancelled()) throw LogSearchCancelledException() }

        val visibleRows = ArrayList<SyncedEventRow>(allRows.size)
        val visibleSource = IntList(allRows.size)
        val hits = IntList(16)
        val errors = IntList(16)
        val errorBuckets = BooleanArray(scrubberBucketCount)
        val hitBuckets = BooleanArray(scrubberBucketCount)
        val hiddenHits = IntArray(LogLayer.entries.size)
        var belowSeverityHits = 0

        for (i in allRows.indices) {
            if ((i and (CANCEL_POLL_ROWS - 1)) == 0) checkCancel()
            val row = allRows[i]
            if (!query.minLevel.accepts(row)) {
                if (active && rowMatches(row, compiled, checkCancel)) belowSeverityHits++
                continue
            }
            val layerVisible = visibility.isVisible(row.layer)
            if (!layerVisible) {
                if (active && rowMatches(row, compiled, checkCancel)) hiddenHits[row.layer.ordinal]++
                continue
            }
            val isHit = active && rowMatches(row, compiled, checkCancel)
            if (hitsOnly && !isHit) continue

            val display = visibleRows.size
            visibleRows.add(row)
            visibleSource.add(i)
            val bucket = bucketOf(row.mediaTimeNs, durationNs, scrubberBucketCount)
            if (isHit) {
                hits.add(display)
                if (bucket >= 0) hitBuckets[bucket] = true
            }
            if (isErrorRow(row)) {
                errors.add(display)
                if (bucket >= 0) errorBuckets[bucket] = true
            }
        }

        val hiddenMap = LinkedHashMap<LogLayer, Int>(4)
        for (layer in LogLayer.entries) {
            val n = hiddenHits[layer.ordinal]
            if (n > 0) hiddenMap[layer] = n
        }

        return LogSearchResult(
            query = query,
            regexError = compiled.regexError,
            visibleRows = visibleRows,
            visibleSourceIndices = visibleSource.toIntArray(),
            hitRowIndices = hits.toIntArray(),
            hiddenLayerHitCounts = hiddenMap,
            errorRowIndices = errors.toIntArray(),
            scrubberErrorBuckets = errorBuckets,
            scrubberHitBuckets = hitBuckets,
            totalRowCount = allRows.size,
            belowSeverityHitCount = belowSeverityHits,
        )
    }

    /** `E` / `F` logs and crash rows — never `W`. */
    fun isErrorRow(row: SyncedEventRow): Boolean = when (row.kind) {
        SyncedEventKind.CRASH -> true
        SyncedEventKind.LOG -> (LogSeverityFloor.rankOfLevel(row.level) ?: -1) >= LogSeverityFloor.ERROR.rank
        SyncedEventKind.TAP, SyncedEventKind.SCREEN_TRANSITION -> false
    }

    /** Maps a media time onto `0 until bucketCount` over `[0, durationNs]`; `-1` when unknown. */
    fun bucketOf(timeNs: Long?, durationNs: Long, bucketCount: Int): Int {
        if (timeNs == null || durationNs <= 0L || bucketCount <= 0) return -1
        if (timeNs <= 0L) return 0
        if (timeNs >= durationNs) return bucketCount - 1
        val scaled = try {
            Math.multiplyExact(timeNs, bucketCount.toLong()) / durationNs
        } catch (_: ArithmeticException) {
            (timeNs.toDouble() / durationNs.toDouble() * bucketCount).toLong()
        }
        return scaled.toInt().coerceIn(0, bucketCount - 1)
    }

    private fun shortRegexError(e: Exception): String {
        val first = (e.message ?: "正規表現が不正です").lineSequence().firstOrNull()?.trim().orEmpty()
        val text = first.ifEmpty { "正規表現が不正です" }
        return if (text.length > MAX_REGEX_ERROR_LENGTH) text.substring(0, MAX_REGEX_ERROR_LENGTH) + "…" else text
    }

    /** Minimal growable primitive int list (avoids boxing 200k indices). */
    private class IntList(initial: Int) {
        private var data = IntArray(maxOf(initial, 16))
        private var size = 0
        fun add(v: Int) {
            if (size == data.size) data = data.copyOf(data.size * 2)
            data[size++] = v
        }
        fun toIntArray(): IntArray = data.copyOf(size)
    }
}
