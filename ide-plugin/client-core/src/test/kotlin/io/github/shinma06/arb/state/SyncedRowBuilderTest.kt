package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.AudioStreamMeta
import io.github.shinma06.arb.model.AvOffsetStatus
import io.github.shinma06.arb.model.BundleFormat
import io.github.shinma06.arb.model.CrashMarker
import io.github.shinma06.arb.model.EpochSpan
import io.github.shinma06.arb.model.LogCompleteness
import io.github.shinma06.arb.model.LogRecord
import io.github.shinma06.arb.model.LogcatStreamMeta
import io.github.shinma06.arb.model.Provenance
import io.github.shinma06.arb.model.RecordBucket
import io.github.shinma06.arb.model.ScreenSpan
import io.github.shinma06.arb.model.StreamStatus
import io.github.shinma06.arb.model.StreamsSummary
import io.github.shinma06.arb.model.TapRecord
import io.github.shinma06.arb.model.TimeAlignment
import io.github.shinma06.arb.model.TimelineSummaryResponse
import io.github.shinma06.arb.model.TimestampSemantics
import io.github.shinma06.arb.model.UnanchoredSummary
import io.github.shinma06.arb.model.VideoStreamMeta
import org.junit.jupiter.api.Test
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertSame
import kotlin.test.assertTrue

/**
 * [TapCorrelationIndex] (O(N + T)) must reproduce the historical nested-loop correlation exactly,
 * and the builder must keep every [LogRecord] metadata field, intern strings and stay lazy about
 * source jumps unless asked otherwise.
 */
class SyncedRowBuilderTest {

    private data class RefTap(val num: Int, val bootId: String?, val bt: Long)

    /** Verbatim copy of the pre-refactor O(N·T) algorithm. */
    private fun referenceCorrelation(taps: List<RefTap>, logBootId: String?, bt: Long, window: Long): Int? {
        var bestTap: Int? = null
        var bestDelta = Long.MAX_VALUE
        for (entry in taps) {
            if (logBootId != null && entry.bootId != null && logBootId != entry.bootId) continue
            val delta = bt - entry.bt
            if (delta in 0L..window && delta < bestDelta) {
                bestDelta = delta
                bestTap = entry.num
            }
        }
        return bestTap
    }

    private fun index(taps: List<RefTap>): TapCorrelationIndex =
        TapCorrelationIndex.fromEntries(taps.map { TapCorrelationIndex.Entry(it.num, it.bootId, it.bt) })

    @Test
    fun emptyTapsNeverCorrelate() {
        assertNull(TapCorrelationIndex.fromEntries(emptyList()).correlate("b", 100L, 300L))
        assertNull(TapCorrelationIndex.fromEntries(emptyList()).correlate(null, 100L, 300L))
    }

    @Test
    fun correlationWindowBoundariesAreInclusiveAndDirectional() {
        val idx = index(listOf(RefTap(1, "b", 1_000L)))
        assertEquals(1, idx.correlate("b", 1_000L, 300L), "delta 0 is inside")
        assertEquals(1, idx.correlate("b", 1_300L, 300L), "delta == window is inside")
        assertNull(idx.correlate("b", 1_301L, 300L), "delta window+1 is outside")
        assertNull(idx.correlate("b", 999L, 300L), "log BEFORE the tap never correlates")
    }

    @Test
    fun nearestPrecedingTapWinsAndTiesGoToTheLowestTapNumber() {
        val taps = listOf(RefTap(1, "b", 100L), RefTap(2, "b", 200L), RefTap(3, "b", 200L), RefTap(4, "b", 150L))
        val idx = index(taps)
        assertEquals(2, idx.correlate("b", 250L, 300L), "taps 2 and 3 tie at t=200 -> lowest number")
        assertEquals(4, idx.correlate("b", 190L, 300L))
        assertEquals(1, idx.correlate("b", 120L, 300L))
    }

