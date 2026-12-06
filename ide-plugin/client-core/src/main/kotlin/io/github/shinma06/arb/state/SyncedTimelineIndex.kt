package io.github.shinma06.arb.state

/**
 * Immutable O(log N) index over the rows of a synced timeline that carry a media time.
 *
 * It replaces the O(N) linear scan of [activeTimelineItemIndex] that previously ran every
 * 50 ms during playback. [rowIndices] / [timesNs] are the pre-extracted non-null `mediaTimeNs`
 * rows and their times, **sorted ascending by time with ties kept in row order** (stable), so
 * [activeIndexAt] can binary-search them even when `seq` and `aligned_boottime_ns` are locally
 * inverted or `mediaTimeNs == null` rows are interleaved.
 *
 * [activeIndexAt] is mathematically identical to [activeTimelineItemIndex]: the first row among
 * those with the greatest `time <= playhead`; otherwise the first row with the smallest
 * `time > playhead` provided `time - playhead <= toleranceNs`; `null` otherwise. (Domain note:
 * both formulas assume `time - playhead` does not overflow `Long`; the index additionally treats
 * an overflowing distance as "infinitely far", and a row at exactly `Long.MIN_VALUE` is ignored by
 * both implementations.)
 */
class SyncedTimelineIndex private constructor(
    /** Row index (into the source list) of each indexed row, ordered by [timesNs] then row order. */
    val rowIndices: IntArray,
    /** `mediaTimeNs` of each indexed row, non-decreasing. */
    val timesNs: LongArray,
) {
    val size: Int get() = timesNs.size

    val isEmpty: Boolean get() = timesNs.isEmpty()

    fun activeIndexAt(playheadNs: Long, toleranceNs: Long = 1_000_000_000L): Int? {
        val n = timesNs.size
        if (n == 0) return null

        // upper = number of indexed rows whose time <= playhead.
        val upper = upperBound(playheadNs)
        if (upper > 0) {
            val bestTime = timesNs[upper - 1]
            // First (lowest row order) entry carrying that exact time.
            return rowIndices[lowerBound(bestTime)]
        }

        // Nothing at or before the playhead: nearest upcoming row (first among equal times).
        val time = timesNs[0]
        val dist = distance(time, playheadNs)
        return if (dist <= toleranceNs) rowIndices[0] else null
    }

    private fun distance(time: Long, playhead: Long): Long {
        val d = time - playhead
        // time > playhead, so a negative difference means signed overflow.
        return if (d < 0L) Long.MAX_VALUE else d
    }

    /** First position whose time is `> key` (== count of times `<= key`). */
    private fun upperBound(key: Long): Int {
        var lo = 0
        var hi = timesNs.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (timesNs[mid] <= key) lo = mid + 1 else hi = mid
        }
        return lo
    }

    /** First position whose time is `>= key`. */
    private fun lowerBound(key: Long): Int {
        var lo = 0
        var hi = timesNs.size
        while (lo < hi) {
            val mid = (lo + hi) ushr 1
            if (timesNs[mid] < key) lo = mid + 1 else hi = mid
        }
        return lo
    }

    companion object {
        val EMPTY: SyncedTimelineIndex = SyncedTimelineIndex(IntArray(0), LongArray(0))

        fun build(rows: List<SyncedEventRow>): SyncedTimelineIndex {
            var count = 0
            for (i in rows.indices) {
                val t = rows[i].mediaTimeNs
                if (t != null && t != Long.MIN_VALUE) count++
            }
            if (count == 0) return EMPTY
            val idx = IntArray(count)
            val times = LongArray(count)
            var w = 0
            var sorted = true
            for (i in rows.indices) {
                val t = rows[i].mediaTimeNs
                if (t == null || t == Long.MIN_VALUE) continue
                if (w > 0 && times[w - 1] > t) sorted = false
                idx[w] = i
                times[w] = t
                w++
            }
            if (!sorted) stableSortByKey(times, idx)
            return SyncedTimelineIndex(idx, times)
        }

        /** Test/benchmark hook: build directly from parallel arrays (must be non-decreasing). */
        internal fun ofSorted(rowIndices: IntArray, timesNs: LongArray): SyncedTimelineIndex {
            require(rowIndices.size == timesNs.size) { "size mismatch" }
            for (i in 1 until timesNs.size) require(timesNs[i - 1] <= timesNs[i]) { "times must be sorted" }
            return SyncedTimelineIndex(rowIndices, timesNs)
        }

        /** Stable bottom-up merge sort of `keys` (and the parallel `vals`) without boxing. */
        internal fun stableSortByKey(keys: LongArray, vals: IntArray) {
            val n = keys.size
            if (n < 2) return
            var srcK = keys
            var srcV = vals
            var dstK = LongArray(n)
            var dstV = IntArray(n)
            var width = 1
            while (width < n) {
                var start = 0
                while (start < n) {
                    val mid = minOf(start + width, n)
                    val end = minOf(start + 2 * width, n)
                    var i = start
                    var j = mid
                    var k = start
                    while (i < mid && j < end) {
                        if (srcK[j] < srcK[i]) {
                            dstK[k] = srcK[j]; dstV[k] = srcV[j]; j++
                        } else {
                            dstK[k] = srcK[i]; dstV[k] = srcV[i]; i++
                        }
                        k++
                    }
                    while (i < mid) { dstK[k] = srcK[i]; dstV[k] = srcV[i]; i++; k++ }
                    while (j < end) { dstK[k] = srcK[j]; dstV[k] = srcV[j]; j++; k++ }
                    start += 2 * width
                }
                val tk = srcK; srcK = dstK; dstK = tk
                val tv = srcV; srcV = dstV; dstV = tv
                width *= 2
            }
            if (srcK !== keys) {
                System.arraycopy(srcK, 0, keys, 0, n)
                System.arraycopy(srcV, 0, vals, 0, n)
            }
        }
    }
}

