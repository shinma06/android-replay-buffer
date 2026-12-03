//! S3 shared-trace replay on the real `CapturePipeline` (ring on a temporary directory).
//!
//! Each capture start is `begin_live_session_with_mode`, as `start_selected_capture` does, and
//! every worker reaches the pipeline only through the generation-scoped calls its `LiveSink`
//! uses: `ingest_event_for_session`, `set_audio_status_for_session` and
//! `mark_stopped_if_current`. A worker keeps the generation it was started with, so a worker of
//! an earlier session replays its late events with its own (stale) token.
//!
//! Projection: generation, video (`down` = inactive, `live` = active and connected, `eof` =
//! active after the video connection was lost), audio while a session is active, the storage
//! pressure latch and whether a stream gap was recorded. The latch stays set until the user
//! re-arms capture (`capture.start` / `config.update` clear it), which the model encodes as
//! "stopped by pressure and not re-armed". Production also records a resume gap when the same
//! device starts a second session, so a gap is observed from generation 2 on. Device attach
//! (`AutoAttachTick`), save drains and lock steps are outside this projection.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arb_adb::adb::ReconnectClassification;
use arb_adb::mock::CaptureEvent;
use arb_adb::wire::{
    BootIdSource, HeartbeatPayload, HelloPayload, StreamHealthEntry, StreamId, StreamLifecycleState,
};
use arb_core::audio_policy::{AudioCaptureState, AudioCause};
use arb_core::config::CaptureMode;
use arb_core::state::RingBudgetPolicy;
use arb_core::time::{DiscontinuityEvent, DiscontinuityKind, StreamKind};
use arb_os::OsError;
use arb_os::fs::DiskSpaceInfo;
use arb_storage::ring::DiskSpaceProvider;
use arbd::capture::{CapturePipeline, SharedDiskSpaceProvider};
use serde::{Deserialize, Serialize};

use super::replay_common::{self, Production, Trace};
use super::{Audio, S3Action, S3Model, S3Mutation, S3State, Video};

const FILE: &str = "capture-s3-traces.json";
const SEC: i64 = 1_000_000_000;
const BOOT: &str = "boot-s3";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Obs {
    generation: u64,
    video: String,
    audio: String,
    pressure_latched: bool,
    gap_recorded: bool,
}

fn project(s: &S3State) -> Obs {
    let video = match s.video {
        Video::Down => "down",
        Video::Live => "live",
        Video::Eof => "eof",
    };
    let audio = match (s.video, s.audio) {
        (Video::Down, _) => "none",
        (_, Audio::Active) => "active",
        (_, Audio::Eof) => "eof",
        (_, Audio::Unavailable) => "unavailable",
    };
    Obs {
        generation: u64::from(s.generation),
        video: video.into(),
        audio: audio.into(),
        pressure_latched: s.storage_stopped || (!s.capture_enabled && !s.persisted_enabled),
        gap_recorded: s.gap_recorded || s.generation >= 2,
    }
}

#[derive(Debug)]
struct FakeDisk(Arc<AtomicU64>);

impl DiskSpaceProvider for FakeDisk {
    fn disk_space(&self, _path: &Path) -> Result<DiskSpaceInfo, OsError> {
        Ok(DiskSpaceInfo {
            available_bytes: self.0.load(Ordering::SeqCst),
            total_bytes: 1 << 41,
        })
    }
}

/// A production deviation the replay must detect (fail-first counterexamples).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drift {
    None,
    /// The old worker writes with the current generation instead of its own token.
    StaleWorkerUsesCurrentToken,
    /// The watchdog stops the session without recording the video gap.
    WatchdogWithoutGap,
    /// Shutdown leaves the capture session running.
    ShutdownWithoutStop,
}

pub(crate) struct Prod {
    _tmp: tempfile::TempDir,
    disk: Arc<AtomicU64>,
    cap: CapturePipeline,
    api33: bool,
    t: i64,
    worker: u64,
    stale: Option<u64>,
    drift: Drift,
}

fn streams(t: i64) -> Vec<StreamHealthEntry> {
    [
        StreamId::Control,
        StreamId::Logcat,
        StreamId::Video,
        StreamId::Audio,
    ]
    .into_iter()
    .map(|stream_id| StreamHealthEntry {
        stream_id,
        state: StreamLifecycleState::Running,
        restart_count: 0,
        emitted_seq: 1,
        last_pts_ns: t,
    })
    .collect()
}

