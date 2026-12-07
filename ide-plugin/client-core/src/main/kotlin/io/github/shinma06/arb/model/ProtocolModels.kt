/**
 * Kotlin mirrors of the `arbd` JSON-RPC wire DTOs (SPEC-03).
 *
 * Wire-mirrored request/response fields are intentionally kept in step with the `arbd`
 * SPEC-03 contracts even when the IDE UI does not surface them yet. Gson uses these
 * declared properties when reading or writing the corresponding messages.
 */
package io.github.shinma06.arb.model

import com.google.gson.JsonObject

const val IPC_PROTOCOL_VERSION: Int = 1
const val JSONRPC_VERSION: String = "2.0"

// ---------------- JSON-RPC 2.0 Envelope ----------------

data class RpcErrorDetails(
    val errorCode: String? = null,
    val kind: String? = null,
    val hint: String? = null,
    val retryable: Boolean? = null,
    val details: JsonObject? = null,
)

class ArbdRpcException(
    val code: Int,
    override val message: String,
    val method: String? = null,
    val details: RpcErrorDetails? = null,
) : RuntimeException(
    if (method != null) "arbd RPC error ($method) [$code]: $message" else "arbd RPC error [$code]: $message",
) {
    val isUnknownCaptureEnabledField: Boolean
        get() = code == -32602 && message.contains("unknown field `capture_enabled`")

    val isMethodNotFound: Boolean
        get() = code == RPC_ERR_METHOD_NOT_FOUND

    companion object {
        const val RPC_ERR_METHOD_NOT_FOUND: Int = -32601
    }
}

// ---------------- System ----------------

data class SystemHelloResponse(
    val protocolVersion: Int,
    val schemaVersion: Int,
    val pid: Long,
    val dataDir: String,
    val cacheDir: String,
    val runtimeDir: String,
    val daemonVersion: String,
    val buildId: String? = null,
    val binaryMtimeSecs: Long? = null,
    /**
     * `true` when the daemon runs with `--exit-on-stdin-eof` and so exits together with the live
     * parent holding its stdin pipe (parent-bound lifecycle). `false` on standalone and older
     * daemons.
     */
    val parentBound: Boolean = false,
    val standaloneShareTrim: Boolean = false,
    val realtimeTrim: Boolean = false,
)

enum class AudioCaptureMode(val wire: String, val minApi: Int) {
    PLAYBACK_DUP("playback_dup", 33),
    OUTPUT_COMPAT("output_compat", 30);

    companion object {
        fun fromWire(value: String): AudioCaptureMode = entries.first { it.wire == value }
    }
}

enum class CaptureMode(val wire: String) {
    VIDEO_AND_LOGS("video_and_logs"),
    LOGS_ONLY("logs_only");

    companion object {
        fun fromWire(value: String): CaptureMode =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown CaptureMode: $value")
    }
}

enum class AudioCaptureState(val wire: String) {
    UNKNOWN("unknown"),
    AVAILABLE("available"),
    DISABLED("disabled"),
    UNAVAILABLE("unavailable");

    companion object {
        fun fromWire(value: String): AudioCaptureState =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown AudioCaptureState: $value")
    }
}

/**
 * Machine-readable cause behind [CaptureStatusView.audioState] (`capture.audio_cause`), decided by
 * `arb_core::audio_policy` (PDD G8). Only [API_BELOW_MIN] means the device OS is unsupported;
 * wire values unknown to this build map to [UNKNOWN].
 */
enum class AudioCause(val wire: String) {
    NONE("none"),
    USER_DISABLED("user_disabled"),
    LOGS_ONLY("logs_only"),
    API_BELOW_MIN("api_below_min"),
    DEVICE_CAPTURE_FAILED("device_capture_failed"),
    ENCODER_FATAL("encoder_fatal"),
    HANDSHAKE_IO("handshake_io"),
    TUNNEL_CONNECT_FAILED("tunnel_connect_failed"),
    LAUNCH_FAILED_AUDIO_TRUE("launch_failed_audio_true"),
    LAUNCH_FAILED_BOTH("launch_failed_both"),
    RUNTIME_STICKY_DISABLED("runtime_sticky_disabled"),
    UNKNOWN("unknown");

    companion object {
        /** Forward compatible: a cause added by a newer daemon is [UNKNOWN], never a parse error. */
        fun fromWire(value: String): AudioCause = entries.firstOrNull { it.wire == value } ?: UNKNOWN
    }
}

data class CaptureStatusView(
    val active: Boolean,
    val connected: Boolean,
    val serial: String? = null,
    val bootId: String? = null,
    val storagePressureStopped: Boolean,
    val captureMode: CaptureMode = CaptureMode.VIDEO_AND_LOGS,
    val lastVideoError: String? = null,
    val videoFrames: Long,
    val audioFrames: Long,
    val logRecords: Long,
    val tapRecords: Long,
    val discontinuities: Long,
    val staticHoldEvents: Long,
    val ringWriteErrors: Long = 0L,
    val audioCaptureMode: AudioCaptureMode? = null,
    val audioState: AudioCaptureState? = null,
    /** `null` from daemons older than PDD G8 (treated as an unknown runtime failure when unavailable). */
    val audioCause: AudioCause? = null,
    val audioReason: String? = null,
    /** Detected Android API level of the capturing device, once known. */
    val deviceApiLevel: Long? = null,
    val deviceApiWarning: String? = null,
    val gestureCount: Long = 0L,
    val bufferState: String? = null,
    val newestAgeSecs: Double? = null,
) {
    /** Raw event rows. Older daemons publish the same count under tap_records only. */
    val inputEvents: Long get() = tapRecords

    val effectiveAudioState: AudioCaptureState
        get() = audioState ?: AudioCaptureState.UNKNOWN
}

