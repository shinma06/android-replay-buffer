#![forbid(unsafe_code)]
#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI binary prints command output and diagnostics to stdio"
)]

//! Scriptable CLI client (`arb-cli`) communicating with `arbd` strictly over local IPC + SHM.

mod bundle_page;
mod mcp;
#[cfg(test)]
mod pdd_contract_tables;
use arb_os::rpc;
mod upgrade;

use std::env;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use arb_core::config::CaptureMode;
use arb_core::device::validate_adb_serial;
use arb_os::paths::ArbPaths;
use arb_os::shm::ShmFrameRingReader;
use serde_json::{Value, json};

use crate::rpc::{
    AutoStartMode, RpcClient, RpcClientError, auto_start_timeout, spawn_daemon_process,
    wait_for_daemon,
};

// Exit codes documented in `--help` (R3 S17).
const EXIT_GENERAL_ERROR: u8 = 1;
const EXIT_USAGE_ERROR: u8 = 2;
const EXIT_SAVE_FAILED_RETRYABLE: u8 = 3;
const EXIT_NOT_FOUND: u8 = 4;
const EXIT_CONFLICT: u8 = 5;

// JSON-RPC 2.0 error codes returned by `arbd`.
const RPC_ERR_PARSE: i32 = -32_700;
const RPC_ERR_INVALID_REQUEST: i32 = -32_600;
const RPC_ERR_METHOD_NOT_FOUND: i32 = -32_601;
const RPC_ERR_INVALID_PARAMS: i32 = -32_602;
const RPC_ERR_NOT_FOUND: i32 = -32_001;
const RPC_ERR_CONFLICT: i32 = -32_002;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
    Human,
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliError {
    exit_code: u8,
    rpc_code: Option<i32>,
    error_code: Option<String>,
    details: Option<Value>,
    message: String,
    already_emitted: bool,
}

impl CliError {
    fn usage(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_USAGE_ERROR,
            rpc_code: None,
            details: None,
            error_code: None,
            message: message.into(),
            already_emitted: false,
        }
    }

    fn general(message: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_GENERAL_ERROR,
            rpc_code: None,
            details: None,
            error_code: None,
            message: message.into(),
            already_emitted: false,
        }
    }

    fn save_failed_already_emitted() -> Self {
        Self {
            exit_code: EXIT_SAVE_FAILED_RETRYABLE,
            rpc_code: None,
            details: None,
            error_code: None,
            message: "save failed (retryable); see emitted job status".to_owned(),
            already_emitted: true,
        }
    }

    fn from_rpc(err: RpcClientError) -> Self {
        let (code, message, error_code, details) = match err {
            RpcClientError::Rpc {
                code,
                message,
                error_code,
                details,
            } => (code, message, error_code, details),
            RpcClientError::Rejected { code, message } => (code, message, None, None),
            other => return Self::general(other.to_string()),
        };
        Self {
            exit_code: exit_code_for_rpc(code),
            rpc_code: Some(code),
            error_code: Some(error_code.unwrap_or_else(|| arb_os::rpc::error_label(code).into())),
            message,
            details,
            already_emitted: false,
        }
    }
}

const fn exit_code_for_rpc(code: i32) -> u8 {
    match code {
        RPC_ERR_PARSE
        | RPC_ERR_INVALID_REQUEST
        | RPC_ERR_METHOD_NOT_FOUND
        | RPC_ERR_INVALID_PARAMS => EXIT_USAGE_ERROR,
        RPC_ERR_NOT_FOUND => EXIT_NOT_FOUND,
        RPC_ERR_CONFLICT => EXIT_CONFLICT,
        _ => EXIT_GENERAL_ERROR,
    }
}

#[derive(Debug, Clone)]
struct GlobalOptions {
    data_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
    output: OutputFormat,
    auto_start: AutoStartMode,
    upgrade_if_needed: bool,
}

impl Default for GlobalOptions {
    fn default() -> Self {
        Self {
            data_dir: None,
            cache_dir: None,
            runtime_dir: None,
            output: OutputFormat::Human,
            auto_start: AutoStartMode::Disabled,
            upgrade_if_needed: false,
        }
    }
}

impl GlobalOptions {
    fn resolve_paths(&self) -> Result<ArbPaths, CliError> {
        let mut paths = ArbPaths::resolve().map_err(|e| CliError::general(e.to_string()))?;
        if let Some(d) = &self.data_dir {
            paths.data_dir = absolutize_path(d)?;
        }
        if let Some(c) = &self.cache_dir {
            paths.cache_dir = absolutize_path(c)?;
        }
        if let Some(r) = &self.runtime_dir {
            paths.runtime_dir = absolutize_path(r)?;
        }
        Ok(paths)
    }
}

/// Resolves a relative path against the CLI's current working directory without requiring the
/// target to exist yet (R3 M8).
fn absolutize_path(path: &Path) -> Result<PathBuf, CliError> {
    let absolute = std::path::absolute(path).map_err(|err| {
        CliError::usage(format!(
            "cannot resolve path `{}` against current directory: {err}",
            path.display()
        ))
    })?;
    Ok(lexically_normalize(&absolute))
}

/// Resolves `.` and `..` segments textually on every OS. `std::path::absolute` keeps `..` on
/// POSIX but resolves it on Windows; arbd rejects `..` outright, so the CLI normalizes first to
/// behave identically on Linux, macOS and Windows.
fn lexically_normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                // Never pop past the root / prefix.
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Absolutizes a `bundle-id-or-path` argument when it looks like a filesystem path (contains a
/// path separator, starts with `.`, is already absolute, or exists on disk as a directory),
/// leaving catalog bundle IDs untouched (R3 M8).
fn absolutize_bundle_target(target: &str) -> Result<String, CliError> {
    let path = Path::new(target);
    let is_path_like = target.contains('/')
        || target.contains('\\')
        || target.starts_with('.')
        || path.is_absolute()
        || path.is_dir();
    if !is_path_like {
        return Ok(target.to_owned());
    }
    let abs = absolutize_path(path)?;
    Ok(abs.to_string_lossy().into_owned())
}

/// Where `png` writes: an explicit new file, or an automatically named file in a directory.
/// Neither form replaces an existing file (same contract as MCP `arb_export_frame_png`).
#[derive(Debug, Clone, PartialEq, Eq)]
enum PngDest {
    File(PathBuf),
    Dir(PathBuf),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CommandSpec {
    Help,
    Version,
    Status,
    DaemonStart,
    DaemonStop,
    PrepareUpgrade {
        start: AutoStartMode,
    },
    Devices,
    CaptureStart {
        serial: Option<String>,
        capture_mode: Option<CaptureMode>,
        companion_jar: Option<PathBuf>,
        scrcpy_jar: Option<PathBuf>,
        max_size: Option<u32>,
        max_fps: Option<u32>,
        video_bit_rate: Option<u32>,
        audio_enabled: Option<bool>,
        logcat_enabled: bool,
        input_enabled: bool,
        heartbeat_ms: Option<u32>,
        wait_connected: bool,
        wait_timeout_ms: u64,
    },
    CaptureStop,
    Save {
        seconds: Option<u64>,
        dest: Option<PathBuf>,
        drain_timeout_ms: Option<u64>,
    },
    SaveLogs {
        note: Option<String>,
        window_secs: Option<u64>,
        dest: Option<PathBuf>,
        drain_timeout_ms: Option<u64>,
    },
    Screenshot {
        source: String,
        serial: Option<String>,
        out: Option<PathBuf>,
        out_dir: Option<PathBuf>,
        overwrite: bool,
    },
    ConfigGet,
    ConfigSet {
        patch: Value,
    },
    JobsList {
        state: arb_core::state::SaveJobFilter,
    },
    JobsRetry {
        job_id: String,
    },
    JobsRetarget {
        job_id: String,
        dest: Option<PathBuf>,
    },
    JobsDiscard {
        job_id: String,
    },
    BundlesList {
        state: Option<String>,
        limit: Option<usize>,
        cursor: Option<String>,
    },
    BundlesOpen {
        target: String,
        holder_pid: Option<u32>,
    },
    BundlesClose {
        lease_id: String,
    },
    BundlesTrash {
        bundle_id: String,
    },
    BundlesRestore {
        bundle_id: String,
    },
    BundlesGc {
        ignore_grace: bool,
        dry_run: bool,
    },
    BundlesForget {
        bundle_id: Option<String>,
        all_missing: bool,
    },
    Logs {
        params: Value,
    },
    Inspect {
        target: String,
    },
    Trim {
        target: String,
        in_frame: Option<u64>,
        out_frame: Option<u64>,
        in_time_ns: Option<u64>,
        out_time_ns: Option<u64>,
        dest: Option<PathBuf>,
        burn_taps: bool,
        include_share_mp4: bool,
        trash_original: bool,
    },
    ShareMp4 {
        target: String,
        in_frame: Option<u64>,
        out_frame: Option<u64>,
        in_time_ns: Option<u64>,
        out_time_ns: Option<u64>,
        out: Option<PathBuf>,
        dest: Option<PathBuf>,
        keep_bundle: bool,
        burn_taps: bool,
        trash_original: bool,
    },
    Png {
        target: String,
        frame: u64,
        dest: PngDest,
    },
    ScrubBench {
        target: String,
        frame: Option<u64>,
    },
    Mcp,
}

fn format_error(output: OutputFormat, err: &CliError) -> String {
    match output {
        OutputFormat::Json => {
            let mut data =
                json!({"code":err.rpc_code,"exit_code":err.exit_code,"message":err.message});
            if let Some(label) = &err.error_code {
                let (kind, hint, retryable) =
                    arb_os::rpc::error_guidance_with_details(label, err.details.as_ref());
                data["rpc_code"] = json!(err.rpc_code);
                data["error_code"] = json!(label);
                data["kind"] = json!(kind);
                data["hint"] = json!(hint);
                data["retryable"] = json!(retryable);
            }
            if let Some(details) = &err.details {
                data["details"] = details.clone();
            }
            json!({"error":data}).to_string()
        }
        OutputFormat::Human => format!("error: {}", err.message),
    }
}

fn main() -> ExitCode {
    let raw_args: Vec<String> = env::args().skip(1).collect();
    let json_requested = raw_args.iter().any(|arg| arg == "--json");
    let output_hint = if json_requested {
        OutputFormat::Json
    } else {
        OutputFormat::Human
    };

    match parse_args(&raw_args).and_then(|(opts, cmd)| execute(&opts, cmd)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            if !err.already_emitted {
                eprintln!("{}", format_error(output_hint, &err));
            }
            ExitCode::from(err.exit_code)
        }
    }
}

fn parse_args(args: &[String]) -> Result<(GlobalOptions, CommandSpec), CliError> {
    let mut opts = GlobalOptions::default();
    let mut rest: Vec<String> = Vec::with_capacity(args.len());
    let mut i = 0_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--data-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliError::usage("--data-dir requires a path"))?;
                opts.data_dir = Some(absolutize_path(Path::new(val))?);
                i += 2;
            }
            "--cache-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliError::usage("--cache-dir requires a path"))?;
                opts.cache_dir = Some(absolutize_path(Path::new(val))?);
                i += 2;
            }
            "--runtime-dir" => {
                let val = args
                    .get(i + 1)
                    .ok_or_else(|| CliError::usage("--runtime-dir requires a path"))?;
                opts.runtime_dir = Some(absolutize_path(Path::new(val))?);
                i += 2;
            }
            "--json" => {
                opts.output = OutputFormat::Json;
                i += 1;
            }
            "--upgrade-if-needed" => {
                opts.upgrade_if_needed = true;
                i += 1;
            }
            "--auto-start" => {
                opts.auto_start = AutoStartMode::Enabled;
                i += 1;
            }
            _ => {
                rest.push(args[i].clone());
                i += 1;
            }
        }
    }

    if rest.is_empty() || matches!(rest[0].as_str(), "-h" | "--help" | "help") {
        return Ok((opts, CommandSpec::Help));
    }
    if matches!(rest[0].as_str(), "-V" | "--version") {
        return Ok((opts, CommandSpec::Version));
    }

    let cmd = match rest[0].as_str() {
        "status" => CommandSpec::Status,
        "devices" => CommandSpec::Devices,
        "daemon" => parse_daemon_cmd(&rest[1..])?,
        "capture" => parse_capture_cmd(&rest[1..])?,
        "capture-start" => parse_capture_start_flags(&rest[1..])?,
        "save" => parse_save_cmd(&rest[1..])?,
        "save-logs" => parse_save_logs_cmd(&rest[1..])?,
        "screenshot" => parse_screenshot_cmd(&rest[1..])?,
        "config" => parse_config_cmd(&rest[1..])?,
        "jobs" => parse_jobs_cmd(&rest[1..])?,
        "gc" => parse_gc(&rest[1..])?,
        "logs" => parse_logs(&rest[1..])?,
        "bundles" => parse_bundles_cmd(&rest[1..])?,
        "inspect" => {
            let raw = rest
                .get(1)
                .ok_or_else(|| CliError::usage("inspect requires <bundle-id-or-path>"))?;
            CommandSpec::Inspect {
                target: absolutize_bundle_target(raw)?,
            }
        }
        "trim" => parse_trim_cmd(&rest[1..])?,
        "share-mp4" => parse_share_mp4_cmd(&rest[1..])?,
        "png" | "export-png" => parse_png_cmd(&rest[1..])?,
        "scrub-bench" => parse_scrub_bench_cmd(&rest[1..])?,
        "mcp" => {
            if rest.len() > 1 {
                return Err(CliError::usage(format!(
                    "unknown mcp argument `{}` (usage: arb-cli mcp)",
                    rest[1]
                )));
            }
            CommandSpec::Mcp
        }
        other => {
            return Err(CliError::usage(format!(
                "unknown subcommand `{other}` (run with --help)"
            )));
        }
    };

    Ok((opts, cmd))
}

