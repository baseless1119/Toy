//! Per-turn file checkpoints so users can safely undo the latest agent file edits.
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const MAX_CHECKPOINTS_PER_SESSION: usize = 20;
const MAX_SNAPSHOT_BYTES: usize = 4 * 1024 * 1024;

static CHECKPOINT_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileSnapshot {
    pub relative_path: String,
    pub existed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub utf8_content: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TurnCheckpoint {
    pub id: String,
    pub created_at: i64,
    pub label: String,
    pub files: Vec<FileSnapshot>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RestoreReport {
    pub restored_files: usize,
    pub removed_files: usize,
    pub skipped_files: usize,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SessionCheckpointsFile {
    checkpoints: Vec<TurnCheckpoint>,
}

#[derive(Debug)]
pub struct TurnCheckpointRecorder {
    project_root: PathBuf,
    session_id: String,
    label: String,
    seen: HashSet<PathBuf>,
    files: Vec<FileSnapshot>,
}

impl TurnCheckpointRecorder {
    #[must_use]
    pub fn new(project_root: PathBuf, session_id: String, label: String) -> Self {
        Self {
            project_root,
            session_id,
            label,
            seen: HashSet::new(),
            files: Vec::new(),
        }
    }

    /// Capture a file's pre-turn state before `edit_file` or `write_file` mutates it.
    /// Only the first snapshot per file in a turn is kept, so multiple edits to the same
    /// file in one turn still restore to the exact pre-turn content.
    pub fn record_before_mutation(&mut self, raw_path: &str) {
        let Some((absolute, relative)) = resolve_project_path(&self.project_root, raw_path) else {
            return;
        };
        if !self.seen.insert(absolute.clone()) {
            return;
        }
        let snapshot = if absolute.is_file() {
            let Ok(metadata) = fs::metadata(&absolute) else {
                return;
            };
            if metadata.len() > MAX_SNAPSHOT_BYTES as u64 {
                return;
            }
            let Ok(bytes) = fs::read(&absolute) else {
                return;
            };
            match String::from_utf8(bytes) {
                Ok(text) => FileSnapshot {
                    relative_path: relative,
                    existed: true,
                    utf8_content: Some(text),
                    raw_bytes: None,
                },
                Err(error) => FileSnapshot {
                    relative_path: relative,
                    existed: true,
                    utf8_content: None,
                    raw_bytes: Some(error.into_bytes()),
                },
            }
        } else {
            FileSnapshot {
                relative_path: relative,
                existed: false,
                utf8_content: None,
                raw_bytes: None,
            }
        };
        self.files.push(snapshot);
    }

    pub fn reset(&mut self, label: String) {
        self.label = label;
        self.seen.clear();
        self.files.clear();
    }

    /// Persist the recorded turn checkpoint if at least one file was captured.
    pub fn commit(&mut self) -> io::Result<Option<TurnCheckpoint>> {
        if self.files.is_empty() {
            return Ok(None);
        }
        let now = unix_timestamp();
        let seq = CHECKPOINT_SEQ.fetch_add(1, Ordering::Relaxed);
        let checkpoint = TurnCheckpoint {
            id: format!("cp-{now}-{seq}"),
            created_at: now,
            label: self.label.clone(),
            files: std::mem::take(&mut self.files),
        };
        self.seen.clear();
        let mut store = load_store(&self.project_root, &self.session_id)?;
        store.checkpoints.push(checkpoint.clone());
        if store.checkpoints.len() > MAX_CHECKPOINTS_PER_SESSION {
            let drop_count = store.checkpoints.len() - MAX_CHECKPOINTS_PER_SESSION;
            store.checkpoints.drain(..drop_count);
        }
        save_store(&self.project_root, &self.session_id, &store)?;
        Ok(Some(checkpoint))
    }
}

pub fn list_checkpoints(project_root: &Path, session_id: &str) -> io::Result<Vec<TurnCheckpoint>> {
    Ok(load_store(project_root, session_id)?.checkpoints)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointSummary {
    pub id: String,
    pub created_at: i64,
    pub label: String,
    pub modified_count: usize,
    pub created_count: usize,
    pub snapshot_bytes: usize,
    pub files: Vec<String>,
}

/// Computes a lightweight inspection summary of a checkpoint without touching disk.
#[must_use]
pub fn checkpoint_summary(checkpoint: &TurnCheckpoint) -> CheckpointSummary {
    let mut modified_count = 0usize;
    let mut created_count = 0usize;
    let mut snapshot_bytes = 0usize;
    let mut files = Vec::with_capacity(checkpoint.files.len());
    for file in &checkpoint.files {
        if file.existed {
            modified_count += 1;
            snapshot_bytes = snapshot_bytes.saturating_add(
                file.utf8_content
                    .as_ref()
                    .map_or(0, String::len)
                    .saturating_add(file.raw_bytes.as_ref().map_or(0, Vec::len)),
            );
        } else {
            created_count += 1;
        }
        files.push(file.relative_path.clone());
    }
    CheckpointSummary {
        id: checkpoint.id.clone(),
        created_at: checkpoint.created_at,
        label: checkpoint.label.clone(),
        modified_count,
        created_count,
        snapshot_bytes,
        files,
    }
}

/// Undo the most recent file checkpoint for `session_id`, restoring modified files
/// and removing files newly created during that turn.
pub fn undo_latest_checkpoint(
    project_root: &Path,
    session_id: &str,
) -> io::Result<Option<(TurnCheckpoint, RestoreReport)>> {
    let mut store = load_store(project_root, session_id)?;
    let Some(checkpoint) = store.checkpoints.pop() else {
        return Ok(None);
    };
    let report = apply_checkpoint(project_root, &checkpoint)?;
    save_store(project_root, session_id, &store)?;
    Ok(Some((checkpoint, report)))
}

/// Undo a specific checkpoint by its `checkpoint_id` without discarding unrelated checkpoints.
pub fn undo_checkpoint_by_id(
    project_root: &Path,
    session_id: &str,
    checkpoint_id: &str,
) -> io::Result<Option<(TurnCheckpoint, RestoreReport)>> {
    let mut store = load_store(project_root, session_id)?;
    let Some(index) = store
        .checkpoints
        .iter()
        .position(|checkpoint| checkpoint.id == checkpoint_id)
    else {
        return Ok(None);
    };
    let checkpoint = store.checkpoints.remove(index);
    let report = apply_checkpoint(project_root, &checkpoint)?;
    save_store(project_root, session_id, &store)?;
    Ok(Some((checkpoint, report)))
}

fn apply_checkpoint(project_root: &Path, checkpoint: &TurnCheckpoint) -> io::Result<RestoreReport> {
    let mut report = RestoreReport::default();
    for snapshot in &checkpoint.files {
        let Some((target, _)) = resolve_project_path(project_root, &snapshot.relative_path) else {
            report.skipped_files += 1;
            continue;
        };
        if snapshot.existed {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            if let Some(text) = &snapshot.utf8_content {
                fs::write(&target, text)?;
                report.restored_files += 1;
            } else if let Some(bytes) = &snapshot.raw_bytes {
                fs::write(&target, bytes)?;
                report.restored_files += 1;
            } else {
                report.skipped_files += 1;
            }
        } else if target.exists() {
            if target.is_file() {
                fs::remove_file(&target)?;
                report.removed_files += 1;
            } else {
                report.skipped_files += 1;
            }
        }
    }
    Ok(report)
}

fn checkpoints_file_path(project_root: &Path, session_id: &str) -> io::Result<PathBuf> {
    if session_id.is_empty()
        || session_id.contains("..")
        || session_id.contains(['/', '\\', ':', '\0'])
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid session id for checkpoint: {session_id}"),
        ));
    }
    Ok(project_root
        .join(".toy")
        .join("checkpoints")
        .join(format!("{session_id}.json")))
}

fn load_store(project_root: &Path, session_id: &str) -> io::Result<SessionCheckpointsFile> {
    let path = checkpoints_file_path(project_root, session_id)?;
    match fs::read_to_string(&path) {
        Ok(content) => serde_json::from_str(&content)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(SessionCheckpointsFile::default())
        }
        Err(error) => Err(error),
    }
}