data class RecoverySummaryView(
    val removedStagingDirs: Long = 0,
    val reapedLeases: Long = 0,
    val recoveredJobs: Long = 0,
    val completedPurgingBundles: Long = 0,
    val failedPurgingBundles: Long = 0,
    val failedPurgingBundleIds: List<String> = emptyList(),
    val releasedPinJournals: Long = 0,
    val repinnedJobs: Long = 0,
)

data class CrashAutoSaveStatusView(
    val enabled: Boolean = false,
    val cooldownSecs: Int = 15,
    val detectedCrashes: Long = 0L,
    val triggeredSaves: Long = 0L,
    val suppressedCooldown: Long = 0L,
    val suppressedStoragePressure: Long = 0L,
    val inFlight: Boolean = false,
    val lastCrashProcess: String? = null,
    val lastCrashException: String? = null,
    val lastJobId: String? = null,
    val lastBundleId: String? = null,
    val lastError: String? = null,
    val postRollUntilUtc: String? = null,
)

data class SystemStatusResponse(
    val pid: Long,
    val uptimeMs: Long,
    val capture: CaptureStatusView,
    val ringChunkCount: Long,
    val ringTotalBytes: Long,
    val ringPinnedChunkCount: Long,
    val bufferedSecs: Long? = null,
    val activeViewports: Long,
    val activeSaveJobs: Long,
    val recovery: RecoverySummaryView,
    val crashAutosave: CrashAutoSaveStatusView = CrashAutoSaveStatusView(),
    val configWarning: String? = null,
    /**
     * Always-on background capture armed state (`capture_enabled`). Older `arbd` builds omit it,
     * which reads as `false` (not armed).
     */
    val captureEnabled: Boolean = false,
    val configuredDeviceSerial: String? = null,
    val serialMismatch: Boolean = false,
    val failedSaveJobs: Long = 0,
    val oldestFailedJobId: String? = null,
    /** Whole seconds of ring media held by save pins. Older `arbd` builds omit it (`0`). */
    val ringPinnedSecs: Long = 0,
    /** Whole seconds of ring media not held by any pin. Older `arbd` builds omit it (`0`). */
    val ringUnpinnedSecs: Long = 0,
    /**
     * Save pins fill the ring time window, so newly recorded unpinned history is evicted at the
     * next write. Older `arbd` builds omit it, which reads as `false`.
     */
    val ringPinPressure: Boolean = false,
)

data class ShutdownResponse(
    val ok: Boolean,
)

// ---------------- Persisted Config (T-1) ----------------

enum class IdeDefaultSaveAction(val wire: String) {
    SAVE_AND_OPEN("save_and_open"),
    SAVE_ONLY("save_only");

    companion object {
        fun fromWire(value: String): IdeDefaultSaveAction =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown IdeDefaultSaveAction: $value")
    }
}

data class ArbConfig(
    val configVersion: Int = 1,
    val saveWindowSecs: Int = DEFAULT_SAVE_WINDOW_SECS,
    val ringBudgetBytes: Long = DEFAULT_RING_BUDGET_BYTES,
    val minFreeDiskBytes: Long = DEFAULT_MIN_FREE_DISK_BYTES,
    val videoMaxSize: Int = DEFAULT_VIDEO_MAX_SIZE,
    val videoMaxFps: Int = DEFAULT_VIDEO_MAX_FPS,
    val audioEnabled: Boolean = true,
    val audioCaptureMode: AudioCaptureMode = AudioCaptureMode.PLAYBACK_DUP,
    val captureMode: CaptureMode = CaptureMode.VIDEO_AND_LOGS,
    val deviceSerial: String? = null,
    val crashAutosaveEnabled: Boolean = true,
    val crashAutosaveCooldownSecs: Int = DEFAULT_CRASH_AUTOSAVE_COOLDOWN_SECS,
    val outputDirOverride: String? = null,
    val screenshotDirOverride: String? = null,
    val ideDefaultSaveAction: IdeDefaultSaveAction = IdeDefaultSaveAction.SAVE_AND_OPEN,
    /** Always-on background capture (`capture_enabled`): `arbd` auto-attaches and records while on. */
    val captureEnabled: Boolean = false,
    val failedJobRescueAfterSecs: Long = 900,
    val maxPinnedRingFraction: Double = 0.5,
    val crashAutosavePostRollMs: Long = DEFAULT_CRASH_AUTOSAVE_POST_ROLL_MS,
) {
    companion object {
        const val DEFAULT_SAVE_WINDOW_SECS: Int = 300
        const val MIN_SAVE_WINDOW_SECS: Int = 5
        const val MAX_SAVE_WINDOW_SECS: Int = 600
        const val DEFAULT_RING_BUDGET_BYTES: Long = 1_610_612_736L
        const val MIN_RING_BUDGET_BYTES: Long = 16L * 1024L * 1024L
        const val MAX_RING_BUDGET_BYTES: Long = 64L * 1024L * 1024L * 1024L
        const val DEFAULT_MIN_FREE_DISK_BYTES: Long = 3_221_225_472L
        const val MIN_FREE_DISK_FLOOR_BYTES: Long = 64L * 1024L * 1024L
        const val MAX_FREE_DISK_FLOOR_BYTES: Long = 1_024L * 1024L * 1024L * 1024L
        const val DEFAULT_VIDEO_MAX_SIZE: Int = 1_920
        const val MIN_VIDEO_MAX_SIZE: Int = 256
        const val MAX_VIDEO_MAX_SIZE: Int = 4_096
        const val DEFAULT_VIDEO_MAX_FPS: Int = 30
        const val MIN_VIDEO_MAX_FPS: Int = 1
        const val MAX_VIDEO_MAX_FPS: Int = 120
        const val DEFAULT_CRASH_AUTOSAVE_POST_ROLL_MS: Long = 4_000
        const val MAX_CRASH_AUTOSAVE_POST_ROLL_MS: Long = 10_000
        const val DEFAULT_CRASH_AUTOSAVE_COOLDOWN_SECS: Int = 15
        const val MIN_CRASH_AUTOSAVE_COOLDOWN_SECS: Int = 1
        const val MAX_CRASH_AUTOSAVE_COOLDOWN_SECS: Int = 3_600
    }
}

