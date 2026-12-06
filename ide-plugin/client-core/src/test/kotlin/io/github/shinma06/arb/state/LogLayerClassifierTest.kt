package io.github.shinma06.arb.state

import io.github.shinma06.arb.model.CrashMarker
import io.github.shinma06.arb.model.ScreenSpan
import io.github.shinma06.arb.state.TimelineTestRows.row
import org.junit.jupiter.api.Test
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

class LogLayerClassifierTest {
    private val app = "com.example.app"
    private val other = "com.other.chat"

    private fun log(
        seq: Long,
        bt: Long = seq * 10,
        tag: String? = "Tag",
        detail: String = "m",
        pid: Int? = null,
        uid: Int? = null,
        pkg: String? = null,
    ) = row(seq, bt, tag = tag, detail = detail, pid = pid, uid = uid, packageName = pkg)

    private fun classify(rows: List<SyncedEventRow>, targets: Set<String> = setOf(app), screens: List<ScreenSpan> = emptyList(), crashes: List<CrashMarker> = emptyList()) =
        LogLayerClassifier.classifyAll(rows, targets, screens, crashes)

    private fun layersOf(c: ClassifiedTimeline) = c.rows.map { it.layer }

    // -- TargetAppResolver -----------------------------------------------------------------

    @Test
    fun resolverPrefersProjectIdsPresentInTheBundle() {
        val r = TargetAppResolver.resolve(
            projectAppIds = setOf(app, "com.not.in.bundle"),
            bundleAppLogPackages = listOf(other, app),
            screenPackages = listOf("com.android.systemui"),
            crashPackages = emptyList(),
        )
        assertEquals(TargetAppSource.PROJECT_MATCH, r.source)
        assertEquals(setOf(app), r.targetPackages)
        assertTrue(other in r.availableAppPackages && app in r.availableAppPackages)
        assertEquals(LogLayerVisibility(app = true, interaction = true, otherApp = false, os = false), r.defaultVisibility())
    }

    @Test
    fun resolverFallsBackToBundleEvidenceExcludingSystemUiAndLaunchers() {
        val r = TargetAppResolver.resolve(
            projectAppIds = setOf("com.unrelated.project"),
            bundleAppLogPackages = listOf(app, "com.android.systemui", "unknown", " "),
            screenPackages = listOf("com.google.android.apps.nexuslauncher", other),
            crashPackages = listOf("android", app),
        )
        assertEquals(TargetAppSource.BUNDLE_EVIDENCE, r.source)
        assertEquals(setOf(app, other), r.targetPackages)
    }

    @Test
    fun resolverWithoutProjectUsesEvidenceAndNeverReturnsExcludedPackages() {
        val r = TargetAppResolver.resolve(emptySet(), listOf("com.android.launcher3"), listOf("com.miui.home"), listOf("system_server"))
        assertEquals(TargetAppSource.NONE, r.source)
        assertTrue(r.targetPackages.isEmpty())
    }

    @Test
    fun zeroTargetsOpensOsAndOtherAppToAvoidAnEmptyScreen() {
        val r = TargetAppResolver.resolve(emptySet(), emptyList(), emptyList(), emptyList())
        val v = r.defaultVisibility()
        assertTrue(v.os && v.otherApp && v.app && v.interaction)
    }

    @Test
    fun visibilityToggleIsPerLayerAndInvolutive() {
        val v = LogLayerVisibility()
        assertEquals(true, v.isVisible(LogLayer.APP))
        assertEquals(false, v.isVisible(LogLayer.OS))
        val t = v.toggle(LogLayer.OS)
        assertTrue(t.os)
        assertEquals(v, t.toggle(LogLayer.OS))
        assertEquals(v.copy(otherApp = true), v.withLayer(LogLayer.OTHER_APP, true))
    }

    // -- classification --------------------------------------------------------------------

