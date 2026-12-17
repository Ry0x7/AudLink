use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::RwLock;
use tokio::sync::{broadcast, watch};

use uuid::Uuid;

use crate::audio::app_routing::{detect_virtual_sink_summary, VirtualSinkProvider};
use crate::domain::models::{
    infer_channel_kind_for_app, AntiFeedbackConfig, AudioAppInfo, AudioDeviceInfo, AudioDirection,
    AudioEngineConfig, AudioEngineStatus, AudioSource, AuditionMode, AuditionTarget,
    AutoSeparateSummary, BananaBus, BusPatch, ChannelConfig, ChannelId, ChannelKind,
    ChannelMixSend, ChannelPatch, ChannelState, CustomMixPatch, CustomMixState,
    DiscordStreamSafeSummary, DspChainConfig, DualOutputMode, EndpointAppSession, InputChannelMode,
    IntellipanConfig, MasterBusState, MeterSnapshot, MixColumnId, MixId, MixKind, MixerEvent,
    MixerSnapshot, MixerState, OutputBus, PluginDescriptor, PluginParamValue, PluginSlotState,
    Profile, ProfileSummary, RecorderStatus, RecordingSource, RoutingDiagnostics, SimpleFxConfig,
    SoundPad, SpatialConfig, SpatialPreset, VoicePreset, WavBitDepth, MAX_CHANNELS,
    MAX_CHANNEL_PLUGINS, MAX_CUSTOM_MIXES, MAX_GAIN_DB, MAX_NAME_LEN, MAX_PLUGIN_PARAMS,
    MIN_GAIN_DB,
};
use crate::domain::ports::{AudioBackend, ProfileRepository};
use crate::domain::presets::{apply_simple_comp_gate, apply_voice_preset};
use crate::domain::routing_guard::{
    analyze_routing_diagnostics, analyze_routing_diagnostics_with_status,
    apply_app_source_echo_safe_routes, detach_isolated_apps_from_device,
    detach_loopback_channels_from_device, guard_unisolated_system_overlap, is_known_audio_app,
    is_mic_or_stream_mix_name, is_voice_chat_channel, is_voice_chat_process, process_stem_key,
    validate_source_conflicts,
};
use crate::domain::validation::{
    validate_anti_feedback, validate_audio_source, validate_bus_patch, validate_channel_config,
    validate_channel_patch, validate_color_accent, validate_custom_mix_patch, validate_dsp_chain,
    validate_engine_config, validate_gain_db, validate_ident, validate_intellipan,
    validate_mixer_snapshot, validate_name, validate_plugin_slot, validate_profile_name,
    validate_range, validate_simple_fx, validate_sound_pad, validate_spatial,
};
use crate::domain::voicemeeter_import::{parse_voicemeeter_xml, VoicemeeterImportSummary};
use crate::domain::vst_chain_import::{
    match_imported_plugins_to_catalog, parse_vst_chain, VstChainImportSummary,
};
use crate::error::{AudTatoError, Result};

const EVENT_CHANNEL_CAPACITY: usize = 128;
const MAX_SOUND_PADS: usize = 64;
/// Accents cycled for new custom mixes (one per `MAX_CUSTOM_MIXES` slot).
const MIX_ACCENTS: [&str; MAX_CUSTOM_MIXES] = [
    "#F97316", "#8B5CF6", "#10B981", "#E11D48", "#0EA5E9", "#EAB308", "#D946EF", "#64748B",
];

/// Pure domain coordinator owning live mixer state, domain invariants, event broadcasting,
/// and adapter coordination.
pub struct MixerService {
    state: Arc<RwLock<MixerState>>,
    events: broadcast::Sender<MixerEvent>,
    audio: Arc<dyn AudioBackend>,
    profiles: Arc<dyn ProfileRepository>,
    sound_pads: RwLock<Vec<SoundPad>>,
    plugin_catalog: RwLock<Option<Vec<PluginDescriptor>>>,
    plugin_scan_dirs: RwLock<Vec<String>>,
}

