package io.github.shinma06.arb.ui

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.ui.ExperimentalComposeUiApi
import androidx.compose.ui.ImageComposeScene
import androidx.compose.ui.InternalComposeUiApi
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEvent
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.input.pointer.PointerButton
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.semantics.SemanticsNode
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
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
import io.github.shinma06.arb.model.TimeAlignment
import io.github.shinma06.arb.model.TimelineSummaryResponse
import io.github.shinma06.arb.model.TimestampSemantics
import io.github.shinma06.arb.model.UnanchoredSummary
import io.github.shinma06.arb.playback.PlaybackMode
import io.github.shinma06.arb.playback.PlaybackState
import io.github.shinma06.arb.state.LogLayer
import io.github.shinma06.arb.state.SourceCandidate
import io.github.shinma06.arb.state.SourceJumpOutcome
import io.github.shinma06.arb.state.SyncFollowMode
import io.github.shinma06.arb.state.TimelineViewerState
import io.github.shinma06.arb.testsupport.HeadlessJewelTheme
import org.junit.jupiter.api.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Headless `ImageComposeScene` scenarios of the Studio log timeline: keyboard focus ownership (Space),
 * selection versus playhead, asymmetric follow, layer chips, search notices, expansion and the source
 * candidate popover. They render the real [RightEventsAndLogsPane] inside the real [StudioKeyboardHost].
 */
@OptIn(ExperimentalComposeUiApi::class, InternalComposeUiApi::class)
class ArbStudioLogTimelineComposeTest {
    private val base = 10_000_000_000L

    private fun alignment(ns: Long) = TimeAlignment.Anchored("boot-1", ns, 1L, TimestampSemantics.LOGCAT_DEVICE_READ_BOOTTIME)

    private fun appLog(i: Int, message: String = "msg-$i", tag: String = "Shop", level: String = "I") = LogRecord(
        seq = i.toLong(), pcIngestContNs = base + i * 100_000_000L, alignment = alignment(base + i * 100_000_000L),
        bucket = RecordBucket.MAIN, level = level, tag = tag, pid = 100, tid = 100, packageName = "com.example.app", message = message,
        timestampUtc = "2026-12-06T10:11:12.345Z",
    )

    private fun osLog(i: Int, message: String) = LogRecord(
        seq = i.toLong(), pcIngestContNs = base + i * 100_000_000L, alignment = alignment(base + i * 100_000_000L),
        bucket = RecordBucket.MAIN, level = "I", tag = "ActivityManager", pid = 1, tid = 1, uid = 1000L, message = message,
    )

    /** 60 app lines (every tenth a stack trace), plus OS lines carrying `OSWORD`. */
    private fun state(extraOs: Int = 0, hugeMessage: String? = null): TimelineViewerState {
        val appLines = (1..60).map { i ->
            when {
                hugeMessage != null && i == 6 -> appLog(i, hugeMessage, level = "E")
                i == 5 -> appLog(i, "boom\nat com.example.app.Checkout.run(Checkout.kt:84)\nat com.example.app.Main.go(Main.kt:12)", level = "E")
                else -> appLog(i)
            }
        }
        val osLines = (0 until extraOs).map { osLog(100 + it, "OSWORD $it") }
        val summary = TimelineSummaryResponse(
            bundleId = "b", path = "/tmp/b", format = BundleFormat.V2, isLegacy = false, provenance = Provenance.Original,
            streams = StreamsSummary(logcat = LogcatStreamMeta(StreamStatus.PRESENT, LogCompleteness.VERIFIED_NO_OVERFLOW, 0L)),
            unanchoredSummary = UnanchoredSummary(0L, 0L),
            epochs = listOf(EpochSpan("boot-1", base, base + 10_000_000_000L)),
            frameCount = 100, keyframeCount = 4, logMainCount = appLines.size + osLines.size, logUnanchoredCount = 0,
            tapMainCount = 0, tapUnanchoredCount = 0, discontinuityCount = 0,
        )
        return TimelineViewerState(
            bundleId = "b", path = "/tmp/b", format = BundleFormat.V2, isLegacy = false, leaseId = "l", summary = summary,
            frameCount = 100L, currentFrameIndex = 0L, inTimeNs = 0L, outTimeNs = 10_000_000_000L,
            screens = listOf(ScreenSpan(base, base + 10_000_000_000L, 0L, 99L, "com.example.app", "com.example.app.Main", "Main")),
            crashes = emptyList<CrashMarker>(),
            mainLogs = (appLines + osLines).sortedBy { it.seq },
        )
    }

    private class Recorded {
        var playPause = 0
        val seeks = mutableListOf<Long>()
        val jumps = mutableListOf<String>()
        val opened = mutableListOf<SourceCandidate>()
        var copied: String? = null
    }

