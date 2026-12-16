//! Pure routing diagnostics, conflict validation, and anti-feedback/Discord-safe guards.

use std::collections::HashSet;

use crate::audio::detect_virtual_sink_summary;
use crate::audio::VirtualSinkProvider;
use crate::domain::models::{
    AudioDeviceInfo, AudioDirection, AudioEngineStatus, AudioSource, BananaBus, ChannelId,
    ChannelKind, ChannelState, MixColumnId, MixerState, RoutingDiagnostics,
};
use crate::error::{AudTatoError, Result};

/// Normalizes a Windows process name into a lowercase stem without `.exe` for stable matching.
pub fn process_stem_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

/// Returns `true` when `process_name` belongs to a voice-chat / conferencing client whose
/// incoming peer voices must never feed back into `Stream Mix` (`B1`) or a Discord mic cable.
pub fn is_voice_chat_process(process_name: &str) -> bool {
    matches!(
        process_stem_key(process_name).as_str(),
        "discord"
            | "discordptb"
            | "discordcanary"
            | "vesktop"
            | "vencorddesktop"
            | "teams"
            | "ms-teams"
            | "zoom"
            | "slack"
            | "ts3client_win64"
            | "mumble"
            | "skype"
            | "webex"
    )
}

/// Returns `true` when `ch` represents a voice-chat strip (explicit `VoiceChat` kind or bound
/// to a known voice-chat client such as Discord, Teams, or Zoom).
pub fn is_voice_chat_channel(ch: &ChannelState) -> bool {
    ch.kind == ChannelKind::VoiceChat
        || matches!(
            &ch.source,
            AudioSource::Application { process_name, .. } if is_voice_chat_process(process_name)
        )
}

/// Returns `true` for mix names intended as voice/stream feeds (e.g. `MicFX`, `Stream`, `Discord`).
pub(crate) fn is_mic_or_stream_mix_name(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.contains("mic") || lower.contains("stream") || lower.contains("discord")
}

/// Returns `true` when `process_name` is a well-known media, browser, voice, or game app.
pub(crate) fn is_known_audio_app(process_name: &str) -> bool {
    let stem = process_stem_key(process_name);
    matches!(
        stem.as_str(),
        "discord"
            | "discordptb"
            | "discordcanary"
            | "vesktop"
            | "vencorddesktop"
            | "teams"
            | "ms-teams"
            | "zoom"
            | "slack"
            | "ts3client_win64"
            | "spotify"
            | "spotifast"
            | "itunes"
            | "applemusic"
            | "foobar2000"
            | "musicbee"
            | "vlc"
            | "chrome"
            | "msedge"
            | "firefox"
            | "brave"
            | "opera"
            | "vivaldi"
            | "arc"
            | "valorant"
            | "valorant-win64-shipping"
            | "cs2"
            | "csgo"
            | "dota2"
            | "r5apex"
            | "overwatch"
            | "obs64"
            | "steam"
            | "fortniteclient-win64-shipping"
            | "robloxplayerbeta"
            | "leagueclientux"
            | "eldenring"
            | "minecraft"
            | "javaw"
    ) || stem.contains("shipping")
}

/// Pure diagnostic analyzer inspecting virtual sink availability, single-interface echo risk,
/// duplicate/feedback loopback assignments, and Discord stream/screenshare voice leak risks.
pub fn analyze_routing_diagnostics(
    state: &MixerState,
    devices: &[AudioDeviceInfo],
) -> RoutingDiagnostics {
    analyze_routing_diagnostics_with_status(state, devices, None)
}

