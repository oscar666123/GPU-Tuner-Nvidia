use std::{ffi::CStr, path::Path};
use windows_sys::Win32::{
    Foundation::{
        CloseHandle, FreeLibrary, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HMODULE, SYSTEMTIME,
    },
    Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH},
    System::{
        LibraryLoader::{GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32},
        SystemInformation::{GetLocalTime, GetSystemTime},
        Threading::CreateMutexW,
        Time::SystemTimeToTzSpecificLocalTime,
    },
    UI::WindowsAndMessaging::{MessageBoxW, MB_ICONINFORMATION},
};

pub fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(Some(0)).collect()
}

/// A driver DLL loaded from System32 only; its dependencies are restricted to System32 as well.
pub struct Driver(HMODULE);

// A module handle stays valid on any thread until `FreeLibrary`.
unsafe impl Send for Driver {}

impl Driver {
    pub fn load(name: &str) -> Result<Self, String> {
        let module = unsafe {
            LoadLibraryExW(
                wide(name).as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(format!(
                "{name} could not be loaded: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self(module))
    }

    /// # Safety
    /// `F` must be the `extern "C"` function pointer type of the exported symbol.
    pub unsafe fn symbol<F: Copy>(&self, name: &CStr) -> Option<F> {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        GetProcAddress(self.0, name.as_ptr().cast()).map(|f| std::mem::transmute_copy(&f))
    }
}

impl Drop for Driver {
    fn drop(&mut self) {
        unsafe { FreeLibrary(self.0) };
    }
}

/// Same-directory rename, replacing the previous file, with write-through.
pub fn replace_file(source: &Path, destination: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let path = |p: &Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;
    if unsafe { MoveFileExW(path(source).as_ptr(), path(destination).as_ptr(), flags) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

pub fn data_dir() -> std::path::PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| ".".into())
        .join("GPU Tuner")
}

/// Current UTC time as RFC 3339, e.g. `2026-12-12T03:04:05.678Z`.
pub fn utc_timestamp() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe { GetSystemTime(&mut t) };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    )
}

/// Current local wall-clock time as `HH:MM:SS`.
pub fn local_clock() -> String {
    let mut t = SYSTEMTIME::default();
    unsafe { GetLocalTime(&mut t) };
    format!("{:02}:{:02}:{:02}", t.wHour, t.wMinute, t.wSecond)
}

/// Convert an RFC 3339 UTC timestamp to local `YYYY-MM-DD HH:MM:SS`; unknown text is kept.
pub fn local_time(utc: &str) -> String {
    let field = |range: std::ops::Range<usize>| utc.get(range)?.parse::<u16>().ok();
    let parsed = (|| {
        Some(SYSTEMTIME {
            wYear: field(0..4)?,
            wMonth: field(5..7)?,
            wDay: field(8..10)?,
            wHour: field(11..13)?,
            wMinute: field(14..16)?,
            wSecond: field(17..19)?,
            ..Default::default()
        })
    })();
    let mut t = SYSTEMTIME::default();
    match parsed {
        Some(utc)
            if unsafe { SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut t) } != 0 =>
        {
            format!(
                "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
                t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
            )
        }
        _ => utc.to_string(),
    }
}

pub struct InstanceGuard(HANDLE);

impl InstanceGuard {
    pub fn acquire(name: &str) -> Result<Option<Self>, String> {
        unsafe {
            let handle = CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr());
            let error = GetLastError();
            if handle.is_null() {
                return Err(format!(
                    "Single-instance protection failed: Windows error {error}"
                ));
            }
            if error == ERROR_ALREADY_EXISTS {
                CloseHandle(handle);
                return Ok(None);
            }
            Ok(Some(Self(handle)))
        }
    }
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn startup_message(message: &str) {
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            wide(message).as_ptr(),
            wide("GPU Tuner").as_ptr(),
            MB_ICONINFORMATION,
        );
    }
}

#[cfg(test)]
mod tests {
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
                "platform::tests::guard_excludes_second_instance_and_releases_on_drop",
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

    #[test]
    fn formats_timestamps() {
        let utc = utc_timestamp();
        assert_eq!((utc.len(), &utc[10..11], &utc[23..]), (24, "T", "Z"));
        assert_eq!(local_clock().len(), 8);
        assert_eq!(local_time(&utc).len(), 19);
        assert_eq!(local_time("2026-10-04T21:59:29.38+00:00").len(), 19);
        assert_eq!(local_time("not a time"), "not a time");
    }
}