impl MixerService {
    pub fn new(
        mut initial_state: MixerState,
        audio: Arc<dyn AudioBackend>,
        profiles: Arc<dyn ProfileRepository>,
    ) -> Result<Self> {
        normalize_state(&mut initial_state);
        validate_mixer_snapshot(&initial_state.to_snapshot())?;
        audio.apply_mixer_state(&initial_state)?;

        let (events, _) = broadcast::channel(EVENT_CHANNEL_CAPACITY);
        Ok(Self {
            state: Arc::new(RwLock::new(initial_state)),
            events,
            audio,
            profiles,
            sound_pads: RwLock::new(SoundPad::builtin_pads()),
            plugin_catalog: RwLock::new(None),
            plugin_scan_dirs: RwLock::new(Vec::new()),
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<MixerEvent> {
        self.events.subscribe()
    }

    pub fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
        self.audio.subscribe_meters()
    }

    pub fn state_snapshot(&self) -> MixerState {
        self.state.read().clone()
    }

    pub fn meter_snapshot(&self) -> MeterSnapshot {
        self.audio.meter_snapshot()
    }

    pub fn engine_status(&self) -> AudioEngineStatus {
        self.audio.status()
    }

    /// Hints the audio backend to throttle or suspend heavy telemetry (FFT / meter snapshots)
    /// when Low-Resource Eco Mode is active or the desktop UI is hidden/minimized.
    pub fn set_telemetry_power_mode(&self, eco_mode: bool, ui_hidden: bool) {
        self.audio.set_telemetry_power_mode(eco_mode, ui_hidden);
    }

    pub fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
        self.audio.list_devices()
    }

    pub fn list_channels(&self) -> Vec<ChannelState> {
        self.state.read().channels.clone()
    }

    pub fn get_channel(&self, id: ChannelId) -> Result<ChannelState> {
        self.state
            .read()
            .channels
            .iter()
            .find(|c| c.id == id)
            .cloned()
            .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))
    }

    pub fn create_channel(&self, mut config: ChannelConfig) -> Result<ChannelState> {
        validate_channel_config(&config)?;
        config.name = validate_name("name", &config.name)?;
        if let Some(color) = config.color_accent.take() {
            config.color_accent = Some(validate_color_accent("color_accent", &color)?);
        }
        let mut isolated_for_rollback: Option<AudioSource> = None;
        let mut guard_devices: Option<Vec<AudioDeviceInfo>> = None;
        if let Some(source) = config.source.take() {
            let valid = validate_audio_source(&source)?;
            validate_source_conflicts(&self.state.read(), None, &valid)?;
            let was_isolated = valid.is_isolated();
            let resolved = self.try_isolate_source(valid, config.kind, None);
            if !was_isolated && resolved.is_isolated() {
                isolated_for_rollback = Some(resolved.clone());
            }
            if matches!(resolved, AudioSource::Application { .. }) {
                guard_devices = Some(self.audio.list_devices().unwrap_or_default());
            }
            config.source = Some(resolved);
        }

        let res = self.mutate_state(|state| {
            if state.channels.len() >= MAX_CHANNELS {
                return Err(AudTatoError::LimitExceeded {
                    resource: "channels",
                    max: MAX_CHANNELS,
                });
            }
            if let Some(ref src) = config.source {
                validate_source_conflicts(state, None, src)?;
            }
            let mut ch = ChannelState::from_config(config, state.channels.len());
            apply_app_source_echo_safe_routes(&mut ch);
            let is_app = matches!(ch.source, AudioSource::Application { .. });
            state.channels.push(ch.clone());
            let guarded_sys = if is_app {
                guard_devices
                    .as_deref()
                    .filter(|devs| guard_unisolated_system_overlap(state, devs))
                    .map(|_| collect_system_loopback_channels(state))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Ok((ch, guarded_sys))
        });
        let ((channel, guarded_sys), revision) = match res {
            Ok(pair) => pair,
            Err(err) => {
                if let Some(src) = isolated_for_rollback {
                    self.release_isolated_source(&src);
                }
                return Err(err);
            }
        };

        self.emit(MixerEvent::ChannelCreated {
            revision,
            channel: Box::new(channel.clone()),
        });
        for sys_ch in guarded_sys {
            self.emit(MixerEvent::ChannelUpdated {
                revision,
                channel: Box::new(sys_ch),
            });
        }
        Ok(channel)
    }

    /// Wave Link-style 1-click app channel creation: infers clean channel name and
    /// `ChannelKind`, isolates the app onto a free virtual playback sink when available
    /// (routing to both A1 Monitor and B1 Stream), and falls back cleanly to `PROCESS_LOOPBACK`.
    pub fn create_app_channel(&self, app: AudioAppInfo) -> Result<ChannelState> {
        let process_name = validate_ident("process_name", &app.process_name)?;
        if app.pid == 0 {
            return Err(AudTatoError::validation(
                "pid",
                "must not be the idle process",
            ));
        }
        let kind = infer_channel_kind_for_app(&process_name);
        let base_name = clean_app_channel_name(&app.display_name, &process_name);
        let name = {
            let guard = self.state.read();
            unique_channel_name(&base_name, guard.channels.iter().map(|c| c.name.as_str()))
        };

        let raw_source = AudioSource::Application {
            process_name,
            pid: Some(app.pid),
            isolated_device_id: None,
            isolated_device_name: None,
        };
        let source = self.try_isolate_source(raw_source, kind, None);
        let is_isolated = source.is_isolated();
        let rollback_source = is_isolated.then(|| source.clone());
        let devices = self.audio.list_devices().unwrap_or_default();

        let res = self.mutate_state(|state| {
            if state.channels.len() >= MAX_CHANNELS {
                return Err(AudTatoError::LimitExceeded {
                    resource: "channels",
                    max: MAX_CHANNELS,
                });
            }
            let mut ch = ChannelState::from_config(
                ChannelConfig {
                    name,
                    kind,
                    input_device_id: None,
                    color_accent: None,
                    source: Some(source),
                },
                state.channels.len(),
            );
            apply_app_source_echo_safe_routes(&mut ch);
            state.channels.push(ch.clone());
            let guarded_sys = if guard_unisolated_system_overlap(state, &devices) {
                collect_system_loopback_channels(state)
            } else {
                Vec::new()
            };
            Ok((ch, guarded_sys))
        });
        let ((channel, guarded_sys), revision) = match res {
            Ok(pair) => pair,
            Err(err) => {
                if let Some(src) = rollback_source {
                    self.release_isolated_source(&src);
                }
                return Err(err);
            }
        };

        self.emit(MixerEvent::ChannelCreated {
            revision,
            channel: Box::new(channel.clone()),
        });
        for sys_ch in guarded_sys {
            self.emit(MixerEvent::ChannelUpdated {
                revision,
                channel: Box::new(sys_ch),
            });
        }
        Ok(channel)
    }

    pub fn update_channel(&self, id: ChannelId, mut patch: ChannelPatch) -> Result<ChannelState> {
        validate_channel_patch(&patch)?;

        let existing = self.get_channel(id)?;
        let old_source = existing.source.clone();
        let mut isolated_for_rollback: Option<AudioSource> = None;
        let mut guard_devices: Option<Vec<AudioDeviceInfo>> = None;
        if let Some(source) = patch.source.take() {
            let valid = validate_audio_source(&source)?;
            validate_source_conflicts(&self.state.read(), Some(id), &valid)?;
            let was_isolated = valid.is_isolated();
            let target_kind = patch.kind.unwrap_or(existing.kind);
            let resolved = self.try_isolate_source(valid, target_kind, Some(id));
            if !was_isolated && resolved.is_isolated() {
                isolated_for_rollback = Some(resolved.clone());
            }
            if matches!(resolved, AudioSource::Application { .. }) {
                guard_devices = Some(self.audio.list_devices().unwrap_or_default());
            }
            patch.source = Some(resolved);
        }

        let res = self.mutate_state(|state| {
            if let Some(ref src) = patch.source {
                validate_source_conflicts(state, Some(id), src)?;
            }
            let mut bound_app = false;
            let updated_ch = {
                let ch = state
                    .channels
                    .iter_mut()
                    .find(|c| c.id == id)
                    .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;

                if let Some(name) = patch.name {
                    ch.name = validate_name("name", &name)?;
                }
                if let Some(kind) = patch.kind {
                    ch.kind = kind;
                }
                if let Some(color) = patch.color_accent {
                    ch.color_accent = validate_color_accent("color_accent", &color)?;
                }
                if let Some(device_id) = patch.input_device_id {
                    ch.set_legacy_input_device(&device_id);
                }
                if let Some(source) = patch.source {
                    bound_app = matches!(source, AudioSource::Application { .. });
                    ch.set_source(source);
                    apply_app_source_echo_safe_routes(ch);
                }
                if let Some(input_mode) = patch.input_mode {
                    ch.input_mode = input_mode;
                }
                if let Some(trim_db) = patch.input_gain_db {
                    ch.input_gain_db = trim_db;
                }
                if let Some(inv) = patch.phase_invert {
                    ch.phase_invert = inv;
                }
                if let Some(pan) = patch.pan {
                    ch.pan = pan;
                }
                if let Some(linked) = patch.linked_faders {
                    ch.linked_faders = linked;
                }

                apply_channel_gains(ch, patch.monitor_gain_db, patch.stream_gain_db);

                if let Some(muted) = patch.monitor_muted {
                    ch.monitor_muted = muted;
                }
                if let Some(muted) = patch.stream_muted {
                    ch.stream_muted = muted;
                }
                if let Some(solo) = patch.solo {
                    ch.solo = solo;
                }
                if let Some(routes) = patch.bus_routes {
                    ch.set_bus_routes(routes);
                }
                if let Some(route) = patch.route_to_monitor {
                    ch.set_route(BananaBus::A1, route);
                }
                if let Some(route) = patch.route_to_stream {
                    ch.set_route(BananaBus::B1, route);
                }
                if let Some(dsp) = patch.dsp_chain {
                    ch.dsp_chain = dsp;
                }
                if let Some(mono) = patch.mono {
                    ch.mono = mono;
                }
                if let Some(hidden) = patch.hidden {
                    ch.hidden = hidden;
                }
                if let Some(mut pan) = patch.intellipan {
                    pan.sync_active_xy();
                    ch.intellipan = pan;
                }
                if let Some(fx) = patch.simple_fx {
                    ch.simple_fx = fx;
                    apply_simple_comp_gate(fx.comp_amount, fx.gate_amount, &mut ch.dsp_chain);
                }

                ch.sync_linear_gains();
                ch.clone()
            };
            let guarded_sys = if bound_app {
                guard_devices
                    .as_deref()
                    .filter(|devs| guard_unisolated_system_overlap(state, devs))
                    .map(|_| collect_system_loopback_channels(state))
                    .unwrap_or_default()
            } else {
                Vec::new()
            };
            Ok((updated_ch, guarded_sys))
        });
        let ((updated, guarded_sys), revision) = match res {
            Ok(pair) => pair,
            Err(err) => {
                if let Some(src) = isolated_for_rollback {
                    self.release_isolated_source(&src);
                }
                return Err(err);
            }
        };

        if old_source.is_isolated() && old_source != updated.source {
            self.release_isolated_source(&old_source);
        }

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        for sys_ch in guarded_sys {
            self.emit(MixerEvent::ChannelUpdated {
                revision,
                channel: Box::new(sys_ch),
            });
        }
        Ok(updated)
    }

    pub fn set_channel_gain(
        &self,
        id: ChannelId,
        bus: OutputBus,
        gain_db: f32,
    ) -> Result<ChannelState> {
        validate_gain_db("gain_db", gain_db)?;
        let patch = match bus {
            OutputBus::Monitor => ChannelPatch {
                monitor_gain_db: Some(gain_db),
                ..Default::default()
            },
            OutputBus::Stream => ChannelPatch {
                stream_gain_db: Some(gain_db),
                ..Default::default()
            },
        };
        self.update_channel(id, patch)
    }

    pub fn toggle_channel_mute(&self, id: ChannelId, bus: OutputBus) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            match bus {
                OutputBus::Monitor => ch.monitor_muted = !ch.monitor_muted,
                OutputBus::Stream => ch.stream_muted = !ch.stream_muted,
            }
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    pub fn toggle_channel_solo(&self, id: ChannelId) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            ch.solo = !ch.solo;
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    pub fn toggle_channel_link(&self, id: ChannelId) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            ch.linked_faders = !ch.linked_faders;
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    pub fn toggle_channel_route(&self, id: ChannelId, bus: OutputBus) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            let bus_b = BananaBus::from(bus);
            let on = !ch.bus_routes.get(bus_b);
            ch.set_route(bus_b, on);
            // Clear stale mute flags on route toggle so newly routed channels start active
            // and unrouted channels never carry phantom muted badges across layouts.
            match bus {
                OutputBus::Monitor => ch.monitor_muted = false,
                OutputBus::Stream => ch.stream_muted = false,
            }
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Atomically sets routing for any mix column (Monitor, Stream, or Custom Mix),
    /// clearing stale mute state on both route and unroute so layouts stay 100% in sync.
    pub fn set_channel_mix_routed(
        &self,
        id: ChannelId,
        col: MixColumnId,
        routed: bool,
    ) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            if let MixColumnId::Custom { id: mix_id } = col {
                if !state.custom_mixes.iter().any(|m| m.id == mix_id) {
                    return Err(AudTatoError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            match col {
                MixColumnId::Monitor => {
                    ch.set_route(BananaBus::A1, routed);
                    ch.monitor_muted = false;
                }
                MixColumnId::Stream => {
                    ch.set_route(BananaBus::B1, routed);
                    ch.stream_muted = false;
                }
                MixColumnId::Custom { id: mix_id } => {
                    if let Some(send) = ch.custom_sends.iter_mut().find(|s| s.mix_id == mix_id) {
                        send.routed = routed;
                        send.muted = false;
                    } else if routed {
                        ch.custom_sends.push(ChannelMixSend {
                            mix_id,
                            gain_db: 0.0,
                            muted: false,
                            routed: true,
                        });
                    }
                }
            }
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Toggles mute for one mix column (Monitor, Stream, or Custom Mix) if currently routed.
    pub fn toggle_channel_mix_mute(&self, id: ChannelId, col: MixColumnId) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            if let MixColumnId::Custom { id: mix_id } = col {
                if !state.custom_mixes.iter().any(|m| m.id == mix_id) {
                    return Err(AudTatoError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            match col {
                MixColumnId::Monitor if ch.route_to_monitor => {
                    ch.monitor_muted = !ch.monitor_muted;
                }
                MixColumnId::Stream if ch.route_to_stream => {
                    ch.stream_muted = !ch.stream_muted;
                }
                MixColumnId::Custom { id: mix_id } => {
                    if let Some(send) = ch
                        .custom_sends
                        .iter_mut()
                        .find(|s| s.mix_id == mix_id && s.routed)
                    {
                        send.muted = !send.muted;
                    }
                }
                _ => {}
            }
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Sets gain (dB) on any mix column (`Monitor`, `Stream`, or `Custom`) while honoring
    /// `linked_faders` across all routed mixes (preserving relative dB offsets).
    pub fn set_channel_mix_gain(
        &self,
        id: ChannelId,
        col: MixColumnId,
        gain_db: f32,
    ) -> Result<ChannelState> {
        validate_gain_db("gain_db", gain_db)?;
        let (updated, revision) = self.mutate_state(|state| {
            if let MixColumnId::Custom { id: mix_id } = col {
                if !state.custom_mixes.iter().any(|m| m.id == mix_id) {
                    return Err(AudTatoError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            let prev = ch.mix_gain_db(col);
            let delta = gain_db - prev;
            match col {
                MixColumnId::Monitor => {
                    ch.monitor_gain_db = gain_db;
                }
                MixColumnId::Stream => {
                    ch.stream_gain_db = gain_db;
                }
                MixColumnId::Custom { id: mix_id } => {
                    if let Some(send) = ch.custom_sends.iter_mut().find(|s| s.mix_id == mix_id) {
                        send.gain_db = gain_db;
                    } else {
                        ch.custom_sends.push(ChannelMixSend {
                            mix_id,
                            gain_db,
                            muted: false,
                            routed: true,
                        });
                    }
                }
            }
            if ch.linked_faders && delta.abs() > f32::EPSILON {
                if col != MixColumnId::Monitor && ch.route_to_monitor {
                    ch.monitor_gain_db =
                        (ch.monitor_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                }
                if col != MixColumnId::Stream && ch.route_to_stream {
                    ch.stream_gain_db = (ch.stream_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                }
                for send in &mut ch.custom_sends {
                    if send.routed && col != (MixColumnId::Custom { id: send.mix_id }) {
                        send.gain_db = (send.gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                    }
                }
            }
            ch.sync_linear_gains();
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Atomically mutes or unmutes ALL currently routed mixes of `id` (Monitor, Stream, and every
    /// routed Custom Mix like `MicFX`), and clears any stale mute flag on unrouted mixes.
    pub fn toggle_channel_mute_all_routed(&self, id: ChannelId) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let mut all_cols = Vec::with_capacity(state.custom_mixes.len() + 2);
            all_cols.push(MixColumnId::Monitor);
            all_cols.push(MixColumnId::Stream);
            all_cols.extend(
                state
                    .custom_mixes
                    .iter()
                    .map(|m| MixColumnId::Custom { id: m.id }),
            );
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            if !ch.has_any_routed_mix(&all_cols) {
                ch.monitor_muted = false;
                ch.stream_muted = false;
                for send in &mut ch.custom_sends {
                    send.muted = false;
                }
                return Ok(ch.clone());
            }
            let target_muted = !ch.all_routed_muted(&all_cols);
            ch.monitor_muted = ch.route_to_monitor && target_muted;
            ch.stream_muted = ch.route_to_stream && target_muted;
            for send in &mut ch.custom_sends {
                send.muted = send.routed && target_muted;
            }
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Ganged channel master fader: shifts all routed mixes of `id` (Monitor, Stream, and routed
    /// Custom Mixes) by the same delta while preserving their relative dB offsets.
    pub fn set_channel_master_gain(&self, id: ChannelId, target_db: f32) -> Result<ChannelState> {
        validate_gain_db("gain_db", target_db)?;
        let (updated, revision) = self.mutate_state(|state| {
            let visible = state.ordered_visible_mix_columns();
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            let current = ch.master_fader_gain_db(&visible);
            let delta = target_db - current;
            let mut any_routed = false;
            if ch.route_to_monitor {
                ch.monitor_gain_db = (ch.monitor_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                any_routed = true;
            }
            if ch.route_to_stream {
                ch.stream_gain_db = (ch.stream_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                any_routed = true;
            }
            for send in &mut ch.custom_sends {
                if send.routed {
                    send.gain_db = (send.gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                    any_routed = true;
                }
            }
            if !any_routed {
                ch.monitor_gain_db = target_db;
            }
            ch.sync_linear_gains();
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Resets Monitor, Stream, and all Custom Mix send gains/mutes for `id` back to 0 dB / unmuted.
    pub fn reset_channel_routed_volumes(&self, id: ChannelId) -> Result<ChannelState> {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            ch.monitor_gain_db = 0.0;
            ch.monitor_muted = false;
            ch.stream_gain_db = 0.0;
            ch.stream_muted = false;
            for send in &mut ch.custom_sends {
                send.gain_db = 0.0;
                send.muted = false;
            }
            ch.sync_linear_gains();
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Flips one A1–A3 / B1–B2 route (A1/B1 keep `route_to_monitor`/`route_to_stream` in sync).
    pub fn toggle_channel_banana_bus(&self, id: ChannelId, bus: BananaBus) -> Result<ChannelState> {
        self.mutate_channel(id, |ch| {
            let on = !ch.bus_routes.get(bus);
            ch.set_route(bus, on);
            Ok(())
        })
    }

    pub fn toggle_channel_mono(&self, id: ChannelId) -> Result<ChannelState> {
        self.mutate_channel(id, |ch| {
            ch.mono = !ch.mono;
            Ok(())
        })
    }

    /// Hot-switches a channel's stereo/mono extraction mode (e.g. `MonoLeft` for Focusrite XLR).
    pub fn set_channel_input_mode(
        &self,
        id: ChannelId,
        mode: InputChannelMode,
    ) -> Result<ChannelState> {
        self.mutate_channel(id, |ch| {
            ch.input_mode = mode;
            Ok(())
        })
    }

    /// Selects which channel's post-DSP audio feeds `MeterSnapshot::selected_spectrum`.
    pub fn set_selected_spectrum_channel(&self, channel_id: Option<ChannelId>) -> Result<()> {
        let _ = self.mutate_state(|state| {
            if let Some(id) = channel_id {
                if !state.channels.iter().any(|c| c.id == id) {
                    return Err(AudTatoError::not_found("channel", id.to_string()));
                }
            }
            state.selected_spectrum_channel = channel_id;
            Ok(())
        })?;
        Ok(())
    }

    /// True when B1 (Stream) resolves to the same physical output device as A1 (Monitor),
    /// signaling a Discord screenshare mic-echo / speaker-feedback risk for the UI.
    pub fn monitor_and_stream_share_device(&self) -> bool {
        let default_out = self.audio.list_devices().ok().and_then(|devs| {
            devs.into_iter()
                .find(|d| d.direction == AudioDirection::Output && d.is_default)
                .map(|d| d.id)
        });
        self.state
            .read()
            .monitor_and_stream_share_device(default_out.as_deref())
    }

    /// Wave Link 2.0-style hide: UI-only, audio is unaffected.
    pub fn set_channel_hidden(&self, id: ChannelId, hidden: bool) -> Result<ChannelState> {
        self.mutate_channel(id, |ch| {
            ch.hidden = hidden;
            Ok(())
        })
    }

    pub fn set_channel_intellipan(
        &self,
        id: ChannelId,
        mut config: IntellipanConfig,
    ) -> Result<ChannelState> {
        validate_intellipan(&config)?;
        config.sync_active_xy();
        self.mutate_channel(id, |ch| {
            ch.intellipan = config;
            Ok(())
        })
    }

    /// Loads a 1-click voice preset (EQ + HPF + gate + comp + limiter). `Custom` only relabels.
    pub fn apply_channel_voice_preset(
        &self,
        id: ChannelId,
        preset: VoicePreset,
    ) -> Result<ChannelState> {
        self.mutate_channel(id, |ch| {
            let (fx, dsp) = apply_voice_preset(preset, &ch.dsp_chain);
            if preset == VoicePreset::Custom {
                ch.simple_fx.preset = VoicePreset::Custom;
            } else {
                ch.simple_fx = fx;
            }
            ch.dsp_chain = dsp;
            Ok(())
        })
    }

    /// Sets the 1-knob Comp/Gate macros; changing them relabels the preset as `Custom`.
    pub fn set_channel_simple_macros(
        &self,
        id: ChannelId,
        comp_amount: f32,
        gate_amount: f32,
    ) -> Result<ChannelState> {
        let fx = SimpleFxConfig {
            preset: VoicePreset::Custom,
            comp_amount,
            gate_amount,
        };
        validate_simple_fx(&fx)?;
        self.mutate_channel(id, |ch| {
            if (ch.simple_fx.comp_amount, ch.simple_fx.gate_amount) != (comp_amount, gate_amount) {
                ch.simple_fx = fx;
            }
            apply_simple_comp_gate(comp_amount, gate_amount, &mut ch.dsp_chain);
            Ok(())
        })
    }

    /// Restores the default studio layout and master buses (engine config is kept).
    pub fn reset_to_default_studio(&self) -> Result<MixerState> {
        let (next_state, revision) = self.mutate_state(|state| {
            let defaults = MixerState::default_studio();
            state.channels = defaults.channels;
            state.master = defaults.master;
            state.custom_mixes = defaults.custom_mixes;
            state.mix_order = defaults.mix_order;
            state.active_profile = None;
            normalize_state(state);
            Ok(state.clone())
        })?;
        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next_state.clone()),
        });
        Ok(next_state)
    }

    pub fn start_recording(&self, source_bus: OutputBus) -> Result<RecorderStatus> {
        self.start_recording_source(source_bus.into(), WavBitDepth::Pcm16)
    }

    pub fn start_recording_source(
        &self,
        source: RecordingSource,
        bit_depth: WavBitDepth,
    ) -> Result<RecorderStatus> {
        if let RecordingSource::Custom { id } = source {
            let exists = self.state.read().custom_mixes.iter().any(|m| m.id == id);
            if !exists {
                return Err(AudTatoError::NotFound {
                    entity: "custom_mix",
                    id: id.to_string(),
                });
            }
        }
        self.audio.start_recording_source(source, bit_depth)
    }

    /// Detaches any isolated per-app channels pointing at `device_id`, e.g. right after switching
    /// Windows Default Playback to a dedicated System virtual sink so isolated apps never bleed.
    pub fn clear_isolated_apps_on_device(&self, device_id: &str) -> Result<()> {
        let id = device_id.trim();
        if id.is_empty() {
            return Ok(());
        }
        let mut detached = Vec::new();
        let _ = self.mutate_state(|state| {
            detached = detach_isolated_apps_from_device(state, id);
            Ok(())
        })?;
        for src in &detached {
            self.release_isolated_source(src);
        }
        Ok(())
    }

    pub fn stop_recording(&self) -> Result<RecorderStatus> {
        self.audio.stop_recording()
    }

    pub fn recorder_status(&self) -> RecorderStatus {
        self.audio.recorder_status()
    }

    pub fn sound_pads(&self) -> Vec<SoundPad> {
        self.sound_pads.read().clone()
    }

    /// Replaces the soundboard layout (every pad validated, ids unique).
    pub fn set_sound_pads(&self, pads: Vec<SoundPad>) -> Result<()> {
        if pads.len() > MAX_SOUND_PADS {
            return Err(AudTatoError::LimitExceeded {
                resource: "sound pads",
                max: MAX_SOUND_PADS,
            });
        }
        let mut ids = HashSet::new();
        for pad in &pads {
            validate_sound_pad(pad)?;
            if !ids.insert(pad.id.as_str()) {
                return Err(AudTatoError::validation("sound_pad.id", "must be unique"));
            }
        }
        *self.sound_pads.write() = pads;
        // Not a mixer mutation (no revision bump), but subscribers such as the
        // autosave thread must learn that persisted state changed.
        let state = self.state_snapshot();
        self.emit(MixerEvent::StateUpdated {
            revision: state.revision,
            state: Box::new(state),
        });
        Ok(())
    }

    pub fn trigger_sound_pad(&self, id: &str) -> Result<()> {
        let pad = self
            .sound_pads
            .read()
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| AudTatoError::not_found("sound pad", id))?;
        self.audio.trigger_sound_pad(&pad)
    }

    pub fn stop_soundboard(&self) {
        self.audio.stop_soundboard();
    }

    /// Monitor-only preview of a WAV file (recorder playback).
    pub fn play_wav_file(&self, path: &Path) -> Result<()> {
        self.audio.play_wav_file(path)
    }

    /// Last scanned plugin catalog, `None` until the first scan.
    pub fn plugin_catalog(&self) -> Option<Vec<PluginDescriptor>> {
        self.plugin_catalog.read().clone()
    }

    pub fn set_plugin_catalog(&self, catalog: Vec<PluginDescriptor>) {
        *self.plugin_catalog.write() = Some(catalog);
    }

    /// Extra folders (beyond the defaults) searched by plugin scans.
    pub fn plugin_scan_dirs(&self) -> Vec<String> {
        self.plugin_scan_dirs.read().clone()
    }

    pub fn set_plugin_scan_dirs(&self, dirs: Vec<String>) {
        *self.plugin_scan_dirs.write() = dirs;
    }

    /// Adds a scanned plugin (looked up by catalog id) to the end of the channel's FX chain.
    /// Only catalog entries are accepted, so clients cannot make the host load arbitrary DLLs.
    pub fn add_channel_plugin_by_id(
        &self,
        channel_id: ChannelId,
        plugin_id: &str,
    ) -> Result<ChannelState> {
        let plugin = self
            .plugin_catalog
            .read()
            .iter()
            .flatten()
            .find(|p| p.id == plugin_id)
            .cloned()
            .ok_or_else(|| AudTatoError::not_found("plugin", plugin_id))?;
        self.add_channel_plugin(channel_id, plugin)
    }

    /// Opens the native editor window of a plugin slot.
    pub fn open_plugin_editor(&self, channel_id: ChannelId, slot_id: Uuid) -> Result<()> {
        let ch = self.get_channel(channel_id)?;
        plugin_index(&ch, slot_id)?;
        self.audio.open_plugin_editor(channel_id, slot_id)
    }

    /// Sets a slot's `enabled` flag and/or normalized parameters in one state update.
    pub fn update_channel_plugin(
        &self,
        channel_id: ChannelId,
        slot_id: Uuid,
        enabled: Option<bool>,
        params: &[(u32, f32)],
    ) -> Result<ChannelState> {
        for (_, normalized) in params {
            validate_range("normalized", *normalized, 0.0, 1.0)?;
        }
        self.mutate_channel(channel_id, |ch| {
            let idx = plugin_index(ch, slot_id)?;
            let slot = &mut ch.plugins[idx];
            if let Some(enabled) = enabled {
                slot.enabled = enabled;
            }
            for (id, normalized) in params {
                set_slot_param(slot, *id, *normalized)?;
            }
            Ok(())
        })
    }

    pub fn update_channel_dsp(&self, id: ChannelId, dsp: DspChainConfig) -> Result<ChannelState> {
        validate_dsp_chain(&dsp)?;
        self.update_channel(
            id,
            ChannelPatch {
                dsp_chain: Some(dsp),
                ..Default::default()
            },
        )
    }

    pub fn set_channel_spatial(
        &self,
        id: ChannelId,
        config: SpatialConfig,
    ) -> Result<ChannelState> {
        validate_spatial(&config)?;
        self.mutate_channel(id, |ch| {
            ch.dsp_chain.spatial = config;
            Ok(())
        })
    }

    pub fn apply_channel_spatial_preset(
        &self,
        id: ChannelId,
        preset: SpatialPreset,
    ) -> Result<ChannelState> {
        self.set_channel_spatial(id, preset.to_spatial_config())
    }

    /// Updates a channel's live speaker anti-feedback and karaoke shield settings.
    pub fn set_channel_anti_feedback(
        &self,
        id: ChannelId,
        config: AntiFeedbackConfig,
    ) -> Result<ChannelState> {
        validate_anti_feedback(&config)?;
        self.mutate_channel(id, |ch| {
            ch.dsp_chain.anti_feedback = config;
            if config.enabled {
                ch.dsp_chain.dsp_bypass = false;
            }
            Ok(())
        })
    }

    pub fn delete_channel(&self, id: ChannelId) -> Result<()> {
        let (removed_source, revision) = self.mutate_state(|state| {
            let idx = state
                .channels
                .iter()
                .position(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            let removed = state.channels.remove(idx);
            if state.selected_spectrum_channel == Some(id) {
                state.selected_spectrum_channel = None;
            }
            for (i, ch) in state.channels.iter_mut().enumerate() {
                ch.order = i;
            }
            Ok(removed.source)
        })?;

        self.release_isolated_source(&removed_source);
        self.emit(MixerEvent::ChannelDeleted {
            revision,
            channel_id: id,
        });
        Ok(())
    }

    pub fn reorder_channels(&self, ordered_ids: Vec<ChannelId>) -> Result<Vec<ChannelState>> {
        let (reordered, revision) = self.mutate_state(|state| {
            if ordered_ids.len() != state.channels.len() {
                return Err(AudTatoError::validation(
                    "order",
                    "must contain every existing channel id exactly once",
                ));
            }
            let unique: HashSet<ChannelId> = ordered_ids.iter().copied().collect();
            if unique.len() != ordered_ids.len() {
                return Err(AudTatoError::validation(
                    "order",
                    "contains duplicate channel ids",
                ));
            }

            let mut by_id: HashMap<ChannelId, ChannelState> =
                state.channels.drain(..).map(|c| (c.id, c)).collect();
            let mut next = Vec::with_capacity(ordered_ids.len());
            for (idx, id) in ordered_ids.iter().enumerate() {
                let mut ch = by_id
                    .remove(id)
                    .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
                ch.order = idx;
                next.push(ch);
            }
            state.channels = next.clone();
            Ok(next)
        })?;

        self.emit(MixerEvent::ChannelsReordered {
            revision,
            order: ordered_ids,
        });
        Ok(reordered)
    }

    pub fn update_bus(&self, bus: OutputBus, patch: BusPatch) -> Result<MasterBusState> {
        self.update_banana_bus(bus.into(), patch)
    }

    /// Updates any A1/A2/A3/B1/B2 master bus (`monitor_output_mix` applies regardless of bus).
    pub fn update_banana_bus(&self, bus: BananaBus, patch: BusPatch) -> Result<MasterBusState> {
        validate_bus_patch(&patch)?;

        let mut released_isolated: Vec<AudioSource> = Vec::new();
        let mut cleared_loopbacks = 0usize;
        let ((master, state_after), revision) = self.mutate_state(|state| {
            let target = state.master.bus_mut(bus);
            if let Some(gain_db) = patch.gain_db {
                target.gain_db = gain_db;
                target.sync_linear_gain();
            }
            if let Some(muted) = patch.muted {
                target.muted = muted;
            }
            if let Some(device_id) = patch.output_device_id {
                let trimmed = device_id.trim();
                target.output_device_id = if trimmed.is_empty() {
                    None
                } else {
                    Some(trimmed.to_owned())
                };
                if !trimmed.is_empty() {
                    released_isolated = detach_isolated_apps_from_device(state, trimmed);
                    cleared_loopbacks = detach_loopback_channels_from_device(state, trimmed);
                }
            }
            if let Some(audition) = patch.monitor_output_mix {
                state.master.monitor_output_mix = audition;
                state.master.audition_mode = audition.into();
                state.master.audition_custom_mix_id = None;
            }
            if let Some(mode) = patch.audition_mode {
                state.master.audition_mode = mode;
                state.master.monitor_output_mix = mode.to_output_bus();
                state.master.audition_custom_mix_id = None;
            }
            if let Some(dual) = patch.dual_output_mode {
                state.master.dual_output_mode = dual;
            }
            if let Some(mirror) = patch.dual_output_mirror_audition {
                state.master.dual_output_mirror_audition = mirror;
            }
            let detached_state =
                (!released_isolated.is_empty() || cleared_loopbacks > 0).then(|| state.clone());
            Ok((state.master.clone(), detached_state))
        })?;

        for src in &released_isolated {
            self.release_isolated_source(src);
        }
        if let Some(mut next_state) = state_after {
            next_state.revision = revision;
            self.emit(MixerEvent::StateUpdated {
                revision,
                state: Box::new(next_state),
            });
        }
        self.emit(MixerEvent::MasterUpdated {
            revision,
            master: Box::new(master.clone()),
        });
        Ok(master)
    }

    pub fn set_monitor_output_mix(&self, target: OutputBus) -> Result<MasterBusState> {
        self.set_audition_mode(target.into())
    }

    /// Selects which mix is auditioned (`Monitor`, `Stream`, or non-doubling `Both`),
    /// keeping legacy `monitor_output_mix` in sync and clearing any custom-mix audition target.
    pub fn set_audition_mode(&self, mode: AuditionMode) -> Result<MasterBusState> {
        self.update_bus(
            OutputBus::Monitor,
            BusPatch {
                audition_mode: Some(mode),
                ..Default::default()
            },
        )
    }

    /// Selects a dynamic custom mix as the active "Listening to" target.
    pub fn set_audition_custom_mix(&self, mix_id: MixId) -> Result<MasterBusState> {
        let (master, revision) = self.mutate_state(|state| {
            if !state.custom_mixes.iter().any(|m| m.id == mix_id) {
                return Err(AudTatoError::not_found("mix", mix_id.to_string()));
            }
            state.master.audition_custom_mix_id = Some(mix_id);
            Ok(state.master.clone())
        })?;
        self.emit(MixerEvent::MasterUpdated {
            revision,
            master: Box::new(master.clone()),
        });
        Ok(master)
    }

    /// Selects any listening target: `Monitor`, `Stream`, `Both`, or `Custom { id }`.
    pub fn set_audition_target(&self, target: AuditionTarget) -> Result<MasterBusState> {
        match target {
            AuditionTarget::Monitor => self.set_audition_mode(AuditionMode::Monitor),
            AuditionTarget::Stream => self.set_audition_mode(AuditionMode::Stream),
            AuditionTarget::Both => self.set_audition_mode(AuditionMode::Both),
            AuditionTarget::Custom { id } => self.set_audition_custom_mix(id),
        }
    }

    /// Selects active physical output(s) when Dual Output mirroring is enabled (`Primary`, `Secondary`, `Both`).
    pub fn set_dual_output_mode(&self, mode: DualOutputMode) -> Result<MasterBusState> {
        self.update_bus(
            OutputBus::Monitor,
            BusPatch {
                dual_output_mode: Some(mode),
                ..Default::default()
            },
        )
    }

    /// Enables or disables A2 audition mirroring (`true` for Headset/IEM + Speakers, `false` for Voicemeeter A2).
    pub fn set_dual_output_mirror(&self, enabled: bool) -> Result<MasterBusState> {
        self.update_bus(
            OutputBus::Monitor,
            BusPatch {
                dual_output_mirror_audition: Some(enabled),
                ..Default::default()
            },
        )
    }

    /// Toggles Voicemeeter independent-bus mode cleanly with zero cross-mode audio bleed.
    pub fn set_voicemeeter_mode(&self, enabled: bool) -> Result<MasterBusState> {
        let (master, revision) = self.mutate_state(|state| {
            state.master.voicemeeter_mode = enabled;
            state.master.dual_output_mirror_audition = !enabled;
            if !enabled {
                state.master.audition_custom_mix_id = None;
                state.master.audition_mode = AuditionMode::Monitor;
                state.master.monitor_output_mix = OutputBus::Monitor;
            }
            Ok(state.master.clone())
        })?;
        self.emit(MixerEvent::MasterUpdated {
            revision,
            master: Box::new(master.clone()),
        });
        Ok(master)
    }

    pub fn switch_output_device(
        &self,
        bus: OutputBus,
        device_id: Option<String>,
    ) -> Result<MasterBusState> {
        self.update_bus(
            bus,
            BusPatch {
                output_device_id: Some(device_id.unwrap_or_default()),
                ..Default::default()
            },
        )
    }

    pub fn reconfigure_engine(&self, config: AudioEngineConfig) -> Result<AudioEngineConfig> {
        validate_engine_config(&config)?;

        let (snapshot, revision) = {
            let mut guard = self.state.write();
            let mut candidate = guard.clone();
            candidate.engine = config;
            candidate.revision = candidate.revision.wrapping_add(1);
            self.audio.reconfigure(&config, &candidate)?;
            let rev = candidate.revision;
            *guard = candidate.clone();
            (candidate, rev)
        };

        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(snapshot),
        });
        Ok(config)
    }

    pub fn list_profiles(&self) -> Result<Vec<ProfileSummary>> {
        self.profiles.list_profiles()
    }

    pub fn save_profile(&self, raw_name: &str) -> Result<ProfileSummary> {
        let name = validate_profile_name(raw_name)?;
        let snapshot = self.state.read().to_snapshot();
        let profile = Profile {
            name: name.clone(),
            updated_at_ms: unix_timestamp_ms(),
            snapshot,
        };
        let summary = ProfileSummary::from(&profile);
        self.profiles.save_profile(profile)?;

        let mut guard = self.state.write();
        guard.active_profile = Some(name);
        Ok(summary)
    }

    pub fn activate_profile(&self, raw_name: &str) -> Result<MixerState> {
        let name = validate_profile_name(raw_name)?;
        let profile = self
            .profiles
            .get_profile(&name)?
            .ok_or_else(|| AudTatoError::not_found("profile", name.clone()))?;
        validate_mixer_snapshot(&profile.snapshot)?;

        let (next_state, revision) = self.mutate_state(|state| {
            state.channels = profile.snapshot.channels;
            state.master = profile.snapshot.master;
            state.engine = profile.snapshot.engine;
            state.custom_mixes = profile.snapshot.custom_mixes;
            state.mix_order = profile.snapshot.mix_order;
            state.active_profile = Some(profile.name.clone());
            normalize_state(state);
            Ok(state.clone())
        })?;

        self.emit(MixerEvent::ProfileActivated {
            revision,
            name: profile.name,
        });
        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next_state.clone()),
        });
        Ok(next_state)
    }

    pub fn delete_profile(&self, raw_name: &str) -> Result<()> {
        let name = validate_profile_name(raw_name)?;
        if !self.profiles.delete_profile(&name)? {
            return Err(AudTatoError::not_found("profile", name));
        }

        let mut guard = self.state.write();
        if guard.active_profile.as_deref() == Some(name.as_str()) {
            guard.active_profile = None;
        }
        Ok(())
    }

    /// Case-insensitively looks up a saved profile and returns its snapshot without activating it.
    pub fn find_profile_snapshot(&self, name: &str) -> Result<Option<MixerSnapshot>> {
        let target = name.trim();
        if target.is_empty() {
            return Ok(None);
        }
        let Some(matched) = self
            .profiles
            .list_profiles()?
            .into_iter()
            .find(|p| p.name.eq_ignore_ascii_case(target))
        else {
            return Ok(None);
        };
        Ok(self
            .profiles
            .get_profile(&matched.name)?
            .map(|p| p.snapshot))
    }

    /// Exports all persisted profiles with full mixer snapshots for backup portability.
    pub fn export_profiles(&self) -> Result<Vec<Profile>> {
        let summaries = self.profiles.list_profiles()?;
        let mut profiles = Vec::with_capacity(summaries.len());
        for summary in summaries {
            if let Some(profile) = self.profiles.get_profile(&summary.name)? {
                profiles.push(profile);
            }
        }
        Ok(profiles)
    }

    /// Validates and persists a single imported profile (stripping stale application PIDs).
    pub fn import_profile(&self, mut profile: Profile) -> Result<ProfileSummary> {
        profile.name = validate_profile_name(&profile.name)?;
        for ch in &mut profile.snapshot.channels {
            if let AudioSource::Application { pid, .. } = &mut ch.source {
                *pid = None;
            }
        }
        validate_mixer_snapshot(&profile.snapshot)?;
        if profile.updated_at_ms == 0 {
            profile.updated_at_ms = unix_timestamp_ms();
        }
        let summary = ProfileSummary::from(&profile);
        self.profiles.save_profile(profile)?;
        Ok(summary)
    }

    /// Atomically swaps workspace channels, master, custom mixes, and mix order from `snapshot`
    /// while keeping `state.engine` intact, resetting `selected_spectrum_channel`, and releasing
    /// only displaced isolated app endpoints not identically present in `snapshot`.
    pub fn replace_mixer_snapshot(
        &self,
        snapshot: MixerSnapshot,
        active_profile: Option<String>,
    ) -> Result<MixerState> {
        validate_mixer_snapshot(&snapshot)?;
        let incoming_isolated: HashSet<(String, String)> = snapshot
            .channels
            .iter()
            .filter_map(|c| isolated_source_key(&c.source))
            .collect();

        let ((mut next_state, displaced_isolated), revision) = self.mutate_state(|state| {
            let displaced: Vec<AudioSource> = state
                .channels
                .iter()
                .filter(|c| {
                    c.source.is_isolated()
                        && !isolated_source_key(&c.source)
                            .is_some_and(|k| incoming_isolated.contains(&k))
                })
                .map(|c| c.source.clone())
                .collect();
            state.channels = snapshot.channels;
            state.master = snapshot.master;
            state.custom_mixes = snapshot.custom_mixes;
            state.mix_order = snapshot.mix_order;
            state.selected_spectrum_channel = None;
            state.active_profile = active_profile;
            normalize_state(state);
            Ok((state.clone(), displaced))
        })?;
        next_state.revision = revision;

        for src in &displaced_isolated {
            self.release_isolated_source(src);
        }

        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next_state.clone()),
        });
        Ok(next_state)
    }

    /// Non-destructively imports a Voicemeeter / Banana / Potato `.xml` profile:
    /// backs up the current live mix as `"Before Voicemeeter Import"` (once), saves the imported
    /// mix as a new profile, activates it on the live audio engine, and broadcasts updates.
    pub fn import_voicemeeter_xml(
        &self,
        xml: &str,
        profile_name: &str,
    ) -> Result<VoicemeeterImportSummary> {
        const BACKUP_PROFILE: &str = "Before Voicemeeter Import";

        let devices = self.audio.list_devices()?;
        let parsed = parse_voicemeeter_xml(xml, &devices)?;

        let (engine, live_snapshot, old_isolated) = {
            let guard = self.state.read();
            let isolated: Vec<AudioSource> = guard
                .channels
                .iter()
                .filter(|c| c.source.is_isolated())
                .map(|c| c.source.clone())
                .collect();
            (guard.engine, guard.to_snapshot(), isolated)
        };

        let candidate_snapshot = MixerSnapshot {
            channels: parsed.channels.clone(),
            master: parsed.master.clone(),
            engine,
            custom_mixes: parsed.custom_mixes.clone(),
            mix_order: parsed.mix_order.clone(),
        };
        validate_mixer_snapshot(&candidate_snapshot)?;

        let existing_profiles = self.profiles.list_profiles()?;
        let has_backup = existing_profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(BACKUP_PROFILE));
        let mut taken: Vec<String> = existing_profiles.into_iter().map(|p| p.name).collect();
        if !has_backup {
            self.profiles.save_profile(Profile {
                name: BACKUP_PROFILE.to_owned(),
                updated_at_ms: unix_timestamp_ms(),
                snapshot: live_snapshot,
            })?;
            taken.push(BACKUP_PROFILE.to_owned());
        }

        let base_name = sanitize_profile_base_name(profile_name);
        let deduped = unique_channel_name(&base_name, taken.iter().map(String::as_str));
        let final_name = validate_profile_name(&deduped)?;

        let (mut next_state, revision) = self.mutate_state(|state| {
            state.channels = parsed.channels;
            state.master = parsed.master;
            state.custom_mixes = parsed.custom_mixes;
            state.mix_order = parsed.mix_order;
            state.selected_spectrum_channel = None;
            state.active_profile = Some(final_name.clone());
            normalize_state(state);
            Ok(state.clone())
        })?;
        next_state.revision = revision;

        for src in &old_isolated {
            self.release_isolated_source(src);
        }

        self.profiles.save_profile(Profile {
            name: final_name.clone(),
            updated_at_ms: unix_timestamp_ms(),
            snapshot: next_state.to_snapshot(),
        })?;

        self.emit(MixerEvent::ProfileActivated {
            revision,
            name: final_name.clone(),
        });
        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next_state),
        });

        Ok(VoicemeeterImportSummary {
            profile_name: final_name,
            strips_imported: parsed.strips_imported,
            buses_imported: parsed.buses_imported,
            matched_devices: parsed.matched_devices,
            unmatched_devices: parsed.unmatched_devices,
            mic_dsp_imported: parsed.mic_dsp_imported,
            auto_wired_mic_output: parsed.auto_wired_mic_output,
            patch_insert_strips: parsed.patch_insert_strips,
        })
    }

    /// Switches cleanly to the full Voicemeeter Potato preset (`A1`–`A5`, `B1`–`B3`), backing up
    /// the current live mix once as `"Before Voicemeeter Potato"` and saving `"Voicemeeter Potato"`.
    pub fn apply_voicemeeter_potato_preset(&self) -> Result<MixerState> {
        const BACKUP_PROFILE: &str = "Before Voicemeeter Potato";
        const POTATO_PROFILE: &str = "Voicemeeter Potato";

        let devices = self.audio.list_devices()?;
        let preset = MixerState::voicemeeter_potato_preset(&devices);

        let (engine, live_snapshot, old_isolated) = {
            let guard = self.state.read();
            let isolated: Vec<AudioSource> = guard
                .channels
                .iter()
                .filter(|c| c.source.is_isolated())
                .map(|c| c.source.clone())
                .collect();
            (guard.engine, guard.to_snapshot(), isolated)
        };

        let candidate_snapshot = MixerSnapshot {
            channels: preset.channels.clone(),
            master: preset.master.clone(),
            engine,
            custom_mixes: preset.custom_mixes.clone(),
            mix_order: preset.mix_order.clone(),
        };
        validate_mixer_snapshot(&candidate_snapshot)?;

        let has_backup = self
            .profiles
            .list_profiles()?
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(BACKUP_PROFILE));
        if !has_backup {
            self.profiles.save_profile(Profile {
                name: BACKUP_PROFILE.to_owned(),
                updated_at_ms: unix_timestamp_ms(),
                snapshot: live_snapshot,
            })?;
        }

        let (mut next_state, revision) = self.mutate_state(|state| {
            state.channels = preset.channels;
            state.master = preset.master;
            state.custom_mixes = preset.custom_mixes;
            state.mix_order = preset.mix_order;
            state.selected_spectrum_channel = None;
            state.active_profile = Some(POTATO_PROFILE.to_owned());
            normalize_state(state);
            Ok(state.clone())
        })?;
        next_state.revision = revision;

        for src in &old_isolated {
            self.release_isolated_source(src);
        }

        self.profiles.save_profile(Profile {
            name: POTATO_PROFILE.to_owned(),
            updated_at_ms: unix_timestamp_ms(),
            snapshot: next_state.to_snapshot(),
        })?;

        self.emit(MixerEvent::ProfileActivated {
            revision,
            name: POTATO_PROFILE.to_owned(),
        });
        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next_state.clone()),
        });

        Ok(next_state)
    }

    pub fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
        self.audio.list_audio_apps()
    }

    pub fn list_endpoint_app_sessions(&self) -> Result<Vec<EndpointAppSession>> {
        self.audio.list_endpoint_app_sessions()
    }

    pub fn set_app_session_volume(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        volume: f32,
    ) -> Result<()> {
        let endpoint_id = validate_ident("endpoint_id", endpoint_id)?;
        let process_name = validate_ident("process_name", process_name)?;
        validate_range("volume", volume, 0.0, 1.0)?;
        self.audio
            .set_app_session_volume(&endpoint_id, &process_name, pid, volume)
    }

    pub fn set_app_session_mute(
        &self,
        endpoint_id: &str,
        process_name: &str,
        pid: Option<u32>,
        muted: bool,
    ) -> Result<()> {
        let endpoint_id = validate_ident("endpoint_id", endpoint_id)?;
        let process_name = validate_ident("process_name", process_name)?;
        self.audio
            .set_app_session_mute(&endpoint_id, &process_name, pid, muted)
    }

    /// Diagnoses virtual sink availability, single-interface overlap risks, and duplicate/feedback
    /// loopback conflicts on the live mixer state.
    pub fn routing_diagnostics(&self) -> Result<RoutingDiagnostics> {
        let devices = self.audio.list_devices()?;
        let status = self.audio.status();
        let guard = self.state.read();
        Ok(analyze_routing_diagnostics_with_status(
            &guard,
            &devices,
            Some(&status),
        ))
    }

    /// Enables or disables one-click Discord Stream Safe protection:
    /// - Keeps voice-chat strips (Discord/Teams/Zoom) out of `Stream Mix` (`B1`) and `MicFX`.
    /// - Keeps non-Mic strips out of `MicFX`-named virtual mic mixes.
    /// - Guards overlapping `DefaultSystemLoopback` (`System`) when per-app channels are active.
    /// - Prefers Exclusive Monitor (`A1`) so AudTato's output stays hidden from Discord's whole-screen
    ///   capture; falls back to direct Discord passthrough on Shared-only endpoints.
    pub fn set_discord_stream_safe(&self, enabled: bool) -> Result<DiscordStreamSafeSummary> {
        if !enabled {
            self.mutate_and_broadcast(|state| {
                state.master.discord_stream_safe = false;
                Ok(())
            })?;
            let status = self.audio.status();
            return Ok(DiscordStreamSafeSummary {
                enabled: false,
                exclusive_monitor_active: status.exclusive_active,
                direct_discord_passthrough: false,
                voice_channels_protected: 0,
                system_overlap_resolved: false,
                notes: vec!["Discord Stream Safe protection turned off.".into()],
            });
        }

        let devices = self.audio.list_devices()?;
        let status = self.audio.status();
        let exclusive_active = status.exclusive_active;
        let mut to_release: Vec<AudioSource> = Vec::new();

        let summary = self.mutate_and_broadcast(|state| {
            state.master.discord_stream_safe = true;
            let mut voice_protected = 0usize;
            let mic_mix_ids: Vec<(MixId, String)> = state
                .custom_mixes
                .iter()
                .filter(|m| is_mic_or_stream_mix_name(&m.name))
                .map(|m| (m.id, m.name.to_ascii_lowercase()))
                .collect();

            for ch in &mut state.channels {
                if is_voice_chat_channel(ch) {
                    let mut touched = false;
                    if ch.route_to_stream {
                        ch.set_route(BananaBus::B1, false);
                        touched = true;
                    }
                    for &(mix_id, _) in &mic_mix_ids {
                        if let Some(send) = ch.custom_sends.iter_mut().find(|s| s.mix_id == mix_id)
                        {
                            if send.routed {
                                send.routed = false;
                                touched = true;
                            }
                        }
                    }
                    if !exclusive_active {
                        if let AudioSource::Application {
                            isolated_device_id: Some(_),
                            ..
                        } = &ch.source
                        {
                            to_release.push(ch.source.clone());
                            if let AudioSource::Application {
                                isolated_device_id,
                                isolated_device_name,
                                ..
                            } = &mut ch.source
                            {
                                *isolated_device_id = None;
                                *isolated_device_name = None;
                            }
                            touched = true;
                        }
                        for bus in [BananaBus::A1, BananaBus::A2, BananaBus::A3, BananaBus::B2] {
                            if ch.bus_routes.get(bus) {
                                ch.set_route(bus, false);
                                touched = true;
                            }
                        }
                    }
                    if touched {
                        voice_protected += 1;
                    }
                } else if ch.kind != ChannelKind::Mic {
                    for &(mix_id, ref lower_name) in &mic_mix_ids {
                        if lower_name.contains("mic") {
                            if let Some(send) =
                                ch.custom_sends.iter_mut().find(|s| s.mix_id == mix_id)
                            {
                                send.routed = false;
                            }
                        }
                    }
                }
            }

            let system_overlap_resolved = guard_unisolated_system_overlap(state, &devices);
            let mut notes = Vec::new();
            if exclusive_active {
                notes.push("Exclusive Monitor is active: Discord peer voices stay private in your headset during whole-screen shares.".into());
            } else {
                notes.push("Shared-only audio device detected: enabled direct Discord passthrough so Discord's own exclusion hides peer voices on full-screen shares.".into());
            }
            if voice_protected > 0 {
                notes.push(format!(
                    "Protected {voice_protected} voice channel(s) against stream feedback."
                ));
            }
            if system_overlap_resolved {
                notes.push("Muted overlapping System loopback routes so games don't double into Discord/Stream.".into());
            }

            Ok(DiscordStreamSafeSummary {
                enabled: true,
                exclusive_monitor_active: exclusive_active,
                direct_discord_passthrough: !exclusive_active,
                voice_channels_protected: voice_protected,
                system_overlap_resolved,
                notes,
            })
        })?;

        for src in &to_release {
            self.release_isolated_source(src);
        }

        Ok(summary)
    }

    /// Atomically clears duplicate/output-conflict loopback sources and guards un-isolated
    /// `DefaultSystemLoopback` overlap with per-app channels.
    pub fn fix_routing_conflicts(&self) -> Result<usize> {
        let devices = self.audio.list_devices()?;
        {
            let guard = self.state.read();
            let diag = analyze_routing_diagnostics(&guard, &devices);
            if diag.duplicate_loopback_channels.is_empty()
                && diag.output_loopback_conflicts.is_empty()
                && !diag.system_overlap_warning
            {
                return Ok(0);
            }
        }

        self.mutate_and_broadcast(|state| {
            let diag = analyze_routing_diagnostics(state, &devices);
            let clear_ids: HashSet<ChannelId> = diag
                .duplicate_loopback_channels
                .iter()
                .chain(diag.output_loopback_conflicts.iter())
                .copied()
                .collect();
            let mut fixes = 0usize;
            for ch in &mut state.channels {
                if clear_ids.contains(&ch.id) && ch.source != AudioSource::None {
                    ch.set_source(AudioSource::None);
                    fixes += 1;
                }
            }
            if guard_unisolated_system_overlap(state, &devices) {
                fixes += collect_system_loopback_channels(state).len();
            }
            Ok(fixes)
        })
    }

    /// Splits running audio apps onto separate mixer channels (reusing matching empty strips first,
    /// isolating onto virtual sinks when available, staying echo-safe off A1 when un-isolated, and
    /// guarding `System` against doubling apps on `Stream Mix`).
    pub fn auto_separate_apps(&self) -> Result<AutoSeparateSummary> {
        let raw_apps = self.audio.list_audio_apps()?;
        let mut seen_stems = HashSet::new();
        let mut apps = Vec::new();
        for app in raw_apps {
            if app.pid == 0 || app.process_name.trim().is_empty() {
                continue;
            }
            if seen_stems.insert(process_stem_key(&app.process_name)) {
                apps.push(app);
            }
        }

        let has_active = apps.iter().any(|a| a.has_active_audio_session);
        let candidates: Vec<AudioAppInfo> = if has_active {
            apps.into_iter()
                .filter(|a| a.has_active_audio_session)
                .collect()
        } else {
            apps.into_iter()
                .filter(|a| {
                    is_known_audio_app(&a.process_name)
                        && infer_channel_kind_for_app(&a.process_name) != ChannelKind::Custom
                })
                .take(4)
                .collect()
        };

        let sys_was_routed = self.state.read().channels.iter().any(|c| {
            c.source == AudioSource::DefaultSystemLoopback
                && (c.route_to_monitor || c.route_to_stream)
        });
        let mut summary = AutoSeparateSummary::default();
        for app in candidates {
            let app_stem = process_stem_key(&app.process_name);
            let snapshot = self.state.read().clone();
            let already_bound = snapshot.channels.iter().any(|c| {
                matches!(
                    &c.source,
                    AudioSource::Application { process_name, .. }
                        if process_stem_key(process_name) == app_stem
                )
            });
            if already_bound {
                summary.skipped_already_bound += 1;
                continue;
            }

            let inferred_kind = infer_channel_kind_for_app(&app.process_name);
            let matching_empty = snapshot
                .channels
                .iter()
                .find(|c| !c.hidden && c.source == AudioSource::None && c.kind == inferred_kind)
                .or_else(|| {
                    snapshot.channels.iter().find(|c| {
                        !c.hidden
                            && c.source == AudioSource::None
                            && (c.kind == ChannelKind::Aux
                                || c.name.to_ascii_lowercase().contains("vaio"))
                    })
                });

            if let Some(ch) = matching_empty {
                let bound = self.set_channel_source(
                    ch.id,
                    AudioSource::Application {
                        process_name: app.process_name.clone(),
                        pid: Some(app.pid),
                        isolated_device_id: None,
                        isolated_device_name: None,
                    },
                )?;
                summary.bound_existing_channels += 1;
                if bound.source.is_isolated() {
                    summary.isolated_count += 1;
                } else {
                    summary.unisolated_count += 1;
                }
                summary
                    .assigned_apps
                    .push(clean_app_channel_name(&app.display_name, &app.process_name));
            } else if snapshot.channels.len() < MAX_CHANNELS {
                let created = self.create_app_channel(app)?;
                summary.created_channels += 1;
                if created.source.is_isolated() {
                    summary.isolated_count += 1;
                } else {
                    summary.unisolated_count += 1;
                }
                summary.assigned_apps.push(created.name);
            }
        }

        let devices = self.audio.list_devices()?;
        let diag = self.routing_diagnostics()?;
        summary.single_interface_mode = diag.single_interface_mode;

        if !diag.system_isolated {
            let (guarded_state, revision) = self.mutate_state(|state| {
                let changed = guard_unisolated_system_overlap(state, &devices);
                Ok(changed.then(|| state.clone()))
            })?;
            if let Some(mut next_state) = guarded_state {
                next_state.revision = revision;
                self.emit(MixerEvent::StateUpdated {
                    revision,
                    state: Box::new(next_state),
                });
                summary.system_overlap_guarded = true;
            } else if sys_was_routed {
                let guard = self.state.read();
                let has_app = guard
                    .channels
                    .iter()
                    .any(|c| matches!(c.source, AudioSource::Application { .. }));
                let sys_still_routed = guard.channels.iter().any(|c| {
                    c.source == AudioSource::DefaultSystemLoopback
                        && (c.route_to_monitor || c.route_to_stream)
                });
                if has_app && !sys_still_routed {
                    summary.system_overlap_guarded = true;
                }
            }
        }

        Ok(summary)
    }

    /// Rebinds a channel's capture source; automatically isolates app sources onto a free
    /// virtual sink when available and resets any previously isolated app back to OS default.
    pub fn set_channel_source(&self, id: ChannelId, source: AudioSource) -> Result<ChannelState> {
        let source = validate_audio_source(&source)?;
        let existing = self.get_channel(id)?;
        validate_source_conflicts(&self.state.read(), Some(id), &source)?;
        let old_source = existing.source.clone();
        let was_isolated = source.is_isolated();
        let resolved = self.try_isolate_source(source, existing.kind, Some(id));
        let newly_isolated = !was_isolated && resolved.is_isolated();
        let rollback = newly_isolated.then(|| resolved.clone());
        let is_app = matches!(resolved, AudioSource::Application { .. });
        let devices = if is_app {
            self.audio.list_devices().unwrap_or_default()
        } else {
            Vec::new()
        };

        let res = self.mutate_state(|state| {
            validate_source_conflicts(state, Some(id), &resolved)?;
            let updated_ch = {
                let ch = state
                    .channels
                    .iter_mut()
                    .find(|c| c.id == id)
                    .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
                ch.set_source(resolved);
                apply_app_source_echo_safe_routes(ch);
                ch.clone()
            };
            let guarded_sys = if is_app && guard_unisolated_system_overlap(state, &devices) {
                collect_system_loopback_channels(state)
            } else {
                Vec::new()
            };
            Ok((updated_ch, guarded_sys))
        });
        match res {
            Ok(((updated, guarded_sys), revision)) => {
                if old_source.is_isolated() && old_source != updated.source {
                    self.release_isolated_source(&old_source);
                }
                self.emit(MixerEvent::ChannelUpdated {
                    revision,
                    channel: Box::new(updated.clone()),
                });
                for sys_ch in guarded_sys {
                    self.emit(MixerEvent::ChannelUpdated {
                        revision,
                        channel: Box::new(sys_ch),
                    });
                }
                Ok(updated)
            }
            Err(err) => {
                if let Some(src) = rollback {
                    self.release_isolated_source(&src);
                }
                Err(err)
            }
        }
    }

    pub fn rename_channel(&self, id: ChannelId, name: &str) -> Result<ChannelState> {
        let name = validate_name("name", name)?;
        self.mutate_channel(id, |ch| {
            ch.name = name;
            Ok(())
        })
    }

    /// Renames a built-in mix column (`My Mix` / `Stream Mix`) to a trimmed label (`<= 40` chars).
    pub fn rename_builtin_mix(&self, bus: OutputBus, name: String) -> Result<MixerState> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(AudTatoError::validation("name", "must not be empty"));
        }
        if trimmed.chars().count() > 40 {
            return Err(AudTatoError::validation(
                "name",
                "must be at most 40 characters",
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(AudTatoError::validation(
                "name",
                "must not contain control characters",
            ));
        }
        let label = trimmed.to_owned();
        let (mut next, revision) = self.mutate_state(|state| {
            match bus {
                OutputBus::Monitor => state.master.monitor_label = Some(label),
                OutputBus::Stream => state.master.stream_label = Some(label),
            }
            Ok(state.clone())
        })?;
        next.revision = revision;
        self.emit(MixerEvent::MasterUpdated {
            revision,
            master: Box::new(next.master.clone()),
        });
        Ok(next)
    }

    /// Shows or hides a built-in mix column (`Monitor` / `Stream`).
    /// Rejects hiding when doing so would leave zero visible mixes across built-in + custom mixes.
    pub fn set_builtin_mix_visible(&self, bus: OutputBus, visible: bool) -> Result<MixerState> {
        let (mut next, revision) = self.mutate_state(|state| {
            match bus {
                OutputBus::Monitor => state.master.hide_monitor_mix = !visible,
                OutputBus::Stream => state.master.hide_stream_mix = !visible,
            }
            if state.visible_mix_count() == 0 {
                return Err(AudTatoError::validation(
                    "mix",
                    "at least one mix must remain visible",
                ));
            }
            // If we just hid the currently auditioned built-in mix, move listening to the first visible mix.
            if !visible && state.master.audition_custom_mix_id.is_none() {
                let hid_active = matches!(
                    (bus, state.master.effective_audition_mode()),
                    (OutputBus::Monitor, AuditionMode::Monitor)
                        | (OutputBus::Stream, AuditionMode::Stream)
                );
                if hid_active {
                    if let Some(first) = state.ordered_visible_mix_columns().into_iter().next() {
                        match first {
                            MixColumnId::Monitor => {
                                state.master.audition_mode = AuditionMode::Monitor;
                                state.master.monitor_output_mix = OutputBus::Monitor;
                            }
                            MixColumnId::Stream => {
                                state.master.audition_mode = AuditionMode::Stream;
                                state.master.monitor_output_mix = OutputBus::Stream;
                            }
                            MixColumnId::Custom { id } => {
                                state.master.audition_custom_mix_id = Some(id);
                            }
                        }
                    }
                }
            }
            Ok(state.clone())
        })?;
        next.revision = revision;
        self.emit(MixerEvent::MasterUpdated {
            revision,
            master: Box::new(next.master.clone()),
        });
        Ok(next)
    }

    pub fn list_mixes(&self) -> Vec<CustomMixState> {
        self.state.read().custom_mixes.clone()
    }

    pub fn create_mix(
        &self,
        name: &str,
        kind: MixKind,
        output_device_id: Option<String>,
    ) -> Result<CustomMixState> {
        let name = validate_name("name", name)?;
        let output_device_id = output_device_id
            .filter(|id| !id.trim().is_empty())
            .map(|id| validate_ident("output_device_id", &id))
            .transpose()?;
        let mut released_isolated: Vec<AudioSource> = Vec::new();
        let updated = self.mutate_and_broadcast(|state| {
            if let Some(ref dev_id) = output_device_id {
                released_isolated = detach_isolated_apps_from_device(state, dev_id);
                let _ = detach_loopback_channels_from_device(state, dev_id);
            }
            let count = state.custom_mixes.len();
            if count >= MAX_CUSTOM_MIXES {
                return Err(AudTatoError::LimitExceeded {
                    resource: "custom mixes",
                    max: MAX_CUSTOM_MIXES,
                });
            }
            let mix = CustomMixState {
                id: Uuid::new_v4(),
                name,
                kind,
                output_device_id,
                gain_db: 0.0,
                muted: false,
                color_accent: MIX_ACCENTS[count].to_owned(),
            };
            state.custom_mixes.push(mix.clone());
            Ok(mix)
        })?;
        for src in &released_isolated {
            self.release_isolated_source(src);
        }
        Ok(updated)
    }

    pub fn update_mix(&self, id: MixId, patch: CustomMixPatch) -> Result<CustomMixState> {
        validate_custom_mix_patch(&patch)?;
        let mut released_isolated: Vec<AudioSource> = Vec::new();
        let updated = self.mutate_and_broadcast(|state| {
            let mix = state
                .custom_mixes
                .iter_mut()
                .find(|m| m.id == id)
                .ok_or_else(|| AudTatoError::not_found("mix", id.to_string()))?;
            if let Some(name) = patch.name {
                mix.name = validate_name("name", &name)?;
            }
            if let Some(kind) = patch.kind {
                mix.kind = kind;
            }
            let assigned_device = patch.output_device_id.map(|device_id| {
                let trimmed = device_id.trim();
                let next = (!trimmed.is_empty()).then(|| trimmed.to_owned());
                mix.output_device_id = next.clone();
                next
            });
            if let Some(gain_db) = patch.gain_db {
                mix.gain_db = gain_db;
            }
            if let Some(muted) = patch.muted {
                mix.muted = muted;
            }
            if let Some(color) = patch.color_accent {
                mix.color_accent = validate_color_accent("color_accent", &color)?;
            }
            let mix_out = mix.clone();
            if let Some(Some(dev_id)) = assigned_device {
                released_isolated = detach_isolated_apps_from_device(state, &dev_id);
                let _ = detach_loopback_channels_from_device(state, &dev_id);
            }
            Ok(mix_out)
        })?;
        for src in &released_isolated {
            self.release_isolated_source(src);
        }
        Ok(updated)
    }

    /// Deletes a custom mix and every channel send that pointed at it.
    pub fn delete_mix(&self, id: MixId) -> Result<()> {
        self.mutate_and_broadcast(|state| {
            let before = state.custom_mixes.len();
            state.custom_mixes.retain(|m| m.id != id);
            if state.custom_mixes.len() == before {
                return Err(AudTatoError::not_found("mix", id.to_string()));
            }
            if state.visible_mix_count() == 0 {
                return Err(AudTatoError::validation(
                    "mix",
                    "at least one mix must remain visible",
                ));
            }
            for ch in &mut state.channels {
                ch.custom_sends.retain(|s| s.mix_id != id);
            }
            state.mix_order.retain(|m| *m != MixColumnId::Custom { id });
            if state.master.audition_custom_mix_id == Some(id) {
                state.master.audition_custom_mix_id = None;
            }
            Ok(())
        })
    }

    /// Persists a custom display order for mixes (built-in Monitor/Stream + custom mixes).
    pub fn reorder_mixes(&self, ordered: Vec<MixColumnId>) -> Result<Vec<MixColumnId>> {
        self.mutate_and_broadcast(|state| {
            let valid_customs: HashSet<MixId> = state.custom_mixes.iter().map(|m| m.id).collect();
            let mut seen = HashSet::with_capacity(ordered.len());
            for col in &ordered {
                if !seen.insert(*col) {
                    return Err(AudTatoError::validation(
                        "mix_order",
                        "contains duplicate mix ids",
                    ));
                }
                if let MixColumnId::Custom { id } = col {
                    if !valid_customs.contains(id) {
                        return Err(AudTatoError::not_found("mix", id.to_string()));
                    }
                }
            }
            state.mix_order = ordered;
            normalize_state(state);
            Ok(state.ordered_visible_mix_columns())
        })
    }

    /// Upserts a channel's send into a custom mix; a new send defaults to routed at 0 dB.
    pub fn set_channel_mix_send(
        &self,
        channel_id: ChannelId,
        mix_id: MixId,
        gain_db: Option<f32>,
        muted: Option<bool>,
        routed: Option<bool>,
    ) -> Result<ChannelState> {
        if let Some(db) = gain_db {
            validate_gain_db("gain_db", db)?;
        }
        let (updated, revision) = self.mutate_state(|state| {
            if !state.custom_mixes.iter().any(|m| m.id == mix_id) {
                return Err(AudTatoError::not_found("mix", mix_id.to_string()));
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == channel_id)
                .ok_or_else(|| AudTatoError::not_found("channel", channel_id.to_string()))?;
            let idx = match ch.custom_sends.iter().position(|s| s.mix_id == mix_id) {
                Some(idx) => idx,
                None => {
                    ch.custom_sends.push(ChannelMixSend {
                        mix_id,
                        gain_db: 0.0,
                        muted: false,
                        routed: true,
                    });
                    ch.custom_sends.len() - 1
                }
            };
            let send = &mut ch.custom_sends[idx];
            send.gain_db = gain_db.unwrap_or(send.gain_db);
            send.muted = muted.unwrap_or(send.muted);
            send.routed = routed.unwrap_or(send.routed);
            Ok(ch.clone())
        })?;
        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    /// Appends a plugin slot (enabled, default parameters) to the channel FX chain.
    pub fn add_channel_plugin(
        &self,
        channel_id: ChannelId,
        plugin: PluginDescriptor,
    ) -> Result<ChannelState> {
        let slot = PluginSlotState::from(plugin);
        validate_plugin_slot(&slot)?;
        self.mutate_channel(channel_id, |ch| {
            if ch.plugins.len() >= MAX_CHANNEL_PLUGINS {
                return Err(AudTatoError::LimitExceeded {
                    resource: "channel plugins",
                    max: MAX_CHANNEL_PLUGINS,
                });
            }
            ch.plugins.push(slot);
            Ok(())
        })
    }

    /// Parses a Cantabile / Wave Link / Light Host / generic plugin-chain export and appends
    /// every plugin found in `catalog` onto the channel's FX chain (skipping loaded ones).
    pub fn import_vst_chain(
        &self,
        channel_id: ChannelId,
        content: &str,
        file_name_hint: Option<&str>,
        catalog: &[PluginDescriptor],
    ) -> Result<VstChainImportSummary> {
        let parsed = parse_vst_chain(content, file_name_hint)?;
        let mut matched_plugins = Vec::new();
        let mut unmatched_plugins = Vec::new();
        let channel = self.mutate_channel(channel_id, |ch| {
            let (slots, unmatched) =
                match_imported_plugins_to_catalog(&parsed.specs, catalog, &ch.plugins);
            for slot in &slots {
                validate_plugin_slot(slot)?;
            }
            matched_plugins = slots.iter().map(|s| s.name.clone()).collect();
            unmatched_plugins = unmatched;
            ch.plugins.extend(slots);
            Ok(())
        })?;
        Ok(VstChainImportSummary {
            source_host: parsed.source_host,
            channel_name: channel.name,
            matched_plugins,
            unmatched_plugins,
        })
    }

    pub fn remove_channel_plugin(
        &self,
        channel_id: ChannelId,
        slot_id: Uuid,
    ) -> Result<ChannelState> {
        self.mutate_channel(channel_id, |ch| {
            let idx = plugin_index(ch, slot_id)?;
            ch.plugins.remove(idx);
            Ok(())
        })
    }

    pub fn toggle_channel_plugin(
        &self,
        channel_id: ChannelId,
        slot_id: Uuid,
    ) -> Result<ChannelState> {
        self.mutate_channel(channel_id, |ch| {
            let idx = plugin_index(ch, slot_id)?;
            ch.plugins[idx].enabled = !ch.plugins[idx].enabled;
            Ok(())
        })
    }

    /// Reorders the FX chain; `order` must list every slot id exactly once.
    pub fn reorder_channel_plugins(
        &self,
        channel_id: ChannelId,
        order: &[Uuid],
    ) -> Result<ChannelState> {
        self.mutate_channel(channel_id, |ch| {
            let unique: HashSet<_> = order.iter().collect();
            if order.len() != ch.plugins.len() || unique.len() != order.len() {
                return Err(AudTatoError::validation(
                    "order",
                    "must list every plugin slot exactly once",
                ));
            }
            let mut reordered = Vec::with_capacity(order.len());
            for slot_id in order {
                reordered.push(ch.plugins[plugin_index(ch, *slot_id)?].clone());
            }
            ch.plugins = reordered;
            Ok(())
        })
    }

    /// Sets one normalized (`0.0..=1.0`) plugin parameter, inserting it if unseen.
    pub fn set_channel_plugin_param(
        &self,
        channel_id: ChannelId,
        slot_id: Uuid,
        param_id: u32,
        normalized: f32,
    ) -> Result<ChannelState> {
        validate_range("normalized", normalized, 0.0, 1.0)?;
        self.mutate_channel(channel_id, |ch| {
            let idx = plugin_index(ch, slot_id)?;
            set_slot_param(&mut ch.plugins[idx], param_id, normalized)
        })
    }

    /// Like `mutate_state`, then broadcasts the whole new state (`StateUpdated`).
    fn mutate_and_broadcast<T, F>(&self, mutate: F) -> Result<T>
    where
        F: FnOnce(&mut MixerState) -> Result<T>,
    {
        let ((out, mut next), revision) = self.mutate_state(|state| {
            let out = mutate(state)?;
            Ok((out, state.clone()))
        })?;
        next.revision = revision;
        self.emit(MixerEvent::StateUpdated {
            revision,
            state: Box::new(next),
        });
        Ok(out)
    }

    /// Strongly exception-safe state mutation: publishes candidate state to the audio backend
    /// before committing in-memory so failed backend updates never leave state half-mutated.
    fn mutate_state<T, F>(&self, mutate: F) -> Result<(T, u64)>
    where
        F: FnOnce(&mut MixerState) -> Result<T>,
    {
        let mut guard = self.state.write();
        let mut candidate = guard.clone();
        let out = mutate(&mut candidate)?;
        candidate.revision = candidate.revision.wrapping_add(1);
        self.audio.apply_mixer_state(&candidate)?;
        let rev = candidate.revision;
        *guard = candidate;
        Ok((out, rev))
    }

    /// Finds channel `id`, applies `mutate`, and emits `ChannelUpdated`.
    fn mutate_channel<F>(&self, id: ChannelId, mutate: F) -> Result<ChannelState>
    where
        F: FnOnce(&mut ChannelState) -> Result<()>,
    {
        let (updated, revision) = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudTatoError::not_found("channel", id.to_string()))?;
            mutate(ch)?;
            Ok(ch.clone())
        })?;

        self.emit(MixerEvent::ChannelUpdated {
            revision,
            channel: Box::new(updated.clone()),
        });
        Ok(updated)
    }

    fn emit(&self, event: MixerEvent) {
        let _ = self.events.send(event);
    }

    /// Splits currently-used endpoints into `(blocked_ids, app_used_ids)`:
    /// - `blocked_ids`: output buses (`A1`–`B2`), custom mixes (`MicFX`), and non-app channels
    ///   (`LoopbackDevice` / `InputDevice`) — NEVER eligible for per-app quarantine.
    /// - `app_used_ids`: virtual sinks currently assigned to other `Application` channels —
    ///   avoided first so dedicated sinks win, but safely shareable as a silent quarantine
    ///   fallback when all dedicated sinks are taken (because apps capture via per-process loopback).
    fn isolation_device_ids_snapshot(
        &self,
        exclude_channel: Option<ChannelId>,
    ) -> (Vec<String>, Vec<String>) {
        let (mut blocked, app_used) = {
            let guard = self.state.read();
            let mut blocked = Vec::new();
            let mut app_used = Vec::new();
            for ch in &guard.channels {
                if Some(ch.id) == exclude_channel {
                    continue;
                }
                if let Some(id) = ch.source.device_id() {
                    blocked.push(id.to_owned());
                }
                if let AudioSource::Application {
                    isolated_device_id: Some(id),
                    ..
                } = &ch.source
                {
                    app_used.push(id.clone());
                }
            }
            for bus in BananaBus::ALL {
                if let Some(id) = &guard.master.bus(bus).output_device_id {
                    blocked.push(id.clone());
                }
            }
            for mix in &guard.custom_mixes {
                if let Some(id) = &mix.output_device_id {
                    blocked.push(id.clone());
                }
            }
            (blocked, app_used)
        };
        if let Ok(devices) = self.audio.list_devices() {
            let sinks = detect_virtual_sink_summary(&devices);
            if let Some((discord_sink, provider)) = &sinks.recommended_discord_output {
                let lower = discord_sink.name.to_ascii_lowercase();
                let is_discord_feed_endpoint = *provider == VirtualSinkProvider::VbCable
                    || lower.contains("stream")
                    || lower.contains("mic")
                    || lower.contains("cable input");
                let has_other_sink = sinks
                    .available_sinks
                    .iter()
                    .any(|(d, _)| d.id != discord_sink.id && !blocked.contains(&d.id));
                if is_discord_feed_endpoint && has_other_sink && !blocked.contains(&discord_sink.id)
                {
                    blocked.push(discord_sink.id.clone());
                }
            }
        }
        (blocked, app_used)
    }

    fn resolve_app_pid(&self, process_name: &str, pid: Option<u32>) -> Option<u32> {
        if let Some(p) = pid.filter(|&p| p != 0) {
            return Some(p);
        }
        let target = process_stem_key(process_name);
        self.audio
            .list_audio_apps()
            .ok()?
            .into_iter()
            .find(|a| a.pid != 0 && process_stem_key(&a.process_name) == target)
            .map(|a| a.pid)
    }

    fn try_isolate_source(
        &self,
        source: AudioSource,
        kind: ChannelKind,
        exclude_channel: Option<ChannelId>,
    ) -> AudioSource {
        let AudioSource::Application {
            process_name,
            pid,
            isolated_device_id: None,
            ..
        } = source
        else {
            return source;
        };
        if (kind == ChannelKind::VoiceChat || is_voice_chat_process(&process_name))
            && self.state.read().master.discord_stream_safe
            && !self.audio.status().exclusive_active
        {
            return AudioSource::Application {
                process_name,
                pid,
                isolated_device_id: None,
                isolated_device_name: None,
            };
        }
        let Some(resolved_pid) = self.resolve_app_pid(&process_name, pid) else {
            return AudioSource::Application {
                process_name,
                pid,
                isolated_device_id: None,
                isolated_device_name: None,
            };
        };
        let (blocked, app_used) = self.isolation_device_ids_snapshot(exclude_channel);
        match self.audio.isolate_app_to_virtual_endpoint_with_fallback(
            resolved_pid,
            &process_name,
            kind,
            &blocked,
            &app_used,
        ) {
            Ok(Some((dev_id, dev_name))) => AudioSource::Application {
                process_name,
                pid: Some(resolved_pid),
                isolated_device_id: Some(dev_id),
                isolated_device_name: Some(dev_name),
            },
            _ => AudioSource::Application {
                process_name,
                pid,
                isolated_device_id: None,
                isolated_device_name: None,
            },
        }
    }

    fn release_isolated_source(&self, source: &AudioSource) {
        if let AudioSource::Application {
            process_name,
            pid,
            isolated_device_id: Some(_),
            ..
        } = source
        {
            if let Some(p) = self.resolve_app_pid(process_name, *pid) {
                let _ = self.audio.reset_app_output_endpoint(p);
            }
        }
    }
}

fn collect_system_loopback_channels(state: &MixerState) -> Vec<ChannelState> {
    state
        .channels
        .iter()
        .filter(|c| c.source == AudioSource::DefaultSystemLoopback)
        .cloned()
        .collect()
}

fn isolated_source_key(source: &AudioSource) -> Option<(String, String)> {
    match source {
        AudioSource::Application {
            process_name,
            isolated_device_id: Some(dev_id),
            ..
        } => {
            let id = dev_id.trim();
            (!id.is_empty()).then(|| (process_stem_key(process_name), id.to_owned()))
        }
        _ => None,
    }
}

fn clean_app_channel_name(display_name: &str, process_name: &str) -> String {
    let raw = display_name.trim();
    let base = if !raw.is_empty() {
        raw.to_owned()
    } else {
        let trimmed = process_name.trim();
        let stripped = trimmed
            .get(..trimmed.len().saturating_sub(4))
            .filter(|_| trimmed.to_ascii_lowercase().ends_with(".exe"))
            .unwrap_or(trimmed);
        let mut chars = stripped.chars();
        match chars.next() {
            Some(first) => first.to_uppercase().chain(chars).collect(),
            None => "App".to_owned(),
        }
    };
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_NAME_LEN.saturating_sub(4))
        .collect();
    if clean.trim().is_empty() {
        "App".to_owned()
    } else {
        clean.trim().to_owned()
    }
}

fn sanitize_profile_base_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '/' | '\\'))
        .collect::<String>()
        .replace("..", "")
        .trim()
        .chars()
        .take(MAX_NAME_LEN)
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || trimmed == "." {
        "Voicemeeter Import".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn unique_channel_name<'a>(base: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let taken: HashSet<String> = existing.map(|s| s.to_ascii_lowercase()).collect();
    if !taken.contains(&base.to_ascii_lowercase()) {
        return base.to_owned();
    }
    for n in 2..=99 {
        let suffix = format!(" {n}");
        let prefix: String = base
            .chars()
            .take(MAX_NAME_LEN.saturating_sub(suffix.len()))
            .collect();
        let candidate = format!("{}{suffix}", prefix.trim_end());
        if !taken.contains(&candidate.to_ascii_lowercase()) {
            return candidate;
        }
    }
    base.to_owned()
}

