package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.AppLogSummary
import io.github.shinma06.arb.model.BundleFormat
import io.github.shinma06.arb.model.EpochSpan
import io.github.shinma06.arb.model.LogRecord
import io.github.shinma06.arb.model.Provenance
import io.github.shinma06.arb.model.RecordBucket
import io.github.shinma06.arb.model.StreamsSummary
import io.github.shinma06.arb.model.TimeAlignment
import io.github.shinma06.arb.model.TimelineSummaryResponse
import io.github.shinma06.arb.model.TimestampSemantics
import io.github.shinma06.arb.model.UnanchoredSummary
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertSame
import kotlin.test.assertTrue

class LogTimelinePipelineTest {
    private val base = 1_000_000_000L

    private fun log(seq: Long, pkg: String?, uid: Long? = null) = LogRecord(
        seq = seq, pcIngestContNs = base + seq * 1_000_000L,
        alignment = TimeAlignment.Anchored("boot", base + seq * 1_000_000L, 1L, TimestampSemantics.LOGCAT_DEVICE_READ_BOOTTIME),
        bucket = RecordBucket.MAIN, level = "I", tag = "T", uid = uid, packageName = pkg, message = "m$seq",
    )

    private fun state(logs: List<LogRecord>, apps: List<String> = emptyList()) = TimelineViewerState(
        bundleId = "b", path = "/b", format = BundleFormat.V2, isLegacy = false, leaseId = "l",
        summary = TimelineSummaryResponse(
            bundleId = "b", path = "/b", format = BundleFormat.V2, isLegacy = false, provenance = Provenance.Original,
            streams = StreamsSummary(), unanchoredSummary = UnanchoredSummary(0L, 0L),
            epochs = listOf(EpochSpan("boot", base, base + 5_000_000_000L)),
            frameCount = 10, keyframeCount = 1, logMainCount = logs.size, logUnanchoredCount = 0,
            tapMainCount = 0, tapUnanchoredCount = 0, discontinuityCount = 0,
            appLogs = apps.map { AppLogSummary(it, "app-logs/$it.jsonl", 1L, 0L, "00") },
        ),
        frameCount = 10L, mainLogs = logs,
    )

    @Test
    fun everyRowIsKeptAndTheLayerCountsSumToTheTotal() {
        val logs = (1L..300L).map { log(it, if (it % 3L == 0L) "com.other" else "com.example.app") }
        val base = LogTimelinePipeline.build(state(logs), projectAppIds = setOf("com.example.app"))
        assertEquals(300, base.totalRowCount)
        assertEquals(300, base.counts.total)
        assertEquals(300, base.logRowCount)
        assertEquals(setOf("com.example.app"), base.resolution.targetPackages)
        assertEquals(200, base.counts.app)
        assertEquals(100, base.counts.otherApp)
    }

    @Test
    fun aBundleWithoutAppLogsFromAnOlderDaemonStillBuilds() {
        // Gson leaves a missing `app_logs` null in spite of its Kotlin default; the pipeline must not trip over it.
        val withNull = state(listOf(log(1, "com.example.app")))
        val nullAppLogs = withNull.copy(summary = withNull.summary.nullAppLogs())
        val base = LogTimelinePipeline.build(nullAppLogs)
        assertEquals(1, base.totalRowCount)
    }

    @Test
    fun anExplicitTargetOverrideReclassifiesButNeverOutsideTheKnownApps() {
        val logs = listOf(log(1, "com.a"), log(2, "com.b"), log(3, "com.a"))
        val s = state(logs, apps = listOf("com.a", "com.b"))
        val auto = LogTimelinePipeline.build(s)
        val known = auto.resolution.availableAppPackages
        assertTrue("com.a" in known && "com.b" in known, known.toString())
        val b = LogTimelinePipeline.build(s, targetOverride = "com.b")
        assertEquals(setOf("com.b"), b.resolution.targetPackages)
        assertEquals(1, b.counts.app)
        // Unknown packages are ignored: the resolver's pick stays.
        val unknown = LogTimelinePipeline.build(s, targetOverride = "com.nope")
        assertEquals(auto.resolution.targetPackages, unknown.resolution.targetPackages)
        assertSame(auto.resolution.availableAppPackages.size, unknown.resolution.availableAppPackages.size)
    }

    @Test
    fun theEmptyBaseIsEmpty() {
        assertEquals(0, LogTimelineBase.EMPTY.totalRowCount)
        assertEquals(0, LogTimelineBase.EMPTY.counts.total)
    }

    /** Simulates Gson's null for a field that the JSON omitted. */
    private fun TimelineSummaryResponse.nullAppLogs(): TimelineSummaryResponse {
        val copy = this.copy()
        val field = TimelineSummaryResponse::class.java.getDeclaredField("appLogs")
        field.isAccessible = true
        field.set(copy, null)
        return copy
    }
}
