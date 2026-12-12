use super::Clock;
use crate::platform::Driver;
use std::ffi::{c_char, c_int, c_void, CStr};

type Status = c_int;
type Handle = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Delta {
    value: i32,
    min: i32,
    max: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ClockEntry {
    domain_id: u32,
    type_id: u32,
    is_editable: u32,
    freq_delta_khz: Delta,
    // Single-frequency or range data, unused here.
    data: [u32; 5],
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VoltageEntry {
    domain_id: u32,
    is_editable: u32,
    volt_uv: u32,
    volt_delta_uv: Delta,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pstate {
    pstate_id: u32,
    is_editable: u32,
    clocks: [ClockEntry; 8],
    base_voltages: [VoltageEntry; 4],
}

/// NV_GPU_PERF_PSTATES20_INFO version 3.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pstates20 {
    version: u32,
    is_editable: u32,
    num_pstates: u32,
    num_clocks: u32,
    num_base_voltages: u32,
    pstates: [Pstate; 16],
    num_voltages: u32,
    voltages: [VoltageEntry; 4],
}

/// NVAPI bound to one physical GPU, used as the clock offset fallback.
pub struct Nvapi {
    _driver: Driver,
    query: unsafe extern "C" fn(u32) -> *const c_void,
    gpu: Handle,
}

impl Nvapi {
    pub fn new(pci_bus: u32) -> Result<Self, String> {
        let driver = Driver::load("nvapi64.dll")?;
        let query = unsafe { driver.symbol(c"nvapi_QueryInterface") }
            .ok_or("NVAPI query interface was not found.")?;
        let mut api = Self {
            _driver: driver,
            query,
            gpu: std::ptr::null_mut(),
        };
        unsafe {
            api.call(
                0x0150_E828,
                "NvAPI_Initialize",
                |f: unsafe extern "C" fn() -> Status| f(),
            )?;
            let mut handles = [std::ptr::null_mut(); 64];
            let mut count = 0;
            api.call(
                0xE5AC_921F,
                "NvAPI_EnumPhysicalGPUs",
                |f: unsafe extern "C" fn(*mut Handle, *mut c_int) -> Status| {
                    f(handles.as_mut_ptr(), &mut count)
                },
            )?;
            let handles = handles
                .get(..count as usize)
                .ok_or("Invalid NVAPI GPU count")?;
            let mut buses = Vec::new();
            for &handle in handles {
                let mut bus = 0;
                api.call(
                    0x1BE0_B8E5,
                    "NvAPI_GPU_GetBusId",
                    |f: unsafe extern "C" fn(Handle, *mut u32) -> Status| f(handle, &mut bus),
                )?;
                buses.push(bus);
            }
            api.gpu = handles[unique_bus_match(&buses, pci_bus)?];
        }
        Ok(api)
    }

    /// # Safety
    /// `F` must be the function pointer type of the interface `id`.
    unsafe fn call<F: Copy>(
        &self,
        id: u32,
        name: &str,
        invoke: impl FnOnce(F) -> Status,
    ) -> Result<(), String> {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        let ptr = (self.query)(id);
        if ptr.is_null() {
            return Err(format!("{name} is unavailable in this driver."));
        }
        match invoke(std::mem::transmute_copy(&ptr)) {
            0 => Ok(()),
            status => Err(format!("{name} failed: {}", self.error_message(status))),
        }
    }

    fn error_message(&self, status: Status) -> String {
        let mut message = [0 as c_char; 64];
        unsafe {
            let ptr = (self.query)(0x6C2D_048C); // NvAPI_GetErrorMessage
            if !ptr.is_null() {
                let f: unsafe extern "C" fn(Status, *mut c_char) -> Status =
                    std::mem::transmute(ptr);
                if f(status, message.as_mut_ptr()) == 0 {
                    return CStr::from_ptr(message.as_ptr())
                        .to_string_lossy()
                        .into_owned();
                }
            }
        }
        format!("NVAPI status {status}")
    }

    fn pstates(&self) -> Result<Pstates20, String> {
        let mut info = Pstates20 {
            version: size_of::<Pstates20>() as u32 | 3 << 16,
            ..Default::default()
        };
        unsafe {
            self.call(
                0x6FF8_1213,
                "NvAPI_GPU_GetPstates20",
                |f: unsafe extern "C" fn(Handle, *mut Pstates20) -> Status| f(self.gpu, &mut info),
            )
        }?;
        Ok(info)
    }

    /// Editable P0 offset ranges in MHz as `[core, memory]`.
    pub fn offset_ranges(&self) -> Result<[Option<(i32, i32)>; 2], String> {
        let mut info = self.pstates()?;
        Ok([Clock::Core, Clock::Memory].map(|clock| {
            let delta = p0_clock(&mut info, clock).ok()?.freq_delta_khz;
            Some((delta.min / 1000, delta.max / 1000))
        }))
    }

    pub fn set_offset(&self, clock: Clock, mhz: i32) -> Result<(), String> {
        let mut info = self.pstates()?;
        let delta = &mut p0_clock(&mut info, clock)?.freq_delta_khz;
        let khz = mhz.saturating_mul(1000);
        if !(delta.min..=delta.max).contains(&khz) {
            return Err(format!(
                "{clock:?} offset {mhz} MHz is outside {}..{} MHz",
                delta.min / 1000,
                delta.max / 1000
            ));
        }
        delta.value = khz;
        unsafe {
            self.call(
                0x0F4D_AE6B,
                "NvAPI_GPU_SetPstates20",
                |f: unsafe extern "C" fn(Handle, *const Pstates20) -> Status| f(self.gpu, &info),
            )
        }
    }
}

/// The editable P0 clock entry for `clock`.
fn p0_clock(info: &mut Pstates20, clock: Clock) -> Result<&mut ClockEntry, String> {
    let domain = match clock {
        Clock::Core => 0,
        Clock::Memory => 4,
    };
    let clocks = (info.num_clocks as usize).min(8);
    let pstates = (info.num_pstates as usize).min(info.pstates.len());
    let p0 = info.pstates[..pstates]
        .iter_mut()
        .find(|pstate| pstate.pstate_id == 0)
        .ok_or("NVAPI did not report the P0 performance state.")?;
    p0.clocks[..clocks]
        .iter_mut()
        .find(|entry| entry.domain_id == domain)
        .filter(|entry| entry.is_editable & 1 == 1)
        .ok_or_else(|| format!("P0 {clock:?} clock offset is not editable on this GPU or driver."))
}

fn unique_bus_match(buses: &[u32], target: u32) -> Result<usize, String> {
    let mut matches = buses.iter().enumerate().filter(|(_, bus)| **bus == target);
    match (matches.next(), matches.next()) {
        (Some((index, _)), None) => Ok(index),
        _ => Err("NVAPI PCI identity is missing or ambiguous".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn maps_reordered_devices_and_refuses_missing_or_duplicate_identity() {
        assert_eq!(unique_bus_match(&[9, 3], 3).unwrap(), 1);
        assert!(unique_bus_match(&[9, 3], 8).is_err());
        assert!(unique_bus_match(&[3, 3], 3).is_err());
        assert!(unique_bus_match(&[], 3).is_err());
    }
}
