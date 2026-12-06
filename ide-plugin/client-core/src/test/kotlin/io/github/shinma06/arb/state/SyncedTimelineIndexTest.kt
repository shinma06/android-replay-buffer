package io.github.shinma06.arb.state

import io.github.shinma06.arb.state.TimelineTestRows.referenceActiveIndex
import io.github.shinma06.arb.state.TimelineTestRows.row
import org.junit.jupiter.api.Test
import kotlin.random.Random
import kotlin.test.assertContentEquals
import kotlin.test.assertEquals
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Proof that [SyncedTimelineIndex.activeIndexAt] (O(log N)) is identical to the original
 * [activeTimelineItemIndex] (O(N)): the 9 historical cases, boundary cases, and 1,000 seeded
 * random series (reordered times, duplicate times, `null` times, empty, singleton, boundaries)
 * checked against the verbatim reference implementation.
 */
class SyncedTimelineIndexTest {

    private fun index(rows: List<SyncedEventRow>) = SyncedTimelineIndex.build(rows)

    /** Asserts the public legacy function, the reference oracle and the index all agree. */
    private fun assertAllAgree(rows: List<SyncedEventRow>, playhead: Long, tolerance: Long, expected: Int?) {
        assertEquals(expected, referenceActiveIndex(rows, playhead, tolerance), "reference")
        assertEquals(expected, activeTimelineItemIndex(rows, playhead, tolerance), "legacy function")
        assertEquals(expected, index(rows).activeIndexAt(playhead, tolerance), "index")
    }

    // -- the 9 historical ActiveTimelineItemIndexTest cases, through the index ---------------

    @Test
    fun historicalCase1EmptyListReturnsNull() = assertAllAgree(emptyList(), 10L, 1_000_000_000L, null)

    @Test
    fun historicalCase2PlayheadBeforeFirstItemSnapsToNearestWithinTolerance() =
        assertAllAgree(listOf(row(1, 50L), row(2, 100L)), 40L, 30L, 0)

    @Test
    fun historicalCase3PlayheadBeforeFirstItemBeyondToleranceReturnsNull() =
        assertAllAgree(listOf(row(1, 50L), row(2, 100L)), 0L, 10L, null)

    @Test
    fun historicalCase4ExactTimeMatch() =
        assertAllAgree(listOf(row(1, 10L), row(2, 20L), row(3, 30L)), 20L, 1_000_000_000L, 1)

    @Test
    fun historicalCase5BetweenItemsReturnsLatestAtOrBefore() =
        assertAllAgree(listOf(row(1, 10L), row(2, 20L), row(3, 30L)), 25L, 1_000_000_000L, 1)

    @Test
    fun historicalCase6PlayheadPastLastItemReturnsLastRow() =
        assertAllAgree(listOf(row(1, 10L), row(2, 20L), row(3, 30L)), 1_000L, 1_000_000_000L, 2)

    @Test
    fun historicalCase7RowsWithUnknownTimeAreSkipped() =
        assertAllAgree(listOf(row(1, null), row(2, 20L), row(3, null), row(4, 40L)), 25L, 1_000_000_000L, 1)

    @Test
    fun historicalCase8WorksOnAFilteredSubset() =
        assertAllAgree(listOf(row(2, 20L), row(4, 40L)), 45L, 1_000_000_000L, 1)

    @Test
    fun historicalCase9RecomputesAfterPinning() {
        val rows = listOf(row(1, 10L), row(2, 20L), row(3, 30L))
        assertAllAgree(rows, 12L, 1_000_000_000L, 0)
        assertAllAgree(rows, 30L, 1_000_000_000L, 2)
    }

    // -- targeted edge cases -----------------------------------------------------------------

    @Test
    fun duplicateTimesResolveToTheFirstRowInListOrder() {
        val rows = listOf(row(1, 10L), row(2, 20L), row(3, 20L), row(4, 20L), row(5, 30L))
        assertAllAgree(rows, 20L, 5L, 1)
        assertAllAgree(rows, 25L, 5L, 1)
        // Nearest upcoming duplicates: first of the equal times.
        assertAllAgree(listOf(row(1, 50L), row(2, 50L)), 40L, 10L, 0)
    }

    @Test
    fun seqInversionAgainstTimeIsHandled() {
        // seq ascending but media time locally reversed (27b §2.3): list order != time order.
        val rows = listOf(row(1, 100L), row(2, 300L), row(3, 200L), row(4, 400L))
        assertAllAgree(rows, 250L, 1_000L, 2) // best <=250 is time 200 -> row index 2
        assertAllAgree(rows, 300L, 1_000L, 1)
        assertAllAgree(rows, 50L, 100L, 0)
    }

    @Test
    fun toleranceBoundaryIsInclusive() {
        val rows = listOf(row(1, 100L))
        assertAllAgree(rows, 90L, 10L, 0) // dist == tolerance -> included
        assertAllAgree(rows, 89L, 10L, null) // dist == tolerance + 1 -> excluded
        assertAllAgree(rows, 100L, 0L, 0)
    }

    @Test
    fun singleRowAllBranches() {
        val rows = listOf(row(1, 500L))
        assertAllAgree(rows, 499L, 1L, 0)
        assertAllAgree(rows, 500L, 0L, 0)
        assertAllAgree(rows, 501L, 0L, 0)
        assertAllAgree(rows, 0L, 499L, null)
    }

    @Test
    fun allNullTimesYieldNull() {
        val rows = listOf(row(1, null), row(2, null))
        assertAllAgree(rows, 10L, 1_000L, null)
        assertTrue(index(rows).isEmpty)
    }

