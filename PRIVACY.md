# Muntin Privacy Policy

**Last updated:** December 20, 2026  
**Publisher:** Disame  
**Application:** Muntin (Windows 11 Desktop Organizer)

## Overview
Muntin is designed to run 100% locally on your Windows PC. **Muntin does not collect, transmit, store remotely, sell, or share any personal data, telemetry, analytics, or file contents.**

## Data Stored Locally on Your Device
To remember your desktop layout, Muntin stores a local JSON configuration file on your device under `%LOCALAPPDATA%\Muntin\config.json` containing:
- Pane titles, positions, sizes, theme preset, opacity, and Desktop Page assignments.
- Local file/folder paths you choose to organize in Panes, Folder Portals, or Desktop Pins.
- Multi-monitor layout snapshots.

This data never leaves your computer and can be deleted at any time by uninstalling Muntin or removing `%LOCALAPPDATA%\Muntin`.

## Network Access
- **Microsoft Store version (MSIX):** Makes **zero** outbound network requests. All app updates are managed exclusively by Microsoft Store.
- **Standalone GitHub version:** Only connects over HTTPS to `api.github.com` / `github.com` when you manually click **Check for Updates**, without sending any personal identifiers.

## Permissions & Capabilities
- Muntin uses `runFullTrust` solely to read desktop shortcuts, watch user-selected Folder Portals via `ReadDirectoryChangesW`, render native desktop-layer glass windows via Direct2D/DirectComposition, and launch user-selected items via `ShellExecuteExW`. Muntin never injects DLLs into `explorer.exe` and never modifies or deletes your desktop files.

## Contact
Questions or privacy inquiries: https://github.com/d1same/Muntin/issues
