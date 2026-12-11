//! Wave Link-style automatic per-app audio endpoint routing & virtual sink isolation.
//!
//! On Windows 10/11, routes a running process's default render endpoint (`eConsole` +
//! `eCommunications`) via the WinRT `Windows.Media.Internal.AudioPolicyConfig` factory
//! (`IAudioPolicyConfigFactory`), always executed on a dedicated MTA helper thread so
//! the GPUI STA UI thread's COM apartment is never modified.

use crate::domain::models::{AudioDeviceInfo, AudioDirection, ChannelKind};
use crate::error::{AudLinkError, Result};

use super::app_discovery::{infer_kind_for_process, process_stem};
use super::elgato;

/// `DEVINTERFACE_AUDIO_RENDER` PnP interface GUID used by `IAudioPolicyConfigFactory`.
const DEVINTERFACE_AUDIO_RENDER_STR: &str = "{e6327cad-dcec-4949-ae8a-991e976a79d2}";

/// Formats a WASAPI MMDevice endpoint id (`{0.0.0.00000000}.{guid}`) into the
/// WinRT PnP device interface path required by `SetPersistedDefaultAudioEndpoint`.
/// An empty string stays empty (resets the app to Windows' default output device).
pub fn format_policy_device_id(device_id: &str) -> String {
    let trimmed = device_id.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed
        .to_ascii_lowercase()
        .starts_with(r"\\?\swd#mmdevapi#")
    {
        return trimmed.to_owned();
    }
    format!(r"\\?\SWD#MMDEVAPI#{trimmed}#{DEVINTERFACE_AUDIO_RENDER_STR}")
}

/// True when an output device is a virtual app input sink (AudLink VAD or Elgato Wave Link
/// virtual input), excluding physical speakers and output mix/mic endpoints.
fn is_virtual_app_sink(device: &AudioDeviceInfo) -> bool {
    if device.direction != AudioDirection::Output || device.is_default {
        return false;
    }
    let lower = device.name.to_ascii_lowercase();
    let is_audlink = lower.contains("audlink");
    let is_elgato = device.is_elgato_virtual || elgato::is_elgato_virtual(&device.name);
    if !is_audlink && !is_elgato {
        return false;
    }
    // Never steal output mixes or microphone endpoints as per-app isolation sinks.
    let excluded = [
        "wave link stream",
        "wave link monitor",
        "stream mix",
        "monitor mix",
        "record mix",
        "personal mix",
        "chat mix",
        "aux mix",
        "microphone",
        "wave mic",
        "xlr mic",
        "headphones",
    ];
    !excluded.iter().any(|bad| lower.contains(bad))
}

fn score_virtual_sink(device: &AudioDeviceInfo, app_stem: &str, desired_kind: ChannelKind) -> u32 {
    let lower = device.name.to_ascii_lowercase();
    let is_audlink = lower.contains("audlink");
    let device_kind = elgato::suggested_channel_kind(&device.name).or_else(|| {
        if !is_audlink {
            return None;
        }
        if lower.contains("music") {
            Some(ChannelKind::Music)
        } else if lower.contains("voice") || lower.contains("chat") {
            Some(ChannelKind::VoiceChat)
        } else if lower.contains("browser") {
            Some(ChannelKind::Browser)
        } else if lower.contains("game") {
            Some(ChannelKind::Game)
        } else if lower.contains("sfx") {
            Some(ChannelKind::Sfx)
        } else if lower.contains("aux") {
            Some(ChannelKind::Aux)
        } else if lower.contains("system") {
            Some(ChannelKind::System)
        } else {
            None
        }
    });

    // Highest priority: virtual endpoint named specifically for this app (e.g. "Spotify", "Discord").
    if app_stem.len() >= 3 && lower.contains(app_stem) {
        return if is_audlink { 110 } else { 100 };
    }
    // Next: kind-matched virtual sink, preferring AudLink VAD over Elgato Wave Link.
    if device_kind == Some(desired_kind) && desired_kind != ChannelKind::Custom {
        return if is_audlink { 90 } else { 80 };
    }
    // Next: any free AudLink VAD endpoint.
    if is_audlink {
        return 60;
    }
    // Next: generic Aux virtual sinks before repurposing another role's named sink.
    if device_kind == Some(ChannelKind::Aux) {
        return 40;
    }
    // Avoid repurposing "System" unless no other virtual sink is free.
    if device_kind == Some(ChannelKind::System) {
        return 10;
    }
    25
}

