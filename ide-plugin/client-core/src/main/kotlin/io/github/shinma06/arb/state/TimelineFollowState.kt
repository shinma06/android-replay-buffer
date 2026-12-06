package io.github.shinma06.arb.state

/**
 * Asymmetric video <-> log follow mode (design 28 §1.2).
 *
 * - [FOLLOWING]: the log list tracks the playhead row; playback ticks may scroll.
 * - [DETACHED_READING]: the user is reading elsewhere in the log; playback must **never** pull the
 *   list back (a floating "jump to current time" pill is shown instead).
 */
enum class SyncFollowMode {
    FOLLOWING,
    DETACHED_READING,
}

/**
 * Visual anchor recorded before a reflow (layer toggle, filter change) so the same reading
 * position can be restored afterwards: the row that was at the anchor spot, its position in the
 * full (unfiltered) row list, its boot epoch and boottime for nearest-row fallback when that row
 * disappears, and its pixel offset inside the viewport.
 *
 * [sourceIndex] is the row's index in the *input* list of [LogTimelineSearch.evaluate]
 * (`LogSearchResult.visibleSourceIndices` value). It is epoch- and null-time-safe, so it is the
 * primary fallback; ([epochOrder], [boottimeNs]) is only used when it is unavailable.
 */
data class TimelineViewportAnchor(
    val rowKey: String,
    val boottimeNs: Long?,
    val viewportOffsetPx: Int,
    val sourceIndex: Int? = null,
    val epochOrder: Int? = null,
)

/**
 * Playhead row ([playheadRowIndex], derived from video time) and selected row ([selectedRowKey],
 * chosen by click / arrows) are deliberately independent state.
 *
 * [suppressAutoScrollOnNextPlayheadSync] is raised by a row click: the click seeks the video, and
 * the resulting playhead sync (which resolves to the *first* row of the same timestamp) must not
 * move the list under the user's cursor. It is released by an explicit video seek, the return
 * pill, playback start or a playback tick.
 */
data class TimelineFollowState(
    val mode: SyncFollowMode = SyncFollowMode.FOLLOWING,
    val selectedRowKey: String? = null,
    val playheadRowIndex: Int? = null,
    val suppressAutoScrollOnNextPlayheadSync: Boolean = false,
) {
    /** `true` when a playhead update may programmatically scroll the list to the playhead row. */
    val mayAutoScrollOnTick: Boolean
        get() = mode == SyncFollowMode.FOLLOWING && !suppressAutoScrollOnNextPlayheadSync
}

/**
 * Whether the list should be scrolled to the playhead row now: only while following, not
 * suppressed by a row click, and only when the playhead row is outside the viewport.
 */
fun shouldAutoScroll(state: TimelineFollowState, playheadRowVisible: Boolean): Boolean =
    state.mayAutoScrollOnTick && !playheadRowVisible

/** Inputs of [reduceTimelineFollow]. */
sealed interface TimelineFollowEvent {
    /** Wheel / trackpad / scrollbar / drag scrolling of the log list by the user (never programmatic). */
    data object UserScrolledLog : TimelineFollowEvent

    /**
     * Seek, scrub or frame-step of the video by the user. Not to be dispatched for the seek that a
     * row click itself triggers — report that response as [PlayheadRowChanged].
     */
    data object VideoSeekedOrStepped : TimelineFollowEvent

    /** Click on the floating `↑/↓ 現在時刻へ` pill. */
    data object ReturnToPlayheadClicked : TimelineFollowEvent

    /** Click (or arrow selection) on a log row; the list position is left untouched, also by the seek it triggers. */
    data class LogRowClicked(val rowKey: String) : TimelineFollowEvent

    /** `Space` started playback. */
    data class PlaybackStarted(val playheadVisibleInViewport: Boolean) : TimelineFollowEvent

    /** A layer chip was toggled; the mode is unchanged, the caller re-anchors via [resolveAnchorIndexAfterReflow]. */
    data object LayerToggled : TimelineFollowEvent

    /** Seek / paused sync produced a new playhead row index in the *current* visible list. */
    data class PlayheadRowChanged(val rowIndex: Int?) : TimelineFollowEvent

    /** A playback tick (video is playing) produced a new playhead row index; releases the click suppression. */
    data class PlaybackProgressed(val rowIndex: Int?) : TimelineFollowEvent
}

