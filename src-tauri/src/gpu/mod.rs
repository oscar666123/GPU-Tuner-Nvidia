pub mod models;
mod nvapi;
mod nvml;

use models::{
    CapabilityState, GPUInfo, GpuCapabilities, GpuTelemetry, TuningCommand, TuningResult,
};

const DEFAULT_CORE_OFFSET_MIN: i32 = -200;
const DEFAULT_CORE_OFFSET_MAX: i32 = 300;
const DEFAULT_MEMORY_OFFSET_MIN: i32 = -500;
const DEFAULT_MEMORY_OFFSET_MAX: i32 = 1500;

pub fn get_gpu_list() -> Result<Vec<GPUInfo>, String> {
    let nvml = nvml::Nvml::new()?;
    nvml.gpu_list()
}

pub fn get_gpu_info(gpu_index: u32) -> Result<GPUInfo, String> {
    let nvml = nvml::Nvml::new()?;
    nvml.gpu_info(gpu_index)
}

pub fn get_telemetry(gpu_index: u32) -> Result<GpuTelemetry, String> {
    let nvml = nvml::Nvml::new()?;
    nvml.telemetry(gpu_index)
}

pub fn get_capabilities(gpu_index: u32) -> Result<GpuCapabilities, String> {
    let nvml = nvml::Nvml::new()?;
    let api = nvml.unique_pci_bus(gpu_index).and_then(nvapi::Nvapi::new);
    capabilities_with(&nvml, &api, gpu_index)
}

fn capabilities_with(
    nvml: &nvml::Nvml,
    api: &Result<nvapi::Nvapi, String>,
    gpu_index: u32,
) -> Result<GpuCapabilities, String> {
    let mut notes = Vec::new();
    let power_range = nvml.power_limit_constraints(gpu_index);
    let locked_clock_range = nvml.locked_clock_ranges(gpu_index);
    let telemetry_state = match nvml.telemetry(gpu_index) {
        Ok(_) => CapabilityState::Supported,
        Err(error) => {
            notes.push(format!("Telemetry read failed: {error}"));
            CapabilityState::Failed
        }
    };

    let (power_state, power_min, power_max) = match power_range {
        Ok((min, max)) => (CapabilityState::Supported, min, max),
        Err(error) => {
            notes.push(format!("Power limit write unavailable: {error}"));
            (CapabilityState::Unsupported, 0.0, 0.0)
        }
    };

    let (clock_state, memory_clocks, core_clocks) = match locked_clock_range {
        Ok((memory_clocks, core_clocks)) => {
            notes.push("Fixed clocks use NVML locked clocks, equivalent to nvidia-smi -lgc/-lmc style locking.".to_string());
            (CapabilityState::Supported, memory_clocks, core_clocks)
        }
        Err(error) => {
            notes.push(format!("Locked clock range query unavailable: {error}"));
            (CapabilityState::Unsupported, Vec::new(), Vec::new())
        }
    };

    let mut core_offset_state = CapabilityState::Unsupported;
    let mut memory_offset_state = CapabilityState::Unsupported;
    let mut core_offset_min = DEFAULT_CORE_OFFSET_MIN;
    let mut core_offset_max = DEFAULT_CORE_OFFSET_MAX;
    let mut memory_offset_min = DEFAULT_MEMORY_OFFSET_MIN;
    let mut memory_offset_max = DEFAULT_MEMORY_OFFSET_MAX;

    match nvml.offset_capabilities(gpu_index) {
        Ok(offsets) => {
            if offsets.core_supported {
                core_offset_state = CapabilityState::Supported;
                core_offset_min = offsets.core_min_mhz;
                core_offset_max = offsets.core_max_mhz;
            }
            if offsets.memory_supported {
                memory_offset_state = CapabilityState::Supported;
                memory_offset_min = offsets.memory_min_mhz;
                memory_offset_max = offsets.memory_max_mhz;
            }
            notes.push(format!(
                "Clock offset uses {}. Current core offset {} MHz, memory offset {} MHz.",
                offsets.source, offsets.core_current_mhz, offsets.memory_current_mhz
            ));
        }
        Err(error) => {
            notes.push(format!(
                "NVML clock offset capability detection failed: {error}"
            ));
        }
    }

    match api {
        Ok(api) => {
            if let Ok(version) = api.driver_version() {
                notes.push(format!("NVAPI driver version: {version}"));
            }
            if !matches!(core_offset_state, CapabilityState::Supported)
                || !matches!(memory_offset_state, CapabilityState::Supported)
            {
                match api.offset_capabilities(gpu_index) {
                    Ok(offsets) => {
                        if offsets.core_supported
                            && !matches!(core_offset_state, CapabilityState::Supported)
                        {
                            core_offset_state = CapabilityState::Supported;
                            core_offset_min = offsets.core_min_mhz;
                            core_offset_max = offsets.core_max_mhz;
                        } else {
                            notes.push(
                                "Core clock offset is not editable in NVAPI P0 state.".to_string(),
                            );
                        }
                        if offsets.memory_supported
                            && !matches!(memory_offset_state, CapabilityState::Supported)
                        {
                            memory_offset_state = CapabilityState::Supported;
                            memory_offset_min = offsets.memory_min_mhz;
                            memory_offset_max = offsets.memory_max_mhz;
                        } else {
                            notes.push(
                                "Memory clock offset is not editable in NVAPI P0 state."
                                    .to_string(),
                            );
                        }
                        notes.push("NVAPI Pstates20 offset is available as fallback.".to_string());
                    }
                    Err(error) => {
                        notes.push(format!(
                            "NVAPI clock offset capability detection failed: {error}"
                        ));
                    }
                }
            }
        }
        Err(error) => {
            notes.push(format!("NVAPI unavailable: {error}"));
        }
    }

    Ok(GpuCapabilities {
        can_read_telemetry: telemetry_state,
        can_set_power_limit: power_state,
        can_set_core_clock: clock_state.clone(),
        can_set_memory_clock: clock_state,
        can_set_core_clock_offset: core_offset_state,
        can_set_memory_clock_offset: memory_offset_state,
        power_limit_min_watts: power_min,
        power_limit_max_watts: power_max,
        core_clock_min_mhz: *core_clocks.first().unwrap_or(&0),
        core_clock_max_mhz: *core_clocks.last().unwrap_or(&0),
        memory_clock_min_mhz: *memory_clocks.first().unwrap_or(&0),
        memory_clock_max_mhz: *memory_clocks.last().unwrap_or(&0),
        supported_core_clocks_mhz: core_clocks,
        supported_memory_clocks_mhz: memory_clocks,
        core_clock_offset_min_mhz: core_offset_min,
        core_clock_offset_max_mhz: core_offset_max,
        memory_clock_offset_min_mhz: memory_offset_min,
        memory_clock_offset_max_mhz: memory_offset_max,
        notes,
    })
}

