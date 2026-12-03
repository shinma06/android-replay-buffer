package io.github.shinma06.arb.ide

import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import io.github.shinma06.arb.model.ArbConfig
import io.github.shinma06.arb.model.ArbConfigPatch
import io.github.shinma06.arb.model.AudioCaptureMode
import io.github.shinma06.arb.model.CaptureMode
import io.github.shinma06.arb.model.IdeDefaultSaveAction
import io.github.shinma06.arb.model.OutputDirPatch
import io.github.shinma06.arb.model.StringPatch
import io.github.shinma06.arb.state.ArbSettingsDraft
import io.github.shinma06.arb.state.StorageSizeUnit
import org.junit.jupiter.api.Test
import org.junit.jupiter.api.io.TempDir
import java.nio.file.Path
import kotlin.random.Random
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNull
import kotlin.test.assertTrue

/**
 * Property-based Settings Apply roundtrip tests (Hunter-1 §4.1 #9).
 *
 * Proves over seeded random configurations spanning `capture_mode`, `device_serial`,
 * `screenshot_dir_override`, `output_dir_override`, and every editable daemon + local field:
 * 1. `load -> currentDraft()` is exact identity on both visible and hidden passthrough fields,
 *    producing zero phantom modifications and a no-op `ArbConfigPatch`.
 * 2. Editing any single control and invoking `apply()` produces a patch modifying ONLY that
 *    field, preserving every untouched visible field and every hidden passthrough field
 *    (`deviceSerial`, `screenshotDirOverride`).
 */
class ArbSettingsRoundtripPropertyTest {

    private val serialPool = listOf(
        null,
        "R3CN1234567",
        "emulator-5554",
        "192.168.1.50:5555",
        "[fe80::1%wlan0]:5555",
        "adb-R3CN1234-AbCdEf._adb-tls-connect._tcp",
    )

    // Exact MiB / GiB values representable cleanly through StorageSizeValue.fromBytes -> toBytes.
    private val ringBudgetPool = listOf(
        16L * 1024L * 1024L,
        256L * 1024L * 1024L,
        512L * 1024L * 1024L,
        1_073_741_824L, // 1 GiB
        1_610_612_736L, // 1.5 GiB
        2_147_483_648L, // 2 GiB
        4_294_967_296L, // 4 GiB
    )

    private val minFreeDiskPool = listOf(
        64L * 1024L * 1024L,
        512L * 1024L * 1024L,
        1_073_741_824L, // 1 GiB
        3_221_225_472L, // 3 GiB
        5_368_709_120L, // 5 GiB
    )

    private val videoSizePool = listOf(720, 1024, 1280, 1920, 2560, 3840)
    private val videoFpsPool = listOf(12, 15, 24, 30, 60)

    private fun randomConfig(rng: Random, tmp: Path, idx: Int): ArbConfig = ArbConfig(
        saveWindowSecs = rng.nextInt(ArbConfig.MIN_SAVE_WINDOW_SECS, ArbConfig.MAX_SAVE_WINDOW_SECS + 1),
        ringBudgetBytes = ringBudgetPool[rng.nextInt(ringBudgetPool.size)],
        minFreeDiskBytes = minFreeDiskPool[rng.nextInt(minFreeDiskPool.size)],
        videoMaxSize = videoSizePool[rng.nextInt(videoSizePool.size)],
        videoMaxFps = videoFpsPool[rng.nextInt(videoFpsPool.size)],
        audioEnabled = rng.nextBoolean(),
        audioCaptureMode = AudioCaptureMode.entries[rng.nextInt(AudioCaptureMode.entries.size)],
        captureMode = CaptureMode.entries[rng.nextInt(CaptureMode.entries.size)],
        deviceSerial = serialPool[rng.nextInt(serialPool.size)],
        crashAutosaveEnabled = rng.nextBoolean(),
        crashAutosavePostRollMs = rng.nextLong(0L, ArbConfig.MAX_CRASH_AUTOSAVE_POST_ROLL_MS + 1L),
        crashAutosaveCooldownSecs = rng.nextInt(
            ArbConfig.MIN_CRASH_AUTOSAVE_COOLDOWN_SECS,
            ArbConfig.MAX_CRASH_AUTOSAVE_COOLDOWN_SECS + 1,
        ),
        outputDirOverride = if (rng.nextBoolean()) tmp.resolve("out-$idx").toAbsolutePath().toString() else null,
        screenshotDirOverride = if (rng.nextBoolean()) tmp.resolve("shots-$idx").toAbsolutePath().toString() else null,
        ideDefaultSaveAction = IdeDefaultSaveAction.entries[rng.nextInt(IdeDefaultSaveAction.entries.size)],
        captureEnabled = rng.nextBoolean(),
    )

