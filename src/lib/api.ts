import { invoke } from "@tauri-apps/api/core";
import type {
  GPUInfo,
  GpuCapabilities,
  GpuTelemetry,
  LogEntry,
  Profile,
  TuningCommand,
  TuningResult
} from "./types";

export const api = {
  getGpuList: () => invoke<GPUInfo[]>("get_gpu_list"),
  getGpuInfo: (gpuIndex: number) => invoke<GPUInfo>("get_gpu_info", { gpuIndex }),
  getTelemetry: (gpuIndex: number) => invoke<GpuTelemetry>("get_telemetry", { gpuIndex }),
  getCapabilities: (gpuIndex: number) => invoke<GpuCapabilities>("get_capabilities", { gpuIndex }),
  applyTuning: (command: TuningCommand) => invoke<TuningResult>("apply_tuning", { command }),
  resetGpuSettings: (gpuIndex: number, gpuUuid: string) => invoke<TuningResult>("reset_gpu_settings", { gpuIndex, gpuUuid }),
  protectGpu: (gpuIndex: number, gpuUuid: string) => invoke<TuningResult>("protect_gpu", { gpuIndex, gpuUuid }),
  getTemperature: (gpuUuid: string) => invoke<number>("get_temperature", { gpuUuid }),
  getLogWarnings: () => invoke<string[]>("get_log_warnings"),
  saveProfile: (profile: Profile) => invoke<boolean>("save_profile", { profile }),
  loadProfile: (name: string) => invoke<Profile>("load_profile", { name }),
  listProfiles: () => invoke<Profile[]>("list_profiles"),
  deleteProfile: (name: string) => invoke<boolean>("delete_profile", { name }),
  getLogs: (offset = 0, limit = 200) => invoke<LogEntry[]>("get_logs", { offset, limit }),
  clearLogs: () => invoke<boolean>("clear_logs")
};
