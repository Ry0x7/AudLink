//! Voicemeeter Banana-style Intellipan pad + mono downmix. Zero allocation per sample.

use crate::domain::models::IntellipanConfig;

use super::biquad::{Biquad, BiquadCoefficients as Coeff};

/// Max color shelf/presence gain at the pad edges.
const COLOR_RANGE_DB: f32 = 6.0;

/// `0.5 * (l + r)` on both sides.
#[inline]
pub fn mono_downmix(l: f32, r: f32) -> (f32, f32) {
    let m = 0.5 * (l + r);
    (m, m)
}

/// Constant-power pan gains normalized to unity at center (`gl² + gr² == 2`).
#[inline]
pub fn constant_power_pan(x: f32) -> (f32, f32) {
    let theta = (x.clamp(-1.0, 1.0) + 1.0) * std::f32::consts::FRAC_PI_4;
    (
        std::f32::consts::SQRT_2 * theta.cos(),
        std::f32::consts::SQRT_2 * theta.sin(),
    )
}

/// Per-channel Intellipan processor: independent Tone Color EQ followed by
/// Stereo Pan / M-S Width in series. Each stage is bit-neutral at `(0, 0)`.
#[derive(Debug, Clone, Copy)]
pub struct Intellipan {
    enabled: bool,
    color_active: bool,
    pan_active: bool,
    low: [Biquad; 2],
    mid: [Biquad; 2],
    high: [Biquad; 2],
    gain_l: f32,
    gain_r: f32,
    width: f32,
    config: IntellipanConfig,
}

impl Default for Intellipan {
    fn default() -> Self {
        Self::new(48_000)
    }
}

