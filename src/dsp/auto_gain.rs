//! Zero-allocation speech-aware microphone Auto-Gain (AGC) leveller.
//!
//! Uses a lightweight K-weighting pre-emphasis (1-pole ~100 Hz rumble cut + ~3 dB high-shelf
//! tilt above 1.5 kHz) on the sidechain detector, holds gain steady whenever input stays below
//! `noise_floor_db` so room/fan noise never swells during pauses, and smoothly slews gain inside
//! `[-max_cut_db, +max_boost_db]`.

use crate::domain::models::{db_to_linear, linear_to_db, AutoGainConfig};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

fn exp_coeff_ms(ms: f32, sample_rate: f32) -> f32 {
    let samples = (ms.max(1.0) / 1000.0 * sample_rate.max(1.0)).max(1.0);
    (-1.0_f32 / samples).exp()
}

/// Real-time automatic loudness controller for microphone/speech channels.
#[derive(Debug, Clone)]
pub struct AutoGainProcessor {
    enabled: bool,
    target_db: f32,
    max_boost_db: f32,
    max_cut_db: f32,
    noise_floor_db: f32,
    attack_coeff: f32,
    release_coeff: f32,
    rms_coeff: f32,
    k_hpf_l: Biquad,
    k_hpf_r: Biquad,
    k_shelf_l: Biquad,
    k_shelf_r: Biquad,
    env_sq: f32,
    fast_env_sq: f32,
    fast_coeff: f32,
    gain_db: f32,
    gain_linear: f32,
}

