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
