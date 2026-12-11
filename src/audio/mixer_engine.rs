//! Five-bus (A1/Monitor, A2, A3, B1/Stream, B2) mixer engine: per-channel mono,
//! Intellipan and DSP, smoothed gains, solo, independent routing, master
//! gains/mutes, safety limiters, Monitor audition, and up to `MAX_CUSTOM_MIXES`
//! independent custom mixes (per-channel send levels).

use crate::domain::models::{
    db_to_linear, AudioEngineConfig, AuditionMode, BananaBus, BusState, ChannelId,
    InputChannelMode, LimiterConfig, MasterBusState, MeterReading, MeterSnapshot, MixId, MixMeter,
    MixerState, OutputBus, SpectrumData, MAX_CHANNELS, MAX_CUSTOM_MIXES,
};
use crate::dsp::{
    mono_downmix, ChannelDspProcessor, Intellipan, Limiter, SpectrumAnalyzer, StereoMeter,
};

use crate::dsp::sanitize_sample;
use crate::plugins::PluginRack;
use std::sync::Arc;

use super::soundboard::SoundboardEngine;

const SAFETY_LIMITER: LimiterConfig = LimiterConfig {
    enabled: true,
    ceiling_db: -1.0,
    release_ms: 50.0,
};

fn sanitize_gain(v: f32, fallback_db: f32) -> f32 {
    if v.is_finite() && v >= 0.0 {
        v
    } else {
        db_to_linear(fallback_db)
    }
}

fn master_target(bus: &BusState) -> f32 {
    if bus.muted {
        0.0
    } else {
        sanitize_gain(bus.gain_linear, bus.gain_db)
    }
}

/// Banana buses mixed through `AuxBus` (A1/B1 have dedicated paths).
const AUX_BUSES: [BananaBus; 3] = [BananaBus::A2, BananaBus::A3, BananaBus::B2];

/// Extra bus (A2, A3, B2 or a custom mix) with pre-allocated scratch and its own
/// safety limiter. Per-channel send gains are resolved at control rate in `set_state`.
struct AuxBus {
    l: Vec<f32>,
    r: Vec<f32>,
    target: [f32; MAX_CHANNELS],
    smooth: [f32; MAX_CHANNELS],
    master_target: f32,
    master_smooth: f32,
    limiter: Limiter,
    meter: StereoMeter,
}

impl AuxBus {
    fn new(sample_rate: u32, frames: usize) -> Self {
        let mut limiter = Limiter::new(sample_rate);
        limiter.set_config(&SAFETY_LIMITER, sample_rate);
        Self {
            l: vec![0.0; frames],
            r: vec![0.0; frames],
            target: [0.0; MAX_CHANNELS],
            smooth: [0.0; MAX_CHANNELS],
            master_target: 1.0,
            master_smooth: 1.0,
            limiter,
            meter: StereoMeter::with_sample_rate(sample_rate),
        }
    }
}

fn gain_smooth_coeff(sample_rate: u32) -> f32 {
    let samples = (0.005 * sample_rate.max(1) as f32).max(1.0);
    (-1.0f32 / samples).exp()
}

/// Real-time mixer. Scratch buffers are pre-allocated in `new`/`reconfigure`;
/// `process_block_into` performs zero heap allocations on the audio path.
pub struct AudioMixerEngine {
    sample_rate: u32,
    buffer_frames: usize,
    smooth_coeff: f32,
    dsp: Vec<ChannelDspProcessor>,
    scratch_l: Vec<Vec<f32>>,
    scratch_r: Vec<Vec<f32>>,
    monitor_scratch_l: Vec<f32>,
    monitor_scratch_r: Vec<f32>,
    stream_scratch_l: Vec<f32>,
    stream_scratch_r: Vec<f32>,
    both_scratch_l: Vec<f32>,
    both_scratch_r: Vec<f32>,
    /// Non-mic speaker reference from the previous block, fed into active anti-feedback AEC.
    prev_speaker_ref: Vec<f32>,
    next_ref_l: Vec<f32>,
    next_ref_r: Vec<f32>,
    anti_feedback_on: [bool; MAX_CHANNELS],
    any_anti_feedback: bool,
    // Flattened per-channel control targets (updated by `set_state`, control rate).
    channel_ids: Vec<Option<ChannelId>>,
    dsp_configs: Vec<crate::domain::models::DspChainConfig>,
    monitor_targets: Vec<f32>,
    stream_targets: Vec<f32>,
    monitor_on: Vec<bool>,
    stream_on: Vec<bool>,
    any_solo: bool,
    // Smoothed (zipper-noise-free) gains.
    monitor_smooth: Vec<f32>,
    stream_smooth: Vec<f32>,
    both_smooth: Vec<f32>,
    master: MasterBusState,
    monitor_master_smooth: f32,
    stream_master_smooth: f32,
    monitor_limiter: Limiter,
    stream_limiter: Limiter,
    both_limiter: Limiter,
    monitor_meter: StereoMeter,
    stream_meter: StereoMeter,
    balance: usize,
    total_samples: u64,
    intellipan: Vec<Intellipan>,
    mono: [bool; MAX_CHANNELS],
    input_mode: [InputChannelMode; MAX_CHANNELS],
    input_trim_signed: [f32; MAX_CHANNELS],
    pan_l: [f32; MAX_CHANNELS],
    pan_r: [f32; MAX_CHANNELS],
    master_spectrum: SpectrumAnalyzer,
    selected_spectrum: SpectrumAnalyzer,
    selected_spectrum_channel: Option<ChannelId>,
    aux: [AuxBus; 3],
    custom: Vec<AuxBus>,
    custom_ids: [Option<MixId>; MAX_CUSTOM_MIXES],
    custom_count: usize,
    last_frames: usize,
    plugin_rack: Option<Arc<PluginRack>>,
    soundboard: Option<Arc<SoundboardEngine>>,
}