    @Test
    fun bootEpochRulesMatchTheReference() {
        val taps = listOf(RefTap(1, "a", 100L), RefTap(2, "b", 100L), RefTap(3, null, 90L))
        val idx = index(taps)
        assertEquals(1, idx.correlate("a", 150L, 300L), "same boot wins on delta tie (lowest num)")
        assertEquals(2, idx.correlate("b", 150L, 300L))
        assertEquals(3, idx.correlate("c", 150L, 300L), "tap with unknown boot is visible to every boot")
        assertEquals(1, idx.correlate(null, 150L, 300L), "log without boot sees all taps")
    }

    @Test
    fun randomOrderedAndShuffledQueriesMatchTheNestedLoopReference() {
        val rnd = Random(300)
        repeat(300) { round ->
            val boots = listOf(null, "a", "b", "c")
            val taps = List(rnd.nextInt(0, 40)) { i ->
                RefTap(i + 1, boots[rnd.nextInt(boots.size)], rnd.nextLong(0, 4_000))
            }
            val idx = index(taps)
            val queries = List(150) { boots[rnd.nextInt(boots.size)] to rnd.nextLong(0, 4_400) }
            val ordered = queries.sortedBy { it.second } // two-pointer sweep path
            val shuffled = queries.shuffled(rnd) // binary-search fallback path
            val window = listOf(0L, 50L, 300L, 1_000L)[round % 4]
            for ((boot, bt) in ordered + shuffled) {
                assertEquals(
                    referenceCorrelation(taps, boot, bt, window),
                    idx.correlate(boot, bt, window),
                    "round=$round boot=$boot bt=$bt window=$window",
                )
            }
        }
    }

    // ---------------------------------------------------------------------------------------
    // Builder integration
    // ---------------------------------------------------------------------------------------

    private fun summary(): TimelineSummaryResponse = TimelineSummaryResponse(
        bundleId = "b-w2",
        path = "/tmp/b-w2",
        format = BundleFormat.V2,
        isLegacy = false,
        createdAtUtc = "2026-12-06T10:00:00Z",
        provenance = Provenance.Original,
        streams = StreamsSummary(
            video = VideoStreamMeta(StreamStatus.PRESENT, 100L, false, TimestampSemantics.VIDEO_ENCODER_INPUT_ESTIMATE),
            audio = AudioStreamMeta(StreamStatus.PRESENT, AvOffsetStatus.CALIBRATED, 0L),
            logcat = LogcatStreamMeta(StreamStatus.PRESENT, LogCompleteness.VERIFIED_NO_OVERFLOW, 0L),
        ),
        unanchoredSummary = UnanchoredSummary(0L, 0L),
        epochs = listOf(EpochSpan("boot-1", 10_000_000_000L, 20_000_000_000L)),
        frameCount = 100,
        keyframeCount = 5,
        logMainCount = 0,
        logUnanchoredCount = 0,
        tapMainCount = 0,
        tapUnanchoredCount = 0,
        discontinuityCount = 0,
    )

    private fun anchored(bootId: String, bt: Long, sem: TimestampSemantics = TimestampSemantics.LOGCAT_DEVICE_READ_BOOTTIME) =
        TimeAlignment.Anchored(bootId, bt, 1_000_000L, sem)

    private fun log(
        seq: Long,
        bt: Long,
        bootId: String = "boot-1",
        level: String? = "I",
        tag: String? = "Tag",
        message: String = "msg",
        pid: Int? = null,
        tid: Int? = null,
        uid: Long? = null,
        pkg: String? = null,
        ts: String? = null,
    ) = LogRecord(
        seq = seq,
        bootId = bootId,
        pcIngestContNs = bt,
        alignment = anchored(bootId, bt),
        bucket = RecordBucket.MAIN,
        level = level,
        tag = tag,
        pid = pid,
        tid = tid,
        uid = uid,
        packageName = pkg,
        message = message,
        timestampUtc = ts,
    )

    private fun tap(seq: Long, bt: Long, bootId: String = "boot-1") = TapRecord(
        seq = seq,
        bootId = bootId,
        pcIngestContNs = bt,
        alignment = anchored(bootId, bt, TimestampSemantics.INPUT_EVENT_TIME),
        bucket = RecordBucket.MAIN,
        action = "DOWN",
        x = 10.0,
        y = 20.0,
    )

