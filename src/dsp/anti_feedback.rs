//! Zero-allocation live speaker anti-feedback and karaoke shield:
//!
//! 1. **85 Hz Rumble HPF**: kills desk/sub-bass speaker boom loops.
//! 2. **1-Frame-Causal PBFDAF Acoustic Echo Canceller** (block `B = 128`, FFT `N = 256`,
//!    `P = 32` partitions = ~85 ms echo tail at 48 kHz, **0.0 ms added mic latency**):
//!    subtracts non-mic speaker playback (karaoke backing tracks, games, system audio)
//!    bleeding back into the mic, with double-talk protection so live vocals stay intact.
//! 3. **Adaptive 8-Notch Feedback Destroyer**: 1024-pt Hann FFT spectral prominence +
//!    persistence detector driving 8 razor-sharp (`Q = 26`) RBJ peaking-cut notches
//!    with sub-bin parabolic frequency tracking and automatic hold/release.
//! 4. **Zero-Latency Hilbert SSB Frequency Shifter** (Olli Niemitalo 12th-order IIR
//!    allpass phase-differencing network + quadrature oscillator, default `+4.0 Hz`):
//!    continuously rotates acoustic loop phase so Mic -> Speakers -> Mic cannot phase-lock
//!    and howl during live karaoke monitoring.
//!
//! Heavy PBFDAF echo canceller and notch FFT bank are lazily `Box`-allocated at control rate
//! when enabled and dropped when disabled; `process_block` performs zero heap allocations and
//! sanitizes non-finite input.

use std::f32::consts::{PI, TAU};

use crate::domain::models::{
    AntiFeedbackConfig, MAX_ANTI_FEEDBACK_SHIFT_HZ, MIN_ANTI_FEEDBACK_SHIFT_HZ,
};

use super::biquad::{sanitize_sample, Biquad, BiquadCoefficients};

// ---- PBFDAF Acoustic Echo Canceller constants ----
const AEC_BLOCK: usize = 128;
const AEC_FFT: usize = AEC_BLOCK * 2; // 256
const AEC_BINS: usize = AEC_FFT / 2 + 1; // 129
const AEC_PARTITIONS: usize = 32; // 32 * 128 = 4096 samples (~85.3 ms at 48 kHz)
const AEC_MU_BASE: f32 = 0.35;
const AEC_LEAKAGE: f32 = 1.0 - 1e-4;
const AEC_REG_EPS: f32 = 1e-4;
const AEC_CONSTRAIN_PER_FRAME: usize = 2;

// ---- Adaptive Notch Detector constants ----
const DET_FFT: usize = 1024;
const DET_HALF: usize = DET_FFT / 2;
const DET_HOP: usize = 256;
pub const MAX_FEEDBACK_NOTCHES: usize = 8;
const NOTCH_Q: f32 = 26.0;
const NOTCH_MIN_HZ: f32 = 120.0;
const NOTCH_MAX_HZ: f32 = 10_000.0;

// ---- Olli Niemitalo 12th-order IIR Hilbert phase-differencing coefficients (c = a^2) ----
// Branch A has a 1-sample delay (z^-1) and lags Branch B by 90 deg (<0.7 deg error 38 Hz..24 kHz).
const HILBERT_A: [f32; 4] = [
    0.479_400_87, // 0.6923878^2
    0.876_218_5,  // 0.9360654322959^2
    0.976_597_6,  // 0.9882295226860^2
    0.997_499_2,  // 0.9987488452737^2
];
const HILBERT_B: [f32; 4] = [
    0.161_758_5,  // 0.4021921162426^2
    0.733_028_95, // 0.8561710882420^2
    0.945_349_7,  // 0.9722909545651^2
    0.990_599_16, // 0.9952884791278^2
];

/// Second-order allpass section `H(z) = (c - z^-2) / (1 - c z^-2)` used in the Hilbert network.
#[derive(Debug, Clone, Copy, Default)]
struct HilbertAllpass {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl HilbertAllpass {
    #[inline]
    fn process(&mut self, x: f32, c: f32) -> f32 {
        let y = sanitize_sample(c * (x + self.y2) - self.x2);
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }

    fn reset(&mut self) {
        *self = Self::default();
    }
}

/// Zero-latency single-sideband frequency shifter for one channel.
#[derive(Debug, Clone, Copy, Default)]
struct MonoFreqShifter {
    branch_a: [HilbertAllpass; 4],
    branch_b: [HilbertAllpass; 4],
    delay_a: f32,
}

impl MonoFreqShifter {
    #[inline]
    fn process(&mut self, x: f32, cos_p: f32, sin_p: f32) -> f32 {
        let mut a = x;
        for (stage, &c) in self.branch_a.iter_mut().zip(&HILBERT_A) {
            a = stage.process(a, c);
        }
        let q = self.delay_a;
        self.delay_a = a;

        let mut b = x;
        for (stage, &c) in self.branch_b.iter_mut().zip(&HILBERT_B) {
            b = stage.process(b, c);
        }
        // Branch A (with 1-sample delay) lags Branch B by 90 deg -> I = b, Q = q.
        // y = I*cos(wt) - Q*sin(wt) shifts every positive frequency UP by +df Hz.
        sanitize_sample(b * cos_p - q * sin_p)
    }

    fn reset(&mut self) {
        for s in &mut self.branch_a {
            s.reset();
        }
        for s in &mut self.branch_b {
            s.reset();
        }
        self.delay_a = 0.0;
    }
}

/// In-place radix-2 Cooley-Tukey FFT (`size` must be a power of two, `cos/sin` length `size/2`).
fn fft_radix2(re: &mut [f32], im: &mut [f32], cos_tw: &[f32], sin_tw: &[f32]) {
    let n = re.len();
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }

