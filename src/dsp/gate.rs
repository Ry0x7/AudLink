//! Stereo-linked envelope noise gate with hysteresis, sidechain HPF, and configurable range.

use crate::domain::models::{db_to_linear, NoiseGateConfig, MIN_GAIN_DB};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

fn time_coeff(ms: f32, sample_rate: f32) -> f32 {
    let ms = if ms.is_finite() { ms.max(0.0) } else { 0.0 };
    let samples = (ms / 1000.0 * sample_rate).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Feed-forward stereo-linked noise gate with sidechain HPF, Schmitt hysteresis, hold, and range.
#[derive(Debug, Clone)]
pub struct NoiseGate {
    enabled: bool,
    threshold_linear: f32,
    close_threshold_linear: f32,
    floor_gain: f32,
    sidechain_hpf: bool,
    hpf: [Biquad; 2],
    attack_coeff: f32,
    release_coeff: f32,
    hold_samples: usize,
    envelope: f32,
    gain: f32,
    hold_remaining: usize,
    gate_triggered: bool,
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
            close_threshold_linear: 0.0,
            floor_gain: 0.0,
            sidechain_hpf: true,
            hpf: [Biquad::new(); 2],
            attack_coeff: 0.0,
            release_coeff: 0.0,
            hold_samples: 0,
            envelope: 0.0,
            gain: 1.0,
            hold_remaining: 0,
            gate_triggered: false,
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
        let thr_db = if cfg.threshold_db.is_finite() {
            cfg.threshold_db.clamp(MIN_GAIN_DB, 0.0)
        } else {
            -45.0
        };
        let hyst_db = if cfg.hysteresis_db.is_finite() {
            cfg.hysteresis_db.clamp(0.0, 18.0)
        } else {
            4.0
        };
        let range_db = if cfg.range_db.is_finite() {
            cfg.range_db.clamp(-80.0, 0.0)
        } else {
            -60.0
        };
        self.threshold_linear = db_to_linear(thr_db);
        self.close_threshold_linear = db_to_linear((thr_db - hyst_db).clamp(MIN_GAIN_DB, 0.0));
        self.floor_gain = if range_db <= -78.0 {
            0.0
        } else {
            db_to_linear(range_db)
        };
        self.sidechain_hpf = cfg.sidechain_hpf;
        let hpf_coeff = BiquadCoefficients::high_pass(120.0, 0.707, sr);
        for b in &mut self.hpf {
            b.set_coefficients(hpf_coeff);
        }
        self.attack_coeff = time_coeff(cfg.attack_ms, sr);
        self.release_coeff = time_coeff(cfg.release_ms, sr);
        self.hold_samples = ((cfg.hold_ms.max(0.0) / 1000.0 * sr).round()) as usize;
        if !self.enabled {
            self.gain = 1.0;
            self.gate_triggered = false;
        } else if newly_enabled {
            // Newly enabled gate starts at floor so quiet room noise does not leak through.
            self.gain = self.floor_gain;
            self.hold_remaining = 0;
            self.gate_triggered = false;
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    /// True while the gate envelope is passing signal and the stage is enabled.
    pub fn is_open(&self) -> bool {
        let mid = 0.5 * (1.0 + self.floor_gain);
        self.enabled && self.gain > mid
    }

    pub fn current_gain(&self) -> f32 {
        self.gain
    }

    pub fn floor_gain(&self) -> f32 {
        self.floor_gain
    }

    pub fn reset(&mut self) {
        self.envelope = 0.0;
        self.gain = if self.enabled { self.floor_gain } else { 1.0 };
        self.hold_remaining = 0;
        self.gate_triggered = false;
        for b in &mut self.hpf {
            b.reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        if !self.enabled {
            self.gain = 1.0;
            return (l, r);
        }
        let peak = if self.sidechain_hpf {
            let dl = self.hpf[0].process(l).abs();
            let dr = self.hpf[1].process(r).abs();
            dl.max(dr)
        } else {
            l.abs().max(r.abs())
        };
        // Envelope follower: fast attack toward peaks, slower release decay.
        if peak > self.envelope {
            self.envelope = self.attack_coeff * self.envelope + (1.0 - self.attack_coeff) * peak;
        } else {
            self.envelope = self.release_coeff * self.envelope + (1.0 - self.release_coeff) * peak;
        }
        self.envelope = sanitize_sample(self.envelope);

        if !self.gate_triggered {
            if self.envelope >= self.threshold_linear && self.threshold_linear > 0.0 {
                self.gate_triggered = true;
                self.hold_remaining = self.hold_samples;
            }
        } else if self.envelope >= self.close_threshold_linear && self.close_threshold_linear > 0.0
        {
            self.hold_remaining = self.hold_samples;
        } else if self.hold_remaining > 0 {
            self.hold_remaining -= 1;
        } else {
            self.gate_triggered = false;
        }
        let target = if self.gate_triggered {
            1.0
        } else {
            self.floor_gain
        };
        // Smooth gain trajectory (attack toward open, release toward floor).
        let coeff = if target > self.gain {
            self.attack_coeff
        } else {
            self.release_coeff
        };
        self.gain = (coeff * self.gain + (1.0 - coeff) * target).clamp(self.floor_gain, 1.0);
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
            hysteresis_db: 4.0,
            range_db: -60.0,
            sidechain_hpf: true,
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

    #[test]
    fn sidechain_hpf_rejects_desk_rumble_and_hysteresis_holds_above_close_threshold() {
        use std::f32::consts::TAU;

        let sr = 48_000u32;
        let mut gate = NoiseGate::new(sr);
        gate.set_config(
            &NoiseGateConfig {
                enabled: true,
                threshold_db: -26.0,
                hysteresis_db: 6.0,
                range_db: -18.0,
                sidechain_hpf: true,
                attack_ms: 1.0,
                hold_ms: 5.0,
                release_ms: 25.0,
            },
            sr,
        );

        // Strong 35 Hz AC/desk rumble (~ -22 dB, above -26 dB!) stays attenuated because sidechain HPF cuts <120 Hz.
        let mut rumble_l: Vec<f32> = (0..4_800)
            .map(|i| 0.08 * (TAU * 35.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut rumble_r = rumble_l.clone();
        gate.process_block(&mut rumble_l, &mut rumble_r);
        assert!(!gate.is_open(), "sidechain HPF should ignore 35 Hz rumble");

        // Speech opens gate cleanly; dropping halfway into hysteresis band keeps it open!
        let mut voice_l: Vec<f32> = (0..2_400)
            .map(|i| 0.1 * (TAU * 600.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut voice_r = voice_l.clone();
        gate.process_block(&mut voice_l, &mut voice_r);
        assert!(gate.is_open());

        // -29 dB lies between threshold (-26 dB) and close threshold (-32 dB): gate stays open!
        let mut mid_tail_l: Vec<f32> = (0..2_400)
            .map(|i| 0.036 * (TAU * 600.0 * i as f32 / sr as f32).sin())
            .collect();
        let mut mid_tail_r = mid_tail_l.clone();
        gate.process_block(&mut mid_tail_l, &mut mid_tail_r);
        assert!(gate.is_open(), "hysteresis band should prevent chatter");
    }
}
