//! Running-application discovery for per-app (process loopback) channels.
//!
//! The ranking/dedupe logic is pure and unit-tested; Windows probes are a
//! ToolHelp process snapshot (thread-agnostic) plus audio-session PIDs, which
//! are read on a dedicated COM MTA thread, never on the caller/GPUI thread.

use std::collections::{HashMap, HashSet};

use crate::domain::models::{AudioAppInfo, ChannelKind, EndpointAppSession};

/// One row of a process snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub parent_pid: u32,
    pub exe_name: String,
}

/// Raw per-session volume/mute reading on a playback endpoint before process resolution/dedupe.
#[derive(Debug, Clone, PartialEq)]
pub struct RawEndpointSession {
    pub endpoint_id: String,
    pub pid: u32,
    pub volume: f32,
    pub muted: bool,
    pub active: bool,
}

/// OS plumbing that never makes sense as a mixer source (lowercase, no `.exe`).
const SYSTEM_PROCESSES: &[&str] = &[
    "[system process]",
    "system",
    "idle",
    "registry",
    "memory compression",
    "secure system",
    "smss",
    "csrss",
    "wininit",
    "winlogon",
    "services",
    "lsass",
    "lsaiso",
    "svchost",
    "fontdrvhost",
    "dwm",
    "conhost",
    "audiodg",
    "runtimebroker",
    "sihost",
    "taskhostw",
    "ctfmon",
    "dllhost",
    "wmiprvse",
    "spoolsv",
    "searchindexer",
    "searchhost",
    "startmenuexperiencehost",
    "shellexperiencehost",
    "textinputhost",
    "lockapp",
    "smartscreen",
    "wudfhost",
    "dashost",
    "msmpeng",
    "securityhealthservice",
    "audiorist",
    "audiorist",
];

/// Non-audio utility / shell / crashpad child executables that must never receive a
/// persisted `AudioPolicyConfig` override when walking an isolated app's process tree.
const NON_ISOLABLE_CHILD_PROCESSES: &[&str] = &[
    "cmd",
    "powershell",
    "pwsh",
    "explorer",
    "werfault",
    "wermgr",
    "crashpad_handler",
    "crashreporter",
    "crashhandler",
    "crashhandler64",
    "elevation_service",
    "updater",
    "taskkill",
    "reg",
];

/// Canonical brand names for common audio sources (lowercase stem → display).
const KNOWN_APPS: &[(&str, &str)] = &[
    ("chrome", "Chrome"),
    ("msedge", "Microsoft Edge"),
    ("firefox", "Firefox"),
    ("brave", "Brave"),
    ("opera", "Opera"),
    ("vivaldi", "Vivaldi"),
    ("arc", "Arc"),
    ("zen", "Zen Browser"),
    ("waterfox", "Waterfox"),
    ("librewolf", "LibreWolf"),
    ("spotify", "Spotify"),
    ("applemusic", "Apple Music"),
    ("tidal", "TIDAL"),
    ("foobar2000", "foobar2000"),
    ("discord", "Discord"),
    ("discorddevelopment", "Discord Dev"),
    ("discordptb", "Discord PTB"),
    ("discordcanary", "Discord Canary"),
    ("ultraviewer_desktop", "UltraViewer"),
    ("ultraviewer_service", "UltraViewer"),
    ("chryypt-os", "Chryypt-OS"),
    ("chryypt_os", "Chryypt-OS"),
    ("chryypt-tauri", "Chryypt-OS"),
    ("valorant-win64-shipping", "Valorant"),
    ("valorant", "Valorant"),
    ("obs64", "OBS Studio"),
    ("steam", "Steam"),
    ("steamwebhelper", "Steam"),
    ("epicgameslauncher", "Epic Games"),
    ("ms-teams", "Microsoft Teams"),
    ("teams", "Microsoft Teams"),
    ("zoom", "Zoom"),
    ("telegram", "Telegram"),
    ("whatsapp", "WhatsApp"),
    ("vlc", "VLC"),
    ("mpv", "mpv"),
    ("potplayer64", "PotPlayer"),
    ("potplayermini64", "PotPlayer"),
    ("audacity", "Audacity"),
    ("resolve", "DaVinci Resolve"),
    ("code", "VS Code"),
    ("slack", "Slack"),
];

