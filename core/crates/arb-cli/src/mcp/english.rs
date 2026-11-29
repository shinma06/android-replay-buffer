//! English projection of the MCP surface.
//!
//! The daemon, the CLI and the IDE keep their Japanese user text. MCP clients are agents, so
//! every message, hint and warning text they receive is projected here from the stable
//! machine codes (`error_code`, `warning.code`, `details`) into concise English. Values that
//! come from the recorded data (log bodies, package names, memos, paths) pass through as-is.
use serde_json::Value;
use std::borrow::Cow;
use std::fmt::Write as _;

/// Whether `text` contains Japanese script (hiragana, katakana or CJK ideographs).
pub(crate) fn has_japanese(text: &str) -> bool {
    text.chars().any(|c| {
        matches!(c, '\u{3040}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}' | '\u{3000}'..='\u{303F}' | '\u{FF00}'..='\u{FFEF}')
    })
}

/// English recovery hint for an error code, mirroring `arb_os::rpc::error_guidance_with_details`.
pub(super) fn error_hint(label: &str, details: Option<&Value>) -> Cow<'static, str> {
    if let Some(d) = details {
        if label == "INVALID_PARAMS" && d["suggested_source"] == "screencap" {
            return "Use source: \"screencap\" to capture the device screen.".into();
        }
        if label == "INVALID_PARAMS"
            && d["field"] == "output_path"
            && d.get("allowed_extensions").is_some()
        {
            return if d["allowed_extensions"][0] == ".mp4" {
                "Use a `.mp4` extension for MP4 output.".into()
            } else {
                "Use a `.png` extension for PNG output.".into()
            };
        }
        if label == "INVALID_PARAMS" && d["field"] == "injected_index" {
            return injected_index_hint(d).into();
        }
        if label == "INVALID_PARAMS" && d["field"] == "tap_index" {
            let injected = d["injected_input_count"].as_u64().unwrap_or(0);
            match d["overview_tap_count"].as_u64() {
                Some(0) if injected > 0 => {
                    return format!(
                        "This bundle has 0 physical taps and {injected} injected_inputs (adb commands); pass injected_index (0..{}) or tap_x/tap_y instead.",
                        injected - 1
                    )
                    .into();
                }
                Some(0) => {
                    return "This bundle has 0 overview taps. Drop tap_index or pass tap_x/tap_y (video px).".into();
                }
                Some(n) => {
                    return format!(
                        "Use tap_index in 0..={}, or drop tap_index and pass tap_x/tap_y (video px).",
                        n - 1
                    )
                    .into();
                }
                None => {}
            }
        }
        if let Some(hint) = capture_start_hint(label, d) {
            return hint.into();
        }
        if let Some(hint) = details_hint(label, d) {
            return hint.into();
        }
    }
    let hint = match label {
        "OUTPUT_DIR_UNUSABLE" => {
            "Pass a writable directory path whose parents are directories, not files."
        }
        "SAVE_NEEDS_RETARGET" => {
            "The destination is unusable. Ask the human to retarget or discard the job in Android Studio or with arb-cli jobs; a new arb_save without dest_dir uses the managed area."
        }
        "STORAGE_PRESSURE" => {
            "Failed save jobs pin too many ring chunks. Ask the human to retarget or discard them in Android Studio or with arb-cli jobs."
        }
        "SAVE_FAILED" => {
            "The job cannot be completed. Ask the human to discard it in Android Studio or with arb-cli jobs."
        }
        "FAILED_RETRYABLE" => {
            "The job keeps its evidence. Ask the human to retry it in Android Studio or with arb-cli jobs once the cause is fixed (arb_status.save.failed_jobs)."
        }
        "VIDEO_DURATION_INTEGRITY" => "Inspect the sample timing in details.cause.",
        "NO_VIDEO" => "Pass a bundle that contains video.",
        "INVALID_PARAMS" => "Check argument names, types and ranges.",
        "ALREADY_TRASHED" => {
            "Already in trash. Restoring bundles is managed by the human in Android Studio or arb-cli."
        }
        "ALREADY_ACTIVE" => "Already active. Check it with arb_list_bundles.",
        "CAPTURE_NOT_RUNNING" => {
            "Recording is off and no retained buffer is available. Ask the human to enable recording in Android Studio, arb-tray or 'arb-cli capture start', or inspect saved bundles with arb_list_bundles."
        }
        "CONFLICT" => "Check the target's current state and output destination.",
        "DEVICE_NOT_FOUND" => {
            "Connect the device. Device selection is managed by the human in Android Studio, arb-tray or arb-cli; arb_status shows the recording and configured device."
        }
        "NOT_FOUND" => "Check the target identifier.",
        "JOB_NOT_FOUND" => {
            "Check the job ID with arb_status.save.oldest_failed_job_id; jobs are managed in Android Studio or with arb-cli jobs."
        }
        "LEASE_NOT_FOUND" => "Reopen the bundle to obtain a new lease.",
        "VIEWPORT_NOT_FOUND" => "Reopen the video to obtain a new viewport.",
        "INSTALLATION_INCOMPLETE" => "The ARB installation is incomplete. Reinstall it.",
        "BUNDLE_NOT_FOUND" => "Check the bundle ID or path (arb_list_bundles).",
        "DAEMON_UNAVAILABLE" => "Check that arbd is running and up to date.",
        "CANCELLED" => "Check the operation state if needed.",
        "OPERATION_FAILED" => "See details.cause; retry once the cause is fixed.",
        _ => "Check the error details and the target state.",
    };
    hint.into()
}