impl Default for AutoGainProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl AutoGainProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let mut agc = Self {
            enabled: false,
            target_db: -18.0,
            max_boost_db: 18.0,
            max_cut_db: 12.0,
            noise_floor_db: -52.0,
            attack_coeff: 0.99,
            release_coeff: 0.999,
            rms_coeff: 0.999,
            k_hpf_l: Biquad::new(),
            k_hpf_r: Biquad::new(),
            k_shelf_l: Biquad::new(),
            k_shelf_r: Biquad::new(),
            env_sq: 0.0,
            fast_env_sq: 0.0,
            fast_coeff: 0.99,
            gain_db: 0.0,
            gain_linear: 1.0,
        };
        agc.set_config(&AutoGainConfig::default(), sample_rate);
        agc
    }

    pub fn set_config(&mut self, cfg: &AutoGainConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let was_enabled = self.enabled;
        self.enabled = cfg.enabled;
        self.target_db = cfg.target_lufs.clamp(-30.0, -6.0);
        self.max_boost_db = cfg.max_boost_db.clamp(0.0, 30.0);
        self.max_cut_db = cfg.max_cut_db.clamp(0.0, 24.0);
        self.noise_floor_db = cfg.noise_floor_db.clamp(-80.0, -25.0);

        // Higher `speed` tracks phrases faster; slower `speed` acts like a broadcast leveller.
        let sp = if cfg.speed.is_finite() {
            cfg.speed.clamp(0.0, 1.0)
        } else {
            0.5
        };
        let rms_window_ms = 140.0 - sp * 90.0; // 140 ms .. 50 ms
        let cut_ms = 70.0 - sp * 50.0; // 70 ms .. 20 ms
        let boost_ms = 420.0 - sp * 300.0; // 420 ms .. 120 ms
        self.rms_coeff = exp_coeff_ms(rms_window_ms, sr);
        self.fast_coeff = exp_coeff_ms(12.0, sr);
        self.attack_coeff = exp_coeff_ms(cut_ms, sr);
        self.release_coeff = exp_coeff_ms(boost_ms, sr);

        let hpf = BiquadCoefficients::high_pass(100.0, 0.707, sr);
        let shelf = BiquadCoefficients::high_shelf(1_500.0, 3.0, 0.707, sr);
        self.k_hpf_l.set_coefficients(hpf);
        self.k_hpf_r.set_coefficients(hpf);
        self.k_shelf_l.set_coefficients(shelf);
        self.k_shelf_r.set_coefficients(shelf);

        if !self.enabled {
            self.gain_db = 0.0;
            self.gain_linear = 1.0;
        } else if !was_enabled {
            self.env_sq = 0.0;
            self.fast_env_sq = 0.0;
            self.gain_db = 0.0;
            self.gain_linear = 1.0;
        } else {
            self.gain_db = self.gain_db.clamp(-self.max_cut_db, self.max_boost_db);
            self.gain_linear = db_to_linear(self.gain_db);
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn current_gain_db(&self) -> f32 {
        if self.enabled {
            self.gain_db
        } else {
            0.0
        }
    }

    pub fn reset(&mut self) {
        self.env_sq = 0.0;
        self.fast_env_sq = 0.0;
        self.gain_db = 0.0;
        self.gain_linear = 1.0;
        self.k_hpf_l.reset();
        self.k_hpf_r.reset();
        self.k_shelf_l.reset();
        self.k_shelf_r.reset();
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        if !self.enabled {
            self.gain_db = 0.0;
            self.gain_linear = 1.0;
            return (l, r);
        }

        let wl = self.k_shelf_l.process(self.k_hpf_l.process(l));
        let wr = self.k_shelf_r.process(self.k_hpf_r.process(r));
        let inst_sq = 0.5 * (wl * wl + wr * wr);
        self.env_sq =
            sanitize_sample(self.rms_coeff * self.env_sq + (1.0 - self.rms_coeff) * inst_sq);
        self.fast_env_sq =
            sanitize_sample(self.fast_coeff * self.fast_env_sq + (1.0 - self.fast_coeff) * inst_sq);
        let rms_lin = self.env_sq.max(0.0).sqrt();
        let rms_db = linear_to_db(rms_lin);
        let fast_db = linear_to_db(self.fast_env_sq.max(0.0).sqrt());

        // Freeze immediately when speech stops (fast detector < noise floor) so trailing RMS decay
        // between words never gets mistaken for quiet speech and pumped louder.
        if fast_db >= self.noise_floor_db && rms_db >= self.noise_floor_db {
            let desired_db = (self.target_db - rms_db).clamp(-self.max_cut_db, self.max_boost_db);
            let coef = if desired_db < self.gain_db {
                self.attack_coeff
            } else {
                self.release_coeff
            };
            self.gain_db = (coef * self.gain_db + (1.0 - coef) * desired_db)
                .clamp(-self.max_cut_db, self.max_boost_db);
            self.gain_linear = if self.gain_db <= 0.0 {
                db_to_linear(self.gain_db)
            } else {
                10.0_f32.powf(self.gain_db / 20.0)
            };
        }

        (
            sanitize_sample((l * self.gain_linear).clamp(-8.0, 8.0)),
            sanitize_sample((r * self.gain_linear).clamp(-8.0, 8.0)),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.enabled {
            self.gain_db = 0.0;
            self.gain_linear = 1.0;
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
    use std::f32::consts::TAU;

    fn rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|x| x * x).sum();
        (sum / samples.len().max(1) as f32).sqrt()
    }

    #[test]
    fn boosts_quiet_speech_cuts_loud_speech_and_freezes_below_noise_floor() {
        let sr = 48_000u32;
        let mut agc = AutoGainProcessor::new(sr);
        agc.set_config(
            &AutoGainConfig {
                enabled: true,
                target_lufs: -18.0,
                max_boost_db: 18.0,
                max_cut_db: 12.0,
                noise_floor_db: -52.0,
                speed: 0.75,
            },
            sr,
        );

        // 1. Quiet 400 Hz speech (~ -32 dBFS) gets lifted toward -18 LUFS.
        let mut l: Vec<f32> = (0..48_000)
            .map(|i| 0.035 * (TAU * 400.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut r = l.clone();
        agc.process_block(&mut l, &mut r);
        assert!(
            agc.current_gain_db() > 6.0,
            "expected positive AGC boost on quiet voice, got {} dB",
            agc.current_gain_db()
        );
        assert!(rms(&l[36_000..]) > 0.08);

        // 2. Sudden background fan hiss below -52 dB freezes the current gain (zero pumping).
        let gain_before_pause = agc.current_gain_db();
        let mut floor_l = vec![0.0005f32; 24_000];
        let mut floor_r = floor_l.clone();
        agc.process_block(&mut floor_l, &mut floor_r);
        assert!(
            (agc.current_gain_db() - gain_before_pause).abs() < 0.5,
            "AGC must freeze during room noise pauses: before={gain_before_pause}, after={}",
            agc.current_gain_db()
        );

        // 3. Loud shouting (~ -6 dBFS) cuts cleanly downward within max_cut_db.
        let mut loud_l: Vec<f32> = (0..48_000)
            .map(|i| 0.7 * (TAU * 400.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut loud_r = loud_l.clone();
        agc.process_block(&mut loud_l, &mut loud_r);
        assert!(
            agc.current_gain_db() < -3.0 && agc.current_gain_db() >= -12.01,
            "expected controlled negative cut, got {} dB",
            agc.current_gain_db()
        );
    }
}
