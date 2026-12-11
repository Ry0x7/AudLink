//! Zero-allocation 32-band logarithmic real-time FFT spectrum analyzer (`20 Hz` – `20 kHz`).
//!
//! Uses a pre-allocated 1024-point Hann-windowed radix-2 Cooley-Tukey FFT with
//! precomputed twiddle tables so `push_stereo` and `compute_bands` perform zero
//! heap allocations and zero trig calls on the real-time audio thread.

use std::f32::consts::PI;

use crate::domain::models::{SpectrumData, SPECTRUM_BANDS, SPECTRUM_FLOOR_DB};

use super::biquad::sanitize_sample;

pub const FFT_SIZE: usize = 1024;
const FFT_HALF: usize = FFT_SIZE / 2;
const MIN_FREQ_HZ: f32 = 20.0;
const MAX_FREQ_HZ: f32 = 20_000.0;

const ATTACK_ALPHA: f32 = 0.65;
const RELEASE_ALPHA: f32 = 0.22;
const PEAK_HOLD_FRAMES: u8 = 12;
const PEAK_DECAY_DB: f32 = 0.8;

/// Center frequency (Hz) of log-spaced band `b` in `0..SPECTRUM_BANDS` (`20 Hz` – `20 kHz`).
pub fn band_center_hz(band: usize) -> f32 {
    let idx = band.min(SPECTRUM_BANDS - 1) as f32;
    let ratio = (MAX_FREQ_HZ / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
    MIN_FREQ_HZ * ratio.powf(idx + 0.5)
}

fn compute_band_edges(sample_rate: u32) -> [(usize, usize); SPECTRUM_BANDS] {
    let sr = sample_rate.max(1) as f32;
    let df = sr / FFT_SIZE as f32;
    let max_bin = FFT_HALF - 1;
    let ratio = (MAX_FREQ_HZ / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
    let mut edges = [(1usize, 1usize); SPECTRUM_BANDS];
    for (b, slot) in edges.iter_mut().enumerate() {
        let f_lo = MIN_FREQ_HZ * ratio.powi(b as i32);
        let f_hi = MIN_FREQ_HZ * ratio.powi(b as i32 + 1);
        let lo = (f_lo / df).floor().max(1.0) as usize;
        let hi = (f_hi / df).ceil().max(1.0) as usize;
        let lo = lo.clamp(1, max_bin);
        let hi = hi.clamp(lo, max_bin);
        *slot = (lo, hi);
    }
    edges
}

/// Pre-allocated 1024-point FFT spectrum analyzer producing 32 log-spaced dBFS bands.
#[derive(Debug, Clone)]
pub struct SpectrumAnalyzer {
    sample_rate: u32,
    ring: [f32; FFT_SIZE],
    write_pos: usize,
    samples_since_fft: usize,
    window: [f32; FFT_SIZE],
    cos_twiddle: [f32; FFT_HALF],
    sin_twiddle: [f32; FFT_HALF],
    fft_re: [f32; FFT_SIZE],
    fft_im: [f32; FFT_SIZE],
    band_edges: [(usize, usize); SPECTRUM_BANDS],
    bands_db: [f32; SPECTRUM_BANDS],
    peaks_db: [f32; SPECTRUM_BANDS],
    peak_hold: [u8; SPECTRUM_BANDS],
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new(48_000)
    }
}

impl SpectrumAnalyzer {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(1);
        let mut window = [0.0f32; FFT_SIZE];
        let denom = (FFT_SIZE - 1) as f32;
        for (i, w) in window.iter_mut().enumerate() {
            *w = 0.5 * (1.0 - (2.0 * PI * i as f32 / denom).cos());
        }
        let mut cos_twiddle = [0.0f32; FFT_HALF];
        let mut sin_twiddle = [0.0f32; FFT_HALF];
        for k in 0..FFT_HALF {
            let angle = 2.0 * PI * k as f32 / FFT_SIZE as f32;
            cos_twiddle[k] = angle.cos();
            sin_twiddle[k] = angle.sin();
        }
        Self {
            sample_rate: sr,
            ring: [0.0; FFT_SIZE],
            write_pos: 0,
            samples_since_fft: 0,
            window,
            cos_twiddle,
            sin_twiddle,
            fft_re: [0.0; FFT_SIZE],
            fft_im: [0.0; FFT_SIZE],
            band_edges: compute_band_edges(sr),
            bands_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
            peaks_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
            peak_hold: [0; SPECTRUM_BANDS],
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(1);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.band_edges = compute_band_edges(sr);
        }
    }

    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.samples_since_fft = 0;
        self.bands_db.fill(SPECTRUM_FLOOR_DB);
        self.peaks_db.fill(SPECTRUM_FLOOR_DB);
        self.peak_hold.fill(0);
    }

    /// Appends one stereo sample (mono-summed and sanitized) into the ring buffer.
    #[inline]
    pub fn push_stereo(&mut self, left: f32, right: f32) {
        let m = 0.5 * (sanitize_sample(left) + sanitize_sample(right));
        self.ring[self.write_pos] = m;
        self.write_pos = (self.write_pos + 1) & (FFT_SIZE - 1);
        self.samples_since_fft = self.samples_since_fft.saturating_add(1);
    }

    /// Appends a stereo block into the ring buffer.
    #[inline]
    pub fn push_block(&mut self, left: &[f32], right: &[f32]) {
        for (&l, &r) in left.iter().zip(right) {
            self.push_stereo(l, r);
        }
    }

    /// Runs a hop-gated FFT update (every >= `hop` samples) so tiny buffers stay cheap.
    pub fn update_if_ready(&mut self, hop: usize) {
        if self.samples_since_fft >= hop.max(1) {
            let mut tmp = [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS];
            self.compute_bands(&mut tmp);
        }
    }

    /// Computes 32 log-spaced bands in dBFS (`[-72.0, 0.0]`) into `out` (zero allocations).
    pub fn compute_bands(&mut self, out: &mut [f32; SPECTRUM_BANDS]) {
        self.samples_since_fft = 0;

        // Load ring in chronological order with Hann window applied.
        let start = self.write_pos;
        for i in 0..FFT_SIZE {
            let s = self.ring[(start + i) & (FFT_SIZE - 1)];
            self.fft_re[i] = sanitize_sample(s * self.window[i]);
            self.fft_im[i] = 0.0;
        }

        self.fft_in_place();

        // Coherent gain of Hann window is 0.5; single-sided sine magnitude is N/4 -> scale = 4/N.
        let scale = 4.0 / FFT_SIZE as f32;
        for b in 0..SPECTRUM_BANDS {
            let (lo, hi) = self.band_edges[b];
            let mut max_mag_sq = 0.0f32;
            for bin in lo..=hi {
                let re = self.fft_re[bin];
                let im = self.fft_im[bin];
                let m2 = re * re + im * im;
                if m2.is_finite() && m2 > max_mag_sq {
                    max_mag_sq = m2;
                }
            }
            let mag = max_mag_sq.sqrt() * scale;
            let raw_db = if mag > 1e-6 {
                (20.0 * mag.log10()).clamp(SPECTRUM_FLOOR_DB, 0.0)
            } else {
                SPECTRUM_FLOOR_DB
            };

            let cur = self.bands_db[b];
            let alpha = if raw_db > cur {
                ATTACK_ALPHA
            } else {
                RELEASE_ALPHA
            };
            let mut next = cur + alpha * (raw_db - cur);
            if !next.is_finite()
                || (raw_db <= SPECTRUM_FLOOR_DB + 0.01 && next <= SPECTRUM_FLOOR_DB + 0.25)
            {
                next = SPECTRUM_FLOOR_DB;
            }
            next = next.clamp(SPECTRUM_FLOOR_DB, 0.0);
            self.bands_db[b] = next;

            if next >= self.peaks_db[b] {
                self.peaks_db[b] = next;
                self.peak_hold[b] = PEAK_HOLD_FRAMES;
            } else if self.peak_hold[b] > 0 {
                self.peak_hold[b] -= 1;
            } else {
                self.peaks_db[b] = (self.peaks_db[b] - PEAK_DECAY_DB)
                    .max(next)
                    .max(SPECTRUM_FLOOR_DB);
            }
            out[b] = next;
        }
    }

    pub fn snapshot(&self) -> SpectrumData {
        SpectrumData {
            bands_db: self.bands_db,
            peaks_db: self.peaks_db,
        }
    }

    /// In-place radix-2 Cooley-Tukey decimation-in-time FFT.
    fn fft_in_place(&mut self) {
        // Bit-reversal permutation.
        let mut j = 0usize;
        for i in 1..FFT_SIZE {
            let mut bit = FFT_SIZE >> 1;
            while j & bit != 0 {
                j ^= bit;
                bit >>= 1;
            }
            j ^= bit;
            if i < j {
                self.fft_re.swap(i, j);
                self.fft_im.swap(i, j);
            }
        }

        // Butterfly stages.
        let mut len = 2usize;
        while len <= FFT_SIZE {
            let half = len >> 1;
            let stride = FFT_SIZE / len;
            let mut start = 0usize;
            while start < FFT_SIZE {
                for k in 0..half {
                    let tw = k * stride;
                    let wr = self.cos_twiddle[tw];
                    let wi = -self.sin_twiddle[tw];
                    let u = start + k;
                    let v = u + half;
                    let tr = wr * self.fft_re[v] - wi * self.fft_im[v];
                    let ti = wr * self.fft_im[v] + wi * self.fft_re[v];
                    self.fft_re[v] = self.fft_re[u] - tr;
                    self.fft_im[v] = self.fft_im[u] - ti;
                    self.fft_re[u] += tr;
                    self.fft_im[u] += ti;
                }
                start += len;
            }
            len <<= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sine_1khz_peaks_in_1khz_log_band_and_silence_stays_at_floor() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        let mut bands = [0.0f32; SPECTRUM_BANDS];

        // Pure silence settles cleanly at -72 dBFS with no NaN/Inf.
        for _ in 0..FFT_SIZE {
            analyzer.push_stereo(0.0, 0.0);
        }
        analyzer.compute_bands(&mut bands);
        assert!(bands.iter().all(|&b| b == SPECTRUM_FLOOR_DB));

        // Feed full-scale 1 kHz sine wave for multiple windows so smoothing converges.
        for frame in 0..8 {
            for i in 0..FFT_SIZE {
                let t = (frame * FFT_SIZE + i) as f32 / sr as f32;
                let s = (2.0 * PI * 1_000.0 * t).sin();
                analyzer.push_stereo(s, s);
            }
            analyzer.compute_bands(&mut bands);
        }

        let (peak_band, &peak_db) = bands
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        let center_hz = band_center_hz(peak_band);
        assert!(
            (850.0..=1_200.0).contains(&center_hz),
            "1 kHz sine peaked at band {peak_band} ({center_hz:.1} Hz)"
        );
        assert!(
            peak_db > -6.0 && peak_db <= 0.0,
            "1 kHz peak expected near 0 dBFS, got {peak_db:.2} dB"
        );
        // Far bands (e.g. 100 Hz and 12 kHz) must stay far below the 1 kHz peak.
        assert!(bands[4] < -40.0, "low band leaked: {}", bands[4]);
        assert!(bands[28] < -40.0, "high band leaked: {}", bands[28]);

        // Peak-hold tracks peak_db and stays >= bands_db.
        let snap = analyzer.snapshot();
        assert!(snap.peaks_db[peak_band] >= snap.bands_db[peak_band]);

        // NaN / Inf inputs never poison spectrum output.
        for _ in 0..FFT_SIZE {
            analyzer.push_stereo(f32::NAN, f32::INFINITY);
        }
        analyzer.compute_bands(&mut bands);
        assert!(bands
            .iter()
            .chain(&analyzer.snapshot().peaks_db)
            .all(|v| v.is_finite() && *v >= SPECTRUM_FLOOR_DB && *v <= 0.0));
    }
}