    private fun applyPatch(base: ArbConfig, patch: ArbConfigPatch): ArbConfig = base.copy(
        saveWindowSecs = patch.saveWindowSecs ?: base.saveWindowSecs,
        ringBudgetBytes = patch.ringBudgetBytes ?: base.ringBudgetBytes,
        minFreeDiskBytes = patch.minFreeDiskBytes ?: base.minFreeDiskBytes,
        videoMaxSize = patch.videoMaxSize ?: base.videoMaxSize,
        videoMaxFps = patch.videoMaxFps ?: base.videoMaxFps,
        audioCaptureMode = patch.audioCaptureMode ?: base.audioCaptureMode,
        audioEnabled = patch.audioEnabled ?: base.audioEnabled,
        captureMode = patch.captureMode ?: base.captureMode,
        deviceSerial = when (val s = patch.deviceSerial) {
            is StringPatch.Set -> s.value
            StringPatch.Clear -> null
            StringPatch.Unchanged -> base.deviceSerial
        },
        crashAutosaveEnabled = patch.crashAutosaveEnabled ?: base.crashAutosaveEnabled,
        crashAutosavePostRollMs = patch.crashAutosavePostRollMs ?: base.crashAutosavePostRollMs,
        crashAutosaveCooldownSecs = patch.crashAutosaveCooldownSecs ?: base.crashAutosaveCooldownSecs,
        outputDirOverride = when (val d = patch.outputDirOverride) {
            is OutputDirPatch.Set -> d.path
            OutputDirPatch.Clear -> null
            OutputDirPatch.Unchanged -> base.outputDirOverride
        },
        screenshotDirOverride = when (val d = patch.screenshotDirOverride) {
            is OutputDirPatch.Set -> d.path
            OutputDirPatch.Clear -> null
            OutputDirPatch.Unchanged -> base.screenshotDirOverride
        },
        ideDefaultSaveAction = patch.ideDefaultSaveAction ?: base.ideDefaultSaveAction,
    )

    private fun assertPatchIsNoOp(patch: ArbConfigPatch, context: String) {
        assertNull(patch.saveWindowSecs, "$context: saveWindowSecs")
        assertNull(patch.ringBudgetBytes, "$context: ringBudgetBytes")
        assertNull(patch.minFreeDiskBytes, "$context: minFreeDiskBytes")
        assertNull(patch.videoMaxSize, "$context: videoMaxSize")
        assertNull(patch.videoMaxFps, "$context: videoMaxFps")
        assertNull(patch.audioCaptureMode, "$context: audioCaptureMode")
        assertNull(patch.audioEnabled, "$context: audioEnabled")
        assertNull(patch.captureMode, "$context: captureMode")
        assertEquals(StringPatch.Unchanged, patch.deviceSerial, "$context: deviceSerial")
        assertNull(patch.crashAutosaveEnabled, "$context: crashAutosaveEnabled")
        assertNull(patch.crashAutosavePostRollMs, "$context: crashAutosavePostRollMs")
        assertNull(patch.crashAutosaveCooldownSecs, "$context: crashAutosaveCooldownSecs")
        assertEquals(OutputDirPatch.Unchanged, patch.outputDirOverride, "$context: outputDirOverride")
        assertEquals(OutputDirPatch.Unchanged, patch.screenshotDirOverride, "$context: screenshotDirOverride")
        assertNull(patch.ideDefaultSaveAction, "$context: ideDefaultSaveAction")
    }

    @Test
    fun loadToCurrentDraftIsIdentityAcrossRandomConfigsIncludingHiddenFields(@TempDir tmp: Path) {
        val rng = Random(20261203L)
        repeat(200) { i ->
            val baseline = randomConfig(rng, tmp, i)
            val localBinary = if (rng.nextBoolean()) tmp.resolve("arbd-$i").toAbsolutePath().toString() else ""
            val localInherit = rng.nextBoolean()
            val localShotDir = if (rng.nextBoolean()) tmp.resolve("local-shots-$i").toAbsolutePath().toString() else ""
            val localTray = rng.nextBoolean()

            val configurable = ArbSettingsConfigurable(
                project = null,
                daemonConfigReader = { baseline },
                daemonConfigWriter = { base, draft -> applyPatch(base, draft.toConfigPatch(base)) },
                localBinaryReader = { localBinary },
                localBinaryWriter = {},
                localScreenshotReader = { localInherit to localShotDir },
                localScreenshotWriter = { _, _ -> },
                localTrayReader = { localTray },
                localTrayWriter = {},
                screenshotStatusResolver = { _, _ -> "" },
                backgroundUi = object : BackgroundUiRunner {
                    override fun <T> run(work: () -> T, onEdt: (T) -> Unit) = onEdt(work())
                },
            )
            val form = configurable.createFormModel()
            val expectedDraft = ArbSettingsDraft.fromConfig(baseline, localBinary)
            val actualDraft = form.currentDraft()
            assertEquals(expectedDraft, actualDraft, "trial $i: load -> currentDraft must be exact identity")
            assertFalse(configurable.isModified, "trial $i: freshly loaded form must not be modified")
            assertPatchIsNoOp(actualDraft.toConfigPatch(baseline), "trial $i untouched patch")
            configurable.disposeUIResources()
        }
    }