    private fun controller(rec: Recorded, playheadNs: () -> Long? = { null }) = ArbStudioController(
        onScrub = {}, onSeekExact = { rec.seeks += it }, onTrimExport = { _, _ -> }, onPngExport = {},
        onPlayPauseToggle = { rec.playPause++ },
        onTimeSeek = { time, _ -> rec.seeks += time },
        onSourceJump = { request -> rec.jumps += request.label },
        onOpenSourceCandidate = { rec.opened += it },
        displayPositionNs = playheadNs,
        clipboardWriter = { rec.copied = it },
    )

    private class Harness(
        val controller: ArbStudioController,
        private val width: Int = 760,
        private val height: Int = 560,
        withDock: Boolean = false,
    ) {
        private var nanos = 0L
        val scene = ImageComposeScene(width, height) {
            HeadlessJewelTheme {
                StudioKeyboardHost(controller, Modifier.fillMaxSize()) { onSearchFocus ->
                    RightEventsAndLogsPane(
                        controller = controller,
                        state = controller.viewerState,
                        onSearchFocusChanged = onSearchFocus,
                        modifier = Modifier.weight(1f).fillMaxWidth(),
                    )
                    if (withDock) BottomMultiTrackDock(controller, controller.viewerState)
                }
            }
        }

        /** A point in the blank right end of the bottom dock's control strip (outside every button). */
        fun dockBlankPoint() = Offset(width - 6f, height - 6f)

        fun frame() {
            nanos += 16_000_000L
            scene.render(nanos).close()
        }

        fun settle(frames: Int = 6) = repeat(frames) { frame() }

        private fun all(node: SemanticsNode): List<SemanticsNode> = listOf(node) + node.children.flatMap(::all)

        fun nodes(): List<SemanticsNode> {
            frame()
            return all(scene.semanticsOwners.single().rootSemanticsNode)
        }

        /** Everything a node says: its description and its text. */
        fun describe(node: SemanticsNode): List<String> =
            node.config.getOrNull(SemanticsProperties.ContentDescription).orEmpty() +
                node.config.getOrNull(SemanticsProperties.Text).orEmpty().map { it.text }

        fun find(description: String, exact: Boolean = false): SemanticsNode? = nodes().firstOrNull { node ->
            describe(node).any { if (exact) it == description else it.contains(description) }
        }

        fun has(description: String, exact: Boolean = false): Boolean = find(description, exact) != null

        fun require(description: String, exact: Boolean = false): SemanticsNode =
            assertNotNull(find(description, exact), "no node described '$description'")

        fun center(node: SemanticsNode): Offset = node.boundsInRoot.center

        fun click(at: Offset) {
            scene.sendPointerEvent(PointerEventType.Move, at)
            scene.sendPointerEvent(PointerEventType.Press, at, button = PointerButton.Primary)
            settle(1)
            scene.sendPointerEvent(PointerEventType.Release, at, button = PointerButton.Primary)
            settle(3)
        }

        fun click(node: SemanticsNode) = click(center(node))

        fun wheel(at: Offset, dy: Float) {
            scene.sendPointerEvent(PointerEventType.Move, at)
            scene.sendPointerEvent(PointerEventType.Scroll, at, scrollDelta = Offset(0f, dy))
            settle(3)
        }

        fun key(key: Key, codePoint: Int = 0, shift: Boolean = false) {
            scene.sendKeyEvent(KeyEvent(key, KeyEventType.KeyDown, codePoint, isShiftPressed = shift))
            scene.sendKeyEvent(KeyEvent(key, KeyEventType.KeyUp, codePoint, isShiftPressed = shift))
            settle(3)
        }

        fun close() = scene.close()
    }

    private fun rowNode(h: Harness, tag: String, message: String) = h.require("ログ行 $tag $message")

    @Test
    fun spaceInTheSearchFieldNeverTogglesPlaybackButAfterALogClickOrWheelItDoes() {
        val rec = Recorded()
        val controller = controller(rec)
        controller.renderState(state(), image = null)
        val h = Harness(controller)
        try {
            h.settle(8)
            // Root owns the focus at start: Space plays/pauses.
            h.key(Key.Spacebar, ' '.code)
            assertEquals(1, rec.playPause, "Space on the Studio root toggles playback")

            // Into the search field: Space is text, never playback.
            h.click(h.require("ログ検索"))
            h.key(Key.Spacebar, ' '.code)
            assertEquals(1, rec.playPause, "Space typed in the search field must not toggle playback")

            // A click on a log row hands the focus back to the root: the next Space plays/pauses.
            h.click(rowNode(h, "Shop", "msg-3"))
            h.key(Key.Spacebar, ' '.code)
            assertEquals(2, rec.playPause, "Space after a log row click toggles playback")

            // Same after the wheel over the list.
            h.click(h.require("ログ検索"))
            h.key(Key.Spacebar, ' '.code)
            assertEquals(2, rec.playPause)
            h.wheel(h.center(rowNode(h, "Shop", "msg-")), dy = 2f)
            h.key(Key.Spacebar, ' '.code)
            assertEquals(3, rec.playPause, "Space after the wheel over the list toggles playback")
        } finally {
            h.close()
        }
    }