impl AudioMixerEngine {
    pub fn new(sample_rate: u32, buffer_frames: u32) -> Self {
        let sr = if sample_rate == 0 {
            48_000
        } else {
            sample_rate
        };
        let frames = (buffer_frames as usize).clamp(32, 4096);
        let mut dsp = Vec::with_capacity(MAX_CHANNELS);
        for _ in 0..MAX_CHANNELS {
            dsp.push(ChannelDspProcessor::new(sr));
        }
        let mut monitor_limiter = Limiter::new(sr);
        monitor_limiter.set_config(&SAFETY_LIMITER, sr);
        let mut stream_limiter = Limiter::new(sr);
        stream_limiter.set_config(&SAFETY_LIMITER, sr);
        let mut both_limiter = Limiter::new(sr);
        both_limiter.set_config(&SAFETY_LIMITER, sr);
        Self {
            sample_rate: sr,
            buffer_frames: frames,
            smooth_coeff: gain_smooth_coeff(sr),
            dsp,
            scratch_l: vec![vec![0.0; frames]; MAX_CHANNELS],
            scratch_r: vec![vec![0.0; frames]; MAX_CHANNELS],
            monitor_scratch_l: vec![0.0; frames],
            monitor_scratch_r: vec![0.0; frames],
            stream_scratch_l: vec![0.0; frames],
            stream_scratch_r: vec![0.0; frames],
            both_scratch_l: vec![0.0; frames],
            both_scratch_r: vec![0.0; frames],
            prev_speaker_ref: vec![0.0; frames],
            next_ref_l: vec![0.0; frames],
            next_ref_r: vec![0.0; frames],
            anti_feedback_on: [false; MAX_CHANNELS],
            any_anti_feedback: false,
            channel_ids: vec![None; MAX_CHANNELS],
            dsp_configs: vec![Default::default(); MAX_CHANNELS],
            monitor_targets: vec![0.0; MAX_CHANNELS],
            stream_targets: vec![0.0; MAX_CHANNELS],
            monitor_on: vec![false; MAX_CHANNELS],
            stream_on: vec![false; MAX_CHANNELS],
            any_solo: false,
            monitor_smooth: vec![0.0; MAX_CHANNELS],
            stream_smooth: vec![0.0; MAX_CHANNELS],
            both_smooth: vec![0.0; MAX_CHANNELS],
            master: MasterBusState::default(),
            monitor_master_smooth: 1.0,
            stream_master_smooth: 1.0,
            monitor_limiter,
            stream_limiter,
            both_limiter,
            monitor_meter: StereoMeter::with_sample_rate(sr),
            stream_meter: StereoMeter::with_sample_rate(sr),
            balance: 0,
            total_samples: 0,
            intellipan: vec![Intellipan::new(sr); MAX_CHANNELS],
            mono: [false; MAX_CHANNELS],
            input_mode: [InputChannelMode::Stereo; MAX_CHANNELS],
            input_trim_signed: [1.0; MAX_CHANNELS],
            pan_l: [1.0; MAX_CHANNELS],
            pan_r: [1.0; MAX_CHANNELS],
            master_spectrum: SpectrumAnalyzer::new(sr),
            selected_spectrum: SpectrumAnalyzer::new(sr),
            selected_spectrum_channel: None,
            aux: AUX_BUSES.map(|_| AuxBus::new(sr, frames)),
            custom: (0..MAX_CUSTOM_MIXES)
                .map(|_| AuxBus::new(sr, frames))
                .collect(),
            custom_ids: [None; MAX_CUSTOM_MIXES],
            custom_count: 0,
            last_frames: 0,
            plugin_rack: None,
            soundboard: None,
        }
    }