    let mut len = 2usize;
    while len <= n {
        let half = len >> 1;
        let step = n / len;
        let mut start = 0usize;
        while start < n {
            for k in 0..half {
                let tw = k * step;
                let wr = cos_tw[tw];
                let wi = -sin_tw[tw];
                let i1 = start + k;
                let i2 = i1 + half;
                let tr = re[i2] * wr - im[i2] * wi;
                let ti = re[i2] * wi + im[i2] * wr;
                re[i2] = re[i1] - tr;
                im[i2] = im[i1] - ti;
                re[i1] += tr;
                im[i1] += ti;
            }
            start += len;
        }
        len <<= 1;
    }
}

fn ifft_radix2(re: &mut [f32], im: &mut [f32], cos_tw: &[f32], sin_tw: &[f32]) {
    for v in im.iter_mut() {
        *v = -*v;
    }
    fft_radix2(re, im, cos_tw, sin_tw);
    let inv_n = 1.0 / re.len() as f32;
    for (r, i) in re.iter_mut().zip(im.iter_mut()) {
        *r = sanitize_sample(*r * inv_n);
        *i = sanitize_sample(-*i * inv_n);
    }
}

fn build_twiddles<const HALF: usize>(fft_size: usize) -> ([f32; HALF], [f32; HALF]) {
    let mut cos_tw = [0.0f32; HALF];
    let mut sin_tw = [0.0f32; HALF];
    for k in 0..HALF {
        let angle = TAU * k as f32 / fft_size as f32;
        cos_tw[k] = angle.cos();
        sin_tw[k] = angle.sin();
    }
    (cos_tw, sin_tw)
}

/// Zero-latency 1-frame-causal Partitioned Block Frequency-Domain Adaptive Filter (PBFDAF).
///
/// Cancels acoustic echo from non-mic speaker playback (`ref`) across delays from
/// `128` samples (~2.7 ms) up to `(P + 1) * 128 - 1` (~88 ms at 48 kHz) without adding
/// any buffering delay to the live mic signal.
#[derive(Debug, Clone)]
struct EchoCancellerState {
    cos_tw: [f32; AEC_FFT / 2],
    sin_tw: [f32; AEC_FFT / 2],
    /// Previous completed 128-sample reference frame (first half of next 256-pt overlap-save block).
    ref_prev: [f32; AEC_BLOCK],
    /// Currently accumulating 128-sample reference frame.
    ref_cur: [f32; AEC_BLOCK],
    /// Predicted echo for the current 128-sample frame (precomputed strictly from past `ref`).
    echo_est_l: [f32; AEC_BLOCK],
    echo_est_r: [f32; AEC_BLOCK],
    /// Collected post-subtraction error and raw mic for the current 128-sample frame.
    err_l: [f32; AEC_BLOCK],
    err_r: [f32; AEC_BLOCK],
    mic_l: [f32; AEC_BLOCK],
    mic_r: [f32; AEC_BLOCK],
    stereo_diff: bool,
    frame_pos: usize,
    /// Circular ring of the `AEC_PARTITIONS` most recent reference spectra (bins `0..AEC_BINS`).
    x_hist_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    x_hist_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    x_head: usize,
    /// Adaptive filter weights per partition (L and R share `x_hist`; R adapts only on true stereo).
    w_l_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_l_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_r_re: [[f32; AEC_BINS]; AEC_PARTITIONS],
    w_r_im: [[f32; AEC_BINS]; AEC_PARTITIONS],
    /// Smoothed total far-end spectral power across all `P` partitions.
    total_power: [f32; AEC_BINS],
    far_energy_avg: f32,
    constrain_cursor: usize,
    diverge_streak: u8,
    /// Reusable FFT scratch buffers.
    fft_re: [f32; AEC_FFT],
    fft_im: [f32; AEC_FFT],
    err_re: [f32; AEC_BINS],
    err_im: [f32; AEC_BINS],
}

impl EchoCancellerState {
    fn new() -> Self {
        let (cos_tw, sin_tw) = build_twiddles::<{ AEC_FFT / 2 }>(AEC_FFT);
        Self {
            cos_tw,
            sin_tw,
            ref_prev: [0.0; AEC_BLOCK],
            ref_cur: [0.0; AEC_BLOCK],
            echo_est_l: [0.0; AEC_BLOCK],
            echo_est_r: [0.0; AEC_BLOCK],
            err_l: [0.0; AEC_BLOCK],
            err_r: [0.0; AEC_BLOCK],
            mic_l: [0.0; AEC_BLOCK],
            mic_r: [0.0; AEC_BLOCK],
            stereo_diff: false,
            frame_pos: 0,
            x_hist_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            x_hist_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            x_head: 0,
            w_l_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_l_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_r_re: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            w_r_im: [[0.0; AEC_BINS]; AEC_PARTITIONS],
            total_power: [0.0; AEC_BINS],
            far_energy_avg: 0.0,
            constrain_cursor: 0,
            diverge_streak: 0,
            fft_re: [0.0; AEC_FFT],
            fft_im: [0.0; AEC_FFT],
            err_re: [0.0; AEC_BINS],
            err_im: [0.0; AEC_BINS],
        }
    }

    fn reset(&mut self) {
        self.ref_prev.fill(0.0);
        self.ref_cur.fill(0.0);
        self.echo_est_l.fill(0.0);
        self.echo_est_r.fill(0.0);
        self.err_l.fill(0.0);
        self.err_r.fill(0.0);
        self.mic_l.fill(0.0);
        self.mic_r.fill(0.0);
        self.stereo_diff = false;
        self.frame_pos = 0;
        for p in 0..AEC_PARTITIONS {
            self.x_hist_re[p].fill(0.0);
            self.x_hist_im[p].fill(0.0);
            self.w_l_re[p].fill(0.0);
            self.w_l_im[p].fill(0.0);
            self.w_r_re[p].fill(0.0);
            self.w_r_im[p].fill(0.0);
        }
        self.x_head = 0;
        self.total_power.fill(0.0);
        self.far_energy_avg = 0.0;
        self.constrain_cursor = 0;
        self.diverge_streak = 0;
    }

