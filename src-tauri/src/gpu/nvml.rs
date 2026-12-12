use super::models::{GPUInfo, GpuTelemetry};
use super::Clock;
use crate::platform::Driver;
use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};

type Ret = c_uint;
pub type Device = *mut c_void;

const MB: u64 = 1024 * 1024;
const CLOCK_OFFSET_V1: c_uint = 0x0100_0018;

#[repr(C)]
#[derive(Default)]
struct Memory {
    total: u64,
    free: u64,
    used: u64,
}

#[repr(C)]
#[derive(Default)]
struct Utilization {
    gpu: c_uint,
    memory: c_uint,
}

#[repr(C)]
#[derive(Default)]
struct ClockOffset {
    version: c_uint,
    clock_type: c_uint,
    pstate: c_uint,
    offset_mhz: c_int,
    min_mhz: c_int,
    max_mhz: c_int,
}

#[repr(C)]
#[derive(Default)]
struct PciInfo {
    legacy_bus_id: [c_char; 16],
    domain: c_uint,
    bus: c_uint,
    device: c_uint,
    device_id: c_uint,
    subsystem_id: c_uint,
    bus_id: [c_char; 32],
}

impl Clock {
    /// NVML clock type, then the legacy VF offset range getter and setter.
    fn nvml(self) -> (c_uint, &'static CStr, &'static CStr) {
        match self {
            Clock::Core => (
                0,
                c"nvmlDeviceGetGpcClkMinMaxVfOffset",
                c"nvmlDeviceSetGpcClkVfOffset",
            ),
            Clock::Memory => (
                2,
                c"nvmlDeviceGetMemClkMinMaxVfOffset",
                c"nvmlDeviceSetMemClkVfOffset",
            ),
        }
    }
}

pub struct Nvml(Driver);

impl Nvml {
    pub fn new() -> Result<Self, String> {
        let nvml = Self(Driver::load("nvml.dll")?);
        unsafe { nvml.call(c"nvmlInit_v2", |f: unsafe extern "C" fn() -> Ret| f()) }?;
        Ok(nvml)
    }

    /// Call an NVML entry point, turning a non-zero return code into an error that starts
    /// with `NVML[code]`.
    ///
    /// # Safety
    /// `F` must be the entry point's function pointer type.
    unsafe fn call<F: Copy>(
        &self,
        name: &CStr,
        invoke: impl FnOnce(F) -> Ret,
    ) -> Result<(), String> {
        let label = name.to_string_lossy();
        let func = self
            .0
            .symbol::<F>(name)
            .ok_or_else(|| format!("{label} is unavailable in this driver."))?;
        match invoke(func) {
            0 => Ok(()),
            code => Err(format!(
                "NVML[{code}] {label} failed: {}",
                self.error_string(code)
            )),
        }
    }

    /// Read a value through an entry point shaped `fn(device, *mut T)`.
    unsafe fn read<T: Default>(&self, device: Device, name: &CStr) -> Result<T, String> {
        let mut value = T::default();
        self.call(name, |f: unsafe extern "C" fn(Device, *mut T) -> Ret| {
            f(device, &mut value)
        })?;
        Ok(value)
    }

    fn error_string(&self, code: Ret) -> String {
        unsafe {
            self.0
                .symbol::<unsafe extern "C" fn(Ret) -> *const c_char>(c"nvmlErrorString")
                .map(|f| f(code))
                .filter(|text| !text.is_null())
                .map_or_else(|| format!("error code {code}"), |text| text_of(text))
        }
    }

    fn device(&self, index: u32) -> Result<Device, String> {
        let mut device = std::ptr::null_mut();
        unsafe {
            self.call(
                c"nvmlDeviceGetHandleByIndex_v2",
                |f: unsafe extern "C" fn(c_uint, *mut Device) -> Ret| f(index, &mut device),
            )
        }?;
        Ok(device)
    }

    fn device_count(&self) -> Result<u32, String> {
        let mut count = 0;
        unsafe {
            self.call(
                c"nvmlDeviceGetCount_v2",
                |f: unsafe extern "C" fn(*mut c_uint) -> Ret| f(&mut count),
            )
        }?;
        Ok(count)
    }

    pub fn device_by_uuid(&self, uuid: &str) -> Result<Device, String> {
        if uuid.trim().is_empty() {
            return Err(
                "GPU UUID is required; select the device and save this profile again.".into(),
            );
        }
        let uuid = CString::new(uuid).map_err(|_| "GPU UUID contains a NUL byte")?;
        let mut device = std::ptr::null_mut();
        unsafe {
            self.call(
                c"nvmlDeviceGetHandleByUUID",
                |f: unsafe extern "C" fn(*const c_char, *mut Device) -> Ret| {
                    f(uuid.as_ptr(), &mut device)
                },
            )
        }?;
        if device.is_null() {
            return Err("Driver returned a null GPU handle".into());
        }
        Ok(device)
    }

    fn device_text(&self, device: Device, name: &CStr) -> Result<String, String> {
        let mut buffer = [0 as c_char; 96];
        unsafe {
            self.call(
                name,
                |f: unsafe extern "C" fn(Device, *mut c_char, c_uint) -> Ret| {
                    f(device, buffer.as_mut_ptr(), 96)
                },
            )?;
            Ok(text_of(buffer.as_ptr()))
        }
    }

