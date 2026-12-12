use crate::gpu::models::Settings;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Profile {
    pub name: String,
    /// Informational; the UUID identifies the GPU.
    pub gpu_index: u32,
    #[serde(default)]
    pub gpu_uuid: Option<String>,
    #[serde(flatten)]
    pub settings: Settings,
    pub created_at: String,
    pub updated_at: String,
}

/// Profiles kept in one JSON file. Only the UI thread uses the store.
pub struct ProfileStore {
    path: PathBuf,
}

impl ProfileStore {
    pub fn new() -> Self {
        Self {
            path: crate::platform::data_dir().join("profiles.json"),
        }
    }

    pub fn list(&self) -> Result<Vec<Profile>, String> {
        let content = match fs::read_to_string(&self.path) {
            Ok(content) => content,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                return Err(format!(
                    "Failed to read profiles file {}: {e}",
                    self.path.display()
                ))
            }
        };
        serde_json::from_str(&content).map_err(|e| format!("Failed to parse profiles JSON: {e}"))
    }

    /// Insert or replace the profile with the same name, keeping its creation time.
    pub fn save(&self, mut profile: Profile) -> Result<(), String> {
        let mut profiles = self.list()?;
        let now = crate::platform::utc_timestamp();
        profile.updated_at = now.clone();
        match profiles.iter_mut().find(|p| p.name == profile.name) {
            Some(existing) => {
                profile.created_at = std::mem::take(&mut existing.created_at);
                *existing = profile;
            }
            None => {
                profile.created_at = now;
                profiles.push(profile);
            }
        }
        self.write(&profiles)
    }

    pub fn delete(&self, name: &str) -> Result<(), String> {
        let mut profiles = self.list()?;
        let count = profiles.len();
        profiles.retain(|profile| profile.name != name);
        if profiles.len() == count {
            return Err(format!("Profile '{name}' was not found."));
        }
        self.write(&profiles)
    }

    fn write(&self, profiles: &[Profile]) -> Result<(), String> {
        let content = serde_json::to_string_pretty(profiles)
            .map_err(|e| format!("Failed to serialize profiles: {e}"))?;
        if let Some(parent) = self.path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        atomic_write(&self.path, content.as_bytes())
            .map_err(|e| format!("Failed to write profiles file {}: {e}", self.path.display()))
    }
}

fn atomic_write(path: &Path, content: &[u8]) -> std::io::Result<()> {
    let temp = path.with_extension(format!("{}.tmp", std::process::id()));
    let outcome = (|| {
        let mut file = fs::File::create(&temp)?;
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
        use std::os::windows::fs::OpenOptionsExt;
        let held = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&path)
            .unwrap();
        assert!(atomic_write(&path, b"broken").is_err());
        drop(held);
        assert_eq!(fs::read(&path).unwrap(), b"new");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_the_file_format_and_loads_old_profiles() {
        let json = r#"{"name":"old","gpu_index":0,"created_at":"","updated_at":"","core_clock_offset_mhz":0}"#;
        let profile: Profile = serde_json::from_str(json).unwrap();
        assert!(profile.gpu_uuid.is_none());
        assert_eq!(profile.settings.core_clock_offset_mhz, Some(0));
        assert_eq!(profile.settings.power_limit_watts, None);
        let saved = serde_json::to_value(&profile).unwrap();
        assert_eq!(saved["core_clock_offset_mhz"], 0);
        assert!(saved["power_limit_watts"].is_null());
    }
}