/// Selects the best unused virtual playback endpoint for isolating `app_name` (`channel_kind`).
///
/// Prefers AudLink VAD endpoints and Elgato Wave Link virtual inputs matching the app
/// name or kind (e.g. Spotify -> Music, Discord -> Voice Chat, Chrome/Brave -> Browser,
/// games -> Game), falling back to the first unused virtual sink.
pub fn pick_virtual_sink_for_app(
    devices: &[AudioDeviceInfo],
    used_device_ids: &[String],
    app_name: &str,
    channel_kind: ChannelKind,
) -> Option<AudioDeviceInfo> {
    let app_stem = process_stem(app_name);
    let effective_kind = match channel_kind {
        ChannelKind::Custom | ChannelKind::Aux => infer_kind_for_process(app_name),
        other => other,
    };

    devices
        .iter()
        .enumerate()
        .filter(|(_, d)| {
            is_virtual_app_sink(d) && !used_device_ids.iter().any(|used| used == &d.id)
        })
        .max_by(|(idx_a, a), (idx_b, b)| {
            let sa = score_virtual_sink(a, &app_stem, effective_kind);
            let sb = score_virtual_sink(b, &app_stem, effective_kind);
            // Highest score wins; ties preserve the earliest device in enumeration order.
            sa.cmp(&sb).then_with(|| idx_b.cmp(idx_a))
        })
        .map(|(_, d)| d.clone())
}

/// Persists `device_id` as the default render endpoint (`eConsole` and `eCommunications`)
/// for process `pid`. Runs on an isolated COM MTA worker thread.
pub fn set_app_output_endpoint(pid: u32, device_id: &str) -> Result<()> {
    if pid == 0 {
        return Err(AudLinkError::validation(
            "pid",
            "must not be the idle process",
        ));
    }
    let formatted = format_policy_device_id(device_id);
    if formatted.is_empty() {
        return Err(AudLinkError::validation("device_id", "must not be empty"));
    }
    apply_app_output_endpoint(pid, formatted)
}

/// Clears the persisted render endpoint override for process `pid`, returning it to
/// Windows' default playback device. Runs on an isolated COM MTA worker thread.
pub fn reset_app_output_endpoint(pid: u32) -> Result<()> {
    if pid == 0 {
        return Err(AudLinkError::validation(
            "pid",
            "must not be the idle process",
        ));
    }
    apply_app_output_endpoint(pid, String::new())
}

#[cfg(not(windows))]
fn apply_app_output_endpoint(_pid: u32, _policy_device_id: String) -> Result<()> {
    Err(AudLinkError::AudioBackend(
        "per-app audio endpoint routing is only supported on Windows".to_owned(),
    ))
}

#[cfg(windows)]
fn apply_app_output_endpoint(pid: u32, policy_device_id: String) -> Result<()> {
    let outcome = super::wasapi_backend::run_in_mta_thread(move || {
        win_policy::set_persisted_render_endpoint(pid, &policy_device_id)
    });
    match outcome {
        Some(res) => res,
        None => Err(AudLinkError::AudioBackend(
            "failed to run AudioPolicyConfig on MTA helper thread".to_owned(),
        )),
    }
}

/// Reads the persisted render endpoint (`eConsole`) for `pid`, if any (Windows-only probe).
#[cfg(windows)]
pub fn get_app_output_endpoint(pid: u32) -> Result<Option<String>> {
    if pid == 0 {
        return Ok(None);
    }
    let outcome = super::wasapi_backend::run_in_mta_thread(move || {
        win_policy::get_persisted_render_endpoint(pid)
    });
    match outcome {
        Some(res) => res,
        None => Err(AudLinkError::AudioBackend(
            "failed to query AudioPolicyConfig on MTA helper thread".to_owned(),
        )),
    }
}