    fn driver_version(&self) -> Result<String, String> {
        let mut buffer = [0 as c_char; 96];
        unsafe {
            self.call(
                c"nvmlSystemGetDriverVersion",
                |f: unsafe extern "C" fn(*mut c_char, c_uint) -> Ret| f(buffer.as_mut_ptr(), 96),
            )?;
            Ok(text_of(buffer.as_ptr()))
        }
    }

    pub fn gpu_list(&self) -> Result<Vec<GPUInfo>, String> {
        let driver_version = self
            .driver_version()
            .unwrap_or_else(|e| format!("Unknown ({e})"));
        (0..self.device_count()?)
            .map(|index| {
                let device = self.device(index)?;
                Ok(GPUInfo {
                    index,
                    uuid: self.device_text(device, c"nvmlDeviceGetUUID")?,
                    name: self.device_text(device, c"nvmlDeviceGetName")?,
                    driver_version: driver_version.clone(),
                })
            })
            .collect()
    }

    pub fn temperature(&self, device: Device) -> Result<u32, String> {
        let mut value = 0;
        unsafe {
            self.call(
                c"nvmlDeviceGetTemperature",
                |f: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Ret| {
                    f(device, 0, &mut value) // NVML_TEMPERATURE_GPU
                },
            )
        }?;
        Ok(value)
    }

    fn clock(&self, device: Device, clock: Clock) -> Result<u32, String> {
        let mut value = 0;
        unsafe {
            self.call(
                c"nvmlDeviceGetClockInfo",
                |f: unsafe extern "C" fn(Device, c_uint, *mut c_uint) -> Ret| {
                    f(device, clock.nvml().0, &mut value)
                },
            )
        }?;
        Ok(value)
    }

    fn watts(&self, device: Device, name: &CStr) -> Result<f64, String> {
        unsafe { self.read::<c_uint>(device, name) }.map(|mw| f64::from(mw) / 1000.0)
    }

    pub fn telemetry(&self, device: Device) -> Result<GpuTelemetry, String> {
        let memory: Memory = unsafe { self.read(device, c"nvmlDeviceGetMemoryInfo") }?;
        let usage: Utilization = unsafe { self.read(device, c"nvmlDeviceGetUtilizationRates") }?;
        Ok(GpuTelemetry {
            temperature_c: self.temperature(device)?,
            gpu_utilization_percent: usage.gpu,
            memory_utilization_percent: usage.memory,
            core_clock_mhz: self.clock(device, Clock::Core)?,
            memory_clock_mhz: self.clock(device, Clock::Memory)?,
            power_draw_watts: self.watts(device, c"nvmlDeviceGetPowerUsage").ok(),
            power_limit_watts: self
                .watts(device, c"nvmlDeviceGetPowerManagementLimit")
                .ok(),
            memory_used_mb: memory.used / MB,
            memory_total_mb: memory.total / MB,
        })
    }

    pub fn power_limit_range(&self, device: Device) -> Result<(f64, f64), String> {
        let (mut min, mut max) = (0, 0);
        unsafe {
            self.call(
                c"nvmlDeviceGetPowerManagementLimitConstraints",
                |f: unsafe extern "C" fn(Device, *mut c_uint, *mut c_uint) -> Ret| {
                    f(device, &mut min, &mut max)
                },
            )
        }?;
        Ok((f64::from(min) / 1000.0, f64::from(max) / 1000.0))
    }

    pub fn default_power_limit(&self, device: Device) -> Result<f64, String> {
        self.watts(device, c"nvmlDeviceGetPowerManagementDefaultLimit")
    }

    pub fn set_power_limit(&self, device: Device, watts: f64) -> Result<(), String> {
        let milliwatts = (watts * 1000.0).round() as c_uint;
        unsafe {
            self.call(
                c"nvmlDeviceSetPowerManagementLimit",
                |f: unsafe extern "C" fn(Device, c_uint) -> Ret| f(device, milliwatts),
            )
        }
    }

    /// Supported locked-clock steps in MHz as `[core, memory]`, each sorted and non-empty.
    pub fn clock_steps(&self, device: Device) -> Result<[Vec<u32>; 2], String> {
        let list = |fetch: &dyn Fn(*mut c_uint, *mut c_uint) -> Result<(), String>| {
            let mut count = 0;
            let _ = fetch(&mut count, std::ptr::null_mut()); // Reports the required length.
            let mut clocks = vec![0; count as usize];
            fetch(&mut count, clocks.as_mut_ptr())?;
            clocks.truncate(count as usize);
            Ok::<_, String>(clocks)
        };
        let memory = list(&|count, clocks| unsafe {
            self.call(
                c"nvmlDeviceGetSupportedMemoryClocks",
                |f: unsafe extern "C" fn(Device, *mut c_uint, *mut c_uint) -> Ret| {
                    f(device, count, clocks)
                },
            )
        })?;
        let mut core = Vec::new();
        for &memory_mhz in &memory {
            let graphics = list(&|count, clocks| unsafe {
                self.call(
                    c"nvmlDeviceGetSupportedGraphicsClocks",
                    |f: unsafe extern "C" fn(Device, c_uint, *mut c_uint, *mut c_uint) -> Ret| {
                        f(device, memory_mhz, count, clocks)
                    },
                )
            });
            core.extend(graphics.unwrap_or_default());
        }
        let mut steps = [core, memory];
        for list in &mut steps {
            list.sort_unstable();
            list.dedup();
        }
        if steps.iter().any(Vec::is_empty) {
            return Err("NVML reported no supported clocks.".into());
        }
        Ok(steps)
    }

