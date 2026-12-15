//! Wave Link-style automatic per-app audio endpoint routing & virtual sink isolation.
//!
//! On Windows 10/11, routes a running process's default render endpoint (`eConsole` +
//! `eCommunications`) via the WinRT `Windows.Media.Internal.AudioPolicyConfig` factory
//! (`IAudioPolicyConfigFactory`), always executed on a dedicated MTA helper thread so
//! the GPUI STA UI thread's COM apartment is never modified.

use crate::domain::models::{AudioDeviceInfo, AudioDirection, ChannelKind};
use crate::error::{AudioristError, Result};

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

/// Recognized WHQL-signed virtual audio sink providers auto-detected on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VirtualSinkProvider {
    AudioristVad,
    ElgatoWaveLink,
    VbCable,
    Voicemeeter,
    VirtualAudioCable,
    SteelSeriesSonar,
}

impl VirtualSinkProvider {
    pub const ALL: [Self; 6] = [
        Self::AudioristVad,
        Self::ElgatoWaveLink,
        Self::VbCable,
        Self::Voicemeeter,
        Self::VirtualAudioCable,
        Self::SteelSeriesSonar,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::AudioristVad => "Audiorist VAD",
            Self::ElgatoWaveLink => "Elgato Virtual Audio",
            Self::VbCable => "VB-Cable",
            Self::Voicemeeter => "Voicemeeter",
            Self::VirtualAudioCable => "Virtual Audio Cable",
            Self::SteelSeriesSonar => "SteelSeries Sonar",
        }
    }
}

/// Summary of auto-detected virtual audio sinks for per-app isolation and Discord/OBS routing.
#[derive(Debug, Clone, Default)]
pub struct VirtualSinkSummary {
    /// Virtual render sinks available for automatic per-app isolation (`AudioPolicyConfig`).
    pub available_sinks: Vec<(AudioDeviceInfo, VirtualSinkProvider)>,
    /// Best virtual output sink to route `Stream Mix (B1)` into so Discord/OBS can capture
    /// the matching virtual microphone input.
    pub recommended_discord_output: Option<(AudioDeviceInfo, VirtualSinkProvider)>,
    /// Best virtual sink to make Windows Default Playback so `System` endpoint loopback
    /// hears only un-isolated apps (may already be the default).
    pub recommended_system_output: Option<(AudioDeviceInfo, VirtualSinkProvider)>,
}

impl VirtualSinkSummary {
    /// Exact human-readable device name to select inside Discord/OBS (`Input Device`)
    /// corresponding to `recommended_discord_output`.
    pub fn discord_capture_hint(&self) -> Option<String> {
        let (dev, provider) = self.recommended_discord_output.as_ref()?;
        Some(match provider {
            VirtualSinkProvider::VbCable => replace_input_with_output(&dev.name)
                .unwrap_or_else(|| "CABLE Output (VB-Audio Virtual Cable)".to_owned()),
            VirtualSinkProvider::Voicemeeter => {
                replace_input_with_output(&dev.name).unwrap_or_else(|| dev.name.clone())
            }
            VirtualSinkProvider::AudioristVad
            | VirtualSinkProvider::ElgatoWaveLink
            | VirtualSinkProvider::VirtualAudioCable
            | VirtualSinkProvider::SteelSeriesSonar => dev.name.clone(),
        })
    }

    /// Per-provider sink counts in canonical display order for UI summary pills.
    pub fn provider_counts(&self) -> Vec<(VirtualSinkProvider, usize)> {
        VirtualSinkProvider::ALL
            .into_iter()
            .filter_map(|provider| {
                let mut count = self
                    .available_sinks
                    .iter()
                    .filter(|(_, p)| *p == provider)
                    .count();
                if count == 0
                    && self
                        .recommended_discord_output
                        .as_ref()
                        .is_some_and(|(_, p)| *p == provider)
                {
                    count = 1;
                }
                (count > 0).then_some((provider, count))
            })
            .collect()
    }
}

fn is_voicemeeter_name(lower: &str) -> bool {
    if !lower.contains("voicemeeter") {
        return false;
    }
    const KEYWORDS: &[&str] = &[
        "voicemeeter input",
        "voicemeeter aux input",
        "voicemeeter vaio",
        "voicemeeter aux",
        "voicemeeter output",
        "voicemeeter out a1",
        "voicemeeter out a2",
        "voicemeeter out a3",
        "voicemeeter out a4",
        "voicemeeter out a5",
        "voicemeeter out b1",
        "voicemeeter out b2",
        "voicemeeter out b3",
        "voicemeeter in 1",
        "voicemeeter in 2",
        "voicemeeter in 3",
        "voicemeeter in 4",
        "voicemeeter in 5",
        "voicemeeter in 6",
        "voicemeeter in 7",
        "voicemeeter in 8",
    ];
    KEYWORDS.iter().any(|kw| lower.contains(kw))
}

fn is_voicemeeter_output_side(lower: &str) -> bool {
    let has_out_word = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == "out" || tok == "output");
    has_out_word
        || [
            "out a1", "out a2", "out a3", "out a4", "out a5", "out b1", "out b2", "out b3",
            "outa1", "outa2", "outa3", "outa4", "outa5", "outb1", "outb2", "outb3",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
}