#[cfg(windows)]
mod win_policy {
    use std::ffi::c_void;

    use windows::core::{IUnknown, Interface, GUID, HRESULT, HSTRING};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    use crate::error::{AudLinkError, Result};

    const CLASS_NAME: &str = "Windows.Media.Internal.AudioPolicyConfig";

    /// Windows 10 21H2+ / Windows 11 (`IAudioPolicyConfigFactoryVariantFor21H2`).
    const IID_POLICY_21H2: GUID = GUID::from_u128(0xab3d4648_e242_459f_b02f_541c70306324);
    /// Windows 10 RS4–20H2 (`IAudioPolicyConfigFactoryVariantForDownlevel`).
    const IID_POLICY_DOWNLEVEL: GUID = GUID::from_u128(0x2a59116d_6c4f_45e0_a74f_707e3fef9258);

    const E_RENDER: i32 = 0;
    const E_CONSOLE: i32 = 0;
    const E_MULTIMEDIA: i32 = 1;
    const E_COMMUNICATIONS: i32 = 2;

    /// Both Win10 (`2a59116d-...`) and Win10 21H2+/Win11 (`ab3d4648-...`) place
    /// `SetPersistedDefaultAudioEndpoint` at slot 25 and `GetPersistedDefaultAudioEndpoint`
    /// at slot 26 (6 `IInspectable` slots + 19 preceding methods).
    const POLICY_VARIANTS: [(GUID, usize, usize); 2] =
        [(IID_POLICY_21H2, 25, 26), (IID_POLICY_DOWNLEVEL, 25, 26)];

    type SetPersistedFn = unsafe extern "system" fn(
        this: *mut c_void,
        process_id: u32,
        flow: i32,
        role: i32,
        device_id: *mut c_void,
    ) -> HRESULT;

    type GetPersistedFn = unsafe extern "system" fn(
        this: *mut c_void,
        process_id: u32,
        flow: i32,
        role: i32,
        device_id: *mut *mut c_void,
    ) -> HRESULT;

    windows::core::link!(
        "api-ms-win-core-winrt-l1-1-0.dll" "system" fn RoGetActivationFactory(
            activatable_class_id: *mut c_void,
            iid: *const GUID,
            factory: *mut *mut c_void,
        ) -> HRESULT
    );

    fn activate_policy_factory() -> Result<(IUnknown, usize, usize)> {
        // SAFETY: Runs on a dedicated MTA worker thread; RoInitialize returns S_FALSE if already MTA.
        unsafe {
            let _ = RoInitialize(RO_INIT_MULTITHREADED);
            // Warm up AudioSes.dll's internal RPC/session state so cold processes do not
            // receive E_INVALIDARG from AudioPolicyConfig before an audio client is touched.
            if let Ok(enumerator) = wasapi::DeviceEnumerator::new() {
                if let Ok(dev) = enumerator.get_default_device(wasapi::Direction::Render) {
                    let _ = dev.get_iaudioclient();
                }
            }
            let class_id = HSTRING::from(CLASS_NAME);
            let raw_class_id: *mut c_void = std::mem::transmute_copy(&class_id);
            let mut last_hr = HRESULT(0);
            for (iid, set_slot, get_slot) in POLICY_VARIANTS {
                let mut factory: *mut c_void = std::ptr::null_mut();
                let hr = RoGetActivationFactory(raw_class_id, &iid, &mut factory);
                if hr.is_ok() && !factory.is_null() {
                    return Ok((IUnknown::from_raw(factory), set_slot, get_slot));
                }
                last_hr = hr;
            }
            Err(AudLinkError::AudioBackend(format!(
                "Windows.Media.Internal.AudioPolicyConfig unavailable (HRESULT 0x{:08X})",
                last_hr.0 as u32
            )))
        }
    }

