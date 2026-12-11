//! Five-bus (A1/Monitor, A2, A3, B1/Stream, B2) mixer engine: per-channel mono,
//! Intellipan and DSP, smoothed gains, solo, independent routing, master
//! gains/mutes, safety limiters, Monitor audition, and up to `MAX_CUSTOM_MIXES`
//! independent custom mixes (per-channel send levels).

use crate::domain::models::{
    db_to_linear, AudioEngineConfig, AuditionMode, BananaBus, BusState, ChannelId,
    InputChannelMode, LimiterConfig, MasterBusState, MeterReading, MeterSnapshot, MixId,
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
        }
    }
}

/// Real-time mixer. Scratch buffers are pre-allocated in `new`/`reconfigure`;
/// `process_block` itself never allocates.
pub struct AudioMixerEngine {
    sample_rate: u32,
    buffer_frames: usize,
    dsp: Vec<ChannelDspProcessor>,
    scratch_l: Vec<Vec<f32>>,
    scratch_r: Vec<Vec<f32>>,
    monitor_scratch_l: Vec<f32>,
    monitor_scratch_r: Vec<f32>,
    stream_scratch_l: Vec<f32>,
    stream_scratch_r: Vec<f32>,
    both_scratch_l: Vec<f32>,
    both_scratch_r: Vec<f32>,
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
            dsp,
            scratch_l: vec![vec![0.0; frames]; MAX_CHANNELS],
            scratch_r: vec![vec![0.0; frames]; MAX_CHANNELS],
            monitor_scratch_l: vec![0.0; frames],
            monitor_scratch_r: vec![0.0; frames],
            stream_scratch_l: vec![0.0; frames],
            stream_scratch_r: vec![0.0; frames],
            both_scratch_l: vec![0.0; frames],
            both_scratch_r: vec![0.0; frames],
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
            if *self.intellipan[i].config() != ch.intellipan {
                self.intellipan[i].set_config(&ch.intellipan, self.sample_rate);
            }
            self.mono[i] = ch.mono;
            self.input_mode[i] = ch.input_mode;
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

    /// Zero-copy slice of the last processed auditioned mix (`Monitor`, `Stream`, or `Both`).
    pub fn audition_output(&self) -> (&[f32], &[f32]) {
        let n = self.last_frames;
        let (src_l, src_r) = match self.master.effective_audition_mode() {
            AuditionMode::Monitor => (&self.monitor_scratch_l, &self.monitor_scratch_r),
            AuditionMode::Stream => (&self.stream_scratch_l, &self.stream_scratch_r),
            AuditionMode::Both => (&self.both_scratch_l, &self.both_scratch_r),
        };
        (&src_l[..n], &src_r[..n])
    }