/// Lowercase name without a trailing `.exe` (match key for process names).
pub fn process_stem(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

/// Infers a matching studio `ChannelKind` from an application's process or display name.
pub fn infer_kind_for_process(process_name: &str) -> ChannelKind {
    crate::domain::models::infer_channel_kind_for_app(process_name)
}

/// Trailing executable qualifiers stripped when building clean display labels for unknown apps.
const STRIP_PROCESS_SUFFIXES: &[&str] = &[
    "-win64-shipping",
    "_win64_shipping",
    "-win32-shipping",
    "_win32_shipping",
    "_desktop",
    "-desktop",
    "_client",
    "-client",
    "_x64",
    "-x64",
    "_64",
];

/// `spotify.exe` → `Spotify`; known brands get canonical names and ugly executable suffixes
/// (`_Desktop`, `-Win64-Shipping`, underscores) are cleaned into readable labels.
pub fn display_name(process_name: &str) -> String {
    let stem = process_stem(process_name);
    if let Some((_, name)) = KNOWN_APPS.iter().find(|(k, _)| *k == stem) {
        return (*name).to_owned();
    }
    let trimmed = process_name.trim();
    let mut base = trimmed
        .get(..trimmed.len().saturating_sub(4))
        .filter(|_| trimmed.to_ascii_lowercase().ends_with(".exe"))
        .unwrap_or(trimmed);
    loop {
        let lower_base = base.to_ascii_lowercase();
        let Some(suffix) = STRIP_PROCESS_SUFFIXES
            .iter()
            .find(|suffix| lower_base.ends_with(**suffix) && base.len() > suffix.len())
        else {
            break;
        };
        base = &base[..base.len() - suffix.len()];
    }
    if base.contains('_') {
        return base
            .split('_')
            .filter(|part| !part.is_empty())
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" ");
    }
    let mut chars = base.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// Deduplicates processes by name (preferring a PID with an audio session, then the
/// root of a same-named process tree) and sorts active sessions first, then by name.
pub fn build_app_list(
    processes: &[ProcessEntry],
    session_pids: &HashSet<u32>,
    own_pid: u32,
) -> Vec<AudioAppInfo> {
    let stems: HashMap<u32, String> = processes
        .iter()
        .map(|p| (p.pid, process_stem(&p.exe_name)))
        .collect();
    let mut best: HashMap<String, (bool, bool, &ProcessEntry)> = HashMap::new();
    for p in processes {
        let stem = &stems[&p.pid];
        if p.pid <= 4
            || p.pid == own_pid
            || is_self_or_ancestor(processes, p.pid, own_pid)
            || stem.is_empty()
            || SYSTEM_PROCESSES.contains(&&**stem)
        {
            continue;
        }
        let rank = (
            session_pids.contains(&p.pid),
            stems.get(&p.parent_pid) != Some(stem),
        );
        best.entry(stem.clone())
            .and_modify(|cur| {
                if rank > (cur.0, cur.1) {
                    *cur = (rank.0, rank.1, p);
                }
            })
            .or_insert((rank.0, rank.1, p));
    }
    let mut apps: Vec<AudioAppInfo> = best
        .into_values()
        .map(|(has_session, _, p)| AudioAppInfo {
            pid: p.pid,
            process_name: p.exe_name.clone(),
            display_name: display_name(&p.exe_name),
            has_active_audio_session: has_session,
        })
        .collect();
    apps.sort_by(|a, b| {
        b.has_active_audio_session
            .cmp(&a.has_active_audio_session)
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
    });
    apps
}

/// Resolves, deduplicates (per `(endpoint_id, process_stem)`), and deterministically sorts
/// raw Windows endpoint audio sessions for inline per-app sub-mixers.
pub fn build_endpoint_app_sessions(
    raw: &[RawEndpointSession],
    processes: &[ProcessEntry],
    own_pid: u32,
) -> Vec<EndpointAppSession> {
    let by_pid: HashMap<u32, &ProcessEntry> = processes.iter().map(|p| (p.pid, p)).collect();
    let mut best: HashMap<(String, String), EndpointAppSession> = HashMap::new();

    for s in raw {
        let endpoint_id = s.endpoint_id.trim();
        if endpoint_id.is_empty()
            || s.pid <= 4
            || s.pid == own_pid
            || is_self_or_ancestor(processes, s.pid, own_pid)
        {
            continue;
        }
        let Some(proc_entry) = by_pid.get(&s.pid) else {
            continue;
        };
        let stem = process_stem(&proc_entry.exe_name);
        if stem.is_empty() || SYSTEM_PROCESSES.contains(&stem.as_str()) {
            continue;
        }
        let volume = if s.volume.is_finite() {
            s.volume.clamp(0.0, 1.0)
        } else {
            1.0
        };
        let candidate = EndpointAppSession {
            endpoint_id: endpoint_id.to_owned(),
            pid: s.pid,
            process_name: proc_entry.exe_name.clone(),
            display_name: display_name(&proc_entry.exe_name),
            volume,
            muted: s.muted,
            active: s.active,
        };
        best.entry((endpoint_id.to_owned(), stem))
            .and_modify(|cur| {
                if (candidate.active, candidate.pid) > (cur.active, cur.pid) {
                    *cur = candidate.clone();
                }
            })
            .or_insert(candidate);
    }

    let mut out: Vec<EndpointAppSession> = best.into_values().collect();
    out.sort_by(|a, b| {
        a.endpoint_id
            .cmp(&b.endpoint_id)
            .then_with(|| b.active.cmp(&a.active))
            .then_with(|| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
            })
            .then_with(|| a.pid.cmp(&b.pid))
    });
    out
}

