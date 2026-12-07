package io.github.shinma06.arb

import com.lemonappdev.konsist.api.Konsist
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path
import kotlin.io.path.createDirectories
import kotlin.io.path.writeText
import kotlin.test.assertEquals
import kotlin.test.assertTrue

/**
 * Layer-4 PDD (KON-1..KON-8d). The rules are [ArchitectureRules]; this class runs them on the
 * plugin and `client-core` sources and on [ArchitectureFixtures], so every rule is shown both to
 * hold on the project and to reject each known way around it. A failure names the offending
 * file, so a regression points at its own fix site.
 */
class ArchitectureKonsistTest {
    private val all: List<Source> =
        Konsist.scopeFromProject().files.map { Source(it.path.replace('\\', '/').substringAfter("ide-plugin/"), it) }
    private val main: List<Source> = all.filter { it.isMain }

    private val everyRule: List<(List<Source>) -> List<String>> = listOf(
        ArchitectureRules::kon1, ArchitectureRules::kon2, ArchitectureRules::kon3, ArchitectureRules::kon4,
        ArchitectureRules::kon5ClientCorePurity, ArchitectureRules::kon5LegacySettings, ArchitectureRules::kon6,
        ArchitectureRules::kon7, ArchitectureRules::kon8a, ArchitectureRules::kon8b, ArchitectureRules::kon8c,
        ArchitectureRules::kon8d,
    )

    private fun assertNone(rule: String, offenders: List<String>) =
        assertTrue(offenders.isEmpty(), "$rule violated by:\n" + offenders.joinToString("\n"))

    @Test
    fun scopeSeesBothModules() {
        val files = main.map { it.rel }
        assertTrue(files.any { it.startsWith("src/main/") }, "plugin sources in scope")
        assertTrue(files.any { it.startsWith("client-core/src/main/") }, "client-core sources in scope")
    }

    /** KON-1: UI never writes files, spawns processes or touches SQLite directly. */
    @Test
    fun kon1UiHasNoDirectPersistenceOrProcessControl() {
        assertTrue(main.count { it.isUi } >= 5, "the UI sources are in scope")
        assertNone("KON-1", ArchitectureRules.kon1(main))
    }

    /** KON-2: actions update on BGT; views/updates never block; process ownership is app-scoped. */
    @Test
    fun kon2ActionsAreBgtAndProcessOwnershipIsApplicationScoped() {
        assertNone("KON-2", ArchitectureRules.kon2(main))
        val actions = ArchitectureRules.actions(main)
        assertTrue(actions.size >= 7, "expected the plugin's actions to be discovered, found ${actions.size}")
        assertTrue(main.count { it.rel.endsWith("Content.kt") } >= 2, "the Compose views are in scope")
        assertTrue(ArchitectureRules.daemonServiceIsApplicationScoped(main), "ArbdDaemonService must be an application-level service")
    }

    /** KON-3: no Swing widgets regress into the Compose/Jewel UI. */
    @Test
    fun kon3NoSwingWidgets() = assertNone("KON-3", ArchitectureRules.kon3(main))

    /** KON-4: `HostOs` is the single OS detection point. */
    @Test
    fun kon4HostOsIsTheSingleDetectionPoint() {
        assertNone("KON-4", ArchitectureRules.kon4(main))
        // The rule is not vacuous: without its allow-list the detection point itself is found.
        val hostOs = main.single { it.rel == ArchitectureRules.HOST_OS }
        assertTrue(ArchitectureRules.kon4(listOf(Source("src/main/kotlin/io/github/shinma06/arb/ide/Moved.kt", hostOs.file))).size == 2)
    }

    /** KON-5: `client-core` is IDE/UI-free and legacy IDE settings migration stays retired. */
    @Test
    fun kon5ClientCorePurityAndNoLegacySettingsMigration() {
        assertTrue(main.any { it.isClientCore })
        assertNone("KON-5 (client-core purity)", ArchitectureRules.kon5ClientCorePurity(main))
        // The rule file and its fixtures name the retired classes; nothing else may.
        val guards = setOf("ArchitectureRules.kt", "ArchitectureFixtures.kt", "ArchitectureKonsistTest.kt")
            .map { "src/test/kotlin/io/github/shinma06/arb/$it" }
        assertEquals(emptyList(), ArchitectureRules.kon5LegacySettings(all.filterNot { it.rel in guards }))
    }

    /**
     * KON-6 (PDD G8-7): audio "unsupported" wording is produced only by `AudioPolicyTable`, which
     * shows it solely for `AudioCause.API_BELOW_MIN`; no other UI code may label audio unsupported.
     */
    @Test
    fun kon6AudioUnsupportedWordingLivesOnlyInAudioPolicyTable() {
        assertNone("KON-6", ArchitectureRules.kon6(main))
        val table = main.single { it.rel == ArchitectureRules.AUDIO_POLICY_TABLE }
        assertTrue(ArchitectureRules.unsupportedAudioWording(table), "AudioPolicyTable owns the unsupported wording")
        val classOf = table.file.objects().single { it.name == "AudioPolicyTable" }.functions().single { it.name == "classOf" }
        assertTrue(!Regex("""\belse\s*->""").containsMatchIn(KotlinSource(classOf.text).bare), "classOf handles every AudioCause explicitly")
    }

