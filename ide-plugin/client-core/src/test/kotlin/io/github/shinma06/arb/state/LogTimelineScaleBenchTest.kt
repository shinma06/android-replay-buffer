package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.AudioStreamMeta
import io.github.shinma06.arb.model.AvOffsetStatus
import io.github.shinma06.arb.model.BundleFormat
import io.github.shinma06.arb.model.EpochSpan
import io.github.shinma06.arb.model.LogCompleteness
import io.github.shinma06.arb.model.LogRecord
import io.github.shinma06.arb.model.LogcatStreamMeta
import io.github.shinma06.arb.model.Provenance
import io.github.shinma06.arb.model.RecordBucket
import io.github.shinma06.arb.model.StreamStatus
import io.github.shinma06.arb.model.StreamsSummary
import io.github.shinma06.arb.model.TapRecord
import io.github.shinma06.arb.model.TimeAlignment
import io.github.shinma06.arb.model.TimelineSummaryResponse
import io.github.shinma06.arb.model.TimestampSemantics
import io.github.shinma06.arb.model.UnanchoredSummary
import io.github.shinma06.arb.model.VideoStreamMeta
import org.junit.jupiter.api.Test
import java.util.Locale
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertTrue

/**
 * 200,000-row scale check of the pure Kotlin timeline engine. Timings are printed to stdout
 * (`[ARB-BENCH] ...`) as the measurement record; the assertions only guard against algorithmic
 * regressions (generous safety valves, never tight enough to flake on a slow CI runner) and pin
 * correctness of the results.
 */
class LogTimelineScaleBenchTest {
    private val rowCount = 200_000
    private val tapCount = 600
    private val base = 10_000_000_000L
    private val spanNs = 600_000_000_000L // a full 10-minute ring buffer, ~3 ms per log

    private inline fun <T> timed(label: String, block: () -> T): Pair<T, Double> {
        val t0 = System.nanoTime()
        val result = block()
        val ms = (System.nanoTime() - t0) / 1e6
        println("[ARB-BENCH] " + String.format(Locale.ROOT, "%-46s %10.2f ms", label, ms))
        return result to ms
    }

    private fun summary() = TimelineSummaryResponse(
        bundleId = "bench", path = "/tmp/bench", format = BundleFormat.V2, isLegacy = false,
        createdAtUtc = "2026-12-06T10:00:00Z", provenance = Provenance.Original,
        streams = StreamsSummary(
            video = VideoStreamMeta(StreamStatus.PRESENT, 100L, false, TimestampSemantics.VIDEO_ENCODER_INPUT_ESTIMATE),
            audio = AudioStreamMeta(StreamStatus.PRESENT, AvOffsetStatus.CALIBRATED, 0L),
            logcat = LogcatStreamMeta(StreamStatus.PRESENT, LogCompleteness.VERIFIED_NO_OVERFLOW, 0L),
        ),
        unanchoredSummary = UnanchoredSummary(0L, 0L),
        epochs = listOf(EpochSpan("boot-1", base, base + spanNs + 10_000_000_000L)),
        frameCount = 100, keyframeCount = 5, logMainCount = rowCount, logUnanchoredCount = 0,
        tapMainCount = tapCount, tapUnanchoredCount = 0, discontinuityCount = 0,
    )

    private fun synthLogs(rnd: Random): List<LogRecord> {
        val tags = Array(300) { "Tag${it}Client" }
        val pkgs = arrayOf("com.example.app", "com.other.chat", "com.android.systemui", null, null, null)
        val levels = arrayOf("V", "D", "I", "I", "I", "W", "E")
        val step = spanNs / rowCount
        return List(rowCount) { i ->
            val bt = base + i * step + rnd.nextLong(0, step / 2 + 1)
            LogRecord(
                seq = i.toLong(),
                bootId = "boot-1",
                pcIngestContNs = bt,
                alignment = TimeAlignment.Anchored("boot-1", bt, 1_000_000L, TimestampSemantics.LOGCAT_DEVICE_READ_BOOTTIME),
                bucket = RecordBucket.MAIN,
                level = levels[rnd.nextInt(levels.size)],
                tag = tags[rnd.nextInt(tags.size)],
                pid = 1000 + rnd.nextInt(40),
                tid = 1000 + rnd.nextInt(80),
                uid = longArrayOf(1000L, 1000L, 10_100L, 10_200L, 10_300L)[rnd.nextInt(5)],
                packageName = pkgs[rnd.nextInt(pkgs.size)],
                message = "request #$i completed in ${rnd.nextInt(900)}ms for item=${rnd.nextInt(10_000)}" +
                    if (i % 997 == 0) " NullPointerException" else "",
                timestampUtc = null,
            )
        }
    }

