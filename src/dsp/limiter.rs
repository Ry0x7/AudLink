//! Brickwall peak limiter: instant attack clamping to ceiling, smooth release recovery.

use crate::domain::models::{db_to_linear, LimiterConfig};

use super::biquad::sanitize_sample;

fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    let ms = if ms.is_finite() { ms.max(0.1) } else { 50.0 };
    let samples = (ms / 1000.0 * sample_rate).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Stereo-linked brickwall limiter. Output peaks never exceed `ceiling_db`.
#[derive(Debug, Clone)]
pub struct Limiter {
    enabled: bool,
    ceiling_linear: f32,
    release_coeff: f32,
    gain: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl Limiter {
    pub fn new(sample_rate: u32) -> Self {
        let mut l = Self {
            enabled: false,
            ceiling_linear: 1.0,
            release_coeff: 0.0,
            gain: 1.0,
        };
        l.set_config(&LimiterConfig::default(), sample_rate);
        l
    }

    pub fn set_config(&mut self, cfg: &LimiterConfig, sample_rate: u32) {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        } as f32;
        self.enabled = cfg.enabled;
        let ceiling = db_to_linear(cfg.ceiling_db);
        self.ceiling_linear = if ceiling > 0.0 { ceiling } else { 1.0 };
        self.release_coeff = time_coeff(cfg.release_ms, sr);
        if !self.enabled {
            self.gain = 1.0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub fn ceiling_linear(&self) -> f32 {
        self.ceiling_linear
    }

    pub fn reset(&mut self) {
        self.gain = 1.0;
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
        if peak > self.ceiling_linear && peak > 0.0 {
            // Instant attack: scale so this very sample lands exactly on the ceiling.
            self.gain = (self.ceiling_linear / peak).min(self.gain);
        } else {
            // Smooth release back toward unity.
            self.gain = self.release_coeff * self.gain + (1.0 - self.release_coeff) * 1.0;
            if self.gain > 1.0 {
                self.gain = 1.0;
            }
        }
        self.gain = sanitize_sample(self.gain).clamp(0.0, 1.0);
        (
            sanitize_sample(l * self.gain),
            sanitize_sample(r * self.gain),
        )
    }

    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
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

    #[test]
    fn strictly_clamps_peaks_to_ceiling() {
        let mut lim = Limiter::new(48_000);
        lim.set_config(
            &LimiterConfig {
                enabled: true,
                ceiling_db: -1.0,
                release_ms: 50.0,
            },
            48_000,
        );
        lim.reset();
        let ceiling = db_to_linear(-1.0);
        let mut l: Vec<f32> = (0..4800)
            .map(|i| if i % 2 == 0 { 2.0 } else { -1.7 })
            .collect();
        let mut r = l.clone();
        lim.process_block(&mut l, &mut r);
        let peak = l.iter().chain(&r).map(|x| x.abs()).fold(0.0f32, f32::max);
        assert!(peak <= ceiling + 1e-6, "peak {peak} > ceiling {ceiling}");
        assert!(
            peak > ceiling * 0.98,
            "limiter should pass signal up to ceiling"
        );
    }

    #[test]
    fn disabled_limiter_passes() {
        let mut lim = Limiter::default();
        let (l, _) = lim.process_sample(2.0, -2.0);
        assert_eq!(l, 2.0);
    }
}