    /// Processes one stereo mic sample against one mono speaker-reference sample (0-sample latency).
    #[inline]
    fn process_sample(&mut self, l: f32, r: f32, ref_s: f32, strength: f32) -> (f32, f32) {
        let pos = self.frame_pos;
        if (l - r).abs() > 1e-6 {
            self.stereo_diff = true;
        }
        self.ref_cur[pos] = ref_s;
        self.mic_l[pos] = l;
        self.mic_r[pos] = r;

        let el = sanitize_sample(l - self.echo_est_l[pos]);
        let er = if self.stereo_diff {
            sanitize_sample(r - self.echo_est_r[pos])
        } else {
            el
        };
        self.err_l[pos] = el;
        self.err_r[pos] = er;

        self.frame_pos = pos + 1;
        if self.frame_pos >= AEC_BLOCK {
            self.finish_frame(strength);
            self.frame_pos = 0;
            self.stereo_diff = false;
        }
        (el, er)
    }

    /// Runs frequency-domain NLMS weight update for the frame that just finished,
    /// pushes the new `ref` spectrum into `x_hist`, and precomputes `echo_est` for the next frame.
    fn finish_frame(&mut self, strength: f32) {
        let mic_e: f32 = self.mic_l.iter().map(|&v| v * v).sum();
        let err_e: f32 = self.err_l.iter().map(|&v| v * v).sum();
        let ref_e: f32 = self.ref_cur.iter().map(|&v| v * v).sum();

        // Update smoothed far-end energy across recent frames (tracks room tail).
        self.far_energy_avg = 0.85 * self.far_energy_avg + 0.15 * ref_e;

        // Stability guard: if error energy stays wildly above mic energy, damp weights smoothly.
        if err_e > 4.0 * mic_e + 1e-5 {
            self.diverge_streak = self.diverge_streak.saturating_add(1);
            if self.diverge_streak >= 4 {
                for p in 0..AEC_PARTITIONS {
                    for f in 0..AEC_BINS {
                        self.w_l_re[p][f] *= 0.5;
                        self.w_l_im[p][f] *= 0.5;
                        self.w_r_re[p][f] *= 0.5;
                        self.w_r_im[p][f] *= 0.5;
                    }
                }
                self.diverge_streak = 0;
            }
        } else {
            self.diverge_streak = 0;
        }

        // 1. Adapt weights against the past reference spectra `x_hist` that generated `echo_est`.
        if self.far_energy_avg > 1e-8 && strength > 0.01 {
            // Double-talk detector: attenuate adaptation when near-end vocal dominates error.
            let dtd = (self.far_energy_avg / (self.far_energy_avg + 2.0 * err_e)).clamp(0.04, 1.0);
            let mu = AEC_MU_BASE * (0.4 + 0.6 * strength) * dtd;

            self.adapt_channel_l(mu);
            if self.stereo_diff {
                self.adapt_channel_r(mu);
            } else {
                // Keep R weights synced cheaply only when stereo is needed; zero-cost on mono mics.
                for p in 0..AEC_PARTITIONS {
                    self.w_r_re[p] = self.w_l_re[p];
                    self.w_r_im[p] = self.w_l_im[p];
                }
            }
        }

        // 2. Push the just-completed overlap-save reference block `[ref_prev, ref_cur]` into `x_hist`.
        self.fft_re[..AEC_BLOCK].copy_from_slice(&self.ref_prev);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.ref_cur);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.ref_prev.copy_from_slice(&self.ref_cur);

        self.x_head = (self.x_head + AEC_PARTITIONS - 1) % AEC_PARTITIONS;
        self.x_hist_re[self.x_head].copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.x_hist_im[self.x_head].copy_from_slice(&self.fft_im[..AEC_BINS]);