fn parse_daemon_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    match args.first().map(String::as_str) {
        Some("start") => Ok(CommandSpec::DaemonStart),
        Some("prepare-upgrade") if args.len() == 1 || args[1..] == ["--start"] => {
            Ok(CommandSpec::PrepareUpgrade {
                start: if args.len() == 2 {
                    AutoStartMode::Enabled
                } else {
                    AutoStartMode::Disabled
                },
            })
        }
        Some("stop") => Ok(CommandSpec::DaemonStop),
        other => Err(CliError::usage(format!(
            "usage: arb-cli daemon <start|stop> (got {other:?})"
        ))),
    }
}

fn parse_capture_mode(raw: &str, flag: &str) -> Result<CaptureMode, CliError> {
    match raw {
        "video_and_logs" => Ok(CaptureMode::VideoAndLogs),
        "logs_only" => Ok(CaptureMode::LogsOnly),
        _ => Err(CliError::usage(format!(
            "{flag} expects `video_and_logs` or `logs_only`, got `{raw}`"
        ))),
    }
}

fn parse_capture_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    match args.first().map(String::as_str) {
        Some("stop") => Ok(CommandSpec::CaptureStop),
        Some("start") => parse_capture_start_flags(&args[1..]),
        other => Err(CliError::usage(format!(
            "usage: arb-cli capture <start|stop> (got {other:?})"
        ))),
    }
}

fn parse_capture_start_flags(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut serial = None;
    let mut capture_mode = None;
    let mut companion_jar = None;
    let mut scrcpy_jar = None;
    let mut max_size = None;
    let mut max_fps = None;
    let mut video_bit_rate = None;
    // `None` = defer to the persisted `config.audio_enabled` (GUI/CLI/MCP parity).
    let mut audio_enabled: Option<bool> = None;
    let mut logcat_enabled = true;
    let mut input_enabled = true;
    let mut heartbeat_ms = None;
    let mut wait_connected = false;
    let mut wait_timeout_ms = 5000;

    let mut i = 0_usize;
    while i < args.len() {
        match args[i].as_str() {
            "--serial" => {
                let raw = require_val(args, i, "--serial")?;
                validate_adb_serial(raw).map_err(|err| CliError::usage(err.to_string()))?;
                serial = Some(raw.to_owned());
                i += 2;
            }
            "--mode" | "--capture-mode" => {
                let flag = args[i].as_str();
                let raw = require_val(args, i, flag)?;
                capture_mode = Some(parse_capture_mode(raw, flag)?);
                i += 2;
            }
            "--companion-jar" => {
                companion_jar = Some(absolutize_path(Path::new(require_val(
                    args,
                    i,
                    "--companion-jar",
                )?))?);
                i += 2;
            }
            "--scrcpy-jar" => {
                scrcpy_jar = Some(absolutize_path(Path::new(require_val(
                    args,
                    i,
                    "--scrcpy-jar",
                )?))?);
                i += 2;
            }
            flag @ ("--max-size" | "--max-fps" | "--video-bit-rate" | "--heartbeat-ms"
            | "--wait-timeout-ms") => {
                let value = parse_u32(require_val(args, i, flag)?, flag)?;
                match flag {
                    "--max-size" => max_size = Some(value),
                    "--max-fps" => max_fps = Some(value),
                    "--video-bit-rate" => video_bit_rate = Some(value),
                    "--heartbeat-ms" => heartbeat_ms = Some(value),
                    _ if value <= 30_000 => wait_timeout_ms = u64::from(value),
                    _ => {
                        return Err(CliError::usage(
                            "--wait-timeout-ms は 30000 以下で指定してください",
                        ));
                    }
                }
                i += 2;
            }
            "--wait-connected" => {
                wait_connected = true;
                i += 1;
            }
            "--no-audio" => {
                audio_enabled = Some(false);
                i += 1;
            }
            "--no-logcat" => {
                logcat_enabled = false;
                i += 1;
            }
            "--no-input" => {
                input_enabled = false;
                i += 1;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown capture start option `{other}`"
                )));
            }
        }
    }

    Ok(CommandSpec::CaptureStart {
        serial,
        capture_mode,
        companion_jar,
        scrcpy_jar,
        max_size,
        max_fps,
        video_bit_rate,
        audio_enabled,
        logcat_enabled,
        input_enabled,
        heartbeat_ms,
        wait_connected,
        wait_timeout_ms,
    })
}

fn parse_save_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    // `None` = defer to the persisted `config.save_window_secs` (GUI/CLI/MCP parity).
    let mut seconds: Option<u64> = None;
    let mut dest = None;
    let mut drain_timeout_ms = None;
    let mut i = 0_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--seconds" => {
                seconds = Some(parse_u64(require_val(args, i, "--seconds")?, "--seconds")?);
                i += 2;
            }
            "--dest" => {
                dest = Some(absolutize_path(Path::new(require_val(args, i, "--dest")?))?);
                i += 2;
            }
            "--drain-timeout-ms" => {
                drain_timeout_ms = Some(parse_u64(
                    require_val(args, i, "--drain-timeout-ms")?,
                    "--drain-timeout-ms",
                )?);
                i += 2;
            }
            other => return Err(CliError::usage(format!("unknown save option `{other}`"))),
        }
    }

    Ok(CommandSpec::Save {
        seconds,
        dest,
        drain_timeout_ms,
    })
}

fn parse_save_logs_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut note = None;
    let mut window_secs = None;
    let mut dest = None;
    let mut drain_timeout_ms = None;
    let mut i = 0_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--seconds" | "--window-secs" => {
                let flag = args[i].as_str();
                window_secs = Some(parse_u64(require_val(args, i, flag)?, flag)?);
                i += 2;
            }
            "--note" | "--memo" => {
                note = Some(require_val(args, i, &args[i])?.to_owned());
                i += 2;
            }
            "--dest" => {
                dest = Some(absolutize_path(Path::new(require_val(args, i, "--dest")?))?);
                i += 2;
            }
            "--drain-timeout-ms" => {
                drain_timeout_ms = Some(parse_u64(
                    require_val(args, i, "--drain-timeout-ms")?,
                    "--drain-timeout-ms",
                )?);
                i += 2;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown save-logs option `{other}`"
                )));
            }
        }
    }

    Ok(CommandSpec::SaveLogs {
        note,
        window_secs,
        dest,
        drain_timeout_ms,
    })
}

fn export_output_path(
    raw: &str,
    format: arb_os::rpc::OutputExtension,
) -> Result<PathBuf, CliError> {
    let path = Path::new(raw);
    if let Some(details) = format.error(path) {
        return Err(CliError {
            rpc_code: Some(RPC_ERR_INVALID_PARAMS),
            error_code: Some("INVALID_PARAMS".into()),
            details: Some(details),
            ..CliError::usage(format.hint())
        });
    }
    absolutize_path(path)
}

fn parse_screenshot_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut serial = None;
    let mut out = None;
    let mut out_dir = None;
    let mut source = "auto".to_owned();
    let mut overwrite = false;
    let mut i = 0_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--serial" => {
                let raw = require_val(args, i, "--serial")?;
                validate_adb_serial(raw).map_err(|err| CliError::usage(err.to_string()))?;
                serial = Some(raw.to_owned());
                i += 2;
            }
            "--source" => {
                let value = require_val(args, i, "--source")?;
                if !matches!(value, "auto" | "capture" | "screencap") {
                    return Err(CliError::usage(
                        "--source は auto、capture、screencap から選んでください",
                    ));
                }
                value.clone_into(&mut source);
                i += 2;
            }
            "--out" => {
                out = Some(export_output_path(
                    require_val(args, i, "--out")?,
                    arb_os::rpc::OutputExtension::Png,
                )?);
                i += 2;
            }
            "--out-dir" => {
                out_dir = Some(absolutize_path(Path::new(require_val(
                    args,
                    i,
                    "--out-dir",
                )?))?);
                i += 2;
            }
            "--overwrite" => {
                overwrite = true;
                i += 1;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown screenshot option `{other}`"
                )));
            }
        }
    }

    if out.is_some() && out_dir.is_some() {
        return Err(CliError::usage(
            "screenshot accepts either --out <FILE.png> or --out-dir <DIR>, not both",
        ));
    }

    Ok(CommandSpec::Screenshot {
        source,
        serial,
        out,
        out_dir,
        overwrite,
    })
}

fn parse_config_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    match args.first().map(String::as_str) {
        Some("get") => Ok(CommandSpec::ConfigGet),
        Some("set") => parse_config_set_flags(&args[1..]),
        other => Err(CliError::usage(format!(
            "usage: arb-cli config <get|set ...> (got {other:?})"
        ))),
    }
}

fn parse_optional_dir_value(raw: &str) -> Result<Value, CliError> {
    if raw.is_empty() || raw.eq_ignore_ascii_case("none") || raw == "null" {
        Ok(Value::Null)
    } else {
        Ok(json!(absolutize_path(Path::new(raw))?))
    }
}

fn parse_pin_fraction(val: &str) -> Result<f64, CliError> {
    val.parse::<f64>()
        .ok()
        .filter(|v| *v > 0.0 && *v <= 1.0)
        .ok_or_else(|| CliError::usage("--max-pinned-ring-fraction expects a number in (0, 1]"))
}