/// Same as [`analyze_routing_diagnostics`], enriched with live `AudioEngineStatus` when available.
pub fn analyze_routing_diagnostics_with_status(
    state: &MixerState,
    devices: &[AudioDeviceInfo],
    engine_status: Option<&AudioEngineStatus>,
) -> RoutingDiagnostics {
    let sinks = detect_virtual_sink_summary(devices);
    let virtual_sink_count = sinks.available_sinks.len();
    let single_interface_mode = virtual_sink_count == 0;
    let voicemeeter_detected = devices
        .iter()
        .any(|d| crate::audio::classify_virtual_sink(d) == Some(VirtualSinkProvider::Voicemeeter));

    let default_output_id = devices
        .iter()
        .find(|d| d.direction == AudioDirection::Output && d.is_default)
        .map(|d| d.id.as_str());

    let mut effective_output_ids: HashSet<&str> = HashSet::new();
    let effective_a1 = state
        .master
        .monitor
        .output_device_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or(default_output_id);
    if let Some(id) = effective_a1 {
        effective_output_ids.insert(id);
    }
    for bus in [BananaBus::A2, BananaBus::A3, BananaBus::B1, BananaBus::B2] {
        if let Some(id) = state
            .master
            .bus(bus)
            .output_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            effective_output_ids.insert(id);
        }
    }
    for mix in &state.custom_mixes {
        if let Some(id) = mix
            .output_device_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            effective_output_ids.insert(id);
        }
    }

    let system_isolated = default_output_id.is_some_and(|id| !effective_output_ids.contains(id));

    let mut unisolated_app_channels = Vec::new();
    let mut duplicate_loopback_channels = Vec::new();
    let mut output_loopback_conflicts = Vec::new();
    let mut seen_default_system = false;
    let mut seen_loopbacks: HashSet<&str> = HashSet::new();

    for ch in &state.channels {
        match &ch.source {
            AudioSource::Application { .. } if !ch.source.is_isolated() => {
                unisolated_app_channels.push(ch.id);
            }
            AudioSource::DefaultSystemLoopback => {
                if seen_default_system {
                    duplicate_loopback_channels.push(ch.id);
                } else {
                    seen_default_system = true;
                }
            }
            AudioSource::LoopbackDevice { device_id } => {
                let id = device_id.trim();
                if !seen_loopbacks.insert(id) {
                    duplicate_loopback_channels.push(ch.id);
                }
                if effective_output_ids.contains(id) {
                    output_loopback_conflicts.push(ch.id);
                }
            }
            _ => {}
        }
    }

    let system_overlap_warning = !system_isolated
        && state
            .channels
            .iter()
            .filter(|c| c.source == AudioSource::DefaultSystemLoopback)
            .any(|sys_ch| {
                state
                    .channels
                    .iter()
                    .filter(|c| matches!(c.source, AudioSource::Application { .. }))
                    .any(|app_ch| {
                        BananaBus::ALL
                            .into_iter()
                            .any(|b| sys_ch.bus_routes.get(b) && app_ch.bus_routes.get(b))
                            || state.custom_mixes.iter().any(|m| {
                                let col = MixColumnId::Custom { id: m.id };
                                sys_ch.is_routed_to_mix(col) && app_ch.is_routed_to_mix(col)
                            })
                    })
            });

    let primary_exclusive_active = engine_status.is_some_and(|s| s.exclusive_active);
    let has_mic_channel = state.channels.iter().any(|c| c.kind == ChannelKind::Mic);
    let voice_to_stream_or_mic_mix = state.channels.iter().any(|ch| {
        if !is_voice_chat_channel(ch) || ch.source == AudioSource::None {
            return false;
        }
        ch.route_to_stream
            || state
                .custom_mixes
                .iter()
                .filter(|m| is_mic_or_stream_mix_name(&m.name))
                .any(|m| ch.is_routed_to_mix(MixColumnId::Custom { id: m.id }))
    });
    let non_mic_into_mic_mix = has_mic_channel
        && state.channels.iter().any(|ch| {
            ch.kind != ChannelKind::Mic
                && ch.source != AudioSource::None
                && state
                    .custom_mixes
                    .iter()
                    .filter(|m| m.name.trim().to_ascii_lowercase().contains("mic"))
                    .any(|m| ch.is_routed_to_mix(MixColumnId::Custom { id: m.id }))
        });
    let discord_feedback_risk = voice_to_stream_or_mic_mix
        || (system_overlap_warning
            && state
                .channels
                .iter()
                .any(|c| matches!(c.source, AudioSource::Application { .. })))
        || non_mic_into_mic_mix;

    // When A1 runs in Shared mode, AudTato.exe renders Discord's own incoming peer voices on A1,
    // which Windows' per-process screen-capture exclusion for `Discord.exe` cannot hide during a
    // full-screen share. Exclusive A1 or Direct Passthrough (no AudTato re-render of Discord)
    // eliminates that leak completely.
    let discord_screenshare_voice_leak_risk = !primary_exclusive_active
        && state.channels.iter().any(|ch| {
            is_voice_chat_channel(ch)
                && ch.source != AudioSource::None
                && (ch.route_to_monitor
                    || ch.route_to_stream
                    || ch.bus_routes.a2
                    || ch.bus_routes.a3
                    || ch.bus_routes.b2)
        });

    RoutingDiagnostics {
        virtual_sink_count,
        single_interface_mode,
        system_isolated,
        voicemeeter_detected,
        recommended_system_sink_id: sinks
            .recommended_system_output
            .as_ref()
            .map(|(d, _)| d.id.clone()),
        recommended_system_sink_name: sinks
            .recommended_system_output
            .as_ref()
            .map(|(d, _)| d.name.clone()),
        recommended_discord_sink_name: sinks
            .recommended_discord_output
            .as_ref()
            .map(|(d, _)| d.name.clone()),
        unisolated_app_channels,
        system_overlap_warning,
        duplicate_loopback_channels,
        output_loopback_conflicts,
        discord_feedback_risk,
        discord_screenshare_voice_leak_risk,
        discord_stream_safe_active: state.master.discord_stream_safe,
        primary_exclusive_active,
    }
}

