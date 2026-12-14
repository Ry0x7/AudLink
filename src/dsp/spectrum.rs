//! Zero-allocation 32-band logarithmic real-time FFT spectrum analyzer (`20 Hz` – `20 kHz`).
//!
//! Uses a pre-allocated 2048-point Hann-windowed radix-2 Cooley-Tukey FFT with
//! precomputed twiddle tables, fractional-bin low-end interpolation, and time-constant
//! (`dt`-based) ballistic attack/release + gravity peak-hold so `push_stereo` and
//! `compute_bands` perform zero heap allocations and zero trig calls on the audio thread.

use std::f32::consts::PI;

use crate::domain::models::{SpectrumData, SPECTRUM_BANDS, SPECTRUM_FLOOR_DB};

use super::biquad::sanitize_sample;

pub const FFT_SIZE: usize = 2048;
const FFT_HALF: usize = FFT_SIZE / 2;
const MIN_FREQ_HZ: f32 = 20.0;
const MAX_FREQ_HZ: f32 = 20_000.0;

/// Snappy yet non-jittery exponential attack time constant (~20 ms).
const ATTACK_TAU_SEC: f32 = 0.020;
/// Smooth liquid studio exponential release time constant (~190 ms).
const RELEASE_TAU_SEC: f32 = 0.190;
/// Peak-hold dwell duration before gravity falloff (~420 ms).
const PEAK_HOLD_SEC: f32 = 0.420;
/// Initial peak falloff speed (dB/s) once dwell expires.
const PEAK_MIN_FALL_DB_PER_SEC: f32 = 12.0;
/// Gravity acceleration applied to falling peaks (dB/s²).
const PEAK_GRAVITY_DB_PER_SEC2: f32 = 55.0;
/// Maximum peak falloff speed (dB/s).
const PEAK_MAX_FALL_DB_PER_SEC: f32 = 52.0;