    private fun synthTaps(rnd: Random): List<TapRecord> = List(tapCount) { i ->
        val bt = base + (i.toLong() * spanNs) / tapCount + rnd.nextLong(0, 1_000_000)
        TapRecord(
            seq = i.toLong(), bootId = "boot-1", pcIngestContNs = bt,
            alignment = TimeAlignment.Anchored("boot-1", bt, 1_000_000L, TimestampSemantics.INPUT_EVENT_TIME),
            bucket = RecordBucket.MAIN, action = "DOWN", x = 10.0, y = 20.0,
        )
    }

    @Test
    fun twoHundredThousandRowTimelineStaysFast() {
        val rnd = Random(200_000)
        val logs = synthLogs(rnd)
        val taps = synthTaps(rnd)
        val state = TimelineViewerState(
            bundleId = "bench", path = "/tmp/bench", format = BundleFormat.V2, isLegacy = false, leaseId = "l",
            summary = summary(), frameCount = 100L, mainLogs = logs, mainTaps = taps,
        )
        println("[ARB-BENCH] rows=${rowCount + tapCount} (logs=$rowCount taps=$tapCount) jvmMaxHeap=${Runtime.getRuntime().maxMemory() / (1 shl 20)}MiB")

        // 1) build: sort + O(N+T) tap correlation + interning, lazy source jumps
        val (rows, buildMs) = timed("buildAllSyncedRows (sort+O(N+T) correlate)") { state.buildAllSyncedRows() }
        assertEquals(rowCount + tapCount, rows.size)
        assertTrue(rows.zipWithNext().all { (a, b) -> (a.boottimeNs ?: Long.MAX_VALUE) <= (b.boottimeNs ?: Long.MAX_VALUE) })
        val correlated = rows.count { it.kind == SyncedEventKind.LOG && it.correlatedTapIndex != null }
        println("[ARB-BENCH] logs correlated to a tap within 300ms: $correlated")
        assertTrue(correlated > 0)
        assertTrue(rows.all { it.kind != SyncedEventKind.LOG || it.sourceJumpTarget == null }, "lazy: no eager regex pass")

        // 1b) same correlation through the legacy O(N*T) algorithm on a 20k-log slice, for the speed-up ratio
        val sliceLogs = logs.take(20_000)
        val sliceState = state.copy(mainLogs = sliceLogs)
        val (_, sliceMs) = timed("buildAllSyncedRows (20k-log slice)") { sliceState.buildAllSyncedRows() }
        val (_, legacyMs) = timed("reference O(N*T) correlation (20k x 600)") {
            var hits = 0
            val tapBt = LongArray(taps.size) { (taps[it].alignment as TimeAlignment.Anchored).boottimeNs }
            for (log in sliceLogs) {
                val bt = (log.alignment as TimeAlignment.Anchored).boottimeNs
                var best = -1
                var bestDelta = Long.MAX_VALUE
                for (t in tapBt.indices) {
                    val d = bt - tapBt[t]
                    if (d in 0L..TAP_LOG_CORRELATION_WINDOW_NS && d < bestDelta) { bestDelta = d; best = t }
                }
                if (best >= 0) hits++
            }
            hits
        }
        println("[ARB-BENCH] correlation reference/optimised ratio (20k slice, whole build vs nested loop only): " + String.format(Locale.ROOT, "%.1fx", legacyMs / maxOf(sliceMs, 0.001)))

        // 2) O(log N) playhead index: 1,000 queries vs 1,000 linear scans
        val (index, indexBuildMs) = timed("SyncedTimelineIndex.build") { SyncedTimelineIndex.build(rows) }
        val playheads = LongArray(1_000) { rnd.nextLong(0, spanNs) }
        val (binaryChecksum, binaryMs) = timed("1,000 x activeIndexAt (O(log N))") {
            var sum = 0L
            for (p in playheads) sum += (index.activeIndexAt(p) ?: -1).toLong()
            sum
        }
        val (linearChecksum, linearMs) = timed("1,000 x activeTimelineItemIndex (O(N) legacy)") {
            var sum = 0L
            for (p in playheads) sum += (activeTimelineItemIndex(rows, p) ?: -1).toLong()
            sum
        }
        assertEquals(linearChecksum, binaryChecksum, "index must agree with the legacy scan at scale")
        println("[ARB-BENCH] playhead lookup speed-up: " + String.format(Locale.ROOT, "%.0fx", linearMs / maxOf(binaryMs, 0.001)))

        // 3) layer classification
        val targets = setOf("com.example.app")
        val (classified, classifyMs) = timed("LogLayerClassifier.classifyAll (O(N))") {
            LogLayerClassifier.classifyAll(rows, targets)
        }
        assertEquals(rows.size, classified.counts.total)
        assertEquals(rows.size, classified.rows.size)
        println("[ARB-BENCH] layer counts: app=${classified.counts.app} interaction=${classified.counts.interaction} otherApp=${classified.counts.otherApp} os=${classified.counts.os}")

        // 4) search / layer toggle / navigation
        val defaultVisibility = LogLayerVisibility()
        val duration = spanNs
        val (blank, blankMs) = timed("evaluate: layer visibility only (toggle)") {
            LogTimelineSearch.evaluate(classified.rows, defaultVisibility, LogSearchQuery(), duration)
        }
        val (_, osOnMs) = timed("evaluate: + OS & other-app layers ON") {
            LogTimelineSearch.evaluate(classified.rows, LogLayerVisibility(true, true, true, true), LogSearchQuery(), duration)
        }
        val (plain, plainMs) = timed("evaluate: plain text 'NullPointer'") {
            LogTimelineSearch.evaluate(classified.rows, defaultVisibility, LogSearchQuery("NullPointer"), duration)
        }
        val (regex, regexMs) = timed("evaluate: regex 'item=\\d{4}\\b' ") {
            LogTimelineSearch.evaluate(classified.rows, defaultVisibility, LogSearchQuery("item=\\d{4}\\b", regex = true), duration)
        }
        val (hitsOnly, hitsOnlyMs) = timed("evaluate: plain + hits-only + min level W") {
            LogTimelineSearch.evaluate(
                classified.rows, LogLayerVisibility(true, true, true, true),
                LogSearchQuery("completed", filterToHitsOnly = true, minLevel = LogSeverityFloor.WARN), duration,
            )
        }
        println("[ARB-BENCH] visible(default)=${blank.visibleCount} errors=${blank.errorCount} plainHits=${plain.hitCount} regexHits=${regex.hitCount} hitsOnlyVisible=${hitsOnly.visibleCount} hiddenHits=${plain.hiddenLayerHitCounts}")
        assertNotNull(plain.nextHitIndex(0))
        assertTrue(plain.hitCount > 0 && regex.hitCount > 0)
        assertEquals(hitsOnly.visibleCount, hitsOnly.hitCount)

        val (_, navMs) = timed("10,000 x next/prev error + hit navigation") {
            var cur: Int? = null
            repeat(10_000) {
                cur = blank.nextErrorIndex(cur)
                cur = plain.prevHitIndex(cur)
            }
            cur
        }

        // 5) anchor re-resolution after a layer toggle
        val (anchorIdx, anchorBuildMs) = timed("TimelineAnchorIndex.build") { TimelineAnchorIndex.build(blank.visibleRows) }
        val anchorRow = classified.rows[classified.rows.size / 2]
        val (_, anchorMs) = timed("1,000 x anchor re-resolution (O(log N))") {
            repeat(1_000) {
                anchorIdx.resolve(TimelineViewportAnchor(anchorRow.rowKey, anchorRow.boottimeNs, 0))
            }
        }

        // 6) lazy source-jump resolution of a viewport worth of rows
        val cache = LazySourceJumpCache(500)
        val (_, lazyMs) = timed("lazy source jump: 5,000 viewport scrolls") {
            for (i in 0 until 5_000) cache.resolve(classified.rows[(i * 37) % classified.rows.size])
        }
        assertTrue(cache.size <= 500)

        println(
            "[ARB-BENCH] SUMMARY rows=${rows.size} build=${fmt(buildMs)}ms index=${fmt(indexBuildMs)}ms " +
                "1000xBinary=${fmt(binaryMs)}ms 1000xLinear=${fmt(linearMs)}ms classify=${fmt(classifyMs)}ms " +
                "toggle=${fmt(blankMs)}ms toggleAll=${fmt(osOnMs)}ms plainSearch=${fmt(plainMs)}ms regexSearch=${fmt(regexMs)}ms " +
                "hitsOnly=${fmt(hitsOnlyMs)}ms nav=${fmt(navMs)}ms anchorBuild=${fmt(anchorBuildMs)}ms anchor1000=${fmt(anchorMs)}ms lazyJump=${fmt(lazyMs)}ms",
        )

        // Safety valves only (orders of magnitude above the expected values).
        assertTrue(buildMs < 60_000, "build $buildMs ms")
        assertTrue(binaryMs < 2_000, "1,000 binary lookups $binaryMs ms")
        assertTrue(classifyMs < 30_000, "classify $classifyMs ms")
        assertTrue(blankMs < 15_000 && plainMs < 15_000 && regexMs < 30_000, "search $blankMs/$plainMs/$regexMs ms")
        assertTrue(anchorMs < 2_000, "anchor $anchorMs ms")
    }

    private fun fmt(ms: Double) = String.format(Locale.ROOT, "%.1f", ms)
}
