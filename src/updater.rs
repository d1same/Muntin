//! Security-hardened HTTPS release update checker using native Windows WinHTTP.
//!
//! Trust, Store-policy, & AV hygiene controls:
//! 1. Compiled out entirely when `--no-default-features` is used for Microsoft Store MSIX builds,
//!    AND runtime-disabled via `GetCurrentPackageFullName` (`is_packaged_msix()`).
//! 2. Official release repository is pinned at compile time (`OFFICIAL_UPDATE_REPO`).
//! 3. Strict HTTPS-only (`WINHTTP_FLAG_SECURE`), TLS 1.2 / 1.3 (fail-closed `WinHttpSetOption`),
//!    server TLS certificate revocation enabled (`WINHTTP_ENABLE_SSL_REVOCATION`), explicit timeouts,
//!    and manual redirect validation against allowlisted GitHub hosts.
//! 4. Strict SemVer monotonicity (`latest > current`, pre-releases rejected) prevents downgrade.
//! 5. Never spawns downloaded `.exe` binaries from `%LOCALAPPDATA%` (avoids AV dropper/persistence
//!    heuristics); instead opens the verified official GitHub Release page in the user's browser.

use crate::error::Result;
use crate::installer::is_packaged_msix;

#[cfg(feature = "standalone-updater")]
use crate::desktop::to_wide;
#[cfg(feature = "standalone-updater")]
use crate::error::MuntinError;
#[cfg(feature = "standalone-updater")]
use semver::Version;
#[cfg(feature = "standalone-updater")]
use serde::Deserialize;
#[cfg(all(test, feature = "standalone-updater"))]
use sha2::{Digest, Sha256};

/// Compile-time pinned official GitHub repository (immutable; cannot be hijacked via config.json).
#[cfg(feature = "standalone-updater")]
pub const OFFICIAL_UPDATE_REPO: &str = "d1same/Muntin";

#[cfg(feature = "standalone-updater")]
const ALLOWED_UPDATE_HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];

#[cfg(feature = "standalone-updater")]
const MAX_API_JSON_BYTES: usize = 1024 * 1024; // 1 MiB
#[cfg(feature = "standalone-updater")]
const MAX_CHECKSUM_BYTES: usize = 64 * 1024; // 64 KiB
#[cfg(feature = "standalone-updater")]
const MAX_REDIRECTS: usize = 4;

#[cfg(feature = "standalone-updater")]
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2: u32 = 0x0000_0800;
#[cfg(feature = "standalone-updater")]
const WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3: u32 = 0x0000_2000;
#[cfg(feature = "standalone-updater")]
const WINHTTP_OPTION_ENABLE_FEATURE: u32 = 79;
#[cfg(feature = "standalone-updater")]
const WINHTTP_ENABLE_SSL_REVOCATION: u32 = 0x0000_0001;

#[derive(Debug, Clone)]
pub struct UpdateInfo {
    #[cfg(feature = "standalone-updater")]
    pub current_version: String,
    pub latest_version: String,
    #[cfg(feature = "standalone-updater")]
    pub asset_name: String,
    pub release_page_url: String,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckOutcome {
    StoreManaged,
    #[cfg(feature = "standalone-updater")]
    UpToDate { current: String },
    #[cfg(feature = "standalone-updater")]
    Available(UpdateInfo),
}

pub fn is_store_managed_updates() -> bool {
    !cfg!(feature = "standalone-updater") || is_packaged_msix()
}

/// Checks for updates safely. Returns `StoreManaged` immediately in Store/MSIX builds.
pub fn check_for_updates() -> Result<UpdateCheckOutcome> {
    if is_store_managed_updates() {
        return Ok(UpdateCheckOutcome::StoreManaged);
    }

    #[cfg(feature = "standalone-updater")]
    {
        check_for_updates_standalone()
    }
    #[cfg(not(feature = "standalone-updater"))]
    {
        Ok(UpdateCheckOutcome::StoreManaged)
    }
}

#[cfg(feature = "standalone-updater")]
#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[cfg(feature = "standalone-updater")]
#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[cfg(feature = "standalone-updater")]
struct OwnedHInternet(*mut std::ffi::c_void);

#[cfg(feature = "standalone-updater")]
impl Drop for OwnedHInternet {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let _ = windows::Win32::Networking::WinHttp::WinHttpCloseHandle(self.0);
            }
        }
    }
}