fn parse_config_set_flags(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut patch = serde_json::Map::new();
    let mut i = 0_usize;
    while i < args.len() {
        let flag = args[i].as_str();
        let val = require_val(args, i, flag)?;
        match flag {
            "--save-window-secs" => {
                patch.insert("save_window_secs".to_owned(), json!(parse_u32(val, flag)?));
            }
            "--max-pinned-ring-fraction" => {
                patch.insert(
                    "max_pinned_ring_fraction".into(),
                    json!(parse_pin_fraction(val)?),
                );
            }
            "--ring-budget-bytes" | "--min-free-disk-bytes" | "--failed-job-rescue-after-secs" => {
                patch.insert(
                    flag.trim_start_matches("--").replace('-', "_"),
                    json!(parse_u64(val, flag)?),
                );
            }
            "--video-max-size" => {
                patch.insert("video_max_size".to_owned(), json!(parse_u32(val, flag)?));
            }
            "--video-max-fps" => {
                patch.insert("video_max_fps".to_owned(), json!(parse_u32(val, flag)?));
            }
            "--audio-capture-mode" => {
                let mode: arb_core::config::AudioCaptureMode = serde_json::from_value(json!(val))
                    .map_err(|_| {
                    CliError::usage("--audio-capture-mode expects playback_dup or output_compat")
                })?;
                patch.insert("audio_capture_mode".to_owned(), json!(mode));
            }
            "--audio-enabled" => {
                patch.insert("audio_enabled".to_owned(), json!(parse_bool(val, flag)?));
            }
            "--crash-autosave-enabled" => {
                patch.insert(
                    "crash_autosave_enabled".to_owned(),
                    json!(parse_bool(val, flag)?),
                );
            }
            "--crash-autosave-post-roll-ms" => {
                patch.insert(
                    "crash_autosave_post_roll_ms".to_owned(),
                    json!(parse_u64(val, flag)?),
                );
            }
            "--crash-autosave-cooldown-secs" => {
                patch.insert(
                    "crash_autosave_cooldown_secs".to_owned(),
                    json!(parse_u32(val, flag)?),
                );
            }
            "--output-dir-override" => {
                patch.insert(
                    "output_dir_override".to_owned(),
                    parse_optional_dir_value(val)?,
                );
            }
            "--screenshot-dir-override" => {
                patch.insert(
                    "screenshot_dir_override".to_owned(),
                    parse_optional_dir_value(val)?,
                );
            }
            "--capture-mode" => {
                patch.insert(
                    "capture_mode".to_owned(),
                    json!(parse_capture_mode(val, flag)?),
                );
            }
            "--device-serial" => {
                if val.is_empty() || val.eq_ignore_ascii_case("none") || val == "null" {
                    patch.insert("device_serial".to_owned(), Value::Null);
                } else {
                    validate_adb_serial(val).map_err(|err| CliError::usage(err.to_string()))?;
                    patch.insert("device_serial".to_owned(), json!(val));
                }
            }
            "--ide-default-save-action" => {
                patch.insert("ide_default_save_action".to_owned(), json!(val));
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown config set option `{other}`"
                )));
            }
        }
        i += 2;
    }
    if patch.is_empty() {
        return Err(CliError::usage(
            "config set requires at least one option (run with --help)",
        ));
    }
    Ok(CommandSpec::ConfigSet {
        patch: Value::Object(patch),
    })
}

fn parse_bool(raw: &str, flag: &str) -> Result<bool, CliError> {
    match raw {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(CliError::usage(format!(
            "{flag} expects true or false, got `{raw}`"
        ))),
    }
}

fn parse_jobs_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    match args.first().map(String::as_str) {
        Some("list") => {
            let state = match &args[1..] {
                [] => arb_core::state::SaveJobFilter::All,
                [flag, value] if flag == "--state" => serde_json::from_value(json!(value))
                    .map_err(|_| CliError::usage("jobs list --state は all, failed_retryable, completed, discarded, in_progress から指定してください"))?,
                _ => return Err(CliError::usage("jobs list [--state <STATE>]")),
            };
            Ok(CommandSpec::JobsList { state })
        }
        Some("retry") => {
            let job_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("jobs retry requires <job-id>"))?
                .clone();
            Ok(CommandSpec::JobsRetry { job_id })
        }
        Some("discard") => {
            let job_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("jobs discard requires <job-id>"))?
                .clone();
            Ok(CommandSpec::JobsDiscard { job_id })
        }
        Some("retarget") => {
            let job_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("jobs retarget requires <job-id> [--dest <dir>]"))?
                .clone();
            let mut dest = None;
            let mut i = 2_usize;
            while i < args.len() {
                match args[i].as_str() {
                    "--dest" => {
                        dest = Some(absolutize_path(Path::new(require_val(args, i, "--dest")?))?);
                        i += 2;
                    }
                    other => {
                        return Err(CliError::usage(format!(
                            "unknown jobs retarget option `{other}`"
                        )));
                    }
                }
            }
            Ok(CommandSpec::JobsRetarget { job_id, dest })
        }
        other => Err(CliError::usage(format!(
            "usage: arb-cli jobs <list|retry|retarget|discard> (got {other:?})"
        ))),
    }
}

fn parse_logs(args: &[String]) -> Result<CommandSpec, CliError> {
    let target = args
        .first()
        .ok_or_else(|| CliError::usage("logs <bundle-id-or-path>"))?;
    let mut params = json!({"bundle_id_or_path": absolutize_bundle_target(target)?, "limit":100, "bucket":"main"});
    let mut i = 1;
    while i < args.len() {
        let flag = args[i].as_str();
        match flag {
            "--whole-word" => {
                params["whole_word"] = json!(true);
                i += 1;
            }
            "--limit" => {
                let limit = parse_u64(require_val(args, i, flag)?, flag)?;
                if !(1..=100_000).contains(&limit) {
                    return Err(CliError::usage("--limit は 1〜100000 で指定してください"));
                }
                params["limit"] = json!(limit);
                i += 2;
            }
            "--start-offset-ms" | "--end-offset-ms" => {
                let value = require_val(args, i, flag)?.parse::<i64>().map_err(|_| {
                    CliError::usage(format!("{flag} は整数のミリ秒で指定してください"))
                })?;
                params[flag[2..].replace('-', "_")] = json!(value);
                i += 2;
            }
            "--exclude-tag" => {
                let tag = require_val(args, i, flag)?;
                match params["exclude_tags"].as_array_mut() {
                    Some(tags) => tags.push(json!(tag)),
                    None => params["exclude_tags"] = json!([tag]),
                }
                i += 2;
            }
            "--bucket" | "--cursor" | "--keyword" | "--tag" | "--level" | "--min-level"
            | "--package" => {
                params[flag[2..].replace('-', "_")] = json!(require_val(args, i, flag)?);
                i += 2;
            }
            _ => return Err(CliError::usage(format!("unknown logs option {flag}"))),
        }
    }
    Ok(CommandSpec::Logs { params })
}

fn parse_gc(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut ignore_grace = false;
    let mut preview = false;
    let mut execute = false;
    for flag in args {
        match flag.as_str() {
            "--now" => ignore_grace = true,
            "--dry-run" => preview = true,
            "--yes" | "--execute" => execute = true,
            other => {
                return Err(CliError::usage(format!(
                    "unknown bundles gc option `{other}` (expected --now, --yes or --dry-run)"
                )));
            }
        }
    }
    if preview && execute {
        return Err(CliError::usage("--dry-run と --yes は同時に指定できません"));
    }
    Ok(CommandSpec::BundlesGc {
        ignore_grace,
        dry_run: !execute,
    })
}

/// `bundles list [--state S] [--limit N] [--cursor C]` (#586-E: a page only on request).
fn parse_bundles_list(args: &[String]) -> Result<CommandSpec, CliError> {
    let mut state = None;
    let mut limit = None;
    let mut cursor = None;
    let mut i = 0_usize;
    while i < args.len() {
        match args[i].as_str() {
            "--state" => {
                state = Some(require_val(args, i, "--state")?.to_owned());
                i += 2;
            }
            "--limit" => {
                let raw = require_val(args, i, "--limit")?;
                let n = raw
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=bundle_page::MAX_LIMIT).contains(n))
                    .ok_or_else(|| {
                        CliError::usage(format!(
                            "--limit expects 1..={}, got `{raw}`",
                            bundle_page::MAX_LIMIT
                        ))
                    })?;
                limit = Some(n);
                i += 2;
            }
            "--cursor" => {
                cursor = Some(require_val(args, i, "--cursor")?.to_owned());
                i += 2;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown bundles list option `{other}`"
                )));
            }
        }
    }
    Ok(CommandSpec::BundlesList {
        state,
        limit,
        cursor,
    })
}

fn parse_bundles_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    match args.first().map(String::as_str) {
        Some("list") => parse_bundles_list(&args[1..]),
        Some("open") => {
            let raw = args
                .get(1)
                .ok_or_else(|| CliError::usage("bundles open requires <bundle-id-or-path>"))?;
            let target = absolutize_bundle_target(raw)?;
            let mut holder_pid = None;
            let mut i = 2_usize;
            while i < args.len() {
                match args[i].as_str() {
                    "--holder-pid" => {
                        holder_pid = Some(parse_u32(
                            require_val(args, i, "--holder-pid")?,
                            "--holder-pid",
                        )?);
                        i += 2;
                    }
                    other => {
                        return Err(CliError::usage(format!(
                            "unknown bundles open option `{other}`"
                        )));
                    }
                }
            }
            Ok(CommandSpec::BundlesOpen { target, holder_pid })
        }
        Some("close") => {
            let lease_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("bundles close requires <lease-id>"))?
                .clone();
            Ok(CommandSpec::BundlesClose { lease_id })
        }
        Some("trash") => {
            let bundle_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("bundles trash requires <bundle-id>"))?
                .clone();
            Ok(CommandSpec::BundlesTrash { bundle_id })
        }
        Some("restore") => {
            let bundle_id = args
                .get(1)
                .ok_or_else(|| CliError::usage("bundles restore requires <bundle-id>"))?
                .clone();
            Ok(CommandSpec::BundlesRestore { bundle_id })
        }
        Some("gc") => parse_gc(&args[1..]),
        Some("forget") => match args.get(1).map(String::as_str) {
            Some("--all-missing") if args.len() == 2 => Ok(CommandSpec::BundlesForget {
                bundle_id: None,
                all_missing: true,
            }),
            Some(id) if !id.starts_with("--") && args.len() == 2 => {
                Ok(CommandSpec::BundlesForget {
                    bundle_id: Some(id.to_owned()),
                    all_missing: false,
                })
            }
            _ => Err(CliError::usage(
                "usage: arb-cli bundles forget (<bundle-id> | --all-missing)",
            )),
        },
        other => Err(CliError::usage(format!(
            "usage: arb-cli bundles <list|open|close|trash|restore|gc|forget> (got {other:?})"
        ))),
    }
}

fn validate_export_range(
    first: Option<u64>,
    last: Option<u64>,
    start: Option<u64>,
    end: Option<u64>,
) -> Result<(), CliError> {
    match (start, end) {
        (Some(a), Some(b)) if a < b => Ok(()),
        (None, None) if first.is_some() == last.is_some() => Ok(()),
        (None, None) => Err(CliError::usage("specify both --in-frame and --out-frame")),
        _ => Err(CliError::usage("specify --in-time-ns < --out-time-ns")),
    }
}

