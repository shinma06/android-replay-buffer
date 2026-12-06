package io.github.shinma06.arb.ui

import androidx.compose.foundation.text.input.TextFieldState
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.toComposeImageBitmap
import io.github.shinma06.arb.model.LogRecord
import io.github.shinma06.arb.model.ScreenSpan
import io.github.shinma06.arb.playback.AudioState
import io.github.shinma06.arb.playback.PlaybackMode
import io.github.shinma06.arb.playback.PlaybackSpeed
import io.github.shinma06.arb.playback.PlaybackState
import io.github.shinma06.arb.shm.ShmFrameMeta
import io.github.shinma06.arb.state.APPROXIMATE_PREVIEW_BADGE_TEXT
import io.github.shinma06.arb.state.ActiveTapOverlay
import io.github.shinma06.arb.state.ArbFormatters
import io.github.shinma06.arb.state.AuxStream
import io.github.shinma06.arb.state.StreamLoadState
import io.github.shinma06.arb.state.AuxStreamFailure
import io.github.shinma06.arb.ipc.HostOs
import io.github.shinma06.arb.state.CompiledLogQuery
import io.github.shinma06.arb.state.LazySourceJumpCache
import io.github.shinma06.arb.state.LogLayer
import io.github.shinma06.arb.state.LogLayerCounts
import io.github.shinma06.arb.state.LogLayerVisibility
import io.github.shinma06.arb.state.LogSearchCancelledException
import io.github.shinma06.arb.state.LogSearchQuery
import io.github.shinma06.arb.state.LogSearchResult
import io.github.shinma06.arb.state.LogSeverityFloor
import io.github.shinma06.arb.state.LogSourceQueryExtractor
import io.github.shinma06.arb.state.LogTimelineBase
import io.github.shinma06.arb.state.LogTimelinePipeline
import io.github.shinma06.arb.state.LogTimelineSearch
import io.github.shinma06.arb.state.SourceCandidate
import io.github.shinma06.arb.state.SourceJumpMessages
import io.github.shinma06.arb.state.SourceJumpOutcome
import io.github.shinma06.arb.state.SourceJumpRequest
import io.github.shinma06.arb.state.SourceJumpTarget
import io.github.shinma06.arb.state.StudioLoadMessages
import io.github.shinma06.arb.state.SyncFollowMode
import io.github.shinma06.arb.state.SyncedEventKind
import io.github.shinma06.arb.state.SyncedEventRow
import io.github.shinma06.arb.state.SyncedTimelineIndex
import io.github.shinma06.arb.state.TargetAppSource
import io.github.shinma06.arb.state.TimelineAnchorIndex
import io.github.shinma06.arb.state.TimelineFollowEvent
import io.github.shinma06.arb.state.TimelineFollowState
import io.github.shinma06.arb.state.TimelineViewportAnchor
import io.github.shinma06.arb.state.reduceTimelineFollow
import io.github.shinma06.arb.state.resolveAnchorIndexAfterReflow
import io.github.shinma06.arb.state.rowKey
import io.github.shinma06.arb.state.TimelineViewerReducer
import io.github.shinma06.arb.state.TimelineViewerState
import io.github.shinma06.arb.state.TrimPreviewState
import io.github.shinma06.arb.state.UNANCHORED_TAB_TITLE
import java.awt.Rectangle
import java.awt.Toolkit
import java.awt.datatransfer.StringSelection
import java.awt.image.BufferedImage
import java.nio.file.Path
import java.util.concurrent.atomic.AtomicReference

enum class StudioExportFormat(val label: String) {
    SHARE_MP4("共有用 MP4"),
    WORM_BUNDLE_ONLY("WORM のみ"),
    ;

    override fun toString(): String = label
}

/** A search notice shown under the search bar (hits hidden by a layer or by the severity floor). */
data class LogSearchNotice(
    val kind: Kind,
    val text: String,
    val actionLabel: String,
    val layer: LogLayer? = null,
) {
    enum class Kind { HIDDEN_LAYER, BELOW_SEVERITY }
}

/** One selectable app of the target-app popover (the chip's `アプリ` layer). */
data class TargetAppOption(val packageName: String, val selected: Boolean)

/** `ログ読込中 X / Y 行` progress while the remaining log pages stream in. */
data class LogLoadProgress(val loaded: Int, val total: Int) {
    val label: String get() = StudioLoadMessages.logLoadProgress(loaded, total)
}

/**
 * What the log list should do with its scroll position, requested by the controller and executed
 * (then acknowledged) by the list: keep a row on screen, centre it, or restore a viewport anchor.
 */
data class LogScrollRequest(
    val id: Long,
    val rowIndex: Int,
    val mode: Mode,
    /** Item offset from the viewport top for [Mode.RESTORE_OFFSET]. */
    val offsetPx: Int = 0,
) {
    enum class Mode { ENSURE_VISIBLE, CENTER, TOP_THIRD, RESTORE_OFFSET }
}

/** The list's current viewport, pulled by the controller when it needs to anchor a reflow. */
data class LogViewportSnapshot(
    val firstVisibleIndex: Int,
    val lastVisibleIndex: Int,
    /** `(row index, offset from the viewport top in px)` of every visible item. */
    val itemOffsets: List<Pair<Int, Int>>,
)

/**
 * Lock-free "latest value wins" mailbox used to coalesce decoded frames between the IPC worker and
 * the EDT: only one drain is ever queued, and a slow EDT skips stale frames instead of piling up
 * one full-frame bitmap per `invokeLater` during playback.
 */
class LatestValueMailbox<T : Any> {
    private val slot = AtomicReference<T?>(null)

    /** Stores [value]; returns `true` when the caller must schedule a drain (the slot was empty). */
    fun offer(value: T): Boolean = slot.getAndSet(value) == null

    /** Takes the latest pending value, or `null` when it was already drained. */
    fun take(): T? = slot.getAndSet(null)
}

internal typealias TrimEdge = io.github.shinma06.arb.state.TrimEdge

/** Continuous half-open edit interval and its inclusive legacy RPC projection. */
data class StudioTrimRange(
    val inTimeNs: Long,
    val outTimeNs: Long,
    val inFrameIndex: Long,
    val outFrameIndex: Long,
)

private fun TimelineViewerState.trimRange() = StudioTrimRange(inTimeNs, outTimeNs, inFrameIndex, outFrameIndex)

enum class StudioRightTab {
    EVENTS_AND_LOGS,
    UNANCHORED,
    DETAILS,
}

/**
 * Pure Kotlin + Compose state holder for the Integrated Viewer & Trim Studio (`ArbBundleFileEditor`).
 *
 * All state transitions, tap coordinate scaling, trim range sync, event filtering/correlation,
 * and honesty badge logic live here so headless JUnit 5 tests can exercise 100% of studio behavior
 * without requiring Skiko or a live Android Studio frame.
 */
