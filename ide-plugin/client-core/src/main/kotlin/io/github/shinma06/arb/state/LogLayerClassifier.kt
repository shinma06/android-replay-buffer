package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.CrashMarker
import io.github.shinma06.arb.model.ScreenSpan

/**
 * Non-exclusive logical layers for the Studio log timeline. Every row belongs to exactly one
 * layer so toggling layers never drops rows from the underlying bundle store.
 */
enum class LogLayer {
    APP,
    INTERACTION,
    OTHER_APP,
    OS,
}

/**
 * Visibility toggles for the four non-exclusive timeline layers.
 */
data class LogLayerVisibility(
    val app: Boolean = true,
    val interaction: Boolean = true,
    val otherApp: Boolean = false,
    val os: Boolean = false,
) {
    fun isVisible(layer: LogLayer): Boolean = when (layer) {
        LogLayer.APP -> app
        LogLayer.INTERACTION -> interaction
        LogLayer.OTHER_APP -> otherApp
        LogLayer.OS -> os
    }

    fun withLayer(layer: LogLayer, visible: Boolean): LogLayerVisibility = when (layer) {
        LogLayer.APP -> copy(app = visible)
        LogLayer.INTERACTION -> copy(interaction = visible)
        LogLayer.OTHER_APP -> copy(otherApp = visible)
        LogLayer.OS -> copy(os = visible)
    }

    fun toggle(layer: LogLayer): LogLayerVisibility = withLayer(layer, !isVisible(layer))
}

/**
 * Exact row counts per [LogLayer]. Invariant: `app + interaction + otherApp + os == total`.
 */
data class LogLayerCounts(
    val app: Int = 0,
    val interaction: Int = 0,
    val otherApp: Int = 0,
    val os: Int = 0,
) {
    val total: Int get() = app + interaction + otherApp + os

    fun countFor(layer: LogLayer): Int = when (layer) {
        LogLayer.APP -> app
        LogLayer.INTERACTION -> interaction
        LogLayer.OTHER_APP -> otherApp
        LogLayer.OS -> os
    }
}

/**
 * How [TargetAppResolver] chose the primary target application package set.
 */
enum class TargetAppSource {
    /** Intersection of the open IDE project's applicationIds and packages present in the bundle. */
    PROJECT_MATCH,
    /** Bundle-only evidence (`appLogs`, `screens`, `crashes`) excluding SystemUI and launchers. */
    BUNDLE_EVIDENCE,
    /** No non-system target application could be inferred (e.g. OS-only or legacy bundle). */
    NONE,
}

/**
 * Resolved primary target application set along with all selectable non-system packages observed
 * in the bundle and the safe default [LogLayerVisibility] (never opening to an empty timeline).
 */
data class TargetAppResolution(
    val targetPackages: Set<String>,
    val availableAppPackages: Set<String>,
    val source: TargetAppSource,
) {
    /**
     * When target applications are known, focus on `APP` + `INTERACTION` first. When zero targets
     * exist (legacy or OS-only bundles), enable `OTHER_APP` and `OS` by default so the viewer
     * never opens to a blank screen.
     */
    fun defaultVisibility(): LogLayerVisibility = if (targetPackages.isEmpty()) {
        LogLayerVisibility(app = true, interaction = true, otherApp = true, os = true)
    } else {
        LogLayerVisibility(app = true, interaction = true, otherApp = false, os = false)
    }
}

/**
 * Deterministic resolver for the primary target application(s) of a bundle, mirroring the
 * SystemUI/launcher exclusion rules of `arb-core::analytics`.
 */
object TargetAppResolver {
    private val EXCLUDED_SYSTEM_UI_PACKAGES: Set<String> = setOf(
        "android",
        "system_server",
        "com.android.systemui",
        "com.google.android.apps.nexuslauncher",
        "com.android.launcher",
        "com.android.launcher2",
        "com.android.launcher3",
        "com.sec.android.app.launcher",
        "com.miui.home",
        "com.oppo.launcher",
        "com.huawei.android.launcher",
    )

    fun isExcludedSystemUiPackage(packageName: String?): Boolean {
        val trimmed = packageName?.trim().orEmpty()
        if (trimmed.isEmpty() || trimmed.equals("unknown", ignoreCase = true)) return true
        return trimmed.lowercase() in EXCLUDED_SYSTEM_UI_PACKAGES
    }