/** Pure, total transition function of the asymmetric sync state machine. */
fun reduceTimelineFollow(state: TimelineFollowState, event: TimelineFollowEvent): TimelineFollowState =
    when (event) {
        TimelineFollowEvent.UserScrolledLog ->
            if (state.mode == SyncFollowMode.DETACHED_READING) state else state.copy(mode = SyncFollowMode.DETACHED_READING)
        TimelineFollowEvent.VideoSeekedOrStepped,
        TimelineFollowEvent.ReturnToPlayheadClicked,
        ->
            if (state.mode == SyncFollowMode.FOLLOWING && !state.suppressAutoScrollOnNextPlayheadSync) {
                state
            } else {
                state.copy(mode = SyncFollowMode.FOLLOWING, suppressAutoScrollOnNextPlayheadSync = false)
            }
        is TimelineFollowEvent.LogRowClicked ->
            if (state.selectedRowKey == event.rowKey && state.suppressAutoScrollOnNextPlayheadSync) {
                state
            } else {
                state.copy(selectedRowKey = event.rowKey, suppressAutoScrollOnNextPlayheadSync = true)
            }
        is TimelineFollowEvent.PlaybackStarted -> {
            val target = if (event.playheadVisibleInViewport) SyncFollowMode.FOLLOWING else SyncFollowMode.DETACHED_READING
            if (state.mode == target && !state.suppressAutoScrollOnNextPlayheadSync) {
                state
            } else {
                state.copy(mode = target, suppressAutoScrollOnNextPlayheadSync = false)
            }
        }
        TimelineFollowEvent.LayerToggled -> state
        is TimelineFollowEvent.PlayheadRowChanged ->
            if (state.playheadRowIndex == event.rowIndex) state else state.copy(playheadRowIndex = event.rowIndex)
        is TimelineFollowEvent.PlaybackProgressed ->
            if (state.playheadRowIndex == event.rowIndex && !state.suppressAutoScrollOnNextPlayheadSync) {
                state
            } else {
                state.copy(playheadRowIndex = event.rowIndex, suppressAutoScrollOnNextPlayheadSync = false)
            }
    }

/**
 * Stable identity of a row across re-filtering: `KIND:seq:boottime`. Independent of the row's
 * position, so selection and viewport anchors survive layer toggles.
 */
val SyncedEventRow.rowKey: String
    get() = "${kind.name}:$seq:${boottimeNs ?: "-"}"

/**
 * O(log N) nearest-row lookup over one reflowed row list, built once per list and reused by every
 * anchor resolution (the exact-key map and the epoch-aware time index are created lazily).
 *
 * Resolution order ([resolve]): exact `rowKey` → nearest `sourceIndex` over the list's
 * `visibleSourceIndices` → nearest `(epochOrder, boottimeNs)` (ties resolve to the earlier time;
 * among equal times the first row).
 */