data class ConfigResponse(
    val config: ArbConfig,
    val configPath: String,
)

sealed class OutputDirPatch {
    data object Unchanged : OutputDirPatch()
    data object Clear : OutputDirPatch()
    data class Set(val path: String) : OutputDirPatch()
}

sealed class StringPatch {
    data object Unchanged : StringPatch()
    data object Clear : StringPatch()
    data class Set(val value: String) : StringPatch()
}

data class ArbConfigPatch(
    val saveWindowSecs: Int? = null,
    val ringBudgetBytes: Long? = null,
    val minFreeDiskBytes: Long? = null,
    val videoMaxSize: Int? = null,
    val videoMaxFps: Int? = null,
    val audioCaptureMode: AudioCaptureMode? = null,
    val audioEnabled: Boolean? = null,
    val captureMode: CaptureMode? = null,
    val deviceSerial: StringPatch = StringPatch.Unchanged,
    val crashAutosaveEnabled: Boolean? = null,
    val crashAutosaveCooldownSecs: Int? = null,
    val outputDirOverride: OutputDirPatch = OutputDirPatch.Unchanged,
    val screenshotDirOverride: OutputDirPatch = OutputDirPatch.Unchanged,
    val ideDefaultSaveAction: IdeDefaultSaveAction? = null,
    /** `capture_enabled` toggle; `null` leaves the persisted value unchanged. */
    val captureEnabled: Boolean? = null,
    val failedJobRescueAfterSecs: Long? = null,
    val maxPinnedRingFraction: Double? = null,
    val crashAutosavePostRollMs: Long? = null,
)

// ---------------- Device & Capture ----------------

sealed class AdbDeviceState {
    data object Device : AdbDeviceState()
    data object Offline : AdbDeviceState()
    data object Unauthorized : AdbDeviceState()
    data object Recovery : AdbDeviceState()
    data object Bootloader : AdbDeviceState()
    data class Unknown(val value: String) : AdbDeviceState()

    val wireName: String
        get() = when (this) {
            Device -> "device"
            Offline -> "offline"
            Unauthorized -> "unauthorized"
            Recovery -> "recovery"
            Bootloader -> "bootloader"
            is Unknown -> value
        }
}

data class AdbDeviceInfo(
    val serial: String,
    val state: AdbDeviceState,
    val product: String? = null,
    val model: String? = null,
    val device: String? = null,
    val transportId: String? = null,
)

data class DeviceListResponse(
    val devices: List<AdbDeviceInfo>,
)

data class CaptureStartParams(
    val serial: String? = null,
    val captureMode: CaptureMode? = null,
    val companionJar: String? = null,
    val scrcpyJar: String? = null,
    val maxSize: Int? = null,
    val maxFps: Int? = null,
    val videoBitRate: Int? = null,
    val audioEnabled: Boolean? = null,
    val logcatEnabled: Boolean? = null,
    val inputEnabled: Boolean? = null,
    val heartbeatMs: Int? = null,
    val waitConnected: Boolean? = null,
    val waitTimeoutMs: Long? = null,
)

data class CaptureConfigChanges(
    val captureEnabled: List<Boolean>? = null,
    val deviceSerial: List<String?>? = null,
)

data class CaptureStartResponse(
    val serial: String,
    val started: Boolean,
    val captureMode: CaptureMode = CaptureMode.VIDEO_AND_LOGS,
    val connected: Boolean? = null,
    val waitTimedOut: Boolean? = null,
    val audioState: AudioCaptureState? = null,
    val audioCause: AudioCause? = null,
    val configChanged: CaptureConfigChanges? = null,
    val serialSource: String? = null,
    /** `true` when the same device was already recording and the session was kept (CI-08). */
    val alreadyActive: Boolean? = null,
    /** Machine-readable notices such as `waiting_for_device` (CI-03 / CI-04). */
    val warnings: List<WarningDetail>? = null,
)

data class CaptureStopResponse(
    val stopped: Boolean,
    val capture: CaptureStatusView,
    val configChanged: CaptureConfigChanges? = null,
)

// ---------------- Save Jobs ----------------

enum class SaveJobState(val wire: String) {
    PINNED("pinned"),
    DRAINING("draining"),
    MATERIALIZING("materializing"),
    FAILED_RETRYABLE("failed_retryable"),
    COMPLETED("completed"),
    DISCARDED("discarded");

    companion object {
        fun fromWire(value: String): SaveJobState =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown SaveJobState: $value")
    }
}

data class SelectionPolicy(
    val unanchoredIngestMarginNs: Long = 2_000_000_000L,
    val maxUnanchoredRecords: Int = 50_000,
    val maxUnanchoredBytes: Int = 16 * 1024 * 1024,
    val drainTimeoutMs: Long = 500L,
)

enum class SaveMode(val wire: String) {
    FULL("full"),
    LOGS_ONLY("logs_only");

