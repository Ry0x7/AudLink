//! Pure, deterministic 1-click voice presets and 1-knob Comp/Gate macros.

use crate::domain::models::{
    AutoGainConfig, DspChainConfig, EqBandKind, EqConfig, HighPassFilterConfig, LimiterConfig,
    NoiseSuppressionConfig, ParametricEqBand, SimpleFxConfig, VoiceEnhancerConfig, VoicePreset,
    LEGACY_4_BAND_SLOTS, MAX_COMP_MAKEUP_DB, MIN_COMP_MAKEUP_DB,
};

fn knob(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// Maps `0.0..=1.0` knobs onto the compressor and noise gate.
///
/// Comp: threshold -10 → -30 dB, ratio 1.5:1 → 6:1, auto make-up ≈ half the static
/// gain reduction of a -10 dBFS peak. Gate: threshold -70 → -30 dB. `0.0` disables a stage.
pub fn apply_simple_comp_gate(comp_amount: f32, gate_amount: f32, dsp: &mut DspChainConfig) {
    let c = knob(comp_amount);
    let g = knob(gate_amount);

    dsp.compressor.enabled = c > 0.0;
    if dsp.compressor.enabled {
        let threshold = -10.0 - 20.0 * c;
        let ratio = 1.5 + 4.5 * c;
        dsp.compressor.threshold_db = threshold;
        dsp.compressor.ratio = ratio;
        dsp.compressor.makeup_gain_db = (0.5 * (-10.0 - threshold) * (1.0 - 1.0 / ratio))
            .clamp(MIN_COMP_MAKEUP_DB, MAX_COMP_MAKEUP_DB);
    }

    dsp.noise_gate.enabled = g > 0.0;
    if dsp.noise_gate.enabled {
        dsp.noise_gate.threshold_db = -70.0 + 40.0 * g;
    }
}

struct PresetSpec {
    hpf_hz: f32,
    /// (low-shelf dB @ freq, mud peak dB @ freq, presence peak dB @ freq, air shelf dB @ freq)
    bands: [(f32, f32); 4],
    comp: f32,
    gate: f32,
    attack_ms: f32,
    release_ms: f32,
    gate_hold_ms: f32,
    ceiling_db: f32,
    /// Enable RNNoise neural noise suppression.
    rnnoise: bool,
    auto_gain: AutoGainConfig,
    voice_enhancer: VoiceEnhancerConfig,
    gate_hysteresis_db: f32,
    gate_range_db: f32,
    comp_knee_db: f32,
}

fn spec(preset: VoicePreset) -> Option<PresetSpec> {
    let s = match preset {
        // Transparent cleanup: rumble cut, slight de-mud, gentle levelling.
        VoicePreset::Natural => PresetSpec {
            hpf_hz: 80.0,
            bands: [(120.0, 0.0), (400.0, -1.5), (3_000.0, 1.0), (10_000.0, 0.5)],
            comp: 0.25,
            gate: 0.2,
            attack_ms: 10.0,
            release_ms: 120.0,
            gate_hold_ms: 50.0,
            ceiling_db: -1.0,
            rnnoise: false,
            auto_gain: AutoGainConfig::default(),
            voice_enhancer: VoiceEnhancerConfig::default(),
            gate_hysteresis_db: 4.0,
            gate_range_db: -48.0,
            comp_knee_db: 6.0,
        },
        // Radio voice: proximity weight, mud scoop, forward presence, firm 4:1+ control.
        VoicePreset::Broadcast => PresetSpec {
            hpf_hz: 90.0,
            bands: [(120.0, 2.5), (350.0, -3.0), (3_500.0, 3.0), (10_000.0, 2.0)],
            comp: 0.7,
            gate: 0.4,
            attack_ms: 5.0,
            release_ms: 80.0,
            gate_hold_ms: 60.0,
            ceiling_db: -1.0,
            rnnoise: true,
            auto_gain: AutoGainConfig::default(),
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.55,
                breath_control: 0.35,
                warmth: 0.25,
                presence: 0.35,
            },
            gate_hysteresis_db: 4.5,
            gate_range_db: -60.0,
            comp_knee_db: 4.0,
        },
        // Warm, intimate long-form speech: low-end body, softened top.
        VoicePreset::PodcastWarm => PresetSpec {
            hpf_hz: 70.0,
            bands: [(150.0, 3.0), (500.0, -2.0), (2_500.0, 1.5), (9_000.0, -1.0)],
            comp: 0.5,
            gate: 0.3,
            attack_ms: 12.0,
            release_ms: 150.0,
            gate_hold_ms: 80.0,
            ceiling_db: -1.5,
            rnnoise: false,
            auto_gain: AutoGainConfig::default(),
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.45,
                breath_control: 0.3,
                warmth: 0.45,
                presence: 0.15,
            },
            gate_hysteresis_db: 4.0,
            gate_range_db: -45.0,
            comp_knee_db: 8.0,
        },
        // Intelligibility first: thinned lows, articulation + air lift.
        VoicePreset::CrispClear => PresetSpec {
            hpf_hz: 100.0,
            bands: [
                (150.0, -2.0),
                (300.0, -2.5),
                (4_500.0, 3.5),
                (11_000.0, 3.5),
            ],
            comp: 0.45,
            gate: 0.35,
            attack_ms: 3.0,
            release_ms: 60.0,
            gate_hold_ms: 40.0,
            ceiling_db: -1.0,
            rnnoise: false,
            auto_gain: AutoGainConfig::default(),
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.4,
                breath_control: 0.25,
                warmth: 0.1,
                presence: 0.55,
            },
            gate_hysteresis_db: 4.0,
            gate_range_db: -54.0,
            comp_knee_db: 6.0,
        },
        // Noisy/untreated rooms: steep rumble/boom cut and an assertive gate.
        VoicePreset::QuietRoom => PresetSpec {
            hpf_hz: 110.0,
            bands: [(120.0, -3.0), (250.0, -2.0), (3_000.0, 2.0), (8_000.0, 0.0)],
            comp: 0.4,
            gate: 0.85,
            attack_ms: 8.0,
            release_ms: 120.0,
            gate_hold_ms: 120.0,
            ceiling_db: -1.0,
            rnnoise: true,
            auto_gain: AutoGainConfig::default(),
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.6,
                breath_control: 0.45,
                warmth: 0.15,
                presence: 0.3,
            },
            gate_hysteresis_db: 5.0,
            gate_range_db: -65.0,
            comp_knee_db: 6.0,
        },
        // Consistent level regardless of distance from USB/laptop/IEM mic + gentle pop & warmth polish.
        VoicePreset::StudioAutoLevel => PresetSpec {
            hpf_hz: 85.0,
            bands: [(130.0, 1.0), (350.0, -2.0), (3_500.0, 2.0), (10_000.0, 1.5)],
            comp: 0.45,
            gate: 0.35,
            attack_ms: 8.0,
            release_ms: 110.0,
            gate_hold_ms: 60.0,
            ceiling_db: -1.0,
            rnnoise: false,
            auto_gain: AutoGainConfig {
                enabled: true,
                target_lufs: -16.5,
                max_boost_db: 20.0,
                max_cut_db: 12.0,
                noise_floor_db: -52.0,
                speed: 0.55,
            },
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.5,
                breath_control: 0.35,
                warmth: 0.25,
                presence: 0.3,
            },
            gate_hysteresis_db: 4.5,
            gate_range_db: -36.0,
            comp_knee_db: 10.0,
        },
        // Headset / IEM / Discord call profile: RNNoise + AGC + plosive control + cuts keyboard chatter.
        VoicePreset::GamingComms => PresetSpec {
            hpf_hz: 115.0,
            bands: [
                (140.0, -1.5),
                (380.0, -2.5),
                (3_800.0, 3.0),
                (10_000.0, 1.0),
            ],
            comp: 0.55,
            gate: 0.55,
            attack_ms: 3.0,
            release_ms: 80.0,
            gate_hold_ms: 45.0,
            ceiling_db: -1.0,
            rnnoise: true,
            auto_gain: AutoGainConfig {
                enabled: true,
                target_lufs: -18.0,
                max_boost_db: 22.0,
                max_cut_db: 14.0,
                noise_floor_db: -50.0,
                speed: 0.7,
            },
            voice_enhancer: VoiceEnhancerConfig {
                enabled: true,
                plosive_reduction: 0.7,
                breath_control: 0.5,
                warmth: 0.15,
                presence: 0.45,
            },
            gate_hysteresis_db: 5.5,
            gate_range_db: -60.0,
            comp_knee_db: 6.0,
        },
        VoicePreset::Custom => return None,
    };
    Some(s)
}