    @Test
    fun explicitPackageNameMatchesTargetOrOtherApp() {
        val c = classify(
            listOf(
                log(1, pkg = app, uid = 10_100),
                log(2, pkg = other, uid = 10_200),
                log(3, pkg = "com.android.systemui", uid = 10_050),
            ),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.OTHER_APP, LogLayer.OS), layersOf(c))
    }

    @Test
    fun uidRangesDecideWhenNothingElseIsKnown() {
        val c = classify(listOf(log(1, uid = 10_500), log(2, uid = 9_999), log(3, uid = 1000), log(4, uid = null)))
        assertEquals(listOf(LogLayer.OTHER_APP, LogLayer.OS, LogLayer.OS, LogLayer.OS), layersOf(c))
    }

    @Test
    fun tapsAndScreenTransitionsAreInteraction() {
        val rows = listOf(
            row(1, 10, kind = SyncedEventKind.TAP, level = "TAP", tag = "Input"),
            row(2, 20, kind = SyncedEventKind.SCREEN_TRANSITION, level = "SCR", tag = "Screen"),
        )
        assertEquals(listOf(LogLayer.INTERACTION, LogLayer.INTERACTION), layersOf(classify(rows)))
    }

    @Test
    fun crashOfTargetIsAppAndCrashOfOtherPackageIsOtherApp() {
        val rows = listOf(
            row(1, 10, kind = SyncedEventKind.CRASH, level = "F", tag = "am_crash", pid = 7, packageName = app),
            row(2, 20, kind = SyncedEventKind.CRASH, level = "F", tag = "am_crash", pid = 8, packageName = other),
            row(3, 30, kind = SyncedEventKind.CRASH, level = "F", tag = "am_crash", pid = 9, packageName = null),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.OTHER_APP, LogLayer.OS), layersOf(classify(rows)))
    }

    @Test
    fun pidOwnershipFromStartProcAttributesLaterRowsOfThatPid() {
        val rows = listOf(
            log(1, pid = 1000, uid = 1000, tag = "ActivityManager", detail = "Start proc 4321:$app/u0a123 for next-top-activity"),
            log(2, pid = 4321, uid = null, tag = "Choreographer", detail = "Skipped 30 frames"),
            log(3, pid = 5555, uid = 1000, tag = "ActivityManager", detail = "Start proc 5555:$other/u0a124 for service"),
            log(4, pid = 5555, uid = null, tag = "Chat", detail = "hello"),
            log(5, pid = 777, uid = 1000, tag = "surfaceflinger", detail = "vsync"),
        )
        val c = classify(rows)
        assertEquals(
            // The first `Start proc` line names the target app's component, so it is an APP reference;
            // the same line for another app is plain system chatter.
            listOf(LogLayer.APP, LogLayer.APP, LogLayer.OS, LogLayer.OTHER_APP, LogLayer.OS),
            layersOf(c),
        )
    }

    @Test
    fun pidOwnershipIsChronologicalSoAReusedPidFlipsOwner() {
        val rows = listOf(
            log(1, pid = 1000, uid = 1000, tag = "ActivityManager", detail = "Start proc 900:$app/u0a1 for x"),
            log(2, pid = 900, uid = null),
            log(3, pid = 1000, uid = 1000, tag = "ActivityManager", detail = "Start proc 900:$other/u0a2 for x"),
            log(4, pid = 900, uid = null),
        )
        assertEquals(
            listOf(LogLayer.APP, LogLayer.APP, LogLayer.OS, LogLayer.OTHER_APP),
            layersOf(classify(rows)),
        )
    }

    @Test
    fun rowsBeforeProcessStartAreNotAttributedBackwards() {
        val rows = listOf(
            log(1, pid = 900, uid = null),
            log(2, pid = 1000, uid = 1000, tag = "ActivityManager", detail = "Start proc 900:$app/u0a1 for x"),
        )
        assertEquals(LogLayer.OS, classify(rows).rows[0].layer)
    }

    @Test
    fun crashMarkersSeedPidOwnershipForEarlierAndLaterRows() {
        val crash = CrashMarker(
            boottimeNs = 100, processName = app, packageName = app, pid = 31, exceptionClass = "E", message = "m", sourceLogSeq = 1,
        )
        val rows = listOf(log(1, pid = 31, uid = null, tag = "Foo"), log(2, pid = 32, uid = null, tag = "Bar"))
        val c = classify(rows, crashes = listOf(crash))
        assertEquals(listOf(LogLayer.APP, LogLayer.OS), layersOf(c))
    }

    @Test
    fun androidRuntimeProcessLineAttributesThePid() {
        val rows = listOf(
            log(1, pid = 321, uid = null, tag = "AndroidRuntime", detail = "FATAL EXCEPTION: main\nProcess: $app, PID: 321"),
            log(2, pid = 321, uid = null, tag = "Whatever"),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.APP), layersOf(classify(rows)))
    }

    @Test
    fun packagePrefixedTagAndAmCrashReferenceCountAsApp() {
        val rows = listOf(
            log(1, tag = "$app.net.Client", uid = null),
            log(2, tag = "am_crash", uid = 1000, detail = "[0,4040,$app,952680005,java.lang.RuntimeException,boom,Main.java,12]"),
            log(3, tag = "am_crash", uid = 1000, detail = "[0,4041,$other,952680005,java.lang.RuntimeException,boom,Main.java,12]"),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.APP, LogLayer.OS), layersOf(classify(rows)))
    }

    @Test
    fun resumeEventComponentReferencesTheTargetApp() {
        val rows = listOf(
            log(1, tag = "wm_on_resume_called", uid = 1000, pid = 55, detail = "[0,$app.MainActivity,RESUME_ACTIVITY]"),
            log(2, tag = "wm_on_resume_called", uid = 1000, pid = 56, detail = "[0,$other/.Chat,RESUME_ACTIVITY]"),
        )
        val layers = layersOf(classify(rows))
        assertEquals(LogLayer.APP, layers[0])
        assertEquals(LogLayer.OS, layers[1])
    }

    @Test
    fun noTargetsMeansNothingIsApp() {
        val c = classify(listOf(log(1, pkg = app, uid = 10_100), log(2, uid = 100)), targets = emptySet())
        assertEquals(0, c.counts.app)
        assertEquals(1, c.counts.otherApp)
        assertEquals(1, c.counts.os)
    }

    @Test
    fun emptyInputIsAllZero() {
        val c = classify(emptyList())
        assertEquals(0, c.counts.total)
        assertTrue(c.rows.isEmpty())
    }

    @Test
    fun classifierNeverDropsOrReordersRowsAndCountsSumToTotal() {
        val rnd = Random(99)
        val pkgs = listOf(app, other, "com.android.systemui", null, null)
        repeat(100) { round ->
            val n = rnd.nextInt(0, 400)
            val kinds = SyncedEventKind.entries
            val rows = List(n) { i ->
                val kind = kinds[rnd.nextInt(kinds.size)]
                row(
                    seq = i.toLong(),
                    mediaTimeNs = i * 10L,
                    kind = kind,
                    tag = listOf("Tag", "ActivityManager", "am_crash", "AndroidRuntime", null)[rnd.nextInt(5)],
                    detail = listOf("hello", "Start proc ${rnd.nextInt(1, 6)}:$app/u0a1 x", "Process: $other, PID: 3", "")[rnd.nextInt(4)],
                    pid = if (rnd.nextBoolean()) rnd.nextInt(1, 8) else null,
                    uid = listOf(null, 1000, 5000, 10_050, 99_999)[rnd.nextInt(5)],
                    packageName = pkgs[rnd.nextInt(pkgs.size)],
                )
            }
            val c = classify(rows)
            assertEquals(rows.size, c.rows.size, "round=$round")
            assertEquals(rows.size, c.counts.app + c.counts.interaction + c.counts.otherApp + c.counts.os)
            assertEquals(rows.size, c.counts.total)
            assertEquals(rows.map { it.seq }, c.rows.map { it.seq })
            for (layer in LogLayer.entries) {
                assertEquals(c.rows.count { it.layer == layer }, c.counts.countFor(layer))
            }
        }
    }

    @Test
    fun classificationIsIdempotentAndDeterministic() {
        val rows = listOf(log(1, pkg = app), log(2, uid = 10_100), log(3, uid = 100))
        val once = classify(rows)
        val twice = classify(once.rows)
        assertEquals(once, twice)
        assertEquals(once, classify(rows))
    }

    @Test
    fun parsersHandleMalformedLinesWithoutThrowing() {
        assertNull(LogLayerClassifier.parseStartProcLine("Start proc abc:com.x/u0a1"))
        assertNull(LogLayerClassifier.parseStartProcLine("nothing"))
        assertNull(LogLayerClassifier.parseAmCrashPidAndPackage("[0]"))
        assertNull(LogLayerClassifier.parseAmCrashPidAndPackage("no brackets"))
        assertNull(LogLayerClassifier.parseAndroidRuntimeProcessLine("no process", null))
        assertNull(LogLayerClassifier.parseResumeComponentPackage("nothing here"))
        assertEquals(4321 to app, LogLayerClassifier.parseStartProcLine("Start proc 4321:$app:remote/u0a1 for service"))
        assertEquals(12 to app, LogLayerClassifier.parseAmCrashPidAndPackage("[0,12,$app,1,E,m,F,1]"))
        assertEquals(7 to app, LogLayerClassifier.parseAndroidRuntimeProcessLine("Process: $app, PID: 7", null))
        assertEquals(app, LogLayerClassifier.parseResumeComponentPackage("$app/.MainActivity"))
        assertFalse(LogLayerClassifier.parseResumeComponentPackage("[0,1234,com.example.app/.Main,RESUME]") == null)
    }

    // -- audit fixes (M2 / S1 / S2) -----------------------------------------------------------

    private fun crashRow(seq: Long, bt: Long, pid: Int?, pkg: String?, bootId: String? = null) =
        row(seq, bt, kind = SyncedEventKind.CRASH, level = "F", tag = "am_crash", pid = pid, packageName = pkg, bootId = bootId)

    @Test
    fun unknownPackageCrashFallsThroughToPidOwnership() {
        val rows = listOf(
            row(1, 10, tag = "ActivityManager", detail = "Start proc 500:$app/u0a1 for activity", pid = 99, uid = 1000),
            row(2, 20, pid = 500, tag = "App"),
            crashRow(3, 30, pid = 500, pkg = "unknown"),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.APP, LogLayer.APP), layersOf(classify(rows)))
        // `UNKNOWN` / blank behave the same, also for plain log rows.
        val logRows = listOf(
            rows[0],
            row(2, 20, pid = 500, tag = "App", packageName = "Unknown"),
            row(3, 30, pid = 500, tag = "App", packageName = " "),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.APP, LogLayer.APP), layersOf(classify(logRows)))
    }

    @Test
    fun unknownPackageCrashWithoutAnyOwnerStaysOs() {
        assertEquals(listOf(LogLayer.OS), layersOf(classify(listOf(crashRow(1, 10, pid = 7, pkg = "unknown")))))
    }

    @Test
    fun pidOwnershipIsScopedPerBoot() {
        val rows = listOf(
            row(1, 10, tag = "ActivityManager", detail = "Start proc 500:$app/u0a1 for activity", pid = 99, uid = 1000, bootId = "b1"),
            row(2, 20, pid = 500, tag = "App", bootId = "b1"),
            // Reboot: pid 500 is now the vold daemon (uid unknown on a legacy bundle).
            row(3, 30, pid = 500, tag = "vold", bootId = "b2", epochOrder = 1),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.APP, LogLayer.OS), layersOf(classify(rows)))
    }

    @Test
    fun reusedPidCrashesDoNotStealEachOthersContext() {
        // Context lines carry NO package, and the crash rows carry none either: the owner of pid 700
        // is decided purely by where each CrashMarker is seeded. If the markers were both seeded at
        // position 0 again ("last one wins"), the lines before the first crash would flip to
        // OTHER_APP and the second crash's context would leak into APP.
        val rows = listOf(
            log(1, pid = 700),
            crashRow(2, 20, pid = 700, pkg = null),
            log(3, pid = 700),
            crashRow(4, 40, pid = 700, pkg = null),
        )
        val crashes = listOf(
            CrashMarker(boottimeNs = 20, processName = app, packageName = app, pid = 700, exceptionClass = "E", message = "m", sourceLogSeq = 2),
            CrashMarker(boottimeNs = 40, processName = other, packageName = other, pid = 700, exceptionClass = "E", message = "m", sourceLogSeq = 4),
        )
        val layers = layersOf(classify(rows, crashes = crashes))
        // The target app's own crash and the context line before it stay APP (not hidden in OTHER_APP);
        // the other app's crash is attributed to the other app.
        assertEquals(LogLayer.APP, layers[0], "context before the target app's crash")
        assertEquals(LogLayer.APP, layers[1], "the target app's crash")
        assertEquals(LogLayer.APP, layers[2], "the context between the crashes still belongs to the first owner")
        assertEquals(LogLayer.OTHER_APP, layers[3], "the other app's crash")
    }

    @Test
    fun crashMarkerWithoutItsRowSeedsOnlyAnUnownedPid() {
        val rows = listOf(log(1, pid = 800), log(2, pid = 801, pkg = other))
        val crashes = listOf(
            CrashMarker(processName = app, packageName = app, pid = 800, exceptionClass = "E", message = "m", sourceLogSeq = 99),
            CrashMarker(processName = app, packageName = app, pid = 801, exceptionClass = "E", message = "m", sourceLogSeq = 98),
        )
        assertEquals(listOf(LogLayer.APP, LogLayer.OTHER_APP), layersOf(classify(rows, crashes = crashes)))
    }
}
