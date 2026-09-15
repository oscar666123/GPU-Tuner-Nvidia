use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogEntry {
    pub timestamp: String,
    pub level: String,
    pub action: String,
    pub success: bool,
    pub code: Option<String>,
    pub message: String,
}

pub struct LogStore {
    path: PathBuf,
    lock: Mutex<()>,
    warnings: Mutex<Vec<String>>,
}

impl LogStore {
    pub fn new(app_name: &str) -> Self {
        let mut dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push(app_name);
        Self {
            path: dir.join("gpu-tuner.log"),
            lock: Mutex::new(()),
            warnings: Mutex::new(Vec::new()),
        }
    }

    pub fn write(
        &self,
        level: &str,
        action: &str,
        success: bool,
        code: Option<&str>,
        message: &str,
    ) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Log lock was poisoned.".to_string())?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "Failed to create log directory {}: {error}",
                    parent.display()
                )
            })?;
        }
        let entry = LogEntry {
            timestamp: Utc::now().to_rfc3339(),
            level: level.to_string(),
            action: action.to_string(),
            success,
            code: code.map(ToOwned::to_owned),
            message: message.chars().take(8192).collect(),
        };
        let line = serde_json::to_string(&entry)
            .map_err(|error| format!("Failed to serialize log entry: {error}"))?;
        if self
            .path
            .metadata()
            .map(|m| m.len() >= MAX_LOG_BYTES)
            .unwrap_or(false)
        {
            crate::platform::replace_file(&self.path, &self.path.with_extension("log.1"))
                .map_err(|e| format!("Log rotation failed: {e}"))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|error| format!("Failed to open log file {}: {error}", self.path.display()))?;
        writeln!(file, "{line}")
            .map_err(|error| format!("Failed to write log file {}: {error}", self.path.display()))
    }

    pub fn write_best_effort(
        &self,
        level: &str,
        action: &str,
        success: bool,
        code: Option<&str>,
        message: &str,
    ) {
        if let Err(error) = self.write(level, action, success, code, message) {
            if let Ok(mut warnings) = self.warnings.lock() {
                if warnings.len() < 20 && !warnings.contains(&error) {
                    warnings.push(error);
                }
            }
        }
    }

    pub fn take_warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .map(|mut warnings| std::mem::take(&mut *warnings))
            .unwrap_or_else(|_| vec!["Log warning store unavailable".into()])
    }

    pub fn read(&self, offset: usize, limit: usize) -> Result<Vec<LogEntry>, String> {
        let _guard = self.lock.lock().map_err(|_| "Log lock was poisoned.")?;
        let mut entries = Vec::new();
        // Tail-read bounded bytes even for legacy logs created before rotation existed.
        for path in [&self.path, &self.path.with_extension("log.1")] {
            let mut file = match fs::File::open(path) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("Failed to open log: {e}")),
            };
            let len = file.metadata().map_err(|e| e.to_string())?.len();
            let start = len.saturating_sub(MAX_LOG_BYTES);
            file.seek(SeekFrom::Start(start))
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            file.take(MAX_LOG_BYTES)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            let content = String::from_utf8_lossy(&bytes);
            let mut lines = content.lines();
            if start > 0 {
                lines.next();
            } // Discard a possibly partial first record.
            let chunk: Vec<_> = lines
                .filter_map(|line| serde_json::from_str::<LogEntry>(line).ok())
                .collect();
            entries.extend(chunk.into_iter().rev());
        }
        Ok(entries
            .into_iter()
            .skip(offset)
            .take(limit.clamp(1, 200))
            .collect())
    }

    pub fn clear(&self) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Log lock was poisoned.".to_string())?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "Failed to create log directory {}: {error}",
                    parent.display()
                )
            })?;
        }
        let backup = self.path.with_extension("log.1");
        match fs::remove_file(backup) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Failed to clear rotated log: {e}")),
        }
        fs::write(&self.path, "")
            .map_err(|error| format!("Failed to clear log file {}: {error}", self.path.display()))
    }
}

const MAX_LOG_BYTES: u64 = 1024 * 1024;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rotates_pages_and_reports_logging_failure() {
        let dir = std::env::temp_dir().join(format!("gpu-log-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let store = LogStore {
            path: dir.join("test.log"),
            lock: Mutex::new(()),
            warnings: Mutex::new(Vec::new()),
        };
        for i in 0..300 {
            store
                .write("info", &i.to_string(), true, None, &"x".repeat(8192))
                .unwrap();
        }
        assert!(store.path.with_extension("log.1").exists());
        let first = store.read(0, 3).unwrap();
        assert_eq!(first[0].action, "299");
        assert_eq!(store.read(3, 2).unwrap()[0].action, "296");
        assert!(store.read(0, usize::MAX).unwrap().len() <= 200);
        store.clear().unwrap();
        assert!(store.read(0, 200).unwrap().is_empty());
        fs::remove_file(&store.path).unwrap();
        fs::create_dir(&store.path).unwrap();
        store.write_best_effort("info", "completed", true, None, "write already succeeded");
        assert_eq!(store.take_warnings().len(), 1);
        assert!(store.take_warnings().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