    pub fn with_config(config: &AudioEngineConfig) -> Self {
        Self::new(config.sample_rate, config.buffer_frames)
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Routes enabled channel plugin slots through `rack` right after the built-in DSP.
    pub fn attach_plugin_rack(&mut self, rack: Arc<PluginRack>) {
        self.plugin_rack = Some(rack);
    }

    /// Mixes soundboard voices into the Monitor and Stream buses (before master gain).
    pub fn attach_soundboard(&mut self, soundboard: Arc<SoundboardEngine>) {
        self.soundboard = Some(soundboard);
    }

    pub fn buffer_frames(&self) -> usize {
        self.buffer_frames
    }

    /// Resizes scratch buffers and retunes DSP (control rate; may allocate).
    pub fn reconfigure(&mut self, config: &AudioEngineConfig) {
        let sr = if config.sample_rate == 0 {
            48_000
        } else {
            config.sample_rate
        };
        let frames = (config.buffer_frames as usize).clamp(32, 4096);
        self.sample_rate = sr;
        self.buffer_frames = frames;
        self.smooth_coeff = gain_smooth_coeff(sr);
        for p in &mut self.dsp {
            p.set_sample_rate(sr);
        }
        self.monitor_limiter.set_config(&SAFETY_LIMITER, sr);
        self.stream_limiter.set_config(&SAFETY_LIMITER, sr);
        self.both_limiter.set_config(&SAFETY_LIMITER, sr);
        self.monitor_meter.set_sample_rate(sr);
        self.stream_meter.set_sample_rate(sr);
        for buf in self.scratch_l.iter_mut().chain(self.scratch_r.iter_mut()) {
            buf.resize(frames, 0.0);
        }
        for pan in &mut self.intellipan {
            let cfg = *pan.config();
            pan.set_config(&cfg, sr);
        }
        self.master_spectrum.set_sample_rate(sr);
        self.selected_spectrum.set_sample_rate(sr);
        for aux in self.aux.iter_mut().chain(self.custom.iter_mut()) {
            aux.limiter.set_config(&SAFETY_LIMITER, sr);
            aux.meter.set_sample_rate(sr);
            aux.l.resize(frames, 0.0);
            aux.r.resize(frames, 0.0);
        }
        self.last_frames = self.last_frames.min(frames);
        self.monitor_scratch_l.resize(frames, 0.0);
        self.monitor_scratch_r.resize(frames, 0.0);
        self.stream_scratch_l.resize(frames, 0.0);
        self.stream_scratch_r.resize(frames, 0.0);
        self.both_scratch_l.resize(frames, 0.0);
        self.both_scratch_r.resize(frames, 0.0);
        self.prev_speaker_ref.resize(frames, 0.0);
        self.prev_speaker_ref.fill(0.0);
        self.next_ref_l.resize(frames, 0.0);
        self.next_ref_r.resize(frames, 0.0);
    }

    /// Adopts a new mixer state. DSP coefficients are only recomputed when a
    /// channel's `DspChainConfig` actually changed (state preserved otherwise).
    pub fn set_state(&mut self, state: &MixerState) {
        self.balance = state.channels.len().min(MAX_CHANNELS);
        self.any_solo = state.channels.iter().take(MAX_CHANNELS).any(|c| c.solo);
        for i in 0..MAX_CHANNELS {
            self.channel_ids[i] = None;
            self.monitor_on[i] = false;
            self.stream_on[i] = false;
            self.monitor_targets[i] = 0.0;
            self.stream_targets[i] = 0.0;
            self.mono[i] = false;
            self.input_mode[i] = InputChannelMode::Stereo;
            self.input_trim_signed[i] = 1.0;
            self.pan_l[i] = 1.0;
            self.pan_r[i] = 1.0;
            self.anti_feedback_on[i] = false;
            for aux in self.aux.iter_mut().chain(self.custom.iter_mut()) {
                aux.target[i] = 0.0;
            }
        }
        self.custom_ids = [None; MAX_CUSTOM_MIXES];
        self.custom_count = state.custom_mixes.len().min(MAX_CUSTOM_MIXES);
        for (k, mix) in state.custom_mixes.iter().take(MAX_CUSTOM_MIXES).enumerate() {
            self.custom_ids[k] = Some(mix.id);
            self.custom[k].master_target = if mix.muted {
                0.0
            } else {
                db_to_linear(mix.gain_db)
            };
        }
        for (i, ch) in state.channels.iter().take(MAX_CHANNELS).enumerate() {
            self.channel_ids[i] = Some(ch.id);
            if self.dsp_configs[i] != ch.dsp_chain {
                self.dsp[i].update_config(&ch.dsp_chain);
                self.dsp_configs[i] = ch.dsp_chain;
            }
            self.anti_feedback_on[i] =
                !ch.dsp_chain.dsp_bypass && ch.dsp_chain.anti_feedback.enabled;
            if *self.intellipan[i].config() != ch.intellipan {
                self.intellipan[i].set_config(&ch.intellipan, self.sample_rate);
            }
            self.mono[i] = ch.mono;
            self.input_mode[i] = ch.input_mode;
            let trim_lin = db_to_linear(ch.input_gain_db.clamp(-24.0, 24.0));
            self.input_trim_signed[i] = if ch.phase_invert { -trim_lin } else { trim_lin };
            // Unity-at-center stereo balance law (0.0 -> 1.0/1.0, hard L -> 1.0/0.0, hard R -> 0.0/1.0).
            let pan = ch.pan.clamp(-1.0, 1.0);
            self.pan_l[i] = if pan > 0.0 {
                ((1.0 - pan) * std::f32::consts::FRAC_PI_2).sin()
            } else {
                1.0
            };
            self.pan_r[i] = if pan < 0.0 {
                ((1.0 + pan) * std::f32::consts::FRAC_PI_2).sin()
            } else {
                1.0
            };
            self.monitor_targets[i] = sanitize_gain(ch.monitor_gain_linear, ch.monitor_gain_db);
            self.stream_targets[i] = sanitize_gain(ch.stream_gain_linear, ch.stream_gain_db);
            let a_on = !ch.monitor_muted && (!self.any_solo || ch.solo);
            for (aux, bus) in self.aux.iter_mut().zip(AUX_BUSES) {
                let (feed, gain) = if bus.is_hardware() {
                    (a_on, self.monitor_targets[i])
                } else {
                    (!ch.stream_muted, self.stream_targets[i])
                };
                aux.target[i] = if ch.bus_routes.get(bus) && feed {
                    gain
                } else {
                    0.0
                };
            }
            for send in ch.custom_sends.iter().filter(|s| s.routed && !s.muted) {
                if let Some(k) = self
                    .custom_ids
                    .iter()
                    .position(|id| *id == Some(send.mix_id))
                {
                    self.custom[k].target[i] = db_to_linear(send.gain_db);
                }
            }
            // Solo isolates the Monitor bus only (ARCHITECTURE.md §1): the Stream
            // mix stays protected from accidental broadcast cuts.
            self.monitor_on[i] =
                ch.route_to_monitor && !ch.monitor_muted && (!self.any_solo || ch.solo);
            self.stream_on[i] = ch.route_to_stream && !ch.stream_muted;
        }
        self.any_anti_feedback = self.anti_feedback_on[..self.balance].iter().any(|&v| v);
        self.master = state.master.clone();
        if self.selected_spectrum_channel != state.selected_spectrum_channel {
            self.selected_spectrum_channel = state.selected_spectrum_channel;
            self.selected_spectrum.reset();
        }
        for (aux, bus) in self.aux.iter_mut().zip(AUX_BUSES) {
            aux.master_target = master_target(self.master.bus(bus));
        }
    }

    /// Which legacy bus the physical monitor output currently auditions.
    pub fn monitor_output_mix(&self) -> OutputBus {
        self.master.monitor_output_mix
    }

    /// Effective 3-way audition mode (`Monitor`, `Stream`, or non-doubling `Both`).
    pub fn audition_mode(&self) -> AuditionMode {
        self.master.effective_audition_mode()
    }

    /// Zero-copy slice of the last processed auditioned mix (`Monitor`, `Stream`, `Both`, or custom mix).
    pub fn audition_output(&self) -> (&[f32], &[f32]) {
        if let Some(id) = self.master.audition_custom_mix_id {
            if let Some(pair) = self.custom_mix_output(id) {
                return pair;
            }
        }
        let n = self.last_frames;
        let (src_l, src_r) = match self.master.effective_audition_mode() {
            AuditionMode::Monitor => (&self.monitor_scratch_l, &self.monitor_scratch_r),
            AuditionMode::Stream => (&self.stream_scratch_l, &self.stream_scratch_r),
            AuditionMode::Both => (&self.both_scratch_l, &self.both_scratch_r),
        };
        (&src_l[..n], &src_r[..n])
    }

    /// Copies the last processed audition mix (`Monitor`, `Stream`, `Both`, or custom mix).
    pub fn audition_into(&self, left: &mut [f32], right: &mut [f32]) {
        let (src_l, src_r) = self.audition_output();
        let n = left.len().min(right.len()).min(src_l.len());
        left[..n].copy_from_slice(&src_l[..n]);
        right[..n].copy_from_slice(&src_r[..n]);
        for v in left[n..].iter_mut().chain(right[n..].iter_mut()) {
            *v = 0.0;
        }
    }

    /// Last processed block of any Banana bus (A1 = Monitor, B1 = Stream).
    pub fn bus_output(&self, bus: BananaBus) -> (&[f32], &[f32]) {
        let n = self.last_frames;
        let (l, r) = match bus {
            BananaBus::A1 => (&self.monitor_scratch_l, &self.monitor_scratch_r),
            BananaBus::B1 => (&self.stream_scratch_l, &self.stream_scratch_r),
            other => {
                let aux = &self.aux[AUX_BUSES.iter().position(|b| *b == other).unwrap_or(0)];
                (&aux.l, &aux.r)
            }
        };
        (&l[..n], &r[..n])
    }

    /// Last processed block of the non-doubling `Both` (Monitor + Stream) union mix.
    pub fn both_output(&self) -> (&[f32], &[f32]) {
        let n = self.last_frames;
        (&self.both_scratch_l[..n], &self.both_scratch_r[..n])
    }

    /// Last processed block of custom mix `id`, `None` if the mix is unknown.
    pub fn custom_mix_output(&self, id: MixId) -> Option<(&[f32], &[f32])> {
        let k = self.custom_ids[..self.custom_count]
            .iter()
            .position(|m| *m == Some(id))?;
        let n = self.last_frames;
        Some((&self.custom[k].l[..n], &self.custom[k].r[..n]))
    }

    /// Last non-mic mono speaker reference block (used by anti-feedback echo cancellation).
    pub fn prev_speaker_ref(&self) -> &[f32] {
        &self.prev_speaker_ref[..self.last_frames]
    }

    /// Core mix returning a fresh `MeterSnapshot` (convenience wrapper for tests/mock callers).
    pub fn process_block(
        &mut self,
        inputs: &[(&[f32], &[f32])],
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
    ) -> MeterSnapshot {
        let mut snap = MeterSnapshot {
            timestamp_ms: 0,
            active: true,
            channels: Vec::with_capacity(self.balance),
            monitor_master: MeterReading::default(),
            stream_master: MeterReading::default(),
            custom_mix_meters: Vec::with_capacity(self.custom_count),
            master_spectrum: SpectrumData::default(),
            selected_spectrum: SpectrumData::default(),
        };
        self.process_block_into(
            inputs,
            monitor_l,
            monitor_r,
            stream_l,
            stream_r,
            Some(256),
            Some(&mut snap),
        );
        snap
    }

    /// Zero-allocation real-time core mix.
    ///
    /// - `spectrum_hop`: `Some(hop)` updates FFT analyzers every `hop` samples; `None` skips FFT work.
    /// - `snapshot_out`: `Some(dst)` writes meter readings in-place (reusing `dst`'s Vec capacity,
    ///   zero allocations once primed); `None` skips snapshot assembly on non-publish blocks.
    #[allow(clippy::too_many_arguments)]
    pub fn process_block_into(
        &mut self,
        inputs: &[(&[f32], &[f32])],
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
        spectrum_hop: Option<usize>,
        snapshot_out: Option<&mut MeterSnapshot>,
    ) {
        let n = monitor_l
            .len()
            .min(monitor_r.len())
            .min(stream_l.len())
            .min(stream_r.len())
            .min(self.buffer_frames.max(1));
        for buf in [
            &mut monitor_l[..n],
            &mut monitor_r[..n],
            &mut stream_l[..n],
            &mut stream_r[..n],
            &mut self.both_scratch_l[..n],
            &mut self.both_scratch_r[..n],
        ] {
            buf.fill(0.0);
        }
        let any_afb = self.any_anti_feedback;
        if any_afb {
            self.next_ref_l[..n].fill(0.0);
            self.next_ref_r[..n].fill(0.0);
        }
        let active_custom = self.custom_count;
        let active_audition_custom = self.master.audition_custom_mix_id.and_then(|id| {
            self.custom_ids[..active_custom]
                .iter()
                .position(|m| *m == Some(id))
        });
        let active_audition_mode = self.master.effective_audition_mode();
        for aux in self.aux.iter_mut().chain(&mut self.custom[..active_custom]) {
            aux.l[..n].fill(0.0);
            aux.r[..n].fill(0.0);
        }
        let mut aux_has_signal = [false; AUX_BUSES.len() + MAX_CUSTOM_MIXES];

        let smooth_coeff = self.smooth_coeff;
        let one_minus_smooth = 1.0 - smooth_coeff;
        let monitor_master_target = master_target(&self.master.monitor);
        let stream_master_target = master_target(&self.master.stream);

        let mut channel_readings = [MeterReading::default(); MAX_CHANNELS];
        let mut selected_fed = false;

        for i in 0..self.balance.min(MAX_CHANNELS) {
            let (in_l, in_r): (&[f32], &[f32]) = match inputs.get(i) {
                Some(pair) => (pair.0, pair.1),
                None => (&[], &[]),
            };
            let scratch_l = &mut self.scratch_l[i][..n];
            let scratch_r = &mut self.scratch_r[i][..n];
            let input_mode = self.input_mode[i];
            let mono = self.mono[i];
            let trim = self.input_trim_signed[i];
            let pan_l = self.pan_l[i];
            let pan_r = self.pan_r[i];
            let pan = &mut self.intellipan[i];
            let pan_active = pan.is_active();
            let unity_passthrough = input_mode == InputChannelMode::Stereo
                && !mono
                && !pan_active
                && (trim - 1.0).abs() < 1e-6
                && (pan_l - 1.0).abs() < 1e-6
                && (pan_r - 1.0).abs() < 1e-6;
            if unity_passthrough && in_l.len() >= n && in_r.len() >= n {
                for j in 0..n {
                    scratch_l[j] = sanitize_sample(in_l[j]);
                    scratch_r[j] = sanitize_sample(in_r[j]);
                }
            } else {
                for j in 0..n {
                    let l = in_l.get(j).copied().map_or(0.0, sanitize_sample);
                    let r = in_r.get(j).copied().map_or(0.0, sanitize_sample);
                    let (l, r) = match input_mode {
                        InputChannelMode::Stereo => (l, r),
                        InputChannelMode::MonoLeft => (l, l),
                        InputChannelMode::MonoRight => (r, r),
                        InputChannelMode::MonoSum => mono_downmix(l, r),
                    };
                    let (l, r) = if mono { mono_downmix(l, r) } else { (l, r) };
                    let (l, r) = (sanitize_sample(l * trim), sanitize_sample(r * trim));
                    let (l, r) = if pan_active {
                        pan.process_sample(l, r)
                    } else {
                        (l, r)
                    };
                    scratch_l[j] = l * pan_l;
                    scratch_r[j] = r * pan_r;
                }
            }
            if self.anti_feedback_on[i] {
                self.dsp[i].process_block_with_ref(
                    scratch_l,
                    scratch_r,
                    Some(&self.prev_speaker_ref[..n]),
                );
            } else {
                self.dsp[i].process_block(scratch_l, scratch_r);
            }
            // Scoped strictly to this channel's plugin step (lock-free when no plugins are active).
            if let (Some(rack), Some(id)) = (self.plugin_rack.as_ref(), self.channel_ids[i]) {
                rack.try_process_channel(id, scratch_l, scratch_r);
            }
            if spectrum_hop.is_some()
                && self.channel_ids[i].is_some()
                && self.channel_ids[i] == self.selected_spectrum_channel
            {
                self.selected_spectrum.push_block(scratch_l, scratch_r);
                selected_fed = true;
            }
            channel_readings[i] = self.dsp[i].meter_reading();

            let mon_target = if self.monitor_on[i] {
                self.monitor_targets[i]
            } else {
                0.0
            };
            let str_target = if self.stream_on[i] {
                self.stream_targets[i]
            } else {
                0.0
            };
            // Non-doubling union of Monitor + Stream: channels active on BOTH buses take
            // the single higher effective linear gain instead of being summed twice.
            let both_target =
                (mon_target * monitor_master_target).max(str_target * stream_master_target);

            let mon_active = mon_target > 0.0 || self.monitor_smooth[i] >= 1e-6;
            let str_active = str_target > 0.0 || self.stream_smooth[i] >= 1e-6;
            let both_active = both_target > 0.0 || self.both_smooth[i] >= 1e-6;
            if !mon_active {
                self.monitor_smooth[i] = 0.0;
            }
            if !str_active {
                self.stream_smooth[i] = 0.0;
            }
            if !both_active {
                self.both_smooth[i] = 0.0;
            }
            if mon_active || str_active || both_active {
                let feed_ref =
                    any_afb && !self.anti_feedback_on[i] && active_audition_custom.is_none();
                let mut m_sm = self.monitor_smooth[i];
                let mut s_sm = self.stream_smooth[i];
                let mut b_sm = self.both_smooth[i];
                for j in 0..n {
                    let sl = scratch_l[j];
                    let sr = scratch_r[j];
                    if mon_active {
                        m_sm = smooth_coeff * m_sm + one_minus_smooth * mon_target;
                        let mg = sanitize_sample(m_sm);
                        monitor_l[j] += sl * mg;
                        monitor_r[j] += sr * mg;
                    }
                    if str_active {
                        s_sm = smooth_coeff * s_sm + one_minus_smooth * str_target;
                        let sg = sanitize_sample(s_sm);
                        stream_l[j] += sl * sg;
                        stream_r[j] += sr * sg;
                    }
                    if both_active {
                        b_sm = smooth_coeff * b_sm + one_minus_smooth * both_target;
                        let bg = sanitize_sample(b_sm);
                        self.both_scratch_l[j] += sl * bg;
                        self.both_scratch_r[j] += sr * bg;
                    }
                    if feed_ref {
                        let ref_g = match active_audition_mode {
                            AuditionMode::Monitor => sanitize_sample(m_sm),
                            AuditionMode::Stream => sanitize_sample(s_sm),
                            AuditionMode::Both => sanitize_sample(b_sm),
                        };
                        self.next_ref_l[j] += sl * ref_g;
                        self.next_ref_r[j] += sr * ref_g;
                    }
                }
                self.monitor_smooth[i] = m_sm;
                self.stream_smooth[i] = s_sm;
                self.both_smooth[i] = b_sm;
            }

            for (aux_idx, aux) in self
                .aux
                .iter_mut()
                .chain(&mut self.custom[..active_custom])
                .enumerate()
            {
                let target = aux.target[i];
                let smooth = &mut aux.smooth[i];
                if target == 0.0 && *smooth < 1e-6 {
                    *smooth = 0.0;
                    continue;
                }
                aux_has_signal[aux_idx] = true;
                let feed_ref = any_afb
                    && !self.anti_feedback_on[i]
                    && active_audition_custom.is_some_and(|k| aux_idx == AUX_BUSES.len() + k);
                let mut sm = *smooth;
                for j in 0..n {
                    sm = smooth_coeff * sm + one_minus_smooth * target;
                    let g = sanitize_sample(sm);
                    aux.l[j] += scratch_l[j] * g;
                    aux.r[j] += scratch_r[j] * g;
                    if feed_ref {
                        self.next_ref_l[j] += scratch_l[j] * g;
                        self.next_ref_r[j] += scratch_r[j] * g;
                    }
                }
                *smooth = sm;
            }
        }

        self.last_frames = n;
        if let Some(sb) = &self.soundboard {
            let custom_ids = &self.custom_ids[..active_custom];
            let custom_bufs = &mut self.custom[..active_custom];
            sb.mix_into_all(
                &mut monitor_l[..n],
                &mut monitor_r[..n],
                &mut stream_l[..n],
                &mut stream_r[..n],
                &mut self.both_scratch_l[..n],
                &mut self.both_scratch_r[..n],
                monitor_master_target,
                stream_master_target,
                |mix_id, frame_idx, l, r| {
                    if let Some(k) = custom_ids.iter().position(|id| *id == Some(mix_id)) {
                        aux_has_signal[AUX_BUSES.len() + k] = true;
                        custom_bufs[k].l[frame_idx] += l;
                        custom_bufs[k].r[frame_idx] += r;
                    }
                },
            );
        }

        for (aux_idx, aux) in self
            .aux
            .iter_mut()
            .chain(&mut self.custom[..active_custom])
            .enumerate()
        {
            let target = aux.master_target;
            if aux_has_signal[aux_idx] {
                for j in 0..n {
                    aux.master_smooth =
                        smooth_coeff * aux.master_smooth + one_minus_smooth * target;
                    aux.l[j] = sanitize_sample(aux.l[j] * aux.master_smooth);
                    aux.r[j] = sanitize_sample(aux.r[j] * aux.master_smooth);
                }
                aux.limiter.process_block(&mut aux.l[..n], &mut aux.r[..n]);
                aux.meter.process_block(&aux.l[..n], &aux.r[..n]);
            } else {
                aux.master_smooth = target;
                aux.meter.process_silence(n);
            }
        }

        // Master gains (smoothed) + safety limiters.
        for j in 0..n {
            self.monitor_master_smooth = smooth_coeff * self.monitor_master_smooth
                + one_minus_smooth * monitor_master_target;
            self.stream_master_smooth =
                smooth_coeff * self.stream_master_smooth + one_minus_smooth * stream_master_target;
            monitor_l[j] = sanitize_sample(monitor_l[j] * self.monitor_master_smooth);
            monitor_r[j] = sanitize_sample(monitor_r[j] * self.monitor_master_smooth);
            stream_l[j] = sanitize_sample(stream_l[j] * self.stream_master_smooth);
            stream_r[j] = sanitize_sample(stream_r[j] * self.stream_master_smooth);
            self.both_scratch_l[j] = sanitize_sample(self.both_scratch_l[j]);
            self.both_scratch_r[j] = sanitize_sample(self.both_scratch_r[j]);
        }
        self.monitor_limiter
            .process_block(&mut monitor_l[..n], &mut monitor_r[..n]);
        self.stream_limiter
            .process_block(&mut stream_l[..n], &mut stream_r[..n]);
        self.both_limiter
            .process_block(&mut self.both_scratch_l[..n], &mut self.both_scratch_r[..n]);
        self.monitor_meter
            .process_block(&monitor_l[..n], &monitor_r[..n]);
        self.stream_meter
            .process_block(&stream_l[..n], &stream_r[..n]);

        // Retain bus mixes for audition switching / snapshot consumers.
        self.monitor_scratch_l[..n].copy_from_slice(&monitor_l[..n]);
        self.monitor_scratch_r[..n].copy_from_slice(&monitor_r[..n]);
        self.stream_scratch_l[..n].copy_from_slice(&stream_l[..n]);
        self.stream_scratch_r[..n].copy_from_slice(&stream_r[..n]);

        // Snapshot mono non-mic speaker playback for next block's live echo cancellation.
        if any_afb {
            let ref_master_gain = if let Some(k) = active_audition_custom {
                self.custom[k].master_smooth
            } else {
                match active_audition_mode {
                    AuditionMode::Monitor => self.monitor_master_smooth,
                    AuditionMode::Stream => self.stream_master_smooth,
                    AuditionMode::Both => 1.0, // `both_smooth` already includes master gain
                }
            };
            for j in 0..n {
                let m = 0.5 * (self.next_ref_l[j] + self.next_ref_r[j]) * ref_master_gain;
                self.prev_speaker_ref[j] = sanitize_sample(m.clamp(-1.0, 1.0));
            }
        }

        if let Some(hop) = spectrum_hop {
            if let Some(custom_idx) = active_audition_custom {
                self.master_spectrum.push_block(
                    &self.custom[custom_idx].l[..n],
                    &self.custom[custom_idx].r[..n],
                );
            } else {
                match active_audition_mode {
                    AuditionMode::Monitor => self
                        .master_spectrum
                        .push_block(&monitor_l[..n], &monitor_r[..n]),
                    AuditionMode::Stream => self
                        .master_spectrum
                        .push_block(&stream_l[..n], &stream_r[..n]),
                    AuditionMode::Both => self
                        .master_spectrum
                        .push_block(&self.both_scratch_l[..n], &self.both_scratch_r[..n]),
                }
            }
            self.master_spectrum.update_if_ready(hop);
            if selected_fed {
                self.selected_spectrum.update_if_ready(hop);
            }
        }

        self.total_samples += n as u64;
        if let Some(out) = snapshot_out {
            out.timestamp_ms = if self.sample_rate > 0 {
                self.total_samples * 1000 / u64::from(self.sample_rate)
            } else {
                0
            };
            out.active = true;
            out.channels.clear();
            for i in 0..self.balance {
                if let Some(id) = self.channel_ids[i] {
                    out.channels.push(crate::domain::models::ChannelMeter {
                        channel_id: id,
                        reading: channel_readings[i],
                    });
                }
            }
            out.monitor_master = self.monitor_meter.reading();
            out.stream_master = self.stream_meter.reading();
            out.custom_mix_meters.clear();
            for k in 0..active_custom {
                if let Some(mix_id) = self.custom_ids[k] {
                    out.custom_mix_meters.push(MixMeter {
                        mix_id,
                        reading: self.custom[k].meter.reading(),
                    });
                }
            }
            out.master_spectrum = if spectrum_hop.is_some() {
                self.master_spectrum.snapshot()
            } else {
                SpectrumData::default()
            };
            out.selected_spectrum = if selected_fed && spectrum_hop.is_some() {
                self.selected_spectrum.snapshot()
            } else {
                SpectrumData::default()
            };
        }
    }

    /// Convenience allocating wrapper (tests / non-RT callers): mixes and returns
    /// `(monitor_l, monitor_r, stream_l, stream_r, snapshot)` plus audition pair via `audition_into`.
    pub fn mix_block(
        &mut self,
        inputs: &[(&[f32], &[f32])],
    ) -> (Vec<f32>, Vec<f32>, Vec<f32>, Vec<f32>, MeterSnapshot) {
        let frames = self.buffer_frames;
        let mut ml = vec![0.0; frames];
        let mut mr = vec![0.0; frames];
        let mut sl = vec![0.0; frames];
        let mut sr = vec![0.0; frames];
        let snap = self.process_block(inputs, &mut ml, &mut mr, &mut sl, &mut sr);
        (ml, mr, sl, sr, snap)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::{ChannelConfig, ChannelKind, ChannelState};

    fn chan(name: &str, kind: ChannelKind, order: usize) -> ChannelState {
        ChannelState::from_config(
            ChannelConfig {
                name: name.to_owned(),
                kind,
                input_device_id: None,
                color_accent: None,
                source: None,
            },
            order,
        )
    }

    fn loud(frames: usize) -> Vec<f32> {
        vec![0.5; frames]
    }

    fn peak(v: &[f32]) -> f32 {
        v.iter().map(|x| x.abs()).fold(0.0f32, f32::max)
    }

    #[test]
    fn solo_isolates_monitor_but_protects_stream() {
        let mut state = MixerState::empty();
        let mut a = chan("A", ChannelKind::Mic, 0);
        let b = chan("B", ChannelKind::Music, 1);
        a.solo = true;
        state.channels = vec![a, b];
        state.engine = AudioEngineConfig::default();

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        // Pre-roll so gain smoothing settles.
        for _ in 0..20 {
            let la = loud(256);
            let lb = loud(256);
            let _ = engine.mix_block(&[(&la, &la), (&lb, &lb)]);
        }
        let la = loud(256);
        let lb = loud(256);
        let (ml, _mr, sl, _sr, _) = engine.mix_block(&[(&la, &la), (&lb, &lb)]);
        // Only soloed A reaches Monitor; Stream still carries A+B (~1.0, limited to ~0.89).
        assert!(
            peak(&ml) > 0.4 && peak(&ml) < 0.6,
            "monitor peak {}",
            peak(&ml)
        );
        assert!(peak(&sl) > 0.8, "stream peak {}", peak(&sl));
    }

    #[test]
    fn independent_mute_route_and_gains() {
        let mut state = MixerState::empty();
        let mut a = chan("A", ChannelKind::Game, 0);
        a.monitor_gain_db = -6.0;
        a.sync_linear_gains();
        a.stream_muted = true;
        let mut b = chan("B", ChannelKind::Music, 1);
        b.route_to_monitor = false;
        state.channels = vec![a, b];

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        for _ in 0..20 {
            let v = loud(256);
            let _ = engine.mix_block(&[(&v, &v), (&v, &v)]);
        }
        let v = loud(256);
        let (ml, _mr, sl, _sr, snap) = engine.mix_block(&[(&v, &v), (&v, &v)]);
        // A monitor -6dB => ~0.25; B not routed to monitor. A stream muted, B stream ~0.5.
        assert!((peak(&ml) - 0.25).abs() < 0.06, "monitor {}", peak(&ml));
        assert!((peak(&sl) - 0.5).abs() < 0.06, "stream {}", peak(&sl));
        assert_eq!(snap.channels.len(), 2);
        assert!(snap.active);
    }

    #[test]
    fn master_mute_and_audition_toggle() {
        let mut state = MixerState::empty();
        let a = chan("A", ChannelKind::System, 0);
        state.channels = vec![a];
        state.master.stream.gain_db = -12.0;
        state.master.stream.sync_linear_gain();
        state.master.monitor_output_mix = OutputBus::Stream;

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        for _ in 0..20 {
            let v = loud(256);
            let _ = engine.mix_block(&[(&v, &v)]);
        }
        let v = loud(256);
        let (ml, _mr, _sl, _sr, _) = engine.mix_block(&[(&v, &v)]);
        let mut al = vec![0.0; 256];
        let mut ar = vec![0.0; 256];
        engine.audition_into(&mut al, &mut ar);
        // Audition follows Stream (-12 dB => ~0.125), not Monitor (0.5).
        assert!((peak(&al) - 0.125).abs() < 0.04, "audition {}", peak(&al));
        assert!((peak(&ml) - 0.5).abs() < 0.06);

        state.master.monitor.muted = true;
        engine.set_state(&state);
        for _ in 0..20 {
            let v = loud(256);
            let _ = engine.mix_block(&[(&v, &v)]);
        }
        let v = loud(256);
        let (ml, _mr, _sl, _sr, _) = engine.mix_block(&[(&v, &v)]);
        assert!(
            peak(&ml) < 0.02,
            "muted monitor master must be silent, {}",
            peak(&ml)
        );
    }

    #[test]
    fn nan_input_stays_finite_and_master_limited() {
        let state = {
            let mut s = MixerState::empty();
            s.channels = vec![chan("A", ChannelKind::Mic, 0)];
            s
        };
        let mut engine = AudioMixerEngine::new(48_000, 64);
        engine.set_state(&state);
        let bad = vec![f32::NAN, f32::INFINITY, 5.0, -5.0];
        let (ml, _mr, sl, _sr, _) = engine.mix_block(&[(&bad, &bad)]);
        assert!(ml.iter().chain(&sl).all(|x| x.is_finite()));
        let ceiling = db_to_linear(-1.0);
        assert!(peak(&ml) <= ceiling + 1e-5);
        assert!(peak(&sl) <= ceiling + 1e-5);
    }

    fn settle(engine: &mut AudioMixerEngine, l: &[f32], r: &[f32]) -> (Vec<f32>, Vec<f32>) {
        let mut out = (Vec::new(), Vec::new());
        for _ in 0..20 {
            let (ml, mr, _, _, _) = engine.mix_block(&[(l, r)]);
            out = (ml, mr);
        }
        out
    }

    #[test]
    fn mono_downmix_reaches_both_sides() {
        let mut state = MixerState::empty();
        let mut a = chan("A", ChannelKind::Music, 0);
        a.mono = true;
        state.channels = vec![a];
        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        let (ml, mr) = settle(&mut engine, &[0.5; 256], &[0.0; 256]);
        assert!((ml[255] - 0.25).abs() < 1e-3, "L {}", ml[255]);
        assert!((mr[255] - 0.25).abs() < 1e-3, "R {}", mr[255]);
    }

    #[test]
    fn mic_mono_left_completely_ignores_noisy_ch2_hiz_input() {
        let mut state = MixerState::empty();
        let mic = chan("Shure MV7+", ChannelKind::Mic, 0);
        assert_eq!(mic.input_mode, InputChannelMode::MonoLeft);
        state.channels = vec![mic];

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);

        // Ch 0 (XLR) is clean 0.25; Ch 1 (unplugged Focusrite Hi-Z) has loud alternating static.
        let clean_xlr = [0.25f32; 256];
        let noisy_hiz: Vec<f32> = (0..256)
            .map(|i| if i % 2 == 0 { 0.9 } else { -0.9 })
            .collect();
        let (ml, mr) = settle(&mut engine, &clean_xlr, &noisy_hiz);
        for (&l, &r) in ml.iter().zip(&mr) {
            assert!((l - 0.25).abs() < 1e-3, "left leaked Hi-Z noise: {l}");
            assert!((r - 0.25).abs() < 1e-3, "right leaked Hi-Z noise: {r}");
        }

        // Switching to MonoRight isolates Ch 1; Stereo preserves both.
        state.channels[0].input_mode = InputChannelMode::MonoRight;
        engine.set_state(&state);
        let (ml, mr) = settle(&mut engine, &[0.0; 256], &[0.4; 256]);
        assert!((ml[255] - 0.4).abs() < 1e-3 && (mr[255] - 0.4).abs() < 1e-3);
    }

    #[test]
    fn spectrum_tracks_master_and_selected_channel() {
        let mut state = MixerState::empty();
        let ch = chan("Tone", ChannelKind::Music, 0);
        let ch_id = ch.id;
        state.channels = vec![ch];
        state.selected_spectrum_channel = Some(ch_id);

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        let mut snap = MeterSnapshot::default();
        for blk in 0..16 {
            let tone: Vec<f32> = (0..256)
                .map(|i| {
                    let t = (blk * 256 + i) as f32 / 48_000.0;
                    (2.0 * std::f32::consts::PI * 1_000.0 * t).sin() * 0.5
                })
                .collect();
            snap = engine.mix_block(&[(&tone, &tone)]).4;
        }
        let peak_band = |spec: &SpectrumData| {
            spec.bands_db
                .iter()
                .copied()
                .enumerate()
                .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
                .unwrap()
        };
        let (m_idx, m_db) = peak_band(&snap.master_spectrum);
        let (s_idx, s_db) = peak_band(&snap.selected_spectrum);
        assert!((850.0..=1_200.0).contains(&crate::dsp::band_center_hz(m_idx)));
        assert!((850.0..=1_200.0).contains(&crate::dsp::band_center_hz(s_idx)));
        assert!(m_db > -15.0 && s_db > -15.0);
    }

    #[test]
    fn five_bus_routing_gains_and_mutes() {
        let mut state = MixerState::empty();
        let mut a = chan("A", ChannelKind::Game, 0);
        a.set_route(BananaBus::A2, true);
        a.set_route(BananaBus::B2, true);
        a.set_route(BananaBus::B1, false);
        state.channels = vec![a];
        state.master.a2.gain_db = -6.0;
        state.master.a2.sync_linear_gain();
        state.master.a3.muted = true;

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        let v = loud(256);
        settle(&mut engine, &v, &v);
        let p = |e: &AudioMixerEngine, bus| peak(e.bus_output(bus).0);
        assert!(
            (p(&engine, BananaBus::A1) - 0.5).abs() < 0.02,
            "A1 {}",
            p(&engine, BananaBus::A1)
        );
        assert!(
            (p(&engine, BananaBus::A2) - 0.25).abs() < 0.02,
            "A2 {}",
            p(&engine, BananaBus::A2)
        );
        assert!(p(&engine, BananaBus::A3) < 1e-4, "A3 not routed");
        assert!(p(&engine, BananaBus::B1) < 0.01, "B1 unrouted");
        assert!(
            (p(&engine, BananaBus::B2) - 0.5).abs() < 0.02,
            "B2 {}",
            p(&engine, BananaBus::B2)
        );

        // A3 routed but master-muted stays silent; B2 follows the channel's stream mute.
        state.channels[0].set_route(BananaBus::A3, true);
        state.channels[0].stream_muted = true;
        engine.set_state(&state);
        settle(&mut engine, &v, &v);
        assert!(p(&engine, BananaBus::A3) < 0.01);
        assert!(p(&engine, BananaBus::B2) < 0.01);
        assert_eq!(engine.bus_output(BananaBus::A2).0.len(), 256);
    }

    #[test]
    fn custom_mix_follows_independent_sends() {
        use crate::domain::models::{ChannelMixSend, CustomMixState, MixKind};
        let mix = |gain_db| CustomMixState {
            id: MixId::new_v4(),
            name: "Mix".into(),
            kind: MixKind::Virtual,
            output_device_id: None,
            gain_db,
            muted: false,
            color_accent: "#FFFFFF".into(),
        };
        let mut state = MixerState::empty();
        state.custom_mixes = vec![mix(0.0), mix(-6.0)];
        let (m0, m1) = (state.custom_mixes[0].id, state.custom_mixes[1].id);
        let mut a = chan("A", ChannelKind::Game, 0);
        a.monitor_muted = true; // custom sends ignore the Monitor fader/mute
        a.custom_sends = vec![
            ChannelMixSend {
                mix_id: m0,
                gain_db: -6.0,
                muted: false,
                routed: true,
            },
            ChannelMixSend {
                mix_id: m1,
                gain_db: 0.0,
                muted: true,
                routed: true,
            },
        ];
        state.channels = vec![a];

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);
        settle(&mut engine, &loud(256), &loud(256));
        let p0 = peak(engine.custom_mix_output(m0).unwrap().0);
        let p1 = peak(engine.custom_mix_output(m1).unwrap().0);
        assert!((p0 - 0.25).abs() < 0.02, "mix0 {p0}");
        assert!(p1 < 1e-3, "muted send must be silent, {p1}");
        assert!(peak(engine.bus_output(BananaBus::A1).0) < 1e-3);
        assert!(engine.custom_mix_output(MixId::new_v4()).is_none());
    }

