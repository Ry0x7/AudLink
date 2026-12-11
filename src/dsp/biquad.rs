//! RBJ Audio EQ Cookbook biquads (Direct Form II Transposed), denormal/non-finite hardened.

/// Flush subnormals to zero and map non-finite samples to silence.
#[inline]
pub fn sanitize_sample(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < 1e-20 {
        0.0
    } else {
        x
    }
}

fn sanitize_param(x: f32, fallback: f32) -> f32 {
    if x.is_finite() {
        x
    } else {
        fallback
    }
}

/// Normalized biquad coefficients (`a0 == 1`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BiquadCoefficients {
    pub b0: f32,
    pub b1: f32,
    pub b2: f32,
    pub a1: f32,
    pub a2: f32,
}

impl BiquadCoefficients {
    pub const IDENTITY: Self = Self {
        b0: 1.0,
        b1: 0.0,
        b2: 0.0,
        a1: 0.0,
        a2: 0.0,
    };

    fn from_raw(b0: f32, b1: f32, b2: f32, a0: f32, a1: f32, a2: f32) -> Self {
        let a0 = if a0.is_finite() && a0.abs() > 1e-12 {
            a0
        } else {
            1.0
        };
        let inv = 1.0 / a0;
        Self {
            b0: sanitize_param(b0 * inv, 0.0),
            b1: sanitize_param(b1 * inv, 0.0),
            b2: sanitize_param(b2 * inv, 0.0),
            a1: sanitize_param(a1 * inv, 0.0),
            a2: sanitize_param(a2 * inv, 0.0),
        }
    }