/// Picks the capture PID for an app: the `pid` hint if it is still that process,
/// else the root of the first same-named process tree (include-tree loopback
/// then covers its children, e.g. a browser's audio service).
pub fn resolve_pid(
    processes: &[ProcessEntry],
    process_name: &str,
    pid: Option<u32>,
) -> Option<u32> {
    let stem = process_stem(process_name);
    if let Some(pid) = pid {
        if is_running(processes, pid, process_name) {
            return Some(pid);
        }
    }
    let named: Vec<&ProcessEntry> = processes
        .iter()
        .filter(|p| process_stem(&p.exe_name) == stem)
        .collect();
    named
        .iter()
        .find(|p| !named.iter().any(|q| q.pid == p.parent_pid))
        .or(named.first())
        .map(|p| p.pid)
}

/// True when `candidate_pid` is `own_pid` or an ancestor process of `own_pid`.
///
/// Running `PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE` on an ancestor
/// (such as `explorer.exe`, a terminal, or a parent launcher) would capture
/// Audiorist's own render streams — including the user's mic — causing an instant loop.
pub fn is_self_or_ancestor(processes: &[ProcessEntry], candidate_pid: u32, own_pid: u32) -> bool {
    if candidate_pid == 0 || own_pid == 0 {
        return false;
    }
    if candidate_pid == own_pid {
        return true;
    }
    let mut cur = own_pid;
    for _ in 0..64 {
        let Some(parent) = processes
            .iter()
            .find(|p| p.pid == cur)
            .map(|p| p.parent_pid)
        else {
            break;
        };
        if parent == 0 || parent == cur {
            break;
        }
        if parent == candidate_pid {
            return true;
        }
        cur = parent;
    }
    false
}

/// Resolves the safe process-tree root PID for `process_name` so `INCLUDE_TARGET_PROCESS_TREE`
/// covers multi-process apps (Chrome/Discord/Spotify audio subprocesses) while strictly
/// refusing `own_pid` or any ancestor of `own_pid`.
pub fn resolve_app_tree_pid(
    processes: &[ProcessEntry],
    process_name: &str,
    pid: Option<u32>,
    own_pid: u32,
) -> Option<u32> {
    let stem = process_stem(process_name);
    let mut target = resolve_pid(processes, process_name, pid)?;
    // Climb parent links ONLY within the same executable stem so e.g. a Chrome audio
    // subprocess promotes to its own browser root without climbing into `explorer.exe`.
    for _ in 0..32 {
        let Some(entry) = processes.iter().find(|p| p.pid == target) else {
            break;
        };
        let parent_pid = entry.parent_pid;
        if parent_pid == 0 || parent_pid == target {
            break;
        }
        let same_stem_parent = processes
            .iter()
            .find(|p| p.pid == parent_pid && process_stem(&p.exe_name) == stem);
        let Some(parent) = same_stem_parent else {
            break;
        };
        if is_self_or_ancestor(processes, parent.pid, own_pid) {
            break;
        }
        target = parent.pid;
    }
    if is_self_or_ancestor(processes, target, own_pid) {
        return None;
    }
    Some(target)
}