    @Test
    fun clickingARowSelectsAndSeeksAndTheNextSpaceTogglesPlaybackInsteadOfClickingAgain() {
        val rec = Recorded()
        val controller = controller(rec)
        controller.renderState(state(), image = null)
        val h = Harness(controller)
        try {
            h.settle(8)
            h.click(rowNode(h, "Shop", "msg-3"))
            val selected = assertNotNull(controller.selectedRowKey)
            assertTrue(selected.endsWith(":3:${base + 300_000_000L}"), selected)
            assertTrue(rec.seeks.isNotEmpty(), "selecting a row seeks the video")
            val seeksAfterClick = rec.seeks.size

            h.key(Key.Spacebar, ' '.code)
            assertEquals(1, rec.playPause, "Space plays/pauses; it must not re-activate the clicked row")
            assertEquals(seeksAfterClick, rec.seeks.size, "Space did not click the row again")
            assertEquals(selected, controller.selectedRowKey, "the selection stays")

            // Arrow keys move the selection and the video follows.
            h.key(Key.DirectionDown)
            assertTrue(controller.selectedRowKey!!.contains(":4:"), controller.selectedRowKey)
            assertTrue(rec.seeks.size > seeksAfterClick)
        } finally {
            h.close()
        }
    }

    @Test
    fun manualScrollDuringPlaybackDetachesShowsThePillAndClickingItFollowsAgain() {
        val rec = Recorded()
        var playheadNs = 2_000_000_000L
        val controller = controller(rec, playheadNs = { playheadNs })
        controller.renderState(state(), image = null)
        controller.renderPlaybackState(PlaybackState(mode = PlaybackMode.PLAYING, totalFrames = 100L))
        controller.sampleClock()
        val h = Harness(controller)
        try {
            h.settle(8)
            assertEquals(SyncFollowMode.FOLLOWING, controller.followState.mode)
            assertTrue(!h.has("現在時刻へ戻る"), "no pill while following")

            // The reader scrolls: the list must not be pulled back and the pill appears.
            h.wheel(h.center(rowNode(h, "Shop", "msg-")), dy = 6f)
            assertEquals(SyncFollowMode.DETACHED_READING, controller.followState.mode)
            playheadNs = 3_000_000_000L
            controller.sampleClock()
            h.settle(6)
            assertEquals(SyncFollowMode.DETACHED_READING, controller.followState.mode, "playback ticks never re-attach")
            val pill = h.require("現在時刻へ戻る")

            h.click(pill)
            assertEquals(SyncFollowMode.FOLLOWING, controller.followState.mode)
            assertTrue(!h.has("現在時刻へ戻る"), "the pill is gone once following again")
        } finally {
            h.close()
        }
    }

    @Test
    fun osChipSwapsRowsAndNoticeExpandedRowAndCandidatePopoverWork() {
        val rec = Recorded()
        val controller = controller(rec)
        controller.renderState(state(extraOs = 3), image = null)
        val h = Harness(controller)
        try {
            h.settle(8)
            assertEquals(3, controller.layerCounts.os, "the OS lines are classified into the OS layer")
            val withoutOs = controller.syncedRows.size
            assertTrue(controller.syncedRows.none { it.layer == LogLayer.OS }, "OS rows are hidden by default")
            assertTrue(h.has("OS 3"), "the OS chip shows its count")

            // A search hit that only exists in the OS layer is reported, not silently lost.
            controller.updateSearchQuery("OSWORD")
            h.settle(6)
            assertEquals(0, controller.searchResult.hitCount)
            h.require("OS 層に 3 件ヒット")
            h.click(h.require("OS を表示"))
            assertEquals(3, controller.searchResult.hitCount, "the hits are now visible")
            assertEquals(withoutOs + 3, controller.syncedRows.size, "the OS rows joined the list")
            assertTrue(controller.searchNotices.isEmpty())

            // Selecting the stack-trace row expands it: multi-line message and clickable frames.
            controller.clearSearch()
            h.settle(6)
            h.click(rowNode(h, "Shop", "boom"))
            val frame = h.require("スタックフレーム Checkout.kt:84")
            h.click(frame)
            assertEquals(listOf("Checkout.kt:84"), rec.jumps, "a frame click requests that exact location")

            // Several equally plausible places: the candidate popover is keyboard operable.
            controller.onSourceJumpOutcome(
                SourceJumpOutcome.Ambiguous(
                    listOf(SourceCandidate("/p/A.kt", 3, "x", "a.b"), SourceCandidate("/p/B.kt", 9, "y", "c.d")),
                ),
            )
            h.settle(4)
            h.require("ソースの候補")
            h.key(Key.DirectionDown)
            h.key(Key.Enter)
            assertEquals(listOf("/p/B.kt"), rec.opened.map { it.filePath })
            assertTrue(!h.has("ソースの候補"), "choosing closes the popover")
            assertEquals(LogLayer.OS, controller.syncedRows.first { it.tag == "ActivityManager" }.layer)
        } finally {
            h.close()
        }
    }

