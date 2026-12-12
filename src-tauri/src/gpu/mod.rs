pub mod models;
mod nvapi;
mod nvml;

use models::{GPUInfo, GpuCapabilities, GpuTelemetry, TuningCommand};
use nvml::{Device, Nvml};

#[derive(Clone, Copy, Debug)]
enum Clock {
    Core,
    Memory,
}

pub fn get_gpu_list() -> Result<Vec<GPUInfo>, String> {
    Nvml::new()?.gpu_list()
}

/// A read session owned by one worker. A failed read drops the session; the next read reopens it.
#[derive(Default)]
pub struct Reader(Option<Nvml>);

impl Reader {
    fn query<T>(
        &mut self,
        uuid: &str,
        read: impl FnOnce(&Nvml, Device) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.0.is_none() {
            self.0 = Some(Nvml::new()?);
        }
        let nvml = self.0.as_ref().unwrap();
        let result = nvml
            .device_by_uuid(uuid)
            .and_then(|device| read(nvml, device));
        if result.is_err() {
            self.0 = None;
        }
        result
    }
    pub fn temperature(&mut self, uuid: &str) -> Result<u32, String> {
        self.query(uuid, Nvml::temperature)
    }
    pub fn telemetry(&mut self, uuid: &str) -> Result<GpuTelemetry, String> {
        self.query(uuid, Nvml::telemetry)
    }
    pub fn tuning(&mut self, uuid: &str) -> Result<(GpuCapabilities, GpuTelemetry), String> {
        self.query(uuid, |nvml, device| {
            Ok((capabilities(nvml, device), nvml.telemetry(device)?))
        })
    }
}

fn nvapi(nvml: &Nvml, device: Device) -> Result<nvapi::Nvapi, String> {
    nvml.unique_pci_bus(device).and_then(nvapi::Nvapi::new)
}

fn range(lo: f64, hi: f64) -> Option<(f64, f64)> {
    (lo.is_finite() && hi.is_finite() && lo <= hi).then_some((lo, hi))
}

fn capabilities(nvml: &Nvml, device: Device) -> GpuCapabilities {
    let mut ranges = [None; 5];
    let mut notes = Vec::new();
    match nvml.power_limit_range(device) {
        Ok((lo, hi)) => ranges[0] = range(lo, hi),
        Err(e) => notes.push(format!("Power limit write unavailable: {e}")),
    }
    match nvml.clock_steps(device) {
        Ok(steps) => {
            notes.push("Fixed clocks use NVML locked clocks, like nvidia-smi -lgc/-lmc.".into());
            for (i, (label, steps)) in ["Core", "Memory"].into_iter().zip(steps).enumerate() {
                ranges[1 + i] = range(steps[0].into(), steps[steps.len() - 1].into());
                notes.push(if steps.len() > 12 {
                    let (lo, hi) = (steps[0], steps[steps.len() - 1]);
                    format!(
                        "{label} clock: {} steps from {lo} to {hi} MHz.",
                        steps.len()
                    )
                } else {
                    let steps: Vec<_> = steps.iter().map(u32::to_string).collect();
                    format!("{label} clock steps (MHz): {}.", steps.join(", "))
                });
            }
        }
        Err(e) => notes.push(format!("Locked clocks unavailable: {e}")),
    }
    let offsets = match nvml.offset_ranges(device) {
        Ok((offsets, note)) => {
            notes.push(note);
            offsets.map(Some)
        }
        Err(e) => {
            notes.push(format!("NVML clock offsets unavailable: {e}"));
            match nvapi(nvml, device).and_then(|api| api.offset_ranges()) {
                Ok(offsets) => {
                    notes.push("Clock offsets use the NVAPI Pstates20 fallback.".into());
                    offsets
                }
                Err(e) => {
                    notes.push(format!("NVAPI clock offsets unavailable: {e}"));
                    [None; 2]
                }
            }
        }
    };
    for (i, offset) in offsets.into_iter().enumerate() {
        ranges[3 + i] = offset.and_then(|(lo, hi)| range(lo.into(), hi.into()));
    }
    GpuCapabilities { ranges, notes }
}