    /**
     * KON-7: structured `bundle.gc` / `bundle.forget` / save outcomes always reach user feedback
     * (`docs/specs/ui-feedback-contract-table.json`): GC / forget go through the shared
     * formatters, every save, retry and retarget reports success by
     * `SaveOutcomeResponse.savedBundleId` (the CLI/MCP rule, never a raw `bundleId` or a job
     * state), and feedback paths neither open modal dialogs nor swallow those calls.
     */
    @Test
    fun kon7StructuredOutcomesAreAlwaysProjected() {
        for (rpc in ArchitectureRules.PROJECTIONS.keys) {
            assertTrue(ArchitectureRules.projectionVerdicts(main, rpc).isNotEmpty(), "KON-7: no $rpc call found")
        }
        assertNone("KON-7", ArchitectureRules.kon7(main))
    }

    /**
     * KON-8a: a test never skips itself on an OS (no `assumeTrue(HostOs..)`, `@EnabledOnOs`,
     * `@DisabledOnOs`), except the listed tests of an OS-only facility.
     */
    @Test
    fun kon8aNoOsConditionalTests() {
        assertTrue(all.count { it.isTest } >= 50, "the test sources are in scope")
        assertNone("KON-8a", ArchitectureRules.kon8a(all))
        val paths = all.map { it.rel }.toSet()
        assertNone("KON-8a allow-list", ArchitectureRules.OS_ASSUMPTION_ALLOWED.keys.filter { it !in paths })
    }

    /** KON-8b: user-facing IDE text (notifications, dialogs, Jewel text, actions) is Japanese. */
    @Test
    fun kon8bUserFacingIdeTextIsJapanese() {
        assertNone("KON-8b", ArchitectureRules.kon8b(main))
        // The rule reads the real call sites: the plugin's action titles are found and accepted.
        val actions = main.single { it.rel.endsWith("/ide/ArbActions.kt") }
        assertTrue(Regex("ARB: 直前の記録を保存").containsMatchIn(actions.code))
        assertTrue(ArchitectureRules.englishUiText("Bundle saved successfully"))
        assertTrue(!ArchitectureRules.englishUiText("ARB: 直前の記録を保存"))
    }

    /** KON-8c: a test waits on an event, a latch or a controlled clock, not on a fixed sleep. */
    @Test
    fun kon8cNoFixedSleepsInTests() {
        assertNone("KON-8c", ArchitectureRules.kon8c(all))
        val paths = all.map { it.rel }.toSet()
        assertNone("KON-8c allow-list", ArchitectureRules.TEST_SLEEP_ALLOWED.keys.filter { it !in paths })
    }

    /** KON-8d: save-outcome info codes and storage scope are interpreted only in client-core. */
    @Test
    fun kon8dSaveOutcomeMeaningLivesInClientCore() {
        assertNone("KON-8d", ArchitectureRules.kon8d(main))
        val models = main.single { it.rel.endsWith("client-core/src/main/kotlin/io/github/shinma06/arb/model/ProtocolModels.kt") }
        assertTrue(ArchitectureRules.saveOutcomeSites(models).isNotEmpty(), "the rule reads the client-core interpretation")
        assertTrue(main.any { it.rel.endsWith("/ide/ArbNotifications.kt") }, "ArbNotifications.kt is in scope")
    }

    private fun sources(dir: Path, fixtures: List<Fixture>): List<Pair<Fixture, Source>> {
        val root = dir.resolve("fixtures").createDirectories()
        fixtures.forEachIndexed { index, fixture ->
            root.resolve("$index/${fixture.rel}").also { it.parent.createDirectories() }.writeText(fixture.text)
        }
        val files = Konsist.scopeFromExternalDirectory(root.toAbsolutePath().toString()).files
        return fixtures.mapIndexed { index, fixture ->
            fixture to Source(fixture.rel, files.single { it.path.replace('\\', '/').endsWith("/fixtures/$index/${fixture.rel}") })
        }
    }

    /** Each known way around a rule is rejected by that rule, one file at a time. */
    @Test
    fun everyKnownBypassIsRejected(@TempDir dir: Path) {
        val fixtures = ArchitectureFixtures.REJECTED
        assertEquals(94, fixtures.size, "update the inventory when adding or retiring a case")
        assertEquals(fixtures.size, fixtures.map { it.name }.toSet().size, "fixture names are unique")
        assertNone(
            "rejection of a known bypass",
            sources(dir, fixtures).filter { (fixture, source) -> fixture.rule(listOf(source)).isEmpty() }.map { it.first.name },
        )
    }

    /** The rules reject the bypasses for what they do, not for looking unusual. */
    @Test
    fun correctLookalikesAreAccepted(@TempDir dir: Path) {
        assertNone(
            "acceptance of a correct source",
            sources(dir, ArchitectureFixtures.ACCEPTED).flatMap { (fixture, source) ->
                everyRule.flatMap { rule -> rule(listOf(source)) }.map { "${fixture.name}: $it" }
            },
        )
    }

    /** The source views behind every rule: comments go, code on any line stays. */
    @Test
    fun sourceViewsKeepCodeAndDropComments() {
        val source = KotlinSource(
            """
            /* outer /* nested */ still a comment */ val a = f(
                *spread, // trailing
            )
            val s = "text ${'$'}{call("inner")} more" + 'x' + ${"\"\"\""}raw // not a comment${"\"\"\""}
            """.trimIndent(),
        )
        assertTrue("*spread" in source.bare && "*spread" in source.code)
        assertTrue("nested" !in source.code && "trailing" !in source.code)
        assertTrue("call(" in source.bare && "text" !in source.bare && "inner" !in source.bare && "raw" !in source.bare)
        assertEquals(listOf("inner", "text  more", "raw // not a comment"), source.strings)
        assertEquals(source.text.length, source.bare.length)
    }
}