    private val candidates = listOf(SourceCandidate("/p/A.kt", 3, "x", "a.b"), SourceCandidate("/p/B.kt", 9, "y", "c.d"))

    @Test
    fun clickingOutsideTheCandidatePopoverClosesItAndSpaceThenPlaysInsteadOfBeingSwallowed() {
        val rec = Recorded()
        val controller = controller(rec)
        controller.renderState(state(), image = null)
        val h = Harness(controller)
        try {
            h.settle(8)
            controller.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(candidates))
            h.settle(4)
            h.require("ソースの候補")

            // A click on a log row (outside the popover) closes it and carries on as a normal row click.
            h.click(rowNode(h, "Shop", "msg-3"))
            assertNull(controller.sourceChoices, "an outside click dismisses the popover")
            assertTrue(!h.has("ソースの候補"))
            assertTrue(controller.selectedRowKey!!.contains(":3:"), "the click still selected its row")

            // A click inside the popover (a candidate) is not "outside": it opens that candidate.
            controller.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(candidates))
            h.settle(4)
            h.click(h.require("B.kt:9"))
            assertEquals(listOf("/p/B.kt"), rec.opened.map { it.filePath })
            assertNull(controller.sourceChoices)

            // Space with the popover open is not dropped: it closes the popover and plays/pauses.
            controller.onSourceJumpOutcome(SourceJumpOutcome.Ambiguous(candidates))
            h.settle(4)
            h.require("ソースの候補")
            val before = rec.playPause
            h.key(Key.Spacebar, ' '.code)
            assertNull(controller.sourceChoices, "Space closes the popover")
            assertEquals(before + 1, rec.playPause, "and still toggles playback")
        } finally {
            h.close()
        }
    }

    @Test
    fun afterTypingInTheSearchFieldAClickOnTheBottomDockHandsSpaceBackToPlayback() {
        val rec = Recorded()
        val controller = controller(rec)
        controller.renderState(state(), image = null)
        val h = Harness(controller, height = 640, withDock = true)
        try {
            h.settle(8)
            h.click(h.require("ログ検索"))
            h.key(Key.Spacebar, ' '.code)
            assertEquals(0, rec.playPause, "Space in the search field is text")
            val typed = controller.searchFieldState.text.toString()

            // The timeline dock / header are outside the search field: clicking there returns the focus.
            h.click(h.dockBlankPoint())
            h.key(Key.Spacebar, ' '.code)
            assertEquals(1, rec.playPause, "Space after a dock click toggles playback")
            assertEquals(typed, controller.searchFieldState.text.toString(), "and never lands in the search field")
        } finally {
            h.close()
        }
    }

    @Test
    fun aHugeExpandedMessageIsCutWithANoticeCopiesInFullAndExpandsFast() {
        for ((name, huge) in listOf(
            "256 KiB single line" to ("HUGE-HEAD " + "x".repeat(256 * 1024)),
            "20,000-line stack trace" to ("HUGE-HEAD\n" + (1..20_000).joinToString("\n") { "\tat com.example.Frame$it(Frame.kt:$it)" }),
        )) {
            val rec = Recorded()
            val controller = controller(rec)
            controller.renderState(state(hugeMessage = huge), image = null)
            val h = Harness(controller)
            try {
                h.settle(8)
                val started = System.nanoTime()
                h.click(rowNode(h, "Shop", "HUGE-HEAD"))
                val elapsedMs = (System.nanoTime() - started) / 1_000_000L
                assertTrue(h.has("展開表示の省略"), "$name: the omission notice is shown")
                assertTrue(h.has("は省略しています（「コピー」で全文を取得できます）"), name)
                println("expand[$name] = $elapsedMs ms")
                assertTrue(elapsedMs < 1_500L, "$name: expanding took $elapsedMs ms")

                h.click(h.require("コピー", exact = true))
                val copied = assertNotNull(rec.copied, name)
                assertTrue(copied.endsWith(huge), "$name: the copy carries the complete message (${copied.length} chars)")
            } finally {
                h.close()
            }
        }
    }
}
