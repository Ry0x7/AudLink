//! Real-time zero-allocation 3D binaural spatializer, audiophile crossfeed, and 8D auto-orbit.
//!
//! Delay lines and biquad states are lazily `Box`-allocated at control rate when active and
//! freed when `SpatialMode::Off`; `process_sample` and `process_block` never allocate and
//! sanitize non-finite/subnormal inputs.

use std::f32::consts::{FRAC_PI_2, PI, TAU};

use crate::domain::models::{
    OrbitPattern, SpatialConfig, SpatialMode, MAX_SPATIAL_AZIMUTH_DEG, MAX_SPATIAL_CROSSFEED,
    MAX_SPATIAL_DEPTH, MAX_SPATIAL_ORBIT_RATE_HZ, MAX_SPATIAL_WIDTH, MIN_SPATIAL_AZIMUTH_DEG,
    MIN_SPATIAL_CROSSFEED, MIN_SPATIAL_DEPTH, MIN_SPATIAL_ORBIT_RATE_HZ, MIN_SPATIAL_WIDTH,
};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients as Coeff};

const ITD_BUF_LEN: usize = 128;
const ITD_MASK: usize = ITD_BUF_LEN - 1;
const MAX_ITD_SEC: f32 = 0.000_65; // ±0.65 ms (~31.2 samples @ 48 kHz)

const XFEED_DELAY_SEC: f32 = 0.000_28; // ~0.28 ms (~13.4 samples @ 48 kHz)
const XFEED_LPF_HZ: f32 = 700.0;

const ER_BUF_LEN: usize = 2048;
const ER_MASK: usize = ER_BUF_LEN - 1;
/// Mutually prime early-reflection tap delays at 48 kHz (~6.1, 9.6, 14.1, 19.7 ms).
const ER_BASE_TAPS_48K: [f32; 4] = [293.0, 461.0, 677.0, 947.0];

const BASS_MONO_HZ: f32 = 120.0;
const SHADOW_OPEN_HZ: f32 = 18_000.0;
const SHADOW_CLOSED_HZ: f32 = 2_200.0;
/// Sub-rate interval (samples) for head-shadow biquad coefficient updates during 8D orbit.
const ORBIT_COEFF_STRIDE: u8 = 32;

#[inline]
fn read_frac_128(buf: &[f32; ITD_BUF_LEN], write_pos: usize, delay_samples: f32) -> f32 {
    let d = delay_samples.clamp(0.0, (ITD_BUF_LEN - 2) as f32);
    let int = d as usize;
    let frac = d - int as f32;
    let i0 = write_pos.wrapping_sub(int) & ITD_MASK;
    let i1 = i0.wrapping_sub(1) & ITD_MASK;
    buf[i0] + (buf[i1] - buf[i0]) * frac
}

