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
 * position can be restored afterwards: the row that was at the anchor spot, its boottime for
 * nearest-row fallback when that row disappears, and its pixel offset inside the viewport.
 */
data class TimelineViewportAnchor(
    val rowKey: String,
    val boottimeNs: Long?,
    val viewportOffsetPx: Int,
)

/**
 * Playhead row ([playheadRowIndex], derived from video time) and selected row ([selectedRowKey],
 * chosen by click / arrows) are deliberately independent state.
 */
data class TimelineFollowState(
    val mode: SyncFollowMode = SyncFollowMode.FOLLOWING,
    val selectedRowKey: String? = null,
    val playheadRowIndex: Int? = null,
) {
    /** `true` when a playback tick may programmatically scroll the list to the playhead row. */
    val mayAutoScrollOnTick: Boolean get() = mode == SyncFollowMode.FOLLOWING
}

/** Inputs of [reduceTimelineFollow]. */
sealed interface TimelineFollowEvent {
    /** Wheel / trackpad / scrollbar / drag scrolling of the log list by the user (never programmatic). */
    data object UserScrolledLog : TimelineFollowEvent

    /** Seek, scrub or frame-step of the video by the user. */
    data object VideoSeekedOrStepped : TimelineFollowEvent

    /** Click on the floating `↑/↓ 現在時刻へ` pill. */
    data object ReturnToPlayheadClicked : TimelineFollowEvent

    /** Click (or arrow selection) on a log row; the list position is left untouched. */
    data class LogRowClicked(val rowKey: String) : TimelineFollowEvent

    /** `Space` started playback. */
    data class PlaybackStarted(val playheadVisibleInViewport: Boolean) : TimelineFollowEvent

    /** A layer chip was toggled; the mode is unchanged, the caller re-anchors via [resolveAnchorIndexAfterReflow]. */
    data object LayerToggled : TimelineFollowEvent

    /** Playback tick / seek produced a new playhead row index in the *current* visible list. */
    data class PlayheadRowChanged(val rowIndex: Int?) : TimelineFollowEvent
}

/** Pure, total transition function of the asymmetric sync state machine. */
fun reduceTimelineFollow(state: TimelineFollowState, event: TimelineFollowEvent): TimelineFollowState =
    when (event) {
        TimelineFollowEvent.UserScrolledLog ->
            if (state.mode == SyncFollowMode.DETACHED_READING) state else state.copy(mode = SyncFollowMode.DETACHED_READING)
        TimelineFollowEvent.VideoSeekedOrStepped,
        TimelineFollowEvent.ReturnToPlayheadClicked,
        ->
            if (state.mode == SyncFollowMode.FOLLOWING) state else state.copy(mode = SyncFollowMode.FOLLOWING)
        is TimelineFollowEvent.LogRowClicked ->
            if (state.selectedRowKey == event.rowKey) state else state.copy(selectedRowKey = event.rowKey)
        is TimelineFollowEvent.PlaybackStarted -> {
            val target = if (event.playheadVisibleInViewport) SyncFollowMode.FOLLOWING else SyncFollowMode.DETACHED_READING
            if (state.mode == target) state else state.copy(mode = target)
        }
        TimelineFollowEvent.LayerToggled -> state
        is TimelineFollowEvent.PlayheadRowChanged ->
            if (state.playheadRowIndex == event.rowIndex) state else state.copy(playheadRowIndex = event.rowIndex)
    }

/**
 * Stable identity of a row across re-filtering: `KIND:seq:boottime`. Independent of the row's
 * position, so selection and viewport anchors survive layer toggles.
 */
val SyncedEventRow.rowKey: String
    get() = "${kind.name}:$seq:${boottimeNs ?: "-"}"

/**
 * O(log N) nearest-row lookup over one reflowed row list, built once per list and reused by every
 * anchor resolution (the exact-key map is created lazily on first use).
 *
 * Exact `rowKey` match wins; otherwise the row with the nearest `boottimeNs` (ties resolve to the
 * earlier time; among equal times the first row).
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

    fun indexOfRowKey(rowKey: String): Int? = if (rows.isEmpty()) null else keyToIndex[rowKey]

    /** Index (into the rows list) of the row nearest to [boottimeNs], or `null` if no row has a boottime. */
    fun nearestByBoottime(boottimeNs: Long): Int? {
        val n = boottimes.size
        if (n == 0) return null
        val lo = lowerBound(boottimeNs)
        if (lo < n && boottimes[lo] == boottimeNs) return rowIndices[lo]
        if (lo == 0) return rowIndices[0]
        if (lo == n) return rowIndices[lowerBound(boottimes[n - 1])]
        val below = boottimes[lo - 1]
        val above = boottimes[lo]
        val dBelow = saturatingSub(boottimeNs, below)
        val dAbove = saturatingSub(above, boottimeNs)
        return if (dBelow <= dAbove) rowIndices[lowerBound(below)] else rowIndices[lo]
    }

    fun resolve(anchor: TimelineViewportAnchor): Int? {
        indexOfRowKey(anchor.rowKey)?.let { return it }
        val bt = anchor.boottimeNs ?: return null
        return nearestByBoottime(bt)
    }

    private fun lowerBound(key: Long): Int {
        var lo = 0
        var hi = boottimes.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (boottimes[mid] < key) lo = mid + 1 else hi = mid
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
 * if still present, otherwise the row nearest to the anchor's boottime (O(log N) once the index
 * exists). `null` when [anchor] is `null`, [newRows] is empty, or nothing can be matched.
 */
fun resolveAnchorIndexAfterReflow(
    newRows: List<SyncedEventRow>,
    anchor: TimelineViewportAnchor?,
    index: TimelineAnchorIndex? = null,
): Int? {
    if (anchor == null || newRows.isEmpty()) return null
    return (index ?: TimelineAnchorIndex.build(newRows)).resolve(anchor)
}
