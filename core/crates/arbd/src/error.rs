//! Error types for the `arbd` single-writer local daemon.

use arb_adb::adb::AdbError;
use arb_adb::mock::CaptureSourceError;
use arb_adb::wire::WireError;
use arb_core::selection::SelectionError;
pub use arb_core::state::NotFoundEntity;
use arb_media::MediaError;
use arb_os::OsError;
use arb_storage::StorageError;
use serde_json::{Value, json};
use thiserror::Error;

/// JSON-RPC 2.0 standard error code: parse error.
pub const RPC_ERR_PARSE: i32 = -32_700;
/// JSON-RPC 2.0 standard error code: invalid request.
pub const RPC_ERR_INVALID_REQUEST: i32 = -32_600;
/// JSON-RPC 2.0 standard error code: method not found.
pub const RPC_ERR_METHOD_NOT_FOUND: i32 = -32_601;
/// JSON-RPC 2.0 standard error code: invalid params.
pub const RPC_ERR_INVALID_PARAMS: i32 = -32_602;
/// JSON-RPC 2.0 standard error code: internal error.
pub const RPC_ERR_INTERNAL: i32 = -32_603;
/// Application error code: resource not found.
pub const RPC_ERR_NOT_FOUND: i32 = -32_001;
/// Application error code: invalid state transition or conflict.
pub const RPC_ERR_CONFLICT: i32 = -32_002;
/// Application error code: storage pressure or I/O failure.
pub const RPC_ERR_STORAGE: i32 = -32_003;
/// Application error code: media processing failure.
pub const RPC_ERR_MEDIA: i32 = -32_004;
/// Application error code: ADB or device capture failure.
pub const RPC_ERR_ADB: i32 = -32_005;
/// Application error code: the serialized response exceeds the IPC frame limit.
pub const RPC_ERR_RESPONSE_TOO_LARGE: i32 = -32_010;

