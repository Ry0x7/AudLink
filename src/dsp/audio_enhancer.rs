//! Zero-allocation general playback & gaming Audio Enhancer:
//! 1. Bass Boost (`~90 Hz` low-shelf + gentle sub-harmonic saturation weight).
//! 2. Clarity & Sparkle (`~6.5 kHz` high-shelf + clean high-frequency exciter).
//! 3. FPS Footsteps (`2.2 kHz` & `4.8 kHz` transient cue focus + subtle `80 Hz` boom trim).
//! 4. Stereo Widener with `< 120 Hz` Bass Mono anchor (`M/S` width `0.0..=2.0` on highs only).
//! 5. Loudness / Night Mode (gentle upward dialogue levelling + soft peak control).

use crate::domain::models::{db_to_linear, AudioEnhancerConfig};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

fn exp_coeff_ms(ms: f32, sr: f32) -> f32 {
    let samples = (ms.max(0.5) / 1000.0 * sr.max(1.0)).max(1.0);
    (-1.0_f32 / samples).exp()
}

/// Real-time enhancement processor for music, cinema, and competitive gaming channels.
#[derive(Debug, Clone)]
pub struct AudioEnhancerProcessor {
    enabled: bool,
    bass_boost: f32,
    clarity: f32,
    stereo_width: f32,
    loudness_mode: f32,
    footsteps_boost: f32,
    // Frequency shaping
    bass_shelf: [Biquad; 2],
    clarity_shelf: [Biquad; 2],
    sub_trim_shelf: [Biquad; 2],
    foot_mid_peak: [Biquad; 2],
    foot_high_peak: [Biquad; 2],
    bass_split_lp: [Biquad; 2],
    side_bass_hp: [Biquad; 2],
    // Night / Loudness dynamics follower
    night_env: f32,
    night_gain: f32,
    night_att: f32,
    night_rel: f32,
}