/// Serialize driver writes per GPU, including NVAPI read-modify-write and thermal recovery.
fn write_lock(uuid: &str) -> Result<std::sync::Arc<std::sync::Mutex<()>>, String> {
    use std::sync::{Arc, Mutex, OnceLock};
    type GpuLocks = Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>;
    static LOCKS: OnceLock<GpuLocks> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "GPU lock registry poisoned")?;
    // Drop unused entries so invalid requests cannot grow the registry indefinitely.
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    Ok(locks.entry(uuid.to_string()).or_default().clone())
}

/// Run a driver write on the GPU with `uuid`. Ok carries the report of a full success,
/// Err the report or error of anything less.
fn write(
    uuid: &str,
    op: impl FnOnce(&Nvml, Device, &mut Report) -> Result<(), String>,
) -> Result<String, String> {
    let lock = write_lock(uuid)?;
    let _guard = lock.lock().map_err(|_| "GPU write lock poisoned")?;
    let nvml = Nvml::new()?;
    let device = nvml.device_by_uuid(uuid)?;
    let mut report = Report::default();
    op(&nvml, device, &mut report)?;
    report.finish()
}

fn set_offset(nvml: &Nvml, device: Device, clock: Clock, mhz: i32) -> Result<(), String> {
    nvml.set_offset(device, clock, mhz).or_else(|error| {
        nvapi(nvml, device)
            .and_then(|api| api.set_offset(clock, mhz))
            .map_err(|fallback| format!("NVML: {error}; NVAPI: {fallback}"))
    })
}

pub fn apply_tuning(command: TuningCommand) -> Result<String, String> {
    let s = command.settings;
    write(&command.gpu_uuid, |nvml, device, report| {
        s.validate(&capabilities(nvml, device).ranges)?;
        if let Some(watts) = s.power_limit_watts {
            report.record("Power limit", nvml.set_power_limit(device, watts));
        }
        for (clock, mhz) in [
            (Clock::Core, s.core_clock_mhz),
            (Clock::Memory, s.memory_clock_mhz),
        ] {
            if let Some(mhz) = mhz {
                report.record(
                    &format!("{clock:?} clock"),
                    nvml.lock_clock(device, clock, mhz),
                );
            }
        }
        for (clock, mhz) in [
            (Clock::Core, s.core_clock_offset_mhz),
            (Clock::Memory, s.memory_clock_offset_mhz),
        ] {
            if let Some(mhz) = mhz {
                report.record(
                    &format!("{clock:?} offset"),
                    set_offset(nvml, device, clock, mhz),
                );
            }
        }
        Ok(())
    })
}

/// Reset locked clocks and offsets. Thermal recovery keeps the current power limit, which is
/// never above the default; a manual restore also resets the power limit.
pub fn restore_defaults(uuid: &str, thermal: bool) -> Result<String, String> {
    write(uuid, |nvml, device, report| {
        restore_power(report, thermal, || {
            nvml.default_power_limit(device)
                .and_then(|watts| nvml.set_power_limit(device, watts))
        });
        for clock in [Clock::Core, Clock::Memory] {
            report.reset(
                &format!("{clock:?} clock"),
                nvml.unlock_clock(device, clock),
            );
        }
        for clock in [Clock::Core, Clock::Memory] {
            report.reset(
                &format!("{clock:?} offset"),
                set_offset(nvml, device, clock, 0),
            );
        }
        Ok(())
    })
}

fn restore_power(report: &mut Report, thermal: bool, restore: impl FnOnce() -> Result<(), String>) {
    if thermal {
        report
            .messages
            .push("Power limit: preserved during thermal protection".into());
    } else {
        report.reset("Power limit", restore());
    }
}

/// Per-setting outcomes of one driver write.
#[derive(Default)]
struct Report {
    messages: Vec<String>,
    succeeded: bool,
    failed: bool,
}

impl Report {
    fn record(&mut self, label: &str, outcome: Result<(), String>) {
        let message = match outcome {
            Ok(()) => {
                self.succeeded = true;
                format!("{label}: succeeded")
            }
            Err(error) => {
                self.failed = true;
                format!("{label}: {error}")
            }
        };
        self.messages.push(message);
    }