    companion object {
        fun fromWire(value: String): SaveMode =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown SaveMode: $value")
    }
}

enum class SaveTriggerKind(val wire: String) {
    MANUAL("manual"),
    CRASH_AUTO_SAVE("crash_auto_save");

    companion object {
        fun fromWire(value: String): SaveTriggerKind =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown SaveTriggerKind: $value")
    }
}

enum class BundleKind(val wire: String) {
    FULL("full"),
    LOGS_ONLY("logs_only");

    companion object {
        fun fromWire(value: String): BundleKind =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown BundleKind: $value")
    }
}

data class SaveTriggerParams(
    val durationSec: Long? = null,
    val destDir: String? = null,
    val drainTimeoutMs: Long? = null,
    val selectionPolicy: SelectionPolicy? = null,
    val mode: SaveMode = SaveMode.FULL,
)

data class SaveLogsParams(
    val windowSecs: Long? = null,
    val destDir: String? = null,
    val drainTimeoutMs: Long? = null,
    val selectionPolicy: SelectionPolicy? = null,
    val note: String? = null,
)

data class SaveScreenshotParams(
    val serial: String? = null,
    val outputPath: String? = null,
    val outputDir: String? = null,
    val overwrite: Boolean = false,
)

data class ScreenshotResult(
    val path: String,
    val width: Int,
    val height: Int,
    val sha256: String,
    val capturedAtUnixMs: Long,
    val serial: String,
)

data class SaveJobView(
    val jobId: String,
    val state: SaveJobState,
    val trigger: SaveTriggerKind = SaveTriggerKind.MANUAL,
    val destinationPath: String,
    val pinnedChunkIds: List<String>,
    val lastError: String? = null,
    val createdAtUtc: String,
    val updatedAtUtc: String,
    val failureClass: String? = null,
    val recommendedAction: String? = null,
    val rescueEligibleAtUtc: String? = null,
    val rescueAttempted: Boolean = false,
)

data class UnanchoredSummary(
    val includedCount: Long,
    val truncatedCount: Long,
)

data class SaveOutcomeResponse(
    val job: SaveJobView,
    private val bundleId: String? = null,
    val bundlePath: String? = null,
    val tailMayBeIncomplete: Boolean,
    val unanchoredSummary: UnanchoredSummary? = null,
    val warning: String? = null,
    val requestedDurationSecs: Long? = null,
    val actualVideoDurationMs: Long? = null,
    val actualLogDurationMs: Long? = null,
    val videoFrameCount: Long? = null,
    val logCount: Long? = null,
    val unanchoredLogCount: Long? = null,
    val truncatedUnanchoredCount: Long? = null,
    val discontinuityCount: Long? = null,
    val windowShortfall: Boolean? = null,
    val warnings: List<String>? = null,
    val warningCodes: List<String>? = null,
    val logcatCompleteness: LogcatEvidence? = null,
    val videoShortfall: Boolean? = null,
    val logShortfall: Boolean? = null,
    val note: String? = null,
    /** Canonical warnings; `warningCodes` and `warnings` are its projection (same order, same length). */
    val warningDetails: List<WarningDetail>? = null,
    /** Window milliseconds covered by a running logcat stream; `logShortfall` is judged by it. */
    val logCoverageMs: Long? = null,
    /** Window milliseconds covered by a live video stream, static screens included. */
    val videoCoverageMs: Long? = null,
    /** The first frame was carried in from before the window because coverage proved it on screen. */
    val carriedInFrame: Boolean? = null,
    /** Milliseconds shown by held frames at the window edges (information, not a warning). */
    val staticHoldMs: Long? = null,
    /** Informational codes that are not warnings, e.g. `video_static_hold`. */
    val infoCodes: List<String>? = null,
    val postRollMs: Long = 0,
    val actualPostRollMs: Long = 0,
    val postRollTruncated: Boolean = false,
    /** `managed` or `unmanaged` (absent from older daemons). The notice keys on `infoCodes`, not on this. */
    val storageScope: String? = null,
) {
    /**
     * The saved bundle, or `null` when the save did not complete. Same rule as `arb-cli`
     * `save_outcome_failed` (CLI exit 3 / MCP `isError`): no `bundle_id` or `failed_retryable`.
     */
    val savedBundleId: String?
        get() = bundleId?.takeIf { job.state != SaveJobState.FAILED_RETRYABLE }

    val destinationInfo: String?
        get() = infoNotice(SaveInfoCodes.CREATED_DEST_DIR)

    /** GC never deletes a bundle saved outside the managed library; says how to unregister it. */
    val unmanagedInfo: String?
        get() = infoNotice(SaveInfoCodes.NOT_GC_MANAGED)

    /** IDE text of every distinct info code in daemon order (`info_code_rows`; unknown codes show nothing). */
    val infoNotices: List<String>
        get() = infoCodes.orEmpty().distinct().mapNotNull(::infoNotice)

    val notificationDetails: String?
        get() = (listOfNotNull(notificationWarning) + infoNotices).joinToString(" ").ifBlank { null }

    private fun infoNotice(code: String): String? =
        if (code in infoCodes.orEmpty()) SaveInfoCodes.ideText(code, savedBundleId) else null

    val notificationWarning: String?
        get() = (listOfNotNull(warning) + warnings.orEmpty())
            .filter(String::isNotBlank)
            .distinct()
            .joinToString("、")
            .ifBlank { null }
}

/**
 * IDE text for the `info_codes` of a save outcome. Mirrors `info_code_rows` of
 * `docs/specs/ui-feedback-contract-table.json` (`PddContractTablesTest` checks every row); a code
 * without an entry is intentionally not shown in the IDE.
 */