/// Collects one representative PID per unique non-system executable in `root_pid`'s process tree
/// (starting with `root_pid` itself), skipping `own_pid`, ancestors of `own_pid`, and OS helper
/// shells/crashpad processes.
///
/// Used so Windows `AudioPolicyConfig` isolates helper child executables that actually play an
/// app's audio (e.g. `spotifast.exe` -> `soloist.exe`, WebView2 `msedgewebview2.exe`, game
/// launchers -> `*-Win64-Shipping.exe`, `DiscordHookHelper64.exe`).
pub fn collect_app_tree_policy_pids(
    processes: &[ProcessEntry],
    root_pid: u32,
    own_pid: u32,
) -> Vec<(u32, String)> {
    if root_pid <= 4 || is_self_or_ancestor(processes, root_pid, own_pid) {
        return Vec::new();
    }
    let Some(root) = processes.iter().find(|p| p.pid == root_pid) else {
        return Vec::new();
    };
    let mut out: Vec<(u32, String)> = Vec::new();
    let mut seen_stems: HashSet<String> = HashSet::new();
    let mut visited_pids: HashSet<u32> = HashSet::new();
    let mut queue: std::collections::VecDeque<(u32, u8)> = std::collections::VecDeque::new();

    visited_pids.insert(root.pid);
    queue.push_back((root.pid, 0));

    let root_stem = process_stem(&root.exe_name);
    if !root_stem.is_empty()
        && !SYSTEM_PROCESSES.contains(&root_stem.as_str())
        && !NON_ISOLABLE_CHILD_PROCESSES.contains(&root_stem.as_str())
    {
        seen_stems.insert(root_stem.clone());
        out.push((root.pid, root_stem));
    }

    while let Some((parent, depth)) = queue.pop_front() {
        if depth >= 8 {
            continue;
        }
        for child in processes.iter().filter(|p| p.parent_pid == parent) {
            if child.pid <= 4
                || !visited_pids.insert(child.pid)
                || is_self_or_ancestor(processes, child.pid, own_pid)
            {
                continue;
            }
            queue.push_back((child.pid, depth + 1));
            let stem = process_stem(&child.exe_name);
            if stem.is_empty()
                || SYSTEM_PROCESSES.contains(&stem.as_str())
                || NON_ISOLABLE_CHILD_PROCESSES.contains(&stem.as_str())
            {
                continue;
            }
            if seen_stems.insert(stem.clone()) {
                out.push((child.pid, stem));
            }
        }
    }
    out
}

/// True when `pid` is alive and still runs `process_name` (PIDs get recycled).
pub fn is_running(processes: &[ProcessEntry], pid: u32, process_name: &str) -> bool {
    let stem = process_stem(process_name);
    processes
        .iter()
        .any(|p| p.pid == pid && process_stem(&p.exe_name) == stem)
}

/// ToolHelp process snapshot (no COM; safe on any thread).
#[cfg(windows)]
pub fn snapshot_processes() -> Vec<ProcessEntry> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };

    let mut out = Vec::new();
    // SAFETY: `entry.dwSize` is initialized as the API requires and the snapshot
    // handle is closed exactly once below.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut ok = Process32FirstW(snapshot, &mut entry).is_ok();
        while ok {
            let len = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            out.push(ProcessEntry {
                pid: entry.th32ProcessID,
                parent_pid: entry.th32ParentProcessID,
                exe_name: String::from_utf16_lossy(&entry.szExeFile[..len]),
            });
            ok = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    out
}

#[cfg(not(windows))]
pub fn snapshot_processes() -> Vec<ProcessEntry> {
    Vec::new()
}

/// PIDs owning a non-expired audio session on any active render endpoint.
/// Must run on a COM MTA thread.
#[cfg(windows)]
fn session_pids_in_mta() -> HashSet<u32> {
    use wasapi::{DeviceEnumerator, Direction, SessionState};

    let mut pids = HashSet::new();
    let Ok(enumerator) = DeviceEnumerator::new() else {
        return pids;
    };
    let Ok(devices) = enumerator.get_device_collection(Direction::Render) else {
        return pids;
    };
    for device in (&devices).into_iter().flatten() {
        let Ok(sessions) = device
            .get_iaudiosessionmanager()
            .and_then(|m| m.get_audiosessionenumerator())
        else {
            continue;
        };
        for session in (&sessions).into_iter().flatten() {
            let live = session
                .get_state()
                .is_ok_and(|s| s != SessionState::Expired);
            if let (true, Ok(pid)) = (live, session.get_process_id()) {
                pids.insert(pid);
            }
        }
    }
    pids
}