    private fun state(
        logs: List<LogRecord> = emptyList(),
        taps: List<TapRecord> = emptyList(),
        crashes: List<CrashMarker> = emptyList(),
        screens: List<ScreenSpan> = emptyList(),
    ) = TimelineViewerState(
        bundleId = "b-w2",
        path = "/tmp/b-w2",
        format = BundleFormat.V2,
        isLegacy = false,
        leaseId = "l",
        summary = summary(),
        frameCount = 100L,
        mainLogs = logs,
        mainTaps = taps,
        crashes = crashes,
        screens = screens,
    )

    @Test
    fun builderKeepsEveryLogMetadataField() {
        val base = 12_000_000_000L
        val s = state(
            logs = listOf(
                log(
                    seq = 1, bt = base, level = "E", tag = "Net", message = "boom",
                    pid = 4242, tid = 4243, uid = 10_234L, pkg = "com.example.app", ts = "2026-12-06T10:00:02.000Z",
                ),
            ),
        )
        val row = s.buildAllSyncedRows().single()
        assertEquals(4242, row.pid)
        assertEquals(4243, row.tid)
        assertEquals(10_234, row.uid)
        assertEquals("com.example.app", row.packageName)
        assertEquals("2026-12-06T10:00:02.000Z", row.timestampUtc)
        assertEquals(LogLayer.APP, row.layer, "default layer until the classifier runs")
        assertEquals("Net", row.tag)
        assertEquals("E", row.level)
    }

    @Test
    fun missingMetadataStaysNull() {
        val row = state(logs = listOf(log(1, 12_000_000_000L))).buildAllSyncedRows().single()
        assertNull(row.pid)
        assertNull(row.tid)
        assertNull(row.uid)
        assertNull(row.packageName)
        assertNull(row.timestampUtc)
    }

    @Test
    fun crashAndScreenRowsCarryPidAndPackage() {
        val crash = CrashMarker(
            boottimeNs = 13_000_000_000L,
            processName = "com.example.app",
            packageName = "com.example.app",
            pid = 777,
            exceptionClass = "java.lang.IllegalStateException",
            message = "x",
            sourceLogSeq = 99,
        )
        val screen = ScreenSpan(11_000_000_000L, 12_000_000_000L, null, null, "com.example.app", "com.example.app.MainActivity", "MainActivity")
        val rows = state(crashes = listOf(crash), screens = listOf(screen)).buildAllSyncedRows()
        val crashRow = rows.first { it.kind == SyncedEventKind.CRASH }
        assertEquals(777, crashRow.pid)
        assertEquals("com.example.app", crashRow.packageName)
        val screenRow = rows.first { it.kind == SyncedEventKind.SCREEN_TRANSITION }
        assertEquals("com.example.app", screenRow.packageName)
    }

    @Test
    fun tagLevelAndPackageAreInternedAcrossRows() {
        val logs = (1..20).map { i ->
            // `String(chars)` forces distinct instances with equal contents.
            log(
                seq = i.toLong(), bt = 12_000_000_000L + i,
                level = String(charArrayOf('D')),
                tag = String("NetworkClient".toCharArray()),
                pkg = String("com.example.app".toCharArray()),
            )
        }
        val rows = state(logs = logs).buildAllSyncedRows()
        val first = rows.first()
        for (r in rows) {
            assertSame(first.tag, r.tag)
            assertSame(first.level, r.level)
            assertSame(first.packageName, r.packageName)
            assertSame(first.tag, r.title)
        }
        val pool = StringPool()
        val a = pool.intern(String("x".toCharArray()))
        val b = pool.intern(String("x".toCharArray()))
        assertSame(a, b)
        assertEquals(1, pool.size)
        assertNull(pool.intern(null))
    }