    pub fn lock_clock(&self, device: Device, clock: Clock, mhz: u32) -> Result<(), String> {
        let name = match clock {
            Clock::Core => c"nvmlDeviceSetGpuLockedClocks",
            Clock::Memory => c"nvmlDeviceSetMemoryLockedClocks",
        };
        unsafe {
            self.call(
                name,
                |f: unsafe extern "C" fn(Device, c_uint, c_uint) -> Ret| f(device, mhz, mhz),
            )
        }
    }

    pub fn unlock_clock(&self, device: Device, clock: Clock) -> Result<(), String> {
        let name = match clock {
            Clock::Core => c"nvmlDeviceResetGpuLockedClocks",
            Clock::Memory => c"nvmlDeviceResetMemoryLockedClocks",
        };
        unsafe { self.call(name, |f: unsafe extern "C" fn(Device) -> Ret| f(device)) }
    }

    /// Writable offset ranges in MHz as `[core, memory]`, with a note on their source.
    pub fn offset_ranges(&self, device: Device) -> Result<([(i32, i32); 2], String), String> {
        let current = |clock: Clock| {
            let mut info = ClockOffset {
                version: CLOCK_OFFSET_V1,
                clock_type: clock.nvml().0,
                ..Default::default()
            };
            unsafe {
                self.call(
                    c"nvmlDeviceGetClockOffsets",
                    |f: unsafe extern "C" fn(Device, *mut ClockOffset) -> Ret| f(device, &mut info),
                )
            }
            .map(|()| info)
        };
        let (core, memory) = match (current(Clock::Core), current(Clock::Memory)) {
            (Ok(core), Ok(memory)) => (core, memory),
            (core, memory) => {
                let error = core.and(memory).err().unwrap_or_default();
                let legacy = |clock: Clock| {
                    let (mut min, mut max) = (0, 0);
                    unsafe {
                        self.call(
                            clock.nvml().1,
                            |f: unsafe extern "C" fn(Device, *mut c_int, *mut c_int) -> Ret| {
                                f(device, &mut min, &mut max)
                            },
                        )
                    }
                    .map(|()| (min, max))
                    .map_err(|legacy| format!("{error}; legacy: {legacy}"))
                };
                let ranges = [legacy(Clock::Core)?, legacy(Clock::Memory)?];
                return Ok((
                    ranges,
                    format!("Clock offsets use legacy NVML VF offsets ({error})."),
                ));
            }
        };
        Ok((
            [
                (core.min_mhz, core.max_mhz),
                (memory.min_mhz, memory.max_mhz),
            ],
            format!(
                "Clock offsets use NVML. Current core offset {} MHz, memory offset {} MHz.",
                core.offset_mhz, memory.offset_mhz
            ),
        ))
    }

    pub fn set_offset(&self, device: Device, clock: Clock, mhz: i32) -> Result<(), String> {
        let (clock_type, _, legacy) = clock.nvml();
        let mut info = ClockOffset {
            version: CLOCK_OFFSET_V1,
            clock_type,
            offset_mhz: mhz,
            ..Default::default()
        };
        unsafe {
            self.call(
                c"nvmlDeviceSetClockOffsets",
                |f: unsafe extern "C" fn(Device, *mut ClockOffset) -> Ret| f(device, &mut info),
            )
            .or_else(|error| {
                self.call(legacy, |f: unsafe extern "C" fn(Device, c_int) -> Ret| {
                    f(device, mhz)
                })
                .map_err(|legacy| format!("{error}; legacy: {legacy}"))
            })
        }
    }

    /// NVAPI's bus query lacks a PCI domain, so refuse a bus shared with another device.
    pub fn unique_pci_bus(&self, device: Device) -> Result<u32, String> {
        let pci = |device| unsafe { self.read::<PciInfo>(device, c"nvmlDeviceGetPciInfo_v3") };
        let target = pci(device)?;
        let mut matches = 0;
        for index in 0..self.device_count()? {
            if pci(self.device(index)?)?.bus == target.bus {
                matches += 1;
            }
        }
        if target.domain != 0 || matches != 1 {
            return Err("GPU PCI bus cannot be mapped uniquely to NVAPI".into());
        }
        Ok(target.bus)
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        let _ = unsafe { self.call(c"nvmlShutdown", |f: unsafe extern "C" fn() -> Ret| f()) };
    }
}

unsafe fn text_of(text: *const c_char) -> String {
    CStr::from_ptr(text).to_string_lossy().into_owned()
}
