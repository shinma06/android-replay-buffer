package io.github.shinma06.arb.state

import io.github.shinma06.arb.state.TimelineFollowEvent.PlaybackProgressed
import io.github.shinma06.arb.state.TimelineFollowEvent.LayerToggled
import io.github.shinma06.arb.state.TimelineFollowEvent.LogRowClicked
import io.github.shinma06.arb.state.TimelineFollowEvent.PlaybackStarted
import io.github.shinma06.arb.state.TimelineFollowEvent.PlayheadRowChanged
import io.github.shinma06.arb.state.TimelineFollowEvent.ReturnToPlayheadClicked
import io.github.shinma06.arb.state.TimelineFollowEvent.UserScrolledLog
import io.github.shinma06.arb.state.TimelineFollowEvent.VideoSeekedOrStepped
import io.github.shinma06.arb.state.TimelineTestRows.row
import org.junit.jupiter.api.Test
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

class TimelineFollowStateTest {
    private val following = TimelineFollowState(SyncFollowMode.FOLLOWING, "LOG:5:50", 3)
    private val detached = TimelineFollowState(SyncFollowMode.DETACHED_READING, "LOG:5:50", 3)

    @Test
    fun initialStateFollowsWithNoSelection() {
        val s = TimelineFollowState()
        assertEquals(SyncFollowMode.FOLLOWING, s.mode)
        assertNull(s.selectedRowKey)
        assertNull(s.playheadRowIndex)
        assertTrue(s.mayAutoScrollOnTick)
        assertFalse(detached.mayAutoScrollOnTick)
    }

    @Test
    fun userScrollDetachesAndKeepsSelectionAndPlayhead() {
        val next = reduceTimelineFollow(following, UserScrolledLog)
        assertEquals(SyncFollowMode.DETACHED_READING, next.mode)
        assertEquals(following.selectedRowKey, next.selectedRowKey)
        assertEquals(following.playheadRowIndex, next.playheadRowIndex)
        assertSame(detached, reduceTimelineFollow(detached, UserScrolledLog), "idempotent, no new allocation")
    }

    @Test
    fun videoSeekOrStepReattaches() {
        assertEquals(SyncFollowMode.FOLLOWING, reduceTimelineFollow(detached, VideoSeekedOrStepped).mode)
        assertSame(following, reduceTimelineFollow(following, VideoSeekedOrStepped))
    }

    @Test
    fun returnToPlayheadReattaches() {
        val next = reduceTimelineFollow(detached, ReturnToPlayheadClicked)
        assertEquals(SyncFollowMode.FOLLOWING, next.mode)
        assertEquals(detached.selectedRowKey, next.selectedRowKey, "selection is untouched")
        assertSame(following, reduceTimelineFollow(following, ReturnToPlayheadClicked))
    }

    @Test
    fun rowClickSelectsWithoutChangingModeInEitherMode() {
        val a = reduceTimelineFollow(following, LogRowClicked("LOG:9:90"))
        assertEquals("LOG:9:90", a.selectedRowKey)
        assertEquals(SyncFollowMode.FOLLOWING, a.mode)
        val b = reduceTimelineFollow(detached, LogRowClicked("LOG:9:90"))
        assertEquals("LOG:9:90", b.selectedRowKey)
        assertEquals(SyncFollowMode.DETACHED_READING, b.mode, "clicking must not yank a reader back")
        assertEquals(3, b.playheadRowIndex)
        assertSame(a, reduceTimelineFollow(a, LogRowClicked("LOG:9:90")))
    }

    @Test
    fun playbackStartedFollowsOnlyWhenPlayheadIsVisible() {
        assertEquals(SyncFollowMode.FOLLOWING, reduceTimelineFollow(detached, PlaybackStarted(true)).mode)
        assertEquals(SyncFollowMode.FOLLOWING, reduceTimelineFollow(following, PlaybackStarted(true)).mode)
        assertEquals(SyncFollowMode.DETACHED_READING, reduceTimelineFollow(detached, PlaybackStarted(false)).mode)
        assertEquals(
            SyncFollowMode.DETACHED_READING,
            reduceTimelineFollow(following, PlaybackStarted(false)).mode,
            "playhead offscreen -> never scroll the list",
        )
        assertEquals("LOG:5:50", reduceTimelineFollow(detached, PlaybackStarted(true)).selectedRowKey)
    }

    @Test
    fun layerToggleKeepsEverything() {
        assertSame(following, reduceTimelineFollow(following, LayerToggled))
        assertSame(detached, reduceTimelineFollow(detached, LayerToggled))
    }

    @Test
    fun playheadRowChangeUpdatesOnlyTheIndex() {
        val s = reduceTimelineFollow(detached, PlayheadRowChanged(42))
        assertEquals(42, s.playheadRowIndex)
        assertEquals(SyncFollowMode.DETACHED_READING, s.mode, "a tick never pulls a reader back")
        assertEquals(detached.selectedRowKey, s.selectedRowKey)
        assertNull(reduceTimelineFollow(detached, PlayheadRowChanged(null)).playheadRowIndex)
        assertSame(detached, reduceTimelineFollow(detached, PlayheadRowChanged(3)))
    }