    #[test]
    fn audition_both_non_doubling_union_and_spectrum() {
        let mut state = MixerState::empty();
        // Ch 0: on BOTH Monitor (0 dB) and Stream (-6 dB) -> Both must pick single higher gain (~1.0), NOT sum (~1.5).
        let mut shared = chan("Music", ChannelKind::Music, 0);
        shared.monitor_gain_db = 0.0;
        shared.stream_gain_db = -6.0;
        shared.sync_linear_gains();
        // Ch 1: Monitor ONLY.
        let mut mon_only = chan("Discord", ChannelKind::VoiceChat, 1);
        mon_only.set_route(BananaBus::A1, true);
        mon_only.set_route(BananaBus::B1, false);
        // Ch 2: Stream ONLY (e.g. Mic / Alerts).
        let mut str_only = chan("Mic", ChannelKind::Mic, 2);
        str_only.set_route(BananaBus::A1, false);
        str_only.set_route(BananaBus::B1, true);

        state.channels = vec![shared, mon_only, str_only];
        state.master.audition_mode = AuditionMode::Both;
        state.master.monitor_output_mix = OutputBus::Monitor;

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);

        // 1) Shared channel alone: peak must be ~0.3 (1.0x), never doubled (~0.45 or ~0.6).
        let sig_shared = vec![0.3f32; 256];
        let silence = vec![0.0f32; 256];
        for _ in 0..20 {
            let _ = engine.mix_block(&[
                (&sig_shared, &sig_shared),
                (&silence, &silence),
                (&silence, &silence),
            ]);
        }
        let mut al = vec![0.0; 256];
        let mut ar = vec![0.0; 256];
        engine.audition_into(&mut al, &mut ar);
        assert!(
            (peak(&al) - 0.3).abs() < 0.03,
            "Both must NOT double shared channel, got peak {}",
            peak(&al)
        );