fn save_store(
    project_root: &Path,
    session_id: &str,
    store: &SessionCheckpointsFile,
) -> io::Result<()> {
    let path = checkpoints_file_path(project_root, session_id)?;
    if store.checkpoints.is_empty() {
        if path.exists() {
            let _ = fs::remove_file(&path);
        }
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string(store)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    let seq = CHECKPOINT_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp = path.with_extension(format!("json.{}.{seq}.tmp", std::process::id()));
    fs::write(&temp, json)?;
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

/// Resolve `raw_path` relative to `project_root` while rejecting path traversal outside the project.
fn resolve_project_path(project_root: &Path, raw_path: &str) -> Option<(PathBuf, String)> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let canonical_root = project_root
        .canonicalize()
        .unwrap_or_else(|_| project_root.to_path_buf());
    let candidate = if Path::new(trimmed).is_absolute() {
        PathBuf::from(trimmed)
    } else {
        canonical_root.join(trimmed)
    };
    let normalized = normalize_lexical(&candidate);
    let relative = normalized.strip_prefix(&canonical_root).ok()?;
    if relative.as_os_str().is_empty() {
        return None;
    }
    let relative_str = relative.to_string_lossy().replace('\\', "/");
    Some((normalized, relative_str))
}

fn normalize_lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn unix_timestamp() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| {
            i64::try_from(duration.as_secs()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::{list_checkpoints, undo_latest_checkpoint, TurnCheckpointRecorder};

    fn temp_project(name: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("toy-checkpoint-{name}-{nanos}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        dir
    }

    #[test]
    fn records_and_undoes_modified_and_created_files_preserving_first_snapshot() {
        let root = temp_project("undo");
        let existing = root.join("src").join("main.rs");
        std::fs::create_dir_all(existing.parent().expect("parent")).expect("mkdir src");
        std::fs::write(&existing, "fn main() { println!(\"v1\"); }\n").expect("write v1");
        let created = root.join("new_file.txt");

        let mut recorder =
            TurnCheckpointRecorder::new(root.clone(), "sess-1".into(), "edit main".into());
        recorder.record_before_mutation("src/main.rs");
        std::fs::write(&existing, "fn main() { println!(\"v2\"); }\n").expect("write v2");
        // Second edit to the same file in the same turn must keep v1 as the snapshot.
        recorder.record_before_mutation("src/main.rs");
        std::fs::write(&existing, "fn main() { println!(\"v3\"); }\n").expect("write v3");

        recorder.record_before_mutation("new_file.txt");
        std::fs::write(&created, "hello").expect("write new");

        let cp = recorder
            .commit()
            .expect("commit")
            .expect("checkpoint created");
        assert_eq!(cp.files.len(), 2);
        assert_eq!(list_checkpoints(&root, "sess-1").expect("list").len(), 1);

        let (undone, report) = undo_latest_checkpoint(&root, "sess-1")
            .expect("undo")
            .expect("some checkpoint");
        assert_eq!(undone.id, cp.id);
        assert_eq!(report.restored_files, 1);
        assert_eq!(report.removed_files, 1);
        assert_eq!(
            std::fs::read_to_string(&existing).expect("read restored"),
            "fn main() { println!(\"v1\"); }\n"
        );
        assert!(!created.exists());
        assert_eq!(list_checkpoints(&root, "sess-1").expect("list").len(), 0);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ignores_paths_outside_project_root() {
        let root = temp_project("outside");
        let mut recorder =
            TurnCheckpointRecorder::new(root.clone(), "sess-2".into(), "escape".into());
        recorder.record_before_mutation("../outside.txt");
        assert!(recorder.commit().expect("commit").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn summarizes_and_undoes_specific_checkpoint_by_id() {
        let root = temp_project("by-id");
        let a = root.join("a.txt");
        let b = root.join("b.txt");
        std::fs::write(&a, "a-v1").unwrap();
        std::fs::write(&b, "b-v1").unwrap();

        let mut recorder =
            TurnCheckpointRecorder::new(root.clone(), "sess-3".into(), "turn 1".into());
        recorder.record_before_mutation("a.txt");
        std::fs::write(&a, "a-v2").unwrap();
        recorder.record_before_mutation("new.txt");
        std::fs::write(root.join("new.txt"), "created").unwrap();
        let cp1 = recorder.commit().unwrap().unwrap();

        recorder.reset("turn 2".into());
        recorder.record_before_mutation("b.txt");
        std::fs::write(&b, "b-v2").unwrap();
        let cp2 = recorder.commit().unwrap().unwrap();

        let summary = super::checkpoint_summary(&cp1);
        assert_eq!(summary.modified_count, 1);
        assert_eq!(summary.created_count, 1);
        assert_eq!(summary.snapshot_bytes, 4);
        assert_eq!(summary.files, vec!["a.txt", "new.txt"]);

        assert!(super::undo_checkpoint_by_id(&root, "sess-3", "missing-id")
            .unwrap()
            .is_none());
        let (undone, report) = super::undo_checkpoint_by_id(&root, "sess-3", &cp1.id)
            .unwrap()
            .expect("cp1 undone");
        assert_eq!(undone.id, cp1.id);
        assert_eq!(report.restored_files, 1);
        assert_eq!(report.removed_files, 1);
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "a-v1");
        assert!(!root.join("new.txt").exists());
        // cp2 remains intact and untouched.
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "b-v2");
        let remaining = list_checkpoints(&root, "sess-3").unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, cp2.id);

        let _ = std::fs::remove_dir_all(&root);
    }
}