fn clamp_axis(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

impl Intellipan {
    pub fn new(sample_rate: u32) -> Self {
        let mut p = Self {
            enabled: false,
            color_active: false,
            pan_active: false,
            low: [Biquad::new(); 2],
            mid: [Biquad::new(); 2],
            high: [Biquad::new(); 2],
            gain_l: 1.0,
            gain_r: 1.0,
            width: 1.0,
            config: IntellipanConfig::default(),
        };
        p.set_config(&IntellipanConfig::default(), sample_rate);
        p
    }

    pub fn config(&self) -> &IntellipanConfig {
        &self.config
    }

    /// True when enabled and at least one axis (Color or Stereo Pan) is non-neutral.
    #[inline]
    pub fn is_active(&self) -> bool {
        self.enabled && (self.color_active || self.pan_active)
    }

    /// Control-rate coefficient update; filter state is preserved while Color EQ stays active.
    pub fn set_config(&mut self, config: &IntellipanConfig, sample_rate: u32) {
        let sr = sample_rate.max(1) as f32;
        let cx = clamp_axis(config.color_x);
        let cy = clamp_axis(config.color_y);
        let px = clamp_axis(config.pan_x);
        let py = clamp_axis(config.pan_y);

        self.config = *config;
        self.enabled = config.enabled;
        let was_color = self.color_active;
        self.color_active = cx.abs() > 1e-6 || cy.abs() > 1e-6;
        self.pan_active = px.abs() > 1e-6 || py.abs() > 1e-6;

        // Tone Color: color_x tilts warmth vs brightness; color_y controls 2.5 kHz presence.
        let low = Coeff::low_shelf(250.0, -cx * COLOR_RANGE_DB, 0.707, sr);
        let mid = Coeff::peaking(2_500.0, cy * COLOR_RANGE_DB, 0.8, sr);
        let high = Coeff::high_shelf(4_000.0, cx * COLOR_RANGE_DB, 0.707, sr);
        for (slot, coeff) in [
            (&mut self.low, low),
            (&mut self.mid, mid),
            (&mut self.high, high),
        ] {
            slot[0].set_coefficients(coeff);
            slot[1].set_coefficients(coeff);
        }
        if was_color && !self.color_active {
            self.reset();
        }

        // Stereo Pan: pan_x = constant-power L/R pan; pan_y = M/S width (-1 mono .. +1 widen).
        let (gl, gr) = constant_power_pan(px);
        self.gain_l = gl;
        self.gain_r = gr;
        self.width = if py <= 0.0 { 1.0 + py } else { 1.0 + 0.5 * py };
    }

    pub fn reset(&mut self) {
        for b in self
            .low
            .iter_mut()
            .chain(&mut self.mid)
            .chain(&mut self.high)
        {
            b.reset();
        }
    }

    #[inline]
    pub fn process_sample(&mut self, l: f32, r: f32) -> (f32, f32) {
        if !self.enabled {
            return (l, r);
        }
        let (l, r) = if self.color_active {
            (
                self.high[0].process(self.mid[0].process(self.low[0].process(l))),
                self.high[1].process(self.mid[1].process(self.low[1].process(r))),
            )
        } else {
            (l, r)
        };
        if self.pan_active {
            let m = 0.5 * (l + r);
            let s = 0.5 * (l - r) * self.width;
            ((m + s) * self.gain_l, (m - s) * self.gain_r)
        } else {
            (l, r)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::IntellipanMode;

    fn rms_after(p: &mut Intellipan, freq: f32) -> (f32, f32) {
        let sr = 48_000.0;
        let mut acc_l = 0.0;
        let mut acc_r = 0.0;
        let n = 9_600;
        for i in 0..n {
            let s = (2.0 * std::f32::consts::PI * freq * i as f32 / sr).sin() * 0.25;
            let (l, r) = p.process_sample(s, s);
            if i >= 4_800 {
                acc_l += l * l;
                acc_r += r * r;
            }
        }
        ((acc_l / 4_800.0).sqrt(), (acc_r / 4_800.0).sqrt())
    }

    fn color(x: f32, y: f32) -> Intellipan {
        let mut p = Intellipan::new(48_000);
        let mut cfg = IntellipanConfig {
            enabled: true,
            mode: IntellipanMode::ColorPanel,
            ..Default::default()
        };
        cfg.set_color(x, y);
        p.set_config(&cfg, 48_000);
        p
    }

    #[test]
    fn mono_downmix_averages_channels() {
        assert_eq!(mono_downmix(1.0, 0.0), (0.5, 0.5));
        assert_eq!(mono_downmix(-0.4, 0.4), (0.0, 0.0));
    }

    #[test]
    fn color_panel_shifts_spectrum() {
        let flat = rms_after(&mut color(0.0, 0.0), 100.0).0;
        let warm_low = rms_after(&mut color(-1.0, 0.0), 100.0).0;
        let warm_high = rms_after(&mut color(-1.0, 0.0), 10_000.0).0;
        let bright_high = rms_after(&mut color(1.0, 0.0), 10_000.0).0;
        let present = rms_after(&mut color(0.0, 1.0), 2_500.0).0;
        let flat_mid = rms_after(&mut color(0.0, 0.0), 2_500.0).0;
        assert!(warm_low > flat * 1.5, "warm lows {warm_low} vs {flat}");
        assert!(
            bright_high > warm_high * 2.0,
            "bright {bright_high} vs warm {warm_high}"
        );
        assert!(present > flat_mid * 1.5, "presence {present} vs {flat_mid}");
        // Center pad is transparent.
        assert!((flat - 0.25 / std::f32::consts::SQRT_2).abs() < 0.01);
    }

    #[test]
    fn stereo_pan_is_constant_power_and_width_works() {
        for step in -10..=10 {
            let (gl, gr) = constant_power_pan(step as f32 / 10.0);
            assert!((gl * gl + gr * gr - 2.0).abs() < 1e-5);
        }
        assert_eq!(constant_power_pan(0.0).0, constant_power_pan(0.0).1);
        let (gl, gr) = constant_power_pan(-1.0);
        assert!((gl - std::f32::consts::SQRT_2).abs() < 1e-5 && gr.abs() < 1e-5);

        let mut p = Intellipan::new(48_000);
        let cfg = |x, y| {
            let mut c = IntellipanConfig {
                enabled: true,
                mode: IntellipanMode::StereoPan,
                ..Default::default()
            };
            c.set_pan(x, y);
            c
        };
        p.set_config(&cfg(1.0, 0.0), 48_000);
        let (l, r) = p.process_sample(0.5, 0.5);
        assert!(l.abs() < 1e-5 && (r - 0.5 * std::f32::consts::SQRT_2).abs() < 1e-5);

        p.set_config(&cfg(0.0, -1.0), 48_000);
        let (l, r) = p.process_sample(1.0, 0.0);
        assert!(
            (l - 0.5).abs() < 1e-5 && (r - 0.5).abs() < 1e-5,
            "narrow → mono"
        );

        p.set_config(&cfg(0.0, 0.0), 48_000);
        let (l, r) = p.process_sample(0.3, -0.2);
        assert_eq!((l, r), (0.3, -0.2), "center is bit-exact unity");
    }

    #[test]
    fn tone_color_and_stereo_pan_apply_independently_in_series() {
        let mut cfg = IntellipanConfig {
            enabled: true,
            mode: IntellipanMode::ColorPanel,
            ..Default::default()
        };
        cfg.set_color(-1.0, 0.0); // warm bass boost
        cfg.set_pan(1.0, 0.0); // hard pan right
                               // Switching UI tab does not overwrite either coordinate pair.
        cfg.mode = IntellipanMode::StereoPan;
        cfg.sync_active_xy();
        assert_eq!((cfg.color_x, cfg.color_y), (-1.0, 0.0));
        assert_eq!((cfg.pan_x, cfg.pan_y), (1.0, 0.0));
        assert_eq!(cfg.active_xy(), (1.0, 0.0));

        let mut p = Intellipan::new(48_000);
        p.set_config(&cfg, 48_000);
        let (l_rms, r_rms) = rms_after(&mut p, 100.0);
        let flat_right = rms_after(&mut color(0.0, 0.0), 100.0).1;
        assert!(l_rms < 1e-4, "hard right pan silences left: {l_rms}");
        // Right channel receives BOTH the +6 dB warm low-shelf AND sqrt(2) pan gain!
        assert!(
            r_rms > flat_right * 2.0,
            "right must reflect both Color boost and Pan gain: {r_rms} vs flat {flat_right}"
        );

        // Legacy single-(x, y) JSON migrates cleanly into the active mode's coordinates.
        let legacy: IntellipanConfig =
            serde_json::from_str(r#"{"enabled":true,"mode":"stereo_pan","x":-0.5,"y":0.25}"#)
                .unwrap();
        assert_eq!((legacy.pan_x, legacy.pan_y), (-0.5, 0.25));
        assert_eq!((legacy.color_x, legacy.color_y), (0.0, 0.0));
    }
}