/// Recovery for an unusable `injected_index`: the valid range, or the coordinate-bearing rows.
fn injected_index_hint(d: &Value) -> String {
    let count = d["injected_input_count"].as_u64().unwrap_or(0);
    let usable: Vec<String> = d["coordinate_indices"]
        .as_array()
        .into_iter()
        .flatten()
        .map(Value::to_string)
        .collect();
    let choose = if usable.is_empty() {
        "No injected input has screen coordinates; pass tap_x/tap_y (video px) with frame_index."
            .to_owned()
    } else {
        format!(
            "Pass a coordinate-bearing injected_index ([{}]) or tap_x/tap_y (video px).",
            usable.join(", ")
        )
    };
    match (count, d["kind"].as_str()) {
        (0, _) => {
            "This bundle has 0 injected_inputs. Pass tap_index or tap_x/tap_y (video px) instead."
                .to_owned()
        }
        (_, Some(kind)) => format!(
            "injected_inputs[{}] (kind: \"{kind}\") has no usable screen coordinates. {choose}",
            d["got"]
        ),
        _ => format!("Use injected_index in 0..={}. {choose}", count - 1),
    }
}

fn capture_start_hint(label: &str, details: &Value) -> Option<String> {
    match label {
        "DEVICE_NOT_FOUND" => {
            let others: Vec<&str> = details
                .pointer("/selection/other_online_serials")?
                .as_array()?
                .iter()
                .filter_map(Value::as_str)
                .collect();
            let online = if others.is_empty() {
                "No other device is online.".to_owned()
            } else {
                format!("Other online devices: [{}].", others.join(", "))
            };
            Some(format!(
                "Connect the device. {online} Settings were not changed; device selection is managed by the human in Android Studio, arb-tray or arb-cli."
            ))
        }
        "CONFLICT" if details["reason"] == "different_active_serial" => Some(
            "Another device is being recorded; switching devices is managed by the human in Android Studio, arb-tray or arb-cli."
                .to_owned(),
        ),
        "CONFLICT" if details["reason"] == "attach_in_progress" => {
            Some("Device attach is in progress. Wait for it to finish, then retry.".to_owned())
        }
        _ => None,
    }
}

/// A hint derived from the `details` of a daemon or validation error, so an identified cause
/// never falls back to the generic text.
fn details_hint(label: &str, d: &Value) -> Option<String> {
    match label {
        "INVALID_PARAMS" => {
            let field = d["field"].as_str()?;
            let mut hint = format!("Fix `{field}`");
            if let Some(allowed) = d["allowed"].as_array() {
                let names: Vec<String> = allowed
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                    .collect();
                let _ = write!(hint, " (allowed: {})", names.join(", "));
            } else if d.get("min").is_some() || d.get("max").is_some() {
                let _ = write!(hint, " (range {}..={})", d["min"], d["max"]);
            }
            if let Some(got) = d.get("got").filter(|g| !g.is_null()) {
                let _ = write!(hint, "; got {got}");
            }
            hint.push('.');
            Some(hint)
        }
        "CONFLICT" if d["reason"] == "already_exists" => Some(
            "The output file already exists and is never overwritten. Pass a new output_path, or a directory for an auto-named file."
                .to_owned(),
        ),
        _ => None,
    }
}

