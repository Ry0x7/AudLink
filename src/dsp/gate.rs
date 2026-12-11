//! Stereo-linked envelope noise gate.

use crate::domain::models::{db_to_linear, NoiseGateConfig};

use super::biquad::sanitize_sample;

fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    let samples = (ms / 1000.0 * sample_rate).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Feed-forward stereo-linked noise gate with attack/hold/release gain envelope.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    enabled: bool,
    threshold_linear: f32,
    attack_coeff: f32,
    release_coeff: f32,
    hold_samples: usize,
    envelope: f32,
    gain: f32,
    hold_remaining: usize,
}

impl Default for NoiseGate {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl NoiseGate {
    pub fn new(sample_rate: u32) -> Self {
        let mut g = Self {
            enabled: false,
            threshold_linear: 0.0,
            attack_coeff: 0.0,
            release_coeff: 0.0,
            hold_samples: 0,
            envelope: 0.0,
            gain: 1.0,
            hold_remaining: 0,
        };
        g.set_config(&NoiseGateConfig::default(), sample_rate);
        g
    }

    pub fn set_config(&mut self, cfg: &NoiseGateConfig, sample_rate: u32) {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        } as f32;
        let newly_enabled = cfg.enabled && !self.enabled;
        self.enabled = cfg.enabled;
        self.threshold_linear = db_to_linear(cfg.threshold_db);
        self.attack_coeff = time_coeff(cfg.attack_ms, sr);
        self.release_coeff = time_coeff(cfg.release_ms, sr);
        self.hold_samples = ((cfg.hold_ms.max(0.0) / 1000.0 * sr).round()) as usize;
        if !self.enabled {
            self.gain = 1.0;
        } else if newly_enabled {
            // Newly enabled gate starts shut so quiet signal does not leak through.
            self.gain = 0.0;
            self.hold_remaining = 0;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True while the gate envelope is passing signal (gain > 0.5) and the stage is enabled.
    pub fn is_open(&self) -> bool {
        self.enabled && self.gain > 0.5
    }

    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = if self.enabled { 0.0 } else { 1.0 };
        self.hold_remaining = 0;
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
        // Envelope follower: fast attack toward peaks, slower release decay.
        if peak > self.envelope {
            self.envelope = self.attack_coeff * self.envelope + (1.0 - self.attack_coeff) * peak;
        } else {
            self.envelope = self.release_coeff * self.envelope + (1.0 - self.release_coeff) * peak;
        }
        self.envelope = sanitize_sample(self.envelope);

        if self.envelope >= self.threshold_linear && self.threshold_linear > 0.0 {
            self.hold_remaining = self.hold_samples;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
        }
        let open = self.envelope >= self.threshold_linear && self.threshold_linear > 0.0;
        let target = if open || self.hold_remaining > 0 {
            1.0
        } else {
            0.0
        };
        // Smooth gain trajectory (attack toward open, release toward closed).
        let coeff = if target > self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = coeff * self.gain + (1.0 - coeff) * target;
        self.gain = self.gain.clamp(0.0, 1.0);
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

    fn cfg() -> NoiseGateConfig {
        NoiseGateConfig {
            enabled: true,
            threshold_db: -40.0,
            attack_ms: 1.0,
            hold_ms: 20.0,
            release_ms: 50.0,
        }
    }

    #[test]
    fn attenuates_below_threshold_and_opens_above() {
        let sr = 48_000u32;
        let mut gate = NoiseGate::new(sr);
        gate.set_config(&cfg(), sr);
        gate.reset();
        let mut quiet_l = vec![0.001f32; 4800]; // -60 dB, below -40 dB threshold
        let mut quiet_r = vec![0.001f32; 4800];
        gate.process_block(&mut quiet_l, &mut quiet_r);
        assert!(
            quiet_l.iter().all(|x| x.abs() < 0.0005),
            "quiet must be gated shut"
        );
        assert!(!gate.is_open());

        let mut loud_l = vec![0.5f32; 4800];
        let mut loud_r = vec![0.5f32; 4800];
        gate.process_block(&mut loud_l, &mut loud_r);
        assert!(
            loud_l[4000..].iter().all(|x| x.abs() > 0.45),
            "loud must pass"
        );
        assert!(gate.is_open());
    }

    #[test]
    fn disabled_gate_passes_signal() {
        let mut gate = NoiseGate::default();
        let mut l = vec![0.001f32; 100];
        let mut r = l.clone();
        gate.process_block(&mut l, &mut r);
        assert_eq!(l[0], 0.001);
        assert!(!gate.is_open());
    }
}