#[cfg(feature = "standalone-updater")]
fn check_for_updates_standalone() -> Result<UpdateCheckOutcome> {
    let current_str = env!("CARGO_PKG_VERSION");
    let current = Version::parse(current_str)
        .map_err(|e| MuntinError::Update(format!("Invalid current version: {e}")))?;

    let api_url = format!("https://api.github.com/repos/{OFFICIAL_UPDATE_REPO}/releases/latest");
    let json_bytes = https_get_allowlisted(&api_url, MAX_API_JSON_BYTES)?;
    let release: GithubRelease = serde_json::from_slice(&json_bytes)?;

    if release.prerelease {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_str.to_string(),
        });
    }

    let latest_clean = release.tag_name.trim_start_matches(['v', 'V']);
    let latest = Version::parse(latest_clean)
        .map_err(|e| MuntinError::Update(format!("Invalid release semver tag: {e}")))?;

    if !latest.pre.is_empty() || latest <= current {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current_str.to_string(),
        });
    }

    let asset = release
        .assets
        .iter()
        .find(|a| {
            let lower = a.name.to_ascii_lowercase();
            lower.ends_with(".exe") && lower.contains("muntin")
        })
        .ok_or_else(|| {
            MuntinError::Update("Release does not contain a verifiable Muntin .exe asset".into())
        })?;
    let clean_asset_name = sanitize_asset_filename(&asset.name)?;

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .ok_or_else(|| {
            MuntinError::Security("Release is missing mandatory SHA256SUMS.txt manifest".into())
        })?;

    validate_official_release_download_url(&asset.browser_download_url)?;
    validate_official_release_download_url(&sums_asset.browser_download_url)?;

    let sums_bytes = https_get_allowlisted(&sums_asset.browser_download_url, MAX_CHECKSUM_BYTES)?;
    let sums_text = String::from_utf8(sums_bytes)
        .map_err(|_| MuntinError::Security("SHA256SUMS.txt is not valid UTF-8".into()))?;
    if parse_sha256_manifest(&sums_text, &clean_asset_name).is_none() {
        return Err(MuntinError::Security(format!(
            "SHA256SUMS.txt does not contain a valid digest for {clean_asset_name}"
        )));
    }

    let release_page_url = format!("https://github.com/{OFFICIAL_UPDATE_REPO}/releases/latest");
    Ok(UpdateCheckOutcome::Available(UpdateInfo {
        current_version: current_str.to_string(),
        latest_version: latest.to_string(),
        asset_name: clean_asset_name,
        release_page_url,
    }))
}

/// Validates a URL as strict `https://<allowlisted-host>/<path>` with no credentials, ports, or control chars.
#[cfg(feature = "standalone-updater")]
pub fn parse_and_validate_https_url(url: &str) -> Result<(String, String)> {
    if url.len() > 4096 || url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(MuntinError::Security("Malformed URL".into()));
    }
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| MuntinError::Security("Only HTTPS URLs are permitted for updates".into()))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.contains('@') || authority.contains(':') {
        return Err(MuntinError::Security(
            "Credentials and custom ports are forbidden in update URLs".into(),
        ));
    }
    let host_lower = authority.to_ascii_lowercase();
    if !ALLOWED_UPDATE_HOSTS.contains(&host_lower.as_str()) {
        return Err(MuntinError::Security(format!(
            "Host '{host_lower}' is not in the update allowlist"
        )));
    }
    Ok((host_lower, path.to_string()))
}

/// Ensures initial GitHub release asset URLs belong exclusively to `OFFICIAL_UPDATE_REPO`.
#[cfg(feature = "standalone-updater")]
pub fn validate_official_release_download_url(url: &str) -> Result<()> {
    let (host, path) = parse_and_validate_https_url(url)?;
    let expected_prefix = format!("/{OFFICIAL_UPDATE_REPO}/releases/download/");
    if host != "github.com" || !path.starts_with(&expected_prefix) {
        return Err(MuntinError::Security(
            "Release download URL is outside the pinned official repository".into(),
        ));
    }
    Ok(())
}