/// Lists candidate apps (active audio sessions first). Session enumeration runs on
/// an isolated MTA thread so the caller's COM apartment is never touched.
pub fn list_audio_apps() -> Vec<AudioAppInfo> {
    #[cfg(windows)]
    {
        let sessions =
            super::wasapi_backend::run_in_mta_thread(session_pids_in_mta).unwrap_or_default();
        build_app_list(&snapshot_processes(), &sessions, std::process::id())
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
enum SessionMutation {
    Volume(f32),
    Mute(bool),
}

/// Visits every non-expired Windows Core Audio session on `device` on the current MTA thread.
#[cfg(windows)]
fn for_each_live_session(
    device: &wasapi::Device,
    mut f: impl FnMut(u32, bool, &windows::Win32::Media::Audio::ISimpleAudioVolume),
) -> std::result::Result<(), String> {
    use windows::core::Interface;
    use windows::Win32::Media::Audio::{
        AudioSessionStateActive, AudioSessionStateExpired, IAudioSessionControl2,
        IAudioSessionManager, IAudioSessionManager2, ISimpleAudioVolume,
    };
    use windows::Win32::System::Com::CLSCTX_ALL;

    // SAFETY: Caller initializes COM MTA on this worker thread; COM interface pointers
    // remain thread-local and ref-counted via `windows` smart wrappers.
    unsafe {
        let manager: IAudioSessionManager = device
            .as_immdevice()
            .Activate(CLSCTX_ALL, None)
            .map_err(|e| format!("Activate IAudioSessionManager failed: {e}"))?;
        let manager2: IAudioSessionManager2 = manager
            .cast()
            .map_err(|e| format!("cast IAudioSessionManager2 failed: {e}"))?;
        let enumerator = manager2
            .GetSessionEnumerator()
            .map_err(|e| format!("GetSessionEnumerator failed: {e}"))?;
        let count = enumerator
            .GetCount()
            .map_err(|e| format!("GetCount failed: {e}"))?;
        for idx in 0..count {
            let Ok(control) = enumerator.GetSession(idx) else {
                continue;
            };
            let Ok(state) = control.GetState() else {
                continue;
            };
            if state == AudioSessionStateExpired {
                continue;
            }
            let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                continue;
            };
            let Ok(pid) = control2.GetProcessId() else {
                continue;
            };
            let Ok(vol) = control.cast::<ISimpleAudioVolume>() else {
                continue;
            };
            f(pid, state == AudioSessionStateActive, &vol);
        }
    }
    Ok(())
}

#[cfg(windows)]
fn raw_endpoint_sessions_in_mta() -> Vec<RawEndpointSession> {
    use wasapi::{DeviceEnumerator, Direction};

    let mut raw = Vec::new();
    let Ok(enumerator) = DeviceEnumerator::new() else {
        return raw;
    };
    let Ok(devices) = enumerator.get_device_collection(Direction::Render) else {
        return raw;
    };
    for device in (&devices).into_iter().flatten() {
        let Ok(endpoint_id) = device.get_id() else {
            continue;
        };
        let _ = for_each_live_session(&device, |pid, active, vol| {
            // SAFETY: `vol` is a valid `ISimpleAudioVolume` on the current MTA thread.
            let volume = unsafe { vol.GetMasterVolume() }.unwrap_or(1.0);
            let muted = unsafe { vol.GetMute() }.is_ok_and(|b| b.as_bool());
            raw.push(RawEndpointSession {
                endpoint_id: endpoint_id.clone(),
                pid,
                volume,
                muted,
                active,
            });
        });
    }
    raw
}

/// Enumerates live per-application render sessions grouped by playback endpoint.
/// Core Audio probing runs on a dedicated MTA thread so caller STA apartments are untouched.
pub fn list_endpoint_app_sessions() -> Vec<EndpointAppSession> {
    #[cfg(windows)]
    {
        let raw = super::wasapi_backend::run_in_mta_thread(raw_endpoint_sessions_in_mta)
            .unwrap_or_default();
        build_endpoint_app_sessions(&raw, &snapshot_processes(), std::process::id())
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

#[cfg(windows)]
fn find_render_device(
    enumerator: &wasapi::DeviceEnumerator,
    endpoint_id: &str,
) -> Option<wasapi::Device> {
    if let Ok(device) = enumerator.get_device(endpoint_id) {
        return Some(device);
    }
    let devices = enumerator
        .get_device_collection(wasapi::Direction::Render)
        .ok()?;
    (&devices)
        .into_iter()
        .flatten()
        .find(|d| d.get_id().ok().as_deref() == Some(endpoint_id))
}

#[cfg(windows)]
fn mutate_app_sessions(
    endpoint_id: &str,
    process_name: &str,
    pid: Option<u32>,
    op: SessionMutation,
) -> crate::Result<()> {
    let endpoint_owned = endpoint_id.trim().to_owned();
    if endpoint_owned.is_empty() {
        return Err(crate::error::AudioristError::validation(
            "endpoint_id",
            "must not be empty",
        ));
    }
    let target_stem = process_stem(process_name);
    if target_stem.is_empty() && pid.is_none() {
        return Err(crate::error::AudioristError::validation(
            "process_name",
            "must not be empty",
        ));
    }
    let pid_stems: HashMap<u32, String> = snapshot_processes()
        .into_iter()
        .map(|p| (p.pid, process_stem(&p.exe_name)))
        .collect();

    super::wasapi_backend::run_in_mta_thread(move || -> crate::Result<()> {
        let enumerator = wasapi::DeviceEnumerator::new().map_err(|e| {
            crate::error::AudioristError::AudioBackend(format!(
                "WASAPI DeviceEnumerator failed: {e}"
            ))
        })?;
        let device = find_render_device(&enumerator, &endpoint_owned).ok_or_else(|| {
            crate::error::AudioristError::AudioBackend(format!(
                "render endpoint `{endpoint_owned}` unavailable"
            ))
        })?;

        let mut applied = 0usize;
        let mut last_err: Option<String> = None;
        for_each_live_session(&device, |session_pid, _active, vol| {
            if session_pid <= 4 {
                return;
            }
            let matches_stem = !target_stem.is_empty()
                && pid_stems
                    .get(&session_pid)
                    .is_some_and(|s| s == &target_stem);
            let matches_pid = pid.is_some_and(|p| p == session_pid)
                && pid_stems
                    .get(&session_pid)
                    .is_none_or(|s| target_stem.is_empty() || s == &target_stem);
            if !(matches_stem || matches_pid) {
                return;
            }
            // SAFETY: `vol` is a live `ISimpleAudioVolume` on this MTA thread; null event context
            // uses Windows' default session notification context.
            let res = match op {
                SessionMutation::Volume(v) => unsafe {
                    vol.SetMasterVolume(v.clamp(0.0, 1.0), std::ptr::null())
                },
                SessionMutation::Mute(m) => unsafe { vol.SetMute(m, std::ptr::null()) },
            };
            match res {
                Ok(()) => applied += 1,
                Err(e) => last_err = Some(e.to_string()),
            }
        })
        .map_err(crate::error::AudioristError::AudioBackend)?;

        if applied == 0 {
            if let Some(err) = last_err {
                return Err(crate::error::AudioristError::AudioBackend(format!(
                    "failed to update audio session on `{endpoint_owned}`: {err}"
                )));
            }
        }
        Ok(())
    })
    .unwrap_or_else(|| {
        Err(crate::error::AudioristError::AudioBackend(
            "failed to spawn WASAPI MTA session thread".to_owned(),
        ))
    })
}

/// Sets Windows `ISimpleAudioVolume` master level (`0.0..=1.0`) for every live session
/// belonging to `process_name` (or `pid`) on playback endpoint `endpoint_id`.
pub fn set_app_session_volume(
    endpoint_id: &str,
    process_name: &str,
    pid: Option<u32>,
    volume: f32,
) -> crate::Result<()> {
    #[cfg(windows)]
    {
        mutate_app_sessions(
            endpoint_id,
            process_name,
            pid,
            SessionMutation::Volume(volume),
        )
    }
    #[cfg(not(windows))]
    {
        let _ = (endpoint_id, process_name, pid, volume);
        Ok(())
    }
}

/// Sets Windows `ISimpleAudioVolume` mute state for every live session
/// belonging to `process_name` (or `pid`) on playback endpoint `endpoint_id`.
pub fn set_app_session_mute(
    endpoint_id: &str,
    process_name: &str,
    pid: Option<u32>,
    muted: bool,
) -> crate::Result<()> {
    #[cfg(windows)]
    {
        mutate_app_sessions(endpoint_id, process_name, pid, SessionMutation::Mute(muted))
    }
    #[cfg(not(windows))]
    {
        let _ = (endpoint_id, process_name, pid, muted);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: u32, parent_pid: u32, exe: &str) -> ProcessEntry {
        ProcessEntry {
            pid,
            parent_pid,
            exe_name: exe.to_owned(),
        }
    }

    #[test]
    fn display_names_are_clean() {
        assert_eq!(display_name("Spotify.exe"), "Spotify");
        assert_eq!(display_name("chrome.exe"), "Chrome");
        assert_eq!(display_name("VALORANT-Win64-Shipping.exe"), "Valorant");
        assert_eq!(display_name("myGame.exe"), "MyGame");
        assert_eq!(display_name("tool"), "Tool");
    }

    #[test]
    fn app_list_filters_dedupes_and_sorts() {
        let procs = [
            p(4, 0, "System"),
            p(100, 1, "svchost.exe"),
            p(200, 1, "chrome.exe"),
            p(201, 200, "chrome.exe"),
            p(202, 200, "chrome.exe"),
            p(300, 1, "Spotify.exe"),
            p(400, 1, "Discord.exe"),
            p(500, 1, "audiorist.exe"),
            p(600, 1, "zz.exe"),
        ];
        let sessions: HashSet<u32> = [202, 400].into_iter().collect();
        let apps = build_app_list(&procs, &sessions, 600);
        let names: Vec<_> = apps.iter().map(|a| a.display_name.as_str()).collect();
        assert_eq!(names, ["Chrome", "Discord", "Spotify"]);
        // The session-owning chrome child wins over the root.
        assert_eq!(apps[0].pid, 202);
        assert!(apps[0].has_active_audio_session && !apps[2].has_active_audio_session);
    }

    #[test]
    fn resolve_pid_prefers_live_hint_then_tree_root() {
        let procs = [
            p(201, 200, "chrome.exe"),
            p(200, 1, "chrome.exe"),
            p(300, 1, "Spotify.exe"),
        ];
        assert_eq!(resolve_pid(&procs, "spotify.exe", Some(300)), Some(300));
        assert_eq!(resolve_pid(&procs, "Spotify", Some(999)), Some(300));
        assert_eq!(resolve_pid(&procs, "chrome.exe", None), Some(200));
        // Recycled PID now running something else is rejected.
        assert_eq!(resolve_pid(&procs, "chrome.exe", Some(300)), Some(200));
        assert_eq!(resolve_pid(&procs, "missing.exe", None), None);
        assert!(!is_running(&procs, 300, "chrome.exe"));
    }

    #[test]
    fn self_and_ancestor_processes_are_excluded_from_app_list_and_tree_capture() {
        // explorer(10) -> WindowsTerminal(20) -> audiorist(30)
        // explorer(10) -> chrome(100) -> chrome(101 audio service)
        let procs = [
            p(10, 4, "explorer.exe"),
            p(20, 10, "WindowsTerminal.exe"),
            p(30, 20, "audiorist.exe"),
            p(100, 10, "chrome.exe"),
            p(101, 100, "chrome.exe"),
            p(200, 10, "Spotify.exe"),
        ];
        assert!(is_self_or_ancestor(&procs, 30, 30));
        assert!(is_self_or_ancestor(&procs, 20, 30));
        assert!(is_self_or_ancestor(&procs, 10, 30));
        assert!(!is_self_or_ancestor(&procs, 100, 30));
        assert!(!is_self_or_ancestor(&procs, 101, 30));

        // Ancestors (explorer, WindowsTerminal) and self (audiorist) are omitted from the app picker.
        let sessions: HashSet<u32> = [101, 200].into_iter().collect();
        let apps = build_app_list(&procs, &sessions, 30);
        let names: Vec<_> = apps.iter().map(|a| a.display_name.as_str()).collect();
        assert_eq!(names, ["Chrome", "Spotify"]);

        // `resolve_app_tree_pid` promotes Chrome's audio child (101) to Chrome's own root (100)
        // without climbing into explorer (10), and strictly refuses any ancestor of audiorist.
        assert_eq!(
            resolve_app_tree_pid(&procs, "chrome.exe", Some(101), 30),
            Some(100)
        );
        assert_eq!(
            resolve_app_tree_pid(&procs, "WindowsTerminal.exe", Some(20), 30),
            None
        );
        assert_eq!(
            resolve_app_tree_pid(&procs, "explorer.exe", Some(10), 30),
            None
        );
        assert_eq!(
            resolve_app_tree_pid(&procs, "audiorist.exe", Some(30), 30),
            None
        );
    }

    #[test]
    fn collect_app_tree_policy_pids_includes_audio_child_exes_and_skips_system_helpers() {
        // explorer(10) -> spotifast(20388) -> soloist(6104) -> soloist(2112) + conhost(27604)
        //                                  -> crashpad_handler(9999)
        let procs = [
            p(10, 4, "explorer.exe"),
            p(30, 10, "audiorist.exe"),
            p(20388, 10, "spotifast.exe"),
            p(6104, 20388, "soloist.exe"),
            p(2112, 6104, "soloist.exe"),
            p(27604, 6104, "conhost.exe"),
            p(9999, 20388, "crashpad_handler.exe"),
        ];
        let tree = collect_app_tree_policy_pids(&procs, 20388, 30);
        assert_eq!(
            tree,
            vec![
                (20388, "spotifast".to_owned()),
                (6104, "soloist".to_owned()),
            ]
        );
        // Never isolates self or ancestors.
        assert!(collect_app_tree_policy_pids(&procs, 30, 30).is_empty());
        assert!(collect_app_tree_policy_pids(&procs, 10, 30).is_empty());
    }

    #[test]
    fn build_endpoint_app_sessions_dedupes_filters_clamps_and_sorts() {
        let procs = [
            p(4, 0, "System"),
            p(10, 4, "explorer.exe"),
            p(30, 10, "audiorist.exe"),
            p(40, 10, "audiorist.exe"),
            p(50, 10, "svchost.exe"),
            p(200, 10, "chrome.exe"),
            p(201, 200, "chrome.exe"),
            p(202, 200, "chrome.exe"),
            p(300, 10, "Spotify.exe"),
            p(400, 10, "Discord.exe"),
        ];
        let raw = [
            // Filtered: system / self / ancestor / unknown / blank endpoint
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 4,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 10,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 30,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 40,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 50,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 9999,
                volume: 1.0,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "   ".into(),
                pid: 300,
                volume: 1.0,
                muted: false,
                active: true,
            },
            // Chrome has multiple subprocesses on ep-a: active + highest PID wins, NaN clamps to 1.0.
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 200,
                volume: 0.2,
                muted: true,
                active: false,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 201,
                volume: 0.5,
                muted: false,
                active: true,
            },
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 202,
                volume: f32::NAN,
                muted: false,
                active: true,
            },
            // Inactive Spotify on ep-a with out-of-range volume clamps to 0.0.
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 300,
                volume: -0.5,
                muted: true,
                active: false,
            },
            // Active Discord on ep-a with > 1.0 volume clamps to 1.0.
            RawEndpointSession {
                endpoint_id: "ep-a".into(),
                pid: 400,
                volume: 1.8,
                muted: false,
                active: true,
            },
            // Distinct endpoint keeps its own Chrome entry.
            RawEndpointSession {
                endpoint_id: "ep-b".into(),
                pid: 201,
                volume: 0.4,
                muted: true,
                active: true,
            },
        ];

        let out = build_endpoint_app_sessions(&raw, &procs, 30);
        assert_eq!(out.len(), 4);

        // ep-a: active (Chrome, Discord alphabetical) then inactive (Spotify)
        assert_eq!(out[0].endpoint_id, "ep-a");
        assert_eq!(out[0].display_name, "Chrome");
        assert_eq!(out[0].pid, 202);
        assert!((out[0].volume - 1.0).abs() < 1e-6);
        assert!(out[0].active);

        assert_eq!(out[1].endpoint_id, "ep-a");
        assert_eq!(out[1].display_name, "Discord");
        assert!((out[1].volume - 1.0).abs() < 1e-6);
        assert!(out[1].active);

        assert_eq!(out[2].endpoint_id, "ep-a");
        assert_eq!(out[2].display_name, "Spotify");
        assert!((out[2].volume - 0.0).abs() < 1e-6);
        assert!(out[2].muted);
        assert!(!out[2].active);

        // ep-b keeps Chrome separately
        assert_eq!(out[3].endpoint_id, "ep-b");
        assert_eq!(out[3].display_name, "Chrome");
        assert!((out[3].volume - 0.4).abs() < 1e-6);
        assert!(out[3].muted);
    }

    #[test]
    fn display_name_cleans_ugly_process_names_for_inline_app_strips() {
        assert_eq!(display_name("DiscordDevelopment.exe"), "Discord Dev");
        assert_eq!(display_name("DiscordPTB.exe"), "Discord PTB");
        assert_eq!(display_name("DiscordCanary.exe"), "Discord Canary");
        assert_eq!(display_name("UltraViewer_Desktop.exe"), "UltraViewer");
        assert_eq!(display_name("Chryypt-OS.exe"), "Chryypt-OS");
        assert_eq!(display_name("MyApp_Desktop_x64.exe"), "MyApp");
        assert_eq!(display_name("SomeGame-Win64-Shipping.exe"), "SomeGame");
    }
}