// Serialize mutations including NVAPI read-modify-write and thermal resets.
fn write_lock(uuid: &str) -> Result<std::sync::Arc<std::sync::Mutex<()>>, String> {
    use std::sync::{Arc, Mutex, OnceLock};
    type GpuLocks = Mutex<std::collections::HashMap<String, Arc<Mutex<()>>>>;
    static LOCKS: OnceLock<GpuLocks> = OnceLock::new();
    let mut locks = LOCKS
        .get_or_init(Default::default)
        .lock()
        .map_err(|_| "GPU lock registry poisoned")?;
    // Remove unused entries so invalid requests cannot grow the registry indefinitely.
    locks.retain(|_, lock| Arc::strong_count(lock) > 1);
    Ok(locks.entry(uuid.to_string()).or_default().clone())
}

pub fn get_temperature(gpu_uuid: &str) -> Result<u32, String> {
    let nvml = nvml::Nvml::new()?;
    nvml.temperature_by_index(nvml.resolve_uuid(gpu_uuid)?)
}

pub fn resolve_uuid(uuid: &str) -> Result<u32, String> {
    nvml::Nvml::new()?.resolve_uuid(uuid)
}

pub fn apply_tuning(mut command: TuningCommand) -> Result<TuningResult, String> {
    let lock = write_lock(&command.gpu_uuid)?;
    let _guard = lock.lock().map_err(|_| "GPU write lock poisoned")?;
    let nvml = nvml::Nvml::new()?;
    command.gpu_index = nvml.resolve_uuid(&command.gpu_uuid)?;
    let index = command.gpu_index;
    let api = nvml.unique_pci_bus(index).and_then(nvapi::Nvapi::new);
    let caps = capabilities_with(&nvml, &api, index)?;
    validate_command(&command, &caps)?;
    let mut result = TuningResult::default();
    if let Some(watts) = command.power_limit_watts {
        result.applied_power_limit = record(
            &mut result,
            "Power limit",
            nvml.set_power_limit(index, watts),
        );
    }
    if let Some(clock) = command.core_clock_mhz {
        result.applied_core_clock = record(
            &mut result,
            "Core clock",
            nvml.set_gpu_locked_clocks(index, clock, clock),
        );
    }
    if let Some(clock) = command.memory_clock_mhz {
        result.applied_memory_clock = record(
            &mut result,
            "Memory clock",
            nvml.set_memory_locked_clocks(index, clock, clock),
        );
    }
    if let Some(offset) = command.core_clock_offset_mhz {
        result.applied_core_clock_offset = record(
            &mut result,
            "Core offset",
            core_offset(&nvml, &api, index, offset),
        );
    }
    if let Some(offset) = command.memory_clock_offset_mhz {
        result.applied_memory_clock_offset = record(
            &mut result,
            "Memory offset",
            memory_offset(&nvml, &api, index, offset),
        );
    }
    result.success = result
        .reset_items
        .iter()
        .all(|item| item.status == ResetStatus::Success)
        && !result.reset_items.is_empty();
    result.reset_items.clear();
    if result.messages.is_empty() {
        result
            .messages
            .push("Select at least one tuning value.".into());
    }
    Ok(result)
}