object SaveInfoCodes {
    const val CREATED_DEST_DIR: String = "created_dest_dir"
    const val NOT_GC_MANAGED: String = "not_gc_managed"
    const val VIDEO_STATIC_HOLD: String = "video_static_hold"

    /** `<id>` is replaced by the saved bundle ID. */
    val ide: Map<String, String> = mapOf(
        CREATED_DEST_DIR to "保存先ディレクトリを新規作成しました。",
        NOT_GC_MANAGED to "管理外の保存先に保存したため、このバンドルは GC で自動削除されません。" +
            "不要になったら arb-cli bundles forget <id> でカタログから登録を解除できます（ファイルは残ります）。",
    )

    /** A text that names `<id>` is skipped without a bundle: nothing was saved, so there is nothing to unregister. */
    fun ideText(code: String, bundleId: String?): String? =
        ide[code]?.let { text ->
            if (ID_PLACEHOLDER in text) bundleId?.let { text.replace(ID_PLACEHOLDER, it) } else text
        }

    private const val ID_PLACEHOLDER: String = "<id>"
}

data class WarningDetail(
    val code: String,
    val message: String,
    val details: JsonObject? = null,
)

data class LogcatEvidence(
    val status: LogCompleteness? = null,
    val overflowEvents: Long = 0,
    val droppedCount: Long? = null,
    val unanchoredCount: Long = 0,
    val unanchoredTruncatedCount: Long = 0,
)

data class SaveListJobsResponse(
    val jobs: List<SaveJobView>,
)

// ---------------- Bundles & Leases ----------------

enum class CatalogFormatVersion(val wire: String) {
    V2("v2"),
    LEGACY_RO("legacy_ro");

    companion object {
        fun fromWire(value: String): CatalogFormatVersion =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown CatalogFormatVersion: $value")
    }
}

enum class BundleLifecycleState(val wire: String) {
    ACTIVE("active"),
    TRASHED("trashed"),
    PURGING("purging");

    companion object {
        fun fromWire(value: String): BundleLifecycleState =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown BundleLifecycleState: $value")
    }
}

enum class BundleFormat(val wire: String) {
    V2("v2"),
    LEGACY_SCHEMA4("legacy_schema4"),
    LEGACY_SCHEMA3("legacy_schema3");

    companion object {
        fun fromWire(value: String): BundleFormat =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown BundleFormat: $value")
    }
}

enum class LeaseHolderKind(val wire: String) {
    IDE_VIEWER("ide_viewer"),
    EXPORT_JOB("export_job"),
    CLI("cli");

    companion object {
        fun fromWire(value: String): LeaseHolderKind =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown LeaseHolderKind: $value")
    }
}

enum class BundleDiskState(val wire: String) {
    PRESENT("present"),
    MISSING("missing"),
    STORAGE_UNAVAILABLE("storage_unavailable");

    companion object {
        fun fromWire(value: String): BundleDiskState =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown BundleDiskState: $value")
    }
}

data class BundleEntryView(
    val bundleId: String,
    val path: String,
    val formatVersion: CatalogFormatVersion,
    val state: BundleLifecycleState,
    val trashedAtUtc: String? = null,
    val parentBundleId: String? = null,
    val createdAtUtc: String,
    val activeLeases: Int,
    val diskState: BundleDiskState = BundleDiskState.PRESENT,
    val createdUtc: String? = null,
    val bundleKind: String? = null,
    val durationMs: Long? = null,
    val frameCount: Long? = null,
    val hasVideo: Boolean? = null,
    val hasAudio: Boolean? = null,
    val logCount: Long? = null,
    val crashMarkerCount: Long? = null,
    val memo: String? = null,
)

data class BundleListResponse(
    val bundles: List<BundleEntryView>,
)

data class BundleOpenResponse(
    val bundleId: String,
    val path: String,
    val format: BundleFormat,
    val isLegacy: Boolean,
    val leaseId: String,
    val summary: TimelineSummaryResponse,
)

data class LeaseRenewResponse(
    val renewed: Boolean,
    val leaseId: String,
)

data class LeaseCloseResponse(
    val released: Boolean,
    val leaseId: String,
)

data class BundleGcFailure(
    val bundleId: String,
    val error: String,
)

data class BundleGcResponse(
    val purgedBundleIds: List<String>,
    val skippedLeasedBundleIds: List<String>,
    val skippedActiveJobBundleIds: List<String>,
    val skippedUnmanagedOrLegacyBundleIds: List<String>,
    val skippedInGraceBundleIds: List<String>,
    val failed: List<BundleGcFailure> = emptyList(),
    val reapedLeaseIds: List<String> = emptyList(),
    val dryRun: Boolean = false,
    val preview: GcPreview? = null,
    val counts: Map<String, Int>? = null,
    val hint: String? = null,
)

data class GcPreview(
    val candidateBundleIds: List<String>,
    val missingBundleIds: List<String>,
    val legacyBundleIds: List<String>,
    val unmanagedBundleIds: List<String>,
    val expiredLeaseIds: List<String>,
    val estimatedReclaimBytes: Long,
)

data class BundleForgetResponse(
    val forgottenBundleIds: List<String>,
    val skippedPresentBundleIds: List<String>,
    val skippedStorageUnavailableBundleIds: List<String>,
    val skippedLeasedBundleIds: List<String>,
    val skippedActiveJobBundleIds: List<String>,
    val reapedLeaseIds: List<String> = emptyList(),
)

// ---------------- Timeline & Provenance ----------------

enum class QueryBucket(val wire: String) {
    MAIN("main"),
    UNANCHORED("unanchored"),
    ALL("all");

