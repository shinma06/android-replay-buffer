package io.github.shinma06.arb.ui

import androidx.compose.ui.input.key.Key
import io.github.shinma06.arb.model.BundleFormat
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
import io.github.shinma06.arb.state.LogLayer
import io.github.shinma06.arb.state.LogSeverityFloor
import io.github.shinma06.arb.state.SourceCandidate
import io.github.shinma06.arb.state.SourceJumpMessages
import io.github.shinma06.arb.state.SourceJumpOutcome
import io.github.shinma06.arb.state.SourceJumpRequest
import io.github.shinma06.arb.state.SyncFollowMode
import io.github.shinma06.arb.state.SyncedEventKind
import io.github.shinma06.arb.state.TimelineViewerState
import io.github.shinma06.arb.state.TrimEdge
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/** The controller's log timeline behaviour: layers, search, selection, follow, keys and source jumps. */
class ArbStudioLogTimelineControllerTest {
    private val base = 10_000_000_000L

    private fun alignment(ns: Long) = TimeAlignment.Anchored("boot-1", ns, 1L, TimestampSemantics.LOGCAT_DEVICE_READ_BOOTTIME)

    private fun log(i: Int, message: String, level: String = "I", tag: String = "Shop", pkg: String? = "com.example.app", uid: Long? = null, pid: Int = 100) = LogRecord(
        seq = i.toLong(), pcIngestContNs = base + i * 100_000_000L, alignment = alignment(base + i * 100_000_000L),
        bucket = RecordBucket.MAIN, level = level, tag = tag, pid = pid, tid = pid, uid = uid, packageName = pkg, message = message,
    )

    private fun state(logs: List<LogRecord>, taps: List<TapRecord> = emptyList()): TimelineViewerState {
        val summary = TimelineSummaryResponse(
            bundleId = "b", path = "/tmp/b", format = BundleFormat.V2, isLegacy = false, provenance = Provenance.Original,
            streams = StreamsSummary(logcat = LogcatStreamMeta(StreamStatus.PRESENT, LogCompleteness.VERIFIED_NO_OVERFLOW, 0L)),
            unanchoredSummary = UnanchoredSummary(0L, 0L),
            epochs = listOf(EpochSpan("boot-1", base, base + 10_000_000_000L)),
            frameCount = 100, keyframeCount = 4, logMainCount = logs.size, logUnanchoredCount = 0,
            tapMainCount = taps.size, tapUnanchoredCount = 0, discontinuityCount = 0,
        )
        return TimelineViewerState(
            bundleId = "b", path = "/tmp/b", format = BundleFormat.V2, isLegacy = false, leaseId = "l", summary = summary,
            frameCount = 100L, inTimeNs = 2_000_000_000L, outTimeNs = 6_000_000_000L,
            screens = listOf(ScreenSpan(base, base + 10_000_000_000L, 0L, 99L, "com.example.app", "com.example.app.Main", "Main")),
            mainTaps = taps, mainLogs = logs,
        )
    }

    private class Calls {
        val requests = mutableListOf<SourceJumpRequest>()
        val opened = mutableListOf<SourceCandidate>()
        val seeks = mutableListOf<Long>()
        var playPause = 0
        var copied: String? = null
    }

    private fun controller(calls: Calls = Calls()) = ArbStudioController(
        onScrub = {}, onSeekExact = {}, onTrimExport = { _, _ -> }, onPngExport = {},
        onSourceJump = { calls.requests += it },
        onOpenSourceCandidate = { calls.opened += it },
        onTimeSeek = { time, _ -> calls.seeks += time },
        onPlayPauseToggle = { calls.playPause++ },
        clipboardWriter = { calls.copied = it },
    )

    private val mixed = (1..40).map { i ->
        when {
            i % 10 == 0 -> log(i, "OSWORD $i", level = "W", tag = "ActivityManager", pkg = null, uid = 1000L, pid = 1)
            i == 7 -> log(i, "crash!\nat com.example.app.Checkout.run(Checkout.kt:84)", level = "E")
            else -> log(i, "line $i", level = if (i % 2 == 0) "D" else "I")
        }
    }

