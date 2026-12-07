//! Save preflight, failure classification and durable one-shot maintenance.

use crate::{DaemonError, DaemonState, capture::phase2_materialize, time_util::next_id};
use arb_core::info_code::SaveInfoCode;
use arb_core::save_failure::{SaveFailureClass, SaveFailureIoKind, SaveFailureStage, classify};
use arb_storage::catalog::{CatalogSaveJob, parse_utc_timestamp_ns};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
};

fn output_dir_error(dir: &Path, error: io::Error) -> DaemonError {
    let kind = arb_os::fs::save_failure_io_kind(&error);
    if classify(SaveFailureStage::Preflight, kind) == SaveFailureClass::PermanentDestination {
        DaemonError::OutputDirUnusable {
            dest_dir: dir.to_owned(),
            kind,
        }
    } else {
        error.into()
    }
}

fn missing_output_dirs(dir: &Path) -> Result<Vec<&Path>, DaemonError> {
    let mut missing = Vec::new();
    for path in dir.ancestors().take_while(|p| !p.as_os_str().is_empty()) {
        match fs::metadata(path) {
            Ok(meta) if meta.is_dir() => break,
            Ok(_) => return Err(output_dir_error(dir, io::ErrorKind::NotADirectory.into())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => missing.push(path),
            Err(e) => return Err(output_dir_error(dir, e)),
        }
    }
    Ok(missing)
}

pub(super) fn check_export_dir(dir: &Path) -> Result<(), DaemonError> {
    missing_output_dirs(dir).map(drop)
}

pub(super) fn output_parent(path: &Path) -> Result<&Path, DaemonError> {
    path.parent()
        .ok_or_else(|| DaemonError::InvalidParams("出力先の親ディレクトリがありません".into()))
}

// Track only directories created by exports still in flight. The mutex covers
// directory acquisition and cleanup; encoding and publishing run independently.
static PENDING_DIRS: Mutex<BTreeMap<PathBuf, PendingDir>> = Mutex::new(BTreeMap::new());

struct PendingDir {
    users: usize,
    published: bool,
}

#[derive(Default)]
pub(super) struct ExportDirs {
    held: BTreeSet<PathBuf>,
    created: bool,
    published: bool,
}

impl ExportDirs {
    pub(super) fn prepare(&mut self, dir: &Path) -> Result<(), DaemonError> {
        let dir = arb_os::display::public_path(dir);
        let mut pending = PENDING_DIRS.lock().unwrap_or_else(PoisonError::into_inner);
        let missing = missing_output_dirs(&dir)?;
        for path in dir.ancestors().skip(missing.len()) {
            if let Some(entry) = pending.get_mut(path)
                && self.held.insert(path.to_owned())
            {
                entry.users += 1;
            }
        }
        for path in missing.into_iter().rev() {
            match fs::create_dir(path) {
                Ok(()) => {
                    pending.insert(
                        path.to_owned(),
                        PendingDir {
                            users: 1,
                            published: false,
                        },
                    );
                    self.held.insert(path.to_owned());
                    self.created = true;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => {}
                Err(e) => return Err(output_dir_error(&dir, e)),
            }
        }
        drop(pending);
        probe_writable(&dir).map_err(|e| output_dir_error(&dir, e))
    }

    pub(super) fn finish(mut self) -> Vec<SaveInfoCode> {
        self.published = true;
        if self.created {
            vec![SaveInfoCode::CreatedDestDir]
        } else {
            Vec::new()
        }
    }
}

impl Drop for ExportDirs {
    fn drop(&mut self) {
        let mut pending = PENDING_DIRS.lock().unwrap_or_else(PoisonError::into_inner);
        for dir in self.held.iter().rev() {
            if let Some(entry) = pending.get_mut(dir) {
                entry.users -= 1;
                entry.published |= self.published;
                if entry.users == 0 {
                    if !entry.published {
                        let _ = fs::remove_dir(dir);
                    }
                    pending.remove(dir);
                }
            }
        }
    }
}

fn probe_writable(dir: &Path) -> io::Result<()> {
    let probe = dir.join(next_id(".arb-probe"));
    drop(fs::File::create_new(&probe)?);
    fs::remove_file(probe)
}

pub(super) fn probe_output_parent(path: &Path) -> Result<bool, DaemonError> {
    probe_output_root(output_parent(path)?)
}

pub(super) fn probe_output_root(dir: &Path) -> Result<bool, DaemonError> {
    let result = (|| {
        let created = if dir.is_dir() {
            false
        } else {
            if let Some(parent) = dir.parent() {
                fs::create_dir_all(parent)?;
            }
            match fs::create_dir(dir) {
                Ok(()) => true,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && dir.is_dir() => false,
                Err(e) => return Err(e),
            }
        };
        probe_writable(dir)?;
        Ok(created)
    })();
    result.map_err(|error| output_dir_error(dir, error))
}

pub(super) fn failure_class(stage: SaveFailureStage, error: &DaemonError) -> SaveFailureClass {
    use arb_storage::StorageError;
    use std::error::Error;
    let mut cause: Option<&dyn Error> = Some(error);
    while let Some(err) = cause {
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            return classify(stage, arb_os::fs::save_failure_io_kind(io));
        }
        cause = err.source();
    }
    let kind = match error {
        DaemonError::SaveFailed(_) | DaemonError::Storage(StorageError::MissingSaveData(_)) => {
            SaveFailureIoKind::ChunkMissing
        }
        DaemonError::Storage(StorageError::Os(arb_os::OsError::AlreadyExists { .. })) => {
            SaveFailureIoKind::PrivateDirConflict
        }
        DaemonError::Json(_) | DaemonError::Storage(StorageError::CorruptData { .. }) => {
            SaveFailureIoKind::ChunkCorrupt
        }
        _ => SaveFailureIoKind::Other,
    };
    classify(stage, kind)
}

pub(super) fn eligible_ms(job: &CatalogSaveJob, after_secs: u64) -> Option<i64> {
    if after_secs == 0
        || job.rescue_attempted
        || !matches!(
            job.failure_class,
            Some(SaveFailureClass::Transient | SaveFailureClass::PermanentDestination)
        )
    {
        return None;
    }
    i64::try_from(
        parse_utc_timestamp_ns(&job.updated_at_utc)? / 1_000_000 + i128::from(after_secs) * 1000,
    )
    .ok()
}

impl DaemonState {
    pub(super) fn rescue_failed_jobs(&self, now_ms: i64) -> Result<(), DaemonError> {
        let after = self
            .lock(&self.user_config, "user config")?
            .failed_job_rescue_after_secs;
        if after == 0 {
            return Ok(());
        }
        for job in self.catalog.failed_save_jobs()? {
            if eligible_ms(&job, after).is_none_or(|at| at > now_ms) {
                continue;
            }
            let id = &job.job.job_id;
            let plan = {
                let cap = self.lock_capture()?;
                if !self.catalog.claim_rescue(id, &job.updated_at_utc)? {
                    continue;
                }
                cap.prepare_rescue(&self.catalog, &job)
            };
            // Each claim is durable, even if the destination is full or the daemon restarts.
            if let Ok(plan) = plan {
                phase2_materialize(&plan, &self.catalog, id)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_exports_keep_shared_directories_until_publication_or_last_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("new").join("nested");
        for publish in [false, true] {
            let mut creator = ExportDirs::default();
            creator.prepare(&dir).unwrap();
            let mut peer = ExportDirs::default();
            peer.prepare(&dir).unwrap();
            if publish {
                assert_eq!(creator.finish(), [SaveInfoCode::CreatedDestDir]);
            } else {
                drop(creator);
            }
            assert!(dir.is_dir(), "the peer is still publishing here");
            drop(peer);
            assert_eq!(dir.exists(), publish);
            assert_eq!(dir.parent().unwrap().exists(), publish);
        }
    }
}