    /// Copies the last processed audition mix (`Monitor`, `Stream`, or non-doubling `Both`).
    pub fn audition_into(&self, left: &mut [f32], right: &mut [f32]) {
        let (src_l, src_r) = match self.master.effective_audition_mode() {
            AuditionMode::Monitor => (&self.monitor_scratch_l, &self.monitor_scratch_r),
            AuditionMode::Stream => (&self.stream_scratch_l, &self.stream_scratch_r),
            AuditionMode::Both => (&self.both_scratch_l, &self.both_scratch_r),
        };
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

    /// Last processed block of custom mix `id`, `None` if the mix is unknown.
    pub fn custom_mix_output(&self, id: MixId) -> Option<(&[f32], &[f32])> {
        let k = self.custom_ids[..self.custom_count]
            .iter()
            .position(|m| *m == Some(id))?;
        let n = self.last_frames;
        Some((&self.custom[k].l[..n], &self.custom[k].r[..n]))
    }

    /// Zero-allocation core mix. `inputs[i]` is channel i's stereo block (missing/short = silence).
    /// Monitor and Stream buses are written to the four output slices.
    pub fn process_block(
        &mut self,
        inputs: &[(&[f32], &[f32])],
        monitor_l: &mut [f32],
        monitor_r: &mut [f32],
        stream_l: &mut [f32],
        stream_r: &mut [f32],
    ) -> MeterSnapshot {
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
        let active_custom = self.custom_count;
        for aux in self.aux.iter_mut().chain(&mut self.custom[..active_custom]) {
            aux.l[..n].fill(0.0);
            aux.r[..n].fill(0.0);
        }

        // ~5 ms gain smoothing time constant (per-sample approach to target).
        let smooth_coeff = {
            let samples = (0.005 * self.sample_rate as f32).max(1.0);
            (-1.0f32 / samples).exp()
        };
        let monitor_master_target = master_target(&self.master.monitor);
        let stream_master_target = master_target(&self.master.stream);

        let mut channel_readings = [MeterReading::default(); MAX_CHANNELS];
        let mut selected_fed = false;
        // Non-blocking: plugins are bypassed for this block if a control op holds the rack.
        let mut rack = self.plugin_rack.as_ref().and_then(|r| r.try_process());

        for i in 0..self.balance.min(MAX_CHANNELS) {
            let (in_l, in_r): (&[f32], &[f32]) = match inputs.get(i) {
                Some(pair) => (pair.0, pair.1),
                None => (&[], &[]),
            };
            let scratch_l = &mut self.scratch_l[i][..n];
            let scratch_r = &mut self.scratch_r[i][..n];
            let input_mode = self.input_mode[i];
            let mono = self.mono[i];
            let pan = &mut self.intellipan[i];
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
                let (l, r) = pan.process_sample(l, r);
                scratch_l[j] = l;
                scratch_r[j] = r;
            }
            self.dsp[i].process_block(scratch_l, scratch_r);
            if let (Some(rack), Some(id)) = (rack.as_mut(), self.channel_ids[i]) {
                rack.process(id, scratch_l, scratch_r);
            }
            if self.channel_ids[i].is_some()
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
            for j in 0..n {
                self.monitor_smooth[i] =
                    smooth_coeff * self.monitor_smooth[i] + (1.0 - smooth_coeff) * mon_target;
                self.stream_smooth[i] =
                    smooth_coeff * self.stream_smooth[i] + (1.0 - smooth_coeff) * str_target;
                self.both_smooth[i] =
                    smooth_coeff * self.both_smooth[i] + (1.0 - smooth_coeff) * both_target;
                monitor_l[j] += scratch_l[j] * sanitize_sample(self.monitor_smooth[i]);
                monitor_r[j] += scratch_r[j] * sanitize_sample(self.monitor_smooth[i]);
                stream_l[j] += scratch_l[j] * sanitize_sample(self.stream_smooth[i]);
                stream_r[j] += scratch_r[j] * sanitize_sample(self.stream_smooth[i]);
                let bg = sanitize_sample(self.both_smooth[i]);
                self.both_scratch_l[j] += scratch_l[j] * bg;
                self.both_scratch_r[j] += scratch_r[j] * bg;
            }

            for aux in self.aux.iter_mut().chain(&mut self.custom[..active_custom]) {
                let target = aux.target[i];
                let smooth = &mut aux.smooth[i];
                for j in 0..n {
                    *smooth = smooth_coeff * *smooth + (1.0 - smooth_coeff) * target;
                    let g = sanitize_sample(*smooth);
                    aux.l[j] += scratch_l[j] * g;
                    aux.r[j] += scratch_r[j] * g;
                }
            }
        }

        for aux in self.aux.iter_mut().chain(&mut self.custom[..active_custom]) {
            let target = aux.master_target;
            for j in 0..n {
                aux.master_smooth =
                    smooth_coeff * aux.master_smooth + (1.0 - smooth_coeff) * target;
                aux.l[j] = sanitize_sample(aux.l[j] * aux.master_smooth);
                aux.r[j] = sanitize_sample(aux.r[j] * aux.master_smooth);
            }
            aux.limiter.process_block(&mut aux.l[..n], &mut aux.r[..n]);
        }
        self.last_frames = n;
        drop(rack);
        if let Some(sb) = &self.soundboard {
            sb.mix_into_with_both(
                &mut monitor_l[..n],
                &mut monitor_r[..n],
                &mut stream_l[..n],
                &mut stream_r[..n],
                &mut self.both_scratch_l[..n],
                &mut self.both_scratch_r[..n],
                monitor_master_target,
                stream_master_target,
            );
        }

        // Master gains (smoothed) + safety limiters.
        for j in 0..n {
            self.monitor_master_smooth = smooth_coeff * self.monitor_master_smooth
                + (1.0 - smooth_coeff) * monitor_master_target;
            self.stream_master_smooth = smooth_coeff * self.stream_master_smooth
                + (1.0 - smooth_coeff) * stream_master_target;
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

        match self.master.effective_audition_mode() {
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
        self.master_spectrum.update_if_ready(256);
        let selected_spectrum = if selected_fed {
            self.selected_spectrum.update_if_ready(256);
            self.selected_spectrum.snapshot()
        } else {
            SpectrumData::default()
        };

        self.total_samples += n as u64;
        let timestamp_ms = if self.sample_rate > 0 {
            self.total_samples * 1000 / u64::from(self.sample_rate)
        } else {
            0
        };
        let mut channels = Vec::with_capacity(self.balance);
        for i in 0..self.balance {
            if let Some(id) = self.channel_ids[i] {
                channels.push(crate::domain::models::ChannelMeter {
                    channel_id: id,
                    reading: channel_readings[i],
                });
            }
        }
        MeterSnapshot {
            timestamp_ms,
            active: true,
            channels,
            monitor_master: self.monitor_meter.reading(),
            stream_master: self.stream_meter.reading(),
            master_spectrum: self.master_spectrum.snapshot(),
            selected_spectrum,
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
}
