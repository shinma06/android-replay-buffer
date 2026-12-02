package io.github.shinma06.arb.model

import com.google.gson.FieldNamingPolicy
import com.google.gson.Gson
import com.google.gson.GsonBuilder
import com.google.gson.JsonDeserializationContext
import com.google.gson.JsonDeserializer
import com.google.gson.JsonElement
import com.google.gson.JsonNull
import com.google.gson.JsonObject
import com.google.gson.JsonParseException
import com.google.gson.JsonPrimitive
import com.google.gson.JsonSerializationContext
import com.google.gson.JsonSerializer
import com.google.gson.reflect.TypeToken
import java.lang.reflect.Type

/**
 * Configures Gson to match Rust `arbd` (`serde` + `serde_json`) wire representation bit-for-bit.
 */
object ProtocolJson {
    val gson: Gson = GsonBuilder()
        .setFieldNamingPolicy(FieldNamingPolicy.LOWER_CASE_WITH_UNDERSCORES)
        .disableHtmlEscaping()
        .registerWireEnum(IdeDefaultSaveAction::class.java, IdeDefaultSaveAction::wire, IdeDefaultSaveAction::fromWire)
        .registerWireEnum(AudioCaptureMode::class.java, AudioCaptureMode::wire, AudioCaptureMode::fromWire)
        .registerWireEnum(CaptureMode::class.java, CaptureMode::wire, CaptureMode::fromWire)
        .registerWireEnum(AudioCaptureState::class.java, AudioCaptureState::wire, AudioCaptureState::fromWire)
        .registerWireEnum(AudioCause::class.java, AudioCause::wire, AudioCause::fromWire)
        .registerWireEnum(SaveMode::class.java, SaveMode::wire, SaveMode::fromWire)
        .registerWireEnum(SaveTriggerKind::class.java, SaveTriggerKind::wire, SaveTriggerKind::fromWire)
        .registerWireEnum(BundleKind::class.java, BundleKind::wire, BundleKind::fromWire)
        .registerWireEnum(SaveJobState::class.java, SaveJobState::wire, SaveJobState::fromWire)
        .registerWireEnum(CatalogFormatVersion::class.java, CatalogFormatVersion::wire, CatalogFormatVersion::fromWire)
        .registerWireEnum(BundleLifecycleState::class.java, BundleLifecycleState::wire, BundleLifecycleState::fromWire)
        .registerWireEnum(BundleDiskState::class.java, BundleDiskState::wire, BundleDiskState::fromWire)
        .registerWireEnum(BundleFormat::class.java, BundleFormat::wire, BundleFormat::fromWire)
        .registerWireEnum(LeaseHolderKind::class.java, LeaseHolderKind::wire, LeaseHolderKind::fromWire)
        .registerWireEnum(QueryBucket::class.java, QueryBucket::wire, QueryBucket::fromWire)
        .registerWireEnum(RecordBucket::class.java, RecordBucket::wire, RecordBucket::fromWire)
        .registerWireEnum(StreamKind::class.java, StreamKind::wire, StreamKind::fromWire)
        .registerWireEnum(StreamStatus::class.java, StreamStatus::wire, StreamStatus::fromWire)
        .registerWireEnum(TimestampSemantics::class.java, TimestampSemantics::wire, TimestampSemantics::fromWire)
        .registerWireEnum(AvOffsetStatus::class.java, AvOffsetStatus::wire, AvOffsetStatus::fromWire)
        .registerWireEnum(LogCompleteness::class.java, LogCompleteness::wire, LogCompleteness::fromWire)
        .registerWireEnum(DiscontinuityKind::class.java, DiscontinuityKind::wire, DiscontinuityKind::fromWire)
        .registerWireEnum(UncertaintyReason::class.java, UncertaintyReason::wire, UncertaintyReason::fromWire)
        .registerWireEnum(GestureKind::class.java, GestureKind::wire, GestureKind::fromWire)
        .registerTypeAdapter(ArbConfigPatch::class.java, ArbConfigPatchAdapter)
        .registerTypeHierarchyAdapter(AdbDeviceState::class.java, AdbDeviceStateAdapter)
        .registerTypeHierarchyAdapter(Provenance::class.java, ProvenanceAdapter)
        .registerTypeHierarchyAdapter(TimeAlignment::class.java, TimeAlignmentAdapter)
        .registerTypeAdapter(TapRecord::class.java, TapRecordAdapter)
        .registerTypeAdapter(BundleEntryView::class.java, BundleEntryViewAdapter)
        .registerTypeAdapter(BundleGcResponse::class.java, BundleGcResponseAdapter)
        .registerTypeAdapter(BundleForgetResponse::class.java, BundleForgetResponseAdapter)
        .registerTypeAdapter(MediaOpenViewportResponse::class.java, MediaOpenViewportResponseAdapter)
        .create()