    /**
     * Resolves primary target packages with strict priority:
     * 1. `projectAppIds intersect bundlePackages` (when non-empty).
     * 2. Bundle evidence (`bundleAppLogPackages`, `crashPackages`, `screenPackages`) excluding
     *    SystemUI and launchers.
     * 3. Empty set -> [TargetAppResolution.defaultVisibility] enables `OS` and `OTHER_APP` to
     *    prevent an empty initial timeline.
     */
    fun resolve(
        projectAppIds: Set<String>,
        bundleAppLogPackages: Collection<String>,
        screenPackages: Collection<String>,
        crashPackages: Collection<String>,
        observedLogPackages: Collection<String> = emptyList(),
    ): TargetAppResolution {
        val evidencePackages = LinkedHashSet<String>()
        for (pkg in bundleAppLogPackages) {
            val clean = pkg.trim()
            if (!isExcludedSystemUiPackage(clean)) evidencePackages.add(clean)
        }
        for (pkg in crashPackages) {
            val clean = pkg.trim()
            if (!isExcludedSystemUiPackage(clean)) evidencePackages.add(clean)
        }
        for (pkg in screenPackages) {
            val clean = pkg.trim()
            if (!isExcludedSystemUiPackage(clean)) evidencePackages.add(clean)
        }

        val bundlePackagesForProjectMatch = LinkedHashSet<String>(evidencePackages)
        for (pkg in observedLogPackages) {
            val clean = pkg.trim()
            if (!isExcludedSystemUiPackage(clean)) bundlePackagesForProjectMatch.add(clean)
        }

        val matchedProject = LinkedHashSet<String>()
        for (rawId in projectAppIds) {
            val clean = rawId.trim()
            if (clean.isNotEmpty() && !isExcludedSystemUiPackage(clean) && clean in bundlePackagesForProjectMatch) {
                matchedProject.add(clean)
            }
        }

        if (matchedProject.isNotEmpty()) {
            val available = LinkedHashSet<String>(matchedProject.size + evidencePackages.size)
            available.addAll(matchedProject)
            available.addAll(evidencePackages)
            return TargetAppResolution(
                targetPackages = matchedProject,
                availableAppPackages = available,
                source = TargetAppSource.PROJECT_MATCH,
            )
        }

        if (evidencePackages.isNotEmpty()) {
            return TargetAppResolution(
                targetPackages = evidencePackages,
                availableAppPackages = evidencePackages,
                source = TargetAppSource.BUNDLE_EVIDENCE,
            )
        }

        return TargetAppResolution(
            targetPackages = emptySet(),
            availableAppPackages = emptySet(),
            source = TargetAppSource.NONE,
        )
    }
}

/**
 * Output of [LogLayerClassifier.classifyAll]: every input row classified into exactly one
 * [LogLayer] with exact per-layer counts.
 */
data class ClassifiedTimeline(
    val rows: List<SyncedEventRow>,
    val counts: LogLayerCounts,
)

/**
 * Pure O(N) classifier assigning every [SyncedEventRow] to one of [LogLayer.APP],
 * [LogLayer.INTERACTION], [LogLayer.OTHER_APP], or [LogLayer.OS].
 *
 * Aligns with `arb-core::analytics::LogPackageTimeline`: uses explicit `packageName`,
 * chronological PID ownership transitions (`Start proc`, crashes, `wm_on_resume_called`,
 * explicit process records), row-level package references (`am_crash`, screen transitions,
 * package-prefixed tags), and Android UID ranges (`uid >= 10000` vs `uid < 10000`).
 */
object LogLayerClassifier {
    private const val SYSTEM_UID: Int = 1000
    private const val APP_UID_MIN: Int = 10_000

    private enum class OwnerEvidence {
        ACTIVITY_CLASS,
        PROCESS_IDENTITY,
        PROCESS_START,
    }

    private class PidOwners {
        var inferred: String? = null
        var confirmedPositions: IntArray = IntArray(0)
        var confirmedPackages: Array<String?> = emptyArray()
        var confirmedSize: Int = 0