#[cfg(feature = "standalone-updater")]
pub fn parse_sha256_manifest(manifest: &str, asset_name: &str) -> Option<String> {
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(raw_file) = parts.next() else {
            continue;
        };
        let file = raw_file.trim_start_matches('*');
        if file.eq_ignore_ascii_case(asset_name)
            && hash.len() == 64
            && hash.bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

#[cfg(feature = "standalone-updater")]
pub fn sanitize_asset_filename(name: &str) -> Result<String> {
    if name.is_empty()
        || name.len() > 128
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
    {
        return Err(MuntinError::Security(format!(
            "Unsafe release asset filename: {name}"
        )));
    }
    Ok(name.to_string())
}

#[cfg(all(test, feature = "standalone-updater"))]
fn sha256_hex(data: &[u8]) -> String {
    let digest = Sha256::digest(data);
    let mut out = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(out, "{b:02x}");
    }
    out
}

#[cfg(all(test, feature = "standalone-updater"))]
fn constant_time_eq_hex(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in ab.iter().zip(bb.iter()) {
        diff |= x.to_ascii_lowercase() ^ y.to_ascii_lowercase();
    }
    diff == 0
}

#[cfg(feature = "standalone-updater")]
fn https_get_allowlisted(initial_url: &str, max_bytes: usize) -> Result<Vec<u8>> {
    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::{
        WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
        WinHttpQueryHeaders, WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest,
        WinHttpSetOption, WinHttpSetTimeouts, WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
        WINHTTP_DISABLE_REDIRECTS, WINHTTP_FLAG_SECURE, WINHTTP_OPTION_DISABLE_FEATURE,
        WINHTTP_OPTION_SECURE_PROTOCOLS, WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_LOCATION,
        WINHTTP_QUERY_STATUS_CODE,
    };

    let mut current_url = initial_url.to_string();

    for _ in 0..=MAX_REDIRECTS {
        let (host, path) = parse_and_validate_https_url(&current_url)?;
        let ua = to_wide(&format!("Muntin/{}", env!("CARGO_PKG_VERSION")));
        let host_w = to_wide(&host);
        let path_w = to_wide(&path);
        let method_w = to_wide("GET");
        let headers_w = to_wide("Accept: application/vnd.github+json\r\n");

        unsafe {
            let session_raw = WinHttpOpen(
                PCWSTR(ua.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            );
            if session_raw.is_null() {
                return Err(MuntinError::Win32(windows::core::Error::from_win32()));
            }
            let session = OwnedHInternet(session_raw);

            WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000)?;

            let tls12_13: u32 =
                WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2 | WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_3;
            if WinHttpSetOption(
                Some(session.0),
                WINHTTP_OPTION_SECURE_PROTOCOLS,
                Some(&tls12_13.to_ne_bytes()),
            )
            .is_err()
            {
                let tls12_only: u32 = WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2;
                WinHttpSetOption(
                    Some(session.0),
                    WINHTTP_OPTION_SECURE_PROTOCOLS,
                    Some(&tls12_only.to_ne_bytes()),
                )?;
            }

            let connect_raw = WinHttpConnect(session.0, PCWSTR(host_w.as_ptr()), 443, 0);
            if connect_raw.is_null() {
                return Err(MuntinError::Win32(windows::core::Error::from_win32()));
            }
            let connect = OwnedHInternet(connect_raw);

            let request_raw = WinHttpOpenRequest(
                connect.0,
                PCWSTR(method_w.as_ptr()),
                PCWSTR(path_w.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                WINHTTP_FLAG_SECURE,
            );
            if request_raw.is_null() {
                return Err(MuntinError::Win32(windows::core::Error::from_win32()));
            }
            let request = OwnedHInternet(request_raw);

            let disable_redir = WINHTTP_DISABLE_REDIRECTS;
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_DISABLE_FEATURE,
                Some(&disable_redir.to_ne_bytes()),
            )?;

            let enable_revocation = WINHTTP_ENABLE_SSL_REVOCATION;
            WinHttpSetOption(
                Some(request.0),
                WINHTTP_OPTION_ENABLE_FEATURE,
                Some(&enable_revocation.to_ne_bytes()),
            )?;

            WinHttpSendRequest(
                request.0,
                Some(&headers_w[..headers_w.len() - 1]),
                None,
                0,
                0,
                0,
            )?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut())?;

            let mut status_code: u32 = 0;
            let mut status_len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some(&mut status_code as *mut u32 as *mut _),
                &mut status_len,
                std::ptr::null_mut(),
            )?;

            if matches!(status_code, 301 | 302 | 303 | 307 | 308) {
                let mut needed_bytes: u32 = 0;
                let _ = WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    None,
                    &mut needed_bytes,
                    std::ptr::null_mut(),
                );
                if needed_bytes == 0 || needed_bytes > 8192 {
                    return Err(MuntinError::Security(
                        "Invalid or oversized redirect Location header".into(),
                    ));
                }
                let mut loc_buf = vec![0u16; (needed_bytes as usize).div_ceil(2)];
                let mut actual_bytes = (loc_buf.len() * 2) as u32;
                WinHttpQueryHeaders(
                    request.0,
                    WINHTTP_QUERY_LOCATION,
                    PCWSTR::null(),
                    Some(loc_buf.as_mut_ptr() as *mut _),
                    &mut actual_bytes,
                    std::ptr::null_mut(),
                )?;
                let len_u16 = (actual_bytes as usize) / 2;
                current_url = String::from_utf16_lossy(&loc_buf[..len_u16])
                    .trim_end_matches('\0')
                    .to_string();
                continue;
            }

            if status_code != 200 {
                return Err(MuntinError::Update(format!(
                    "Update server returned HTTP {status_code}"
                )));
            }

            let mut out = Vec::new();
            loop {
                let mut avail: u32 = 0;
                WinHttpQueryDataAvailable(request.0, &mut avail)?;
                if avail == 0 {
                    break;
                }
                let next_total = out.len().saturating_add(avail as usize);
                if next_total > max_bytes {
                    return Err(MuntinError::Security(format!(
                        "Update download exceeded maximum size limit ({max_bytes} bytes)"
                    )));
                }
                let mut chunk = vec![0u8; avail as usize];
                let mut read: u32 = 0;
                WinHttpReadData(request.0, chunk.as_mut_ptr() as *mut _, avail, &mut read)?;
                out.extend_from_slice(&chunk[..read as usize]);
            }
            return Ok(out);
        }
    }

    Err(MuntinError::Security(
        "Update request exceeded maximum redirect hops".into(),
    ))
}