    pub(super) fn set_persisted_render_endpoint(pid: u32, policy_device_id: &str) -> Result<()> {
        let (factory, set_slot, _) = activate_policy_factory()?;
        let device_hstr = if policy_device_id.is_empty() {
            HSTRING::new()
        } else {
            HSTRING::from(policy_device_id)
        };
        // SAFETY: `factory` is a valid COM object implementing the matched
        // `IAudioPolicyConfigFactory` variant whose vtable `set_slot` is
        // `SetPersistedDefaultAudioEndpoint(u32, EDataFlow, ERole, HSTRING)`.
        // `device_hstr` stays alive across both calls.
        unsafe {
            let this = factory.as_raw();
            let vtbl = *(this as *const *const *const c_void);
            let set_fn: SetPersistedFn = std::mem::transmute(*vtbl.add(set_slot));
            let raw_hstr: *mut c_void = std::mem::transmute_copy(&device_hstr);
            for role in [E_CONSOLE, E_MULTIMEDIA, E_COMMUNICATIONS] {
                let hr = set_fn(this, pid, E_RENDER, role, raw_hstr);
                if hr.is_err() {
                    return Err(AudLinkError::AudioBackend(format!(
                        "SetPersistedDefaultAudioEndpoint failed for pid {pid} role {role} (HRESULT 0x{:08X})",
                        hr.0 as u32
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn get_persisted_render_endpoint(pid: u32) -> Result<Option<String>> {
        let (factory, _, get_slot) = activate_policy_factory()?;
        // SAFETY: `factory` implements the matched `IAudioPolicyConfigFactory` variant
        // whose vtable `get_slot` is
        // `GetPersistedDefaultAudioEndpoint(u32, EDataFlow, ERole, *mut HSTRING)`.
        unsafe {
            let this = factory.as_raw();
            let vtbl = *(this as *const *const *const c_void);
            let get_fn: GetPersistedFn = std::mem::transmute(*vtbl.add(get_slot));
            let mut raw_out: *mut c_void = std::ptr::null_mut();
            let hr = get_fn(this, pid, E_RENDER, E_CONSOLE, &mut raw_out);
            if hr.is_err() {
                return Err(AudLinkError::AudioBackend(format!(
                    "GetPersistedDefaultAudioEndpoint failed for pid {pid} (HRESULT 0x{:08X})",
                    hr.0 as u32
                )));
            }
            if raw_out.is_null() {
                return Ok(None);
            }
            // Take ownership of the returned HSTRING so `Drop` frees it via WindowsDeleteString.
            let hstr: HSTRING = std::mem::transmute(raw_out);
            let s = hstr.to_string_lossy();
            Ok((!s.is_empty()).then_some(s))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(
        id: &str,
        name: &str,
        direction: AudioDirection,
        is_default: bool,
        is_elgato_virtual: bool,
    ) -> AudioDeviceInfo {
        AudioDeviceInfo {
            id: id.to_owned(),
            name: name.to_owned(),
            direction,
            is_default,
            is_elgato_virtual,
            sample_rate: 48_000,
            channels: 2,
        }
    }

    #[test]
    fn formats_policy_device_id_cleanly() {
        assert_eq!(format_policy_device_id(""), "");
        assert_eq!(format_policy_device_id("   "), "");
        assert_eq!(
            format_policy_device_id("{0.0.0.00000000}.{1111-2222}"),
            r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{1111-2222}#{e6327cad-dcec-4949-ae8a-991e976a79d2}"
        );
        let already =
            r"\\?\SWD#MMDEVAPI#{0.0.0.00000000}.{1111}#{e6327cad-dcec-4949-ae8a-991e976a79d2}";
        assert_eq!(format_policy_device_id(already), already);
    }

    #[test]
    fn pick_virtual_sink_matches_kind_name_and_avoids_collisions() {
        let devices = vec![
            dev(
                "focusrite",
                "Speakers (Focusrite USB Audio)",
                AudioDirection::Output,
                true,
                false,
            ),
            dev(
                "wl-stream",
                "Wave Link Stream (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-music",
                "Wave Link Music (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-voice",
                "Wave Link Voice Chat (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-browser",
                "Wave Link Browser (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-game",
                "Wave Link Game (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-aux1",
                "Wave Link Aux 1 (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-mic-in",
                "Wave Link Music",
                AudioDirection::Input,
                false,
                true,
            ),
        ];

        // Matches Spotify -> Music, Discord -> Voice Chat, Brave -> Browser, Game -> Game.
        let m = pick_virtual_sink_for_app(&devices, &[], "Spotify.exe", ChannelKind::Music)
            .expect("music sink");
        assert_eq!(m.id, "wl-music");

        let v = pick_virtual_sink_for_app(&devices, &[], "Discord.exe", ChannelKind::VoiceChat)
            .expect("voice sink");
        assert_eq!(v.id, "wl-voice");

        let b = pick_virtual_sink_for_app(&devices, &[], "brave.exe", ChannelKind::Browser)
            .expect("browser sink");
        assert_eq!(b.id, "wl-browser");

        // When Music sink is already in use, falls back to Aux 1 without colliding or picking Stream/Default.
        let used = vec!["wl-music".to_owned()];
        let fallback =
            pick_virtual_sink_for_app(&devices, &used, "Spotify.exe", ChannelKind::Music)
                .expect("fallback sink");
        assert_eq!(fallback.id, "wl-aux1");

        // When all virtual app sinks are used, never returns Focusrite default or Wave Link Stream.
        let all_used: Vec<String> = ["wl-music", "wl-voice", "wl-browser", "wl-game", "wl-aux1"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(
            pick_virtual_sink_for_app(&devices, &all_used, "Spotify.exe", ChannelKind::Music)
                .is_none()
        );
    }

    #[test]
    fn pick_virtual_sink_prefers_audlink_vad_and_exact_app_names() {
        let devices = vec![
            dev(
                "wl-music",
                "Wave Link Music (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "audlink-music",
                "AudLink Music",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "elgato-discord",
                "Discord (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
        ];
        // Prefers AudLink VAD for Music.
        assert_eq!(
            pick_virtual_sink_for_app(&devices, &[], "Spotify.exe", ChannelKind::Music)
                .unwrap()
                .id,
            "audlink-music"
        );
        // Matches exact app-named Elgato endpoint when present on host.
        assert_eq!(
            pick_virtual_sink_for_app(&devices, &[], "Discord.exe", ChannelKind::VoiceChat)
                .unwrap()
                .id,
            "elgato-discord"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_policy_query_preserves_caller_sta_apartment() {
        use crate::audio::WasapiAudioBackend;
        use crate::domain::ports::AudioBackend;

        let handle = std::thread::Builder::new()
            .name("audlink-policy-sta-check".to_owned())
            .spawn(|| {
                let pid = std::process::id();
                let devices = WasapiAudioBackend::new().list_devices().unwrap_or_default();
                let res = get_app_output_endpoint(pid);
                assert!(
                    res.is_ok(),
                    "AudioPolicyConfig GetPersistedDefaultAudioEndpoint failed: {res:?}"
                );
                // If a non-default virtual sink is present, verify live Set -> Get -> Reset roundtrip.
                if let Some(sink) =
                    pick_virtual_sink_for_app(&devices, &[], "Spotify.exe", ChannelKind::Music)
                {
                    struct ResetGuard(u32);
                    impl Drop for ResetGuard {
                        fn drop(&mut self) {
                            let _ = reset_app_output_endpoint(self.0);
                        }
                    }
                    let _guard = ResetGuard(pid);
                    set_app_output_endpoint(pid, &sink.id)
                        .expect("SetPersistedDefaultAudioEndpoint");
                    let got = get_app_output_endpoint(pid)
                        .expect("GetPersistedDefaultAudioEndpoint after set");
                    assert!(
                        got.as_deref().is_some_and(|s| s.contains(&sink.id)),
                        "expected persisted endpoint containing {}, got {got:?}",
                        sink.id
                    );
                    reset_app_output_endpoint(pid).expect("reset SetPersistedDefaultAudioEndpoint");
                    let after = get_app_output_endpoint(pid)
                        .expect("GetPersistedDefaultAudioEndpoint after reset");
                    assert_eq!(after, None, "reset must clear persisted endpoint");
                }
                let hr = wasapi::initialize_sta();
                assert!(
                    hr.is_ok(),
                    "AudioPolicyConfig poisoned caller COM apartment: {hr:?}"
                );
            })
            .expect("spawn sta check");
        handle.join().expect("sta check panicked");
    }
}