fn parse_trim_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let raw = args.first().ok_or_else(|| {
        CliError::usage(
            "usage: arb-cli trim <bundle-id-or-path> --in-frame <n> --out-frame <m> | --in-time-ns <ns> --out-time-ns <ns> [--dest <dir>] [--include-share-mp4] [--burn-taps] [--trash-original]",
        )
    })?;
    let target = absolutize_bundle_target(raw)?;
    let mut in_frame = None;
    let mut out_frame = None;
    let mut in_time_ns = None;
    let mut out_time_ns = None;
    let mut dest = None;
    let mut burn_taps = false;
    let mut include_share_mp4 = false;
    let mut trash_original = false;
    let mut i = 1_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--in-time-ns" | "--out-time-ns" => {
                let key = args[i].as_str();
                let value = Some(parse_u64(require_val(args, i, key)?, key)?);
                if key == "--in-time-ns" {
                    in_time_ns = value;
                } else {
                    out_time_ns = value;
                }
                i += 2;
            }
            "--in-frame" => {
                in_frame = Some(parse_u64(
                    require_val(args, i, "--in-frame")?,
                    "--in-frame",
                )?);
                i += 2;
            }
            "--out-frame" => {
                out_frame = Some(parse_u64(
                    require_val(args, i, "--out-frame")?,
                    "--out-frame",
                )?);
                i += 2;
            }
            "--dest" => {
                dest = Some(absolutize_path(Path::new(require_val(args, i, "--dest")?))?);
                i += 2;
            }
            "--burn-taps" => {
                burn_taps = true;
                include_share_mp4 = true;
                i += 1;
            }
            "--include-share-mp4" => {
                include_share_mp4 = true;
                i += 1;
            }
            "--trash-original" => {
                trash_original = true;
                i += 1;
            }
            other => return Err(CliError::usage(format!("unknown trim option `{other}`"))),
        }
    }

    validate_export_range(in_frame, out_frame, in_time_ns, out_time_ns)?;
    Ok(CommandSpec::Trim {
        target,
        in_frame,
        out_frame,
        in_time_ns,
        out_time_ns,
        dest,
        burn_taps,
        include_share_mp4,
        trash_original,
    })
}

fn parse_share_mp4_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let raw = args.first().ok_or_else(|| {
        CliError::usage(
            "usage: arb-cli share-mp4 <bundle-id-or-path> [--in-frame <n> --out-frame <m> | --in-time-ns <ns> --out-time-ns <ns>] [--out <file.mp4>] [--dest <dir>] [--keep-bundle] [--burn-taps] [--trash-original]",
        )
    })?;
    let target = absolutize_bundle_target(raw)?;
    let mut in_frame = None;
    let mut out_frame = None;
    let mut in_time_ns = None;
    let mut out_time_ns = None;
    let mut out = None;
    let mut dest = None;
    let mut keep_bundle = false;
    let mut burn_taps = false;
    let mut trash_original = false;
    let mut i = 1_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--in-time-ns" | "--out-time-ns" => {
                let key = args[i].as_str();
                let value = Some(parse_u64(require_val(args, i, key)?, key)?);
                if key == "--in-time-ns" {
                    in_time_ns = value;
                } else {
                    out_time_ns = value;
                }
                i += 2;
            }
            "--in-frame" => {
                in_frame = Some(parse_u64(
                    require_val(args, i, "--in-frame")?,
                    "--in-frame",
                )?);
                i += 2;
            }
            "--out-frame" => {
                out_frame = Some(parse_u64(
                    require_val(args, i, "--out-frame")?,
                    "--out-frame",
                )?);
                i += 2;
            }
            "--out" => {
                out = Some(export_output_path(
                    require_val(args, i, "--out")?,
                    arb_os::rpc::OutputExtension::Mp4,
                )?);
                i += 2;
            }
            "--dest" => {
                dest = Some(absolutize_path(Path::new(require_val(args, i, "--dest")?))?);
                i += 2;
            }
            "--keep-bundle" => {
                keep_bundle = true;
                i += 1;
            }
            "--burn-taps" => {
                burn_taps = true;
                i += 1;
            }
            "--trash-original" => {
                trash_original = true;
                i += 1;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown share-mp4 option `{other}`"
                )));
            }
        }
    }

    validate_export_range(in_frame, out_frame, in_time_ns, out_time_ns)?;
    Ok(CommandSpec::ShareMp4 {
        target,
        in_frame,
        out_frame,
        in_time_ns,
        out_time_ns,
        out,
        dest,
        keep_bundle,
        burn_taps,
        trash_original,
    })
}

fn parse_png_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let raw = args.first().ok_or_else(|| {
        CliError::usage(
            "usage: arb-cli png <bundle-id-or-path> --frame <n> (--out <file.png> | --out-dir <dir>)",
        )
    })?;
    let target = absolutize_bundle_target(raw)?;
    let mut frame = None;
    let mut dest = None;
    let mut i = 1_usize;

    while i < args.len() {
        match args[i].as_str() {
            "--frame" => {
                frame = Some(parse_u64(require_val(args, i, "--frame")?, "--frame")?);
                i += 2;
            }
            flag @ ("--out" | "--out-dir") => {
                if dest.is_some() {
                    return Err(CliError::usage(
                        "png takes either --out or --out-dir, not both",
                    ));
                }
                let raw = require_val(args, i, flag)?;
                dest = Some(if flag == "--out" {
                    PngDest::File(export_output_path(raw, arb_os::rpc::OutputExtension::Png)?)
                } else {
                    PngDest::Dir(absolutize_path(Path::new(raw))?)
                });
                i += 2;
            }
            other => return Err(CliError::usage(format!("unknown png option `{other}`"))),
        }
    }

    let frame = frame.ok_or_else(|| CliError::usage("png requires --frame <n>"))?;
    let dest =
        dest.ok_or_else(|| CliError::usage("png requires --out <file.png> or --out-dir <dir>"))?;
    Ok(CommandSpec::Png {
        target,
        frame,
        dest,
    })
}

fn parse_scrub_bench_cmd(args: &[String]) -> Result<CommandSpec, CliError> {
    let raw = args.first().ok_or_else(|| {
        CliError::usage("usage: arb-cli scrub-bench <bundle-id-or-path> [--frame <n>]")
    })?;
    let target = absolutize_bundle_target(raw)?;
    let mut frame = None;
    let mut i = 1_usize;
    while i < args.len() {
        match args[i].as_str() {
            "--frame" => {
                frame = Some(parse_u64(require_val(args, i, "--frame")?, "--frame")?);
                i += 2;
            }
            other => {
                return Err(CliError::usage(format!(
                    "unknown scrub-bench option `{other}`"
                )));
            }
        }
    }
    Ok(CommandSpec::ScrubBench { target, frame })
}

fn require_val<'a>(args: &'a [String], idx: usize, flag: &str) -> Result<&'a str, CliError> {
    args.get(idx + 1)
        .map(String::as_str)
        .ok_or_else(|| CliError::usage(format!("{flag} requires a value")))
}

fn parse_u32(raw: &str, flag: &str) -> Result<u32, CliError> {
    raw.parse::<u32>().map_err(|_| {
        CliError::usage(format!(
            "{flag} expects an unsigned 32-bit integer, got `{raw}`"
        ))
    })
}

fn parse_u64(raw: &str, flag: &str) -> Result<u64, CliError> {
    raw.parse::<u64>().map_err(|_| {
        CliError::usage(format!(
            "{flag} expects an unsigned 64-bit integer, got `{raw}`"
        ))
    })
}

