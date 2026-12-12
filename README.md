# GPU Tuner

<img src="assets/gpu-tuner-icon.png" alt="GPU Tuner icon" width="180" />

GPU Tuner is a Windows app by **oscar666123** for monitoring NVIDIA GPUs and applying guarded tuning settings.

中文文档: [README.zh-CN.md](README.zh-CN.md)

## Features

- The native Windows dashboard refreshes once a second. Temperature and power bars show the fraction of the active threshold and power limit. Missing power readings show N/A.
- The chart shows the latest 60 samples, local timestamps and peaks. Hover to inspect a reading. A gap of three seconds clears stale readings.
- The header shows the active temperature threshold. In Safety, drag the slider or type a value, then click **Set threshold** to apply it for this session.
- Per-GPU thermal protection runs on every page and while confirmation dialogs are open. Automatic recovery preserves the current power limit.
- Apply selected power, locked-clock and offset settings, or restore all defaults for the selected GPU.
- Save, review and apply UUID-bound JSON profiles. Blank settings are skipped and a zero offset is explicit.
- View, page through and clear the local API logs.

![GPU Tuner dashboard with simulated readings](assets/dashboard.png)

The preview uses simulated data.

## Requirements and build

Use Windows 10 or 11 with an NVIDIA driver. Building requires stable Rust, the MSVC C++ build tools and Windows SDK. The executable uses Win32 controls and loads NVML and NVAPI from the system driver.

```powershell
cargo build --release --locked --manifest-path src-tauri/Cargo.toml
.\src-tauri\target\release\gpu-tuner.exe
```

The standalone executable requests administrator rights. Existing profiles and logs use the same local data directory as v0.1.8.

To package the EXE as NSIS and MSI installers, install the optional packaging CLI and run:

```powershell
npm ci
npm run bundle
```

Installers are written under `src-tauri/target/release/bundle/`.

## Safety

Administrator privileges authorize tuning and reset commands sent to the NVIDIA driver. Telemetry monitoring remains read-only.

Driver writes include:

- **Apply:** writes only the checked Power Limit, Core Clock, Memory Clock, Core Offset, and Memory Offset settings.
- **Restore All Defaults:** resets the power limit, locked clocks, and clock offsets for the selected GPU.
- Unsupported values may be rejected or rounded to a frequency step supported by the GPU and driver.

GPU tuning can cause instability, driver resets, application crashes, or a temporary black screen. Apply small changes, verify stability after each change, and use **Restore All Defaults** after unstable behavior.

## Limits

- Clock offset writes may be rejected on some GeForce GPUs or drivers.
- Locked clocks may be rounded to supported NVIDIA frequency steps.
- NVAPI Pstates20 is a fallback path and may return `NVAPI_NOT_SUPPORTED`.

## Author

Created by **oscar666123**.

## Validation

See [repair and validation notes](TESTING.zh-CN.md) for native test commands, hardware checks, and previous release notes.