    /// Like `record`, but a direct NVML NOT_SUPPORTED reply is a skip rather than a failure.
    /// Fallback failures and missing entry points still fail.
    fn reset(&mut self, label: &str, outcome: Result<(), String>) {
        match outcome {
            Err(error) if error.starts_with("NVML[3]") => self
                .messages
                .push(format!("{label}: skipped (unsupported by this GPU)")),
            outcome => self.record(label, outcome),
        }
    }

    /// Success needs at least one completed write and no failed one.
    fn finish(self) -> Result<String, String> {
        let text = self.messages.join("; ");
        if self.succeeded && !self.failed {
            Ok(text)
        } else {
            Err(text)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thermal_recovery_preserves_lower_power_cap() {
        let mut report = Report::default();
        restore_power(&mut report, true, || {
            panic!("thermal recovery must preserve power")
        });
        assert!(!report.succeeded && !report.failed);
        let mut called = false;
        restore_power(&mut report, false, || {
            called = true;
            Ok(())
        });
        assert!(called && report.finish().is_ok());
    }
    #[test]
    fn hung_gpu_lock_does_not_block_other_gpu() {
        let a = write_lock("test-a").unwrap();
        let held = a.lock().unwrap();
        let a2 = write_lock("test-a").unwrap();
        let b = write_lock("test-b").unwrap();
        assert!(a2.try_lock().is_err());
        assert!(b.try_lock().is_ok());
        drop(held);
        assert!(a2.try_lock().is_ok());
    }
    #[test]
    fn only_complete_writes_succeed_and_unsupported_resets_are_skips() {
        let report = |outcomes: &[Result<(), &str>]| {
            let mut report = Report::default();
            for outcome in outcomes {
                report.reset("x", outcome.map_err(String::from));
            }
            report.finish()
        };
        assert!(report(&[]).is_err());
        assert!(report(&[Err("NVML[3] unsupported")]).is_err());
        assert!(report(&[Err("NVML[3] unsupported"), Ok(())]).is_ok());
        assert!(report(&[Ok(()), Err("NVML[4] no permission")]).is_err());
        assert!(report(&[Ok(()), Err("NVML: NVML[3] x; NVAPI: y")]).is_err());
        assert!(report(&[Ok(()), Ok(())]).is_ok());
    }
    #[test]
    #[ignore = "Requires a local NVIDIA GPU; read-only driver queries"]
    fn hardware_read_only() {
        let gpus = get_gpu_list().unwrap();
        assert!(!gpus.is_empty());
        for gpu in gpus {
            let nvml = Nvml::new().unwrap();
            let bus = nvml
                .unique_pci_bus(nvml.device_by_uuid(&gpu.uuid).unwrap())
                .unwrap();
            println!(
                "NVAPI P0 offset ranges: {:?}",
                nvapi::Nvapi::new(bus).unwrap().offset_ranges().unwrap()
            );
            drop(nvml);
            let measure = |read: &mut dyn FnMut()| {
                let mut times = [std::time::Duration::ZERO; 15];
                for duration in &mut times {
                    let start = std::time::Instant::now();
                    read();
                    *duration = start.elapsed();
                }
                times.sort_unstable();
                times[7]
            };
            let cold = measure(&mut || {
                Reader::default().temperature(&gpu.uuid).unwrap();
            });
            let mut reader = Reader::default();
            let (caps, sample) = reader.tuning(&gpu.uuid).unwrap();
            assert!(reader.telemetry(&gpu.uuid).is_ok());
            assert!(reader.temperature("invalid-uuid").is_err());
            assert!(reader.temperature(&gpu.uuid).is_ok());
            let warm = measure(&mut || {
                reader.temperature(&gpu.uuid).unwrap();
            });
            println!("Median of 15 UUID temperature reads: fresh session {cold:?}; reused session {warm:?}");
            println!(
                "GPU {}: {}; PCI bus {bus}; temperature {} C; ranges {:?}\n{}",
                gpu.index,
                gpu.name,
                sample.temperature_c,
                caps.ranges,
                caps.notes.join("\n")
            );
        }
    }
}
