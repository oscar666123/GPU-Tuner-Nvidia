#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod gpu;
mod logs;
mod platform;
mod profiles;
mod safety;

use gpu::models::{GPUInfo, GpuCapabilities, GpuTelemetry, TuningCommand, TuningResult};
use logs::{LogEntry, LogStore};
use profiles::ProfileStore;
use tauri::State;

struct AppState {
    profiles: ProfileStore,
    logs: LogStore,
}

#[tauri::command]
async fn get_gpu_list(state: State<'_, AppState>) -> Result<Vec<GPUInfo>, String> {
    run_read(&state, "get_gpu_list", gpu::get_gpu_list).await
}

#[tauri::command]
async fn get_gpu_info(state: State<'_, AppState>, gpu_index: u32) -> Result<GPUInfo, String> {
    run_read(&state, "get_gpu_info", move || gpu::get_gpu_info(gpu_index)).await
}

#[tauri::command]
async fn get_telemetry(state: State<'_, AppState>, gpu_index: u32) -> Result<GpuTelemetry, String> {
    run_read(&state, "get_telemetry", move || {
        gpu::get_telemetry(gpu_index)
    })
    .await
}

#[tauri::command]
async fn get_capabilities(
    state: State<'_, AppState>,
    gpu_index: u32,
) -> Result<GpuCapabilities, String> {
    run_read(&state, "get_capabilities", move || {
        gpu::get_capabilities(gpu_index)
    })
    .await
}

#[tauri::command]
async fn apply_tuning(
    state: State<'_, AppState>,
    command: TuningCommand,
) -> Result<TuningResult, String> {
    let result = driver_task(move || gpu::apply_tuning(command)).await;
    match &result {
        Ok(value) => {
            state.logs.write_best_effort(
                "info",
                "apply_tuning",
                value.success,
                None,
                &value.messages.join("; "),
            );
        }
        Err(error) => {
            state.logs.write_best_effort(
                "error",
                "apply_tuning",
                false,
                Some("APPLY_FAILED"),
                error,
            );
        }
    }
    result
}

#[tauri::command]
async fn reset_gpu_settings(
    state: State<'_, AppState>,
    gpu_index: u32,
    gpu_uuid: String,
) -> Result<TuningResult, String> {
    let result = driver_task(move || gpu::reset_gpu_settings(gpu_index, &gpu_uuid)).await;
    match &result {
        Ok(value) => {
            state.logs.write_best_effort(
                "info",
                "reset_gpu_settings",
                value.success,
                None,
                &value.messages.join("; "),
            );
        }
        Err(error) => {
            state.logs.write_best_effort(
                "error",
                "reset_gpu_settings",
                false,
                Some("RESET_FAILED"),
                error,
            );
        }
    }
    result
}

#[tauri::command]
async fn protect_gpu(
    state: State<'_, AppState>,
    gpu_index: u32,
    gpu_uuid: String,
) -> Result<TuningResult, String> {
    let result = driver_task(move || gpu::protect_gpu(gpu_index, &gpu_uuid)).await;
    let (success, message) = match &result {
        Ok(value) => (value.success, value.messages.join("; ")),
        Err(error) => (false, error.clone()),
    };
    state.logs.write_best_effort(
        if success { "info" } else { "error" },
        "protect_gpu",
        success,
        None,
        &message,
    );
    result
}

#[tauri::command]
fn save_profile(
    state: State<'_, AppState>,
    mut profile: profiles::Profile,
) -> Result<bool, String> {
    profile.gpu_index = gpu::resolve_uuid(profile.gpu_uuid.as_deref().unwrap_or(""))?;
    state.profiles.save(profile)?;
    state
        .logs
        .write_best_effort("info", "save_profile", true, None, "Profile saved");
    Ok(true)
}

#[tauri::command]
fn load_profile(state: State<'_, AppState>, name: String) -> Result<profiles::Profile, String> {
    state.profiles.load(&name)
}

#[tauri::command]
fn list_profiles(state: State<'_, AppState>) -> Result<Vec<profiles::Profile>, String> {
    state.profiles.list()
}

#[tauri::command]
fn delete_profile(state: State<'_, AppState>, name: String) -> Result<bool, String> {
    state.profiles.delete(&name)?;
    state
        .logs
        .write_best_effort("info", "delete_profile", true, None, "Profile deleted");
    Ok(true)
}

#[tauri::command]
fn get_logs(
    state: State<'_, AppState>,
    offset: Option<usize>,
    limit: Option<usize>,
) -> Result<Vec<LogEntry>, String> {
    state.logs.read(offset.unwrap_or(0), limit.unwrap_or(200))
}

#[tauri::command]
fn clear_logs(state: State<'_, AppState>) -> Result<bool, String> {
    state.logs.clear()?;
    Ok(true)
}

async fn run_read<T: Send + 'static, F>(
    state: &State<'_, AppState>,
    action: &str,
    op: F,
) -> Result<T, String>
where
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let result = driver_task(op).await;
    if let Err(error) = &result {
        state
            .logs
            .write_best_effort("error", action, false, Some("READ_FAILED"), error);
    }
    result
}

#[tauri::command]
async fn get_temperature(state: State<'_, AppState>, gpu_uuid: String) -> Result<u32, String> {
    run_read(&state, "get_temperature", move || {
        gpu::get_temperature(&gpu_uuid)
    })
    .await
}
#[tauri::command]
fn get_log_warnings(state: State<'_, AppState>) -> Vec<String> {
    state.logs.take_warnings()
}

fn main() {
    #[cfg(windows)]
    let _instance =
        match platform::InstanceGuard::acquire(r"Global\com.gputuner.desktop.single-instance") {
            Ok(Some(guard)) => guard,
            Ok(None) => {
                platform::startup_message(
                    "GPU Tuner is already running. Open the existing window.",
                );
                return;
            }
            Err(error) => {
                platform::startup_message(&error);
                return;
            }
        };
    let state = AppState {
        profiles: ProfileStore::new("GPU Tuner"),
        logs: LogStore::new("GPU Tuner"),
    };

    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_gpu_list,
            get_gpu_info,
            get_telemetry,
            get_capabilities,
            apply_tuning,
            get_temperature,
            get_log_warnings,
            reset_gpu_settings,
            protect_gpu,
            save_profile,
            load_profile,
            list_profiles,
            delete_profile,
            get_logs,
            clear_logs
        ])
        .run(tauri::generate_context!())
        .expect("error while running GPU Tuner");
}

async fn driver_task<T: Send + 'static>(
    op: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(op)
        .await
        .map_err(|error| format!("Driver task failed: {error}"))?
}