    @Test
    fun readerIsNeverPulledBackByAnyTickOrClickSequence() {
        var s = reduceTimelineFollow(TimelineFollowState(), UserScrolledLog)
        repeat(100) { i ->
            s = reduceTimelineFollow(s, PlayheadRowChanged(i))
            s = reduceTimelineFollow(s, LogRowClicked("LOG:$i:$i"))
            s = reduceTimelineFollow(s, LayerToggled)
            assertEquals(SyncFollowMode.DETACHED_READING, s.mode)
        }
    }

    @Test
    fun reducerIsTotalAndPureOverRandomEventSequences() {
        val rnd = Random(11)
        val events = listOf<TimelineFollowEvent>(
            UserScrolledLog, VideoSeekedOrStepped, ReturnToPlayheadClicked, LogRowClicked("k"),
            PlaybackStarted(true), PlaybackStarted(false), LayerToggled, PlayheadRowChanged(7), PlayheadRowChanged(null),
        )
        repeat(200) {
            var a = TimelineFollowState()
            var b = TimelineFollowState()
            repeat(60) {
                val e = events[rnd.nextInt(events.size)]
                a = reduceTimelineFollow(a, e)
                b = reduceTimelineFollow(b, e)
                assertEquals(a, b, "deterministic")
            }
        }
    }

    // -- anchor re-resolution ------------------------------------------------------------------

    private fun logRow(seq: Long, bt: Long?) = row(seq, bt, boottimeNs = bt)

    @Test
    fun rowKeyIsStableAndPositionIndependent() {
        val r = logRow(7, 123L)
        assertEquals("LOG:7:123", r.rowKey)
        assertEquals("TAP:7:-", row(7, null, kind = SyncedEventKind.TAP, boottimeNs = null).rowKey)
    }

    @Test
    fun exactRowKeyWinsEvenWhenItsPositionShifted() {
        val old = (0 until 10).map { logRow(it.toLong(), it * 100L) }
        val anchor = TimelineViewportAnchor(old[6].rowKey, old[6].boottimeNs, 12)
        // A layer toggle hid the first 4 rows: key 6 moves from index 6 to 2.
        val reflowed = old.drop(4)
        assertEquals(2, resolveAnchorIndexAfterReflow(reflowed, anchor))
    }

    @Test
    fun missingRowFallsBackToNearestBoottime() {
        val rows = listOf(logRow(1, 100L), logRow(2, 200L), logRow(3, 400L), logRow(4, 1_000L))
        fun at(bt: Long) = resolveAnchorIndexAfterReflow(rows, TimelineViewportAnchor("LOG:99:$bt", bt, 0))
        assertEquals(1, at(260L), "closer to 200 than 400")
        assertEquals(2, at(340L), "closer to 400")
        assertEquals(1, at(300L), "exact tie resolves to the earlier row")
        assertEquals(0, at(-50L), "before the first row")
        assertEquals(3, at(5_000L), "after the last row")
    }

    @Test
    fun unmatchedAnchorWithoutBoottimeOrWithEmptyRowsIsNull() {
        val rows = listOf(logRow(1, 100L))
        assertNull(resolveAnchorIndexAfterReflow(rows, TimelineViewportAnchor("LOG:9:9", null, 0)))
        assertNull(resolveAnchorIndexAfterReflow(emptyList(), TimelineViewportAnchor("LOG:1:100", 100L, 0)))
        assertNull(resolveAnchorIndexAfterReflow(rows, null))
        assertNull(resolveAnchorIndexAfterReflow(listOf(logRow(1, null)), TimelineViewportAnchor("LOG:9:9", 5L, 0)))
    }

    @Test
    fun nearestAmongDuplicateBoottimesIsTheFirstRowAndNullBoottimesAreSkipped() {
        val rows = listOf(logRow(1, null), logRow(2, 500L), logRow(3, 500L), logRow(4, 900L))
        assertEquals(1, resolveAnchorIndexAfterReflow(rows, TimelineViewportAnchor("x", 510L, 0)))
        assertEquals(1, resolveAnchorIndexAfterReflow(rows, TimelineViewportAnchor("x", 500L, 0)))
    }

    @Test
    fun anchorIndexMatchesBruteForceNearestOnRandomRowsIncludingUnsortedBoottimes() {
        val rnd = Random(5)
        repeat(300) {
            val n = rnd.nextInt(1, 40)
            val rows = List(n) { i -> logRow(i.toLong(), if (rnd.nextInt(6) == 0) null else rnd.nextLong(0, 500)) }
            val index = TimelineAnchorIndex.build(rows)
            repeat(30) {
                val q = rnd.nextLong(-20, 520)
                val got = index.nearestByBoottime(q)
                val candidates = rows.withIndex().filter { it.value.boottimeNs != null }
                if (candidates.isEmpty()) {
                    assertNull(got)
                } else {
                    val bestDist = candidates.minOf { kotlin.math.abs(it.value.boottimeNs!! - q) }
                    val atBest = candidates.filter { kotlin.math.abs(it.value.boottimeNs!! - q) == bestDist }
                    // earliest time among equally near, then first row at that time
                    val expected = atBest.minWith(compareBy({ it.value.boottimeNs!! }, { it.index })).index
                    assertEquals(expected, got, "q=$q")
                }
            }
        }
    }