class TimelineAnchorIndex private constructor(
    private val rows: List<SyncedEventRow>,
    private val rowIndices: IntArray,
    private val boottimes: LongArray,
) {
    private val keyToIndex: Map<String, Int> by lazy(LazyThreadSafetyMode.NONE) {
        val map = HashMap<String, Int>(rows.size * 2)
        for (i in rows.indices) map.putIfAbsent(rows[i].rowKey, i)
        map
    }

    /** Entries with a boottime ordered by `(epochOrder, boottimeNs)`; built on first epoch-aware lookup. */
    private class EpochOrdered(val epochs: IntArray, val times: LongArray, val idx: IntArray)

    private val epochOrdered: EpochOrdered by lazy(LazyThreadSafetyMode.NONE) {
        val n = boottimes.size
        val order = (0 until n).sortedWith(
            compareBy<Int>({ rows[rowIndices[it]].epochOrder }, { boottimes[it] }, { rowIndices[it] }),
        )
        EpochOrdered(
            IntArray(n) { rows[rowIndices[order[it]]].epochOrder },
            LongArray(n) { boottimes[order[it]] },
            IntArray(n) { rowIndices[order[it]] },
        )
    }

    fun indexOfRowKey(rowKey: String): Int? = if (rows.isEmpty()) null else keyToIndex[rowKey]

    /** Index (into the rows list) of the row nearest to [boottimeNs], or `null` if no row has a boottime. */
    fun nearestByBoottime(boottimeNs: Long): Int? = nearestIn(boottimes, rowIndices, 0, boottimes.size, boottimeNs)

    /**
     * Like [nearestByBoottime] but restricted to rows of boot epoch [epochOrder]; falls back to the
     * whole list when that epoch has no row with a boottime.
     */
    fun nearestByEpochAndBoottime(epochOrder: Int, boottimeNs: Long): Int? {
        val eo = epochOrdered
        var lo = 0
        var hi = eo.epochs.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (eo.epochs[mid] < epochOrder) lo = mid + 1 else hi = mid
        }
        val from = lo
        hi = eo.epochs.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (eo.epochs[mid] <= epochOrder) lo = mid + 1 else hi = mid
        }
        if (from == lo) return nearestByBoottime(boottimeNs)
        return nearestIn(eo.times, eo.idx, from, lo, boottimeNs)
    }

    fun resolve(anchor: TimelineViewportAnchor, visibleSourceIndices: IntArray? = null): Int? {
        indexOfRowKey(anchor.rowKey)?.let { return it }
        val src = anchor.sourceIndex
        if (src != null && visibleSourceIndices != null && visibleSourceIndices.size == rows.size) {
            nearestSourceIndex(visibleSourceIndices, src)?.let { return it }
        }
        val bt = anchor.boottimeNs ?: return null
        val epoch = anchor.epochOrder
        return if (epoch != null) nearestByEpochAndBoottime(epoch, bt) else nearestByBoottime(bt)
    }

    /** Position in [sorted] (ascending source indices) whose value is nearest to [source]; ties go to the earlier row. */
    private fun nearestSourceIndex(sorted: IntArray, source: Int): Int? {
        val n = sorted.size
        if (n == 0) return null
        var lo = 0
        var hi = n
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (sorted[mid] < source) lo = mid + 1 else hi = mid
        }
        if (lo == 0) return 0
        if (lo == n) return n - 1
        val dBelow = source.toLong() - sorted[lo - 1]
        val dAbove = sorted[lo].toLong() - source
        return if (dBelow <= dAbove) lo - 1 else lo
    }

    private fun nearestIn(times: LongArray, idx: IntArray, from: Int, to: Int, key: Long): Int? {
        if (from >= to) return null
        val lo = lowerBound(times, from, to, key)
        if (lo < to && times[lo] == key) return idx[lo]
        if (lo == from) return idx[from]
        if (lo == to) return idx[lowerBound(times, from, to, times[to - 1])]
        val below = times[lo - 1]
        val above = times[lo]
        val dBelow = saturatingSub(key, below)
        val dAbove = saturatingSub(above, key)
        return if (dBelow <= dAbove) idx[lowerBound(times, from, to, below)] else idx[lo]
    }

    private fun lowerBound(times: LongArray, from: Int, to: Int, key: Long): Int {
        var lo = from
        var hi = to
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (times[mid] < key) lo = mid + 1 else hi = mid
        }
        return lo
    }

    private fun saturatingSub(a: Long, b: Long): Long {
        val d = a - b
        return if (a >= b && d < 0L) Long.MAX_VALUE else d
    }

    companion object {
        fun build(rows: List<SyncedEventRow>): TimelineAnchorIndex {
            var count = 0
            for (i in rows.indices) if (rows[i].boottimeNs != null) count++
            val idx = IntArray(count)
            val times = LongArray(count)
            var w = 0
            var sorted = true
            for (i in rows.indices) {
                val t = rows[i].boottimeNs ?: continue
                if (w > 0 && times[w - 1] > t) sorted = false
                idx[w] = i
                times[w] = t
                w++
            }
            if (!sorted) SyncedTimelineIndex.stableSortByKey(times, idx)
            return TimelineAnchorIndex(rows, idx, times)
        }
    }
}

/**
 * Where the reading position lands in [newRows] after a reflow: the exact [TimelineViewportAnchor.rowKey]
 * if still present; otherwise the row whose full-list position ([visibleSourceIndices], from
 * `LogSearchResult`) is nearest to [TimelineViewportAnchor.sourceIndex] (epoch- and null-time-safe);
 * otherwise the nearest `(epochOrder, boottimeNs)`. `null` when [anchor] is `null`, [newRows] is
 * empty, or nothing can be matched.
 */
fun resolveAnchorIndexAfterReflow(
    newRows: List<SyncedEventRow>,
    anchor: TimelineViewportAnchor?,
    index: TimelineAnchorIndex? = null,
    visibleSourceIndices: IntArray? = null,
): Int? {
    if (anchor == null || newRows.isEmpty()) return null
    return (index ?: TimelineAnchorIndex.build(newRows)).resolve(anchor, visibleSourceIndices)
}
