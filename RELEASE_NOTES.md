# GPU Tuner v0.2.0

- Replaced the web interface and JavaScript temperature monitor with native Windows dialogs and Rust workers. Cargo builds the standalone executable. The optional installer tooling can still produce NSIS and MSI packages.
- Kept UUID-bound profiles, local logs, per-setting confirmation, independent thermal recovery and the separate full defaults reset.
- Reuse driver sessions across reads. Reopen a session after a read error. A blocked telemetry request runs independently of thermal checks.
- The dashboard keeps up to 60 samples and shows local times and peaks. It clears stale readings after a three-second gap. Workers wake the UI as soon as a result is ready.
- Unavailable power readings show N/A. If the current power limit cannot be read, the tuning field stays blank until the user supplies a value.
- The header shows the active threshold. Slider and keyboard edits both require Set threshold. The confirmation dialog includes units for each setting.
- Light theme with page tabs that mark the active page, stat cards for live telemetry and a flicker-free chart with a legend and hover marker. Logs show local time in aligned columns; long clock step lists are summarized.
- Dropped the chrono, dirs and libloading dependencies and the GPU model types kept only for the old web bridge. Saving a profile no longer queries the driver.

# GPU Tuner v0.1.8

Safety and reliability fixes for Windows NVIDIA GPU tuning.

## Changes

- Keep thermal checks active across pages and isolate hung GPUs with a five-second timeout warning and one in-flight operation per GPU.
- Preserve the current power limit during thermal recovery. Manual Restore All Defaults retains its full-reset behavior.
- Fix Safety / Check Now and resolve GPU UUIDs directly through NVML. Profiles bind to stable GPU identities; ambiguous NVAPI PCI mappings fail safely.
- Enforce a single application instance and serialize writes per GPU, keeping other GPUs independent.
- Load NVIDIA libraries from trusted System32 paths, report partial reset results accurately, and validate all tuning fields before writes.
- Save profiles with atomic replacement, surface logging warnings independently, rotate logs, paginate results, and reuse capability queries within each apply operation.

## Validation

- 13 frontend tests and 11 Rust tests passed, including integration, timeout isolation, atomic-file failure, and cross-process exclusivity tests.
- Rust Clippy passed with warnings treated as errors.
- RTX 5070 Ti read-only checks passed for driver loading, UUID resolution, PCI mapping, temperature, and capabilities.
- Hardware tuning writes and actual overtemperature recovery remain untested.

## Compatibility and known limits

- For an older profile, select its intended GPU, load and review its values, then save it again to bind its UUID.
- Monitoring runs while the application is open and covers GPUs detected at startup. A driver call that hangs stays isolated until it returns; timeout handling does not cancel native driver calls.
- Existing development/build dependencies have six npm audit findings (four high, two moderate); a build-toolchain upgrade remains separate follow-up work.
- Administrator privileges and an installed NVIDIA driver are required. GPU/driver support varies.

## Downloads

- `gpu-tuner.exe`: standalone Windows x64 application.
- `GPU.Tuner_0.1.8_x64-setup.exe`: Windows installer.
- `GPU.Tuner_0.1.8_x64_en-US.msi`: Windows MSI installer.
- `SHA256SUMS.txt`: SHA-256 checksums for all binaries.