        fun observe(rowPos: Int, pkg: String, evidence: OwnerEvidence) {
            val trimmed = pkg.trim()
            if (trimmed.isEmpty()) return
            if (evidence == OwnerEvidence.ACTIVITY_CLASS) {
                if (confirmedSize == 0 && inferred == null) {
                    inferred = trimmed
                }
                return
            }
            if (confirmedSize > 0 && confirmedPackages[confirmedSize - 1] == trimmed) {
                return
            }
            val startPos = if (confirmedSize == 0 && evidence == OwnerEvidence.PROCESS_IDENTITY) {
                0
            } else {
                rowPos
            }
            if (confirmedSize == confirmedPositions.size) {
                val nextCap = if (confirmedPositions.isEmpty()) 2 else confirmedPositions.size * 2
                confirmedPositions = confirmedPositions.copyOf(nextCap)
                confirmedPackages = confirmedPackages.copyOf(nextCap)
            }
            confirmedPositions[confirmedSize] = startPos
            confirmedPackages[confirmedSize] = trimmed
            confirmedSize++
        }

        fun ownerAt(rowPos: Int): ResolvedOwner? {
            if (confirmedSize > 0) {
                // Fast path for the common 1-owner PID case; binary search otherwise.
                val idx = if (confirmedSize == 1) {
                    if (confirmedPositions[0] <= rowPos) 0 else -1
                } else {
                    var lo = 0
                    var hi = confirmedSize - 1
                    var ans = -1
                    while (lo <= hi) {
                        val mid = (lo + hi) ushr 1
                        if (confirmedPositions[mid] <= rowPos) {
                            ans = mid
                            lo = mid + 1
                        } else {
                            hi = mid - 1
                        }
                    }
                    ans
                }
                if (idx >= 0) {
                    val pkg = confirmedPackages[idx]
                    if (pkg != null) return ResolvedOwner(pkg, isInferredActivityClass = false)
                }
            }
            val inf = inferred ?: return null
            return ResolvedOwner(inf, isInferredActivityClass = true)
        }
    }

    /**
     * PID ownership scoped per boot: `(bootKey, pid)`. A reboot re-issues PIDs, so the same pid in
     * two boots must never share owners (mirrors `epochs: BTreeMap<Option<boot_id>, …>` in Rust).
     * Rows without a boot id share the `""` key.
     */
    private class PidOwnerMap {
        private val byBoot = HashMap<String, HashMap<Int, PidOwners>>(4)
        private var lastKey: String? = null
        private var lastMap: HashMap<Int, PidOwners>? = null

        private fun mapFor(bootKey: String, create: Boolean): HashMap<Int, PidOwners>? {
            if (bootKey == lastKey) return lastMap
            val m = byBoot[bootKey] ?: if (create) HashMap<Int, PidOwners>(128).also { byBoot[bootKey] = it } else return null
            lastKey = bootKey
            lastMap = m
            return m
        }

        fun get(bootKey: String, pid: Int): PidOwners? = mapFor(bootKey, false)?.get(pid)

        fun getOrPut(bootKey: String, pid: Int): PidOwners =
            mapFor(bootKey, true)!!.getOrPut(pid) { PidOwners() }
    }

    private fun bootKeyOf(row: SyncedEventRow): String = row.bootId ?: ""

    /** Blank and `unknown` (Rust's placeholder for a missing process name) mean "package not known". */
    private fun knownPackageOrNull(raw: String?): String? {
        val t = raw?.trim() ?: return null
        return if (t.isEmpty() || t.equals("unknown", ignoreCase = true)) null else t
    }

    private data class ResolvedOwner(val packageName: String, val isInferredActivityClass: Boolean)