#[inline]
fn clamp_finite(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

#[inline]
fn compute_orbit_az_rad(config: &SpatialConfig, orbit_phase: f32) -> f32 {
    let base = config.azimuth_deg * (PI / 180.0);
    let offset = match config.orbit_pattern {
        OrbitPattern::Clockwise => orbit_phase * TAU,
        OrbitPattern::CounterClockwise => -orbit_phase * TAU,
        OrbitPattern::PingPong => (orbit_phase * TAU).sin() * FRAC_PI_2,
    };
    base + offset
}

#[derive(Debug, Clone)]
struct SpatialState {
    // Fixed circular delay lines.
    itd_l: [f32; ITD_BUF_LEN],
    itd_r: [f32; ITD_BUF_LEN],
    itd_pos: usize,

    xfeed_l: [f32; ITD_BUF_LEN],
    xfeed_r: [f32; ITD_BUF_LEN],
    xfeed_pos: usize,

    er_l: [f32; ER_BUF_LEN],
    er_r: [f32; ER_BUF_LEN],
    er_pos: usize,
    er_lp_l: f32,
    er_lp_r: f32,

    // Biquad stages.
    bass_lp_l: Biquad,
    bass_lp_r: Biquad,
    shadow_lp_l: Biquad,
    shadow_lp_r: Biquad,
    shadow_l_active: bool,
    shadow_r_active: bool,
    xfeed_lp_l: Biquad,
    xfeed_lp_r: Biquad,
}

impl SpatialState {
    fn new(sr: f32) -> Box<Self> {
        let mut st = Box::new(Self {
            itd_l: [0.0; ITD_BUF_LEN],
            itd_r: [0.0; ITD_BUF_LEN],
            itd_pos: 0,
            xfeed_l: [0.0; ITD_BUF_LEN],
            xfeed_r: [0.0; ITD_BUF_LEN],
            xfeed_pos: 0,
            er_l: [0.0; ER_BUF_LEN],
            er_r: [0.0; ER_BUF_LEN],
            er_pos: 0,
            er_lp_l: 0.0,
            er_lp_r: 0.0,
            bass_lp_l: Biquad::new(),
            bass_lp_r: Biquad::new(),
            shadow_lp_l: Biquad::new(),
            shadow_lp_r: Biquad::new(),
            shadow_l_active: false,
            shadow_r_active: false,
            xfeed_lp_l: Biquad::new(),
            xfeed_lp_r: Biquad::new(),
        });
        st.update_rate_biquads(sr);
        st
    }

    fn update_rate_biquads(&mut self, sr: f32) {
        let bass = Coeff::low_pass(BASS_MONO_HZ, 0.707, sr);
        self.bass_lp_l.set_coefficients(bass);
        self.bass_lp_r.set_coefficients(bass);

        let xf = Coeff::low_pass(XFEED_LPF_HZ, 0.707, sr);
        self.xfeed_lp_l.set_coefficients(xf);
        self.xfeed_lp_r.set_coefficients(xf);
    }

    fn update_shadow_filters(&mut self, sin_az: f32, cos_az: f32, orbit: bool, sr: f32) {
        let behind = (-cos_az).max(0.0);
        let shadow_l = sin_az.max(0.0); // sound on Right -> Left ear shadowed
        let shadow_r = (-sin_az).max(0.0); // sound on Left -> Right ear shadowed
        let dark_l = (shadow_l * 0.85 + behind * 0.45).clamp(0.0, 1.0);
        let dark_r = (shadow_r * 0.85 + behind * 0.45).clamp(0.0, 1.0);

        let ratio = SHADOW_CLOSED_HZ / SHADOW_OPEN_HZ;

        self.shadow_l_active = orbit || dark_l > 1e-4;
        if self.shadow_l_active {
            let fc_l = SHADOW_OPEN_HZ * ratio.powf(dark_l);
            self.shadow_lp_l
                .set_coefficients(Coeff::low_pass(fc_l, 0.707, sr));
        }
        self.shadow_r_active = orbit || dark_r > 1e-4;
        if self.shadow_r_active {
            let fc_r = SHADOW_OPEN_HZ * ratio.powf(dark_r);
            self.shadow_lp_r
                .set_coefficients(Coeff::low_pass(fc_r, 0.707, sr));
        }
    }

    fn reset(&mut self) {
        self.itd_l.fill(0.0);
        self.itd_r.fill(0.0);
        self.itd_pos = 0;
        self.xfeed_l.fill(0.0);
        self.xfeed_r.fill(0.0);
        self.xfeed_pos = 0;
        self.er_l.fill(0.0);
        self.er_r.fill(0.0);
        self.er_pos = 0;
        self.er_lp_l = 0.0;
        self.er_lp_r = 0.0;
        self.bass_lp_l.reset();
        self.bass_lp_r.reset();
        self.shadow_lp_l.reset();
        self.shadow_lp_r.reset();
        self.xfeed_lp_l.reset();
        self.xfeed_lp_r.reset();
    }
}

/// Per-channel spatial / 8D processor. Zero heap allocation in `new` and `process_*`;
/// heavy delay/biquad state is allocated lazily in `set_config` only when active.
#[derive(Debug, Clone)]
pub struct SpatialProcessor {
    sample_rate: f32,
    config: SpatialConfig,
    max_itd_samples: f32,
    xfeed_delay_samples: f32,
    er_taps: [usize; 4],
    er_damp_alpha: f32,
    state: Option<Box<SpatialState>>,

    // Orbit state & cached azimuth trigonometry.
    orbit_phase: f32,
    current_az_rad: f32,
    sin_az: f32,
    cos_az: f32,
    coeff_countdown: u8,
}

impl Default for SpatialProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl SpatialProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(1) as f32;
        let mut p = Self {
            sample_rate: sr,
            config: SpatialConfig::default(),
            max_itd_samples: 0.0,
            xfeed_delay_samples: 0.0,
            er_taps: [293, 461, 677, 947],
            er_damp_alpha: 0.5,
            state: None,
            orbit_phase: 0.0,
            current_az_rad: 0.0,
            sin_az: 0.0,
            cos_az: 1.0,
            coeff_countdown: 0,
        };
        p.update_rate_constants(sr);
        p
    }

    pub fn is_active(&self) -> bool {
        self.config.mode != SpatialMode::Off
    }

    pub fn config(&self) -> &SpatialConfig {
        &self.config
    }

    pub fn current_azimuth_deg(&self) -> f32 {
        let mut deg = self.current_az_rad.to_degrees() % 360.0;
        if deg > 180.0 {
            deg -= 360.0;
        } else if deg < -180.0 {
            deg += 360.0;
        }
        deg
    }

    fn update_rate_constants(&mut self, sr: f32) {
        self.sample_rate = sr;
        self.max_itd_samples = (MAX_ITD_SEC * sr).clamp(1.0, (ITD_BUF_LEN - 2) as f32);
        self.xfeed_delay_samples = (XFEED_DELAY_SEC * sr).clamp(1.0, (ITD_BUF_LEN - 2) as f32);

        let scale = sr / 48_000.0;
        for (dst, base) in self.er_taps.iter_mut().zip(ER_BASE_TAPS_48K) {
            *dst = ((base * scale).round() as usize).clamp(1, ER_BUF_LEN - 2);
        }
        // ~6 kHz 1-pole air-damping LPF keeps early reflections natural and warm.
        self.er_damp_alpha = (1.0 - (-TAU * 6_000.0 / sr).exp()).clamp(0.05, 0.99);

        if let Some(st) = self.state.as_mut() {
            st.update_rate_biquads(sr);
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        if (sr - self.sample_rate).abs() > 0.5 {
            self.update_rate_constants(sr);
            let orbit = self.config.mode == SpatialMode::Orbit8D;
            if let Some(st) = self.state.as_mut() {
                st.update_shadow_filters(self.sin_az, self.cos_az, orbit, self.sample_rate);
            }
        }
    }

    /// Control-rate configuration update; preserves delay buffers and orbit phase while active.
    pub fn set_config(&mut self, config: &SpatialConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        if (sr - self.sample_rate).abs() > 0.5 {
            self.update_rate_constants(sr);
        }

        let was_active = self.config.mode != SpatialMode::Off;
        let sanitized = SpatialConfig {
            mode: config.mode,
            azimuth_deg: clamp_finite(
                config.azimuth_deg,
                MIN_SPATIAL_AZIMUTH_DEG,
                MAX_SPATIAL_AZIMUTH_DEG,
                0.0,
            ),
            width: clamp_finite(config.width, MIN_SPATIAL_WIDTH, MAX_SPATIAL_WIDTH, 1.0),
            depth: clamp_finite(config.depth, MIN_SPATIAL_DEPTH, MAX_SPATIAL_DEPTH, 0.30),
            crossfeed: clamp_finite(
                config.crossfeed,
                MIN_SPATIAL_CROSSFEED,
                MAX_SPATIAL_CROSSFEED,
                0.0,
            ),
            orbit_rate_hz: clamp_finite(
                config.orbit_rate_hz,
                MIN_SPATIAL_ORBIT_RATE_HZ,
                MAX_SPATIAL_ORBIT_RATE_HZ,
                0.20,
            ),
            orbit_pattern: config.orbit_pattern,
            bass_mono: config.bass_mono,
        };
        self.config = sanitized;

        if sanitized.mode == SpatialMode::Off {
            self.state = None;
            if was_active {
                self.orbit_phase = 0.0;
                self.coeff_countdown = 0;
            }
            return;
        }

        let sr_cur = self.sample_rate;
        let st = self.state.get_or_insert_with(|| SpatialState::new(sr_cur));
        let az_rad = match sanitized.mode {
            SpatialMode::Spatial3D => sanitized.azimuth_deg.to_radians(),
            SpatialMode::Orbit8D => compute_orbit_az_rad(&self.config, self.orbit_phase),
            SpatialMode::Off => 0.0,
        };
        self.current_az_rad = az_rad;
        self.sin_az = az_rad.sin();
        self.cos_az = az_rad.cos();
        st.update_shadow_filters(
            self.sin_az,
            self.cos_az,
            sanitized.mode == SpatialMode::Orbit8D,
            sr_cur,
        );
        self.coeff_countdown = 0;
    }

    pub fn reset(&mut self) {
        if let Some(st) = self.state.as_mut() {
            st.reset();
        }
        self.orbit_phase = 0.0;
        self.coeff_countdown = 0;
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        if self.config.mode == SpatialMode::Off {
            return (l, r);
        }
        let Some(st) = self.state.as_deref_mut() else {
            return (l, r);
        };

        let l = sanitize_sample(l);
        let r = sanitize_sample(r);

        // 1. Optional 120 Hz complementary crossover keeps sub-bass centered & punchy.
        let (bass_m, work_l, work_r) = if self.config.bass_mono {
            let low_l = st.bass_lp_l.process(l);
            let low_r = st.bass_lp_r.process(r);
            (0.5 * (low_l + low_r), l - low_l, r - low_r)
        } else {
            (0.0, l, r)
        };

        // 2. Mid/Side stereo width scaling.
        let mid = 0.5 * (work_l + work_r);
        let side = 0.5 * (work_l - work_r) * self.config.width;
        let w_l = mid + side;
        let w_r = mid - side;

        // 3. Azimuth & 8D auto-orbit update.
        if self.config.mode == SpatialMode::Orbit8D {
            self.orbit_phase += self.config.orbit_rate_hz / self.sample_rate;
            if self.orbit_phase >= 1.0 {
                self.orbit_phase -= 1.0;
            }
            let az_rad = compute_orbit_az_rad(&self.config, self.orbit_phase);
            self.current_az_rad = az_rad;
            self.sin_az = az_rad.sin();
            self.cos_az = az_rad.cos();
            if self.coeff_countdown == 0 {
                st.update_shadow_filters(self.sin_az, self.cos_az, true, self.sample_rate);
                self.coeff_countdown = ORBIT_COEFF_STRIDE;
            } else {
                self.coeff_countdown -= 1;
            }
        }

        // 4. ITD: fixed circular delay line with fractional-sample linear interpolation.
        st.itd_pos = (st.itd_pos + 1) & ITD_MASK;
        st.itd_l[st.itd_pos] = w_l;
        st.itd_r[st.itd_pos] = w_r;

        let pan = self.sin_az;
        let (delay_l, delay_r) = if pan >= 0.0 {
            (pan * self.max_itd_samples, 0.0)
        } else {
            (0.0, -pan * self.max_itd_samples)
        };
        let mut s_l = read_frac_128(&st.itd_l, st.itd_pos, delay_l);
        let mut s_r = read_frac_128(&st.itd_r, st.itd_pos, delay_r);

        // 5. ILD + Far-ear head-shadow LPF (+ front/back subtle darkening).
        let mag = pan.abs();
        let near_gain = 1.0 + 0.18 * mag;
        let far_gain = 1.0 - 0.52 * mag;
        if pan >= 0.0 {
            s_l *= far_gain;
            s_r *= near_gain;
        } else {
            s_l *= near_gain;
            s_r *= far_gain;
        }
        if st.shadow_l_active {
            s_l = st.shadow_lp_l.process(s_l);
        }
        if st.shadow_r_active {
            s_r = st.shadow_lp_r.process(s_r);
        }

        // 6. Audiophile crossfeed (~0.28 ms delayed + 700 Hz LPF opposite-ear blend).
        if self.config.crossfeed > 1e-4 {
            st.xfeed_pos = (st.xfeed_pos + 1) & ITD_MASK;
            st.xfeed_l[st.xfeed_pos] = s_l;
            st.xfeed_r[st.xfeed_pos] = s_r;
            let del_l = read_frac_128(&st.xfeed_l, st.xfeed_pos, self.xfeed_delay_samples);
            let del_r = read_frac_128(&st.xfeed_r, st.xfeed_pos, self.xfeed_delay_samples);
            let xf_to_l = st.xfeed_lp_r.process(del_r);
            let xf_to_r = st.xfeed_lp_l.process(del_l);
            let c = self.config.crossfeed * 0.35;
            let direct = 1.0 - c * 0.5;
            s_l = s_l * direct + xf_to_l * c;
            s_r = s_r * direct + xf_to_r * c;
        }

        // 7. 4-tap prime-delay feed-forward early reflections + warm air damping.
        if self.config.depth > 1e-4 {
            st.er_pos = (st.er_pos + 1) & ER_MASK;
            st.er_l[st.er_pos] = s_l;
            st.er_r[st.er_pos] = s_r;
            let t0 = st.er_l[st.er_pos.wrapping_sub(self.er_taps[0]) & ER_MASK];
            let t1 = st.er_r[st.er_pos.wrapping_sub(self.er_taps[1]) & ER_MASK];
            let t2 = st.er_l[st.er_pos.wrapping_sub(self.er_taps[2]) & ER_MASK];
            let t3 = st.er_r[st.er_pos.wrapping_sub(self.er_taps[3]) & ER_MASK];
            let raw_l = 0.40 * t1 - 0.30 * t0 + 0.22 * t3 - 0.16 * t2;
            let raw_r = 0.40 * t0 - 0.30 * t1 + 0.22 * t2 - 0.16 * t3;
            st.er_lp_l = sanitize_sample(st.er_lp_l + self.er_damp_alpha * (raw_l - st.er_lp_l));
            st.er_lp_r = sanitize_sample(st.er_lp_r + self.er_damp_alpha * (raw_r - st.er_lp_r));
            let wet = self.config.depth * 0.28;
            s_l += st.er_lp_l * wet;
            s_r += st.er_lp_r * wet;
        }

        (sanitize_sample(s_l + bass_m), sanitize_sample(s_r + bass_m))
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if self.config.mode == SpatialMode::Off || self.state.is_none() {
            return;
        }
        for i in 0..left.len().min(right.len()) {
            let (l, r) = self.process_sample(left[i], right[i]);
            left[i] = l;
            right[i] = r;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::SpatialPreset;

    fn sine_rms(p: &mut SpatialProcessor, freq_hz: f32, frames: usize, skip: usize) -> (f32, f32) {
        let sr = 48_000.0;
        let mut acc_l = 0.0f64;
        let mut acc_r = 0.0f64;
        let mut n = 0usize;
        for i in 0..frames {
            let s = (TAU * freq_hz * i as f32 / sr).sin() * 0.4;
            let (l, r) = p.process_sample(s, s);
            if i >= skip {
                acc_l += f64::from(l) * f64::from(l);
                acc_r += f64::from(r) * f64::from(r);
                n += 1;
            }
        }
        (
            (acc_l / n as f64).sqrt() as f32,
            (acc_r / n as f64).sqrt() as f32,
        )
    }

    #[test]
    fn off_mode_is_bit_exact_passthrough() {
        let mut p = SpatialProcessor::new(48_000);
        for (l, r) in [(0.123_456_7, -0.765_432_1), (0.0, 1.0), (-0.5, 0.25)] {
            assert_eq!(p.process_sample(l, r), (l, r));
        }
    }

    #[test]
    fn spatial_3d_right_90_shifts_ild_louder_on_right_and_delays_left_itd() {
        // Check ILD + far-ear head shadow on 2 kHz tone at +90 deg (hard Right).
        let mut p = SpatialProcessor::new(48_000);
        let cfg = SpatialConfig {
            mode: SpatialMode::Spatial3D,
            azimuth_deg: 90.0,
            width: 1.0,
            depth: 0.0,
            crossfeed: 0.0,
            bass_mono: true,
            ..Default::default()
        };
        p.set_config(&cfg, 48_000);
        let (rms_l, rms_r) = sine_rms(&mut p, 2_000.0, 9_600, 4_800);
        assert!(
            rms_r > rms_l * 2.0,
            "expected Right louder than Left at +90 deg: L={rms_l}, R={rms_r}"
        );

        // Check ITD delay (~31 samples @ 48 kHz) via impulse arrival peak.
        p.reset();
        let mut max_l = (0usize, 0.0f32);
        let mut max_r = (0usize, 0.0f32);
        for i in 0..96 {
            let x = if i == 0 { 1.0 } else { 0.0 };
            let (l, r) = p.process_sample(x, x);
            if l.abs() > max_l.1 {
                max_l = (i, l.abs());
            }
            if r.abs() > max_r.1 {
                max_r = (i, r.abs());
            }
        }
        assert_eq!(max_r.0, 0, "near ear (Right) should have 0 ITD delay");
        assert!(
            (28..=36).contains(&max_l.0),
            "far ear (Left) should lag by ~31 samples (+LPF group delay), got {}",
            max_l.0
        );
    }

    #[test]
    fn orbit_8d_rotates_smoothly_across_blocks() {
        let mut p = SpatialProcessor::new(48_000);
        p.set_config(
            &SpatialConfig {
                mode: SpatialMode::Orbit8D,
                azimuth_deg: 0.0,
                width: 1.2,
                depth: 0.35,
                crossfeed: 0.1,
                orbit_rate_hz: 1.0, // 1 full revolution per second
                orbit_pattern: OrbitPattern::Clockwise,
                bass_mono: true,
            },
            48_000,
        );

        let sr = 48_000.0;
        let block = 1_200; // 25 ms per block -> 40 blocks/sec
        let mut right_louder_blocks = 0usize;
        let mut left_louder_blocks = 0usize;
        for b in 0..40 {
            let mut acc_l = 0.0f64;
            let mut acc_r = 0.0f64;
            for j in 0..block {
                let idx = b * block + j;
                let s = (TAU * 1_500.0 * idx as f32 / sr).sin() * 0.35;
                let (l, r) = p.process_sample(s, s);
                assert!(l.is_finite() && r.is_finite());
                acc_l += f64::from(l) * f64::from(l);
                acc_r += f64::from(r) * f64::from(r);
            }
            if acc_r > acc_l * 1.4 {
                right_louder_blocks += 1;
            }
            if acc_l > acc_r * 1.4 {
                left_louder_blocks += 1;
            }
        }
        assert!(
            right_louder_blocks >= 8 && left_louder_blocks >= 8,
            "8D orbit should sweep both sides cleanly: R={right_louder_blocks}, L={left_louder_blocks}"
        );
    }

    #[test]
    fn audiophile_crossfeed_preserves_level() {
        let mut p = SpatialProcessor::new(48_000);
        p.set_config(
            &SpatialPreset::AudiophileCrossfeed.to_spatial_config(),
            48_000,
        );
        let input_rms = 0.4 / std::f32::consts::SQRT_2;
        for freq in [250.0, 1_000.0, 4_000.0] {
            p.reset();
            let (rms_l, rms_r) = sine_rms(&mut p, freq, 9_600, 4_800);
            let ratio_l = rms_l / input_rms;
            let ratio_r = rms_r / input_rms;
            assert!(
                (0.82..=1.15).contains(&ratio_l) && (0.82..=1.15).contains(&ratio_r),
                "crossfeed at {freq} Hz shifted level too far: L={ratio_l:.3}, R={ratio_r:.3}"
            );
        }
    }

    #[test]
    fn lazy_state_allocates_when_active_and_frees_when_off() {
        let mut p = SpatialProcessor::new(48_000);
        assert!(p.state.is_none());
        assert!(!p.is_active());

        let cfg = SpatialPreset::ConcertHall3D.to_spatial_config();
        p.set_config(&cfg, 48_000);
        assert!(p.state.is_some());
        assert!(p.is_active());
        let (l, r) = p.process_sample(0.4, -0.2);
        assert!(l.is_finite() && r.is_finite());

        p.set_config(&SpatialConfig::default(), 48_000);
        assert!(p.state.is_none());
        assert!(!p.is_active());
        p.reset();
        assert!(p.state.is_none());
    }

    #[test]
    fn finite_under_extreme_and_non_finite_input() {
        let mut p = SpatialProcessor::new(48_000);
        for preset in SpatialPreset::ALL
            .into_iter()
            .filter(|pr| *pr != SpatialPreset::Off)
        {
            p.set_config(&preset.to_spatial_config(), 48_000);
            for (l, r) in [
                (f32::NAN, f32::INFINITY),
                (f32::NEG_INFINITY, 1e-30),
                (1e6, -1e6),
                (0.5, -0.5),
            ] {
                let (ol, or) = p.process_sample(l, r);
                assert!(ol.is_finite() && or.is_finite(), "preset {preset:?}");
            }
        }
    }
}
