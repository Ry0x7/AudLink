use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::RwLock;
use tokio::sync::{broadcast, watch};

use uuid::Uuid;

use crate::domain::models::{
    infer_channel_kind_for_app, AntiFeedbackConfig, AudioAppInfo, AudioDeviceInfo, AudioDirection,
    AudioEngineConfig, AudioEngineStatus, AudioSource, AuditionMode, AuditionTarget, BananaBus,
    BusPatch, ChannelConfig, ChannelId, ChannelKind, ChannelMixSend, ChannelPatch, ChannelState,
    CustomMixPatch, CustomMixState, DspChainConfig, DualOutputMode, InputChannelMode,
    IntellipanConfig, MasterBusState, MeterSnapshot, MixColumnId, MixId, MixKind, MixerEvent,
    MixerSnapshot, MixerState, OutputBus, PluginDescriptor, PluginParamValue, PluginSlotState,
    Profile, ProfileSummary, RecorderStatus, RecordingSource, SimpleFxConfig, SoundPad,
    SpatialConfig, SpatialPreset, VoicePreset, WavBitDepth, MAX_CHANNELS, MAX_CHANNEL_PLUGINS,
    MAX_CUSTOM_MIXES, MAX_GAIN_DB, MAX_NAME_LEN, MAX_PLUGIN_PARAMS, MIN_GAIN_DB,
};
use crate::domain::ports::{AudioBackend, ProfileRepository};
use crate::domain::presets::{apply_simple_comp_gate, apply_voice_preset};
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
use crate::error::{AudLinkError, Result};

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
            .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))
    }

    pub fn create_channel(&self, mut config: ChannelConfig) -> Result<ChannelState> {
        validate_channel_config(&config)?;
        config.name = validate_name("name", &config.name)?;
        if let Some(color) = config.color_accent.take() {
            config.color_accent = Some(validate_color_accent("color_accent", &color)?);
        }
        let mut isolated_for_rollback: Option<AudioSource> = None;
        if let Some(source) = config.source.take() {
            let valid = validate_audio_source(&source)?;
            let was_isolated = valid.is_isolated();
            let resolved = self.try_isolate_source(valid, config.kind, None);
            if !was_isolated && resolved.is_isolated() {
                isolated_for_rollback = Some(resolved.clone());
            }
            config.source = Some(resolved);
        }

        let res = self.mutate_state(|state| {
            if state.channels.len() >= MAX_CHANNELS {
                return Err(AudLinkError::LimitExceeded {
                    resource: "channels",
                    max: MAX_CHANNELS,
                });
            }
            let ch = ChannelState::from_config(config, state.channels.len());
            state.channels.push(ch.clone());
            Ok(ch)
        });
        let (channel, revision) = match res {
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
        Ok(channel)
    }

    /// Wave Link-style 1-click app channel creation: infers clean channel name and
    /// `ChannelKind`, isolates the app onto a free virtual playback sink when available
    /// (routing to both A1 Monitor and B1 Stream), and falls back cleanly to `PROCESS_LOOPBACK`.
    pub fn create_app_channel(&self, app: AudioAppInfo) -> Result<ChannelState> {
        let process_name = validate_ident("process_name", &app.process_name)?;
        if app.pid == 0 {
            return Err(AudLinkError::validation(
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

        let res = self.mutate_state(|state| {
            if state.channels.len() >= MAX_CHANNELS {
                return Err(AudLinkError::LimitExceeded {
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
            // Isolated apps are off physical speakers, so route to BOTH A1 + B1.
            // Process-loopback fallback stays off A1 by default to prevent speaker doubling.
            ch.set_route(BananaBus::A1, is_isolated);
            ch.set_route(BananaBus::B1, true);
            state.channels.push(ch.clone());
            Ok(ch)
        });
        let (channel, revision) = match res {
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
        Ok(channel)
    }

    pub fn update_channel(&self, id: ChannelId, mut patch: ChannelPatch) -> Result<ChannelState> {
        validate_channel_patch(&patch)?;

        let existing = self.get_channel(id)?;
        let old_source = existing.source.clone();
        let mut isolated_for_rollback: Option<AudioSource> = None;
        let mut newly_isolated = false;
        if let Some(source) = patch.source.take() {
            let valid = validate_audio_source(&source)?;
            let was_isolated = valid.is_isolated();
            let target_kind = patch.kind.unwrap_or(existing.kind);
            let resolved = self.try_isolate_source(valid, target_kind, Some(id));
            if !was_isolated && resolved.is_isolated() {
                isolated_for_rollback = Some(resolved.clone());
                newly_isolated = true;
            }
            patch.source = Some(resolved);
        }

        let res = self.mutate_state(|state| {
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;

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
                ch.set_source(source);
                if newly_isolated {
                    ch.set_route(BananaBus::A1, true);
                    ch.set_route(BananaBus::B1, true);
                }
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
            Ok(ch.clone())
        });
        let (updated, revision) = match res {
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                    return Err(AudLinkError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                    return Err(AudLinkError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                    return Err(AudLinkError::not_found("mix", mix_id.to_string()));
                }
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == id)
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                    return Err(AudLinkError::not_found("channel", id.to_string()));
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
                return Err(AudLinkError::NotFound {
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
            return Err(AudLinkError::LimitExceeded {
                resource: "sound pads",
                max: MAX_SOUND_PADS,
            });
        }
        let mut ids = HashSet::new();
        for pad in &pads {
            validate_sound_pad(pad)?;
            if !ids.insert(pad.id.as_str()) {
                return Err(AudLinkError::validation("sound_pad.id", "must be unique"));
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
            .ok_or_else(|| AudLinkError::not_found("sound pad", id))?;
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
            .ok_or_else(|| AudLinkError::not_found("plugin", plugin_id))?;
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
                return Err(AudLinkError::validation(
                    "order",
                    "must contain every existing channel id exactly once",
                ));
            }
            let unique: HashSet<ChannelId> = ordered_ids.iter().copied().collect();
            if unique.len() != ordered_ids.len() {
                return Err(AudLinkError::validation(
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
                    .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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
            let detached_state = (!released_isolated.is_empty()).then(|| state.clone());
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
                return Err(AudLinkError::not_found("mix", mix_id.to_string()));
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
            .ok_or_else(|| AudLinkError::not_found("profile", name.clone()))?;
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
            return Err(AudLinkError::not_found("profile", name));
        }

        let mut guard = self.state.write();
        if guard.active_profile.as_deref() == Some(name.as_str()) {
            guard.active_profile = None;
        }
        Ok(())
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
            mix_order: Vec::new(),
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

        let (next_state, revision) = self.mutate_state(|state| {
            state.channels = parsed.channels;
            state.master = parsed.master;
            state.custom_mixes = parsed.custom_mixes;
            state.mix_order.clear();
            state.selected_spectrum_channel = None;
            state.active_profile = Some(final_name.clone());
            normalize_state(state);
            Ok(state.clone())
        })?;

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

    pub fn list_audio_apps(&self) -> Result<Vec<AudioAppInfo>> {
        self.audio.list_audio_apps()
    }

    /// Rebinds a channel's capture source; automatically isolates app sources onto a free
    /// virtual sink when available and resets any previously isolated app back to OS default.
    pub fn set_channel_source(&self, id: ChannelId, source: AudioSource) -> Result<ChannelState> {
        let source = validate_audio_source(&source)?;
        let existing = self.get_channel(id)?;
        let old_source = existing.source.clone();
        let was_isolated = source.is_isolated();
        let resolved = self.try_isolate_source(source, existing.kind, Some(id));
        let newly_isolated = !was_isolated && resolved.is_isolated();
        let rollback = newly_isolated.then(|| resolved.clone());

        let res = self.mutate_channel(id, |ch| {
            ch.set_source(resolved);
            if newly_isolated {
                ch.set_route(BananaBus::A1, true);
                ch.set_route(BananaBus::B1, true);
            }
            Ok(())
        });
        match res {
            Ok(updated) => {
                if old_source.is_isolated() && old_source != updated.source {
                    self.release_isolated_source(&old_source);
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
            return Err(AudLinkError::validation("name", "must not be empty"));
        }
        if trimmed.chars().count() > 40 {
            return Err(AudLinkError::validation(
                "name",
                "must be at most 40 characters",
            ));
        }
        if trimmed.chars().any(char::is_control) {
            return Err(AudLinkError::validation(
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
                return Err(AudLinkError::validation(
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
        self.mutate_and_broadcast(|state| {
            let count = state.custom_mixes.len();
            if count >= MAX_CUSTOM_MIXES {
                return Err(AudLinkError::LimitExceeded {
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
        })
    }

    pub fn update_mix(&self, id: MixId, patch: CustomMixPatch) -> Result<CustomMixState> {
        validate_custom_mix_patch(&patch)?;
        let mut released_isolated: Vec<AudioSource> = Vec::new();
        let updated = self.mutate_and_broadcast(|state| {
            let mix = state
                .custom_mixes
                .iter_mut()
                .find(|m| m.id == id)
                .ok_or_else(|| AudLinkError::not_found("mix", id.to_string()))?;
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
                return Err(AudLinkError::not_found("mix", id.to_string()));
            }
            if state.visible_mix_count() == 0 {
                return Err(AudLinkError::validation(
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
                    return Err(AudLinkError::validation(
                        "mix_order",
                        "contains duplicate mix ids",
                    ));
                }
                if let MixColumnId::Custom { id } = col {
                    if !valid_customs.contains(id) {
                        return Err(AudLinkError::not_found("mix", id.to_string()));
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
                return Err(AudLinkError::not_found("mix", mix_id.to_string()));
            }
            let ch = state
                .channels
                .iter_mut()
                .find(|c| c.id == channel_id)
                .ok_or_else(|| AudLinkError::not_found("channel", channel_id.to_string()))?;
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
                return Err(AudLinkError::LimitExceeded {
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
                return Err(AudLinkError::validation(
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
                .ok_or_else(|| AudLinkError::not_found("channel", id.to_string()))?;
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

/// Detaches any isolated `AudioSource::Application` channels that pointed at `device_id`
/// so assigning an output bus or custom mix (such as `MicFX`) to a virtual sink never
/// causes an app channel to share that sink with AudLink's own mic/mix output.
fn detach_isolated_apps_from_device(state: &mut MixerState, device_id: &str) -> Vec<AudioSource> {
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
        }
    }
    released
}

fn process_stem_key(name: &str) -> String {
    let lower = name.trim().to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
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
            return Err(AudLinkError::LimitExceeded {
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
        .ok_or_else(|| AudLinkError::not_found("plugin slot", slot_id.to_string()))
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
        virtual_sinks: RwLock<Vec<(String, String)>>,
        reset_pids: RwLock<Vec<u32>>,
    }

    impl StubAudioBackend {
        fn new() -> Self {
            let (meter_tx, _) = watch::channel(MeterSnapshot::default());
            Self {
                fail_apply: AtomicBool::new(false),
                applied_revisions: RwLock::new(Vec::new()),
                meter_tx,
                virtual_sinks: RwLock::new(Vec::new()),
                reset_pids: RwLock::new(Vec::new()),
            }
        }
    }

    impl AudioBackend for StubAudioBackend {
        fn backend_name(&self) -> &'static str {
            "stub"
        }

        fn list_devices(&self) -> Result<Vec<AudioDeviceInfo>> {
            Ok(vec![AudioDeviceInfo {
                id: "dev-1".into(),
                name: "Headphones".into(),
                direction: AudioDirection::Output,
                is_default: true,
                is_elgato_virtual: false,
                sample_rate: 48_000,
                channels: 2,
            }])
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
                return Err(AudLinkError::AudioBackend("simulated disconnect".into()));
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
            AudioEngineStatus {
                running: true,
                backend_name: "stub".into(),
                sample_rate: 48_000,
                buffer_frames: 256,
                xrun_count: 0,
                exclusive_active: false,
                output_format: "32-bit Float Shared".into(),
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
            Err(AudLinkError::LimitExceeded { .. })
        ));

        svc.delete_mix(mix.id).unwrap();
        assert!(svc.get_channel(ch).unwrap().custom_sends.is_empty());
        assert!(matches!(
            svc.delete_mix(mix.id),
            Err(AudLinkError::NotFound { .. })
        ));
        assert!(matches!(
            svc.set_channel_mix_send(ch, mix.id, None, None, None),
            Err(AudLinkError::NotFound { .. })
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
            Err(AudLinkError::NotFound { .. })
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
        assert_eq!(mic.input_mode, InputChannelMode::MonoLeft);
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

        // Second app finds no free sink -> falls back cleanly to PROCESS_LOOPBACK (A1 off, B1 on).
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
        assert!(!discord.route_to_monitor && discord.route_to_stream);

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
        assert!(live.master.dual_output_mirror_audition);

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
}