/// Classifies a device friendly name into a known WHQL-signed virtual audio sink provider,
/// or `None` for physical DACs, headphones, speakers, and microphones.
pub fn classify_virtual_sink_name(name: &str) -> Option<VirtualSinkProvider> {
    let lower = name.to_ascii_lowercase();
    if lower.contains("audiorist") {
        return Some(VirtualSinkProvider::AudioristVad);
    }
    if elgato::is_elgato_virtual(name) {
        return Some(VirtualSinkProvider::ElgatoWaveLink);
    }
    if is_voicemeeter_name(&lower) {
        return Some(VirtualSinkProvider::Voicemeeter);
    }
    if [
        "vb-audio virtual cable",
        "vb-audio cable",
        "cable input",
        "cable in 16ch",
        "cable in 16",
        "cable-a input",
        "cable-b input",
        "cable-c input",
        "cable-d input",
        "hi-fi cable",
        "cable output",
        "cable-a output",
        "cable-b output",
        "cable-c output",
        "cable-d output",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
    {
        return Some(VirtualSinkProvider::VbCable);
    }
    if lower.contains("virtual audio cable") {
        return Some(VirtualSinkProvider::VirtualAudioCable);
    }
    if lower.contains("steelseries sonar") {
        return Some(VirtualSinkProvider::SteelSeriesSonar);
    }
    None
}

/// Classifies a WASAPI endpoint into a known WHQL-signed virtual audio sink provider,
/// or `None` for physical DACs, headphones, speakers, and microphones.
pub fn classify_virtual_sink(device: &AudioDeviceInfo) -> Option<VirtualSinkProvider> {
    if device.is_elgato_virtual {
        return Some(VirtualSinkProvider::ElgatoWaveLink);
    }
    classify_virtual_sink_name(&device.name)
}

/// True when `device` is a virtual audio endpoint (cable / virtual sink) rather than physical hardware.
pub fn is_virtual_endpoint(device: &AudioDeviceInfo) -> bool {
    classify_virtual_sink(device).is_some()
}

/// Returns the 1-based Voicemeeter virtual input lane (`1` = VAIO / `VoiceMeeter Input`,
/// `2` = VAIO Aux / `VoiceMeeter Aux Input`, `3` = VAIO3, `4..=8` = VAIO4..VAIO8), or `None`
/// for Voicemeeter output-side (`Output`, `Out A1..A5`, `Out B1..B3`), mic, or non-Voicemeeter devices.
pub fn voicemeeter_vaio_slot(device_name: &str) -> Option<u8> {
    if classify_virtual_sink_name(device_name) != Some(VirtualSinkProvider::Voicemeeter) {
        return None;
    }
    let lower = device_name.to_ascii_lowercase();
    if is_voicemeeter_output_side(&lower) {
        return None;
    }
    let tokens: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens
        .iter()
        .any(|&t| matches!(t, "mic" | "microphone" | "headphones"))
    {
        return None;
    }

    let parse_lane = |s: &str| -> Option<std::result::Result<u8, ()>> {
        if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(match s.parse::<u8>() {
            Ok(n @ 1..=8) => Ok(n),
            _ => Err(()),
        })
    };

    let mut saw_invalid_numbered = false;
    for (idx, &tok) in tokens.iter().enumerate() {
        if let Some(rest) = tok.strip_prefix("vaio") {
            if let Some(res) = parse_lane(rest) {
                match res {
                    Ok(n) => return Some(n),
                    Err(()) => saw_invalid_numbered = true,
                }
            }
        }
        if tok == "vaio" {
            if let Some(next) = tokens.get(idx + 1) {
                if let Some(res) = parse_lane(next) {
                    match res {
                        Ok(n) => return Some(n),
                        Err(()) => saw_invalid_numbered = true,
                    }
                }
            }
        }
        if tok == "in" && idx > 0 && tokens[idx - 1] == "voicemeeter" {
            if let Some(next) = tokens.get(idx + 1) {
                if let Some(res) = parse_lane(next) {
                    match res {
                        Ok(n) => return Some(n),
                        Err(()) => saw_invalid_numbered = true,
                    }
                }
            }
        }
    }
    if saw_invalid_numbered {
        return None;
    }
    if tokens.contains(&"aux") {
        return Some(2);
    }
    if tokens.contains(&"vaio") || lower.contains("voicemeeter input") {
        return Some(1);
    }
    None
}

/// Deterministically matches a Voicemeeter virtual render sink by VAIO slot (`1..=8`),
/// excluding capture and output-side (`Output` / `Out A1..A5` / `Out B1..B3`) endpoints.
pub fn match_voicemeeter_vaio_sink(
    devices: &[AudioDeviceInfo],
    slot: u8,
) -> Option<AudioDeviceInfo> {
    if !(1..=8).contains(&slot) {
        return None;
    }
    devices
        .iter()
        .find(|d| is_virtual_output_sink(d) && voicemeeter_vaio_slot(&d.name) == Some(slot))
        .cloned()
}

fn replace_input_with_output(name: &str) -> Option<String> {
    // `to_ascii_lowercase` preserves UTF-8 byte offsets 1:1.
    let pos = name.to_ascii_lowercase().find(" input")?;
    let mut out = String::with_capacity(name.len() + 1);
    out.push_str(&name[..pos]);
    out.push_str(" Output");
    out.push_str(&name[pos + " input".len()..]);
    Some(out)
}

/// True when an output device is a virtual app input sink across supported WHQL virtual audio
/// providers, excluding physical speakers, Windows default playback, and output mix/mic endpoints.
fn is_virtual_app_sink(device: &AudioDeviceInfo) -> bool {
    !device.is_default && is_virtual_output_sink(device)
}

/// Virtual render sink that is not an output mix, mic, or headphone endpoint (may be default).
fn is_virtual_output_sink(device: &AudioDeviceInfo) -> bool {
    if device.direction != AudioDirection::Output {
        return false;
    }
    let Some(provider) = classify_virtual_sink(device) else {
        return false;
    };
    let lower = device.name.to_ascii_lowercase();
    if provider == VirtualSinkProvider::Voicemeeter && is_voicemeeter_output_side(&lower) {
        return false;
    }
    if inferred_sink_kind(&lower, provider) == Some(ChannelKind::Mic) {
        return false;
    }
    // Never steal output mixes or microphone endpoints (including "Mic (Elgato Virtual Audio)")
    // as per-app isolation sinks.
    let excluded = [
        "wave link stream",
        "wave link monitor",
        "audiorist stream",
        "audiorist mic",
        "sonar - stream",
        "stream mix",
        "monitor mix",
        "record mix",
        "personal mix",
        "chat mix",
        "aux mix",
        "microphone",
        "wave mic",
        "xlr mic",
        "micfx",
        "headphones",
        "cable output",
    ];
    let has_mic_word = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|tok| tok == "mic");
    !has_mic_word && !excluded.iter().any(|bad| lower.contains(bad))
}

fn inferred_sink_kind(lower: &str, provider: VirtualSinkProvider) -> Option<ChannelKind> {
    match provider {
        VirtualSinkProvider::ElgatoWaveLink => elgato::suggested_channel_kind(lower),
        VirtualSinkProvider::AudioristVad => {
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
        }
        VirtualSinkProvider::SteelSeriesSonar => {
            if lower.contains("gaming") || lower.contains("game") {
                Some(ChannelKind::Game)
            } else if lower.contains("chat") || lower.contains("voice") {
                Some(ChannelKind::VoiceChat)
            } else if lower.contains("media") || lower.contains("music") {
                Some(ChannelKind::Music)
            } else if lower.contains("aux") {
                Some(ChannelKind::Aux)
            } else {
                None
            }
        }
        VirtualSinkProvider::VbCable
        | VirtualSinkProvider::Voicemeeter
        | VirtualSinkProvider::VirtualAudioCable => None,
    }
}

