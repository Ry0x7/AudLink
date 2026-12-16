use std::collections::HashSet;

use crate::domain::models::{
    AntiFeedbackConfig, AudioEngineConfig, AudioEnhancerConfig, AudioSource, AutoGainConfig,
    BusPatch, ChannelConfig, ChannelId, ChannelMixSend, ChannelPatch, ChannelState,
    CompressorConfig, CustomMixPatch, CustomMixState, DeEsserConfig, DspChainConfig, EqConfig,
    HighPassFilterConfig, IntellipanConfig, LimiterConfig, MasterBusState, MixerSnapshot,
    NoiseGateConfig, NoiseSuppressionConfig, ParametricEqBand, PluginSlotState,
    SidechainDuckConfig, SimpleFxConfig, SoundPad, SpatialConfig, VoiceEnhancerConfig,
    MAX_AGC_BOOST_DB, MAX_AGC_CUT_DB, MAX_AGC_FLOOR_DB, MAX_AGC_TARGET_LUFS,
    MAX_ANTI_FEEDBACK_SHIFT_HZ, MAX_BUFFER_FRAMES, MAX_CHANNELS, MAX_CHANNEL_PLUGINS,
    MAX_COMP_ATTACK_MS, MAX_COMP_KNEE_DB, MAX_COMP_MAKEUP_DB, MAX_COMP_RATIO, MAX_COMP_RELEASE_MS,
    MAX_COMP_THRESHOLD_DB, MAX_CUSTOM_MIXES, MAX_DUCK_ATTACK_MS, MAX_DUCK_DEPTH_DB,
    MAX_DUCK_RELEASE_MS, MAX_DUCK_THRESHOLD_DB, MAX_EQ_FREQ_HZ, MAX_EQ_GAIN_DB, MAX_EQ_Q,
    MAX_GAIN_DB, MAX_GATE_ATTACK_MS, MAX_GATE_HOLD_MS, MAX_GATE_HYSTERESIS_DB, MAX_GATE_RANGE_DB,
    MAX_GATE_RELEASE_MS, MAX_GATE_THRESHOLD_DB, MAX_IDENT_LEN, MAX_INPUT_TRIM_DB,
    MAX_LIMITER_CEILING_DB, MAX_LIMITER_RELEASE_MS, MAX_NAME_LEN, MAX_PLUGIN_PARAMS,
    MAX_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_CROSSFEED, MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ,
    MAX_SPATIAL_WIDTH, MIN_AGC_FLOOR_DB, MIN_AGC_TARGET_LUFS, MIN_ANTI_FEEDBACK_SHIFT_HZ,
    MIN_BUFFER_FRAMES, MIN_COMP_ATTACK_MS, MIN_COMP_KNEE_DB, MIN_COMP_MAKEUP_DB, MIN_COMP_RATIO,
    MIN_COMP_RELEASE_MS, MIN_COMP_THRESHOLD_DB, MIN_DUCK_ATTACK_MS, MIN_DUCK_DEPTH_DB,
    MIN_DUCK_RELEASE_MS, MIN_DUCK_THRESHOLD_DB, MIN_EQ_FREQ_HZ, MIN_EQ_GAIN_DB, MIN_EQ_Q,
    MIN_GAIN_DB, MIN_GATE_ATTACK_MS, MIN_GATE_HOLD_MS, MIN_GATE_HYSTERESIS_DB, MIN_GATE_RANGE_DB,
    MIN_GATE_RELEASE_MS, MIN_GATE_THRESHOLD_DB, MIN_INPUT_TRIM_DB, MIN_LIMITER_CEILING_DB,
    MIN_LIMITER_RELEASE_MS, MIN_SPATIAL_AZIMUTH_DEG, MIN_SPATIAL_CROSSFEED, MIN_SPATIAL_DEPTH,
    MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH, SUPPORTED_SAMPLE_RATES,
};
use crate::error::{AudTatoError, Result};

pub fn validate_finite(field: &str, value: f32) -> Result<()> {
    if value.is_finite() {
        Ok(())
    } else {
        Err(AudTatoError::validation(
            field,
            "must be a finite number (NaN/Inf rejected)",
        ))
    }
}