    companion object {
        fun fromWire(value: String): QueryBucket =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown QueryBucket: $value")
    }
}

enum class RecordBucket(val wire: String) {
    MAIN("main"),
    UNANCHORED("unanchored");

    companion object {
        fun fromWire(value: String): RecordBucket =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown RecordBucket: $value")
    }
}

enum class StreamKind(val wire: String) {
    VIDEO("video"),
    AUDIO("audio"),
    LOGCAT("logcat"),
    INPUT("input");

    companion object {
        fun fromWire(value: String): StreamKind =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown StreamKind: $value")
    }
}

enum class StreamStatus(val wire: String) {
    PRESENT("present"),
    PARTIAL("partial"),
    ABSENT("absent"),
    EXCLUDED("excluded");

    companion object {
        fun fromWire(value: String): StreamStatus =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown StreamStatus: $value")
    }
}

enum class TimestampSemantics(val wire: String) {
    VIDEO_ENCODER_INPUT_ESTIMATE("video_encoder_input_estimate"),
    AUDIO_CAPTURE_PTS_UNCALIBRATED("audio_capture_pts_uncalibrated"),
    INPUT_EVENT_TIME("input_event_time"),
    LOGCAT_HEADER_WALL("logcat_header_wall"),
    LOGCAT_DEVICE_READ_BOOTTIME("logcat_device_read_boottime"),
    PC_INGEST_ONLY("pc_ingest_only");

    companion object {
        fun fromWire(value: String): TimestampSemantics =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown TimestampSemantics: $value")
    }
}

enum class AvOffsetStatus(val wire: String) {
    UNCALIBRATED("uncalibrated"),
    CALIBRATED("calibrated"),
    USER_OVERRIDDEN("user_overridden");

    companion object {
        fun fromWire(value: String): AvOffsetStatus =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown AvOffsetStatus: $value")
    }
}

enum class LogCompleteness(val wire: String) {
    VERIFIED_NO_OVERFLOW("verified_no_overflow"),
    OVERFLOW_DETECTED("overflow_detected"),
    UNVERIFIED("unverified");

    companion object {
        fun fromWire(value: String): LogCompleteness =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown LogCompleteness: $value")
    }
}

enum class DiscontinuityKind(val wire: String) {
    DEVICE_REBOOT("device_reboot"),
    DEVICE_SLEEP("device_sleep"),
    DEVICE_WALL_JUMP("device_wall_jump"),
    PC_SLEEP("pc_sleep"),
    CONNECTION_LOST("connection_lost"),
    STREAM_GAP("stream_gap"),
    STORAGE_PRESSURE_STOP("storage_pressure_stop"),
    CLOCK_SYNC_STALE("clock_sync_stale"),
    STATIC_HOLD("static_hold");

    companion object {
        fun fromWire(value: String): DiscontinuityKind =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown DiscontinuityKind: $value")
    }
}

enum class UncertaintyReason(val wire: String) {
    NO_CLOCK_ANCHOR("no_clock_anchor"),
    CROSS_BOOT_BOUNDARY("cross_boot_boundary"),
    DEVICE_SLEEP_SPANNED("device_sleep_spanned"),
    DEVICE_WALL_JUMP_SPANNED("device_wall_jump_spanned"),
    CLOCK_SYNC_STALE("clock_sync_stale"),
    PC_INGEST_ONLY("pc_ingest_only"),
    PARTIAL_WINDOW_OVERLAP("partial_window_overlap"),
    LEGACY_SENTINEL_UNKNOWN("legacy_sentinel_unknown"),
    UNBRACKETED_MONOTONIC_EXTRAPOLATION("unbracketed_monotonic_extrapolation");

    companion object {
        fun fromWire(value: String): UncertaintyReason =
            entries.firstOrNull { it.wire == value }
                ?: throw IllegalArgumentException("Unknown UncertaintyReason: $value")
    }
}

sealed class Provenance {
    data object Original : Provenance()
    data class Trimmed(
        val parentBundleId: String,
        val inFrameIndex: Long,
        val outFrameIndex: Long,
    ) : Provenance()
}

sealed class TimeAlignment {
    data class Anchored(
        val bootId: String,
        val boottimeNs: Long,
        val halfWidthNs: Long,
        val semantics: TimestampSemantics,
    ) : TimeAlignment()

    data class Bounded(
        val bootId: String,
        val minBoottimeNs: Long,
        val maxBoottimeNs: Long,
        val reason: UncertaintyReason,
    ) : TimeAlignment()

    data class Unanchored(
        val pcIngestContNs: Long,
        val reason: UncertaintyReason,
    ) : TimeAlignment()
}

data class DeviceInfo(
    val serial: String,
    val model: String,
    val apiLevel: Int,
    val isEmulator: Boolean,
)

data class EpochSpan(
    val bootId: String,
    val startBoottimeNs: Long,
    val endBoottimeNs: Long,
)

data class EpochFrameRange(
    val epochIndex: Int,
    val bootId: String,
    val startFrameIndex: Long,
    val endFrameIndex: Long,
    val startBoottimeNs: Long,
    val endBoottimeNs: Long,
)

data class VideoStreamMeta(
    val status: StreamStatus,
    val frameCount: Long,
    val tailMayBeIncomplete: Boolean,
    val semantics: TimestampSemantics,
    val displayWidth: Int? = null,
    val displayHeight: Int? = null,
)

data class AudioStreamMeta(
    val status: StreamStatus,
    val avOffsetStatus: AvOffsetStatus,
    val avOffsetMs: Long,
    val tailMayBeIncomplete: Boolean = false,
)