/// English message for an error. Messages that are already English pass through.
pub(super) fn error_message(label: &str, message: &str) -> Cow<'static, str> {
    if !has_japanese(message) {
        return Cow::Owned(message.to_owned());
    }
    if let Some(text) = known_text(message).filter(|t| !has_japanese(t)) {
        return Cow::Owned(text);
    }
    let text = match label {
        "OUTPUT_DIR_UNUSABLE" => "The output directory cannot be used.",
        "SAVE_NEEDS_RETARGET" => "Save failed: the destination is unusable.",
        "STORAGE_PRESSURE" => "Pinned ring chunks of failed save jobs exceed their budget.",
        "SAVE_FAILED" => "Save failed.",
        "FAILED_RETRYABLE" => "Save failed; the job can be retried.",
        "VIDEO_DURATION_INTEGRITY" => {
            "Export stopped because the video track failed duration verification."
        }
        "NO_VIDEO" => "The bundle has no video.",
        "INVALID_PARAMS" => "Invalid arguments.",
        "ALREADY_TRASHED" => "The bundle is already in trash.",
        "ALREADY_ACTIVE" => "The bundle is already active.",
        "CAPTURE_NOT_RUNNING" => "Recording is off and there is no retained buffer.",
        "CONFLICT" => "The request conflicts with the current state.",
        "DEVICE_NOT_FOUND" => "Device not found or not online.",
        "NOT_FOUND" => "Target not found.",
        "JOB_NOT_FOUND" => "Save job not found.",
        "LEASE_NOT_FOUND" => "Lease not found.",
        "VIEWPORT_NOT_FOUND" => "Viewport not found.",
        "INSTALLATION_INCOMPLETE" => "The ARB installation is incomplete.",
        "BUNDLE_NOT_FOUND" => "Bundle not found.",
        "DAEMON_UNAVAILABLE" => "arbd is unavailable.",
        "CANCELLED" => "The operation was cancelled.",
        _ => "The operation failed.",
    };
    Cow::Borrowed(text)
}

/// English `details.cause` of a daemon error. Known daemon sentences are translated with their
/// parameters; anything else (an OS error naming a recorded path) is data and passes through.
pub(super) fn error_cause(cause: &str) -> String {
    known_text(cause).unwrap_or_else(|| cause.to_owned())
}

/// English text for a structured warning, keyed by its stable `code`.
fn warning_message(code: &str, details: Option<&Value>) -> Cow<'static, str> {
    let text = match code {
        "video_shortfall" => "Video is shorter than the requested duration.",
        "log_shortfall" => "Logs are shorter than the requested duration.",
        "window_shortfall" => "Some streams are shorter than the requested duration.",
        "logcat_overflow" => "A logcat overflow was detected.",
        "unanchored_truncated" => "Unanchored records were truncated by count or size limits.",
        "audio_absent" => "No audio was recorded.",
        "stream_discontinuity" => "The recording has discontinuities.",
        "tail_unconfirmed" => "The end of the saved range is unconfirmed.",
        "evidence_unavailable" => "Could not summarize the saved records.",
        "trim_frame_range_ignored" => {
            "The frame range conflicts with the time range. The export used the time range."
        }
        "no_taps_to_burn" => {
            "No physical taps/swipes or coordinate-bearing injected inputs to burn in this range."
        }
        "range_intersected" => {
            "Several ranges (time, frame, offset) were given; their intersection was searched."
        }
        "contact_sheet_sampled" => {
            "Frames were sampled to fit max_tiles; see dropped_frame_ranges."
        }
        "frame_selection_conflict" => {
            "Conflicting single-frame selectors; one frame was used. Use contact_sheet for several."
        }
        "frame_index_defaulted" => "No frame was selected; frame 0 was used.",
        "jpeg_unavailable" => {
            "The connected arbd has no JPEG tiles, so PNG was returned. Update arbd."
        }
        "waiting_for_device" => {
            return Cow::Borrowed(match details.and_then(|d| d["status"].as_str()) {
                Some("multiple_devices_need_selection") => {
                    "Several devices are connected. Waiting until one is selected."
                }
                Some("waiting_for_preferred_device") => {
                    "Waiting for the configured device. Capture starts when it connects."
                }
                _ => "Waiting for a device. Capture starts when one connects.",
            });
        }
        "package_not_seen" => {
            let package = details
                .and_then(|d| d["package"].as_str())
                .unwrap_or("<package>");
            let tip = if details
                .and_then(|d| d["known_packages_sample"].as_array())
                .is_some_and(|a| !a.is_empty())
            {
                " Pick a name from known_packages_sample."
            } else {
                ""
            };
            return format!(
                "Package {package} does not appear in this bundle's logs, crashes, process events or screens. Error groups and noise_candidates are empty; other arrays are returned in full with matches_package=false.{tip}"
            )
            .into();
        }
        _ => "See code and details.",
    };
    Cow::Borrowed(text)
}