/// Builds the full voice chain for `preset`. `Custom` returns `current_dsp` unchanged
/// (callers keep the channel's existing knob amounts).
pub fn apply_voice_preset(
    preset: VoicePreset,
    current_dsp: &DspChainConfig,
) -> (SimpleFxConfig, DspChainConfig) {
    let Some(s) = spec(preset) else {
        return (
            SimpleFxConfig {
                preset,
                ..Default::default()
            },
            *current_dsp,
        );
    };

    let kinds = [
        (EqBandKind::LowShelf, 0.707),
        (EqBandKind::Peak, 1.2),
        (EqBandKind::Peak, 1.0),
        (EqBandKind::HighShelf, 0.707),
    ];
    // The four voice bands land on the shelves and the 350 Hz / 4 kHz peaks; the
    // remaining 8-band slots stay flat.
    let mut bands = EqConfig::default().bands;
    for ((idx, (kind, q)), (freq_hz, gain_db)) in LEGACY_4_BAND_SLOTS.iter().zip(kinds).zip(s.bands)
    {
        bands[*idx] = ParametricEqBand {
            kind,
            enabled: true,
            freq_hz,
            gain_db,
            q,
        };
    }

    let mut dsp = DspChainConfig {
        dsp_bypass: false,
        eq: EqConfig {
            enabled: true,
            high_pass: HighPassFilterConfig {
                enabled: true,
                freq_hz: s.hpf_hz,
                q: 0.707,
            },
            bands,
        },
        noise_gate: current_dsp.noise_gate,
        compressor: current_dsp.compressor,
        limiter: LimiterConfig {
            enabled: true,
            ceiling_db: s.ceiling_db,
            release_ms: 50.0,
        },
        noise_suppression: NoiseSuppressionConfig {
            enabled: s.rnnoise,
            ..current_dsp.noise_suppression
        },
        de_esser: current_dsp.de_esser,
        spatial: current_dsp.spatial,
        anti_feedback: current_dsp.anti_feedback,
        auto_gain: s.auto_gain,
        voice_enhancer: s.voice_enhancer,
        audio_enhancer: current_dsp.audio_enhancer,
        sidechain_duck: current_dsp.sidechain_duck,
    };
    dsp.compressor.attack_ms = s.attack_ms;
    dsp.compressor.release_ms = s.release_ms;
    dsp.compressor.knee_db = s.comp_knee_db;
    dsp.noise_gate.attack_ms = 2.0;
    dsp.noise_gate.hold_ms = s.gate_hold_ms;
    dsp.noise_gate.release_ms = 150.0;
    dsp.noise_gate.hysteresis_db = s.gate_hysteresis_db;
    dsp.noise_gate.range_db = s.gate_range_db;
    dsp.noise_gate.sidechain_hpf = true;
    apply_simple_comp_gate(s.comp, s.gate, &mut dsp);

    (
        SimpleFxConfig {
            preset,
            comp_amount: s.comp,
            gate_amount: s.gate,
        },
        dsp,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::validation::validate_dsp_chain;

    #[test]
    fn every_preset_is_valid_distinct_and_consistent_with_knobs() {
        let presets = VoicePreset::ALL;
        let base = DspChainConfig::default();
        let mut seen = Vec::new();
        for p in presets {
            let (fx, dsp) = apply_voice_preset(p, &base);
            validate_dsp_chain(&dsp).unwrap_or_else(|e| panic!("{p:?}: {e}"));
            assert_eq!(fx.preset, p);
            assert!(dsp.eq.enabled && dsp.eq.high_pass.enabled && dsp.limiter.enabled);
            assert!(dsp.compressor.enabled && dsp.noise_gate.enabled);
            // Preset dynamics equal what the knobs would produce.
            let mut knobbed = dsp;
            apply_simple_comp_gate(fx.comp_amount, fx.gate_amount, &mut knobbed);
            assert_eq!(knobbed, dsp);
            assert!(!seen.contains(&dsp), "{p:?} duplicates another preset");
            seen.push(dsp);
        }
        // Broadcast compresses harder than Natural; QuietRoom gates hardest.
        let nat = apply_voice_preset(VoicePreset::Natural, &base).1;
        let bc = apply_voice_preset(VoicePreset::Broadcast, &base).1;
        let qr = apply_voice_preset(VoicePreset::QuietRoom, &base).1;
        let agc = apply_voice_preset(VoicePreset::StudioAutoLevel, &base).1;
        let gc = apply_voice_preset(VoicePreset::GamingComms, &base).1;
        assert!(bc.compressor.ratio > nat.compressor.ratio);
        assert!(qr.noise_gate.threshold_db > bc.noise_gate.threshold_db);
        assert!(bc.noise_suppression.enabled && qr.noise_suppression.enabled);
        assert!(agc.auto_gain.enabled && gc.auto_gain.enabled);
        assert!(gc.noise_suppression.enabled && gc.voice_enhancer.enabled);
        assert!(!nat.noise_suppression.enabled && !nat.auto_gain.enabled);

        let (fx, dsp) = apply_voice_preset(VoicePreset::Custom, &bc);
        assert_eq!(fx.preset, VoicePreset::Custom);
        assert_eq!(dsp, bc);
    }

    #[test]
    fn comp_gate_knobs_map_monotonically_and_disable_at_zero() {
        let mut dsp = DspChainConfig::default();
        apply_simple_comp_gate(0.0, 0.0, &mut dsp);
        assert!(!dsp.compressor.enabled && !dsp.noise_gate.enabled);

        let mut prev: Option<DspChainConfig> = None;
        for step in 1..=10 {
            let v = step as f32 / 10.0;
            apply_simple_comp_gate(v, v, &mut dsp);
            validate_dsp_chain(&dsp).unwrap();
            assert!(dsp.compressor.enabled && dsp.noise_gate.enabled);
            if let Some(p) = prev {
                assert!(dsp.compressor.threshold_db < p.compressor.threshold_db);
                assert!(dsp.compressor.ratio > p.compressor.ratio);
                assert!(dsp.compressor.makeup_gain_db >= p.compressor.makeup_gain_db);
                assert!(dsp.noise_gate.threshold_db > p.noise_gate.threshold_db);
            }
            prev = Some(dsp);
        }
        assert!((dsp.compressor.threshold_db + 30.0).abs() < 1e-4);
        assert!((dsp.compressor.ratio - 6.0).abs() < 1e-4);
        assert!((dsp.noise_gate.threshold_db + 30.0).abs() < 1e-4);

        // Non-finite / out-of-range knobs are clamped, never producing invalid DSP.
        apply_simple_comp_gate(f32::NAN, 7.0, &mut dsp);
        assert!(!dsp.compressor.enabled);
        validate_dsp_chain(&dsp).unwrap();
    }
}
