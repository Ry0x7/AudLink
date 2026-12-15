//! Opt-in updater: one GitHub Releases check (never polls), SHA-256-verified
//! download over native WinHTTP, then a silent installer run or an in-place
//! portable exe swap. Pure helpers are platform-neutral and unit tested.

use std::fmt::{self, Write as _};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{AudioristError, Result};

const LATEST_RELEASE_API: &str = "https://api.github.com/repos/Ry0x7/Audiorist/releases/latest";
const ALLOWED_HOSTS: [&str; 4] = [
    "github.com",
    "api.github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const PORTABLE_EXE_NAME: &str = "audiorist.exe";
const SHA256SUMS_NAME: &str = "SHA256SUMS.txt";
const MAX_API_BYTES: usize = 1 << 20;
const MAX_SUMS_BYTES: usize = 64 << 10;
const MAX_ASSET_BYTES: usize = 256 << 20;

fn update_err(message: impl Into<String>) -> AudioristError {
    AudioristError::Internal(format!("update: {}", message.into()))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Parses `1.2.3`, `v1.2.3` and ignores `-pre` / `+build` suffixes.
pub fn parse_semver(raw: &str) -> Option<SemVer> {
    let core = raw.trim().trim_start_matches(['v', 'V']);
    let core = core.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let version = SemVer {
        major: parts.next()?.parse().ok()?,
        minor: parts.next()?.parse().ok()?,
        patch: parts.next()?.parse().ok()?,
    };
    parts.next().is_none().then_some(version)
}

/// `true` only when both parse and `latest` is strictly greater.
pub fn is_newer_version(current: &str, latest: &str) -> bool {
    matches!(
        (parse_semver(current), parse_semver(latest)),
        (Some(current), Some(latest)) if latest > current
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseInfo {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub installer_url: Option<String>,
    pub portable_exe_url: Option<String>,
    pub sha256sums_url: Option<String>,
    pub notes_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    UpToDate { current: String },
    UpdateAvailable(ReleaseInfo),
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
}

/// Parses the GitHub `releases/latest` payload. Asset URLs that fail
/// [`validate_release_url`] are dropped rather than trusted.
pub fn parse_github_release_json(json: &str) -> Result<ReleaseInfo> {
    let release: GhRelease =
        serde_json::from_str(json).map_err(|e| update_err(format!("invalid release JSON: {e}")))?;
    let version = parse_semver(&release.tag_name)
        .ok_or_else(|| update_err(format!("unrecognized tag {:?}", release.tag_name)))?;
    validate_release_url(&release.html_url)?;
    let asset_url = |matches: &dyn Fn(&str) -> bool| {
        release
            .assets
            .iter()
            .find(|a| matches(&a.name) && validate_release_url(&a.browser_download_url).is_ok())
            .map(|a| a.browser_download_url.clone())
    };
    Ok(ReleaseInfo {
        version: version.to_string(),
        installer_url: asset_url(&|n| n.starts_with("Audiorist-Setup-") && n.ends_with("-x64.exe")),
        portable_exe_url: asset_url(&|n| n == PORTABLE_EXE_NAME),
        sha256sums_url: asset_url(&|n| n == SHA256SUMS_NAME),
        notes_summary: release
            .body
            .unwrap_or_default()
            .trim()
            .chars()
            .take(280)
            .collect(),
        tag: release.tag_name,
        html_url: release.html_url,
    })
}

/// Splits `https://host/path` into `(host, /path)`; rejects userinfo, ports,
/// whitespace and control characters.
fn split_https_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("https://")?;
    let (host, path) = match rest.find(['/', '?', '#']) {
        Some(i) if rest.as_bytes()[i] == b'/' => (&rest[..i], &rest[i..]),
        Some(_) => return None,
        None => (rest, "/"),
    };
    let clean = !host.is_empty()
        && !host.contains(['@', ':', '\\'])
        && !url.chars().any(|c| c.is_whitespace() || c.is_control());
    clean.then_some((host, path))
}

/// Strictly `https://` to a GitHub release host.
pub fn validate_release_url(url: &str) -> Result<()> {
    match split_https_url(url) {
        Some((host, _)) if ALLOWED_HOSTS.contains(&host) => Ok(()),
        _ => Err(update_err(format!("refusing untrusted URL {url:?}"))),
    }
}

/// Finds `filename`'s lowercase hex digest in `sha256sum`-style text.
pub fn parse_sha256sums(text: &str, filename: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let hash = parts.next()?;
        let name = parts.next()?.trim_start_matches('*');
        (name == filename && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_compress(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (slot, word) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *slot = u32::from_be_bytes(*word);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
    for (k, wi) in SHA256_K.iter().zip(w.iter()) {
        let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
        let ch = (e & f) ^ (!e & g);
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(*k)
            .wrapping_add(*wi);
        let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
        let maj = (a & b) ^ (a & c) ^ (b & c);
        let t2 = s0.wrapping_add(maj);
        (h, g, f, e, d, c, b, a) = (g, f, e, d.wrapping_add(t1), c, b, a, t1.wrapping_add(t2));
    }
    for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
        *s = s.wrapping_add(v);
    }
}

/// FIPS 180-4 SHA-256 as lowercase hex (no extra crate needed).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let (blocks, rest) = data.as_chunks::<64>();
    for block in blocks {
        sha256_compress(&mut state, block);
    }
    let mut tail = [0u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let tail_len = if rest.len() < 56 { 64 } else { 128 };
    let bit_len = (data.len() as u64).wrapping_mul(8);
    tail[tail_len - 8..tail_len].copy_from_slice(&bit_len.to_be_bytes());
    for block in tail[..tail_len].as_chunks::<64>().0 {
        sha256_compress(&mut state, block);
    }
    let mut hex = String::with_capacity(64);
    for word in state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallMode {
    InnoSetup,
    Portable,
}

impl InstallMode {
    pub const fn label(self) -> &'static str {
        match self {
            Self::InnoSetup => "Installed",
            Self::Portable => "Portable",
        }
    }
}

/// Inno Setup always drops `unins000.exe` next to the installed exe.
pub fn detect_install_mode(exe_path: &Path) -> InstallMode {
    match exe_path.parent() {
        Some(dir) if dir.join("unins000.exe").is_file() => InstallMode::InnoSetup,
        _ => InstallMode::Portable,
    }
}

/// [`detect_install_mode`] for the running exe, resolved once (cheap in render).
pub fn current_install_mode() -> InstallMode {
    static MODE: std::sync::OnceLock<InstallMode> = std::sync::OnceLock::new();
    *MODE.get_or_init(|| {
        std::env::current_exe()
            .map(|exe| detect_install_mode(&exe))
            .unwrap_or(InstallMode::Portable)
    })
}

/// Installer for Inno installs, the bare exe for portable copies; each falls
/// back to the other asset so a release missing one still updates.
fn pick_asset(release: &ReleaseInfo, mode: InstallMode) -> Option<&str> {
    let installer = release.installer_url.as_deref();
    let portable = release.portable_exe_url.as_deref();
    match mode {
        InstallMode::InnoSetup => installer.or(portable),
        InstallMode::Portable => portable.or(installer),
    }
}

/// Last URL path segment, restricted to a plain file name.
fn asset_file_name(url: &str) -> Option<&str> {
    let name = url.split(['?', '#']).next()?.rsplit('/').next()?;
    let plain = !name.is_empty()
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    plain.then_some(name)
}

/// One GET to the GitHub Releases API.
pub fn check_for_update(current: &str) -> Result<UpdateCheckOutcome> {
    let body = net::https_get(
        LATEST_RELEASE_API,
        "application/vnd.github+json",
        MAX_API_BYTES,
    )?;
    let text = std::str::from_utf8(&body).map_err(|_| update_err("release JSON is not UTF-8"))?;
    let release = parse_github_release_json(text)?;
    Ok(if is_newer_version(current, &release.version) {
        UpdateCheckOutcome::UpdateAvailable(release)
    } else {
        UpdateCheckOutcome::UpToDate {
            current: current.to_owned(),
        }
    })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedUpdate {
    pub mode: InstallMode,
    pub file: PathBuf,
}

/// Downloads the right asset, enforces its SHA-256 from `SHA256SUMS.txt`, and
/// launches the hand-off. The caller must quit right after `Ok`.
pub fn download_and_apply_update(release: &ReleaseInfo) -> Result<PreparedUpdate> {
    let exe = std::env::current_exe().map_err(|e| update_err(format!("current exe: {e}")))?;
    let mode = detect_install_mode(&exe);
    let url =
        pick_asset(release, mode).ok_or_else(|| update_err("release has no Windows asset"))?;
    let sums_url = release
        .sha256sums_url
        .as_deref()
        .ok_or_else(|| update_err("release has no SHA256SUMS.txt"))?;
    validate_release_url(url)?;
    validate_release_url(sums_url)?;
    let name = asset_file_name(url).ok_or_else(|| update_err("unexpected asset name"))?;

    let dir = std::env::temp_dir().join("audiorist-update");
    fs::create_dir_all(&dir).map_err(|e| update_err(format!("temp dir: {e}")))?;
    let file = dir.join(name);
    let _ = fs::remove_file(&file);

    let sums = net::https_get(sums_url, "application/octet-stream", MAX_SUMS_BYTES)?;
    let expected = parse_sha256sums(&String::from_utf8_lossy(&sums), name)
        .ok_or_else(|| update_err(format!("no SHA-256 listed for {name}")))?;
    let bytes = net::https_get(url, "application/octet-stream", MAX_ASSET_BYTES)?;
    let actual = sha256_hex(&bytes);
    if actual != expected {
        return Err(update_err(format!(
            "SHA-256 mismatch for {name}: expected {expected}, got {actual}"
        )));
    }
    fs::write(&file, &bytes).map_err(|e| update_err(format!("write {name}: {e}")))?;

    let launched = if name == PORTABLE_EXE_NAME {
        launch_portable_swap(&dir, &file, &exe)
    } else {
        launch_installer(&file)
    };
    if let Err(err) = launched {
        let _ = fs::remove_file(&file);
        return Err(err);
    }
    Ok(PreparedUpdate { mode, file })
}

fn ps_quote(raw: &Path) -> String {
    format!("'{}'", raw.display().to_string().replace('\'', "''"))
}

/// Waits (max 15 s) for this process to exit, swaps the exe, relaunches it
/// and removes the temp folder.
fn portable_swap_script(pid: u32, new_exe: &Path, target: &Path, temp_dir: &Path) -> String {
    format!(
        "$ErrorActionPreference = 'Stop'\r\n\
         try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{ }}\r\n\
         for ($i = 0; $i -lt 20; $i++) {{\r\n\
         \x20 try {{ Move-Item -LiteralPath {new} -Destination {target} -Force; break }} catch {{ Start-Sleep -Milliseconds 500 }}\r\n\
         }}\r\n\
         Start-Process -FilePath {target}\r\n\
         Remove-Item -LiteralPath {temp} -Recurse -Force -ErrorAction SilentlyContinue\r\n",
        new = ps_quote(new_exe),
        target = ps_quote(target),
        temp = ps_quote(temp_dir),
    )
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[cfg(windows)]
fn launch_installer(installer: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    std::process::Command::new(installer)
        .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| update_err(format!("launch installer: {e}")))
}

#[cfg(windows)]
fn launch_portable_swap(dir: &Path, new_exe: &Path, target: &Path) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let script = dir.join("apply-update.ps1");
    let body = portable_swap_script(std::process::id(), new_exe, target, dir);
    fs::write(&script, body).map_err(|e| update_err(format!("write swap script: {e}")))?;
    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
        ])
        .arg(&script)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map(drop)
        .map_err(|e| update_err(format!("launch swap script: {e}")))
}

#[cfg(not(windows))]
fn launch_installer(_installer: &Path) -> Result<()> {
    Err(update_err("self-update is only supported on Windows"))
}

#[cfg(not(windows))]
fn launch_portable_swap(_dir: &Path, _new_exe: &Path, _target: &Path) -> Result<()> {
    Err(update_err("self-update is only supported on Windows"))
}

#[cfg(windows)]
mod net {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    use windows::core::PCWSTR;
    use windows::Win32::Networking::WinHttp::*;

    use super::{split_https_url, update_err, validate_release_url};
    use crate::error::Result;

    const TIMEOUT_MS: i32 = 10_000;

    struct Handle(*mut c_void);

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: non-null WinHTTP handle owned by this guard, closed once.
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }

    fn handle(raw: *mut c_void, what: &str) -> Result<Handle> {
        if raw.is_null() {
            Err(update_err(format!(
                "{what} failed: {}",
                std::io::Error::last_os_error()
            )))
        } else {
            Ok(Handle(raw))
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// Blocking HTTPS GET (WinHTTP follows HTTPS redirects by default).
    pub(super) fn https_get(url: &str, accept: &str, max_bytes: usize) -> Result<Vec<u8>> {
        validate_release_url(url)?;
        let (host, path) = split_https_url(url).ok_or_else(|| update_err("bad URL"))?;
        let net_err = |what: &str, e: windows::core::Error| update_err(format!("{what}: {e}"));
        let agent = wide(&format!("Audiorist/{}", env!("CARGO_PKG_VERSION")));
        let host = wide(host);
        let path = wide(path);
        let verb = wide("GET");
        let headers: Vec<u16> = format!("Accept: {accept}\r\n").encode_utf16().collect();

        // SAFETY: every pointer is a live NUL-terminated UTF-16 buffer or
        // null where the API allows it; handles are closed by `Handle`.
        unsafe {
            let session = handle(
                WinHttpOpen(
                    PCWSTR(agent.as_ptr()),
                    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    0,
                ),
                "WinHttpOpen",
            )?;
            WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS)
                .map_err(|e| net_err("WinHttpSetTimeouts", e))?;
            let connect = handle(
                WinHttpConnect(
                    session.0,
                    PCWSTR(host.as_ptr()),
                    INTERNET_DEFAULT_HTTPS_PORT,
                    0,
                ),
                "WinHttpConnect",
            )?;
            let request = handle(
                WinHttpOpenRequest(
                    connect.0,
                    PCWSTR(verb.as_ptr()),
                    PCWSTR(path.as_ptr()),
                    PCWSTR::null(),
                    PCWSTR::null(),
                    null(),
                    WINHTTP_FLAG_SECURE,
                ),
                "WinHttpOpenRequest",
            )?;
            WinHttpAddRequestHeaders(
                request.0,
                &headers,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            )
            .map_err(|e| net_err("WinHttpAddRequestHeaders", e))?;
            WinHttpSendRequest(request.0, None, None, 0, 0, 0)
                .map_err(|e| net_err("WinHttpSendRequest", e))?;
            WinHttpReceiveResponse(request.0, null_mut())
                .map_err(|e| net_err("WinHttpReceiveResponse", e))?;

            let mut status = 0u32;
            let mut len = std::mem::size_of::<u32>() as u32;
            WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                PCWSTR::null(),
                Some((&mut status as *mut u32).cast()),
                &mut len,
                null_mut(),
            )
            .map_err(|e| net_err("WinHttpQueryHeaders", e))?;
            if status != 200 {
                return Err(update_err(format!("HTTP {status} from {url}")));
            }

            let mut body = Vec::new();
            loop {
                let mut available = 0u32;
                WinHttpQueryDataAvailable(request.0, &mut available)
                    .map_err(|e| net_err("WinHttpQueryDataAvailable", e))?;
                if available == 0 {
                    break;
                }
                let start = body.len();
                if start + available as usize > max_bytes {
                    return Err(update_err(format!(
                        "response larger than {max_bytes} bytes"
                    )));
                }
                body.resize(start + available as usize, 0);
                let mut read = 0u32;
                WinHttpReadData(
                    request.0,
                    body[start..].as_mut_ptr().cast(),
                    available,
                    &mut read,
                )
                .map_err(|e| net_err("WinHttpReadData", e))?;
                body.truncate(start + read as usize);
                if read == 0 {
                    break;
                }
            }
            Ok(body)
        }
    }
}

#[cfg(not(windows))]
mod net {
    use super::update_err;
    use crate::error::Result;

    pub(super) fn https_get(_url: &str, _accept: &str, _max_bytes: usize) -> Result<Vec<u8>> {
        Err(update_err("update checks are only supported on Windows"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        // 56-byte message forces the two-block padding path.
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(&vec![b'a'; 1_000_000]),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn semver_parsing_and_ordering() {
        assert_eq!(
            parse_semver("v0.1.2"),
            Some(SemVer {
                major: 0,
                minor: 1,
                patch: 2
            })
        );
        assert_eq!(
            parse_semver("1.2.3-beta.1+build").unwrap().to_string(),
            "1.2.3"
        );
        for bad in ["", "1.2", "1.2.3.4", "v1.x.3", "latest"] {
            assert_eq!(parse_semver(bad), None, "{bad}");
        }
        assert!(is_newer_version("0.1.2", "v0.1.10"));
        assert!(is_newer_version("0.9.9", "1.0.0"));
        assert!(!is_newer_version("0.1.2", "0.1.2"));
        assert!(!is_newer_version("0.2.0", "0.1.9"));
        assert!(!is_newer_version("0.1.2", "garbage"));
    }

    #[test]
    fn url_allowlist_is_strict() {
        for ok in [
            "https://github.com/Ry0x7/Audiorist/releases/tag/v0.1.3",
            "https://api.github.com/repos/Ry0x7/Audiorist/releases/latest",
            "https://objects.githubusercontent.com/x?sig=1",
            "https://release-assets.githubusercontent.com/y",
        ] {
            assert!(validate_release_url(ok).is_ok(), "{ok}");
        }
        for bad in [
            "http://github.com/x",
            "https://github.com.evil.example/x",
            "https://evil.example/github.com",
            "https://user@github.com/x",
            "https://github.com:8443/x",
            "https://github.com\\@evil.example/x",
            "https://github.com?x=@evil",
            "https://github.com/a b",
            "file:///C:/Windows/notepad.exe",
            "",
        ] {
            assert!(validate_release_url(bad).is_err(), "{bad}");
        }
    }

    const RELEASE_JSON: &str = r#"{
        "tag_name": "v0.1.3",
        "html_url": "https://github.com/Ry0x7/Audiorist/releases/tag/v0.1.3",
        "body": "Faster meters.\n\nFixes.",
        "assets": [
            {"name": "Audiorist-0.1.3-win64-portable.zip", "browser_download_url": "https://github.com/Ry0x7/Audiorist/releases/download/v0.1.3/Audiorist-0.1.3-win64-portable.zip"},
            {"name": "Audiorist-Setup-0.1.3-x64.exe", "browser_download_url": "https://github.com/Ry0x7/Audiorist/releases/download/v0.1.3/Audiorist-Setup-0.1.3-x64.exe"},
            {"name": "audiorist.exe", "browser_download_url": "https://evil.example/audiorist.exe"},
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/Ry0x7/Audiorist/releases/download/v0.1.3/SHA256SUMS.txt"}
        ]
    }"#;

    #[test]
    fn release_json_maps_assets_and_drops_untrusted_urls() {
        let rel = parse_github_release_json(RELEASE_JSON).unwrap();
        assert_eq!(rel.version, "0.1.3");
        assert_eq!(rel.tag, "v0.1.3");
        assert!(rel
            .installer_url
            .as_deref()
            .unwrap()
            .ends_with("Audiorist-Setup-0.1.3-x64.exe"));
        assert_eq!(rel.portable_exe_url, None, "off-allowlist asset is dropped");
        assert!(rel.sha256sums_url.is_some());
        assert_eq!(rel.notes_summary, "Faster meters.\n\nFixes.");

        // Portable installs fall back to the installer when the exe is missing.
        assert_eq!(
            pick_asset(&rel, InstallMode::Portable),
            rel.installer_url.as_deref()
        );
        assert!(parse_github_release_json(
            r#"{"tag_name":"nightly","html_url":"https://github.com/x"}"#
        )
        .is_err());
        assert!(parse_github_release_json(
            r#"{"tag_name":"v1.0.0","html_url":"https://evil.example/x"}"#
        )
        .is_err());
    }

    #[test]
    fn sha256sums_lookup_is_exact() {
        let a = "a".repeat(64);
        let b = "B".repeat(64);
        let text = format!(
            "{a}  Audiorist-Setup-0.1.3-x64.exe\r\n{b} *audiorist.exe\nnothex  other.txt\n"
        );
        assert_eq!(
            parse_sha256sums(&text, "Audiorist-Setup-0.1.3-x64.exe").as_deref(),
            Some(a.as_str())
        );
        assert_eq!(
            parse_sha256sums(&text, "audiorist.exe"),
            Some("b".repeat(64))
        );
        assert_eq!(parse_sha256sums(&text, "other.txt"), None);
        assert_eq!(parse_sha256sums(&text, "audiorist"), None);
    }

    #[test]
    fn install_mode_and_asset_names() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("audiorist.exe");
        assert_eq!(detect_install_mode(&exe), InstallMode::Portable);
        fs::write(dir.path().join("unins000.exe"), b"").unwrap();
        assert_eq!(detect_install_mode(&exe), InstallMode::InnoSetup);

        assert_eq!(
            asset_file_name(
                "https://github.com/o/r/releases/download/v1/Audiorist-Setup-1.0.0-x64.exe"
            ),
            Some("Audiorist-Setup-1.0.0-x64.exe")
        );
        assert_eq!(
            asset_file_name("https://github.com/o/r/..%2f..%2fx.exe"),
            None
        );
        assert_eq!(asset_file_name("https://github.com/"), None);
    }

    #[test]
    fn portable_script_quotes_paths() {
        let script = portable_swap_script(
            42,
            Path::new(r"C:\Temp\audiorist-update\audiorist.exe"),
            Path::new(r"D:\Tools\Bob's Audiorist\audiorist.exe"),
            Path::new(r"C:\Temp\audiorist-update"),
        );
        assert!(script.contains("Wait-Process -Id 42 -Timeout 15"));
        assert!(script.contains(r"-Destination 'D:\Tools\Bob''s Audiorist\audiorist.exe' -Force"));
        assert!(
            script.contains(r"Start-Process -FilePath 'D:\Tools\Bob''s Audiorist\audiorist.exe'")
        );
    }
}