        // 2) Monitor-only + Stream-only together: BOTH appear cleanly in AuditionMode::Both,
        //    and master_spectrum tracks the Stream-only 2 kHz tone when in Both mode.
        let sig_mon = vec![0.2f32; 256];
        let mut snap = MeterSnapshot::default();
        for blk in 0..20 {
            let tone_2k: Vec<f32> = (0..256)
                .map(|i| {
                    let t = (blk * 256 + i) as f32 / 48_000.0;
                    (2.0 * std::f32::consts::PI * 2_000.0 * t).sin() * 0.25
                })
                .collect();
            snap = engine
                .mix_block(&[
                    (&silence, &silence),
                    (&sig_mon, &sig_mon),
                    (&tone_2k, &tone_2k),
                ])
                .4;
        }
        engine.audition_into(&mut al, &mut ar);
        // Combined DC 0.2 + 2 kHz sine 0.25 reaches ~0.45 cleanly (neither channel dropped).
        assert!(
            peak(&al) > 0.40 && peak(&al) < 0.50,
            "Both must include Monitor-only + Stream-only, got {}",
            peak(&al)
        );
        let (peak_idx, peak_db) = snap
            .master_spectrum
            .bands_db
            .iter()
            .copied()
            .enumerate()
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
            .unwrap();
        assert!(
            (1_700.0..=2_400.0).contains(&crate::dsp::band_center_hz(peak_idx)),
            "master_spectrum in Both must capture Stream-only 2 kHz tone, peaked at {} Hz",
            crate::dsp::band_center_hz(peak_idx)
        );
        assert!(
            peak_db > -25.0,
            "expected audible spectrum peak, got {peak_db}"
        );
    }

    #[test]
    fn audition_custom_mix_routes_audio_and_non_mic_speaker_reference() {
        use crate::domain::models::{ChannelMixSend, CustomMixState, MixKind};

        let mut state = MixerState::empty();
        let custom_id = MixId::new_v4();
        state.custom_mixes.push(CustomMixState {
            id: custom_id,
            name: "Karaoke Speakers".into(),
            kind: MixKind::Hardware,
            output_device_id: Some("speakers".into()),
            gain_db: 0.0,
            muted: false,
            color_accent: "#F97316".into(),
        });

        let mut backing = chan("Backing Track", ChannelKind::Music, 0);
        backing.set_route(BananaBus::A1, false);
        backing.set_route(BananaBus::B1, false);
        backing.custom_sends.push(ChannelMixSend {
            mix_id: custom_id,
            gain_db: 0.0,
            muted: false,
            routed: true,
        });

        let mut mic = chan("Mic", ChannelKind::Mic, 1);
        mic.set_route(BananaBus::A1, false);
        mic.set_route(BananaBus::B1, false);
        mic.dsp_chain.anti_feedback.enabled = true;
        mic.dsp_chain.anti_feedback.echo_cancel = true;
        mic.custom_sends.push(ChannelMixSend {
            mix_id: custom_id,
            gain_db: 0.0,
            muted: false,
            routed: true,
        });

        state.channels = vec![backing, mic];
        state.master.audition_custom_mix_id = Some(custom_id);

        let mut engine = AudioMixerEngine::new(48_000, 256);
        engine.set_state(&state);

        let track_sig = vec![0.4f32; 256];
        let mic_sig = vec![0.5f32; 256];
        for _ in 0..16 {
            let _ = engine.mix_block(&[(&track_sig, &track_sig), (&mic_sig, &mic_sig)]);
        }

        // Audition output follows the custom mix.
        let mut al = vec![0.0; 256];
        let mut ar = vec![0.0; 256];
        engine.audition_into(&mut al, &mut ar);
        assert!(
            peak(&al) > 0.35,
            "expected custom mix audio on audition output, got {}",
            peak(&al)
        );

        // Non-mic speaker reference contains ONLY the backing track (~0.4), NOT the anti-feedback mic!
        let ref_peak = peak(engine.prev_speaker_ref());
        assert!(
            (ref_peak - 0.4).abs() < 0.05,
            "expected non-mic speaker ref ~0.4 (excluding mic), got {ref_peak}"
        );
    }
}