fn score_virtual_sink(device: &AudioDeviceInfo, app_stem: &str, desired_kind: ChannelKind) -> u32 {
    let Some(provider) = classify_virtual_sink(device) else {
        return 0;
    };
    let lower = device.name.to_ascii_lowercase();
    let is_audiorist = provider == VirtualSinkProvider::AudioristVad;
    let device_kind = inferred_sink_kind(&lower, provider);

    // Highest priority: virtual endpoint named specifically for this app (e.g. "Spotify", "Discord").
    if app_stem.len() >= 3 && lower.contains(app_stem) {
        return if is_audiorist { 110 } else { 100 };
    }
    // Next: kind-matched virtual sink, preferring Audiorist VAD > Elgato Wave Link > SteelSeries Sonar.
    if device_kind == Some(desired_kind) && desired_kind != ChannelKind::Custom {
        return match provider {
            VirtualSinkProvider::AudioristVad => 90,
            VirtualSinkProvider::ElgatoWaveLink => 80,
            _ => 75,
        };
    }
    // Dedicated `System` sinks (any provider) are the last resort for other apps.
    if device_kind == Some(ChannelKind::System) {
        return 10;
    }
    // Next: any free Audiorist VAD endpoint.
    if is_audiorist {
        return 60;
    }
    // Next: generic Aux virtual sinks before generic cables or repurposing another role's named sink.
    if device_kind == Some(ChannelKind::Aux) {
        return 40;
    }
    match provider {
        VirtualSinkProvider::VbCable => 35,
        VirtualSinkProvider::VirtualAudioCable => 32,
        VirtualSinkProvider::Voicemeeter => match voicemeeter_vaio_slot(&device.name) {
            Some(2) => 31,     // VAIO Aux: preferred per-app isolation lane
            Some(3) => 30,     // VAIO3 (Potato)
            Some(4..=8) => 29, // VAIO4..VAIO8 (Potato extension)
            Some(1) => 18,     // Keep primary System VAIO free while Aux/VAIO3..8 exist
            _ => 27,
        },
        _ => 25,
    }
}

/// Scores a virtual sink as Windows Default Playback for System Audio isolation; `None` for
/// mics, output mixes, and voice/game sinks that must stay isolated from System.
fn score_system_output(
    device: &AudioDeviceInfo,
    provider: VirtualSinkProvider,
    discord_output_id: Option<&str>,
) -> Option<u32> {
    if !is_virtual_output_sink(device) {
        return None;
    }
    let lower = device.name.to_ascii_lowercase();
    let never = [
        "mic",
        "stream mix",
        "monitor mix",
        "cable output",
        "headphones",
    ];
    if never.iter().any(|bad| lower.contains(bad)) {
        return None;
    }
    let kind = inferred_sink_kind(&lower, provider);
    Some(match provider {
        VirtualSinkProvider::AudioristVad if kind == Some(ChannelKind::System) => 110,
        VirtualSinkProvider::ElgatoWaveLink if kind == Some(ChannelKind::System) => 100,
        VirtualSinkProvider::Voicemeeter => match voicemeeter_vaio_slot(&device.name) {
            Some(1) => 85,
            Some(2..=8) => 70,
            _ => return None,
        },
        VirtualSinkProvider::VbCable
            if lower.contains("cable input") || lower.contains("vb-audio virtual cable") =>
        {
            // A cable carrying the processed MicFX must lose to any dedicated System sink.
            if discord_output_id == Some(device.id.as_str()) {
                30
            } else {
                60
            }
        }
        VirtualSinkProvider::AudioristVad
        | VirtualSinkProvider::ElgatoWaveLink
        | VirtualSinkProvider::VirtualAudioCable
        | VirtualSinkProvider::SteelSeriesSonar => {
            let role = ["discord", "voice", "chat", "game", "valorant"];
            if role.iter().any(|k| lower.contains(k))
                || matches!(
                    kind,
                    Some(ChannelKind::VoiceChat | ChannelKind::Game | ChannelKind::Mic)
                )
            {
                return None;
            }
            // Generic/Aux sinks beat ones named for another app or role (Music, Spotify...).
            if matches!(kind, None | Some(ChannelKind::Aux)) {
                40
            } else {
                20
            }
        }
        VirtualSinkProvider::VbCable => return None,
    })
}

fn score_discord_output(device: &AudioDeviceInfo, provider: VirtualSinkProvider) -> Option<u32> {
    if device.direction != AudioDirection::Output {
        return None;
    }
    let lower = device.name.to_ascii_lowercase();
    let is_audiorist_mic =
        provider == VirtualSinkProvider::AudioristVad && lower.contains("audiorist mic");
    let excluded = [
        "wave link monitor",
        "monitor mix",
        "headphones",
        "cable output",
        "wave mic",
        "xlr mic",
    ];
    if excluded.iter().any(|bad| lower.contains(bad))
        || (!is_audiorist_mic && lower.contains("microphone"))
    {
        return None;
    }
    let base: u32 = match provider {
        VirtualSinkProvider::AudioristVad => {
            if is_audiorist_mic
                || lower.contains("audiorist stream")
                || lower.contains("stream mix")
            {
                100
            } else {
                65
            }
        }
        VirtualSinkProvider::VbCable => {
            if lower.contains("cable input") || lower.contains("vb-audio virtual cable") {
                95
            } else {
                90
            }
        }
        VirtualSinkProvider::Voicemeeter => match voicemeeter_vaio_slot(&device.name) {
            Some(1) => 75,
            Some(2..=8) => 72,
            _ => return None,
        },
        VirtualSinkProvider::VirtualAudioCable => 70,
        // One-way proprietary sinks work for per-app WASAPI loopback isolation, but do not loop
        // Render -> Capture for Discord/OBS without their companion app running.
        VirtualSinkProvider::ElgatoWaveLink | VirtualSinkProvider::SteelSeriesSonar => {
            return None;
        }
    };
    Some(if device.is_default {
        base.saturating_sub(20)
    } else {
        base
    })
}

/// Detects all available per-app isolation virtual sinks and the best virtual output sink
/// for routing `Stream Mix (B1)` into Discord or OBS.
pub fn detect_virtual_sink_summary(devices: &[AudioDeviceInfo]) -> VirtualSinkSummary {
    let available_sinks = devices
        .iter()
        .filter(|d| is_virtual_app_sink(d))
        .filter_map(|d| classify_virtual_sink(d).map(|p| (d.clone(), p)))
        .collect();

    let recommended_discord_output = devices
        .iter()
        .enumerate()
        .filter_map(|(idx, d)| {
            let provider = classify_virtual_sink(d)?;
            let score = score_discord_output(d, provider)?;
            Some((idx, score, d, provider))
        })
        .max_by(|(idx_a, sa, _, _), (idx_b, sb, _, _)| sa.cmp(sb).then_with(|| idx_b.cmp(idx_a)))
        .map(|(_, _, d, p)| (d.clone(), p));

    let discord_id = recommended_discord_output
        .as_ref()
        .map(|(d, _)| d.id.as_str());
    let recommended_system_output = devices
        .iter()
        .enumerate()
        .filter_map(|(idx, d)| {
            let provider = classify_virtual_sink(d)?;
            let score = score_system_output(d, provider, discord_id)?;
            Some((idx, score, d, provider))
        })
        .max_by(|(idx_a, sa, _, _), (idx_b, sb, _, _)| sa.cmp(sb).then_with(|| idx_b.cmp(idx_a)))
        .map(|(_, _, d, p)| (d.clone(), p));

    VirtualSinkSummary {
        available_sinks,
        recommended_discord_output,
        recommended_system_output,
    }
}