/**
 * O(N + T) replacement for the former O(N·T) tap -> following-log (`0..300 ms`, same boot epoch)
 * correlation.
 *
 * Taps are bucketed by boot id and sorted by `(boottime, tapNum)`. A query returns the tap with
 * the **largest boottime `<= logBoottime`** (smallest delta; ties on equal boottime go to the
 * lowest tap number — exactly what the old first-strictly-smaller scan produced) provided the
 * delta lies in `0..window`. Boot-id rule: a log with a boot id only sees taps of that boot or of
 * unknown boot; a log without a boot id sees every tap.
 *
 * Each bucket keeps a forward cursor so a time-ordered log stream is a classic two-pointer sweep
 * (amortised O(1)); an out-of-order query falls back to O(log T) binary search, so the worst case
 * is never worse than O(N log T).
 */
internal class TapCorrelationIndex private constructor(
    private val buckets: Map<String?, Bucket>,
    private val unknownBoot: Bucket?,
    private val allBuckets: List<Bucket>,
) {
    class Entry(val tapNum: Int, val bootId: String?, val boottimeNs: Long)

    class Bucket(val times: LongArray, val nums: IntArray) {
        private var cursor = 0 // number of tap times known to be <= previous query

        /** Position of the last time `<= bt`, or -1. */
        fun predecessor(bt: Long): Int {
            val n = times.size
            var c = cursor
            if (c > 0 && times[c - 1] > bt) {
                c = upperBound(bt, 0, c)
            } else {
                var steps = 0
                while (c < n && times[c] <= bt) {
                    c++
                    if (++steps == MAX_LINEAR_STEPS && c < n && times[c] <= bt) {
                        c = upperBound(bt, c, n)
                        break
                    }
                }
            }
            cursor = c
            return c - 1
        }

        private fun upperBound(key: Long, from: Int, to: Int): Int {
            var lo = from
            var hi = to
            while (lo < hi) {
                val mid = (lo + hi) ushr 1
                if (times[mid] <= key) lo = mid + 1 else hi = mid
            }
            return lo
        }

        /** First position whose time equals `times[pos]`. */
        fun firstWithSameTime(pos: Int): Int {
            var lo = 0
            var hi = pos
            val key = times[pos]
            while (lo < hi) {
                val mid = (lo + hi) ushr 1
                if (times[mid] < key) lo = mid + 1 else hi = mid
            }
            return lo
        }
    }

    /** Returns the 1-based tap number correlated to a log at [boottimeNs], or `null`. */
    fun correlate(logBootId: String?, boottimeNs: Long, windowNs: Long): Int? {
        var bestNum = -1
        var bestDelta = Long.MAX_VALUE
        fun consider(bucket: Bucket?) {
            if (bucket == null) return
            val pos = bucket.predecessor(boottimeNs)
            if (pos < 0) return
            val delta = boottimeNs - bucket.times[pos]
            if (delta !in 0L..windowNs) return
            val num = bucket.nums[bucket.firstWithSameTime(pos)]
            if (delta < bestDelta || (delta == bestDelta && num < bestNum)) {
                bestDelta = delta
                bestNum = num
            }
        }
        if (logBootId == null) {
            for (b in allBuckets) consider(b)
        } else {
            consider(buckets[logBootId])
            consider(unknownBoot)
        }
        return if (bestNum >= 0) bestNum else null
    }

    companion object {
        private const val MAX_LINEAR_STEPS = 8

        val EMPTY = TapCorrelationIndex(emptyMap(), null, emptyList())

        /** Builds from `count` candidate taps; [entryAt] returns `null` for taps without a boottime. */
        inline fun build(count: Int, entryAt: (Int) -> Entry?): TapCorrelationIndex {
            val entries = ArrayList<Entry>(count)
            for (i in 0 until count) entryAt(i)?.let { entries.add(it) }
            return fromEntries(entries)
        }

        fun fromEntries(entries: List<Entry>): TapCorrelationIndex {
            if (entries.isEmpty()) return EMPTY
            val grouped = LinkedHashMap<String?, MutableList<Entry>>()
            for (e in entries) grouped.getOrPut(e.bootId) { ArrayList() }.add(e)
            val built = LinkedHashMap<String?, Bucket>(grouped.size * 2)
            for ((boot, list) in grouped) {
                // Entries arrive in tap order, so a stable sort by time leaves ties in tapNum order.
                val times = LongArray(list.size) { list[it].boottimeNs }
                val nums = IntArray(list.size) { list[it].tapNum }
                SyncedTimelineIndex.stableSortByKey(times, nums)
                built[boot] = Bucket(times, nums)
            }
            return TapCorrelationIndex(built, built[null], built.values.toList())
        }
    }
}