pub(crate) fn validate_source_conflicts(
    state: &MixerState,
    exclude_channel: Option<ChannelId>,
    source: &AudioSource,
) -> Result<()> {
    match source {
        AudioSource::LoopbackDevice { device_id } => {
            let target = device_id.trim();
            let output_match = BananaBus::ALL.into_iter().any(|b| {
                state
                    .master
                    .bus(b)
                    .output_device_id
                    .as_deref()
                    .is_some_and(|id| id.trim() == target)
            }) || state.custom_mixes.iter().any(|m| {
                m.output_device_id
                    .as_deref()
                    .is_some_and(|id| id.trim() == target)
            });
            if output_match {
                return Err(AudTatoError::validation(
                    "source",
                    "capturing an active output interface causes feedback/repeated audio; pick a running App or a separate virtual input instead",
                ));
            }
            if let Some(other) = state.channels.iter().find(|c| {
                Some(c.id) != exclude_channel
                    && matches!(&c.source, AudioSource::LoopbackDevice { device_id: id } if id.trim() == target)
            }) {
                return Err(AudTatoError::validation(
                    "source",
                    format!(
                        "\"{}\" already captures this playback device; using one playback interface on multiple channels repeats the same audio; pick a running App or use Auto-Separate Apps instead.",
                        other.name
                    ),
                ));
            }
        }
        AudioSource::DefaultSystemLoopback => {
            if let Some(other) = state.channels.iter().find(|c| {
                Some(c.id) != exclude_channel && c.source == AudioSource::DefaultSystemLoopback
            }) {
                return Err(AudTatoError::validation(
                    "source",
                    format!(
                        "\"{}\" already captures System Audio; use Per-App capture or Auto-Separate Apps to split apps onto separate channels.",
                        other.name
                    ),
                ));
            }
        }
        AudioSource::Application { process_name, .. } => {
            let stem = process_stem_key(process_name);
            if let Some(other) = state.channels.iter().find(|c| {
                Some(c.id) != exclude_channel
                    && matches!(
                        &c.source,
                        AudioSource::Application { process_name: p, .. }
                            if process_stem_key(p) == stem
                    )
            }) {
                return Err(AudTatoError::validation(
                    "source",
                    format!("this app is already assigned to \"{}\".", other.name),
                ));
            }
        }
        AudioSource::None | AudioSource::DefaultInput | AudioSource::InputDevice { .. } => {}
    }
    Ok(())
}