pub fn validate_range(field: &str, value: f32, min: f32, max: f32) -> Result<()> {
    validate_finite(field, value)?;
    if (min..=max).contains(&value) {
        Ok(())
    } else {
        Err(AudTatoError::validation(
            field,
            format!("must be between {min} and {max}"),
        ))
    }
}

pub fn validate_gain_db(field: &str, gain_db: f32) -> Result<()> {
    validate_range(field, gain_db, MIN_GAIN_DB, MAX_GAIN_DB)
}

pub fn validate_name(field: &str, raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AudTatoError::validation(field, "must not be empty"));
    }
    if trimmed.chars().count() > MAX_NAME_LEN {
        return Err(AudTatoError::validation(
            field,
            format!("must be at most {MAX_NAME_LEN} characters"),
        ));
    }
    if trimmed.chars().any(|c| c.is_control()) {
        return Err(AudTatoError::validation(
            field,
            "must not contain control characters",
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates a profile name and blocks path traversal characters for file-backed storage.
pub fn validate_profile_name(raw: &str) -> Result<String> {
    let name = validate_name("profile_name", raw)?;
    if name.contains('/') || name.contains('\\') || name.contains("..") || name == "." {
        return Err(AudTatoError::validation(
            "profile_name",
            "must not contain path separators or traversal segments",
        ));
    }
    Ok(name)
}

/// Trims and bounds an opaque identifier (device id, process name, plugin path).
pub fn validate_ident(field: &str, raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(AudTatoError::validation(field, "must not be empty"));
    }
    if trimmed.chars().count() > MAX_IDENT_LEN || trimmed.chars().any(char::is_control) {
        return Err(AudTatoError::validation(
            field,
            format!("must be at most {MAX_IDENT_LEN} printable characters"),
        ));
    }
    Ok(trimmed.to_owned())
}

/// Validates and normalizes (trims) a channel capture source.
pub fn validate_audio_source(source: &AudioSource) -> Result<AudioSource> {
    Ok(match source {
        AudioSource::InputDevice { device_id } => AudioSource::InputDevice {
            device_id: validate_ident("source.device_id", device_id)?,
        },
        AudioSource::LoopbackDevice { device_id } => AudioSource::LoopbackDevice {
            device_id: validate_ident("source.device_id", device_id)?,
        },
        AudioSource::Application {
            process_name,
            pid,
            isolated_device_id,
            isolated_device_name,
        } => {
            if *pid == Some(0) {
                return Err(AudTatoError::validation(
                    "source.pid",
                    "must not be the idle process",
                ));
            }
            let isolated_device_id = isolated_device_id
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| validate_ident("source.isolated_device_id", s))
                .transpose()?;
            let isolated_device_name = isolated_device_name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map(|s| validate_ident("source.isolated_device_name", s))
                .transpose()?;
            AudioSource::Application {
                process_name: validate_ident("source.process_name", process_name)?,
                pid: *pid,
                isolated_device_id,
                isolated_device_name,
            }
        }
        other => other.clone(),
    })
}

pub fn validate_custom_mix(mix: &CustomMixState) -> Result<()> {
    validate_name("mix.name", &mix.name)?;
    validate_gain_db("mix.gain_db", mix.gain_db)?;
    validate_color_accent("mix.color_accent", &mix.color_accent)?;
    if let Some(id) = &mix.output_device_id {
        validate_ident("mix.output_device_id", id)?;
    }
    Ok(())
}

pub fn validate_custom_mix_patch(patch: &CustomMixPatch) -> Result<()> {
    if let Some(name) = &patch.name {
        validate_name("name", name)?;
    }
    if let Some(db) = patch.gain_db {
        validate_gain_db("gain_db", db)?;
    }
    if let Some(color) = &patch.color_accent {
        validate_color_accent("color_accent", color)?;
    }
    match patch.output_device_id.as_deref() {
        Some(id) if !id.trim().is_empty() => validate_ident("output_device_id", id).map(drop),
        _ => Ok(()),
    }
}

pub fn validate_plugin_slot(slot: &PluginSlotState) -> Result<()> {
    validate_ident("plugin.plugin_id", &slot.plugin_id)?;
    validate_ident("plugin.name", &slot.name)?;
    validate_ident("plugin.path", &slot.path)?;
    if slot.parameters.len() > MAX_PLUGIN_PARAMS {
        return Err(AudTatoError::LimitExceeded {
            resource: "plugin parameters",
            max: MAX_PLUGIN_PARAMS,
        });
    }
    for p in &slot.parameters {
        validate_range("plugin.parameters.normalized", p.normalized, 0.0, 1.0)?;
    }
    Ok(())
}

fn validate_mix_send(send: &ChannelMixSend) -> Result<()> {
    validate_gain_db("custom_sends.gain_db", send.gain_db)
}

pub fn validate_color_accent(field: &str, raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    let valid =
        bytes.len() == 7 && bytes[0] == b'#' && bytes[1..].iter().all(|b| b.is_ascii_hexdigit());
    if valid {
        Ok(trimmed.to_ascii_uppercase())
    } else {
        Err(AudTatoError::validation(
            field,
            "must be a 6-digit hex color like #3B82F6",
        ))
    }
}

pub fn validate_high_pass(hpf: &HighPassFilterConfig) -> Result<()> {
    validate_range(
        "dsp_chain.eq.high_pass.freq_hz",
        hpf.freq_hz,
        MIN_EQ_FREQ_HZ,
        MAX_EQ_FREQ_HZ,
    )?;
    validate_range("dsp_chain.eq.high_pass.q", hpf.q, MIN_EQ_Q, MAX_EQ_Q)
}

pub fn validate_eq_band(index: usize, band: &ParametricEqBand) -> Result<()> {
    validate_range(
        &format!("dsp_chain.eq.bands[{index}].freq_hz"),
        band.freq_hz,
        MIN_EQ_FREQ_HZ,
        MAX_EQ_FREQ_HZ,
    )?;
    validate_range(
        &format!("dsp_chain.eq.bands[{index}].gain_db"),
        band.gain_db,
        MIN_EQ_GAIN_DB,
        MAX_EQ_GAIN_DB,
    )?;
    validate_range(
        &format!("dsp_chain.eq.bands[{index}].q"),
        band.q,
        MIN_EQ_Q,
        MAX_EQ_Q,
    )
}

pub fn validate_eq(eq: &EqConfig) -> Result<()> {
    validate_high_pass(&eq.high_pass)?;
    for (idx, band) in eq.bands.iter().enumerate() {
        validate_eq_band(idx, band)?;
    }
    Ok(())
}

pub fn validate_noise_gate(gate: &NoiseGateConfig) -> Result<()> {
    validate_range(
        "dsp_chain.noise_gate.threshold_db",
        gate.threshold_db,
        MIN_GATE_THRESHOLD_DB,
        MAX_GATE_THRESHOLD_DB,
    )?;
    validate_range(
        "dsp_chain.noise_gate.attack_ms",
        gate.attack_ms,
        MIN_GATE_ATTACK_MS,
        MAX_GATE_ATTACK_MS,
    )?;
    validate_range(
        "dsp_chain.noise_gate.hold_ms",
        gate.hold_ms,
        MIN_GATE_HOLD_MS,
        MAX_GATE_HOLD_MS,
    )?;
    validate_range(
        "dsp_chain.noise_gate.release_ms",
        gate.release_ms,
        MIN_GATE_RELEASE_MS,
        MAX_GATE_RELEASE_MS,
    )?;
    validate_range(
        "dsp_chain.noise_gate.hysteresis_db",
        gate.hysteresis_db,
        MIN_GATE_HYSTERESIS_DB,
        MAX_GATE_HYSTERESIS_DB,
    )?;
    validate_range(
        "dsp_chain.noise_gate.range_db",
        gate.range_db,
        MIN_GATE_RANGE_DB,
        MAX_GATE_RANGE_DB,
    )
}

pub fn validate_compressor(comp: &CompressorConfig) -> Result<()> {
    validate_range(
        "dsp_chain.compressor.threshold_db",
        comp.threshold_db,
        MIN_COMP_THRESHOLD_DB,
        MAX_COMP_THRESHOLD_DB,
    )?;
    validate_range(
        "dsp_chain.compressor.ratio",
        comp.ratio,
        MIN_COMP_RATIO,
        MAX_COMP_RATIO,
    )?;
    validate_range(
        "dsp_chain.compressor.attack_ms",
        comp.attack_ms,
        MIN_COMP_ATTACK_MS,
        MAX_COMP_ATTACK_MS,
    )?;
    validate_range(
        "dsp_chain.compressor.release_ms",
        comp.release_ms,
        MIN_COMP_RELEASE_MS,
        MAX_COMP_RELEASE_MS,
    )?;
    validate_range(
        "dsp_chain.compressor.makeup_gain_db",
        comp.makeup_gain_db,
        MIN_COMP_MAKEUP_DB,
        MAX_COMP_MAKEUP_DB,
    )?;
    validate_range(
        "dsp_chain.compressor.knee_db",
        comp.knee_db,
        MIN_COMP_KNEE_DB,
        MAX_COMP_KNEE_DB,
    )
}

pub fn validate_limiter(limiter: &LimiterConfig) -> Result<()> {
    validate_range(
        "dsp_chain.limiter.ceiling_db",
        limiter.ceiling_db,
        MIN_LIMITER_CEILING_DB,
        MAX_LIMITER_CEILING_DB,
    )?;
    validate_range(
        "dsp_chain.limiter.release_ms",
        limiter.release_ms,
        MIN_LIMITER_RELEASE_MS,
        MAX_LIMITER_RELEASE_MS,
    )
}

pub fn validate_noise_suppression(ns: &NoiseSuppressionConfig) -> Result<()> {
    validate_range(
        "dsp_chain.noise_suppression.strength",
        ns.strength,
        0.0,
        1.0,
    )
}

pub fn validate_de_esser(de: &DeEsserConfig) -> Result<()> {
    validate_range("dsp_chain.de_esser.freq_hz", de.freq_hz, 2_000.0, 16_000.0)?;
    validate_range(
        "dsp_chain.de_esser.threshold_db",
        de.threshold_db,
        -60.0,
        0.0,
    )?;
    validate_range("dsp_chain.de_esser.range_db", de.range_db, 0.0, 24.0)
}

pub fn validate_spatial(spatial: &SpatialConfig) -> Result<()> {
    validate_range(
        "dsp_chain.spatial.azimuth_deg",
        spatial.azimuth_deg,
        MIN_SPATIAL_AZIMUTH_DEG,
        MAX_SPATIAL_AZIMUTH_DEG,
    )?;
    validate_range(
        "dsp_chain.spatial.width",
        spatial.width,
        MIN_SPATIAL_WIDTH,
        MAX_SPATIAL_WIDTH,
    )?;
    validate_range(
        "dsp_chain.spatial.depth",
        spatial.depth,
        MIN_SPATIAL_DEPTH,
        MAX_SPATIAL_DEPTH,
    )?;
    validate_range(
        "dsp_chain.spatial.crossfeed",
        spatial.crossfeed,
        MIN_SPATIAL_CROSSFEED,
        MAX_SPATIAL_CROSSFEED,
    )?;
    validate_range(
        "dsp_chain.spatial.orbit_rate_hz",
        spatial.orbit_rate_hz,
        MIN_SPATIAL_ORBIT_RATE_HZ,
        MAX_SPATIAL_ORBIT_RATE_HZ,
    )
}

pub fn validate_anti_feedback(af: &AntiFeedbackConfig) -> Result<()> {
    validate_range("dsp_chain.anti_feedback.strength", af.strength, 0.0, 1.0)?;
    validate_range(
        "dsp_chain.anti_feedback.freq_shift_hz",
        af.freq_shift_hz,
        MIN_ANTI_FEEDBACK_SHIFT_HZ,
        MAX_ANTI_FEEDBACK_SHIFT_HZ,
    )
}

pub fn validate_auto_gain(agc: &AutoGainConfig) -> Result<()> {
    validate_range(
        "dsp_chain.auto_gain.target_lufs",
        agc.target_lufs,
        MIN_AGC_TARGET_LUFS,
        MAX_AGC_TARGET_LUFS,
    )?;
    validate_range(
        "dsp_chain.auto_gain.max_boost_db",
        agc.max_boost_db,
        0.0,
        MAX_AGC_BOOST_DB,
    )?;
    validate_range(
        "dsp_chain.auto_gain.max_cut_db",
        agc.max_cut_db,
        0.0,
        MAX_AGC_CUT_DB,
    )?;
    validate_range(
        "dsp_chain.auto_gain.noise_floor_db",
        agc.noise_floor_db,
        MIN_AGC_FLOOR_DB,
        MAX_AGC_FLOOR_DB,
    )?;
    validate_range("dsp_chain.auto_gain.speed", agc.speed, 0.0, 1.0)
}

pub fn validate_voice_enhancer(ve: &VoiceEnhancerConfig) -> Result<()> {
    validate_range(
        "dsp_chain.voice_enhancer.plosive_reduction",
        ve.plosive_reduction,
        0.0,
        1.0,
    )?;
    validate_range(
        "dsp_chain.voice_enhancer.breath_control",
        ve.breath_control,
        0.0,
        1.0,
    )?;
    validate_range("dsp_chain.voice_enhancer.warmth", ve.warmth, 0.0, 1.0)?;
    validate_range("dsp_chain.voice_enhancer.presence", ve.presence, 0.0, 1.0)
}

pub fn validate_audio_enhancer(ae: &AudioEnhancerConfig) -> Result<()> {
    validate_range(
        "dsp_chain.audio_enhancer.bass_boost",
        ae.bass_boost,
        0.0,
        1.0,
    )?;
    validate_range("dsp_chain.audio_enhancer.clarity", ae.clarity, 0.0, 1.0)?;
    validate_range(
        "dsp_chain.audio_enhancer.stereo_width",
        ae.stereo_width,
        0.0,
        MAX_SPATIAL_WIDTH,
    )?;
    validate_range(
        "dsp_chain.audio_enhancer.loudness_mode",
        ae.loudness_mode,
        0.0,
        1.0,
    )?;
    validate_range(
        "dsp_chain.audio_enhancer.footsteps_boost",
        ae.footsteps_boost,
        0.0,
        1.0,
    )
}

pub fn validate_sidechain_duck(sd: &SidechainDuckConfig) -> Result<()> {
    validate_range(
        "dsp_chain.sidechain_duck.depth_db",
        sd.depth_db,
        MIN_DUCK_DEPTH_DB,
        MAX_DUCK_DEPTH_DB,
    )?;
    validate_range(
        "dsp_chain.sidechain_duck.threshold_db",
        sd.threshold_db,
        MIN_DUCK_THRESHOLD_DB,
        MAX_DUCK_THRESHOLD_DB,
    )?;
    validate_range(
        "dsp_chain.sidechain_duck.attack_ms",
        sd.attack_ms,
        MIN_DUCK_ATTACK_MS,
        MAX_DUCK_ATTACK_MS,
    )?;
    validate_range(
        "dsp_chain.sidechain_duck.release_ms",
        sd.release_ms,
        MIN_DUCK_RELEASE_MS,
        MAX_DUCK_RELEASE_MS,
    )
}

pub fn validate_dsp_chain(dsp: &DspChainConfig) -> Result<()> {
    validate_eq(&dsp.eq)?;
    validate_noise_gate(&dsp.noise_gate)?;
    validate_compressor(&dsp.compressor)?;
    validate_limiter(&dsp.limiter)?;
    validate_noise_suppression(&dsp.noise_suppression)?;
    validate_de_esser(&dsp.de_esser)?;
    validate_spatial(&dsp.spatial)?;
    validate_anti_feedback(&dsp.anti_feedback)?;
    validate_auto_gain(&dsp.auto_gain)?;
    validate_voice_enhancer(&dsp.voice_enhancer)?;
    validate_audio_enhancer(&dsp.audio_enhancer)?;
    validate_sidechain_duck(&dsp.sidechain_duck)
}

/// Validates a soundboard pad; exactly one of `file_path` / `builtin_synth` must be set.
pub fn validate_sound_pad(pad: &SoundPad) -> Result<()> {
    validate_ident("sound_pad.id", &pad.id)?;
    validate_name("sound_pad.name", &pad.name)?;
    validate_color_accent("sound_pad.color_accent", &pad.color_accent)?;
    validate_gain_db("sound_pad.volume_db", pad.volume_db)?;
    if let Some(hotkey) = &pad.hotkey {
        validate_ident("sound_pad.hotkey", hotkey)?;
    }
    match (&pad.file_path, &pad.builtin_synth) {
        (Some(path), None) => validate_ident("sound_pad.file_path", path).map(|_| ()),
        (None, Some(synth)) => validate_ident("sound_pad.builtin_synth", synth).map(|_| ()),
        _ => Err(AudTatoError::validation(
            "sound_pad",
            "exactly one of file_path or builtin_synth must be set",
        )),
    }
}

pub fn validate_intellipan(config: &IntellipanConfig) -> Result<()> {
    validate_range("intellipan.x", config.x, -1.0, 1.0)?;
    validate_range("intellipan.y", config.y, -1.0, 1.0)?;
    validate_range("intellipan.color_x", config.color_x, -1.0, 1.0)?;
    validate_range("intellipan.color_y", config.color_y, -1.0, 1.0)?;
    validate_range("intellipan.pan_x", config.pan_x, -1.0, 1.0)?;
    validate_range("intellipan.pan_y", config.pan_y, -1.0, 1.0)
}

pub fn validate_simple_fx(config: &SimpleFxConfig) -> Result<()> {
    validate_range("simple_fx.comp_amount", config.comp_amount, 0.0, 1.0)?;
    validate_range("simple_fx.gate_amount", config.gate_amount, 0.0, 1.0)
}

pub fn validate_engine_config(config: &AudioEngineConfig) -> Result<()> {
    if !SUPPORTED_SAMPLE_RATES.contains(&config.sample_rate) {
        return Err(AudTatoError::validation(
            "engine.sample_rate",
            format!("must be one of {SUPPORTED_SAMPLE_RATES:?}"),
        ));
    }
    if !(MIN_BUFFER_FRAMES..=MAX_BUFFER_FRAMES).contains(&config.buffer_frames) {
        return Err(AudTatoError::validation(
            "engine.buffer_frames",
            format!("must be between {MIN_BUFFER_FRAMES} and {MAX_BUFFER_FRAMES}"),
        ));
    }
    Ok(())
}

pub fn validate_channel_config(config: &ChannelConfig) -> Result<()> {
    validate_name("name", &config.name)?;
    if let Some(color) = &config.color_accent {
        validate_color_accent("color_accent", color)?;
    }
    if let Some(source) = &config.source {
        validate_audio_source(source)?;
    }
    Ok(())
}

pub fn validate_channel_patch(patch: &ChannelPatch) -> Result<()> {
    if let Some(name) = &patch.name {
        validate_name("name", name)?;
    }
    if let Some(db) = patch.monitor_gain_db {
        validate_gain_db("monitor_gain_db", db)?;
    }
    if let Some(db) = patch.stream_gain_db {
        validate_gain_db("stream_gain_db", db)?;
    }
    if let Some(color) = &patch.color_accent {
        validate_color_accent("color_accent", color)?;
    }
    if let Some(dsp) = &patch.dsp_chain {
        validate_dsp_chain(dsp)?;
    }
    if let Some(pan) = &patch.intellipan {
        validate_intellipan(pan)?;
    }
    if let Some(fx) = &patch.simple_fx {
        validate_simple_fx(fx)?;
    }
    if let Some(source) = &patch.source {
        validate_audio_source(source)?;
    }
    if let Some(trim_db) = patch.input_gain_db {
        validate_range(
            "input_gain_db",
            trim_db,
            MIN_INPUT_TRIM_DB,
            MAX_INPUT_TRIM_DB,
        )?;
    }
    if let Some(pan) = patch.pan {
        validate_range("pan", pan, -1.0, 1.0)?;
    }
    Ok(())
}

pub fn validate_bus_patch(patch: &BusPatch) -> Result<()> {
    if let Some(db) = patch.gain_db {
        validate_gain_db("gain_db", db)?;
    }
    Ok(())
}

pub fn validate_channel_state(channel: &ChannelState) -> Result<()> {
    validate_name("channel.name", &channel.name)?;
    validate_gain_db("channel.monitor_gain_db", channel.monitor_gain_db)?;
    validate_gain_db("channel.stream_gain_db", channel.stream_gain_db)?;
    validate_color_accent("channel.color_accent", &channel.color_accent)?;
    validate_dsp_chain(&channel.dsp_chain)?;
    validate_intellipan(&channel.intellipan)?;
    validate_simple_fx(&channel.simple_fx)?;
    validate_audio_source(&channel.source)?;
    channel
        .custom_sends
        .iter()
        .try_for_each(validate_mix_send)?;
    if channel.plugins.len() > MAX_CHANNEL_PLUGINS {
        return Err(AudTatoError::LimitExceeded {
            resource: "channel plugins",
            max: MAX_CHANNEL_PLUGINS,
        });
    }
    channel.plugins.iter().try_for_each(validate_plugin_slot)
}

pub fn validate_master_bus(master: &MasterBusState) -> Result<()> {
    validate_gain_db("master.monitor.gain_db", master.monitor.gain_db)?;
    validate_gain_db("master.stream.gain_db", master.stream.gain_db)?;
    validate_gain_db("master.a2.gain_db", master.a2.gain_db)?;
    validate_gain_db("master.a3.gain_db", master.a3.gain_db)?;
    validate_gain_db("master.b2.gain_db", master.b2.gain_db)?;
    for (field, label) in [
        ("master.monitor_label", master.monitor_label.as_deref()),
        ("master.stream_label", master.stream_label.as_deref()),
    ] {
        if let Some(raw) = label.map(str::trim).filter(|s| !s.is_empty()) {
            if raw.chars().count() > 40 || raw.chars().any(char::is_control) {
                return Err(AudTatoError::validation(
                    field,
                    "must be at most 40 printable characters",
                ));
            }
        }
    }
    Ok(())
}

pub fn validate_mixer_snapshot(snapshot: &MixerSnapshot) -> Result<()> {
    if snapshot.channels.len() > MAX_CHANNELS {
        return Err(AudTatoError::LimitExceeded {
            resource: "channels",
            max: MAX_CHANNELS,
        });
    }
    let mut seen: HashSet<ChannelId> = HashSet::with_capacity(snapshot.channels.len());
    for ch in &snapshot.channels {
        if !seen.insert(ch.id) {
            return Err(AudTatoError::Conflict(format!(
                "duplicate channel id `{}`",
                ch.id
            )));
        }
        validate_channel_state(ch)?;
    }
    validate_master_bus(&snapshot.master)?;
    validate_engine_config(&snapshot.engine)?;
    if snapshot.custom_mixes.len() > MAX_CUSTOM_MIXES {
        return Err(AudTatoError::LimitExceeded {
            resource: "custom mixes",
            max: MAX_CUSTOM_MIXES,
        });
    }
    let mut mix_ids = HashSet::with_capacity(snapshot.custom_mixes.len());
    for mix in &snapshot.custom_mixes {
        if !mix_ids.insert(mix.id) {
            return Err(AudTatoError::Conflict(format!(
                "duplicate mix id `{}`",
                mix.id
            )));
        }
        validate_custom_mix(mix)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_agc_voice_enhancer_and_upgraded_gate_comp_bounds() {
        let mut dsp = DspChainConfig::default();
        validate_dsp_chain(&dsp).unwrap();

        dsp.auto_gain.target_lufs = -3.0;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.auto_gain.target_lufs")
        );
        dsp.auto_gain = AutoGainConfig::default();

        dsp.voice_enhancer.warmth = 1.5;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.voice_enhancer.warmth")
        );
        dsp.voice_enhancer = VoiceEnhancerConfig::default();

        dsp.noise_gate.hysteresis_db = 25.0;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.noise_gate.hysteresis_db")
        );
        dsp.noise_gate.hysteresis_db = 4.0;

        dsp.compressor.knee_db = -1.0;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.compressor.knee_db")
        );
        dsp.compressor.knee_db = 6.0;
        validate_dsp_chain(&dsp).unwrap();

        // Backwards compatibility: legacy serialized JSON lacking Step 3 fields deserializes cleanly.
        let legacy_json = r#"{"enabled":true,"threshold_db":-40.0,"attack_ms":5.0,"hold_ms":50.0,"release_ms":120.0}"#;
        let legacy_gate: NoiseGateConfig = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(legacy_gate.hysteresis_db, 4.0);
        assert_eq!(legacy_gate.range_db, -60.0);
        assert!(legacy_gate.sidechain_hpf);

        dsp.audio_enhancer.stereo_width = 3.5;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.audio_enhancer.stereo_width")
        );
        dsp.audio_enhancer = AudioEnhancerConfig::default();

        dsp.sidechain_duck.depth_db = 30.0;
        assert_eq!(
            validate_dsp_chain(&dsp).unwrap_err().field(),
            Some("dsp_chain.sidechain_duck.depth_db")
        );
        dsp.sidechain_duck = SidechainDuckConfig::default();
        validate_dsp_chain(&dsp).unwrap();
    }
}