    @Test
    fun extremeValuesStayConsistent() {
        val rows = listOf(row(1, 0L), row(2, Long.MAX_VALUE), row(3, 5L))
        for (p in listOf(0L, 1L, 4L, 5L, 6L, Long.MAX_VALUE - 1, Long.MAX_VALUE)) {
            for (t in listOf(0L, 1L, 1_000_000_000L, Long.MAX_VALUE)) {
                assertEquals(referenceActiveIndex(rows, p, t), index(rows).activeIndexAt(p, t), "p=$p t=$t")
            }
        }
    }

    @Test
    fun negativeButNonOverflowingDomainMatchesToo() {
        val rows = listOf(row(1, -50L), row(2, -10L), row(3, 20L), row(4, null), row(5, -10L))
        for (p in -60L..30L) {
            for (t in listOf(0L, 5L, 25L, 1_000L)) {
                assertEquals(referenceActiveIndex(rows, p, t), index(rows).activeIndexAt(p, t), "p=$p t=$t")
            }
        }
    }

    @Test
    fun longMinValueTimeIsIgnoredLikeTheReference() {
        val rows = listOf(row(1, Long.MIN_VALUE), row(2, 10L))
        for (p in listOf(0L, 10L, 11L, -5L)) {
            assertEquals(referenceActiveIndex(rows, p, 1_000L), index(rows).activeIndexAt(p, 1_000L), "p=$p")
        }
    }

    @Test
    fun overflowingDistanceIsTreatedAsFarAway() {
        // Out of the reference's domain (its `time - playhead` wraps negative): the index must
        // not return a bogus "nearest" row for it.
        val rows = listOf(row(1, Long.MAX_VALUE))
        assertNull(index(rows).activeIndexAt(-10L, 1_000L))
    }

    @Test
    fun indexArraysArePreExtractedAndSorted() {
        val rows = listOf(row(1, 30L), row(2, null), row(3, 10L), row(4, 20L), row(5, 10L))
        val idx = index(rows)
        assertContentEquals(intArrayOf(2, 4, 3, 0), idx.rowIndices)
        assertContentEquals(longArrayOf(10L, 10L, 20L, 30L), idx.timesNs)
        assertEquals(4, idx.size)
    }

    @Test
    fun alreadySortedInputSkipsSortingAndKeepsRowOrder() {
        val rows = (0 until 100).map { row(it.toLong(), it * 10L) }
        val idx = index(rows)
        assertContentEquals(IntArray(100) { it }, idx.rowIndices)
    }

    @Test
    fun stableSortKeepsTiesInOriginalOrder() {
        val rnd = Random(7)
        val keys = LongArray(500) { rnd.nextLong(0, 20) }
        val vals = IntArray(500) { it }
        val expected = vals.sortedWith(compareBy({ keys[it] }, { it }))
        SyncedTimelineIndex.stableSortByKey(keys, vals)
        assertEquals(expected, vals.toList())
        for (i in 1 until keys.size) assertTrue(keys[i - 1] <= keys[i])
    }

    // -- 1,000 random series vs the oracle ---------------------------------------------------

    @Test
    fun oneThousandRandomSeriesMatchTheReferenceExactly() {
        val rnd = Random(0x41B_C0DE)
        var checks = 0
        repeat(1_000) { seriesNo ->
            val size = when (seriesNo % 10) {
                0 -> 0
                1 -> 1
                else -> rnd.nextInt(2, 60)
            }
            // Small time domain forces duplicate times; some series are reversed / shuffled.
            val domain = if (seriesNo % 3 == 0) 15L else 2_000L
            val baseTimes = LongArray(size) { rnd.nextLong(0, domain) }
            when (seriesNo % 4) {
                0 -> baseTimes.sort() // chronological
                1 -> baseTimes.sortDescending() // fully reversed (seq vs boottime inverted)
                2 -> { // locally inverted neighbours
                    baseTimes.sort()
                    var i = 0
                    while (i + 1 < size) {
                        if (rnd.nextBoolean()) {
                            val t = baseTimes[i]; baseTimes[i] = baseTimes[i + 1]; baseTimes[i + 1] = t
                        }
                        i += 2
                    }
                }
                else -> Unit // random order
            }
            val rows = List(size) { i ->
                val time: Long? = if (rnd.nextInt(5) == 0) null else baseTimes[i]
                row(seq = i.toLong(), mediaTimeNs = time)
            }
            val idx = index(rows)
            val playheads = LinkedHashSet<Long>()
            playheads.add(0L); playheads.add(domain); playheads.add(domain + 1_000_000_000L)
            for (r in rows) r.mediaTimeNs?.let { playheads.add(it); playheads.add(it + 1); if (it > 0) playheads.add(it - 1) }
            repeat(6) { playheads.add(rnd.nextLong(0, domain + 50)) }
            val tolerances = longArrayOf(0L, 1L, 7L, 100L, 1_000_000_000L)
            for (p in playheads) {
                for (tol in tolerances) {
                    val expected = referenceActiveIndex(rows, p, tol)
                    assertEquals(expected, idx.activeIndexAt(p, tol), "series=$seriesNo size=$size p=$p tol=$tol")
                    checks++
                }
            }
            // Public legacy function stays the reference as well.
            val p0 = playheads.first()
            assertEquals(referenceActiveIndex(rows, p0, 1_000_000_000L), activeTimelineItemIndex(rows, p0))
        }
        assertTrue(checks > 20_000, "expected a broad sweep, ran $checks checks")
    }
}
