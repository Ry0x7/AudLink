//! Split-band de-esser: a band-pass sidechain at `freq_hz` drives smooth gain reduction
//! applied only to the high band (above a 2nd-order split at `0.7 * freq_hz`).
//! The low band passes untouched, so voiced fundamentals never duck. Zero allocation.

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};
use crate::domain::models::{db_to_linear, linear_to_db, DeEsserConfig};

#[derive(Debug, Clone)]
pub struct DeEsser {
    enabled: bool,
    threshold_db: f32,
    threshold_linear: f32,
    inv_threshold_linear: f32,
    range_db: f32,
    min_gain_linear: f32,
    detector: [Biquad; 2],
    split_lp: [Biquad; 2],
    envelope: f32,
    gain_linear: f32,
    attack: f32,
    release: f32,
}

impl DeEsser {
    pub fn new(sample_rate: u32) -> Self {
        let mut de = Self {
            enabled: false,
            threshold_db: -24.0,
            threshold_linear: db_to_linear(-24.0),
            inv_threshold_linear: 1.0 / db_to_linear(-24.0).max(1e-12),
            range_db: 6.0,
            min_gain_linear: db_to_linear(-6.0),
            detector: [Biquad::new(); 2],
            split_lp: [Biquad::new(); 2],
            envelope: 0.0,
            gain_linear: 1.0,
            attack: 0.0,
            release: 0.0,
        };
        de.set_config(&DeEsserConfig::default(), sample_rate);
        de
    }

    pub fn set_config(&mut self, config: &DeEsserConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        self.enabled = config.enabled;
        self.threshold_db = config.threshold_db;
        self.threshold_linear = db_to_linear(config.threshold_db).max(1e-12);
        self.inv_threshold_linear = 1.0 / self.threshold_linear;
        self.range_db = config.range_db.max(0.0);
        self.min_gain_linear = db_to_linear(-self.range_db);
        let det = BiquadCoefficients::band_pass(config.freq_hz, 2.0, sr);
        let lp = BiquadCoefficients::low_pass(config.freq_hz * 0.7, 0.707, sr);
        for b in &mut self.detector {
            b.set_coefficients(det);
        }
        for b in &mut self.split_lp {
            b.set_coefficients(lp);
        }
        // ~1 ms attack, ~60 ms release one-pole smoothing.
        self.attack = (-1.0 / (0.001 * sr)).exp();
        self.release = (-1.0 / (0.060 * sr)).exp();
        if !self.enabled {
            self.gain_linear = 1.0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Current attenuation of the sibilant band (dB, <= 0).
    pub fn gain_reduction_db(&self) -> f32 {
        if !self.enabled || self.gain_linear >= 1.0 - 1e-6 {
            0.0
        } else {
            linear_to_db(self.gain_linear).min(0.0)
        }
    }

    pub fn reset(&mut self) {
        for b in self.detector.iter_mut().chain(self.split_lp.iter_mut()) {
            b.reset();
        }
        self.envelope = 0.0;
        self.gain_linear = 1.0;
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        if !self.enabled {
            return (l, r);
        }
        let sl = sanitize_sample(self.detector[0].process(l)).abs();
        let sr = sanitize_sample(self.detector[1].process(r)).abs();
        let side = sl.max(sr);
        let coef = if side > self.envelope {
            self.attack
        } else {
            self.release
        };
        self.envelope = sanitize_sample(coef * self.envelope + (1.0 - coef) * side);

        // 4:1 above threshold (slope 0.75), capped at `range_db`, with smooth gain transition.
        let g = if self.envelope > self.threshold_linear && self.range_db > 0.0 {
            (self.envelope * self.inv_threshold_linear)
                .powf(-0.75)
                .max(self.min_gain_linear)
        } else {
            1.0
        };
        let gain_coef = if g < self.gain_linear {
            self.attack
        } else {
            self.release
        };
        self.gain_linear = sanitize_sample(gain_coef * self.gain_linear + (1.0 - gain_coef) * g)
            .clamp(self.min_gain_linear, 1.0);

        let low_l = sanitize_sample(self.split_lp[0].process(l));
        let low_r = sanitize_sample(self.split_lp[1].process(r));
        (
            sanitize_sample(low_l + (l - low_l) * self.gain_linear),
            sanitize_sample(low_r + (r - low_r) * self.gain_linear),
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