/// Keeps app sources echo-safe:
/// - Voice-chat channels (e.g. `Discord.exe`) NEVER auto-route to `B1` (`Stream Mix`) so incoming
///   peer voices cannot loop back into your stream or Discord mic feed; they route to `A1` only
///   when isolated onto a dedicated virtual sink (not already playing on default headphones).
/// - Non-voice app channels (games/music/browsers) route `A1 + B1` when isolated, or turn `A1`
///   off (ensuring at least one non-`A1` mix such as `B1`) when using shared process loopback.
pub(crate) fn apply_app_source_echo_safe_routes(ch: &mut ChannelState) {
    if !matches!(ch.source, AudioSource::Application { .. }) {
        return;
    }
    let isolated = ch.source.is_isolated();
    if is_voice_chat_channel(ch) {
        ch.set_route(BananaBus::A1, isolated);
        ch.set_route(BananaBus::B1, false);
        return;
    }
    if isolated {
        ch.set_route(BananaBus::A1, true);
        ch.set_route(BananaBus::B1, true);
    } else {
        ch.set_route(BananaBus::A1, false);
        let has_non_a1_route = ch.route_to_stream
            || ch.bus_routes.a2
            || ch.bus_routes.a3
            || ch.bus_routes.b2
            || ch.custom_sends.iter().any(|s| s.routed);
        if !has_non_a1_route {
            ch.set_route(BananaBus::B1, true);
        }
    }
}

/// When Windows Default Playback shares an AudTato bus (`!system_isolated`) and at least one
/// per-app channel is active (isolated or not), disables `A1`/`B1` on `DefaultSystemLoopback`
/// so apps like Valorant or Discord are not doubled or re-injected onto `B1`.
/// Returns `true` if any `DefaultSystemLoopback` channel's routes were updated.
pub(crate) fn guard_unisolated_system_overlap(
    state: &mut MixerState,
    devices: &[AudioDeviceInfo],
) -> bool {
    let diag = analyze_routing_diagnostics(state, devices);
    if diag.system_isolated {
        return false;
    }
    let has_app = state
        .channels
        .iter()
        .any(|c| matches!(c.source, AudioSource::Application { .. }));
    if !has_app {
        return false;
    }
    let mut changed = false;
    for ch in &mut state.channels {
        if ch.source == AudioSource::DefaultSystemLoopback
            && (ch.route_to_monitor || ch.route_to_stream)
        {
            ch.set_route(BananaBus::A1, false);
            ch.set_route(BananaBus::B1, false);
            changed = true;
        }
    }
    changed
}

/// Clears any `LoopbackDevice` channel matching `device_id` back to `AudioSource::None` so
/// assigning a playback device to an output bus or custom mix never leaves a feedback loop.
pub(crate) fn detach_loopback_channels_from_device(
    state: &mut MixerState,
    device_id: &str,
) -> usize {
    let target = device_id.trim();
    let mut cleared = 0usize;
    for ch in &mut state.channels {
        if matches!(&ch.source, AudioSource::LoopbackDevice { device_id: id } if id.trim() == target)
        {
            ch.set_source(AudioSource::None);
            cleared += 1;
        }
    }
    cleared
}