/// Selects the best unused virtual playback endpoint for isolating `app_name` (`channel_kind`).
///
/// Prefers Audiorist VAD endpoints and Elgato Wave Link virtual inputs matching the app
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

/// Selects the best virtual playback endpoint for isolating `app_name` (`channel_kind`):
///
/// 1. First picks the highest-scoring **unused** virtual app sink (excluding both `blocked_device_ids`
///    and `app_used_device_ids`) so apps stay on dedicated sinks whenever free lanes exist.
/// 2. If every virtual app sink is already occupied by another isolated app, falls back to sharing
///    one of those app quarantine sinks (still strictly excluding `blocked_device_ids`: Windows
///    default, all output mixes `A1`–`B2` / `MicFX`, and any `LoopbackDevice` channel). Because
///    Audiorist captures app channels via strict per-process `PROCESS_LOOPBACK`, sharing a silent
///    quarantine sink keeps unlimited apps off `System` with zero cross-bleed.
pub fn pick_virtual_sink_for_app_with_fallback(
    devices: &[AudioDeviceInfo],
    blocked_device_ids: &[String],
    app_used_device_ids: &[String],
    app_name: &str,
    channel_kind: ChannelKind,
) -> Option<AudioDeviceInfo> {
    let mut all_used = Vec::with_capacity(blocked_device_ids.len() + app_used_device_ids.len());
    all_used.extend_from_slice(blocked_device_ids);
    all_used.extend_from_slice(app_used_device_ids);
    if let Some(dedicated) = pick_virtual_sink_for_app(devices, &all_used, app_name, channel_kind) {
        return Some(dedicated);
    }
    pick_virtual_sink_for_app(devices, blocked_device_ids, app_name, channel_kind)
}

/// Persists `device_id` as the default render endpoint (`eConsole`, `eMultimedia`, `eCommunications`)
/// for process `pid`. Runs on an isolated COM MTA worker thread.
pub fn set_app_output_endpoint(pid: u32, device_id: &str) -> Result<()> {
    if pid == 0 {
        return Err(AudioristError::validation(
            "pid",
            "must not be the idle process",
        ));
    }
    let formatted = format_policy_device_id(device_id);
    if formatted.is_empty() {
        return Err(AudioristError::validation("device_id", "must not be empty"));
    }
    apply_app_output_endpoint(pid, formatted)
}

/// Persists `device_id` for every valid PID in an app's process tree (e.g. parent + child audio
/// engine like `spotifast.exe` + `soloist.exe`) using a single COM MTA factory activation.
pub fn set_app_tree_output_endpoint(pids: &[u32], device_id: &str) -> Result<usize> {
    let mut clean: Vec<u32> = Vec::with_capacity(pids.len());
    for &p in pids {
        if p != 0 && !clean.contains(&p) {
            clean.push(p);
        }
    }
    if clean.is_empty() {
        return Err(AudioristError::validation(
            "pid",
            "must include at least one non-zero process id",
        ));
    }
    let formatted = format_policy_device_id(device_id);
    if formatted.is_empty() {
        return Err(AudioristError::validation("device_id", "must not be empty"));
    }
    apply_app_tree_output_endpoint(clean, formatted)
}

/// Clears the persisted render endpoint override for process `pid`, returning it to
/// Windows' default playback device. Runs on an isolated COM MTA worker thread.
pub fn reset_app_output_endpoint(pid: u32) -> Result<()> {
    if pid == 0 {
        return Err(AudioristError::validation(
            "pid",
            "must not be the idle process",
        ));
    }
    apply_app_output_endpoint(pid, String::new())
}

/// Clears persisted render endpoint overrides for every valid PID in an app's process tree.
pub fn reset_app_tree_output_endpoint(pids: &[u32]) -> Result<()> {
    let mut clean: Vec<u32> = Vec::with_capacity(pids.len());
    for &p in pids {
        if p != 0 && !clean.contains(&p) {
            clean.push(p);
        }
    }
    if clean.is_empty() {
        return Ok(());
    }
    let _ = apply_app_tree_output_endpoint(clean, String::new())?;
    Ok(())
}

#[cfg(not(windows))]
fn apply_app_output_endpoint(_pid: u32, _policy_device_id: String) -> Result<()> {
    Err(AudioristError::AudioBackend(
        "per-app audio endpoint routing is only supported on Windows".to_owned(),
    ))
}

#[cfg(not(windows))]
fn apply_app_tree_output_endpoint(_pids: Vec<u32>, _policy_device_id: String) -> Result<usize> {
    Err(AudioristError::AudioBackend(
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
        None => Err(AudioristError::AudioBackend(
            "failed to run AudioPolicyConfig on MTA helper thread".to_owned(),
        )),
    }
}

#[cfg(windows)]
fn apply_app_tree_output_endpoint(pids: Vec<u32>, policy_device_id: String) -> Result<usize> {
    let outcome = super::wasapi_backend::run_in_mta_thread(move || {
        win_policy::set_persisted_render_endpoints(&pids, &policy_device_id)
    });
    match outcome {
        Some(res) => res,
        None => Err(AudioristError::AudioBackend(
            "failed to run AudioPolicyConfig on MTA helper thread".to_owned(),
        )),
    }
}

/// Makes `device_id` (raw MMDevice endpoint id) the Windows default playback device for
/// every role. Explicit user action only; runs on an isolated COM MTA worker thread.
pub fn set_default_playback_endpoint(device_id: &str) -> Result<()> {
    let id = device_id.trim();
    if id.is_empty() {
        return Err(AudioristError::validation("device_id", "must not be empty"));
    }
    apply_default_playback_endpoint(id.to_owned())
}

#[cfg(not(windows))]
fn apply_default_playback_endpoint(_device_id: String) -> Result<()> {
    Err(AudioristError::AudioBackend(
        "switching the default playback device is only supported on Windows".to_owned(),
    ))
}

#[cfg(windows)]
fn apply_default_playback_endpoint(device_id: String) -> Result<()> {
    super::wasapi_backend::run_in_mta_thread(move || {
        win_policy::set_default_render_endpoint(&device_id)
    })
    .unwrap_or_else(|| {
        Err(AudioristError::AudioBackend(
            "failed to run IPolicyConfig on MTA helper thread".to_owned(),
        ))
    })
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
        None => Err(AudioristError::AudioBackend(
            "failed to query AudioPolicyConfig on MTA helper thread".to_owned(),
        )),
    }
}

#[cfg(windows)]
mod win_policy {
    use std::ffi::c_void;

    use windows::core::{IUnknown, Interface, GUID, HRESULT, HSTRING};
    use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