fn disc(kind: DiscontinuityKind, stream: StreamKind, t: i64) -> CaptureEvent {
    CaptureEvent::Discontinuity(DiscontinuityEvent {
        kind,
        stream: Some(stream),
        boot_id: Some(BOOT.into()),
        start_boottime_ns: Some(t),
        end_boottime_ns: None,
        pc_cont_start_ns: t,
        pc_cont_end_ns: None,
        delta_ns: None,
        detail: Some("replay".into()),
    })
}

impl Prod {
    pub(crate) fn new(api33: bool, drift: Drift) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let disk = Arc::new(AtomicU64::new(1 << 40));
        let cap = CapturePipeline::open(
            tmp.path(),
            RingBudgetPolicy::default(),
            SharedDiskSpaceProvider::new(Arc::new(FakeDisk(Arc::clone(&disk)))),
        )
        .expect("capture pipeline");
        Self {
            _tmp: tmp,
            disk,
            cap,
            api33,
            t: 0,
            worker: 0,
            stale: None,
            drift,
        }
    }

    fn tick(&mut self) -> i64 {
        self.t += SEC;
        self.t
    }

    fn heartbeat(&mut self) -> CaptureEvent {
        let t = self.tick();
        CaptureEvent::Heartbeat {
            pc_cont_ns: t,
            boot_id: BOOT.into(),
            payload: HeartbeatPayload {
                boottime_ns: t,
                monotonic_ns: t,
                realtime_ns: 1_700_000_000 * SEC + t,
                streams: streams(t),
            },
        }
    }

    /// The current worker (`LiveSink`) pushes an event with its own generation.
    fn push(&mut self, event: CaptureEvent) -> Result<(), String> {
        self.cap
            .ingest_event_for_session(self.worker, event)
            .map_err(|e| e.to_string())
    }

    /// Stops the current session the way its worker or the daemon does and keeps the old
    /// worker around with its token.
    fn retire_worker(&mut self, was_live: bool) {
        if was_live {
            self.stale = Some(self.worker);
        }
    }

    fn is_live(&self) -> bool {
        self.cap.is_active()
    }
}

impl Production<S3Action, Obs> for Prod {
    fn apply(&mut self, action: &S3Action) -> Result<(), String> {
        match *action {
            S3Action::StartCapture => {
                self.worker = self
                    .cap
                    .begin_live_session_with_mode("emulator-5554", CaptureMode::VideoAndLogs);
                let t = self.tick();
                self.push(CaptureEvent::Hello {
                    pc_cont_ns: t,
                    payload: HelloPayload {
                        protocol_version: 1,
                        api_level: if self.api33 { 33 } else { 30 },
                        boot_count: 1,
                        boot_id_source: BootIdSource::KernelProcBootId,
                        is_emulator: true,
                        heartbeat_interval_ms: 250,
                        boot_id: BOOT.into(),
                        model: "Pixel".into(),
                        manufacturer: "Google".into(),
                        agent_version: "0.1.0".into(),
                        boot_id_detail: String::new(),
                    },
                    classification: ReconnectClassification::InitialConnection {
                        boot_id: BOOT.into(),
                        boot_id_source: BootIdSource::KernelProcBootId,
                    },
                })?;
                let beat = self.heartbeat();
                self.push(beat)?;
                let (state, cause) = if self.api33 {
                    (AudioCaptureState::Available, AudioCause::None)
                } else {
                    (AudioCaptureState::Unavailable, AudioCause::ApiBelowMin)
                };
                self.cap
                    .set_audio_status_for_session(self.worker, state, cause, None);
            }
            S3Action::StaleWorkerEvent => {
                let token = self.stale.take().ok_or("no stale worker")?;
                let token = if self.drift == Drift::StaleWorkerUsesCurrentToken {
                    self.cap.session_generation()
                } else {
                    token
                };
                // The late reader of the old session reports its video EOF and a failed
                // audio attempt; the old supervisor then exits.
                let t = self.tick();
                self.cap
                    .ingest_event_for_session(
                        token,
                        disc(DiscontinuityKind::ConnectionLost, StreamKind::Video, t),
                    )
                    .map_err(|e| e.to_string())?;
                self.cap.set_audio_status_for_session(
                    token,
                    AudioCaptureState::Unavailable,
                    AudioCause::DeviceCaptureFailed,
                    Some("late reader".into()),
                );
                self.cap.mark_stopped_if_current(token);
            }
            S3Action::VideoEof => {
                let t = self.tick();
                self.push(disc(
                    DiscontinuityKind::ConnectionLost,
                    StreamKind::Video,
                    t,
                ))?;
            }
            S3Action::WatchdogTick => {
                if self.drift != Drift::WatchdogWithoutGap {
                    let t = self.tick();
                    self.push(disc(DiscontinuityKind::StreamGap, StreamKind::Video, t))?;
                }
                let worker = self.worker;
                self.cap.mark_stopped_if_current(worker);
                self.retire_worker(true);
            }
            S3Action::AudioEof => {
                let t = self.tick();
                self.push(disc(DiscontinuityKind::StreamGap, StreamKind::Audio, t))?;
            }
            S3Action::StoragePressure => {
                if !self.is_live() {
                    return Err("pressure is only detected by a ring write".into());
                }
                self.disk.store(0, Ordering::SeqCst);
                let beat = self.heartbeat();
                self.push(beat)?;
                if !self.cap.is_storage_pressure_stopped() {
                    return Err("ring write did not stop on pressure".into());
                }
                self.retire_worker(true);
            }
            S3Action::DiskRecovered => self.disk.store(1 << 40, Ordering::SeqCst),
            // `capture.start` / `config.update {capture_enabled: true}` clear the latch.
            S3Action::UserRearm => self.cap.clear_storage_pressure_stop(),
            S3Action::Shutdown => {
                let was_live = self.is_live();
                if self.drift != Drift::ShutdownWithoutStop {
                    self.cap.mark_stopped();
                }
                self.retire_worker(was_live);
            }
            other => return Err(format!("{other:?} is outside the replay projection")),
        }
        Ok(())
    }