    fun classifyAll(
        rows: List<SyncedEventRow>,
        targetPackages: Set<String>,
        screens: List<ScreenSpan> = emptyList(),
        crashes: List<CrashMarker> = emptyList(),
    ): ClassifiedTimeline {
        if (rows.isEmpty()) {
            return ClassifiedTimeline(emptyList(), LogLayerCounts())
        }

        val targets = HashSet<String>(targetPackages.size * 2)
        for (pkg in targetPackages) {
            val clean = pkg.trim()
            if (clean.isNotEmpty()) targets.add(clean)
        }

        val knownPackages = HashSet<String>(targets.size + screens.size + crashes.size + 4)
        knownPackages.addAll(targets)
        for (span in screens) {
            val clean = span.packageName.trim()
            if (clean.isNotEmpty() && !clean.equals("unknown", ignoreCase = true)) {
                knownPackages.add(clean)
            }
        }
        for (crash in crashes) {
            val clean = crash.packageName.trim()
            if (clean.isNotEmpty() && !clean.equals("unknown", ignoreCase = true)) {
                knownPackages.add(clean)
            }
        }

        val pidMap = PidOwnerMap()
        var bootKey = ""
        fun observePid(pid: Int, rowPos: Int, rawPkg: String, evidence: OwnerEvidence) {
            val pkg = normalizeKnownPackage(rawPkg, knownPackages)
            if (pkg.isEmpty()) return
            pidMap.getOrPut(bootKey, pid).observe(rowPos, pkg, evidence)
        }

        // Crash markers carry the process identity of their source log line. Seed each one at the
        // row position of that line (so it participates in chronological order exactly like the
        // line itself); markers whose line is not in [rows] fall back to a single seed below.
        val markerSeedsAt = HashMap<Int, ArrayList<CrashMarker>>()
        val unlocated = ArrayList<CrashMarker>()
        val seededMarkers = crashes.filter { c ->
            val pid = c.pid
            pid != null && pid > 0 && knownPackageOrNull(c.packageName) != null
        }
        if (seededMarkers.isNotEmpty()) {
            val seqs = HashSet<Long>(seededMarkers.size * 2)
            for (m in seededMarkers) seqs.add(m.sourceLogSeq)
            val crashPosBySeq = HashMap<Long, Int>(seqs.size * 2)
            val logPosBySeq = HashMap<Long, Int>(seqs.size * 2)
            for (pos in rows.indices) {
                val r = rows[pos]
                if (r.seq !in seqs) continue
                when (r.kind) {
                    SyncedEventKind.CRASH -> crashPosBySeq.putIfAbsent(r.seq, pos)
                    SyncedEventKind.LOG -> logPosBySeq.putIfAbsent(r.seq, pos)
                    else -> Unit
                }
            }
            for (m in seededMarkers) {
                val at = crashPosBySeq[m.sourceLogSeq] ?: logPosBySeq[m.sourceLogSeq]
                if (at != null) markerSeedsAt.getOrPut(at) { ArrayList(1) }.add(m) else unlocated.add(m)
            }
        }
        val rowBootKeys = HashSet<String>(4)

        // Pass 1: chronological PID ownership transitions in O(N).
        for (pos in rows.indices) {
            val row = rows[pos]
            bootKey = bootKeyOf(row)
            rowBootKeys.add(bootKey)
            markerSeedsAt[pos]?.let { seeds ->
                for (m in seeds) {
                    observePid(m.pid!!, pos, m.packageName.trim(), OwnerEvidence.PROCESS_IDENTITY)
                }
            }
            when (row.kind) {
                SyncedEventKind.CRASH -> {
                    val pid = row.pid
                    val pkg = knownPackageOrNull(row.packageName)
                    if (pid != null && pkg != null) {
                        observePid(pid, pos, pkg, OwnerEvidence.PROCESS_IDENTITY)
                    }
                }
                SyncedEventKind.LOG -> {
                    val pid = row.pid
                    val explicitPkg = knownPackageOrNull(row.packageName)
                    val tag = row.tag?.trim()
                    if (pid != null && explicitPkg != null) {
                        observePid(pid, pos, explicitPkg, OwnerEvidence.PROCESS_IDENTITY)
                    } else if (pid != null && isAppResumeEventTag(tag)) {
                        val compPkg = parseResumeComponentPackage(row.detail)
                        if (compPkg != null) {
                            observePid(pid, pos, compPkg, OwnerEvidence.ACTIVITY_CLASS)
                        }
                    }

                    if (isSystemServerUid(row.uid)) {
                        if (tag == "ActivityManager" || tag == "ActivityTaskManager") {
                            val started = parseStartProcLine(row.detail)
                            if (started != null) {
                                observePid(started.first, pos, started.second, OwnerEvidence.PROCESS_START)
                            }
                        } else if (isAmCrashTag(tag)) {
                            val crashed = parseAmCrashPidAndPackage(row.detail)
                            if (crashed != null) {
                                observePid(crashed.first, pos, crashed.second, OwnerEvidence.PROCESS_IDENTITY)
                            }
                        }
                    }

                    if (tag == "AndroidRuntime") {
                        val fatal = parseAndroidRuntimeProcessLine(row.detail, pid)
                        if (fatal != null) {
                            observePid(fatal.first, pos, fatal.second, OwnerEvidence.PROCESS_IDENTITY)
                        }
                    }
                }
                SyncedEventKind.TAP, SyncedEventKind.SCREEN_TRANSITION -> Unit
            }
        }

        // Markers whose source line is not part of [rows]: seed once, only for a pid that has no
        // confirmed owner yet, in the single boot of the rows (unknown boot otherwise).
        if (unlocated.isNotEmpty()) {
            bootKey = if (rowBootKeys.size == 1) rowBootKeys.first() else ""
            for (m in unlocated) {
                val pid = m.pid!!
                val existing = pidMap.get(bootKey, pid)
                if (existing == null || existing.confirmedSize == 0) {
                    observePid(pid, 0, m.packageName.trim(), OwnerEvidence.PROCESS_IDENTITY)
                }
            }
        }

        // Pass 2: assign every row to exactly one layer in O(N).
        val classified = ArrayList<SyncedEventRow>(rows.size)
        var appCount = 0
        var interactionCount = 0
        var otherAppCount = 0
        var osCount = 0

        for (pos in rows.indices) {
            val row = rows[pos]
            val layer = classifyRow(row, pos, targets, pidMap)
            when (layer) {
                LogLayer.APP -> appCount++
                LogLayer.INTERACTION -> interactionCount++
                LogLayer.OTHER_APP -> otherAppCount++
                LogLayer.OS -> osCount++
            }
            classified.add(if (row.layer == layer) row else row.copy(layer = layer))
        }

        return ClassifiedTimeline(
            rows = classified,
            counts = LogLayerCounts(
                app = appCount,
                interaction = interactionCount,
                otherApp = otherAppCount,
                os = osCount,
            ),
        )
    }