fn validate_command(command: &TuningCommand, caps: &GpuCapabilities) -> Result<(), String> {
    if let Some(watts) = command.power_limit_watts {
        supported(&caps.can_set_power_limit, "Power limit")?;
        crate::safety::validate_power_limit(
            watts,
            caps.power_limit_min_watts,
            caps.power_limit_max_watts,
        )?;
    }
    for (value, state, min, max, label) in [
        (
            command.core_clock_mhz,
            &caps.can_set_core_clock,
            caps.core_clock_min_mhz,
            caps.core_clock_max_mhz,
            "Core clock",
        ),
        (
            command.memory_clock_mhz,
            &caps.can_set_memory_clock,
            caps.memory_clock_min_mhz,
            caps.memory_clock_max_mhz,
            "Memory clock",
        ),
    ] {
        if let Some(value) = value {
            supported(state, label)?;
            if value < min || value > max {
                return Err(format!("{label} {value} MHz is outside {min}..{max} MHz"));
            }
        }
    }
    for (value, state, min, max, label) in [
        (
            command.core_clock_offset_mhz,
            &caps.can_set_core_clock_offset,
            caps.core_clock_offset_min_mhz,
            caps.core_clock_offset_max_mhz,
            "Core offset",
        ),
        (
            command.memory_clock_offset_mhz,
            &caps.can_set_memory_clock_offset,
            caps.memory_clock_offset_min_mhz,
            caps.memory_clock_offset_max_mhz,
            "Memory offset",
        ),
    ] {
        if let Some(value) = value {
            supported(state, label)?;
            crate::safety::validate_clock_offset(value, min, max, label)?;
        }
    }
    Ok(())
}

fn supported(state: &CapabilityState, label: &str) -> Result<(), String> {
    if matches!(state, CapabilityState::Supported) {
        Ok(())
    } else {
        Err(format!("{label} is unavailable"))
    }
}

fn core_offset(
    nvml: &nvml::Nvml,
    api: &Result<nvapi::Nvapi, String>,
    index: u32,
    offset: i32,
) -> Result<(), String> {
    nvml.set_core_clock_offset(index, offset).or_else(|error| {
        api.as_ref()
            .map_err(Clone::clone)
            .and_then(|api| api.set_core_clock_offset(index, offset))
            .map_err(|fallback| format!("NVML: {error}; NVAPI: {fallback}"))
    })
}
fn memory_offset(
    nvml: &nvml::Nvml,
    api: &Result<nvapi::Nvapi, String>,
    index: u32,
    offset: i32,
) -> Result<(), String> {
    nvml.set_memory_clock_offset(index, offset)
        .or_else(|error| {
            api.as_ref()
                .map_err(Clone::clone)
                .and_then(|api| api.set_memory_clock_offset(index, offset))
                .map_err(|fallback| format!("NVML: {error}; NVAPI: {fallback}"))
        })
}

use models::{ResetItem, ResetStatus};
fn record(result: &mut TuningResult, label: &str, outcome: Result<(), String>) -> bool {
    let (status, message) = match outcome {
        Ok(()) => (ResetStatus::Success, format!("{label}: succeeded")),
        Err(error) => (ResetStatus::Failed, format!("{label}: {error}")),
    };
    let success = status == ResetStatus::Success;
    result.messages.push(message.clone());
    result.reset_items.push(ResetItem {
        setting: label.into(),
        status,
        message,
    });
    success
}

pub fn reset_gpu_settings(gpu_index: u32, gpu_uuid: &str) -> Result<TuningResult, String> {
    restore_gpu(gpu_index, gpu_uuid, false)
}

pub fn protect_gpu(gpu_index: u32, gpu_uuid: &str) -> Result<TuningResult, String> {
    restore_gpu(gpu_index, gpu_uuid, true)
}