    use crate::error::{AudioristError, Result};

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
            Err(AudioristError::AudioBackend(format!(
                "Windows.Media.Internal.AudioPolicyConfig unavailable (HRESULT 0x{:08X})",
                last_hr.0 as u32
            )))
        }
    }

    pub(super) fn set_persisted_render_endpoint(pid: u32, policy_device_id: &str) -> Result<()> {
        let _ = set_persisted_render_endpoints(&[pid], policy_device_id)?;
        Ok(())
    }

    pub(super) fn set_persisted_render_endpoints(
        pids: &[u32],
        policy_device_id: &str,
    ) -> Result<usize> {
        let (factory, set_slot, _) = activate_policy_factory()?;
        let device_hstr = if policy_device_id.is_empty() {
            HSTRING::new()
        } else {
            HSTRING::from(policy_device_id)
        };
        let mut applied = 0usize;
        let mut first_err: Option<AudioristError> = None;
        // SAFETY: `factory` is a valid COM object implementing the matched
        // `IAudioPolicyConfigFactory` variant whose vtable `set_slot` is
        // `SetPersistedDefaultAudioEndpoint(u32, EDataFlow, ERole, HSTRING)`.
        // `device_hstr` stays alive across every call.
        unsafe {
            let this = factory.as_raw();
            let vtbl = *(this as *const *const *const c_void);
            let set_fn: SetPersistedFn = std::mem::transmute(*vtbl.add(set_slot));
            let raw_hstr: *mut c_void = std::mem::transmute_copy(&device_hstr);
            for &pid in pids {
                let mut pid_ok = true;
                for role in [E_CONSOLE, E_MULTIMEDIA, E_COMMUNICATIONS] {
                    let hr = set_fn(this, pid, E_RENDER, role, raw_hstr);
                    if hr.is_err() {
                        pid_ok = false;
                        if first_err.is_none() {
                            first_err = Some(AudioristError::AudioBackend(format!(
                                "SetPersistedDefaultAudioEndpoint failed for pid {pid} role {role} (HRESULT 0x{:08X})",
                                hr.0 as u32
                            )));
                        }
                        break;
                    }
                }
                if pid_ok {
                    applied += 1;
                }
            }
        }
        if applied > 0 {
            Ok(applied)
        } else {
            Err(first_err.unwrap_or_else(|| {
                AudioristError::AudioBackend("no target process ids provided".to_owned())
            }))
        }
    }

    /// Undocumented `PolicyConfigClient` coclass (used by Windows' own Sound control panel).
    const CLSID_POLICY_CONFIG_CLIENT: GUID =
        GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    /// `IPolicyConfig` (Win7+): `IUnknown` 0..2, `GetMixFormat` 3, `GetDeviceFormat` 4,
    /// `ResetDeviceFormat` 5, `SetDeviceFormat` 6, `Get/SetProcessingPeriod` 7..8,
    /// `Get/SetShareMode` 9..10, `Get/SetPropertyValue` 11..12, `SetDefaultEndpoint` 13.
    const IID_POLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);
    /// `IPolicyConfigVista`: same table without `ResetDeviceFormat` -> `SetDefaultEndpoint` 12.
    const IID_POLICY_CONFIG_VISTA: GUID = GUID::from_u128(0x568b9108_44bf_40b4_9006_86afe5b5a620);
    const DEFAULT_ENDPOINT_VARIANTS: [(GUID, usize); 2] =
        [(IID_POLICY_CONFIG, 13), (IID_POLICY_CONFIG_VISTA, 12)];

    type SetDefaultEndpointFn =
        unsafe extern "system" fn(this: *mut c_void, device_id: *const u16, role: i32) -> HRESULT;

    /// Sets the Windows default render endpoint for `eConsole`, `eMultimedia` and
    /// `eCommunications`. Must run on an MTA worker (`run_in_mta_thread`).
    pub(super) fn set_default_render_endpoint(device_id: &str) -> Result<()> {
        use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

        // SAFETY: called on a dedicated MTA worker thread that already initialized COM.
        let client: IUnknown =
            unsafe { CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL) }.map_err(
                |e| AudioristError::AudioBackend(format!("PolicyConfigClient unavailable: {e}")),
            )?;
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        let mut last_hr = HRESULT(0);
        for (iid, slot) in DEFAULT_ENDPOINT_VARIANTS {
            let mut raw: *mut c_void = std::ptr::null_mut();
            // SAFETY: `raw` is a valid out-pointer; on success it holds an owned reference.
            let hr = unsafe { client.query(&iid, &mut raw) };
            if hr.is_err() || raw.is_null() {
                last_hr = hr;
                continue;
            }
            // SAFETY: `raw` implements the matched `IPolicyConfig` variant whose vtable `slot`
            // is `SetDefaultEndpoint(PCWSTR, ERole)`; `policy` releases it on drop and `wide`
            // (NUL-terminated) outlives every call.
            unsafe {
                let policy = IUnknown::from_raw(raw);
                let this = policy.as_raw();
                let vtbl = *(this as *const *const *const c_void);
                let set_fn: SetDefaultEndpointFn = std::mem::transmute(*vtbl.add(slot));
                for role in [E_CONSOLE, E_MULTIMEDIA, E_COMMUNICATIONS] {
                    let hr = set_fn(this, wide.as_ptr(), role);
                    if hr.is_err() {
                        return Err(AudioristError::AudioBackend(format!(
                            "SetDefaultEndpoint failed for role {role} (HRESULT 0x{:08X})",
                            hr.0 as u32
                        )));
                    }
                }
            }
            return Ok(());
        }
        Err(AudioristError::AudioBackend(format!(
            "IPolicyConfig unavailable (HRESULT 0x{:08X})",
            last_hr.0 as u32
        )))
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
                return Err(AudioristError::AudioBackend(format!(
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

        // With quarantine fallback: prefers dedicated unused sinks first, shares an existing app
        // sink when all dedicated sinks are taken, and NEVER steals blocked output mixes/default.
        let blocked = vec!["focusrite".to_owned(), "wl-stream".to_owned()];
        let shared = pick_virtual_sink_for_app_with_fallback(
            &devices,
            &blocked,
            &all_used,
            "steam.exe",
            ChannelKind::Game,
        )
        .expect("shares existing app quarantine sink");
        assert_eq!(shared.id, "wl-game");
        assert!(pick_virtual_sink_for_app_with_fallback(
            &devices,
            &all_used,
            &[],
            "steam.exe",
            ChannelKind::Game,
        )
        .is_none());
    }

    #[test]
    fn pick_virtual_sink_prefers_audiorist_vad_and_exact_app_names() {
        let devices = vec![
            dev(
                "wl-music",
                "Wave Link Music (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "audiorist-music",
                "Audiorist Music",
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
        // Prefers Audiorist VAD for Music.
        assert_eq!(
            pick_virtual_sink_for_app(&devices, &[], "Spotify.exe", ChannelKind::Music)
                .unwrap()
                .id,
            "audiorist-music"
        );
        // Matches exact app-named Elgato endpoint when present on host.
        assert_eq!(
            pick_virtual_sink_for_app(&devices, &[], "Discord.exe", ChannelKind::VoiceChat)
                .unwrap()
                .id,
            "elgato-discord"
        );
    }

    #[test]
    fn classifies_all_supported_virtual_sink_providers() {
        let cases = [
            (
                "Audiorist Music",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::AudioristVad),
            ),
            (
                "Wave Link Stream (Elgato Virtual Audio)",
                AudioDirection::Output,
                true,
                Some(VirtualSinkProvider::ElgatoWaveLink),
            ),
            (
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::VbCable),
            ),
            (
                "CABLE-A Input (VB-Audio Cable A)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::VbCable),
            ),
            (
                "CABLE-D Input (VB-Audio Cable D)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::VbCable),
            ),
            (
                "Hi-Fi Cable Input (VB-Audio Hi-Fi Cable)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::VbCable),
            ),
            (
                "CABLE Output (VB-Audio Virtual Cable)",
                AudioDirection::Input,
                false,
                Some(VirtualSinkProvider::VbCable),
            ),
            (
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::Voicemeeter),
            ),
            (
                "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::Voicemeeter),
            ),
            (
                "Line 1 (Virtual Audio Cable)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::VirtualAudioCable),
            ),
            (
                "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                Some(VirtualSinkProvider::SteelSeriesSonar),
            ),
            (
                "Speakers (Focusrite USB Audio)",
                AudioDirection::Output,
                false,
                None,
            ),
            (
                "Analogue 1 + 2 (Focusrite USB Audio)",
                AudioDirection::Input,
                false,
                None,
            ),
        ];

        for (name, dir, is_elgato, expected) in cases {
            let d = dev(name, name, dir, false, is_elgato);
            assert_eq!(classify_virtual_sink(&d), expected, "device: {name}");
        }
    }

    #[test]
    fn pick_virtual_sink_supports_vbcable_voicemeeter_vac_and_sonar() {
        let vb_devices = vec![
            dev(
                "default-hp",
                "Headphones (Focusrite USB Audio)",
                AudioDirection::Output,
                true,
                false,
            ),
            dev(
                "vb-main",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vb-a",
                "CABLE-A Input (VB-Audio Cable A)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vb-cap",
                "CABLE Output (VB-Audio Virtual Cable)",
                AudioDirection::Input,
                false,
                false,
            ),
        ];

        let first = pick_virtual_sink_for_app(&vb_devices, &[], "Spotify.exe", ChannelKind::Music)
            .expect("vb-cable main");
        assert_eq!(first.id, "vb-main");
        let second = pick_virtual_sink_for_app(
            &vb_devices,
            &["vb-main".to_owned()],
            "Discord.exe",
            ChannelKind::VoiceChat,
        )
        .expect("vb-cable A");
        assert_eq!(second.id, "vb-a");

        // Voicemeeter & VAC sinks.
        let vm_vac = vec![
            dev(
                "vm-in",
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vac-1",
                "Line 1 (Virtual Audio Cable)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        assert_eq!(
            pick_virtual_sink_for_app(&vm_vac, &[], "brave.exe", ChannelKind::Browser)
                .unwrap()
                .id,
            "vac-1"
        );
        assert_eq!(
            pick_virtual_sink_for_app(
                &vm_vac,
                &["vac-1".to_owned()],
                "brave.exe",
                ChannelKind::Browser,
            )
            .unwrap()
            .id,
            "vm-in"
        );

        // SteelSeries Sonar matches roles and excludes Microphone / Stream mixes.
        let sonar = vec![
            dev(
                "sonar-mic",
                "SteelSeries Sonar - Microphone (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "sonar-stream",
                "SteelSeries Sonar - Stream (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "sonar-game",
                "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "sonar-chat",
                "SteelSeries Sonar - Chat (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "sonar-media",
                "SteelSeries Sonar - Media (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        assert_eq!(
            pick_virtual_sink_for_app(&sonar, &[], "Discord.exe", ChannelKind::VoiceChat)
                .unwrap()
                .id,
            "sonar-chat"
        );
        assert_eq!(
            pick_virtual_sink_for_app(&sonar, &[], "Valorant.exe", ChannelKind::Game)
                .unwrap()
                .id,
            "sonar-game"
        );
        assert_eq!(
            pick_virtual_sink_for_app(&sonar, &[], "Spotify.exe", ChannelKind::Music)
                .unwrap()
                .id,
            "sonar-media"
        );
        let sonar_used: Vec<String> = ["sonar-game", "sonar-chat", "sonar-media"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        assert!(
            pick_virtual_sink_for_app(&sonar, &sonar_used, "Spotify.exe", ChannelKind::Music)
                .is_none(),
            "Sonar Microphone and Stream must never be stolen for app isolation"
        );
    }

    #[test]
    fn detect_virtual_sink_summary_and_discord_capture_hints() {
        // 1. VB-Cable installed: recommends CABLE Input -> hint CABLE Output.
        let vb = vec![
            dev(
                "hp",
                "Headphones (Focusrite USB Audio)",
                AudioDirection::Output,
                true,
                false,
            ),
            dev(
                "vb-in",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        let vb_sum = detect_virtual_sink_summary(&vb);
        assert_eq!(vb_sum.available_sinks.len(), 1);
        assert_eq!(
            vb_sum
                .recommended_discord_output
                .as_ref()
                .map(|(d, p)| (d.id.as_str(), *p)),
            Some(("vb-in", VirtualSinkProvider::VbCable))
        );
        assert_eq!(
            vb_sum.discord_capture_hint().as_deref(),
            Some("CABLE Output (VB-Audio Virtual Cable)")
        );
        assert_eq!(
            vb_sum.provider_counts(),
            vec![(VirtualSinkProvider::VbCable, 1)]
        );

        // 2. Elgato Wave Link & SteelSeries Sonar are one-way without their companion app:
        // usable for per-app isolation (`available_sinks`), never recommended for Discord/OBS loopback.
        let elgato = vec![
            dev(
                "wl-music",
                "Wave Link Music (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "wl-stream",
                "Wave Link Stream (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
        ];
        let el_sum = detect_virtual_sink_summary(&elgato);
        assert_eq!(el_sum.available_sinks.len(), 1);
        assert_eq!(el_sum.recommended_discord_output, None);
        assert_eq!(el_sum.discord_capture_hint(), None);

        let sonar_only = vec![
            dev(
                "sonar-game",
                "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "sonar-stream",
                "SteelSeries Sonar - Stream (SteelSeries Sonar Virtual Audio Device)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        let sonar_sum = detect_virtual_sink_summary(&sonar_only);
        assert_eq!(sonar_sum.available_sinks.len(), 1);
        assert_eq!(sonar_sum.recommended_discord_output, None);

        // 3. Voicemeeter installed: recommends VoiceMeeter Input -> VoiceMeeter Output.
        let vm = vec![dev(
            "vm-vaio",
            "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
            AudioDirection::Output,
            false,
            false,
        )];
        let vm_sum = detect_virtual_sink_summary(&vm);
        assert_eq!(
            vm_sum.discord_capture_hint().as_deref(),
            Some("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)")
        );

        // 4. Audiorist VAD beats others when present.
        let audiorist = vec![
            dev(
                "vb-in",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "al-stream",
                "Audiorist Stream Mix",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        let al_sum = detect_virtual_sink_summary(&audiorist);
        assert_eq!(
            al_sum
                .recommended_discord_output
                .as_ref()
                .map(|(d, p)| (d.id.as_str(), *p)),
            Some(("al-stream", VirtualSinkProvider::AudioristVad))
        );
        assert_eq!(
            al_sum.discord_capture_hint().as_deref(),
            Some("Audiorist Stream Mix")
        );

        // 5. Physical-only machine: Zero-Driver mode.
        let physical_only = vec![
            dev(
                "hp",
                "Headphones (Focusrite USB Audio)",
                AudioDirection::Output,
                true,
                false,
            ),
            dev(
                "mic",
                "Analogue 1 + 2 (Focusrite USB Audio)",
                AudioDirection::Input,
                true,
                false,
            ),
        ];
        let none_sum = detect_virtual_sink_summary(&physical_only);
        assert!(none_sum.available_sinks.is_empty());
        assert!(none_sum.recommended_discord_output.is_none());
        assert!(none_sum.discord_capture_hint().is_none());
        assert!(none_sum.provider_counts().is_empty());
    }

    #[test]
    fn recommends_dedicated_system_sink_even_when_already_default() {
        let out = |id: &str, name: &str, is_default: bool, elgato: bool| {
            dev(id, name, AudioDirection::Output, is_default, elgato)
        };
        let id_of = |s: &VirtualSinkSummary| {
            s.recommended_system_output
                .as_ref()
                .map(|(d, p)| (d.id.clone(), *p))
        };
        let elgato = vec![
            out("hp", "Headphones (USB Audio)", true, false),
            out("el-discord", "Discord (Elgato Virtual Audio)", false, true),
            out(
                "el-stream",
                "Wave Link Stream (Elgato Virtual Audio)",
                false,
                true,
            ),
            out("el-music", "Music (Elgato Virtual Audio)", false, true),
            out("el-system", "System (Elgato Virtual Audio)", false, true),
            out(
                "vb-in",
                "CABLE Input (VB-Audio Virtual Cable)",
                false,
                false,
            ),
        ];
        let sum = detect_virtual_sink_summary(&elgato);
        assert_eq!(
            id_of(&sum),
            Some(("el-system".into(), VirtualSinkProvider::ElgatoWaveLink))
        );
        // `provider_counts` stays driven by `available_sinks` + Discord output only.
        assert_eq!(
            sum.provider_counts(),
            vec![
                (VirtualSinkProvider::ElgatoWaveLink, 3),
                (VirtualSinkProvider::VbCable, 1)
            ]
        );

        // Still recognized after the user made it the Windows default.
        let mut already = elgato.clone();
        already[0].is_default = false;
        already[4].is_default = true;
        assert_eq!(
            id_of(&detect_virtual_sink_summary(&already)).map(|(id, _)| id),
            Some("el-system".into())
        );

        // Audiorist VAD System beats Elgato System.
        let mut with_vad = elgato.clone();
        with_vad.push(out("al-system", "Audiorist System", false, false));
        assert_eq!(
            id_of(&detect_virtual_sink_summary(&with_vad)).map(|(id, _)| id),
            Some("al-system".into())
        );
    }

    #[test]
    fn system_sink_fallbacks_rank_voicemeeter_cable_and_never_voice_or_mic() {
        let out = |id: &str, name: &str| dev(id, name, AudioDirection::Output, false, false);
        let id_of = |devices: &[AudioDeviceInfo]| {
            detect_virtual_sink_summary(devices)
                .recommended_system_output
                .map(|(d, _)| d.id)
        };
        let vm = out("vm-in", "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)");
        let vb = out("vb-in", "CABLE Input (VB-Audio Virtual Cable)");
        // Only VB-Cable (also the MicFX cable): penalized but still the only candidate.
        assert_eq!(id_of(std::slice::from_ref(&vb)), Some("vb-in".into()));
        // Voicemeeter (85) beats the MicFX-colliding cable (60 - 30).
        assert_eq!(id_of(&[vb.clone(), vm.clone()]), Some("vm-in".into()));
        // A generic Virtual Audio Cable line (40) beats the MicFX cable (30).
        let vac = out("vac-1", "Line 1 (Virtual Audio Cable)");
        assert_eq!(id_of(&[vb.clone(), vac]), Some("vac-1".into()));

        // Voice/game/mic sinks, output mixes, and physical devices are never recommended.
        let never = vec![
            dev(
                "el-discord",
                "Discord (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "el-game",
                "Wave Link Game (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            out(
                "sonar-gaming",
                "SteelSeries Sonar - Gaming (SteelSeries Sonar Virtual Audio Device)",
            ),
            out("al-mic", "Audiorist Mic"),
            out("al-stream", "Audiorist Stream Mix"),
            out("vb-out", "CABLE Output (VB-Audio Virtual Cable)"),
            out("hp", "Headphones (USB Audio)"),
            dev(
                "el-system-in",
                "Wave Link System",
                AudioDirection::Input,
                false,
                true,
            ),
        ];
        assert_eq!(id_of(&never), None);
    }

    #[test]
    fn system_kind_sinks_score_lowest_for_other_apps() {
        let devices = vec![
            dev(
                "al-system",
                "Audiorist System",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "el-system",
                "System (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "vb-in",
                "CABLE Input (VB-Audio Virtual Cable)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];
        for (app, kind) in [
            ("Discord.exe", ChannelKind::VoiceChat),
            ("chrome.exe", ChannelKind::Browser),
        ] {
            assert_eq!(
                pick_virtual_sink_for_app(&devices, &[], app, kind)
                    .unwrap()
                    .id,
                "vb-in",
                "{app} must not steal a dedicated System sink"
            );
        }
    }

    #[test]
    fn default_playback_switch_rejects_empty_ids_without_touching_the_os() {
        for id in ["", "   "] {
            assert!(matches!(
                set_default_playback_endpoint(id),
                Err(AudioristError::Validation { .. })
            ));
        }
    }

    #[test]
    fn app_isolation_never_steals_virtual_mic_endpoints() {
        let devices = vec![
            dev(
                "elgato-mic",
                "Mic (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
            dev(
                "elgato-sys",
                "System (Elgato Virtual Audio)",
                AudioDirection::Output,
                true,
                true,
            ),
            dev(
                "elgato-val",
                "VALORANT (Elgato Virtual Audio)",
                AudioDirection::Output,
                false,
                true,
            ),
        ];
        let picked = pick_virtual_sink_for_app(&devices, &[], "brave.exe", ChannelKind::Browser)
            .expect("should pick non-mic virtual sink");
        assert_eq!(picked.id, "elgato-val");

        // When only a virtual mic + default exist, refuse isolation rather than routing app audio into a mic.
        let mic_only = vec![devices[0].clone(), devices[1].clone()];
        assert!(
            pick_virtual_sink_for_app_with_fallback(
                &mic_only,
                &[],
                &[],
                "brave.exe",
                ChannelKind::Browser,
            )
            .is_none(),
            "Mic (Elgato Virtual Audio) must never be chosen as an app isolation sink"
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_policy_query_preserves_caller_sta_apartment() {
        use crate::audio::WasapiAudioBackend;
        use crate::domain::ports::AudioBackend;

        let handle = std::thread::Builder::new()
            .name("audiorist-policy-sta-check".to_owned())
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

    #[test]
    fn voicemeeter_potato_classification_slots_and_matching() {
        let vm_names = [
            ("VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)", Some(1)),
            (
                "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
                Some(2),
            ),
            ("Voicemeeter Aux (VB-Audio Voicemeeter AUX VAIO)", Some(2)),
            (
                "VoiceMeeter VAIO3 Input (VB-Audio VoiceMeeter VAIO3)",
                Some(3),
            ),
            ("VoiceMeeter VAIO 3 (VB-Audio VoiceMeeter VAIO)", Some(3)),
            ("VoiceMeeter VAIO4 (VB-Audio Virtual)", Some(4)),
            ("VoiceMeeter VAIO5 (VB-Audio Virtual)", Some(5)),
            ("VoiceMeeter VAIO6 (VB-Audio Virtual)", Some(6)),
            ("VoiceMeeter VAIO7 (VB-Audio Virtual)", Some(7)),
            ("VoiceMeeter VAIO8 (VB-Audio Virtual)", Some(8)),
            ("Voicemeeter In 4 (VB-Audio Voicemeeter VAIO)", Some(4)),
            ("VoiceMeeter VAIO9 (VB-Audio VoiceMeeter VAIO)", None),
            ("VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)", None),
            (
                "VoiceMeeter Aux Output (VB-Audio VoiceMeeter AUX VAIO)",
                None,
            ),
            (
                "VoiceMeeter VAIO3 Output (VB-Audio VoiceMeeter VAIO3)",
                None,
            ),
            ("VoiceMeeter Out A1 (VB-Audio VoiceMeeter VAIO)", None),
            ("VoiceMeeter Out A5 (VB-Audio VoiceMeeter VAIO)", None),
            ("VoiceMeeter Out B1 (VB-Audio VoiceMeeter VAIO)", None),
            ("VoiceMeeter Out B2 (VB-Audio VoiceMeeter VAIO)", None),
            ("VoiceMeeter Out B3 (VB-Audio VoiceMeeter VAIO)", None),
        ];
        for (name, expected_slot) in vm_names {
            assert_eq!(
                classify_virtual_sink_name(name),
                Some(VirtualSinkProvider::Voicemeeter),
                "should classify Voicemeeter device: {name}"
            );
            assert_eq!(voicemeeter_vaio_slot(name), expected_slot, "slot: {name}");
        }
        assert_eq!(
            voicemeeter_vaio_slot("CABLE Input (VB-Audio Virtual Cable)"),
            None
        );

        let devices = vec![
            dev(
                "vm-out-b1",
                "VoiceMeeter Out B1 (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-out-b2",
                "VoiceMeeter Out B2 (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-out-b3",
                "VoiceMeeter Out B3 (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-out-a1",
                "VoiceMeeter Out A1 (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-output-cap",
                "VoiceMeeter Output (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Input,
                false,
                false,
            ),
            dev(
                "vm-vaio3",
                "VoiceMeeter VAIO3 Input (VB-Audio VoiceMeeter VAIO3)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-vaio4",
                "VoiceMeeter VAIO4 (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
            dev(
                "vm-vaio1",
                "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)",
                AudioDirection::Output,
                true,
                false,
            ),
            dev(
                "vm-vaio2",
                "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)",
                AudioDirection::Output,
                false,
                false,
            ),
        ];

        assert_eq!(
            match_voicemeeter_vaio_sink(&devices, 1).map(|d| d.id),
            Some("vm-vaio1".into())
        );
        assert_eq!(
            match_voicemeeter_vaio_sink(&devices, 2).map(|d| d.id),
            Some("vm-vaio2".into())
        );
        assert_eq!(
            match_voicemeeter_vaio_sink(&devices, 3).map(|d| d.id),
            Some("vm-vaio3".into())
        );
        assert_eq!(
            match_voicemeeter_vaio_sink(&devices, 4).map(|d| d.id),
            Some("vm-vaio4".into())
        );
        assert!(match_voicemeeter_vaio_sink(&devices, 0).is_none());
        assert!(match_voicemeeter_vaio_sink(&devices, 9).is_none());

        // App isolation chooses VAIO Aux -> VAIO3 -> VAIO4 without stealing System VAIO or Out B1..B3.
        let mut non_default = devices.clone();
        non_default.iter_mut().for_each(|d| d.is_default = false);
        let p1 =
            pick_virtual_sink_for_app(&non_default, &[], "Discord.exe", ChannelKind::VoiceChat)
                .unwrap();
        assert_eq!(p1.id, "vm-vaio2");
        let p2 = pick_virtual_sink_for_app(
            &non_default,
            std::slice::from_ref(&p1.id),
            "Spotify.exe",
            ChannelKind::Music,
        )
        .unwrap();
        assert_eq!(p2.id, "vm-vaio3");
        let p3 = pick_virtual_sink_for_app(
            &non_default,
            &[p1.id.clone(), p2.id.clone()],
            "chrome.exe",
            ChannelKind::Browser,
        )
        .unwrap();
        assert_eq!(p3.id, "vm-vaio4");

        // When all VAIO input lanes are exhausted, Output / Out A1..A5 / Out B1..B3 are never picked.
        let all_inputs_used = vec![
            "vm-vaio1".to_owned(),
            "vm-vaio2".to_owned(),
            "vm-vaio3".to_owned(),
            "vm-vaio4".to_owned(),
        ];
        assert!(pick_virtual_sink_for_app(
            &non_default,
            &all_inputs_used,
            "Valorant.exe",
            ChannelKind::Game,
        )
        .is_none());

        // Summary picks primary VAIO for System even when VAIO3 appears first in enumeration order,
        // and never includes Out A/B/Output in available_sinks or recommendations.
        let sum = detect_virtual_sink_summary(&non_default);
        assert_eq!(sum.available_sinks.len(), 4);
        assert!(sum
            .available_sinks
            .iter()
            .all(|(d, _)| !d.id.starts_with("vm-out")));
        assert_eq!(
            sum.recommended_system_output.map(|(d, _)| d.id),
            Some("vm-vaio1".into())
        );
        assert_eq!(
            sum.recommended_discord_output.map(|(d, _)| d.id),
            Some("vm-vaio1".into())
        );
    }
}
