use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    pub gpu_index: u32,
    #[serde(default)]
    pub gpu_uuid: Option<String>,
    pub power_limit_watts: Option<f64>,
    pub core_clock_mhz: Option<u32>,
    pub memory_clock_mhz: Option<u32>,
    pub core_clock_offset_mhz: Option<i32>,
    pub memory_clock_offset_mhz: Option<i32>,
    pub created_at: String,
    pub updated_at: String,
}

pub struct ProfileStore {
    path: PathBuf,
    lock: Mutex<()>,
}

impl ProfileStore {
    pub fn new(app_name: &str) -> Self {
        let mut dir = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
        dir.push(app_name);
        Self {
            path: dir.join("profiles.json"),
            lock: Mutex::new(()),
        }
    }

    pub fn list(&self) -> Result<Vec<Profile>, String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Profile lock was poisoned.".to_string())?;
        self.read_unlocked()
    }

    pub fn load(&self, name: &str) -> Result<Profile, String> {
        self.list()?
            .into_iter()
            .find(|profile| profile.name == name)
            .ok_or_else(|| format!("Profile '{name}' was not found."))
    }

    pub fn save(&self, mut profile: Profile) -> Result<(), String> {
        if profile.name.trim().is_empty() {
            return Err("Profile name is required.".to_string());
        }
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Profile lock was poisoned.".to_string())?;
        let mut profiles = self.read_unlocked()?;
        let now = Utc::now().to_rfc3339();
        if profile.created_at.trim().is_empty() {
            profile.created_at = now.clone();
        }
        profile.updated_at = now;

        if let Some(existing) = profiles.iter_mut().find(|item| item.name == profile.name) {
            profile.created_at = existing.created_at.clone();
            *existing = profile;
        } else {
            profiles.push(profile);
        }
        self.write_unlocked(&profiles)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let _guard = self
            .lock
            .lock()
            .map_err(|_| "Profile lock was poisoned.".to_string())?;
        let mut profiles = self.read_unlocked()?;
        let original_len = profiles.len();
        profiles.retain(|profile| profile.name != name);
        if profiles.len() == original_len {
            return Err(format!("Profile '{name}' was not found."));
        }
        self.write_unlocked(&profiles)
    }

    fn read_unlocked(&self) -> Result<Vec<Profile>, String> {
        if !self.path.exists() {
            return Ok(Vec::new());
        }
        let content = fs::read_to_string(&self.path).map_err(|error| {
            format!(
                "Failed to read profiles file {}: {error}",
                self.path.display()
            )
        })?;
        serde_json::from_str(&content)
            .map_err(|error| format!("Failed to parse profiles JSON: {error}"))
    }

    fn write_unlocked(&self, profiles: &[Profile]) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                format!(
                    "Failed to create profile directory {}: {error}",
                    parent.display()
                )
            })?;
        }
        let content = serde_json::to_string_pretty(profiles)
            .map_err(|error| format!("Failed to serialize profiles: {error}"))?;
        atomic_write(&self.path, content.as_bytes()).map_err(|error| {
            format!(
                "Failed to write profiles file {}: {error}",
                self.path.display()
            )
        })
    }
}

fn atomic_write(path: &std::path::Path, content: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let temp = path.with_extension(format!(
        "{}.{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temp)?;
    let outcome = (|| {
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        crate::platform::replace_file(&temp, path)
    })();
    if outcome.is_err() {
        let _ = fs::remove_file(&temp);
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replaces_existing_and_preserves_on_failure() {
        let dir = std::env::temp_dir().join(format!("gpu-profile-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("profiles.json");
        atomic_write(&path, b"old").unwrap();
        atomic_write(&path, b"new").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"new");
        // An open handle with no sharing makes Windows reject replacement.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let held = fs::OpenOptions::new()
                .read(true)
                .share_mode(0)
                .open(&path)
                .unwrap();
            assert!(atomic_write(&path, b"broken").is_err());
            drop(held);
            assert_eq!(fs::read(&path).unwrap(), b"new");
        }
        fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn old_profiles_load_with_missing_uuid() {
        let json = r#"{"name":"old","gpu_index":0,"created_at":"","updated_at":""}"#;
        let profile: Profile = serde_json::from_str(json).unwrap();
        assert!(profile.gpu_uuid.is_none());
    }
}
