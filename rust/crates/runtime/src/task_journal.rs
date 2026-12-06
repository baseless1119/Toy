//! Append-only recovery records for a single task. A worker owns all file IO.
use serde_json::{json, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const MAX_RETAINED_TASK_LOGS: usize = 30;

pub struct TaskJournal {
    sender: Option<mpsc::SyncSender<(u64, Value)>>,
    worker: Option<thread::JoinHandle<()>>,
    start: Instant,
}

impl TaskJournal {
    #[must_use]
    #[allow(clippy::needless_pass_by_value)]
    pub fn open(path: PathBuf, estimate_secs: u64, identity: Value) -> Self {
        let (tx, rx) = mpsc::sync_channel::<(u64, Value)>(256);
        let start = Instant::now();
        let worker = thread::spawn(move || {
            let run = || -> io::Result<()> {
                if let Some(dir) = path.parent() {
                    fs::create_dir_all(dir)?;
                    prune_old_files(dir, MAX_RETAINED_TASK_LOGS);
                }
                let raw_file = OpenOptions::new()
                    .create_new(true)
                    .write(true)
                    .open(&path)?;
                let mut file = BufWriter::new(raw_file);
                let epoch = u64::try_from(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_millis(),
                )
                .unwrap_or(u64::MAX);
                let mut last_activity = 0;
                let mut next_check = 30_000;
                loop {
                    let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
                    let record = if elapsed >= next_check {
                        next_check = elapsed + 30_000;
                        json!({"stage":"heartbeat","elapsed_ms":elapsed,"idle_ms":elapsed.saturating_sub(last_activity),"over_estimate":elapsed / 1000 >= estimate_secs})
                    } else {
                        match rx.recv_timeout(Duration::from_millis(next_check - elapsed)) {
                            Ok((at, event)) => {
                                last_activity = at;
                                json!({"elapsed_ms":at,"event":event})
                            }
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        }
                    };
                    writeln!(file, "{}", json!({"started_unix_ms":epoch,"record":record}))?;
                    file.flush()?;
                }
                file.flush()?;
                file.into_inner()
                    .map_err(io::IntoInnerError::into_error)?
                    .sync_data()
            };
            if let Err(error) = run() {
                eprintln!("task journal {}: {error}", path.display());
            }
        });
        let journal = Self {
            sender: Some(tx),
            worker: Some(worker),
            start,
        };
        journal.record(json!({"stage":"start","pid":std::process::id(),"estimate_secs":estimate_secs,"task":identity}));
        journal
    }

    pub fn record(&self, event: Value) {
        if let Some(sender) = &self.sender {
            let elapsed = u64::try_from(self.start.elapsed().as_millis()).unwrap_or(u64::MAX);
            let _ = sender.send((elapsed, event));
        }
    }

    /// 仅记录有诊断价值的生命周期里程碑，过滤高频 `TextDelta` 与超大工具输出正文，
    /// 避免单轮流式响应触发数千次无效日志写入与磁盘膨胀。
    pub fn event(&self, event: &crate::AgentEvent) {
        let value = match event {
            crate::AgentEvent::TextDelta(_) => return,
            crate::AgentEvent::ToolCallStart { id, name, .. } => json!({
                "type": "tool_call_start",
                "id": id,
                "name": name,
            }),
            crate::AgentEvent::ToolCallEnd {
                id,
                output,
                is_error,
                duration_ms,
                exit_code,
                cancelled,
                timed_out,
                ..
            } => json!({
                "type": "tool_call_end",
                "id": id,
                "is_error": is_error,
                "duration_ms": duration_ms,
                "exit_code": exit_code,
                "cancelled": cancelled,
                "timed_out": timed_out,
                "output_bytes": output.len(),
            }),
            other => match serde_json::to_value(other) {
                Ok(val) => val,
                Err(_) => return,
            },
        };
        self.record(value);
    }
}

/// 保留目录内最新的 `max_keep` 个文件，静默清理更早的日志文件（忽略被占用的文件）。
pub(crate) fn prune_old_files(dir: &Path, max_keep: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let modified = entry
                .metadata()
                .ok()
                .and_then(|meta| meta.modified().ok())
                .unwrap_or(UNIX_EPOCH);
            Some((modified, path))
        })
        .collect();
    if files.len() < max_keep {
        return;
    }
    files.sort_by_key(|(modified, _)| std::cmp::Reverse(*modified));
    for (_, stale) in files.into_iter().skip(max_keep.saturating_sub(1)) {
        let _ = fs::remove_file(stale);
    }
}

impl Drop for TaskJournal {
    fn drop(&mut self) {
        self.sender.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
