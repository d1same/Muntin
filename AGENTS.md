# Muntin Repository Conventions

## Release & Versioning Policy (Mandatory)
- **Always bump version for every release:** Never overwrite binaries on an existing GitHub Release tag (`--clobber` on an already-published tag is forbidden). Cut a new SemVer tag (`vX.Y.Z`) so Muntin's built-in update checker (`latest > current`) detects updates cleanly.
- **Keep versions in sync:** Bump `version` in `Cargo.toml` (`X.Y.Z`) and `Version` in `packaging/msix/AppxManifest.xml` (`X.Y.Z.0`), then update `Cargo.lock`.
- **Strip local build paths:** Build release binaries via `scripts/verify.ps1` / `scripts/build-msix.ps1` (which set `--remap-path-prefix` so zero local user paths appear in compiled `.exe` binaries).

## Verification Gate
- Run `powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1` (must pass 6/6: unit tests, standalone + `--no-default-features` Clippy `-D warnings`, release build, isolated smoke test with 0 GDI/USER handle leaks, and MSIX pack).
- Scan both `target\release\muntin.exe` and `dist\Muntin-<ver>-x64.msix` with Windows Defender (`MpCmdRun.exe -Scan -ScanType 3`) before publishing.
- After publishing a GitHub Release, download the live asset and verify its SHA-256 matches `SHA256SUMS.txt`.

## Architecture & Store Compliance Guardrails
- Zero `explorer.exe` DLL injection; zero self-copying installers; zero `HKCU\...\Run` registry persistence writes; zero `%LOCALAPPDATA%` executable spawning.
- Microsoft Store MSIX builds must compile with `--locked --no-default-features` (stripping standalone release-check networking at compile time).
- Keep the desktop spotless by default (`hide_native_desktop_icons: true`, restored on clean quit; new desktop items/apps route to the `"New Items"` Pane; manual right-click desktop pins render via frameless `PaneKind::DesktopPin`).
