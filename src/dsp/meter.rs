//! Stereo studio ballistic peak/RMS metering with IEC/PPM attack-release and peak-hold cap.

use crate::domain::models::{linear_to_db, MeterReading, MIN_GAIN_DB};

use super::biquad::sanitize_sample;

/// Fast IEC/PPM attack time constant (~5 ms).
const ATTACK_TAU_SEC: f32 = 0.005;
/// Smooth studio exponential release time constant (~235 ms half-life / ~25 dB/sec).
const RELEASE_TAU_SEC: f32 = 0.340;
/// Peak-hold cap dwell time before smooth falloff (~900 ms).
const PEAK_HOLD_SEC: f32 = 0.900;
/// Peak-hold cap falloff rate after hold expires (~20 dB/sec).
const PEAK_HOLD_FALL_DB_PER_SEC: f32 = 20.0;
/// Linear threshold below -100 dBFS snapped to exact 0.0 to prevent silent tail drift.
const SILENCE_SNAP_LINEAR: f32 = 1e-5;

#[inline]
fn smooth_ballistic(current: f32, target: f32, dt: f32) -> f32 {
    let tau = if target >= current {
        ATTACK_TAU_SEC
    } else {
        RELEASE_TAU_SEC
    };
    let alpha = 1.0 - (-dt / tau).exp();
    let next = current + alpha * (target - current);
    if next < SILENCE_SNAP_LINEAR {
        0.0
    } else {
        next
    }
}

#[inline]
fn update_peak_hold(
    hold_db: &mut f32,
    hold_timer: &mut f32,
    raw_peak_db: f32,
    body_peak_db: f32,
    dt: f32,
) {
    if raw_peak_db >= *hold_db && raw_peak_db > MIN_GAIN_DB {
        *hold_db = raw_peak_db;
        *hold_timer = PEAK_HOLD_SEC;
    } else if *hold_timer > 0.0 {
        *hold_timer = (*hold_timer - dt).max(0.0);
    } else {
        *hold_db = (*hold_db - PEAK_HOLD_FALL_DB_PER_SEC * dt)
            .max(body_peak_db)
            .max(MIN_GAIN_DB);
    }
}

/// Accumulates stereo peak/RMS per block and applies smooth studio IEC/PPM ballistics
/// plus a 900 ms peak-hold cap across blocks. Zero allocation.
#[derive(Debug, Clone, Copy)]
pub struct StereoMeter {
    sample_rate: f32,
    block_peak_l: f32,
    block_peak_r: f32,
    square_sum_l: f64,
    square_sum_r: f64,
    count: usize,
    committed: bool,

    // Persistent ballistic state across blocks (cleared only by `reset`).
    body_rms_l: f32,
    body_rms_r: f32,
    body_peak_l: f32,
    body_peak_r: f32,
    peak_hold_l_db: f32,
    peak_hold_r_db: f32,
    peak_hold_timer_l: f32,
    peak_hold_timer_r: f32,

    gate_open: bool,
    gain_reduction_db: f32,
}

impl Default for StereoMeter {
    fn default() -> Self {
        Self::new()
    }
}

impl StereoMeter {
    pub const fn new() -> Self {
        Self::with_sample_rate_const(48_000)
    }