        // Recompute smoothed total far-end bin power across all P partitions.
        for f in 0..AEC_BINS {
            let mut sum_p = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let xr = self.x_hist_re[p][f];
                let xi = self.x_hist_im[p][f];
                sum_p += xr * xr + xi * xi;
            }
            self.total_power[f] = 0.7 * self.total_power[f] + 0.3 * sum_p;
        }

        // 3. Precompute `echo_est` for the NEXT 128-sample frame (strictly causal, 0 added latency).
        self.predict_echo_l();
        if self.stereo_diff {
            self.predict_echo_r();
        } else {
            self.echo_est_r.copy_from_slice(&self.echo_est_l);
        }
    }

    fn adapt_channel_l(&mut self, mu: f32) {
        self.fft_re[..AEC_BLOCK].fill(0.0);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.err_l);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.err_re.copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.err_im.copy_from_slice(&self.fft_im[..AEC_BINS]);

        for p in 0..AEC_PARTITIONS {
            let h = (self.x_head + p) % AEC_PARTITIONS;
            for f in 0..AEC_BINS {
                let step = mu / (self.total_power[f] + AEC_REG_EPS);
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                let er = self.err_re[f];
                let ei = self.err_im[f];
                // conj(X) * E = (xr - j xi)(er + j ei) = (xr*er + xi*ei) + j(xr*ei - xi*er)
                let gr = (xr * er + xi * ei) * step;
                let gi = (xr * ei - xi * er) * step;
                self.w_l_re[p][f] = sanitize_sample(self.w_l_re[p][f] * AEC_LEAKAGE + gr);
                self.w_l_im[p][f] = sanitize_sample(self.w_l_im[p][f] * AEC_LEAKAGE + gi);
            }
        }

        // Round-robin causal overlap-save constraint projection (zero upper half in time domain).
        for _ in 0..AEC_CONSTRAIN_PER_FRAME {
            let p = self.constrain_cursor % AEC_PARTITIONS;
            self.constrain_cursor = (self.constrain_cursor + 1) % AEC_PARTITIONS;
            self.constrain_partition_l(p);
        }
    }

    fn adapt_channel_r(&mut self, mu: f32) {
        self.fft_re[..AEC_BLOCK].fill(0.0);
        self.fft_re[AEC_BLOCK..].copy_from_slice(&self.err_r);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.err_re.copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.err_im.copy_from_slice(&self.fft_im[..AEC_BINS]);

        for p in 0..AEC_PARTITIONS {
            let h = (self.x_head + p) % AEC_PARTITIONS;
            for f in 0..AEC_BINS {
                let step = mu / (self.total_power[f] + AEC_REG_EPS);
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                let er = self.err_re[f];
                let ei = self.err_im[f];
                let gr = (xr * er + xi * ei) * step;
                let gi = (xr * ei - xi * er) * step;
                self.w_r_re[p][f] = sanitize_sample(self.w_r_re[p][f] * AEC_LEAKAGE + gr);
                self.w_r_im[p][f] = sanitize_sample(self.w_r_im[p][f] * AEC_LEAKAGE + gi);
            }
        }
        let p = self.constrain_cursor % AEC_PARTITIONS;
        self.constrain_partition_r(p);
    }

    fn constrain_partition_l(&mut self, p: usize) {
        self.fft_re[..AEC_BINS].copy_from_slice(&self.w_l_re[p]);
        self.fft_im[..AEC_BINS].copy_from_slice(&self.w_l_im[p]);
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.w_l_re[p][f];
            self.fft_im[AEC_FFT - f] = -self.w_l_im[p][f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.fft_re[AEC_BLOCK..].fill(0.0);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.w_l_re[p].copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.w_l_im[p].copy_from_slice(&self.fft_im[..AEC_BINS]);
    }

    fn constrain_partition_r(&mut self, p: usize) {
        self.fft_re[..AEC_BINS].copy_from_slice(&self.w_r_re[p]);
        self.fft_im[..AEC_BINS].copy_from_slice(&self.w_r_im[p]);
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.w_r_re[p][f];
            self.fft_im[AEC_FFT - f] = -self.w_r_im[p][f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.fft_re[AEC_BLOCK..].fill(0.0);
        self.fft_im.fill(0.0);
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        self.w_r_re[p].copy_from_slice(&self.fft_re[..AEC_BINS]);
        self.w_r_im[p].copy_from_slice(&self.fft_im[..AEC_BINS]);
    }

    fn predict_echo_l(&mut self) {
        for f in 0..AEC_BINS {
            let mut yr = 0.0f32;
            let mut yi = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let h = (self.x_head + p) % AEC_PARTITIONS;
                let wr = self.w_l_re[p][f];
                let wi = self.w_l_im[p][f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                yr += wr * xr - wi * xi;
                yi += wr * xi + wi * xr;
            }
            self.fft_re[f] = yr;
            self.fft_im[f] = yi;
        }
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.fft_re[f];
            self.fft_im[AEC_FFT - f] = -self.fft_im[f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for (dst, &src) in self.echo_est_l.iter_mut().zip(&self.fft_re[AEC_BLOCK..]) {
            *dst = sanitize_sample(src.clamp(-4.0, 4.0));
        }
    }

    fn predict_echo_r(&mut self) {
        for f in 0..AEC_BINS {
            let mut yr = 0.0f32;
            let mut yi = 0.0f32;
            for p in 0..AEC_PARTITIONS {
                let h = (self.x_head + p) % AEC_PARTITIONS;
                let wr = self.w_r_re[p][f];
                let wi = self.w_r_im[p][f];
                let xr = self.x_hist_re[h][f];
                let xi = self.x_hist_im[h][f];
                yr += wr * xr - wi * xi;
                yi += wr * xi + wi * xr;
            }
            self.fft_re[f] = yr;
            self.fft_im[f] = yi;
        }
        for f in 1..(AEC_BINS - 1) {
            self.fft_re[AEC_FFT - f] = self.fft_re[f];
            self.fft_im[AEC_FFT - f] = -self.fft_im[f];
        }
        ifft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );
        for (dst, &src) in self.echo_est_r.iter_mut().zip(&self.fft_re[AEC_BLOCK..]) {
            *dst = sanitize_sample(src.clamp(-4.0, 4.0));
        }
    }
}

/// One adaptive high-Q notch slot inside the feedback destroyer.
#[derive(Debug, Clone, Copy)]
struct NotchSlot {
    active: bool,
    freq_hz: f32,
    depth_db: f32,
    hold_hops: u32,
    left: Biquad,
    right: Biquad,
}

impl Default for NotchSlot {
    fn default() -> Self {
        Self {
            active: false,
            freq_hz: 1_000.0,
            depth_db: 0.0,
            hold_hops: 0,
            left: Biquad::new(),
            right: Biquad::new(),
        }
    }
}

impl NotchSlot {
    fn clear(&mut self) {
        self.active = false;
        self.depth_db = 0.0;
        self.hold_hops = 0;
        self.left.set_coefficients(BiquadCoefficients::IDENTITY);
        self.right.set_coefficients(BiquadCoefficients::IDENTITY);
        self.left.reset();
        self.right.reset();
    }

    fn update_filter(&mut self, sr: f32) {
        if self.active && self.depth_db > 0.25 {
            let c = BiquadCoefficients::peaking(self.freq_hz, -self.depth_db, NOTCH_Q, sr);
            self.left.set_coefficients(c);
            self.right.set_coefficients(c);
        } else {
            self.left.set_coefficients(BiquadCoefficients::IDENTITY);
            self.right.set_coefficients(BiquadCoefficients::IDENTITY);
        }
    }
}

/// Adaptive 8-notch howling suppressor using a 1024-pt Hann FFT prominence & persistence tracker.
#[derive(Debug, Clone)]
struct NotchBankState {
    ring: [f32; DET_FFT],
    write_pos: usize,
    hop_count: usize,
    window: [f32; DET_FFT],
    cos_tw: [f32; DET_HALF],
    sin_tw: [f32; DET_HALF],
    fft_re: [f32; DET_FFT],
    fft_im: [f32; DET_FFT],
    bin_db: [f32; DET_HALF],
    bin_persist: [u8; DET_HALF],
    notches: [NotchSlot; MAX_FEEDBACK_NOTCHES],
}

impl NotchBankState {
    fn new() -> Self {
        let mut window = [0.0f32; DET_FFT];
        let denom = (DET_FFT - 1) as f32;
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        }
        let (cos_tw, sin_tw) = build_twiddles::<DET_HALF>(DET_FFT);
        Self {
            ring: [0.0; DET_FFT],
            write_pos: 0,
            hop_count: 0,
            window,
            cos_tw,
            sin_tw,
            fft_re: [0.0; DET_FFT],
            fft_im: [0.0; DET_FFT],
            bin_db: [-120.0; DET_HALF],
            bin_persist: [0; DET_HALF],
            notches: [NotchSlot::default(); MAX_FEEDBACK_NOTCHES],
        }
    }

    fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.hop_count = 0;
        self.bin_db.fill(-120.0);
        self.bin_persist.fill(0);
        for slot in &mut self.notches {
            slot.clear();
        }
    }

    fn retune_all(&mut self, sr: f32) {
        for slot in &mut self.notches {
            if slot.active {
                slot.update_filter(sr);
            }
        }
    }

    fn active_count(&self) -> usize {
        self.notches
            .iter()
            .filter(|s| s.active && s.depth_db > 0.25)
            .count()
    }

    #[inline]
    fn process_sample(&mut self, l: f32, r: f32, sr: f32, strength: f32) -> (f32, f32) {
        let mut ol = l;
        let mut or = r;
        for slot in &mut self.notches {
            if slot.active && slot.depth_db > 0.25 {
                ol = slot.left.process(ol);
                or = slot.right.process(or);
            }
        }
        // Feed the post-notch mono signal into the howling detector so sustained peaks that
        // survive existing notches deepen cleanly until they stop ringing.
        let mono = 0.5 * (ol + or);
        self.ring[self.write_pos] = mono;
        self.write_pos = (self.write_pos + 1) & (DET_FFT - 1);
        self.hop_count += 1;
        if self.hop_count >= DET_HOP {
            self.hop_count = 0;
            self.analyze_hop(sr, strength);
        }
        (ol, or)
    }

    fn analyze_hop(&mut self, sr: f32, strength: f32) {
        if strength <= 0.01 {
            return;
        }
        let start = self.write_pos;
        for i in 0..DET_FFT {
            let s = self.ring[(start + i) & (DET_FFT - 1)];
            self.fft_re[i] = sanitize_sample(s * self.window[i]);
            self.fft_im[i] = 0.0;
        }
        fft_radix2(
            &mut self.fft_re,
            &mut self.fft_im,
            &self.cos_tw,
            &self.sin_tw,
        );

        let scale = 4.0 / DET_FFT as f32;
        let df = sr / DET_FFT as f32;
        let min_bin = ((NOTCH_MIN_HZ / df).ceil() as usize).clamp(10, DET_HALF - 12);
        let max_bin = ((NOTCH_MAX_HZ / df).floor() as usize).clamp(min_bin, DET_HALF - 12);

        for bin in (min_bin - 9)..=(max_bin + 9) {
            let re = self.fft_re[bin];
            let im = self.fft_im[bin];
            let mag = (re * re + im * im).sqrt() * scale;
            self.bin_db[bin] = if mag > 1e-6 {
                20.0 * mag.log10()
            } else {
                -120.0
            };
        }

        // Sharp tonal prominence threshold (narrowband howl stands far above local neighbors).
        let prominence_db = 16.5 - 5.0 * strength; // ~12.75 dB at default 0.75
        let trigger_hops: u8 = (6.0 - 3.0 * strength).round().clamp(3.0, 6.0) as u8;
        let max_depth_db = 12.0 + 12.0 * strength; // up to 24 dB cut at 100% strength
        let hold_target: u32 = ((15.0 * sr) / DET_HOP as f32).round().max(100.0) as u32;

        let mut best_bin: Option<usize> = None;
        let mut best_prom: f32 = 0.0;

        for bin in min_bin..=max_bin {
            let p = self.bin_db[bin];
            if p < -52.0 {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
                continue;
            }
            // Local maximum check.
            if p < self.bin_db[bin - 1] || p < self.bin_db[bin + 1] {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
                continue;
            }
            // Neighborhood average outside the Hann main lobe (±4..±8 bins).
            let mut sum = 0.0f32;
            for offset in 4..=8 {
                sum += self.bin_db[bin - offset] + self.bin_db[bin + offset];
            }
            let local_avg = sum / 10.0;
            let prom = p - local_avg;
            if prom >= prominence_db {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_add(1).min(32);
                if self.bin_persist[bin] >= trigger_hops && prom > best_prom {
                    best_prom = prom;
                    best_bin = Some(bin);
                }
            } else {
                self.bin_persist[bin] = self.bin_persist[bin].saturating_sub(1);
            }
        }

        // Tick hold & gentle release on existing notches.
        for slot in &mut self.notches {
            if !slot.active {
                continue;
            }
            if slot.hold_hops > 0 {
                slot.hold_hops -= 1;
            } else {
                slot.depth_db = (slot.depth_db - 0.15).max(0.0);
                if slot.depth_db <= 0.25 {
                    slot.clear();
                } else {
                    slot.update_filter(sr);
                }
            }
        }

        // Lock or deepen a notch on the strongest confirmed howling peak this hop.
        if let Some(bin) = best_bin {
            let p_prev = self.bin_db[bin - 1];
            let p_cur = self.bin_db[bin];
            let p_next = self.bin_db[bin + 1];
            let denom = p_prev - 2.0 * p_cur + p_next;
            let delta = if denom.abs() > 1e-4 {
                (0.5 * (p_prev - p_next) / denom).clamp(-0.5, 0.5)
            } else {
                0.0
            };
            let freq_hz = ((bin as f32 + delta) * df).clamp(NOTCH_MIN_HZ, NOTCH_MAX_HZ);

            // Reuse existing notch within ±3.5% frequency, otherwise claim free/shallowest slot.
            if let Some(slot) = self
                .notches
                .iter_mut()
                .find(|s| s.active && ((s.freq_hz - freq_hz).abs() / freq_hz) < 0.035)
            {
                slot.freq_hz = 0.7 * slot.freq_hz + 0.3 * freq_hz;
                slot.depth_db = (slot.depth_db + 3.5).min(max_depth_db);
                slot.hold_hops = hold_target;
                slot.update_filter(sr);
            } else {
                let idx = self
                    .notches
                    .iter()
                    .position(|s| !s.active)
                    .unwrap_or_else(|| {
                        self.notches
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, s)| s.hold_hops)
                            .map_or(0, |(i, _)| i)
                    });
                let slot = &mut self.notches[idx];
                slot.active = true;
                slot.freq_hz = freq_hz;
                slot.depth_db = 8.0f32.min(max_depth_db);
                slot.hold_hops = hold_target;
                slot.left.reset();
                slot.right.reset();
                slot.update_filter(sr);
            }
        }
    }
}