    private fun <T : Enum<T>> GsonBuilder.registerWireEnum(
        clazz: Class<T>,
        toWire: (T) -> String,
        fromWire: (String) -> T,
    ): GsonBuilder {
        val adapter = object : JsonSerializer<T>, JsonDeserializer<T> {
            override fun serialize(src: T, typeOfSrc: Type, context: JsonSerializationContext): JsonElement =
                JsonPrimitive(toWire(src))

            override fun deserialize(json: JsonElement, typeOfT: Type, context: JsonDeserializationContext): T {
                if (!json.isJsonPrimitive || !json.asJsonPrimitive.isString) {
                    throw JsonParseException("Expected string wire enum for ${clazz.simpleName}, got: $json")
                }
                return fromWire(json.asString)
            }
        }
        return registerTypeAdapter(clazz, adapter)
    }

    private object AdbDeviceStateAdapter : JsonSerializer<AdbDeviceState>, JsonDeserializer<AdbDeviceState> {
        override fun serialize(
            src: AdbDeviceState,
            typeOfSrc: Type,
            context: JsonSerializationContext,
        ): JsonElement = when (src) {
            is AdbDeviceState.Unknown -> JsonObject().apply { addProperty("unknown", src.value) }
            else -> JsonPrimitive(src.wireName)
        }

        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): AdbDeviceState {
            if (json.isJsonPrimitive && json.asJsonPrimitive.isString) {
                return when (val s = json.asString) {
                    "device" -> AdbDeviceState.Device
                    "offline" -> AdbDeviceState.Offline
                    "unauthorized" -> AdbDeviceState.Unauthorized
                    "recovery" -> AdbDeviceState.Recovery
                    "bootloader" -> AdbDeviceState.Bootloader
                    else -> AdbDeviceState.Unknown(s)
                }
            }
            if (json.isJsonObject) {
                val unknown = json.asJsonObject.get("unknown")
                if (unknown != null && unknown.isJsonPrimitive) {
                    return AdbDeviceState.Unknown(unknown.asString)
                }
            }
            throw JsonParseException("Unexpected AdbDeviceState JSON: $json")
        }
    }

    private object ProvenanceAdapter : JsonSerializer<Provenance>, JsonDeserializer<Provenance> {
        override fun serialize(
            src: Provenance,
            typeOfSrc: Type,
            context: JsonSerializationContext,
        ): JsonElement = when (src) {
            Provenance.Original -> JsonObject().apply { addProperty("kind", "original") }
            is Provenance.Trimmed -> JsonObject().apply {
                addProperty("kind", "trimmed")
                addProperty("parent_bundle_id", src.parentBundleId)
                addProperty("in_frame_index", src.inFrameIndex)
                addProperty("out_frame_index", src.outFrameIndex)
            }
        }

        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): Provenance {
            val obj = json.asJsonObject
            return when (val kind = obj.requireString("kind")) {
                "original" -> Provenance.Original
                "trimmed" -> Provenance.Trimmed(
                    parentBundleId = obj.requireString("parent_bundle_id"),
                    inFrameIndex = obj.requireLong("in_frame_index"),
                    outFrameIndex = obj.requireLong("out_frame_index"),
                )
                else -> throw JsonParseException("Unknown Provenance kind: $kind")
            }
        }
    }

    private object TimeAlignmentAdapter : JsonSerializer<TimeAlignment>, JsonDeserializer<TimeAlignment> {
        override fun serialize(
            src: TimeAlignment,
            typeOfSrc: Type,
            context: JsonSerializationContext,
        ): JsonElement = when (src) {
            is TimeAlignment.Anchored -> JsonObject().apply {
                addProperty("certainty", "anchored")
                addProperty("boot_id", src.bootId)
                addProperty("boottime_ns", src.boottimeNs)
                addProperty("half_width_ns", src.halfWidthNs)
                addProperty("semantics", src.semantics.wire)
            }
            is TimeAlignment.Bounded -> JsonObject().apply {
                addProperty("certainty", "bounded")
                addProperty("boot_id", src.bootId)
                addProperty("min_boottime_ns", src.minBoottimeNs)
                addProperty("max_boottime_ns", src.maxBoottimeNs)
                addProperty("reason", src.reason.wire)
            }
            is TimeAlignment.Unanchored -> JsonObject().apply {
                addProperty("certainty", "unanchored")
                addProperty("pc_ingest_cont_ns", src.pcIngestContNs)
                addProperty("reason", src.reason.wire)
            }
        }

        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): TimeAlignment {
            val obj = json.asJsonObject
            return when (val certainty = obj.requireString("certainty")) {
                "anchored" -> TimeAlignment.Anchored(
                    bootId = obj.requireString("boot_id"),
                    boottimeNs = obj.requireLong("boottime_ns"),
                    halfWidthNs = obj.requireLong("half_width_ns"),
                    semantics = TimestampSemantics.fromWire(obj.requireString("semantics")),
                )
                "bounded" -> TimeAlignment.Bounded(
                    bootId = obj.requireString("boot_id"),
                    minBoottimeNs = obj.requireLong("min_boottime_ns"),
                    maxBoottimeNs = obj.requireLong("max_boottime_ns"),
                    reason = UncertaintyReason.fromWire(obj.requireString("reason")),
                )
                "unanchored" -> TimeAlignment.Unanchored(
                    pcIngestContNs = obj.requireLong("pc_ingest_cont_ns"),
                    reason = UncertaintyReason.fromWire(obj.requireString("reason")),
                )
                else -> throw JsonParseException("Unknown TimeAlignment certainty: $certainty")
            }
        }
    }

    // Gson only honours Kotlin data class default parameter values when EVERY primary
    // constructor parameter has one (otherwise it allocates via Unsafe, bypassing all
    // defaults). `TapRecord` has several required fields (`seq`, `pc_ingest_cont_ns`,
    // `alignment`, `bucket`, `action`), so a hand-written deserializer is the only way to make
    // the T-6H item 2 fields (`gesture_kind`, `end_x`/`end_y`/`end_t_offset_ns`, `path`) degrade
    // cleanly to `Tap`/`null`/empty for bundles saved before this feature existed.
    private object TapRecordAdapter : JsonDeserializer<TapRecord> {
        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): TapRecord {
            val obj = json.asJsonObject
            val pathType = TypeToken.getParameterized(List::class.java, TouchPoint::class.java).type
            val alignmentEl = obj.get("alignment")?.takeIf { !it.isJsonNull }
                ?: throw JsonParseException("Missing required field 'alignment'")
            val bucketEl = obj.get("bucket")?.takeIf { !it.isJsonNull }
                ?: throw JsonParseException("Missing required field 'bucket'")
            val alignment = context.deserialize<TimeAlignment>(alignmentEl, TimeAlignment::class.java)
                ?: throw JsonParseException("Invalid required field 'alignment'")
            val bucket = context.deserialize<RecordBucket>(bucketEl, RecordBucket::class.java)
                ?: throw JsonParseException("Invalid required field 'bucket'")
            return TapRecord(
                seq = obj.requireLong("seq"),
                bootId = obj.optString("boot_id"),
                eventMonoNs = obj.optLong("event_mono_ns"),
                pcIngestContNs = obj.requireLong("pc_ingest_cont_ns"),
                alignment = alignment,
                bucket = bucket,
                action = obj.requireString("action"),
                x = obj.optDouble("x"),
                y = obj.optDouble("y"),
                pointerId = obj.optInt("pointer_id"),
                gestureKind = obj.get("gesture_kind")?.takeIf { !it.isJsonNull }
                    ?.let { context.deserialize<GestureKind>(it, GestureKind::class.java) }
                    ?: GestureKind.TAP,
                endX = obj.optDouble("end_x"),
                endY = obj.optDouble("end_y"),
                endTOffsetNs = obj.optLong("end_t_offset_ns"),
                path = obj.get("path")?.takeIf { !it.isJsonNull }
                    ?.let { context.deserialize<List<TouchPoint?>>(it, pathType)?.filterNotNull() }
                    ?: emptyList(),
            )
        }
    }

    // Older daemons omit `disk_state`; deserialize explicitly so `diskState` defaults to PRESENT.
    private object BundleEntryViewAdapter : JsonDeserializer<BundleEntryView> {
        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): BundleEntryView {
            val obj = json.asJsonObject
            return BundleEntryView(
                bundleId = obj.requireString("bundle_id"),
                path = obj.requireString("path"),
                formatVersion = CatalogFormatVersion.fromWire(obj.requireString("format_version")),
                state = BundleLifecycleState.fromWire(obj.requireString("state")),
                trashedAtUtc = obj.optString("trashed_at_utc"),
                parentBundleId = obj.optString("parent_bundle_id"),
                createdAtUtc = obj.requireString("created_at_utc"),
                activeLeases = obj.requireLong("active_leases").toInt(),
                createdUtc = obj.optString("created_at_utc") ?: obj.optString("created_utc"),
                bundleKind = obj.optString("bundle_kind"),
                durationMs = obj.optLong("duration_ms"),
                frameCount = obj.optLong("frame_count"),
                hasVideo = obj.get("has_video")?.takeUnless { it.isJsonNull }?.asBoolean,
                hasAudio = obj.get("has_audio")?.takeUnless { it.isJsonNull }?.asBoolean,
                logCount = obj.optLong("log_count"),
                crashMarkerCount = obj.optLong("crash_marker_count"),
                memo = obj.optString("memo"),
                diskState = obj.optString("disk_state")?.let(BundleDiskState::fromWire) ?: BundleDiskState.PRESENT,
            )
        }
    }

    private object BundleGcResponseAdapter : JsonDeserializer<BundleGcResponse> {
        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): BundleGcResponse {
            val obj = json.asJsonObject
            val failed = obj.get("failed")?.takeUnless { it.isJsonNull }?.asJsonArray?.map { el ->
                val item = el.asJsonObject
                BundleGcFailure(
                    bundleId = item.requireString("bundle_id"),
                    error = item.requireString("error"),
                )
            } ?: emptyList()
            return BundleGcResponse(
                hint = obj.get("hint")?.takeUnless { it.isJsonNull }?.asString,
                dryRun = obj.get("dry_run")?.asBoolean ?: false,
                preview = obj.get("preview")?.takeUnless { it.isJsonNull }?.let { context.deserialize(it, GcPreview::class.java) },
                counts = obj.get("counts")?.takeUnless { it.isJsonNull }?.asJsonObject?.entrySet()?.associate { it.key to it.value.asInt },
                purgedBundleIds = obj.optStringList("purged_bundle_ids"),
                skippedLeasedBundleIds = obj.optStringList("skipped_leased_bundle_ids"),
                skippedActiveJobBundleIds = obj.optStringList("skipped_active_job_bundle_ids"),
                skippedUnmanagedOrLegacyBundleIds = obj.optStringList("skipped_unmanaged_or_legacy_bundle_ids"),
                skippedInGraceBundleIds = obj.optStringList("skipped_in_grace_bundle_ids"),
                failed = failed,
                reapedLeaseIds = obj.optStringList("reaped_lease_ids"),
            )
        }
    }

    private object BundleForgetResponseAdapter : JsonDeserializer<BundleForgetResponse> {
        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): BundleForgetResponse {
            val obj = json.asJsonObject
            return BundleForgetResponse(
                forgottenBundleIds = obj.optStringList("forgotten_bundle_ids"),
                skippedPresentBundleIds = obj.optStringList("skipped_present_bundle_ids"),
                skippedStorageUnavailableBundleIds = obj.optStringList("skipped_storage_unavailable_bundle_ids"),
                skippedLeasedBundleIds = obj.optStringList("skipped_leased_bundle_ids"),
                skippedActiveJobBundleIds = obj.optStringList("skipped_active_job_bundle_ids"),
                reapedLeaseIds = obj.optStringList("reaped_lease_ids"),
            )
        }
    }

    private fun JsonObject.optStringList(key: String): List<String> =
        get(key)?.takeUnless { it.isJsonNull }?.asJsonArray?.map { it.asString } ?: emptyList()

    // `MediaOpenViewportResponse` has required fields, so Gson would bypass the Kotlin default and
    // leave `framePtsNs` null for older daemons that omit `frame_pts_ns` (H8): parse explicitly.
    private object MediaOpenViewportResponseAdapter : JsonDeserializer<MediaOpenViewportResponse> {
        override fun deserialize(
            json: JsonElement,
            typeOfT: Type,
            context: JsonDeserializationContext,
        ): MediaOpenViewportResponse {
            val obj = json.asJsonObject
            val pts = obj.get("frame_pts_ns")?.takeUnless { it.isJsonNull }?.let {
                if (!it.isJsonArray) throw JsonParseException("frame_pts_ns must be an array")
                it.asJsonArray
            }
            return MediaOpenViewportResponse(
                viewportId = obj.requireString("viewport_id"),
                bundleId = obj.requireString("bundle_id"),
                shmPath = obj.requireString("shm_path"),
                width = obj.requireLong("width").toInt(),
                height = obj.requireLong("height").toInt(),
                stride = obj.requireLong("stride").toInt(),
                pixelFormat = obj.requireString("pixel_format"),
                slotCapacity = obj.requireLong("slot_capacity").toInt(),
                frameCount = obj.requireLong("frame_count"),
                keyframeCount = obj.requireLong("keyframe_count").toInt(),
                timelineDurationNs = obj.get("timeline_duration_ns")?.takeUnless { it.isJsonNull }?.asLong,
                lastFrameDurationNs = obj.get("last_frame_duration_ns")?.takeUnless { it.isJsonNull }?.asLong,
                framePtsNs = pts?.map { element ->
                    if (!element.isJsonPrimitive || !element.asJsonPrimitive.isNumber) {
                        throw JsonParseException("frame_pts_ns entries must be integers, got: $element")
                    }
                    element.asString.toLongOrNull() ?: throw JsonParseException("Invalid frame timestamp: $element")
                } ?: emptyList(),
            )
        }
    }

    fun toConfigPatchJson(src: ArbConfigPatch): JsonObject = JsonObject().apply {
        src.failedJobRescueAfterSecs?.let { addProperty("failed_job_rescue_after_secs", it) }
        src.maxPinnedRingFraction?.let { addProperty("max_pinned_ring_fraction", it) }
        src.saveWindowSecs?.let { addProperty("save_window_secs", it) }
        src.ringBudgetBytes?.let { addProperty("ring_budget_bytes", it) }
        src.minFreeDiskBytes?.let { addProperty("min_free_disk_bytes", it) }
        src.videoMaxSize?.let { addProperty("video_max_size", it) }
        src.videoMaxFps?.let { addProperty("video_max_fps", it) }
        src.audioCaptureMode?.let { addProperty("audio_capture_mode", it.wire) }
        src.audioEnabled?.let { addProperty("audio_enabled", it) }
        src.captureMode?.let { addProperty("capture_mode", it.wire) }
        when (val serial = src.deviceSerial) {
            StringPatch.Unchanged -> Unit
            StringPatch.Clear -> add("device_serial", JsonNull.INSTANCE)
            is StringPatch.Set -> addProperty("device_serial", serial.value)
        }
        src.crashAutosaveEnabled?.let { addProperty("crash_autosave_enabled", it) }
        src.crashAutosavePostRollMs?.let { addProperty("crash_autosave_post_roll_ms", it) }
        src.crashAutosaveCooldownSecs?.let { addProperty("crash_autosave_cooldown_secs", it) }
        when (val dir = src.outputDirOverride) {
            OutputDirPatch.Unchanged -> Unit
            OutputDirPatch.Clear -> add("output_dir_override", JsonNull.INSTANCE)
            is OutputDirPatch.Set -> addProperty("output_dir_override", dir.path)
        }
        when (val dir = src.screenshotDirOverride) {
            OutputDirPatch.Unchanged -> Unit
            OutputDirPatch.Clear -> add("screenshot_dir_override", JsonNull.INSTANCE)
            is OutputDirPatch.Set -> addProperty("screenshot_dir_override", dir.path)
        }
        src.ideDefaultSaveAction?.let { addProperty("ide_default_save_action", it.wire) }
        src.captureEnabled?.let { addProperty("capture_enabled", it) }
    }

    private object ArbConfigPatchAdapter : JsonSerializer<ArbConfigPatch> {
        override fun serialize(
            src: ArbConfigPatch,
            typeOfSrc: Type,
            context: JsonSerializationContext,
        ): JsonElement = toConfigPatchJson(src)
    }

    private fun JsonObject.requireString(key: String): String =
        get(key)?.asString ?: throw JsonParseException("Missing required string field '$key'")

    private fun JsonObject.requireLong(key: String): Long =
        get(key)?.asLong ?: throw JsonParseException("Missing required integer field '$key'")

    private fun JsonObject.optString(key: String): String? =
        get(key)?.takeIf { !it.isJsonNull }?.asString

    private fun JsonObject.optLong(key: String): Long? =
        get(key)?.takeIf { !it.isJsonNull }?.asLong

    private fun JsonObject.optDouble(key: String): Double? =
        get(key)?.takeIf { !it.isJsonNull }?.asDouble

    private fun JsonObject.optInt(key: String): Int? =
        get(key)?.takeIf { !it.isJsonNull }?.asInt
}
