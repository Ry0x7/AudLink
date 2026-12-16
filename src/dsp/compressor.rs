//! Feed-forward stereo-linked compressor with makeup gain and GR telemetry.

use crate::domain::models::{db_to_linear, CompressorConfig};

use super::biquad::sanitize_sample;

fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    let ms = if ms.is_finite() { ms.max(0.1) } else { 0.1 };
    let samples = (ms / 1000.0 * sample_rate).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Peak-detecting feed-forward compressor (stereo-linked detector).
#[derive(Debug, Clone)]
pub struct Compressor {
    enabled: bool,
    threshold_db: f32,
    threshold_linear: f32,
    inv_threshold_linear: f32,
    ratio: f32,
    slope: f32,
    makeup_linear: f32,
    makeup_db: f32,
    min_gr_linear: f32,
    knee_db: f32,
    knee_start_linear: f32,
    attack_coeff: f32,
    release_coeff: f32,
    gain: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl Compressor {
    pub fn new(sample_rate: u32) -> Self {
        let mut c = Self {
            enabled: false,
            threshold_db: -18.0,
            threshold_linear: db_to_linear(-18.0),
            inv_threshold_linear: 1.0 / db_to_linear(-18.0).max(1e-12),
            ratio: 3.0,
            slope: 1.0 - 1.0 / 3.0,
            makeup_linear: 1.0,
            makeup_db: 0.0,
            min_gr_linear: db_to_linear(-96.0),
            knee_db: 6.0,
            knee_start_linear: db_to_linear(-21.0),
            attack_coeff: 0.0,
            release_coeff: 0.0,
            gain: 1.0,
        };
        c.set_config(&CompressorConfig::default(), sample_rate);
        c
    }

    pub fn set_config(&mut self, cfg: &CompressorConfig, sample_rate: u32) {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        } as f32;
        self.enabled = cfg.enabled;
        self.threshold_db = if cfg.threshold_db.is_finite() {
            cfg.threshold_db
        } else {
            -18.0
        };
        self.threshold_linear = db_to_linear(self.threshold_db).max(1e-12);
        self.inv_threshold_linear = 1.0 / self.threshold_linear;
        self.ratio = if cfg.ratio.is_finite() && cfg.ratio >= 1.0 {
            cfg.ratio
        } else {
            1.0
        };
        self.slope = 1.0 - 1.0 / self.ratio;
        self.knee_db = if cfg.knee_db.is_finite() {
            cfg.knee_db.clamp(0.0, 24.0)
        } else {
            6.0
        };
        self.knee_start_linear = db_to_linear(self.threshold_db - self.knee_db * 0.5).max(1e-12);
        self.makeup_linear = db_to_linear(cfg.makeup_gain_db.max(0.0));
        if self.makeup_linear == 0.0 {
            self.makeup_linear = 1.0;
        }
        self.makeup_db = 20.0 * self.makeup_linear.log10();
        self.min_gr_linear = db_to_linear(-96.0);
        self.attack_coeff = time_coeff(cfg.attack_ms, sr);
        self.release_coeff = time_coeff(cfg.release_ms, sr);
        if !self.enabled {
            self.gain = 1.0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// Current smoothed gain reduction in dB (<= 0 while compressing, 0 when idle/disabled).
    pub fn gain_reduction_db(&self) -> f32 {
        if !self.enabled {
            return 0.0;
        }
        let gain_db = if self.gain > 1e-12 {
            20.0 * self.gain.log10()
        } else {
            -96.0
        };
        sanitize_sample(gain_db - self.makeup_db).min(0.0)
    }

    pub fn reset(&mut self) {
        self.gain = self.makeup_linear;
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        if !self.enabled {
            self.gain = 1.0;
            return (l, r);
        }
        let peak = l.abs().max(r.abs());
        let target_gain = if self.slope <= 0.0 {
            self.makeup_linear
        } else if self.knee_db <= 0.1 {
            if peak > self.threshold_linear {
                let gr_lin = (peak * self.inv_threshold_linear)
                    .powf(-self.slope)
                    .max(self.min_gr_linear);
                gr_lin * self.makeup_linear
            } else {
                self.makeup_linear
            }
        } else if peak > self.knee_start_linear {
            let peak_db = 20.0 * peak.log10();
            let half_knee = 0.5 * self.knee_db;
            let over = peak_db - self.threshold_db;
            let gr_db = if over > half_knee {
                -self.slope * over
            } else {
                let x = over + half_knee;
                -self.slope * (x * x) / (2.0 * self.knee_db)
            };
            db_to_linear(gr_db.max(-96.0)).max(self.min_gr_linear) * self.makeup_linear
        } else {
            self.makeup_linear
        };
        // Attack when gain must fall, release when it recovers.
        let coeff = if target_gain < self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = sanitize_sample(coeff * self.gain + (1.0 - coeff) * target_gain);
        (
            sanitize_sample(l * self.gain),
            sanitize_sample(r * self.gain),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.enabled {
            self.gain = 1.0;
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

    fn cfg(ratio: f32) -> CompressorConfig {
        CompressorConfig {
            enabled: true,
            threshold_db: -20.0,
            ratio,
            attack_ms: 1.0,
            release_ms: 50.0,
            makeup_gain_db: 0.0,
            knee_db: 0.0,
        }
    }

    #[test]
    fn gain_reduction_matches_ratio_math() {
        // Constant 0.5 peak = -6.02 dB; excess over -20 dB = 13.98 dB.
        // ratio 4 => GR = -13.98 * (1 - 1/4) = -10.49 dB steady state.
        let mut comp = Compressor::new(48_000);
        comp.set_config(&cfg(4.0), 48_000);
        comp.reset();
        let mut l = vec![0.5f32; 48_000];
        let mut r = vec![0.5f32; 48_000];
        comp.process_block(&mut l, &mut r);
        let gr = comp.gain_reduction_db();
        assert!((gr - (-10.49)).abs() < 0.6, "gr={gr}");
        let expected_out = 0.5 * 10.0_f32.powf(-10.49 / 20.0);
        assert!((l[47_000] - expected_out).abs() < 0.02, "out={}", l[47_000]);
    }

    #[test]
    fn below_threshold_passes_and_makeup_works() {
        let mut comp = Compressor::new(48_000);
        let mut c = cfg(4.0);
        c.makeup_gain_db = 6.0;
        comp.set_config(&c, 48_000);
        comp.reset();
        let mut l = vec![0.01f32; 4800]; // -40 dB, below threshold
        let mut r = vec![0.01f32; 4800];
        comp.process_block(&mut l, &mut r);
        assert!(comp.gain_reduction_db().abs() < 0.01);
        assert!(l[4799] > 0.019, "makeup +6 dB expected, got {}", l[4799]);
    }

    #[test]
    fn ratio_one_is_transparent() {
        let mut comp = Compressor::new(48_000);
        comp.set_config(&cfg(1.0), 48_000);
        comp.reset();
        let mut l = vec![0.9f32; 4800];
        let mut r = l.clone();
        comp.process_block(&mut l, &mut r);
        assert!(comp.gain_reduction_db().abs() < 0.05);
        assert!(l[4799] > 0.85);
    }

    #[test]
    fn soft_knee_compresses_smoothly_before_threshold() {
        let sr = 48_000u32;
        let mut hard = Compressor::new(sr);
        hard.set_config(&cfg(4.0), sr);
        let mut soft = Compressor::new(sr);
        soft.set_config(
            &CompressorConfig {
                knee_db: 12.0,
                ..cfg(4.0)
            },
            sr,
        );

        let level = db_to_linear(-22.0);
        let mut hl = vec![level; 1_000];
        let mut hr = hl.clone();
        let mut sl = hl.clone();
        let mut sr_buf = hr.clone();
        hard.process_block(&mut hl, &mut hr);
        soft.process_block(&mut sl, &mut sr_buf);
        assert!(hard.gain_reduction_db() > -0.05);
        assert!(
            soft.gain_reduction_db() < -0.25,
            "soft knee should compress smoothly inside knee region, got {} dB",
            soft.gain_reduction_db()
        );
    }
}