class ArbStudioController(
    private val onScrub: (frameIndex: Long) -> Unit,
    private val onSeekExact: (frameIndex: Long) -> Unit,
    private val onTrimExport: (inFrameIndex: Long, outFrameIndex: Long) -> Unit = { _, _ -> },
    private val onPngExport: (frameIndex: Long) -> Unit,
    private val onRangeChanged: (inFrameIndex: Long, outFrameIndex: Long, playhead: Long) -> Unit = { _, _, _ -> },
    private val onPlayPauseToggle: () -> Unit = {},
    private val onStepFrame: ((delta: Int) -> Unit)? = null,
    private val onSpeedChange: (PlaybackSpeed) -> Unit = {},
    private val onMuteToggle: () -> Unit = {},
    private val onLoopToggle: () -> Unit = {},
    private val onSelectTapRange: () -> Unit = {},
    private val onSelectAroundCrash: () -> Unit = {},
    private val onResetFullRange: () -> Unit = {},
    private val onTrashOriginalToggled: (enabled: Boolean) -> Unit = {},
    private val onRevealInFinder: (path: String) -> Unit = {},
    private val onOpenExportedBundle: (bundleIdOrPath: String, title: String) -> Unit = { _, _ -> },
    /** Resolves a row's source off the EDT (Tier 1 exact / Tier 2 plain log line); the outcome returns via [onSourceJumpOutcome]. */
    private val onSourceJump: (SourceJumpRequest) -> Unit = {},
    /** Opens one candidate chosen from the candidate popover. */
    private val onOpenSourceCandidate: (SourceCandidate) -> Unit = {},
    /** The right pane's tab changed (the editor prioritises the `時刻不明` load when it opens). */
    private val onTabSelected: (StudioRightTab) -> Unit = {},
    private val onExportRequested: ((inFrameIndex: Long, outFrameIndex: Long, format: StudioExportFormat) -> Unit)? = null,
    private val clipboardWriter: (String) -> Unit = ::copyPathToClipboard,
    /** applicationIds of the open IDE project (empty when unknown); called on [computeExecutor], never on the EDT. */
    private val projectApplicationIds: () -> Set<String> = { emptySet() },
    /** Runs heavy log-timeline work (classification, search) off the UI thread; inline by default so headless tests stay deterministic. */
    private val computeExecutor: ((() -> Unit) -> Unit) = { it() },
    /** Delivers a finished background result to the UI thread; inline by default. */
    private val publishUi: ((() -> Unit) -> Unit) = { it() },
    initialBurnTapsOnExport: Boolean = true,
    private val onBurnTapsToggled: (enabled: Boolean) -> Unit = {},
    private val onCloseTab: () -> Unit = {},
    /** Re-requests one auxiliary stream that failed to load (the inline "再読込" action). */
    private val onRetryAuxStream: (AuxStream) -> Unit = {},
    /** Re-sends the IN/OUT range that `edit.update_session` could not persist ("再保存"). */
    private val onRetryEditSave: () -> Unit = {},
    private val onTimeSeek: ((Long, Boolean) -> Unit)? = null,
    private val onTrimPreviewFrame: (Long, (ImageBitmap?) -> Unit) -> Unit = { _, _ -> },
    private val onTrimPreviewEnded: () -> Unit = {},
    private val onTimeRangeChanged: ((StudioTrimRange, playheadFrame: Long) -> Unit)? = null,
    private val onTimeRangeExport: ((StudioTrimRange, StudioExportFormat) -> Unit)? = null,
    private val displayPositionNs: () -> Long? = { null },
) {
    var viewerState: TimelineViewerState? by mutableStateOf(null)
        private set

    var playbackState: PlaybackState by mutableStateOf(PlaybackState())
        private set

    private var playbackBitmap: ImageBitmap? by mutableStateOf(null)
    private var previewBitmap: ImageBitmap? by mutableStateOf(null)
    val frameBitmap: ImageBitmap? get() = previewBitmap ?: playbackBitmap

    var frameImageWidth: Int by mutableStateOf(0)
        private set

    var frameImageHeight: Int by mutableStateOf(0)
        private set

    var approximatePreviewVisible: Boolean by mutableStateOf(false)
        private set

    var activeTab: StudioRightTab by mutableStateOf(StudioRightTab.EVENTS_AND_LOGS)
        private set

    // ---- Log timeline state (design 28: layers, search, asymmetric follow) ----

    /** Everything the bundle recorded (every layer) with its classification; never filtered. */
    var logBase: LogTimelineBase by mutableStateOf(LogTimelineBase.EMPTY)
        private set

    /** Which of the four non-exclusive layers are shown. */
    var layerVisibility: LogLayerVisibility by mutableStateOf(LogLayerVisibility())
        private set

    /** Search bar + severity floor state (text, `Aa`, `.*`, `ヒットのみ`, minimum level). */
    var logQuery: LogSearchQuery by mutableStateOf(LogSearchQuery())
        private set

    /** The rows to show plus hit / error indices and scrubber markers for the current layers + query. */
    var searchResult: LogSearchResult by mutableStateOf(LogSearchResult.EMPTY)
        private set

    /** The compiled form of [logQuery], used to highlight matches in visible rows. */
    var compiledQuery: CompiledLogQuery by mutableStateOf(LogTimelineSearch.compile(LogSearchQuery()))
        private set

    /** Playhead / selection state of the asymmetric video <-> log sync. */
    var followState: TimelineFollowState by mutableStateOf(TimelineFollowState())
        private set

    /** An explicit target app picked in the chip popover (`null` keeps the resolver's choice). */
    var selectedTargetApp: String? by mutableStateOf(null)
        private set

    /** Display index of the search hit (or error) the user last jumped to. */
    var navigationCursor: Int? by mutableStateOf(null)
        private set

    /** Remaining log pages are still streaming in; `null` once everything is loaded. */
    var logLoadProgress: LogLoadProgress? by mutableStateOf(null)
        private set

    /** Pending scroll for the log list (acknowledge with [consumeLogScrollRequest]). */
    var logScrollRequest: LogScrollRequest? by mutableStateOf(null)
        private set

    /** Bumped to ask the Studio root to take keyboard focus back (tab re-selected, focused row vanished). */
    var rootFocusRequestId: Long by mutableStateOf(0L)
        private set

    /** Bumped by `Cmd/Ctrl+F` so the search field takes focus. */
    var searchFocusRequestId: Long by mutableStateOf(0L)
        private set

    /** Set by the list; lets the controller anchor a reflow at what the user is reading. */
    @Volatile
    var logViewportProbe: (() -> LogViewportSnapshot?)? = null

    /** Row-key lookup over the visible rows (selection -> display index), rebuilt per result. */
    private var visibleRowsIndex: TimelineAnchorIndex by mutableStateOf(TimelineAnchorIndex.build(emptyList()))

    /** O(log N) playhead lookup over the visible rows, rebuilt per result. */
    private var playheadIndex: SyncedTimelineIndex by mutableStateOf(SyncedTimelineIndex.EMPTY)

    /** `followPlayhead` is derived: following unless the user is reading elsewhere. */
    val followPlayhead: Boolean get() = followState.mode == SyncFollowMode.FOLLOWING

    val searchFieldState: TextFieldState = TextFieldState("")

    val searchQuery: String get() = logQuery.text

    var selectedExportFormat: StudioExportFormat by mutableStateOf(StudioExportFormat.SHARE_MP4)
        private set

    /** Whether Share MP4 export burns tap ripples & swipe trajectories into `share-taps.mp4`. */
    var burnTapsOnExport: Boolean by mutableStateOf(initialBurnTapsOnExport)
        private set

    var isExporting: Boolean by mutableStateOf(false)
        private set

    var exportProgressLabel: String by mutableStateOf("書き出し中...")
        private set

    var timelineWarnings by mutableStateOf(emptySet<String>())
        private set

    fun showTimelineWarning(message: String) {
        timelineWarnings = timelineWarnings + message
    }

    var errorMessage: String? by mutableStateOf(null)
        private set

    /** Reason `edit.update_session` last failed; `null` when the IN/OUT range is persisted. */
    var editSaveFailure: String? by mutableStateOf(null)
        private set

    var editRetryBusy: Boolean by mutableStateOf(false)
        private set

    fun finishEditRetry() {
        editRetryBusy = false
    }

    fun markEditSaveFailure(reason: String?) {
        editSaveFailure = reason
    }

    val hasUnsavedEditRange: Boolean
        get() = editSaveFailure != null

    fun retryEditSave() {
        if (editSaveFailure == null || editRetryBusy) return
        editRetryBusy = true
        onRetryEditSave()
    }

    /** Streams whose load failed; shown inline with a reload action (never as "0 items"). */
    val failedAuxStreams: List<AuxStreamFailure>
        get() = viewerState?.failedAuxStreams.orEmpty()

    fun retryAuxStream(stream: AuxStream) {
        if (viewerState?.streamState(stream) !is StreamLoadState.Failed) return
        updateState { TimelineViewerReducer.withStreamState(it, stream, StreamLoadState.Pending) }
        onRetryAuxStream(stream)
    }

    /** The rows shown in the list: current layers, severity floor and (optionally) hits only. */
    val syncedRows: List<SyncedEventRow> get() = searchResult.visibleRows

    /** Structure key of the last request to re-derive the rows (dedupes identical publishes). */
    private var lastStructureKey: List<Any?>? = null

    /**
     * Structure key of the base ([logBase]) that was actually applied. A recompute whose current
     * structure differs from it is always a rebase, so a rebase request that was superseded by a
     * query/layer/level change before finishing can never leave newly loaded rows unclassified.
     */
    private var appliedBaseKey: List<Any?>? = null

    @Volatile
    private var latestComputeGeneration = 0L
    private var computeGeneration = 0L
    private var visibilityTouched = false
    private var scrollRequestIds = 0L
    private val sourceJumpCache = LazySourceJumpCache()

    // ---- Derived read-only view properties ----

    val hasVideo: Boolean
        get() = (viewerState?.frameCount ?: 0L) > 0L

    val headerTitle: String
        get() = viewerState?.bundleId ?: "読み込み中..."

    val headerSubtitle: String
        get() {
            val s = viewerState ?: return ""
            // Never fall back to the wire format name (`v2`, `legacy_schema4`, ...).
            val dev = s.summary.device?.let { "${it.model} (API ${it.apiLevel})" } ?: UNKNOWN_DEVICE_LABEL
            val created = s.summary.createdAtUtc?.replace('T', ' ')?.removeSuffix("Z")?.take(19).orEmpty()
            return listOf(dev, created).filter { it.isNotBlank() }.joinToString(" · ")
        }

    val isPlaying: Boolean
        get() = playbackState.mode == PlaybackMode.PLAYING

    val playPauseLabel: String
        get() = if (isPlaying) "一時停止" else "再生"

    val muteLabel: String
        get() = when {
            playbackState.audioState == AudioState.UNAVAILABLE -> "音声なし"
            playbackState.muted || playbackState.audioState == AudioState.MUTED -> "ミュート"
            else -> "音声 ON"
        }

    val muteEnabled: Boolean
        get() = playbackState.audioState != AudioState.UNAVAILABLE

    /** Loop playback toggle state (Owner trial feedback T-6H item 3). */
    val isLoopEnabled: Boolean
        get() = playbackState.loopInSelection

    val loopTooltip: String
        get() = if (isLoopEnabled) "ループ再生 ON" else "ループ再生 OFF"

    var trimPreview: TrimPreviewState? by mutableStateOf(null)
        private set
    private var originalRange: StudioTrimRange? = null
    private var previewGeneration = 0L
    private var scrubFrame: Long? = null
    private var scrubOrigin: Long? = null

    val playheadTimeNs: Long get() = clockTimeNs
    private var clockTimeNs by mutableStateOf(0L)

    private var deferredStopNs: Long? = null

    /** The next presentation tick also delivers a pause/EOF received while a handle was held. */
    fun sampleClock() {
        if (trimPreview != null || scrubOrigin != null) return
        val time = if (isPlaying) displayPositionNs() else deferredStopNs
        time?.let { clockTimeNs = it }
        deferredStopNs = null
    }

    val timecodeText: String
        get() {
            val s = viewerState ?: return "00:00.00 / 00:00.00 · #0"
            val curMs = playheadTimeNs / 1_000_000L
            val durationMs = s.totalDurationMs
            return "${ArbFormatters.formatTimecode(curMs)} / ${ArbFormatters.formatTimecode(durationMs)} · #${s.currentFrameIndex}"
        }

    val exportButtonLabel: String
        get() = if (isExporting) {
            exportProgressLabel
        } else {
            viewerState?.exportCtaLabel ?: ArbFormatters.EXPORT_FULL_LABEL
        }

    val isExportButtonEnabled: Boolean
        get() = hasVideo && !isExporting

    val isBurnTapsVisible: Boolean
        get() = selectedExportFormat == StudioExportFormat.SHARE_MP4

    val activeTapOverlays: List<ActiveTapOverlay>
        get() = viewerState?.let { state ->
            state.activeTapsAtFrame(trimPreview?.frameIndex ?: state.currentFrameIndex, timeNs = trimPreview?.timeNs ?: playheadTimeNs)
        }.orEmpty()

    val isTapOverlayEnabled: Boolean
        get() = viewerState?.showTapOverlay ?: true

    val unanchoredTabLabel: String
        get() = "$UNANCHORED_TAB_TITLE (${viewerState?.unanchoredLogs?.size ?: 0})"

    /** Plain log rows of the bundle (every layer, whatever is currently shown). */
    val mainLogRowCount: Int
        get() = logBase.logRowCount

    val unanchoredLogRowCount: Int
        get() = viewerState?.unanchoredLogs?.size ?: 0

    val isUnanchoredTruncatedBannerVisible: Boolean
        get() = viewerState?.unanchoredTruncatedNotice != null

    val visibleHonestyChipLabels: List<String>
        get() = viewerState?.tier2HonestyChips?.map { it.label }.orEmpty()

    val isExportCompletionBarVisible: Boolean
        get() = viewerState?.exportCompletion != null

    val isSelectTapRangeVisible: Boolean
        get() = viewerState?.canSelectTapRange == true

    val isSelectAroundCrashVisible: Boolean
        get() = viewerState?.canSelectAroundCrash == true

    val isTrashOriginalEnabled: Boolean
        get() = viewerState?.canTrashOriginalAfterExport == true

    val isTrashOriginalSelected: Boolean
        get() = viewerState?.effectiveTrashOriginalAfterExport == true

    val selectionSummaryText: String
        get() = viewerState?.selectionSummaryText.orEmpty()

    val displayWidth: Int?
        get() = viewerState?.summary?.streams?.video?.displayWidth?.takeIf { it > 0 }

    val displayHeight: Int?
        get() = viewerState?.summary?.streams?.video?.displayHeight?.takeIf { it > 0 }

    /** `表示 X / 全 Y 行`: the always-visible trust line (nothing is ever cut). */
    val shownOfTotalText: String
        get() = StudioLoadMessages.logShownOfTotal(searchResult.visibleCount, logBase.totalRowCount)

    /** Rows per layer for the chips (`アプリ N` ... `OS N`). */
    val layerCounts: LogLayerCounts get() = logBase.counts

    /** Apps the `アプリ` chip popover offers (shown only when there is a real choice). */
    val targetAppOptions: List<TargetAppOption>
        get() {
            val available = logBase.resolution.availableAppPackages
            if (available.size < 2) return emptyList()
            val targets = logBase.resolution.targetPackages
            return available.map { TargetAppOption(it, it in targets) }
        }

    /** Where the target app came from (project match, bundle evidence, none). */
    val targetAppSource: TargetAppSource get() = logBase.resolution.source

    /** The target app label of the chip tooltip (`com.example.app`, or empty when none was inferred). */
    val targetAppLabel: String get() = logBase.resolution.targetPackages.sorted().joinToString(", ")

    // ---- State ingestion from ArbBundleFileEditor ----

    fun renderState(next: TimelineViewerState, image: BufferedImage?) {
        renderFrame(next, image?.let(::toImageBitmapOrNull), image?.width ?: 0, image?.height ?: 0)
    }

    /**
     * Applies [next] with an already-converted [bitmap]. Callers convert `BufferedImage` ->
     * `ImageBitmap` off the EDT ([toImageBitmapOrNull]) so playback never copies full frames on
     * the UI thread; a `null` [bitmap] keeps the previous frame.
     */
    fun renderFrame(next: TimelineViewerState, bitmap: ImageBitmap?, width: Int, height: Int) {
        if (viewerState?.axis !== next.axis) {
            clearGesture()
            deferredStopNs = null
        }
        if (trimPreview == null && scrubOrigin == null) syncPlayheadToFrame(viewerState, next)
        viewerState = next
        errorMessage = null
        if (width > 0 && height > 0) {
            frameImageWidth = width
            frameImageHeight = height
            if (bitmap != null) playbackBitmap = bitmap
        }
        approximatePreviewVisible = next.showApproximatePreviewBadge || playbackState.isApproximate
        rebuildSyncedRows(next)
    }

    /**
     * Keeps [playheadTimeNs] on the displayed frame when an editor-side change (a range preset,
     * or a degraded open without a playback controller) moves `currentFrameIndex`. A time inside
     * the frame's hold, including its right boundary, is kept. While playing the presentation
     * clock owns the time, so a late frame or state update never pulls the playhead back.
     */
    private fun syncPlayheadToFrame(previous: TimelineViewerState?, next: TimelineViewerState) {
        val axis = next.axis
        val hold = axis.start(next.currentFrameIndex)..axis.outTime(next.currentFrameIndex)
        val stale = previous == null || previous.axis !== axis || (!isPlaying && previous.currentFrameIndex != next.currentFrameIndex && playheadTimeNs !in hold)
        if (stale) clockTimeNs = displayPositionNs()?.takeIf { it in hold } ?: hold.first
    }

    /** Merges a newly published SHM frame into controller-owned state (preserving UI edits). */
    fun applyFramePublished(meta: ShmFrameMeta, image: BufferedImage?) {
        val current = viewerState ?: return
        renderState(TimelineViewerReducer.onFramePublished(current, meta), image)
    }

    /** Merges a published SHM frame whose bitmap was converted off the EDT. */
    fun applyFramePublished(meta: ShmFrameMeta, bitmap: ImageBitmap?, width: Int, height: Int) {
        val current = viewerState ?: return
        renderFrame(TimelineViewerReducer.onFramePublished(current, meta), bitmap, width, height)
    }

    /** Applies an editor-originated change on top of controller-owned state. */
    fun updateState(transform: (TimelineViewerState) -> TimelineViewerState) {
        val current = viewerState ?: return
        renderState(transform(current), image = null)
    }

    var playbackError by mutableStateOf<String?>(null)
        private set

    fun showPlaybackError(message: String) {
        playbackError = message
    }

    fun renderPlaybackState(pb: PlaybackState) {
        if (pb.mode == PlaybackMode.PLAYING) playbackError = null
        playbackState = pb
        approximatePreviewVisible = pb.isApproximate || (viewerState?.showApproximatePreviewBadge == true)
        val current = viewerState
        if (current != null) {
            if (scrubOrigin != null) return
            val sampled = displayPositionNs() ?: if (current.currentFrameIndex == pb.currentFrameIndex) {
                clockTimeNs
            } else {
                current.axis.start(pb.currentFrameIndex)
            }
            if (trimPreview == null) clockTimeNs = sampled
            deferredStopNs = sampled.takeIf { trimPreview != null && pb.mode == PlaybackMode.PAUSED }
            if (current.currentFrameIndex != pb.currentFrameIndex) {
                viewerState = current.copy(currentFrameIndex = pb.currentFrameIndex)
            }
        }
    }

    fun showError(message: String) {
        errorMessage = message
    }

    // ---- User actions from Jewel Compose UI & headless tests ----

    fun selectTab(tab: StudioRightTab) {
        if (tab != activeTab) cancelGesture()
        activeTab = tab
        onTabSelected(tab)
    }

    fun selectDetailsTab() {
        selectTab(StudioRightTab.DETAILS)
    }

    // ---- Search, layers, severity ---------------------------------------------------------------

    /** Applies the search text (the Studio debounces typing by 120 ms before calling this). */
    fun updateSearchQuery(query: String) {
        if (searchFieldState.text.toString() != query) {
            searchFieldState.setTextAndPlaceCursorAtEnd(query)
        }
        if (query == logQuery.text) return
        changeQuery(logQuery.copy(text = query))
    }

    fun toggleCaseSensitive() = changeQuery(logQuery.copy(caseSensitive = !logQuery.caseSensitive))

    fun toggleRegex() = changeQuery(logQuery.copy(regex = !logQuery.regex))

    /** `ヒットのみ`: optional narrowing; off by default so the surrounding lines stay. */
    fun toggleHitsOnly() = changeQuery(logQuery.copy(filterToHitsOnly = !logQuery.filterToHitsOnly))

    fun selectMinLevel(level: LogSeverityFloor) {
        if (level != logQuery.minLevel) changeQuery(logQuery.copy(minLevel = level))
    }

    private fun changeQuery(next: LogSearchQuery) {
        val rowsChange = next.filterToHitsOnly != logQuery.filterToHitsOnly ||
            next.minLevel != logQuery.minLevel ||
            (next.filterToHitsOnly && next != logQuery)
        logQuery = next
        navigationCursor = null
        recompute(rebase = false, anchor = if (rowsChange) captureViewportAnchor() else null)
    }

    /** Clears the search text (`Escape` pressed again after leaving the field). */
    fun clearSearch() {
        searchFieldState.setTextAndPlaceCursorAtEnd("")
        if (logQuery.text.isNotEmpty()) changeQuery(logQuery.copy(text = ""))
    }

    /** Toggles one layer chip; the reading position is kept across the reflow. */
    fun toggleLayer(layer: LogLayer) = setLayerVisible(layer, !layerVisibility.isVisible(layer))

    fun setLayerVisible(layer: LogLayer, visible: Boolean) {
        if (layerVisibility.isVisible(layer) == visible) return
        visibilityTouched = true
        layerVisibility = layerVisibility.withLayer(layer, visible)
        logFollow(TimelineFollowEvent.LayerToggled)
        recompute(rebase = false, anchor = captureViewportAnchor())
    }

    /** Switches the app the `アプリ` layer stands for (`null` = the resolver's choice again). */
    fun selectTargetApp(packageName: String?) {
        if (packageName == selectedTargetApp) return
        selectedTargetApp = packageName
        lastStructureKey = null
        viewerState?.let { recompute(rebase = true, anchor = captureViewportAnchor()) }
    }

    /** Notices under the search bar: hits hidden by an OFF layer or by the severity floor. */
    val searchNotices: List<LogSearchNotice>
        get() {
            val result = searchResult
            if (!compiledQuery.isActive) return emptyList()
            val out = ArrayList<LogSearchNotice>(2)
            for ((layer, count) in result.hiddenLayerHitCounts) {
                val label = layerLabel(layer)
                out += LogSearchNotice(
                    LogSearchNotice.Kind.HIDDEN_LAYER,
                    "$label 層に ${formatCount(count)} 件ヒット",
                    "$label を表示",
                    layer,
                )
            }
            if (result.hasBelowSeverityHits) {
                out += LogSearchNotice(
                    LogSearchNotice.Kind.BELOW_SEVERITY,
                    "レベル制限で ${formatCount(result.belowSeverityHitCount)} 件非表示",
                    "${LogSeverityFloor.VERBOSE.letter} に戻す",
                )
            }
            return out
        }

    fun applySearchNotice(notice: LogSearchNotice) {
        when (notice.kind) {
            LogSearchNotice.Kind.HIDDEN_LAYER -> notice.layer?.let { setLayerVisible(it, true) }
            LogSearchNotice.Kind.BELOW_SEVERITY -> selectMinLevel(LogSeverityFloor.VERBOSE)
        }
    }

    /** `3 / 24`, or `24 件` before the first jump, or `ヒットなし`; empty while no query is active. */
    val searchStatusText: String
        get() {
            if (!compiledQuery.isActive) return ""
            val hits = searchResult.hitCount
            if (hits == 0) return "ヒットなし"
            val ordinal = navigationCursor?.let { searchResult.hitOrdinal(it) }
            return if (ordinal != null) "$ordinal / ${formatCount(hits)}" else "${formatCount(hits)} 件"
        }

    val errorCount: Int get() = searchResult.errorCount

    fun nextHit() = jumpToDisplayRow(searchResult.nextHitIndex(navigationAnchorIndex()), CENTER_ON_JUMP)

    fun previousHit() = jumpToDisplayRow(searchResult.prevHitIndex(navigationAnchorIndex()), CENTER_ON_JUMP)

    fun nextError() = jumpToDisplayRow(searchResult.nextErrorIndex(navigationAnchorIndex()), CENTER_ON_JUMP)

    fun previousError() = jumpToDisplayRow(searchResult.prevErrorIndex(navigationAnchorIndex()), CENTER_ON_JUMP)

    /** Where prev/next start from: the last jump, else the selected row, else the row at the playhead. */
    private fun navigationAnchorIndex(): Int? =
        navigationCursor ?: selectedRowIndex ?: playheadRowIndex

    private fun jumpToDisplayRow(index: Int?, mode: LogScrollRequest.Mode) {
        val i = index ?: return
        val row = searchResult.visibleRows.getOrNull(i) ?: return
        navigationCursor = i
        selectLogRow(row)
        requestLogScroll(i, mode)
    }

    private fun layerLabel(layer: LogLayer): String = when (layer) {
        LogLayer.APP -> "アプリ"
        LogLayer.INTERACTION -> "操作"
        LogLayer.OTHER_APP -> "他アプリ"
        LogLayer.OS -> "OS"
    }

    private fun formatCount(count: Int): String = String.format(java.util.Locale.ROOT, "%,d", count)

    // ---- Selection, playhead and the asymmetric follow state ---------------------------------------

    /** The row selected by click / arrows (`null` when none, or when it is filtered out). */
    val selectedRowKey: String? get() = followState.selectedRowKey

    /** Display index of [selectedRowKey] in the visible rows. */
    val selectedRowIndex: Int?
        get() = selectedRowKey?.let { visibleRowsIndex.indexOfRowKey(it) }

    /** Display index of the row at the current video time (O(log N)). */
    val playheadRowIndex: Int? get() = playheadIndex.activeIndexAt(playheadTimeNs)

    /** Alias kept for callers written before the follow state existed. */
    val activeTimelineItemIndex: Int? get() = playheadRowIndex

    internal fun logFollow(event: TimelineFollowEvent) {
        followState = reduceTimelineFollow(followState, event)
    }

    /** Called by the list for every playhead row change (`playing` selects the tick vs seek event). */
    fun observePlayheadRow(index: Int?) {
        logFollow(
            if (isPlaying) TimelineFollowEvent.PlaybackProgressed(index) else TimelineFollowEvent.PlayheadRowChanged(index),
        )
    }

    /** The user scrolled the log list by wheel, trackpad, scrollbar or drag. */
    fun onUserScrolledLog() = logFollow(TimelineFollowEvent.UserScrolledLog)

    /** The floating `現在時刻へ` pill. */
    fun returnToPlayhead() {
        logFollow(TimelineFollowEvent.ReturnToPlayheadClicked)
        playheadRowIndex?.let { requestLogScroll(it, LogScrollRequest.Mode.TOP_THIRD) }
    }

    /** `Space` toggles playback; starting while the playhead row is on screen resumes following. */
    fun togglePlayPause() {
        if (!isPlaying) logFollow(TimelineFollowEvent.PlaybackStarted(playheadRowInViewport()))
        onPlayPauseToggle()
    }

    /** Selecting a row selects it and seeks the video to it; the list never moves under the pointer. */
    fun selectLogRow(row: SyncedEventRow) {
        logFollow(TimelineFollowEvent.LogRowClicked(row.rowKey))
        row.mediaTimeNs?.let { seekTime(it, settled = true, fromLogRow = true) }
    }

    /** `↑` / `↓`: the previous / next visible row, selected, with the video following. */
    fun selectRelativeRow(delta: Int) {
        val rows = searchResult.visibleRows
        if (rows.isEmpty()) return
        val from = selectedRowIndex ?: playheadRowIndex ?: if (delta > 0) -1 else rows.size
        val target = (from + delta).coerceIn(0, rows.size - 1)
        navigationCursor = null
        selectLogRow(rows[target])
        requestLogScroll(target, LogScrollRequest.Mode.ENSURE_VISIBLE)
    }

    fun requestLogScroll(rowIndex: Int, mode: LogScrollRequest.Mode, offsetPx: Int = 0) {
        logScrollRequest = LogScrollRequest(++scrollRequestIds, rowIndex, mode, offsetPx)
    }

    fun consumeLogScrollRequest(id: Long) {
        if (logScrollRequest?.id == id) logScrollRequest = null
    }

    fun requestRootFocus() {
        rootFocusRequestId++
    }

    fun requestSearchFocus() {
        searchFocusRequestId++
    }

    /** Whether the playhead row is currently on screen (unknown viewport counts as visible). */
    private fun playheadRowInViewport(): Boolean {
        val index = playheadRowIndex ?: return true
        val snapshot = logViewportProbe?.invoke() ?: return true
        return index in snapshot.firstVisibleIndex..snapshot.lastVisibleIndex
    }

    /** Anchors the reading position before a reflow: the selected row, else the playhead row, else the top row. */
    private fun captureViewportAnchor(): TimelineViewportAnchor? {
        val snapshot = logViewportProbe?.invoke() ?: return null
        val rows = searchResult.visibleRows
        if (rows.isEmpty() || snapshot.itemOffsets.isEmpty()) return null
        val offsets = snapshot.itemOffsets.toMap()
        val index = selectedRowIndex?.takeIf { it in offsets }
            ?: playheadRowIndex?.takeIf { it in offsets }
            ?: snapshot.firstVisibleIndex.takeIf { it in offsets }
            ?: return null
        val row = rows.getOrNull(index) ?: return null
        return TimelineViewportAnchor(
            rowKey = row.rowKey,
            boottimeNs = row.boottimeNs,
            viewportOffsetPx = offsets.getValue(index),
            sourceIndex = searchResult.visibleSourceIndices.getOrNull(index),
            epochOrder = row.epochOrder,
        )
    }

    /** Trim membership is decided at paint time: moving IN/OUT never rebuilds or copies the rows. */
    fun isRowInTrimRange(row: SyncedEventRow): Boolean = viewerState?.isTimeInTrimRange(row.mediaTimeNs) ?: true

    /** Progress of the background log stream (`null` clears it). */
    fun setLogLoadProgress(loaded: Int, total: Int, complete: Boolean) {
        logLoadProgress = if (complete || total <= 0 || loaded >= total) null else LogLoadProgress(loaded, total)
    }

    fun selectExportFormat(format: StudioExportFormat) {
        selectedExportFormat = format
    }

    fun stepFrame(delta: Int) {
        deferredStopNs = null
        val s = viewerState ?: return
        val next = TimelineViewerReducer.stepFrame(s, delta.toLong())
        viewerState = next
        logFollow(TimelineFollowEvent.VideoSeekedOrStepped)
        clockTimeNs = next.axis.start(next.currentFrameIndex)
        onStepFrame?.invoke(delta) ?: onSeekExact(next.currentFrameIndex)
        notifyRange(next)
    }

    fun cycleSpeed() {
        val nextSpeed = when (playbackState.speed) {
            PlaybackSpeed.QUARTER -> PlaybackSpeed.HALF
            PlaybackSpeed.HALF -> PlaybackSpeed.NORMAL
            PlaybackSpeed.NORMAL -> PlaybackSpeed.DOUBLE
            PlaybackSpeed.DOUBLE -> PlaybackSpeed.QUARTER
        }
        playbackState = playbackState.copy(speed = nextSpeed)
        onSpeedChange(nextSpeed)
    }

    fun toggleMute() = onMuteToggle()

    /** Flips the loop playback toggle (Owner trial feedback T-6H item 3). */
    fun toggleLoop() = onLoopToggle()

    fun toggleTapOverlay() {
        val s = viewerState ?: return
        viewerState = s.copy(showTapOverlay = !s.showTapOverlay)
    }

    /** Explicitly sets the follow mode (kept for older callers): ON returns to the playhead, OFF detaches. */
    fun selectFollowPlayhead(enabled: Boolean) {
        logFollow(if (enabled) TimelineFollowEvent.ReturnToPlayheadClicked else TimelineFollowEvent.UserScrolledLog)
    }

    /**
     * Seeks the video to [timeNs]. A seek the *user* makes on the video (timeline click, scrub, step)
     * re-attaches the log list to the playhead; [fromLogRow] marks the seek a log-row selection itself
     * causes, which must leave the list exactly where it is.
     */
    fun seekTime(timeNs: Long, settled: Boolean = true, fromLogRow: Boolean = false) {
        val s = viewerState ?: return
        if (s.frameCount == 0L) return
        if (!fromLogRow) logFollow(TimelineFollowEvent.VideoSeekedOrStepped)
        deferredStopNs = null
        val time = timeNs.coerceIn(0, s.axis.endNs)
        val frame = s.axis.frameAt(time)
        if (!settled && scrubOrigin == null) scrubOrigin = clockTimeNs
        clockTimeNs = time
        viewerState = s.copy(currentFrameIndex = frame)
        if (settled) {
            scrubOrigin = null
            scrubFrame = null
            onTimeSeek?.invoke(time, true) ?: onSeekExact(frame)
            notifyRange(checkNotNull(viewerState))
        } else if (scrubFrame != frame) {
            scrubFrame = frame
            onTimeSeek?.invoke(time, false) ?: onScrub(frame)
        }
    }

    internal val gestureActive get() = originalRange != null || scrubOrigin != null

    internal fun cancelGesture() {
        val original = originalRange
        val seek = scrubOrigin
        clearGesture()
        if (original != null) {
            viewerState = viewerState?.copy(inTimeNs = original.inTimeNs, outTimeNs = original.outTimeNs)
        }
        if (seek != null) {
            val state = viewerState ?: return
            val frame = state.axis.frameAt(seek)
            clockTimeNs = seek
            viewerState = state.copy(currentFrameIndex = frame)
            onTimeSeek?.invoke(seek, true) ?: onSeekExact(frame)
        }
    }

    private fun clearGesture() {
        originalRange = null
        scrubFrame = null
        scrubOrigin = null
        if (trimPreview != null) onTrimPreviewEnded()
        trimPreview = null
        previewBitmap = null
        previewGeneration++
    }

    internal fun dragTrim(edge: TrimEdge, pointerTime: Long, settled: Boolean) {
        val state = viewerState ?: return
        if (state.frameCount == 0L) return
        val next = TimelineViewerReducer.setEdge(state, edge, pointerTime)
        if (settled) {
            commitRange(next)
            return
        }
        if (originalRange == null) originalRange = state.trimRange()
        viewerState = next
        val time = if (edge == TrimEdge.IN) next.inTimeNs else next.outTimeNs
        val frame = if (edge == TrimEdge.IN) next.inFrameIndex else next.outFrameIndex
        previewBoundary(edge, time, frame)
    }

    private fun previewBoundary(edge: TrimEdge, time: Long, frame: Long) {
        val previous = trimPreview
        trimPreview = TrimPreviewState(edge, time, frame)
        if (previous?.frameIndex == frame) return
        previewBitmap = null
        val generation = ++previewGeneration
        onTrimPreviewFrame(frame) { bitmap ->
            if (generation == previewGeneration) {
                previewBitmap = bitmap
                if (bitmap == null) showTimelineWarning("トリム境界のプレビューを表示できませんでした。")
            }
        }
    }

    private fun notifyRange(state: TimelineViewerState) {
        val handler = onTimeRangeChanged
        if (handler != null) handler(state.trimRange(), state.currentFrameIndex)
        else onRangeChanged(state.inFrameIndex, state.outFrameIndex, state.currentFrameIndex)
    }

    private fun commitRange(next: TimelineViewerState) {
        clearGesture()
        viewerState = next
        notifyRange(next)
    }

    /** A held nudge button previews its candidate until click commits or the press is cancelled. */
    internal fun previewNudge(edge: TrimEdge, direction: Int, byTime: Boolean): TrimPreviewState? {
        val state = viewerState ?: return null
        if (gestureActive || state.frameCount == 0L) return null
        val next = TimelineViewerReducer.nudge(state, edge, direction, byTime)
        if (edge == TrimEdge.IN) previewBoundary(edge, next.inTimeNs, next.inFrameIndex)
        else previewBoundary(edge, next.outTimeNs, next.outFrameIndex)
        return trimPreview
    }

    internal fun releaseNudge(preview: TrimPreviewState?) {
        if (preview != null && trimPreview === preview && !gestureActive) {
            clearGesture()
        }
    }

    internal fun nudge(edge: TrimEdge, direction: Int, byTime: Boolean) {
        val state = viewerState ?: return
        if (state.frameCount <= 0) return
        commitRange(TimelineViewerReducer.nudge(state, edge, direction, byTime))
    }

    fun seekExactFrame(frameIndex: Long) {
        deferredStopNs = null
        val s = viewerState ?: return
        if (s.frameCount <= 0L) return
        val clamped = frameIndex.coerceIn(0L, s.frameCount - 1L)
        clockTimeNs = s.axis.start(clamped)
        viewerState = s.copy(currentFrameIndex = clamped)
        logFollow(TimelineFollowEvent.VideoSeekedOrStepped)
        onSeekExact(clamped)
        notifyRange(checkNotNull(viewerState))
    }

    fun applyInFrame(frameIndex: Long, settled: Boolean) {
        val s = viewerState ?: return
        val next = TimelineViewerReducer.setInFrame(s, frameIndex)
        viewerState = next
        if (settled) {
            notifyRange(next)
        }
    }

    fun applyOutFrame(frameIndex: Long, settled: Boolean) {
        val s = viewerState ?: return
        val next = TimelineViewerReducer.setOutFrame(s, frameIndex)
        viewerState = next
        if (settled) {
            notifyRange(next)
        }
    }

    fun markInAtPlayhead() {
        viewerState?.takeIf { it.frameCount > 0 }?.let { commitRange(TimelineViewerReducer.setEdge(it, TrimEdge.IN, playheadTimeNs)) }
    }

    fun markOutAtPlayhead() {
        viewerState?.takeIf { it.frameCount > 0 }?.let { commitRange(TimelineViewerReducer.setEdge(it, TrimEdge.OUT, playheadTimeNs)) }
    }

    internal fun selectRange(start: Long, end: Long) {
        viewerState?.let { commitRange(TimelineViewerReducer.setRange(it, start, end)) }
    }

    fun selectTapRange() {
        onSelectTapRange()
    }

    fun selectAroundCrash() {
        onSelectAroundCrash()
    }

    fun resetFullRange() {
        onResetFullRange()
    }

    fun toggleTrashOriginal(enabled: Boolean) {
        val s = viewerState ?: return
        val next = TimelineViewerReducer.setTrashOriginalAfterExport(s, enabled)
        viewerState = next
        onTrashOriginalToggled(next.effectiveTrashOriginalAfterExport)
    }

    fun toggleBurnTapsOnExport(enabled: Boolean) {
        burnTapsOnExport = enabled
        onBurnTapsToggled(enabled)
    }

    fun setExporting(
        exporting: Boolean,
        label: String = if (burnTapsOnExport) "焼き込み書き出し中..." else "書き出し中...",
    ) {
        isExporting = exporting
        if (exporting) {
            exportProgressLabel = label
        }
    }

    fun closeStudioTab() {
        onCloseTab()
    }

    fun triggerExport() {
        if (isExporting) return
        val s = viewerState ?: return
        onTimeRangeExport?.let { export ->
            export(s.trimRange(), selectedExportFormat)
            return
        }
        val handler = onExportRequested
        if (handler != null) {
            handler(s.inFrameIndex, s.outFrameIndex, selectedExportFormat)
        } else {
            onTrimExport(s.inFrameIndex, s.outFrameIndex)
        }
    }

    fun requestPngExport() {
        val s = viewerState ?: return
        onPngExport(s.currentFrameIndex)
    }

    fun revealBundleInFinder() {
        viewerState?.path?.let(onRevealInFinder)
    }

    fun revealExportedInFinder() {
        viewerState?.exportCompletion?.outputPath?.let(onRevealInFinder)
    }

    fun copyExportedPath() {
        val path = viewerState?.exportCompletion?.outputPath ?: return
        clipboardWriter(path)
    }

    fun openExportedBundleInNewTab() {
        val info = viewerState?.exportCompletion ?: return
        val id = info.bundleId ?: info.outputPath
        val title = info.bundleId ?: runCatching { Path.of(info.outputPath).fileName.toString() }.getOrDefault(id)
        onOpenExportedBundle(id, title)
    }

    fun dismissExportCompletion() {
        viewerState = viewerState?.copy(exportCompletion = null)
    }

    /** Whether the `アプリ` chip's app list popover is open (closed first by `Escape`). */
    var appPopoverOpen: Boolean by mutableStateOf(false)

    /** Copies the selected row (or any row) as `time level tag: message` to the clipboard. */
    fun copyRowText(row: SyncedEventRow) {
        val time = row.mediaTimeNs?.div(1_000_000L)?.let(ArbFormatters::formatTimecode).orEmpty()
        val head = listOfNotNull(time.takeIf { it.isNotEmpty() }, row.level, row.tag).joinToString(" ")
        clipboardWriter(if (row.kind == SyncedEventKind.LOG) "$head: ${row.detail}" else "${row.title} ${row.detail}".trim())
    }

    // ---- Source jump (Tier 1 exact / Tier 2 plain log line) -------------------------------------------

    /** Short-lived notice shown while a jump waits for indexing (`インデックス作成中…`); not an error. */
    var sourceJumpNotice: String? by mutableStateOf(null)
        private set

    /** Equally plausible places for the jump in progress; non-null shows the candidate popover. */
    var sourceChoices: List<SourceCandidate>? by mutableStateOf(null)
        private set

    var sourceChoiceIndex: Int by mutableStateOf(0)
        private set

    /** The lazily parsed Tier 1 target of [row] (stack frame, `File.kt:NN`, crash, screen), `null` for plain lines. */
    fun sourceJumpTargetOf(row: SyncedEventRow): SourceJumpTarget? = sourceJumpCache.resolve(row)

    /** Jump to one exact location (a stack frame link, the legacy pill). */
    fun jumpToSource(target: SourceJumpTarget) {
        onSourceJump(SourceJumpRequest(target = target))
    }

    /** Jump from a log row: its exact target when it has one, else the line that printed it. */
    fun jumpToSourceForRow(row: SyncedEventRow) {
        val request = sourceRequestFor(row) ?: return
        sourceChoices = null
        onSourceJump(request)
    }

    internal fun sourceRequestFor(row: SyncedEventRow): SourceJumpRequest? {
        val target = sourceJumpTargetOf(row)
        val query = if (row.kind == SyncedEventKind.LOG) {
            LogSourceQueryExtractor.extract(row.tag, row.detail, row.level, row.packageName)
        } else {
            null
        }
        val label = target?.displayLabel ?: row.tag?.takeIf { it.isNotBlank() } ?: row.title
        return SourceJumpRequest(target, query, label).takeIf { it.isResolvable }
    }

    /** `Enter` / `F4` and the `ソースへ移動` button of the selected row. */
    fun jumpToSourceOfSelectedRow() {
        val index = selectedRowIndex ?: return
        searchResult.visibleRows.getOrNull(index)?.let(::jumpToSourceForRow)
    }

    /** Result of a jump, delivered on the UI thread by the editor. */
    fun onSourceJumpOutcome(outcome: SourceJumpOutcome) {
        when (outcome) {
            SourceJumpOutcome.WaitingForIndex -> sourceJumpNotice = SourceJumpMessages.WAITING_FOR_INDEX
            is SourceJumpOutcome.Opened -> {
                sourceJumpNotice = null
                sourceChoices = null
            }
            is SourceJumpOutcome.Ambiguous -> {
                sourceJumpNotice = null
                sourceChoices = outcome.candidates
                sourceChoiceIndex = 0
            }
            is SourceJumpOutcome.NotFound -> {
                sourceJumpNotice = null
                sourceChoices = null
                showError(SourceJumpMessages.notFound(outcome.label))
            }
        }
    }

    fun moveSourceChoice(delta: Int) {
        val choices = sourceChoices ?: return
        sourceChoiceIndex = (sourceChoiceIndex + delta).coerceIn(0, choices.size - 1)
    }

    fun chooseSourceCandidate(index: Int = sourceChoiceIndex) {
        val candidate = sourceChoices?.getOrNull(index) ?: return
        sourceChoices = null
        // The popover entry that held keyboard focus is gone: the Studio root takes it back (Space keeps working).
        requestRootFocus()
        onOpenSourceCandidate(candidate)
    }

    /** Closes the candidate list; [restoreFocus] hands keyboard focus to the root unless the caller places it itself. */
    fun dismissSourceChoices(restoreFocus: Boolean = true) {
        sourceChoices = null
        if (restoreFocus) requestRootFocus()
    }

    fun triggerSnapInAtRow(rowIndex: Int) {
        syncedRows.getOrNull(rowIndex)?.frameIndex?.let { applyInFrame(it, settled = true) }
    }

    fun triggerSourceJumpAtRow(rowIndex: Int) {
        syncedRows.getOrNull(rowIndex)?.let(::jumpToSourceForRow)
    }

    // ---- Background recompute -----------------------------------------------------------------------

    /** Identity key of everything the classified base stands on (see [rebuildSyncedRows]). */
    private fun structureKeyOf(s: TimelineViewerState): List<Any?> = listOf(
        System.identityHashCode(s.mainLogs),
        System.identityHashCode(s.mainTaps),
        System.identityHashCode(s.crashes),
        System.identityHashCode(s.screens),
        System.identityHashCode(s.summary.epochs),
        System.identityHashCode(s.summary.epochFrameRanges),
        System.identityHashCode(s.summary.appLogs),
        s.axis,
        s.frameCount,
        selectedTargetApp,
    )

    /**
     * Re-derives the rows when the bundle's log structure (logs, taps, crashes, screens, epochs, the
     * target-app pick) changed. Trim edits and frame ticks leave the key unchanged and cost nothing.
     */
    private fun rebuildSyncedRows(s: TimelineViewerState) {
        val structureKey = structureKeyOf(s)
        if (structureKey == lastStructureKey) return
        lastStructureKey = structureKey
        recompute(rebase = true, anchor = null)
    }

    /**
     * Classifies (when [rebase]) and evaluates the whole log set off the UI thread, keeping only the
     * newest request (older ones are cancelled), then publishes the result and restores [anchor].
     */
    private fun recompute(rebase: Boolean, anchor: TimelineViewportAnchor?) {
        val state = viewerState ?: return
        val generation = ++computeGeneration
        latestComputeGeneration = generation
        val query = logQuery
        val requestedVisibility = layerVisibility
        val untouched = !visibilityTouched
        val previousBase = logBase
        val targetOverride = selectedTargetApp
        val duration = state.axis.endNs
        // Whatever asked for this pass, the base must be rebuilt when the state it stands on is not the
        // one that was applied last (an earlier rebase may have been cancelled by this very request).
        val structureKey = structureKeyOf(state)
        val mustRebase = rebase || previousBase === LogTimelineBase.EMPTY || structureKey != appliedBaseKey
        computeExecutor {
            if (latestComputeGeneration != generation) return@computeExecutor
            val base = if (mustRebase) {
                LogTimelinePipeline.build(
                    state,
                    projectAppIds = runCatching { projectApplicationIds() }.getOrDefault(emptySet()),
                    targetOverride = targetOverride,
                )
            } else {
                previousBase
            }
            val visibility = if (untouched && mustRebase) base.resolution.defaultVisibility() else requestedVisibility
            val compiled = LogTimelineSearch.compile(query)
            val result = try {
                LogTimelineSearch.evaluate(
                    base.rows, visibility, compiled, duration,
                    isCancelled = { latestComputeGeneration != generation },
                )
            } catch (_: LogSearchCancelledException) {
                return@computeExecutor
            }
            val timeline = SyncedTimelineIndex.build(result.visibleRows)
            publishUi {
                if (latestComputeGeneration == generation) {
                    if (mustRebase) appliedBaseKey = structureKey
                    applyLogResult(base, visibility, compiled, result, timeline, anchor)
                }
            }
        }
    }

    private fun applyLogResult(
        base: LogTimelineBase,
        visibility: LogLayerVisibility,
        compiled: CompiledLogQuery,
        result: LogSearchResult,
        timeline: SyncedTimelineIndex,
        anchor: TimelineViewportAnchor?,
    ) {
        logBase = base
        if (!visibilityTouched) layerVisibility = visibility
        compiledQuery = compiled
        searchResult = result
        playheadIndex = timeline
        visibleRowsIndex = TimelineAnchorIndex.build(result.visibleRows)
        if (navigationCursor?.let { it >= result.visibleCount } == true) navigationCursor = null
        if (anchor != null) {
            val index = resolveAnchorIndexAfterReflow(
                result.visibleRows, anchor, visibleRowsIndex, result.visibleSourceIndices,
            )
            if (index != null) requestLogScroll(index, LogScrollRequest.Mode.RESTORE_OFFSET, anchor.viewportOffsetPx)
        }
    }

    companion object {
        const val APPROXIMATE_BADGE_TEXT: String = APPROXIMATE_PREVIEW_BADGE_TEXT
        private val CENTER_ON_JUMP = LogScrollRequest.Mode.CENTER
        const val BURN_TAPS_TOGGLE_LABEL: String = "タップ・スワイプを動画に焼き込む"

        /**
         * Converts a decoded frame to a Compose [ImageBitmap] (a full pixel copy). Safe to call off
         * the EDT; returns `null` where Skiko natives are unavailable (headless JUnit).
         */
        fun toImageBitmapOrNull(image: BufferedImage): ImageBitmap? =
            runCatching { image.toComposeImageBitmap() }.getOrNull()

        /**
         * Stable, collision-free LazyColumn keys. Duplicate base keys (e.g. two crash markers from
         * the same source log line) would otherwise throw `IllegalArgumentException` inside
         * Compose and blank the whole Studio panel; repeats get a `#n` suffix.
         */
        fun <T> uniqueKeys(items: List<T>, baseKey: (T) -> String): List<String> {
            val seen = HashMap<String, Int>(items.size * 2)
            return items.map { item ->
                val base = baseKey(item)
                val n = seen.merge(base, 1, Int::plus) ?: 1
                if (n == 1) base else "$base#$n"
            }
        }

        fun syncedRowKey(row: SyncedEventRow): String = "${row.kind.name}-${row.seq}-${row.boottimeNs}"

        /** Studio header text when a bundle carries no device information. */
        const val UNKNOWN_DEVICE_LABEL: String = "端末不明"

        /**
         * Mirrors arb-core's map_touch_to_frame before scaling frame pixels to the canvas.
         */
        fun mapTapToCanvasPoint(
            tapX: Double,
            tapY: Double,
            drawRect: Rectangle,
            videoW: Int,
            videoH: Int,
            displayW: Int? = null,
            displayH: Int? = null,
        ): Pair<Int, Int>? {
            if (!tapX.isFinite() || !tapY.isFinite() || tapX < 0.0 || tapY < 0.0) return null
            if (videoW <= 0 || videoH <= 0) return null
            val (dw, dh) = when {
                displayW == null && displayH == null -> 1 to 1
                displayW != null && displayW > 0 && displayH != null && displayH > 0 -> displayW to displayH
                else -> return null
            }
            if (tapX > dw || tapY > dh) return null
            val frameX = (tapX / dw * videoW).coerceAtMost(videoW - 1.0)
            val frameY = (tapY / dh * videoH).coerceAtMost(videoH - 1.0)
            val cx = drawRect.x + (frameX * drawRect.width / videoW).toInt()
            val cy = drawRect.y + (frameY * drawRect.height / videoH).toInt()
            return cx to cy
        }
    }
}

private fun copyPathToClipboard(text: String) {
    runCatching {
        com.intellij.openapi.ide.CopyPasteManager.getInstance().setContents(StringSelection(text))
    }.onFailure {
        runCatching {
            Toolkit.getDefaultToolkit().systemClipboard.setContents(StringSelection(text), null)
        }
    }
}
