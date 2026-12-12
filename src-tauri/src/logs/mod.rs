use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;

const MAX_LOG_BYTES: u64 = 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub action: String,
    pub success: bool,
    pub message: String,
}

/// JSON-lines log with one rotated file. Writes come from several threads.
pub struct LogStore {
    path: PathBuf,
    lock: Mutex<()>,
    warnings: Mutex<Vec<String>>,
}

impl LogStore {
    pub fn new() -> Self {
        Self::at(crate::platform::data_dir().join("gpu-tuner.log"))
    }

    fn at(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
            warnings: Mutex::new(Vec::new()),
        }
    }

    fn rotated(&self) -> PathBuf {
        self.path.with_extension("log.1")
    }

    /// Append an entry. A failure is kept for `take_warnings` instead of being returned.
    pub fn log(&self, action: &str, success: bool, message: &str) {
        if let Err(error) = self.write(action, success, message) {
            if let Ok(mut warnings) = self.warnings.lock() {
                if warnings.len() < 20 && !warnings.contains(&error) {
                    warnings.push(error);
                }
            }
        }
    }

    fn write(&self, action: &str, success: bool, message: &str) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|_| "Log lock was poisoned.")?;
        let entry = LogEntry {
            timestamp: crate::platform::utc_timestamp(),
            level: if success { "info" } else { "error" }.into(),
            action: action.into(),
            success,
            message: message.chars().take(8192).collect(),
        };
        let line = serde_json::to_string(&entry)
            .map_err(|e| format!("Failed to serialize log entry: {e}"))?;
        let failed =
            |e: std::io::Error| format!("Failed to write log file {}: {e}", self.path.display());
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(failed)?;
        }
        if self.path.metadata().is_ok_and(|m| m.len() >= MAX_LOG_BYTES) {
            crate::platform::replace_file(&self.path, &self.rotated())
                .map_err(|e| format!("Log rotation failed: {e}"))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(failed)?;
        writeln!(file, "{line}").map_err(failed)
    }

    pub fn take_warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .map(|mut warnings| std::mem::take(&mut *warnings))
            .unwrap_or_else(|_| vec!["Log warning store unavailable".into()])
    }

    /// Newest-first page of at most `limit` entries after skipping `offset`.
    pub fn read(&self, offset: usize, limit: usize) -> Result<Vec<LogEntry>, String> {
        let _guard = self.lock.lock().map_err(|_| "Log lock was poisoned.")?;
        let limit = limit.clamp(1, 200);
        let mut skip = offset;
        let mut entries = Vec::with_capacity(limit);
        for path in [self.path.clone(), self.rotated()] {
            let mut file = match fs::File::open(&path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("Failed to open log: {e}")),
            };
            // Read a bounded tail, even of legacy logs created before rotation existed. Include
            // the preceding byte to recognize a record starting exactly at the cutoff.
            let len = file.metadata().map_err(|e| e.to_string())?.len();
            file.seek(SeekFrom::Start(len.saturating_sub(MAX_LOG_BYTES + 1)))
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            let content = String::from_utf8_lossy(&bytes);
            let mut lines = content.lines();
            if len > MAX_LOG_BYTES {
                lines.next();
            }
            for entry in lines
                .rev()
                .filter_map(|line| serde_json::from_str(line).ok())
            {
                if skip > 0 {
                    skip -= 1;
                } else {
                    entries.push(entry);
                    if entries.len() == limit {
                        return Ok(entries);
                    }
                }
            }
        }
        Ok(entries)
    }

    pub fn clear(&self) -> Result<(), String> {
        let _guard = self.lock.lock().map_err(|_| "Log lock was poisoned.")?;
        for path in [self.rotated(), self.path.clone()] {
            match fs::remove_file(&path) {
                Err(e) if e.kind() != ErrorKind::NotFound => {
                    return Err(format!("Failed to clear log {}: {e}", path.display()))
                }
                _ => {}
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paginates_across_files_and_keeps_a_record_at_the_tail_boundary() {
        let dir = std::env::temp_dir().join(format!("gpu-log-page-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let store = LogStore::at(dir.join("test.log"));
        // Old entries also carried a `code` field; it is ignored when read.
        let line = |action: &str| {
            format!(
                r#"{{"timestamp":"","level":"info","action":"{action}","success":true,"code":null,"message":""}}"#
            )
        };
        // Pad the oldest complete entry with JSON whitespace to place it exactly at the cutoff.
        let tail = format!("{}\ninvalid\n{}\n", line("middle"), line("newest"));
        let padding = " ".repeat(MAX_LOG_BYTES as usize - tail.len());
        fs::write(&store.path, format!("earlier\n{padding}{tail}")).unwrap();
        fs::write(store.rotated(), line("oldest")).unwrap();
        let actions: Vec<_> = store
            .read(1, 2)
            .unwrap()
            .into_iter()
            .map(|e| e.action)
            .collect();
        assert_eq!(actions, ["middle", "oldest"]);
        assert!(store.read(usize::MAX, 1).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rotates_pages_and_reports_logging_failure() {
        let dir = std::env::temp_dir().join(format!("gpu-log-test-{}", std::process::id()));
        let store = LogStore::at(dir.join("test.log"));
        for i in 0..300 {
            store
                .write(&i.to_string(), true, &"x".repeat(8192))
                .unwrap();
        }
        assert!(store.rotated().exists());
        assert_eq!(store.read(0, 3).unwrap()[0].action, "299");
        assert_eq!(store.read(3, 2).unwrap()[0].action, "296");
        assert!(store.read(0, usize::MAX).unwrap().len() <= 200);
        store.clear().unwrap();
        assert!(store.read(0, 200).unwrap().is_empty());
        fs::create_dir(&store.path).unwrap();
        store.log("completed", true, "write already succeeded");
        assert_eq!(store.take_warnings().len(), 1);
        assert!(store.take_warnings().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