    pub fn high_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        Self::from_raw(
            (1.0 + cos) / 2.0,
            -(1.0 + cos),
            (1.0 + cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    pub fn low_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let _ = w0;
        Self::from_raw(
            (1.0 - cos) / 2.0,
            1.0 - cos,
            (1.0 - cos) / 2.0,
            1.0 + alpha,
            -2.0 * cos,
            1.0 - alpha,
        )
    }

    /// Constant 0 dB peak-gain band-pass (RBJ), used as a sidechain detector.
    pub fn band_pass(freq_hz: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        Self::from_raw(alpha, 0.0, -alpha, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
    }

    /// Exact magnitude response `|H(e^jw)|` in dB at `freq_hz` (control rate, f64 math).
    pub fn magnitude_db(&self, freq_hz: f32, sample_rate: f32) -> f32 {
        let w = 2.0 * std::f64::consts::PI * f64::from(freq_hz) / f64::from(sample_rate);
        let (c1, s1, c2, s2) = (w.cos(), w.sin(), (2.0 * w).cos(), (2.0 * w).sin());
        let (b0, b1, b2) = (f64::from(self.b0), f64::from(self.b1), f64::from(self.b2));
        let (a1, a2) = (f64::from(self.a1), f64::from(self.a2));
        let num_re = b0 + b1 * c1 + b2 * c2;
        let num_im = -(b1 * s1 + b2 * s2);
        let den_re = 1.0 + a1 * c1 + a2 * c2;
        let den_im = -(a1 * s1 + a2 * s2);
        let num = num_re * num_re + num_im * num_im;
        let den = (den_re * den_re + den_im * den_im).max(1e-300);
        (10.0 * (num / den).max(1e-30).log10()) as f32
    }

    pub fn peaking(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let a = 10.0_f32.powf(sanitize_param(gain_db, 0.0) / 40.0);
        Self::from_raw(
            1.0 + alpha * a,
            -2.0 * cos,
            1.0 - alpha * a,
            1.0 + alpha / a,
            -2.0 * cos,
            1.0 - alpha / a,
        )
    }

    pub fn low_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let a = 10.0_f32.powf(sanitize_param(gain_db, 0.0) / 40.0);
        let sq = 2.0 * a.sqrt() * alpha;
        Self::from_raw(
            a * ((a + 1.0) - (a - 1.0) * cos + sq),
            2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
            a * ((a + 1.0) - (a - 1.0) * cos - sq),
            (a + 1.0) + (a - 1.0) * cos + sq,
            -2.0 * ((a - 1.0) + (a + 1.0) * cos),
            (a + 1.0) + (a - 1.0) * cos - sq,
        )
    }

    pub fn high_shelf(freq_hz: f32, gain_db: f32, q: f32, sample_rate: f32) -> Self {
        let (_w0, alpha, cos) = cookbook(freq_hz, q, sample_rate);
        let a = 10.0_f32.powf(sanitize_param(gain_db, 0.0) / 40.0);
        let sq = 2.0 * a.sqrt() * alpha;
        Self::from_raw(
            a * ((a + 1.0) + (a - 1.0) * cos + sq),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
            a * ((a + 1.0) + (a - 1.0) * cos - sq),
            (a + 1.0) - (a - 1.0) * cos + sq,
            2.0 * ((a - 1.0) - (a + 1.0) * cos),
            (a + 1.0) - (a - 1.0) * cos - sq,
        )
    }
}

fn cookbook(freq_hz: f32, q: f32, sample_rate: f32) -> (f32, f32, f32) {
    let sr = if sample_rate.is_finite() && sample_rate > 0.0 {
        sample_rate
    } else {
        48_000.0
    };
    let f = sanitize_param(freq_hz, 1000.0).clamp(10.0, sr * 0.45);
    let q = sanitize_param(q, 0.707).clamp(0.05, 20.0);
    let w0 = 2.0 * std::f32::consts::PI * f / sr;
    (w0, w0.sin() / (2.0 * q), w0.cos())
}

/// One DF-II transposed biquad voice. State is preserved across coefficient updates.
#[derive(Debug, Clone, Copy)]
pub struct Biquad {
    coeff: BiquadCoefficients,
    z1: f32,
    z2: f32,
}

impl Default for Biquad {
    fn default() -> Self {
        Self::new()
    }
}

impl Biquad {
    pub const fn new() -> Self {
        Self {
            coeff: BiquadCoefficients::IDENTITY,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn with_coefficients(coeff: BiquadCoefficients) -> Self {
        Self {
            coeff,
            z1: 0.0,
            z2: 0.0,
        }
    }

    pub fn set_coefficients(&mut self, coeff: BiquadCoefficients) {
        self.coeff = coeff;
    }

    pub fn coefficients(&self) -> BiquadCoefficients {
        self.coeff
    }

    pub fn reset(&mut self) {
        self.z1 = 0.0;
        self.z2 = 0.0;
    }

    #[inline]
    pub fn process(&mut self, x: f32) -> f32 {
        let x = sanitize_sample(x);
        let c = self.coeff;
        let y = sanitize_sample(c.b0 * x + self.z1);
        let z1 = sanitize_sample(c.b1 * x - c.a1 * y + self.z2);
        let z2 = sanitize_sample(c.b2 * x - c.a2 * y);
        // Hardening: a sanitized boundary can never carry NaN/Inf forward.
        self.z1 = if y == 0.0 && !x.is_finite() { 0.0 } else { z1 };
        self.z2 = z2;
        if !self.z1.is_finite() {
            self.z1 = 0.0;
        }
        if !self.z2.is_finite() {
            self.z2 = 0.0;
        }
        y
    }

    #[inline]
    pub fn process_block(&mut self, block: &mut [f32]) {
        for s in block.iter_mut() {
            *s = self.process(*s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rms_mag(samples: &[f32]) -> f32 {
        (samples.iter().map(|x| x * x).sum::<f32>() / samples.len() as f32).sqrt()
    }

    fn sine(freq: f32, sr: f32, n: usize) -> Vec<f32> {
        (0..n)
            .map(|i| (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin() * 0.5)
            .collect()
    }

    #[test]
    fn hpf_attenuates_dc_and_low_freq() {
        let sr = 48_000.0;
        let mut hp = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let dc: Vec<f32> = std::iter::repeat_n(0.5f32, 4800)
            .map(|x| hp.process(x))
            .collect();
        assert!(
            dc[4000..].iter().all(|x| x.abs() < 0.01),
            "DC must settle to ~0"
        );

        let mut hp2 = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let low: Vec<f32> = sine(20.0, sr, 4800)
            .iter()
            .map(|x| hp2.process(*x))
            .collect();
        let mut hp3 = Biquad::with_coefficients(BiquadCoefficients::high_pass(80.0, 0.707, sr));
        let high: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| hp3.process(*x))
            .collect();
        assert!(rms_mag(&low[2400..]) < rms_mag(&high[2400..]) * 0.25);
    }

    #[test]
    fn peaking_boosts_and_cuts_at_center() {
        let sr = 48_000.0;
        let mut boost =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, 12.0, 1.0, sr));
        let out: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| boost.process(*x))
            .collect();
        // +12 dB => ~3.98x amplitude at center; input RMS is 0.5/sqrt(2), so
        // steady-state output RMS is ~1.41.
        assert!(rms_mag(&out[4000..]) > 1.0, "rms={}", rms_mag(&out[4000..]));

        let mut cut =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, -12.0, 1.0, sr));
        let out: Vec<f32> = sine(1000.0, sr, 4800)
            .iter()
            .map(|x| cut.process(*x))
            .collect();
        assert!(
            rms_mag(&out[4000..]) < 0.15,
            "rms={}",
            rms_mag(&out[4000..])
        );
    }

    #[test]
    fn shelf_and_lowpass_shapes() {
        let sr = 48_000.0;
        let mut shelf =
            Biquad::with_coefficients(BiquadCoefficients::low_shelf(100.0, 6.0, 0.707, sr));
        let out: Vec<f32> = sine(50.0, sr, 9600)
            .iter()
            .map(|x| shelf.process(*x))
            .collect();
        // Input RMS is ~0.354; +6 dB low shelf below 100 Hz must clearly exceed it.
        assert!(
            rms_mag(&out[8000..]) > 0.55,
            "rms={}",
            rms_mag(&out[8000..])
        );

        let mut lp = Biquad::with_coefficients(BiquadCoefficients::low_pass(200.0, 0.707, sr));
        let out: Vec<f32> = sine(4000.0, sr, 4800)
            .iter()
            .map(|x| lp.process(*x))
            .collect();
        assert!(rms_mag(&out[4000..]) < 0.02);
    }

    #[test]
    fn sanitizes_non_finite_and_subnormal() {
        let mut b =
            Biquad::with_coefficients(BiquadCoefficients::peaking(1000.0, 24.0, 20.0, 48_000.0));
        for x in [
            f32::NAN,
            f32::INFINITY,
            f32::NEG_INFINITY,
            1e-30,
            -1e-30,
            0.5,
        ] {
            let y = b.process(x);
            assert!(y.is_finite());
        }
        assert_eq!(sanitize_sample(f32::NAN), 0.0);
        assert_eq!(sanitize_sample(1e-25), 0.0);
    }
}
