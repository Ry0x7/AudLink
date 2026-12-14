//! RNNoise (nnnoiseless) neural noise suppression with a fixed 480-sample frame ring.
//!
//! Adds `2 * FRAME_SIZE` samples (20 ms at 48 kHz) of latency while enabled: one frame of
//! buffering plus RNNoise's own overlap-add frame. The dry path is delayed by the same
//! amount so the wet/dry blend stays phase-aligned. Heavy RNNoise state (~180 KB per channel)
//! is lazily allocated at control rate in `set_config` when enabled and freed when disabled;
//! `process_block` performs zero heap allocations.

use nnnoiseless::DenoiseState;

use crate::domain::models::NoiseSuppressionConfig;

pub const FRAME_SIZE: usize = DenoiseState::FRAME_SIZE;
const PCM_SCALE: f32 = 32_768.0;

#[derive(Clone)]
struct NoiseSuppressorBuffers {
    states: [Box<DenoiseState<'static>>; 2],
    input: [[f32; FRAME_SIZE]; 2],
    wet: [[f32; FRAME_SIZE]; 2],
    dry: [[f32; 2 * FRAME_SIZE]; 2],
    pos: usize,
    dry_pos: usize,
    /// Once true stereo input has been observed, always advance both RNN states so silent gaps
    /// never desynchronize the right channel's hidden state.
    stereo_seen: bool,
}

impl NoiseSuppressorBuffers {
    fn new_primed() -> Box<Self> {
        let mut buf = Box::new(Self {
            states: [DenoiseState::new(), DenoiseState::new()],
            input: [[0.0; FRAME_SIZE]; 2],
            wet: [[0.0; FRAME_SIZE]; 2],
            dry: [[0.0; 2 * FRAME_SIZE]; 2],
            pos: 0,
            dry_pos: 0,
            stereo_seen: false,
        });
        buf.prime();
        buf
    }

    fn prime(&mut self) {
        let mut out = [0.0; FRAME_SIZE];
        let silence = [0.0; FRAME_SIZE];
        for state in &mut self.states {
            state.process_frame(&mut out, &silence);
        }
    }

    fn run_frame(&mut self) {
        let [in_l, in_r] = &self.input;
        let [wet_l, wet_r] = &mut self.wet;
        let [st_l, st_r] = &mut self.states;
        st_l.process_frame(wet_l, in_l);
        if !self.stereo_seen && in_l == in_r {
            // Pure mono (or mono-summed mic) stream: skip the second network pass.
            wet_r.copy_from_slice(wet_l);
        } else {
            self.stereo_seen = true;
            st_r.process_frame(wet_r, in_r);
        }
    }
}

#[derive(Clone)]
pub struct NoiseSuppressor {
    enabled: bool,
    strength: f32,
    sample_rate_ok: bool,
    buffers: Option<Box<NoiseSuppressorBuffers>>,
}

impl std::fmt::Debug for NoiseSuppressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseSuppressor")
            .field("enabled", &self.enabled)
            .field("strength", &self.strength)
            .field("sample_rate_ok", &self.sample_rate_ok)
            .field("allocated", &self.buffers.is_some())
            .finish_non_exhaustive()
    }
}

impl NoiseSuppressor {
    pub fn new(sample_rate: u32) -> Self {
        Self {
            enabled: false,
            strength: NoiseSuppressionConfig::default().strength,
            sample_rate_ok: sample_rate == 48_000,
            buffers: None,
        }
    }

    /// Runs one silent frame so nnnoiseless' thread-local FFT scratch is allocated on the
    /// current thread. Call once from the audio thread before real-time processing.
    pub fn prime(&mut self) {
        if let Some(buf) = self.buffers.as_mut() {
            buf.prime();
        }
    }

    pub fn set_sample_rate(&mut self, sample_rate: u32) {
        self.sample_rate_ok = sample_rate == 48_000;
    }