/// Applies monitor/stream gain updates while honoring `linked_faders` delta tracking.
fn apply_channel_gains(
    ch: &mut ChannelState,
    monitor_gain_db: Option<f32>,
    stream_gain_db: Option<f32>,
) {
    match (monitor_gain_db, stream_gain_db) {
        (Some(mon), Some(strm)) => {
            ch.monitor_gain_db = mon;
            ch.stream_gain_db = strm;
        }
        (Some(mon), None) => {
            let delta = mon - ch.monitor_gain_db;
            ch.monitor_gain_db = mon;
            if ch.linked_faders {
                ch.stream_gain_db = (ch.stream_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                for send in &mut ch.custom_sends {
                    if send.routed {
                        send.gain_db = (send.gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                    }
                }
            }
        }
        (None, Some(strm)) => {
            let delta = strm - ch.stream_gain_db;
            ch.stream_gain_db = strm;
            if ch.linked_faders {
                ch.monitor_gain_db = (ch.monitor_gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                for send in &mut ch.custom_sends {
                    if send.routed {
                        send.gain_db = (send.gain_db + delta).clamp(MIN_GAIN_DB, MAX_GAIN_DB);
                    }
                }
            }
        }
        (None, None) => {}
    }
}

/// Sets one normalized parameter on `slot`, inserting it if unseen (bounded by `MAX_PLUGIN_PARAMS`).
fn set_slot_param(slot: &mut PluginSlotState, param_id: u32, normalized: f32) -> Result<()> {
    let params = &mut slot.parameters;
    match params.iter().position(|p| p.id == param_id) {
        Some(i) => params[i].normalized = normalized,
        None if params.len() >= MAX_PLUGIN_PARAMS => {
            return Err(AudTatoError::LimitExceeded {
                resource: "plugin parameters",
                max: MAX_PLUGIN_PARAMS,
            })
        }
        None => params.push(PluginParamValue {
            id: param_id,
            name: String::new(),
            normalized,
        }),
    }
    Ok(())
}

fn plugin_index(ch: &ChannelState, slot_id: Uuid) -> Result<usize> {
    ch.plugins
        .iter()
        .position(|p| p.slot_id == slot_id)
        .ok_or_else(|| AudTatoError::not_found("plugin slot", slot_id.to_string()))
}

fn normalize_state(state: &mut MixerState) {
    let mix_ids: HashSet<MixId> = state.custom_mixes.iter().map(|m| m.id).collect();
    let mut seen_mix_cols = HashSet::with_capacity(state.mix_order.len());
    state.mix_order.retain(|col| {
        let exists = match col {
            MixColumnId::Monitor | MixColumnId::Stream => true,
            MixColumnId::Custom { id } => mix_ids.contains(id),
        };
        exists && seen_mix_cols.insert(*col)
    });
    for (idx, ch) in state.channels.iter_mut().enumerate() {
        ch.order = idx;
        ch.sync_linear_gains();
        ch.sync_routes_from_legacy();
        ch.sync_source_from_legacy();
        ch.custom_sends.retain(|s| mix_ids.contains(&s.mix_id));
    }
    for bus in BananaBus::ALL {
        state.master.bus_mut(bus).sync_linear_gain();
    }
    if let Some(id) = state.master.audition_custom_mix_id {
        if !mix_ids.contains(&id) {
            state.master.audition_custom_mix_id = None;
        }
    }
}

fn unix_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;
    use crate::domain::models::{
        AudioDirection, BusRoutingMatrix, ChannelKind, CompressorConfig, EqConfig, IntellipanMode,
        LimiterConfig, NoiseGateConfig, MAX_NAME_LEN,
    };

    struct StubAudioBackend {
        fail_apply: AtomicBool,
        applied_revisions: RwLock<Vec<u64>>,
        meter_tx: watch::Sender<MeterSnapshot>,
        devices: RwLock<Vec<AudioDeviceInfo>>,
        audio_apps: RwLock<Vec<AudioAppInfo>>,
        app_sessions: RwLock<Vec<EndpointAppSession>>,
        virtual_sinks: RwLock<Vec<(String, String)>>,
        reset_pids: RwLock<Vec<u32>>,
        telemetry_power: RwLock<(bool, bool)>,
        exclusive_active: AtomicBool,
    }

    impl StubAudioBackend {
        fn new() -> Self {
            let (meter_tx, _) = watch::channel(MeterSnapshot::default());
            Self {
                fail_apply: AtomicBool::new(false),
                applied_revisions: RwLock::new(Vec::new()),
                meter_tx,
                devices: RwLock::new(vec![AudioDeviceInfo {
                    id: "dev-1".into(),
                    name: "Headphones".into(),
                    direction: AudioDirection::Output,
                    is_default: true,
                    is_elgato_virtual: false,
                    sample_rate: 48_000,
                    channels: 2,
                }]),
                audio_apps: RwLock::new(Vec::new()),
                app_sessions: RwLock::new(Vec::new()),
                virtual_sinks: RwLock::new(Vec::new()),
                reset_pids: RwLock::new(Vec::new()),
                telemetry_power: RwLock::new((false, false)),
                exclusive_active: AtomicBool::new(false),
            }
        }
    }

    impl AudioBackend for StubAudioBackend {
        fn backend_name(&self) -> &'static str {
            "stub"
        }

        fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
            Ok(self.devices.read().clone())
        }

        fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
            Ok(self.audio_apps.read().clone())
        }

        fn list_endpoint_app_sessions(&self) -> Result<Vec<EndpointAppSession>> {
            Ok(self.app_sessions.read().clone())
        }

        fn set_app_session_volume(
            &self,
            endpoint_id: &str,
            process_name: &str,
            pid: Option<u32>,
            volume: f32,
        ) -> Result<()> {
            let target_stem = crate::audio::app_discovery::process_stem(process_name);
            for s in self.app_sessions.write().iter_mut() {
                if s.endpoint_id == endpoint_id
                    && (pid.is_some_and(|p| p == s.pid)
                        || crate::audio::app_discovery::process_stem(&s.process_name)
                            == target_stem)
                {
                    s.volume = volume.clamp(0.0, 1.0);
                }
            }
            Ok(())
        }

        fn set_app_session_mute(
            &self,
            endpoint_id: &str,
            process_name: &str,
            pid: Option<u32>,
            muted: bool,
        ) -> Result<()> {
            let target_stem = crate::audio::app_discovery::process_stem(process_name);
            for s in self.app_sessions.write().iter_mut() {
                if s.endpoint_id == endpoint_id
                    && (pid.is_some_and(|p| p == s.pid)
                        || crate::audio::app_discovery::process_stem(&s.process_name)
                            == target_stem)
                {
                    s.muted = muted;
                }
            }
            Ok(())
        }

        fn start(&self, _config: &AudioEngineConfig, initial_state: &MixerState) -> Result<()> {
            self.apply_mixer_state(initial_state)
        }

        fn stop(&self) -> Result<()> {
            Ok(())
        }

        fn reconfigure(&self, _config: &AudioEngineConfig, state: &MixerState) -> Result<()> {
            self.apply_mixer_state(state)
        }

        fn apply_mixer_state(&self, state: &MixerState) -> Result<()> {
            if self.fail_apply.load(Ordering::Relaxed) {
                return Err(AudTatoError::AudioBackend("simulated disconnect".into()));
            }
            self.applied_revisions.write().push(state.revision);
            Ok(())
        }

        fn meter_snapshot(&self) -> MeterSnapshot {
            self.meter_tx.borrow().clone()
        }

        fn subscribe_meters(&self) -> watch::Receiver<MeterSnapshot> {
            self.meter_tx.subscribe()
        }

        fn status(&self) -> AudioEngineStatus {
            let exclusive = self.exclusive_active.load(Ordering::Relaxed);
            AudioEngineStatus {
                running: true,
                backend_name: "stub".into(),
                sample_rate: 48_000,
                buffer_frames: 256,
                xrun_count: 0,
                exclusive_active: exclusive,
                output_format: if exclusive {
                    "32-bit Float Exclusive".into()
                } else {
                    "32-bit Float Shared".into()
                },
                virtual_mic_isolated: false,
            }
        }

        fn isolate_app_to_virtual_endpoint(
            &self,
            pid: u32,
            _app_name: &str,
            _channel_kind: ChannelKind,
            used_device_ids: &[String],
        ) -> Result<Option<(String, String)>> {
            if pid == 0 {
                return Ok(None);
            }
            Ok(self
                .virtual_sinks
                .read()
                .iter()
                .find(|(id, _)| !used_device_ids.contains(id))
                .cloned())
        }

        fn reset_app_output_endpoint(&self, pid: u32) -> Result<()> {
            self.reset_pids.write().push(pid);
            Ok(())
        }

        fn set_telemetry_power_mode(&self, eco_mode: bool, ui_hidden: bool) {
            *self.telemetry_power.write() = (eco_mode, ui_hidden);
        }
    }

    struct StubProfileRepo {
        store: RwLock<BTreeMap<String, Profile>>,
    }

    impl StubProfileRepo {
        fn new() -> Self {
            Self {
                store: RwLock::new(BTreeMap::new()),
            }
        }
    }

    impl ProfileRepository for StubProfileRepo {
        fn list_profiles(&self) -> Result<Vec<ProfileSummary>> {
            Ok(self
                .store
                .read()
                .values()
                .map(ProfileSummary::from)
                .collect())
        }

        fn get_profile(&self, name: &str) -> Result<Option<Profile>> {
            Ok(self.store.read().get(name).cloned())
        }

        fn save_profile(&self, profile: Profile) -> Result<()> {
            self.store.write().insert(profile.name.clone(), profile);
            Ok(())
        }

        fn delete_profile(&self, name: &str) -> Result<bool> {
            Ok(self.store.write().remove(name).is_some())
        }
    }

    fn make_service(state: MixerState) -> (MixerService, Arc<StubAudioBackend>) {
        let audio = Arc::new(StubAudioBackend::new());
        let repo = Arc::new(StubProfileRepo::new());
        let svc = MixerService::new(state, audio.clone(), repo).expect("init service");
        (svc, audio)
    }

    #[test]
    fn linked_faders_preserve_offset_and_clamp() {
        let (svc, _) = make_service(MixerState::empty());
        let ch = svc
            .create_channel(ChannelConfig {
                name: "Game".into(),
                kind: ChannelKind::Game,
                input_device_id: None,
                color_accent: None,
                source: None,
            })
            .unwrap();

        // Set an initial -10 dB offset between Monitor (0 dB) and Stream (-10 dB), then link.
        svc.update_channel(
            ch.id,
            ChannelPatch {
                monitor_gain_db: Some(0.0),
                stream_gain_db: Some(-10.0),
                linked_faders: Some(true),
                ..Default::default()
            },
        )
        .unwrap();

        // Moving monitor by -6 dB moves stream by -6 dB (to -16 dB).
        let updated = svc
            .set_channel_gain(ch.id, OutputBus::Monitor, -6.0)
            .unwrap();
        assert!((updated.monitor_gain_db - (-6.0)).abs() < 1e-5);
        assert!((updated.stream_gain_db - (-16.0)).abs() < 1e-5);

        // Moving stream by +24 dB (to +8 dB) clamps monitor to MAX_GAIN_DB (+12 dB).
        let clamped = svc.set_channel_gain(ch.id, OutputBus::Stream, 8.0).unwrap();
        assert!((clamped.stream_gain_db - 8.0).abs() < 1e-5);
        assert!((clamped.monitor_gain_db - MAX_GAIN_DB).abs() < 1e-5);
    }

    #[test]
    fn validation_rejects_nan_inf_out_of_bounds_and_path_traversal() {
        let (svc, _) = make_service(MixerState::default_studio());
        let ch_id = svc.list_channels()[0].id;

        assert_eq!(
            svc.set_channel_gain(ch_id, OutputBus::Monitor, f32::NAN)
                .unwrap_err()
                .http_status_code(),
            400
        );
        assert_eq!(
            svc.set_channel_gain(ch_id, OutputBus::Monitor, f32::INFINITY)
                .unwrap_err()
                .http_status_code(),
            400
        );
        assert_eq!(
            svc.set_channel_gain(ch_id, OutputBus::Stream, 13.0)
                .unwrap_err()
                .http_status_code(),
            400
        );

        let mut bad_dsp = DspChainConfig::default();
        bad_dsp.eq.bands[0].freq_hz = 25_000.0;
        assert!(svc.update_channel_dsp(ch_id, bad_dsp).is_err());

        let mut bad_q = DspChainConfig::default();
        bad_q.eq.bands[1].q = 0.01;
        assert!(svc.update_channel_dsp(ch_id, bad_q).is_err());

        let bad_ratio = DspChainConfig {
            compressor: CompressorConfig {
                ratio: 25.0,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(svc.update_channel_dsp(ch_id, bad_ratio).is_err());

        assert!(svc
            .create_channel(ChannelConfig {
                name: "   ".into(),
                kind: ChannelKind::Custom,
                input_device_id: None,
                color_accent: None,
                source: None,
            })
            .is_err());

        assert!(svc
            .create_channel(ChannelConfig {
                name: "x".repeat(MAX_NAME_LEN + 1),
                kind: ChannelKind::Custom,
                input_device_id: None,
                color_accent: None,
                source: None,
            })
            .is_err());

        assert!(svc.save_profile("../escape").is_err());
        assert!(svc.save_profile("bad\\name").is_err());
    }

    #[test]
    fn enforces_max_channels_and_reorder_permutation() {
        let (svc, _) = make_service(MixerState::empty());
        let mut ids = Vec::new();
        for i in 0..MAX_CHANNELS {
            let ch = svc
                .create_channel(ChannelConfig {
                    name: format!("Ch {i}"),
                    kind: ChannelKind::Aux,
                    input_device_id: None,
                    color_accent: None,
                    source: None,
                })
                .unwrap();
            ids.push(ch.id);
        }

        let err = svc
            .create_channel(ChannelConfig {
                name: "Overflow".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: None,
            })
            .unwrap_err();
        assert_eq!(err.http_status_code(), 422);

        // Reorder in reverse.
        ids.reverse();
        let reordered = svc.reorder_channels(ids.clone()).unwrap();
        assert_eq!(reordered[0].id, ids[0]);
        assert_eq!(reordered[0].order, 0);
        assert_eq!(reordered.last().unwrap().order, MAX_CHANNELS - 1);

        // Reject incomplete permutation.
        assert!(svc.reorder_channels(ids[..3].to_vec()).is_err());
    }

    #[test]
    fn master_audition_profiles_and_backend_rollback_invariants() {
        let (svc, audio) = make_service(MixerState::default_studio());
        let mut rx = svc.subscribe_events();

        // Audition switch + master gain.
        let master = svc.set_monitor_output_mix(OutputBus::Stream).unwrap();
        assert_eq!(master.monitor_output_mix, OutputBus::Stream);
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::MasterUpdated { .. }
        ));

        // Update valid DSP chain and save profile.
        let ch0 = svc.list_channels()[0].id;
        let dsp = DspChainConfig {
            dsp_bypass: false,
            eq: EqConfig {
                enabled: true,
                ..Default::default()
            },
            noise_gate: NoiseGateConfig {
                enabled: true,
                ..Default::default()
            },
            compressor: CompressorConfig {
                enabled: true,
                ..Default::default()
            },
            limiter: LimiterConfig {
                enabled: true,
                ..Default::default()
            },
            ..Default::default()
        };
        svc.update_channel_dsp(ch0, dsp).unwrap();
        let summary = svc.save_profile("Podcast").unwrap();
        assert_eq!(summary.name, "Podcast");
        assert_eq!(svc.list_profiles().unwrap().len(), 1);

        // Mutate state, then restore via activate_profile.
        svc.delete_channel(ch0).unwrap();
        assert_eq!(svc.list_channels().len(), 5);
        let restored = svc.activate_profile("Podcast").unwrap();
        assert_eq!(restored.channels.len(), 6);
        assert_eq!(restored.active_profile.as_deref(), Some("Podcast"));

        // Backend failure leaves in-memory state untouched (strong exception safety).
        let before = svc.state_snapshot();
        audio.fail_apply.store(true, Ordering::Relaxed);
        let err = svc.toggle_channel_solo(ch0).unwrap_err();
        assert_eq!(err.http_status_code(), 503);
        assert_eq!(svc.state_snapshot(), before);

        // Delete active profile clears active_profile marker.
        audio.fail_apply.store(false, Ordering::Relaxed);
        svc.delete_profile("Podcast").unwrap();
        assert_eq!(svc.state_snapshot().active_profile, None);
        assert_eq!(
            svc.delete_profile("Podcast")
                .unwrap_err()
                .http_status_code(),
            404
        );
    }

    fn game_channel(svc: &MixerService) -> ChannelState {
        svc.create_channel(ChannelConfig {
            name: "Game".into(),
            kind: ChannelKind::Game,
            input_device_id: None,
            color_accent: None,
            source: None,
        })
        .unwrap()
    }

    #[test]
    fn banana_bus_routing_stays_in_sync_with_legacy_flags() {
        let (svc, _) = make_service(MixerState::empty());
        let ch = game_channel(&svc);
        assert!(ch.bus_routes.a1 && ch.bus_routes.b1 && !ch.bus_routes.a2);

        let ch = svc.toggle_channel_banana_bus(ch.id, BananaBus::A1).unwrap();
        assert!(!ch.route_to_monitor && !ch.bus_routes.a1);
        let ch = svc.toggle_channel_route(ch.id, OutputBus::Stream).unwrap();
        assert!(!ch.route_to_stream && !ch.bus_routes.b1);
        let ch = svc.toggle_channel_banana_bus(ch.id, BananaBus::A2).unwrap();
        assert!(ch.bus_routes.a2 && !ch.route_to_monitor);

        // Matrix patch drives the legacy flags; an explicit legacy flag in the same patch wins.
        let routes = BusRoutingMatrix {
            a1: true,
            a2: false,
            a3: true,
            b1: true,
            b2: true,
        };
        let ch = svc
            .update_channel(
                ch.id,
                ChannelPatch {
                    bus_routes: Some(routes),
                    route_to_stream: Some(false),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(ch.route_to_monitor && ch.bus_routes.a3 && ch.bus_routes.b2);
        assert!(!ch.route_to_stream && !ch.bus_routes.b1);

        let a2 = svc
            .update_banana_bus(
                BananaBus::A2,
                BusPatch {
                    gain_db: Some(-12.0),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(a2.a2.gain_db, -12.0);
        assert_eq!(
            a2.monitor.gain_db,
            svc.state_snapshot().master.monitor.gain_db
        );
    }

    #[test]
    fn hide_mono_intellipan_and_macros() {
        let (svc, _) = make_service(MixerState::empty());
        let id = game_channel(&svc).id;
        assert!(svc.set_channel_hidden(id, true).unwrap().hidden);
        assert!(!svc.set_channel_hidden(id, false).unwrap().hidden);
        assert!(svc.toggle_channel_mono(id).unwrap().mono);

        let mut ok = IntellipanConfig {
            enabled: true,
            mode: IntellipanMode::StereoPan,
            ..Default::default()
        };
        ok.set_pan(-1.0, 1.0);
        ok.set_color(0.4, -0.3);
        assert_eq!(svc.set_channel_intellipan(id, ok).unwrap().intellipan, ok);
        for bad in [1.5, f32::NAN] {
            let err = svc
                .set_channel_intellipan(id, IntellipanConfig { color_x: bad, ..ok })
                .unwrap_err();
            assert_eq!(err.http_status_code(), 400);
            let err = svc
                .set_channel_intellipan(id, IntellipanConfig { pan_y: bad, ..ok })
                .unwrap_err();
            assert_eq!(err.http_status_code(), 400);
        }

        let ch = svc
            .apply_channel_voice_preset(id, VoicePreset::Broadcast)
            .unwrap();
        assert_eq!(ch.simple_fx.preset, VoicePreset::Broadcast);
        assert!(ch.dsp_chain.compressor.enabled && ch.dsp_chain.eq.enabled);

        // Same amounts keep the preset label; moving a knob relabels to Custom.
        let same = svc
            .set_channel_simple_macros(id, ch.simple_fx.comp_amount, ch.simple_fx.gate_amount)
            .unwrap();
        assert_eq!(same.simple_fx.preset, VoicePreset::Broadcast);
        let moved = svc.set_channel_simple_macros(id, 0.0, 0.9).unwrap();
        assert_eq!(moved.simple_fx.preset, VoicePreset::Custom);
        assert!(!moved.dsp_chain.compressor.enabled && moved.dsp_chain.noise_gate.enabled);
        assert_eq!(
            svc.set_channel_simple_macros(id, 1.1, 0.0)
                .unwrap_err()
                .http_status_code(),
            400
        );

        let reset = svc.reset_to_default_studio().unwrap();
        assert_eq!(
            reset.channels.len(),
            MixerState::default_studio().channels.len()
        );
        assert!(reset.channels.iter().all(|c| !c.hidden && !c.mono));
    }

    #[test]
    fn legacy_channel_json_loads_with_synced_routes() {
        let mut ch = ChannelState::from_config(
            ChannelConfig {
                name: "Old".into(),
                kind: ChannelKind::Music,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            0,
        );
        ch.route_to_stream = false;
        let mut json = serde_json::to_value(&ch).unwrap();
        let obj = json.as_object_mut().unwrap();
        for key in ["bus_routes", "mono", "hidden", "intellipan", "simple_fx"] {
            obj.remove(key);
        }
        let mut state = MixerState::empty();
        state.channels = vec![serde_json::from_value(json).unwrap()];
        let (svc, _) = make_service(state);
        let loaded = &svc.list_channels()[0];
        assert!(
            loaded.bus_routes.a1 && !loaded.bus_routes.b1,
            "legacy flags win"
        );
        assert!(!loaded.mono && !loaded.hidden && !loaded.intellipan.enabled);
    }

    #[test]
    fn custom_mixes_crud_limit_and_delete_cleans_sends() {
        use crate::domain::models::{CustomMixPatch, MixKind, MAX_CUSTOM_MIXES};
        let (svc, _) = make_service(MixerState::default_studio());
        let ch = svc.list_channels()[0].id;
        let mix = svc
            .create_mix("Discord Mix", MixKind::Virtual, Some("  ".into()))
            .unwrap();
        assert_eq!(mix.output_device_id, None, "blank device means none");

        let sent = svc
            .set_channel_mix_send(ch, mix.id, Some(-6.0), None, None)
            .unwrap();
        assert!(sent.custom_sends[0].routed && sent.custom_sends[0].gain_db == -6.0);
        // Upsert: omitted fields keep their value.
        let sent = svc
            .set_channel_mix_send(ch, mix.id, None, Some(true), None)
            .unwrap();
        let send = &sent.custom_sends[0];
        assert_eq!(
            (sent.custom_sends.len(), send.gain_db, send.muted),
            (1, -6.0, true)
        );

        let patch = |device: &str| CustomMixPatch {
            output_device_id: Some(device.into()),
            ..Default::default()
        };
        let routed = svc.update_mix(mix.id, patch("dev-1")).unwrap();
        assert_eq!(routed.output_device_id.as_deref(), Some("dev-1"));
        assert!(svc
            .update_mix(mix.id, patch(""))
            .unwrap()
            .output_device_id
            .is_none());

        for i in 1..MAX_CUSTOM_MIXES {
            svc.create_mix(&format!("Mix {i}"), MixKind::Hardware, None)
                .unwrap();
        }
        assert!(matches!(
            svc.create_mix("One too many", MixKind::Hardware, None),
            Err(AudTatoError::LimitExceeded { .. })
        ));

        svc.delete_mix(mix.id).unwrap();
        assert!(svc.get_channel(ch).unwrap().custom_sends.is_empty());
        assert!(matches!(
            svc.delete_mix(mix.id),
            Err(AudTatoError::NotFound { .. })
        ));
        assert!(matches!(
            svc.set_channel_mix_send(ch, mix.id, None, None, None),
            Err(AudTatoError::NotFound { .. })
        ));
    }

    #[test]
    fn channel_source_syncs_legacy_input_device() {
        let (svc, _) = make_service(MixerState::default_studio());
        let ch = svc.list_channels()[0].id;
        let loopback = svc
            .set_channel_source(
                ch,
                AudioSource::LoopbackDevice {
                    device_id: " spk-1 ".into(),
                },
            )
            .unwrap();
        assert_eq!(loopback.input_device_id.as_deref(), Some("spk-1"));
        // A legacy "clear device" patch on a loopback channel keeps it a loopback.
        let cleared = svc
            .update_channel(
                ch,
                ChannelPatch {
                    input_device_id: Some(String::new()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.source, AudioSource::DefaultSystemLoopback);
        let app = AudioSource::Application {
            process_name: "Spotify.exe".into(),
            pid: None,
            isolated_device_id: None,
            isolated_device_name: None,
        };
        let bound = svc.set_channel_source(ch, app.clone()).unwrap();
        assert_eq!((bound.source, bound.input_device_id), (app, None));
        for bad in [("  ", None), ("x.exe", Some(0))] {
            let source = AudioSource::Application {
                process_name: bad.0.into(),
                pid: bad.1,
                isolated_device_id: None,
                isolated_device_name: None,
            };
            assert!(svc.set_channel_source(ch, source).is_err());
        }

        // Profiles predating `source` migrate from `input_device_id`.
        let mut state = MixerState::default_studio();
        state.channels[0].source = AudioSource::None;
        state.channels[0].input_device_id = Some("mic-2".into());
        let (svc, _) = make_service(state);
        assert_eq!(
            svc.list_channels()[0].source,
            AudioSource::InputDevice {
                device_id: "mic-2".into()
            }
        );
    }

    #[test]
    fn plugin_slots_toggle_reorder_params_remove() {
        use crate::domain::models::{PluginDescriptor, PluginFormat};
        let (svc, _) = make_service(MixerState::default_studio());
        let ch = svc.list_channels()[0].id;
        let desc = |name: &str| PluginDescriptor {
            id: format!("com.test.{name}"),
            name: name.into(),
            vendor: "Test".into(),
            format: PluginFormat::Vst3,
            path: format!("C:/vst/{name}.vst3"),
        };
        let a = svc.add_channel_plugin(ch, desc("eq")).unwrap().plugins[0].slot_id;
        let b = svc.add_channel_plugin(ch, desc("comp")).unwrap().plugins[1].slot_id;
        assert!(!svc.toggle_channel_plugin(ch, a).unwrap().plugins[0].enabled);
        let order: Vec<_> = svc
            .reorder_channel_plugins(ch, &[b, a])
            .unwrap()
            .plugins
            .iter()
            .map(|p| p.slot_id)
            .collect();
        assert_eq!(order, [b, a]);
        assert!(svc.reorder_channel_plugins(ch, &[b, b]).is_err());
        svc.set_channel_plugin_param(ch, a, 7, 0.25).unwrap();
        let params = &svc.set_channel_plugin_param(ch, a, 7, 0.5).unwrap().plugins[1].parameters;
        assert_eq!((params.len(), params[0].normalized), (1, 0.5));
        assert!(svc.set_channel_plugin_param(ch, a, 8, 1.5).is_err());
        let left = svc.remove_channel_plugin(ch, b).unwrap();
        assert_eq!(left.plugins.len(), 1);
        assert!(matches!(
            svc.remove_channel_plugin(ch, b),
            Err(AudTatoError::NotFound { .. })
        ));
    }

    #[test]
    fn import_vst_chain_appends_onto_mic_caps_rack_and_reports_unmatched() {
        use crate::domain::models::{PluginDescriptor, PluginFormat};
        let (svc, _) = make_service(MixerState::default_studio());
        let mic = svc
            .list_channels()
            .into_iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .expect("studio mic");
        let catalog: Vec<PluginDescriptor> = (0..=MAX_CHANNEL_PLUGINS)
            .map(|i| PluginDescriptor {
                id: format!("com.test.fx{i}"),
                name: format!("Vocal FX {i}"),
                vendor: "Test".into(),
                format: PluginFormat::Vst3,
                path: format!("C:/vst/VocalFX{i}.vst3"),
            })
            .collect();

        let chain = r#"{"rackSlots": [
            {"name": "Vocal FX 0", "fileName": "D:\\old\\VocalFX0.vst3", "bypassed": true},
            {"name": "Vocal FX 1", "fileName": "C:\\vst\\VocalFX1.vst3"},
            {"name": "Missing Deesser", "fileName": "C:\\vst\\Deess.vst3"}
        ]}"#;
        let summary = svc
            .import_vst_chain(mic.id, chain, Some("Vocals.cantabileRack"), &catalog)
            .unwrap();
        assert_eq!(summary.source_host, "Cantabile");
        assert_eq!(summary.channel_name, mic.name);
        assert_eq!(summary.matched_plugins, ["Vocal FX 0", "Vocal FX 1"]);
        assert_eq!(summary.unmatched_plugins, ["Missing Deesser"]);
        let plugins = svc.get_channel(mic.id).unwrap().plugins;
        assert_eq!(plugins.len(), mic.plugins.len() + 2);
        assert!(!plugins[plugins.len() - 2].enabled, "bypass carries over");

        // Re-importing the full catalog skips loaded plugins and stops at the rack cap.
        let all: Vec<String> = catalog
            .iter()
            .map(|d| format!(r#"{{"name": "{}"}}"#, d.name))
            .collect();
        let summary = svc
            .import_vst_chain(mic.id, &format!("[{}]", all.join(",")), None, &catalog)
            .unwrap();
        assert_eq!(
            svc.get_channel(mic.id).unwrap().plugins.len(),
            MAX_CHANNEL_PLUGINS
        );
        assert!(summary
            .unmatched_plugins
            .iter()
            .all(|n| n.ends_with("(rack full)")));
        assert!(svc
            .import_vst_chain(mic.id, "not a chain", None, &catalog)
            .is_err());
    }

    #[test]
    fn default_studio_echo_guards_input_mode_and_selected_spectrum() {
        let (svc, _) = make_service(MixerState::default_studio());
        let channels = svc.list_channels();
        let sys = channels
            .iter()
            .find(|c| c.kind == ChannelKind::System)
            .unwrap();
        let mic = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Mic)
            .unwrap();
        assert!(!sys.route_to_monitor && sys.route_to_stream);
        assert!(!mic.route_to_monitor && mic.route_to_stream);
        assert_eq!(mic.input_mode, InputChannelMode::Stereo);
        assert_eq!(sys.input_mode, InputChannelMode::Stereo);

        let changed = svc
            .set_channel_input_mode(mic.id, InputChannelMode::MonoSum)
            .unwrap();
        assert_eq!(changed.input_mode, InputChannelMode::MonoSum);

        // Shared A1/B1 device detection (default output in StubAudioBackend is "dev-1").
        assert!(!svc.monitor_and_stream_share_device());
        svc.switch_output_device(OutputBus::Stream, Some("dev-1".into()))
            .unwrap();
        assert!(svc.monitor_and_stream_share_device());
        svc.switch_output_device(OutputBus::Stream, Some("dev-stream".into()))
            .unwrap();
        assert!(!svc.monitor_and_stream_share_device());

        // Selected spectrum channel validates existence and clears on channel delete.
        svc.set_selected_spectrum_channel(Some(mic.id)).unwrap();
        assert_eq!(svc.state_snapshot().selected_spectrum_channel, Some(mic.id));
        assert!(svc
            .set_selected_spectrum_channel(Some(ChannelId::new()))
            .is_err());
        svc.delete_channel(mic.id).unwrap();
        assert_eq!(svc.state_snapshot().selected_spectrum_channel, None);
    }

    #[test]
    fn create_app_channel_auto_isolates_falls_back_and_resets_on_delete_or_rebind() {
        let (svc, audio) = make_service(MixerState::empty());
        audio
            .virtual_sinks
            .write()
            .push(("wl-music".into(), "Wave Link Music".into()));

        // First app claims the available virtual sink and routes to BOTH A1 + B1.
        let spotify = svc
            .create_app_channel(AudioAppInfo {
                pid: 4200,
                process_name: "Spotify.exe".into(),
                display_name: "Spotify".into(),
                has_active_audio_session: true,
            })
            .unwrap();
        assert_eq!(spotify.name, "Spotify");
        assert_eq!(spotify.kind, ChannelKind::Music);
        assert!(spotify.route_to_monitor && spotify.route_to_stream);
        assert!(spotify.source.is_isolated());
        assert_eq!(
            spotify.source,
            AudioSource::Application {
                process_name: "Spotify.exe".into(),
                pid: Some(4200),
                isolated_device_id: Some("wl-music".into()),
                isolated_device_name: Some("Wave Link Music".into()),
            }
        );

        // Second app finds no free sink -> falls back cleanly to PROCESS_LOOPBACK;
        // Discord/voice channels stay off A1 and off B1 so peer voices never echo into stream.
        let discord = svc
            .create_app_channel(AudioAppInfo {
                pid: 4100,
                process_name: "Discord.exe".into(),
                display_name: "Discord".into(),
                has_active_audio_session: true,
            })
            .unwrap();
        assert_eq!(discord.kind, ChannelKind::VoiceChat);
        assert!(!discord.source.is_isolated());
        assert!(!discord.route_to_monitor && !discord.route_to_stream);

        // Switching Spotify's source releases pid 4200 back to Windows default.
        svc.set_channel_source(spotify.id, AudioSource::None)
            .unwrap();
        assert_eq!(*audio.reset_pids.read(), vec![4200]);

        // Now wl-music is free again: creating another app isolates it, and delete resets it.
        let brave = svc
            .create_app_channel(AudioAppInfo {
                pid: 4300,
                process_name: "brave.exe".into(),
                display_name: "Brave".into(),
                has_active_audio_session: false,
            })
            .unwrap();
        assert_eq!(brave.kind, ChannelKind::Browser);
        assert!(brave.source.is_isolated());
        svc.delete_channel(brave.id).unwrap();
        assert_eq!(*audio.reset_pids.read(), vec![4200, 4300]);
    }

    #[test]
    fn spatial_config_presets_and_validation_work_via_service() {
        use crate::domain::models::{OrbitPattern, SpatialMode};

        let (svc, _) = make_service(MixerState::default_studio());
        let ch_id = svc.list_channels()[0].id;

        for preset in SpatialPreset::ALL {
            let updated = svc.apply_channel_spatial_preset(ch_id, preset).unwrap();
            assert_eq!(updated.dsp_chain.spatial, preset.to_spatial_config());
        }

        let custom = SpatialConfig {
            mode: SpatialMode::Orbit8D,
            azimuth_deg: 45.0,
            width: 1.4,
            depth: 0.5,
            crossfeed: 0.25,
            orbit_rate_hz: 0.4,
            orbit_pattern: OrbitPattern::PingPong,
            bass_mono: true,
        };
        let updated = svc.set_channel_spatial(ch_id, custom).unwrap();
        assert_eq!(updated.dsp_chain.spatial, custom);

        // Out-of-range parameters are rejected cleanly.
        let bad_az = SpatialConfig {
            azimuth_deg: 200.0,
            ..custom
        };
        assert!(svc.set_channel_spatial(ch_id, bad_az).is_err());
        let bad_rate = SpatialConfig {
            orbit_rate_hz: 0.01,
            ..custom
        };
        assert!(svc.set_channel_spatial(ch_id, bad_rate).is_err());
    }

    #[test]
    fn rename_and_hide_builtin_mixes_enforce_limits_and_last_visible_guard() {
        let (svc, _) = make_service(MixerState::default_studio());
        let mut rx = svc.subscribe_events();

        // Defaults fall back cleanly when labels are unset.
        let init = svc.state_snapshot();
        assert_eq!(init.master.monitor_display_name(), "My Mix");
        assert_eq!(init.master.stream_display_name(), "Stream Mix");
        assert_eq!(init.visible_mix_count(), 2);

        // Valid rename trims whitespace, persists on MasterBusState, and emits MasterUpdated.
        let renamed = svc
            .rename_builtin_mix(OutputBus::Monitor, "  IEM Audio  ".into())
            .unwrap();
        assert_eq!(renamed.master.monitor_display_name(), "IEM Audio");
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::MasterUpdated { .. }
        ));

        let renamed_stream = svc
            .rename_builtin_mix(OutputBus::Stream, "Speaker".into())
            .unwrap();
        assert_eq!(renamed_stream.master.stream_display_name(), "Speaker");

        // Empty, control-char, or >40 char names are rejected.
        assert!(svc
            .rename_builtin_mix(OutputBus::Monitor, "   ".into())
            .is_err());
        assert!(svc
            .rename_builtin_mix(OutputBus::Monitor, "a".repeat(41))
            .is_err());
        assert!(svc
            .rename_builtin_mix(OutputBus::Monitor, "Bad\nName".into())
            .is_err());

        // Hiding Monitor succeeds while Stream is still visible; hiding Stream too is rejected.
        let hidden = svc
            .set_builtin_mix_visible(OutputBus::Monitor, false)
            .unwrap();
        assert!(hidden.master.hide_monitor_mix);
        assert_eq!(hidden.visible_mix_count(), 1);
        assert!(svc
            .set_builtin_mix_visible(OutputBus::Stream, false)
            .is_err());

        // Adding a custom mix allows hiding Stream too, while guarding the last custom mix.
        let custom = svc.create_mix("Mic", MixKind::Hardware, None).unwrap();
        let both_hidden = svc
            .set_builtin_mix_visible(OutputBus::Stream, false)
            .unwrap();
        assert!(both_hidden.master.hide_monitor_mix && both_hidden.master.hide_stream_mix);
        assert_eq!(both_hidden.visible_mix_count(), 1);
        assert!(svc.delete_mix(custom.id).is_err());

        // Restoring a built-in mix restores visibility and allows deleting the custom mix.
        let restored = svc
            .set_builtin_mix_visible(OutputBus::Monitor, true)
            .unwrap();
        assert!(!restored.master.hide_monitor_mix);
        assert_eq!(restored.visible_mix_count(), 2);
        svc.delete_mix(custom.id).unwrap();
    }

    #[test]
    fn import_voicemeeter_xml_backs_up_live_mix_saves_profile_and_deduplicates() {
        let (svc, _) = make_service(MixerState::default_studio());
        let original_channels = svc.list_channels();
        let mut rx = svc.subscribe_events();

        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <OutputDev index='1' name="WDM: Headphones" />
            <InputDev index='1' name="MME: Missing Studio Mic" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='1' name="Studio Mic" dblevel='-3.0' busa1='0' busb1='1' />
            <Strip index='4' name="VAIO" dblevel='0.0' busa1='1' busb1='1' />
            <Bus index='1' dblevel='-1.0' mute='0' />
            <Bus index='4' dblevel='0.0' mute='0' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;

        let summary = svc.import_voicemeeter_xml(xml, "").unwrap();
        assert_eq!(summary.profile_name, "Voicemeeter Import");
        assert_eq!(summary.strips_imported, 2);
        assert_eq!(summary.buses_imported, 2);
        assert_eq!(summary.matched_devices, 1);
        assert_eq!(summary.unmatched_devices, vec!["Missing Studio Mic"]);

        // Live state updated and active profile switched.
        let live = svc.state_snapshot();
        assert_eq!(live.active_profile.as_deref(), Some("Voicemeeter Import"));
        assert_eq!(live.channels.len(), 2);
        assert_eq!(live.channels[0].name, "Studio Mic");
        assert_eq!(
            live.master.monitor.output_device_id.as_deref(),
            Some("dev-1")
        );
        assert_eq!(live.master.monitor.gain_db, -1.0);
        assert!(live.master.voicemeeter_mode);
        assert!(!live.master.dual_output_mirror_audition);
        assert_eq!(live.master.monitor_label.as_deref(), Some("A1"));
        assert_eq!(live.master.stream_label.as_deref(), Some("B1"));

        // Both ProfileActivated and StateUpdated were broadcast.
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::ProfileActivated { ref name, .. } if name == "Voicemeeter Import"
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::StateUpdated { .. }
        ));

        // Second import keeps the original backup intact and deduplicates the new profile name.
        let summary2 = svc
            .import_voicemeeter_xml(xml, "Voicemeeter Import")
            .unwrap();
        assert_eq!(summary2.profile_name, "Voicemeeter Import 2");
        let names: Vec<String> = svc
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert!(names.contains(&"Before Voicemeeter Import".to_owned()));
        assert!(names.contains(&"Voicemeeter Import".to_owned()));
        assert!(names.contains(&"Voicemeeter Import 2".to_owned()));

        // Restoring the backup brings back the original pre-import studio mix.
        let restored = svc.activate_profile("Before Voicemeeter Import").unwrap();
        assert_eq!(restored.channels.len(), original_channels.len());
    }

    #[test]
    fn import_voicemeeter_potato_xml_persists_custom_mixes_and_sends() {
        let (svc, _) = make_service(MixerState::default_studio());

        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
        <VBAudioVoicemeeterSettings>
          <VoiceMeeterDeviceConfiguration>
            <OutputDev index='4' name="WDM: Headphones" />
          </VoiceMeeterDeviceConfiguration>
          <VoiceMeeterParameters>
            <Strip index='1' name="Mic" dblevel='-2.0' mute='0' busa1='0' busa4='1' busb1='1' busb3='1' />
            <Strip index='6' dblevel='0.0' mute='0' busa1='1' busa5='1' busb1='1' />
            <Bus index='1' dblevel='0.0' mute='0' />
            <Bus index='4' dblevel='-3.0' mute='0' />
            <Bus index='5' dblevel='-6.0' mute='1' />
            <Bus index='6' dblevel='-1.0' mute='0' />
            <Bus index='8' dblevel='-4.0' mute='0' />
          </VoiceMeeterParameters>
        </VBAudioVoicemeeterSettings>"#;

        let summary = svc.import_voicemeeter_xml(xml, "Potato Studio").unwrap();
        assert_eq!(summary.profile_name, "Potato Studio");
        assert_eq!(summary.strips_imported, 2);
        assert_eq!(summary.buses_imported, 5);
        assert_eq!(summary.matched_devices, 1);

        let live = svc.state_snapshot();
        assert_eq!(live.custom_mixes.len(), 3);
        let a4 = &live.custom_mixes[0];
        let a5 = &live.custom_mixes[1];
        let b3 = &live.custom_mixes[2];
        assert_eq!((a4.name.as_str(), a4.kind), ("A4", MixKind::Hardware));
        assert_eq!(a4.output_device_id.as_deref(), Some("dev-1"));
        assert_eq!(a4.gain_db, -3.0);
        assert_eq!((a5.name.as_str(), a5.muted), ("A5", true));
        assert_eq!(
            (b3.name.as_str(), b3.kind, b3.gain_db),
            ("B3", MixKind::Virtual, -4.0)
        );
        assert_eq!(live.channels[0].custom_sends.len(), 3);
        assert!(live.channels[0].custom_sends[0].routed);
        assert!(!live.channels[0].custom_sends[1].routed);
        assert!(live.channels[0].custom_sends[2].routed);

        // Switching to backup and back restores Potato's custom_mixes and sends intact.
        svc.activate_profile("Before Voicemeeter Import").unwrap();
        assert!(svc.state_snapshot().custom_mixes.is_empty());
        let reloaded = svc.activate_profile("Potato Studio").unwrap();
        assert_eq!(reloaded.custom_mixes, live.custom_mixes);
        assert_eq!(
            reloaded.channels[0].custom_sends,
            live.channels[0].custom_sends
        );
    }

    #[test]
    fn reorder_mixes_persists_through_profiles_and_handles_add_hide_delete() {
        let (svc, _) = make_service(MixerState::default_studio());
        let mix_a = svc.create_mix("VOD", MixKind::Virtual, None).unwrap();
        let mix_b = svc.create_mix("Speakers", MixKind::Hardware, None).unwrap();
        let col_a = MixColumnId::Custom { id: mix_a.id };
        let col_b = MixColumnId::Custom { id: mix_b.id };

        // Default order: Monitor, Stream, custom mixes in creation order.
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![MixColumnId::Monitor, MixColumnId::Stream, col_a, col_b]
        );

        // Reorder mixes freely across built-ins and customs.
        let desired = vec![col_b, MixColumnId::Stream, col_a, MixColumnId::Monitor];
        let applied = svc.reorder_mixes(desired.clone()).unwrap();
        assert_eq!(applied, desired);
        assert_eq!(svc.state_snapshot().ordered_visible_mix_columns(), desired);

        // Reject duplicates and unknown custom mix ids.
        assert!(svc
            .reorder_mixes(vec![MixColumnId::Monitor, MixColumnId::Monitor])
            .is_err());
        assert!(svc
            .reorder_mixes(vec![MixColumnId::Custom { id: Uuid::new_v4() }])
            .is_err());

        // Survives snapshot + profile save/reset/activate round-trip.
        svc.save_profile("Custom Order").unwrap();
        svc.reset_to_default_studio().unwrap();
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![MixColumnId::Monitor, MixColumnId::Stream]
        );
        let restored = svc.activate_profile("Custom Order").unwrap();
        assert_eq!(restored.ordered_visible_mix_columns(), desired);

        // Newly added mix appends at end; hidden built-in is skipped; deleted mix is pruned.
        let mix_c = svc.create_mix("Chat", MixKind::Virtual, None).unwrap();
        let col_c = MixColumnId::Custom { id: mix_c.id };
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![
                col_b,
                MixColumnId::Stream,
                col_a,
                MixColumnId::Monitor,
                col_c
            ]
        );

        svc.set_builtin_mix_visible(OutputBus::Stream, false)
            .unwrap();
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![col_b, col_a, MixColumnId::Monitor, col_c]
        );

        svc.delete_mix(mix_a.id).unwrap();
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![col_b, MixColumnId::Monitor, col_c]
        );

        // Restoring the hidden built-in keeps its recorded slot.
        svc.set_builtin_mix_visible(OutputBus::Stream, true)
            .unwrap();
        assert_eq!(
            svc.state_snapshot().ordered_visible_mix_columns(),
            vec![col_b, MixColumnId::Stream, MixColumnId::Monitor, col_c]
        );
    }

    #[test]
    fn audition_custom_mix_anti_feedback_and_sink_collision_detachment() {
        let (svc, backend) = make_service(MixerState::empty());
        backend.virtual_sinks.write().push((
            "vb-cable".into(),
            "CABLE Input (VB-Audio Virtual Cable)".into(),
        ));

        // Create an app channel isolated onto vb-cable.
        let spotify = svc
            .create_app_channel(AudioAppInfo {
                pid: 4242,
                process_name: "Spotify.exe".into(),
                display_name: "Spotify".into(),
                has_active_audio_session: true,
            })
            .unwrap();
        assert!(matches!(
            &spotify.source,
            AudioSource::Application {
                isolated_device_id: Some(id),
                ..
            } if id == "vb-cable"
        ));

        // Create custom mixes and audition one via `set_audition_custom_mix`.
        let mix = svc.create_mix("MicFX", MixKind::Virtual, None).unwrap();
        let master = svc.set_audition_custom_mix(mix.id).unwrap();
        assert_eq!(master.audition_custom_mix_id, Some(mix.id));
        assert_eq!(
            master.effective_audition_target(&svc.list_mixes()),
            AuditionTarget::Custom { id: mix.id }
        );

        // Assigning MicFX to vb-cable must detach Spotify from vb-cable so Spotify never captures MicFX.
        svc.update_mix(
            mix.id,
            CustomMixPatch {
                output_device_id: Some("vb-cable".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let spotify_after = svc.get_channel(spotify.id).unwrap();
        assert!(
            !spotify_after.source.is_isolated(),
            "colliding isolated app must be detached when a mix claims its virtual sink"
        );

        // Deleting the auditioned custom mix clears `audition_custom_mix_id`.
        svc.delete_mix(mix.id).unwrap();
        assert_eq!(svc.state_snapshot().master.audition_custom_mix_id, None);

        // Anti-feedback validation + persistence.
        let mic = svc
            .create_channel(ChannelConfig {
                name: "Karaoke Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultInput),
            })
            .unwrap();
        let updated = svc
            .set_channel_anti_feedback(
                mic.id,
                AntiFeedbackConfig {
                    enabled: true,
                    strength: 0.85,
                    freq_shift_hz: 4.5,
                    echo_cancel: true,
                    low_latency_mic: true,
                },
            )
            .unwrap();
        assert!(updated.dsp_chain.anti_feedback.enabled);
        assert!(!updated.dsp_chain.dsp_bypass);
        assert!(svc
            .set_channel_anti_feedback(
                mic.id,
                AntiFeedbackConfig {
                    enabled: true,
                    strength: 1.5,
                    ..Default::default()
                },
            )
            .is_err());
    }

    #[test]
    fn synced_channel_mix_controls_handle_custom_mix_only_and_clear_stale_mutes() {
        let (svc, _audio) = make_service(MixerState::empty());
        let mic = svc
            .create_channel(ChannelConfig {
                name: "Mic".into(),
                kind: ChannelKind::Mic,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultInput),
            })
            .unwrap();
        let micfx = svc
            .create_mix("MicFX", MixKind::Virtual, Some("vbcable".into()))
            .unwrap();
        let micfx_col = MixColumnId::Custom { id: micfx.id };

        // Start with stale muted flags on Monitor/Stream, then unroute both and route ONLY to MicFX.
        svc.toggle_channel_mute(mic.id, OutputBus::Monitor).unwrap();
        svc.toggle_channel_mute(mic.id, OutputBus::Stream).unwrap();
        svc.set_channel_mix_routed(mic.id, MixColumnId::Monitor, false)
            .unwrap();
        svc.set_channel_mix_routed(mic.id, MixColumnId::Stream, false)
            .unwrap();
        let ch = svc.set_channel_mix_routed(mic.id, micfx_col, true).unwrap();
        let visible = svc.state_snapshot().ordered_visible_mix_columns();
        assert!(!ch.is_routed_to_mix(MixColumnId::Monitor));
        assert!(!ch.is_routed_to_mix(MixColumnId::Stream));
        assert!(ch.is_routed_to_mix(micfx_col));
        assert!(!ch.monitor_muted && !ch.stream_muted);
        assert!(!ch.all_routed_muted(&visible));

        // Toggling mute-all-routed mutes MicFX and NEVER leaves ghost mutes on unrouted Monitor/Stream.
        let ch = svc.toggle_channel_mute_all_routed(mic.id).unwrap();
        assert!(ch.is_muted_in_mix(micfx_col));
        assert!(ch.all_routed_muted(&visible));
        assert!(!ch.monitor_muted && !ch.stream_muted);

        // Toggling again unmutes MicFX cleanly.
        let ch = svc.toggle_channel_mute_all_routed(mic.id).unwrap();
        assert!(!ch.is_muted_in_mix(micfx_col));
        assert!(!ch.all_routed_muted(&visible));

        // Re-routing Monitor after muting MicFX starts Monitor active (not ghost-muted).
        svc.toggle_channel_mix_mute(mic.id, micfx_col).unwrap();
        let ch = svc
            .set_channel_mix_routed(mic.id, MixColumnId::Monitor, true)
            .unwrap();
        assert!(ch.is_routed_to_mix(MixColumnId::Monitor));
        assert!(!ch.is_muted_in_mix(MixColumnId::Monitor));
        assert!(ch.is_muted_in_mix(micfx_col));
        assert!(!ch.all_routed_muted(&visible));
        assert!(ch.has_custom_mix_offsets(&visible));

        // Ganged master fader shifts all routed mixes together while preserving offsets.
        svc.set_channel_mix_gain(mic.id, MixColumnId::Monitor, -6.0)
            .unwrap();
        svc.set_channel_mix_gain(mic.id, micfx_col, 0.0).unwrap();
        let ch = svc.set_channel_master_gain(mic.id, -4.0).unwrap();
        assert!((ch.mix_gain_db(micfx_col) - (-4.0)).abs() < 1e-4);
        assert!((ch.mix_gain_db(MixColumnId::Monitor) - (-10.0)).abs() < 1e-4);
        assert!(ch.has_custom_mix_offsets(&visible));

        // Linked faders propagate custom-mix gain delta to routed Monitor as well.
        svc.toggle_channel_link(mic.id).unwrap();
        let ch = svc.set_channel_mix_gain(mic.id, micfx_col, 0.0).unwrap();
        assert!((ch.mix_gain_db(micfx_col) - 0.0).abs() < 1e-4);
        assert!((ch.mix_gain_db(MixColumnId::Monitor) - (-6.0)).abs() < 1e-4);

        // Resetting channel volumes resets Monitor, Stream, AND Custom Mix sends.
        let ch = svc.reset_channel_routed_volumes(mic.id).unwrap();
        assert_eq!(ch.monitor_gain_db, 0.0);
        assert_eq!(ch.stream_gain_db, 0.0);
        assert_eq!(ch.mix_gain_db(micfx_col), 0.0);
        assert!(!ch.is_muted_in_mix(micfx_col));
        assert!(!ch.has_custom_mix_offsets(&visible));
    }

    #[test]
    fn duplicate_loopback_and_output_feedback_guards_reject_and_detach() {
        let (svc, _) = make_service(MixerState::default_studio());
        let channels = svc.list_channels();
        let game = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Game)
            .unwrap()
            .id;
        let music = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Music)
            .unwrap()
            .id;
        let voice = channels
            .iter()
            .find(|c| c.kind == ChannelKind::VoiceChat)
            .unwrap()
            .id;

        // Assigning LoopbackDevice("spk-2") to Game succeeds.
        svc.set_channel_source(
            game,
            AudioSource::LoopbackDevice {
                device_id: "spk-2".into(),
            },
        )
        .unwrap();

        // Assigning the same LoopbackDevice to Music fails via set_channel_source, update_channel, and create_channel.
        let dup_err = svc
            .set_channel_source(
                music,
                AudioSource::LoopbackDevice {
                    device_id: "spk-2".into(),
                },
            )
            .unwrap_err();
        assert_eq!(dup_err.http_status_code(), 400);
        assert_eq!(dup_err.field(), Some("source"));
        assert!(dup_err.to_string().contains("Auto-Separate Apps"));

        assert_eq!(
            svc.update_channel(
                music,
                ChannelPatch {
                    source: Some(AudioSource::LoopbackDevice {
                        device_id: " spk-2 ".into(),
                    }),
                    ..Default::default()
                },
            )
            .unwrap_err()
            .field(),
            Some("source")
        );
        assert_eq!(
            svc.create_channel(ChannelConfig {
                name: "Dup".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::LoopbackDevice {
                    device_id: "spk-2".into(),
                }),
            })
            .unwrap_err()
            .field(),
            Some("source")
        );

        // Assigning a LoopbackDevice matching an active bus or custom mix output fails.
        svc.update_banana_bus(
            BananaBus::A1,
            BusPatch {
                output_device_id: Some("dev-1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let out_err = svc
            .set_channel_source(
                music,
                AudioSource::LoopbackDevice {
                    device_id: "dev-1".into(),
                },
            )
            .unwrap_err();
        assert_eq!(out_err.field(), Some("source"));
        assert!(out_err.to_string().contains("feedback"));

        let mix = svc
            .create_mix("Speakers", MixKind::Hardware, Some("spk-3".into()))
            .unwrap();
        assert_eq!(
            svc.set_channel_source(
                music,
                AudioSource::LoopbackDevice {
                    device_id: "spk-3".into(),
                },
            )
            .unwrap_err()
            .field(),
            Some("source")
        );

        // Second DefaultSystemLoopback is rejected.
        let sys_err = svc
            .set_channel_source(music, AudioSource::DefaultSystemLoopback)
            .unwrap_err();
        assert_eq!(sys_err.field(), Some("source"));
        assert!(sys_err.to_string().contains("System Audio"));

        // Duplicate Application process stem is rejected across channels.
        svc.set_channel_source(
            music,
            AudioSource::Application {
                process_name: "Spotify.exe".into(),
                pid: None,
                isolated_device_id: None,
                isolated_device_name: None,
            },
        )
        .unwrap();
        let app_err = svc
            .set_channel_source(
                voice,
                AudioSource::Application {
                    process_name: "spotify".into(),
                    pid: None,
                    isolated_device_id: None,
                    isolated_device_name: None,
                },
            )
            .unwrap_err();
        assert_eq!(app_err.field(), Some("source"));

        // Assigning an output bus or custom mix to "spk-2" detaches Game's LoopbackDevice to None.
        svc.update_banana_bus(
            BananaBus::B1,
            BusPatch {
                output_device_id: Some("spk-2".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(svc.get_channel(game).unwrap().source, AudioSource::None);

        // Assigning a custom mix to a device already captured as LoopbackDevice detaches it too.
        svc.set_channel_source(
            game,
            AudioSource::LoopbackDevice {
                device_id: "spk-4".into(),
            },
        )
        .unwrap();
        svc.update_mix(
            mix.id,
            CustomMixPatch {
                output_device_id: Some("spk-4".into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(svc.get_channel(game).unwrap().source, AudioSource::None);
    }

    #[test]
    fn unisolated_app_binding_turns_off_a1_and_isolated_enables_both() {
        let (svc, audio) = make_service(MixerState::default_studio());
        let channels = svc.list_channels();
        let game = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Game)
            .unwrap();
        let music = channels
            .iter()
            .find(|c| c.kind == ChannelKind::Music)
            .unwrap();
        assert!(game.route_to_monitor && game.route_to_stream);

        // Zero virtual sinks -> un-isolated process loopback forces A1=false (no speaker echo) + B1=true.
        let unisolated = svc
            .set_channel_source(
                game.id,
                AudioSource::Application {
                    process_name: "Valorant.exe".into(),
                    pid: Some(4400),
                    isolated_device_id: None,
                    isolated_device_name: None,
                },
            )
            .unwrap();
        assert!(!unisolated.source.is_isolated());
        assert!(!unisolated.route_to_monitor);
        assert!(unisolated.route_to_stream);

        // Same echo-safety via update_channel and create_channel.
        let patched = svc
            .update_channel(
                music.id,
                ChannelPatch {
                    source: Some(AudioSource::Application {
                        process_name: "Spotify.exe".into(),
                        pid: Some(4200),
                        isolated_device_id: None,
                        isolated_device_name: None,
                    }),
                    ..Default::default()
                },
            )
            .unwrap();
        assert!(!patched.route_to_monitor && patched.route_to_stream);

        let created = svc
            .create_channel(ChannelConfig {
                name: "Browser App".into(),
                kind: ChannelKind::Browser,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "chrome.exe".into(),
                    pid: Some(4300),
                    isolated_device_id: None,
                    isolated_device_name: None,
                }),
            })
            .unwrap();
        assert!(!created.route_to_monitor && created.route_to_stream);

        // With a virtual sink available, binding Discord isolates it to A1 while keeping B1 OFF.
        audio
            .virtual_sinks
            .write()
            .push(("wl-voice".into(), "Wave Link Voice Chat".into()));
        let voice = channels
            .iter()
            .find(|c| c.kind == ChannelKind::VoiceChat)
            .unwrap();
        svc.toggle_channel_route(voice.id, OutputBus::Monitor)
            .unwrap();
        let isolated = svc
            .set_channel_source(
                voice.id,
                AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(4100),
                    isolated_device_id: None,
                    isolated_device_name: None,
                },
            )
            .unwrap();
        assert!(isolated.source.is_isolated());
        assert!(isolated.route_to_monitor && !isolated.route_to_stream);
    }

    #[test]
    fn auto_separate_apps_and_routing_diagnostics_cover_single_and_isolated_modes() {
        let app = |pid, process_name: &str, display_name: &str, active| AudioAppInfo {
            pid,
            process_name: process_name.to_owned(),
            display_name: display_name.to_owned(),
            has_active_audio_session: active,
        };

        // 1. Single-interface mode (0 virtual sinks): binds matching empty strips + creates extra,
        // disables A1 on un-isolated apps, and guards System overlap on B1.
        let (svc, audio) = make_service(MixerState::default_studio());
        *audio.audio_apps.write() = vec![
            app(100, "Discord.exe", "Discord", true),
            app(101, "Spotify.exe", "Spotify", true),
            app(102, "chrome.exe", "Chrome", true),
            app(103, "VALORANT-Win64-Shipping.exe", "Valorant", true),
            app(104, "vlc.exe", "VLC", true),
        ];

        let summary = svc.auto_separate_apps().unwrap();
        assert_eq!(summary.bound_existing_channels, 4);
        assert_eq!(summary.created_channels, 1);
        assert_eq!(summary.isolated_count, 0);
        assert_eq!(summary.unisolated_count, 5);
        assert_eq!(summary.skipped_already_bound, 0);
        assert!(summary.system_overlap_guarded);
        assert!(summary.single_interface_mode);
        assert_eq!(
            summary.assigned_apps,
            vec!["Discord", "Spotify", "Chrome", "Valorant", "VLC"]
        );

        let state = svc.state_snapshot();
        let sys = state
            .channels
            .iter()
            .find(|c| c.source == AudioSource::DefaultSystemLoopback)
            .unwrap();
        assert!(!sys.route_to_monitor && !sys.route_to_stream);
        for app_ch in state
            .channels
            .iter()
            .filter(|c| matches!(c.source, AudioSource::Application { .. }))
        {
            assert!(!app_ch.route_to_monitor);
            if is_voice_chat_channel(app_ch) {
                assert!(
                    !app_ch.route_to_stream,
                    "voice-chat strips must never auto-route to B1"
                );
            } else {
                assert!(app_ch.route_to_stream);
            }
        }

        let diag = svc.routing_diagnostics().unwrap();
        assert!(diag.single_interface_mode);
        assert!(!diag.system_isolated);
        assert!(!diag.system_overlap_warning);
        assert_eq!(diag.unisolated_app_channels.len(), 5);
        assert!(diag.duplicate_loopback_channels.is_empty());
        assert!(diag.output_loopback_conflicts.is_empty());

        // Re-running skips already-bound apps cleanly.
        let rerun = svc.auto_separate_apps().unwrap();
        assert_eq!(rerun.skipped_already_bound, 5);
        assert!(rerun.assigned_apps.is_empty());

        // 2. Zero-active-session fallback picks up to 4 known media/voice/browser/game apps and skips notepad.
        let (svc2, audio2) = make_service(MixerState::default_studio());
        *audio2.audio_apps.write() = vec![
            app(200, "notepad.exe", "Notepad", false),
            app(201, "Discord.exe", "Discord", false),
            app(202, "Spotify.exe", "Spotify", false),
            app(203, "chrome.exe", "Chrome", false),
            app(204, "VALORANT-Win64-Shipping.exe", "Valorant", false),
            app(205, "vlc.exe", "VLC", false),
        ];
        let fallback_sum = svc2.auto_separate_apps().unwrap();
        assert_eq!(fallback_sum.assigned_apps.len(), 4);
        assert!(!fallback_sum.assigned_apps.contains(&"Notepad".to_owned()));

        // 3. Isolated mode (virtual sinks + isolated Windows default): isolates apps onto A1+B1 and leaves System routed.
        let (svc3, audio3) = make_service(MixerState::default_studio());
        *audio3.devices.write() = vec![
            AudioDeviceInfo {
                id: "hp-1".into(),
                name: "Headphones".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vad-sys".into(),
                name: "AudTato System".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vad-voice".into(),
                name: "AudTato Voice Chat".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vad-music".into(),
                name: "AudTato Music".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];
        svc3.update_banana_bus(
            BananaBus::A1,
            BusPatch {
                output_device_id: Some("hp-1".into()),
                ..Default::default()
            },
        )
        .unwrap();
        *audio3.virtual_sinks.write() = vec![
            ("vad-voice".into(), "AudTato Voice Chat".into()),
            ("vad-music".into(), "AudTato Music".into()),
        ];
        *audio3.audio_apps.write() = vec![
            app(301, "Discord.exe", "Discord", true),
            app(302, "Spotify.exe", "Spotify", true),
        ];

        let iso_sum = svc3.auto_separate_apps().unwrap();
        assert_eq!(iso_sum.isolated_count, 2);
        assert!(!iso_sum.system_overlap_guarded);
        assert!(!iso_sum.single_interface_mode);
        let iso_state = svc3.state_snapshot();
        let iso_sys = iso_state
            .channels
            .iter()
            .find(|c| c.source == AudioSource::DefaultSystemLoopback)
            .unwrap();
        assert!(iso_sys.route_to_stream, "isolated System keeps B1 routed");
        let iso_diag = svc3.routing_diagnostics().unwrap();
        assert!(iso_diag.system_isolated);
        assert!(!iso_diag.single_interface_mode);
        assert!(!iso_diag.system_overlap_warning);
    }

    #[test]
    fn apply_voicemeeter_potato_preset_builds_canonical_layout_backs_up_and_avoids_conflicts() {
        let (svc, audio) = make_service(MixerState::default_studio());
        *audio.devices.write() = vec![
            AudioDeviceInfo {
                id: "hp-1".into(),
                name: "Headphones (USB)".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vm-vaio".into(),
                name: "VoiceMeeter Input (VB-Audio VoiceMeeter VAIO)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vm-aux".into(),
                name: "VoiceMeeter Aux Input (VB-Audio VoiceMeeter AUX VAIO)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vm-vaio3".into(),
                name: "VoiceMeeter VAIO3 Input (VB-Audio VoiceMeeter VAIO3)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vb-cable".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];

        let state = svc.apply_voicemeeter_potato_preset().unwrap();
        assert_eq!(state.active_profile.as_deref(), Some("Voicemeeter Potato"));
        let strip_names: Vec<&str> = state.channels.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            strip_names,
            vec![
                "Mic 1",
                "HW Input 2",
                "HW Input 3",
                "VAIO · System",
                "VAIO Aux · Voice",
                "VAIO 3 · Music",
            ]
        );
        assert!(state.master.voicemeeter_mode);
        assert!(!state.master.dual_output_mirror_audition);
        assert_eq!(state.master.monitor_label.as_deref(), Some("A1"));
        assert_eq!(state.master.stream_label.as_deref(), Some("B1"));
        assert_eq!(
            state.master.monitor.output_device_id.as_deref(),
            Some("hp-1")
        );
        assert_eq!(
            state.master.stream.output_device_id.as_deref(),
            Some("vb-cable")
        );

        let mix_names: Vec<&str> = state.custom_mixes.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(mix_names, vec!["A2", "A3", "A4", "A5", "B2", "B3"]);
        assert_eq!(
            state.ordered_visible_mix_columns(),
            vec![
                MixColumnId::Monitor,
                MixColumnId::Custom {
                    id: state.custom_mixes[0].id
                },
                MixColumnId::Custom {
                    id: state.custom_mixes[1].id
                },
                MixColumnId::Custom {
                    id: state.custom_mixes[2].id
                },
                MixColumnId::Custom {
                    id: state.custom_mixes[3].id
                },
                MixColumnId::Stream,
                MixColumnId::Custom {
                    id: state.custom_mixes[4].id
                },
                MixColumnId::Custom {
                    id: state.custom_mixes[5].id
                },
            ]
        );
        assert_eq!(
            state.channels[3].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-vaio".into()
            }
        );
        assert_eq!(
            state.channels[4].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-aux".into()
            }
        );
        assert_eq!(
            state.channels[5].source,
            AudioSource::LoopbackDevice {
                device_id: "vm-vaio3".into()
            }
        );

        let diag = svc.routing_diagnostics().unwrap();
        assert!(diag.voicemeeter_detected);
        assert!(diag.duplicate_loopback_channels.is_empty());
        assert!(diag.output_loopback_conflicts.is_empty());

        let profiles: Vec<String> = svc
            .list_profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert!(profiles.contains(&"Before Voicemeeter Potato".to_owned()));
        assert!(profiles.contains(&"Voicemeeter Potato".to_owned()));

        // Without Voicemeeter devices installed, VAIO System falls back cleanly to echo-safe DefaultSystemLoopback.
        *audio.devices.write() = vec![AudioDeviceInfo {
            id: "hp-1".into(),
            name: "Headphones (USB)".into(),
            direction: AudioDirection::Output,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }];
        let fallback = svc.apply_voicemeeter_potato_preset().unwrap();
        assert_eq!(
            fallback.channels[3].source,
            AudioSource::DefaultSystemLoopback
        );
        assert!(!fallback.channels[3].route_to_monitor);
        assert!(fallback.channels[3].route_to_stream);
        assert_eq!(fallback.channels[4].source, AudioSource::None);
        assert_eq!(fallback.channels[5].source, AudioSource::None);
    }

    #[test]
    fn replace_mixer_snapshot_swaps_wavelink_and_potato_with_zero_bleed() {
        let mut init = MixerState::default_studio();
        let custom_engine = AudioEngineConfig {
            sample_rate: 96_000,
            buffer_frames: 128,
            exclusive_mode: true,
            safe_buffer_mode: false,
        };
        init.engine = custom_engine;
        init.master.audition_mode = AuditionMode::Both;
        let mic_id = init.channels[5].id;

        let (svc, audio) = make_service(init);
        svc.set_selected_spectrum_channel(Some(mic_id)).unwrap();
        svc.save_profile("Before Voicemeeter Potato").unwrap();
        let wl_snap = svc.state_snapshot().to_snapshot();

        // Case-insensitive lookup works without modifying live state.
        let found = svc
            .find_profile_snapshot("before voicemeeter potato")
            .unwrap()
            .expect("profile snapshot found case-insensitively");
        assert_eq!(found.channels.len(), 6);
        assert_eq!(svc.find_profile_snapshot("missing").unwrap(), None);
        assert_eq!(svc.find_profile_snapshot("   ").unwrap(), None);

        // Prepare a Voicemeeter Potato snapshot with a different engine config (must not overwrite live engine).
        let mut potato_state = MixerState::voicemeeter_potato_preset(&[]);
        potato_state.engine = AudioEngineConfig {
            sample_rate: 44_100,
            buffer_frames: 512,
            exclusive_mode: false,
            safe_buffer_mode: false,
        };
        let potato_snap = potato_state.to_snapshot();

        let mut rx = svc.subscribe_events();
        let vm_live = svc
            .replace_mixer_snapshot(potato_snap, Some("Voicemeeter Potato".into()))
            .unwrap();
        assert_eq!(vm_live.engine, custom_engine);
        assert_eq!(vm_live.selected_spectrum_channel, None);
        assert_eq!(
            vm_live.active_profile.as_deref(),
            Some("Voicemeeter Potato")
        );
        assert!(vm_live.master.voicemeeter_mode);
        assert!(!vm_live.master.dual_output_mirror_audition);
        assert_eq!(
            vm_live
                .channels
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Mic 1",
                "HW Input 2",
                "HW Input 3",
                "VAIO · System",
                "VAIO Aux · Voice",
                "VAIO 3 · Music",
            ]
        );
        assert_eq!(vm_live.custom_mixes.len(), 6);
        assert_eq!(vm_live.visible_mix_count(), 8);
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::StateUpdated { revision, ref state }
                if revision == vm_live.revision && state.revision == revision
        ));

        // Swap back to Wave Link and confirm zero Potato bleed.
        let wl_live = svc
            .replace_mixer_snapshot(wl_snap, Some("Wave Link".into()))
            .unwrap();
        assert_eq!(wl_live.engine, custom_engine);
        assert!(!wl_live.master.voicemeeter_mode);
        assert!(wl_live.master.dual_output_mirror_audition);
        assert_eq!(wl_live.master.audition_mode, AuditionMode::Both);
        assert!(wl_live.custom_mixes.is_empty());
        assert!(wl_live.mix_order.is_empty());
        assert_eq!(wl_live.visible_mix_count(), 2);
        assert_eq!(
            wl_live
                .channels
                .iter()
                .map(|c| c.name.as_str())
                .collect::<Vec<_>>(),
            vec!["System", "Game", "Music", "Voice Chat", "Browser", "Mic"]
        );

        // Only displaced isolated apps are released; identically preserved ones stay untouched.
        *audio.virtual_sinks.write() = vec![
            ("wl-music".into(), "Wave Link Music".into()),
            ("wl-voice".into(), "Wave Link Voice Chat".into()),
        ];
        svc.create_app_channel(AudioAppInfo {
            pid: 4200,
            process_name: "Spotify.exe".into(),
            display_name: "Spotify".into(),
            has_active_audio_session: true,
        })
        .unwrap();
        svc.create_app_channel(AudioAppInfo {
            pid: 4100,
            process_name: "Discord.exe".into(),
            display_name: "Discord".into(),
            has_active_audio_session: true,
        })
        .unwrap();

        let mut next = MixerState::voicemeeter_potato_preset(&[]);
        next.channels[5].source = AudioSource::Application {
            process_name: "spotify".into(),
            pid: Some(4200),
            isolated_device_id: Some("wl-music".into()),
            isolated_device_name: Some("Wave Link Music".into()),
        };
        svc.replace_mixer_snapshot(next.to_snapshot(), None)
            .unwrap();
        assert_eq!(*audio.reset_pids.read(), vec![4100]);
    }

    #[test]
    fn set_voicemeeter_mode_separates_buses_and_resets_audition_cleanly() {
        let (svc, audio) = make_service(MixerState::default_studio());
        svc.set_telemetry_power_mode(true, true);
        assert_eq!(*audio.telemetry_power.read(), (true, true));

        let mut rx = svc.subscribe_events();
        let vm = svc.set_voicemeeter_mode(true).unwrap();
        assert!(vm.voicemeeter_mode);
        assert!(!vm.dual_output_mirror_audition);
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::MasterUpdated { .. }
        ));

        let mix = svc.create_mix("A2", MixKind::Hardware, None).unwrap();
        svc.set_audition_mode(AuditionMode::Stream).unwrap();
        svc.set_audition_custom_mix(mix.id).unwrap();

        let wl = svc.set_voicemeeter_mode(false).unwrap();
        assert!(!wl.voicemeeter_mode);
        assert!(wl.dual_output_mirror_audition);
        assert_eq!(wl.audition_custom_mix_id, None);
        assert_eq!(wl.audition_mode, AuditionMode::Monitor);
        assert_eq!(wl.monitor_output_mix, OutputBus::Monitor);
        assert_eq!(
            wl.effective_audition_target(&svc.list_mixes()),
            AuditionTarget::Monitor
        );
    }

    #[test]
    fn fix_routing_conflicts_clears_duplicates_output_loops_and_system_overlap() {
        let mut legacy = MixerState::empty();
        legacy.master.monitor.output_device_id = Some("out-a1".into());

        let mut sys_primary = ChannelState::from_config(
            ChannelConfig {
                name: "System".into(),
                kind: ChannelKind::System,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultSystemLoopback),
            },
            0,
        );
        sys_primary.set_route(BananaBus::A1, true);
        sys_primary.set_route(BananaBus::B1, true);

        let sys_dup = ChannelState::from_config(
            ChannelConfig {
                name: "System Dup".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::DefaultSystemLoopback),
            },
            1,
        );

        let loop_keep = ChannelState::from_config(
            ChannelConfig {
                name: "VAIO".into(),
                kind: ChannelKind::Music,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::LoopbackDevice {
                    device_id: "vaio-1".into(),
                }),
            },
            2,
        );
        let loop_dup = ChannelState::from_config(
            ChannelConfig {
                name: "VAIO Dup".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::LoopbackDevice {
                    device_id: "vaio-1".into(),
                }),
            },
            3,
        );
        let loop_out_conflict = ChannelState::from_config(
            ChannelConfig {
                name: "Feedback".into(),
                kind: ChannelKind::Aux,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::LoopbackDevice {
                    device_id: "out-a1".into(),
                }),
            },
            4,
        );
        let app_ch = ChannelState::from_config(
            ChannelConfig {
                name: "Discord".into(),
                kind: ChannelKind::VoiceChat,
                input_device_id: None,
                color_accent: None,
                source: Some(AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(42),
                    isolated_device_id: None,
                    isolated_device_name: None,
                }),
            },
            5,
        );

        legacy.channels = vec![
            sys_primary.clone(),
            sys_dup.clone(),
            loop_keep.clone(),
            loop_dup.clone(),
            loop_out_conflict.clone(),
            app_ch,
        ];

        let (svc, audio) = make_service(legacy);
        *audio.devices.write() = vec![AudioDeviceInfo {
            id: "out-a1".into(),
            name: "Headphones".into(),
            direction: AudioDirection::Output,
            is_default: true,
            is_elgato_virtual: false,
            sample_rate: 48_000,
            channels: 2,
        }];

        let before = svc.routing_diagnostics().unwrap();
        assert_eq!(before.duplicate_loopback_channels.len(), 2);
        assert_eq!(before.output_loopback_conflicts, vec![loop_out_conflict.id]);
        assert!(before.system_overlap_warning);

        let mut rx = svc.subscribe_events();
        let fixes = svc.fix_routing_conflicts().unwrap();
        assert_eq!(fixes, 4);
        assert!(matches!(
            rx.try_recv().unwrap(),
            MixerEvent::StateUpdated { .. }
        ));

        assert_eq!(
            svc.get_channel(loop_keep.id).unwrap().source,
            AudioSource::LoopbackDevice {
                device_id: "vaio-1".into()
            }
        );
        assert_eq!(
            svc.get_channel(sys_dup.id).unwrap().source,
            AudioSource::None
        );
        assert_eq!(
            svc.get_channel(loop_dup.id).unwrap().source,
            AudioSource::None
        );
        assert_eq!(
            svc.get_channel(loop_out_conflict.id).unwrap().source,
            AudioSource::None
        );

        let sys_after = svc.get_channel(sys_primary.id).unwrap();
        assert!(!sys_after.route_to_monitor);
        assert!(!sys_after.route_to_stream);

        let after = svc.routing_diagnostics().unwrap();
        assert!(after.duplicate_loopback_channels.is_empty());
        assert!(after.output_loopback_conflicts.is_empty());
        assert!(!after.system_overlap_warning);
        assert_eq!(svc.fix_routing_conflicts().unwrap(), 0);
    }

    #[test]
    fn endpoint_app_sessions_validation_and_mutation() {
        let (svc, audio) = make_service(MixerState::empty());
        *audio.app_sessions.write() = vec![EndpointAppSession {
            endpoint_id: "ep-1".into(),
            pid: 4200,
            process_name: "Spotify.exe".into(),
            display_name: "Spotify".into(),
            volume: 0.75,
            muted: false,
            active: true,
        }];

        let sessions = svc.list_endpoint_app_sessions().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0].process_name, "Spotify.exe");

        // Valid trimmed volume + boundary values + mute updates persist.
        svc.set_app_session_volume(" ep-1 ", " spotify ", None, 0.25)
            .unwrap();
        svc.set_app_session_mute(" ep-1 ", "Spotify.exe", Some(4200), true)
            .unwrap();
        let after = svc.list_endpoint_app_sessions().unwrap();
        assert!((after[0].volume - 0.25).abs() < 1e-6);
        assert!(after[0].muted);

        svc.set_app_session_volume("ep-1", "Spotify.exe", None, 0.0)
            .unwrap();
        svc.set_app_session_volume("ep-1", "Spotify.exe", None, 1.0)
            .unwrap();
        svc.set_app_session_mute("ep-1", "Spotify.exe", None, false)
            .unwrap();
        let reset = svc.list_endpoint_app_sessions().unwrap();
        assert!((reset[0].volume - 1.0).abs() < 1e-6);
        assert!(!reset[0].muted);

        // Edge validation rejects non-finite / out-of-range volume and blank identifiers.
        for bad_vol in [f32::NAN, f32::INFINITY, -0.01, 1.01] {
            let err = svc
                .set_app_session_volume("ep-1", "Spotify.exe", None, bad_vol)
                .unwrap_err();
            assert_eq!(err.field(), Some("volume"));
        }
        for bad_ep in ["", "   "] {
            assert_eq!(
                svc.set_app_session_volume(bad_ep, "Spotify.exe", None, 0.5)
                    .unwrap_err()
                    .field(),
                Some("endpoint_id")
            );
            assert_eq!(
                svc.set_app_session_mute(bad_ep, "Spotify.exe", None, true)
                    .unwrap_err()
                    .field(),
                Some("endpoint_id")
            );
        }
        for bad_proc in ["", " \t "] {
            assert_eq!(
                svc.set_app_session_volume("ep-1", bad_proc, None, 0.5)
                    .unwrap_err()
                    .field(),
                Some("process_name")
            );
            assert_eq!(
                svc.set_app_session_mute("ep-1", bad_proc, None, true)
                    .unwrap_err()
                    .field(),
                Some("process_name")
            );
        }
    }

    #[test]
    fn discord_stream_safe_guards_feedback_screenshare_leak_and_cable_hijack() {
        let (svc, audio) = make_service(MixerState::default_studio());
        *audio.devices.write() = vec![
            AudioDeviceInfo {
                id: "hp-1".into(),
                name: "Headphones".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "wl-game".into(),
                name: "Wave Link Game".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: true,
                sample_rate: 48_000,
                channels: 2,
            },
            AudioDeviceInfo {
                id: "vb-cable".into(),
                name: "CABLE Input (VB-Audio Virtual Cable)".into(),
                direction: AudioDirection::Output,
                is_default: false,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            },
        ];

        // 1. Recommended Discord cable (vb-cable) is protected when wl-game is also present.
        let (blocked, _) = svc.isolation_device_ids_snapshot(None);
        assert!(blocked.iter().any(|id| id == "vb-cable"));

        // 2. Creating Valorant app channel automatically guards System loopback overlap.
        let valorant = svc
            .create_app_channel(AudioAppInfo {
                pid: 4400,
                process_name: "VALORANT-Win64-Shipping.exe".into(),
                display_name: "Valorant".into(),
                has_active_audio_session: true,
            })
            .unwrap();
        assert_eq!(valorant.kind, ChannelKind::Game);
        let sys_after = svc
            .list_channels()
            .into_iter()
            .find(|c| c.source == AudioSource::DefaultSystemLoopback)
            .unwrap();
        assert!(!sys_after.route_to_monitor && !sys_after.route_to_stream);

        // 3. Put isolated Discord onto Voice Chat with unsafe A1+B1 routing on a Shared endpoint.
        let voice_id = svc
            .list_channels()
            .into_iter()
            .find(|c| c.kind == ChannelKind::VoiceChat)
            .unwrap()
            .id;
        svc.update_channel(
            voice_id,
            ChannelPatch {
                source: Some(AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(4100),
                    isolated_device_id: Some("wl-game".into()),
                    isolated_device_name: Some("Wave Link Game".into()),
                }),
                route_to_monitor: Some(true),
                route_to_stream: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let before = svc.routing_diagnostics().unwrap();
        assert!(before.discord_feedback_risk);
        assert!(before.discord_screenshare_voice_leak_risk);

        // 4. Shared-only Discord Stream Safe enables Direct Passthrough and clears both risks.
        let summary_shared = svc.set_discord_stream_safe(true).unwrap();
        assert!(summary_shared.enabled);
        assert!(summary_shared.direct_discord_passthrough);
        assert!(!summary_shared.exclusive_monitor_active);
        assert_eq!(*audio.reset_pids.read(), vec![4100]);
        let voice_shared = svc.get_channel(voice_id).unwrap();
        assert!(!voice_shared.source.is_isolated());
        assert!(!voice_shared.route_to_monitor && !voice_shared.route_to_stream);
        let after_shared = svc.routing_diagnostics().unwrap();
        assert!(!after_shared.discord_feedback_risk);
        assert!(!after_shared.discord_screenshare_voice_leak_risk);
        assert!(after_shared.discord_stream_safe_active);

        // 5. Exclusive Monitor hardware keeps isolated Discord on A1 while keeping B1 off.
        audio.exclusive_active.store(true, Ordering::Relaxed);
        svc.update_channel(
            voice_id,
            ChannelPatch {
                source: Some(AudioSource::Application {
                    process_name: "Discord.exe".into(),
                    pid: Some(4100),
                    isolated_device_id: Some("wl-game".into()),
                    isolated_device_name: Some("Wave Link Game".into()),
                }),
                route_to_monitor: Some(true),
                route_to_stream: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
        let summary_excl = svc.set_discord_stream_safe(true).unwrap();
        assert!(summary_excl.exclusive_monitor_active);
        assert!(!summary_excl.direct_discord_passthrough);
        let voice_excl = svc.get_channel(voice_id).unwrap();
        assert!(voice_excl.route_to_monitor);
        assert!(!voice_excl.route_to_stream);
        let after_excl = svc.routing_diagnostics().unwrap();
        assert!(!after_excl.discord_feedback_risk);
        assert!(!after_excl.discord_screenshare_voice_leak_risk);
        assert!(after_excl.primary_exclusive_active);
    }

    #[test]
    fn export_and_import_profiles_validate_names_and_strip_stale_pids() {
        let (svc, _) = make_service(MixerState::default_studio());

        let mut snap = MixerState::default_studio().to_snapshot();
        snap.channels[0].source = AudioSource::Application {
            process_name: "Spotify.exe".into(),
            pid: Some(9001),
            isolated_device_id: None,
            isolated_device_name: None,
        };
        let summary = svc
            .import_profile(Profile {
                name: "  Streaming  ".into(),
                updated_at_ms: 0,
                snapshot: snap,
            })
            .unwrap();
        assert_eq!(summary.name, "Streaming");
        assert!(summary.updated_at_ms > 0);

        let exported = svc.export_profiles().unwrap();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].name, "Streaming");
        assert!(matches!(
            exported[0].snapshot.channels[0].source,
            AudioSource::Application { pid: None, .. }
        ));

        // Rejects path traversal and invalid snapshot values.
        assert!(svc
            .import_profile(Profile {
                name: "../evil".into(),
                updated_at_ms: 1,
                snapshot: MixerState::default_studio().to_snapshot(),
            })
            .is_err());
    }
}