    // -- audit fixes (S3 / S4) ---------------------------------------------------------------

    private fun epochRow(seq: Long, bt: Long?, epoch: Int, media: Long) =
        row(seq, media, boottimeNs = bt, epochOrder = epoch, bootId = "boot$epoch")

    @Test
    fun anchorStaysInItsEpochWhenTheAnchorRowDisappears() {
        // Epoch 0 boottimes 5100/9000, epoch 1 boottimes 1000/5000(anchor)/20000.
        val all = listOf(
            epochRow(1, 5_100, 0, 100),
            epochRow(2, 9_000, 0, 200),
            epochRow(3, 1_000, 1, 300),
            epochRow(4, 5_000, 1, 400),
            epochRow(5, 20_000, 1, 500),
        )
        val anchor = TimelineViewportAnchor(all[3].rowKey, all[3].boottimeNs, 0, sourceIndex = 3, epochOrder = 1)
        val kept = listOf(0, 1, 2, 4)
        val reflowed = kept.map { all[it] }
        // sourceIndex first: nearest full-list position is 2 (tie with 4 -> earlier) -> seq 3.
        assertEquals(2, resolveAnchorIndexAfterReflow(reflowed, anchor, visibleSourceIndices = kept.toIntArray()))
        // Without source indices the (epoch, boottime) fallback must also land inside epoch 1.
        val byEpoch = resolveAnchorIndexAfterReflow(reflowed, anchor.copy(sourceIndex = null))
        assertTrue(byEpoch == 2 || byEpoch == 3, "landed on $byEpoch")
        // Epoch-blind legacy anchor reproduces the cross-epoch jump the fix avoids.
        assertEquals(0, resolveAnchorIndexAfterReflow(reflowed, anchor.copy(sourceIndex = null, epochOrder = null)))
    }

    @Test
    fun sourceIndexAnchorSurvivesNullBoottimes() {
        val all = (0 until 6).map { row(it.toLong(), it * 10L, boottimeNs = null) }
        val anchor = TimelineViewportAnchor(all[3].rowKey, null, 0, sourceIndex = 3)
        val kept = intArrayOf(0, 1, 5)
        val reflowed = kept.map { all[it] }
        assertEquals(1, resolveAnchorIndexAfterReflow(reflowed, anchor, visibleSourceIndices = kept))
        assertEquals(2, resolveAnchorIndexAfterReflow(reflowed, anchor.copy(sourceIndex = 5), visibleSourceIndices = kept))
        assertEquals(0, resolveAnchorIndexAfterReflow(reflowed, anchor.copy(sourceIndex = -4), visibleSourceIndices = kept))
        assertNull(resolveAnchorIndexAfterReflow(reflowed, anchor))
    }

    @Test
    fun rowClickSuppressesAutoScrollUntilAnExplicitReleasingEvent() {
        val clicked = reduceTimelineFollow(following, LogRowClicked("LOG:9:90"))
        assertEquals(SyncFollowMode.FOLLOWING, clicked.mode)
        assertTrue(clicked.suppressAutoScrollOnNextPlayheadSync)
        assertFalse(clicked.mayAutoScrollOnTick)
        assertFalse(shouldAutoScroll(clicked, playheadRowVisible = false))

        // The seek triggered by the click itself must not move the list.
        val synced = reduceTimelineFollow(clicked, PlayheadRowChanged(0))
        assertEquals(0, synced.playheadRowIndex)
        assertFalse(shouldAutoScroll(synced, playheadRowVisible = false))

        // Releasing events.
        for (release in listOf(VideoSeekedOrStepped, ReturnToPlayheadClicked)) {
            val s = reduceTimelineFollow(synced, release)
            assertFalse(s.suppressAutoScrollOnNextPlayheadSync)
            assertTrue(shouldAutoScroll(s, playheadRowVisible = false))
            assertFalse(shouldAutoScroll(s, playheadRowVisible = true), "visible playhead row never scrolls")
        }
        val progressed = reduceTimelineFollow(synced, TimelineFollowEvent.PlaybackProgressed(4))
        assertFalse(progressed.suppressAutoScrollOnNextPlayheadSync)
        assertEquals(4, progressed.playheadRowIndex)
        assertTrue(reduceTimelineFollow(synced, PlaybackStarted(true)).mayAutoScrollOnTick)
        // Clicking in DETACHED_READING keeps the reader detached.
        val d = reduceTimelineFollow(detached, LogRowClicked("LOG:9:90"))
        assertEquals(SyncFollowMode.DETACHED_READING, d.mode)
        assertFalse(shouldAutoScroll(d, false))
    }
}