    private fun classifyRow(
        row: SyncedEventRow,
        rowPos: Int,
        targets: Set<String>,
        pidMap: PidOwnerMap,
    ): LogLayer {
        return when (row.kind) {
            SyncedEventKind.TAP, SyncedEventKind.SCREEN_TRANSITION -> LogLayer.INTERACTION
            SyncedEventKind.CRASH -> classifyCrashRow(row, rowPos, targets, pidMap)
            SyncedEventKind.LOG -> classifyLogRow(row, rowPos, targets, pidMap)
        }
    }

    private fun classifyCrashRow(
        row: SyncedEventRow,
        rowPos: Int,
        targets: Set<String>,
        pidMap: PidOwnerMap,
    ): LogLayer {
        val pkg = knownPackageOrNull(row.packageName)
        if (pkg != null) {
            if (matchesTargetExactOrSubpackage(pkg, targets, allowSubpackage = false)) {
                return LogLayer.APP
            }
            if (!isCoreSystemPackage(pkg)) {
                return if (TargetAppResolver.isExcludedSystemUiPackage(pkg)) LogLayer.OS else LogLayer.OTHER_APP
            }
        }
        val pid = row.pid
        if (pid != null) {
            val owner = pidMap.get(bootKeyOf(row), pid)?.ownerAt(rowPos)
            if (owner != null) {
                if (matchesTargetExactOrSubpackage(owner.packageName, targets, allowSubpackage = owner.isInferredActivityClass)) {
                    return LogLayer.APP
                }
                if (!isCoreSystemPackage(owner.packageName)) {
                    return if (TargetAppResolver.isExcludedSystemUiPackage(owner.packageName)) LogLayer.OS else LogLayer.OTHER_APP
                }
            }
        }
        return LogLayer.OS
    }

    private fun classifyLogRow(
        row: SyncedEventRow,
        rowPos: Int,
        targets: Set<String>,
        pidMap: PidOwnerMap,
    ): LogLayer {
        val explicitPkg = knownPackageOrNull(row.packageName)
        if (explicitPkg != null) {
            if (explicitPkg in targets) {
                return LogLayer.APP
            }
            if (!isCoreSystemPackage(explicitPkg)) {
                // Explicit non-system process different from targets: never misattribute to APP.
                return classifyNonTargetPackage(explicitPkg, row.uid)
            }
        }

        val pid = row.pid
        if (pid != null) {
            val owner = pidMap.get(bootKeyOf(row), pid)?.ownerAt(rowPos)
            if (owner != null) {
                if (matchesTargetExactOrSubpackage(owner.packageName, targets, allowSubpackage = owner.isInferredActivityClass)) {
                    return LogLayer.APP
                }
                if (!isCoreSystemPackage(owner.packageName)) {
                    return classifyNonTargetPackage(owner.packageName, row.uid)
                }
            }
        }

        if (targets.isNotEmpty() && matchesRowPackageReference(row, targets)) {
            return LogLayer.APP
        }

        val uid = row.uid
        if (uid != null) {
            return if (uid >= APP_UID_MIN) LogLayer.OTHER_APP else LogLayer.OS
        }
        return LogLayer.OS
    }