    fn observe(&mut self) -> Result<Obs, String> {
        let status = self.cap.status_view();
        let video = match (status.active, status.connected) {
            (false, _) => "down",
            (true, true) => "live",
            (true, false) => "eof",
        };
        let audio = match (status.active, status.audio_state, status.audio_cause) {
            (false, _, _) => "none",
            (true, AudioCaptureState::Available, _) => "active",
            (true, AudioCaptureState::Unavailable, Some(AudioCause::ApiBelowMin)) => "unavailable",
            (true, AudioCaptureState::Unavailable, _) => "eof",
            (true, other, cause) => return Err(format!("unexpected audio {other:?} {cause:?}")),
        };
        Ok(Obs {
            generation: self.cap.session_generation(),
            video: video.into(),
            audio: audio.into(),
            pressure_latched: status.storage_pressure_stopped,
            gap_recorded: self
                .cap
                .discontinuities()
                .iter()
                .any(|d| d.kind == DiscontinuityKind::StreamGap),
        })
    }
}

fn traces() -> Vec<Trace<S3Action, Obs>> {
    replay_common::check_model(FILE, &S3Model::default(), project)
}

fn make(drift: Drift) -> impl Fn(&Trace<S3Action, Obs>) -> Prod {
    move |trace| Prod::new(trace.init == 1, drift)
}

#[test]
fn s3_traces_are_model_executions() {
    let traces = traces();
    let steps: usize = traces.iter().map(|t| t.steps.len()).sum();
    println!("S3 traces: {} traces, {steps} steps", traces.len());
}

#[test]
fn s3_traces_replay_on_real_capture_pipeline() {
    let traces = traces();
    let steps = replay_common::replay(&S3Model::default(), &traces, make(Drift::None))
        .unwrap_or_else(|e| panic!("{e}"));
    println!(
        "S3 replay: {} traces, {steps} steps on CapturePipeline",
        traces.len()
    );
}

#[test]
fn s3_mutations_are_caught() {
    for (mutation, property, drift) in [
        (
            S3Mutation::StaleAccepted,
            "S3 stale generation never mutates current",
            Drift::StaleWorkerUsesCurrentToken,
        ),
        (
            S3Mutation::GaplessWatchdog,
            "S3 video-only EOF leads to reconnect with gap",
            Drift::WatchdogWithoutGap,
        ),
        (
            S3Mutation::ShutdownKeepsCapturing,
            "S3 shutdown leaves capture disabled, persisted flag intact",
            Drift::ShutdownWithoutStop,
        ),
    ] {
        let path = replay_common::counterexample(S3Model { mutation }, property);
        println!("{mutation:?}: {path:?}");
        let failure = replay_common::assert_drift_rejected(
            &S3Model::default(),
            &traces(),
            make(Drift::None),
            make(drift),
        );
        println!("{drift:?}: {failure}");
    }
}