data class LogcatStreamMeta(
    val status: StreamStatus,
    val completeness: LogCompleteness,
    val overflowEvents: Long,
    val tailMayBeIncomplete: Boolean = false,
    val droppedCount: Long? = null,
)

data class InputStreamMeta(
    val status: StreamStatus,
    val tailMayBeIncomplete: Boolean = false,
)

data class StreamsSummary(
    val video: VideoStreamMeta? = null,
    val audio: AudioStreamMeta? = null,
    val logcat: LogcatStreamMeta? = null,
    val input: InputStreamMeta? = null,
)

data class AppLogSummary(
    val packageName: String,
    val relativePath: String,
    val lineCount: Long,
    val crashCount: Long,
    val sha256: String,
)

data class TimelineSummaryResponse(
    val bundleId: String,
    val path: String,
    val format: BundleFormat,
    val bundleKind: BundleKind = BundleKind.FULL,
    val isLegacy: Boolean,
    val createdAtUtc: String? = null,
    val provenance: Provenance,
    val device: DeviceInfo? = null,
    val streams: StreamsSummary,
    val unanchoredSummary: UnanchoredSummary,
    val epochs: List<EpochSpan>,
    val epochFrameRanges: List<EpochFrameRange> = emptyList(),
    val frameCount: Int,
    val keyframeCount: Int,
    val logMainCount: Int,
    val logUnanchoredCount: Int,
    val tapMainCount: Int,
    val tapUnanchoredCount: Int,
    val discontinuityCount: Int,
    val videoPath: String? = null,
    val audioPath: String? = null,
    val appLogs: List<AppLogSummary> = emptyList(),
)

data class LogRecord(
    val seq: Long,
    val bootId: String? = null,
    val headerEpochNs: Long? = null,
    val deviceReadBoottimeNs: Long? = null,
    val pcIngestContNs: Long,
    val alignment: TimeAlignment,
    val bucket: RecordBucket,
    val level: String? = null,
    val tag: String? = null,
    val pid: Int? = null,
    val tid: Int? = null,
    val uid: Long? = null,
    val packageName: String? = null,
    val message: String,
    val timestampUtc: String? = null,
    val offsetMs: Long? = null,
    val frameIndex: Long? = null,
)

data class TimelineLogsResponse(
    val logs: List<LogRecord>,
    val totalMatched: Long? = null,
    val returnedCount: Int? = null,
    val hasMore: Boolean = false,
    val nextCursor: String? = null,
    val unanchoredCount: Long = 0,
    val warnings: List<WarningDetail>? = null,
)

/**
 * `Tap` vs `Swipe` gesture classification (T-6H item 2).
 *
 * Mirrors Rust `arb_core::gesture::GestureKind`: missing/unknown wire values deserialize as
 * [TAP] so bundles saved before this feature (and any future unknown variant) degrade cleanly.
 */
enum class GestureKind(val wire: String) {
    TAP("tap"),
    SWIPE("swipe");

    companion object {
        fun fromWire(value: String): GestureKind =
            entries.firstOrNull { it.wire == value } ?: TAP
    }
}

/** One sample of a decimated `Swipe` trajectory. Mirrors Rust `arb_core::gesture::TouchPoint`. */
data class TouchPoint(
    val x: Double,
    val y: Double,
    val tOffsetNs: Long,
)

data class TapRecord(
    val seq: Long,
    val bootId: String? = null,
    val eventMonoNs: Long? = null,
    val pcIngestContNs: Long,
    val alignment: TimeAlignment,
    val bucket: RecordBucket,
    val action: String,
    val x: Double? = null,
    val y: Double? = null,
    val pointerId: Int? = null,
    /** `Tap` for bundles saved before T-6H item 2. */
    val gestureKind: GestureKind = GestureKind.TAP,
    /** End point of a `Swipe`; `null` for `Tap` or legacy data. */
    val endX: Double? = null,
    val endY: Double? = null,
    val endTOffsetNs: Long? = null,
    /** Decimated `Swipe` trajectory; always empty for `Tap`. */
    val path: List<TouchPoint> = emptyList(),
)

data class TimelineTapsResponse(
    val taps: List<TapRecord>,
)

data class DiscontinuityEvent(
    val kind: DiscontinuityKind,
    val stream: StreamKind? = null,
    val bootId: String? = null,
    val startBoottimeNs: Long? = null,
    val endBoottimeNs: Long? = null,
    val pcContStartNs: Long,
    val pcContEndNs: Long? = null,
    val deltaNs: Long? = null,
    val detail: String? = null,
)

data class TimelineDiscontinuitiesResponse(
    val discontinuities: List<DiscontinuityEvent>,
)

data class CrashMarker(
    val boottimeNs: Long? = null,
    val frameIndexHint: Long? = null,
    val processName: String,
    val packageName: String,
    val pid: Int? = null,
    val exceptionClass: String,
    val message: String,
    val sourceLogSeq: Long,
)

data class TimelineCrashesResponse(
    val crashes: List<CrashMarker> = emptyList(),
)

data class ScreenSpan(
    val startNs: Long,
    val endNs: Long,
    val startFrameIndex: Long? = null,
    val endFrameIndex: Long? = null,
    val packageName: String,
    val activityName: String,
    val shortName: String,
)

data class TimelineScreensResponse(
    val screens: List<ScreenSpan> = emptyList(),
)

// ---------------- Edit Session ----------------

data class EditSessionView(
    val sessionId: String,
    val bundleId: String,
    val inFrameIndex: Long? = null,
    val outFrameIndex: Long? = null,
    val playheadFrameIndex: Long? = null,
    val avOffsetOverrideMs: Long? = null,
    val updatedAtUtc: String,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
)