fn execute(opts: &GlobalOptions, cmd: CommandSpec) -> Result<(), CliError> {
    if matches!(cmd, CommandSpec::Help) {
        print_help();
        return Ok(());
    }
    if matches!(cmd, CommandSpec::Version) {
        println!("arb-cli {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let paths = opts.resolve_paths()?;

    if let CommandSpec::PrepareUpgrade { start } = cmd {
        return upgrade::prepare(&paths, start);
    }
    if opts.upgrade_if_needed && !matches!(cmd, CommandSpec::DaemonStop) {
        upgrade::prepare(&paths, AutoStartMode::Enabled)?;
    }
    if matches!(cmd, CommandSpec::Mcp) {
        return mcp::run_mcp_stdio(&paths);
    }

    if matches!(cmd, CommandSpec::DaemonStop) {
        return stop_daemon(&paths, opts.output);
    }
    // An explicit start ends a recorded human stop (SPEC-06 "停止の記録"): `daemon start` always,
    // `capture start` when this invocation may start the daemon. Every other command leaves the
    // record alone, so `--auto-start` never revives a daemon the human stopped.
    if matches!(cmd, CommandSpec::DaemonStart)
        || (opts.auto_start == AutoStartMode::Enabled
            && matches!(cmd, CommandSpec::CaptureStart { .. }))
    {
        rpc::clear_user_stop(&paths)
            .map_err(|e| CliError::general(format!("failed to clear the recorded stop: {e}")))?;
    }

    if matches!(cmd, CommandSpec::DaemonStart) {
        let endpoint = paths.ipc_endpoint();
        let mut client = if let Ok(c) = RpcClient::connect_endpoint(&endpoint) {
            c
        } else {
            let (mut child, log_path) = spawn_daemon_process(&paths).map_err(CliError::from_rpc)?;
            wait_for_daemon(
                &endpoint,
                auto_start_timeout(),
                Some(&mut child),
                Some(&log_path),
            )
            .map_err(CliError::from_rpc)?
        };
        let hello = client.verify_hello().map_err(CliError::from_rpc)?;
        emit_value(opts.output, &hello, "arbd started");
        return Ok(());
    }

    let mut client = RpcClient::connect(&paths, opts.auto_start).map_err(CliError::from_rpc)?;
    dispatch_connected(&mut client, opts.output, cmd)
}

/// `daemon stop` is the human stop: recorded so that no auto-start client revives the daemon,
/// and never starting a daemon just to stop it, whatever `--auto-start` says.
fn stop_daemon(paths: &ArbPaths, output: OutputFormat) -> Result<(), CliError> {
    let response = rpc::stop_daemon(paths).map_err(CliError::from_rpc)?;
    emit_value(output, &response, "arbd shutdown requested");
    Ok(())
}

fn dispatch_connected(
    client: &mut RpcClient,
    output: OutputFormat,
    cmd: CommandSpec,
) -> Result<(), CliError> {
    match cmd {
        CommandSpec::Help | CommandSpec::Version | CommandSpec::DaemonStart | CommandSpec::Mcp => {
            Ok(())
        }
        CommandSpec::Status => dispatch_status(client, output),
        CommandSpec::BundlesList {
            state,
            limit,
            cursor,
        } => execute_bundles_list(client, output, state.as_deref(), limit, cursor.as_deref()),
        CommandSpec::Inspect { target } => execute_inspect(client, output, &target),
        CommandSpec::ScrubBench { target, frame } => {
            execute_scrub_bench(client, output, &target, frame)
        }
        other => {
            let check = if matches!(
                other,
                CommandSpec::Save { .. }
                    | CommandSpec::SaveLogs { .. }
                    | CommandSpec::JobsRetry { .. }
                    | CommandSpec::JobsRetarget { .. }
            ) {
                OutcomeCheck::SaveJob
            } else {
                OutcomeCheck::Standard
            };
            let (method, params, label) = command_to_rpc(other);
            call_and_emit(client, output, method, params, label, check)
        }
    }
}

fn dispatch_status(client: &mut RpcClient, output: OutputFormat) -> Result<(), CliError> {
    let hello = client.verify_hello().map_err(CliError::from_rpc)?;
    let status = client
        .call("system.status", json!({}))
        .map_err(CliError::from_rpc)?;
    emit_value(
        output,
        &json!({ "hello": hello, "status": status }),
        "arbd status",
    );
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OutcomeCheck {
    Standard,
    SaveJob,
}

#[expect(
    clippy::too_many_lines,
    reason = "centralized subcommand-to-JSON-RPC dispatch table"
)]
fn command_to_rpc(cmd: CommandSpec) -> (&'static str, Value, &'static str) {
    match cmd {
        CommandSpec::DaemonStop => ("system.shutdown", json!({}), "arbd shutdown requested"),
        CommandSpec::Devices => ("device.list", json!({}), "devices"),
        CommandSpec::CaptureStart { .. } => capture_start_to_rpc(cmd),
        CommandSpec::Logs { params } => ("bundle.query_logs", params, "logs"),
        CommandSpec::CaptureStop => ("capture.stop", json!({}), "capture stopped"),
        CommandSpec::Save {
            seconds,
            dest,
            drain_timeout_ms,
        } => (
            "save.trigger",
            json!({ "duration_sec": seconds, "dest_dir": dest, "drain_timeout_ms": drain_timeout_ms }),
            "save result",
        ),
        CommandSpec::SaveLogs {
            note,
            window_secs,
            dest,
            drain_timeout_ms,
        } => (
            "save.logs",
            json!({ "note": note, "window_secs": window_secs, "dest_dir": dest, "drain_timeout_ms": drain_timeout_ms }),
            "log-only save result",
        ),
        CommandSpec::Screenshot {
            source,
            serial,
            out,
            out_dir,
            overwrite,
        } => (
            "save.screenshot",
            json!({ "source": source, "serial": serial, "output_path": out, "output_dir": out_dir, "overwrite": overwrite }),
            "screenshot saved",
        ),
        CommandSpec::ConfigGet => ("config.get", json!({}), "config"),
        CommandSpec::ConfigSet { patch } => ("config.update", patch, "config updated"),
        CommandSpec::JobsList { state } => ("save.list_jobs", json!({"state":state}), "save jobs"),
        CommandSpec::JobsRetry { job_id } => {
            ("save.retry", json!({ "job_id": job_id }), "job retried")
        }
        CommandSpec::JobsRetarget { job_id, dest } => (
            "save.retarget",
            json!({ "job_id": job_id, "dest_dir": dest }),
            "job retargeted",
        ),
        CommandSpec::JobsDiscard { job_id } => {
            ("save.discard", json!({ "job_id": job_id }), "job discarded")
        }
        CommandSpec::BundlesList { state, .. } => {
            ("bundle.list", json!({ "state": state }), "bundles")
        }
        CommandSpec::BundlesOpen { target, holder_pid } => (
            "bundle.open",
            json!({
                "bundle_id_or_path": target,
                "holder_kind": "cli",
                "holder_pid": holder_pid.unwrap_or_else(std::process::id),
            }),
            "bundle opened",
        ),
        CommandSpec::BundlesClose { lease_id } => (
            "bundle.close",
            json!({ "lease_id": lease_id }),
            "bundle lease closed",
        ),
        CommandSpec::BundlesTrash { bundle_id } => (
            "bundle.trash",
            json!({ "bundle_id": bundle_id }),
            "bundle trashed",
        ),
        CommandSpec::BundlesRestore { bundle_id } => (
            "bundle.restore",
            json!({ "bundle_id": bundle_id }),
            "bundle restored",
        ),
        CommandSpec::BundlesGc {
            ignore_grace,
            dry_run,
        } => {
            let mut params = json!({});
            if ignore_grace {
                params["ignore_grace"] = json!(true);
            }
            if dry_run {
                params["dry_run"] = json!(true);
            }
            ("bundle.gc", params, "bundle gc")
        }
        CommandSpec::BundlesForget {
            bundle_id,
            all_missing,
        } => {
            let params = if all_missing {
                json!({ "all_missing": true })
            } else {
                json!({ "bundle_id": bundle_id })
            };
            ("bundle.forget", params, "bundle forgotten")
        }
        CommandSpec::Trim {
            target,
            in_frame,
            out_frame,
            in_time_ns,
            out_time_ns,
            dest,
            burn_taps,
            include_share_mp4,
            trash_original,
        } => (
            "export.trim",
            json!({
                "bundle_id_or_path": target,
                "in_frame_index": in_frame,
                "out_frame_index": out_frame,
                "in_time_ns": in_time_ns,
                "out_time_ns": out_time_ns,
                "dest_dir": dest,
                "burn_taps": burn_taps,
                "include_share_mp4": include_share_mp4,
                "trash_original": trash_original,
                "holder_pid": std::process::id(),
            }),
            "trim result",
        ),
        CommandSpec::ShareMp4 { .. } => share_mp4_to_rpc(cmd),
        CommandSpec::Png {
            target,
            frame,
            dest,
        } => {
            let (out, out_dir) = match dest {
                PngDest::File(path) => (Some(path), None),
                PngDest::Dir(path) => (None, Some(path)),
            };
            (
                "export.png",
                json!({ "bundle_id_or_path": target, "frame_index": frame, "output_path": out, "output_dir": out_dir }),
                "png export",
            )
        }
        CommandSpec::Help
        | CommandSpec::Version
        | CommandSpec::PrepareUpgrade { .. }
        | CommandSpec::DaemonStart
        | CommandSpec::Mcp
        | CommandSpec::Status
        | CommandSpec::Inspect { .. }
        | CommandSpec::ScrubBench { .. } => ("system.status", json!({}), "arbd status"),
    }
}

fn share_mp4_to_rpc(cmd: CommandSpec) -> (&'static str, Value, &'static str) {
    let CommandSpec::ShareMp4 {
        target,
        in_frame,
        out_frame,
        in_time_ns,
        out_time_ns,
        out,
        dest,
        keep_bundle,
        burn_taps,
        trash_original,
    } = cmd
    else {
        return ("system.status", json!({}), "arbd status");
    };
    (
        "export.share_mp4",
        json!({
            "bundle_id": target,
            "in_frame_index": in_frame,
            "out_frame_index": out_frame,
            "in_time_ns": in_time_ns,
            "out_time_ns": out_time_ns,
            "output_path": out,
            "dest_dir": dest,
            "keep_bundle": keep_bundle,
            "burn_taps": burn_taps,
            "trash_original": trash_original,
            "holder_pid": std::process::id(),
        }),
        "share.mp4 export",
    )
}

fn capture_start_to_rpc(cmd: CommandSpec) -> (&'static str, Value, &'static str) {
    let CommandSpec::CaptureStart {
        serial,
        capture_mode,
        companion_jar,
        scrcpy_jar,
        max_size,
        max_fps,
        video_bit_rate,
        audio_enabled,
        logcat_enabled,
        input_enabled,
        heartbeat_ms,
        wait_connected,
        wait_timeout_ms,
    } = cmd
    else {
        return ("system.status", json!({}), "arbd status");
    };
    (
        "capture.start",
        json!({
            "serial": serial, "capture_mode": capture_mode, "companion_jar": companion_jar,
            "scrcpy_jar": scrcpy_jar, "max_size": max_size, "max_fps": max_fps,
            "video_bit_rate": video_bit_rate, "audio_enabled": audio_enabled,
            "logcat_enabled": logcat_enabled, "input_enabled": input_enabled,
            "heartbeat_ms": heartbeat_ms, "wait_connected":wait_connected, "wait_timeout_ms":wait_timeout_ms,
        }),
        "capture started",
    )
}

/// Checks whether a `save.trigger` / `save.logs` / `save.retry` / `save.retarget` response
/// indicates a failed-retryable outcome (`bundle_id == null` or `job.state == "failed_retryable"`,
/// R3 S17; shared by CLI and MCP).
fn save_outcome_failed(resp: &Value) -> bool {
    resp.get("bundle_id").is_none_or(Value::is_null) || resp["job"]["state"] == "failed_retryable"
}

fn call_and_emit(
    client: &mut RpcClient,
    output: OutputFormat,
    method: &str,
    params: Value,
    label: &str,
    check: OutcomeCheck,
) -> Result<(), CliError> {
    let mut resp = client.call(method, params).map_err(CliError::from_rpc)?;
    if matches!(method, "bundle.trash" | "bundle.restore") {
        bundle_page::display_row_path(&mut resp);
    }
    emit_value(output, &resp, label);
    if check == OutcomeCheck::SaveJob && save_outcome_failed(&resp) {
        return Err(CliError::save_failed_already_emitted());
    }
    Ok(())
}

/// The complete catalog, or one page of it with `--limit`/`--cursor` (the same order and cursor
/// as `arb_list_bundles`). Paths use their display form (#586-E).
fn execute_bundles_list(
    client: &mut RpcClient,
    output: OutputFormat,
    state: Option<&str>,
    limit: Option<usize>,
    cursor: Option<&str>,
) -> Result<(), CliError> {
    let mut resp = client
        .call("bundle.list", json!({ "state": state }))
        .map_err(CliError::from_rpc)?;
    if limit.is_some() || cursor.is_some() {
        let rows = match resp["bundles"].take() {
            Value::Array(rows) => rows,
            _ => Vec::new(),
        };
        let page = bundle_page::paginate(
            rows,
            limit.unwrap_or(bundle_page::DEFAULT_MCP_LIMIT),
            cursor,
        )
        .map_err(|_| CliError::usage("--cursor expects a next_cursor from bundles list"))?;
        resp["bundles"] = Value::Array(page.rows);
        resp["total_count"] = json!(page.total_count);
        resp["has_more"] = json!(page.has_more);
        resp["next_cursor"] = json!(page.next_cursor);
    }
    for row in resp["bundles"].as_array_mut().into_iter().flatten() {
        bundle_page::display_row_path(row);
    }
    emit_value(output, &resp, "bundles");
    Ok(())
}

fn execute_inspect(
    client: &mut RpcClient,
    output: OutputFormat,
    target: &str,
) -> Result<(), CliError> {
    let opened = client
        .call(
            "bundle.open",
            json!({
                "bundle_id_or_path": target,
                "holder_kind": "cli",
                "holder_pid": std::process::id(),
            }),
        )
        .map_err(CliError::from_rpc)?;

    let lease_id = opened
        .get("lease_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    let resolved_id = opened
        .get("bundle_id")
        .and_then(Value::as_str)
        .unwrap_or(target);

    let summary = client
        .call(
            "timeline.summary",
            json!({ "bundle_id_or_path": resolved_id }),
        )
        .map_err(CliError::from_rpc);
    let discontinuities = client
        .call(
            "timeline.discontinuities",
            json!({ "bundle_id_or_path": resolved_id }),
        )
        .map_err(CliError::from_rpc);

    if let Some(lease) = lease_id {
        let _ = client.call("bundle.close", json!({ "lease_id": lease }));
    }

    let summary = summary?;
    let discontinuities = discontinuities?;
    let report = json!({
        "bundle_id": opened.get("bundle_id"),
        "path": opened.get("path"),
        "format": opened.get("format"),
        "is_legacy": opened.get("is_legacy"),
        "summary": summary,
        "discontinuities": discontinuities.get("discontinuities").cloned().unwrap_or_else(|| json!([])),
    });
    emit_value(output, &report, "bundle inspection");
    Ok(())
}

fn execute_scrub_bench(
    client: &mut RpcClient,
    output: OutputFormat,
    target: &str,
    requested_frame: Option<u64>,
) -> Result<(), CliError> {
    let vp = client
        .call(
            "media.open_viewport",
            json!({ "bundle_id_or_path": target }),
        )
        .map_err(CliError::from_rpc)?;
    let viewport_id = vp
        .get("viewport_id")
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::general("missing viewport_id from media.open_viewport"))?
        .to_owned();
    let shm_path = vp
        .get("shm_path")
        .and_then(Value::as_str)
        .ok_or_else(|| CliError::general("missing shm_path from media.open_viewport"))?
        .to_owned();
    let frame_count = vp.get("frame_count").and_then(Value::as_u64).unwrap_or(0);
    if frame_count == 0 {
        let _ = client.call(
            "media.close_viewport",
            json!({ "viewport_id": viewport_id }),
        );
        return Err(CliError::general("bundle video track contains 0 frames"));
    }

    let target_frame = requested_frame.unwrap_or_else(|| (frame_count / 2).min(frame_count - 1));
    let bench_result =
        run_scrub_bench_inner(client, &viewport_id, &shm_path, frame_count, target_frame);
    let _ = client.call(
        "media.close_viewport",
        json!({ "viewport_id": viewport_id }),
    );
    let report = bench_result?;
    emit_value(output, &report, "scrub-bench");
    Ok(())
}

fn run_scrub_bench_inner(
    client: &mut RpcClient,
    viewport_id: &str,
    shm_path: &str,
    frame_count: u64,
    target_frame: u64,
) -> Result<Value, CliError> {
    let shm_reader =
        ShmFrameRingReader::open(shm_path).map_err(|e| CliError::general(e.to_string()))?;
    let mut pixel_buf = Vec::new();

    let t_fs = Instant::now();
    let fs_resp = client
        .call("media.filmstrip", json!({ "viewport_id": viewport_id }))
        .map_err(CliError::from_rpc)?;
    let filmstrip_ms = t_fs.elapsed().as_secs_f64() * 1000.0;

    let t_scrub = Instant::now();
    let scrub_resp = client
        .call(
            "media.scrub",
            json!({ "viewport_id": viewport_id, "frame_index": target_frame }),
        )
        .map_err(CliError::from_rpc)?;
    let scrub_meta = shm_reader
        .read_latest(&mut pixel_buf)
        .map_err(|e| CliError::general(e.to_string()))?
        .ok_or_else(|| CliError::general("SHM ring had no frame after media.scrub"))?;
    let scrub_ms = t_scrub.elapsed().as_secs_f64() * 1000.0;

    let t_seek = Instant::now();
    let seek_resp = client
        .call(
            "media.seek_frame",
            json!({ "viewport_id": viewport_id, "frame_index": target_frame }),
        )
        .map_err(CliError::from_rpc)?;
    let seek_meta = shm_reader
        .read_latest(&mut pixel_buf)
        .map_err(|e| CliError::general(e.to_string()))?
        .ok_or_else(|| CliError::general("SHM ring had no frame after media.seek_frame"))?;
    let seek_ms = t_seek.elapsed().as_secs_f64() * 1000.0;

    let next_frame = (target_frame + 1).min(frame_count - 1);
    let t_step_fwd = Instant::now();
    let step_fwd_resp = client
        .call(
            "media.seek_frame",
            json!({ "viewport_id": viewport_id, "frame_index": next_frame }),
        )
        .map_err(CliError::from_rpc)?;
    let _ = shm_reader
        .read_latest(&mut pixel_buf)
        .map_err(|e| CliError::general(e.to_string()))?;
    let step_fwd_ms = t_step_fwd.elapsed().as_secs_f64() * 1000.0;

    let prev_frame = target_frame.saturating_sub(1);
    let t_step_back = Instant::now();
    let step_back_resp = client
        .call(
            "media.seek_frame",
            json!({ "viewport_id": viewport_id, "frame_index": prev_frame }),
        )
        .map_err(CliError::from_rpc)?;
    let _ = shm_reader
        .read_latest(&mut pixel_buf)
        .map_err(|e| CliError::general(e.to_string()))?;
    let step_back_ms = t_step_back.elapsed().as_secs_f64() * 1000.0;

    Ok(json!({
        "frame_count": frame_count,
        "target_frame": target_frame,
        "filmstrip": {
            "origin": fs_resp.get("origin"),
            "count": fs_resp.get("count"),
            "cache_path": fs_resp.get("cache_path"),
            "elapsed_ms": filmstrip_ms,
        },
        "scrub": {
            "requested_frame_index": scrub_resp.get("requested_frame_index"),
            "displayed_frame_index": scrub_resp.get("displayed_frame_index"),
            "shm_generation": scrub_meta.generation,
            "shm_frame_index": scrub_meta.frame_index,
            "shm_is_approximate": scrub_meta.is_approximate,
            "shm_width": scrub_meta.width,
            "shm_height": scrub_meta.height,
            "elapsed_ms": scrub_ms,
        },
        "seek_exact": {
            "frame_index": seek_resp.get("frame_index"),
            "shm_generation": seek_meta.generation,
            "shm_frame_index": seek_meta.frame_index,
            "shm_is_approximate": seek_meta.is_approximate,
            "shm_width": seek_meta.width,
            "shm_height": seek_meta.height,
            "cache_hits": seek_resp.get("cache_hits"),
            "cache_misses": seek_resp.get("cache_misses"),
            "elapsed_ms": seek_ms,
        },
        "step_forward": {
            "frame_index": next_frame,
            "cache_hits": step_fwd_resp.get("cache_hits"),
            "cache_misses": step_fwd_resp.get("cache_misses"),
            "elapsed_ms": step_fwd_ms,
        },
        "step_backward": {
            "frame_index": prev_frame,
            "cache_hits": step_back_resp.get("cache_hits"),
            "cache_misses": step_back_resp.get("cache_misses"),
            "elapsed_ms": step_back_ms,
        },
    }))
}

fn emit_value(output: OutputFormat, value: &Value, label: &str) {
    match output {
        OutputFormat::Json => {
            if let Ok(text) = serde_json::to_string_pretty(value) {
                println!("{text}");
            }
        }
        OutputFormat::Human => {
            println!("== {label} ==");
            if value["info_codes"]
                .as_array()
                .is_some_and(|codes| codes.iter().any(|code| code == "created_dest_dir"))
            {
                println!("保存先ディレクトリを新規作成しました。");
            }
            if let Ok(text) = serde_json::to_string_pretty(value) {
                println!("{text}");
            }
        }
    }
}

fn print_help() {
    println!(
        "arb-cli {} — Android Replay Buffer CLI\n\n\
GLOBAL OPTIONS:\n  \
  --data-dir <DIR>       Override ARB_DATA_DIR\n  \
  --cache-dir <DIR>      Override ARB_CACHE_DIR\n  \
  --runtime-dir <DIR>    Override ARB_RUNTIME_DIR\n  \
  --json                 Emit machine-readable JSON (structured JSON errors on stderr)\n  \
  --upgrade-if-needed    Upgrade an older daemon at the selected runtime before connecting\n\
  --auto-start           Auto-spawn detached sibling arbd if not running (timeout: ARB_AUTO_START_TIMEOUT_MS)\n\n\
COMMANDS:\n  \
  status\n  \
  daemon start | stop\n  \
  devices\n  \
  capture start [--serial <S>] [--mode <video_and_logs|logs_only>] [--companion-jar <JAR>] [--scrcpy-jar <JAR>] [--max-size <N>] [--max-fps <N>] [--no-audio] [--no-logcat] [--no-input]\n  \
  capture-start [--serial <S>] [--mode <video_and_logs|logs_only>] ...  (alias for `capture start`)\n  \
  capture stop\n  \
  save [--seconds <N, 5..=600; default: config save_window_secs>] [--dest <DIR>] [--drain-timeout-ms <500>]\n  \
  save-logs [--window-secs <N>] [--note <TEXT>] [--dest <DIR>] [--drain-timeout-ms <500>]\n  \
  screenshot [--source auto|capture|screencap] [--serial <S>] [--out <FILE.png> | --out-dir <DIR>] [--overwrite]\n  \
  config get | set [--save-window-secs <N>] [--ring-budget-bytes <N>] [--min-free-disk-bytes <N>] [--video-max-size <N>] [--video-max-fps <N>] [--audio-enabled <true|false>] [--audio-capture-mode playback_dup|output_compat (録音中は端末消音)] [--capture-mode <video_and_logs|logs_only>] [--device-serial <SERIAL|none>] [--crash-autosave-enabled <true|false>] [--crash-autosave-cooldown-secs <N>] [--crash-autosave-post-roll-ms <0..10000>] [--output-dir-override <DIR|none>] [--screenshot-dir-override <DIR|none>] [--ide-default-save-action <save_and_open|save_only>]\n  \
  jobs list [--state <STATE>] | retry <JOB_ID> | retarget <JOB_ID> [--dest <DIR>] | discard <JOB_ID>\n  \
  bundles list [--state active|trashed] [--limit 1..200] [--cursor <next_cursor>]\n  \
  bundles open <TARGET> [--holder-pid <PID>]   (acquires lease; release via `bundles close` or reaped on PID exit)\n  \
  bundles close <LEASE_ID>\n  \
  gc [--now] [--dry-run | --yes]\n  logs <ID> [--bucket main|unanchored|all] [--limit N] [--cursor CURSOR] [--start-offset-ms MS] [--end-offset-ms MS] [--level LEVEL | --min-level V/D/I/W/E/F] [--keyword TEXT] [--whole-word] [--exclude-tag TAG]...\n  capture start [--wait-connected] [--wait-timeout-ms MS]\n  bundles trash <ID> | restore <ID> | gc [--now] [--dry-run | --yes] | forget (<ID> | --all-missing)\n  \
  inspect <BUNDLE_ID_OR_PATH>\n  \
  trim <BUNDLE_ID_OR_PATH> [--in-time-ns <NS> --out-time-ns <NS> | --in-frame <N> --out-frame <M>] [--dest <DIR>] [--include-share-mp4] [--burn-taps] [--trash-original]\n  \
  share-mp4 <BUNDLE_ID_OR_PATH> [--in-time-ns <NS> --out-time-ns <NS> | --in-frame <N> --out-frame <M>] [--out <FILE.mp4>] [--dest <DIR>] [--keep-bundle] [--burn-taps] [--trash-original]\n  \
  png <BUNDLE_ID_OR_PATH> --frame <N> (--out <FILE.png> | --out-dir <DIR>)   (never overwrites)\n  \
  scrub-bench <BUNDLE_ID_OR_PATH> [--frame <N>]\n  \
  mcp                    Run stdio JSON-RPC 2.0 MCP server (auto-starts arbd)\n  \
  -V, --version          Print the arb-cli version\n\n\
EXIT CODES:\n  \
  0  Success\n  \
  1  General / transport / internal error\n  \
  2  CLI usage or invalid parameters\n  \
  3  Save / retry / retarget ended in failed_retryable (pins preserved)\n  \
  4  Resource not found\n  \
  5  State conflict",
        env!("CARGO_PKG_VERSION")
    );
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use serde_json::{Value, json};

    use super::{
        CliError, CommandSpec, EXIT_CONFLICT, EXIT_GENERAL_ERROR, EXIT_NOT_FOUND,
        EXIT_SAVE_FAILED_RETRYABLE, EXIT_USAGE_ERROR, OutputFormat, PngDest, RPC_ERR_CONFLICT,
        RPC_ERR_INVALID_PARAMS, RPC_ERR_NOT_FOUND, format_error, parse_args, save_outcome_failed,
    };
    use crate::rpc::{AutoStartMode, RpcClientError};

    fn vec_str(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    /// Mirrors `absolutize_path` so expectations stay valid on Windows where
    /// `std::path::absolute("/tmp/...")` resolves to a drive-qualified path.
    fn abs(raw: &str) -> PathBuf {
        std::path::absolute(Path::new(raw)).expect("test path must absolutize")
    }

    fn abs_string(raw: &str) -> String {
        abs(raw).to_string_lossy().into_owned()
    }

    #[test]
    fn version_flag_parses_without_a_daemon() {
        for flag in ["--version", "-V"] {
            let (_opts, cmd) = parse_args(&vec_str(&[flag])).expect("version must parse");
            assert!(matches!(cmd, CommandSpec::Version), "{flag}");
        }
    }

    #[test]
    fn realtime_cli_commands_forward_both_bounds_and_reject_incomplete_ranges() {
        for (cmd, method) in [("trim", "export.trim"), ("share-mp4", "export.share_mp4")] {
            let args = vec_str(&[
                cmd,
                "bundle",
                "--in-time-ns",
                "1500000001",
                "--out-time-ns",
                "4000000007",
            ]);
            let (_, parsed) = parse_args(&args).expect("valid ns-only range");
            let (rpc, params, _) = super::command_to_rpc(parsed);
            assert_eq!(rpc, method);
            assert_eq!(params["in_time_ns"], 1_500_000_001_u64);
            assert_eq!(params["out_time_ns"], 4_000_000_007_u64);
            assert!(params["in_frame_index"].is_null());
            assert!(parse_args(&args[..4]).is_err());
            assert!(
                parse_args(&vec_str(&[
                    cmd,
                    "bundle",
                    "--in-time-ns",
                    "3",
                    "--out-time-ns",
                    "3"
                ]))
                .is_err()
            );
        }
    }

    #[test]
    fn logs_relative_range_accepts_signed_milliseconds() {
        let (_, command) = parse_args(&vec_str(&[
            "logs",
            "b",
            "--start-offset-ms",
            "-1",
            "--end-offset-ms",
            "0",
        ]))
        .unwrap();
        let (_, params, _) = super::command_to_rpc(command);
        assert_eq!(params["start_offset_ms"], -1);
        assert_eq!(params["end_offset_ms"], 0);
        assert!(parse_args(&vec_str(&["logs", "b", "--end-offset-ms", "2.5"])).is_err());
    }

    /// W3B: `--exclude-tag` repeats and maps to the same `exclude_tags` as MCP.
    #[test]
    fn logs_exclude_tag_repeats_into_one_list() {
        let args = vec_str(&[
            "logs",
            "bundle-1",
            "--min-level",
            "E",
            "--exclude-tag",
            "VendorHal",
            "--exclude-tag",
            "chatty",
        ]);
        let (_, cmd) = parse_args(&args).expect("logs args must parse");
        let CommandSpec::Logs { params } = cmd else {
            panic!("expected logs, got {cmd:?}");
        };
        assert_eq!(params["exclude_tags"], json!(["VendorHal", "chatty"]));
        assert_eq!(params["min_level"], "E");
        let (_, plain) = parse_args(&vec_str(&["logs", "bundle-1"])).unwrap();
        let CommandSpec::Logs { params } = plain else {
            panic!("expected logs");
        };
        assert!(
            params.get("exclude_tags").is_none(),
            "omitted excludes nothing"
        );
    }

    #[test]
    fn parses_global_flags_and_trim_subcommand() {
        let args = vec_str(&[
            "--data-dir",
            "/tmp/d",
            "--json",
            "--auto-start",
            "trim",
            "bundle-1",
            "--in-frame",
            "17",
            "--out-frame",
            "49",
            "--dest",
            "/tmp/out",
        ]);
        let (opts, cmd) = parse_args(&args).expect("trim args must parse");
        assert_eq!(opts.data_dir, Some(abs("/tmp/d")), "data_dir mismatch");
        assert_eq!(
            opts.output,
            OutputFormat::Json,
            "json flag must set Json output"
        );
        assert_eq!(
            opts.auto_start,
            AutoStartMode::Enabled,
            "auto-start flag must enable AutoStartMode"
        );
        assert_eq!(
            cmd,
            CommandSpec::Trim {
                target: "bundle-1".to_owned(),
                in_frame: Some(17),
                out_frame: Some(49),
                in_time_ns: None,
                out_time_ns: None,
                dest: Some(abs("/tmp/out")),
                burn_taps: false,
                include_share_mp4: false,
                trash_original: false,
            },
            "trim command must match"
        );

        let (_, burn_trim) = parse_args(&vec_str(&[
            "trim",
            "bundle-1",
            "--in-frame",
            "1",
            "--out-frame",
            "10",
            "--burn-taps",
            "--include-share-mp4",
            "--trash-original",
        ]))
        .expect("trim --burn-taps must parse");
        assert_eq!(
            burn_trim,
            CommandSpec::Trim {
                target: "bundle-1".to_owned(),
                in_frame: Some(1),
                out_frame: Some(10),
                in_time_ns: None,
                out_time_ns: None,
                dest: None,
                burn_taps: true,
                include_share_mp4: true,
                trash_original: true,
            },
            "trim burn-taps flags must match"
        );
    }

    #[test]
    fn parses_jobs_retarget_and_png_commands() {
        use arb_core::state::{SaveJobFilter, SaveJobState};
        let (_, list) = parse_args(&vec_str(&["jobs", "list", "--state", "in_progress"])).unwrap();
        assert_eq!(
            list,
            CommandSpec::JobsList {
                state: SaveJobFilter::InProgress
            }
        );
        for state in [
            SaveJobState::Pinned,
            SaveJobState::Draining,
            SaveJobState::Materializing,
        ] {
            assert!(SaveJobFilter::InProgress.matches(state));
        }
        for state in [
            SaveJobState::Completed,
            SaveJobState::Discarded,
            SaveJobState::FailedRetryable,
        ] {
            assert!(!SaveJobFilter::InProgress.matches(state));
        }
        assert!(parse_args(&vec_str(&["jobs", "list", "--state", "unknown"])).is_err());
        assert!(parse_args(&vec_str(&["share-mp4", "b", "--out", "wrong.mov"])).is_err());

        let retarget = parse_args(&vec_str(&[
            "jobs", "retarget", "job-42", "--dest", "/tmp/new", "--json",
        ]))
        .expect("jobs retarget must parse");
        assert_eq!(
            retarget.1,
            CommandSpec::JobsRetarget {
                job_id: "job-42".to_owned(),
                dest: Some(abs("/tmp/new")),
            },
            "retarget command must match"
        );

        let png = parse_args(&vec_str(&[
            "png",
            "/tmp/b1",
            "--frame",
            "23",
            "--out",
            "/tmp/f23.png",
        ]))
        .expect("png command must parse");
        assert_eq!(
            png.1,
            CommandSpec::Png {
                target: abs_string("/tmp/b1"),
                frame: 23,
                dest: PngDest::File(abs("/tmp/f23.png")),
            },
            "png command must match"
        );
        let png_dir = parse_args(&vec_str(&[
            "png",
            "/tmp/b1",
            "--frame",
            "1",
            "--out-dir",
            "/tmp/pngs",
        ]))
        .expect("png --out-dir must parse");
        assert_eq!(
            png_dir.1,
            CommandSpec::Png {
                target: abs_string("/tmp/b1"),
                frame: 1,
                dest: PngDest::Dir(abs("/tmp/pngs")),
            }
        );
        for bad in [
            &["png", "/tmp/b1", "--frame", "1"][..],
            &[
                "png",
                "/tmp/b1",
                "--frame",
                "1",
                "--out",
                "/tmp/a.png",
                "--out-dir",
                "/tmp/d",
            ][..],
        ] {
            assert!(parse_args(&vec_str(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn review_cli_paths_with_dotdot_are_normalized_identically_on_every_os() {
        use super::absolutize_path;
        let cwd = std::env::current_dir().expect("cwd");
        let resolved = absolutize_path(Path::new("a/../b/./c")).expect("absolutize");
        assert_eq!(
            resolved,
            cwd.join("b").join("c"),
            "`..`/`.` resolved textually"
        );
        assert!(
            !resolved
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
            "no `..` may reach arbd"
        );
        let up = absolutize_path(Path::new("../x")).expect("absolutize");
        assert!(
            up.is_absolute() && !up.to_string_lossy().contains(".."),
            "{up:?}"
        );
    }

    #[test]
    fn review_cli_defers_audio_and_save_window_to_persisted_config() {
        let (_, start) = parse_args(&vec_str(&["capture", "start"])).expect("capture start");
        match start {
            CommandSpec::CaptureStart { audio_enabled, .. } => {
                assert_eq!(
                    audio_enabled, None,
                    "no flag must defer to config.audio_enabled"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        let (_, no_audio) =
            parse_args(&vec_str(&["capture", "start", "--no-audio"])).expect("--no-audio");
        match no_audio {
            CommandSpec::CaptureStart { audio_enabled, .. } => {
                assert_eq!(audio_enabled, Some(false), "--no-audio forces off");
            }
            other => panic!("unexpected {other:?}"),
        }
        let (_, save) = parse_args(&vec_str(&["save"])).expect("save");
        match save {
            CommandSpec::Save { seconds, .. } => {
                assert_eq!(
                    seconds, None,
                    "no --seconds must defer to config.save_window_secs"
                );
            }
            other => panic!("unexpected {other:?}"),
        }
        let (_, save_n) = parse_args(&vec_str(&["save", "--seconds", "45"])).expect("save 45");
        match save_n {
            CommandSpec::Save { seconds, .. } => assert_eq!(seconds, Some(45), "explicit"),
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn r3_m8_absolutizes_relative_cli_paths_and_keeps_bundle_ids() {
        let cwd = std::env::current_dir().expect("cwd");

        let (_, save_cmd) =
            parse_args(&vec_str(&["save", "--dest", "rel/out"])).expect("save parses");
        assert_eq!(
            save_cmd,
            CommandSpec::Save {
                seconds: None,
                dest: Some(cwd.join("rel/out")),
                drain_timeout_ms: None,
            },
            "relative --dest must be absolutized against CLI cwd"
        );

        let (_, png_cmd) = parse_args(&vec_str(&[
            "png",
            "./my-bundle",
            "--frame",
            "3",
            "--out",
            "f3.png",
        ]))
        .expect("png parses");
        match png_cmd {
            CommandSpec::Png {
                target,
                frame,
                dest: PngDest::File(out),
            } => {
                assert!(
                    PathBuf::from(&target).is_absolute(),
                    "relative bundle path must be absolutized: {target}"
                );
                assert_eq!(frame, 3, "frame index mismatch");
                assert_eq!(
                    out,
                    cwd.join("f3.png"),
                    "relative --out must be absolutized"
                );
            }
            other => panic!("unexpected cmd: {other:?}"),
        }

        let (_, cap_cmd) = parse_args(&vec_str(&[
            "capture",
            "start",
            "--companion-jar",
            "jars/comp.jar",
            "--scrcpy-jar",
            "jars/scrcpy.jar",
        ]))
        .expect("capture start parses");
        match cap_cmd {
            CommandSpec::CaptureStart {
                companion_jar,
                scrcpy_jar,
                ..
            } => {
                assert_eq!(
                    companion_jar,
                    Some(cwd.join("jars/comp.jar")),
                    "companion_jar must be absolutized"
                );
                assert_eq!(
                    scrcpy_jar,
                    Some(cwd.join("jars/scrcpy.jar")),
                    "scrcpy_jar must be absolutized"
                );
            }
            other => panic!("unexpected cmd: {other:?}"),
        }

        let (_, inspect_id) =
            parse_args(&vec_str(&["inspect", "bundle-abc-123"])).expect("inspect parses");
        assert_eq!(
            inspect_id,
            CommandSpec::Inspect {
                target: "bundle-abc-123".to_owned(),
            },
            "plain catalog bundle ID must not be turned into a path"
        );
    }

    #[test]
    fn r3_s6_parses_bundles_close_and_open_holder_pid() {
        let (_, open_cmd) = parse_args(&vec_str(&[
            "bundles",
            "open",
            "bundle-1",
            "--holder-pid",
            "12345",
        ]))
        .expect("bundles open parses");
        assert_eq!(
            open_cmd,
            CommandSpec::BundlesOpen {
                target: "bundle-1".to_owned(),
                holder_pid: Some(12_345),
            },
            "bundles open must parse --holder-pid"
        );

        let (_, close_cmd) =
            parse_args(&vec_str(&["bundles", "close", "lease-99"])).expect("bundles close parses");
        assert_eq!(
            close_cmd,
            CommandSpec::BundlesClose {
                lease_id: "lease-99".to_owned(),
            },
            "bundles close must parse lease_id"
        );

        // #586-E: one page only on request; the plain list stays complete.
        let (_, listed) = parse_args(&vec_str(&["bundles", "list"])).expect("bundles list");
        assert_eq!(
            listed,
            CommandSpec::BundlesList {
                state: None,
                limit: None,
                cursor: None,
            },
            "bundles list without paging flags lists everything"
        );
        let (_, paged) = parse_args(&vec_str(&[
            "bundles", "list", "--state", "active", "--limit", "200", "--cursor", "1~b1",
        ]))
        .expect("bundles list page");
        assert_eq!(
            paged,
            CommandSpec::BundlesList {
                state: Some("active".to_owned()),
                limit: Some(200),
                cursor: Some("1~b1".to_owned()),
            },
            "bundles list must parse --limit and --cursor"
        );
        for limit in ["0", "201", "x"] {
            assert!(
                parse_args(&vec_str(&["bundles", "list", "--limit", limit])).is_err(),
                "--limit {limit} must be rejected"
            );
        }

        let (_, gc_default) = parse_args(&vec_str(&["bundles", "gc"])).expect("bundles gc");
        assert_eq!(
            gc_default,
            CommandSpec::BundlesGc {
                ignore_grace: false,
                dry_run: true,
            }
        );
        let (_, gc_now) =
            parse_args(&vec_str(&["bundles", "gc", "--now"])).expect("bundles gc --now");
        assert_eq!(
            gc_now,
            CommandSpec::BundlesGc {
                ignore_grace: true,
                dry_run: true
            }
        );
        assert!(parse_args(&vec_str(&["bundles", "gc", "--bogus"])).is_err());
        assert!(parse_args(&vec_str(&["bundles", "gc", "--yes", "--dry-run"])).is_err());
        assert!(matches!(
            parse_args(&vec_str(&["bundles", "gc", "--yes"])).unwrap().1,
            CommandSpec::BundlesGc { dry_run: false, .. }
        ));

        let (_, forget_one) =
            parse_args(&vec_str(&["bundles", "forget", "b-1"])).expect("bundles forget <id>");
        assert_eq!(
            forget_one,
            CommandSpec::BundlesForget {
                bundle_id: Some("b-1".to_owned()),
                all_missing: false,
            }
        );
        let (_, forget_all) = parse_args(&vec_str(&["bundles", "forget", "--all-missing"]))
            .expect("bundles forget --all-missing");
        assert_eq!(
            forget_all,
            CommandSpec::BundlesForget {
                bundle_id: None,
                all_missing: true,
            }
        );
        assert!(parse_args(&vec_str(&["bundles", "forget"])).is_err());
        assert!(parse_args(&vec_str(&["bundles", "forget", "b-1", "--all-missing"])).is_err());
    }

    #[test]
    fn r3_s17_maps_rpc_errors_and_failed_save_to_distinct_exit_codes_and_json_errors() {
        let not_found = CliError::from_rpc(RpcClientError::Rpc {
            details: None,
            error_code: None,
            code: RPC_ERR_NOT_FOUND,
            message: "missing".to_owned(),
        });
        assert_eq!(not_found.exit_code, EXIT_NOT_FOUND, "not found exit code");

        let conflict = CliError::from_rpc(RpcClientError::Rpc {
            details: None,
            error_code: Some("ALREADY_TRASHED".into()),
            code: RPC_ERR_CONFLICT,
            message: "busy".to_owned(),
        });
        assert_eq!(conflict.exit_code, EXIT_CONFLICT, "conflict exit code");

        let structured: Value =
            serde_json::from_str(&format_error(OutputFormat::Json, &conflict)).unwrap();
        assert_eq!(structured["error"]["error_code"], "ALREADY_TRASHED");
        assert_eq!(structured["error"]["retryable"], false);

        let invalid = CliError::from_rpc(RpcClientError::Rpc {
            details: None,
            error_code: None,
            code: RPC_ERR_INVALID_PARAMS,
            message: "bad path".to_owned(),
        });
        assert_eq!(
            invalid.exit_code, EXIT_USAGE_ERROR,
            "invalid params exit code"
        );

        let other = CliError::general("socket down");
        assert_eq!(
            other.exit_code, EXIT_GENERAL_ERROR,
            "general error exit code"
        );

        let save_err = CliError::save_failed_already_emitted();
        assert_eq!(
            save_err.exit_code, EXIT_SAVE_FAILED_RETRYABLE,
            "failed_retryable save must exit 3"
        );
        assert!(
            save_outcome_failed(
                &json!({ "bundle_id": null, "job": { "state": "failed_retryable" } })
            ),
            "null bundle_id must be detected as failed save"
        );
        assert!(
            save_outcome_failed(
                &json!({ "bundle_id": "bundle-1", "job": { "state": "failed_retryable" } })
            ),
            "failed_retryable state must be detected as failed save even when bundle_id is set"
        );
        assert!(
            !save_outcome_failed(
                &json!({ "bundle_id": "bundle-1", "job": { "state": "completed" } })
            ),
            "non-null bundle_id must succeed"
        );

        let formatted = format_error(OutputFormat::Json, &not_found);
        let parsed: Value = serde_json::from_str(&formatted).expect("JSON error must parse");
        assert_eq!(
            parsed["error"]["code"], RPC_ERR_NOT_FOUND,
            "JSON error code"
        );
        assert_eq!(
            parsed["error"]["exit_code"], EXIT_NOT_FOUND,
            "JSON error exit_code"
        );
        assert_eq!(parsed["error"]["message"], "missing", "JSON error message");
    }

    #[test]
    fn t1_parses_screenshot_save_logs_and_config_commands() {
        let cwd = std::env::current_dir().expect("cwd");

        let (_, shot) = parse_args(&vec_str(&[
            "screenshot",
            "--serial",
            "emu-5554",
            "--out",
            "shots/s1.png",
            "--overwrite",
        ]))
        .expect("screenshot parses");
        assert_eq!(
            shot,
            CommandSpec::Screenshot {
                source: "auto".to_owned(),
                serial: Some("emu-5554".to_owned()),
                out: Some(cwd.join("shots/s1.png")),
                out_dir: None,
                overwrite: true,
            },
            "screenshot command must match"
        );

        let (_, save_logs) = parse_args(&vec_str(&[
            "save-logs",
            "--window-secs",
            "90",
            "--dest",
            "logs-out",
        ]))
        .expect("save-logs parses");
        assert_eq!(
            save_logs,
            CommandSpec::SaveLogs {
                note: None,
                window_secs: Some(90),
                dest: Some(cwd.join("logs-out")),
                drain_timeout_ms: None,
            },
            "save-logs command must match"
        );

        let (_, cfg_get) = parse_args(&vec_str(&["config", "get"])).expect("config get parses");
        assert_eq!(cfg_get, CommandSpec::ConfigGet, "config get must match");

        let (_, cfg_set) = parse_args(&vec_str(&[
            "config",
            "set",
            "--save-window-secs",
            "120",
            "--audio-enabled",
            "false",
            "--audio-capture-mode",
            "output_compat",
            "--crash-autosave-cooldown-secs",
            "20",
            "--output-dir-override",
            "none",
            "--ide-default-save-action",
            "save_only",
        ]))
        .expect("config set parses");
        assert_eq!(
            cfg_set,
            CommandSpec::ConfigSet {
                patch: json!({
                    "save_window_secs": 120,
                    "audio_enabled": false,
                    "audio_capture_mode": "output_compat",
                    "crash_autosave_cooldown_secs": 20,
                    "output_dir_override": null,
                    "ide_default_save_action": "save_only",
                }),
            },
            "config set patch must match"
        );
    }

    #[test]
    fn t2b_parses_mcp_and_share_mp4_commands() {
        let cwd = std::env::current_dir().expect("cwd");
        let (_, mcp_cmd) = parse_args(&vec_str(&["mcp"])).expect("mcp parses");
        assert_eq!(mcp_cmd, CommandSpec::Mcp, "mcp command must match");

        let (_, share_cmd) = parse_args(&vec_str(&[
            "share-mp4",
            "bundle-7",
            "--in-frame",
            "5",
            "--out-frame",
            "20",
            "--out",
            "clips/out.mp4",
            "--trash-original",
        ]))
        .expect("share-mp4 parses");
        assert_eq!(
            share_cmd,
            CommandSpec::ShareMp4 {
                target: "bundle-7".to_owned(),
                in_frame: Some(5),
                out_frame: Some(20),
                in_time_ns: None,
                out_time_ns: None,
                out: Some(cwd.join("clips/out.mp4")),
                dest: None,
                keep_bundle: false,
                burn_taps: false,
                trash_original: true,
            },
            "share-mp4 command must match"
        );

        let (_, share_burn) = parse_args(&vec_str(&[
            "share-mp4",
            "bundle-7",
            "--keep-bundle",
            "--burn-taps",
        ]))
        .expect("share-mp4 burn");
        assert_eq!(
            share_burn,
            CommandSpec::ShareMp4 {
                target: "bundle-7".to_owned(),
                in_frame: None,
                out_frame: None,
                in_time_ns: None,
                out_time_ns: None,
                out: None,
                dest: None,
                keep_bundle: true,
                burn_taps: true,
                trash_original: false,
            },
            "share-mp4 --burn-taps must parse"
        );

        let err = parse_args(&vec_str(&["share-mp4", "bundle-7", "--in-frame", "5"]))
            .expect_err("half-specified range must fail");
        assert_eq!(
            err.exit_code, EXIT_USAGE_ERROR,
            "half range must be usage error"
        );
    }

    #[test]
    fn t6c_parses_logs_only_capture_start_wifi_serial_and_screenshot_dir_flags() {
        let cwd = std::env::current_dir().expect("cwd");

        let (_, cap) = parse_args(&vec_str(&[
            "capture-start",
            "--mode",
            "logs_only",
            "--serial",
            "192.168.1.50:5555",
        ]))
        .expect("capture-start alias must parse");
        match cap {
            CommandSpec::CaptureStart {
                serial,
                capture_mode,
                ..
            } => {
                assert_eq!(serial.as_deref(), Some("192.168.1.50:5555"));
                assert_eq!(capture_mode, Some(super::CaptureMode::LogsOnly));
            }
            other => panic!("unexpected command: {other:?}"),
        }

        let (_, cfg) = parse_args(&vec_str(&[
            "config",
            "set",
            "--capture-mode",
            "logs_only",
            "--device-serial",
            "adb-R3CN1234-AbCdEf._adb-tls-connect._tcp",
            "--screenshot-dir-override",
            "shots-dir",
        ]))
        .expect("config set T-6C flags must parse");
        assert_eq!(
            cfg,
            CommandSpec::ConfigSet {
                patch: json!({
                    "capture_mode": "logs_only",
                    "device_serial": "adb-R3CN1234-AbCdEf._adb-tls-connect._tcp",
                    "screenshot_dir_override": cwd.join("shots-dir"),
                }),
            }
        );

        let (_, shot_dir) = parse_args(&vec_str(&[
            "screenshot",
            "--serial",
            "[fe80::1]:5555",
            "--out-dir",
            "shots-dir",
        ]))
        .expect("screenshot --out-dir must parse");
        assert_eq!(
            shot_dir,
            CommandSpec::Screenshot {
                source: "auto".to_owned(),
                serial: Some("[fe80::1]:5555".to_owned()),
                out: None,
                out_dir: Some(cwd.join("shots-dir")),
                overwrite: false,
            }
        );

        let bad_serial = parse_args(&vec_str(&["capture-start", "--serial", "bad;rm -rf /"]))
            .expect_err("malformed serial must be rejected");
        assert_eq!(bad_serial.exit_code, EXIT_USAGE_ERROR);

        let both_out = parse_args(&vec_str(&[
            "screenshot",
            "--out",
            "a.png",
            "--out-dir",
            "shots",
        ]))
        .expect_err("passing both --out and --out-dir must fail");
        assert_eq!(both_out.exit_code, EXIT_USAGE_ERROR);
    }
}