    @Test
    fun singleFieldEditAndApplyPreservesAllUntouchedVisibleAndHiddenFields(@TempDir tmp: Path) {
        val rng = Random(987654321L)
        val editKinds = listOf(
            "saveWindowSecs",
            "ringBudgetBytes",
            "minFreeDiskBytes",
            "videoMaxSize",
            "videoMaxFps",
            "audioCaptureMode",
            "audioEnabled",
            "captureMode",
            "crashAutosaveEnabled",
            "crashAutosavePostRollMs",
            "crashAutosaveCooldownSecs",
            "outputDirOverride",
            "ideDefaultSaveAction",
        )

        repeat(130) { i ->
            val kind = editKinds[i % editKinds.size]
            val baseline = randomConfig(rng, tmp, i)
            var currentDaemon = baseline
            var capturedPatch: ArbConfigPatch? = null
            var localBinary = if (rng.nextBoolean()) tmp.resolve("arbd-$i").toAbsolutePath().toString() else ""
            var localShot = rng.nextBoolean() to if (rng.nextBoolean()) tmp.resolve("lshots-$i").toString() else ""
            var localTray = rng.nextBoolean()

            val configurable = ArbSettingsConfigurable(
                project = null,
                daemonConfigReader = { currentDaemon },
                daemonConfigWriter = { base, draft ->
                    val patch = draft.toConfigPatch(base)
                    capturedPatch = patch
                    currentDaemon = applyPatch(base, patch)
                    currentDaemon
                },
                localBinaryReader = { localBinary },
                localBinaryWriter = { localBinary = it },
                localScreenshotReader = { localShot },
                localScreenshotWriter = { inherit, dir -> localShot = inherit to dir },
                localTrayReader = { localTray },
                localTrayWriter = { localTray = it },
                screenshotStatusResolver = { _, _ -> "" },
                backgroundUi = object : BackgroundUiRunner {
                    override fun <T> run(work: () -> T, onEdt: (T) -> Unit) = onEdt(work())
                },
            )
            val form = configurable.createFormModel()
            assertFalse(configurable.isModified, "trial $i ($kind): initial isModified")

            // Mutate strictly ONE editable daemon field to a distinct valid value.
            val expectedAfter: ArbConfig = when (kind) {
                "saveWindowSecs" -> {
                    val next = if (baseline.saveWindowSecs == 300) 420 else 300
                    form.saveWindowText.setTextAndPlaceCursorAtEnd(next.toString())
                    baseline.copy(saveWindowSecs = next)
                }
                "ringBudgetBytes" -> {
                    val nextMiB = if (baseline.ringBudgetBytes == 512L * 1024L * 1024L) 256L else 512L
                    form.ringBudgetUnit = StorageSizeUnit.MIB
                    form.ringBudgetAmountText.setTextAndPlaceCursorAtEnd(nextMiB.toString())
                    baseline.copy(ringBudgetBytes = nextMiB * 1024L * 1024L)
                }
                "minFreeDiskBytes" -> {
                    val nextGiB = if (baseline.minFreeDiskBytes == 2L * 1024L * 1024L * 1024L) 4L else 2L
                    form.minFreeDiskUnit = StorageSizeUnit.GIB
                    form.minFreeDiskAmountText.setTextAndPlaceCursorAtEnd(nextGiB.toString())
                    baseline.copy(minFreeDiskBytes = nextGiB * 1024L * 1024L * 1024L)
                }
                "videoMaxSize" -> {
                    val next = if (baseline.videoMaxSize == 1280) 1920 else 1280
                    form.videoMaxSize = next
                    baseline.copy(videoMaxSize = next)
                }
                "videoMaxFps" -> {
                    val next = if (baseline.videoMaxFps == 30) 60 else 30
                    form.videoMaxFps = next
                    baseline.copy(videoMaxFps = next)
                }
                "audioCaptureMode" -> {
                    val next = if (baseline.audioCaptureMode == AudioCaptureMode.PLAYBACK_DUP) {
                        AudioCaptureMode.OUTPUT_COMPAT
                    } else {
                        AudioCaptureMode.PLAYBACK_DUP
                    }
                    form.audioCaptureMode = next
                    baseline.copy(audioCaptureMode = next)
                }
                "audioEnabled" -> {
                    val next = !baseline.audioEnabled
                    form.audioEnabled = next
                    baseline.copy(audioEnabled = next)
                }
                "captureMode" -> {
                    val next = if (baseline.captureMode == CaptureMode.VIDEO_AND_LOGS) {
                        CaptureMode.LOGS_ONLY
                    } else {
                        CaptureMode.VIDEO_AND_LOGS
                    }
                    form.captureMode = next
                    baseline.copy(captureMode = next)
                }
                "crashAutosaveEnabled" -> {
                    val next = !baseline.crashAutosaveEnabled
                    form.crashAutosaveEnabled = next
                    baseline.copy(crashAutosaveEnabled = next)
                }
                "crashAutosavePostRollMs" -> {
                    val next = if (baseline.crashAutosavePostRollMs == 2_500L) 6_000L else 2_500L
                    form.crashPostRollText.setTextAndPlaceCursorAtEnd(next.toString())
                    baseline.copy(crashAutosavePostRollMs = next)
                }
                "crashAutosaveCooldownSecs" -> {
                    val next = if (baseline.crashAutosaveCooldownSecs == 45) 90 else 45
                    form.crashCooldownText.setTextAndPlaceCursorAtEnd(next.toString())
                    baseline.copy(crashAutosaveCooldownSecs = next)
                }
                "outputDirOverride" -> {
                    val next = if (baseline.outputDirOverride == null) {
                        tmp.resolve("edited-out-$i").toAbsolutePath().toString()
                    } else {
                        null
                    }
                    form.outputDirText.setTextAndPlaceCursorAtEnd(next.orEmpty())
                    baseline.copy(outputDirOverride = next)
                }
                "ideDefaultSaveAction" -> {
                    val next = if (baseline.ideDefaultSaveAction == IdeDefaultSaveAction.SAVE_AND_OPEN) {
                        IdeDefaultSaveAction.SAVE_ONLY
                    } else {
                        IdeDefaultSaveAction.SAVE_AND_OPEN
                    }
                    form.ideDefaultSaveAction = next
                    baseline.copy(ideDefaultSaveAction = next)
                }
                else -> error("unexpected edit kind: $kind")
            }

            assertTrue(configurable.isModified, "trial $i ($kind): edit must mark form modified")
            configurable.apply()

            val patch = requireNotNull(capturedPatch) { "trial $i ($kind): daemon writer must have run" }
            // Hidden passthrough fields must ALWAYS remain Unchanged across every single-field Apply!
            assertEquals(StringPatch.Unchanged, patch.deviceSerial, "trial $i ($kind): deviceSerial cleared/mutated")
            assertEquals(
                OutputDirPatch.Unchanged,
                patch.screenshotDirOverride,
                "trial $i ($kind): screenshotDirOverride cleared/mutated",
            )
            // Exact resulting config must equal baseline with ONLY that one field updated.
            assertEquals(expectedAfter, currentDaemon, "trial $i ($kind): untouched field changed")
            // Count non-noop fields in patch: must be strictly 1!
            val changedCount = listOf(
                patch.saveWindowSecs != null,
                patch.ringBudgetBytes != null,
                patch.minFreeDiskBytes != null,
                patch.videoMaxSize != null,
                patch.videoMaxFps != null,
                patch.audioCaptureMode != null,
                patch.audioEnabled != null,
                patch.captureMode != null,
                patch.deviceSerial != StringPatch.Unchanged,
                patch.crashAutosaveEnabled != null,
                patch.crashAutosavePostRollMs != null,
                patch.crashAutosaveCooldownSecs != null,
                patch.outputDirOverride != OutputDirPatch.Unchanged,
                patch.screenshotDirOverride != OutputDirPatch.Unchanged,
                patch.ideDefaultSaveAction != null,
            ).count { it }
            assertEquals(1, changedCount, "trial $i ($kind): patch must touch strictly 1 field, got $patch")
            assertFalse(configurable.isModified, "trial $i ($kind): isModified must clear after apply")
            configurable.disposeUIResources()
        }
    }
}