    private fun classifyNonTargetPackage(pkg: String, uid: Int?): LogLayer {
        if (uid != null && uid < APP_UID_MIN) return LogLayer.OS
        if (pkg.equals("com.android.systemui", ignoreCase = true)) return LogLayer.OS
        return LogLayer.OTHER_APP
    }

    private fun isCoreSystemPackage(pkg: String): Boolean =
        pkg.equals("android", ignoreCase = true) || pkg.equals("system_server", ignoreCase = true)

    private fun isSystemServerUid(uid: Int?): Boolean = uid == null || uid == SYSTEM_UID

    private fun isAppResumeEventTag(tag: String?): Boolean =
        tag == "wm_on_resume_called" || tag == "am_on_resume_called" || tag == "30022"

    private fun isAmCrashTag(tag: String?): Boolean =
        tag == "am_crash" || tag == "30039"

    private fun isSystemServerScreenTag(tag: String?): Boolean = when (tag) {
        "wm_resumed_activity",
        "am_resumed_activity",
        "wm_set_resumed_activity",
        "am_focused_activity",
        "am_set_resumed_activity",
        "30043",
        "am_resume_activity",
        "wm_resume_activity",
        "30007",
        "ActivityTaskManager",
        "ActivityManager",
        -> true
        else -> false
    }

    private fun matchesTargetExactOrSubpackage(
        pkg: String,
        targets: Set<String>,
        allowSubpackage: Boolean,
    ): Boolean {
        if (targets.isEmpty()) return false
        if (pkg in targets) return true
        if (!allowSubpackage) return false
        for (t in targets) {
            if (pkg.length > t.length && pkg.startsWith(t) && pkg[t.length] == '.') {
                return true
            }
        }
        return false
    }

    private fun matchesRowPackageReference(row: SyncedEventRow, targets: Set<String>): Boolean {
        val tag = row.tag?.trim()
        if (!tag.isNullOrEmpty()) {
            if (tag in targets) return true
            for (t in targets) {
                if (tag.length > t.length && tag.startsWith(t) && tag[t.length] == '.') {
                    return true
                }
            }
        }

        if (isSystemServerUid(row.uid) && isAmCrashTag(tag)) {
            val crashed = parseAmCrashPidAndPackage(row.detail)
            if (crashed != null && crashed.second in targets) return true
        }

        val isScreenSource = isAppResumeEventTag(tag) || (isSystemServerScreenTag(tag) && isSystemServerUid(row.uid))
        if (isScreenSource) {
            val compPkg = parseResumeComponentPackage(row.detail)
            if (compPkg != null && matchesTargetExactOrSubpackage(compPkg, targets, allowSubpackage = true)) {
                return true
            }
        }

        return false
    }

    private fun normalizeKnownPackage(candidate: String, knownPackages: Set<String>): String {
        val trimmed = candidate.trim()
        if (trimmed.isEmpty() || trimmed in knownPackages) return trimmed
        var shortestMatch: String? = null
        for (pkg in knownPackages) {
            if (trimmed.length > pkg.length && trimmed.startsWith(pkg) && trimmed[pkg.length] == '.') {
                if (shortestMatch == null || pkg.length < shortestMatch.length) {
                    shortestMatch = pkg
                }
            }
        }
        return shortestMatch ?: trimmed
    }

