use std::path::Path;

/// Restrict both the driver library and its dependencies to Windows System32.
#[cfg(windows)]
pub fn load_driver(name: &str) -> Result<libloading::Library, String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
    }
    if !matches!(name, "nvml.dll" | "nvapi64.dll") {
        return Err("Unrecognized driver library".into());
    }
    let mut buffer = vec![0u16; 32768];
    let len = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) };
    if len == 0 || len as usize >= buffer.len() {
        return Err(format!(
            "System directory query failed: {}",
            std::io::Error::last_os_error()
        ));
    }
    let path = std::path::PathBuf::from(OsString::from_wide(&buffer[..len as usize])).join(name);
    unsafe {
        libloading::os::windows::Library::load_with_flags(&path, 0x00000800)
            .map(Into::into)
            .map_err(|error| format!("Failed to load trusted driver {}: {error}", path.display()))
    }
}

#[cfg(not(windows))]
pub fn load_driver(_: &str) -> Result<libloading::Library, String> {
    Err("GPU tuning requires Windows".into())
}

#[cfg(windows)]
pub fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(existing: *const u16, target: *const u16, flags: u32) -> i32;
    }
    let source: Vec<_> = source.as_os_str().encode_wide().chain(Some(0)).collect();
    let destination: Vec<_> = destination
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    // Same-directory rename, replacing the previous file, with write-through.
    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), 0x1 | 0x8) } == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    std::fs::rename(source, destination)
}
#[cfg(windows)]
pub struct InstanceGuard(*mut std::ffi::c_void);

#[cfg(windows)]
impl InstanceGuard {
    pub fn acquire(name: &str) -> Result<Option<Self>, String> {
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateMutexW(
                attributes: *const std::ffi::c_void,
                owner: i32,
                name: *const u16,
            ) -> *mut std::ffi::c_void;
            fn GetLastError() -> u32;
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        let name: Vec<_> = name.encode_utf16().chain(Some(0)).collect();
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
            let error = GetLastError();
            if handle.is_null() {
                return Err(format!(
                    "Single-instance protection failed: Windows error {error}"
                ));
            }
            if error == 183 {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}

#[cfg(windows)]
impl Drop for InstanceGuard {
    fn drop(&mut self) {
        #[link(name = "kernel32")]
        extern "system" {
            fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
        }
        unsafe {
            CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
pub fn startup_message(message: &str) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(
            window: *mut std::ffi::c_void,
            text: *const u16,
            title: *const u16,
            kind: u32,
        ) -> i32;
    }
    let text: Vec<_> = message.encode_utf16().chain(Some(0)).collect();
    let title: Vec<_> = "GPU Tuner".encode_utf16().chain(Some(0)).collect();
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x40);
    }
}

#[cfg(all(test, windows))]
mod instance_tests {
    use super::*;
    #[test]
    fn guard_excludes_second_instance_and_releases_on_drop() {
        if let Ok(name) = std::env::var("GPU_TUNER_MUTEX_TEST_NAME") {
            assert!(InstanceGuard::acquire(&name).unwrap().is_none());
            return;
        }
        let name = format!("Local\\gpu-tuner-test-{}", std::process::id());
        let first = InstanceGuard::acquire(&name).unwrap().unwrap();
        assert!(InstanceGuard::acquire(&name).unwrap().is_none());
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "platform::instance_tests::guard_excludes_second_instance_and_releases_on_drop",
            ])
            .env("GPU_TUNER_MUTEX_TEST_NAME", &name)
            .output()
            .unwrap();
        assert!(
            child.status.success(),
            "{}",
            String::from_utf8_lossy(&child.stdout)
        );
        drop(first);
        assert!(InstanceGuard::acquire(&name).unwrap().is_some());
    }
}