data class EditSessionEnvelope(
    val session: EditSessionView? = null,
)

data class EditUpdateSessionParams(
    val sessionId: String,
    val bundleId: String,
    val inFrameIndex: Long? = null,
    val outFrameIndex: Long? = null,
    val playheadFrameIndex: Long? = null,
    val avOffsetOverrideMs: Long? = null,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
)

// ---------------- Export (Trim & PNG) ----------------

data class ExportTrimParams(
    val bundleIdOrPath: String,
    val inFrameIndex: Long? = null,
    val outFrameIndex: Long? = null,
    val destDir: String? = null,
    val holderPid: Long? = null,
    val burnTaps: Boolean = false,
    val includeShareMp4: Boolean = false,
    val trashOriginal: Boolean = false,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
)

data class TrimReport(
    val inFrameIndex: Long,
    val outFrameIndex: Long,
    val outputFrameCount: Long,
    val headDecodedFrames: Long,
    val reencodedFrames: Long,
    val streamCopiedFrames: Long,
    val backendName: String,
    val edtsBoxCount: Int,
    val elstBoxCount: Int,
)

data class ExportTrimResponse(
    val bundleId: String,
    val bundlePath: String,
    val trimReport: TrimReport,
    val unanchoredSummary: UnanchoredSummary,
    val mainLogCount: Int,
    val unanchoredLogCount: Int,
    val mainTapCount: Int,
    val unanchoredTapCount: Int,
    val shareMp4Path: String? = null,
    val appLogsCount: Int = 0,
    val originalTrashed: Boolean = false,
    val burnTapsApplied: Boolean = false,
    val warning: String? = null,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
    val warnings: List<WarningDetail>? = null,
    val burnedTapCount: Int? = null,
    val burnedPhysicalTapCount: Int? = null,
    val burnedInjectedTapCount: Int? = null,
)

// T-2B RPC models (export.share_mp4 & media.decode_audio_pcm)
data class ExportShareMp4Params(
    val bundleIdOrPath: String,
    val inFrameIndex: Long? = null,
    val outFrameIndex: Long? = null,
    val outputPath: String? = null,
    val burnTaps: Boolean = false,
    val trashOriginal: Boolean = false,
    val destDir: String? = null,
    val holderPid: Long? = null,
    val keepBundle: Boolean = false,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
)

data class ExportShareMp4Response(
    val shareMp4Path: String,
    val trimmedBundleId: String? = null,
    val trimmedBundlePath: String? = null,
    val audioIncluded: Boolean = false,
    val videoFrameCount: Long = 0L,
    val edtsBoxCount: Int = 0,
    val elstBoxCount: Int = 0,
    val outputBytes: Long = 0L,
    val originalTrashed: Boolean = false,
    val warning: String? = null,
    val inTimeNs: Long? = null,
    val outTimeNs: Long? = null,
    val warnings: List<WarningDetail>? = null,
    val burnedTapCount: Int? = null,
    val burnedPhysicalTapCount: Int? = null,
    val burnedInjectedTapCount: Int? = null,
)

data class MediaDecodeAudioPcmParams(
    val bundleIdOrPath: String,
    val outputPath: String? = null,
)

data class MediaDecodeAudioPcmResponse(
    val available: Boolean = false,
    val wavPath: String? = null,
    val sampleRateHz: Int = 0,
    val channels: Int = 0,
    val durationNs: Long = 0L,
    val avOffsetMs: Long = 0L,
    val audioLeadInOffsetNs: Long = 0L,
    val cached: Boolean = false,
)

data class ExportPngParams(
    val bundleIdOrPath: String,
    val frameIndex: Long,
    val outputPath: String? = null,
    val outputDir: String? = null,
)

data class PngExportReport(
    val frameIndex: Long,
    val width: Int,
    val height: Int,
    val backendName: String,
    val outputBytes: Long,
)

data class ExportPngResponse(
    val outputPath: String,
    val report: PngExportReport,
)

// ---------------- Media / SHM Viewport ----------------

data class MediaOpenViewportResponse(
    val viewportId: String,
    val bundleId: String,
    val shmPath: String,
    val width: Int,
    val height: Int,
    val stride: Int,
    val pixelFormat: String,
    val slotCapacity: Int,
    val frameCount: Long,
    val keyframeCount: Int,
    /**
     * Real per-frame presentation timestamps (`frame_pts_ns`, nanoseconds, index = frame index) for
     * variable-frame-rate playback. Empty when talking to an older `arbd` that does not send them;
     * callers then fall back to an average-FPS timeline.
     */
    val framePtsNs: List<Long> = emptyList(),
    val lastFrameDurationNs: Long? = null,
    val timelineDurationNs: Long? = null,
)

data class FilmstripEntryMeta(
    val frameIndex: Long,
    val ptsNs: Long,
    val width: Int,
    val height: Int,
)

data class MediaFilmstripResponse(
    val origin: String,
    val cachePath: String,
    val count: Int,
    val elapsedMs: Long,
    val entries: List<FilmstripEntryMeta>,
)

data class MediaScrubResponse(
    val generation: Long,
    val requestedFrameIndex: Long,
    val displayedFrameIndex: Long,
    val isApproximate: Boolean,
    val width: Int,
    val height: Int,
    val elapsedMs: Long,
)

data class MediaSeekFrameResponse(
    val generation: Long,
    val frameIndex: Long,
    val isApproximate: Boolean,
    val width: Int,
    val height: Int,
    val cacheHits: Long,
    val cacheMisses: Long,
    val elapsedMs: Long,
)

data class MediaCloseViewportResponse(
    val closed: Boolean,
    val viewportId: String,
)