/// Errors returned by [`crate::DaemonServer`] and internal daemon subsystems.
#[non_exhaustive]
#[derive(Debug, Error)]
pub enum DaemonError {
    /// OS abstraction error (IPC, SHM, clocks, filesystem, single-instance lock).
    #[error("os error: {0}")]
    Os(#[from] OsError),
    /// Three-zone storage engine error (ring store, bundle I/O, catalog).
    #[error("storage error: {0}")]
    Storage(#[from] StorageError),
    /// Media container, codec, trim, or playback error.
    #[error("media error: {0}")]
    Media(#[from] MediaError),
    /// ADB host client or device deployment error.
    #[error("adb error: {0}")]
    Adb(#[from] AdbError),
    /// Device capture source error.
    #[error("capture source error: {0}")]
    CaptureSource(#[from] CaptureSourceError),
    /// Device wire protocol codec error.
    #[error("wire error: {0}")]
    Wire(#[from] WireError),
    /// Core 3-valued selection error.
    #[error("selection error: {0}")]
    Selection(#[from] SelectionError),
    /// JSON serialization or deserialization error.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    /// Standard I/O error.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Caller supplied invalid parameters.
    #[error("{0}")]
    InvalidParams(String),
    /// An explicit capture screenshot cannot be satisfied by live evidence.
    #[error("録画フレームを取得できません（{0}）。source: \"screencap\" を指定してください。")]
    CaptureFrameUnavailable(&'static str),
    /// An explicit output filename has an incompatible extension.
    #[error("{}", .0.hint())]
    OutputExtension(arb_os::rpc::OutputExtension, Value),
    /// The requested bundle exists but contains no video track.
    #[error("bundle {0} has no video track")]
    NoVideo(String),
    /// Atomic publication refused to replace an existing file.
    #[error("output file already exists: {0}")]
    OutputExists(std::path::PathBuf),
    /// Capture target is absent or offline.
    #[error("対象の ADB 端末が接続されていません。")]
    DeviceNotFound(Option<String>),
    /// An explicit `capture.start` target was not selectable before its deadline (#583).
    /// Nothing was persisted: the tentative serial never reached `config.json`.
    #[error("対象の ADB 端末が接続されていません。")]
    StartTargetNotFound {
        /// Serial the caller asked for.
        serial: String,
        /// Selection observed at the deadline.
        selection: arb_core::device::DeviceSelectionOutcome,
        /// Whether a requested `wait_connected` deadline expired.
        wait_timed_out: bool,
    },
    /// `capture.start` would replace or race an existing session or device reservation.
    #[error("conflict: {reason}")]
    CaptureConflict {
        /// Stable reason (`different_active_serial` or `attach_in_progress`).
        reason: &'static str,
        /// Serial of the session that keeps recording, if any.
        active_serial: Option<String>,
        /// Serial the caller asked for, if any.
        requested_serial: Option<String>,
    },
    /// Requested entity was not found.
    #[error("{detail}")]
    NotFound {
        /// Kind of resource requested by the caller.
        entity: NotFoundEntity,
        /// Diagnostic for the missing resource.
        detail: String,
    },
    /// The requested index is outside the overview tap list.
    #[error("tap_index {got} out of range (bundle has {overview_tap_count} overview taps)")]
    TapIndexOutOfRange {
        /// Rejected index.
        got: usize,
        /// Number of taps available in the overview.
        overview_tap_count: usize,
        /// Number of overview `injected_inputs[]` (adb commands), the alternative to taps.
        injected_input_count: usize,
    },
    /// `injected_index` names no usable overview `injected_inputs[]` row.
    #[error("{}", .reason.describe(*.got, *.injected_input_count))]
    InjectedIndexUnusable {
        /// Rejected index.
        got: usize,
        /// Number of overview `injected_inputs[]`.
        injected_input_count: usize,
        /// Indices whose row has video-pixel coordinates.
        coordinate_indices: Vec<usize>,
        /// Why the row cannot be used.
        reason: InjectedIndexReason,
    },
    /// A required packaged artifact is missing.
    #[error("{0}")]
    InstallationIncomplete(String),
    /// An explicit output root failed its write probe before a job was created.
    #[error("保存先に書き込めません: {dest_dir}")]
    OutputDirUnusable {
        /// Rejected directory.
        dest_dir: std::path::PathBuf,
        /// Normalized cause of rejection.
        kind: arb_core::save_failure::SaveFailureIoKind,
    },
    /// The union of protected chunks would exceed the configured ring byte budget.
    #[error("保存ジョブの pin がリング予算を超えます")]
    PinBudget {
        /// Projected fraction including the requested window.
        pinned_fraction: f64,
        /// Configured maximum.
        max_fraction: f64,
        /// Jobs holding evidence for recovery.
        failed_save_jobs: usize,
    },
    /// Required materialization data is missing.
    #[error("{0}")]
    SaveFailed(String),
    /// No recording or retained buffer is available for a manual save.
    #[error("録画が停止しており、保存できる記録がありません。")]
    CaptureNotRunning,
    /// Requested operation conflicts with current daemon state.
    #[error("conflict: {0}")]
    Conflict(String),
    /// Requested RPC method does not exist.
    #[error("method not found: {0}")]
    MethodNotFound(String),
    /// Internal runtime error.
    #[error("internal error: {0}")]
    Internal(String),
}

/// Public RPC failure with a separate diagnostic cause.
#[derive(Debug)]
pub struct ClassifiedError {
    /// Stable application label.
    pub code: &'static str,
    /// JSON-RPC numeric code used by existing clients.
    pub rpc_code: i32,
    /// Message suitable for display to the caller.
    pub user_message: String,
    /// Structured context for this failure.
    pub details: Value,
    /// Internal diagnostic, separate from the public message.
    pub cause: Option<String>,
}

fn not_found_feedback(entity: NotFoundEntity) -> (&'static str, &'static str) {
    match entity {
        NotFoundEntity::Bundle => ("BUNDLE_NOT_FOUND", "指定された対象が見つかりません。"),
        NotFoundEntity::Job => ("JOB_NOT_FOUND", "指定された保存ジョブが見つかりません。"),
        NotFoundEntity::Lease => ("LEASE_NOT_FOUND", "指定されたリースが見つかりません。"),
        NotFoundEntity::Viewport => (
            "VIEWPORT_NOT_FOUND",
            "指定されたビューポートが見つかりません。",
        ),
    }
}

/// Why an `injected_index` cannot be cropped.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InjectedIndexReason {
    /// The index is past the end of `injected_inputs[]`.
    OutOfRange,
    /// The command (for example a `keyevent`) has no screen coordinates.
    NoCoordinates {
        /// Command `kind`.
        kind: String,
    },
    /// The command has display coordinates the video cannot be mapped from.
    Unmapped {
        /// Command `kind`.
        kind: String,
    },
}

impl InjectedIndexReason {
    fn describe(&self, got: usize, count: usize) -> String {
        match self {
            Self::OutOfRange => {
                format!("injected_index {got} out of range for {count} injected_inputs")
            }
            Self::NoCoordinates { kind } => {
                format!("injected_inputs[{got}] (kind: \"{kind}\") has no screen coordinates")
            }
            Self::Unmapped { kind } => format!(
                "injected_inputs[{got}] (kind: \"{kind}\") cannot be mapped to video pixels; pass display_width/display_height"
            ),
        }
    }

    fn kind(&self) -> Option<&str> {
        match self {
            Self::OutOfRange => None,
            Self::NoCoordinates { kind } | Self::Unmapped { kind } => Some(kind),
        }
    }
}

impl DaemonError {
    /// Classifies a failure once for all RPC consumers.
    #[must_use]
    pub fn classify(&self) -> ClassifiedError {
        let (rpc_code, label, message) = self.public_error_kind();
        let (details, cause) = self.diagnostics();
        ClassifiedError {
            code: label.unwrap_or_else(|| arb_os::rpc::error_label(rpc_code)),
            rpc_code,
            user_message: self.public_message(message),
            details,
            cause,
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive RPC error mapping table"
    )]
    fn public_error_kind(&self) -> (i32, Option<&'static str>, &'static str) {
        use arb_core::state::{BundleLifecycleState, StateTransitionError};
        match self {
            Self::OutputDirUnusable { .. } => (
                RPC_ERR_INVALID_PARAMS,
                Some("OUTPUT_DIR_UNUSABLE"),
                "保存先ディレクトリに書き込めません。",
            ),
            Self::PinBudget { .. } => (
                RPC_ERR_STORAGE,
                Some("STORAGE_PRESSURE"),
                "保存ジョブの pin がリング予算を超えます。",
            ),
            Self::DeviceNotFound(_) | Self::StartTargetNotFound { .. } => (
                RPC_ERR_NOT_FOUND,
                Some("DEVICE_NOT_FOUND"),
                "対象の ADB 端末が接続されていません。",
            ),
            Self::NoVideo(_) => (
                RPC_ERR_INVALID_PARAMS,
                Some("NO_VIDEO"),
                "このバンドルには映像トラックがありません。",
            ),
            Self::OutputExists(_) => (RPC_ERR_CONFLICT, None, "保存先に同名のファイルがあります。"),
            Self::MethodNotFound(_) => (
                RPC_ERR_METHOD_NOT_FOUND,
                None,
                "このデーモンは指定された操作に対応していません。",
            ),
            Self::Storage(StorageError::NotFound { entity, .. })
            | Self::NotFound { entity, .. } => {
                let (label, message) = not_found_feedback(*entity);
                (RPC_ERR_NOT_FOUND, Some(label), message)
            }
            Self::TapIndexOutOfRange { .. } => (
                RPC_ERR_INVALID_PARAMS,
                None,
                "指定されたタップ番号が範囲外です。",
            ),
            Self::InstallationIncomplete(_) => (
                RPC_ERR_NOT_FOUND,
                Some("INSTALLATION_INCOMPLETE"),
                "端末での記録に必要な JAR が見つかりません。",
            ),
            Self::SaveFailed(_) | Self::Storage(StorageError::MissingSaveData(_)) => (
                RPC_ERR_NOT_FOUND,
                Some("SAVE_FAILED"),
                "保存に必要な内部データが見つかりません。",
            ),
            Self::OutputExtension(..)
            | Self::CaptureFrameUnavailable(_)
            | Self::InvalidParams(_)
            | Self::InjectedIndexUnusable { .. }
            | Self::Selection(_)
            | Self::Media(
                MediaError::InvalidFrameRange { .. } | MediaError::FrameOutOfRange { .. },
            )
            | Self::Storage(
                StorageError::InvalidArgument { .. } | StorageError::ConfigValidation(_),
            ) => (
                RPC_ERR_INVALID_PARAMS,
                None,
                "指定された引数を確認してください。",
            ),
            Self::Storage(StorageError::StateTransition(
                StateTransitionError::InvalidBundleTransition { from, to },
            )) if from == to && *to == BundleLifecycleState::Trashed => (
                RPC_ERR_CONFLICT,
                Some("ALREADY_TRASHED"),
                "このバンドルは既にごみ箱にあります。",
            ),
            Self::Storage(StorageError::StateTransition(
                StateTransitionError::InvalidBundleTransition { from, to },
            )) if from == to && *to == BundleLifecycleState::Active => (
                RPC_ERR_CONFLICT,
                Some("ALREADY_ACTIVE"),
                "このバンドルは既に復元されています。",
            ),
            Self::CaptureNotRunning => (
                RPC_ERR_CONFLICT,
                Some("CAPTURE_NOT_RUNNING"),
                "録画が停止しており、保存できる記録がありません。",
            ),
            Self::Storage(StorageError::StateTransition(_))
            | Self::Conflict(_)
            | Self::CaptureConflict { .. } => (
                RPC_ERR_CONFLICT,
                None,
                "現在の状態ではこの操作を実行できません。",
            ),
            Self::Storage(_) => (
                RPC_ERR_STORAGE,
                None,
                "保存データを読み書きできませんでした。",
            ),
            Self::Media(MediaError::Io(err)) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                (RPC_ERR_CONFLICT, None, "保存先に同名のファイルがあります。")
            }
            Self::Media(MediaError::VideoDurationIntegrity(_)) => (
                RPC_ERR_MEDIA,
                Some("VIDEO_DURATION_INTEGRITY"),
                "映像トラックの再生尺を検証できないため、書き出しを中止しました。",
            ),
            Self::Media(_) => (RPC_ERR_MEDIA, None, "メディアを処理できませんでした。"),
            Self::Adb(_) | Self::CaptureSource(_) | Self::Wire(_) => {
                (RPC_ERR_ADB, None, "端末との通信に失敗しました。")
            }
            Self::Os(_) | Self::Json(_) | Self::Io(_) | Self::Internal(_) => (
                RPC_ERR_INTERNAL,
                None,
                "デーモンが操作を完了できませんでした。",
            ),
        }
    }

    fn diagnostics(&self) -> (Value, Option<String>) {
        let details = match self {
            Self::CaptureNotRunning => return (json!({}), None),
            Self::OutputExtension(_, details) => return (details.clone(), None),
            Self::OutputDirUnusable { dest_dir, kind } => {
                return (
                    json!({"dest_dir":dest_dir,"os_error_kind":kind,"stage":"preflight"}),
                    None,
                );
            }
            Self::PinBudget {
                pinned_fraction,
                max_fraction,
                failed_save_jobs,
            } => {
                return (
                    json!({"pinned_fraction":pinned_fraction,"max_fraction":max_fraction,"failed_save_jobs":failed_save_jobs}),
                    None,
                );
            }
            Self::DeviceNotFound(serial) => return (json!({"serial": serial}), None),
            Self::StartTargetNotFound {
                serial,
                selection,
                wait_timed_out,
            } => {
                let mut selection = json!(selection);
                if selection.get("other_online_serials").is_none() {
                    selection["other_online_serials"] = json!([]);
                }
                return (
                    json!({"serial": serial, "selection": selection, "config_changed": {},
                        "wait_timed_out": wait_timed_out}),
                    None,
                );
            }
            Self::CaptureConflict {
                reason,
                active_serial,
                requested_serial,
            } => {
                return (
                    json!({"reason": reason, "active_serial": active_serial,
                        "requested_serial": requested_serial, "config_changed": {}}),
                    None,
                );
            }
            Self::CaptureFrameUnavailable(reason) => {
                return (
                    json!({"reason":reason,"suggested_source":"screencap"}),
                    None,
                );
            }
            Self::NoVideo(id) => return (json!({"bundle_id": id}), None),
            Self::OutputExists(path) => {
                return (json!({"path": path, "reason": "already_exists"}), None);
            }
            Self::TapIndexOutOfRange {
                got,
                overview_tap_count,
                injected_input_count,
            } => json!({
                "field": "tap_index", "got": got, "overview_tap_count": overview_tap_count,
                "allowed_max": overview_tap_count.checked_sub(1),
                "injected_input_count": injected_input_count
            }),
            Self::InjectedIndexUnusable {
                got,
                injected_input_count,
                coordinate_indices,
                reason,
            } => json!({
                "field": "injected_index", "got": got,
                "injected_input_count": injected_input_count,
                "allowed_max": injected_input_count.checked_sub(1),
                "kind": reason.kind(),
                "coordinate_indices": coordinate_indices
            }),
            _ => json!({}),
        };
        let cause = self.public_cause();
        (details, (!cause.is_empty()).then_some(cause))
    }

    fn public_message(&self, message: &str) -> String {
        match self {
            Self::CaptureFrameUnavailable(_) => self.to_string(),
            Self::OutputExtension(format, _) => format.hint().to_owned(),
            // Parameter validation explains the rejected field/type/range to the caller.
            Self::InjectedIndexUnusable { .. } => format!("{message} {self}."),
            Self::InvalidParams(reason)
                if !reason.is_empty()
                    && !["error:", "not found:", "conflict:"]
                        .iter()
                        .any(|prefix| reason.contains(prefix)) =>
            {
                format!("{message} {reason}")
            }
            _ => message.to_owned(),
        }
    }

    fn public_cause(&self) -> String {
        const PREFIXES: &[&str] = &[
            "os error:",
            "storage error:",
            "media error:",
            "adb error:",
            "wire error:",
            "json error:",
            "io error:",
            "i/o error:",
            "selection error:",
            "capture source error:",
            "capture transport I/O error:",
            "wire I/O error:",
            "wire protocol error:",
            "scrcpy tunnel error:",
            "not found:",
            "conflict:",
            "internal error:",
            "state transition error:",
            "method not found:",
        ];
        // Keep operation/path context from the inner error while stripping display wrappers.
        let text = self.to_string();
        let mut cause = text.trim();
        while let Some(rest) = PREFIXES.iter().find_map(|p| cause.strip_prefix(p)) {
            cause = rest.trim_start();
        }
        cause.to_owned()
    }

    pub(crate) fn into_response(self, id: Value) -> crate::protocol::RpcResponse {
        let ClassifiedError {
            code,
            rpc_code,
            user_message,
            mut details,
            cause,
        } = self.classify();
        if let Some(cause) = cause {
            details["cause"] = Value::String(cause);
        }
        let (kind, hint, retryable) =
            arb_os::rpc::error_guidance_with_details(code, Some(&details));
        let mut response = crate::protocol::RpcResponse::err(id, rpc_code, user_message);
        if let Some(error) = &mut response.error {
            error.data = Some(
                json!({"error_code":code,"kind":kind,"hint":hint,"retryable":retryable,"details":details}),
            );
        }
        response
    }

    /// Maps this error to a stable JSON-RPC 2.0 numeric error code.
    #[must_use]
    pub fn rpc_code(&self) -> i32 {
        self.classify().rpc_code
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    proptest::proptest! {
        #[test]
        fn daemon_errors_have_public_messages_without_internal_prefixes(suffix in ".{0,32}") {
            check_public_messages(&format!("storage error: {suffix}"));
        }
    }

    fn check_public_messages(reason: &str) {
        let io = || std::io::Error::other(reason.to_owned());
        let errors = [
            DaemonError::Os(OsError::ClockOverflow { clock: "clock" }),
            StorageError::CatalogPoisoned.into(),
            StorageError::StateTransition(
                arb_core::state::StateTransitionError::EmptyDestinationPath,
            )
            .into(),
            MediaError::Io(io()).into(),
            AdbError::AdbNotFound.into(),
            CaptureSourceError::Io(io()).into(),
            WireError::Io(io()).into(),
            SelectionError::FrameNotFound { frame_index: 0 }.into(),
            serde_json::from_str::<bool>("?").unwrap_err().into(),
            io().into(),
            DaemonError::InvalidParams(reason.into()),
            DaemonError::NotFound {
                entity: NotFoundEntity::Bundle,
                detail: reason.into(),
            },
            DaemonError::NotFound {
                entity: NotFoundEntity::Job,
                detail: reason.into(),
            },
            DaemonError::NotFound {
                entity: NotFoundEntity::Lease,
                detail: reason.into(),
            },
            DaemonError::NotFound {
                entity: NotFoundEntity::Viewport,
                detail: reason.into(),
            },
            DaemonError::TapIndexOutOfRange {
                got: 3,
                overview_tap_count: 2,
                injected_input_count: 0,
            },
            DaemonError::InjectedIndexUnusable {
                got: 1,
                injected_input_count: 2,
                coordinate_indices: vec![0],
                reason: InjectedIndexReason::NoCoordinates {
                    kind: "keyevent".into(),
                },
            },
            DaemonError::InstallationIncomplete(reason.into()),
            DaemonError::SaveFailed(reason.into()),
            StorageError::MissingSaveData(reason.into()).into(),
            DaemonError::CaptureNotRunning,
            DaemonError::Conflict(reason.into()),
            DaemonError::MethodNotFound(reason.into()),
            DaemonError::Internal(reason.into()),
            DaemonError::NoVideo("logs-only".into()),
            DaemonError::DeviceNotFound(Some("serial".into())),
            DaemonError::OutputExists("fixture.png".into()),
            StorageError::NotFound {
                entity: arb_core::state::NotFoundEntity::Bundle,
                id: "fixture".into(),
            }
            .into(),
        ];
        for err in errors {
            let message = err.classify().user_message;
            let response = err.into_response(1.into()).error.unwrap();
            assert_eq!(response.message, message);
            let details = response.data.unwrap()["details"].to_string();
            assert_ne!(message.trim(), "");
            for prefix in [
                "os error:",
                "storage error:",
                "media error:",
                "adb error:",
                "wire error:",
                "json error:",
                "io error:",
                "i/o error:",
                "selection error:",
                "capture source error:",
                "not found:",
                "conflict:",
                "internal error:",
                "state transition error:",
                "method not found:",
            ] {
                assert!(!message.contains(prefix), "{message}");
                assert!(!details.contains(prefix), "{details}");
            }
        }
    }
}