    @Test
    fun stringPoolIsBoundedAndStillReturnsValues() {
        val pool = StringPool(maxEntries = 2)
        pool.intern("a"); pool.intern("b")
        assertEquals("c", pool.intern("c"))
        assertEquals(2, pool.size)
        assertEquals("a", pool.internNonNull("a"))
    }

    @Test
    fun sourceJumpIsLazyUnlessRequestedAndLegacyBuilderStaysEager() {
        val msg = "Clicked submit at com.example.shop.CheckoutViewModel.submit(CheckoutViewModel.kt:84)"
        val s = state(logs = listOf(log(1, 12_000_000_000L, message = msg)))
        assertNull(s.buildAllSyncedRows().single().sourceJumpTarget, "new pipeline: O(1) construction")
        assertEquals(
            "CheckoutViewModel.kt:84",
            s.buildAllSyncedRows(parseSourceJumpEagerly = true).single().sourceJumpTarget?.displayLabel,
        )
        assertEquals(
            "CheckoutViewModel.kt:84",
            s.buildSyncedEventRows().single().sourceJumpTarget?.displayLabel,
            "legacy signature keeps eager targets",
        )
        val cache = LazySourceJumpCache(500)
        assertEquals("CheckoutViewModel.kt:84", cache.resolve(s.buildAllSyncedRows().single())?.displayLabel)
    }

    @Test
    fun builderCorrelationMatchesNestedLoopReferenceOnRandomBundles() {
        val rnd = Random(2026)
        val base = 10_000_000_000L
        repeat(25) { round ->
            val taps = List(rnd.nextInt(0, 30)) { i ->
                tap(i + 1L, base + rnd.nextLong(0, 9_000_000_000L), if (rnd.nextInt(5) == 0) "boot-x" else "boot-1")
            }
            val logs = List(200) { i ->
                log(i + 1L, base + rnd.nextLong(0, 9_500_000_000L), if (rnd.nextInt(5) == 0) "boot-x" else "boot-1")
            }
            val rows = state(logs = logs, taps = taps).buildAllSyncedRows()
            val refTaps = taps.mapIndexed { i, t ->
                val a = t.alignment as TimeAlignment.Anchored
                RefTap(i + 1, t.bootId, a.boottimeNs)
            }
            for (row in rows.filter { it.kind == SyncedEventKind.LOG }) {
                val log = logs.first { it.seq == row.seq }
                val a = log.alignment as TimeAlignment.Anchored
                assertEquals(
                    referenceCorrelation(refTaps, log.bootId, a.boottimeNs, TAP_LOG_CORRELATION_WINDOW_NS),
                    row.correlatedTapIndex,
                    "round=$round seq=${log.seq}",
                )
            }
        }
    }

    @Test
    fun rowsAreOrderedByEpochBoottimeKindThenSeq() {
        val base = 12_000_000_000L
        val s = state(
            logs = listOf(log(5, base), log(2, base), log(9, base - 1)),
            taps = listOf(tap(3, base)),
            screens = listOf(ScreenSpan(base, base + 1, null, null, "p", "p.A", "A")),
        )
        val rows = s.buildAllSyncedRows()
        assertEquals(
            listOf(SyncedEventKind.LOG to 9L, SyncedEventKind.SCREEN_TRANSITION to -1000L, SyncedEventKind.TAP to 3L, SyncedEventKind.LOG to 2L, SyncedEventKind.LOG to 5L),
            rows.map { it.kind to it.seq },
        )
    }

    @Test
    fun legacyFilteringStillWorks() {
        val base = 12_000_000_000L
        val s = state(logs = listOf(log(1, base, level = "E", message = "NullPointerException"), log(2, base + 1, level = "D", message = "ok")))
        assertEquals(1, s.buildSyncedEventRows(EventStreamFilter.ERRORS_CRASHES).size)
        assertEquals(1, s.buildSyncedEventRows(keyword = "null").size)
        assertEquals(2, s.buildSyncedEventRows().size)
        assertNotNull(s.buildSyncedEventRows().firstOrNull())
        assertTrue(s.buildAllSyncedRows().isNotEmpty())
    }
}
