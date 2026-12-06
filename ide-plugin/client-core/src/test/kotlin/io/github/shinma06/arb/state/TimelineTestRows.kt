package io.github.shinma06.arb.state

/** Shared deterministic row factories for the log-timeline engine tests. */
internal object TimelineTestRows {
    fun row(
        seq: Long,
        mediaTimeNs: Long?,
        kind: SyncedEventKind = SyncedEventKind.LOG,
        level: String? = "I",
        tag: String? = "Tag",
        detail: String = "message $seq",
        title: String = tag ?: "-",
        boottimeNs: Long? = mediaTimeNs,
        pid: Int? = null,
        tid: Int? = null,
        uid: Int? = null,
        packageName: String? = null,
        layer: LogLayer = LogLayer.APP,
        bootId: String? = null,
        epochOrder: Int = 0,
    ): SyncedEventRow = SyncedEventRow(
        kind = kind,
        seq = seq,
        boottimeNs = boottimeNs,
        mediaTimeNs = mediaTimeNs,
        frameIndex = null,
        title = title,
        detail = detail,
        level = level,
        tag = tag,
        pid = pid,
        tid = tid,
        uid = uid,
        packageName = packageName,
        layer = layer,
        bootId = bootId,
        epochOrder = epochOrder,
    )

    /**
     * Reference implementation of [activeTimelineItemIndex]: the original O(N) scan, kept here
     * verbatim as the oracle for the O(log N) [SyncedTimelineIndex].
     */
    fun referenceActiveIndex(rows: List<SyncedEventRow>, playheadTimeNs: Long, toleranceNs: Long): Int? {
        if (rows.isEmpty()) return null
        var bestAtOrBeforeIdx: Int? = null
        var bestAtOrBeforeTime = Long.MIN_VALUE
        var nearestUpcomingIdx: Int? = null
        var nearestUpcomingDist = Long.MAX_VALUE
        for ((idx, row) in rows.withIndex()) {
            val time = row.mediaTimeNs ?: continue
            if (time <= playheadTimeNs) {
                if (time > bestAtOrBeforeTime) {
                    bestAtOrBeforeTime = time
                    bestAtOrBeforeIdx = idx
                }
            } else {
                val dist = time - playheadTimeNs
                if (dist < nearestUpcomingDist) {
                    nearestUpcomingDist = dist
                    nearestUpcomingIdx = idx
                }
            }
        }
        bestAtOrBeforeIdx?.let { return it }
        return nearestUpcomingIdx?.takeIf { nearestUpcomingDist <= toleranceNs }
    }
}