fn restore_gpu(gpu_index: u32, gpu_uuid: &str, thermal: bool) -> Result<TuningResult, String> {
    let lock = write_lock(gpu_uuid)?;
    let _guard = lock.lock().map_err(|_| "GPU write lock poisoned")?;
    let nvml = nvml::Nvml::new()?;
    let index = nvml.resolve_uuid(gpu_uuid)?;
    let _ = gpu_index; // UUID remains authoritative after re-enumeration.
    let api = nvml.unique_pci_bus(index).and_then(nvapi::Nvapi::new);
    let mut result = TuningResult::default();
    result.applied_power_limit = restore_power(&mut result, thermal, || {
        nvml.default_power_limit(index)
            .and_then(|watts| nvml.set_power_limit(index, watts))
    });
    result.applied_core_clock = record_reset(
        &mut result,
        "Core clock",
        nvml.reset_gpu_locked_clocks(index),
    );
    result.applied_memory_clock = record_reset(
        &mut result,
        "Memory clock",
        nvml.reset_memory_locked_clocks(index),
    );
    result.applied_core_clock_offset = record_reset(
        &mut result,
        "Core offset",
        core_offset(&nvml, &api, index, 0),
    );
    result.applied_memory_clock_offset = record_reset(
        &mut result,
        "Memory offset",
        memory_offset(&nvml, &api, index, 0),
    );
    result.success = reset_succeeded(&result.reset_items);
    Ok(result)
}

fn restore_power(
    result: &mut TuningResult,
    thermal: bool,
    restore: impl FnOnce() -> Result<(), String>,
) -> bool {
    if thermal {
        let message = "Power limit: preserved during thermal protection".to_string();
        result.messages.push(message.clone());
        result.reset_items.push(ResetItem {
            setting: "Power limit".into(),
            status: ResetStatus::Skipped,
            message,
        });
        false
    } else {
        record_reset(result, "Power limit", restore())
    }
}

fn record_reset(result: &mut TuningResult, label: &str, outcome: Result<(), String>) -> bool {
    // Only a direct NVML NOT_SUPPORTED response is a confirmed skip. Fallback
    // failures and unavailable entry points retain failure status.
    if let Err(error) = &outcome {
        if error.starts_with("NVML[3]") {
            let message = format!("{label}: skipped (unsupported by this GPU)");
            result.messages.push(message.clone());
            result.reset_items.push(ResetItem {
                setting: label.into(),
                status: ResetStatus::Skipped,
                message,
            });
            return false;
        }
    }
    record(result, label, outcome)
}

fn reset_succeeded(items: &[ResetItem]) -> bool {
    items.iter().any(|item| item.status == ResetStatus::Success)
        && items.iter().all(|item| item.status != ResetStatus::Failed)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn thermal_recovery_preserves_lower_power_cap() {
        let mut result = TuningResult::default();
        assert!(!restore_power(&mut result, true, || panic!(
            "thermal recovery must preserve power"
        )));
        assert_eq!(result.reset_items[0].status, ResetStatus::Skipped);
        let mut called = false;
        assert!(restore_power(&mut result, false, || {
            called = true;
            Ok(())
        }));
        assert!(called);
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
    fn unsupported_reset_is_separate_from_failure() {
        let mut result = TuningResult::default();
        assert!(!record_reset(
            &mut result,
            "core",
            Err("NVML[3] unsupported".into())
        ));
        assert!(!reset_succeeded(&result.reset_items));
        record_reset(&mut result, "power", Ok(()));
        assert!(reset_succeeded(&result.reset_items));
        record_reset(&mut result, "memory", Err("NVML[4] no permission".into()));
        assert!(!reset_succeeded(&result.reset_items));
    }
    #[test]
    #[ignore = "Requires a local NVIDIA GPU; read-only driver queries"]
    fn hardware_read_only() {
        let nvml = nvml::Nvml::new().unwrap();
        let gpus = nvml.gpu_list().unwrap();
        assert!(!gpus.is_empty());
        for gpu in gpus {
            assert_eq!(nvml.resolve_uuid(&gpu.uuid).unwrap(), gpu.index);
            let bus = nvml.unique_pci_bus(gpu.index).unwrap();
            let api = nvapi::Nvapi::new(bus).unwrap();
            let caps = capabilities_with(&nvml, &Ok(api), gpu.index).unwrap();
            println!(
                "GPU {}: {}; PCI bus {}; temperature {} C; core offset {:?}",
                gpu.index,
                gpu.name,
                bus,
                nvml.temperature_by_index(gpu.index).unwrap(),
                caps.can_set_core_clock_offset
            );
        }
    }
    #[test]
    fn partial_reset_is_failure() {
        let mut result = TuningResult::default();
        record(&mut result, "power", Ok(()));
        record(&mut result, "core", Err("driver failure".into()));
        assert!(!reset_succeeded(&result.reset_items));
        assert!(!reset_succeeded(&[]));
    }
    #[test]
    fn complete_reset_succeeds() {
        let mut result = TuningResult::default();
        record(&mut result, "power", Ok(()));
        record(&mut result, "core", Ok(()));
        assert!(reset_succeeded(&result.reset_items));
    }
}