    /// Active only at 48 kHz (the rate RNNoise was trained for).
    pub fn is_active(&self) -> bool {
        self.enabled && self.sample_rate_ok
    }

    /// Latency in samples while active.
    pub fn latency_samples(&self) -> usize {
        if self.is_active() {
            2 * FRAME_SIZE
        } else {
            0
        }
    }

    pub fn set_config(&mut self, config: &NoiseSuppressionConfig) {
        self.enabled = config.enabled;
        self.strength = if config.strength.is_finite() {
            config.strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
        if config.enabled {
            if self.buffers.is_none() {
                self.buffers = Some(NoiseSuppressorBuffers::new_primed());
            }
        } else {
            self.buffers = None;
        }
    }

    pub fn reset(&mut self) {
        if self.enabled {
            self.buffers = Some(NoiseSuppressorBuffers::new_primed());
        } else {
            self.buffers = None;
        }
    }

    /// Processes a stereo block in place. Identical L/R frames are denoised once (mono mic).
    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        let Some(buf) = self.buffers.as_mut() else {
            return;
        };
        let s = self.strength;
        let n = left.len().min(right.len());
        for i in 0..n {
            let (l, r) = (left[i], right[i]);
            buf.input[0][buf.pos] = (l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
            buf.input[1][buf.pos] = (r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);

            let dl = buf.dry[0][buf.dry_pos];
            let dr = buf.dry[1][buf.dry_pos];
            buf.dry[0][buf.dry_pos] = l;
            buf.dry[1][buf.dry_pos] = r;
            let wl = buf.wet[0][buf.pos] / PCM_SCALE;
            let wr = buf.wet[1][buf.pos] / PCM_SCALE;
            left[i] = dl * (1.0 - s) + wl * s;
            right[i] = dr * (1.0 - s) + wr * s;

            buf.dry_pos = (buf.dry_pos + 1) % (2 * FRAME_SIZE);
            buf.pos += 1;
            if buf.pos == FRAME_SIZE {
                buf.pos = 0;
                buf.run_frame();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_buffers_allocate_on_enable_and_free_on_disable() {
        let mut ns = NoiseSuppressor::new(48_000);
        assert!(
            ns.buffers.is_none(),
            "disabled NoiseSuppressor must not allocate RNNoise state"
        );

        let mut l = vec![0.25f32; FRAME_SIZE];
        let mut r = vec![-0.25f32; FRAME_SIZE];
        let orig_l = l.clone();
        let orig_r = r.clone();
        ns.process_block(&mut l, &mut r);
        assert_eq!(l, orig_l);
        assert_eq!(r, orig_r);

        ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.8,
        });
        assert!(ns.buffers.is_some());

        let mut ref_ns = NoiseSuppressor::new(48_000);
        ref_ns.set_config(&NoiseSuppressionConfig {
            enabled: true,
            strength: 0.8,
        });
        let mut ref_l = orig_l.clone();
        let mut ref_r = orig_r.clone();
        ns.process_block(&mut l, &mut r);
        ref_ns.process_block(&mut ref_l, &mut ref_r);
        assert_eq!(l, ref_l);
        assert_eq!(r, ref_r);

        // Reset while enabled stays allocated and clears rings to exact silence.
        ns.reset();
        assert!(ns.buffers.is_some());
        let mut sil_l = vec![0.0f32; FRAME_SIZE];
        let mut sil_r = vec![0.0f32; FRAME_SIZE];
        ns.process_block(&mut sil_l, &mut sil_r);
        assert!(sil_l.iter().chain(&sil_r).all(|&x| x == 0.0));

        // Disabling immediately frees heavy buffers; reset while disabled keeps None.
        ns.set_config(&NoiseSuppressionConfig {
            enabled: false,
            strength: 0.8,
        });
        assert!(ns.buffers.is_none());
        ns.reset();
        assert!(ns.buffers.is_none());
    }
}