/// Complete live speaker anti-feedback and karaoke shield processor for one channel.
#[derive(Debug, Clone)]
pub struct AntiFeedbackProcessor {
    sample_rate: f32,
    config: AntiFeedbackConfig,
    hpf_l: Biquad,
    hpf_r: Biquad,
    aec: Option<Box<EchoCancellerState>>,
    notches: Option<Box<NotchBankState>>,
    shift_l: MonoFreqShifter,
    shift_r: MonoFreqShifter,
    osc_phase: f32,
}

impl Default for AntiFeedbackProcessor {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl AntiFeedbackProcessor {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(1) as f32;
        let hpf = BiquadCoefficients::high_pass(85.0, 0.707, sr);
        Self {
            sample_rate: sr,
            config: AntiFeedbackConfig::default(),
            hpf_l: Biquad::with_coefficients(hpf),
            hpf_r: Biquad::with_coefficients(hpf),
            aec: None,
            notches: None,
            shift_l: MonoFreqShifter::default(),
            shift_r: MonoFreqShifter::default(),
            osc_phase: 0.0,
        }
    }

    pub fn set_config(&mut self, config: &AntiFeedbackConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let sr_changed = (sr - self.sample_rate).abs() > 0.5;
        let was_enabled = self.config.enabled;

        self.sample_rate = sr;
        self.config = AntiFeedbackConfig {
            enabled: config.enabled,
            strength: if config.strength.is_finite() {
                config.strength.clamp(0.0, 1.0)
            } else {
                0.75
            },
            freq_shift_hz: if config.freq_shift_hz.is_finite() {
                config
                    .freq_shift_hz
                    .clamp(MIN_ANTI_FEEDBACK_SHIFT_HZ, MAX_ANTI_FEEDBACK_SHIFT_HZ)
            } else {
                4.0
            },
            echo_cancel: config.echo_cancel,
            low_latency_mic: config.low_latency_mic,
        };

        if sr_changed {
            let hpf = BiquadCoefficients::high_pass(85.0, 0.707, sr);
            self.hpf_l.set_coefficients(hpf);
            self.hpf_r.set_coefficients(hpf);
            if let Some(notches) = self.notches.as_mut() {
                notches.retune_all(sr);
            }
        }
        if self.config.enabled {
            if self.notches.is_none() {
                self.notches = Some(Box::new(NotchBankState::new()));
            }
            if self.config.echo_cancel {
                if self.aec.is_none() {
                    self.aec = Some(Box::new(EchoCancellerState::new()));
                }
            } else {
                self.aec = None;
            }
        } else {
            self.notches = None;
            self.aec = None;
            if was_enabled {
                self.reset();
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.config.enabled
    }

    pub fn active_notches(&self) -> usize {
        if self.config.enabled {
            self.notches.as_ref().map_or(0, |n| n.active_count())
        } else {
            0
        }
    }

    pub fn reset(&mut self) {
        self.hpf_l.reset();
        self.hpf_r.reset();
        if let Some(aec) = self.aec.as_mut() {
            aec.reset();
        }
        if let Some(notches) = self.notches.as_mut() {
            notches.reset();
        }
        self.shift_l.reset();
        self.shift_r.reset();
        self.osc_phase = 0.0;
    }

    /// Processes a stereo mic block in place with optional mono non-mic speaker reference.
    /// Zero heap allocations; sanitizes non-finite input.
    pub fn process_block(
        &mut self,
        left: &mut [f32],
        right: &mut [f32],
        speaker_ref: Option<&[f32]>,
    ) {
        if !self.config.enabled {
            return;
        }
        let n = left.len().min(right.len());
        let sr = self.sample_rate;
        let strength = self.config.strength;
        let shift_hz = self.config.freq_shift_hz;
        let do_shift = shift_hz > 0.05;
        let phase_inc = TAU * shift_hz / sr;
        let do_aec = self.config.echo_cancel && speaker_ref.is_some() && self.aec.is_some();

        for i in 0..n {
            let mut l = sanitize_sample(left[i]);
            let mut r = sanitize_sample(right[i]);

            // 1. 85 Hz sub-bass / desk rumble guard.
            l = self.hpf_l.process(l);
            r = self.hpf_r.process(r);

            // 2. Zero-latency non-mic speaker echo cancellation (PBFDAF).
            if do_aec {
                if let Some(aec) = self.aec.as_mut() {
                    let ref_s = speaker_ref
                        .and_then(|buf| buf.get(i).copied())
                        .map_or(0.0, sanitize_sample);
                    let (el, er) = aec.process_sample(l, r, ref_s, strength);
                    l = el;
                    r = er;
                }
            }

            // 3. Adaptive 8-notch howling suppressor.
            if let Some(notches) = self.notches.as_mut() {
                let (nl, nr) = notches.process_sample(l, r, sr, strength);
                l = nl;
                r = nr;
            }

            // 4. Subtle SSB frequency shift to break acoustic loop phase lock.
            if do_shift {
                let cos_p = self.osc_phase.cos();
                let sin_p = self.osc_phase.sin();
                l = self.shift_l.process(l, cos_p, sin_p);
                r = self.shift_r.process(r, cos_p, sin_p);
                self.osc_phase += phase_inc;
                if self.osc_phase >= TAU {
                    self.osc_phase -= TAU;
                }
            }

            left[i] = sanitize_sample(l);
            right[i] = sanitize_sample(r);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms(samples: &[f32]) -> f32 {
        let sum: f32 = samples.iter().map(|&x| x * x).sum();
        (sum / samples.len().max(1) as f32).sqrt()
    }

    fn dft_mag(samples: &[f32], freq_hz: f32, sr: f32) -> f32 {
        let n = samples.len() as f32;
        let mut re = 0.0f32;
        let mut im = 0.0f32;
        for (i, &x) in samples.iter().enumerate() {
            let angle = TAU * freq_hz * i as f32 / sr;
            re += x * angle.cos();
            im -= x * angle.sin();
        }
        (re * re + im * im).sqrt() * 2.0 / n
    }

    #[test]
    fn disabled_is_exact_passthrough() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        let mut l = vec![0.123, -0.456, 0.789, 0.0];
        let mut r = vec![-0.321, 0.654, -0.987, 0.1];
        let orig_l = l.clone();
        let orig_r = r.clone();
        let spk = vec![0.5; 4];
        af.process_block(&mut l, &mut r, Some(&spk));
        assert_eq!(l, orig_l);
        assert_eq!(r, orig_r);
        assert_eq!(af.active_notches(), 0);
    }

    #[test]
    fn ssb_frequency_shifter_shifts_upward_with_clean_sideband_rejection() {
        let sr = 48_000.0f32;
        let mut af = AntiFeedbackProcessor::new(sr as u32);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.0, // disable adaptive notch so we measure pure frequency shifter
                freq_shift_hz: 5.0,
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr as u32,
        );
        // 1.25 s of 1000 Hz sine; evaluate exact 1.000 s (48,000-sample) steady-state window
        // so 995 / 1000 / 1005 Hz land on exact integer cycles (zero rectangular-window leakage).
        let total = 60_000usize;
        let mut l: Vec<f32> = (0..total)
            .map(|i| (TAU * 1_000.0 * i as f32 / sr).sin() * 0.5)
            .collect();
        let mut r = l.clone();
        for chunk_start in (0..total).step_by(256) {
            let end = (chunk_start + 256).min(total);
            af.process_block(&mut l[chunk_start..end], &mut r[chunk_start..end], None);
        }
        let tail = &l[12_000..];
        let mag_up = dft_mag(tail, 1_005.0, sr);
        let mag_down = dft_mag(tail, 995.0, sr);
        let mag_orig = dft_mag(tail, 1_000.0, sr);
        assert!(mag_up > 0.45, "expected strong +5 Hz tone, got {mag_up}");
        let rejection_db = 20.0 * (mag_up / mag_down.max(1e-7)).log10();
        assert!(
            rejection_db > 40.0,
            "expected > 40 dB lower-sideband image rejection, got {rejection_db:.1} dB (up={mag_up}, down={mag_down}, orig={mag_orig})"
        );
    }

    #[test]
    fn adaptive_notch_suppresses_sustained_howling_tone() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.85,
                freq_shift_hz: 0.0, // isolate notch destroyer
                echo_cancel: false,
                low_latency_mic: true,
            },
            sr,
        );
        let total = 24_000usize; // 0.5 s
        let mut l: Vec<f32> = (0..total)
            .map(|i| (TAU * 2_450.0 * i as f32 / sr as f32).sin() * 0.4)
            .collect();
        let mut r = l.clone();
        let in_rms = rms(&l[total - 4096..]);
        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(&mut l[start..end], &mut r[start..end], None);
        }
        let out_rms = rms(&l[total - 4096..]);
        let cut_db = 20.0 * (in_rms / out_rms.max(1e-7)).log10();
        assert!(
            af.active_notches() >= 1,
            "expected at least 1 active feedback notch"
        );
        assert!(
            cut_db > 12.0,
            "expected > 12 dB howling attenuation, got {cut_db:.1} dB (in={in_rms}, out={out_rms})"
        );
    }

    #[test]
    fn aec_cancels_multi_tap_room_speaker_echo_by_over_15_db() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.8,
                freq_shift_hz: 0.0, // isolate PBFDAF AEC
                echo_cancel: true,
                low_latency_mic: true,
            },
            sr,
        );

        // Deterministic broadband pseudo-music speaker reference (LCG white/pink mix).
        let total = 96_000usize; // 2.0 seconds
        let mut seed = 0x1234_5678u32;
        let mut speaker_ref = vec![0.0f32; total];
        let mut lp = 0.0f32;
        for s in &mut speaker_ref {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let white = ((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0;
            lp = 0.7 * lp + 0.3 * white;
            *s = (0.4 * white + 0.6 * lp) * 0.5;
        }

        // Simulated room acoustic path: 280-sample direct + 640-sample early reflection.
        let mut mic_l = vec![0.0f32; total];
        for i in 0..total {
            let d1 = if i >= 280 { speaker_ref[i - 280] } else { 0.0 };
            let d2 = if i >= 640 { speaker_ref[i - 640] } else { 0.0 };
            mic_l[i] = 0.55 * d1 - 0.22 * d2;
        }
        let mut mic_r = mic_l.clone();
        let tail_start = total - 16_000;
        let echo_in_rms = rms(&mic_l[tail_start..]);

        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(
                &mut mic_l[start..end],
                &mut mic_r[start..end],
                Some(&speaker_ref[start..end]),
            );
        }
        let residual_rms = rms(&mic_l[tail_start..]);
        let erle_db = 20.0 * (echo_in_rms / residual_rms.max(1e-7)).log10();
        assert!(
            erle_db > 15.0,
            "expected > 15 dB ERLE speaker echo cancellation, got {erle_db:.1} dB (in={echo_in_rms}, out={residual_rms})"
        );
    }

    #[test]
    fn aec_preserves_near_end_singing_during_double_talk() {
        let sr = 48_000u32;
        let mut af = AntiFeedbackProcessor::new(sr);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 0.8,
                freq_shift_hz: 0.0,
                echo_cancel: true,
                low_latency_mic: true,
            },
            sr,
        );

        let total = 96_000usize;
        let mut seed = 0xCAFE_BABEu32;
        let mut speaker_ref = vec![0.0f32; total];
        for s in &mut speaker_ref {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *s = (((seed >> 8) as f32 / 16_777_216.0) * 2.0 - 1.0) * 0.35;
        }
        // First 1.2s: echo only so room path converges; last 0.8s: singer enters at 440 Hz.
        let vocal_start = 57_600usize;
        let mut mic_l = vec![0.0f32; total];
        for i in 0..total {
            let echo = if i >= 300 {
                0.5 * speaker_ref[i - 300]
            } else {
                0.0
            };
            let vocal = if i >= vocal_start {
                (TAU * 440.0 * i as f32 / sr as f32).sin() * 0.35
            } else {
                0.0
            };
            mic_l[i] = echo + vocal;
        }
        let mut mic_r = mic_l.clone();
        for start in (0..total).step_by(256) {
            let end = (start + 256).min(total);
            af.process_block(
                &mut mic_l[start..end],
                &mut mic_r[start..end],
                Some(&speaker_ref[start..end]),
            );
        }
        // Singer's 440 Hz fundamental must survive cleanly during double-talk.
        let vocal_tail = &mic_l[vocal_start + 8_000..];
        let vocal_mag = dft_mag(vocal_tail, 440.0, sr as f32);
        assert!(
            vocal_mag > 0.25,
            "near-end singing must survive double-talk AEC cleanly, got {vocal_mag}"
        );
    }

    #[test]
    fn closed_loop_speaker_feedback_stays_stabilized_and_never_blows_up() {
        // Real acoustic speaker-room feedback loop: broadband room coupling (0.55x) plus
        // a resonant speaker/room mode at 1800 Hz (+7.5 dB, Q=8 -> open-loop peak ~1.3x > 1.0).
        let run_room_loop = |anti_feedback_on: bool| -> f32 {
            let sr = 48_000u32;
            let delay = 320usize;
            let mut af = AntiFeedbackProcessor::new(sr);
            af.set_config(
                &AntiFeedbackConfig {
                    enabled: anti_feedback_on,
                    strength: 0.9,
                    freq_shift_hz: 4.5,
                    echo_cancel: false,
                    low_latency_mic: true,
                },
                sr,
            );
            let mut room_resonance = Biquad::with_coefficients(BiquadCoefficients::peaking(
                1_800.0, 7.5, 8.0, sr as f32,
            ));
            let mut room_buf = vec![0.0f32; delay];
            let mut room_pos = 0usize;
            let mut l = [0.0f32; 256];
            let mut r = [0.0f32; 256];
            let mut tail_peak = 0.0f32;

            for block in 0..240 {
                for j in 0..256 {
                    let global = block * 256 + j;
                    let excite = if global < 120 {
                        (TAU * 1_800.0 * global as f32 / sr as f32).sin() * 0.12
                    } else {
                        0.0
                    };
                    let fb = room_resonance.process(room_buf[room_pos] * 0.55);
                    let mic = (excite + fb).clamp(-2.0, 2.0);
                    l[j] = mic;
                    r[j] = mic;
                    room_pos = (room_pos + 1) % delay;
                }
                af.process_block(&mut l, &mut r, None);
                let write_start = (room_pos + delay - (256 % delay)) % delay;
                for (j, &sample) in l.iter().enumerate() {
                    let idx = (write_start + j) % delay;
                    room_buf[idx] = sample;
                    if block >= 200 {
                        tail_peak = tail_peak.max(sample.abs());
                    }
                }
            }
            tail_peak
        };

        let unprotected_peak = run_room_loop(false);
        let protected_peak = run_room_loop(true);
        assert!(
            unprotected_peak > 1.5,
            "baseline room loop must actually howl without anti-feedback, got {unprotected_peak}"
        );
        assert!(
            protected_peak.is_finite() && protected_peak < 0.05,
            "anti-feedback must stabilize resonant speaker howling (baseline={unprotected_peak}, protected={protected_peak})"
        );
    }

    #[test]
    fn lazy_buffers_allocate_on_enable_and_free_on_disable() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        assert!(af.aec.is_none() && af.notches.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: false,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: true,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_some());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                echo_cancel: false,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_some() && af.aec.is_none());

        af.set_config(
            &AntiFeedbackConfig {
                enabled: false,
                echo_cancel: true,
                ..Default::default()
            },
            48_000,
        );
        assert!(af.notches.is_none() && af.aec.is_none());
        af.reset();
        assert!(af.notches.is_none() && af.aec.is_none());
    }

    #[test]
    fn non_finite_and_extreme_inputs_stay_finite() {
        let mut af = AntiFeedbackProcessor::new(48_000);
        af.set_config(
            &AntiFeedbackConfig {
                enabled: true,
                strength: 1.0,
                freq_shift_hz: 5.0,
                echo_cancel: true,
                low_latency_mic: true,
            },
            48_000,
        );
        let mut l = vec![f32::NAN, f32::INFINITY, -f32::INFINITY, 1e12, -1e12, 1e-30];
        let mut r = vec![f32::INFINITY, f32::NAN, 1e-30, -1e12, 1e12, 0.25];
        let spk = vec![f32::NAN, 1e9, f32::INFINITY, -0.5, 0.5, 0.0];
        for _ in 0..40 {
            af.process_block(&mut l, &mut r, Some(&spk));
            assert!(l.iter().chain(&r).all(|x| x.is_finite()));
        }
    }
}
