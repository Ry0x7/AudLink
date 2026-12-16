//! Zero-allocation real-time DSP chain:
//! RNNoise -> HPF -> 8-band parametric EQ -> de-esser -> noise gate -> compressor -> spatial/8D -> limiter.
//!
//! `process_block` performs no heap allocation: all state lives in fixed fields and
//! coefficient updates happen in `update_config` (control rate), preserving filter state.

pub mod anti_feedback;
pub mod audio_enhancer;
pub mod auto_gain;
pub mod biquad;
pub mod compressor;
pub mod de_esser;
pub mod gate;
pub mod intellipan;
pub mod limiter;
pub mod meter;
pub mod noise_suppressor;
pub mod spatial;
pub mod spectrum;
pub mod voice_enhancer;

pub use anti_feedback::AntiFeedbackProcessor;
pub use audio_enhancer::AudioEnhancerProcessor;
pub use auto_gain::AutoGainProcessor;
pub use biquad::{sanitize_sample, Biquad, BiquadCoefficients};
pub use compressor::Compressor;
pub use de_esser::DeEsser;
pub use gate::NoiseGate;
pub use intellipan::{constant_power_pan, mono_downmix, Intellipan};
pub use limiter::Limiter;
pub use meter::StereoMeter;
pub use noise_suppressor::NoiseSuppressor;
pub use spatial::SpatialProcessor;
pub use spectrum::{band_center_hz, SpectrumAnalyzer};
pub use voice_enhancer::VoiceEnhancerProcessor;

use crate::domain::models::{
    DspChainConfig, EqBandKind, EqConfig, MeterReading, ParametricEqBand, EQ_BAND_COUNT,
};

use biquad::BiquadCoefficients as Coeff;

#[derive(Debug, Clone, Copy)]
struct StereoBand {
    left: Biquad,
    right: Biquad,
    enabled: bool,
}

impl StereoBand {
    #[inline]
    fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.enabled {
            self.left.process_block(left);
            self.right.process_block(right);
        }
    }
}

fn eq_band_coefficients(band: &ParametricEqBand, sr: f32) -> Coeff {
    match band.kind {
        EqBandKind::HighPass => Coeff::high_pass(band.freq_hz, band.q, sr),
        EqBandKind::LowShelf => Coeff::low_shelf(band.freq_hz, band.gain_db, band.q, sr),
        EqBandKind::Peak => Coeff::peaking(band.freq_hz, band.gain_db, band.q, sr),
        EqBandKind::HighShelf => Coeff::high_shelf(band.freq_hz, band.gain_db, band.q, sr),
    }
}

/// Exact combined magnitude response (dB) of the HPF plus all enabled bands at `freq_hz`,
/// using the same coefficients the real-time chain runs. A disabled EQ is 0 dB.
pub fn evaluate_eq_response_db(eq: &EqConfig, sample_rate: u32, freq_hz: f32) -> f32 {
    if !eq.enabled {
        return 0.0;
    }
    let sr = sample_rate.max(1) as f32;
    let mut db = 0.0;
    if eq.high_pass.enabled {
        db += Coeff::high_pass(eq.high_pass.freq_hz, eq.high_pass.q, sr).magnitude_db(freq_hz, sr);
    }
    for band in eq.bands.iter().filter(|b| b.enabled) {
        db += eq_band_coefficients(band, sr).magnitude_db(freq_hz, sr);
    }
    db
}

/// Per-channel DSP processor. Feed stereo blocks at a fixed sample rate.
#[derive(Debug, Clone)]
pub struct ChannelDspProcessor {
    sample_rate: f32,
    bypass: bool,
    eq_enabled: bool,
    hpf_enabled: bool,
    hpf_left: Biquad,
    hpf_right: Biquad,
    bands: [StereoBand; EQ_BAND_COUNT],
    anti_feedback: AntiFeedbackProcessor,
    noise: NoiseSuppressor,
    voice_enhancer: VoiceEnhancerProcessor,
    de_esser: DeEsser,
    gate: NoiseGate,
    auto_gain: AutoGainProcessor,
    audio_enhancer: AudioEnhancerProcessor,
    compressor: Compressor,
    spatial: SpatialProcessor,
    limiter: Limiter,
    meter: StereoMeter,
    last_reading: MeterReading,
    silent_tail_frames: usize,
    limiter_release_remaining: usize,
    config: DspChainConfig,
}

