//! RNNoise (nnnoiseless) neural noise suppression with a fixed 480-sample frame ring.
//!
//! Adds `2 * FRAME_SIZE` samples (20 ms at 48 kHz) of latency while enabled: one frame of
//! buffering plus RNNoise's own overlap-add frame. The dry path is delayed by the same
//! amount so the wet/dry blend stays phase-aligned. `process_block` never allocates once
//! the FFT caches are primed (done in `new`/`prime` on the calling thread).

use nnnoiseless::DenoiseState;

use crate::domain::models::NoiseSuppressionConfig;

pub const FRAME_SIZE: usize = DenoiseState::FRAME_SIZE;
const PCM_SCALE: f32 = 32_768.0;

#[derive(Clone)]
pub struct NoiseSuppressor {
    enabled: bool,
    strength: f32,
    sample_rate_ok: bool,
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

impl std::fmt::Debug for NoiseSuppressor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoiseSuppressor")
            .field("enabled", &self.enabled)
            .field("strength", &self.strength)
            .field("sample_rate_ok", &self.sample_rate_ok)
            .finish_non_exhaustive()
    }
}

impl NoiseSuppressor {
    pub fn new(sample_rate: u32) -> Self {
        let mut ns = Self {
            enabled: false,
            strength: NoiseSuppressionConfig::default().strength,
            sample_rate_ok: sample_rate == 48_000,
            states: [DenoiseState::new(), DenoiseState::new()],
            input: [[0.0; FRAME_SIZE]; 2],
            wet: [[0.0; FRAME_SIZE]; 2],
            dry: [[0.0; 2 * FRAME_SIZE]; 2],
            pos: 0,
            dry_pos: 0,
            stereo_seen: false,
        };
        ns.prime();
        ns
    }

    /// Runs one silent frame so nnnoiseless' thread-local FFT scratch is allocated on the
    /// current thread. Call once from the audio thread before real-time processing.
    pub fn prime(&mut self) {
        let mut out = [0.0; FRAME_SIZE];
        let silence = [0.0; FRAME_SIZE];
        for state in &mut self.states {
            state.process_frame(&mut out, &silence);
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
        if config.enabled && !self.enabled {
            self.reset();
        }
        self.enabled = config.enabled;
        self.strength = if config.strength.is_finite() {
            config.strength.clamp(0.0, 1.0)
        } else {
            0.0
        };
    }

    pub fn reset(&mut self) {
        self.input = [[0.0; FRAME_SIZE]; 2];
        self.wet = [[0.0; FRAME_SIZE]; 2];
        self.dry = [[0.0; 2 * FRAME_SIZE]; 2];
        self.pos = 0;
        self.dry_pos = 0;
        self.stereo_seen = false;
    }

    /// Processes a stereo block in place. Identical L/R frames are denoised once (mono mic).
    pub fn process_block(&mut self, left: &mut [f32], right: &mut [f32]) {
        if !self.is_active() {
            return;
        }
        let s = self.strength;
        let n = left.len().min(right.len());
        for i in 0..n {
            let (l, r) = (left[i], right[i]);
            self.input[0][self.pos] = (l * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);
            self.input[1][self.pos] = (r * PCM_SCALE).clamp(-PCM_SCALE, PCM_SCALE - 1.0);

            let dl = self.dry[0][self.dry_pos];
            let dr = self.dry[1][self.dry_pos];
            self.dry[0][self.dry_pos] = l;
            self.dry[1][self.dry_pos] = r;
            let wl = self.wet[0][self.pos] / PCM_SCALE;
            let wr = self.wet[1][self.pos] / PCM_SCALE;
            left[i] = dl * (1.0 - s) + wl * s;
            right[i] = dr * (1.0 - s) + wr * s;

            self.dry_pos = (self.dry_pos + 1) % (2 * FRAME_SIZE);
            self.pos += 1;
            if self.pos == FRAME_SIZE {
                self.pos = 0;
                self.run_frame();
            }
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