/// English text of one warning: a known sentence keeps its parameter (e.g. the underlying error
/// of `evidence_unavailable`); otherwise the code's English message.
fn warning_text(code: &str, details: Option<&Value>, original: &str) -> String {
    if has_japanese(original)
        && let Some(text) = known_text(original)
    {
        return text;
    }
    warning_message(code, details).into_owned()
}

/// Rewrites daemon-provided free text in a tool body into English, in place.
///
/// - `{code, message}` objects (warnings): `message` is re-derived from `code`.
/// - `warnings: [string]` beside `warning_codes`: re-derived from the codes.
/// - Known free-text fields (`hint`, `warning`, `config_warning`, ...) holding Japanese.
///
/// Record-derived data (log rows, memos, notes, paths, package names) is never touched.
pub(super) fn project(body: &mut Value) {
    match body {
        Value::Object(obj) => {
            if let (Some(Value::String(code)), Some(Value::String(message))) =
                (obj.get("code"), obj.get("message"))
                && has_japanese(message)
            {
                let text = warning_text(code, obj.get("details"), message);
                obj.insert("message".into(), Value::String(text));
            }
            // Discontinuity events explain their `kind` in a daemon-written `detail`.
            if let (Some(Value::String(kind)), Some(Value::String(detail))) =
                (obj.get("kind"), obj.get("detail"))
                && has_japanese(detail)
            {
                let text = known_text(detail)
                    .unwrap_or_else(|| with_facts(discontinuity_detail(kind), detail));
                obj.insert("detail".into(), Value::String(text));
            }
            // `arb_status` attention items name their source field in `kind`.
            if let (Some(Value::String(kind)), Some(Value::String(message))) =
                (obj.get("kind"), obj.get("message"))
                && has_japanese(message)
                && let Some(text) = free_text(kind)
            {
                obj.insert("message".into(), Value::String(text.to_owned()));
            }
            if let (Some(Value::Array(codes)), Some(Value::Array(texts))) =
                (obj.get("warning_codes"), obj.get("warnings"))
                && texts.iter().any(|t| t.as_str().is_some_and(has_japanese))
            {
                // `warnings[i]` is the display text of `warning_codes[i]`; keep its parameters.
                let english: Vec<Value> = codes
                    .iter()
                    .enumerate()
                    .filter_map(|(i, code)| {
                        let original = texts.get(i).and_then(Value::as_str).unwrap_or_default();
                        Some(Value::String(warning_text(code.as_str()?, None, original)))
                    })
                    .collect();
                obj.insert("warnings".into(), Value::Array(english));
            }
            for (key, value) in obj.iter_mut() {
                if is_record_data(key) {
                    continue;
                }
                if let Value::String(text) = value {
                    if has_japanese(text)
                        && let Some(english) = free_text(key)
                    {
                        *text = known_text(text).unwrap_or_else(|| with_facts(english, text));
                    }
                } else {
                    project(value);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(project),
        _ => {}
    }
}

/// Daemon sentences, as `(Japanese template, English template)`. Each `{}` is a parameter (a
/// count, chunk ID, offset or underlying error) carried over verbatim, in order. Templates with
/// parameters come before the fixed sentences they may contain.
const TEMPLATES: &[(&str, &str)] = &[
    (
        "保存範囲の先頭の映像フレーム {} 枚は参照する IDR がリングから失われ復号できないため破棄しました",
        "Dropped {} leading video frames whose IDR had left the ring (undecodable).",
    ),
    (
        "チャンク {} の欠損または整合性エラー",
        "Chunk {} is missing or failed integrity checks.",
    ),
    (
        "以前のホスト起動または時刻不明の録画を除外しました{}",
        "Excluded recordings from a previous host boot or with unknown time.{}",
    ),
    (
        "記録を停止後、同じ端末で再開しました{}",
        "Recording stopped and resumed on the same device.{}",
    ),
    (
        "保存済み記録の集計に失敗しました: {}",
        "Could not summarize the saved records: {}",
    ),
    (
        "書き出しは完了しましたが、元の録画をゴミ箱に移せませんでした ({})",
        "Export completed, but the source bundle could not be moved to trash ({}).",
    ),
    (
        "start_offset_ms ({}) は end_offset_ms ({}) 以下にしてください。",
        "start_offset_ms ({}) must be <= end_offset_ms ({}).",
    ),
    (
        "録画フレームを取得できません（{}）。source: \"screencap\" を指定してください。",
        "No recorded frame is available ({}). Use source: \"screencap\".",
    ),
    (
        "保存先ディレクトリに書き込めません。",
        "The output directory cannot be used.",
    ),
    (
        "保存ジョブの pin がリング予算を超えます。",
        "Pinned ring chunks of failed save jobs exceed their budget.",
    ),
    (
        "対象の ADB 端末が接続されていません。",
        "Device not found or not online.",
    ),
    (
        "このバンドルには映像トラックがありません。",
        "The bundle has no video.",
    ),
    (
        "保存先に同名のファイルがあります。",
        "The output file already exists.",
    ),
    (
        "このデーモンは指定された操作に対応していません。",
        "This arbd does not support the requested operation.",
    ),
    ("指定された対象が見つかりません。", "Target not found."),
    (
        "指定された保存ジョブが見つかりません。",
        "Save job not found.",
    ),
    ("指定されたリースが見つかりません。", "Lease not found."),
    (
        "指定されたビューポートが見つかりません。",
        "Viewport not found.",
    ),
    (
        "指定されたタップ番号が範囲外です。",
        "tap_index is out of range.",
    ),
    (
        "端末での記録に必要な JAR が見つかりません。",
        "The device-side capture JAR is missing.",
    ),
    (
        "保存に必要な内部データが見つかりません。",
        "Data required for the save is missing.",
    ),
    ("指定された引数を確認してください。", "Invalid arguments."),
    (
        "このバンドルは既にごみ箱にあります。",
        "The bundle is already in trash.",
    ),
    (
        "このバンドルは既に復元されています。",
        "The bundle is already active.",
    ),
    (
        "現在の状態ではこの操作を実行できません。",
        "The request conflicts with the current state.",
    ),
    (
        "保存データを読み書きできませんでした。",
        "Could not read or write saved data.",
    ),
    (
        "メディアを処理できませんでした。",
        "Could not process the media.",
    ),
    (
        "端末との通信に失敗しました。",
        "Communication with the device failed.",
    ),
    (
        "デーモンが操作を完了できませんでした。",
        "arbd could not complete the operation.",
    ),
    (
        "drain_timeout_ms は 0～5000 ミリ秒で指定してください",
        "drain_timeout_ms must be 0..=5000 ms.",
    ),
    (
        "動画のないバンドルには範囲を指定できません",
        "A range cannot be given for a bundle without video.",
    ),
    (
        "共有 MP4 の出力先を作成できません",
        "The share MP4 output path cannot be created.",
    ),
    (
        "開始・終了時刻には開始 < 終了を満たすペアを指定してください",
        "Pass both start and end times with start < end.",
    ),
    (
        "選択区間が動画の範囲外です",
        "The selected range is outside the video.",
    ),
    (
        "level と min_level は同時に指定できません。",
        "level and min_level cannot be combined.",
    ),
    (
        "min_level は V/D/I/W/E/F のいずれかで指定してください。",
        "min_level must be one of V/D/I/W/E/F.",
    ),
    (
        "フレーム番号が大きすぎます。",
        "The frame index is too large.",
    ),
    (
        "保存に必要な全チャンクが欠損または破損しています。",
        "Every chunk required for the save is missing or corrupt.",
    ),
    (
        "クラッシュ保存を起動回復へ引き継ぎました",
        "The crash save was handed over to startup recovery.",
    ),
    (
        "共有動画の検証結果がありません",
        "The share video verification result is missing.",
    ),
    (
        "音声キャプチャ方式の変更を反映するため再接続します",
        "Reconnecting to apply the audio capture change.",
    ),
    (
        "映像接続が切断されたため再接続します",
        "Reconnecting because the video connection dropped.",
    ),
    (
        "ARB のインストール構成が不完全です。再インストールしてください。",
        "The ARB installation is incomplete. Reinstall it.",
    ),
    (
        "ログレベルの下限を指定するには arbd の更新が必要です",
        "min_level requires a newer arbd.",
    ),
    (
        "ログのタグ除外には arbd の更新が必要です",
        "exclude_tags requires a newer arbd.",
    ),
    (
        "バンドル先頭からの ms で範囲を指定するには arbd の更新が必要です",
        "start_offset_ms/end_offset_ms require a newer arbd.",
    ),
    (
        "録画フレームには arbd の更新が必要です。source: \"screencap\" を指定できます。",
        "source: \"capture\" requires a newer arbd; source: \"screencap\" works.",
    ),
    (
        "GC プレビューには arbd の更新が必要です",
        "GC preview (dry_run) requires a newer arbd.",
    ),
    (
        "実時間トリムには arbd の更新が必要です",
        "in_time_ns/out_time_ns trimming requires a newer arbd.",
    ),
    (
        "共有 MP4 の出力方式を選ぶには arbd の更新が必要です",
        "This share MP4 output mode requires a newer arbd.",
    ),
];

/// Translates every known daemon sentence in `text`, keeping parameters and any surrounding
/// text (e.g. an English prefix such as `"<fsync warning>. <trash failure>"`). `None` when no
/// sentence is known.
fn known_text(text: &str) -> Option<String> {
    let mut out = text.to_owned();
    let mut matched = false;
    // Every pass consumes one Japanese sentence; the bound guards against cycles.
    for _ in 0..16 {
        let Some(next) = TEMPLATES
            .iter()
            .find_map(|(ja, en)| translate_once(&out, ja, en))
        else {
            break;
        };
        out = next;
        matched = true;
        if !has_japanese(&out) {
            break;
        }
    }
    matched.then_some(out)
}

/// Replaces the first occurrence of the template `ja` in `text` with `en`.
fn translate_once(text: &str, ja: &str, en: &str) -> Option<String> {
    let mut pieces = ja.split("{}");
    let head = pieces.next()?;
    let start = text.find(head)?;
    let mut pos = start + head.len();
    let rest: Vec<&str> = pieces.collect();
    let mut params = Vec::with_capacity(rest.len());
    for (i, piece) in rest.iter().enumerate() {
        let tail = &text[pos..];
        let at = if piece.is_empty() {
            tail.len()
        } else if i + 1 == rest.len() {
            tail.rfind(piece)?
        } else {
            tail.find(piece)?
        };
        params.push(&tail[..at]);
        pos += at + piece.len();
    }
    let mut parts = en.split("{}");
    let mut english = parts.next().unwrap_or_default().to_owned();
    for (part, param) in parts.zip(params) {
        english.push_str(param);
        english.push_str(part);
    }
    Some(format!("{}{english}{}", &text[..start], &text[pos..]))
}

/// A generic English sentence followed by the ASCII facts (numbers, IDs, OS errors) of the
/// untranslated daemon text, so no diagnostic parameter is lost.
fn with_facts(english: &str, original: &str) -> String {
    let facts: Vec<&str> = original
        .split(|c: char| !c.is_ascii() || c.is_ascii_whitespace())
        .filter(|w| w.chars().any(|c| c.is_ascii_alphanumeric()))
        .collect();
    if facts.is_empty() {
        english.to_owned()
    } else {
        format!("{english} [{}]", facts.join(" "))
    }
}

/// English explanation of a discontinuity, keyed by its `kind`.
fn discontinuity_detail(kind: &str) -> &'static str {
    match kind {
        "device_reboot" => "The device rebooted.",
        "device_sleep" => "The device slept.",
        "device_wall_jump" => "The device wall clock jumped.",
        "pc_sleep" => "The host slept.",
        "connection_lost" => "The device connection was lost.",
        "stream_gap" => {
            "The stream has a gap (for example, leading frames whose IDR left the ring were dropped)."
        }
        "storage_pressure_stop" => "Capture stopped under storage pressure.",
        "clock_sync_stale" => "Device clock sync is stale.",
        _ => "See kind.",
    }
}

/// Fields whose values are recorded evidence or caller input, never rewritten.
fn is_record_data(key: &str) -> bool {
    matches!(
        key,
        "logs"
            | "message_preview"
            | "app_logs"
            | "process_events"
            | "crashes"
            | "screens"
            | "taps"
            | "injected_inputs"
            | "error_logs"
            | "error_log_highlights"
            | "noise_candidates"
            | "memo"
            | "note"
            | "details"
            | "path"
            | "bundle_path"
            | "output_path"
            | "share_mp4_path"
            | "destination_path"
            | "file_uri"
    )
}

/// The daemon's GC hint, for responses that still carry it (GC itself is human-managed).
const UNMANAGED_GC_HINT: &str = "Unmanaged bundles are never collected: the human deletes their files, then runs arb-cli bundles forget <id>.";

/// English replacement for a daemon free-text field that has no machine code beside it.
fn free_text(key: &str) -> Option<&'static str> {
    Some(match key {
        "hint" => UNMANAGED_GC_HINT,
        "warning" => {
            "Committed with a non-fatal warning (for example, a parent directory sync failed)."
        }
        "config_warning" => {
            "config.json was not loaded at startup; restore or remove it and restart arbd."
        }
        "device_api_warning" => {
            "This Android API level is unsupported (Android 9 / API 28+ required)."
        }
        "audio_reason" => "Audio is unavailable; see audio_cause.",
        "last_error" => "The last attempt failed; see failure_class and recommended_action.",
        "fallback_reason" => "The live frame was unavailable; a fallback source was used.",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{TEMPLATES, error_cause, error_hint, error_message, has_japanese, project};
    use serde_json::json;

    /// Every public error code has a concise English hint and message.
    #[test]
    fn every_error_code_has_english_guidance() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../docs/specs/mcp-tools-table.json"
        ))
        .unwrap();
        let codes = table["$defs"]["ErrorFields"]["properties"]["error_code"]["enum"]
            .as_array()
            .unwrap();
        for code in codes {
            let code = code.as_str().unwrap();
            let hint = error_hint(code, None);
            assert!(!hint.is_empty() && !has_japanese(&hint), "{code}: {hint}");
            let message = error_message(code, "日本語のメッセージ");
            assert!(!has_japanese(&message), "{code}: {message}");
            assert_eq!(error_message(code, "plain english"), "plain english");
        }
    }

    /// No hint sends an agent to a tool that MCP no longer exposes, with or without details.
    #[test]
    fn no_hint_names_a_removed_tool() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../docs/specs/mcp-tools-table.json"
        ))
        .unwrap();
        let details = [
            None,
            Some(json!({"selection":{"other_online_serials":["emu-2"]}})),
            Some(json!({"reason":"different_active_serial"})),
            Some(json!({"reason":"already_exists"})),
            Some(json!({"field":"limit","min":1,"max":500,"got":0})),
        ];
        for code in table["$defs"]["ErrorFields"]["properties"]["error_code"]["enum"]
            .as_array()
            .unwrap()
        {
            for d in &details {
                let hint = error_hint(code.as_str().unwrap(), d.as_ref());
                for removed in super::super::boundary::REMOVED_TOOLS {
                    assert!(!hint.contains(removed), "{code}: {hint}");
                }
            }
        }
        assert!(
            error_hint("CAPTURE_NOT_RUNNING", None).contains("Ask the human to enable recording")
        );
        assert_eq!(
            error_hint(
                "INVALID_PARAMS",
                Some(&json!({"field":"limit","min":1,"max":500,"got":0}))
            ),
            "Fix `limit` (range 1..=500); got 0."
        );
    }

    /// Every daemon sentence translates to English and keeps each parameter in order.
    #[test]
    fn every_daemon_sentence_translates_with_its_parameters() {
        for (ja, en) in TEMPLATES {
            assert!(has_japanese(ja) && !has_japanese(en), "{ja} -> {en}");
            assert_eq!(ja.matches("{}").count(), en.matches("{}").count(), "{ja}");
            let mut pieces = ja.split("{}");
            let mut daemon = pieces.next().unwrap_or_default().to_owned();
            let mut n = 0;
            for piece in pieces {
                daemon.extend(["p", &n.to_string(), "x", piece]);
                n += 1;
            }
            let english = error_cause(&daemon);
            assert!(!has_japanese(&english), "{daemon} -> {english}");
            for i in 0..n {
                assert!(english.contains(&format!("p{i}x")), "{daemon} -> {english}");
            }
        }
        assert_eq!(
            error_cause("open /data/山田/a.json: No such file or directory (os error 2)"),
            "open /data/山田/a.json: No such file or directory (os error 2)"
        );
    }

    /// Translated daemon sentences keep their parameters (counts, chunk IDs, errors).
    #[test]
    fn daemon_sentences_keep_their_facts() {
        let mut body = json!({
            "discontinuities": [
                {"kind":"stream_gap","detail":"保存範囲の先頭の映像フレーム 55 枚は参照する IDR がリングから失われ復号できないため破棄しました"},
                {"kind":"stream_gap","detail":"チャンク c-42 の欠損または整合性エラー"},
                {"kind":"connection_lost","detail":"未知の文 code=7 at /dev/x"}
            ],
            "warning": "trimmed bundle committed but its parent directory could not be fsynced: EIO. 書き出しは完了しましたが、元の録画をゴミ箱に移せませんでした (lease held: b1)"
        });
        project(&mut body);
        let mut evidence = json!({
            "warning_codes": ["evidence_unavailable"],
            "warnings": ["保存済み記録の集計に失敗しました: Permission denied (os error 13)"],
            "warning_details": [{"code":"evidence_unavailable","message":"保存済み記録の集計に失敗しました: Permission denied (os error 13)"}]
        });
        project(&mut evidence);
        let expected = "Could not summarize the saved records: Permission denied (os error 13)";
        assert_eq!(evidence["warnings"][0], expected);
        assert_eq!(evidence["warning_details"][0]["message"], expected);
        let d = &body["discontinuities"];
        assert_eq!(
            d[0]["detail"],
            "Dropped 55 leading video frames whose IDR had left the ring (undecodable)."
        );
        assert_eq!(
            d[1]["detail"],
            "Chunk c-42 is missing or failed integrity checks."
        );
        assert_eq!(
            d[2]["detail"],
            "The device connection was lost. [code=7 at /dev/x]"
        );
        assert_eq!(
            body["warning"],
            "trimmed bundle committed but its parent directory could not be fsynced: EIO. Export completed, but the source bundle could not be moved to trash (lease held: b1)."
        );
    }

    #[test]
    fn warnings_follow_their_codes_and_keep_record_data() {
        let mut body = json!({
            "warning_codes": ["log_shortfall", "window_shortfall"],
            "warnings": ["ログが要求した保存時間に達していません", "要求した保存時間に達していない記録があります"],
            "warning_details": [{"code":"log_shortfall","message":"ログが要求した保存時間に達していません","details":{"note":"日本語"}}],
            "note": "調査メモ",
            "logs": [{"message":"端末ログ本文"}],
            "package_filter": null,
            "nested": [{"code":"package_not_seen","message":"パッケージ","details":{"package":"com.example"}}],
            "process_events": [{"reason":"記録された理由","hint":"記録"}]
        });
        project(&mut body);
        assert_eq!(
            body["warnings"],
            json!([
                "Logs are shorter than the requested duration.",
                "Some streams are shorter than the requested duration."
            ])
        );
        assert_eq!(
            body["warning_details"][0]["message"],
            "Logs are shorter than the requested duration."
        );
        assert_eq!(body["warning_details"][0]["details"]["note"], "日本語");
        assert_eq!(body["note"], "調査メモ");
        assert_eq!(body["logs"][0]["message"], "端末ログ本文");
        assert_eq!(body["process_events"][0]["reason"], "記録された理由");
        assert_eq!(body["process_events"][0]["hint"], "記録");
        assert!(
            body["nested"][0]["message"]
                .as_str()
                .unwrap()
                .contains("com.example")
        );
    }
}