impl Default for ChannelDspProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl ChannelDspProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        };
        let band = StereoBand {
            left: Biquad::new(),
            right: Biquad::new(),
            enabled: false,
        };
        let mut p = Self {
            sample_rate: sr as f32,
            bypass: false,
            eq_enabled: false,
            hpf_enabled: false,
            hpf_left: Biquad::new(),
            hpf_right: Biquad::new(),
            bands: [band; EQ_BAND_COUNT],
            anti_feedback: AntiFeedbackProcessor::new(sr),
            noise: NoiseSuppressor::new(sr),
            voice_enhancer: VoiceEnhancerProcessor::new(sr),
            de_esser: DeEsser::new(sr),
            gate: NoiseGate::new(sr),
            auto_gain: AutoGainProcessor::new(sr),
            audio_enhancer: AudioEnhancerProcessor::new(sr),
            compressor: Compressor::new(sr),
            spatial: SpatialProcessor::new(sr),
            limiter: Limiter::new(sr),
            meter: StereoMeter::with_sample_rate(sr),
            last_reading: MeterReading::default(),
            silent_tail_frames: 0,
            limiter_release_remaining: 0,
            config: DspChainConfig::default(),
        };
        p.update_config(&DspChainConfig::default());
        p
    }

    pub fn with_config(sample_rate: u32, config: &DspChainConfig) -> Self {
        let mut p = Self::new(sample_rate);
        p.update_config(config);
        p
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate as u32
    }

    /// Changes sample rate and recomputes all coefficients (control rate, no RT alloc).
    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        if sample_rate == 0 {
            return;
        }
        self.sample_rate = sample_rate as f32;
        self.meter.set_sample_rate(sample_rate);
        let cfg = self.config;
        self.update_config(&cfg);
    }

    /// Recomputes stage coefficients from `config`, preserving biquad/envelope state.
    pub fn update_config(&mut self, config: &DspChainConfig) {
        self.config = *config;
        self.bypass = config.dsp_bypass;
        let sr = self.sample_rate;
        let sr_u32 = sr as u32;

        self.eq_enabled = config.eq.enabled;
        self.hpf_enabled = config.eq.enabled && config.eq.high_pass.enabled;
        let hpf = Coeff::high_pass(config.eq.high_pass.freq_hz, config.eq.high_pass.q, sr);
        self.hpf_left.set_coefficients(hpf);
        self.hpf_right.set_coefficients(hpf);

        for (slot, band_cfg) in self.bands.iter_mut().zip(config.eq.bands.iter()) {
            let coeff = eq_band_coefficients(band_cfg, sr);
            slot.left.set_coefficients(coeff);
            slot.right.set_coefficients(coeff);
            slot.enabled = config.eq.enabled && band_cfg.enabled;
        }

        self.anti_feedback.set_config(&config.anti_feedback, sr_u32);
        self.noise.set_sample_rate(sr_u32);
        self.noise.set_config(&config.noise_suppression);
        self.voice_enhancer
            .set_config(&config.voice_enhancer, sr_u32);
        self.de_esser.set_config(&config.de_esser, sr_u32);
        self.gate.set_config(&config.noise_gate, sr_u32);
        self.auto_gain.set_config(&config.auto_gain, sr_u32);
        self.audio_enhancer
            .set_config(&config.audio_enhancer, sr_u32);
        self.compressor.set_config(&config.compressor, sr_u32);
        self.spatial.set_config(&config.spatial, sr_u32);
        self.limiter.set_config(&config.limiter, sr_u32);
        if !self.limiter.is_enabled() {
            self.limiter_release_remaining = 0;
        }
    }

    /// Alias for `update_config`.
    pub fn apply_config(&mut self, config: &DspChainConfig) {
        self.update_config(config);
    }

    pub fn config(&self) -> &DspChainConfig {
        &self.config
    }

    pub fn is_bypassed(&self) -> bool {
        self.bypass
    }

    pub fn anti_feedback(&self) -> &AntiFeedbackProcessor {
        &self.anti_feedback
    }

    pub fn active_feedback_notches(&self) -> usize {
        if self.bypass {
            0
        } else {
            self.anti_feedback.active_notches()
        }
    }

    pub fn noise_suppressor(&self) -> &NoiseSuppressor {
        &self.noise
    }

    pub fn de_esser(&self) -> &DeEsser {
        &self.de_esser
    }

    /// Primes RNNoise FFT scratch on the calling (audio) thread; see `NoiseSuppressor::prime`.
    pub fn prime_realtime(&mut self) {
        self.noise.prime();
    }

    pub fn gate(&self) -> &NoiseGate {
        &self.gate
    }

    pub fn compressor(&self) -> &Compressor {
        &self.compressor
    }

    pub fn spatial(&self) -> &SpatialProcessor {
        &self.spatial
    }

    pub fn limiter(&self) -> &Limiter {
        &self.limiter
    }

    pub fn gate_is_open(&self) -> bool {
        self.gate.is_open() && !self.bypass
    }

    pub fn gain_reduction_db(&self) -> f32 {
        if self.bypass {
            0.0
        } else {
            self.compressor.gain_reduction_db()
        }
    }

    /// Metering for the most recently processed block (post-chain, incl. gate/GR telemetry).
    pub fn meter_reading(&self) -> MeterReading {
        self.last_reading
    }

    pub fn meter(&self) -> &StereoMeter {
        &self.meter
    }

    fn required_tail_frames(&self) -> usize {
        if self.bypass {
            return 0;
        }
        let mut tail = 0usize;
        if self.anti_feedback.is_active() {
            tail = tail.max(4096);
        }
        if self.spatial.is_active() {
            tail = tail.max(2048);
        }
        if self.hpf_enabled
            || self.bands.iter().any(|b| b.enabled)
            || self.voice_enhancer.is_enabled()
            || self.de_esser.is_enabled()
            || self.gate.is_enabled()
            || self.auto_gain.is_enabled()
            || self.audio_enhancer.is_enabled()
            || self.compressor.is_enabled()
            || self.limiter.is_enabled()
        {
            tail = tail.max(1024);
        }
        if self.noise.is_active() {
            tail = tail.max(960);
        }
        tail
    }

    /// True once active DSP tails, dynamics gain reduction, and meter ballistics have settled to silence.
    pub fn is_settled_silent(&self) -> bool {
        self.silent_tail_frames >= self.required_tail_frames()
            && self.meter.is_settled_floor()
            && (self.bypass
                || ((!self.compressor.is_enabled() || self.compressor.gain_reduction_db() > -0.05)
                    && (!self.de_esser.is_enabled() || self.de_esser.gain_reduction_db() > -0.05)
                    && (!self.gate.is_enabled()
                        || (!self.gate.is_open()
                            && (self.gate.current_gain() - self.gate.floor_gain()).abs() < 1e-4))
                    && (!self.limiter.is_enabled() || self.limiter_release_remaining == 0)))
    }

    #[inline]
    fn process_silence_settled(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        self.silent_tail_frames = self.silent_tail_frames.saturating_add(frames);
        self.limiter_release_remaining = 0;
        self.meter.process_silence(frames);
        self.meter.set_gate_open(false);
        self.meter.set_gain_reduction_db(0.0);
        self.last_reading = self.meter.reading();
        self.last_reading.agc_gain_db = if self.bypass {
            0.0
        } else {
            self.auto_gain.current_gain_db()
        };
    }

    /// Advances a silent block of `frames` samples, draining active DSP tails if still ringing
    /// and skipping biquad/RNNoise/dynamics math once `is_settled_silent()`.
    pub fn process_silence(&mut self, frames: usize) {
        if frames == 0 {
            return;
        }
        if self.is_settled_silent() {
            self.process_silence_settled(frames);
            return;
        }
        let mut rem = frames;
        let mut zl = [0.0f32; 256];
        let mut zr = [0.0f32; 256];
        while rem > 0 && !self.is_settled_silent() {
            let chunk = rem.min(256);
            zl[..chunk].fill(0.0);
            zr[..chunk].fill(0.0);
            self.process_block_with_ref(&mut zl[..chunk], &mut zr[..chunk], None);
            rem -= chunk;
        }
        if rem > 0 {
            self.process_silence_settled(rem);
        }
    }

    pub fn reset(&mut self) {
        self.hpf_left.reset();
        self.hpf_right.reset();
        for b in &mut self.bands {
            b.left.reset();
            b.right.reset();
        }
        self.anti_feedback.reset();
        self.noise.reset();
        self.voice_enhancer.reset();
        self.de_esser.reset();
        self.gate.reset();
        self.auto_gain.reset();
        self.audio_enhancer.reset();
        self.compressor.reset();
        self.spatial.reset();
        self.limiter.reset();
        self.meter.reset();
        self.last_reading = MeterReading::default();
        self.silent_tail_frames = 0;
        self.limiter_release_remaining = 0;
    }

    /// Processes one stereo block in place. Zero allocations; sanitizes non-finite/subnormal input.
    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        self.process_block_with_ref(left, right, None);
    }

    /// Processes one stereo block in place with an optional mono non-mic speaker reference
    /// for live acoustic echo cancellation inside `AntiFeedbackProcessor`.
    pub fn process_block_with_ref(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        speaker_ref: Option<&[f32]>,
    ) {
        let n = left.len().min(right.len());
        if n == 0 {
            return;
        }
        let input_silent = left[..n].iter().all(|&x| x == 0.0)
            && right[..n].iter().all(|&x| x == 0.0)
            && (!self.anti_feedback.is_active()
                || speaker_ref.is_none_or(|r| r[..r.len().min(n)].iter().all(|&x| x == 0.0)));
        if input_silent && self.is_settled_silent() {
            self.process_silence_settled(n);
            return;
        }
        if self.bypass {
            if input_silent {
                self.silent_tail_frames = self.silent_tail_frames.saturating_add(n);
                self.meter.process_silence(n);
            } else {
                self.silent_tail_frames = 0;
                self.meter.begin_block();
                for i in 0..n {
                    left[i] = sanitize_sample(left[i]);
                    right[i] = sanitize_sample(right[i]);
                    self.meter.process_sample(left[i], right[i]);
                }
                self.meter.finish_block();
            }
            self.last_reading = self.meter.reading();
            return;
        }
        self.meter.begin_block();
        if self.anti_feedback.is_active() {
            self.anti_feedback
                .process_block(&mut left[..n], &mut right[..n], speaker_ref);
        }
        if !input_silent {
            for i in 0..n {
                left[i] = sanitize_sample(left[i]);
                right[i] = sanitize_sample(right[i]);
            }
        }
        if self.noise.is_active() {
            self.noise.process_block(&mut left[..n], &mut right[..n]);
        }
        if self.eq_enabled && self.hpf_enabled {
            self.hpf_left.process_block(&mut left[..n]);
            self.hpf_right.process_block(&mut right[..n]);
        }
        if self.voice_enhancer.is_enabled() {
            self.voice_enhancer
                .process_block(&mut left[..n], &mut right[..n]);
        }
        if self.gate.is_enabled() {
            self.gate.process_block(&mut left[..n], &mut right[..n]);
        }
        if self.de_esser.is_enabled() {
            self.de_esser.process_block(&mut left[..n], &mut right[..n]);
        }
        if self.eq_enabled {
            for band in &mut self.bands {
                band.process_block(&mut left[..n], &mut right[..n]);
            }
        }
        if self.audio_enhancer.is_enabled() {
            self.audio_enhancer
                .process_block(&mut left[..n], &mut right[..n]);
        }
        if self.auto_gain.is_enabled() {
            self.auto_gain
                .process_block(&mut left[..n], &mut right[..n]);
        }
        if self.compressor.is_enabled() {
            self.compressor
                .process_block(&mut left[..n], &mut right[..n]);
        }
        self.spatial.process_block(&mut left[..n], &mut right[..n]);
        if self.limiter.is_enabled() {
            let ceiling = self.limiter.ceiling_linear();
            let over = left[..n]
                .iter()
                .chain(&right[..n])
                .any(|&x| x.abs() > ceiling);
            if over {
                let rel_frames = ((self.config.limiter.release_ms.clamp(0.1, 2_000.0) * 6.0
                    / 1_000.0)
                    * self.sample_rate) as usize;
                self.limiter_release_remaining = self.limiter_release_remaining.max(rel_frames);
            } else {
                self.limiter_release_remaining = self.limiter_release_remaining.saturating_sub(n);
            }
            self.limiter.process_block(&mut left[..n], &mut right[..n]);
        } else {
            self.limiter_release_remaining = 0;
        }
        if input_silent {
            self.silent_tail_frames = self.silent_tail_frames.saturating_add(n);
        } else {
            self.silent_tail_frames = 0;
        }
        self.meter.process_block(&left[..n], &right[..n]);
        self.meter.set_gate_open(self.gate.is_open());
        self.meter
            .set_gain_reduction_db(self.compressor.gain_reduction_db());
        self.last_reading = self.meter.reading();
        self.last_reading.agc_gain_db = self.auto_gain.current_gain_db();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{EqBandKind as Kind, ParametricEqBand};

    fn band(kind: Kind, freq: f32, gain: f32) -> ParametricEqBand {
        ParametricEqBand {
            kind,
            enabled: true,
            freq_hz: freq,
            gain_db: gain,
            q: 1.0,
        }
    }

    #[test]
    fn bypass_sanitizes_but_passes() {
        let mut cfg = DspChainConfig {
            dsp_bypass: true,
            ..Default::default()
        };
        cfg.eq.enabled = true;
        cfg.eq.bands[0].gain_db = 24.0;
        let mut p = ChannelDspProcessor::with_config(48_000, &cfg);
        let mut l = vec![f32::NAN, 0.25, f32::INFINITY];
        let mut r = vec![1e-30, -0.5, 0.0];
        p.process_block(&mut l, &mut r);
        assert_eq!(l[0], 0.0);
        assert_eq!(r[0], 0.0);
        assert_eq!(l[2], 0.0);
        assert_eq!(l[1], 0.25);
        assert_eq!(r[1], -0.5);
    }

    #[test]
    fn chain_eq_boost_and_hpf() {
        let mut cfg = DspChainConfig::default();
        cfg.eq.enabled = true;
        cfg.eq.high_pass.enabled = true;
        cfg.eq.high_pass.freq_hz = 80.0;
        cfg.eq.high_pass.q = 0.707;
        cfg.eq.bands[0] = band(Kind::LowShelf, 100.0, 0.0);
        cfg.eq.bands[3] = band(Kind::Peak, 1000.0, 12.0);
        let mut p = ChannelDspProcessor::with_config(48_000, &cfg);
        let sr = 48_000.0f32;
        let mut l: Vec<f32> = (0..4800)
            .map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / sr).sin() * 0.1)
            .collect();
        let mut r = l.clone();
        p.process_block(&mut l, &mut r);
        let tail_peak = l[4000..].iter().map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(tail_peak > 0.3, "1kHz boost expected, peak {tail_peak}");
        let m = p.meter_reading();
        assert!(m.peak_left_db > -12.0, "meter peak {}", m.peak_left_db);
        assert!(!m.clipping);
    }

    #[test]
    fn chain_output_always_finite_under_abuse() {
        let mut cfg = DspChainConfig::default();
        cfg.eq.enabled = true;
        for b in &mut cfg.eq.bands {
            b.gain_db = 24.0;
        }
        cfg.noise_gate.enabled = true;
        cfg.compressor.enabled = true;
        cfg.compressor.makeup_gain_db = 24.0;
        cfg.limiter.enabled = true;
        let mut p = ChannelDspProcessor::with_config(48_000, &cfg);
        let mut l = vec![f32::NAN, f32::INFINITY, 1e9, -1e9, 1e-30, 0.5];
        let mut r = vec![f32::INFINITY, f32::NAN, -1e9, 1e9, -1e-30, -0.5];
        for _ in 0..100 {
            p.process_block(&mut l, &mut r);
        }
        assert!(l.iter().chain(&r).all(|x| x.is_finite()));
    }

    #[test]
    fn full_chain_gate_comp_limiter() {
        let mut cfg = DspChainConfig::default();
        cfg.noise_gate.enabled = true;
        cfg.noise_gate.threshold_db = -40.0;
        cfg.noise_gate.attack_ms = 1.0;
        cfg.noise_gate.release_ms = 50.0;
        cfg.compressor.enabled = true;
        cfg.compressor.threshold_db = -20.0;
        cfg.compressor.ratio = 4.0;
        cfg.compressor.attack_ms = 1.0;
        cfg.limiter.enabled = true;
        cfg.limiter.ceiling_db = -6.0;
        let mut p = ChannelDspProcessor::with_config(48_000, &cfg);
        let mut l = vec![0.9f32; 9600];
        let mut r = vec![0.9f32; 9600];
        p.process_block(&mut l, &mut r);
        let ceiling = crate::domain::models::db_to_linear(-6.0);
        assert!(
            l.iter()
                .chain(&r)
                .map(|x| x.abs())
                .max_by(|a, b| a.partial_cmp(b).unwrap())
                .unwrap()
                <= ceiling + 1e-6
        );
        assert!(p.gate_is_open());
        assert!(p.gain_reduction_db() < -1.0);
        let m = p.meter_reading();
        assert!(m.gate_open);
        assert!(m.comp_gain_reduction_db < -1.0);
    }

    #[test]
    fn is_settled_silent_waits_for_spatial_eq_compressor_tails_then_settles() {
        let fresh = ChannelDspProcessor::new(48_000);
        assert!(fresh.is_settled_silent());

        let mut cfg = DspChainConfig::default();
        cfg.eq.enabled = true;
        cfg.eq.bands[2].enabled = true;
        cfg.eq.bands[2].gain_db = 9.0;
        cfg.compressor.enabled = true;
        cfg.compressor.threshold_db = -24.0;
        cfg.compressor.ratio = 4.0;
        cfg.compressor.release_ms = 60.0;
        cfg.spatial = crate::domain::models::SpatialPreset::ConcertHall3D.to_spatial_config();

        let mut p = ChannelDspProcessor::with_config(48_000, &cfg);
        let mut l = vec![0.6f32; 256];
        let mut r = vec![0.6f32; 256];
        p.process_block(&mut l, &mut r);
        assert!(!p.is_settled_silent());

        // Early reflection tap arrives around ~947 samples: silent input blocks stay active & emit tail.
        let mut tail_energy = 0.0f32;
        for _ in 0..8 {
            let mut zl = vec![0.0f32; 256];
            let mut zr = vec![0.0f32; 256];
            p.process_block(&mut zl, &mut zr);
            tail_energy += zl.iter().map(|x| x.abs()).sum::<f32>();
        }
        assert!(
            tail_energy > 1e-3,
            "spatial early reflections must not be cut off early"
        );
        assert!(
            !p.is_settled_silent(),
            "meter/compressor tail must keep channel active until settled"
        );

        // Drain ~7 seconds of silence until compressor GR and meter ballistics both hit floor.
        for _ in 0..1_300 {
            p.process_silence(256);
        }
        assert!(p.is_settled_silent());
        assert_eq!(p.meter_reading().rms_left_db, -96.0);
        assert_eq!(p.meter_reading().peak_left_db, -96.0);

        // Reset clears tail counter & meter to zeroed baseline; settles after required tail window.
        p.process_block(&mut vec![0.5; 256], &mut vec![0.5; 256]);
        assert!(!p.is_settled_silent());
        p.reset();
        assert_eq!(p.silent_tail_frames, 0);
        assert!(p.meter.is_settled_floor());
        p.process_silence(2048);
        assert!(p.is_settled_silent());
    }
}
