package io.github.shinma06.arb.state

/**
 * The complete, classified row set of one bundle: every row of the MAIN bucket in time order with
 * its [LogLayer], the resolved target application(s) and exact per-layer counts. Nothing is ever
 * dropped here — layer toggles, search and severity only decide what is *shown*.
 */
class LogTimelineBase(
    val rows: List<SyncedEventRow>,
    val resolution: TargetAppResolution,
    val counts: LogLayerCounts,
) {
    /** Every row of the bundle, whatever layer is currently shown. */
    val totalRowCount: Int get() = rows.size

    /** Number of plain `LOG` rows (taps, crashes and screen transitions excluded). */
    val logRowCount: Int by lazy(LazyThreadSafetyMode.NONE) { rows.count { it.kind == SyncedEventKind.LOG } }

    companion object {
        val EMPTY = LogTimelineBase(
            rows = emptyList(),
            resolution = TargetAppResolution(emptySet(), emptySet(), TargetAppSource.NONE),
            counts = LogLayerCounts(),
        )
    }
}

/**
 * Pure, deterministic composition of the Wave 2 engine pieces for the Studio: row building
 * (lazy source jumps, interned strings), target-app resolution and layer classification. Runs on
 * a background thread; contains no UI, IDE or I/O dependency.
 */
private fun <T> List<T>?.orNullSafeEmpty(): List<T> = this ?: emptyList()

object LogTimelinePipeline {
    /**
     * @param projectAppIds applicationIds of the open IDE project (empty when unknown / no Android plugin)
     * @param targetOverride an explicit target-app choice (the chip popover); `null` keeps the resolver's pick
     */
    fun build(
        state: TimelineViewerState,
        projectAppIds: Set<String> = emptySet(),
        targetOverride: String? = null,
        pool: StringPool = StringPool(),
    ): LogTimelineBase {
        val rows = state.buildAllSyncedRows(parseSourceJumpEagerly = false, pool = pool)
        val observed = LinkedHashSet<String>()
        for (row in rows) {
            val pkg = row.packageName ?: continue
            if (row.kind == SyncedEventKind.LOG && pkg.isNotBlank()) observed.add(pkg)
        }
        val resolved = TargetAppResolver.resolve(
            projectAppIds = projectAppIds,
            // `app_logs` may be absent on the wire (older daemons); Gson then leaves the field null despite its default.
            bundleAppLogPackages = state.appLogs.orNullSafeEmpty().map { it.packageName },
            screenPackages = state.screens.map { it.packageName },
            crashPackages = state.crashes.map { it.packageName },
            observedLogPackages = observed,
        )
        val resolution = overrideTarget(resolved, targetOverride)
        val classified = LogLayerClassifier.classifyAll(rows, resolution.targetPackages, state.screens, state.crashes)
        return LogTimelineBase(classified.rows, resolution, classified.counts)
    }

    /** Applies the user's explicit target app when it is one of the selectable packages. */
    fun overrideTarget(resolution: TargetAppResolution, targetOverride: String?): TargetAppResolution {
        val pkg = targetOverride?.trim()?.takeIf { it.isNotEmpty() } ?: return resolution
        if (pkg !in resolution.availableAppPackages) return resolution
        return resolution.copy(targetPackages = setOf(pkg))
    }
}