    /**
     * Parses `ActivityManager: Start proc 12345:com.example.app:worker/u0a234 ...` into `(pid, package)`.
     */
    internal fun parseStartProcLine(message: String): Pair<Int, String>? {
        val trimmed = message.trimStart()
        if (!trimmed.startsWith("Start proc ")) return null
        val rest = trimmed.substring("Start proc ".length)
        val spaceIdx = rest.indexOfFirst { it.isWhitespace() }
        val token = if (spaceIdx >= 0) rest.substring(0, spaceIdx) else rest
        val colonIdx = token.indexOf(':')
        if (colonIdx <= 0) return null
        val pid = token.substring(0, colonIdx).toIntOrNull() ?: return null
        val afterColon = token.substring(colonIdx + 1)
        val slashIdx = afterColon.indexOf('/')
        val processName = if (slashIdx >= 0) afterColon.substring(0, slashIdx) else afterColon
        val pkg = packageFromProcess(processName)
        return if (pkg.isNotEmpty()) pid to pkg else null
    }

    /**
     * Parses `am_crash: [user,pid,processName,flags,exception,message,file,line]` into `(pid, package)`.
     */
    internal fun parseAmCrashPidAndPackage(message: String): Pair<Int, String>? {
        val open = message.indexOf('[')
        val close = message.lastIndexOf(']')
        if (open < 0 || close <= open + 1) return null
        val inner = message.substring(open + 1, close)
        val firstComma = inner.indexOf(',')
        if (firstComma < 0) return null
        val secondComma = inner.indexOf(',', firstComma + 1)
        if (secondComma < 0) return null
        val thirdComma = inner.indexOf(',', secondComma + 1)
        val pid = inner.substring(firstComma + 1, secondComma).trim().toIntOrNull() ?: return null
        val procRaw = if (thirdComma >= 0) {
            inner.substring(secondComma + 1, thirdComma)
        } else {
            inner.substring(secondComma + 1)
        }
        val pkg = packageFromProcess(procRaw)
        return if (pkg.isNotEmpty() && !pkg.equals("unknown", ignoreCase = true)) pid to pkg else null
    }

    /**
     * Parses `AndroidRuntime: Process: com.example.app, PID: 12345` into `(pid, package)`.
     */
    internal fun parseAndroidRuntimeProcessLine(message: String, fallbackPid: Int?): Pair<Int, String>? {
        val idx = message.indexOf("Process:")
        if (idx < 0) return null
        val after = message.substring(idx + "Process:".length)
        val commaIdx = after.indexOf(',')
        val procRaw = (if (commaIdx >= 0) after.substring(0, commaIdx) else after).trim()
        val pkg = packageFromProcess(procRaw)
        if (pkg.isEmpty() || pkg.equals("unknown", ignoreCase = true)) return null
        val pidMarker = after.indexOf("PID:")
        val parsedPid = if (pidMarker >= 0) {
            after.substring(pidMarker + "PID:".length).trim().takeWhile { it.isDigit() }.toIntOrNull()
        } else {
            null
        }
        val pid = parsedPid ?: fallbackPid ?: return null
        return pid to pkg
    }

    /**
     * Extracts the package portion from Android event/lifecycle component strings such as
     * `[0,1234,com.example.app/.MainActivity,RESUME_ACTIVITY]` or `com.example.app/com.example.app.ui.Main`.
     */
    internal fun parseResumeComponentPackage(message: String): String? {
        val slash = message.indexOf('/')
        if (slash > 0) {
            var start = slash - 1
            while (start >= 0 && isPackageChar(message[start])) {
                start--
            }
            val candidate = message.substring(start + 1, slash).trim()
            if (candidate.contains('.') && candidate.first().isLetter()) {
                return candidate
            }
        }
        // Bracketed event format without slash: `[token,com.example.app.MainActivity,RESUME]`
        val open = message.indexOf('[')
        val close = message.lastIndexOf(']')
        if (open >= 0 && close > open + 1) {
            val parts = message.substring(open + 1, close).split(',')
            for (part in parts) {
                val clean = part.trim()
                val lastDot = clean.lastIndexOf('.')
                if (lastDot > 0 && clean.indexOf('.') < lastDot) {
                    val classPart = clean.substring(lastDot + 1)
                    if (classPart.isNotEmpty() && classPart[0].isUpperCase()) {
                        val pkg = clean.substring(0, lastDot)
                        if (pkg.all { isPackageChar(it) }) return pkg
                    }
                }
            }
        }
        return null
    }

    private fun isPackageChar(ch: Char): Boolean =
        ch.isLetterOrDigit() || ch == '.' || ch == '_'

    private fun packageFromProcess(processName: String): String =
        processName.substringBefore(':').trim()
}
