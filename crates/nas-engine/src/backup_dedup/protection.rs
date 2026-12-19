//! Guardas RAII y recuperación ante interrupción para Btrfs `ro` e inmutabilidad (`chattr +i`).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use nas_exec::{CommandSpec, Runner};
use serde::{Deserialize, Serialize};

#[cfg(test)]
pub(super) use crate::helpers::fs::parse_lsattr_has_immutable;

pub(super) fn container_has_inner_immutable_attr(runner: &Runner, container: &Path) -> bool {
    let Ok(entries) = fs::read_dir(container) else {
        return false;
    };
    let mut samples: Vec<PathBuf> = Vec::new();
    let mut first_dir: Option<PathBuf> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if meta.file_type().is_symlink() {
            continue;
        }
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == ".freeze_meta.json" || name.starts_with(".nas_dedup_") {
            continue;
        }
        if meta.is_file() {
            samples.push(path);
            break;
        }
        if meta.is_dir() && first_dir.is_none() {
            first_dir = Some(path);
        }
    }
    if let Some(dir) = first_dir {
        if samples.is_empty() {
            if let Ok(sub_entries) = fs::read_dir(&dir) {
                for sub in sub_entries.flatten() {
                    let sp = sub.path();
                    if fs::symlink_metadata(&sp)
                        .map(|m| !m.file_type().is_symlink())
                        .unwrap_or(false)
                    {
                        samples.push(sp);
                        break;
                    }
                }
            }
        }
        samples.push(dir);
    }

    for sample in samples {
        if crate::helpers::fs::has_immutable_flag(runner, &sample) {
            return true;
        }
    }
    false
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub(super) struct DedupProtectionState {
    pub(super) ro_subvols: Vec<PathBuf>,
    pub(super) containers: Vec<PathBuf>,
}

pub(super) fn guard_state_path(hist_task_dir: &Path) -> PathBuf {
    hist_task_dir.join(".nas_dedup_guard.json")
}

pub(super) fn restore_container_protection(runner: &Runner, state: &DedupProtectionState) {
    for ro_sub in &state.ro_subvols {
        let _ = runner.run(
            &CommandSpec::new("btrfs")
                .args(["property", "set", &ro_sub.to_string_lossy(), "ro", "true"])
                .timeout(Duration::from_secs(30)),
        );
    }
    for container in &state.containers {
        let _ = runner.run(
            &CommandSpec::new("chattr")
                .args(["+i", &container.to_string_lossy()])
                .timeout(Duration::from_secs(15)),
        );
    }
}

pub(super) fn recover_interrupted_dedup_guard(runner: &Runner, hist_task_dir: &Path) {
    let path = guard_state_path(hist_task_dir);
    let Ok(raw) = fs::read_to_string(&path) else {
        return;
    };
    if let Ok(state) = serde_json::from_str::<DedupProtectionState>(&raw) {
        restore_container_protection(runner, &state);
    }
    let _ = fs::remove_file(&path);
}

pub(super) struct ContainerProtectionGuard<'a> {
    runner: &'a Runner,
    state_file: PathBuf,
    enabled: bool,
    state: DedupProtectionState,
    restored: bool,
}

impl<'a> ContainerProtectionGuard<'a> {
    pub(super) fn new(runner: &'a Runner, hist_task_dir: &Path, enabled: bool) -> Self {
        Self {
            runner,
            state_file: guard_state_path(hist_task_dir),
            enabled,
            state: DedupProtectionState::default(),
            restored: false,
        }
    }

    fn persist(&self) {
        if !self.enabled {
            return;
        }
        if let Some(parent) = self.state_file.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string(&self.state) {
            if let Ok(mut f) = fs::OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(true)
                .open(&self.state_file)
            {
                if f.write_all(json.as_bytes()).is_ok() {
                    let _ = f.sync_all();
                }
            }
        }
    }

    pub(super) fn record_ro_subvol(&mut self, path: PathBuf) {
        if !self.state.ro_subvols.contains(&path) {
            self.state.ro_subvols.push(path);
            self.persist();
        }
    }

    pub(super) fn record_container(&mut self, path: PathBuf) {
        if !self.state.containers.contains(&path) {
            self.state.containers.push(path);
            self.persist();
        }
    }

    pub(super) fn restore_now(&mut self) {
        if self.restored || !self.enabled {
            self.restored = true;
            return;
        }
        restore_container_protection(self.runner, &self.state);
        let _ = fs::remove_file(&self.state_file);
        self.restored = true;
    }
}

impl Drop for ContainerProtectionGuard<'_> {
    fn drop(&mut self) {
        self.restore_now();
    }
}