impl Default for AudioEnhancerProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl AudioEnhancerProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let mut p = Self {
            enabled: false,
            bass_boost: 0.0,
            clarity: 0.0,
            stereo_width: 1.0,
            loudness_mode: 0.0,
            footsteps_boost: 0.0,
            bass_shelf: [Biquad::new(); 2],
            clarity_shelf: [Biquad::new(); 2],
            sub_trim_shelf: [Biquad::new(); 2],
            foot_mid_peak: [Biquad::new(); 2],
            foot_high_peak: [Biquad::new(); 2],
            bass_split_lp: [Biquad::new(); 2],
            side_bass_hp: [Biquad::new(); 2],
            night_env: 0.0,
            night_gain: 1.0,
            night_att: 0.9,
            night_rel: 0.999,
        };
        p.set_config(&AudioEnhancerConfig::default(), sample_rate);
        p
    }

    pub fn set_config(&mut self, cfg: &AudioEnhancerConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let clamp01 = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.enabled = cfg.enabled;
        self.bass_boost = clamp01(cfg.bass_boost);
        self.clarity = clamp01(cfg.clarity);
        self.stereo_width = if cfg.stereo_width.is_finite() {
            cfg.stereo_width.clamp(0.0, 2.0)
        } else {
            1.0
        };
        self.loudness_mode = clamp01(cfg.loudness_mode);
        self.footsteps_boost = clamp01(cfg.footsteps_boost);

        let bass_c = BiquadCoefficients::low_shelf(90.0, self.bass_boost * 6.5, 0.707, sr);
        let clarity_c = BiquadCoefficients::high_shelf(6_500.0, self.clarity * 5.5, 0.707, sr);
        let sub_trim_c =
            BiquadCoefficients::low_shelf(80.0, -self.footsteps_boost * 4.5, 0.707, sr);
        let foot_mid_c = BiquadCoefficients::peaking(2_200.0, self.footsteps_boost * 5.0, 1.1, sr);
        let foot_hi_c = BiquadCoefficients::peaking(4_800.0, self.footsteps_boost * 4.5, 1.2, sr);
        let lp_c = BiquadCoefficients::low_pass(120.0, 0.707, sr);
        let side_hp_c = BiquadCoefficients::high_pass(140.0, 0.707, sr);

        for i in 0..2 {
            self.bass_shelf[i].set_coefficients(bass_c);
            self.clarity_shelf[i].set_coefficients(clarity_c);
            self.sub_trim_shelf[i].set_coefficients(sub_trim_c);
            self.foot_mid_peak[i].set_coefficients(foot_mid_c);
            self.foot_high_peak[i].set_coefficients(foot_hi_c);
            self.bass_split_lp[i].set_coefficients(lp_c);
            self.side_bass_hp[i].set_coefficients(side_hp_c);
        }
        self.night_att = exp_coeff_ms(8.0, sr);
        self.night_rel = exp_coeff_ms(180.0, sr);
        if !self.enabled {
            self.night_env = 0.0;
            self.night_gain = 1.0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn reset(&mut self) {
        self.night_env = 0.0;
        self.night_gain = 1.0;
        for i in 0..2 {
            self.bass_shelf[i].reset();
            self.clarity_shelf[i].reset();
            self.sub_trim_shelf[i].reset();
            self.foot_mid_peak[i].reset();
            self.foot_high_peak[i].reset();
            self.bass_split_lp[i].reset();
            self.side_bass_hp[i].reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut l = sanitize_sample(l);
        let mut r = sanitize_sample(r);
        if !self.enabled {
            return (l, r);
        }

        // 1. Bass Boost (+ subtle warm odd/even harmonic weight).
        if self.bass_boost > 0.005 {
            l = self.bass_shelf[0].process(l);
            r = self.bass_shelf[1].process(r);
            let sub_l = self.bass_split_lp[0].process(l);
            let sub_r = self.bass_split_lp[1].process(r);
            let sat = self.bass_boost * 0.14;
            l += (sub_l * 1.8).tanh() * sat;
            r += (sub_r * 1.8).tanh() * sat;
        }

        // 2. FPS Footsteps cue boost + explosion rumble control.
        if self.footsteps_boost > 0.005 {
            l = self.foot_high_peak[0]
                .process(self.foot_mid_peak[0].process(self.sub_trim_shelf[0].process(l)));
            r = self.foot_high_peak[1]
                .process(self.foot_mid_peak[1].process(self.sub_trim_shelf[1].process(r)));
        }

        // 3. Clarity & Air high-shelf exciter.
        if self.clarity > 0.005 {
            let dry_l = l;
            let dry_r = r;
            let sl = self.clarity_shelf[0].process(l);
            let sr = self.clarity_shelf[1].process(r);
            let hi_l = sl - dry_l;
            let hi_r = sr - dry_r;
            let sheen = self.clarity * 0.12;
            l = sl + (hi_l * 2.0).tanh() * sheen;
            r = sr + (hi_r * 2.0).tanh() * sheen;
        }

        // 4. Stereo Widener with 4th-order (< 120 Hz) M/S bass mono anchor (zero Mid comb distortion).
        if (self.stereo_width - 1.0).abs() > 0.01 {
            let mid = 0.5 * (l + r);
            let raw_side = 0.5 * (l - r);
            let stage1 = self.side_bass_hp[0].process(raw_side);
            let hi_side = self.side_bass_hp[1].process(stage1);
            let side = hi_side * self.stereo_width;
            l = mid + side;
            r = mid - side;
        }

        // 5. Night / Loudness Mode: gentle upward lift on quiet dialogue + tame sudden blasts.
        if self.loudness_mode > 0.005 {
            let inst = l.abs().max(r.abs());
            let c = if inst > self.night_env {
                self.night_att
            } else {
                self.night_rel
            };
            self.night_env = sanitize_sample(c * self.night_env + (1.0 - c) * inst);

            let target_gain = if self.night_env < 0.001 {
                1.0
            } else if self.night_env < 0.14 {
                // Lift quiet movie whispers up to +6 * loudness_mode dB.
                let lift_ratio = ((0.14 - self.night_env) / 0.14).clamp(0.0, 1.0);
                let boost_db = 6.5 * self.loudness_mode * lift_ratio;
                10.0_f32.powf(boost_db / 20.0)
            } else if self.night_env > 0.35 {
                // Compress loud explosion peaks softly down to ~0.35.
                let ratio = (0.35 / self.night_env).powf(0.55 * self.loudness_mode);
                ratio.clamp(db_to_linear(-14.0), 1.0)
            } else {
                1.0
            };
            let gc = if target_gain < self.night_gain {
                self.night_att
            } else {
                self.night_rel
            };
            self.night_gain =
                sanitize_sample(gc * self.night_gain + (1.0 - gc) * target_gain).clamp(0.2, 2.2);
            l = (l * self.night_gain).clamp(-1.0, 1.0);
            r = (r * self.night_gain).clamp(-1.0, 1.0);
        }

        (
            sanitize_sample(l.clamp(-8.0, 8.0)),
            sanitize_sample(r.clamp(-8.0, 8.0)),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.enabled {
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
    use crate::domain::models::AudioEnhancerPreset;
    use std::f32::consts::TAU;

    fn rms(xs: &[f32]) -> f32 {
        (xs.iter().map(|x| x * x).sum::<f32>() / xs.len().max(1) as f32).sqrt()
    }

    #[test]
    fn bass_boost_clarity_and_footsteps_boost_intended_bands() {
        let sr = 48_000u32;
        let mut bass = AudioEnhancerProcessor::new(sr);
        bass.set_config(&AudioEnhancerPreset::WarmBass.to_config(), sr);
        let mut l: Vec<f32> = (0..4_800)
            .map(|i| 0.25 * (TAU * 75.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r = l.clone();
        let in_rms = rms(&l);
        bass.process_block(&mut l, &mut r);
        assert!(rms(&l[1_200..]) > in_rms * 1.25);

        let mut fps = AudioEnhancerProcessor::new(sr);
        fps.set_config(&AudioEnhancerPreset::FpsFootsteps.to_config(), sr);
        let mut fl: Vec<f32> = (0..4_800)
            .map(|i| 0.2 * (TAU * 2_400.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut fr = fl.clone();
        let fps_in = rms(&fl);
        fps.process_block(&mut fl, &mut fr);
        assert!(rms(&fl[1_200..]) > fps_in * 1.25);
    }

    #[test]
    fn bass_mono_keeps_low_frequencies_centered_under_wide_stereo_and_night_mode_tames_spikes() {
        let sr = 48_000u32;
        let mut widener = AudioEnhancerProcessor::new(sr);
        widener.set_config(
            &AudioEnhancerConfig {
                enabled: true,
                preset: AudioEnhancerPreset::Custom,
                bass_boost: 0.0,
                clarity: 0.0,
                stereo_width: 1.8,
                loudness_mode: 0.0,
                footsteps_boost: 0.0,
            },
            sr,
        );

        // Out-of-phase 60 Hz stereo L/R gets anchored toward mono (L ~= R in bass).
        let mut l: Vec<f32> = (0..4_800)
            .map(|i| 0.3 * (TAU * 60.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r: Vec<f32> = l.iter().map(|x| -*x).collect();
        widener.process_block(&mut l, &mut r);
        let side_rms = rms(&l[2_400..]
            .iter()
            .zip(&r[2_400..])
            .map(|(a, b)| 0.5 * (a - b))
            .collect::<Vec<_>>());
        assert!(
            side_rms < 0.06,
            "60 Hz sub-bass should be mostly mono even with width=1.8, got side_rms={side_rms}"
        );

        let mut night = AudioEnhancerProcessor::new(sr);
        night.set_config(&AudioEnhancerPreset::NightMode.to_config(), sr);
        let mut quiet = vec![0.04f32; 8_000];
        let mut quiet_r = quiet.clone();
        night.process_block(&mut quiet, &mut quiet_r);
        assert!(
            quiet[7_500] > 0.055,
            "night mode should lift quiet dialogue"
        );

        let mut blast = vec![0.95f32; 4_000];
        let mut blast_r = blast.clone();
        night.process_block(&mut blast, &mut blast_r);
        assert!(
            blast[3_500] < 0.85 && blast.iter().all(|x| x.is_finite()),
            "night mode should tame sudden blasts: got {}",
            blast[3_500]
        );
    }
}