#[cfg(all(test, feature = "standalone-updater"))]
mod tests {
    use super::*;

    #[test]
    fn url_allowlist_and_official_repo_pinning() {
        assert!(parse_and_validate_https_url(
            "https://api.github.com/repos/d1same/Muntin/releases/latest"
        )
        .is_ok());
        assert!(validate_official_release_download_url(
            "https://github.com/d1same/Muntin/releases/download/v1.1.0/muntin.exe"
        )
        .is_ok());
        assert!(validate_official_release_download_url(
            "https://github.com/attacker/evil-repo/releases/download/v9.9.9/muntin.exe"
        )
        .is_err());
        assert!(parse_and_validate_https_url("http://github.com/d1same/Muntin").is_err());
        assert!(parse_and_validate_https_url("https://evil.example.com/muntin.exe").is_err());
        assert!(parse_and_validate_https_url("https://github.com:8443/muntin.exe").is_err());
        assert!(parse_and_validate_https_url("https://user@github.com/muntin.exe").is_err());
    }

    #[test]
    fn sha256_manifest_ignores_malformed_lines_and_verifies_constant_time() {
        let digest = sha256_hex(b"hello-muntin");
        let manifest = format!(
            "# Muntin release checksums\nsingle-token-line\n{digest}  Muntin-Setup-1.1.0.exe\n"
        );
        let parsed = parse_sha256_manifest(&manifest, "Muntin-Setup-1.1.0.exe").unwrap();
        assert!(constant_time_eq_hex(&parsed, &digest));
        assert!(parse_sha256_manifest(&manifest, "Other.exe").is_none());
    }

    #[test]
    fn asset_filename_rejects_path_traversal() {
        assert!(sanitize_asset_filename("Muntin-1.1.0-x64.exe").is_ok());
        assert!(sanitize_asset_filename("..\\evil.exe").is_err());
        assert!(sanitize_asset_filename("dir/evil.exe").is_err());
    }
}