/// Detaches any isolated `AudioSource::Application` channels that pointed at `device_id`
/// so assigning an output bus or custom mix (such as `MicFX`) to a virtual sink never
/// causes an app channel to share that sink with AudTato's own mic/mix output.
pub(crate) fn detach_isolated_apps_from_device(
    state: &mut MixerState,
    device_id: &str,
) -> Vec<AudioSource> {
    let mut released = Vec::new();
    for ch in &mut state.channels {
        let collides = matches!(
            &ch.source,
            AudioSource::Application {
                isolated_device_id: Some(id),
                ..
            } if id == device_id
        );
        if collides {
            released.push(ch.source.clone());
            if let AudioSource::Application {
                isolated_device_id,
                isolated_device_name,
                ..
            } = &mut ch.source
            {
                *isolated_device_id = None;
                *isolated_device_name = None;
            }
            apply_app_source_echo_safe_routes(ch);
        }
    }
    released
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, CustomMixState, MixId, MixKind};

    #[test]
    fn voice_chat_app_never_auto_routes_to_stream_bus_b1() {
        let mut isolated_discord = ChannelState::from_config(
            ChannelConfig {
                name: "Discord".into(),
                kind: ChannelKind::VoiceChat,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(4100),
                    isolated_device_id: Some("wl-voice".into()),
                    isolated_device_name: Some("Wave Link Voice".into()),
                }),
            },
            1,
        );
        apply_app_source_echo_safe_routes(&mut isolated_discord);
        assert!(isolated_discord.route_to_monitor);
        assert!(!isolated_discord.route_to_stream);

        let mut custom_discord = ChannelState::from_config(
            ChannelConfig {
                name: "Voice".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "DiscordCanary.exe".into(),
                    pid: Some(4101),
                    isolated_device_id: None,
                    isolated_device_name: None,
                }),
            },
            2,
        );
        apply_app_source_echo_safe_routes(&mut custom_discord);
        assert!(!custom_discord.route_to_monitor);
        assert!(!custom_discord.route_to_stream);
    }

    #[test]
    fn guard_unisolated_system_overlap_mutes_system_when_valorant_app_present() {
        let mut state = MixerState::default_studio();
        let devices = vec![AudioDeviceInfo {
            id: "hp-1".into(),
            name: "Headphones".into(),
            direction: AudioDirection::Output,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }];
        let game_idx = state
            .channels
            .iter()
            .position(|c| c.kind == ChannelKind::Game)
            .unwrap();
        state.channels[game_idx].set_source(AudioSource::Application {
            process_name: "VALORANT-Win64-Shipping.exe".into(),
            pid: Some(4400),
            isolated_device_id: Some("wl-game".into()),
            isolated_device_name: Some("Wave Link Game".into()),
        });
        apply_app_source_echo_safe_routes(&mut state.channels[game_idx]);

        let before = analyze_routing_diagnostics(&state, &devices);
        assert!(before.system_overlap_warning);
        assert!(before.discord_feedback_risk);

        assert!(guard_unisolated_system_overlap(&mut state, &devices));
        let after = analyze_routing_diagnostics(&state, &devices);
        assert!(!after.system_overlap_warning);
        assert!(!after.discord_feedback_risk);
    }

    #[test]
    fn diagnostics_detects_screenshare_leak_until_exclusive_or_passthrough() {
        let mut state = MixerState::empty();
        state.custom_mixes.push(CustomMixState {
            id: MixId::new_v4(),
            name: "MicFX".into(),
            kind: MixKind::Virtual,
            output_device_id: None,
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });
        let mut voice = ChannelState::from_config(
            ChannelConfig {
                name: "Discord".into(),
                kind: ChannelKind::VoiceChat,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(4100),
                    isolated_device_id: Some("wl-voice".into()),
                    isolated_device_name: Some("Wave Link Voice".into()),
                }),
            },
            0,
        );
        voice.set_route(BananaBus::A1, true);
        voice.set_route(BananaBus::B1, false);
        state.channels.push(voice);

        let shared_status = AudioEngineStatus {
            running: true,
            backend_name: "mock".into(),
            sample_rate: 48_000,
            buffer_frames: 256,
            xrun_count: 0,
            exclusive_active: false,
            output_format: "32-bit Float Shared".into(),
            virtual_mic_isolated: false,
        };
        let excl_status = AudioEngineStatus {
            exclusive_active: true,
            output_format: "32-bit Float Exclusive".into(),
            ..shared_status.clone()
        };

        let shared_diag =
            analyze_routing_diagnostics_with_status(&state, &[], Some(&shared_status));
        assert!(shared_diag.discord_screenshare_voice_leak_risk);
        assert!(!shared_diag.primary_exclusive_active);

        let excl_diag = analyze_routing_diagnostics_with_status(&state, &[], Some(&excl_status));
        assert!(!excl_diag.discord_screenshare_voice_leak_risk);
        assert!(excl_diag.primary_exclusive_active);
    }
}