    @Test
    fun layersAreNonExclusiveAndShownOfTotalIsHonest() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        assertEquals(40, c.logBase.totalRowCount - screensIn(c))
        assertFalse(c.layerVisibility.os)
        assertTrue(c.shownOfTotalText.contains("全 ${c.logBase.totalRowCount} 行"), c.shownOfTotalText)
        val before = c.syncedRows.size
        c.toggleLayer(LogLayer.OS)
        assertEquals(before + c.layerCounts.os, c.syncedRows.size)
        // The app chip and the OS chip are independent: toggling one never flips the other.
        c.toggleLayer(LogLayer.APP)
        assertTrue(c.layerVisibility.os)
        assertFalse(c.layerVisibility.app)
        assertTrue(c.syncedRows.all { it.layer != LogLayer.APP })
    }

    private fun screensIn(c: ArbStudioController) = c.logBase.rows.count { it.kind != SyncedEventKind.LOG }

    @Test
    fun searchHitsInAHiddenLayerAreAnnouncedAndTheActionRevealsThem() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        c.updateSearchQuery("OSWORD")
        assertEquals(0, c.searchResult.hitCount)
        val notice = c.searchNotices.single()
        assertEquals(LogSearchNotice.Kind.HIDDEN_LAYER, notice.kind)
        assertEquals("OS 層に 4 件ヒット", notice.text)
        assertEquals("OS を表示", notice.actionLabel)
        c.applySearchNotice(notice)
        assertEquals(4, c.searchResult.hitCount)
        assertTrue(c.searchNotices.isEmpty())
        assertEquals("4 件", c.searchStatusText)
    }

    @Test
    fun theSeverityFloorHidesRowsButTheNoticeCountsAndRestoresThem() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        c.toggleLayer(LogLayer.OS)
        c.updateSearchQuery("line")
        val all = c.searchResult.hitCount
        c.selectMinLevel(LogSeverityFloor.ERROR)
        assertEquals(0, c.searchResult.hitCount)
        val notice = c.searchNotices.single { it.kind == LogSearchNotice.Kind.BELOW_SEVERITY }
        assertEquals("レベル制限で $all 件非表示", notice.text)
        assertEquals("V に戻す", notice.actionLabel)
        c.applySearchNotice(notice)
        assertEquals(all, c.searchResult.hitCount)
    }

    @Test
    fun errorNavigatorWrapsAndSelectsTheRowWithoutDetachingThePlayhead() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)
        assertEquals(1, c.errorCount)
        c.nextError()
        val key = assertNotNull(c.selectedRowKey)
        assertTrue(key.contains(":7:"), key)
        assertTrue(calls.seeks.isNotEmpty(), "jumping to an error seeks the video there")
        c.nextError()
        assertEquals(key, c.selectedRowKey, "a single error wraps onto itself")
    }

    @Test
    fun selectionSurvivesAReflowAndAVanishedSelectionIsReportedAsNoIndex() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        c.toggleLayer(LogLayer.OS)
        val osRow = c.syncedRows.first { it.layer == LogLayer.OS }
        c.selectLogRow(osRow)
        assertNotNull(c.selectedRowIndex)
        c.toggleLayer(LogLayer.OS)
        assertEquals(osRow.let { c.selectedRowKey }, c.selectedRowKey, "the selected key is kept")
        assertNull(c.selectedRowIndex, "its row is no longer displayed, so there is no display index")
        c.toggleLayer(LogLayer.OS)
        assertNotNull(c.selectedRowIndex, "it is back when the layer returns")
    }

    @Test
    fun aRowClickKeepsTheListWhereItIsAndAScrollDetachesUntilTheReturnPill() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        assertEquals(SyncFollowMode.FOLLOWING, c.followState.mode)
        c.onUserScrolledLog()
        assertEquals(SyncFollowMode.DETACHED_READING, c.followState.mode)
        c.selectLogRow(c.syncedRows.first { it.kind == SyncedEventKind.LOG })
        assertEquals(SyncFollowMode.DETACHED_READING, c.followState.mode, "selecting a row does not re-attach")
        c.returnToPlayhead()
        assertEquals(SyncFollowMode.FOLLOWING, c.followState.mode)
        assertNotNull(c.logScrollRequest, "returning to the playhead asks the list to scroll there")
    }

    @Test
    fun trimMembershipIsAPaintTimeQueryAndNeverRebuildsTheRows() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        val rowsBefore = c.syncedRows
        val inside = rowsBefore.first { it.mediaTimeNs != null && it.mediaTimeNs!! in 2_000_000_000L..6_000_000_000L }
        val outside = rowsBefore.first { it.mediaTimeNs != null && it.mediaTimeNs!! < 1_500_000_000L }
        assertTrue(c.isRowInTrimRange(inside))
        assertFalse(c.isRowInTrimRange(outside))
        c.applyInFrame(0L, settled = true)
        assertTrue(c.isRowInTrimRange(outside), "moving IN is visible at once")
        assertTrue(rowsBefore === c.syncedRows, "no row list was rebuilt for the trim change")
    }

    @Test
    fun keysFollowTheFocusOwner() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)
        // Search field focused: Space and plain keys are text.
        assertFalse(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = true))
        assertEquals(0, calls.playPause)
        // Escape in the field returns to the timeline and keeps the text; the next Escape clears it.
        c.updateSearchQuery("line")
        val focusRequests = c.rootFocusRequestId
        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = true))
        assertEquals(focusRequests + 1, c.rootFocusRequestId)
        assertEquals("line", c.searchQuery)
        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = false))
        assertEquals("", c.searchQuery)
        assertFalse(c.handleStudioKey(Key.Escape, textFieldHasFocus = false), "nothing left to clear")
        // The root: Space plays; arrows select rows.
        assertTrue(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = false))
        assertEquals(1, calls.playPause)
        assertTrue(c.handleStudioKey(Key.DirectionDown, textFieldHasFocus = false))
        assertNotNull(c.selectedRowKey)
        // Cmd/Ctrl+F focuses the search field.
        val searchRequests = c.searchFocusRequestId
        assertTrue(c.handleStudioKey(Key.F, textFieldHasFocus = false, primary = true))
        assertEquals(searchRequests + 1, c.searchFocusRequestId)
        // The app popover closes before anything else reacts to Escape.
        c.appPopoverOpen = true
        c.updateSearchQuery("zzz")
        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = false))
        assertFalse(c.appPopoverOpen)
        assertEquals("zzz", c.searchQuery, "the popover consumed that Escape")
    }

    @Test
    fun searchEnterWalksTheHitsAndShiftEnterGoesBack() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        c.updateSearchQuery("line")
        assertTrue(c.handleStudioKey(Key.Enter, textFieldHasFocus = true))
        val first = c.selectedRowKey
        assertTrue(c.handleStudioKey(Key.Enter, textFieldHasFocus = true))
        assertTrue(c.selectedRowKey != first)
        assertTrue(c.handleStudioKey(Key.Enter, textFieldHasFocus = true, shift = true))
        assertEquals(first, c.selectedRowKey)
    }

    @Test
    fun sourceJumpRequestsPreferTheExactTargetAndFallBackToThePlainLogLine() {
        val calls = Calls()
        val c = controller(calls)
        val tap = TapRecord(
            1L, pcIngestContNs = base + 500_000_000L, alignment = alignment(base + 500_000_000L),
            bucket = RecordBucket.MAIN, action = "DOWN", x = 1.0, y = 2.0,
        )
        c.renderState(state(mixed, listOf(tap)), image = null)
        val stack = c.syncedRows.first { it.detail.contains("Checkout.kt") }
        val request = assertNotNull(c.sourceRequestFor(stack))
        assertEquals("Checkout.kt:84", request.target?.displayLabel)
        c.jumpToSourceForRow(stack)
        assertEquals(1, calls.requests.size)

        val plain = c.syncedRows.first { it.detail == "line 3" }
        val plainRequest = c.sourceRequestFor(plain)
        assertTrue(plainRequest == null || plainRequest.target == null, "a plain line has no exact target")

        val tapRow = c.syncedRows.first { it.kind == SyncedEventKind.TAP }
        assertNull(c.sourceRequestFor(tapRow), "a tap row has nothing to open")
    }

    @Test
    fun sourceOutcomesDriveTheNoticeTheErrorAndTheCandidatePopover() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)

        c.onSourceJumpOutcome(SourceJumpOutcome.WaitingForIndex)
        assertEquals(SourceJumpMessages.WAITING_FOR_INDEX, c.sourceJumpNotice)
        assertEquals("インデックス作成中のため完了後にソースを開きます…", c.sourceJumpNotice)

        val candidates = listOf(SourceCandidate("/p/A.kt", 3, "a", "x.y"), SourceCandidate("/p/B.kt", 9, "b", "z.w"))
        c.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(candidates))
        assertNull(c.sourceJumpNotice, "the waiting notice is replaced")
        assertEquals(candidates, c.sourceChoices)
        // Keyboard: modal ↑/↓/Enter/Esc.
        assertTrue(c.handleStudioKey(Key.DirectionDown, textFieldHasFocus = false))
        assertEquals(1, c.sourceChoiceIndex)
        assertTrue(c.handleStudioKey(Key.DirectionDown, textFieldHasFocus = false))
        assertEquals(1, c.sourceChoiceIndex, "clamped at the last candidate")
        assertTrue(c.handleStudioKey(Key.Enter, textFieldHasFocus = false))
        assertEquals(listOf("/p/B.kt"), calls.opened.map { it.filePath })
        assertNull(c.sourceChoices)

        c.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(candidates))
        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = false))
        assertNull(c.sourceChoices)
        assertTrue(calls.opened.size == 1, "Escape opened nothing")

        c.onSourceJumpOutcome(SourceJumpOutcome.NotFound("Login.kt:1"))
        assertEquals(SourceJumpMessages.notFound("Login.kt:1"), c.errorMessage)
    }

    @Test
    fun copyingARowWritesTimeLevelTagAndMessage() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)
        c.copyRowText(c.syncedRows.first { it.detail == "line 3" })
        val copied = assertNotNull(calls.copied)
        assertTrue(copied.contains("Shop") && copied.endsWith(": line 3"), copied)
    }

    // ---- M1: a rebase superseded by a search / layer / level change must never lose rows ----------

    /** A compute executor that only queues work, so a test decides when the background pass runs. */
    private class QueuedCompute {
        private val queue = ArrayDeque<() -> Unit>()
        val executor: (() -> Unit) -> Unit = { queue.addLast(it) }
        fun drain() {
            while (queue.isNotEmpty()) queue.removeFirst()()
        }
    }

    private fun queuedController(queue: QueuedCompute) = ArbStudioController(
        onScrub = {}, onSeekExact = {}, onTrimExport = { _, _ -> }, onPngExport = {},
        computeExecutor = queue.executor,
    )

    private val firstPage = (1..10).map { log(it, "line $it") }
    private val finalPage = (1..30).map { log(it, "line $it") }

    /** First page applied; the final page has arrived but its background rebase has not run yet. */
    private fun streamingMidRebase(queue: QueuedCompute): ArbStudioController {
        val c = queuedController(queue)
        c.renderState(state(firstPage), image = null)
        queue.drain()
        assertEquals(10, c.logBase.rows.count { it.kind == SyncedEventKind.LOG })
        c.renderState(state(finalPage), image = null)
        return c
    }

    private fun assertEveryLoadedRowIsInTheBase(c: ArbStudioController) {
        assertEquals(30, c.logBase.rows.count { it.kind == SyncedEventKind.LOG }, "all 30 loaded lines are classified")
        assertTrue(c.shownOfTotalText.contains("全 ${c.logBase.totalRowCount} 行"), c.shownOfTotalText)
        assertEquals(31, c.logBase.totalRowCount, "30 lines + the one screen row")
    }

    @Test
    fun aSearchTypedWhileTheFinalPageIsBeingClassifiedKeepsEveryRow() {
        val queue = QueuedCompute()
        val c = streamingMidRebase(queue)
        c.updateSearchQuery("line")
        queue.drain()
        assertEveryLoadedRowIsInTheBase(c)
        assertEquals(30, c.searchResult.hitCount)
    }

    @Test
    fun aLayerToggleDuringTheFinalPageRebaseKeepsEveryRow() {
        val queue = QueuedCompute()
        val c = streamingMidRebase(queue)
        c.setLayerVisible(LogLayer.OS, true)
        queue.drain()
        assertEveryLoadedRowIsInTheBase(c)
        assertTrue(c.layerVisibility.os)
    }

    @Test
    fun aSeverityChangeDuringTheFinalPageRebaseKeepsEveryRow() {
        val queue = QueuedCompute()
        val c = streamingMidRebase(queue)
        c.selectMinLevel(LogSeverityFloor.WARN)
        queue.drain()
        assertEveryLoadedRowIsInTheBase(c)
        c.selectMinLevel(LogSeverityFloor.VERBOSE)
        queue.drain()
        assertEveryLoadedRowIsInTheBase(c)
    }

    // ---- S3: a gesture outranks popovers and the search shortcut; N8: Ctrl+Space is the IDE's -----

    private val twoCandidates = listOf(SourceCandidate("/p/A.kt", 3, "x", "a.b"), SourceCandidate("/p/B.kt", 9, "y", "c.d"))

    @Test
    fun aRunningGestureSwallowsPopoverAndSearchKeysAndEscapeCancelsItAndThePopover() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)
        c.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(twoCandidates))
        c.seekTime(3_000_000_000L, settled = false)
        assertTrue(c.gestureActive)
        val searchRequests = c.searchFocusRequestId

        assertTrue(c.handleStudioKey(Key.DirectionDown, textFieldHasFocus = false))
        assertEquals(0, c.sourceChoiceIndex, "the candidate list does not move during a gesture")
        assertTrue(c.handleStudioKey(Key.Enter, textFieldHasFocus = false))
        assertTrue(calls.opened.isEmpty(), "no candidate is opened mid-gesture")
        assertTrue(c.handleStudioKey(Key.F, textFieldHasFocus = false, primary = true))
        assertEquals(searchRequests, c.searchFocusRequestId, "Cmd/Ctrl+F does not interleave with the gesture")
        assertTrue(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = false))
        assertEquals(0, calls.playPause, "Space is suppressed too")
        assertNotNull(c.sourceChoices)

        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = false))
        assertFalse(c.gestureActive, "Escape cancels the gesture")
        assertNull(c.sourceChoices, "and closes the popover with it")
    }

    @Test
    fun escapeDuringATrimPreviewCancelsItEvenWithTheAppPopoverOpen() {
        val c = controller()
        c.renderState(state(mixed), image = null)
        c.dragTrim(TrimEdge.IN, 3_000_000_000L, settled = false)
        assertNotNull(c.trimPreview)
        c.appPopoverOpen = true
        assertTrue(c.handleStudioKey(Key.Escape, textFieldHasFocus = false))
        assertNull(c.trimPreview)
        assertFalse(c.appPopoverOpen)
    }

    @Test
    fun spaceClosesTheCandidateListAndPlaysButCtrlSpaceBelongsToTheIde() {
        val calls = Calls()
        val c = controller(calls)
        c.renderState(state(mixed), image = null)
        c.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(twoCandidates))
        assertTrue(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = false))
        assertNull(c.sourceChoices)
        assertEquals(1, calls.playPause)

        assertFalse(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = false, primary = true), "Ctrl/Cmd+Space is never ours")
        assertEquals(1, calls.playPause)
        c.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(twoCandidates))
        assertFalse(c.handleStudioKey(Key.Spacebar, textFieldHasFocus = true), "Space typed in the search field is text")
        assertNotNull(c.sourceChoices)
    }
}
