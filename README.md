<p align="center">
  <img src="assets/brand/muntin-logo-transparent.png" alt="Muntin Logo" width="128" />
</p>

<h1 align="center">Muntin</h1>

<p align="center">
  Lightweight, hardware-accelerated Windows 11 desktop organizer with glass Panes, Folder Portals, and Microsoft Store-ready architecture.
</p>

- **Repository:** [github.com/d1same/Muntin](https://github.com/d1same/Muntin)
- **Footprint:** ~628 KB native Rust + Win32 + Direct2D binary, zero `explorer.exe` DLL injection, zero Electron/WebView2.

## Why Muntin?

- **Tiny footprint, zero leaks:** Native Direct2D glass windows, RAII-guarded GDI/COM handles, bounded 256-entry LRU shell icon cache, and 0% idle CPU (no polling timers at rest).
- **Store-safe & non-destructive:** Never injects DLLs into `explorer.exe` and never moves or breaks your desktop files on disk. Uninstalling leaves 100% of your files untouched and restores native desktop icons automatically.
- **Refined Windows 11 glass UI:** True DWM Acrylic/Mica backdrop with hardware rounded corners, 4 curated themes (*Obsidian Glass*, *Frost Light*, *Mica Adaptive*, *Paper Matte*), 6 subtle accent dots, and crisp Segoe UI Variable typography.
- **Power features built in:**
  - **Smart Auto-Import & Auto-Sort Rules** (`ReadDirectoryChangesW` watches Desktop automatically)
  - **Live Folder Portals** (mirror `Downloads`, `Projects`, or any folder right on your desktop)
  - **Instant Peek (`Ctrl+Alt+Space`)** — float Panes above open apps, launch what you need, and melt back
  - **Spotlight Quick Search (`Ctrl+Alt+F`)** — instant fuzzy launch across every Pane and Portal
  - **Desktop Pages (`Ctrl+Alt+Left/Right`)** — switch between *Main*, *Work*, and *Focus* layouts
  - **Roll-Up / Shade Mode** — double-click a header to roll up; hover to smoothly unfurl
  - **Quick-Hide (`Ctrl+Alt+H` or double-click empty desktop)** + **1-Click Hide Native Desktop Icons**
  - **Auto Multi-Monitor Layout Snapshots** — automatically remembers layout per display setup

## Easy Installation & Updates

### Standalone Portable (No Admin Required)
Download `muntin.exe` from GitHub Releases and run it directly — Muntin never self-copies executables or modifies Windows `Run` registry keys.
- **Start with Windows:** Open **Muntin Studio → Desktop & Panes → Start with Windows (Open)** to place a shortcut in Windows' official Startup folder (`shell:startup`), or use the MSIX package's built-in Startup Apps toggle.
- **Updates:** Standalone builds include a hardened HTTPS WinHTTP release checker (TLS 1.2/1.3 only, CRL/OCSP revocation check, explicit GitHub host allowlist, semver downgrade protection, and `SHA256SUMS.txt` validation) that opens the verified official GitHub Releases page in your browser.

### Microsoft Store (MSIX)
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\build-msix.ps1
```
When packaged as MSIX (`GetCurrentPackageFullName` detected), self-updating is automatically disabled to comply with Microsoft Store Policy 10.2.1, and **Check for Updates** opens Microsoft Store Updates directly.

## Build & Verify
```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\verify.ps1
```