/// Center frequency (Hz) of log-spaced band `b` in `0..SPECTRUM_BANDS` (`20 Hz` – `20 kHz`).
pub fn band_center_hz(band: usize) -> f32 {
    let idx = band.min(SPECTRUM_BANDS - 1) as f32;
    let ratio = (MAX_FREQ_HZ / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
    MIN_FREQ_HZ * ratio.powf(idx + 0.5)
}

fn compute_band_bin_ranges(sample_rate: u32) -> [(f32, f32); SPECTRUM_BANDS] {
    let sr = sample_rate.max(1) as f32;
    let df = sr / FFT_SIZE as f32;
    let max_bin = (FFT_HALF - 1) as f32;
    let ratio = (MAX_FREQ_HZ / MIN_FREQ_HZ).powf(1.0 / SPECTRUM_BANDS as f32);
    let mut ranges = [(1.0f32, 1.0f32); SPECTRUM_BANDS];
    for (b, slot) in ranges.iter_mut().enumerate() {
        let f_lo = MIN_FREQ_HZ * ratio.powi(b as i32);
        let f_hi = MIN_FREQ_HZ * ratio.powi(b as i32 + 1);
        let lo = (f_lo / df).clamp(1.0, max_bin);
        let hi = (f_hi / df).clamp(lo, max_bin);
        *slot = (lo, hi);
    }
    ranges
}

/// Pre-allocated 2048-point FFT spectrum analyzer producing 32 log-spaced dBFS bands.
#[derive(Debug, Clone)]
pub struct SpectrumAnalyzer {
    sample_rate: u32,
    ring: [f32; FFT_SIZE],
    write_pos: usize,
    samples_since_fft: usize,
    quiet_samples: usize,
    window: [f32; FFT_SIZE],
    cos_twiddle: [f32; FFT_HALF],
    sin_twiddle: [f32; FFT_HALF],
    fft_re: [f32; FFT_SIZE],
    fft_im: [f32; FFT_SIZE],
    band_ranges: [(f32, f32); SPECTRUM_BANDS],
    bands_db: [f32; SPECTRUM_BANDS],
    peaks_db: [f32; SPECTRUM_BANDS],
    peak_hold_sec: [f32; SPECTRUM_BANDS],
    peak_vel_db_s: [f32; SPECTRUM_BANDS],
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
            quiet_samples: FFT_SIZE,
            window,
            cos_twiddle,
            sin_twiddle,
            fft_re: [0.0; FFT_SIZE],
            fft_im: [0.0; FFT_SIZE],
            band_ranges: compute_band_bin_ranges(sr),
            bands_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
            peaks_db: [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS],
            peak_hold_sec: [0.0; SPECTRUM_BANDS],
            peak_vel_db_s: [0.0; SPECTRUM_BANDS],
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        let sr = sample_rate.max(1);
        if sr != self.sample_rate {
            self.sample_rate = sr;
            self.band_ranges = compute_band_bin_ranges(sr);
        }
    }

    pub fn reset(&mut self) {
        self.ring.fill(0.0);
        self.write_pos = 0;
        self.samples_since_fft = 0;
        self.quiet_samples = FFT_SIZE;
        self.bands_db.fill(SPECTRUM_FLOOR_DB);
        self.peaks_db.fill(SPECTRUM_FLOOR_DB);
        self.peak_hold_sec.fill(0.0);
        self.peak_vel_db_s.fill(0.0);
    }

    /// True when the input ring and all spectrum bars/peaks have settled at the noise floor.
    pub fn is_settled_floor(&self) -> bool {
        self.quiet_samples >= FFT_SIZE
            && self.bands_db.iter().all(|&b| b <= SPECTRUM_FLOOR_DB)
            && self.peaks_db.iter().all(|&p| p <= SPECTRUM_FLOOR_DB)
    }

    /// Appends one stereo sample (mono-summed and sanitized) into the ring buffer.
    #[inline]
    pub fn push_stereo(&mut self, left: f32, right: f32) {
        let m = 0.5 * (sanitize_sample(left) + sanitize_sample(right));
        self.ring[self.write_pos] = m;
        self.write_pos = (self.write_pos + 1) & (FFT_SIZE - 1);
        self.samples_since_fft = self.samples_since_fft.saturating_add(1);
        if m == 0.0 {
            self.quiet_samples = self.quiet_samples.saturating_add(1).min(FFT_SIZE);
        } else {
            self.quiet_samples = 0;
        }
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
            if self.is_settled_floor() {
                self.samples_since_fft = 0;
                return;
            }
            let mut tmp = [SPECTRUM_FLOOR_DB; SPECTRUM_BANDS];
            self.compute_bands(&mut tmp);
        }
    }

    #[inline]
    fn bin_mag(&self, bin: usize) -> f32 {
        let re = self.fft_re[bin];
        let im = self.fft_im[bin];
        let m2 = re * re + im * im;
        if m2.is_finite() && m2 > 0.0 {
            m2.sqrt()
        } else {
            0.0
        }
    }

    /// Computes 32 log-spaced bands in dBFS (`[-72.0, 0.0]`) into `out` (zero allocations).
    pub fn compute_bands(&mut self, out: &mut [f32; SPECTRUM_BANDS]) {
        let elapsed_samples = if self.samples_since_fft > 0 {
            self.samples_since_fft
        } else {
            FFT_SIZE / 4
        };
        let dt = (elapsed_samples as f32 / self.sample_rate.max(1) as f32).clamp(0.002, 0.25);
        self.samples_since_fft = 0;

        // Subtract block DC mean before Hann windowing so mic/bus DC offsets never leak into the
        // 20–30 Hz sub-bass bars.
        let start = self.write_pos;
        let mut dc_sum = 0.0f32;
        for i in 0..FFT_SIZE {
            dc_sum += self.ring[(start + i) & (FFT_SIZE - 1)];
        }
        let dc_mean = sanitize_sample(dc_sum / FFT_SIZE as f32);
        for i in 0..FFT_SIZE {
            let s = self.ring[(start + i) & (FFT_SIZE - 1)] - dc_mean;
            self.fft_re[i] = sanitize_sample(s * self.window[i]);
            self.fft_im[i] = 0.0;
        }

        self.fft_in_place();

        let attack_alpha = 1.0 - (-dt / ATTACK_TAU_SEC).exp();
        let release_alpha = 1.0 - (-dt / RELEASE_TAU_SEC).exp();

        // Coherent gain of Hann window is 0.5; single-sided sine magnitude is N/4 -> scale = 4/N.
        let scale = 4.0 / FFT_SIZE as f32;
        let max_bin = FFT_HALF - 1;
        for b in 0..SPECTRUM_BANDS {
            let (lo_f, hi_f) = self.band_ranges[b];
            let raw_mag = if hi_f - lo_f <= 1.25 {
                // Narrow sub-bass/low bands: interpolate between adjacent bins so adjacent bars
                // vary smoothly instead of flickering in identical stepped blocks.
                let center = 0.5 * (lo_f + hi_f);
                let i0 = (center.floor() as usize).clamp(1, max_bin);
                let i1 = (i0 + 1).min(max_bin);
                let frac = (center - i0 as f32).clamp(0.0, 1.0);
                let m0 = self.bin_mag(i0);
                let m1 = self.bin_mag(i1);
                m0 + (m1 - m0) * frac
            } else {
                let lo = (lo_f.floor() as usize).clamp(1, max_bin);
                let hi = (hi_f.ceil() as usize).clamp(lo, max_bin);
                let mut max_mag_sq = 0.0f32;
                let mut sum_mag_sq = 0.0f32;
                let mut count = 0u32;
                for bin in lo..=hi {
                    let re = self.fft_re[bin];
                    let im = self.fft_im[bin];
                    let m2 = re * re + im * im;
                    if m2.is_finite() && m2 > 0.0 {
                        if m2 > max_mag_sq {
                            max_mag_sq = m2;
                        }
                        sum_mag_sq += m2;
                    }
                    count += 1;
                }
                let peak_m = max_mag_sq.sqrt();
                let rms_m = if count > 0 {
                    (sum_mag_sq / count as f32).sqrt()
                } else {
                    0.0
                };
                // Blend peak (preserves pure-tone accuracy) with band RMS (tames spiky bin jitter).
                0.80 * peak_m + 0.20 * rms_m
            };

            let mag = raw_mag * scale;
            let raw_db = if mag > 1e-6 {
                (20.0 * mag.log10()).clamp(SPECTRUM_FLOOR_DB, 0.0)
            } else {
                SPECTRUM_FLOOR_DB
            };

            let cur = self.bands_db[b];
            let alpha = if raw_db > cur {
                attack_alpha
            } else {
                release_alpha
            };
            let mut next = cur + alpha * (raw_db - cur);
            if !next.is_finite()
                || (raw_db <= SPECTRUM_FLOOR_DB + 0.01 && next <= SPECTRUM_FLOOR_DB + 0.25)
            {
                next = SPECTRUM_FLOOR_DB;
            }
            next = next.clamp(SPECTRUM_FLOOR_DB, 0.0);
            self.bands_db[b] = next;

            if next >= self.peaks_db[b] && next > SPECTRUM_FLOOR_DB {
                self.peaks_db[b] = next;
                self.peak_hold_sec[b] = PEAK_HOLD_SEC;
                self.peak_vel_db_s[b] = 0.0;
            } else if self.peak_hold_sec[b] > 0.0 {
                self.peak_hold_sec[b] = (self.peak_hold_sec[b] - dt).max(0.0);
            } else if self.peaks_db[b] > SPECTRUM_FLOOR_DB {
                let vel = (self.peak_vel_db_s[b].max(PEAK_MIN_FALL_DB_PER_SEC)
                    + PEAK_GRAVITY_DB_PER_SEC2 * dt)
                    .min(PEAK_MAX_FALL_DB_PER_SEC);
                self.peak_vel_db_s[b] = vel;
                let mut next_peak = (self.peaks_db[b] - vel * dt)
                    .max(next)
                    .max(SPECTRUM_FLOOR_DB);
                if next_peak <= SPECTRUM_FLOOR_DB + 0.05 && next <= SPECTRUM_FLOOR_DB {
                    next_peak = SPECTRUM_FLOOR_DB;
                    self.peak_vel_db_s[b] = 0.0;
                }
                self.peaks_db[b] = next_peak;
            } else {
                self.peaks_db[b] = SPECTRUM_FLOOR_DB;
                self.peak_vel_db_s[b] = 0.0;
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

    #[test]
    fn overlapping_hops_smooth_decay_and_gravity_peaks_settle_to_floor() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        let hop = 512usize;

        // Drive a 250 Hz tone using 75%-overlapping 512-sample hops (~10.7 ms each).
        for h in 0..16 {
            for i in 0..hop {
                let t = (h * hop + i) as f32 / sr as f32;
                let s = (2.0 * PI * 250.0 * t).sin() * 0.5;
                analyzer.push_stereo(s, s);
            }
            analyzer.update_if_ready(hop);
        }
        let active = analyzer.snapshot();
        let (peak_band, &peak_db) = active
            .bands_db
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(b.1).unwrap())
            .unwrap();
        assert!(
            peak_db > -20.0,
            "250 Hz tone should register strongly: {peak_db}"
        );

        // Feed ~180 ms of silence: peak-hold stays held (420 ms dwell), while bar decays smoothly.
        let mut prev_bar = peak_db;
        for _ in 0..16 {
            for _ in 0..hop {
                analyzer.push_stereo(0.0, 0.0);
            }
            analyzer.update_if_ready(hop);
            let s = analyzer.snapshot();
            assert!(
                s.bands_db[peak_band] <= prev_bar + 0.05,
                "bar should decay smoothly on silence"
            );
            prev_bar = s.bands_db[peak_band];
        }
        let mid = analyzer.snapshot();
        assert!(
            (mid.peaks_db[peak_band] - active.peaks_db[peak_band]).abs() < 0.01,
            "peak cap must hold steady during dwell window"
        );
        assert!(mid.bands_db[peak_band] < peak_db - 4.0);

        // Feed another 3 seconds of silence: both bars and peaks settle cleanly to exact floor.
        for _ in 0..280 {
            for _ in 0..hop {
                analyzer.push_stereo(0.0, 0.0);
            }
            analyzer.update_if_ready(hop);
        }
        let settled = analyzer.snapshot();
        assert!(settled.bands_db.iter().all(|&v| v == SPECTRUM_FLOOR_DB));
        assert!(settled.peaks_db.iter().all(|&v| v == SPECTRUM_FLOOR_DB));
    }

    #[test]
    fn is_settled_floor_tracks_ring_and_peak_decay() {
        let sr = 48_000u32;
        let mut analyzer = SpectrumAnalyzer::new(sr);
        assert!(analyzer.is_settled_floor());

        for i in 0..512 {
            let s = (2.0 * PI * 1_000.0 * i as f32 / sr as f32).sin() * 0.5;
            analyzer.push_stereo(s, s);
        }
        analyzer.update_if_ready(512);
        assert!(!analyzer.is_settled_floor());

        // Still decaying after a short silence window (< dwell + gravity fall).
        for _ in 0..4 {
            for _ in 0..512 {
                analyzer.push_stereo(0.0, 0.0);
            }
            analyzer.update_if_ready(512);
        }
        assert!(!analyzer.is_settled_floor());

        // After ~3 seconds of silence, bars and peaks settle cleanly to floor.
        for _ in 0..280 {
            for _ in 0..512 {
                analyzer.push_stereo(0.0, 0.0);
            }
            analyzer.update_if_ready(512);
        }
        assert!(analyzer.is_settled_floor());
        let snap = analyzer.snapshot();
        assert!(snap.bands_db.iter().all(|&v| v == SPECTRUM_FLOOR_DB));
        assert!(snap.peaks_db.iter().all(|&v| v == SPECTRUM_FLOOR_DB));

        // Subsequent silent hops stay settled without perturbing output.
        for _ in 0..512 {
            analyzer.push_stereo(0.0, 0.0);
        }
        analyzer.update_if_ready(512);
        assert!(analyzer.is_settled_floor());
    }
}