    const fn with_sample_rate_const(sample_rate: u32) -> Self {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        };
        Self {
            sample_rate: sr as f32,
            block_peak_l: 0.0,
            block_peak_r: 0.0,
            square_sum_l: 0.0,
            square_sum_r: 0.0,
            count: 0,
            committed: true,
            body_rms_l: 0.0,
            body_rms_r: 0.0,
            body_peak_l: 0.0,
            body_peak_r: 0.0,
            peak_hold_l_db: MIN_GAIN_DB,
            peak_hold_r_db: MIN_GAIN_DB,
            peak_hold_timer_l: 0.0,
            peak_hold_timer_r: 0.0,
            gate_open: false,
            gain_reduction_db: 0.0,
        }
    }

    pub fn with_sample_rate(sample_rate: u32) -> Self {
        Self::with_sample_rate_const(sample_rate)
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        if sample_rate > 0 {
            self.sample_rate = sample_rate as f32;
        }
    }

    /// Full reset: wipes both per-block accumulators and persistent ballistic/peak-hold state.
    pub fn reset(&mut self) {
        let sr = self.sample_rate as u32;
        *self = Self::with_sample_rate_const(sr);
    }

    /// Starts a new audio block while preserving ballistic envelopes and peak-hold state.
    #[inline]
    pub fn begin_block(&mut self) {
        self.block_peak_l = 0.0;
        self.block_peak_r = 0.0;
        self.square_sum_l = 0.0;
        self.square_sum_r = 0.0;
        self.count = 0;
        self.committed = false;
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) {
        let l = sanitize_sample(l);
        let r = sanitize_sample(r);
        self.block_peak_l = self.block_peak_l.max(l.abs());
        self.block_peak_r = self.block_peak_r.max(r.abs());
        self.square_sum_l += f64::from(l * l);
        self.square_sum_r += f64::from(r * r);
        self.count += 1;
        self.committed = false;
    }

    /// Commits accumulated block samples into the ballistic envelope & peak-hold cap.
    #[inline]
    pub fn finish_block(&mut self) {
        if self.committed || self.count == 0 {
            self.committed = true;
            return;
        }
        let dt = (self.count as f32 / self.sample_rate.max(1.0)).max(1e-6);
        let raw_rms_l = (self.square_sum_l / self.count as f64).sqrt() as f32;
        let raw_rms_r = (self.square_sum_r / self.count as f64).sqrt() as f32;

        self.body_rms_l = smooth_ballistic(self.body_rms_l, raw_rms_l, dt);
        self.body_rms_r = smooth_ballistic(self.body_rms_r, raw_rms_r, dt);
        self.body_peak_l = smooth_ballistic(self.body_peak_l, self.block_peak_l, dt);
        self.body_peak_r = smooth_ballistic(self.body_peak_r, self.block_peak_r, dt);

        update_peak_hold(
            &mut self.peak_hold_l_db,
            &mut self.peak_hold_timer_l,
            linear_to_db(self.block_peak_l),
            linear_to_db(self.body_peak_l),
            dt,
        );
        update_peak_hold(
            &mut self.peak_hold_r_db,
            &mut self.peak_hold_timer_r,
            linear_to_db(self.block_peak_r),
            linear_to_db(self.body_peak_r),
            dt,
        );
        self.committed = true;
    }

    #[inline]
    pub fn process_block(&mut self, left: &[f32], right: &[f32]) {
        self.begin_block();
        for i in 0..left.len().min(right.len()) {
            self.process_sample(left[i], right[i]);
        }
        self.finish_block();
    }

    /// True once both RMS/peak ballistics and peak-hold caps have settled at the `-96.0` dBFS floor
    /// (allowing `< -120 dBFS` IIR quantization dust on the latest block).
    #[inline]
    pub fn is_settled_floor(&self) -> bool {
        self.committed
            && self.body_rms_l == 0.0
            && self.body_rms_r == 0.0
            && self.body_peak_l == 0.0
            && self.body_peak_r == 0.0
            && self.peak_hold_l_db <= MIN_GAIN_DB
            && self.peak_hold_r_db <= MIN_GAIN_DB
            && self.block_peak_l < 1e-6
            && self.block_peak_r < 1e-6
    }

    /// O(1) fast-path for a known-silent block of `frames` samples (decays ballistics without `sqrt`).
    #[inline]
    pub fn process_silence(&mut self, frames: usize) {
        if frames == 0 || self.is_settled_floor() {
            return;
        }
        self.begin_block();
        let dt = (frames as f32 / self.sample_rate.max(1.0)).max(1e-6);
        self.body_rms_l = smooth_ballistic(self.body_rms_l, 0.0, dt);
        self.body_rms_r = smooth_ballistic(self.body_rms_r, 0.0, dt);
        self.body_peak_l = smooth_ballistic(self.body_peak_l, 0.0, dt);
        self.body_peak_r = smooth_ballistic(self.body_peak_r, 0.0, dt);
        update_peak_hold(
            &mut self.peak_hold_l_db,
            &mut self.peak_hold_timer_l,
            MIN_GAIN_DB,
            linear_to_db(self.body_peak_l),
            dt,
        );
        update_peak_hold(
            &mut self.peak_hold_r_db,
            &mut self.peak_hold_timer_r,
            MIN_GAIN_DB,
            linear_to_db(self.body_peak_r),
            dt,
        );
        self.committed = true;
    }

    pub fn set_gate_open(&mut self, open: bool) {
        self.gate_open = open;
    }

    pub fn set_gain_reduction_db(&mut self, gr_db: f32) {
        self.gain_reduction_db = if gr_db.is_finite() {
            gr_db.min(0.0)
        } else {
            0.0
        };
    }

    /// Smoothed ballistic peak body (dB) alongside RMS body and peak-hold cap.
    pub fn body_peak_db(&self) -> (f32, f32) {
        if self.committed || self.count == 0 {
            (
                linear_to_db(self.body_peak_l),
                linear_to_db(self.body_peak_r),
            )
        } else {
            let mut copy = *self;
            copy.finish_block();
            (
                linear_to_db(copy.body_peak_l),
                linear_to_db(copy.body_peak_r),
            )
        }
    }

    /// Ballistic snapshot: `peak_*_db` carries the smooth peak-hold cap, `rms_*_db` the smoothed RMS body.
    pub fn reading(&self) -> MeterReading {
        if !self.committed && self.count > 0 {
            let mut copy = *self;
            copy.finish_block();
            return copy.reading();
        }
        MeterReading {
            peak_left_db: self.peak_hold_l_db,
            peak_right_db: self.peak_hold_r_db,
            rms_left_db: linear_to_db(self.body_rms_l),
            rms_right_db: linear_to_db(self.body_rms_r),
            clipping: self.block_peak_l >= 0.999 || self.block_peak_r >= 0.999,
            gate_open: self.gate_open,
            comp_gain_reduction_db: self.gain_reduction_db,
            ..MeterReading::default()
        }
    }

    /// Raw peak (linear, louder channel) accumulated in the current block.
    pub fn peak_linear(&self) -> f32 {
        self.block_peak_l.max(self.block_peak_r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn peak_rms_clipping_and_reset() {
        let mut m = StereoMeter::with_sample_rate(48_000);
        // Feed ~40 ms steady DC 0.5 L / 0.1 R so 5 ms ballistic attack converges cleanly.
        let l = [0.5f32; 256];
        let r = [0.1f32; 256];
        for _ in 0..8 {
            m.process_block(&l, &r);
        }
        let rd = m.reading();
        assert!((rd.peak_left_db - linear_to_db(0.5)).abs() < 0.05);
        assert!((rd.rms_left_db - linear_to_db(0.5)).abs() < 0.15);
        assert!((rd.rms_right_db - linear_to_db(0.1)).abs() < 0.15);
        assert!(!rd.clipping);

        m.reset();
        m.process_block(&[1.5], &[0.0]);
        assert!(m.reading().clipping);

        m.reset();
        let rd = m.reading();
        assert_eq!(rd.peak_left_db, MIN_GAIN_DB);
        assert_eq!(rd.rms_left_db, MIN_GAIN_DB);
        assert!(!rd.gate_open);
    }

    #[test]
    fn smooth_release_decay_and_peak_hold_stability() {
        let mut m = StereoMeter::with_sample_rate(48_000);
        let loud = [0.5f32; 256]; // ~5.33 ms per block, -6.02 dBFS
        let silent = [0.0f32; 256];
        let expected_peak_db = linear_to_db(0.5);

        // Drive to steady state (~53 ms).
        for _ in 0..10 {
            m.process_block(&loud, &loud);
        }
        let steady = m.reading();
        assert!((steady.peak_left_db - expected_peak_db).abs() < 0.05);
        assert!((steady.rms_left_db - expected_peak_db).abs() < 0.1);

        // Feed ~400 ms of silence (75 blocks * 5.333 ms = 400 ms):
        // Peak-hold cap must stay rock-steady (within 900 ms hold window),
        // while RMS body decays smoothly and monotonically (no hard drop to -96 dB).
        let mut prev_rms = steady.rms_left_db;
        for _ in 0..75 {
            m.process_block(&silent, &silent);
            let cur = m.reading();
            assert!(
                (cur.peak_left_db - expected_peak_db).abs() < 0.01,
                "peak cap must hold steady during 900 ms window, got {}",
                cur.peak_left_db
            );
            assert!(
                cur.rms_left_db < prev_rms,
                "RMS must decay smoothly: {} vs {}",
                cur.rms_left_db,
                prev_rms
            );
            prev_rms = cur.rms_left_db;
        }
        // After 400 ms at ~25 dB/sec, RMS should have decayed ~10 dB (not dropped instantly to -96).
        let after_400ms = m.reading().rms_left_db;
        assert!(
            after_400ms > expected_peak_db - 14.0 && after_400ms < expected_peak_db - 7.0,
            "unexpected 400 ms release level: {after_400ms} dB (from {expected_peak_db} dB)"
        );

        // Advance another 1000 ms (188 blocks -> total 1400 ms silence = 500 ms past 900 ms hold):
        // Peak-hold cap should now have fallen smoothly by ~10 dB (500 ms * 20 dB/s).
        for _ in 0..188 {
            m.process_block(&silent, &silent);
        }
        let after_1400ms = m.reading();
        let peak_drop = expected_peak_db - after_1400ms.peak_left_db;
        assert!(
            (8.5..=11.5).contains(&peak_drop),
            "peak-hold cap should fall ~10 dB at 500 ms post-hold (20 dB/s), dropped {peak_drop} dB"
        );
    }

    #[test]
    fn process_silence_decays_to_exact_floor_and_settles() {
        let mut m = StereoMeter::with_sample_rate(48_000);
        assert!(m.is_settled_floor());

        let loud = [0.5f32; 256];
        for _ in 0..8 {
            m.process_block(&loud, &loud);
        }
        assert!(!m.is_settled_floor());

        // Decay smoothly via O(1) process_silence across ~7 seconds.
        for _ in 0..1_300 {
            m.process_silence(256);
        }
        assert!(m.is_settled_floor());
        let rd = m.reading();
        assert_eq!(rd.peak_left_db, MIN_GAIN_DB);
        assert_eq!(rd.peak_right_db, MIN_GAIN_DB);
        assert_eq!(rd.rms_left_db, MIN_GAIN_DB);
        assert_eq!(rd.rms_right_db, MIN_GAIN_DB);
    }
}
