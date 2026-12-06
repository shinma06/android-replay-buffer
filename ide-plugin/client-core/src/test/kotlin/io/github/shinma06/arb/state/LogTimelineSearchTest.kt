package io.github.shinma06.arb.state

import io.github.shinma06.arb.state.TimelineTestRows.row
import org.junit.jupiter.api.Test
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertFailsWith
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LogTimelineSearchTest {
    private val all = LogLayerVisibility(app = true, interaction = true, otherApp = true, os = true)
    private val duration = 10_000L

    private fun log(
        seq: Long,
        time: Long?,
        detail: String,
        level: String = "I",
        layer: LogLayer = LogLayer.APP,
        tag: String? = "Tag",
        pkg: String? = null,
    ) = row(seq, time, level = level, detail = detail, layer = layer, tag = tag, packageName = pkg)

    private fun eval(
        rows: List<SyncedEventRow>,
        text: String = "",
        visibility: LogLayerVisibility = all,
        caseSensitive: Boolean = false,
        regex: Boolean = false,
        hitsOnly: Boolean = false,
        min: LogSeverityFloor = LogSeverityFloor.VERBOSE,
        buckets: Int = 240,
    ) = LogTimelineSearch.evaluate(
        rows, visibility, LogSearchQuery(text, caseSensitive, regex, hitsOnly, min), duration, buckets,
    )

    private val sample = listOf(
        log(1, 0, "boot completed"),
        log(2, 1_000, "Network ERROR timeout", level = "E"),
        log(3, 2_000, "retrying network", level = "W"),
        log(4, 3_000, "network ok", level = "D"),
        log(5, 9_999, "bye", level = "F"),
    )

    @Test
    fun blankQueryKeepsAllRowsAndHasNoHits() {
        val r = eval(sample)
        assertEquals(5, r.visibleCount)
        assertEquals(0, r.hitCount)
        assertNull(r.regexError)
        assertNull(r.nextHitIndex(0))
        assertNull(r.prevHitIndex(0))
        assertTrue(r.hiddenLayerHitCounts.isEmpty())
    }

    @Test
    fun defaultModeKeepsContextAndOnlyMarksHits() {
        val r = eval(sample, "network")
        assertEquals(5, r.visibleCount, "context rows are never removed")
        assertContentEquals(intArrayOf(1, 2, 3), r.hitRowIndices)
        assertEquals(3, r.hitCount)
        assertEquals(2, r.hitOrdinal(2))
        assertNull(r.hitOrdinal(0))
    }

    @Test
    fun filterToHitsOnlyNarrowsTheList() {
        val r = eval(sample, "network", hitsOnly = true)
        assertEquals(listOf(2L, 3L, 4L), r.visibleRows.map { it.seq })
        assertContentEquals(intArrayOf(0, 1, 2), r.hitRowIndices)
        assertContentEquals(intArrayOf(1, 2, 3), r.visibleSourceIndices)
    }

    @Test
    fun hitsOnlyWithBlankQueryOrBadRegexDoesNotEmptyTheList() {
        assertEquals(5, eval(sample, "", hitsOnly = true).visibleCount)
        val bad = eval(sample, "(", regex = true, hitsOnly = true)
        assertNotNull(bad.regexError)
        assertEquals(5, bad.visibleCount)
    }

    @Test
    fun caseSensitivityIsHonoured() {
        assertEquals(1, eval(sample, "ERROR", caseSensitive = true).hitCount)
        assertEquals(0, eval(sample, "error", caseSensitive = true).hitCount)
        assertEquals(1, eval(sample, "error", caseSensitive = false).hitCount)
    }

    @Test
    fun regexModeMatchesAndNeverThrowsOnBadPatterns() {
        assertEquals(2, eval(sample, "net(work)?\\s+(ok|ERR\\w+)", regex = true).hitCount)
        val broken = listOf("(", "[a-", "*abc", "a{2,1}", "\\")
        for (p in broken) {
            val r = eval(sample, p, regex = true)
            assertNotNull(r.regexError, "pattern <$p> must report an error")
            assertTrue(r.regexError!!.length <= 130)
            assertEquals(0, r.hitCount)
            assertEquals(5, r.visibleCount)
        }
    }

    @Test
    fun invalidRegexAsLiteralTextIsFineWhenRegexModeIsOff() {
        val rows = listOf(log(1, 0, "call foo( now"))
        val r = eval(rows, "foo(", regex = false)
        assertNull(r.regexError)
        assertEquals(1, r.hitCount)
    }

    @Test
    fun compileNeverThrowsAndFlagsInactiveOnError() {
        assertFalse(LogTimelineSearch.compile(LogSearchQuery("(", regex = true)).isActive)
        assertTrue(LogTimelineSearch.compile(LogSearchQuery("abc")).isActive)
        assertFalse(LogTimelineSearch.compile(LogSearchQuery("   ")).isActive)
    }

    @Test
    fun matchRangesForPlainAndRegexAndCase() {
        val plain = LogTimelineSearch.compile(LogSearchQuery("ab"))
        assertEquals(listOf(0..1, 3..4, 6..7), LogTimelineSearch.findMatchRanges("abXabXAB", plain))
        val cs = LogTimelineSearch.compile(LogSearchQuery("ab", caseSensitive = true))
        assertEquals(listOf(0..1, 3..4), LogTimelineSearch.findMatchRanges("abXabXAB", cs))
        val rx = LogTimelineSearch.compile(LogSearchQuery("\\d+", regex = true))
        assertEquals(listOf(2..4, 9..9), LogTimelineSearch.findMatchRanges("id123 x  9", rx))
        assertEquals(emptyList(), LogTimelineSearch.findMatchRanges("", plain))
        assertEquals(emptyList(), LogTimelineSearch.findMatchRanges("abc", LogTimelineSearch.compile(LogSearchQuery(""))))
        // Overlapping needle occurrences are non-overlapping spans.
        assertEquals(listOf(0..1, 2..3), LogTimelineSearch.findMatchRanges("aaaa", LogTimelineSearch.compile(LogSearchQuery("aa"))))
    }

    @Test
    fun zeroLengthRegexMatchesProduceNoSpansOrHits() {
        val c = LogTimelineSearch.compile(LogSearchQuery("x*", regex = true))
        assertEquals(emptyList(), LogTimelineSearch.findMatchRanges("abc", c))
    }

    @Test
    fun matchRangesAreCappedForHugeInputs() {
        val c = LogTimelineSearch.compile(LogSearchQuery("a"))
        assertEquals(CompiledLogQuery.MAX_RANGES, LogTimelineSearch.findMatchRanges("a".repeat(5_000), c).size)
    }

    @Test
    fun searchCoversTitleTagDetailAndPackage() {
        val rows = listOf(
            log(1, 0, "zzz", tag = "AlphaTag"),
            log(2, 1, "needle here"),
            log(3, 2, "zzz", pkg = "com.needle.pkg"),
        )
        assertEquals(1, eval(rows, "alphatag").hitCount)
        assertEquals(1, eval(rows, "needle here").hitCount)
        assertEquals(2, eval(rows, "needle").hitCount)
    }

    // -- layers ------------------------------------------------------------------------------

    private val layered = listOf(
        log(1, 0, "alpha hit", layer = LogLayer.APP),
        log(2, 100, "alpha hit os", layer = LogLayer.OS),
        log(3, 200, "alpha hit os 2", layer = LogLayer.OS),
        log(4, 300, "alpha other", layer = LogLayer.OTHER_APP),
        log(5, 400, "plain", layer = LogLayer.OTHER_APP),
        row(6, 500, kind = SyncedEventKind.TAP, level = "TAP", tag = "Input", layer = LogLayer.INTERACTION),
    )

    @Test
    fun hiddenLayersContributeHitCountsButNoRows() {
        val v = LogLayerVisibility(app = true, interaction = true, otherApp = false, os = false)
        val r = eval(layered, "alpha", visibility = v)
        assertEquals(listOf(1L, 6L), r.visibleRows.map { it.seq })
        assertEquals(1, r.hitCount)
        assertEquals(mapOf(LogLayer.OS to 2, LogLayer.OTHER_APP to 1), r.hiddenLayerHitCounts)
        assertTrue(r.hasHiddenLayerHits)
    }

    @Test
    fun enablingALayerMovesItsHitsIntoTheVisibleList() {
        val v = LogLayerVisibility(app = true, interaction = true, otherApp = false, os = true)
        val r = eval(layered, "alpha", visibility = v)
        assertEquals(3, r.hitCount)
        assertEquals(mapOf(LogLayer.OTHER_APP to 1), r.hiddenLayerHitCounts)
    }

    @Test
    fun noHiddenHitsWithoutAQuery() {
        assertTrue(eval(layered, "", visibility = LogLayerVisibility(otherApp = false, os = false)).hiddenLayerHitCounts.isEmpty())
    }

    @Test
    fun allLayersOffYieldsEmptyVisibleListButStillReportsHiddenHits() {
        val none = LogLayerVisibility(app = false, interaction = false, otherApp = false, os = false)
        val r = eval(layered, "alpha", visibility = none)
        assertEquals(0, r.visibleCount)
        assertEquals(4, r.hiddenLayerHitCounts.values.sum())
        assertNull(r.nextErrorIndex(null))
    }

    // -- severity ----------------------------------------------------------------------------

    @Test
    fun minLevelHidesLowerLevelsButNeverTapsOrCrashesOrUnknownLevels() {
        val rows = listOf(
            log(1, 0, "v", level = "V"),
            log(2, 1, "d", level = "D"),
            log(3, 2, "i", level = "I"),
            log(4, 3, "w", level = "W"),
            log(5, 4, "e", level = "E"),
            log(6, 5, "f", level = "F"),
            log(7, 6, "weird", level = "?"),
            row(8, 7, kind = SyncedEventKind.TAP, level = "TAP"),
            row(9, 8, kind = SyncedEventKind.CRASH, level = "F"),
        )
        fun seqs(min: LogSeverityFloor) = eval(rows, min = min).visibleRows.map { it.seq }
        assertEquals((1L..9L).toList(), seqs(LogSeverityFloor.VERBOSE))
        assertEquals(listOf(2L, 3L, 4L, 5L, 6L, 7L, 8L, 9L), seqs(LogSeverityFloor.DEBUG))
        assertEquals(listOf(3L, 4L, 5L, 6L, 7L, 8L, 9L), seqs(LogSeverityFloor.INFO))
        assertEquals(listOf(4L, 5L, 6L, 7L, 8L, 9L), seqs(LogSeverityFloor.WARN))
        assertEquals(listOf(5L, 6L, 7L, 8L, 9L), seqs(LogSeverityFloor.ERROR))
    }

    @Test
    fun hiddenHitsRespectTheSeverityFloor() {
        val rows = listOf(
            log(1, 0, "alpha", level = "D", layer = LogLayer.OS),
            log(2, 1, "alpha", level = "E", layer = LogLayer.OS),
        )
        val v = LogLayerVisibility(os = false)
        assertEquals(mapOf(LogLayer.OS to 1), eval(rows, "alpha", visibility = v, min = LogSeverityFloor.WARN).hiddenLayerHitCounts)
    }

    @Test
    fun levelRanks() {
        assertEquals(0, LogSeverityFloor.rankOfLevel("v"))
        assertEquals(4, LogSeverityFloor.rankOfLevel("E"))
        assertEquals(5, LogSeverityFloor.rankOfLevel("F"))
        assertEquals(5, LogSeverityFloor.rankOfLevel("A"))
        assertNull(LogSeverityFloor.rankOfLevel("TAP"))
        assertNull(LogSeverityFloor.rankOfLevel(null))
        assertNull(LogSeverityFloor.rankOfLevel(" "))
    }

    // -- errors & navigation -----------------------------------------------------------------

    @Test
    fun errorNavigatorCoversEFAndCrashButNeverWarnings() {
        val rows = listOf(
            log(1, 0, "a", level = "W"),
            log(2, 1, "b", level = "E"),
            log(3, 2, "c", level = "I"),
            log(4, 3, "d", level = "F"),
            row(5, 4, kind = SyncedEventKind.CRASH, level = "F"),
            row(6, 5, kind = SyncedEventKind.TAP, level = "TAP"),
        )
        val r = eval(rows)
        assertContentEquals(intArrayOf(1, 3, 4), r.errorRowIndices)
        assertEquals(3, r.errorCount)
        assertTrue(LogTimelineSearch.isErrorRow(rows[4]))
        assertFalse(LogTimelineSearch.isErrorRow(rows[0]))
    }

    @Test
    fun errorIndicesAreDisplayPositionsOfVisibleRowsOnly() {
        val rows = listOf(
            log(1, 0, "x", level = "E", layer = LogLayer.OS), // hidden
            log(2, 1, "y"),
            log(3, 2, "z", level = "E"),
        )
        val r = eval(rows, visibility = LogLayerVisibility(os = false))
        assertContentEquals(intArrayOf(1), r.errorRowIndices)
    }

    @Test
    fun circularNavigationWrapsInBothDirections() {
        val rows = (0 until 10).map { log(it.toLong(), it * 100L, "n", level = if (it % 4 == 1) "E" else "I") } // errors at 1,5,9
        val r = eval(rows)
        assertContentEquals(intArrayOf(1, 5, 9), r.errorRowIndices)
        assertEquals(1, r.nextErrorIndex(null))
        assertEquals(5, r.nextErrorIndex(1))
        assertEquals(5, r.nextErrorIndex(2))
        assertEquals(1, r.nextErrorIndex(9), "wraps to the first")
        assertEquals(1, r.nextErrorIndex(100), "past the end wraps")
        assertEquals(9, r.prevErrorIndex(null))
        assertEquals(1, r.prevErrorIndex(5))
        assertEquals(5, r.prevErrorIndex(6))
        assertEquals(9, r.prevErrorIndex(1), "wraps to the last")
        assertEquals(9, r.prevErrorIndex(0))
    }

    @Test
    fun hitNavigationStartsFromTheCurrentPosition() {
        val r = eval(sample, "network")
        assertContentEquals(intArrayOf(1, 2, 3), r.hitRowIndices)
        assertEquals(2, r.nextHitIndex(1))
        assertEquals(1, r.nextHitIndex(3))
        assertEquals(1, r.prevHitIndex(2))
        assertEquals(3, r.prevHitIndex(1))
        assertEquals(1, r.nextHitIndex(0))
        assertEquals(3, r.prevHitIndex(4))
    }

    @Test
    fun singleHitNavigatesToItself() {
        val r = eval(sample, "bye")
        assertEquals(4, r.nextHitIndex(4))
        assertEquals(4, r.prevHitIndex(4))
    }

    // -- scrubber ----------------------------------------------------------------------------

    @Test
    fun scrubberBucketsMarkErrorAndHitPositions() {
        val r = eval(sample, "network", buckets = 10) // duration 10_000 -> 1000 ns per bucket
        // errors at t=1000 (bucket 1) and t=9999 (bucket 9)
        assertContentEquals(
            booleanArrayOf(false, true, false, false, false, false, false, false, false, true),
            r.scrubberErrorBuckets,
        )
        // hits at t=1000, 2000, 3000
        assertContentEquals(
            booleanArrayOf(false, true, true, true, false, false, false, false, false, false),
            r.scrubberHitBuckets,
        )
    }

    @Test
    fun scrubberIgnoresRowsWithoutMediaTimeAndHiddenRows() {
        val rows = listOf(
            log(1, null, "alpha", level = "E"),
            log(2, 500, "alpha", level = "E", layer = LogLayer.OS),
        )
        val r = eval(rows, "alpha", visibility = LogLayerVisibility(os = false), buckets = 4)
        assertTrue(r.scrubberErrorBuckets.none { it })
        assertTrue(r.scrubberHitBuckets.none { it })
        assertEquals(1, r.errorCount, "row 1 is still a visible error, just not placeable")
    }

    @Test
    fun bucketMappingBoundaries() {
        assertEquals(-1, LogTimelineSearch.bucketOf(null, 100, 10))
        assertEquals(-1, LogTimelineSearch.bucketOf(5, 0, 10))
        assertEquals(0, LogTimelineSearch.bucketOf(-5, 100, 10))
        assertEquals(0, LogTimelineSearch.bucketOf(0, 100, 10))
        assertEquals(0, LogTimelineSearch.bucketOf(9, 100, 10))
        assertEquals(1, LogTimelineSearch.bucketOf(10, 100, 10))
        assertEquals(9, LogTimelineSearch.bucketOf(99, 100, 10))
        assertEquals(9, LogTimelineSearch.bucketOf(100, 100, 10))
        assertEquals(9, LogTimelineSearch.bucketOf(10_000, 100, 10))
        // No overflow for huge values.
        assertEquals(239, LogTimelineSearch.bucketOf(Long.MAX_VALUE - 1, Long.MAX_VALUE, 240))
        assertEquals(120, LogTimelineSearch.bucketOf(Long.MAX_VALUE / 2, Long.MAX_VALUE, 240))
    }

    @Test
    fun bucketCountMustBePositive() {
        assertFailsWith<IllegalArgumentException> { eval(sample, buckets = 0) }
    }

    @Test
    fun emptyInputsAreSafe() {
        val r = eval(emptyList(), "x")
        assertEquals(0, r.visibleCount)
        assertEquals(0, r.totalRowCount)
        assertEquals(240, r.scrubberErrorBuckets.size)
        assertNull(r.nextErrorIndex(0))
        assertEquals(0, LogSearchResult.EMPTY.totalRowCount)
    }

    @Test
    fun cancellationAbortsEvaluationAndRegexMatching() {
        val rows = (0 until 5_000).map { log(it.toLong(), it.toLong(), "row $it") }
        assertFailsWith<LogSearchCancelledException> {
            LogTimelineSearch.evaluate(rows, all, LogSearchQuery("row"), duration, isCancelled = { true })
        }
        // A long scan stays interruptible *inside* the regex matcher (poll #1 happens at row 0,
        // poll #2 can only come from the matcher's character reads).
        val longRow = listOf(log(1, 0, "b".repeat(100_000)))
        var polls = 0
        assertFailsWith<LogSearchCancelledException> {
            LogTimelineSearch.evaluate(longRow, all, LogSearchQuery("a+c", regex = true), duration, isCancelled = { ++polls > 1 })
        }
        assertTrue(polls >= 2)
    }

    @Test
    fun resultIsDeterministicForTheSameInput() {
        val a = eval(layered, "alpha")
        val b = eval(layered, "alpha")
        assertContentEquals(a.hitRowIndices, b.hitRowIndices)
        assertEquals(a.hiddenLayerHitCounts, b.hiddenLayerHitCounts)
        assertContentEquals(a.visibleSourceIndices, b.visibleSourceIndices)
    }

    // -- audit fixes (M1 / N1 / N2 / S6) ------------------------------------------------------

    @Test
    fun deepRegexNeverEscapesAsStackOverflowOrError() {
        for (n in intArrayOf(4_000, 16_000)) {
            val rows = listOf(log(1, 0, "a".repeat(n)), log(2, 10, "plain"))
            val q = LogSearchQuery(text = "(a|b)*c", regex = true)
            val r = LogTimelineSearch.evaluate(rows, all, q, duration)
            assertEquals(2, r.visibleCount, "rows stay unfiltered on a too-complex regex")
            assertEquals(0, r.hitCount)
            // Either the engine coped (no error) or it degraded safely with the hint.
            assertTrue(r.regexError == null || r.regexError == LogTimelineSearch.REGEX_TOO_COMPLEX_MESSAGE)
            val ranges = LogTimelineSearch.findMatchRanges("a".repeat(n), LogTimelineSearch.compile(q))
            assertTrue(ranges.isEmpty())
        }
    }

    @Test
    fun catastrophicBacktrackingIsCutOffWithAJapaneseHint() {
        val rows = listOf(log(1, 0, "a".repeat(40) + "!"))
        val q = LogSearchQuery(text = "(.*a){12}b", regex = true, filterToHitsOnly = true)
        val r = LogTimelineSearch.evaluate(rows, all, q, duration)
        assertEquals(LogTimelineSearch.REGEX_TOO_COMPLEX_MESSAGE, r.regexError)
        assertEquals("正規表現が複雑すぎるため検索を中断しました", r.regexError)
        assertEquals(1, r.visibleCount, "hits-only is not applied on failure")
        assertTrue(LogTimelineSearch.findMatchRanges("a".repeat(40) + "!", LogTimelineSearch.compile(q)).isEmpty())
    }

    @Test
    fun zeroWidthOnlyRegexProducesNoMeaninglessHits() {
        val rows = listOf(log(1, 0, "no match here"), log(2, 10, "has q inside"), log(3, 20, "qqq"))
        val q = LogSearchQuery(text = "q*", regex = true)
        val r = LogTimelineSearch.evaluate(rows, all, q, duration)
        assertContentEquals(intArrayOf(1, 2), r.hitRowIndices)
        val compiled = LogTimelineSearch.compile(q)
        assertEquals(listOf(4..4), LogTimelineSearch.findMatchRanges("has q inside", compiled))
        assertTrue(LogTimelineSearch.findMatchRanges("no match here", compiled).isEmpty())
    }

    @Test
    fun regexIgnoreCaseIsUnicodeAware() {
        val rows = listOf(log(1, 0, "Ünïcode ÄÖÜ straße"))
        assertEquals(1, eval(rows, "äöü", regex = true).hitCount)
        assertEquals(1, eval(rows, "äöü", regex = false).hitCount)
        assertEquals(0, eval(rows, "äöü", regex = true, caseSensitive = true).hitCount)
    }

    @Test
    fun hitsHiddenOnlyByTheSeverityFloorAreCounted() {
        val rows = listOf(
            log(1, 0, "needle one", level = "D", layer = LogLayer.APP),
            log(2, 10, "needle two", level = "D", layer = LogLayer.OS),
            log(3, 20, "needle three", level = "E", layer = LogLayer.APP),
            log(4, 30, "other", level = "D"),
        )
        val r = eval(rows, "needle", min = LogSeverityFloor.WARN)
        assertEquals(1, r.hitCount)
        assertEquals(2, r.belowSeverityHitCount)
        assertTrue(r.hasBelowSeverityHits)
        assertEquals(0, eval(rows, "needle").belowSeverityHitCount)
        assertEquals(0, eval(rows, "", min = LogSeverityFloor.WARN).belowSeverityHitCount)
    }

    @Test
    fun plainQueryIsTrimmedButRegexIsNot() {
        val rows = listOf(log(1, 0, "NullPointerException thrown"))
        assertEquals(1, eval(rows, "NullPointer ").hitCount)
        assertEquals(1, eval(rows, "  NullPointer").hitCount)
        assertEquals(0, eval(rows, "NullPointer ", regex = true).hitCount, "regex text is used verbatim")
    }

    @Test
    fun publicRowMatchesNeverLeaksRegexOverflow() {
        val long = row(1, 1, level = "I", detail = "a".repeat(200_000), layer = LogLayer.APP, tag = "T")
        val compiled = LogTimelineSearch.compile(LogSearchQuery(text = "(a|b)*c", regex = true))
        assertTrue(compiled.isActive)
        // Neither RegexTooComplexException nor StackOverflowError may escape the public API.
        assertFalse(LogTimelineSearch.rowMatches(long, compiled))
        // A normal match still works.
        val ok = row(2, 2, level = "I", detail = "needle", layer = LogLayer.APP, tag = "T")
        assertTrue(LogTimelineSearch.rowMatches(ok, LogTimelineSearch.compile(LogSearchQuery(text = "need.e", regex = true))))
    }
}
